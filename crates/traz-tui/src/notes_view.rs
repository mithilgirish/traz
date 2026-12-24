//! Draws the notes page: the list, and the sheet on which the selected note is
//! read and written. A narrow terminal shows one of them at a time.

use std::ops::Range;

use chrono::{DateTime, Datelike, Local, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap};
use traz_core::note::{MAX_NOTE_TEXT, Note, NoteState};
use traz_db::{NOTE_TRASH_DAYS, note_time_left};

use crate::app::App;
use crate::editor::{Editor, Row, clip, columns, list_item, wrap};
use crate::notes::{Focus, NotesPage, VIEWS, who};
use crate::pixels::{CUBY, Eyes, Picture, Pose, cuby};
use crate::timeline::agent_color;
use crate::ui::Theme;

/// From this width on, the sheet is beside the list.
pub(crate) const SPLIT_WIDTH: u16 = 84;
/// The widest text on the sheet. Longer lines are hard to follow.
const TEXT_WIDTH: u16 = 90;
/// Columns for the time in the list: "59m ago", "Dec 2025".
const TIME_WIDTH: usize = 8;
/// How much of a note must be used before the sheet says how much is left.
const NEARLY_FULL: usize = MAX_NOTE_TEXT / 10 * 8;

/// Draw the page.
pub fn draw(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    f.render_widget(
        Block::default().style(Style::default().bg(theme.bg_dark)),
        area,
    );
    let page = &app.notes;
    let on_sheet = matches!(page.focus, Focus::Read | Focus::Write);
    if page.all.is_empty() && !on_sheet {
        draw_welcome(f, app, theme, area);
    } else if page.single || (on_sheet && area.width < SPLIT_WIDTH) {
        draw_sheet(f, app, theme, area);
    } else if area.width < SPLIT_WIDTH {
        draw_list(f, app, theme, area);
    } else {
        let list = (area.width * 2 / 5).clamp(38, 60);
        let [list, sheet] =
            Layout::horizontal([Constraint::Length(list), Constraint::Min(0)]).areas(area);
        draw_list(f, app, theme, list);
        draw_sheet(f, app, theme, sheet);
    }
}

pub(crate) fn muted(theme: &Theme) -> Style {
    Style::default().fg(theme.text_muted)
}

pub(crate) fn key_style(theme: &Theme) -> Style {
    Style::default().fg(theme.blue).add_modifier(Modifier::BOLD)
}

fn view_name(view: NoteState) -> &'static str {
    match view {
        NoteState::Open => "Open",
        NoteState::Done => "Done",
        NoteState::Deleted => "Deleted",
    }
}

/// A short time for the list: within the hour how long ago it was, today the
/// time, and otherwise the day.
pub(crate) fn short_time(at: DateTime<Utc>, now: DateTime<Local>) -> String {
    let at = at.with_timezone(&Local);
    let minutes = now.signed_duration_since(at).num_minutes();
    if minutes < 1 {
        "just now".into()
    } else if minutes < 60 {
        format!("{minutes}m ago")
    } else if at.date_naive() == now.date_naive() {
        at.format("%H:%M").to_string()
    } else if at.year() == now.year() {
        at.format("%b %-d").to_string()
    } else {
        at.format("%b %Y").to_string()
    }
}

/// The same for the sheet, where there is room for the day and the time.
pub(crate) fn long_time(at: DateTime<Utc>, now: DateTime<Local>) -> String {
    let at = at.with_timezone(&Local);
    if at.year() != now.year() {
        at.format("%b %-d, %Y").to_string()
    } else if at.date_naive() != now.date_naive() {
        at.format("%b %-d, %H:%M").to_string()
    } else {
        short_time(at.to_utc(), now)
    }
}

// ── The list ────────────────────────────────────────────────────────

