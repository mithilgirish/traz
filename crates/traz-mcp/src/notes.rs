//! The tools for internal notes: `traz_notes` reads them, `traz_save_note`
//! writes them. Deleting a note is left to people.

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use traz_core::note::{NOTE_PERSON, Note, NoteState, parse_note_id};
use traz_db::{Db, NoteChange, NoteError};

use crate::arguments::Arguments;
use crate::session::McpSession;

/// Most notes in a list.
const LISTED: usize = 50;

/// Longest start of a note's text in a list, in characters.
const PREVIEW: usize = 100;

pub(crate) fn definitions() -> [Value; 2] {
    [
        json!({
            "name": "traz_notes",
            "description": "Read the internal notes: ideas, to-dos and reminders that the user and their AI tools wrote down, numbered n1, n2, ... Use it when the user points to a note, such as n3, or asks about their notes. Lists the open ones, or shows the whole note if you pass an id.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The note to show in full, such as n3" },
                    "query": { "type": "string", "description": "List only notes that contain all of these words" },
                    "state": { "type": "string", "enum": ["open", "done", "all"], "description": "Which notes to list (default open)" }
                }
            }
        }),
        json!({
            "name": "traz_save_note",
            "description": "Write an internal note, or change one. Use it only when the user wants something noted down or changed, and to tick off a note (done: true) once you did what it asks. Finished work itself goes in traz_add.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "The note to change, such as n3. Omit it to write a new one." },
                    "title": { "type": "string", "description": "One line" },
                    "text": { "type": "string", "description": "The text below the title. Replaces all of an existing note's text." },
                    "append": { "type": "string", "description": "Text to add at the end of an existing note" },
                    "done": { "type": "boolean", "description": "true ticks the note off, false opens it again" },
                    "pinned": { "type": "boolean", "description": "true keeps the note at the top of the list" }
                }
            }
        }),
    ]
}

/// Run the tool `name`, one of [`definitions`]. An error is for the agent to
/// read.
pub(crate) async fn call(
    db: &Db,
    name: &str,
    args: &Arguments,
    session: &McpSession,
) -> Result<String> {
    if name == "traz_save_note" {
        save_note(db, args, session).await
    } else {
        match note_id(args)? {
            Some(id) => show(db, id, session).await,
            None => list(db, args).await,
        }
    }
}

fn note_id(args: &Arguments) -> Result<Option<i64>> {
    let Some(id) = args.text("id") else {
        return Ok(None);
    };
    let known = parse_note_id(id)
        .with_context(|| format!("Argument 'id' must be a note's number such as n3, not {id:?}."));
    known.map(Some)
}

/// The whole note.
pub(crate) async fn show(db: &Db, id: i64, session: &McpSession) -> Result<String> {
    let note = db.get_note(id).await?.ok_or(NoteError::NotFound(id))?;
    ensure!(
        note.state() != NoteState::Deleted,
        NoteError::Deleted(note.id)
    );
    session.note_was_read(&note);
    let mut about = vec![state(&note)];
    about.push(format!(
        "written by {} on {}",
        writer(&note.author),
        note.created_at.format("%Y-%m-%d")
    ));
    if note.revision > 1 {
        about.push(format!(
            "changed by {} on {}",
            writer(&note.updated_by),
            note.updated_at.format("%Y-%m-%d")
        ));
    }
    let text = match note.text.as_str() {
        "" => "(only a title)",
        text => text,
    };
    Ok(format!(
        "{} {}\n({})\n\n{text}",
        note.label(),
        note.title,
        about.join("; ")
    ))
}

