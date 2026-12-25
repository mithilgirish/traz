//! `traz scrub`: remove secrets that are still in the files of the memory.

use std::io::{IsTerminal, Read};
use std::path::Path;

use anyhow::{Context, Result};
use traz_core::redact::ExactTexts;
use traz_db::{BackupKind, CopyResult, Db, Finding, Item, LiveStore, Scrubbed, ScrubbedCopies};
use traz_integrations::hooks::clean_open_turns;

use crate::confirm::Confirmation;
use crate::display::{get_colors, print_info, print_success, print_warning, shorten};
use crate::safety_cmd::{amounts, count, list};

/// Most findings listed. The others are only counted.
const MAX_LISTED: usize = 20;

/// Most kinds of secrets named for one of them.
const MAX_KINDS: usize = 4;

/// What `traz scrub` was called with.
#[derive(Debug, Default)]
pub struct Options {
    /// Ask for texts to remove, too.
    pub secret: bool,
    pub dry_run: bool,
    /// What was typed behind the options. Nothing should be.
    pub typed: Vec<String>,
}

/// `traz scrub [--secret] [--dry-run] [--yes]`.
pub async fn run_scrub(db: &Db, options: Options, confirmation: Confirmation<'_>) -> Result<bool> {
    anyhow::ensure!(
        options.typed.is_empty(),
        "Do not type a secret on the command line, because your shell remembers it. \
         Run `traz scrub --secret`, and traz asks for it. Nothing was changed"
    );
    let exact = match options.secret {
        true => read_texts()?,
        false => ExactTexts::default(),
    };
    scrub(db, &exact, options.dry_run, confirmation).await
}

/// The texts for `--secret`: typed without being shown, or piped in.
fn read_texts() -> Result<ExactTexts> {
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        let typed = dialoguer::Password::new()
            .with_prompt("  Text to remove (one line, not shown while you type)")
            .allow_empty_password(true)
            .interact()?;
        return texts(&typed, false);
    }
    let mut lines = String::new();
    let read = stdin.lock().read_to_string(&mut lines);
    read.context("The text to remove is not UTF-8. Nothing was changed")?;
    texts(&lines, true)
}

/// The texts in `lines`. `numbered` says whether there can be more than one.
fn texts(lines: &str, numbered: bool) -> Result<ExactTexts> {
    let exact = ExactTexts::from_lines(lines).map_err(|e| {
        let line = match numbered {
            true => format!(" in line {}", e.line),
            false => String::new(),
        };
        anyhow::anyhow!("The text{line} {}. Nothing was changed", e.reason)
    })?;
    anyhow::ensure!(
        !exact.is_empty(),
        "No text to remove was given. Nothing was changed"
    );
    Ok(exact)
}

/// Show what holds secrets, ask, and remove them. Returns whether it went ahead.
/// It is an error if some can still be in a file afterwards.
async fn scrub(
    db: &Db,
    exact: &ExactTexts,
    dry_run: bool,
    confirmation: Confirmation<'_>,
) -> Result<bool> {
    let findings = db.find_secrets(exact).await?;
    let copies = db.find_secrets_in_copies(exact).await?;
    let data_dir = db.path().parent().unwrap_or(Path::new("."));
    let turns = clean_open_turns(data_dir, exact, false)?;
    let agents = clean_agents(db, exact, false).await;
    let held = Held::new(&findings, &copies, turns, *agents.as_ref().unwrap_or(&0));

    if held.is_empty() {
        let everywhere = looked_at(db, &copies).await?;
        print_success(&format!("No secrets found in {everywhere}."));
    }
    for line in held.lines() {
        println!("  {line}");
    }
    if let Some(missing) = not_found(exact) {
        print_warning(&missing);
    }
    if dry_run {
        let problems = copies.iter().filter_map(|copy| copy.result.as_ref().err());
        for problem in problems.chain(agents.as_ref().err()) {
            print_warning(problem);
        }
    }
    if !held.is_empty() && !confirmed(&held, dry_run, confirmation)? {
        return Ok(false);
    }
    if dry_run {
        return Ok(false);
    }

    let scrubbed = db.scrub(exact).await?;
    // Before the copies, which take longer: if something goes wrong there, the next
    // run finds nothing in the database, and would not know about these.
    renew_vectors(db, &scrubbed.without_vectors).await;
    let copies = db.scrub_copies(exact).await?;
    let mut not_done = not_done(db.path(), &scrubbed, &copies);
    let turns = clean_open_turns(data_dir, exact, true).unwrap_or_else(|e| {
        not_done.push(format!("Could not clean the turns of Claude Code: {e:#}"));
        0
    });
    let agents = clean_agents(db, exact, true).await.unwrap_or_else(|e| {
        not_done.push(e);
        0
    });

    let done = Held::new(&scrubbed.cleaned, &copies.copies, turns, agents);
    if !done.is_empty() {
        print_success(&format!("Removed them from {}.", done.places()));
        print_info(match exact.is_empty() {
            true => {
                "Now change these secrets where they are used. They were stored as plain text, \
                 and AI tools may have read them."
            }
            false => {
                "If your text is a password or a key, change it where it is used, too. It was \
                 stored as plain text, and AI tools may have read it."
            }
        });
    } else if not_done.is_empty() {
        print_info("Nothing of deleted events is left in these files either.");
    }
    for problem in &not_done {
        print_warning(problem);
    }
    anyhow::ensure!(
        not_done.is_empty(),
        "Secrets can still be in {}; see above",
        count(not_done.len() as u64, "file")
    );
    Ok(true)
}

