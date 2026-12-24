//! `traz scrub`: take secrets out of what is stored.
//!
//! traz hides secrets before it stores anything, and again when it shows it. So
//! what was stored before traz knew a kind of secret is only hidden when it is
//! shown, and the files still have it. This module removes it from them.
//!
//! # What is cleaned
//!
//! - The database: its events, internal notes and saved prompts, also deleted
//!   ones, the search index, and the vectors for semantic search, which are made
//!   from the same texts. Numbers, times and the links between events stay.
//! - Its backups and safety copies. Each one is written anew under another name,
//!   checked, and only then takes the place of the old file, so an error leaves
//!   it as it was.
//!
//! What the coding agents do has a file of its own: see [`crate::LiveStore::scrub`].
//!
//! A row without secrets is not changed, and one with secrets gets the text that
//! traz showed all along.
//!
//! # Nothing stays in the files
//!
//! SQLite only marks as free what is deleted or replaced, and the search index
//! keeps the words of deleted events for a while. So the index is rebuilt, the
//! whole file is written anew (`VACUUM`), and the `-wal` file beside it, which
//! has the latest changes, is emptied.

use std::collections::BTreeSet;
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use libsql::{Connection, TransactionBehavior, Value};
use traz_core::note::{note_label, one_line};
use traz_core::prompt::{first_words, prompt_label};
use traz_core::redact::{Cleaner, ExactTexts, YOUR_TEXT};

use crate::backup::{
    Backup, BackupError, Staged, check_source, list_backups, path_str, put_in_place,
    remove_unfinished, sidecar, table_columns, table_exists,
};
use crate::database::Db;
use crate::queries::dag::finish;

/// How many rows are read at once. A row can have a patch of some hundred KB.
const ROWS_AT_ONCE: usize = 200;

/// How long to wait for another traz that is writing a backup.
const WAIT_FOR_OTHERS: Duration = Duration::from_secs(10);

/// An unfinished backup that did not change for so long is of a traz that was
/// interrupted.
const INTERRUPTED_AFTER: Duration = Duration::from_secs(60);

/// Something in the memory, with its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Item {
    Event(i64),
    Note(i64),
    Prompt(i64),
}

impl fmt::Display for Item {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Event(id) => write!(f, "#{id}"),
            Self::Note(id) => f.write_str(&note_label(id)),
            Self::Prompt(id) => f.write_str(&prompt_label(id)),
        }
    }
}

/// Something in the memory that holds secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub item: Item,
    /// What it is about, on one line and without the secrets.
    pub title: String,
    /// The kinds of secrets, such as "GitHub token".
    pub secrets: BTreeSet<&'static str>,
    /// Where they are, such as "summary".
    pub places: Vec<&'static str>,
}

impl Finding {
    /// Whether traz hides a secret here when it shows this. The texts that the user
    /// gave are not hidden.
    pub fn is_hidden(&self) -> bool {
        self.secrets.iter().any(|kind| *kind != YOUR_TEXT)
    }
}

/// What [`Db::scrub`] did.
#[derive(Debug, Clone, Default)]
pub struct Scrubbed {
    /// What held secrets, and does not any more.
    pub cleaned: Vec<Finding>,
    /// The events whose vectors for semantic search are gone, because these were
    /// made from the old text. See [`Db::embed_events`].
    pub without_vectors: Vec<i64>,
    /// Why old text can still be in the file, although nothing uses it.
    pub left_in_file: Option<String>,
}

/// A backup or safety copy that was looked at or cleaned.
#[derive(Debug, Clone)]
pub struct CopyResult {
    pub copy: Backup,
    /// How many things in it held secrets, or what is wrong with which file.
    pub result: Result<usize, String>,
}

/// What [`Db::scrub_copies`] did.
#[derive(Debug, Clone, Default)]
pub struct ScrubbedCopies {
    pub copies: Vec<CopyResult>,
    /// Files that another traz is still writing, or left behind when it was
    /// interrupted less than an hour ago. They can hold secrets.
    pub unfinished: Vec<PathBuf>,
}

/// How the text of a column is written.
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Text,
    Patch,
    Json,
}

