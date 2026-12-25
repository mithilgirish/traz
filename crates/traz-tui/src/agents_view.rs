//! Draws the page with the coding agents: the list, and what is known about the
//! selected one. A narrow terminal shows one of them at a time.

use chrono::{DateTime, Local, Utc};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};
use traz_core::{LiveAgent, LiveStatus, short_span};
use traz_integrations::live;

use crate::agents::{AgentsPage, VIEWS, View};
use crate::app::App;
use crate::editor::{clip, columns};
use crate::notes_view::{
    SPLIT_WIDTH, draw_in_the_middle, draw_scrollbar, key_style, line_at, long_time, muted,
    short_time,
};
use crate::timeline::agent_color;
use crate::ui::{Theme, wrap_text};

/// The widest text about an agent. Longer lines are hard to follow.
const TEXT_WIDTH: usize = 90;

/// Draw the page.
pub fn draw(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    f.render_widget(
        Block::default().style(Style::default().bg(theme.bg_dark)),
        area,
    );
    let page = &app.agents;
    if page.all.is_empty() {
        draw_welcome(f, app, theme, area);
    } else if area.width >= SPLIT_WIDTH {
        let list = (area.width / 2).clamp(42, 72);
        let [list, about] =
            Layout::horizontal([Constraint::Length(list), Constraint::Min(0)]).areas(area);
        draw_list(f, app, theme, list);
        draw_about(f, app, theme, about);
    } else if page.inspects {
        draw_about(f, app, theme, area);
    } else {
        draw_list(f, app, theme, area);
    }
}

fn color(status: LiveStatus, theme: &Theme) -> Color {
    match status {
        LiveStatus::Running => theme.blue,
        LiveStatus::Waiting | LiveStatus::Stale => theme.yellow,
        LiveStatus::Completed => theme.green,
        LiveStatus::Failed => theme.red,
        LiveStatus::Idle | LiveStatus::Stopped => theme.text_muted,
    }
}

// ── The list ────────────────────────────────────────────────────────

