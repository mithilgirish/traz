//! The text editor for notes: the title on the first line and the text below,
//! wrapped at words, with undo, and with lists that continue themselves.
//!
//! It works on characters as people see them (grapheme clusters), so an emoji
//! or a letter with an accent is one step for the cursor and one Backspace. It
//! does not draw anything: [`crate::notes`] does, from the [`Row`]s.

use std::ops::Range;

use traz_core::note::MAX_NOTE_TEXT;
use traz_core::redact::strip_controls;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Steps that can be undone.
const MAX_UNDO: usize = 200;
/// Terminals show a tab as anything from nothing to eight columns, so it is
/// written as spaces.
const TAB: &str = "    ";
/// How far Tab moves a list item.
const INDENT: &str = "  ";

/// How many terminal columns `text` takes, counted as ratatui draws it: one
/// character after the other. (The width of a whole string can differ.)
pub fn columns(text: &str) -> usize {
    text.graphemes(true).map(UnicodeWidthStr::width).sum()
}

/// `text` in at most `max` columns, ending in "…" if something was cut off.
pub fn clip(text: &str, max: usize) -> String {
    if columns(text) <= max {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 1; // the "…"
    for g in text.graphemes(true) {
        used += columns(g);
        if used > max {
            break;
        }
        out.push_str(g);
    }
    if max > 0 {
        out.push('…');
    }
    out
}

/// As much of the end of `text` as fits into `max` columns.
pub fn end_of(text: &str, max: usize) -> &str {
    let mut used = 0;
    let end = text.grapheme_indices(true).rev().take_while(|(_, g)| {
        used += columns(g);
        used <= max
    });
    let start = end.last().map_or(text.len(), |(start, _)| start);
    &text[start..]
}

/// The start of a list item: "- ", "* ", "+ ", "3. " or "3) ", with an optional
/// checkbox "[ ] " or "[x] ".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListItem {
    /// Bytes of indentation before the marker.
    pub indent: usize,
    /// Bytes up to the end of the marker, the space included.
    pub marker_end: usize,
    /// Whether the checkbox is ticked, if there is one.
    pub checkbox: Option<bool>,
    /// Bytes up to the item's text.
    pub text_start: usize,
}

/// `line` as a list item, if it is one.
pub fn list_item(line: &str) -> Option<ListItem> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let rest = &line[indent..];
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let marker = match (digits, rest.as_bytes().get(digits)?) {
        (0, b'-' | b'*' | b'+') => 1,
        (1..=4, b'.' | b')') => digits + 1,
        _ => return None,
    };
    if rest.as_bytes().get(marker) != Some(&b' ') {
        return None;
    }
    let marker_end = indent + marker + 1;
    let checkbox = match line.get(marker_end..marker_end + 4) {
        Some("[ ] ") => Some(false),
        Some("[x] " | "[X] ") => Some(true),
        // A checkbox with nothing behind it yet.
        None if &line[marker_end..] == "[ ]" => Some(false),
        None if matches!(&line[marker_end..], "[x]" | "[X]") => Some(true),
        _ => None,
    };
    let text_start = match checkbox {
        Some(_) => (marker_end + 4).min(line.len()),
        None => marker_end,
    };
    Some(ListItem {
        indent,
        marker_end,
        checkbox,
        text_start,
    })
}

/// One row on the screen: a piece of a line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The line it belongs to; 0 is the title.
    pub line: usize,
    /// The bytes of the line it shows.
    pub bytes: Range<usize>,
    /// Columns to leave empty before it, so that the wrapped rest of a list
    /// item lines up with the item's text.
    pub indent: usize,
}

/// Wrap every line to `width` columns.
pub fn wrap(lines: &[String], width: usize) -> Vec<Row> {
    let mut rows = Vec::with_capacity(lines.len());
    for (line, text) in lines.iter().enumerate() {
        wrap_line(&mut rows, line, text, width.max(1));
    }
    rows
}

/// Break `text` after spaces, or inside a word that is longer than a row. The
/// spaces at a break stay at the end of their row, where they are not seen, so
/// together the rows are always the whole line.
fn wrap_line(rows: &mut Vec<Row>, line: usize, text: &str, width: usize) {
    let hanging = columns(match list_item(text) {
        Some(item) => &text[..item.text_start],
        None => &text[..text.len() - text.trim_start_matches(' ').len()],
    });
    let hanging = if hanging < width / 2 { hanging } else { 0 };

    let mut start = 0;
    loop {
        let indent = if start == 0 { 0 } else { hanging };
        let end = start + row_length(&text[start..], width - indent);
        rows.push(Row {
            line,
            bytes: start..end,
            indent,
        });
        if end == text.len() {
            return;
        }
        start = end;
    }
}