fn draw_list(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let page = &app.notes;
    let [_, tabs, search, list] = Layout::vertical([
        Constraint::Length(u16::from(area.height >= 12)),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);
    f.render_widget(tabs_line(page, theme), tabs);
    if !page.query.is_empty() {
        let search_style = Style::default().fg(theme.green);
        let width = usize::from(search.width).saturating_sub(4);
        f.render_widget(
            Line::from(vec![
                Span::styled("  /", search_style.add_modifier(Modifier::BOLD)),
                Span::styled(clip(&page.query, width), search_style),
            ]),
            search,
        );
    }

    let notes = page.listed(page.view);
    if notes.is_empty() {
        let list = Rect {
            x: list.x + 2.min(list.width),
            width: list.width.saturating_sub(3),
            ..list
        };
        let text = Paragraph::new(nothing_listed(page, theme)).wrap(Wrap { trim: false });
        f.render_widget(text, list);
        return;
    }

    // Every row of the list, and which of them are the selected note.
    let now = Local::now();
    let width = usize::from(list.width);
    let label_width = notes
        .iter()
        .map(|n| n.label().len())
        .max()
        .unwrap_or(0)
        .max(2);
    let pinned = page.view == NoteState::Open && notes[0].pinned;
    let mut rows: Vec<Line> = Vec::new();
    let mut selected = 0..0;
    for (i, note) in notes.iter().enumerate() {
        if pinned && i == 0 {
            let style = Style::default().fg(theme.yellow);
            rows.push(Line::styled("  Pinned", style.add_modifier(Modifier::BOLD)));
        } else if pinned && !note.pinned && notes[i - 1].pinned {
            rows.push(Line::raw(""));
            rows.push(Line::styled(
                "  Notes",
                muted(theme).add_modifier(Modifier::BOLD),
            ));
        }
        let is_selected = page.selected == Some(note.id);
        if is_selected {
            // The heading above the first note is shown with it.
            let first = if i == 0 { 0 } else { rows.len() };
            selected = first..rows.len() + 2;
        }
        rows.extend(card(
            page,
            note,
            is_selected,
            label_width,
            width,
            theme,
            now,
        ));
    }

    let height = usize::from(list.height);
    let total = rows.len();
    let mut first = app.notes.list_scroll;
    first = first.max(selected.end.saturating_sub(height));
    first = first.min(selected.start).min(total.saturating_sub(height));
    app.notes.list_scroll = first;
    for (y, row) in rows.iter().skip(first).take(height).enumerate() {
        f.render_widget(row, line_at(list, y as u16));
    }
    draw_scrollbar(f, theme, list, total, first);
}

/// The line `y` of `area`.
pub(crate) fn line_at(area: Rect, y: u16) -> Rect {
    Rect {
        y: area.y + y,
        height: 1,
        ..area
    }
}

/// "Open 3   Done 12   Deleted 1", with the numbers of notes that match.
fn tabs_line<'a>(page: &NotesPage, theme: &Theme) -> Line<'a> {
    let mut spans = vec![Span::raw("  ")];
    for view in VIEWS {
        let count = page.listed(view).len();
        let (name, number) = if view == page.view {
            let active = Style::default()
                .fg(theme.text_main)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
            (active, Style::default().fg(theme.blue))
        } else {
            (muted(theme), muted(theme))
        };
        spans.push(Span::styled(view_name(view), name));
        spans.push(Span::styled(format!(" {count}   "), number));
    }
    Line::from(spans)
}

/// The two rows of a note: number, title and time; then the start of its text
/// and who wrote it.
fn card<'a>(
    page: &NotesPage,
    note: &Note,
    selected: bool,
    label_width: usize,
    width: usize,
    theme: &Theme,
    now: DateTime<Local>,
) -> [Line<'a>; 2] {
    let fresh = page.is_fresh(note.id);
    let label = if fresh {
        Style::default()
            .fg(theme.green)
            .add_modifier(Modifier::BOLD)
    } else if selected {
        key_style(theme)
    } else {
        muted(theme)
    };
    let mut title = Style::default().fg(theme.text_main);
    if selected {
        title = title.add_modifier(Modifier::BOLD);
    }
    let (time, right, right_style) = match page.view {
        NoteState::Open | NoteState::Done => (
            note.done_at.unwrap_or(note.updated_at),
            who(&note.updated_by).to_owned(),
            Style::default().fg(match agent_color(&note.updated_by, theme) {
                // Yours are the plain ones; a colour is an agent's.
                color if color == theme.text_main => theme.text_muted,
                color => color,
            }),
        ),
        NoteState::Deleted => (
            note.deleted_at.unwrap_or(note.updated_at),
            note_time_left(note),
            muted(theme),
        ),
    };

    // "▍n3  " before the text, one column free after it.
    let text_width = width.saturating_sub(label_width + 4);
    let bar = Span::styled(
        if selected { "▍" } else { " " },
        Style::default().fg(theme.blue),
    );
    let row = |left: Vec<Span<'a>>, text: &str, style: Style, right: Span<'a>| {
        // The right side goes if it would leave little of the text.
        let right_width = columns(&right.content);
        let room = text_width.saturating_sub(right_width + 2);
        let right_fits = room >= 12;
        let text = clip(text, if right_fits { room } else { text_width });
        let mut spans = left;
        let gap = if right_fits {
            text_width - right_width - columns(&text)
        } else {
            0
        };
        spans.push(Span::styled(text, style));
        if right_fits {
            spans.push(Span::raw(" ".repeat(gap)));
            spans.push(right);
        }
        let line = Line::from(spans);
        if selected {
            let on_sheet = matches!(page.focus, Focus::Read | Focus::Write);
            line.style(Style::default().bg(if on_sheet {
                theme.panel_bg
            } else {
                theme.sel_bg
            }))
        } else {
            line
        }
    };
    let time = short_time(time, now);
    [
        row(
            vec![
                bar.clone(),
                Span::styled(format!("{:<label_width$}  ", note.label()), label),
            ],
            &note.title,
            title,
            Span::styled(format!("{time:>TIME_WIDTH$}"), muted(theme)),
        ),
        row(
            vec![bar, Span::raw(" ".repeat(label_width + 2))],
            &note.preview(),
            muted(theme),
            Span::styled(clip(&right, 14), right_style),
        ),
    ]
}