fn draw_list(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    let page = &app.agents;
    let [_, tabs, notice, list] = Layout::vertical([
        Constraint::Length(u16::from(area.height >= 12)),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);
    f.render_widget(tabs_line(page, theme), tabs);
    let width = usize::from(area.width).saturating_sub(3);
    if let Some(problem) = &page.problem {
        let text = clip(&format!("✗ {problem}"), width);
        let style = Style::default().fg(theme.red);
        f.render_widget(Line::styled(format!("  {text}"), style), notice);
    } else if page.only_here {
        let project = page.project.as_deref().unwrap_or_default();
        let name = project.rsplit(['/', '\\']).next().unwrap_or(project);
        let text = clip(&format!("Only in {name}"), width);
        let style = Style::default().fg(theme.green);
        f.render_widget(Line::styled(format!("  {text}"), style), notice);
    }

    let agents = page.listed(page.view);
    if agents.is_empty() {
        let list = Rect {
            x: list.x + 2.min(list.width),
            width: list.width.saturating_sub(3),
            ..list
        };
        let text = Paragraph::new(nothing_listed(page, theme)).wrap(Wrap { trim: false });
        f.render_widget(text, list);
        return;
    }

    let now = Utc::now();
    let width = usize::from(list.width);
    let mut rows: Vec<Line> = Vec::new();
    let mut selected = 0..0;
    for agent in agents {
        let is_selected = page.selected == Some(agent.id);
        if is_selected {
            selected = rows.len()..rows.len() + 2;
        }
        let background = is_selected.then_some(match page.inspects {
            true => theme.panel_bg,
            false => theme.sel_bg,
        });
        rows.extend(card(agent, background, width, theme, now));
    }

    let height = usize::from(list.height);
    let total = rows.len();
    let mut first = app.agents.list_scroll;
    first = first.max(selected.end.saturating_sub(height));
    first = first.min(selected.start).min(total.saturating_sub(height));
    app.agents.list_scroll = first;
    for (y, row) in rows.iter().skip(first).take(height).enumerate() {
        f.render_widget(row, line_at(list, y as u16));
    }
    draw_scrollbar(f, theme, list, total, first);
}

/// "All 5   Active 2   Finished 3".
fn tabs_line<'a>(page: &AgentsPage, theme: &Theme) -> Line<'a> {
    let mut spans = vec![Span::raw("  ")];
    for view in VIEWS {
        let (name, number) = match view == page.view {
            true => (
                Style::default().fg(theme.text_main).bold().underlined(),
                Style::default().fg(theme.blue),
            ),
            false => (muted(theme), muted(theme)),
        };
        spans.push(Span::styled(view.name(), name));
        let count = page.listed(view).len();
        spans.push(Span::styled(format!(" {count}   "), number));
    }
    Line::from(spans)
}

/// The two rows of an agent: who it is, its task and the time; then what it is
/// doing, where, and its process. `background` is that of the selected one.
fn card<'a>(
    agent: &LiveAgent,
    background: Option<Color>,
    width: usize,
    theme: &Theme,
    now: DateTime<Utc>,
) -> [Line<'a>; 2] {
    let status = Style::default().fg(color(agent.status, theme));
    let name = Style::default().fg(agent_color(&agent.agent, theme)).bold();
    let mut task = Style::default().fg(theme.text_main);
    if background.is_some() {
        task = task.bold();
    }
    let bar = match background {
        Some(_) => Span::styled("▍", Style::default().fg(theme.blue)),
        None => Span::raw(" "),
    };
    let row = |mut left: Vec<Span<'a>>, right: Span<'a>| {
        left.insert(0, bar.clone());
        let line = in_a_row(left, right, width);
        match background {
            Some(color) => line.style(Style::default().bg(color)),
            None => line,
        }
    };

    let mut place = String::new();
    for part in [Some(agent.place()), agent.branch.as_deref()] {
        if let Some(part) = part.filter(|part| !part.is_empty()) {
            place.push_str(&format!(" · {part}"));
        }
    }
    let state = match (agent.status, agent.duration(now)) {
        (LiveStatus::Waiting, _) => "waits for you".to_owned(),
        (LiveStatus::Stale, _) => "stale".to_owned(),
        (status, Some(took)) if status.is_over() => {
            format!("{} after {}", status.as_str(), short_span(took))
        }
        (status, _) => status.as_str().to_owned(),
    };
    [
        row(
            vec![
                Span::styled(agent.status.mark(), status.bold()),
                Span::styled(format!(" {}  ", live::agent_name(&agent.agent)), name),
                Span::styled(agent.task.clone().unwrap_or_default(), task),
            ],
            Span::styled(time(agent, now), status),
        ),
        row(
            vec![
                Span::styled(format!("  {state}"), status),
                Span::styled(place, muted(theme)),
            ],
            Span::styled(agent.process_label().unwrap_or_default(), muted(theme)),
        ),
    ]
}

/// How long an agent has been at it, or when it was done.
fn time(agent: &LiveAgent, now: DateTime<Utc>) -> String {
    match agent.status {
        LiveStatus::Waiting => short_span(now - agent.updated_at),
        LiveStatus::Running => short_span(agent.duration(now).unwrap_or_default()),
        LiveStatus::Idle => short_time(agent.started_at, now.with_timezone(&Local)),
        _ => {
            let end = agent.task_ended_at.unwrap_or(agent.last_change());
            short_time(end, now.with_timezone(&Local))
        }
    }
}

/// `left` as far as it fits beside `right`, which goes if it would leave little
/// of the rest.
fn in_a_row<'a>(left: Vec<Span<'a>>, right: Span<'a>, width: usize) -> Line<'a> {
    let width = width.saturating_sub(1);
    let right_width = columns(&right.content);
    let has_right = right_width > 0 && width >= right_width + 24;
    let mut room = match has_right {
        true => width - right_width - 2,
        false => width,
    };
    let mut spans = Vec::new();
    for span in left {
        let text = clip(&span.content, room);
        room -= columns(&text);
        spans.push(Span::styled(text, span.style));
    }
    if has_right {
        spans.push(Span::raw(" ".repeat(room + 2)));
        spans.push(right);
    }
    Line::from(spans)
}

