//! The event list: events grouped by day, each with its ID, a short type
//! label, the agent that wrote it (in that agent's colour), its branch and
//! its time.

use std::borrow::Cow;

use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Row, Table, TableState};
use traz_core::Event;
use traz_integrations::setup::Tool;

use crate::app::App;
use crate::ui::Theme;

/// Events loaded at a time. Moving past the last one loads the next page.
pub const PAGE_SIZE: u32 = 100;

/// How long a newly arrived event keeps its highlight, in seconds.
pub const FRESH_SECS: u64 = 10;

/// Tools that stand for you rather than an AI agent: shown in the plain text
/// colour, so colour in the list always means "an agent did this".
const HUMAN_TOOLS: [&str; 5] = ["cli", "cuby", "git", "traz", "user"];

/// Whether an AI agent records events under this name.
pub fn is_agent(tool: &str) -> bool {
    !HUMAN_TOOLS.contains(&tool.to_ascii_lowercase().as_str())
}

/// The colour of the agent (tool) that wrote an event. The same tool always
/// gets the same colour; the common agents get different ones.
pub fn agent_color(tool: &str, theme: &Theme) -> Color {
    let palette = [theme.blue, theme.green, theme.pink, theme.yellow];
    if !is_agent(tool) {
        return theme.text_main;
    }
    let slot = match tool.to_ascii_lowercase().as_str() {
        // Grok Build, which has several names (see [`Tool::from_client`]).
        _ if Tool::from_client(tool) == Some(Tool::Cursor) => 0,
        "codex" | "openai-codex" => 1,
        "gemini" | "gemini-cli" => 2,
        "claude" | "claude-code" => 3,
        // FNV-1a: stable across runs and Rust versions, unlike std's hasher.
        other => {
            let hash = other.bytes().fold(0x811c_9dc5_u32, |h, b| {
                (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
            });
            hash as usize % palette.len()
        }
    };
    palette[slot]
}

/// How a type label is coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Most work: muted, so titles stay the focus.
    Plain,
    /// Something went wrong or was undone.
    Warn,
    /// A checkpoint or a compressed summary: a landmark in the timeline.
    Marker,
}

/// A short, lowercase label for an event type, in the vocabulary of commit
/// messages (`fix`, `feat`, …).
pub fn type_label(event_type: &str) -> (Cow<'static, str>, Tone) {
    let (label, tone) = match event_type {
        "bug_fix" | "fix" => ("fix", Tone::Plain),
        "feature" | "feat" => ("feat", Tone::Plain),
        "refactor" => ("refactor", Tone::Plain),
        "decision" => ("decision", Tone::Plain),
        "commit" | "git_commit" => ("commit", Tone::Plain),
        "debug" => ("debug", Tone::Plain),
        "test" | "test_run" => ("test", Tone::Plain),
        "deploy" => ("deploy", Tone::Plain),
        "note" => ("note", Tone::Plain),
        "task" => ("task", Tone::Plain),
        "branch_switch" => ("branch", Tone::Plain),
        "revert" => ("revert", Tone::Warn),
        "build_failure" => ("build fail", Tone::Warn),
        "checkpoint" => ("checkpoint", Tone::Marker),
        "epoch" => ("summary", Tone::Marker),
        other => {
            let label: String = other.replace('_', " ").chars().take(10).collect();
            return (Cow::Owned(label), Tone::Plain);
        }
    };
    (Cow::Borrowed(label), tone)
}

/// The heading for a day: "Today", "Yesterday", "Mon, Dec 14", or with the
/// year when it is not this year.
pub fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        _ if day.year() == today.year() => day.format("%a, %b %-d").to_string(),
        _ => day.format("%b %-d, %Y").to_string(),
    }
}

