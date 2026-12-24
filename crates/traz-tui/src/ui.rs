use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use traz_core::TuiTheme;
use traz_core::note::NoteState;

use crate::app::{App, AppMode, ConfirmAction, SETTINGS, Setting};
use crate::diff::render_diff;
use crate::editor::columns;
use crate::notes::Focus;

// Dynamic Developer Color Theme (Catppuccin Mocha & Latte inspired)
pub struct Theme {
    pub bg_dark: Color,
    pub panel_bg: Color,
    pub sel_bg: Color,
    pub text_muted: Color,
    pub text_main: Color,
    pub blue: Color,
    pub green: Color,
    pub pink: Color,
    pub yellow: Color,
    pub red: Color,
}

fn parse_hex_color(hex: &str) -> Option<Color> {
    let clean = hex.trim().trim_start_matches('#');
    if clean.len() == 6 {
        let r = u8::from_str_radix(&clean[0..2], 16).ok()?;
        let g = u8::from_str_radix(&clean[2..4], 16).ok()?;
        let b = u8::from_str_radix(&clean[4..6], 16).ok()?;
        Some(Color::Rgb(r, g, b))
    } else if clean.len() == 3 {
        let r_char = &clean[0..1];
        let g_char = &clean[1..2];
        let b_char = &clean[2..3];
        let r = u8::from_str_radix(&format!("{}{}", r_char, r_char), 16).ok()?;
        let g = u8::from_str_radix(&format!("{}{}", g_char, g_char), 16).ok()?;
        let b = u8::from_str_radix(&format!("{}{}", b_char, b_char), 16).ok()?;
        Some(Color::Rgb(r, g, b))
    } else {
        None
    }
}

impl Theme {
    pub fn new(dark_mode: bool) -> Self {
        if dark_mode {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn resolve(option: TuiTheme, custom_path: &std::path::Path) -> Self {
        match option {
            TuiTheme::Dark => Self::dark(),
            TuiTheme::Light => Self::light(),
            TuiTheme::Custom => {
                if let Ok(theme) = Self::load_from_file(custom_path) {
                    theme
                } else {
                    // Fallback to dark
                    Self::dark()
                }
            }
        }
    }

    pub fn dark() -> Self {
        Self {
            bg_dark: Color::Rgb(17, 17, 27),       // Mocha deep background
            panel_bg: Color::Rgb(30, 30, 46),      // Mocha gray panel
            sel_bg: Color::Rgb(49, 50, 68),        // Mocha surface highlight
            text_muted: Color::Rgb(137, 143, 173), // Mocha muted text
            text_main: Color::White,
            blue: Color::Rgb(137, 180, 250),   // Mocha pastel blue
            green: Color::Rgb(166, 227, 161),  // Mocha pastel green
            pink: Color::Rgb(245, 194, 231),   // Mocha pastel pink
            yellow: Color::Rgb(249, 226, 175), // Mocha pastel yellow
            red: Color::Rgb(243, 139, 168),    // Mocha pastel red
        }
    }

    pub fn light() -> Self {
        Self {
            bg_dark: Color::Rgb(239, 241, 245),    // Latte off-white
            panel_bg: Color::Rgb(230, 233, 240),   // Latte light gray
            sel_bg: Color::Rgb(204, 208, 218),     // Latte surface highlight
            text_muted: Color::Rgb(108, 111, 133), // Latte darker muted gray
            text_main: Color::Rgb(76, 79, 105),    // Latte dark gray text
            blue: Color::Rgb(30, 102, 245),        // Latte rich blue
            green: Color::Rgb(64, 160, 43),        // Latte rich green
            pink: Color::Rgb(230, 72, 116),        // Latte rich pink
            yellow: Color::Rgb(223, 142, 29),      // Latte rich yellow
            red: Color::Rgb(210, 15, 57),          // Latte rich red
        }
    }

    pub fn load_from_file(path: &std::path::Path) -> anyhow::Result<Self> {
        let content = std::fs::read_to_string(path)?;
        let parsed: serde_json::Value = serde_json::from_str(&content)?;

        let bg_dark = parsed
            .get("bg_dark")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(17, 17, 27));
        let panel_bg = parsed
            .get("panel_bg")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(30, 30, 46));
        let sel_bg = parsed
            .get("sel_bg")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(49, 50, 68));
        let text_muted = parsed
            .get("text_muted")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(137, 143, 173));
        let text_main = parsed
            .get("text_main")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::White);
        let blue = parsed
            .get("blue")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(137, 180, 250));
        let green = parsed
            .get("green")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(166, 227, 161));
        let pink = parsed
            .get("pink")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(245, 194, 231));
        let yellow = parsed
            .get("yellow")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(249, 226, 175));
        let red = parsed
            .get("red")
            .and_then(|v| v.as_str())
            .and_then(parse_hex_color)
            .unwrap_or(Color::Rgb(243, 139, 168));

        Ok(Self {
            bg_dark,
            panel_bg,
            sel_bg,
            text_muted,
            text_main,
            blue,
            green,
            pink,
            yellow,
            red,
        })
    }
}

/// Main UI render entry point
pub fn draw(f: &mut Frame, app: &mut App) {
    let theme = Theme::resolve(app.settings.theme, &app.custom_theme_path);

    // Layout splits: Title, Main content viewport, Powerline Statusline
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // Title bar / header
            Constraint::Min(0),    // Main Workspace
            Constraint::Length(1), // Vim-style Powerline Statusline
        ])
        .split(f.area());

    // 1. The header with the pages
    draw_header(f, app, &theme, chunks[0]);

    // 2. The page, and a dialog over it
    let main_area = chunks[1];
    match page_below(app) {
        AppMode::Detail(id) => draw_detail_view(f, app, id, &theme, main_area),
        AppMode::Diff(id) => draw_diff_view(f, app, id, &theme, main_area),
        AppMode::Notes => crate::notes_view::draw(f, app, &theme, main_area),
        AppMode::Agents => crate::agents_view::draw(f, app, &theme, main_area),
        AppMode::Cuby => crate::room_view::draw(f, app, &theme, main_area),
        _ => crate::timeline::draw_list(f, app, &theme, main_area),
    }
    match app.mode.clone() {
        AppMode::Confirm(action) => draw_confirm_popup(f, app, &action, &theme, main_area),
        AppMode::Settings => draw_settings_popup(f, app, &theme, main_area),
        _ => {}
    }

    if app.show_help {
        draw_help(f, app, &theme, main_area);
    }

    // 3. Draw Vim-like Powerline statusline at bottom
    let status_area = chunks[2];
    draw_status_bar(f, app, &theme, status_area);
}

/// The page on the screen: the current one, or the one a dialog is over.
pub(crate) fn page_below(app: &App) -> AppMode {
    match &app.mode {
        AppMode::Confirm(_) | AppMode::Settings => {
            app.previous_mode.clone().unwrap_or(AppMode::List)
        }
        mode => mode.clone(),
    }
}

/// What a page is called.
fn page_name(page: &AppMode) -> &'static str {
    match page {
        AppMode::Notes => "Notes",
        AppMode::Agents => "Agents",
        AppMode::Cuby => "Cuby",
        _ => "Timeline",
    }
}

/// The header: a tab for each page, what the timeline holds, what Cuby says,
/// and the page that Tab turns to. Cuby's page has the name of the project.
fn draw_header(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let muted = Style::default().fg(theme.text_muted);
    let good = Style::default()
        .fg(theme.green)
        .add_modifier(Modifier::BOLD);
    let bad = good.fg(theme.red);
    let open = match page_below(app) {
        AppMode::Detail(_) | AppMode::Diff(_) => app.opened_from.clone(),
        AppMode::Search => AppMode::List,
        page => page,
    };
    let pages = match app.notes.single {
        true => vec![AppMode::Notes],
        false => app.pages(),
    };
    let tab = |page: &AppMode, space: &str| {
        let count = match page {
            AppMode::Notes => app.notes.open_count(),
            AppMode::Agents => app.agents.active_count(),
            _ => 0,
        };
        let name = match page_name(page) {
            _ if app.notes.single => "Internal note".into(),
            name if count > 0 => format!("{name} {count}"),
            name => name.into(),
        };
        let mut style = match *page == open {
            true => Style::default()
                .bg(theme.sel_bg)
                .fg(theme.text_main)
                .add_modifier(Modifier::BOLD),
            false => muted.bg(theme.panel_bg),
        };
        if *page == AppMode::Notes && app.notes.any_fresh() {
            // An agent wrote one a moment ago.
            style = style.patch(good);
        } else if *page == AppMode::Agents && app.agents.is_any_waiting() {
            // An agent cannot go on without the user.
            style = style.patch(good.fg(theme.yellow));
        }
        Span::styled(format!("{space}{name}{space}"), style)
    };
    let left = |pages: &[AppMode], space: &str| {
        let wedge = |from, to| Span::styled("", Style::default().fg(from).bg(to));
        let (mut left, mut color) = crate::cuby::logo(app, theme);
        for (n, page) in pages.iter().enumerate() {
            let tab = tab(page, space);
            let background = tab.style.bg.unwrap_or(theme.bg_dark);
            if n == 0 {
                left.push(wedge(color, background));
            }
            left.push(tab);
            color = background;
        }
        left.push(wedge(color, theme.bg_dark));
        left
    };
    let size = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let width = usize::from(area.width);
    let sentence = crate::cuby::sentence(app);
    let forms: Vec<_> = sentence
        .forms
        .iter()
        .map(|form| 2 + columns(form))
        .collect();
    // What is wrong matters more than the other pages. The last form has only
    // the command that helps.
    let least = match (sentence.is_good, forms.get(1)) {
        (false, Some(says_it)) => *says_it,
        _ => 0,
    };
    let fits = |left: &Vec<Span>| size(left) + least <= width;
    let mut left = Some(left(&pages, "  "))
        .filter(|left| width >= 90 && fits(left))
        .or_else(|| Some(left(&pages, " ")).filter(fits))
        .unwrap_or_else(|| left(std::slice::from_ref(&open), " "));

    let is_room = open == AppMode::Cuby;
    let facts = match open {
        AppMode::Notes | AppMode::Agents => String::new(),
        AppMode::Cuby => crate::room::project_and_day(app),
        _ => event_count_label(app, app.total_count),
    };
    let facts = Some(format!("  {facts}")).filter(|facts| facts.len() > 2);
    // Where Tab is a key for something else, it is no hint.
    let turns = match app.mode {
        AppMode::List | AppMode::Agents => true,
        AppMode::Notes => !app.notes.single && !crate::notes::is_typing(app),
        AppMode::Cuby => !crate::room::is_typing(app),
        _ => false,
    };
    let hint = [
        Span::styled("  Tab ", Style::default().fg(theme.blue).bold()),
        Span::styled(format!("{} ", page_name(&app.next_page(1))), muted),
    ];

    let fits = Fits::new(
        width.saturating_sub(size(&left)),
        facts.as_deref().map_or(0, columns),
        &forms,
        if turns { size(&hint) } else { 0 },
        sentence.is_good,
    );
    let mut right = Vec::new();
    if let Some(facts) = facts.filter(|_| fits.count) {
        let facts = Span::styled(facts, muted);
        if is_room {
            right.extend([facts, Span::raw(" ")]);
        } else {
            left.push(facts);
        }
    }
    if let Some(form) = fits.form {
        let style = if sentence.is_good { good } else { bad };
        left.push(Span::raw("  "));
        left.push(Span::styled(&sentence.forms[form], style));
    }
    if turns && fits.hint {
        right.truncate(1);
        right.extend(hint);
    }

    f.render_widget(
        Block::default().style(Style::default().bg(theme.bg_dark)),
        area,
    );
    f.render_widget(Line::from(left), area);
    f.render_widget(Line::from(right).right_aligned(), area);
}