/// How many of the coding agents in `traz agents` have secrets in what is kept of
/// them, or what is wrong. With `write`, the secrets are removed.
async fn clean_agents(db: &Db, exact: &ExactTexts, write: bool) -> Result<usize, String> {
    let Some(store) = db.config.live_db.as_ref().filter(|store| store.exists()) else {
        return Ok(0);
    };
    let cleaned = async { LiveStore::open(store).await?.scrub(exact, write).await };
    cleaned.await.map_err(|e| {
        let store = store.display();
        format!("Could not look for secrets in what `traz agents` shows ({store}): {e:#}")
    })
}

/// What can still hold secrets, one file each, and what to do about it. `path` is
/// the database.
fn not_done(path: &Path, scrubbed: &Scrubbed, copies: &ScrubbedCopies) -> Vec<String> {
    let database = scrubbed.left_in_file.iter().map(|why| {
        format!(
            "Old text can still be in {}: {why}. Close the AI tools and the traz windows that use \
             this memory, and run `traz scrub` again.",
            path.display()
        )
    });
    let copy = |copy: &CopyResult| copy.result.clone().err();
    let unfinished = copies.unfinished.iter().map(|file| {
        format!(
            "{} is of a traz that was interrupted, or is still writing it. Run `traz scrub` again \
             in an hour. If nobody needs the file by then, that removes it.",
            file.display()
        )
    });
    database
        .chain(copies.copies.iter().filter_map(copy))
        .chain(unfinished)
        .collect()
}

/// Which of the texts that the user gave are nowhere: somebody who mistyped one
/// would think that it is gone.
fn not_found(exact: &ExactTexts) -> Option<String> {
    let lines = exact.not_found();
    let which = match &lines[..] {
        [] => return None,
        [_] if exact.len() == 1 => "Your text was not found".to_owned(),
        [line] => format!("The text in line {line} was not found"),
        lines => {
            let lines: Vec<_> = lines.iter().map(usize::to_string).collect();
            format!("The texts in lines {} were not found", list(&lines))
        }
    };
    Some(format!(
        "{which}. It has to be written exactly as it is stored, with the same capital letters."
    ))
}

/// Say what removing them means, and ask. With `dry_run`, only say how to go on.
fn confirmed(held: &Held<'_>, dry_run: bool, confirmation: Confirmation<'_>) -> Result<bool> {
    if held.recognised {
        print_info(
            "traz hides them whenever it shows your memory, but they are still in its files.",
        );
    }
    if dry_run {
        print_info("Nothing was changed. `traz scrub` removes them.");
        return Ok(true);
    }
    let yes = match confirmation {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => {
            print_info(
                "Removing them writes these files anew, with [REDACTED] in their place. This \
                 cannot be undone: traz takes no backup first, because that would hold them again.",
            );
            ask("  Remove them for good?")
        }
        Confirmation::Unavailable => anyhow::bail!(
            "Refusing to remove them without confirmation: input is not a terminal. \
             Re-run with --yes to go ahead; nothing was changed"
        ),
    };
    if !yes {
        print_info("Cancelled. Nothing was changed.");
    }
    Ok(yes)
}