/// The time shown for an event under its day heading: how long ago within
/// the last hour, otherwise the local clock time.
pub fn time_cell(timestamp: &DateTime<Utc>, now: DateTime<Utc>) -> String {
    let ago = now.signed_duration_since(*timestamp);
    if ago.num_seconds() >= 0 && ago.num_seconds() < 60 {
        "just now".to_string()
    } else if ago.num_seconds() >= 0 && ago.num_minutes() < 60 {
        format!("{}m ago", ago.num_minutes())
    } else {
        timestamp.with_timezone(&Local).format("%H:%M").to_string()
    }
}

/// The local calendar day of an event.
pub fn local_day(timestamp: &DateTime<Utc>) -> NaiveDate {
    timestamp.with_timezone(&Local).date_naive()
}

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListRow {
    /// A day heading and how many of the loaded events fall on that day.
    Day { label: String, count: usize },
    /// The event at this index of `App::events`.
    Event(usize),
    /// More events exist than are loaded.
    More { remaining: i64 },
}

/// The list's lines: events with a heading before each day (when `grouped`;
/// search results are ranked, not dated, so they are not grouped), then a
/// line saying how many older events are not loaded yet.
pub fn list_rows(
    events: &[Event],
    grouped: bool,
    remaining: i64,
    today: NaiveDate,
) -> Vec<ListRow> {
    let mut rows = Vec::with_capacity(events.len() + 8);
    let mut i = 0;
    while i < events.len() {
        if grouped {
            let day = local_day(&events[i].timestamp);
            let count = events[i..]
                .iter()
                .take_while(|e| local_day(&e.timestamp) == day)
                .count();
            rows.push(ListRow::Day {
                label: day_label(day, today),
                count,
            });
            rows.extend((i..i + count).map(ListRow::Event));
            i += count;
        } else {
            rows.push(ListRow::Event(i));
            i += 1;
        }
    }
    if remaining > 0 {
        rows.push(ListRow::More { remaining });
    }
    rows
}

/// The line of `rows` that shows event `selected`.
fn row_of(rows: &[ListRow], selected: usize) -> Option<usize> {
    rows.iter().position(|r| *r == ListRow::Event(selected))
}

/// Which optional columns fit in `width`.
struct Columns {
    kind: bool,
    agent: bool,
    branch: bool,
}

impl Columns {
    fn for_width(width: u16, any_branch: bool) -> Self {
        Self {
            kind: width >= 46,
            agent: width >= 60,
            branch: any_branch && width >= 76,
        }
    }
}