/// What to say, and do, when no note is on this tab.
fn nothing_listed<'a>(page: &NotesPage, theme: &Theme) -> Vec<Line<'a>> {
    let heading = Style::default()
        .fg(theme.text_main)
        .add_modifier(Modifier::BOLD);
    let press = |key: &'static str, what: String| {
        Line::from(vec![
            Span::styled(key, key_style(theme)),
            Span::styled(format!(" {what}"), muted(theme)),
        ])
    };
    let mut lines = Vec::new();
    if !page.query.is_empty() {
        let view = view_name(page.view).to_lowercase();
        lines.push(Line::styled(
            format!("No {view} note has \"{}\"", clip(&page.query, 40)),
            heading,
        ));
        lines.push(Line::raw(""));
        for view in VIEWS {
            let count = page.listed(view).len();
            if view != page.view && count > 0 {
                let view = view_name(view).to_lowercase();
                let notes = if count == 1 { "note has" } else { "notes have" };
                lines.push(Line::styled(
                    format!("{count} {view} {notes} it: ←/→"),
                    muted(theme),
                ));
            }
        }
        lines.push(press("Esc", "clears the search".into()));
        return lines;
    }
    match page.view {
        NoteState::Open => {
            lines.push(Line::styled("Nothing open", heading));
            lines.push(Line::raw(""));
            lines.push(press("n", "writes a new note".into()));
        }
        NoteState::Done => {
            lines.push(Line::styled("Nothing done yet", heading));
            lines.push(Line::raw(""));
            lines.push(press("Space", "ticks a note off, or opens it again".into()));
        }
        NoteState::Deleted => {
            lines.push(Line::styled("No deleted notes", heading));
            lines.push(Line::raw(""));
            lines.push(Line::styled(
                format!("A deleted note stays here for {NOTE_TRASH_DAYS} days."),
                muted(theme),
            ));
        }
    }
    lines
}

/// Before the first note: what notes are for, and how to write one.
fn draw_welcome(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let heading = Style::default()
        .fg(theme.text_main)
        .add_modifier(Modifier::BOLD);
    let way = |how: &'static str, what: &'static str| {
        Line::from(vec![
            Span::styled(format!("{how:<24}"), key_style(theme)),
            Span::styled(what, muted(theme)),
        ])
    };
    let lines = vec![
        Line::styled("No notes yet", heading),
        Line::raw(""),
        Line::styled(
            "Keep rough ideas, to-dos and reminders here. You and your AI",
            muted(theme),
        ),
        Line::styled(
            "agents can read and write them, and point to one: \"do n3\".",
            muted(theme),
        ),
        Line::raw(""),
        way("n", "write your first note"),
        way("traz note \"an idea\"", "write one from the command line"),
        way("\"save this as a note\"", "say this to your AI agent"),
    ];
    draw_in_the_middle(f, app, theme, area, lines);
}