/// Make the vectors for semantic search of the events `ids` again, whose text has
/// lost a secret.
pub async fn renew_vectors(db: &Db, ids: &[i64]) {
    if let Some(missing) = try_to_renew_vectors(db, ids).await {
        print_warning(&missing);
    }
}

/// What to tell the user if that was not possible for all of them.
async fn try_to_renew_vectors(db: &Db, ids: &[i64]) -> Option<String> {
    if ids.is_empty() || !db.config.embeddings_enabled {
        return None;
    }
    let made = match traz_embeddings::is_embedding_model_downloaded() {
        true => db.embed_events(ids).await.map(|done| done.made),
        false => Ok(0),
    };
    let missing = ids.len() - made.unwrap_or(0).min(ids.len());
    (missing > 0).then(|| {
        format!(
            "Semantic search does not find {} without the secrets yet. \
             `traz backfill-embeddings` changes that.",
            count(missing as u64, "event")
        )
    })
}

/// What holds secrets.
struct Held<'a> {
    findings: &'a [Finding],
    /// How many backups hold some, and how many there are.
    backups: (usize, usize),
    /// The same for the safety copies.
    safety: (usize, usize),
    /// Unfinished turns of Claude Code.
    turns: usize,
    /// Coding agents in `traz agents`.
    agents: usize,
    /// Whether there is one that traz knows and hides, not only the text that the
    /// user gave.
    recognised: bool,
}

impl<'a> Held<'a> {
    fn new(findings: &'a [Finding], copies: &[CopyResult], turns: usize, agents: usize) -> Self {
        let count = |daily: bool| {
            let those = copies
                .iter()
                .filter(|copy| (copy.copy.kind == BackupKind::Daily) == daily);
            let with = |copy: &&CopyResult| matches!(copy.result, Ok(1..));
            (those.clone().filter(with).count(), those.count())
        };
        Self {
            findings,
            backups: count(false),
            safety: count(true),
            turns,
            agents,
            recognised: findings.iter().any(Finding::is_hidden),
        }
    }

    fn is_empty(&self) -> bool {
        let others = [self.backups.0, self.safety.0, self.turns, self.agents];
        self.findings.is_empty() && others == [0; 4]
    }