struct Column {
    name: &'static str,
    /// What people call it.
    label: &'static str,
    format: Format,
    /// Whether any secret is hidden here when it is shown. If not, only the texts
    /// that the user gave are looked for.
    any_secret: bool,
}

const fn text(name: &'static str, label: &'static str, format: Format) -> Column {
    Column {
        name,
        label,
        format,
        any_secret: true,
    }
}

const fn name(name: &'static str, label: &'static str, format: Format) -> Column {
    Column {
        name,
        label,
        format,
        any_secret: false,
    }
}

struct Table {
    name: &'static str,
    item: fn(i64) -> Item,
    /// All its columns with words in them. The first one says what a row is about.
    columns: &'static [Column],
}

const TABLES: [Table; 3] = [
    Table {
        name: "events",
        item: Item::Event,
        columns: &[
            text("title", "title", Format::Text),
            text("summary", "summary", Format::Text),
            text("diff", "code changes", Format::Patch),
            text("metadata", "details", Format::Json),
            name("files", "file names", Format::Json),
            name("tags", "tags", Format::Json),
            name("tool", "tool", Format::Text),
            name("type", "type", Format::Text),
            name("session_id", "session", Format::Text),
            name("branch_name", "branch", Format::Text),
            name("agent_id", "agent", Format::Text),
            name("supersedes", "replaced event", Format::Text),
        ],
    },
    Table {
        name: "notes",
        item: Item::Note,
        columns: &[
            text("title", "title", Format::Text),
            text("text", "text", Format::Text),
            name("author", "author", Format::Text),
            name("updated_by", "author", Format::Text),
        ],
    },
    Table {
        name: "prompts",
        item: Item::Prompt,
        columns: &[
            text("text", "prompt", Format::Text),
            text("reply", "reply", Format::Text),
            name("files", "file names", Format::Json),
            name("tool", "tool", Format::Text),
            name("session_id", "session", Format::Text),
            name("branch_name", "branch", Format::Text),
        ],
    },
];

impl Table {
    /// The number of `item`, if it is a row of this table.
    fn id(&self, item: Item) -> Option<i64> {
        let (Item::Event(id) | Item::Note(id) | Item::Prompt(id)) = item;
        ((self.item)(id) == item).then_some(id)
    }

    /// The columns that this database has. An older one has fewer, or not even
    /// the table.
    async fn columns_in(&self, conn: &Connection) -> Result<Vec<&'static Column>> {
        let there = table_columns(conn, "main", self.name).await?;
        let has = |column: &&Column| there.iter().any(|name| name == column.name);
        Ok(self.columns.iter().filter(has).collect())
    }

    /// The rows for which `condition` holds, with the texts of `columns`.
    async fn rows(
        &self,
        conn: &Connection,
        columns: &[&'static Column],
        condition: &str,
        id: i64,
    ) -> Result<Vec<Row>> {
        let names: Vec<&str> = columns.iter().map(|column| column.name).collect();
        let sql = format!(
            "SELECT id, {} FROM {} WHERE {condition} ORDER BY id LIMIT {ROWS_AT_ONCE}",
            names.join(", "),
            self.name
        );
        let mut found = conn.query(&sql, [id]).await?;
        let mut rows = Vec::new();
        while let Some(row) = found.next().await? {
            let texts = columns.iter().zip(1..).map(|(column, n)| {
                Ok(match row.get_value(n)? {
                    Value::Text(text) => Some((*column, text)),
                    _ => None,
                })
            });
            let texts: Result<Vec<_>> = texts.collect();
            rows.push(Row {
                id: row.get(0)?,
                texts: texts?.into_iter().flatten().collect(),
            });
        }
        Ok(rows)
    }
}

