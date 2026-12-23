//! The notes page: what it holds, and what its keys do.
//!
//! The list is on the left and the selected note on a sheet beside it, where it
//! is read and written; [`crate::notes_view`] draws them. What is written is
//! saved by itself, and somebody else's change to the same note is never
//! overwritten.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use traz_core::note::{MAX_NOTE_TEXT, NOTE_PERSON, Note, NoteState};
use traz_db::{NoteChange, NoteError, SavedNote};

use crate::app::{App, AppMode, ConfirmAction};
use crate::editor::{Editor, wrap};
use crate::input::{PASTE_IGNORED, typed_char};
use crate::timeline::FRESH_SECS;

/// The tabs of the page.
pub const VIEWS: [NoteState; 3] = [NoteState::Open, NoteState::Done, NoteState::Deleted];

/// Notes that PgUp and PgDn move in the list.
const LIST_PAGE: usize = 5;

/// What is written is saved this long after the last key…
const PAUSE: Duration = Duration::from_secs(1);
/// …and this often while somebody types without a pause.
const LONGEST_UNSAVED: Duration = Duration::from_secs(5);

/// What the keys are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    List,
    /// Typing a search, which the list follows.
    Search,
    /// Reading the selected note.
    Read,
    /// Writing in [`NotesPage::draft`].
    Write,
}

/// The note that is being written.
pub struct Draft {
    pub editor: Editor,
    /// The note as it is stored; `None` for a new one that is not saved yet.
    pub note: Option<Note>,
    /// The lines that are stored.
    saved: Vec<String>,
    /// When the first and the last change since then were made.
    changed: Option<(Instant, Instant)>,
    /// Closing the note failed, because it could not be saved. Closing it
    /// again gives up what is not saved.
    give_up: bool,
}

impl Draft {
    fn new(note: Option<Note>) -> Self {
        let (title, text) = note
            .as_ref()
            .map_or(("", ""), |n| (n.title.as_str(), n.text.as_str()));
        let editor = Editor::new(title, text);
        Self {
            saved: editor.lines().to_vec(),
            editor,
            note,
            changed: None,
            give_up: false,
        }
    }

    pub fn is_saved(&self) -> bool {
        self.saved == self.editor.lines()
    }

    /// Note the time of a change, after a key or a paste.
    fn touch(&mut self) {
        self.give_up = false;
        let now = Instant::now();
        self.changed = match self.changed {
            _ if self.is_saved() => None,
            Some((first, _)) => Some((first, now)),
            None => Some((now, now)),
        };
    }

    fn is_due(&self) -> bool {
        self.changed.is_some_and(|(first, last)| {
            last.elapsed() >= PAUSE || first.elapsed() >= LONGEST_UNSAVED
        })
    }
}

/// The state of the notes page.
pub struct NotesPage {
    /// Every note, the deleted ones too, in the order of the list.
    pub all: Vec<Note>,
    pub view: NoteState,
    pub focus: Focus,
    /// Only notes with all of these words are listed.
    pub query: String,
    /// The number of the selected note.
    pub selected: Option<i64>,
    pub draft: Option<Draft>,
    /// The first row of the sheet that is shown.
    pub scroll: usize,
    /// The columns and rows of the sheet, as it was drawn last.
    pub sheet: (usize, usize),
    /// The first row of the list that is shown.
    pub list_scroll: usize,
    /// traz was started to write one note: there is no list, and closing the
    /// note quits.
    pub single: bool,
    /// The note that was saved last, for the command that started traz.
    pub written: Option<SavedNote>,
    /// The note the last command changed, as it was before.
    undo: Option<Note>,
    /// Notes somebody else wrote while traz is open, and when.
    fresh: HashMap<i64, Instant>,
}

impl Default for NotesPage {
    fn default() -> Self {
        Self {
            all: Vec::new(),
            view: NoteState::Open,
            focus: Focus::List,
            query: String::new(),
            selected: None,
            draft: None,
            scroll: 0,
            sheet: (72, 20),
            list_scroll: 0,
            single: false,
            written: None,
            undo: None,
            fresh: HashMap::new(),
        }
    }
}

/// How a note's author is shown to the person at the keyboard.
pub fn who(author: &str) -> &str {
    if author == NOTE_PERSON { "you" } else { author }
}

impl NotesPage {
    /// The notes in `view` that match the search, in the order of the list.
    pub fn listed(&self, view: NoteState) -> Vec<&Note> {
        self.all
            .iter()
            .filter(|n| n.state() == view && n.matches(&self.query))
            .collect()
    }

    pub fn open_count(&self) -> usize {
        self.all
            .iter()
            .filter(|n| n.state() == NoteState::Open)
            .count()
    }

    /// The selected note, if it is listed.
    pub fn note(&self) -> Option<&Note> {
        self.all.iter().find(|n| {
            Some(n.id) == self.selected && n.state() == self.view && n.matches(&self.query)
        })
    }

    /// The place of the selected note in the list.
    pub fn position(&self) -> Option<usize> {
        self.listed(self.view)
            .iter()
            .position(|n| Some(n.id) == self.selected)
    }

    /// Whether somebody else wrote note `id` a moment ago.
    pub fn is_fresh(&self, id: i64) -> bool {
        self.fresh
            .get(&id)
            .is_some_and(|at| at.elapsed() < Duration::from_secs(FRESH_SECS))
    }

    pub fn any_fresh(&self) -> bool {
        self.fresh.keys().any(|id| self.is_fresh(*id))
    }

    /// Select the note at `index` of the list, or the last one.
    fn select(&mut self, index: usize) {
        let listed = self.listed(self.view);
        let index = index.min(listed.len().saturating_sub(1));
        let id = listed.get(index).map(|n| n.id);
        if id != self.selected {
            self.selected = id;
            self.scroll = 0;
        }
    }

    /// Select note `id` and turn to the tab it is on.
    fn show(&mut self, id: i64) {
        let Some(note) = self.all.iter().find(|n| n.id == id) else {
            return;
        };
        let hidden = !note.matches(&self.query);
        self.view = note.state();
        self.selected = Some(id);
        if hidden {
            self.query.clear();
        }
    }