/// How many bytes of `text` go on a row of `width` columns: at least one
/// character, even if that is wider.
fn row_length(text: &str, width: usize) -> usize {
    let mut used = 0;
    let mut gap = None;
    for (at, g) in text.grapheme_indices(true) {
        used += columns(g);
        if g == " " {
            gap = Some(at + 1);
        } else if used > width && at > 0 {
            return gap.unwrap_or(at);
        }
    }
    text.len()
}

/// A place in the text: a line (0 is the title) and the byte in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Position {
    pub line: usize,
    pub at: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    lines: Vec<String>,
    cursor: Position,
}

/// Changes that follow each other and are undone together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Run {
    Typing,
    Deleting,
}

/// The text of a note, and the cursor in it.
#[derive(Debug, Clone)]
pub struct Editor {
    /// The title, then the lines of the text. Never empty.
    lines: Vec<String>,
    cursor: Position,
    /// The column the cursor aims for while it moves up and down.
    aim: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    run: Option<Run>,
}

impl Editor {
    /// Edit a note, with the cursor at its end.
    pub fn new(title: &str, text: &str) -> Self {
        let mut lines = vec![title.replace('\t', " ")];
        if !text.is_empty() {
            let text = text.replace("\r\n", "\n").replace('\t', TAB);
            lines.extend(text.split('\n').map(str::to_owned));
        }
        let mut editor = Self {
            lines,
            cursor: Position::default(),
            aim: None,
            undo: Vec::new(),
            redo: Vec::new(),
            run: None,
        };
        editor.move_to_end();
        editor
    }

    /// Take over a note that somebody else changed. The cursor stays where it
    /// is as far as possible; there is nothing to undo any more.
    pub fn reload(&mut self, title: &str, text: &str) {
        let cursor = self.cursor;
        *self = Self::new(title, text);
        if let Some(line) = self.lines.get(cursor.line) {
            self.cursor = Position {
                at: line
                    .grapheme_indices(true)
                    .map(|(i, _)| i)
                    .chain([line.len()])
                    .take_while(|at| *at <= cursor.at)
                    .last()
                    .unwrap_or(0),
                ..cursor
            };
        }
    }