/// Cut `text` to `max` characters, ending in "…" if it was longer.
pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Draw the event list, or what to do when there is nothing to list.
pub fn draw_list(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    f.render_widget(
        ratatui::widgets::Block::default().style(Style::default().bg(theme.bg_dark)),
        area,
    );
    if app.events.is_empty() {
        draw_empty(f, app, theme, area);
        return;
    }

    let searching = !app.search_scores.is_empty() || !app.search_query.is_empty();
    let remaining = if searching { 0 } else { app.remaining() };
    let today = Local::now().date_naive();
    let now = Utc::now();
    let rows = list_rows(&app.events, !searching, remaining, today);

    let any_branch = app.events.iter().any(|e| e.branch_name.is_some());
    let cols = Columns::for_width(area.width, any_branch);
    let agent_width = app
        .events
        .iter()
        .map(|e| e.tool.chars().count())
        .max()
        .unwrap_or(4)
        .clamp(4, 14);
    let branch_width = app
        .events
        .iter()
        .filter_map(|e| e.branch_name.as_deref())
        .map(|b| b.chars().count())
        .max()
        .unwrap_or(0)
        .min(18);
    let id_width = app
        .events
        .iter()
        .filter_map(|e| e.id)
        .max()
        .unwrap_or(0)
        .to_string()
        .len();

    let muted = Style::default().fg(theme.text_muted);
    let mut lines = Vec::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        let mut cells: Vec<Line> = Vec::with_capacity(8);
        match row {
            // Headings span the whole width, so they are drawn over the
            // table once it is laid out (see below); here they hold a line.
            ListRow::Day { .. } | ListRow::More { .. } => lines.push(Row::new(cells)),
            ListRow::Event(i) => {
                let event = &app.events[*i];
                let selected = *i == app.selected;
                let fresh = event.id.is_some_and(|id| app.is_fresh(id));
                let color = agent_color(&event.tool, theme);

                // Selection bar and event ID (the ID `traz show` takes).
                let bar = if selected { "▍" } else { " " };
                let id_style = if fresh {
                    Style::default()
                        .fg(theme.green)
                        .add_modifier(Modifier::BOLD)
                } else if selected {
                    Style::default().fg(theme.blue).add_modifier(Modifier::BOLD)
                } else {
                    muted
                };
                let gutter = if app.settings.event_ids {
                    let id = event.id.map(|id| format!("#{id}")).unwrap_or_default();
                    format!("{id:>width$}", width = id_width + 1)
                } else {
                    String::new()
                };
                cells.push(Line::from(vec![
                    Span::styled(bar, Style::default().fg(theme.blue)),
                    Span::styled(gutter, id_style),
                ]));

                // The timeline spine, with a node in the agent's colour.
                if app.settings.timeline_line {
                    // Each day is its own small tree: its last event closes it.
                    let closes = !matches!(rows.get(n + 1), Some(ListRow::Event(_)));
                    let branch = if closes { "└" } else { "├" };
                    let node = match event.event_type.as_str() {
                        "epoch" => "■",
                        _ if event.is_checkpoint == Some(true)
                            || event.event_type == "checkpoint" =>
                        {
                            "◆"
                        }
                        _ => "●",
                    };
                    cells.push(Line::from(vec![
                        Span::styled(branch, muted),
                        Span::styled(node, Style::default().fg(color)),
                    ]));
                }

                if cols.kind {
                    let (label, tone) = type_label(&event.event_type);
                    let style = match tone {
                        Tone::Plain => muted,
                        Tone::Warn => Style::default().fg(theme.red),
                        Tone::Marker => Style::default().fg(theme.yellow),
                    };
                    cells.push(Line::styled(label.into_owned(), style));
                }

                let title_style = if selected {
                    Style::default()
                        .fg(theme.text_main)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.text_main)
                };
                cells.push(Line::styled(event.title.clone(), title_style));

                if cols.agent {
                    cells.push(Line::styled(
                        clip(&event.tool, agent_width),
                        Style::default().fg(color),
                    ));
                }
                if cols.branch {
                    cells.push(Line::styled(
                        clip(event.branch_name.as_deref().unwrap_or(""), branch_width),
                        muted,
                    ));
                }
                let time = if searching {
                    crate::ui::relative_time(&event.timestamp)
                } else {
                    time_cell(&event.timestamp, now)
                };
                cells.push(Line::styled(time, muted));

                if let Some(score) = app.search_scores.get(*i) {
                    let tone = if *score > 0.8 {
                        theme.green
                    } else if *score > 0.5 {
                        theme.yellow
                    } else {
                        theme.text_muted
                    };
                    cells.push(Line::styled(
                        format!("{:>3.0}%", score * 100.0),
                        Style::default().fg(tone),
                    ));
                }

                let style = if selected {
                    Style::default().bg(theme.sel_bg)
                } else {
                    Style::default()
                };
                lines.push(Row::new(cells).style(style));
            }
        }
    }

    let mut widths = vec![Constraint::Length(if app.settings.event_ids {
        id_width as u16 + 2
    } else {
        1
    })];
    if app.settings.timeline_line {
        widths.push(Constraint::Length(2));
    }
    if cols.kind {
        widths.push(Constraint::Length(10));
    }
    widths.push(Constraint::Min(8));
    if cols.agent {
        widths.push(Constraint::Length(agent_width as u16));
    }
    if cols.branch {
        widths.push(Constraint::Length(branch_width as u16));
    }
    widths.push(Constraint::Length(8));
    if !app.search_scores.is_empty() {
        widths.push(Constraint::Length(4));
    }

    let table = Table::new(lines, widths).column_spacing(1);
    let mut state = TableState::default();
    // At the last loaded event, scroll far enough to show that older events
    // exist (only scrolling follows this; the event stays highlighted).
    let follow = if app.selected + 1 == app.events.len() && remaining > 0 {
        Some(rows.len() - 1)
    } else {
        row_of(&rows, app.selected)
    };
    state.select(follow);
    f.render_stateful_widget(table, area, &mut state);

    // Day headings and the "older events" line, from the left edge.
    let first = state.offset();
    for (line, row) in rows
        .iter()
        .enumerate()
        .skip(first)
        .take(area.height as usize)
    {
        let text = match row {
            ListRow::Day { label, count } => Line::from(vec![
                Span::styled(
                    format!(" {label}"),
                    Style::default()
                        .fg(theme.text_main)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("  {count} event{}", if *count == 1 { "" } else { "s" }),
                    muted,
                ),
            ]),
            ListRow::More { remaining } => Line::styled(
                format!(
                    " ↓ {remaining} older event{}",
                    if *remaining == 1 { "" } else { "s" }
                ),
                muted.add_modifier(Modifier::ITALIC),
            ),
            ListRow::Event(_) => continue,
        };
        let at = Rect {
            y: area.y + (line - first) as u16,
            height: 1,
            ..area
        };
        f.render_widget(Paragraph::new(text), at);
    }
}