/// A row as it is stored.
struct Row {
    id: i64,
    texts: Vec<(&'static Column, String)>,
}

/// The texts of a row that hold secrets, without them.
struct Clean {
    texts: Vec<(&'static Column, String)>,
    secrets: BTreeSet<&'static str>,
    /// Whether one of the texts that the user gave was in it. All other secrets
    /// were hidden before, so without them the row looks as it did.
    looks_different: bool,
}

impl Row {
    /// `None` if there is no secret in it.
    fn clean(&self, exact: &ExactTexts) -> Option<Clean> {
        let mut clean = Clean {
            texts: Vec::new(),
            secrets: BTreeSet::new(),
            looks_different: false,
        };
        for (column, text) in &self.texts {
            let mut cleaner = Cleaner::with(exact);
            let new = self.clean_text(column, text, &mut cleaner);
            if cleaner.kinds.is_empty() {
                continue;
            }
            clean.looks_different |= cleaner.found_exact();
            clean.secrets.append(&mut cleaner.kinds);
            clean.texts.push((column, new));
        }
        (!clean.texts.is_empty()).then_some(clean)
    }

    fn clean_text(&self, column: &Column, text: &str, cleaner: &mut Cleaner) -> String {
        let json = match column.format {
            Format::Json => serde_json::from_str::<serde_json::Value>(text).ok(),
            _ => None,
        };
        match (json, column.any_secret) {
            (Some(mut json), true) => {
                cleaner.clean_json(&mut json);
                json.to_string()
            }
            (Some(mut json), false) => {
                cleaner.clean_names(&mut json);
                json.to_string()
            }
            (None, true) if column.format == Format::Patch => {
                cleaner.clean_patch(text, &self.files()).into_owned()
            }
            (None, true) => cleaner.clean(text).into_owned(),
            (None, false) => cleaner.clean_name(text).into_owned(),
        }
    }

    fn files(&self) -> Vec<String> {
        let files = self.texts.iter().find(|(column, _)| column.name == "files");
        files
            .and_then(|(_, files)| serde_json::from_str(files).ok())
            .unwrap_or_default()
    }