/// What of the header fits beside the tabs.
#[derive(Debug, PartialEq, Eq)]
struct Fits {
    /// The number of events, or the project.
    count: bool,
    /// Which form of the sentence.
    form: Option<usize>,
    /// The key for the next page.
    hint: bool,
}

impl Fits {
    /// The parts need so many columns, 0 for one that is not there. The
    /// sentence is only there when there is something to say, so it comes
    /// first. It gets shorter to leave room for the count, but not if it says
    /// what is wrong.
    fn new(room: usize, count: usize, forms: &[usize], hint: usize, is_good: bool) -> Self {
        let longest = |room| forms.iter().position(|form| *form <= room);
        let beside_count = longest(room.saturating_sub(count)).filter(|_| is_good);
        let form = beside_count.or_else(|| longest(room));
        let room = room - form.map_or(0, |i| forms[i]);
        let fits_count = count <= room;
        let room = room - if fits_count { count } else { 0 };
        Self {
            count: fits_count,
            form,
            hint: hint <= room,
        }
    }
}

/// Draw the detailed view representing an interactive Vim buffer panel
fn draw_detail_view(f: &mut Frame, app: &mut App, id: i64, theme: &Theme, area: Rect) {
    let bg_block = Block::default().style(Style::default().bg(theme.bg_dark));
    f.render_widget(bg_block, area);

    let event_opt = app.event(id);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.pink))
        .style(Style::default().bg(theme.panel_bg))
        .title(format!(" ⧉ event.detail • id: {} ", id));

    let event = match event_opt {
        Some(e) => e,
        None => {
            let p = Paragraph::new(format!(
                "Error: Event #{} is not present in local memory.",
                id
            ))
            .block(block)
            .style(Style::default().fg(theme.red));
            f.render_widget(p, area);
            return;
        }
    };

    let mut lines = Vec::new();
    lines.push(Line::raw(""));

    // 1. Premium Dual-Tone Header Block
    let badge_title = vec![
        Span::styled(
            " TITLE ",
            Style::default()
                .bg(theme.blue)
                .fg(theme.bg_dark)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!("  {}  ", event.title),
            Style::default()
                .bg(theme.sel_bg)
                .fg(theme.text_main)
                .add_modifier(Modifier::BOLD),
        ),
    ];
    lines.push(Line::from(badge_title));
    lines.push(Line::raw(""));

    // 2. Structured Metadata Badges
    let badge_tool = vec![
        Span::styled(
            " TOOL ",
            Style::default()
                .bg(theme.blue)
                .fg(theme.bg_dark)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} ", event.tool),
            Style::default().bg(theme.sel_bg).fg(theme.text_main),
        ),
    ];
    let badge_type = vec![
        Span::styled(
            " TYPE ",
            Style::default()
                .bg(theme.pink)
                .fg(theme.bg_dark)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} ", event.event_type),
            Style::default().bg(theme.sel_bg).fg(theme.text_main),
        ),
    ];
    let mut badge_line = vec![Span::raw("  ")];
    badge_line.extend(badge_tool);
    badge_line.push(Span::raw("    "));
    badge_line.extend(badge_type);
    lines.push(Line::from(badge_line));

    // When it happened (a commit's time, say), in local time; not when it
    // was stored.
    let formatted_time = event
        .timestamp
        .with_timezone(&chrono::Local)
        .format("%b %d %Y %H:%M")
        .to_string();
    let badge_time = vec![
        Span::styled(
            " TIME ",
            Style::default()
                .bg(theme.text_muted)
                .fg(theme.bg_dark)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} ", formatted_time),
            Style::default().bg(theme.sel_bg).fg(theme.text_main),
        ),
    ];
    let tags_str = match &event.tags {
        Some(tags) if !tags.is_empty() => tags
            .iter()
            .map(|t| format!("#{}", t))
            .collect::<Vec<_>>()
            .join(" "),
        _ => "none".to_string(),
    };
    let badge_tags = vec![
        Span::styled(
            " TAGS ",
            Style::default()
                .bg(theme.yellow)
                .fg(theme.bg_dark)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} ", tags_str),
            Style::default().bg(theme.sel_bg).fg(theme.text_main),
        ),
    ];
    let mut badge_line2 = vec![Span::raw("  ")];
    badge_line2.extend(badge_time);
    badge_line2.push(Span::raw("    "));
    badge_line2.extend(badge_tags);
    lines.push(Line::from(badge_line2));

    // Where it happened, and what else is attached.
    let label = |text: &'static str, bg: Color| {
        Span::styled(
            text,
            Style::default()
                .bg(bg)
                .fg(theme.bg_dark)
                .add_modifier(Modifier::BOLD),
        )
    };
    let value =
        |text: String| Span::styled(text, Style::default().bg(theme.sel_bg).fg(theme.text_main));
    let mut badge_line3 = vec![
        Span::raw("  "),
        label(" BRANCH ", theme.green),
        value(format!(
            " {} ",
            event.branch_name.as_deref().unwrap_or("none")
        )),
        Span::raw("    "),
        label(" DIFF ", theme.blue),
        value(match event.diff.as_deref() {
            Some(d) => format!(" {} lines, press d ", d.lines().count()),
            None => " none ".to_string(),
        }),
    ];
    let commit = event
        .metadata
        .as_ref()
        .and_then(|m| m.get("commit_hash"))
        .and_then(|h| h.as_str())
        .filter(|h| !h.is_empty());
    if let Some(hash) = commit {
        badge_line3.push(Span::raw("    "));
        badge_line3.push(label(" COMMIT ", theme.yellow));
        badge_line3.push(value(format!(" {hash} ")));
    }
    lines.push(Line::from(badge_line3));
    if let Some(session) = event.session_id.as_deref().filter(|s| !s.is_empty()) {
        lines.push(Line::from(vec![
            Span::raw("  "),
            label(" SESSION ", theme.text_muted),
            value(format!(" {session} ")),
        ]));
    }
    lines.push(Line::raw(""));

    // 3. Changed Files Indent Tree
    lines.push(Line::from(Span::styled(
        "  📁 CHANGED FILES",
        Style::default()
            .fg(theme.text_muted)
            .add_modifier(Modifier::BOLD),
    )));
    if let Some(files) = &event.files {
        if files.is_empty() {
            lines.push(Line::from(Span::styled(
                "     (none)",
                Style::default()
                    .fg(theme.text_muted)
                    .add_modifier(Modifier::ITALIC),
            )));
        } else {
            for (idx, f) in files.iter().enumerate() {
                let guide = if idx == files.len() - 1 {
                    "     └── "
                } else {
                    "     ├── "
                };
                lines.push(Line::from(vec![
                    Span::styled(guide, Style::default().fg(theme.text_muted)),
                    Span::styled(f, Style::default().fg(theme.green)),
                ]));
            }
        }
    } else {
        lines.push(Line::from(Span::styled(
            "     (none)",
            Style::default()
                .fg(theme.text_muted)
                .add_modifier(Modifier::ITALIC),
        )));
    }

    // Divider Line
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        format!("  {}", "━".repeat(area.width.saturating_sub(6) as usize)),
        Style::default()
            .fg(theme.text_muted)
            .add_modifier(Modifier::DIM),
    )));
    lines.push(Line::raw(""));

    // 4. Blockquote Summary Pane
    lines.push(Line::from(Span::styled(
        "  📝 SUMMARY DESCRIPTION",
        Style::default()
            .fg(theme.text_main)
            .add_modifier(Modifier::BOLD),
    )));
    if let Some(summary) = &event.summary {
        for l in summary.lines() {
            lines.push(Line::from(vec![
                Span::styled("     │  ", Style::default().fg(theme.blue)),
                Span::styled(l, Style::default().fg(theme.text_main)),
            ]));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "     │  (no description provided for this event)",
            Style::default()
                .fg(theme.text_muted)
                .add_modifier(Modifier::ITALIC),
        )));
    }

    // 5. Compilation Session tree connections
    if event.event_type == "compilation_session" {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "  ⚡ COMPILATION ATTRIBUTES",
            Style::default()
                .fg(theme.yellow)
                .add_modifier(Modifier::BOLD),
        )));

        if let Some(meta) = &event.metadata {
            let attempt = meta
                .get("attempt_count")
                .and_then(|v| v.as_i64())
                .map(|n| n.to_string())
                .unwrap_or_else(|| "—".to_string());
            let status = meta.get("status").and_then(|v| v.as_str()).unwrap_or("—");
            let started = meta
                .get("started_at")
                .and_then(|v| v.as_str())
                .unwrap_or("—");
            let resolved = meta
                .get("resolved_at")
                .and_then(|v| v.as_str())
                .unwrap_or("—");

            let status_color =
                if status.to_lowercase() == "success" || status.to_lowercase() == "resolved" {
                    theme.green
                } else if status.to_lowercase() == "failed" {
                    theme.red
                } else {
                    theme.yellow
                };

            lines.push(Line::from(vec![
                Span::styled("     ├─ Attempt:   ", Style::default().fg(theme.text_muted)),
                Span::styled(
                    attempt,
                    Style::default()
                        .fg(theme.text_main)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled("     ├─ Status:    ", Style::default().fg(theme.text_muted)),
                Span::styled(
                    status,
                    Style::default()
                        .fg(status_color)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
            lines.push(Line::from(vec![
                Span::styled("     ├─ Started:   ", Style::default().fg(theme.text_muted)),
                Span::styled(started, Style::default().fg(theme.text_main)),
            ]));
            lines.push(Line::from(vec![
                Span::styled("     └─ Resolved:  ", Style::default().fg(theme.text_muted)),
                Span::styled(resolved, Style::default().fg(theme.text_main)),
            ]));
        } else {
            lines.push(Line::from(Span::styled(
                "     (no session metadata details)",
                Style::default().fg(theme.text_muted),
            )));
        }
    }

    if event.diff.is_some() {
        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            "  ℹ  Press [d] to open the code diff for this event.",
            Style::default()
                .fg(theme.text_muted)
                .add_modifier(Modifier::DIM),
        )));
    }

    let p = Paragraph::new(lines)
        .block(block)
        .wrap(Wrap { trim: true })
        .scroll((app.scroll_offset as u16, 0));

    f.render_widget(p, area);
}