/// What to say, and do, when no agent is on this tab.
fn nothing_listed<'a>(page: &AgentsPage, theme: &Theme) -> Vec<Line<'a>> {
    let heading = match page.view {
        View::All => "No agents in this project",
        View::Active => "No agent is at work",
        View::Finished => "No finished tasks",
    };
    let press = |key: &'static str, what: &'static str| {
        Line::from(vec![
            Span::styled(key, key_style(theme)),
            Span::styled(format!(" {what}"), muted(theme)),
        ])
    };
    let mut lines = vec![
        Line::styled(heading, Style::default().fg(theme.text_main).bold()),
        Line::raw(""),
    ];
    if page.view != View::All {
        lines.push(press("←/→", "shows the others"));
    }
    if page.only_here {
        lines.push(press("p", "shows those of all projects"));
    }
    lines
}

/// Before the first agent: what the page is for, and how they get here.
fn draw_welcome(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let heading = Style::default().fg(theme.text_main).bold();
    let text = |text: String| Line::styled(text, muted(theme));
    let way = |how: &'static str, what: &'static str| {
        Line::from(vec![
            Span::styled(format!("{how:<20}"), key_style(theme)),
            Span::styled(what, muted(theme)),
        ])
    };
    let page = &app.agents;
    let lines = if let Some(problem) = &page.problem {
        vec![
            Line::styled("The agents cannot be read", heading),
            Line::raw(""),
            text(problem.clone()),
        ]
    } else if page.is_off {
        vec![
            Line::styled("The agents are not kept", heading),
            Line::raw(""),
            text("traz was told not to keep what your coding agents do.".into()),
            Line::raw(""),
            way("traz agents on", "changes that for this computer"),
            way("traz doctor", "says so, too, if it is only this project"),
        ]
    } else {
        vec![
            Line::styled("No agents at work", heading),
            Line::raw(""),
            text("Claude Code, Codex, Grok Build and others show up here".into()),
            text("while they work: on what, for how long, and whether".into()),
            text("one of them waits for you.".into()),
            Line::raw(""),
            way("traz init", "connects the ones on this computer"),
            way("traz doctor", "shows which ones are connected"),
            way("traz setup shell", "is for others, such as aider"),
        ]
    };
    draw_in_the_middle(f, app, theme, area, lines);
}

// ── About one of them ───────────────────────────────────────────────

fn draw_about(f: &mut Frame, app: &mut App, theme: &Theme, area: Rect) {
    f.render_widget(
        Block::default().style(Style::default().bg(theme.panel_bg)),
        area,
    );
    let Some(agent) = app.agents.agent() else {
        return;
    };
    let text = Rect {
        x: area.x + 3.min(area.width),
        y: area.y + 1.min(area.height),
        width: area.width.saturating_sub(6),
        height: area.height.saturating_sub(2),
    };
    let width = usize::from(text.width).clamp(1, TEXT_WIDTH);
    let rows = about(agent, width, theme, Utc::now());
    let height = usize::from(text.height);
    let first = app.agents.scroll.min(rows.len().saturating_sub(height));
    for (y, row) in rows.iter().skip(first).take(height).enumerate() {
        f.render_widget(row, line_at(text, y as u16));
    }
    if app.agents.inspects {
        // A bar at the edge, so that it is clear where the keys go.
        let edge = Rect {
            width: area.width.min(1),
            ..area
        };
        for y in 0..area.height {
            let style = Style::default().fg(theme.pink);
            f.render_widget(Line::styled("▍", style), line_at(edge, y));
        }
    }
    let beside = Rect {
        y: text.y,
        height: text.height,
        ..area
    };
    draw_scrollbar(f, theme, beside, rows.len(), first);
    app.agents.scroll = first;
}