    /// The title and the lines of the text.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn title(&self) -> &str {
        &self.lines[0]
    }

    pub fn text(&self) -> String {
        self.lines[1..].join("\n")
    }

    pub fn cursor(&self) -> Position {
        self.cursor
    }

    pub fn is_blank(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }

    fn chars(&self) -> usize {
        self.lines.iter().map(|l| l.chars().count() + 1).sum()
    }

    fn line(&self) -> &str {
        &self.lines[self.cursor.line]
    }

    // ── Changing the text ───────────────────────────────────────────

    /// Keep the text as it is now, to come back to, unless this change
    /// continues the last one.
    fn remember(&mut self, run: Option<Run>) {
        self.redo.clear();
        if run.is_none() || self.run != run {
            if self.undo.len() == MAX_UNDO {
                self.undo.remove(0);
            }
            self.undo.push(Snapshot {
                lines: self.lines.clone(),
                cursor: self.cursor,
            });
        }
        self.run = run;
        self.aim = None;
    }

    /// Type one character. Returns whether it fit.
    pub fn type_char(&mut self, c: char) -> bool {
        let fits = self.put(c.encode_utf8(&mut [0; 4]), Some(Run::Typing));
        if c == ' ' {
            // A word and the space behind it are one step to undo.
            self.run = None;
        }
        fits
    }

    /// Insert pasted text. Returns whether all of it fit.
    pub fn paste(&mut self, text: &str) -> bool {
        self.put(text, None)
    }

    fn put(&mut self, text: &str, run: Option<Run>) -> bool {
        let text = text
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .replace('\t', TAB);
        let text = strip_controls(&text);
        let room = MAX_NOTE_TEXT.saturating_sub(self.chars());
        let fits = text.chars().count() <= room;
        let text: String = text.chars().take(room).collect();
        if text.is_empty() {
            return fits;
        }
        self.remember(run);
        let Position { line, at } = self.cursor;
        let rest = self.lines[line].split_off(at);
        let mut pieces = text.split('\n');
        self.lines[line].push_str(pieces.next().unwrap_or(""));
        let mut last = line;
        for piece in pieces {
            last += 1;
            self.lines.insert(last, piece.to_owned());
        }
        self.cursor = Position {
            line: last,
            at: self.lines[last].len(),
        };
        self.lines[last].push_str(&rest);
        self.settle();
        fits
    }

    /// Enter: a new line. In a list it starts the next item, and on an item
    /// without text it ends the list.
    pub fn newline(&mut self) -> bool {
        let line = self.line();
        let item =
            list_item(line).filter(|i| self.cursor.line > 0 && self.cursor.at >= i.text_start);
        let Some(item) = item else {
            return self.put("\n", None);
        };
        if line[item.text_start..].trim().is_empty() {
            self.remember(None);
            self.lines[self.cursor.line].clear();
            self.cursor.at = 0;
            return true;
        }
        let marker = &line[item.indent..item.marker_end];
        // "9. " is followed by "10. ".
        let marker = match marker[..marker.len() - 2].parse::<u32>() {
            Ok(number) => format!("{}{}", number + 1, &marker[marker.len() - 2..]),
            Err(_) => marker.to_owned(),
        };
        let next = format!(
            "\n{}{marker}{}",
            &line[..item.indent],
            if item.checkbox.is_some() { "[ ] " } else { "" }
        );
        self.put(&next, None)
    }

    /// Tab: moves a list item to the right, goes from the title to the text,
    /// and types spaces everywhere else.
    pub fn tab(&mut self) -> bool {
        if self.cursor.line == 0 {
            if self.lines.len() == 1 {
                self.lines.push(String::new());
            }
            self.go(Position { line: 1, at: 0 });
            return true;
        }
        if list_item(self.line()).is_none() {
            return self.put(TAB, None);
        }
        if self.chars() + INDENT.len() > MAX_NOTE_TEXT {
            return false;
        }
        self.remember(None);
        self.lines[self.cursor.line].insert_str(0, INDENT);
        self.cursor.at += INDENT.len();
        true
    }

    /// Shift+Tab: moves an indented line back to the left.
    pub fn back_tab(&mut self) {
        let line = self.line();
        let spaces = line.len() - line.trim_start_matches(' ').len();
        let spaces = spaces.min(INDENT.len());
        if spaces == 0 || self.cursor.line == 0 {
            return;
        }
        self.remember(None);
        self.lines[self.cursor.line].drain(..spaces);
        self.cursor.at = self.cursor.at.saturating_sub(spaces);
        self.settle();
    }

    /// Delete the character before the cursor, or join the line with the one
    /// above.
    pub fn backspace(&mut self) {
        let to = self.before(self.cursor);
        self.delete_between(to, self.cursor);
    }

    /// Delete the character at the cursor, or join the next line to this one.
    pub fn delete(&mut self) {
        let to = self.after(self.cursor);
        self.delete_between(self.cursor, to);
    }

    /// Delete back to the start of the word.
    pub fn delete_word(&mut self) {
        let to = self.word_before(self.cursor);
        self.run = None;
        self.delete_between(to, self.cursor);
        self.run = None;
    }

    fn delete_between(&mut self, from: Position, to: Position) {
        if from >= to {
            return;
        }
        self.remember(Some(Run::Deleting));
        let rest = self.lines[to.line].split_off(to.at);
        self.lines.truncate_between(from.line, to.line);
        self.lines[from.line].truncate(from.at);
        self.lines[from.line].push_str(&rest);
        self.cursor = from;
        self.settle();
    }

    /// Tick or untick the checkbox of the cursor's line. A line without one
    /// gets an empty one. Returns false in the title, which has none.
    pub fn toggle_checkbox(&mut self) -> bool {
        if self.cursor.line == 0 {
            return false;
        }
        self.remember(None);
        let line = &mut self.lines[self.cursor.line];
        let indent = line.len() - line.trim_start_matches(' ').len();
        let (at, old, new) = match list_item(line) {
            Some(i) => match i.checkbox {
                Some(true) => (i.marker_end, 3, "[ ]"),
                Some(false) => (i.marker_end, 3, "[x]"),
                None => (i.marker_end, 0, "[ ] "),
            },
            None => (indent, 0, "- [ ] "),
        };
        line.replace_range(at..at + old, new);
        if self.cursor.at >= at + old {
            self.cursor.at += new.len() - old;
        }
        self.settle();
        true
    }

    /// Take back the last change. Returns false if there is none.
    pub fn undo(&mut self) -> bool {
        let Some(before) = self.undo.pop() else {
            return false;
        };
        let now = self.jump_to(before);
        self.redo.push(now);
        true
    }

    /// Make the last change that was taken back again.
    pub fn redo(&mut self) -> bool {
        let Some(after) = self.redo.pop() else {
            return false;
        };
        let now = self.jump_to(after);
        self.undo.push(now);
        true
    }

    fn jump_to(&mut self, to: Snapshot) -> Snapshot {
        self.run = None;
        self.aim = None;
        Snapshot {
            lines: std::mem::replace(&mut self.lines, to.lines),
            cursor: std::mem::replace(&mut self.cursor, to.cursor),
        }
    }

    /// Put the cursor between two characters. A change can join the characters
    /// around it to one, such as a letter and an accent typed after it.
    fn settle(&mut self) {
        let at = self.cursor.at;
        let line = self.line();
        if at < line.len() && !line.grapheme_indices(true).any(|(i, _)| i == at) {
            self.cursor.at = self
                .after(Position {
                    at: line
                        .grapheme_indices(true)
                        .map(|(i, _)| i)
                        .take_while(|i| *i < at)
                        .last()
                        .unwrap_or(0),
                    ..self.cursor
                })
                .at;
        }
    }

    // ── Moving the cursor ───────────────────────────────────────────

    fn go(&mut self, to: Position) {
        self.cursor = to;
        self.aim = None;
        self.run = None;
    }

    fn before(&self, p: Position) -> Position {
        let mut graphemes = self.lines[p.line][..p.at].grapheme_indices(true);
        match graphemes.next_back() {
            Some((at, _)) => Position { at, ..p },
            None if p.line > 0 => Position {
                line: p.line - 1,
                at: self.lines[p.line - 1].len(),
            },
            None => p,
        }
    }

    fn after(&self, p: Position) -> Position {
        match self.lines[p.line][p.at..].graphemes(true).next() {
            Some(g) => Position {
                at: p.at + g.len(),
                ..p
            },
            None if p.line + 1 < self.lines.len() => Position {
                line: p.line + 1,
                at: 0,
            },
            None => p,
        }
    }

    /// The start of the word before `p`, or the end of the line above.
    fn word_before(&self, p: Position) -> Position {
        let mut at = p.at;
        let mut in_word = false;
        for (i, g) in self.lines[p.line][..p.at].grapheme_indices(true).rev() {
            let blank = g.trim().is_empty();
            if blank && in_word {
                break;
            }
            in_word |= !blank;
            at = i;
        }
        if at == p.at {
            self.before(p)
        } else {
            Position { at, ..p }
        }
    }

    /// The end of the word after `p`, or the start of the line below.
    fn word_after(&self, p: Position) -> Position {
        let mut at = p.at;
        let mut in_word = false;
        for (i, g) in self.lines[p.line][p.at..].grapheme_indices(true) {
            let blank = g.trim().is_empty();
            if blank && in_word {
                break;
            }
            in_word |= !blank;
            at = p.at + i + g.len();
        }
        if at == p.at {
            self.after(p)
        } else {
            Position { at, ..p }
        }
    }

    pub fn move_left(&mut self) {
        self.go(self.before(self.cursor));
    }

    pub fn move_right(&mut self) {
        self.go(self.after(self.cursor));
    }

    pub fn move_word_left(&mut self) {
        self.go(self.word_before(self.cursor));
    }

    pub fn move_word_right(&mut self) {
        self.go(self.word_after(self.cursor));
    }

    /// To the start of the title.
    pub fn move_to_start(&mut self) {
        self.go(Position::default());
    }

    /// To the end of the text.
    pub fn move_to_end(&mut self) {
        let line = self.lines.len() - 1;
        self.go(Position {
            line,
            at: self.lines[line].len(),
        });
    }

    /// To the start of the row the cursor is on.
    pub fn move_to_row_start(&mut self, rows: &[Row]) {
        let (row, _) = self.locate(rows);
        self.go(self.place(rows, row, 0));
    }

    /// To the end of the row the cursor is on.
    pub fn move_to_row_end(&mut self, rows: &[Row]) {
        let (row, _) = self.locate(rows);
        self.go(self.place(rows, row, usize::MAX));
    }

    /// Move `by` rows down (up if negative), keeping the column. Past the last
    /// row it goes to the end of the text, and from a title without a text to
    /// the first line of it.
    pub fn move_rows(&mut self, rows: &[Row], by: isize) {
        let (row, column) = self.locate(rows);
        let aim = self.aim.unwrap_or(column);
        match row.checked_add_signed(by) {
            Some(to) if to < rows.len() => self.go(self.place(rows, to, aim)),
            Some(_) if self.lines.len() == 1 => {
                self.lines.push(String::new());
                self.go(Position { line: 1, at: 0 });
            }
            Some(_) => self.move_to_end(),
            None => self.move_to_start(),
        }
        self.aim = Some(aim);
    }

    /// The row and the column of the cursor in `rows`, the wrapped lines of
    /// this text.
    pub fn locate(&self, rows: &[Row]) -> (usize, usize) {
        let Position { line, at } = self.cursor;
        // Where a line is broken, the cursor is at the start of the next row.
        let row = rows
            .iter()
            .rposition(|r| r.line == line && r.bytes.start <= at)
            .unwrap_or(0);
        let column = rows.get(row).map_or(0, |r| {
            r.indent + columns(&self.lines[line][r.bytes.start..at.max(r.bytes.start)])
        });
        (row, column)
    }

    /// The place in row `row` that is closest to `column`, not beyond it.
    fn place(&self, rows: &[Row], row: usize, column: usize) -> Position {
        let r = &rows[row];
        let text = &self.lines[r.line][r.bytes.clone()];
        // The end of a row that is not the line's last is the start of the
        // next one, so the cursor stops before the last character.
        let last = rows.get(row + 1).is_none_or(|next| next.line != r.line);
        let mut at = r.bytes.start;
        let mut used = r.indent;
        for (i, g) in text.grapheme_indices(true) {
            used += columns(g);
            let end = r.bytes.start + i + g.len();
            if used > column || (end == r.bytes.end && !last) {
                break;
            }
            at = end;
        }
        Position { line: r.line, at }
    }
}