    /// What holds them in the memory, one per line, and then the other files.
    fn lines(&self) -> Vec<String> {
        #[allow(non_snake_case, unused_variables)]
        let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
        let mut lines = Vec::new();
        if !self.findings.is_empty() {
            let these = list(&in_words(self.findings));
            lines.push(format!("{CYAN}ℹ{RESET} Secrets are in {these}:"));
            let listed = self.findings.iter().take(MAX_LISTED);
            lines.extend(listed.map(|found| {
                let kinds: Vec<_> = found.secrets.iter().copied().take(MAX_KINDS).collect();
                let more = match found.secrets.len() - kinds.len() {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                format!(
                    "  {}  {}  {DIM}[{}{more} · {}]{RESET}",
                    found.item,
                    shorten(&found.title, 60),
                    kinds.join(", "),
                    found.places.join(", ")
                )
            }));
            if self.findings.len() > MAX_LISTED {
                lines.push(format!("  … and {} more", self.findings.len() - MAX_LISTED));
            }
        }
        let others = self.others(true);
        if !others.is_empty() {
            let also = match self.findings.is_empty() {
                true => "Secrets are",
                false => "They are also",
            };
            lines.push(format!("{CYAN}ℹ{RESET} {also} in {}.", list(&others)));
        }
        lines
    }

    /// The other files that hold some, with how many there are if `of_all`.
    fn others(&self, of_all: bool) -> Vec<String> {
        let copies = [(self.backups, "backup"), (self.safety, "safety copy")];
        let copies = copies.into_iter().filter(|((with, _), _)| *with > 0);
        let mut others: Vec<String> = copies
            .map(|((with, all), name)| match of_all && with < all {
                true => format!("{with} of {}", count(all as u64, name)),
                false => count(with as u64, name),
            })
            .collect();
        if self.turns > 0 {
            others.push(count(self.turns as u64, "unfinished Claude Code turn"));
        }
        if self.agents > 0 {
            let entries = count(self.agents as u64, "entry");
            others.push(format!("{entries} of `traz agents`"));
        }
        others
    }

    /// Everything that holds some, in words.
    fn places(&self) -> String {
        let mut places = Vec::new();
        if !self.findings.is_empty() {
            places.extend(in_words(self.findings));
        }
        places.extend(self.others(false));
        list(&places)
    }
}

/// "3 events" and "1 internal note".
fn in_words(findings: &[Finding]) -> Vec<String> {
    let [mut events, mut notes, mut prompts] = [0; 3];
    for found in findings {
        match found.item {
            Item::Event(_) => events += 1,
            Item::Note(_) => notes += 1,
            Item::Prompt(_) => prompts += 1,
        }
    }
    amounts(events, notes, prompts)
}

/// What was searched, in words.
async fn looked_at(db: &Db, copies: &[CopyResult]) -> Result<String> {
    let notes = db.count_notes().await?;
    let mut parts = amounts(
        db.count_events().await?.max(0) as u64,
        notes.open + notes.done + notes.deleted,
        db.count_prompts().await?,
    );
    let daily = |copy: &&CopyResult| copy.copy.kind == BackupKind::Daily;
    let safety = copies.iter().filter(daily).count();
    for (number, name) in [(copies.len() - safety, "backup"), (safety, "safety copy")] {
        if number > 0 {
            parts.push(count(number as u64, name));
        }
    }
    Ok(list(&parts))
}

/// For `traz init` in a project that has a memory: what to do if it still holds
/// secrets. That a memory cannot be read is up to `traz doctor`.
pub async fn hint(db: &Db) -> Option<String> {
    let findings = db.find_secrets(&ExactTexts::default()).await;
    let findings = findings.ok().filter(|findings| !findings.is_empty())?;
    Some(format!(
        "There are still secrets in the file of this memory, in {}. traz hides them when it shows \
         them, and `traz scrub` removes them.",
        list(&in_words(&findings))
    ))
}

/// The lines of `traz doctor`. Returns whether the memory holds no secrets. An error
/// means that it cannot be read, and is one of these lines.
pub async fn print_doctor_secrets(db: &Db) -> Result<bool> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = get_colors();
    let findings = db.find_secrets(&ExactTexts::default()).await;
    match &findings {
        Ok(findings) if findings.is_empty() => println!(
            "     - Stored Secrets:   {GREEN}✓ None in the memory{RESET} {DIM}(`traz scrub` also looks \
             into its backups){RESET}"
        ),
        Ok(findings) => println!(
            "     - Stored Secrets:   {YELLOW}⚠ In {}. `traz scrub` removes them{RESET}",
            list(&in_words(findings))
        ),
        Err(e) => println!(
            "     - Stored Secrets:   {MAGENTA}✗ The memory cannot be read completely: {e:#}{RESET}"
        ),
    }
    let (own, wrong) = (&db.config.secret_patterns, db.config.wrong_patterns());
    if !own.is_empty() {
        let used = own.len() - wrong.len();
        println!("     - Secret Patterns:  {used} of your own in use");
    }
    for error in wrong {
        println!("       {MAGENTA}✗ Not used: {error}{RESET}");
    }
    findings.map(|findings| findings.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use traz_core::{Event, LiveNews, LiveReport};

    const NAME: &str = "Bluewhale";

    /// A memory with a text that somebody wants out of it, in an event, a backup and
    /// a safety copy.
    async fn memory() -> (Db, tempfile::TempDir) {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("shop").join(".traz").join("traz.db");
        let mut db = Db::open(&path).await.unwrap();
        db.config.embeddings_enabled = false;
        db.config.backup_keep = 5;
        db.config.safety_copies = 3;
        db.config.safety_dir = Some(folder.path().join("safety"));
        db.config.live_db = Some(folder.path().join("live.db"));
        let title = format!("Start {NAME}");
        let event = Event::new("cli".into(), "note".into(), title, None, None, None);
        db.insert_event(&event).await.unwrap();
        db.backup().await.unwrap();
        db.save_safety_copy().await.unwrap().unwrap();
        (db, folder)
    }

    async fn title(db: &Db) -> String {
        db.get_event(1).await.unwrap().unwrap().title
    }

    fn name() -> ExactTexts {
        ExactTexts::from_lines(NAME).unwrap()
    }

    #[tokio::test]
    async fn nothing_changes_without_a_yes() {
        let (db, _folder) = memory().await;
        let before = db.find_secrets_in_copies(&name()).await.unwrap();
        let refused = scrub(&db, &name(), false, Confirmation::Unavailable).await;
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("Re-run with --yes"), "{refused}");
        let no = |question: &str| {
            assert_eq!(question, "  Remove them for good?");
            false
        };
        assert!(
            !scrub(&db, &name(), false, Confirmation::Ask(&no))
                .await
                .unwrap()
        );
        // A dry run does not ask.
        let never = |_: &str| panic!("asked");
        for confirmation in [Confirmation::Ask(&never), Confirmation::Unavailable] {
            assert!(!scrub(&db, &name(), true, confirmation).await.unwrap());
        }

        assert_eq!(title(&db).await, "Start Bluewhale");
        let after = db.find_secrets_in_copies(&name()).await.unwrap();
        for (before, after) in before.iter().zip(&after) {
            assert_eq!(before.copy, after.copy);
            assert_eq!(after.result, Ok(1));
        }
    }