/// All that is known about an agent, in rows of at most `width` columns.
fn about<'a>(agent: &LiveAgent, width: usize, theme: &Theme, now: DateTime<Utc>) -> Vec<Line<'a>> {
    let status = Style::default().fg(color(agent.status, theme));
    let name = Style::default().fg(agent_color(&agent.agent, theme)).bold();
    let wrapped = |text: &str, style: Style| {
        let rows = wrap_text(text, width).into_iter();
        rows.map(|row| Line::styled(row, style)).collect::<Vec<_>>()
    };
    let mut rows = vec![
        Line::styled(live::agent_name(&agent.agent).to_owned(), name),
        Line::from(vec![
            Span::styled(format!("{} ", agent.status.mark()), status.bold()),
            Span::styled(agent.state(now), status),
        ]),
    ];
    if let Some(detail) = &agent.detail {
        rows.extend(wrapped(detail, muted(theme)));
    }
    rows.push(Line::raw(""));
    match &agent.task {
        Some(task) => rows.extend(wrapped(task, Style::default().fg(theme.text_main).bold())),
        None if agent.project.is_none() => {
            let why = "Its task is not kept: the folder has no memory of its own.";
            rows.extend(wrapped(why, muted(theme)));
        }
        None => rows.push(Line::styled("It has no task yet.", muted(theme))),
    }
    rows.push(Line::raw(""));

    let local = now.with_timezone(&Local);
    let mut facts = Vec::new();
    if let Some(project) = &agent.project {
        facts.push(("Project", project.clone()));
    }
    if agent.project.as_ref() != Some(&agent.workspace) && !agent.workspace.is_empty() {
        facts.push(("Folder", agent.workspace.clone()));
    }
    facts.extend(agent.branch.clone().map(|branch| ("Branch", branch)));
    facts.extend(agent.process_label().map(|process| ("Process", process)));
    facts.push(("Opened", long_time(agent.started_at, local)));
    if let Some(at) = agent.ended_at {
        let code = agent.exit_code.filter(|code| *code != 0);
        let code = code.map_or(String::new(), |code| format!(", exit code {code}"));
        facts.push(("Closed", long_time(at, local) + &code));
    }
    if agent.is_from_shell() {
        facts.push((
            "Seen by",
            "your shell: it does not say itself what it does".into(),
        ));
    }
    // In a second window, an open chat would go two ways.
    let resume = live::resume_command(agent).filter(|_| !agent.is_open());
    facts.extend(resume.map(|command| ("Resume", command)));
    for (label, fact) in facts {
        let label = format!("{label:<9}");
        let room = width.saturating_sub(columns(&label)).max(1);
        for (n, row) in wrap_text(&fact, room).into_iter().enumerate() {
            let label = if n == 0 { label.clone() } else { " ".repeat(9) };
            rows.push(Line::from(vec![
                Span::styled(label, muted(theme)),
                Span::styled(row, Style::default().fg(theme.text_main)),
            ]));
        }
    }

    if !agent.files.is_empty() {
        rows.push(Line::raw(""));
        let heading = format!("Changed files ({})", agent.files.len());
        rows.push(Line::styled(heading, muted(theme).bold()));
        for file in agent.files.iter().rev() {
            rows.push(Line::styled(
                clip(file, width),
                Style::default().fg(theme.text_main),
            ));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::tests::{Page, asked, done};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use traz_core::{LiveNews, TuiTheme};

    /// The screen as text, and the colour of the text of every cell.
    fn draw_all(page: &mut Page, width: u16, height: u16) -> (Vec<String>, Vec<Vec<Color>>) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, page)).unwrap();
        let buffer = terminal.backend().buffer();
        let rows = (0..height).map(|y| {
            let cells = (0..width).map(|x| buffer[(x, y)].symbol());
            cells.collect::<String>().trim_end().to_owned()
        });
        let colors = (0..height).map(|y| (0..width).map(|x| buffer[(x, y)].fg).collect());
        (rows.collect(), colors.collect())
    }

    fn screen(page: &mut Page, width: u16, height: u16) -> Vec<String> {
        draw_all(page, width, height).0
    }

    /// The first row below the header with `what` in it.
    fn row(rows: &[String], what: &str) -> usize {
        let found = (1..rows.len()).find(|y| rows[*y].contains(what));
        found.unwrap_or_else(|| panic!("no {what:?} in\n{}", rows.join("\n")))
    }

    #[tokio::test]
    async fn the_list_is_beside_the_selected_agent() {
        let mut page = Page::busy().await;
        let (rows, colors) = draw_all(&mut page, 110, 20);
        assert!(rows[0].contains("  Agents 2  "), "{}", rows[0]);
        let theme = Theme::dark();
        let tab = rows[0].split("Agents").next().unwrap().chars().count();
        assert_eq!(colors[0][tab], theme.yellow, "one waits for the user");
        assert!(rows[2].contains("All 4   Active 2   Finished 2"));
        let pid = format!("PID {}", std::process::id());

        let waits = row(&rows, "? Codex  Fix the feed");
        assert!(rows[waits + 1].contains("  waits for you · blog · main"));
        assert!(rows[waits + 1].contains(&pid));
        let works = row(&rows, "● Claude Code  Take the payment");
        assert!(rows[works].contains(" 10m"), "{}", rows[works]);
        assert!(rows[works + 1].contains("  running · shop · main"));
        let done = row(&rows, "✓ Codex  Add a cart");
        assert!(rows[done].contains(" 29m ago"), "{}", rows[done]);
        assert!(rows[done + 1].contains("  completed after 1s · shop · main"));
        assert!(waits < works && works < done && done < row(&rows, "Write a post"));

        // What the first one wants is beside the list.
        let about = |rows: &[String], what: &str| {
            let list = 55;
            let beside: Vec<String> = rows[1..]
                .iter()
                .map(|row| row.chars().skip(list).collect())
                .collect();
            assert!(beside.iter().any(|row| row.contains(what)), "{what}");
        };
        about(&rows, "may it run `npm test`?");
        page.keys("j").await;
        let rows = screen(&mut page, 110, 20);
        for what in [
            "running for 10m",
            "Take the payment",
            "Project  /work/shop",
            "Branch   main",
            &format!("Process  {pid}"),
            "Opened   10m ago",
            "Changed files (2)",
            "src/pay.rs",
        ] {
            about(&rows, what);
        }
        let all = rows.join("\n");
        assert!(!all.contains("Resume") && !all.contains("Folder"), "{all}");

        // A closed one can go on, and its process is somebody else's by now.
        page.says(
            "claude",
            "/work/shop",
            10,
            &[LiveNews::Closed { exit_code: None }],
        )
        .await;
        crate::agents::open(&mut page).await;
        let rows = screen(&mut page, 110, 20);
        about(&rows, "stopped ");
        about(&rows, "Closed   ");
        about(&rows, "Resume   claude --resume claude-10");
        assert!(!rows[row(&rows, "stopped after")].contains("PID"));
    }

    #[tokio::test]
    async fn a_narrow_terminal_shows_the_list_or_the_agent() {
        let mut page = Page::busy().await;
        page.keys("j").await;
        let list = screen(&mut page, 60, 16).join("\n");
        assert!(list.contains("Fix the feed") && list.contains("Add a cart"));
        assert!(!list.contains("Changed files"), "{list}");
        page.keys("\n").await;
        let about = screen(&mut page, 60, 16).join("\n");
        assert!(about.contains("Changed files (2)"), "{about}");
        assert!(!about.contains("Add a cart"), "{about}");
        // Every size can be drawn.
        for keys in ["", "\u{1b}", "p", ">", "?"] {
            page.keys(keys).await;
            for (width, height) in (1..130).zip([1, 2, 3, 5, 8, 13, 30].into_iter().cycle()) {
                screen(&mut page, width, height);
            }
        }
    }

    #[tokio::test]
    async fn the_selected_agent_stays_in_view() {
        let mut page = Page::new().await;
        for n in 1..=12 {
            let task = asked(&format!("Task {n} is done"));
            page.says("codex", "/work/shop", n, &[task, done()]).await;
        }
        crate::agents::open(&mut page).await;
        for (key, task) in [("G", 12), ("k", 11), ("g", 1), ("j", 2), ("G", 12)] {
            page.keys(key).await;
            let rows = screen(&mut page, 60, 10);
            let at = row(&rows, &format!("▍✓ Codex  Task {task} is done"));
            assert!(rows[at + 1].starts_with("▍  completed"), "{}", rows[at + 1]);
            assert!(rows.iter().any(|row| row.ends_with('▐')));
        }

        // So does what is known about it, as far as there is some.
        let files = (0..20).map(|n| LiveNews::Edited {
            file: format!("src/file-{n}.rs"),
        });
        let news: Vec<_> = [asked("Many files")].into_iter().chain(files).collect();
        page.says("claude", "/work/shop", 1, &news).await;
        crate::agents::open(&mut page).await;
        page.keys("g\n").await;
        let rows = screen(&mut page, 60, 14).join("\n");
        assert!(rows.contains("Many files") && !rows.contains("file-0.rs"));
        for _ in 0..50 {
            page.keys("j").await;
        }
        let rows = screen(&mut page, 60, 14);
        assert!(rows.join("\n").contains("src/file-0.rs"));
        let last = page.agents.scroll;
        page.keys("k").await;
        screen(&mut page, 60, 14);
        assert_eq!(
            page.agents.scroll,
            last - 1,
            "it did not scroll past the end"
        );
    }

    #[tokio::test]
    async fn an_empty_page_says_how_to_fill_it() {
        let mut page = Page::new().await;
        let text = |page: &mut Page| screen(page, 90, 24).join("\n");
        let all = text(&mut page);
        for what in [
            "No agents at work",
            "traz init",
            "traz setup shell",
            " Agents  ",
        ] {
            assert!(all.contains(what), "{all}");
        }
        page.agents.is_off = true;
        let all = text(&mut page);
        assert!(all.contains("traz agents on") && !all.contains("traz init"));
        page.agents.problem = Some("disk full".into());
        assert!(text(&mut page).contains("disk full"));

        // A tab without agents says where the others are.
        let mut page = Page::busy().await;
        page.keys("pc>>").await;
        let all = text(&mut page);
        assert!(all.contains("No finished tasks") && all.contains("Only in shop"));
        assert!(all.contains("p shows those of all projects"), "{all}");
        page.agents.problem = Some("disk full".into());
        assert!(text(&mut page).contains("✗ disk full"));
    }

    #[tokio::test]
    async fn the_page_is_in_every_theme() {
        let mut page = Page::busy().await;
        page.settings.theme = TuiTheme::Light;
        let (rows, colors) = draw_all(&mut page, 110, 20);
        let waits = row(&rows, "? Codex  Fix the feed");
        assert_eq!(colors[waits][1], Theme::light().yellow);
    }

    #[tokio::test]
    #[ignore = "prints the screen for a visual check"]
    async fn print_screens() {
        let mut page = Page::busy().await;
        for (w, h) in [(120, 20), (90, 16), (64, 14), (40, 12)] {
            println!(
                "{}\n{}",
                "-".repeat(usize::from(w)),
                screen(&mut page, w, h).join("\n")
            );
        }
        page.keys("j\n").await;
        for (w, h) in [(120, 24), (64, 18)] {
            println!(
                "{}\n{}",
                "-".repeat(usize::from(w)),
                screen(&mut page, w, h).join("\n")
            );
        }
        page.show_help = true;
        println!("{}", screen(&mut page, 90, 28).join("\n"));
        page.show_help = false;
        page.keys("\u{1b}pc>").await;
        println!("{}", screen(&mut page, 90, 16).join("\n"));
        page.keys(">").await;
        println!("{}", screen(&mut page, 90, 16).join("\n"));
        let mut empty = Page::new().await;
        println!("{}", screen(&mut empty, 100, 24).join("\n"));
        println!("{}", screen(&mut empty, 60, 12).join("\n"));
        empty.agents.is_off = true;
        println!("{}", screen(&mut empty, 90, 20).join("\n"));
    }
}