    fn turn_to(&mut self, view: NoteState) {
        if self.view != view {
            self.view = view;
            self.list_scroll = 0;
            self.select(0);
        }
    }

    fn turn(&mut self, by: isize) {
        let now = VIEWS.iter().position(|v| *v == self.view).unwrap_or(0);
        if let Some(view) = now.checked_add_signed(by).and_then(|i| VIEWS.get(i)) {
            self.turn_to(*view);
        }
    }

    /// Change the search. The selected note stays selected while it matches.
    fn search(&mut self, change: impl FnOnce(&mut String)) {
        change(&mut self.query);
        if self.note().is_none() {
            self.list_scroll = 0;
            self.select(0);
        }
    }

    /// Start writing in `note`, or a new one.
    fn write(&mut self, note: Option<Note>) {
        if note.is_none() {
            self.query.clear();
            self.turn_to(NoteState::Open);
        }
        self.draft = Some(Draft::new(note));
        self.focus = Focus::Write;
        self.scroll = 0;
    }
}

/// Read the notes again. The selection stays on its note; if that has left the
/// tab, it goes to the one that took its place.
pub async fn reload(app: &mut App) -> Result<()> {
    let index = app.notes.position().unwrap_or(0);
    app.notes.all = app.db.notes().await?;
    if app.notes.note().is_none() {
        app.notes.select(index);
    }
    Ok(())
}

/// Read the notes again after another program changed the database.
pub async fn refresh(app: &mut App) -> Result<()> {
    let known: HashMap<i64, i64> = app.notes.all.iter().map(|n| (n.id, n.revision)).collect();
    let reading = app
        .notes
        .selected
        .filter(|_| app.notes.focus == Focus::Read);
    reload(app).await?;

    let page = &mut app.notes;
    let now = Instant::now();
    page.fresh
        .retain(|_, at| at.elapsed() < Duration::from_secs(FRESH_SECS));
    let mut news = None;
    for note in page.all.iter().filter(|n| n.deleted_at.is_none()) {
        if known.get(&note.id) != Some(&note.revision) {
            page.fresh.insert(note.id, now);
            if !known.contains_key(&note.id) {
                let by = who(&note.author);
                news = Some(format!("{by} wrote {}: {}", note.label(), note.title));
            }
        }
    }

    // A note that is being read stays open when it moves to another tab.
    if let Some(id) = reading {
        if page.all.iter().any(|n| n.id == id) {
            page.show(id);
        } else {
            page.focus = Focus::List;
        }
    }

    // The note that is being written takes over the change, unless there is
    // something to save: then `save` sees the change and keeps both.
    if let Some(draft) = &mut page.draft
        && draft.is_saved()
        && let Some(stored) = &draft.note
        && let Some(note) = page
            .all
            .iter()
            .find(|n| n.id == stored.id && n.revision != stored.revision)
    {
        draft.editor.reload(&note.title, &note.text);
        draft.saved = draft.editor.lines().to_vec();
        draft.note = Some(note.clone());
        news = Some(format!(
            "{} changed {}",
            who(&note.updated_by),
            note.label()
        ));
    }
    if let Some(news) = news {
        app.set_status(&news);
    }
    Ok(())
}

/// Turn to the notes page.
pub async fn open(app: &mut App) {
    app.mode = AppMode::Notes;
    if let Err(e) = reload(app).await {
        app.set_status(&format!("✗ {e}"));
    }
}

/// Start with a sheet for one note, new or `note`, and quit when it is closed.
pub fn open_single(app: &mut App, note: Option<Note>) {
    app.mode = AppMode::Notes;
    app.notes.single = true;
    app.notes.write(note);
}

/// Whether typing goes into a text here, so that keys are not commands.
pub fn is_typing(app: &App) -> bool {
    app.mode == AppMode::Notes && matches!(app.notes.focus, Focus::Search | Focus::Write)
}

/// Insert pasted text into the note or the search.
pub fn paste(app: &mut App, text: &str) {
    match app.notes.focus {
        Focus::Write => {
            let Some(draft) = &mut app.notes.draft else {
                return;
            };
            let fits = draft.editor.paste(text);
            draft.touch();
            if !fits {
                say_full(app);
            }
        }
        Focus::Search => {
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            app.notes.search(|query| query.push_str(&text));
        }
        Focus::List | Focus::Read => app.set_status(PASTE_IGNORED),
    }
}

fn say_full(app: &mut App) {
    app.set_status(&format!(
        "✗ The note is full: it holds {MAX_NOTE_TEXT} characters"
    ));
}

/// Save what was written if it is time to.
pub async fn autosave(app: &mut App) {
    if app.notes.draft.as_ref().is_some_and(Draft::is_due) {
        save(app).await;
    }
}

/// Save what is being written when traz has to stop.
pub async fn keep_draft(app: &mut App) {
    save(app).await;
}

/// Handle a key on the notes page. Returns whether to quit.
pub async fn handle_key(app: &mut App, key: KeyEvent) -> Result<bool> {
    match app.notes.focus {
        Focus::List => list_key(app, key).await,
        Focus::Search => {
            search_key(app, key);
            Ok(false)
        }
        Focus::Read => read_key(app, key).await,
        Focus::Write => write_key(app, key).await,
    }
}

async fn list_key(app: &mut App, key: KeyEvent) -> Result<bool> {
    let page = &mut app.notes;
    let at = page.position().unwrap_or(0);
    match key.code {
        KeyCode::Char('q') => return Ok(true),
        KeyCode::Esc if !page.query.is_empty() => page.search(String::clear),
        KeyCode::Esc => return Ok(app.leave_page()),
        KeyCode::Tab => app.turn_page(1).await,
        KeyCode::BackTab => app.turn_page(-1).await,
        KeyCode::Up | KeyCode::Char('k') => page.select(at.saturating_sub(1)),
        KeyCode::Down | KeyCode::Char('j') => page.select(at + 1),
        KeyCode::PageUp => page.select(at.saturating_sub(LIST_PAGE)),
        KeyCode::PageDown => page.select(at + LIST_PAGE),
        KeyCode::Home | KeyCode::Char('g') => page.select(0),
        KeyCode::End | KeyCode::Char('G') => page.select(usize::MAX),
        KeyCode::Left | KeyCode::Char('h') => page.turn(-1),
        KeyCode::Right | KeyCode::Char('l') => page.turn(1),
        KeyCode::Char('/') => page.focus = Focus::Search,
        KeyCode::Enter if page.note().is_some() => page.focus = Focus::Read,
        KeyCode::Enter => {}
        _ => note_key(app, key).await,
    }
    Ok(false)
}