    /// What it is about. `clean` are its texts without secrets.
    fn title(&self, clean: &Clean, exact: &ExactTexts) -> String {
        let Some((first, text)) = self.texts.first() else {
            return String::new();
        };
        let same = |(column, _): &&(&Column, String)| column.name == first.name;
        let title = match clean.texts.iter().find(same) {
            Some((_, text)) => text.clone(),
            // Without what could move the cursor of the terminal.
            None => Cleaner::with(exact).clean(text).into_owned(),
        };
        match first.name {
            "text" => first_words(&title),
            _ => one_line(&title),
        }
    }
}

/// Everything in the database of `conn` that holds secrets, with `exact` among
/// them.
async fn find_secrets(conn: &Connection, exact: &ExactTexts) -> Result<Vec<Finding>> {
    let mut findings = Vec::new();
    for table in &TABLES {
        let columns = table.columns_in(conn).await?;
        let mut last = i64::MIN;
        while !columns.is_empty() {
            let rows = table.rows(conn, &columns, "id > ?1", last).await?;
            match rows.last() {
                Some(row) => last = row.id,
                None => break,
            }
            for row in rows {
                if let Some(clean) = row.clean(exact) {
                    findings.push(Finding {
                        item: (table.item)(row.id),
                        title: row.title(&clean, exact),
                        places: places(&clean),
                        secrets: clean.secrets,
                    });
                }
            }
        }
    }
    Ok(findings)
}

fn places(clean: &Clean) -> Vec<&'static str> {
    let mut places: Vec<_> = clean.texts.iter().map(|(column, _)| column.label).collect();
    places.dedup();
    places
}

/// Take the secrets out of what is in `findings`. Returns the events whose
/// vectors were removed with their old text.
async fn clean_rows(
    conn: &Connection,
    findings: &[Finding],
    exact: &ExactTexts,
) -> Result<Vec<i64>> {
    let has_vectors = table_exists(conn, "main", "event_embeddings").await?;
    let mut without_vectors = Vec::new();
    for table in &TABLES {
        let columns = table.columns_in(conn).await?;
        for id in findings.iter().filter_map(|found| table.id(found.item)) {
            let rows = table.rows(conn, &columns, "id = ?1", id).await?;
            let Some(clean) = rows.first().and_then(|row| row.clean(exact)) else {
                continue;
            };
            let embedded = |(column, _): &(&Column, _)| matches!(column.name, "title" | "summary");
            let removes_vector =
                has_vectors && table.name == "events" && clean.texts.iter().any(embedded);

            let mut set: Vec<String> = Vec::new();
            let mut values = vec![Value::from(id)];
            for (column, text) in clean.texts {
                values.push(Value::from(text));
                set.push(format!("{} = ?{}", column.name, values.len()));
            }
            if clean.looks_different && table.name == "notes" {
                // An editor that has the note open would save the old text again.
                set.push("revision = revision + 1".to_owned());
            }
            let sql = format!("UPDATE {} SET {} WHERE id = ?1", table.name, set.join(", "));
            conn.execute(&sql, values).await?;

            let vector = "DELETE FROM event_embeddings WHERE event_id = ?1";
            if removes_vector && conn.execute(vector, [id]).await? > 0 {
                without_vectors.push(id);
            }
        }
    }
    Ok(without_vectors)
}

/// Remove the triggers of the events, which keep the search index up to date.
/// Returns the SQL that makes them again.
async fn remove_triggers(conn: &Connection) -> Result<Vec<String>> {
    let all = "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'events'";
    let mut rows = conn.query(all, ()).await?;
    let mut triggers = Vec::new();
    while let Some(row) = rows.next().await? {
        triggers.push((row.get::<String>(0)?, row.get::<String>(1)?));
    }
    drop(rows);
    let mut again = Vec::new();
    for (name, sql) in triggers {
        let name = name.replace('"', "\"\"");
        conn.execute(&format!("DROP TRIGGER \"{name}\""), ())
            .await?;
        again.push(sql);
    }
    Ok(again)
}

/// Take the secrets out of the database of `conn`, in one transaction. Its file
/// still has them until it is written anew.
async fn clean_database(conn: &Connection, exact: &ExactTexts) -> Result<Scrubbed> {
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .await?;
    let result = async {
        let mut scrubbed = Scrubbed {
            cleaned: find_secrets(&tx, exact).await?,
            ..Scrubbed::default()
        };
        if !scrubbed.cleaned.is_empty() {
            // The index is rebuilt below. Until then, changes to it would only take
            // time, and fail if something is wrong with it.
            let triggers = remove_triggers(&tx).await?;
            scrubbed.without_vectors = clean_rows(&tx, &scrubbed.cleaned, exact).await?;
            for trigger in triggers {
                tx.execute(&trigger, ()).await?;
            }
        }
        if table_exists(&tx, "main", "events_fts").await? {
            tx.execute("INSERT INTO events_fts(events_fts) VALUES('rebuild')", ())
                .await?;
        }
        Ok(scrubbed)
    }
    .await;
    finish(tx, result, "scrub").await
}

/// Write the file of `conn` anew, without what was deleted or replaced in it, and
/// empty the `-wal` file beside it.
async fn compact(conn: &Connection) -> Result<()> {
    let written = conn.execute("VACUUM", ()).await;
    // Worth it in any case: `secure_delete` has overwritten what changed today.
    let emptied = empty_wal(conn).await;
    written?;
    emptied
}

/// Empty the `-wal` file beside the one of `conn`. It has the latest changes, and
/// what was there before them.
pub(crate) async fn empty_wal(conn: &Connection) -> Result<()> {
    let mut rows = conn.query("PRAGMA wal_checkpoint(TRUNCATE)", ()).await?;
    let blocked = match rows.next().await? {
        Some(row) => row.get::<i64>(0)? != 0,
        None => false,
    };
    anyhow::ensure!(!blocked, "another program is reading it");
    Ok(())
}

pub(crate) async fn set_pragma(conn: &Connection, pragma: &str) -> Result<()> {
    let mut rows = conn.query(&format!("PRAGMA {pragma}"), ()).await?;
    while rows.next().await?.is_some() {}
    Ok(())
}

/// Open a scratch file. Nothing else has it open, and it is made anew if anything
/// goes wrong, so SQLite does not need to write other files beside it.
async fn open_scratch(path: &Path) -> Result<Connection> {
    let database = libsql::Builder::new_local(path_str(path)?).build().await?;
    let conn = database.connect()?;
    for pragma in [
        "journal_mode = MEMORY",
        "synchronous = OFF",
        "secure_delete = ON",
    ] {
        set_pragma(&conn, pragma).await?;
    }
    Ok(conn)
}

/// Take the secrets out of the rows in the scratch file at `path`. Returns how
/// many held some.
pub(crate) async fn clean_scratch(path: &Path) -> Result<usize> {
    let conn = open_scratch(path).await?;
    let exact = ExactTexts::default();
    let findings = find_secrets(&conn, &exact).await?;
    if !findings.is_empty() {
        remove_triggers(&conn).await?;
        clean_rows(&conn, &findings, &exact).await?;
    }
    Ok(findings.len())
}

/// How many rows each table has.
async fn count_rows(conn: &Connection) -> Result<Vec<i64>> {
    let mut counts = Vec::new();
    for table in &TABLES {
        if table_exists(conn, "main", table.name).await? {
            let sql = format!("SELECT COUNT(*) FROM {}", table.name);
            let mut rows = conn.query(&sql, ()).await?;
            let row = rows.next().await?.context("COUNT returned no row")?;
            counts.push(row.get(0)?);
        }
    }
    Ok(counts)
}

/// Open `scratch`, which was made from the backup at `path`, if that is a backup.
async fn open_copy(scratch: &Staged, path: &Path) -> Result<Connection> {
    let conn = open_scratch(&scratch.path).await;
    let conn = conn.map_err(|e| BackupError::Invalid {
        path: path.to_owned(),
        reason: format!("{e:#}"),
    })?;
    check_source(&conn, "main", path).await?;
    Ok(conn)
}

/// How many things in the backup at `path` hold secrets.
async fn look_into(path: &Path, exact: &ExactTexts) -> Result<usize> {
    let staged = Staged::copy_of(path, folder(path))?;
    let conn = open_copy(&staged, path).await?;
    Ok(find_secrets(&conn, exact).await?.len())
}

/// Write the backup at `path` anew, without its secrets and without traces of
/// what was deleted before it was taken. Returns how many things held some.
async fn clean_copy(path: &Path, exact: &ExactTexts) -> Result<usize> {
    for suffix in ["-wal", "-journal"] {
        let beside = sidecar(path, suffix);
        anyhow::ensure!(
            !beside.exists(),
            "Another program has {} open, or did not close it: there is a file {}",
            path.display(),
            beside.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    let staged = Staged::copy_of(path, folder(path))?;
    let new = Staged::next_version_of(path);
    let (found, rows) = {
        let conn = open_copy(&staged, path).await?;
        let rows = count_rows(&conn).await?;
        let found = clean_database(&conn, exact).await?.cleaned.len();
        conn.execute("VACUUM INTO ?1", [path_str(&new.path)?])
            .await?;
        (found, rows)
    };
    {
        let conn = open_copy(&new, path).await?;
        let complete = count_rows(&conn).await? == rows;
        anyhow::ensure!(
            complete && (found == 0 || find_secrets(&conn, exact).await?.is_empty()),
            "The new version of {} is not complete",
            path.display()
        );
    }
    if !same_content(&new.path, path)? {
        put_in_place(&new.path, path).with_context(|| {
            let path = path.display();
            format!("Could not replace {path}. Maybe another program has it open")
        })?;
    }
    Ok(found)
}

/// Whether two database files are the same but for the header, in which SQLite
/// counts how often a file was written anew.
fn same_content(a: &Path, b: &Path) -> Result<bool> {
    const HEADER: SeekFrom = SeekFrom::Start(100);
    let [mut a, mut b] = [
        BufReader::new(File::open(a)?),
        BufReader::new(File::open(b)?),
    ];
    a.seek(HEADER)?;
    b.seek(HEADER)?;
    loop {
        let (next_a, next_b) = (a.fill_buf()?, b.fill_buf()?);
        let both = next_a.len().min(next_b.len());
        if both == 0 {
            return Ok(next_a.len() == next_b.len());
        }
        if next_a[..both] != next_b[..both] {
            return Ok(false);
        }
        a.consume(both);
        b.consume(both);
    }
}

/// What is wrong with the copy, for people.
fn in_words(error: anyhow::Error) -> String {
    match error.downcast_ref() {
        Some(BackupError::Invalid { path, reason }) => format!(
            "{} is not a usable traz backup ({reason}), so it was left as it is. Delete it if you \
             do not need it.",
            path.display()
        ),
        _ => format!("{error:#}"),
    }
}

/// Whether another traz seems to be writing the unfinished backup `file`.
fn is_in_work(file: &Path) -> bool {
    let changed = std::fs::metadata(file).and_then(|file| file.modified());
    // If it is not there any more, it was finished just now.
    changed.map_or(true, |at| {
        at.elapsed().unwrap_or_default() < INTERRUPTED_AFTER
    })
}

fn folder(path: &Path) -> &Path {
    path.parent().unwrap_or(Path::new("."))
}

impl Db {
    /// Everything in this memory that holds secrets: those that traz recognises,
    /// and the texts in `exact`. Changes nothing.
    pub async fn find_secrets(&self, exact: &ExactTexts) -> Result<Vec<Finding>> {
        find_secrets(&self.conn, exact).await
    }

    /// Take these secrets out of the database file; see the module docs. This
    /// cannot be undone, and takes no backup, because that would hold them again.
    pub async fn scrub(&self, exact: &ExactTexts) -> Result<Scrubbed> {
        let _write_guard = self.write_lock.lock().await;
        set_pragma(&self.conn, "secure_delete = ON").await?;
        let mut scrubbed = clean_database(&self.conn, exact).await?;
        let compacted = compact(&self.conn).await;
        scrubbed.left_in_file = compacted.err().map(|e| format!("{e:#}"));
        Ok(scrubbed)
    }

    /// The backups and safety copies of this memory, each with how many things in
    /// it hold secrets, as [`Self::find_secrets`] finds them. Changes nothing.
    pub async fn find_secrets_in_copies(&self, exact: &ExactTexts) -> Result<Vec<CopyResult>> {
        let _write_guard = self.write_lock.lock().await;
        let mut results = Vec::new();
        for copy in self.copies()? {
            let result = look_into(&copy.path, exact).await.map_err(in_words);
            results.push(CopyResult { copy, result });
        }
        Ok(results)
    }

    /// Take the secrets out of every backup and safety copy, and remove what
    /// interrupted ones left behind. Call it after [`Self::scrub`]: a copy from
    /// before that can hold some.
    pub async fn scrub_copies(&self, exact: &ExactTexts) -> Result<ScrubbedCopies> {
        let _write_guard = self.write_lock.lock().await;
        let started = Instant::now();
        let mut scrubbed = ScrubbedCopies::default();
        loop {
            // Another traz may be writing a copy of what was there before the scrub.
            // Looked for first: if it is finished meanwhile, it is in the list.
            scrubbed.unfinished = self.remove_unfinished_copies();
            for copy in self.copies()? {
                if scrubbed
                    .copies
                    .iter()
                    .any(|done| done.copy.path == copy.path)
                {
                    continue;
                }
                let result = clean_copy(&copy.path, exact).await.map_err(in_words);
                scrubbed.copies.push(CopyResult { copy, result });
            }
            let in_work = scrubbed.unfinished.iter().any(|file| is_in_work(file));
            if !in_work || started.elapsed() >= WAIT_FOR_OTHERS {
                return Ok(scrubbed);
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Remove what interrupted backups left behind. Returns the files that are too
    /// new for that.
    fn remove_unfinished_copies(&self) -> Vec<PathBuf> {
        let folders = [self.backup_dir(), self.safety_folder()];
        let folders = folders.into_iter().flatten();
        folders.flat_map(|dir| remove_unfinished(&dir)).collect()
    }

    /// The backups and safety copies, also those from before the latter were
    /// turned off.
    fn copies(&self) -> Result<Vec<Backup>> {
        let mut copies = self.backups()?;
        if let Some(dir) = self.safety_folder() {
            copies.extend(list_backups(&dir)?);
        }
        Ok(copies)
    }
}