/// Draw the Diff view complete with a side-by-side vimdiff styled left gutter showing line numbers and gitgutter signals
fn draw_diff_view(f: &mut Frame, app: &mut App, id: i64, theme: &Theme, area: Rect) {
    let bg_block = Block::default().style(Style::default().bg(theme.bg_dark));
    f.render_widget(bg_block, area);

    let event_opt = app.event(id);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.yellow))
        .style(Style::default().bg(theme.panel_bg))
        .title(format!(
            "  diffview ━ {} ",
            event_opt.map(|e| e.title.as_str()).unwrap_or("diff")
        ));

    let event = match event_opt {
        Some(e) => e,
        None => {
            let p = Paragraph::new(format!("Error: Event #{} has disappeared.", id))
                .block(block)
                .style(Style::default().fg(theme.red));
            f.render_widget(p, area);
            return;
        }
    };

    if let Some(diff_content) = &event.diff {
        let diff_lines = render_diff(diff_content);

        // Prepend custom vimdiff-like line number gutter with gitgutter symbols
        let mut styled_lines = Vec::new();
        for (idx, line) in diff_lines.into_iter().enumerate() {
            let line_color = line
                .spans
                .first()
                .and_then(|s| s.style.fg)
                .unwrap_or(Color::Reset);

            let (status_char, status_style) = if line_color == Color::Green {
                (
                    "+",
                    Style::default()
                        .fg(theme.green)
                        .add_modifier(Modifier::BOLD),
                )
            } else if line_color == Color::Red {
                (
                    "-",
                    Style::default().fg(theme.red).add_modifier(Modifier::BOLD),
                )
            } else if line_color == Color::Cyan {
                (
                    "~",
                    Style::default().fg(theme.blue).add_modifier(Modifier::BOLD),
                )
            } else {
                (" ", Style::default())
            };

            let num_text = format!(" {:>3} │ ", idx + 1);
            let num_span = Span::styled(num_text, Style::default().fg(theme.text_muted));
            let status_span = Span::styled(status_char, status_style);
            let sep_span = Span::styled(" ", Style::default());

            // Extract the spans in the line
            let mut line_spans = vec![num_span, status_span, sep_span];
            for span in line.spans {
                line_spans.push(span);
            }
            styled_lines.push(Line::from(line_spans));
        }

        let p = Paragraph::new(styled_lines)
            .block(block)
            .scroll((app.scroll_offset as u16, 0));
        f.render_widget(p, area);
    } else {
        let p = Paragraph::new("No git patch or unified diff was recorded for this event.")
            .block(block)
            .alignment(Alignment::Center)
            .style(
                Style::default()
                    .fg(theme.text_muted)
                    .add_modifier(Modifier::ITALIC),
            );
        f.render_widget(p, area);
    }
}

/// Narrowest and widest the confirm popup gets, borders included. It is
/// never wider than the screen.
const CONFIRM_MIN_WIDTH: u16 = 40;
const CONFIRM_MAX_WIDTH: u16 = 72;

/// Word-wrap `text` to `width` columns, breaking words longer than a line.
/// The popup wraps its own text so it can size itself to fit exactly.
pub(crate) fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut row = String::new();
    for word in text.split(' ') {
        let mut word: Vec<char> = word.chars().collect();
        loop {
            let used = row.chars().count();
            let gap = usize::from(used > 0);
            if used + gap + word.len() <= width {
                if gap == 1 {
                    row.push(' ');
                }
                row.extend(word.iter());
                break;
            }
            if used > 0 {
                rows.push(std::mem::take(&mut row));
                continue;
            }
            // A word longer than a whole row: hard-break it.
            let rest = word.split_off(width);
            rows.push(word.into_iter().collect());
            word = rest;
        }
    }
    rows.push(row);
    rows
}

/// The confirm popup's message: each entry is one paragraph and its style.
fn confirm_message(app: &App, action: &ConfirmAction, theme: &Theme) -> Vec<(String, Style)> {
    let question = Style::default()
        .fg(theme.text_main)
        .add_modifier(Modifier::BOLD);
    let warning = Style::default().fg(theme.red);
    let strong_warning = warning.add_modifier(Modifier::BOLD);
    match action {
        ConfirmAction::Undo(id) => {
            let title = app
                .event(*id)
                .map(|e| e.title.as_str())
                .unwrap_or("Unknown event");
            vec![
                (format!("Delete event #{id}?"), question),
                (
                    format!("\"{title}\""),
                    Style::default()
                        .fg(theme.yellow)
                        .add_modifier(Modifier::ITALIC),
                ),
                undo_note(app, theme),
            ]
        }
        ConfirmAction::Rewind(preview) => {
            let (scope, kept) = match preview.scope() {
                traz_db::RewindScope::Branch(Some(branch)) => (
                    format!("Branch: {branch}"),
                    Some("Other branches are kept."),
                ),
                traz_db::RewindScope::Branch(None) => (
                    "Scope: events recorded outside git".to_string(),
                    Some("Events on branches are kept."),
                ),
                traz_db::RewindScope::AllBranches => ("Scope: every branch".to_string(), None),
            };
            let mut message = vec![
                (
                    format!("Rewind to event #{}?", preview.anchor_id()),
                    question,
                ),
                (scope, Style::default().fg(theme.blue)),
                (
                    format!(
                        "This deletes {} later event(s) here.",
                        preview.event_count()
                    ),
                    strong_warning,
                ),
            ];
            if let Some(kept) = kept {
                message.push((kept.to_string(), Style::default().fg(theme.green)));
            }
            message.push(undo_note(app, theme));
            message
        }
        ConfirmAction::Compress(dialog) => compress_message(app, dialog, theme),
        ConfirmAction::PurgeNote { id, title } => vec![
            (
                format!("Delete {} for good?", traz_core::note::note_label(*id)),
                question,
            ),
            (
                format!("\"{title}\""),
                Style::default()
                    .fg(theme.yellow)
                    .add_modifier(Modifier::ITALIC),
            ),
            ("This cannot be undone.".to_string(), warning),
        ],
    }
}

/// The compress dialog: what goes, what replaces it, and the controls.
fn compress_message(
    app: &App,
    dialog: &crate::app::CompressDialog,
    theme: &Theme,
) -> Vec<(String, Style)> {
    let question = Style::default()
        .fg(theme.text_main)
        .add_modifier(Modifier::BOLD);
    let muted = Style::default().fg(theme.text_muted);
    let preview = &dialog.preview;
    let days = preview.older_than_days();
    let mut message = vec![(
        format!("Compress events older than {days} day(s)?"),
        question,
    )];

    let Some((oldest, newest)) = preview.time_range() else {
        message.push((
            format!("No events are older than {days} day(s), so there is nothing to compress."),
            Style::default().fg(theme.green),
        ));
        message.push(("[←/→] change the age".to_string(), muted));
        return message;
    };
    let day = |t: &str| t.get(..10).unwrap_or(t).to_string();
    message.push((
        format!(
            "This replaces {} event(s) from {} to {}, on every branch and from every tool, \
             with one summary event.",
            preview.event_count(),
            day(oldest),
            day(newest)
        ),
        Style::default().fg(theme.red).add_modifier(Modifier::BOLD),
    ));

    let note = dialog.note.trim();
    let summary = if dialog.editing_note {
        format!("Your summary: {}▏", dialog.note)
    } else if note.is_empty() {
        "Summary: a list of the compressed events' dates, types and titles.".to_string()
    } else {
        format!("Summary: \"{note}\", then a list of the compressed events.")
    };
    message.push((summary, Style::default().fg(theme.blue)));
    if dialog.editing_note {
        message.push((
            "Type your summary; it goes above the list. [Esc] done".to_string(),
            muted,
        ));
    } else {
        message.push((
            "[←/→] change the age   [e] write your own summary".to_string(),
            muted,
        ));
    }
    message.push(undo_note(app, theme));
    message
}

/// The last line of a delete confirmation: whether the delete can be undone.
/// Every delete backs up first unless automatic backups are off.
fn undo_note(app: &App, theme: &Theme) -> (String, Style) {
    if app.db.backup_dir().is_some() && app.db.config.backup_keep > 0 {
        (
            "A backup is taken first; `traz restore` undoes this.".to_string(),
            Style::default().fg(theme.green),
        )
    } else {
        (
            "This cannot be undone.".to_string(),
            Style::default().fg(theme.red),
        )
    }
}

/// Draw the centered confirm popup dialog box. It grows to fit its message
/// (up to [`CONFIRM_MAX_WIDTH`]) and wraps long lines, such as branch names,
/// rather than cutting them off.
fn draw_confirm_popup(f: &mut Frame, app: &App, action: &ConfirmAction, theme: &Theme, area: Rect) {
    let message = confirm_message(app, action, theme);
    // While a compress note is being typed, y and n are letters.
    let typing = matches!(action, ConfirmAction::Compress(d) if d.editing_note);
    let confirm = [
        Span::styled(
            "[y] ",
            Style::default()
                .fg(theme.green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("confirm"),
    ];
    let cancel = [
        Span::styled(
            "[n / Esc] ",
            Style::default().fg(theme.red).add_modifier(Modifier::BOLD),
        ),
        Span::raw("cancel"),
    ];
    let keys = Line::from(
        confirm
            .iter()
            .cloned()
            .chain([Span::raw("   ")])
            .chain(cancel.iter().cloned())
            .collect::<Vec<_>>(),
    );

    // Borders (2) plus one column of padding on each side (2).
    const FRAME: u16 = 4;
    let longest = message
        .iter()
        .map(|(text, _)| text.chars().count())
        .chain([if typing { 0 } else { keys.width() }])
        .max()
        .unwrap_or(0) as u16;
    let max_width = area.width.min(CONFIRM_MAX_WIDTH);
    let width = (longest + FRAME).clamp(CONFIRM_MIN_WIDTH.min(max_width), max_width);
    let text_width = usize::from(width.saturating_sub(FRAME).max(1));

    let mut lines = vec![Line::raw("")];
    for (text, style) in &message {
        for row in wrap_text(text, text_width) {
            lines.push(Line::from(Span::styled(row, *style)));
        }
    }
    lines.push(Line::raw(""));
    if typing {
        // The message already says how to finish typing.
        lines.pop();
    } else if keys.width() <= text_width {
        lines.push(keys);
    } else {
        // Too narrow for both on one row: one per row.
        lines.push(Line::from(confirm.to_vec()));
        lines.push(Line::from(cancel.to_vec()));
    }

    let height = (lines.len() as u16 + 2).min(area.height);
    let popup_rect = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };
    f.render_widget(Clear, popup_rect);

    let popup_block = Block::default()
        .title(" ⚠ Confirm Action ")
        .borders(Borders::ALL)
        .padding(ratatui::widgets::Padding::horizontal(1))
        .border_style(Style::default().fg(theme.red).add_modifier(Modifier::BOLD))
        .style(Style::default().bg(theme.panel_bg).fg(theme.text_main));

    let p = Paragraph::new(lines).block(popup_block);
    f.render_widget(p, popup_rect);
}

/// Draw the centered Settings modal panel
fn draw_settings_popup(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    const WIDTH: u16 = 56;
    let popup_block = Block::default()
        .title(" ⚙ Traz Preferences ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(theme.pink).add_modifier(Modifier::BOLD))
        .style(Style::default().bg(theme.panel_bg).fg(theme.text_main));

    let mut lines = Vec::new();
    lines.push(Line::raw(""));

    let settings = &app.settings;
    for (idx, setting) in SETTINGS.iter().enumerate() {
        let (label, val) = match setting {
            Setting::Theme => match settings.theme {
                TuiTheme::Dark => ("Theme Palette", "🌙 Catppuccin Dark"),
                TuiTheme::Light => ("Theme Palette", "☀ Catppuccin Light"),
                TuiTheme::Custom => ("Theme Palette", "🎨 Custom (theme.json)"),
            },
            Setting::TimelineLine => match settings.timeline_line {
                true => ("Timeline Line", "✓ Connected"),
                false => ("Timeline Line", "✗ Disabled"),
            },
            Setting::EventIds => match settings.event_ids {
                true => ("Event IDs", "✓ Active"),
                false => ("Event IDs", "✗ Hidden"),
            },
            Setting::Cuby => match settings.cuby {
                true => ("Cuby", "✓ On"),
                false => ("Cuby", "✗ Off"),
            },
        };
        let is_selected = idx == app.selected_setting;

        let indicator = if is_selected { " ❯ " } else { "   " };
        let item_color = if is_selected {
            theme.pink
        } else {
            theme.text_muted
        };

        let label_style = if is_selected {
            Style::default()
                .fg(theme.text_main)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_main)
        };

        let val_color = if is_selected { theme.green } else { theme.blue };
        let val_style = Style::default().fg(val_color).add_modifier(Modifier::BOLD);

        let row_style = if is_selected {
            Style::default().bg(theme.sel_bg)
        } else {
            Style::default()
        };

        lines.push(
            Line::from(vec![
                Span::styled(
                    indicator,
                    Style::default().fg(item_color).add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!(" {:<18}", label), label_style),
                Span::styled(format!(" [ {} ] ", val), val_style),
            ])
            .style(row_style),
        );
    }

    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "    j/k Navigate  •  Space Toggle  •  Esc Close",
        Style::default().fg(theme.text_muted),
    )));
    let (saved, color) = match &app.not_saved {
        _ if app.settings_dir.is_none() => (String::new(), theme.text_muted),
        None => (
            "✓ Saved for next time, in every project".into(),
            theme.green,
        ),
        Some(why) => (format!("✗ Only for now, not saved: {why}"), theme.red),
    };
    let saved = wrap_text(&saved, usize::from(WIDTH) - 8);
    lines.extend(saved.iter().map(|line| {
        let line = format!("    {line}");
        Line::styled(line, Style::default().fg(color))
    }));
    lines.push(Line::raw(""));

    let popup_rect = centered(WIDTH, lines.len() as u16 + 2, area);
    f.render_widget(Clear, popup_rect);
    let p = Paragraph::new(lines).block(popup_block);
    f.render_widget(p, popup_rect);
}