    #[tokio::test]
    async fn a_yes_removes_them_everywhere() {
        let (db, _folder) = memory().await;
        let sessions = db.path().with_file_name("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        let turn = sessions.join("claude_turn_61.json");
        std::fs::write(&turn, r#"{"prompts":["Go, Bluewhale"],"files":[]}"#).unwrap();
        let store = db.config.live_db.clone().unwrap();
        let agents = LiveStore::open(&store).await.unwrap();
        let task = Some("Call Bluewhale".to_owned());
        let asked = LiveReport::new("codex", "s1", LiveNews::Asked { task });
        agents.report(&asked).await.unwrap();

        let yes = |_: &str| true;
        assert!(
            scrub(&db, &name(), false, Confirmation::Ask(&yes))
                .await
                .unwrap()
        );
        assert_eq!(title(&db).await, "Start [REDACTED]");
        for copy in db.find_secrets_in_copies(&name()).await.unwrap() {
            assert_eq!(copy.result, Ok(0), "{}", copy.copy.path.display());
        }
        assert!(
            std::fs::read_to_string(&turn)
                .unwrap()
                .contains("Go, [REDACTED]")
        );
        let agent = agents.find("codex", "s1").await.unwrap().unwrap();
        assert_eq!(agent.task.as_deref(), Some("Call [REDACTED]"));
        // Then there is nothing to ask about.
        let never = |_: &str| panic!("asked");
        for confirmation in [Confirmation::Ask(&never), Confirmation::Unavailable] {
            assert!(scrub(&db, &name(), false, confirmation).await.unwrap());
        }
    }

    #[tokio::test]
    async fn it_fails_if_something_is_left() {
        let (db, _folder) = memory().await;
        let dir = db.backup_dir().unwrap();
        std::fs::write(dir.join("manual-20261201T000000000Z.db"), "broken").unwrap();
        let error = scrub(&db, &name(), false, Confirmation::Given).await;
        let error = error.unwrap_err().to_string();
        assert_eq!(error, "Secrets can still be in 1 file; see above");
        assert_eq!(title(&db).await, "Start [REDACTED]");

        // An interrupted traz left this there a while ago.
        let unfinished = dir.join("manual-20261202T000000000Z.db.partial");
        let file = std::fs::File::create(unfinished).unwrap();
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
        file.set_modified(time).unwrap();
        drop(file);
        let error = scrub(&db, &name(), false, Confirmation::Given).await;
        let error = error.unwrap_err().to_string();
        assert_eq!(error, "Secrets can still be in 2 files; see above");

        // A file that traz cannot read there.
        std::fs::write(db.config.live_db.as_ref().unwrap(), "Bluewhale").unwrap();
        let error = scrub(&db, &name(), false, Confirmation::Given).await;
        let error = error.unwrap_err().to_string();
        assert_eq!(error, "Secrets can still be in 3 files; see above");
    }

    #[test]
    fn it_fails_if_the_old_text_is_still_in_the_file() {
        let scrubbed = Scrubbed {
            left_in_file: Some("another program is reading it".into()),
            ..Scrubbed::default()
        };
        let left = |scrubbed| not_done(Path::new("a.db"), scrubbed, &ScrubbedCopies::default());
        assert_eq!(
            left(&scrubbed),
            [
                "Old text can still be in a.db: another program is reading it. Close the AI tools \
              and the traz windows that use this memory, and run `traz scrub` again."
            ]
        );
        assert!(left(&Scrubbed::default()).is_empty());
    }

    #[test]
    fn texts_that_cannot_be_removed_are_explained() {
        let error = |lines: &str, numbered| texts(lines, numbered).unwrap_err().to_string();
        assert_eq!(texts("Bluewhale\r\n\nother one\n", true).unwrap().len(), 2);
        assert_eq!(
            error("Bluewhale\nabc", true),
            "The text in line 2 is too short: it needs at least 4 characters. Nothing was changed"
        );
        assert!(error("abc", false).starts_with("The text is too short"));
        for nothing in ["", " \r\n"] {
            assert!(error(nothing, true).starts_with("No text to remove"));
        }
    }

    #[tokio::test]
    async fn it_says_which_texts_were_not_found() {
        let (db, _folder) = memory().await;
        let which = async |lines: &str| {
            let exact = texts(lines, true).unwrap();
            let gone = scrub(&db, &exact, true, Confirmation::Unavailable).await;
            assert!(!gone.unwrap());
            not_found(&exact).map(|text| text.split_once('.').unwrap().0.to_owned())
        };
        assert_eq!(which(NAME).await, None);
        assert_eq!(which("bluewhale").await.unwrap(), "Your text was not found");
        assert_eq!(
            which("Bluewhale\n\nother").await.unwrap(),
            "The text in line 3 was not found"
        );
        assert_eq!(
            which("other\nBluewhale\nsomething\nelse").await.unwrap(),
            "The texts in lines 1, 3 and 4 were not found"
        );
        // It can also be only in a backup.
        db.delete_event(1).await.unwrap();
        assert_eq!(which(NAME).await, None);
    }

    #[tokio::test]
    async fn a_secret_on_the_command_line_is_refused() {
        let (db, _folder) = memory().await;
        for secret in [false, true] {
            let options = Options {
                secret,
                typed: vec![NAME.into()],
                ..Options::default()
            };
            let error = run_scrub(&db, options, Confirmation::Given).await;
            let error = error.unwrap_err().to_string();
            assert!(error.contains("`traz scrub --secret`"), "{error}");
            assert!(!error.contains(NAME), "{error}");
        }
        assert_eq!(title(&db).await, "Start Bluewhale");
    }

    #[tokio::test]
    async fn the_list_says_what_and_where() {
        let (db, _folder) = memory().await;
        let mut finding = db.find_secrets(&name()).await.unwrap().remove(0);
        let mut copies = db.find_secrets_in_copies(&name()).await.unwrap();
        let held = Held::new(std::slice::from_ref(&finding), &copies, 0, 0);
        assert!(!held.recognised);
        assert_eq!(
            held.lines(),
            [
                "ℹ Secrets are in 1 event:",
                "  #1  Start [REDACTED]  [your text · title]",
                "ℹ They are also in 1 backup and 1 safety copy.",
            ]
        );
        assert_eq!(held.places(), "1 event, 1 backup and 1 safety copy");

        // Many of them, and copies of which some hold none.
        copies.push(CopyResult {
            result: Ok(0),
            ..copies[0].clone()
        });
        copies.push(CopyResult {
            result: Err("broken".into()),
            ..copies[1].clone()
        });
        finding.secrets = BTreeSet::from(["AWS key", "key", "password", "secret", "token", "z"]);
        finding.title = "long ".repeat(50);
        let mut findings = vec![finding.clone(); 21];
        finding.item = Item::Prompt(7);
        findings.push(finding);
        let held = Held::new(&findings, &copies, 2, 3);
        assert!(held.recognised);
        let lines = held.lines();
        assert_eq!(lines.len(), 1 + 20 + 1 + 1);
        assert_eq!(lines[0], "ℹ Secrets are in 21 events and 1 saved prompt:");
        assert!(
            lines[1].contains("… ") || lines[1].contains("…  ["),
            "{}",
            lines[1]
        );
        assert!(lines[1].len() < 130, "{}", lines[1]);
        assert!(
            lines[1].ends_with("[AWS key, key, password, secret and 2 more · title]"),
            "{}",
            lines[1]
        );
        assert_eq!(lines[21], "  … and 2 more");
        assert_eq!(
            lines[22],
            "ℹ They are also in 1 of 2 backups, 1 of 2 safety copies, 2 unfinished Claude Code \
             turns and 3 entries of `traz agents`."
        );

        assert_eq!(
            held.places(),
            "21 events, 1 saved prompt, 1 backup, 1 safety copy, 2 unfinished Claude Code turns \
             and 3 entries of `traz agents`"
        );

        let nothing = Held::new(&[], &[], 0, 0);
        assert!(nothing.is_empty() && nothing.lines().is_empty());
        let agent_only = Held::new(&[], &[], 0, 1);
        assert!(!agent_only.is_empty());
        assert_eq!(
            agent_only.lines(),
            ["ℹ Secrets are in 1 entry of `traz agents`."]
        );
        let copies_only = Held::new(&[], &copies, 0, 0);
        assert!(!copies_only.is_empty());
        assert!(copies_only.lines()[0].starts_with("ℹ Secrets are in 1 of 2 backups"));
    }

    /// Change `old` in the file of the memory, and open it again.
    async fn change_file(db: Db, change: impl Fn(&mut Vec<u8>)) -> Db {
        let path = db.path().to_path_buf();
        // Everything is in the one file then.
        db.scrub(&ExactTexts::default()).await.unwrap();
        drop(db);
        let mut file = std::fs::read(&path).unwrap();
        change(&mut file);
        std::fs::write(&path, file).unwrap();
        Db::open(&path).await.unwrap()
    }

    fn place_of(text: &str, file: &[u8]) -> usize {
        let mut places = file.windows(text.len());
        places.position(|part| part == text.as_bytes()).unwrap()
    }

    #[tokio::test]
    async fn init_and_doctor_know_about_old_secrets() {
        let (db, _folder) = memory().await;
        assert_eq!(hint(&db).await, None);
        assert!(print_doctor_secrets(&db).await.unwrap());

        // Stored before traz knew this kind of secret.
        let stand_in = "word ".repeat(8);
        let event = |text: &str| Event {
            summary: Some(text.to_owned()),
            ..Event::new("cli".into(), "note".into(), "Key".into(), None, None, None)
        };
        db.insert_event(&event(&stand_in)).await.unwrap();
        let key = format!("ghp_{}", "aB3dE6gH9".repeat(4));
        let db = change_file(db, |file| {
            let at = place_of(&stand_in, file);
            file[at..at + key.len()].copy_from_slice(key.as_bytes());
        })
        .await;
        let hint = hint(&db).await.unwrap();
        assert!(
            hint.contains("in 1 event.") && hint.contains("`traz scrub`"),
            "{hint}"
        );
        assert!(!print_doctor_secrets(&db).await.unwrap());
    }

    #[tokio::test]
    async fn a_damaged_memory_does_not_stop_init_or_doctor() {
        let (db, _folder) = memory().await;
        let long = "many words ".repeat(5_000);
        let event = Event {
            diff: Some(format!("{long} the end of it")),
            ..Event::new("cli".into(), "note".into(), "Long".into(), None, None, None)
        };
        db.insert_event(&event).await.unwrap();
        let db = change_file(db, |file| {
            let page = usize::from(u16::from_be_bytes([file[16], file[17]]));
            let at = place_of("the end of it", file) / page * page;
            // Other pages can lie between those with this text. The first of
            // them also holds the rest of the event.
            let has_text = |start: &usize| {
                let mut words = file[*start..start + page].windows(10);
                words.any(|part| part == b"many words")
            };
            let pages: Vec<usize> = (page..at).step_by(page).filter(has_text).collect();
            for start in &pages[pages.len() / 2..] {
                file[*start..start + page].fill(0xff);
            }
        })
        .await;
        // It opens, and only reading everything fails.
        assert_eq!(hint(&db).await, None);
        assert!(print_doctor_secrets(&db).await.is_err());
    }
}