/// `lines` in the middle of an empty page, with Cuby above them if there is room.
pub(crate) fn draw_in_the_middle(
    f: &mut Frame,
    app: &App,
    theme: &Theme,
    area: Rect,
    mut lines: Vec<Line>,
) {
    let (columns, rows) = (CUBY.0 as u16, CUBY.1 as u16 / 2);
    let fits = area.height >= lines.len() as u16 + rows + 3;
    let shows_cuby = app.settings.cuby && fits;
    if shows_cuby {
        let place = vec![Line::raw(""); usize::from(rows) + 1];
        lines.splice(0..0, place);
    }

    let width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let [_, middle, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(lines.len() as u16),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [_, block, _] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(width.min(area.width)),
        Constraint::Fill(1),
    ])
    .areas(middle);
    f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), block);
    if shows_cuby {
        let mut picture = Picture::new(CUBY.0, CUBY.1, theme.bg_dark);
        let pose = Pose {
            eyes: Eyes::Happy,
            ..Pose::default()
        };
        let color = app.room.pet.color_on(theme.bg_dark);
        cuby(&mut picture, 0, 0, color, pose);
        let place = Rect::new(block.x, block.y, columns.min(block.width), rows);
        picture.draw(f.buffer_mut(), place, 0, 0);
    }
}

// ── The sheet ───────────────────────────────────────────────────────

fn draw_sheet(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let page = &app.notes;
    // While reading, a note is laid out as it is while writing, so that
    // nothing moves when the writing starts.
    let shown;
    let (editor, note) = match (&page.draft, page.note()) {
        (Some(draft), _) => (&draft.editor, draft.note.as_ref()),
        (None, Some(note)) => {
            shown = Editor::new(&note.title, &note.text);
            (&shown, Some(note))
        }
        (None, None) => return,
    };
    let writing = page.draft.is_some();

    f.render_widget(
        Block::default().style(Style::default().bg(theme.panel_bg)),
        area,
    );
    let text = Rect {
        x: area.x + 3.min(area.width),
        y: area.y + 1.min(area.height),
        width: area.width.saturating_sub(6).min(TEXT_WIDTH),
        height: area.height.saturating_sub(2),
    };
    let (width, height) = (usize::from(text.width).max(1), usize::from(text.height));

    // The title, a line about the note, an empty line, and the text.
    const HEAD: usize = 2;
    let rows = wrap(editor.lines(), width);
    let title_rows = rows.iter().take_while(|r| r.line == 0).count();
    let only_title = rows.len() == title_rows;
    let total = rows.len() + HEAD + usize::from(only_title);
    let cursor = writing.then(|| {
        let (row, column) = editor.locate(&rows);
        let head = if row < title_rows { 0 } else { HEAD };
        (row + head, column)
    });

    let mut first = page.scroll;
    if let Some((row, _)) = cursor {
        first = first.max((row + 1).saturating_sub(height)).min(row);
    }
    first = first.min(total.saturating_sub(height));

    let now = Local::now();
    for y in 0..height.min(total - first) {
        let at = line_at(text, y as u16);
        let row = first + y;
        if row == title_rows {
            f.render_widget(about(note, theme, width, now), at);
        } else if row > title_rows && only_title {
            if row == total - 1 {
                let hint = match (writing, note.map(Note::state)) {
                    (true, _) => "Enter starts the text",
                    (false, Some(NoteState::Deleted)) => "No text",
                    (false, _) => "No text. Press e to write some",
                };
                let style = muted(theme).add_modifier(Modifier::ITALIC);
                f.render_widget(Line::styled(hint, style), at);
            }
        } else if row != title_rows + 1 {
            let row = &rows[if row < title_rows { row } else { row - HEAD }];
            let line = &editor.lines()[row.line];
            if row.line == 0 && line.is_empty() {
                let style = muted(theme).add_modifier(Modifier::BOLD);
                f.render_widget(Line::styled("Title", style), at);
                continue;
            }
            let indent = (row.indent as u16).min(at.width);
            let at = Rect {
                x: at.x + indent,
                width: at.width - indent,
                ..at
            };
            f.render_widget(styled_row(line, row, theme), at);
        }
    }

    if let Some((row, column)) = cursor
        && height > 0
    {
        let x = text.x + (column as u16).min(text.width);
        f.set_cursor_position(Position {
            x: x.min(area.right().saturating_sub(1)),
            y: text.y + (row - first) as u16,
        });
    }

    // A bar at the edge, so that it is clear where the keys go.
    let bar = match page.focus {
        Focus::Write => Some(theme.green),
        Focus::Read => Some(theme.pink),
        Focus::List | Focus::Search => None,
    };
    if let Some(color) = bar {
        let edge = Rect {
            width: area.width.min(1),
            ..area
        };
        for y in 0..area.height {
            let style = Style::default().fg(color);
            f.render_widget(Line::styled("▍", style), line_at(edge, y));
        }
    }
    let used = editor.text().chars().count();
    if writing && used >= NEARLY_FULL && area.height > 1 {
        let left = format!("{used} of {MAX_NOTE_TEXT} characters   ");
        let style = Style::default().fg(theme.yellow);
        f.render_widget(
            Line::styled(left, style).right_aligned(),
            line_at(area, area.height - 1),
        );
    }
    draw_scrollbar(
        f,
        theme,
        Rect {
            y: text.y,
            height: text.height,
            ..area
        },
        total,
        first,
    );
    app.notes.scroll = first;
    app.notes.sheet = (width, height);
}