trait TruncateBetween {
    /// Remove the lines after `from` up to and including `to`.
    fn truncate_between(&mut self, from: usize, to: usize);
}

impl TruncateBetween for Vec<String> {
    fn truncate_between(&mut self, from: usize, to: usize) {
        if to > from {
            self.drain(from + 1..=to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An editor with `text` typed as one document: the title, then the text.
    /// "|" is the cursor.
    fn editor(text: &str) -> Editor {
        let at = text.find('|').expect("the text says where the cursor is");
        let clean = text.replacen('|', "", 1);
        let mut e = Editor::new("", "");
        e.lines = clean.split('\n').map(str::to_owned).collect();
        let before = &text[..at];
        e.cursor = Position {
            line: before.matches('\n').count(),
            at: before.len() - before.rfind('\n').map_or(0, |i| i + 1),
        };
        e
    }

    /// The text with "|" at the cursor.
    fn shown(e: &Editor) -> String {
        let mut lines = e.lines.clone();
        lines[e.cursor.line].insert(e.cursor.at, '|');
        lines.join("\n")
    }

    fn typed(e: &mut Editor, text: &str) {
        for c in text.chars() {
            match c {
                '\n' => e.newline(),
                c => e.type_char(c),
            };
        }
    }

    fn rows(text: &str, width: usize) -> Vec<String> {
        let lines = [text.to_owned()];
        wrap(&lines, width)
            .iter()
            .map(|r| format!("{}{}", " ".repeat(r.indent), &text[r.bytes.clone()]))
            .collect()
    }

    #[test]
    fn typing_starts_with_the_title_and_enter_goes_to_the_text() {
        let mut e = Editor::new("", "");
        assert!(e.is_blank());
        typed(&mut e, "Idea\nfirst\nsecond");
        assert_eq!((e.title(), e.text().as_str()), ("Idea", "first\nsecond"));
        assert_eq!(shown(&e), "Idea\nfirst\nsecond|");
        assert!(!e.is_blank());
        // An opened note continues at its end.
        let e = Editor::new("Idea", "a\r\n\tb");
        assert_eq!(shown(&e), "Idea\na\n    b|");
        assert_eq!(shown(&Editor::new("Idea", "")), "Idea|");
    }

    #[test]
    fn backspace_and_delete_take_one_character_and_join_lines() {
        let mut e = editor("Title\n|text");
        e.backspace();
        assert_eq!(shown(&e), "Title|text");
        e.delete();
        assert_eq!(shown(&e), "Title|ext");
        let mut e = editor("T\na|\nb\nc");
        e.delete();
        assert_eq!(shown(&e), "T\na|b\nc");
        // Characters made of several code points go at once: a family emoji, a
        // flag, an accent written separately.
        let mut e = editor("T\n👨‍👩‍👧🇮🇳e\u{301}|");
        for left in ["T\n👨‍👩‍👧🇮🇳|", "T\n👨‍👩‍👧|", "T\n|", "T|"] {
            e.backspace();
            assert_eq!(shown(&e), left);
        }
        // At either end nothing happens, and nothing is there to undo.
        let mut e = editor("|T");
        e.backspace();
        let mut end = editor("T|");
        end.delete();
        assert!(!e.undo() && !end.undo());
    }

    #[test]
    fn words_are_deleted_and_skipped_whole() {
        let mut e = editor("T\nfix the  search|");
        e.delete_word();
        assert_eq!(shown(&e), "T\nfix the  |");
        e.delete_word();
        assert_eq!(shown(&e), "T\nfix |");
        e.delete_word();
        e.delete_word();
        assert_eq!(shown(&e), "T|");

        let mut e = editor("One two\n  three|");
        for left in [
            "One two\n  |three",
            "One two\n|  three",
            "One two|\n  three",
        ] {
            e.move_word_left();
            assert_eq!(shown(&e), left);
        }
        let mut e = editor("One| two \nthree");
        for right in ["One two| \nthree", "One two |\nthree", "One two \n|three"] {
            e.move_word_right();
            assert_eq!(shown(&e), right);
        }
    }

    #[test]
    fn undo_goes_back_a_word_at_a_time() {
        let mut e = Editor::new("", "");
        typed(&mut e, "one two\nx");
        for before in ["one two\n|", "one two|", "one |", "|"] {
            assert!(e.undo());
            assert_eq!(shown(&e), before);
        }
        assert!(!e.undo());
        for after in ["one |", "one two|", "one two\n|", "one two\nx|"] {
            assert!(e.redo());
            assert_eq!(shown(&e), after);
        }
        assert!(!e.redo());

        // A run of Backspaces is one step, and a new change ends the redo.
        for _ in 0..3 {
            e.backspace();
        }
        assert_eq!(shown(&e), "one tw|");
        e.undo();
        assert_eq!(shown(&e), "one two\nx|");
        typed(&mut e, "y");
        assert!(!e.redo());
        // So is a paste, however long.
        e.paste("a b\nc d");
        e.undo();
        assert_eq!(shown(&e), "one two\nxy|");
        // Moving the cursor ends a run.
        typed(&mut e, "z");
        e.move_left();
        typed(&mut e, "w");
        e.undo();
        assert_eq!(shown(&e), "one two\nxy|z");
    }

    #[test]
    fn undo_keeps_only_so_many_steps() {
        let mut e = Editor::new("", "");
        for _ in 0..MAX_UNDO + 50 {
            e.paste("x");
        }
        let steps = std::iter::from_fn(|| e.undo().then_some(())).count();
        assert_eq!(steps, MAX_UNDO);
        assert_eq!(e.title().len(), 50);
    }

    #[test]
    fn lists_continue_themselves_and_end_on_an_empty_item() {
        for (start, next) in [
            ("- a", "- "),
            ("* a", "* "),
            ("  - a", "  - "),
            ("9. a", "10. "),
            ("1) a", "2) "),
            ("- [ ] a", "- [ ] "),
            ("- [x] a", "- [ ] "),
        ] {
            let mut e = editor(&format!("T\n{start}|"));
            e.newline();
            assert_eq!(shown(&e), format!("T\n{start}\n{next}|"));
            e.newline();
            assert_eq!(shown(&e), format!("T\n{start}\n|"), "the list ends");
        }
        // In the middle of an item, the rest becomes the next one.
        let mut e = editor("T\n- one |two");
        e.newline();
        assert_eq!(shown(&e), "T\n- one \n- |two");
        // Before the item's text, and in the title, it is a plain line break.
        let mut e = editor("T\n|- one");
        e.newline();
        assert_eq!(shown(&e), "T\n\n|- one");
        let mut e = editor("- T|");
        e.newline();
        assert_eq!(shown(&e), "- T\n|");
        // No lists: a dash in a sentence, a price, a rule.
        for line in ["-a", "3.5 a", "12345. a", "---", "-", "a - b", ""] {
            assert_eq!(list_item(line), None, "{line:?}");
        }
        // A paste is taken as it is.
        let mut e = editor("T\n|");
        e.paste("- a\n- b\n");
        assert_eq!(shown(&e), "T\n- a\n- b\n|");
    }

    #[test]
    fn a_checkbox_is_added_ticked_and_unticked() {
        let mut e = editor("T\n  bu|y milk");
        for line in [
            "  - [ ] bu|y milk",
            "  - [x] bu|y milk",
            "  - [ ] bu|y milk",
        ] {
            assert!(e.toggle_checkbox());
            assert_eq!(shown(&e), format!("T\n{line}"));
        }
        let mut e = editor("T\n3. |a");
        e.toggle_checkbox();
        assert_eq!(shown(&e), "T\n3. [ ] |a");
        let mut e = editor("T\n|- [x]");
        e.toggle_checkbox();
        assert_eq!(shown(&e), "T\n|- [ ]");
        e.undo();
        assert_eq!(shown(&e), "T\n|- [x]");
        let mut e = editor("Ti|tle");
        assert!(!e.toggle_checkbox());
        assert!(!e.undo());
    }

    #[test]
    fn tab_moves_list_items_and_types_spaces_elsewhere() {
        let mut e = editor("T\n- a|b");
        e.tab();
        assert_eq!(shown(&e), "T\n  - a|b");
        e.tab();
        e.back_tab();
        assert_eq!(shown(&e), "T\n  - a|b");
        e.back_tab();
        e.back_tab();
        assert_eq!(shown(&e), "T\n- a|b");
        e.undo();
        assert_eq!(shown(&e), "T\n  - a|b");

        let mut e = editor("T\na|b");
        e.tab();
        assert_eq!(shown(&e), "T\na    |b");
        let mut e = editor("T\n | b");
        e.back_tab();
        assert_eq!(shown(&e), "T\n|b");
        // From the title it goes to the text.
        let mut e = editor("  T|");
        e.back_tab();
        assert_eq!(shown(&e), "  T|");
        e.tab();
        assert_eq!(shown(&e), "  T\n|");
        let mut e = editor("|T\nabc");
        e.tab();
        assert_eq!(shown(&e), "T\n|abc");
    }

    #[test]
    fn a_note_changed_elsewhere_keeps_the_cursor_in_place() {
        let mut e = editor("Title\none\ntw|o");
        e.type_char('x');
        e.reload("New title", "one\ntwo\nthree");
        assert_eq!(shown(&e), "New title\none\ntwo|\nthree");
        assert!(!e.undo());
        // Never inside a character, and at the end if the line is gone.
        let mut e = editor("T\nab|c");
        e.reload("T", "a👨‍👩‍👧");
        assert_eq!(shown(&e), "T\na|👨‍👩‍👧");
        let mut e = editor("T\na\nb|");
        e.reload("T", "a");
        assert_eq!(shown(&e), "T\na|");
    }

    #[test]
    fn pasted_text_is_cleaned_and_cut_at_the_limit() {
        let mut e = editor("Title|");
        assert!(e.paste("\r\none\rtwo\n\tthree\u{1b}[31m\u{7}\u{202e}"));
        assert_eq!(shown(&e), "Title\none\ntwo\n    three[31m|");

        let mut e = editor("Title|");
        assert!(!e.paste(&format!("\n{}", "é".repeat(MAX_NOTE_TEXT))));
        assert_eq!(e.chars(), MAX_NOTE_TEXT);
        assert!(!e.type_char('x'));
        assert!(!e.newline());
        assert_eq!(e.chars(), MAX_NOTE_TEXT);
        e.backspace();
        assert!(e.type_char('x'));
    }

    #[test]
    fn rows_break_at_spaces_and_line_up_under_a_list_item() {
        assert_eq!(rows("one two three", 7), ["one two ", "three"]);
        assert_eq!(rows("one two  three", 7), ["one two  ", "three"]);
        assert_eq!(rows("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(rows("a abcdefghij", 4), ["a ", "abcd", "efgh", "ij"]);
        assert_eq!(rows("", 4), [""]);
        assert_eq!(rows("      ", 2), ["      "], "spaces are not seen");
        assert_eq!(
            rows("- [ ] one two three", 14),
            ["- [ ] one two ", "      three"]
        );
        assert_eq!(rows("  indented text", 12), ["  indented ", "  text"]);
        // A word that fits on the first row but not beside the indentation.
        assert_eq!(
            rows("- [ ] a bcdefghijkl", 16),
            ["- [ ] a ", "      bcdefghijk", "      l"]
        );
        // Too narrow for that.
        assert_eq!(rows("- [ ] one two", 9), ["- [ ] one ", "two"]);
        // Wide characters take two columns.
        assert_eq!(rows("日本語です", 4), ["日本", "語で", "す"]);
        assert_eq!(rows("日", 1), ["日"]);
        assert_eq!(clip("日本語です", 5), "日本…");
        assert_eq!(clip("日本", 4), "日本");
        assert_eq!(clip("abc", 0), "");
        assert_eq!(end_of("日本語です", 5), "です");
        assert_eq!(end_of("日本", 4), "日本");
        assert_eq!(end_of("abc", 0), "");
    }

    #[test]
    fn up_and_down_follow_the_rows_and_keep_the_column() {
        let mut e = editor("Title\none two three\nx\nlonger| line");
        let all = |e: &Editor| wrap(e.lines(), 8);
        for up in [
            "Title\none two three\nx|\nlonger line",
            "Title\none two three|\nx\nlonger line",
            "Title\none tw|o three\nx\nlonger line",
            "Title|\none two three\nx\nlonger line",
            "|Title\none two three\nx\nlonger line",
        ] {
            e.move_rows(&all(&e), -1);
            assert_eq!(shown(&e), up);
        }
        for down in [
            "Title\none tw|o three\nx\nlonger line",
            "Title\none two three|\nx\nlonger line",
        ] {
            e.move_rows(&all(&e), 1);
            assert_eq!(shown(&e), down);
        }
        e.move_rows(&all(&e), 100);
        assert_eq!(shown(&e), "Title\none two three\nx\nlonger line|");

        // Home and End stay on the row.
        let mut e = editor("Title\none t|wo three");
        e.move_to_row_end(&all(&e));
        assert_eq!(shown(&e), "Title\none two| three");
        e.move_to_row_start(&all(&e));
        assert_eq!(shown(&e), "Title\n|one two three");
        // Down from a title alone starts the text.
        let mut e = editor("Ti|tle");
        e.move_rows(&all(&e), 1);
        assert_eq!(shown(&e), "Title\n|");
        assert_eq!(e.text(), "");
    }

    /// Whatever keys are pressed, in whatever order, with whatever characters
    /// and width: nothing panics, the cursor stays between two characters and
    /// on the screen, the rows are the whole text, and undoing everything
    /// leads back to the start.
    #[test]
    fn random_keys_never_break_the_text() {
        const PIECES: [&str; 14] = [
            "a",
            "b c",
            " ",
            "\n",
            "é",
            "e\u{301}",
            "\u{301}",
            "日本",
            "👨‍👩‍👧",
            "🇮🇳",
            "- [ ] x",
            "12. y",
            "\t",
            "\u{200d}",
        ];
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for round in 0..300 {
            let width = 1 + random(24);
            let mut e = Editor::new("Start", "one\n- two");
            let start = e.lines.clone();
            for _ in 0..120 {
                let rows = wrap(e.lines(), width);
                match random(24) {
                    0..=4 => _ = e.paste(PIECES[random(PIECES.len())]),
                    5 | 6 => {
                        for c in PIECES[random(PIECES.len())].chars() {
                            e.type_char(c);
                        }
                    }
                    7 => _ = e.newline(),
                    8 | 9 => e.backspace(),
                    10 => e.delete(),
                    11 => e.delete_word(),
                    12 => _ = e.toggle_checkbox(),
                    13 => _ = e.undo(),
                    14 => _ = e.redo(),
                    15 => e.move_left(),
                    16 => e.move_right(),
                    17 => e.move_word_left(),
                    18 => e.move_word_right(),
                    19 => e.move_rows(&rows, random(7) as isize - 3),
                    20 => e.move_to_row_start(&rows),
                    21 => _ = e.tab(),
                    22 => e.back_tab(),
                    _ => e.move_to_row_end(&rows),
                }

                let Position { line, at } = e.cursor;
                let text = &e.lines[line];
                assert!(
                    at == text.len() || text.grapheme_indices(true).any(|(i, _)| i == at),
                    "round {round}: cursor at {at} in {text:?}"
                );
                let rows = wrap(e.lines(), width);
                let (row, column) = e.locate(&rows);
                assert!(rows[row].line == line && rows[row].bytes.start <= at);
                assert!(at <= rows[row].bytes.end, "{:?} {at}", rows[row]);
                let trailing = text[rows[row].bytes.clone()].trim_end();
                assert!(
                    column <= width.max(2) || at > rows[row].bytes.start + trailing.len(),
                    "round {round}: column {column} of {width} in {text:?}"
                );
                for (n, line) in e.lines.iter().enumerate() {
                    let whole: String = rows
                        .iter()
                        .filter(|r| r.line == n)
                        .map(|r| &line[r.bytes.clone()])
                        .collect();
                    assert_eq!(&whole, line);
                    assert!(!line.contains(['\n', '\r', '\t']));
                }
            }
            while e.undo() {}
            if e.undo.is_empty() && e.redo.len() < MAX_UNDO {
                // Moving down from a title alone adds a line without an undo
                // step; it is empty, so the note is the same.
                let mut lines = e.lines.clone();
                while lines.len() > start.len() && lines.last().is_some_and(String::is_empty) {
                    lines.pop();
                }
                assert_eq!(lines, start, "round {round}");
            }
        }
    }
}