/// Nothing to list: say why, and what to do next.
fn draw_empty(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let muted = Style::default().fg(theme.text_muted);
    let key = Style::default().fg(theme.blue).add_modifier(Modifier::BOLD);
    let heading = Style::default()
        .fg(theme.text_main)
        .add_modifier(Modifier::BOLD);

    let lines: Vec<Line> = if !app.search_query.is_empty() {
        vec![
            Line::styled(format!("No events match \"{}\"", app.search_query), heading),
            Line::raw(""),
            Line::from(vec![
                Span::styled("Esc", key),
                Span::styled(" clears the search.", muted),
            ]),
        ]
    } else if app.only.is_some() {
        // The last one was deleted.
        vec![
            Line::styled("Nothing is left here", heading),
            Line::raw(""),
            Line::from(vec![
                Span::styled("Esc", key),
                Span::styled(" goes back to Cuby.", muted),
            ]),
        ]
    } else {
        let command = |cmd: &'static str, what: &'static str| {
            Line::from(vec![
                Span::styled(format!("  {cmd:<20}"), key),
                Span::styled(what, muted),
            ])
        };
        vec![
            Line::styled("No events yet", heading),
            Line::raw(""),
            Line::styled(
                "traz keeps a timeline of what you and your AI coding agents do.",
                muted,
            ),
            Line::styled("To start recording, run:", muted),
            Line::raw(""),
            command("traz init", "record git commits and connect your AI tools"),
            command("traz log \"message\"", "write an event yourself"),
            Line::raw(""),
            Line::styled("New events appear here as they are recorded.", muted),
        ]
    };

    let width = lines.iter().map(Line::width).max().unwrap_or(0) as u16;
    let height = lines.len() as u16;
    let [_, middle, _] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(height),
        Constraint::Fill(1),
    ])
    .areas(area);
    let [_, block, _] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(width.min(area.width)),
        Constraint::Fill(1),
    ])
    .areas(middle);
    f.render_widget(
        Paragraph::new(lines)
            .alignment(Alignment::Left)
            .wrap(ratatui::widgets::Wrap { trim: false }),
        block,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn day_labels_read_like_a_person_would_say_them() {
        let today = day(2026, 12, 20);
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(day(2026, 12, 19), today), "Yesterday");
        assert_eq!(day_label(day(2026, 12, 14), today), "Mon, Dec 14");
        assert_eq!(day_label(day(2025, 12, 14), today), "Dec 14, 2025");
    }

    #[test]
    fn type_labels_are_short_and_flag_what_needs_attention() {
        assert_eq!(type_label("bug_fix"), (Cow::Borrowed("fix"), Tone::Plain));
        assert_eq!(type_label("feature").0, "feat");
        assert_eq!(
            type_label("epoch"),
            (Cow::Borrowed("summary"), Tone::Marker)
        );
        assert_eq!(type_label("checkpoint").1, Tone::Marker);
        assert_eq!(type_label("revert").1, Tone::Warn);
        assert_eq!(type_label("build_failure").1, Tone::Warn);
        // Unknown types are shown, readable, and fit the column.
        assert_eq!(type_label("perf_tuning_session").0, "perf tunin");
        assert!(type_label("x".repeat(40).as_str()).0.chars().count() <= 10);
    }

    #[test]
    fn agents_keep_their_colour_and_people_stay_plain() {
        let t = Theme::dark();
        let known = ["cursor", "codex", "gemini", "claude-code"].map(|a| agent_color(a, &t));
        for (i, a) in known.iter().enumerate() {
            for b in &known[i + 1..] {
                assert_ne!(a, b, "the common agents get different colours");
            }
        }
        assert_eq!(agent_color("claude", &t), agent_color("claude-code", &t));
        for grok in ["grok-build", "grok-shell-traz", "cursor-vscode"] {
            assert_eq!(agent_color(grok, &t), agent_color("cursor", &t));
        }
        assert_eq!(agent_color("aider", &t), agent_color("aider", &t));
        for human in ["cli", "git", "CLI"] {
            assert_eq!(agent_color(human, &t), t.text_main);
        }
    }

    #[test]
    fn time_is_relative_within_the_hour_then_a_clock_time() {
        let now = Utc::now();
        assert_eq!(time_cell(&now, now), "just now");
        assert_eq!(
            time_cell(&(now - chrono::Duration::minutes(12)), now),
            "12m ago"
        );
        let earlier = now - chrono::Duration::hours(3);
        assert_eq!(
            time_cell(&earlier, now),
            earlier.with_timezone(&Local).format("%H:%M").to_string()
        );
        // A clock that is ahead does not show "-5m ago".
        assert!(!time_cell(&(now + chrono::Duration::minutes(5)), now).contains('-'));
    }

    fn event_at(ts: DateTime<Utc>) -> Event {
        let mut e = Event::new("cli".into(), "note".into(), "t".into(), None, None, None);
        e.timestamp = ts;
        e
    }

    #[test]
    fn rows_put_a_heading_before_each_day_and_a_more_line_at_the_end() {
        let now = Utc::now();
        let today = local_day(&now);
        let yesterday = now - chrono::Duration::days(1);
        let events = vec![event_at(now), event_at(now), event_at(yesterday)];

        let rows = list_rows(&events, true, 7, today);
        assert_eq!(
            rows,
            vec![
                ListRow::Day {
                    label: "Today".into(),
                    count: 2
                },
                ListRow::Event(0),
                ListRow::Event(1),
                ListRow::Day {
                    label: "Yesterday".into(),
                    count: 1
                },
                ListRow::Event(2),
                ListRow::More { remaining: 7 },
            ]
        );
        assert_eq!(row_of(&rows, 2), Some(4));

        // Search results are ranked, so they have no day headings.
        let ranked = list_rows(&events, false, 0, today);
        assert_eq!(ranked, (0..3).map(ListRow::Event).collect::<Vec<_>>());
        assert!(list_rows(&[], true, 0, today).is_empty());
    }

    #[test]
    fn clip_marks_what_it_cut() {
        assert_eq!(clip("main", 18), "main");
        assert_eq!(clip("feature/very-long-branch-name", 10), "feature/v…");
        assert_eq!(clip("ünïcödé-bränch", 5), "ünïc…");
    }
}