/// "n3  by you Dec 22, 14:05  •  pinned  •  changed by claude-code 5m ago".
fn about<'a>(note: Option<&Note>, theme: &Theme, width: usize, now: DateTime<Local>) -> Line<'a> {
    let Some(note) = note else {
        return Line::styled("New note", muted(theme));
    };
    let name = |author: &str| {
        let color = agent_color(author, theme);
        Span::styled(who(author).to_owned(), Style::default().fg(color))
    };
    let plain = |text: String| Span::styled(text, muted(theme));
    let coloured = |text: String, color: Color| Span::styled(text, Style::default().fg(color));

    let mut line = vec![
        Span::styled(note.label(), key_style(theme)),
        plain("  by ".into()),
        name(&note.author),
    ];
    let mut parts = Vec::new();
    if let Some(at) = note.deleted_at {
        // This matters more than when it was written, and there is little room.
        let deleted = format!("deleted {}, {}", long_time(at, now), note_time_left(note));
        parts.push(vec![coloured(deleted, theme.red)]);
    } else {
        line.push(plain(format!(" {}", long_time(note.created_at, now))));
        if note.pinned {
            parts.push(vec![coloured("pinned".into(), theme.yellow)]);
        }
        if let Some(at) = note.done_at {
            let done = format!("done {}", long_time(at, now));
            parts.push(vec![coloured(done, theme.green)]);
        }
        if note.revision > 1 {
            parts.push(vec![
                plain("changed by ".into()),
                name(&note.updated_by),
                plain(format!(" {}", long_time(note.updated_at, now))),
            ]);
        }
    }

    // An agent's name can be long.
    let mut room = width;
    for span in &mut line {
        let text = clip(&span.content, room);
        room -= columns(&text);
        span.content = text.into();
    }
    for mut part in parts {
        part.insert(0, plain("  •  ".into()));
        let size: usize = part.iter().map(|span| columns(&span.content)).sum();
        // Half of a part says nothing.
        if size <= room {
            room -= size;
            line.extend(part);
        }
    }
    Line::from(line)
}

/// A row of the title or the text. List markers, checkboxes and headings stand
/// out, but every character stays in its place: the row is also what is edited.
fn styled_row<'a>(line: &'a str, row: &Row, theme: &Theme) -> Line<'a> {
    let plain = Style::default().fg(theme.text_main);
    let strong = |color: Color| Style::default().fg(color).add_modifier(Modifier::BOLD);
    let mut parts: Vec<(Range<usize>, Style)> = Vec::new();
    if row.line == 0 {
        parts.push((0..line.len(), strong(theme.text_main)));
    } else if let Some(item) = list_item(line) {
        parts.push((0..item.marker_end, strong(theme.blue)));
        let text = match item.checkbox {
            Some(true) => {
                parts.push((item.marker_end..item.text_start, strong(theme.green)));
                muted(theme).add_modifier(Modifier::CROSSED_OUT)
            }
            Some(false) => {
                parts.push((item.marker_end..item.text_start, strong(theme.yellow)));
                plain
            }
            None => plain,
        };
        parts.push((item.text_start..line.len(), text));
    } else if is_heading(line) {
        parts.push((0..line.len(), strong(theme.blue)));
    } else {
        parts.push((0..line.len(), plain));
    }

    let spans: Vec<Span> = parts
        .into_iter()
        .filter_map(|(part, style)| {
            let start = part.start.max(row.bytes.start);
            let end = part.end.min(row.bytes.end);
            (start < end).then(|| Span::styled(&line[start..end], style))
        })
        .collect();
    Line::from(spans)
}