/// The header's event count: how many there are, and how many are loaded
/// when that is fewer.
fn event_count_label(app: &App, total: i64) -> String {
    let plural = |n: i64| if n == 1 { "" } else { "s" };
    if !app.search_query.is_empty() {
        let n = app.events.len() as i64;
        return format!("{n} match{} of {total}", if n == 1 { "" } else { "es" });
    }
    if let Some(thing) = app.only {
        return thing.label(app.events.len());
    }
    let loaded = app.all_events.len() as i64;
    if loaded < total {
        format!("{loaded} of {total} events loaded")
    } else {
        format!("{total} event{}", plural(total))
    }
}

/// Keys, grouped by what they are for.
type Keys = &'static [(&'static str, &'static [(&'static str, &'static str)])];

/// The keys of the notes page.
const NOTES_HELP: Keys = &[
    (
        "The selected note",
        &[
            ("Enter", "Read it"),
            ("e", "Write in it"),
            ("Space", "Done, or open again"),
            ("p", "Pin it to the top, or unpin it"),
            ("d", "Delete it; it is kept for 30 days"),
            ("u", "Undo the last change"),
        ],
    ),
    NOTES_HELP_ALL,
    (
        "While writing",
        &[
            ("Esc", "Save and close (it also saves itself)"),
            ("Ctrl+Z  Y", "Undo and redo"),
            ("Ctrl+T", "Add or tick a checkbox"),
            ("Tab", "Indent a list item; Shift+Tab: back"),
        ],
    ),
];

/// The keys on the tab with the deleted notes.
const DELETED_NOTES_HELP: Keys = &[
    (
        "The selected note",
        &[
            ("Enter", "Read it"),
            ("r", "Bring it back"),
            ("d", "Delete it for good"),
            ("u", "Undo the last change"),
        ],
    ),
    NOTES_HELP_ALL,
];

const NOTES_HELP_ALL: (&str, &[(&str, &str)]) = (
    "All notes",
    &[
        ("n", "Write a new one"),
        ("/", "Search"),
        ("← →", "Open, done and deleted ones"),
        ("Tab", "The next page"),
        ("s  q", "Settings, quit"),
    ],
);

/// The keys of the page with the coding agents.
const AGENTS_HELP: Keys = &[
    (
        "The selected agent",
        &[
            ("Enter", "Inspect it: its folder, files and more"),
            ("d", "Take it off the list"),
        ],
    ),
    (
        "All agents",
        &[
            ("← →", "All, active or finished ones"),
            ("p", "Only this project, or all of them"),
            ("c", "Clear the finished and stale ones"),
        ],
    ),
    (
        "Other",
        &[
            ("n", "Internal notes"),
            ("Tab", "The next page"),
            ("s ,", "Settings"),
            ("?", "Show or hide this list"),
            ("q", "Quit"),
        ],
    ),
];

/// The keys of Cuby's room.
const ROOM_HELP: Keys = &[
    (
        "The room",
        &[
            ("← →", "Walk to the next thing"),
            ("Enter", "Show what it stands for"),
            ("↑ ↓", "Select one of the memories below"),
            ("Esc", "Go back"),
        ],
    ),
    (
        "Cuby",
        &[
            ("a /", "Ask: find something in the memory"),
            ("f", "Feed: save something to remember"),
            ("b", "Back up the memory"),
            ("p", "Pet; Cuby tells you something"),
            ("r", "Give it another name"),
            ("c", "Give it another colour"),
        ],
    ),
    (
        "Other",
        &[
            ("n", "Internal notes"),
            ("Tab", "The next page"),
            ("s ,", "Settings"),
            ("?", "Show or hide this list"),
            ("q", "Quit"),
        ],
    ),
];

/// The keys of the timeline.
const HELP: Keys = &[
    (
        "Move around",
        &[
            ("j k  ↑ ↓", "Move, or scroll an open event"),
            ("g G", "First or last event"),
            ("PgUp PgDn", "A page up or down"),
            ("Enter", "Open the event"),
            ("d", "Show its diff"),
            ("/", "Search by meaning and keywords"),
            ("Esc", "Go back, or clear the search"),
        ],
    ),
    (
        "Change history",
        &[
            ("u", "Delete the event"),
            ("r", "Rewind this branch to the event"),
            ("c", "Compress old events into a summary"),
        ],
    ),
    (
        "Other",
        &[
            ("n", "Internal notes"),
            ("a", "Coding agents"),
            ("Tab", "The next page"),
            ("s ,", "Settings"),
            ("?", "Show or hide this list"),
            ("q", "Quit"),
        ],
    ),
];

/// The list of keys, over whatever is on screen.
fn draw_help(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let key_style = Style::default().fg(theme.blue).add_modifier(Modifier::BOLD);
    let heading = Style::default()
        .fg(theme.text_muted)
        .add_modifier(Modifier::BOLD);
    let text = Style::default().fg(theme.text_main);

    let help = match (&app.mode, app.notes.view) {
        (AppMode::Cuby, _) => ROOM_HELP,
        (AppMode::Agents, _) => AGENTS_HELP,
        (AppMode::Notes, NoteState::Deleted) => DELETED_NOTES_HELP,
        (AppMode::Notes, NoteState::Open | NoteState::Done) => NOTES_HELP,
        _ => HELP,
    };
    let mut lines = Vec::new();
    for (n, (section, keys)) in help.iter().enumerate() {
        if n > 0 {
            lines.push(Line::raw(""));
        }
        lines.push(Line::styled(format!(" {section}"), heading));
        for (keys, what) in keys.iter() {
            lines.push(Line::from(vec![
                Span::styled(format!("  {keys:<11}"), key_style),
                Span::styled(*what, text),
            ]));
        }
    }
    let (note, note_style) = if app.db.backup_dir().is_some() && app.db.config.backup_keep > 0 {
        (
            [
                "Changes to history are backed up first;",
                "`traz restore` undoes them.",
            ],
            Style::default().fg(theme.green),
        )
    } else {
        (
            [
                "Automatic backups are off, so changes",
                "to history cannot be undone.",
            ],
            Style::default().fg(theme.red),
        )
    };
    if app.settings.cuby && app.mode != AppMode::Cuby {
        let mood = crate::cuby::mood(app);
        lines.push(Line::from(vec![
            Span::styled(format!("  {:<11}", mood.eyes()), key_style),
            Span::styled(format!("Cuby: {}", mood.meaning()), text),
        ]));
    }
    if !matches!(app.mode, AppMode::Notes | AppMode::Agents | AppMode::Cuby) {
        lines.push(Line::raw(""));
        lines.extend(note.map(|l| Line::styled(format!(" {l}"), note_style)));
    }
    // On a small screen, the keys matter more than the space between them.
    if lines.len() + 2 > usize::from(area.height) {
        lines.retain(|line| line.width() > 0);
    }

    let popup = centered(54, lines.len() as u16 + 2, area);
    f.render_widget(Clear, popup);
    f.render_widget(
        Paragraph::new(lines)
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_style(Style::default().fg(theme.blue))
                    .title(Span::styled(" Keys ", key_style))
                    .title_bottom(Line::styled(" ? or Esc to close ", heading).right_aligned()),
            )
            .style(Style::default().bg(theme.panel_bg)),
        popup,
    );
}