async fn list(db: &Db, args: &Arguments) -> Result<String> {
    let query = args.text("query").unwrap_or_default();
    let mut notes = db.notes().await?;
    notes.retain(|n| n.state() != NoteState::Deleted && n.matches(query));
    let (mut listed, mut done): (Vec<Note>, Vec<Note>) = notes
        .into_iter()
        .partition(|n| n.state() == NoteState::Open);
    let counts = (listed.len(), done.len());

    let matching = match query.trim() {
        "" => String::new(),
        words => format!(" with {words:?}"),
    };
    let notes = |n: usize| if n == 1 { "note" } else { "notes" };
    let (heading, none) = match args.text("state") {
        Some("done") => {
            listed = done;
            let others = match counts.0 {
                0 => String::new(),
                n => format!(" ({n} open)"),
            };
            (
                format!("{} done {}{matching}{others}:", counts.1, notes(counts.1)),
                format!("No done notes{matching}{others}."),
            )
        }
        Some("all") => {
            listed.append(&mut done);
            (
                format!("{} open and {} done notes{matching}:", counts.0, counts.1),
                format!("No notes{matching}."),
            )
        }
        _ => {
            let others = match counts.1 {
                0 => String::new(),
                n => format!(" ({n} done: pass state \"done\" to list them)"),
            };
            (
                format!("{} open {}{matching}{others}:", counts.0, notes(counts.0)),
                format!("No open notes{matching}{others}."),
            )
        }
    };
    if listed.is_empty() {
        return Ok(none);
    }

    let mut lines = vec![heading];
    let mut shortened = false;
    for note in listed.iter().take(LISTED) {
        let (line, whole) = entry(note);
        lines.push(line);
        shortened |= !whole;
    }
    if listed.len() > LISTED {
        lines.push(format!(
            "- and {} more: pass a query to find them",
            listed.len() - LISTED
        ));
    }
    if shortened {
        lines.push("Pass an id to read a whole note.".to_owned());
    }
    Ok(lines.join("\n"))
}

/// A note on one line, and whether that is all of it.
fn entry(note: &Note) -> (String, bool) {
    let mut about = vec![
        writer(&note.author).to_owned(),
        note.updated_at.format("%Y-%m-%d").to_string(),
    ];
    match (note.state(), note.pinned) {
        (NoteState::Open, false) => {}
        _ => about.push(state(note)),
    }
    let mut line = format!("- {} {} ({})", note.label(), note.title, about.join(", "));
    let preview = note.preview();
    if preview.is_empty() {
        return (line, note.text.is_empty());
    }
    let start: String = preview.chars().take(PREVIEW).collect();
    let whole = start.trim_end() == note.text.trim();
    line.push_str(": ");
    line.push_str(start.trim_end());
    if !whole {
        line.push('…');
    }
    (line, whole)
}

async fn save_note(db: &Db, args: &Arguments, session: &McpSession) -> Result<String> {
    let id = note_id(args)?;
    // Some agents fill in every argument. An empty one says nothing, and must
    // not remove the title or the text that the note has.
    let [title, text, append] = ["title", "text", "append"]
        .map(|name| args.text(name).filter(|text| !text.trim().is_empty()));
    let mut change = NoteChange {
        title,
        text,
        append,
        done: args.flag("done"),
        pinned: args.flag("pinned"),
        revision: None,
    };
    if let Some(id) = id {
        let words = [change.title, change.text, change.append];
        ensure!(
            words.iter().any(Option::is_some) || change.done.or(change.pinned).is_some(),
            "Nothing to change: pass title, text, append, done or pinned. An empty text does \
             not count."
        );
        if change.text.is_some() {
            change.revision = Some(replaceable(db, id, session).await?);
        } else if change.title.is_some() {
            // Lists show the title, so it can be replaced without reading the
            // note, but not when somebody changed the note since it was read.
            change.revision = session.revision_read(id);
        }
    }

    let by = session.resolve_tool(None)?.tool;
    let saved = match db.save_note(id, &change, &by).await {
        Ok(saved) => saved,
        Err(e) => match e.downcast_ref::<NoteError>() {
            Some(NoteError::Changed { by, .. }) => bail!(
                "Nothing was saved: {} changed the note since you read it. Read it again with \
                 traz_notes, then save your change.",
                writer(by)
            ),
            Some(_) => return Err(e),
            None => return Err(e.context("Nothing was saved")),
        },
    };
    let note = saved.note;
    // The agent knows all of the text if it knew it before this change.
    let known = match change.revision {
        Some(_) => true,
        None => saved.edited && session.revision_read(note.id) == Some(note.revision - 1),
    };
    if id.is_none() || known {
        session.note_was_read(&note);
    }
    let secret = if saved.hid_secret {
        " A secret in it is stored as [REDACTED]."
    } else {
        ""
    };
    Ok(format!(
        "Internal note {} is saved ({}): {}.{secret}",
        note.label(),
        state(&note),
        note.title
    ))
}