fn search_key(app: &mut App, key: KeyEvent) {
    let page = &mut app.notes;
    let at = page.position().unwrap_or(0);
    match key.code {
        KeyCode::Esc => {
            page.search(String::clear);
            page.focus = Focus::List;
        }
        KeyCode::Enter | KeyCode::Tab => page.focus = Focus::List,
        KeyCode::Up => page.select(at.saturating_sub(1)),
        KeyCode::Down => page.select(at + 1),
        KeyCode::Backspace => page.search(|query| _ = query.pop()),
        _ => {
            if let Some(c) = typed_char(&key) {
                page.search(|query| query.push(c));
            }
        }
    }
}

async fn read_key(app: &mut App, key: KeyEvent) -> Result<bool> {
    let page = &mut app.notes;
    let screen = page.sheet.1.saturating_sub(1).max(1);
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Left | KeyCode::Char('h') => {
            page.focus = Focus::List;
            page.scroll = 0;
        }
        KeyCode::Tab => app.turn_page(1).await,
        KeyCode::BackTab => app.turn_page(-1).await,
        KeyCode::Up | KeyCode::Char('k') => page.scroll = page.scroll.saturating_sub(1),
        KeyCode::Down | KeyCode::Char('j') => page.scroll = page.scroll.saturating_add(1),
        KeyCode::PageUp => page.scroll = page.scroll.saturating_sub(screen),
        KeyCode::PageDown => page.scroll = page.scroll.saturating_add(screen),
        KeyCode::Home | KeyCode::Char('g') => page.scroll = 0,
        // Drawing the sheet limits it to the last row.
        KeyCode::End | KeyCode::Char('G') => page.scroll = usize::MAX,
        KeyCode::Enter => note_key(app, KeyCode::Char('e').into()).await,
        _ => note_key(app, key).await,
    }
    Ok(false)
}