/// "# Heading" to "###### Heading".
fn is_heading(line: &str) -> bool {
    let text = line.trim_start_matches('#');
    (1..=6).contains(&(line.len() - text.len())) && text.starts_with(' ')
}

/// At the right edge of `area`, if not all of its `total` rows are shown.
pub(crate) fn draw_scrollbar(f: &mut Frame, theme: &Theme, area: Rect, total: usize, first: usize) {
    let height = usize::from(area.height);
    if total <= height || area.width == 0 || height == 0 {
        return;
    }
    let mut state = ScrollbarState::new(total - height)
        .position(first)
        .viewport_content_length(height);
    f.render_stateful_widget(
        Scrollbar::new(ScrollbarOrientation::VerticalRight)
            .begin_symbol(None)
            .end_symbol(None)
            .track_symbol(None)
            .thumb_symbol("▐")
            .thumb_style(muted(theme)),
        area,
        &mut state,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notes::tests::Page;
    use crate::notes::{Focus, paste};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::layout::Position;

    /// The whole screen as text, and where the cursor is.
    fn screen(page: &mut Page, width: u16, height: u16) -> (Vec<String>, Position) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, page)).unwrap();
        let cursor = terminal.get_cursor_position().unwrap();
        let buffer = terminal.backend().buffer();
        let lines = (0..height).map(|y| {
            let cells = (0..width).map(|x| buffer[(x, y)].symbol());
            cells.collect::<String>().trim_end().to_owned()
        });
        (lines.collect(), cursor)
    }

    fn text(page: &mut Page, width: u16, height: u16) -> String {
        screen(page, width, height).0.join("\n")
    }

    #[tokio::test]
    async fn the_list_is_beside_the_selected_note() {
        let mut page = Page::with(&["Buy milk", "Release plan", "Try Redis"]).await;
        page.type_keys("Gp").await;
        page.type_keys("e\n- [ ] measure\u{1b}").await;
        page.type_keys("j k").await;
        page.status_message = None;
        let lines = screen(&mut page, 120, 20).0;
        assert!(lines[0].contains("Timeline"), "{}", lines[0]);
        assert!(lines[0].contains("Notes 2"), "{}", lines[0]);
        assert!(
            lines[2].contains("Open 2   Done 1   Deleted 0"),
            "{}",
            lines[2]
        );
        // Below the header, which has "Notes" in it, too.
        let row = |what: &str| (2..20).find(|y| lines[*y].contains(what)).unwrap();
        assert!(row(" Pinned") < row("n1  Try Redis"));
        assert!(row("n1  Try Redis") < row(" Notes"));
        assert!(row(" Notes") < row("n2  Release plan"));
        // The text without its marks in the list, and as it is on the sheet.
        let line = &lines[row("n1  Try Redis") + 1];
        assert!(line.contains("  measure ") && !line.contains('['), "{line}");
        assert!(lines.iter().any(|l| l.contains("- [ ] measure")));
        assert!(lines[19].contains("[01/02]"), "{}", lines[19]);
    }

    #[tokio::test]
    async fn a_narrow_terminal_shows_the_list_or_the_note() {
        let mut page = Page::with(&["Buy milk", "Try Redis"]).await;
        page.type_keys("e\nwhole or skimmed?\u{1b}").await;
        let list = text(&mut page, 60, 16);
        assert!(list.contains("n2  Buy milk") && list.contains("n1  Try Redis"));
        page.type_keys("\n").await;
        let note = text(&mut page, 60, 16);
        assert!(note.contains("whole or skimmed?"), "{note}");
        assert!(!note.contains("Try Redis"), "{note}");
    }

    #[tokio::test]
    async fn the_cursor_stays_in_view_and_the_note_follows_it() {
        let mut page = Page::with(&["Long"]).await;
        page.type_keys("e\n").await;
        let lines: Vec<String> = (1..=60).map(|i| format!("line {i} 日本語 é")).collect();
        paste(&mut page, &lines.join("\n"));
        for (width, height) in [(120, 24), (60, 12), (84, 8)] {
            let (lines, cursor) = screen(&mut page, width, height);
            let line = &lines[usize::from(cursor.y)];
            assert!(line.contains("line 60 "), "{width}x{height}: {line}");
            assert!(cursor.x < width && cursor.y < height - 1);
        }
        // Reading starts at the top again.
        page.type_keys("\u{1b}\n").await;
        assert!(text(&mut page, 60, 12).contains("line 1 "));
    }

    #[tokio::test]
    async fn a_deleted_note_says_how_long_it_is_kept() {
        let mut page = Page::with(&["a", "b", "c"]).await;
        page.type_keys("dll").await;
        let deleted = text(&mut page, 100, 24);
        assert!(
            deleted.contains("deleted just now, 30 days left"),
            "{deleted}"
        );
        // The question names the note, over the page that it is about.
        page.type_keys("d").await;
        let lines = screen(&mut page, 100, 24).0;
        let question = lines.join("\n");
        assert!(question.contains("Delete n3 for good?"), "{question}");
        assert!(lines[23].contains("[01/01]"), "{}", lines[23]);
    }

    #[tokio::test]
    async fn an_empty_page_says_what_to_do() {
        let mut page = Page::with(&[]).await;
        for (width, height) in [(120, 30), (80, 24)] {
            let welcome = text(&mut page, width, height);
            assert!(welcome.contains("n "), "{welcome}");
            assert!(welcome.contains("traz note"), "{welcome}");
            assert!(welcome.contains('▀'), "Cuby is there:\n{welcome}");
        }
        // Not without room for all of it, and not if it is off.
        assert!(!text(&mut page, 80, 16).contains('▀'));
        page.settings.cuby = false;
        assert!(!text(&mut page, 120, 30).contains('▀'));
        let mut page = Page::with(&["a"]).await;
        page.type_keys("/xyz").await;
        assert!(text(&mut page, 120, 30).contains("xyz"));
        page.type_keys("\u{1b}l").await;
        assert!(text(&mut page, 120, 30).contains("Nothing"));
    }

    /// Terminals can be resized to anything.
    #[tokio::test]
    async fn every_size_can_be_drawn() {
        let mut page = Page::with(&["👩‍💻 日本語のタイトル", "one"]).await;
        page.type_keys("Gp").await;
        page.type_keys("e\n").await;
        paste(
            &mut page,
            &"- [x] some words 日本語 👩‍💻\n\n# Heading\n".repeat(20),
        );
        for focus in [Focus::Write, Focus::Read, Focus::List, Focus::Search] {
            match focus {
                Focus::Write => {}
                Focus::Read => page.type_keys("\u{1b}\n").await,
                Focus::List => page.type_keys("\u{1b}").await,
                Focus::Search => page.type_keys("/o").await,
            }
            assert_eq!(page.notes.focus, focus);
            for width in [1, 2, 3, 5, 9, 15, 30, 60, 83, 84, 85, 100, 119, 120, 200] {
                for height in [1, 2, 3, 4, 5, 7, 10, 24, 60] {
                    let (_, cursor) = screen(&mut page, width, height);
                    assert!(
                        cursor.x < width && cursor.y < height,
                        "{focus:?} {width}x{height}: {cursor:?}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn the_line_about_a_note_has_only_whole_parts() {
        let page = Page::with(&["a"]).await;
        let change = traz_db::NoteChange {
            pinned: Some(true),
            append: Some("b"),
            ..Default::default()
        };
        let note = page.db.save_note(Some(1), &change, "codex").await.unwrap();
        let theme = Theme::dark();
        let about = |note: &Note, width| {
            let line = super::about(Some(note), &theme, width, Local::now()).to_string();
            assert!(columns(&line) <= width, "{width}: {line}");
            line
        };
        let all = "n1  by you just now  •  pinned  •  changed by codex just now";
        assert_eq!(about(&note.note, 60), all);
        for width in 19..60 {
            let line = about(&note.note, width);
            let whole = |part: &str| all.split("  •  ").any(|p| p == part);
            assert!(line.split("  •  ").all(whole), "{width}: {line}");
        }
        assert_eq!(about(&note.note, 9), "n1  by y…");
        about(&note.note, 0);
    }
}