/// A window of this size in the middle of `area`, or as much of it as fits.
fn centered(width: u16, height: u16, area: Rect) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// Draw a highly-customized, beautiful Vim-like Powerline lualine split status bar
fn draw_status_bar(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    // The right-hand panel (theme name) gives way to the key hints on
    // terminals too narrow for both.
    let right_width = if area.width >= 120 { 35 } else { 0 };
    let status_layout = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(right_width)])
        .split(area);

    // Left status panel (Workspace context, modes, messages)
    let mut left_spans = Vec::new();

    let cuby = format!("  {}  ", app.room.pet.name.to_uppercase());
    let (mode_lbl, mode_color) = match app.mode {
        AppMode::List => (" NORMAL ", theme.blue),
        AppMode::Search => (" SEARCH ", theme.green),
        AppMode::Detail(_) => (" BUFFER ", theme.pink),
        AppMode::Diff(_) => ("  DIFF  ", theme.yellow),
        AppMode::Confirm(_) => (" WARNING", theme.red),
        AppMode::Settings => ("SETTINGS", theme.pink),
        AppMode::Notes => match app.notes.focus {
            Focus::List => (" NOTES  ", theme.blue),
            Focus::Search => (" SEARCH ", theme.green),
            Focus::Read => ("  READ  ", theme.pink),
            Focus::Write => (" WRITE  ", theme.green),
        },
        AppMode::Agents if app.agents.inspects => ("INSPECT ", theme.pink),
        AppMode::Agents => (" AGENTS ", theme.blue),
        AppMode::Cuby => (cuby.as_str(), app.room.pet.color_on(theme.bg_dark)),
    };

    left_spans.push(Span::styled(
        mode_lbl,
        Style::default()
            .bg(mode_color)
            .fg(theme.bg_dark)
            .add_modifier(Modifier::BOLD),
    ));

    // The database, where there is room for it besides the key hints
    if area.width >= 100 && page_below(app) != AppMode::Cuby {
        left_spans.push(Span::styled(
            "",
            Style::default().bg(theme.panel_bg).fg(mode_color),
        ));
        left_spans.push(Span::styled(
            " 📁 traz.db ",
            Style::default()
                .bg(theme.panel_bg)
                .fg(theme.text_main)
                .add_modifier(Modifier::BOLD),
        ));
        left_spans.push(Span::styled(
            "",
            Style::default().bg(theme.bg_dark).fg(theme.panel_bg),
        ));
    } else {
        left_spans.push(Span::styled(
            "",
            Style::default().bg(theme.bg_dark).fg(mode_color),
        ));
    }

    // Search query or context message
    let query = match app.mode {
        AppMode::Search => Some(&app.search_query),
        AppMode::Notes if app.notes.focus == Focus::Search => Some(&app.notes.query),
        _ => None,
    };
    if let Some(query) = query {
        left_spans.push(Span::styled(
            "  /",
            Style::default()
                .fg(theme.green)
                .add_modifier(Modifier::BOLD),
        ));
        left_spans.push(Span::styled(
            query,
            Style::default()
                .fg(theme.text_main)
                .add_modifier(Modifier::BOLD),
        ));
        left_spans.push(Span::styled("█", Style::default().fg(theme.green)));
    } else if let Some(status_msg) = &app.status_message {
        left_spans.push(Span::styled(
            format!("  {}", status_msg),
            Style::default()
                .fg(theme.green)
                .add_modifier(Modifier::BOLD),
        ));
    } else {
        let selection_lbl = match (page_below(app), &app.notes.draft) {
            (AppMode::Notes, Some(draft)) => match (draft.is_saved(), &draft.note) {
                (false, _) => "  not saved yet  ".to_string(),
                (true, Some(_)) => "  saved  ".to_string(),
                (true, None) => "  new note  ".to_string(),
            },
            (AppMode::Notes, None) => {
                let count = app.notes.listed(app.notes.view).len();
                let at = app.notes.position().map_or(0, |i| i + 1);
                format!("  [{at:02}/{count:02}]  ")
            }
            (AppMode::Agents, _) => {
                let count = app.agents.listed(app.agents.view).len();
                let at = app.agents.position().map_or(0, |i| i + 1);
                format!("  [{at:02}/{count:02}]  ")
            }
            (AppMode::Cuby, _) => "  ".to_string(),
            // Where it is in the timeline says nothing there.
            (AppMode::Detail(_) | AppMode::Diff(_), _) if app.opened_from == AppMode::Cuby => {
                "  ".to_string()
            }
            _ if app.events.is_empty() => "  [00/00]  ".to_string(),
            _ => format!("  [{:02}/{:02}]  ", app.selected + 1, app.events.len()),
        };
        left_spans.push(Span::styled(
            selection_lbl,
            Style::default().fg(theme.text_muted),
        ));

        // The keys that are most useful here
        let hints = match app.mode {
            _ if app.show_help => "Esc Close",
            AppMode::List if app.only.is_some() => {
                "j/k Move  •  Enter Open  •  Esc Back  •  ? All keys"
            }
            AppMode::List => "j/k Move  •  Enter Open  •  / Search  •  ? All keys",
            AppMode::Detail(_) => "j/k Scroll  •  Esc Back  •  d Diff  •  ? All keys",
            AppMode::Diff(_) => "j/k Scroll  •  Esc Back  •  ? All keys",
            AppMode::Confirm(ConfirmAction::Compress(ref d)) if d.editing_note => {
                "Type your summary  •  Esc Done"
            }
            AppMode::Confirm(ConfirmAction::Compress(_)) => {
                "y Confirm  •  ←/→ Age  •  e Summary  •  n/Esc Cancel"
            }
            AppMode::Confirm(_) => "y Confirm  •  n/Esc Cancel",
            AppMode::Search => "",
            AppMode::Settings => "j/k Navigate  •  Space Toggle  •  Esc Close",
            AppMode::Notes => notes_hints(app),
            AppMode::Agents => crate::agents::hints(app),
            AppMode::Cuby => crate::room::hints(app),
        };
        let used: usize = left_spans.iter().map(|s| columns(&s.content)).sum();
        let room = usize::from(status_layout[0].width).saturating_sub(used);
        for (n, hint) in fit_hints(hints, room).into_iter().enumerate() {
            let muted = Style::default().fg(theme.text_muted);
            if n > 0 {
                left_spans.push(Span::styled(BETWEEN_HINTS, muted));
            }
            let (key, what) = hint.split_once(' ').unwrap_or(("", hint));
            if key != "Type" {
                let key_style = Style::default().fg(theme.blue).bold();
                left_spans.push(Span::styled(key, key_style));
                left_spans.push(Span::styled(format!(" {what}"), muted));
            } else {
                left_spans.push(Span::styled(hint, muted));
            }
        }
    }

    let left_bar = Paragraph::new(Line::from(left_spans)).style(Style::default().bg(theme.bg_dark));
    f.render_widget(left_bar, status_layout[0]);

    // Right status panel (System context & theme tag)
    let mut right_spans = Vec::new();
    right_spans.push(Span::styled(
        "",
        Style::default().bg(theme.bg_dark).fg(theme.panel_bg),
    ));

    let theme_lbl = match app.settings.theme {
        TuiTheme::Dark => " 🌙 Dark ",
        TuiTheme::Light => " ☀ Light ",
        TuiTheme::Custom => " 🎨 Custom ",
    };
    right_spans.push(Span::styled(
        theme_lbl,
        Style::default().bg(theme.panel_bg).fg(theme.text_main),
    ));

    right_spans.push(Span::styled(
        "",
        Style::default().bg(theme.panel_bg).fg(mode_color),
    ));
    right_spans.push(Span::styled(
        "  ⧉ traz  ",
        Style::default()
            .bg(mode_color)
            .fg(theme.bg_dark)
            .add_modifier(Modifier::BOLD),
    ));

    let right_bar = Paragraph::new(Line::from(right_spans))
        .alignment(Alignment::Right)
        .style(Style::default().bg(theme.bg_dark));
    f.render_widget(right_bar, status_layout[1]);
}

/// The most useful keys of the notes page, for what is on it.
fn notes_hints(app: &App) -> &'static str {
    let page = &app.notes;
    let note = page.note().is_some();
    match (page.focus, page.view) {
        (Focus::Search, _) => "",
        (Focus::Write, _) => "Esc Save & close  •  Ctrl+T Checkbox  •  Ctrl+Z Undo",
        (Focus::Read, NoteState::Deleted) => {
            "r Bring back  •  d Delete for good  •  j/k Scroll  •  Esc Back  •  ? All keys"
        }
        (Focus::Read, _) => "e Write  •  Space Done  •  j/k Scroll  •  Esc Back  •  ? All keys",
        (Focus::List, _) if !note => "n New note  •  ? All keys",
        (Focus::List, NoteState::Open) => {
            "n New  •  e Write  •  Space Done  •  / Search  •  Enter Read  •  ? All keys"
        }
        (Focus::List, NoteState::Done) => {
            "Space Open again  •  Enter Read  •  ←/→ Tabs  •  / Search  •  ? All keys"
        }
        (Focus::List, NoteState::Deleted) => {
            "r Bring back  •  d Delete for good  •  Enter Read  •  ←/→ Tabs  •  ? All keys"
        }
    }
}

const BETWEEN_HINTS: &str = "  •  ";

/// As many of the key hints as fit in `width` columns. The last one, which
/// leads to all the keys, goes last.
fn fit_hints(hints: &str, width: usize) -> Vec<&str> {
    let mut hints: Vec<&str> = hints.split(BETWEEN_HINTS).collect();
    while hints.len() > 1 && columns(&hints.join(BETWEEN_HINTS)) > width {
        hints.remove(hints.len() - 2);
    }
    hints
}