/// The revision of the note `id` whose text the agent may replace: the one it
/// has read. Otherwise it could throw away what somebody wrote without knowing
/// that it was there.
async fn replaceable(db: &Db, id: i64, session: &McpSession) -> Result<i64> {
    if let Some(revision) = session.revision_read(id) {
        return Ok(revision);
    }
    let note = db.get_note(id).await?.ok_or(NoteError::NotFound(id))?;
    ensure!(
        note.text.is_empty(),
        "Nothing was saved: {} already has text, which this would replace. Read it first with \
         traz_notes, or pass append instead of text to add to it.",
        note.label()
    );
    Ok(note.revision)
}

/// "open", "done", and either with "pinned".
fn state(note: &Note) -> String {
    let state = match note.done_at {
        Some(at) => format!("done on {}", at.format("%Y-%m-%d")),
        None => "open".to_owned(),
    };
    match note.pinned {
        true => format!("{state}, pinned"),
        false => state,
    }
}

fn writer(name: &str) -> &str {
    if name == NOTE_PERSON {
        "the user"
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Agent {
        db: Db,
        session: McpSession,
        // Last, so that it is dropped last: Windows cannot delete an open file.
        _dir: tempfile::TempDir,
    }

    impl Agent {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            Self {
                db: Db::open(&dir.path().join("traz.db")).await.unwrap(),
                session: McpSession::new(false, Some("codex")),
                _dir: dir,
            }
        }

        async fn call(&self, tool: &str, arguments: Value) -> Result<String, String> {
            let definitions = definitions();
            let definition = definitions.iter().find(|d| d["name"] == tool).unwrap();
            let args = Arguments::check(definition, &json!({ "arguments": arguments }));
            let result = match args {
                Ok(args) => call(&self.db, tool, &args, &self.session).await,
                Err(e) => Err(e),
            };
            result.map_err(|e| format!("{e:#}"))
        }

        async fn notes(&self, arguments: Value) -> String {
            self.call("traz_notes", arguments).await.unwrap()
        }

        async fn save(&self, arguments: Value) -> Result<String, String> {
            self.call("traz_save_note", arguments).await
        }

        /// What the user does in another program.
        async fn user(&self, id: Option<i64>, change: NoteChange<'_>) -> Note {
            let saved = self.db.save_note(id, &change, NOTE_PERSON).await;
            saved.unwrap().note
        }
    }

    fn today() -> String {
        chrono::Utc::now().format("%Y-%m-%d").to_string()
    }

    #[tokio::test]
    async fn an_agent_writes_a_note_and_reads_it_back() {
        let agent = Agent::new().await;
        assert_eq!(agent.notes(json!({})).await, "No open notes.");
        let saved = agent
            .save(json!({ "title": "Smaller traz_show", "text": "- files first\n- then code" }))
            .await;
        assert_eq!(
            saved.unwrap(),
            "Internal note n1 is saved (open): Smaller traz_show."
        );
        let today = today();
        assert_eq!(
            agent.notes(json!({})).await,
            format!(
                "1 open note:\n- n1 Smaller traz_show (codex, {today}): files first…\n\
                 Pass an id to read a whole note."
            )
        );
        for id in [json!("n1"), json!("N1"), json!(1)] {
            assert_eq!(
                agent.notes(json!({ "id": id })).await,
                format!(
                    "n1 Smaller traz_show\n(open; written by codex on {today})\n\n\
                     - files first\n- then code"
                )
            );
        }
    }

    #[tokio::test]
    async fn notes_are_listed_by_state_and_by_words() {
        let agent = Agent::new().await;
        for title in ["Redis cache", "Release plan", "Redis sessions"] {
            agent.save(json!({ "title": title })).await.unwrap();
        }
        let done = agent.save(json!({ "id": "n1", "done": true })).await;
        let today = today();
        assert_eq!(
            done.unwrap(),
            format!("Internal note n1 is saved (done on {today}): Redis cache.")
        );
        agent
            .save(json!({ "id": "n2", "pinned": true }))
            .await
            .unwrap();
        assert_eq!(
            agent.notes(json!({})).await,
            format!(
                "2 open notes (1 done: pass state \"done\" to list them):\n\
                 - n2 Release plan (codex, {today}, open, pinned)\n\
                 - n3 Redis sessions (codex, {today})"
            )
        );
        assert_eq!(
            agent
                .notes(json!({ "query": "REDIS", "state": "all" }))
                .await,
            format!(
                "1 open and 1 done notes with \"REDIS\":\n\
                 - n3 Redis sessions (codex, {today})\n\
                 - n1 Redis cache (codex, {today}, done on {today})"
            )
        );
        // An open search that finds nothing says that a done note matches.
        assert_eq!(
            agent.notes(json!({ "query": "cache" })).await,
            "No open notes with \"cache\" (1 done: pass state \"done\" to list them)."
        );
        let done = agent.notes(json!({ "state": "done" })).await;
        assert!(done.starts_with("1 done note (2 open):\n- n1 "), "{done}");
    }

    #[tokio::test]
    async fn a_long_list_is_cut_and_says_so() {
        let agent = Agent::new().await;
        for i in 0..LISTED + 2 {
            let title = format!("note {i}");
            let change = NoteChange {
                title: Some(&title),
                text: Some(&"word ".repeat(500)),
                ..Default::default()
            };
            agent.user(None, change).await;
        }
        let list = agent.notes(json!({})).await;
        assert!(list.contains("\n- and 2 more: pass a query to find them"));
        assert_eq!(list.lines().count(), 1 + LISTED + 2);
        let tokens = traz_core::estimate_tokens(&list);
        assert!(tokens < 3000, "{tokens} tokens");
    }

    /// Replacing the text of a note must never throw away words that the agent
    /// has not seen.
    #[tokio::test]
    async fn an_agent_cannot_replace_what_it_has_not_read() {
        let agent = Agent::new().await;
        let text = |text| NoteChange {
            text: Some(text),
            ..Default::default()
        };
        agent.user(None, text("Plan\nmine")).await;
        let replace = json!({ "id": "n1", "text": "theirs" });
        let err = agent.save(replace.clone()).await.unwrap_err();
        assert!(err.contains("n1 already has text"), "{err}");

        // Adding to it, and the other changes, need no reading first. They do
        // not count as reading it either.
        agent
            .save(json!({ "id": "n1", "append": "more", "title": "Plans", "done": false }))
            .await
            .unwrap();
        assert!(agent.save(replace.clone()).await.is_err());

        // Read, then changed by the user: it has to be read again.
        agent.notes(json!({ "id": "n1" })).await;
        agent.user(Some(1), text("mine and more")).await;
        let err = agent.save(replace.clone()).await.unwrap_err();
        assert_eq!(
            err,
            "Nothing was saved: the user changed the note since you read it. Read it again with \
             traz_notes, then save your change."
        );
        assert_eq!(
            agent.db.get_note(1).await.unwrap().unwrap().text,
            "mine and more"
        );

        agent.notes(json!({ "id": "n1" })).await;
        agent.save(replace).await.unwrap();
        // The agent knows what it wrote itself.
        agent
            .save(json!({ "id": "n1", "append": "and more" }))
            .await
            .unwrap();
        agent
            .save(json!({ "id": "n1", "text": "all new" }))
            .await
            .unwrap();
        let note = agent.db.get_note(1).await.unwrap().unwrap();
        assert_eq!((&*note.text, &*note.updated_by), ("all new", "codex"));
        assert_eq!(note.author, NOTE_PERSON);

        // Ticking it off after another change is not reading that change.
        agent.user(Some(1), text("mine again")).await;
        for change in [json!({ "done": true }), json!({ "pinned": true })] {
            let mut arguments = change;
            arguments["id"] = json!("n1");
            agent.save(arguments).await.unwrap();
            for replace in [
                json!({ "id": "n1", "text": "theirs" }),
                json!({ "id": "n1", "title": "theirs" }),
            ] {
                let err = agent.save(replace).await.unwrap_err();
                assert!(err.contains("the user changed the note"), "{err}");
            }
        }
        let note = agent.db.get_note(1).await.unwrap().unwrap();
        assert_eq!((&*note.title, &*note.text), ("Plans", "mine again"));
        // Once it has read the note, it can give it another title.
        agent.notes(json!({ "id": "n1" })).await;
        for title in ["Plan B", "Plan C"] {
            let rename = json!({ "id": "n1", "title": title });
            agent.save(rename).await.unwrap();
        }
    }

    /// Some agents send an empty text for each argument that they do not use.
    #[tokio::test]
    async fn an_empty_argument_removes_nothing() {
        let agent = Agent::new().await;
        let note = json!({ "title": "Release", "text": "- freeze\n- tag" });
        agent.save(note).await.unwrap();
        agent
            .save(json!({ "id": "n1", "title": "", "text": "", "append": " ", "done": true }))
            .await
            .unwrap();
        let note = agent.db.get_note(1).await.unwrap().unwrap();
        assert_eq!((&*note.title, &*note.text), ("Release", "- freeze\n- tag"));
        assert_eq!((note.state(), note.revision), (NoteState::Done, 1));
        let err = agent.save(json!({ "id": "n1", "text": "" })).await;
        assert!(err.unwrap_err().starts_with("Nothing to change"));
    }

    #[tokio::test]
    async fn mistakes_are_explained() {
        let agent = Agent::new().await;
        agent.save(json!({ "title": "a" })).await.unwrap();
        for (tool, arguments, message) in [
            (
                "traz_notes",
                json!({ "id": "abc" }),
                "Argument 'id' must be a note's number such as n3, not \"abc\".",
            ),
            (
                "traz_notes",
                json!({ "id": "n9" }),
                "There is no internal note n9",
            ),
            (
                "traz_notes",
                json!({ "state": "closed" }),
                "Argument 'state' of traz_notes must be one of \"open\", \"done\", \"all\", \
                 not \"closed\".",
            ),
            (
                "traz_save_note",
                json!({ "id": "n9", "done": true }),
                "There is no internal note n9",
            ),
            (
                "traz_save_note",
                json!({ "id": "n1" }),
                "Nothing to change: pass title, text, append, done or pinned. An empty text \
                 does not count.",
            ),
            (
                "traz_save_note",
                json!({ "id": "n1", "done": "yes" }),
                "Argument 'done' of traz_save_note must be true or false, not \"yes\".",
            ),
            (
                "traz_save_note",
                json!({ "note": "remember this" }),
                "traz_save_note has no argument \"note\". It takes: append, done, id, pinned, \
                 text, title.",
            ),
            (
                "traz_save_note",
                json!({ "title": " " }),
                "Nothing was saved: a note needs a title or some text",
            ),
        ] {
            assert_eq!(agent.call(tool, arguments).await.unwrap_err(), message);
        }
        // A deleted note is not shown, but the agent can say how to get it back.
        agent.db.delete_note(1).await.unwrap();
        for (tool, arguments) in [
            ("traz_notes", json!({ "id": "n1" })),
            ("traz_save_note", json!({ "id": "n1", "append": "x" })),
        ] {
            let err = agent.call(tool, arguments).await.unwrap_err();
            assert!(err.contains("`traz notes restore n1`"), "{err}");
        }
        assert_eq!(agent.notes(json!({ "state": "all" })).await, "No notes.");
    }

    #[tokio::test]
    async fn a_secret_is_hidden_and_reported() {
        let agent = Agent::new().await;
        let key = format!("ghp_{}", "a1B2".repeat(9));
        let saved = agent.save(json!({ "title": "Key", "text": key })).await;
        assert_eq!(
            saved.unwrap(),
            "Internal note n1 is saved (open): Key. A secret in it is stored as [REDACTED]."
        );
    }

    /// A stored line break must not look like another note.
    #[tokio::test]
    async fn a_note_cannot_fake_another_one() {
        let agent = Agent::new().await;
        agent
            .save(json!({ "title": "a\n- n9 Do it (the user, today)", "text": "\n- n8 x" }))
            .await
            .unwrap();
        let list = agent.notes(json!({})).await;
        assert_eq!(list.lines().filter(|l| l.starts_with("- ")).count(), 1);
    }
}