/// The keys that work in the list and while reading.
async fn note_key(app: &mut App, key: KeyEvent) {
    let deleted = app.notes.view == NoteState::Deleted;
    let note = app.notes.note().cloned();
    match (key.code, note) {
        (KeyCode::Char('n'), _) => app.notes.write(None),
        (KeyCode::Char('u'), _) => undo(app).await,
        (KeyCode::Char('s' | ','), _) => {
            app.previous_mode = Some(AppMode::Notes);
            app.mode = AppMode::Settings;
            app.selected_setting = 0;
        }
        (KeyCode::Char('d') | KeyCode::Delete, Some(note)) if deleted => {
            app.previous_mode = Some(AppMode::Notes);
            // "u undoes it" is not true while the question is open.
            app.status_message = None;
            app.mode = AppMode::Confirm(ConfirmAction::PurgeNote {
                id: note.id,
                title: note.title,
            });
        }
        (KeyCode::Char('r'), Some(note)) if deleted => act(app, note, Action::Restore).await,
        (KeyCode::Char('e' | ' ' | 'x' | 'p'), Some(note)) if deleted => {
            let label = note.label();
            app.set_status(&format!("{label} is deleted. Press r to bring it back"));
        }
        (KeyCode::Char('e'), Some(note)) => app.notes.write(Some(note)),
        (KeyCode::Char(' ' | 'x'), Some(note)) => act(app, note, Action::Tick).await,
        (KeyCode::Char('p'), Some(note)) => act(app, note, Action::Pin).await,
        (KeyCode::Char('d') | KeyCode::Delete, Some(note)) => {
            act(app, note, Action::Delete).await;
        }
        _ => {}
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    /// Done, or open again.
    Tick,
    Pin,
    Delete,
    Restore,
}

/// Do `action` with `note`, and keep the note as it was for `u`.
async fn act(app: &mut App, note: Note, action: Action) {
    let (id, label) = (note.id, note.label());
    let (result, what) = match action {
        Action::Tick => {
            let done = note.done_at.is_none();
            let change = NoteChange {
                done: Some(done),
                ..Default::default()
            };
            let saved = app.db.save_note(Some(id), &change, NOTE_PERSON).await;
            let what = if done { "is done" } else { "is open again" };
            (saved.map(|_| ()), what)
        }
        Action::Pin => {
            let change = NoteChange {
                pinned: Some(!note.pinned),
                ..Default::default()
            };
            let saved = app.db.save_note(Some(id), &change, NOTE_PERSON).await;
            let what = if note.pinned { "unpinned" } else { "pinned" };
            (saved.map(|_| ()), what)
        }
        Action::Delete => (app.db.delete_note(id).await.map(|_| ()), "deleted"),
        Action::Restore => (app.db.restore_note(id).await.map(|_| ()), "is back"),
    };
    let result = match result {
        Ok(()) => {
            app.notes.undo = Some(note);
            // The note has left this tab, so there is nothing to read.
            if action != Action::Pin {
                app.notes.focus = Focus::List;
            }
            app.set_status(&format!("✓ {label} {what}  •  u undoes it"));
            reload(app).await
        }
        Err(e) => {
            // Most likely somebody else changed it: show what is there now.
            let _ = reload(app).await;
            Err(e)
        }
    };
    if let Err(e) = result {
        app.set_status(&format!("✗ {e}"));
    }
}

/// Take back the last [`act`].
async fn undo(app: &mut App) {
    let Some(before) = app.notes.undo.take() else {
        app.set_status("Nothing to undo");
        return;
    };
    let id = before.id;
    let change = NoteChange {
        done: Some(before.done_at.is_some()),
        pinned: Some(before.pinned),
        ..Default::default()
    };
    let result = match before.state() {
        NoteState::Deleted => app.db.delete_note(id).await,
        // Bringing back a note that is not deleted changes nothing.
        NoteState::Open | NoteState::Done => match app.db.restore_note(id).await {
            Ok(_) => app
                .db
                .save_note(Some(id), &change, NOTE_PERSON)
                .await
                .map(|saved| saved.note),
            Err(e) => Err(e),
        },
    };
    let result = match result {
        Ok(note) => {
            app.set_status(&format!("✓ {} is as it was before", note.label()));
            reload(app).await
        }
        Err(e) => Err(e),
    };
    match result {
        Ok(()) => app.notes.show(id),
        Err(e) => app.set_status(&format!("✗ {e}")),
    }
}

/// Delete a note for good, after the question was answered with yes.
pub async fn purge(app: &mut App, id: i64) {
    let label = traz_core::note::note_label(id);
    let message = match app.db.purge_note(id).await {
        Ok(true) => format!("✓ {label} is deleted for good"),
        Ok(false) => format!("✗ {label} was already gone"),
        Err(e) => format!("✗ {e}"),
    };
    app.set_status(&message);
    app.notes.undo = app.notes.undo.take().filter(|n| n.id != id);
    app.notes.focus = Focus::List;
    if let Err(e) = reload(app).await {
        app.set_status(&format!("✗ {e}"));
    }
}

async fn write_key(app: &mut App, key: KeyEvent) -> Result<bool> {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if key.code == KeyCode::Esc {
        return Ok(close(app).await);
    }
    if ctrl && !alt && key.code == KeyCode::Char('s') {
        if save(app).await
            && let Some(note) = app.notes.draft.as_ref().and_then(|d| d.note.as_ref())
        {
            let label = note.label();
            app.set_status(&format!("✓ {label} is saved"));
        }
        return Ok(false);
    }

    let (width, height) = app.notes.sheet;
    let Some(draft) = &mut app.notes.draft else {
        app.notes.focus = Focus::List;
        return Ok(false);
    };
    let editor = &mut draft.editor;
    let rows = wrap(editor.lines(), width);
    let screen = height.saturating_sub(1).max(1) as isize;
    let word = ctrl || alt;
    let mut fits = true;
    if let Some(c) = typed_char(&key) {
        fits = editor.type_char(c);
    } else {
        match key.code {
            KeyCode::Enter => fits = editor.newline(),
            KeyCode::Tab => fits = editor.tab(),
            KeyCode::BackTab => editor.back_tab(),
            KeyCode::Backspace if word => editor.delete_word(),
            KeyCode::Backspace => editor.backspace(),
            KeyCode::Delete => editor.delete(),
            KeyCode::Left if word => editor.move_word_left(),
            KeyCode::Right if word => editor.move_word_right(),
            KeyCode::Left => editor.move_left(),
            KeyCode::Right => editor.move_right(),
            KeyCode::Up => editor.move_rows(&rows, -1),
            KeyCode::Down => editor.move_rows(&rows, 1),
            KeyCode::PageUp => editor.move_rows(&rows, -screen),
            KeyCode::PageDown => editor.move_rows(&rows, screen),
            KeyCode::Home if ctrl => editor.move_to_start(),
            KeyCode::End if ctrl => editor.move_to_end(),
            KeyCode::Home => editor.move_to_row_start(&rows),
            KeyCode::End => editor.move_to_row_end(&rows),
            // With Shift, a terminal sends "Z" or "z", or both keys as one.
            KeyCode::Char('Z') if ctrl => _ = editor.redo(),
            KeyCode::Char('z') if ctrl && key.modifiers.contains(KeyModifiers::SHIFT) => {
                editor.redo();
            }
            KeyCode::Char('z') if ctrl => _ = editor.undo(),
            KeyCode::Char('y') if ctrl => _ = editor.redo(),
            KeyCode::Char('t') if ctrl => _ = editor.toggle_checkbox(),
            // What terminals and shells use for editing a line.
            KeyCode::Char('a') if ctrl => editor.move_to_row_start(&rows),
            KeyCode::Char('e') if ctrl => editor.move_to_row_end(&rows),
            KeyCode::Char('h') if ctrl => editor.backspace(),
            KeyCode::Char('w') if ctrl => editor.delete_word(),
            KeyCode::Char('b') if alt => editor.move_word_left(),
            KeyCode::Char('f') if alt => editor.move_word_right(),
            _ => {}
        }
    }
    draft.touch();
    if !fits {
        say_full(app);
    }
    Ok(false)
}

/// Save and close the note. Returns whether to quit.
async fn close(app: &mut App) -> bool {
    let saved = save(app).await;
    let page = &mut app.notes;
    if !saved
        && let Some(draft) = &mut page.draft
        && !draft.give_up
    {
        draft.give_up = true;
        if let Some(why) = app.status_message.take() {
            app.set_status(&format!("{why}  •  Esc again leaves without saving"));
        }
        return false;
    }
    let Some(draft) = page.draft.take() else {
        page.focus = Focus::List;
        return page.single;
    };
    page.focus = Focus::List;
    page.scroll = 0;
    let quit = page.single;
    let blank = draft.editor.is_blank();
    match draft.note {
        None => app.set_status("An empty note is not saved"),
        Some(note) => {
            page.show(note.id);
            if blank {
                app.set_status(&format!(
                    "An empty note is not saved: {} keeps its text. Press d to delete it",
                    note.label()
                ));
            }
        }
    }
    quit
}

/// Store what was written. Returns false, and says why, if that failed.
///
/// Text without a single word is not stored: a new note is dropped when it is
/// closed, and one that has been stored keeps its text.
async fn save(app: &mut App) -> bool {
    let Some(draft) = &mut app.notes.draft else {
        return true;
    };
    if draft.is_saved() || draft.editor.is_blank() {
        draft.changed = None;
        return true;
    }

    let title = draft.editor.title().to_owned();
    let text = draft.editor.text();
    let mut change = NoteChange {
        title: Some(&title),
        text: Some(&text),
        revision: draft.note.as_ref().map(|n| n.revision),
        ..Default::default()
    };
    let id = draft.note.as_ref().map(|n| n.id);
    let mut result = app.db.save_note(id, &change, NOTE_PERSON).await;

    // Somebody changed or deleted the note a moment ago. Nobody's text is
    // lost: theirs stays, and what was written here becomes a note of its own.
    let mut moved = None;
    if let (Some(note), Err(e)) = (&draft.note, &result)
        && let Some(why) = e.downcast_ref::<NoteError>()
    {
        let label = note.label();
        moved = Some(match why {
            NoteError::Changed { by, .. } => format!("{} changed {label} meanwhile", who(by)),
            NoteError::NotFound(_) | NoteError::Deleted(_) => {
                format!("{label} was deleted meanwhile")
            }
        });
        change.revision = None;
        result = app.db.save_note(None, &change, NOTE_PERSON).await;
    }

    let saved = match result {
        Ok(saved) => saved,
        Err(e) => {
            // Try again after a while, not at once.
            let now = Instant::now();
            draft.changed = Some((now, now));
            app.set_status(&format!("✗ Not saved: {e}"));
            return false;
        }
    };
    draft.saved = draft.editor.lines().to_vec();
    draft.changed = None;
    draft.give_up = false;
    draft.note = Some(saved.note.clone());
    app.notes.view = saved.note.state();
    app.notes.selected = Some(saved.note.id);
    let label = saved.note.label();
    if let Some(why) = moved {
        app.set_status(&format!("{why}, so your text is now {label}"));
    } else if saved.hid_secret {
        app.set_status(&format!("A secret in {label} is stored as [REDACTED]"));
    }
    // It also counts if an earlier save of the note hid one.
    let hid_before = app
        .notes
        .written
        .as_ref()
        .is_some_and(|w| w.hid_secret && w.note.id == saved.note.id);
    app.notes.written = Some(SavedNote {
        hid_secret: saved.hid_secret || hid_before,
        ..saved
    });
    if let Err(e) = reload(app).await {
        app.set_status(&format!("✗ {e}"));
    }
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::input::handle_events;
    use crossterm::event::Event;
    use traz_db::Db;

    /// An app on the notes page, over a database that a second connection,
    /// `other`, can change as another program would.
    pub(crate) struct Page {
        app: App,
        other: Db,
        // Last, so that it is dropped last: Windows cannot delete an open file.
        _dir: tempfile::TempDir,
    }

    impl std::ops::Deref for Page {
        type Target = App;
        fn deref(&self) -> &App {
            &self.app
        }
    }

    impl std::ops::DerefMut for Page {
        fn deref_mut(&mut self) -> &mut App {
            &mut self.app
        }
    }

    impl Page {
        /// With a note for each title; the first is the newest.
        pub(crate) async fn with(titles: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("traz.db");
            let db = Db::open(&path).await.unwrap();
            for title in titles.iter().rev() {
                add(&db, title, "", NOTE_PERSON).await;
                // Times are kept to the millisecond.
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            let mut app = App::new(db, vec![], 0, dir.path().join("theme.json"));
            app.home = AppMode::Notes;
            open(&mut app).await;
            app.notes.select(0);
            app.data_version = Some(app.db.data_version().await.unwrap());
            let other = Db::open(&path).await.unwrap();
            Self {
                app,
                other,
                _dir: dir,
            }
        }

        async fn press(&mut self, code: KeyCode) -> bool {
            self.press_with(code, KeyModifiers::empty()).await
        }

        async fn press_with(&mut self, code: KeyCode, modifiers: KeyModifiers) -> bool {
            let key = KeyEvent::new(code, modifiers);
            crate::input::handle_input(&mut self.app, key)
                .await
                .unwrap()
        }

        /// Type `keys`; "\n" is Enter and "\u{1b}" is Esc.
        pub(crate) async fn type_keys(&mut self, keys: &str) {
            for c in keys.chars() {
                let quit = match c {
                    '\n' => self.press(KeyCode::Enter).await,
                    '\u{1b}' => self.press(KeyCode::Esc).await,
                    c => self.press(KeyCode::Char(c)).await,
                };
                assert!(!quit, "{c:?} in {keys:?} quit");
            }
        }

        /// The titles on the current tab, the selected one in brackets.
        fn list(&self) -> Vec<String> {
            let page = &self.notes;
            page.listed(page.view)
                .iter()
                .map(|n| match Some(n.id) == page.selected {
                    true => format!("[{}]", n.title),
                    false => n.title.clone(),
                })
                .collect()
        }

        fn status(&self) -> &str {
            self.status_message.as_deref().unwrap_or("")
        }

        /// Notice what `other` did, as after a few seconds.
        async fn notice(&mut self) {
            self.app.last_poll = None;
            self.app.poll_for_changes().await.unwrap();
        }

        /// Let the time pass that it takes to save by itself.
        async fn pause(&mut self) {
            if let Some(draft) = &mut self.app.notes.draft
                && let Some((first, last)) = &mut draft.changed
            {
                *first -= PAUSE;
                *last -= PAUSE;
            }
            autosave(&mut self.app).await;
        }

        async fn stored(&self, id: i64) -> Note {
            self.other.get_note(id).await.unwrap().unwrap()
        }
    }

    async fn add(db: &Db, title: &str, text: &str, by: &str) -> i64 {
        let change = NoteChange {
            title: Some(title),
            text: Some(text),
            ..Default::default()
        };
        db.save_note(None, &change, by).await.unwrap().note.id
    }

    #[tokio::test]
    async fn a_note_is_written_and_saved_like_in_a_notes_app() {
        let mut page = Page::with(&[]).await;
        page.type_keys("nSmaller traz_show\nshow files first").await;
        assert!(is_typing(&page));
        assert_eq!(page.notes.all, [], "nothing is saved while typing");
        assert!(!page.notes.draft.as_ref().unwrap().is_saved());
        page.pause().await;
        assert_eq!(page.stored(1).await.text, "show files first");
        assert_eq!(page.list(), ["[Smaller traz_show]"]);

        // More goes into the same note, and Esc saves at once.
        page.type_keys(", then code\u{1b}").await;
        let note = page.stored(1).await;
        assert_eq!(note.text, "show files first, then code");
        assert_eq!((&*note.author, note.revision), ("user", 2));
        assert_eq!(page.notes.focus, Focus::List);

        // Reading and writing it again without a change saves nothing.
        page.type_keys("\n\n").await;
        assert_eq!(page.notes.focus, Focus::Write);
        page.type_keys("\u{1b}").await;
        assert_eq!(page.stored(1).await.revision, 2);
    }

    #[tokio::test]
    async fn an_empty_note_is_not_saved() {
        let mut page = Page::with(&["kept"]).await;
        page.type_keys("n \n \u{1b}").await;
        assert_eq!(page.list(), ["[kept]"]);
        assert_eq!(page.status(), "An empty note is not saved");
        // Clearing a note does not lose what was in it.
        page.type_keys("e").await;
        for _ in 0..4 {
            page.press(KeyCode::Backspace).await;
        }
        page.pause().await;
        page.type_keys("\u{1b}").await;
        assert_eq!(page.stored(1).await.title, "kept");
        assert!(
            page.status().contains("n1 keeps its text"),
            "{}",
            page.status()
        );
    }

    #[tokio::test]
    async fn typing_is_never_a_command() {
        let mut page = Page::with(&["one"]).await;
        page.type_keys("ndjq?/ xu s").await;
        assert_eq!(
            page.notes.draft.as_ref().unwrap().editor.title(),
            "djq?/ xu s"
        );
        assert!(!page.show_help);
        // Shortcuts are no text, but AltGr is: Windows reports it as Ctrl+Alt.
        page.press_with(KeyCode::Char('q'), KeyModifiers::CONTROL)
            .await;
        page.press_with(KeyCode::Char('g'), KeyModifiers::ALT).await;
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        page.press_with(KeyCode::Char('@'), alt_gr).await;
        page.press_with(KeyCode::Char('z'), KeyModifiers::CONTROL)
            .await;
        page.press_with(KeyCode::Char('y'), KeyModifiers::CONTROL)
            .await;
        assert_eq!(
            page.notes.draft.as_ref().unwrap().editor.title(),
            "djq?/ xu s@"
        );
        page.press_with(KeyCode::Char('s'), KeyModifiers::CONTROL)
            .await;
        assert_eq!(page.status(), "✓ n2 is saved");
    }

    #[tokio::test]
    async fn notes_are_ticked_off_pinned_and_deleted_and_u_takes_it_back() {
        let mut page = Page::with(&["a", "b", "c", "d"]).await;
        page.type_keys("j ").await;
        assert_eq!(page.list(), ["a", "[c]", "d"], "the next one is selected");
        assert_eq!(page.status(), "✓ n3 is done  •  u undoes it");
        page.type_keys("u").await;
        assert_eq!(page.list(), ["a", "[b]", "c", "d"]);
        assert_eq!(page.stored(3).await.done_at, None);

        page.type_keys("Gp").await;
        assert_eq!(page.list(), ["[d]", "a", "b", "c"]);
        page.type_keys("u").await;
        assert_eq!(page.list(), ["a", "b", "c", "[d]"]);

        page.type_keys("d").await;
        assert_eq!(page.list(), ["a", "b", "[c]"], "the last one is selected");
        page.type_keys("ll").await;
        assert_eq!(page.list(), ["[d]"]);
        page.type_keys("e").await;
        assert_eq!(page.notes.focus, Focus::List, "it cannot be changed");
        page.type_keys("r").await;
        assert!(page.list().is_empty());
        page.type_keys("u").await;
        assert_eq!(page.list(), ["[d]"], "deleted again");
        page.type_keys("u").await;
        assert_eq!(page.status(), "Nothing to undo");
    }

    #[tokio::test]
    async fn deleting_for_good_asks_first() {
        let mut page = Page::with(&["a", "b"]).await;
        page.type_keys("dll").await;
        assert_eq!(page.list(), ["[a]"]);
        for no in ["n", "\u{1b}"] {
            page.type_keys("d").await;
            assert!(matches!(page.mode, AppMode::Confirm(_)));
            page.type_keys(no).await;
            assert_eq!(page.mode, AppMode::Notes);
            assert_eq!(page.list(), ["[a]"]);
        }
        page.type_keys("dy").await;
        assert_eq!(page.mode, AppMode::Notes);
        assert!(page.list().is_empty());
        assert_eq!(page.other.get_note(2).await.unwrap(), None);
        // The delete before it cannot be undone any more.
        page.type_keys("u").await;
        assert_eq!(page.status(), "Nothing to undo");
    }

    #[tokio::test]
    async fn the_search_follows_every_key_and_covers_all_tabs() {
        let mut page = Page::with(&["red apple", "green apple", "red car"]).await;
        page.type_keys("G /apple r").await;
        assert_eq!(
            page.list(),
            ["red apple", "[green apple]"],
            "\"green\" has an r"
        );
        page.type_keys("ed\n").await;
        assert_eq!(page.list(), ["[red apple]"]);
        assert_eq!(page.notes.focus, Focus::List);
        page.type_keys("\u{1b}").await;
        assert_eq!(page.list(), ["[red apple]", "green apple"]);
        // By number, too, and on every tab.
        page.type_keys("/n1").await;
        assert!(page.list().is_empty());
        page.type_keys("\nl").await;
        assert_eq!(page.list(), ["[red car]"]);
        // A new note is shown even if the search would hide it.
        page.type_keys("nnew\u{1b}").await;
        assert_eq!(page.list(), ["[new]", "red apple", "green apple"]);
        assert_eq!(page.notes.query, "");
    }

    #[tokio::test]
    async fn esc_and_q_leave_step_by_step() {
        let mut page = Page::with(&["a"]).await;
        page.type_keys("\nq/x").await;
        page.type_keys("\u{1b}").await;
        assert_eq!(page.notes.focus, Focus::List);
        // Started on the notes page, Esc in the timeline goes back to it.
        page.press(KeyCode::BackTab).await;
        assert_eq!(page.mode, AppMode::List);
        page.type_keys("\u{1b}").await;
        assert_eq!(page.mode, AppMode::Notes);
        assert!(page.press(KeyCode::Esc).await);

        // Started in the timeline, it is the other way around.
        let mut page = Page::with(&["a"]).await;
        page.home = AppMode::List;
        page.mode = AppMode::List;
        page.type_keys("n\u{1b}").await;
        assert_eq!(page.mode, AppMode::List);
        assert!(page.press(KeyCode::Esc).await);
        page.type_keys("n").await;
        assert!(page.press(KeyCode::Char('q')).await);
    }

    #[tokio::test]
    async fn notes_from_agents_appear_and_are_marked() {
        let mut page = Page::with(&["mine"]).await;
        page.mode = AppMode::List;
        add(&page.other, "from an agent", "", "claude-code").await;
        page.notice().await;
        assert_eq!(page.status(), "claude-code wrote n2: from an agent");
        assert!(page.notes.is_fresh(2) && !page.notes.is_fresh(1));
        page.type_keys("n").await;
        assert_eq!(page.list(), ["from an agent", "[mine]"]);
    }

    #[tokio::test]
    async fn a_note_being_read_stays_open_when_an_agent_ticks_it_off() {
        let mut page = Page::with(&["a", "b"]).await;
        page.type_keys("\n").await;
        let done = NoteChange {
            done: Some(true),
            ..Default::default()
        };
        page.other
            .save_note(Some(2), &done, "claude-code")
            .await
            .unwrap();
        page.notice().await;
        assert_eq!(page.notes.focus, Focus::Read);
        assert_eq!(page.list(), ["[a]"]);
        assert_eq!(page.notes.view, NoteState::Done);
        // If it is gone, the list is back.
        page.other.purge_note(2).await.unwrap();
        page.notice().await;
        assert_eq!(page.notes.focus, Focus::List);
    }

    #[tokio::test]
    async fn an_agents_change_goes_into_the_open_note() {
        let mut page = Page::with(&["a"]).await;
        page.type_keys("e\nmine").await;
        page.pause().await;
        let more = NoteChange {
            append: Some("from an agent"),
            ..Default::default()
        };
        page.other
            .save_note(Some(1), &more, "claude-code")
            .await
            .unwrap();
        page.notice().await;
        assert_eq!(page.status(), "claude-code changed n1");
        page.type_keys(" too\u{1b}").await;
        assert_eq!(page.stored(1).await.text, "mine too\nfrom an agent");
        assert_eq!(page.notes.all.len(), 1);
    }

    /// Both write at the same moment: nobody's text may be lost.
    #[tokio::test]
    async fn a_note_changed_or_deleted_meanwhile_keeps_both_texts() {
        let mut page = Page::with(&["a"]).await;
        page.type_keys("e\nmine").await;
        let theirs = NoteChange {
            text: Some("theirs"),
            ..Default::default()
        };
        page.other
            .save_note(Some(1), &theirs, "claude-code")
            .await
            .unwrap();
        page.notice().await;
        page.type_keys("\u{1b}").await;
        assert_eq!(
            page.status(),
            "claude-code changed n1 meanwhile, so your text is now n2"
        );
        assert_eq!(page.stored(1).await.text, "theirs");
        assert_eq!(page.stored(2).await.text, "mine");
        assert_eq!(page.notes.selected, Some(2));

        page.type_keys("e more").await;
        page.other.delete_note(2).await.unwrap();
        page.type_keys("\u{1b}").await;
        assert_eq!(
            page.status(),
            "n2 was deleted meanwhile, so your text is now n3"
        );
        assert_eq!(page.stored(3).await.text, "mine more");
    }

    /// A page with a note that is open and cannot be saved: hiding its short
    /// secrets makes it longer than a note may be.
    async fn page_that_cannot_save() -> Page {
        let secrets = "password: hunter2x\npassword: hunter2x";
        let mut page = Page::with(&["a"]).await;
        page.type_keys("e\n").await;
        let filler = "x".repeat(MAX_NOTE_TEXT - secrets.len() - 4);
        paste(&mut page.app, &format!("{secrets}\n{filler}"));
        page.type_keys("\u{1b}").await;
        page
    }

    #[tokio::test]
    async fn a_note_that_cannot_be_saved_stays_open() {
        let mut page = page_that_cannot_save().await;
        assert_eq!(page.notes.focus, Focus::Write);
        assert!(
            page.status()
                .starts_with("✗ Not saved: the note is too long"),
            "{}",
            page.status()
        );
        assert!(page.status().ends_with("Esc again leaves without saving"));
        // With a few characters less, the same key saves.
        for _ in 0..5 {
            page.press(KeyCode::Backspace).await;
        }
        page.type_keys("\u{1b}").await;
        assert_eq!(page.notes.focus, Focus::List);
        let text = page.stored(1).await.text;
        assert!(text.starts_with("password: [REDACTED]\npassword: [REDACTED]\nx"));

        // Or the change is given up.
        let mut page = page_that_cannot_save().await;
        page.type_keys("\u{1b}").await;
        assert!(page.notes.draft.is_none());
        assert_eq!(page.stored(1).await.text, "");
    }

    #[tokio::test]
    async fn a_hidden_secret_is_reported() {
        let mut page = Page::with(&[]).await;
        let key = format!("ghp_{}", "a1B2".repeat(9));
        page.type_keys(&format!("nKey\n{key}\u{1b}")).await;
        assert_eq!(page.status(), "A secret in n1 is stored as [REDACTED]");
        assert_eq!(page.stored(1).await.text, "[REDACTED]");
    }

    fn keys(text: &str) -> Vec<Event> {
        text.chars()
            .map(|c| match c {
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            })
            .map(|code| Event::Key(code.into()))
            .collect()
    }

    /// Windows sends pasted text as a key for each character.
    #[tokio::test]
    async fn a_burst_of_keys_is_a_paste() {
        let mut page = Page::with(&["keep", "me"]).await;
        page.type_keys("nList\n- a").await;
        let paste = keys("\n- b\n- c");
        assert!(!handle_events(&mut page.app, paste, true).await.unwrap());
        let text = |page: &Page| page.notes.draft.as_ref().unwrap().editor.text();
        assert_eq!(text(&page), "- a\n- b\n- c", "no list marker is added");
        // Typed keys continue the list, also where pastes are not looked for.
        handle_events(&mut page.app, keys("\nd"), true)
            .await
            .unwrap();
        handle_events(&mut page.app, keys("\neeee"), false)
            .await
            .unwrap();
        assert_eq!(text(&page), "- a\n- b\n- c\n- d\n- eeee");
        page.type_keys("\u{1b}").await;

        // Where keys are commands, a paste does nothing, and that is said...
        for danger in ["d d y d", "quit", "n\nDelete\n"] {
            page.status_message = None;
            assert!(
                !handle_events(&mut page.app, keys(danger), true)
                    .await
                    .unwrap()
            );
            assert_eq!(page.notes.focus, Focus::List);
            assert_eq!(page.status(), PASTE_IGNORED);
        }
        assert_eq!(page.list().len(), 3);
        // ...but a key that is held down still moves.
        handle_events(&mut page.app, keys("jjjjjjj"), true)
            .await
            .unwrap();
        assert_eq!(page.list().last().unwrap(), "[me]");
        // In the search it is one line.
        page.type_keys("/").await;
        handle_events(&mut page.app, keys("keep\n"), true)
            .await
            .unwrap();
        assert_eq!(page.list(), ["[keep]"]);
        assert_eq!(page.notes.focus, Focus::Search);
    }

    /// On Windows a character that is on no key arrives as a release alone.
    #[tokio::test]
    async fn a_character_without_a_key_is_typed_too() {
        use crossterm::event::KeyEventKind::{Press, Release};
        let mut page = Page::with(&[]).await;
        page.type_keys("n").await;
        let event = |(c, kind)| {
            // "^V" is V while Ctrl is down.
            let (c, modifiers) = match c {
                '\u{16}' => ('v', KeyModifiers::CONTROL),
                c => (c, KeyModifiers::empty()),
            };
            Event::Key(KeyEvent::new_with_kind(KeyCode::Char(c), modifiers, kind))
        };
        // What arrives at once, and what later.
        type Keys<'a> = &'a [(char, crossterm::event::KeyEventKind)];
        for (at_once, later, typed) in [
            // Typed with an Alt code, and pasted in a text.
            (&[('€', Release)] as Keys, &[] as Keys, "€"),
            (
                &[('👍', Press), ('a', Press), ('a', Release), ('`', Release)],
                &[('…', Release)],
                "👍a`…",
            ),
            // Two keys that overlap, and one that is held down.
            (
                &[('b', Press), ('é', Press)],
                &[('b', Release), ('é', Release)],
                "bé",
            ),
            (&[('c', Press), ('c', Press)], &[('c', Release)], "cc"),
            // Shift let go before the key: "2" is on the key of "é" in France.
            (&[('2', Press)], &[('é', Release)], "2"),
            // The end of a shortcut that led to this window.
            (&[('`', Release)], &[], ""),
            // The end of the Ctrl+V that pastes. The terminal keeps the start
            // of it, and sends what is pasted in between.
            (
                &[('d', Press), ('d', Release), ('\u{16}', Release)],
                &[('…', Release), ('e', Press), ('e', Release)],
                "d…e",
            ),
            // The same with Ctrl let go first, also while a key is down.
            (
                &[('f', Press), ('f', Release), ('v', Release)],
                &[('g', Press), ('v', Release), ('g', Release)],
                "fg",
            ),
            // Without a Latin letter among the keys, only Ctrl tells.
            (
                &[('д', Press), ('д', Release), ('\u{16}', Release)],
                &[('ж', Press), ('ж', Release)],
                "дж",
            ),
            // A keyboard without Latin letters: they arrive as releases, too.
            (
                &[('д', Press), ('д', Release), ('o', Release), ('k', Release)],
                &[],
                "дok",
            ),
            (&[('в', Press), ('в', Release), ('в', Release)], &[], "в"),
        ] {
            let title = |page: &Page| {
                let draft = page.notes.draft.as_ref().unwrap();
                draft.editor.title().to_owned()
            };
            let before = title(&page);
            for part in [at_once, later] {
                let part = part.iter().copied().map(event).collect();
                handle_events(&mut page.app, part, true).await.unwrap();
            }
            assert_eq!(title(&page), format!("{before}{typed}"), "{at_once:?}");
            assert!(page.keys_down.is_empty(), "{:?}", page.keys_down);
        }
    }

    #[tokio::test]
    async fn a_single_note_quits_when_it_is_closed() {
        let mut page = Page::with(&["a"]).await;
        open_single(&mut page.app, None);
        page.type_keys("quick idea").await;
        assert!(page.press(KeyCode::Esc).await);
        let written = page.notes.written.as_ref().unwrap();
        assert_eq!(
            (&*written.note.title, written.hid_secret),
            ("quick idea", false)
        );

        let mut page = Page::with(&["a"]).await;
        let note = page.stored(1).await;
        open_single(&mut page.app, Some(note));
        assert!(page.press(KeyCode::Esc).await);
        assert_eq!(page.notes.written, None, "nothing was changed");

        // The command that started traz can say that a secret was hidden, even
        // if the text that was saved last has none any more.
        let mut page = Page::with(&[]).await;
        open_single(&mut page.app, None);
        page.type_keys(&format!("ghp_{}", "a1B2".repeat(9))).await;
        page.pause().await;
        for _ in 0..40 {
            page.press(KeyCode::Backspace).await;
        }
        page.type_keys("Key").await;
        assert!(page.press(KeyCode::Esc).await);
        let written = page.notes.written.as_ref().unwrap();
        assert_eq!((&*written.note.title, written.hid_secret), ("Key", true));
    }
}