/// Generate a human-friendly relative time string
pub(crate) fn relative_time(then: &chrono::DateTime<chrono::Utc>) -> String {
    let delta = chrono::Utc::now().signed_duration_since(*then);

    if delta.num_seconds() < 60 {
        "just now".to_string()
    } else if delta.num_minutes() < 60 {
        format!("{}m ago", delta.num_minutes())
    } else if delta.num_hours() < 24 {
        format!("{}h ago", delta.num_hours())
    } else {
        format!("{}d ago", delta.num_days())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use traz_db::{Db, RewindScope};

    #[test]
    fn hints_that_do_not_fit_are_left_out() {
        let hints = "n New  •  e Write  •  Space Done  •  ? All keys";
        let all = ["n New", "e Write", "Space Done", "? All keys"];
        assert_eq!(fit_hints(hints, 100), all);
        // The last one stays: it leads to all the others.
        assert_eq!(fit_hints(hints, 30), ["n New", "? All keys"]);
        assert_eq!(fit_hints(hints, 3), ["? All keys"]);
    }

    #[tokio::test]
    async fn the_header_has_a_tab_for_each_page() {
        use crossterm::event::KeyCode;

        /// The text of the header, and that of the open tab.
        fn header(app: &mut App, width: u16) -> (String, String) {
            let theme = Theme::dark();
            let mut terminal = Terminal::new(TestBackend::new(width, 20)).unwrap();
            terminal.draw(|f| draw(f, app)).unwrap();
            let cells = &terminal.backend().buffer().content[..usize::from(width)];
            let text = |is_open: bool| {
                let cells = cells.iter().filter(|c| !is_open || c.bg == theme.sel_bg);
                cells.map(|c| c.symbol()).collect::<String>()
            };
            // The tab ends with the wedge before the next one.
            let tab = text(true);
            let tab = tab.trim_matches(|c: char| !c.is_ascii_graphic());
            (text(false).trim_end().to_owned(), tab.to_owned())
        }
        async fn press(app: &mut App, key: KeyCode) {
            let quits = crate::input::handle_input(app, key.into()).await.unwrap();
            assert!(!quits);
        }

        let (_dir, mut app) = app_with(&[("cli", "note", "x", None, 0)]).await;
        let (line, tab) = header(&mut app, 100);
        let tabs = "  Timeline    Notes    Agents    Cuby  ";
        assert!(line.contains(tabs), "{line}");
        assert!(
            line.contains("1 event") && line.ends_with("Tab Notes"),
            "{line}"
        );
        assert_eq!(tab, "Timeline");
        let change = traz_db::NoteChange {
            title: Some("a"),
            ..Default::default()
        };
        app.db.save_note(None, &change, "user").await.unwrap();
        press(&mut app, KeyCode::Tab).await;
        let (line, tab) = header(&mut app, 100);
        assert_eq!(tab, "Notes 1");
        assert!(line.ends_with("Tab Agents"), "{line}");
        // Where Tab is a key of the editor, it is not offered as a way out.
        press(&mut app, KeyCode::Char('n')).await;
        assert!(!header(&mut app, 100).0.contains("Tab Agents"));
        press(&mut app, KeyCode::Esc).await;
        press(&mut app, KeyCode::Tab).await;
        let (line, tab) = header(&mut app, 100);
        assert_eq!(tab, "Agents");
        assert!(line.ends_with("Tab Cuby"), "{line}");

        // Cuby's page has the project and its day on the right.
        press(&mut app, KeyCode::Tab).await;
        crate::room::live(&mut app).await;
        app.room.pet.project = Some("shop".into());
        let (line, tab) = header(&mut app, 100);
        assert_eq!(tab, "Cuby");
        assert!(line.ends_with("  shop  day 1  Tab Timeline"), "{line}");
        assert!(!line.contains("event"), "{line}");
        press(&mut app, KeyCode::Char('f')).await;
        assert!(header(&mut app, 100).0.ends_with("  shop  day 1"));
        press(&mut app, KeyCode::Esc).await;

        // In a small window the space goes first, and then the other pages.
        let (line, _) = header(&mut app, 60);
        let tabs = " Timeline  Notes 1  Agents  Cuby ";
        assert!(line.contains(tabs), "{line}");
        let (line, tab) = header(&mut app, 36);
        assert_eq!(tab, "Cuby");
        assert!(!line.contains("Notes"), "{line}");
        assert!(line.ends_with("shop  day 1"), "{line}");
        press(&mut app, KeyCode::Tab).await;
        assert_eq!(header(&mut app, 36).1, "Timeline");

        // Without Cuby there are three.
        app.settings.cuby = false;
        press(&mut app, KeyCode::BackTab).await;
        let (line, tab) = header(&mut app, 100);
        assert!(!line.contains("Cuby") && line.ends_with("Tab Timeline"));
        assert_eq!(tab, "Agents");
    }

    /// Cuby's eyes and the colour of the logo.
    fn face(app: &mut App) -> (String, Color) {
        let mut terminal = Terminal::new(TestBackend::new(110, 30)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer();
        let row: String = (0..12).map(|x| buffer[(x, 0)].symbol()).collect();
        assert_eq!(&row[row.len() - 6..], " TRAZ ");
        let colors = [0, 6, 11].map(|x| buffer[(x, 0)].bg);
        assert_eq!(colors, [colors[0]; 3]);
        (row.chars().skip(1).take(5).collect(), colors[0])
    }

    #[tokio::test]
    async fn cubys_face_shows_how_traz_is_doing() {
        use crate::cuby::News;
        use traz_integrations::recording::Stopped;

        let theme = Theme::dark();
        let (_dir, mut app) = app_with(SAMPLE).await;
        assert_eq!(face(&mut app), (" ■ ■ ".into(), theme.blue));

        for event in &mut app.all_events {
            event.timestamp -= chrono::Duration::hours(3);
            event.created_at = Some(event.timestamp);
        }
        assert_eq!(face(&mut app), (" - - ".into(), theme.blue));
        // An old commit that was pulled a moment ago is new.
        let created = app.all_events[2].created_at;
        app.all_events[2].created_at = Some(chrono::Utc::now());
        assert_eq!(face(&mut app).0, " ■ ■ ");
        app.all_events[2].created_at = created;

        app.new_arrivals = Some(News::new(&[&app.events[0]]));
        assert_eq!(face(&mut app), (" ^ ^ ".into(), theme.blue));

        app.search_query = "zebra".into();
        app.events.clear();
        assert_eq!(face(&mut app), (" @ @ ".into(), theme.blue));
        // Each page has its own search.
        crate::notes::open(&mut app).await;
        assert_eq!(face(&mut app).0, " ^ ^ ");
        app.notes.query = "zebra".into();
        assert_eq!(face(&mut app).0, " @ @ ");

        app.mode = AppMode::Confirm(ConfirmAction::Undo(1));
        assert_eq!(face(&mut app), (" O O ".into(), theme.yellow));
        app.watch.stopped = Some(Stopped::Commits);
        assert_eq!(face(&mut app), (" X X ".into(), theme.red));
        assert_eq!(crate::cuby::mood(&app).meaning(), "traz is not recording");

        app.settings.cuby = false;
        let header = &screen(&mut app, 110, 30)[0];
        assert!(header.starts_with(" TRAZ "), "{header}");
        assert!(header.contains(" +1 new "), "{header}");
        assert!(!header.contains('“'), "{header}");
    }

    #[tokio::test]
    async fn what_cuby_says_fits_in_the_header() {
        use crate::cuby::News;
        use traz_integrations::recording::Stopped;

        let (_dir, mut app) = app_with(SAMPLE).await;
        let header = |app: &mut App, width| screen(app, width, 12)[0].trim_end().to_owned();
        let quiet = header(&mut app, 80);
        assert!(quiet.contains("5 events") && quiet.ends_with("Tab Notes"));
        assert!(!quiet.contains('“'), "{quiet}");

        app.new_arrivals = Some(News::new(&[&app.events[0]]));
        let id = app.events[0].id.unwrap();
        let wide = header(&mut app, 116);
        assert!(wide.contains(&format!("5 events  “Got it! Claude Code saved #{id}.”")));
        assert!(wide.ends_with("Tab Notes"), "{wide}");
        // In a narrow window, the number of events stays.
        let narrow = header(&mut app, 80);
        assert!(narrow.ends_with(&format!("5 events  “Claude Code saved #{id}.”")));

        app.watch.stopped = Some(Stopped::Commits);
        let wide = header(&mut app, 116);
        assert!(wide.contains("5 events  “I can't see your commits. Run traz init”"));
        // What is wrong is said before anything else, and the other tabs go.
        let narrow = header(&mut app, 80);
        let says = "5 events  “I can't see your commits. Run traz init”";
        assert!(narrow.ends_with(says), "{narrow}");
        assert!(narrow.contains(" Timeline ") && !narrow.contains(" Notes "));
        let less_narrow = header(&mut app, 86);
        assert!(less_narrow.ends_with("“I can't see commits. Run traz init”"));
        assert!(less_narrow.contains(" Cuby "), "{less_narrow}");
        for width in 67..120 {
            assert!(header(&mut app, width).contains("“I can't see "), "{width}");
        }
        crate::notes::open(&mut app).await;
        assert!(header(&mut app, 80).contains("  “I can't see your commits. Run traz init”"));
        app.mode = AppMode::List;

        let complaints = [
            Stopped::Commits,
            Stopped::CommitsWithOtherHooks,
            Stopped::LastCommit,
            Stopped::ClaudeCode,
        ];
        for stopped in complaints.into_iter().map(Some).chain([None]) {
            app.watch.stopped = stopped;
            // What is wrong takes the place of the other tabs.
            let least = if stopped.is_some() { 50 } else { 60 };
            for width in 30..130 {
                let header = header(&mut app, width);
                assert_eq!(
                    header.contains('“'),
                    header.contains('”'),
                    "cut off at {width}: {header}"
                );
                assert!(header.contains('“') || width < least, "{width}: {header}");
            }
        }
        // In its room, Cuby says it there.
        app.watch.stopped = Some(Stopped::Commits);
        app.mode = AppMode::Cuby;
        let rows = screen(&mut app, 100, 24);
        assert!(!rows[0].contains('“'), "{}", rows[0]);
        assert!(has(&rows[1..], "“I can't see your commits. Run traz init”"));
    }

    #[tokio::test]
    async fn the_settings_window_shows_everything_in_it() {
        let (dir, mut app) = app_with(SAMPLE).await;
        app.settings_dir = Some(dir.path().to_path_buf());
        app.mode = AppMode::Settings;
        for theme in [TuiTheme::Dark, TuiTheme::Light, TuiTheme::Custom] {
            app.settings.theme = theme;
            for width in [56, 80, 120, 200] {
                let text = screen(&mut app, width, 24).join("\n");
                let value = match theme {
                    TuiTheme::Dark => "Catppuccin Dark ]",
                    TuiTheme::Light => "Catppuccin Light ]",
                    TuiTheme::Custom => "Custom (theme.json) ]",
                };
                for part in [
                    value,
                    "Timeline Line",
                    "[ ✓ Connected ]",
                    "Event IDs",
                    "[ ✓ Active ]",
                    "Cuby",
                    "[ ✓ On ]",
                    "j/k Navigate  •  Space Toggle  •  Esc Close",
                    "✓ Saved for next time, in every project",
                ] {
                    assert!(text.contains(part), "{part} at {width}:\n{text}");
                }
            }
        }
        app.settings.cuby = false;
        app.not_saved = Some("Could not write /home/me/.local/share/traz/tui.toml: no".into());
        let text = screen(&mut app, 80, 24).join("\n");
        assert!(text.contains("[ ✗ Off ]"), "{text}");
        assert!(
            text.contains("✗ Only for now, not saved: Could not"),
            "{text}"
        );
        assert!(text.contains("tui.toml: no"), "{text}");
        assert!(!text.contains("Saved for next time"), "{text}");
    }

    #[tokio::test]
    async fn the_list_of_keys_explains_cubys_face() {
        let (_dir, mut app) = app_with(SAMPLE).await;
        app.show_help = true;
        for page in [AppMode::List, AppMode::Notes] {
            app.mode = page;
            for height in [24, 40] {
                let text = screen(&mut app, 80, height).join("\n");
                assert!(text.contains("■ ■        Cuby: all good"), "{text}");
                assert!(text.contains("Tab        The next page"), "{text}");
                assert!(text.contains("Quit") || text.contains("quit"), "{text}");
            }
        }
        app.settings.cuby = false;
        assert!(!screen(&mut app, 80, 40).join("\n").contains("Cuby"));
    }

    /// Each key of Cuby's room is in the list, and the most useful ones are
    /// below the room.
    #[tokio::test]
    async fn the_keys_of_cubys_room_are_explained() {
        let (_dir, mut app) = app_with(SAMPLE).await;
        app.mode = AppMode::Cuby;
        (app.room.pet.name, app.room.pet.color) = ("Nimbus".into(), 3);
        let last = |app: &mut App, width| screen(app, width, 24).pop().unwrap();
        let all =
            "NIMBUS  \u{e0b0}  ←/→ Walk  •  a Ask  •  f Feed  •  b Backup  •  p Pet  •  ? All keys";
        assert_eq!(last(&mut app, 104).trim(), all);
        // Those that do not fit are left out, but not how to see all of them.
        let narrow = last(&mut app, 43);
        assert!(narrow.contains("←/→ Walk") && narrow.contains("? All keys"));
        assert!(!narrow.contains("Pet"), "{narrow}");
        let theme = Theme::dark();
        let mut terminal = Terminal::new(TestBackend::new(104, 24)).unwrap();
        terminal.draw(|f| draw(f, &mut app)).unwrap();
        let name = &terminal.backend().buffer()[(3, 23)];
        assert_eq!(name.bg, app.room.pet.color_on(theme.bg_dark));

        app.show_help = true;
        for height in [24, 40] {
            let text = screen(&mut app, 80, height).join("\n");
            for key in [
                "← →        Walk to the next thing",
                "Enter      Show what it stands for",
                "a /        Ask",
                "f          Feed",
                "b          Back up",
                "p          Pet",
                "r          Give it another name",
                "c          Give it another colour",
                "n          Internal notes",
                "q          Quit",
            ] {
                assert!(text.contains(key), "{key}:\n{text}");
            }
        }
    }

    /// An event that was opened in Cuby's room has no place in the timeline.
    #[tokio::test]
    async fn only_the_timeline_says_which_event_it_is() {
        let (_dir, mut app) = app_with(SAMPLE).await;
        let id = app.events[0].id.unwrap();
        app.mode = AppMode::Detail(id);
        let last = |app: &mut App| screen(app, 104, 24).pop().unwrap();
        assert!(last(&mut app).contains("[01/05]"));
        app.opened_from = AppMode::Cuby;
        assert!(!last(&mut app).contains('['), "{}", last(&mut app));
        // The tab is that of the page it was opened from.
        let rows = screen(&mut app, 104, 24);
        assert!(!rows[0].contains("5 events"), "{}", rows[0]);
    }

    /// The timeline with only what a thing in Cuby's room stands for.
    #[tokio::test]
    async fn the_timeline_says_that_it_shows_only_some() {
        use crate::facts::Thing;

        let (_dir, mut app) = app_with(SAMPLE).await;
        app.show_only(Thing::Fireflies).await;
        let rows = screen(&mut app, 104, 24);
        assert!(rows[0].contains("  1 bug fixed  "), "{}", rows[0]);
        assert!(has(&rows, "Fix token refresh race") && !has(&rows, "SSO"));
        assert!(rows[23].contains("Esc Back"), "{}", rows[23]);
        app.db
            .delete_event(app.events[0].id.unwrap())
            .await
            .unwrap();
        app.reload_events().await.unwrap();
        let rows = screen(&mut app, 104, 24);
        assert!(has(&rows, "Nothing is left here"), "{}", rows.join("\n"));
        assert!(has(&rows, "Esc goes back to Cuby."));
        // A search is about everything again.
        crate::input::handle_input(&mut app, crossterm::event::KeyCode::Char('/').into())
            .await
            .unwrap();
        assert_eq!((app.only, app.events.len()), (None, 4));
    }

    /// In the light theme, no page and no dialog has text in white, or in the
    /// terminal's own colour, which is white in most of them.
    #[tokio::test]
    async fn the_light_theme_is_readable_everywhere() {
        let (_dir, mut app) = app_with(SAMPLE).await;
        app.settings.theme = TuiTheme::Light;
        let id = app.events[0].id.unwrap();
        let change = traz_db::NoteChange {
            title: Some("a"),
            text: Some("- [ ] b"),
            ..Default::default()
        };
        app.db.save_note(None, &change, "codex").await.unwrap();
        crate::notes::open(&mut app).await;
        let confirm = AppMode::Confirm;
        for mode in [
            AppMode::List,
            AppMode::Search,
            AppMode::Detail(id),
            AppMode::Diff(id),
            AppMode::Settings,
            AppMode::Notes,
            AppMode::Cuby,
            confirm(ConfirmAction::Undo(id)),
            confirm(compress_dialog(&app, "mine", true).await),
            confirm(ConfirmAction::PurgeNote {
                id: 1,
                title: "a".into(),
            }),
        ] {
            app.previous_mode = Some(AppMode::List);
            for help in [false, true] {
                app.mode = mode.clone();
                app.show_help = help;
                let mut terminal = Terminal::new(TestBackend::new(100, 30)).unwrap();
                terminal.draw(|f| draw(f, &mut app)).unwrap();
                let buffer = terminal.backend().buffer();
                for (n, cell) in buffer.content.iter().enumerate() {
                    // In a picture, it is a pixel.
                    let text = !matches!(cell.symbol().trim(), "" | "▀");
                    assert!(
                        !text || !matches!(cell.fg, Color::White | Color::Reset),
                        "{:?} in {mode:?}, row {}, column {}",
                        cell.symbol(),
                        n / 100,
                        n % 100,
                    );
                    // Windows draws the emoji form of a sign over two columns,
                    // which moves the rest of its row.
                    assert!(!cell.symbol().contains('\u{fe0f}'), "{mode:?}");
                }
            }
        }
    }

    /// A search finds events that are too old to be loaded in the list.
    #[tokio::test]
    async fn an_old_search_result_can_be_opened() {
        let mut many: Vec<_> = (0..105)
            .map(|i| ("cli", "note", "newer", None, i as i64))
            .collect();
        many.push(("cli", "decision", "zebra", None, 5000));
        let (_dir, mut app) = app_with(&many).await;
        app.db.config.embeddings_enabled = false;
        app.search_query = "zebra".into();
        app.filter_events().await;
        assert_eq!(app.events.len(), 1);
        let id = app.events[0].id.unwrap();
        assert!(app.all_events.iter().all(|e| e.id != Some(id)));
        for mode in [AppMode::Detail(id), AppMode::Diff(id)] {
            app.mode = mode;
            let text = screen(&mut app, 100, 20).join("\n");
            assert!(text.contains("zebra"), "{text}");
            assert!(!text.contains("Error"), "{text}");
        }
        app.previous_mode = Some(AppMode::List);
        app.mode = AppMode::Confirm(ConfirmAction::Undo(id));
        let text = screen(&mut app, 100, 20).join("\n");
        assert!(text.contains("\"zebra\""), "{text}");
    }

    #[test]
    fn wrap_text_breaks_at_words_and_splits_long_words() {
        assert_eq!(wrap_text("one two three", 7), ["one two", "three"]);
        assert_eq!(wrap_text("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(
            wrap_text("Branch: abcdefghij", 8),
            ["Branch:", "abcdefgh", "ij"]
        );
        assert_eq!(wrap_text("", 5), [""]);
        for rows in [
            wrap_text("a b c d e f g", 3),
            wrap_text("x".repeat(50).as_str(), 7),
        ] {
            assert!(rows.iter().all(|r| r.chars().count() <= 7));
        }
    }

    /// An app with `anchor`, three later events on `branch`, and a preview of
    /// rewinding `branch` to the anchor.
    async fn app_with_preview(branch: &str) -> (tempfile::TempDir, App, ConfirmAction) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        let event = |title: &str| {
            traz_core::Event::new("cli".into(), "note".into(), title.into(), None, None, None)
                .with_branch(Some(branch.to_string()))
        };
        let anchor = db.insert_event(&event("anchor")).await.unwrap();
        for i in 0..3 {
            db.insert_event(&event(&format!("after {i}")))
                .await
                .unwrap();
        }
        let preview = db
            .preview_rewind(anchor, RewindScope::Branch(Some(branch)))
            .await
            .unwrap();
        let app = App::new(db, vec![], 0, dir.path().join("theme.json"));
        // The folder comes first so the app (and its database) is dropped
        // before it: Windows cannot delete an open file.
        (dir, app, ConfirmAction::Rewind(preview))
    }

    /// Render the popup on a `width` x `height` screen and return its rows.
    fn render(app: &App, action: &ConfirmAction, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|f| draw_confirm_popup(f, app, action, &Theme::dark(), f.area()))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    /// The popup's text with borders and whitespace removed, so text wrapped
    /// across rows can be searched for as a whole.
    fn squashed(rows: &[String]) -> String {
        rows.iter()
            .flat_map(|r| r.chars())
            .filter(|c| !c.is_whitespace() && !"│─┌┐└┘".contains(*c))
            .collect()
    }

    fn assert_complete(rows: &[String], anchor: i64, branch: &str) {
        let text = squashed(rows);
        let squash = |s: &str| s.split_whitespace().collect::<String>();
        for needle in [
            format!("Rewindtoevent#{anchor}?"),
            squash(branch),
            "Thisdeletes3laterevent(s)here.".to_string(),
            "Otherbranchesarekept.".to_string(),
            "Abackupistakenfirst;`trazrestore`undoesthis.".to_string(),
            "[y]confirm".to_string(),
            "[n/Esc]cancel".to_string(),
        ] {
            assert!(
                text.contains(&needle),
                "missing {needle:?} in:\n{}",
                rows.join("\n")
            );
        }
    }

    /// Insert an event `days` old on `branch`.
    async fn add_old(app: &App, title: &str, days: i64, branch: Option<&str>) -> i64 {
        let mut event =
            traz_core::Event::new("cli".into(), "note".into(), title.into(), None, None, None)
                .with_branch(branch.map(str::to_owned));
        event.timestamp = chrono::Utc::now() - chrono::Duration::days(days);
        app.db.insert_event(&event).await.unwrap()
    }

    /// A compress dialog for events older than 14 days, with `note`.
    async fn compress_dialog(app: &App, note: &str, editing: bool) -> ConfirmAction {
        ConfirmAction::Compress(crate::app::CompressDialog {
            preview: app.db.preview_compress(14).await.unwrap(),
            note: note.to_owned(),
            editing_note: editing,
        })
    }

    /// #37: the compress dialog says how many events go, from when, that
    /// every branch is affected, and what replaces them.
    #[tokio::test]
    async fn compress_dialog_describes_what_it_replaces() {
        let (_dir, app, _rewind) = app_with_preview("main").await;
        add_old(&app, "old a", 40, Some("main")).await;
        add_old(&app, "old b", 20, Some("feature/x")).await;
        let oldest = (chrono::Utc::now() - chrono::Duration::days(40))
            .format("%Y-%m-%d")
            .to_string();

        for (width, height) in [(80, 24), (40, 30)] {
            let text = squashed(&render(
                &app,
                &compress_dialog(&app, "", false).await,
                width,
                height,
            ));
            for needle in [
                "Compresseventsolderthan14day(s)?".to_string(),
                format!("Thisreplaces2event(s)from{oldest}"),
                "oneverybranchandfromeverytool,withonesummaryevent.".to_string(),
                "Summary:alistofthecompressedevents'dates,typesandtitles.".to_string(),
                "[←/→]changetheage[e]writeyourownsummary".to_string(),
                "[y]confirm".to_string(),
            ] {
                assert!(
                    text.contains(&needle),
                    "{width}x{height}: missing {needle:?} in {text}"
                );
            }
        }

        let text = squashed(&render(
            &app,
            &compress_dialog(&app, "Auth sprint", false).await,
            80,
            24,
        ));
        assert!(
            text.contains("Summary:\"Authsprint\",thenalistofthecompressedevents."),
            "{text}"
        );
    }

    #[tokio::test]
    async fn compress_dialog_while_typing_hides_the_answer_keys() {
        let (_dir, app, _rewind) = app_with_preview("main").await;
        add_old(&app, "old", 40, None).await;
        let text = squashed(&render(
            &app,
            &compress_dialog(&app, "my note", true).await,
            80,
            24,
        ));
        assert!(text.contains("Yoursummary:mynote▏"), "{text}");
        assert!(text.contains("[Esc]done"), "{text}");
        assert!(!text.contains("[y]confirm"), "{text}");
    }

    #[tokio::test]
    async fn compress_dialog_with_nothing_to_compress_says_so() {
        let (_dir, app, _rewind) = app_with_preview("main").await;
        let text = squashed(&render(
            &app,
            &compress_dialog(&app, "", false).await,
            80,
            24,
        ));
        assert!(
            text.contains("Noeventsareolderthan14day(s),sothereisnothingtocompress."),
            "{text}"
        );
        assert!(!text.contains("backup"), "{text}");
    }

    /// #35: the dialog only promises an undo when a backup will be taken.
    #[tokio::test]
    async fn delete_dialogs_say_whether_a_backup_is_taken() {
        let (_dir, mut app, action) = app_with_preview("main").await;
        let undo = ConfirmAction::Undo(1);
        add_old(&app, "old", 40, None).await;
        let compress = compress_dialog(&app, "", false).await;
        for action in [&action, &undo, &compress] {
            let text = squashed(&render(&app, action, 80, 24));
            assert!(text.contains("Abackupistakenfirst;"), "{text}");
            assert!(!text.contains("cannotbeundone"), "{text}");
        }

        app.db.config.backup_keep = 0;
        for action in [&action, &undo, &compress] {
            let text = squashed(&render(&app, action, 80, 24));
            assert!(text.contains("Thiscannotbeundone."), "{text}");
            assert!(!text.contains("backup"), "{text}");
        }
    }

    // Review of #51, P2: on an 80-column terminal the old fixed 45% popup cut
    // off the branch, the event ID and the warning.
    #[tokio::test]
    async fn rewind_popup_shows_everything_on_an_80_column_terminal() {
        for branch in [
            "fix/safe-rewind-33",
            "feature/a-very-long-branch-name-that-cannot-fit-on-one-popup-line",
            "(detached at 0123456789abcdef0123456789abcdef01234567)",
        ] {
            let (_dir, app, action) = app_with_preview(branch).await;
            let ConfirmAction::Rewind(preview) = &action else {
                unreachable!()
            };
            let rows = render(&app, &action, 80, 24);
            assert_complete(&rows, preview.anchor_id(), branch);
        }
    }

    #[tokio::test]
    async fn rewind_popup_fits_a_narrow_terminal() {
        let branch = "feature/a-very-long-branch-name-that-cannot-fit-on-one-popup-line";
        let (_dir, app, action) = app_with_preview(branch).await;
        let ConfirmAction::Rewind(preview) = &action else {
            unreachable!()
        };
        for width in [30, 40] {
            let rows = render(&app, &action, width, 30);
            assert_complete(&rows, preview.anchor_id(), branch);
        }
    }

    #[tokio::test]
    async fn rewind_popup_stays_inside_a_tiny_screen() {
        let (_dir, app, action) = app_with_preview("main").await;
        // Must not panic, even when the message cannot fit.
        for (w, h) in [(10, 4), (1, 1), (0, 0)] {
            render(&app, &action, w, h);
        }
    }

    /// An app over a database holding `events` (tool, type, title, branch,
    /// age in minutes), loaded the way `traz tui` loads them.
    async fn app_with(
        events: &[(&str, &str, &str, Option<&str>, i64)],
    ) -> (tempfile::TempDir, App) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        for (tool, kind, title, branch, minutes) in events {
            let mut e = traz_core::Event::new(
                (*tool).into(),
                (*kind).into(),
                (*title).into(),
                None,
                None,
                None,
            )
            .with_branch(branch.map(str::to_owned));
            e.timestamp = chrono::Utc::now() - chrono::Duration::minutes(*minutes);
            db.insert_event(&e).await.unwrap();
        }
        let loaded = db
            .get_latest_events(crate::timeline::PAGE_SIZE)
            .await
            .unwrap();
        let total = db.count_events().await.unwrap();
        let app = App::new(db, loaded, total, dir.path().join("theme.json"));
        (dir, app)
    }

    /// Draw the whole screen and return its rows.
    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect()
    }

    const SAMPLE: &[(&str, &str, &str, Option<&str>, i64)] = &[
        (
            "claude-code",
            "bug_fix",
            "Fix token refresh race",
            Some("main"),
            4,
        ),
        (
            "cursor",
            "feature",
            "Add SSO login page",
            Some("feat/sso"),
            50,
        ),
        (
            "cli",
            "decision",
            "Keep sessions in Redis",
            Some("main"),
            200,
        ),
        (
            "claude-code",
            "checkpoint",
            "Before auth rewrite",
            Some("main"),
            60 * 26,
        ),
        ("codex", "revert", "Revert flaky retry", None, 60 * 24 * 9),
    ];

    fn has(rows: &[String], needle: &str) -> bool {
        rows.iter().any(|r| r.contains(needle))
    }

    #[tokio::test]
    async fn the_list_groups_events_by_day_and_shows_who_did_what_where() {
        // The sample's first three events are up to 200 minutes old, so they
        // are all "today" only after 03:30 local time. Earlier than that the
        // day groups differ, so this layout cannot be checked.
        let now = chrono::Local::now();
        let since_midnight = now.signed_duration_since(
            now.date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_local_timezone(chrono::Local)
                .earliest()
                .unwrap_or(now),
        );
        if since_midnight < chrono::Duration::minutes(210) {
            eprintln!("skipped: the sample spans midnight at this time of day");
            return;
        }
        let (_dir, mut app) = app_with(SAMPLE).await;
        let rows = screen(&mut app, 100, 16);
        let text = rows.join("\n");
        assert!(rows[1].starts_with(" Today  3 events"), "{text}");
        assert!(has(&rows, " Yesterday  1 event "), "{text}");
        for needle in [
            "#1 ├● fix        Fix token refresh race",
            "#3 └● decision",
            "#4 └◆ checkpoint Before auth rewrite",
            "claude-code main",
            "cursor      feat/sso",
            "4m ago",
            "5 events",
            "? All keys",
        ] {
            assert!(has(&rows, needle), "missing {needle:?} in:\n{text}");
        }
        // Emoji are gone from the list: they are double width in some
        // terminals and pushed the columns out of line.
        for emoji in ["📝", "❌", "🌿", "📌", "🧪"] {
            assert!(!text.contains(emoji), "{text}");
        }
    }

    #[tokio::test]
    async fn narrow_terminals_keep_the_title_and_drop_side_columns() {
        let (_dir, mut app) = app_with(SAMPLE).await;
        let rows = screen(&mut app, 40, 12);
        let text = rows.join("\n");
        assert!(has(&rows, "Fix token refresh race"), "{text}");
        assert!(has(&rows, "4m ago"), "{text}");
        assert!(!has(&rows, "claude-code"), "agent column hidden:\n{text}");
        assert!(!has(&rows, "feat/sso"), "branch column hidden:\n{text}");
        // Tiny or empty screens do not panic.
        for (w, h) in [(12, 4), (1, 1), (0, 0)] {
            screen(&mut app, w, h);
        }
    }

    #[tokio::test]
    async fn an_empty_database_says_how_to_start_recording() {
        let (_dir, mut app) = app_with(&[]).await;
        let rows = screen(&mut app, 90, 18);
        let text = rows.join("\n");
        for needle in [
            "No events yet",
            "traz init",
            "connect your AI tools",
            "traz log \"message\"",
            "New events appear here as they are recorded.",
        ] {
            assert!(has(&rows, needle), "missing {needle:?} in:\n{text}");
        }
        app.search_query = "redis".into();
        let rows = screen(&mut app, 90, 18);
        assert!(
            has(&rows, "No events match \"redis\""),
            "{}",
            rows.join("\n")
        );
        assert!(has(&rows, "Esc clears the search."));
    }

    #[tokio::test]
    async fn the_header_says_when_not_every_event_is_loaded() {
        let many: Vec<_> = (0..105)
            .map(|i| ("cli", "note", "e", None, i as i64))
            .collect();
        let (_dir, mut app) = app_with(&many).await;
        let rows = screen(&mut app, 100, 10);
        assert!(
            has(&rows, "100 of 105 events loaded"),
            "{}",
            rows.join("\n")
        );
        // At the end of the loaded events, the list says more exist.
        app.selected = app.events.len() - 1;
        let rows = screen(&mut app, 100, 10);
        assert!(has(&rows, "↓ 5 older events"), "{}", rows.join("\n"));
    }

    #[tokio::test]
    async fn the_key_list_shows_every_key_and_fits() {
        let (_dir, mut app) = app_with(SAMPLE).await;
        app.show_help = true;
        let rows = screen(&mut app, 80, 30);
        let text = rows.join("\n");
        for needle in [
            " Keys ",
            "Move around",
            "Open the event",
            "Rewind this branch to the event",
            "Compress old events into a summary",
            "Show or hide this list",
            "`traz restore` undoes them.",
            "? or Esc to close",
            "Esc Close",
        ] {
            assert!(has(&rows, needle), "missing {needle:?} in:\n{text}");
        }
        for (w, h) in [(40, 12), (10, 5), (0, 0)] {
            screen(&mut app, w, h);
        }
    }

    #[tokio::test]
    async fn the_detail_view_shows_branch_diff_commit_and_session() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("traz.db")).await.unwrap();
        let event = traz_core::Event::new(
            "git".into(),
            "commit".into(),
            "abc1234 — fix: handle empty token".into(),
            Some("Return early when the token is empty.".into()),
            Some(vec!["src/auth.rs".into()]),
            None,
        )
        .with_branch(Some("feat/login".into()))
        .with_session("s-42".into())
        .with_diff("--- a\n+++ b\n+fixed".into())
        .with_metadata(serde_json::json!({"commit_hash": "abc1234"}));
        let id = db.insert_event(&event).await.unwrap();
        let loaded = db.get_latest_events(10).await.unwrap();
        let mut app = App::new(db, loaded, 1, dir.path().join("theme.json"));
        app.mode = AppMode::Detail(id);
        let rows = screen(&mut app, 100, 30);
        let text = rows.join("\n");
        for needle in [
            "BRANCH  feat/login ",
            "DIFF  3 lines, press d ",
            "COMMIT  abc1234 ",
            "SESSION  s-42 ",
            "src/auth.rs",
            "Return early when the token is empty.",
        ] {
            assert!(has(&rows, needle), "missing {needle:?} in:\n{text}");
        }
        drop(app);
    }

    #[tokio::test]
    #[ignore = "prints the screen for a visual check"]
    async fn print_screens() {
        let (_dir, mut app) = app_with(SAMPLE).await;
        for (w, h) in [(100, 16), (64, 14), (40, 12)] {
            println!("{}", screen(&mut app, w, h).join("\n"));
        }
        app.show_help = true;
        println!("{}", screen(&mut app, 80, 28).join("\n"));
        let (_dir2, mut empty) = app_with(&[]).await;
        println!("{}", screen(&mut empty, 90, 18).join("\n"));
    }
}
