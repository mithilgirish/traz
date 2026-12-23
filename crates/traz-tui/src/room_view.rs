//! Draws Cuby's room; see [`crate::room`].

use chrono::{Local, Timelike};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Block;
use traz_core::Event;

use crate::app::App;
use crate::cuby::Mood;
use crate::editor::{clip, columns, end_of};
use crate::facts::{THINGS, Thing, without_number};
use crate::pixels::{Eyes, Picture, Pose, cuby, is_light, mix};
use crate::room::{Ask, FLIGHT, FLOOR, Room, eyes, listed, row, sentence, under};
use crate::timeline::{agent_color, type_label};
use crate::ui::{Theme, relative_time};

/// The size of the room in pixels. On a bigger screen the wall and the floor go
/// on; of a smaller one the part around Cuby is shown.
const WIDTH: i32 = 104;
const HEIGHT: i32 = 32;

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

const BLUE: Color = rgb(0x89b4fa);
const PEACH: Color = rgb(0xfab387);
const GREEN: Color = rgb(0xa6e3a1);
const MAUVE: Color = rgb(0xcba6f7);
const YELLOW: Color = rgb(0xf9e2af);
const TEAL: Color = rgb(0x94e2d5);
const RED: Color = rgb(0xf38ba8);
const PINK: Color = rgb(0xf5c2e7);
const WOOD: Color = rgb(0x9a7560);
const DARK_WOOD: Color = rgb(0x7a5a4a);
const DARKEST_WOOD: Color = rgb(0x4a3730);
/// The dark that the colours of the things are mixed with.
const DARK: Color = rgb(0x11111b);

// ── The page ────────────────────────────────────────────────────────

/// How many rows each part of the page gets.
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    room: u16,
    labels: bool,
    /// What Enter does with the thing that Cuby stands at.
    hint: bool,
    /// Empty rows before and after what Cuby says, and at the end.
    gaps: [bool; 3],
    /// More about what Cuby says.
    under: bool,
    list: u16,
}

impl Plan {
    /// What Cuby says always has its row, and `answers` have theirs. The other
    /// parts get theirs in the order in which they matter.
    fn new(height: u16, answers: u16) -> Self {
        /// Cuby from head to foot.
        const LEAST: u16 = 7;
        const WHOLE: u16 = (HEIGHT / 2) as u16;
        let mut left = height.saturating_sub(1);
        let mut take = |most: u16| {
            let rows = most.min(left);
            left -= rows;
            rows
        };
        let mut plan = Self::default();
        let has_room = height > LEAST;
        if has_room {
            plan.room = take(LEAST);
        }
        plan.under = take(1) > 0;
        plan.labels = has_room && take(1) > 0;
        plan.list = take(answers.max(1));
        if has_room {
            plan.room += take(WHOLE - LEAST);
        }
        plan.list += take(3_u16.saturating_sub(plan.list));
        plan.gaps[0] = take(1) > 0;
        plan.gaps[1] = take(1) > 0;
        plan.hint = has_room && take(1) > 0;
        plan.gaps[2] = take(1) > 0;
        plan.list += take(8_u16.saturating_sub(plan.list));
        if has_room {
            // The wall gets higher.
            plan.room += take(6);
        }
        plan.list += take(u16::MAX);
        plan
    }
}

/// Draw the page.
pub fn draw(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let background = Block::default().style(Style::default().bg(theme.bg_dark));
    f.render_widget(background, area);
    let answers = app.room.answer.as_ref().map_or(0, |a| a.events.len());
    let plan = Plan::new(area.height, answers as u16);

    let mut y = area.y;
    let mut rows = |height: u16| {
        let part = Rect { y, height, ..area }.intersection(area);
        y = y.saturating_add(height);
        part
    };
    let picture = rows(plan.room);
    let view = View::new(&app.room, picture);
    if !picture.is_empty() {
        let is_night = !(6..19).contains(&Local::now().hour());
        let scene = scene(app, theme, &view, is_night);
        scene.draw(f.buffer_mut(), picture, view.left, view.top);
    }
    if plan.labels {
        let labels = rows(1);
        let hints = plan.hint.then(|| rows(1));
        draw_labels(f, app, theme, &view, labels, hints);
    }
    rows(u16::from(plan.gaps[0]));
    draw_sentence(f, app, theme, rows(1), rows(u16::from(plan.under)));
    rows(u16::from(plan.gaps[1]));
    draw_memories(f, app, theme, rows(plan.list));
}

/// Draw `line` in the middle of `area`.
fn draw_centered(f: &mut Frame, line: Line, area: Rect) {
    f.render_widget(line.centered(), area);
}

/// The longest of `forms` that fits, or as much of the shortest as does.
fn fitting(forms: &[String], width: usize) -> String {
    let fits = forms.iter().find(|form| columns(form) <= width);
    match (fits, forms.last()) {
        (Some(form), _) => form.clone(),
        (None, Some(shortest)) => clip(shortest, width),
        (None, None) => String::new(),
    }
}

/// What Cuby says, or the line that is typed, and one more line about it.
fn draw_sentence(f: &mut Frame, app: &App, theme: &Theme, area: Rect, below: Rect) {
    let width = usize::from(area.width);
    let bold = Style::default()
        .fg(theme.text_main)
        .add_modifier(Modifier::BOLD);
    let muted = Style::default().fg(theme.text_muted);
    if let Some(typing) = &app.room.typing {
        let ask = match typing.what {
            Ask::Question => "What do you want to know? ",
            Ask::Food => "What should I remember? ",
            Ask::Name => "What is my name? ",
        };
        // It stays in its place while the text grows. Of a long text the end is
        // shown.
        let ask = if width < 50 { "> " } else { ask };
        let start = width.saturating_sub(columns(ask) + 44) / 2;
        let room = width.saturating_sub(start + columns(ask) + 2);
        let line = Line::from(vec![
            Span::raw(" ".repeat(start)),
            Span::styled(ask, muted),
            Span::styled(end_of(&typing.text, room), bold),
            Span::styled("█", Style::default().fg(theme.green)),
        ]);
        f.render_widget(line, area);
        return;
    }
    let (forms, is_good) = sentence(app);
    let text = format!("“{}”", fitting(&forms, width.saturating_sub(4)));
    let style = if is_good { bold } else { bold.fg(theme.red) };
    draw_centered(f, Line::styled(text, style), area);
    if let Some(forms) = under(app) {
        let text = fitting(&forms, width.saturating_sub(2));
        draw_centered(f, Line::styled(text, muted), below);
    }
}

/// The names of the things, under them.
fn draw_labels(
    f: &mut Frame,
    app: &App,
    theme: &Theme,
    view: &View,
    area: Rect,
    hints: Option<Rect>,
) {
    let muted = Style::default().fg(theme.text_muted);
    // Which columns each text needs. That of the thing that Cuby stands at has
    // to be there; of the others, those that are there as a whole.
    let place = |thing: Thing, text: &str, is_needed: bool| {
        let (width, area) = (columns(text) as i32, i32::from(area.width));
        let x = view.x + center(thing) - view.left - width / 2;
        let last = area - width;
        match is_needed {
            true => Some(x.clamp(0, last.max(0))),
            false => Some(x).filter(|x| (0..=last).contains(x)),
        }
    };
    let near = app.room.near;
    let mut taken = Vec::new();
    let mut things = THINGS.to_vec();
    things.sort_by_key(|thing| Some(*thing) != near);
    for thing in things {
        let count = app.room.count(thing);
        let is_near = near == Some(thing);
        let text = format!(" {} ", thing.label(count));
        let Some(x) = place(thing, &text, is_near) else {
            continue;
        };
        let end = x + columns(&text) as i32;
        if taken.iter().any(|(from, to)| x < *to && *from < end) {
            continue;
        }
        taken.push((x, end));
        let mut style = muted;
        if is_near {
            style = Style::default()
                .fg(theme.text_main)
                .bg(theme.sel_bg)
                .add_modifier(Modifier::BOLD);
        }
        if app.room.is_new(thing) {
            style = style.fg(theme.green).add_modifier(Modifier::BOLD);
        }
        f.buffer_mut()
            .set_string(area.x + x as u16, area.y, &text, style);
        if let Some(hints) = hints.filter(|_| is_near && count > 0) {
            let hint = match count {
                1 => "Enter shows it",
                _ => "Enter shows them",
            };
            if let Some(x) = place(thing, hint, true) {
                let style = Style::default().fg(theme.blue);
                f.buffer_mut()
                    .set_string(hints.x + x as u16, hints.y, hint, style);
            }
        }
    }
}

/// The newest memories, or the answer to a question. They scroll with the
/// selected one.
fn draw_memories(f: &mut Frame, app: &App, theme: &Theme, area: Rect) {
    let events = listed(app);
    let last = row(app).map_or(0, |row| row + 1);
    let first = last.saturating_sub(usize::from(area.height));
    let shown = events.iter().skip(first).take(usize::from(area.height));
    let numbers = shown.clone().filter_map(|e| Some(e.id?.to_string().len()));
    let digits = numbers.max().filter(|_| app.settings.event_ids);
    for (event, y) in shown.zip(area.y..) {
        let line = memory(app, event, theme, area.width, digits);
        f.render_widget(
            line,
            Rect {
                y,
                height: 1,
                ..area
            },
        );
    }
}

/// One memory in a row, like on the timeline. Its number has so many `digits`,
/// if it is shown.
fn memory<'a>(
    app: &App,
    event: &Event,
    theme: &Theme,
    width: u16,
    digits: Option<usize>,
) -> Line<'a> {
    let is_selected = event.id.is_some() && event.id == app.room.selected;
    let is_fresh = event.id.is_some_and(|id| app.is_fresh(id));
    let muted = Style::default().fg(theme.text_muted);
    let bold = |color| Style::default().fg(color).add_modifier(Modifier::BOLD);
    let agent = Style::default().fg(agent_color(&event.tool, theme));
    let (has_kind, has_agent) = (width >= 50, width >= 76);
    let id = match (event.id, digits) {
        (Some(id), Some(digits)) => format!("{:>width$} ", format!("#{id}"), width = digits + 1),
        _ => String::new(),
    };
    let id_style = match (is_fresh, is_selected) {
        (true, _) => bold(theme.green),
        (false, true) => bold(theme.blue),
        (false, false) => muted,
    };
    let mut spans = vec![
        Span::styled(if is_selected { "▍" } else { " " }, bold(theme.blue)),
        Span::styled(id, id_style),
        Span::styled(" ●  ", agent),
    ];
    if has_kind {
        let (kind, _) = type_label(&event.event_type);
        spans.push(Span::styled(format!("{kind:<11}"), muted));
    }
    let mut end = vec![];
    if has_agent {
        let agent_name = format!("{:<15}", clip(&event.tool, 14));
        end.push(Span::styled(agent_name, agent));
    }
    let time = relative_time(&event.timestamp);
    end.push(Span::styled(format!("{time:>8}  "), muted));

    let used: usize = spans.iter().chain(&end).map(Span::width).sum();
    let room = usize::from(width).saturating_sub(used + 1);
    let title = without_number(&event.title).lines().next();
    let title = clip(title.unwrap_or_default(), room);
    let gap = " ".repeat((room + 1).saturating_sub(columns(&title)));
    let title_style = match is_selected || is_fresh {
        true => bold(theme.text_main),
        false => Style::default().fg(theme.text_main),
    };
    spans.push(Span::styled(title, title_style));
    spans.push(Span::raw(gap));
    spans.extend(end);
    let line = Line::from(spans);
    match is_selected {
        true => line.style(Style::default().bg(theme.sel_bg)),
        false => line,
    }
}

// ── The picture ─────────────────────────────────────────────────────

/// The part of the room that is on the screen.
struct View {
    /// The size of the picture.
    width: i32,
    height: i32,
    /// Where the room begins in it.
    x: i32,
    y: i32,
    /// The first pixel that is shown.
    left: i32,
    top: i32,
}

impl View {
    fn new(room: &Room, area: Rect) -> Self {
        let (shown, rows) = (i32::from(area.width), 2 * i32::from(area.height));
        let (width, height) = (shown.max(WIDTH), rows.max(HEIGHT));
        let (cuby_x, cuby_y) = room.place();
        Self {
            width,
            height,
            x: (width - WIDTH) / 2,
            y: height - HEIGHT,
            // Cuby stays in the middle of it.
            left: (cuby_x + 8 - shown / 2).clamp(0, width - shown),
            // Rather the floor than the top, but not without Cuby's head.
            top: (height - rows).min(cuby_y - 1),
        }
    }
}

/// The middle of a thing, above its name.
fn center(thing: Thing) -> i32 {
    match thing {
        Thing::Books => 16,
        Thing::Fireflies => 40,
        Thing::Plant => 68,
        Thing::Notes => 89,
    }
}

/// Where the things begin.
const SHELF: (i32, i32) = (3, 6);
const JAR: (i32, i32) = (33, 9);
const WINDOW: (i32, i32) = (50, 2);
const PLANT: (i32, i32) = (62, 12);
const DESK: (i32, i32) = (75, 22);
const BOARD: (i32, i32) = (78, 1);

/// A place in the room, drawn into a bigger picture.
struct Canvas<'a> {
    picture: &'a mut Picture,
    x: i32,
    y: i32,
    wall: Color,
}

impl Canvas<'_> {
    fn dot(&mut self, x: i32, y: i32, color: Color) {
        self.picture.dot(self.x + x, self.y + y, color);
    }

    fn rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: Color) {
        self.picture
            .rect(self.x + x, self.y + y, width, height, color);
    }

    fn art(&mut self, x: i32, y: i32, rows: &[&str], palette: &[(char, Color)]) {
        self.picture.art(self.x + x, self.y + y, rows, palette);
    }

    fn glow(&mut self, x: i32, y: i32, radius: i32, color: Color) {
        self.picture.glow(self.x + x, self.y + y, radius, color);
    }
}

/// The whole room.
fn scene(app: &App, theme: &Theme, view: &View, is_night: bool) -> Picture {
    let room = &app.room;
    let background = theme.bg_dark;
    let violet = rgb(0x9375a2);
    let wall = mix(background, theme.blue, 0.07);
    let floor = mix(background, violet, 0.2);
    let mut picture = Picture::new(view.width, view.height, wall);
    let bottom = view.height;
    picture.rect(0, bottom - 6, view.width, 1, mix(background, violet, 0.33));
    picture.rect(0, bottom - 5, view.width, 5, floor);
    let dots = mix(floor, DARK, if is_light(background) { 0.08 } else { 0.3 });
    for x in (0..view.width).step_by(13) {
        picture.dot(x, bottom - 4, dots);
        picture.dot(x + 6, bottom - 2, dots);
    }
    let mut canvas = Canvas {
        picture: &mut picture,
        x: view.x,
        y: view.y,
        wall,
    };
    let rug = mix(background, rgb(0x8f7cc0), 0.6);
    canvas.rect(43, 28, 28, 3, mix(rug, background, 0.18));
    canvas.rect(41, 29, 32, 1, rug);

    draw_shelf(&mut canvas, room.count(Thing::Books));
    draw_window(&mut canvas, is_night);
    draw_board(&mut canvas, room.count(Thing::Notes));
    draw_plant(&mut canvas, room.count(Thing::Plant));
    draw_jar(&mut canvas, room.count(Thing::Fireflies), room.frame);

    let (x, y, is_behind_desk) = room.cuby();
    if is_behind_desk {
        draw_cuby(&mut canvas, app, theme, x, y);
    }
    draw_desk(&mut canvas, room, theme);
    if !is_behind_desk {
        draw_cuby(&mut canvas, app, theme, x, y);
    }
    draw_flight(&mut canvas, room);
    picture
}

fn draw_cuby(canvas: &mut Canvas, app: &App, theme: &Theme, x: i32, y: i32) {
    let room = &app.room;
    let mut pose = Pose {
        eyes: eyes(app),
        look: room.look(),
        step: room.step(),
        is_small: room.is_small(),
    };
    let is_awake = !matches!(pose.eyes, Eyes::Closed | Eyes::Dead);
    if is_awake && room.blinks() {
        pose.eyes = Eyes::Closed;
    }
    let color = match app.watch.stopped {
        Some(_) => Mood::Dead.color(theme),
        None => room.pet.color_on(theme.bg_dark),
    };
    // A small one is in the middle of the place of a big one, and stands on the
    // same floor. Behind the desk it stands on the laptop.
    let (dx, dy) = match (pose.is_small, room.place()) {
        (true, (_, FLOOR)) => (3, 4),
        (true, _) => (3, 0),
        (false, _) => (0, 0),
    };
    let (x, y) = (x + dx, y + dy);
    cuby(canvas.picture, canvas.x + x, canvas.y + y, color, pose);

    let above = |canvas: &mut Canvas, x: i32, y: i32, rows: &[&str], color| {
        let color = mix(canvas.wall, color, 0.8);
        canvas.art(x, y, rows, &[('#', color)]);
    };
    if pose.eyes == Eyes::Closed && !is_awake {
        // It dreams.
        for n in 0..2 {
            let age = (room.frame / 3 + n * 6) % 12;
            if age < 9 {
                let up = age as i32;
                let x = x + 13 + n as i32 * 3 + up % 2;
                above(
                    canvas,
                    x,
                    y - 2 - up,
                    &["###", " # ", "###"],
                    theme.text_muted,
                );
            }
        }
    }
    if let Some(age) = room.hearts {
        for (n, dx) in [(0, 0), (4, 10), (8, 5)] {
            if let Some(up) = age.checked_sub(n).filter(|up| *up < 12) {
                let heart = [" # # ", "#####", " ### ", "  #  "];
                above(canvas, x + dx, y - 4 - up as i32 / 2, &heart, PINK);
            }
        }
    }
    if let Some(age) = room.treat {
        let treat = [" ## ", "####", " ## "];
        above(canvas, x + 6, y - 13 + 2 * age as i32, &treat, PEACH);
    }
}

/// The heights of the books, so that they look like books.
const TALL: [i32; 36] = [
    4, 3, 4, 4, 4, 4, 4, 4, 4, 4, 3, 3, 4, 4, 3, 3, 3, 3, 4, 4, 3, 4, 4, 3, 3, 4, 4, 3, 3, 3, 4, 3,
    3, 4, 3, 4,
];

/// Where book `n` stands, and its colour.
fn book(n: usize) -> (i32, i32, Color) {
    const SPINES: [Color; 8] = [BLUE, PEACH, GREEN, MAUVE, YELLOW, TEAL, RED, PINK];
    let n = n.min(TALL.len() - 1);
    let x = SHELF.0 + 1 + 2 * (n % 12) as i32;
    let y = SHELF.1 + 6 + 6 * (n / 12) as i32 - TALL[n];
    (x, y, mix(SPINES[(n * 5 + n / 8) % 8], DARK, 0.12))
}

fn draw_shelf(canvas: &mut Canvas, books: usize) {
    let (x, y) = SHELF;
    canvas.rect(x, y, 26, 21, DARKEST_WOOD);
    canvas.rect(x, y, 26, 1, WOOD);
    canvas.rect(x, y, 1, 21, WOOD);
    canvas.rect(x + 25, y, 1, 21, DARK_WOOD);
    for shelf in 1..=3 {
        canvas.rect(x + 1, y + shelf * 6, 24, 1, WOOD);
    }
    for (n, tall) in TALL.into_iter().enumerate().take(books) {
        let (x, y, color) = book(n);
        canvas.rect(x, y, 1, tall, color);
        canvas.rect(x + 1, y, 1, tall, mix(color, DARK, 0.28));
        canvas.dot(x, y + 1, mix(color, Color::White, 0.5));
    }
    canvas.rect(x + 1, y + 19, 24, 1, DARK_WOOD);
    canvas.rect(x + 1, y + 20, 24, 1, canvas.wall);
}

/// It is night in the window when it is where you are.
fn draw_window(canvas: &mut Canvas, is_night: bool) {
    let (x, y) = WINDOW;
    let frame = rgb(0x5b5f78);
    canvas.rect(x, y, 20, 13, frame);
    if is_night {
        canvas.rect(x + 1, y + 1, 18, 11, rgb(0x1c2147));
        for (dx, dy, star) in [
            (3, 2, 0xffffff),
            (6, 4, 0xaab4ee),
            (11, 9, 0xffffff),
            (4, 9, 0x8d97d6),
            (17, 10, 0xc9d3ff),
            (7, 10, 0xc9d3ff),
            (15, 8, 0x8d97d6),
            (1, 4, 0x8d97d6),
        ] {
            canvas.dot(x + dx, y + dy, rgb(star));
        }
        let moon = [" ##", "## ", "## ", " ##"];
        canvas.art(x + 13, y + 1, &moon, &[('#', YELLOW)]);
    } else {
        canvas.rect(x + 1, y + 1, 18, 11, rgb(0x7fb2e5));
        canvas.rect(x + 1, y + 9, 18, 3, rgb(0x9cc6ee));
        let sun = [" ## ", "####", "####", " ## "];
        canvas.art(x + 13, y + 1, &sun, &[('#', rgb(0xffe08a))]);
        let cloud = ["  ##  ", "######"];
        for (dx, dy) in [(2, 3), (12, 9)] {
            canvas.art(x + dx, y + dy, &cloud, &[('#', rgb(0xeaf3fc))]);
        }
    }
    canvas.rect(x + 9, y + 1, 2, 11, frame);
    canvas.rect(x + 1, y + 6, 18, 1, frame);
    canvas.rect(x - 1, y + 13, 22, 1, rgb(0x74789a));
}

/// The colours of the notes on the board.
const CARDS: [Color; 3] = [YELLOW, PINK, TEAL];

fn draw_board(canvas: &mut Canvas, notes: usize) {
    let (x, y) = BOARD;
    let edge = rgb(0x5a4a3f);
    canvas.rect(x, y - 1, 21, 8, edge);
    canvas.rect(x + 1, y, 19, 6, rgb(0x83694f));
    for (n, card) in (0..notes).zip(CARDS) {
        let x = x + 2 + 6 * n as i32;
        canvas.rect(x, y + 1, 5, 4, card);
        canvas.dot(x + 2, y + 1, RED);
        canvas.rect(x + 1, y + 3, 3, 1, mix(card, DARK, 0.5));
    }
}

/// The plant without its pot: small, bigger and big.
const LEAVES: [&[&str]; 3] = [
    &[
        "   gg  gg   ",
        "    gGGg    ",
        "     GG     ",
        "            ",
    ],
    &[
        "     gg     ",
        "  g gGGg g  ",
        " gGg GG gGg ",
        "  gGGGGGGg  ",
        "    gGGg    ",
        "     GG     ",
    ],
    &[
        "     gg     ",
        "    gGGg    ",
        " gg  GG  gg ",
        "gGGg GG gGGg",
        " gGGgGGgGGg ",
        "   gGGGGg   ",
        " gg  GG  gg ",
        "gGGGgGGgGGGg",
        "  gGGGGGGg  ",
        "     GG     ",
    ],
];

fn draw_plant(canvas: &mut Canvas, features: usize) {
    let (x, y) = PLANT;
    let leaves = match features {
        0 => &[],
        1..5 => LEAVES[0],
        5..15 => LEAVES[1],
        _ => LEAVES[2],
    };
    let green = [('g', GREEN), ('G', rgb(0x6fb57a))];
    canvas.art(x, y + 10 - leaves.len() as i32, leaves, &green);
    let pot = [
        " pppppppppp ",
        " PPPPPPPPPP ",
        "  PPPPPPPP  ",
        "  PPPPPPPP  ",
        "   PPPPPP   ",
    ];
    let edge = mix(PEACH, Color::White, 0.15);
    let clay = mix(PEACH, DARK, 0.3);
    canvas.art(x, y + 10, &pot, &[('p', edge), ('P', clay)]);
}

/// Where the fireflies are in the jar.
#[rustfmt::skip]
const SPOTS: [(i32, i32); 40] = [
    (3, 6), (11, 8), (9, 0), (2, 0), (7, 4), (6, 7), (11, 4), (0, 3), (0, 8), (5, 1),
    (3, 3), (9, 6), (8, 2), (11, 1), (5, 5), (4, 8), (0, 1), (1, 5), (2, 8), (2, 4),
    (8, 8), (11, 6), (9, 3), (4, 4), (7, 1), (1, 7), (10, 2), (2, 2), (3, 1), (6, 2),
    (4, 2), (10, 7), (0, 6), (7, 0), (5, 3), (4, 0), (10, 5), (11, 3), (8, 3), (6, 0),
];

fn draw_jar(canvas: &mut Canvas, bugs: usize, frame: u64) {
    let (x, y) = JAR;
    let glass = rgb(0x6d78a6);
    // The more there are, the brighter it is.
    let light = 0.3 * bugs.min(SPOTS.len()) as f32 / SPOTS.len() as f32;
    let inside = mix(rgb(0x1d2340), rgb(0x6d6a3a), light);
    canvas.rect(x + 2, y, 10, 1, rgb(0xc0a184));
    canvas.rect(x + 2, y + 1, 10, 1, DARK_WOOD);
    canvas.rect(x + 1, y + 2, 12, 11, glass);
    canvas.rect(x, y + 3, 14, 9, glass);
    canvas.rect(x + 1, y + 3, 12, 9, inside);
    for (n, (dx, dy)) in SPOTS.into_iter().enumerate().take(bugs) {
        let glow = 0.5 + 0.5 * (frame as f32 * 0.45 + n as f32 * 2.4).sin();
        let color = [YELLOW, rgb(0xd9f99d), rgb(0xfde68a)][n % 3];
        canvas.dot(
            x + 1 + dx,
            y + 3 + dy,
            mix(inside, color, 0.25 + 0.75 * glow),
        );
    }
    canvas.rect(x + 2, y + 4, 1, 3, rgb(0x8d99cc));
    // The little table that it stands on.
    canvas.rect(x - 1, y + 13, 16, 1, WOOD);
    canvas.rect(x, y + 14, 14, 1, DARK_WOOD);
    canvas.rect(x + 1, y + 15, 2, 4, DARK_WOOD);
    canvas.rect(x + 11, y + 15, 2, 4, DARK_WOOD);
}

fn draw_desk(canvas: &mut Canvas, room: &Room, theme: &Theme) {
    let (x, y) = DESK;
    if room.is_typing_along() {
        // What is written flies up.
        let written = [
            (3, theme.green),
            (24, theme.pink),
            (1, theme.yellow),
            (26, theme.blue),
        ];
        for (n, (dx, color)) in written.into_iter().enumerate() {
            let age = (room.frame as i32 + 5 * n as i32) % 20;
            if age < 14 {
                let color = mix(color, canvas.wall, age as f32 / 16.0);
                canvas.rect(x + dx, y - 4 - age / 2, 2, 1, color);
            }
        }
    }
    let metal = rgb(0x8c92ae);
    canvas.rect(x + 7, y - 6, 14, 6, metal);
    canvas.rect(x + 7, y - 6, 14, 1, rgb(0xb8bdd3));
    let light = match (room.is_lit(), room.frame / 4 % 2) {
        (false, _) => mix(BLUE, metal, 0.6),
        (true, 0) => BLUE,
        (true, _) => rgb(0xdce8ff),
    };
    canvas.rect(x + 13, y - 4, 2, 2, light);
    canvas.rect(x, y, 28, 1, WOOD);
    canvas.rect(x, y + 1, 28, 1, DARK_WOOD);
    canvas.rect(x + 1, y + 2, 2, 5, DARK_WOOD);
    canvas.rect(x + 25, y + 2, 2, 5, DARK_WOOD);
}

/// The place of the last one of `count` things of a kind, and its colour.
fn last_one(thing: Thing, count: usize) -> (i32, i32, Color) {
    let n = count.saturating_sub(1);
    match thing {
        Thing::Books => {
            let (x, y, color) = book(n);
            (x, y + 2, color)
        }
        Thing::Fireflies => (JAR.0 + 7, JAR.1 + 6, YELLOW),
        Thing::Plant => (PLANT.0 + 6, PLANT.1 + 5, GREEN),
        Thing::Notes => {
            let n = n.min(CARDS.len() - 1);
            (BOARD.0 + 4 + 6 * n as i32, BOARD.1 + 3, CARDS[n])
        }
    }
}

/// What is new flies from the laptop to its place in a high curve, with a
/// trail behind it, and shines for a moment when it is there.
fn draw_flight(canvas: &mut Canvas, room: &Room) {
    if let Some((thing, age)) = room.just_landed() {
        let (x, y, color) = last_one(thing, room.count(thing));
        canvas.glow(x, y, if age < 5 { 3 } else { 2 }, color);
    }
    let Some(flight) = room.flights.front() else {
        return;
    };
    let (from_x, from_y) = (DESK.0 as f32 + 13.0, DESK.1 as f32 - 8.0);
    let (to_x, to_y, color) = last_one(flight.thing, room.count(flight.thing) + 1);
    for behind in [3, 2, 1, 0] {
        let Some(frame) = flight.frame.checked_sub(behind) else {
            continue;
        };
        let part = frame as f32 / FLIGHT as f32;
        let x = from_x + (to_x as f32 - from_x) * part;
        let y = from_y + (to_y as f32 - from_y) * part;
        let y = y - 13.0 * (std::f32::consts::PI * part).sin();
        let radius = if behind == 0 { 2 } else { 1 };
        canvas.glow(x.round() as i32, y.round() as i32, radius, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::AppMode;
    use crate::room::live;
    use crate::room::tests::Home;
    use crossterm::event::KeyCode;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use traz_integrations::recording::Stopped;

    fn drawn(home: &mut Home, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, home)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn rows(buffer: &Buffer) -> Vec<String> {
        let rows = buffer.content.chunks(usize::from(buffer.area.width));
        rows.map(|row| row.iter().map(|cell| cell.symbol()).collect())
            .collect()
    }

    /// The row with this text, and the column where it begins.
    fn find(buffer: &Buffer, text: &str) -> Option<(u16, u16)> {
        let rows = rows(buffer);
        let (y, at) = rows
            .iter()
            .enumerate()
            .find_map(|(y, row)| Some((y, row.find(text)?)))?;
        Some((rows[y][..at].chars().count() as u16, y as u16))
    }

    /// The whole room, by day.
    fn picture(home: &Home) -> Picture {
        let view = View::new(&home.room, Rect::new(0, 0, WIDTH as u16, HEIGHT as u16 / 2));
        scene(home, &Theme::dark(), &view, false)
    }

    /// The pixels that are not the same in both.
    fn changed(a: &Picture, b: &Picture) -> Vec<(i32, i32)> {
        let all = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y)));
        all.filter(|(x, y)| a.at(*x, *y) != b.at(*x, *y)).collect()
    }

    fn are_in(pixels: &[(i32, i32)], (x, y, width, height): (i32, i32, i32, i32)) -> bool {
        let is_in =
            |px: i32, py: i32| (x..x + width).contains(&px) && (y..y + height).contains(&py);
        !pixels.is_empty() && pixels.iter().all(|(x, y)| is_in(*x, *y))
    }

    #[test]
    fn each_part_gets_its_rows_in_the_order_in_which_it_matters() {
        let rows = |plan: &Plan| {
            let single = [plan.labels, plan.hint, plan.under];
            let single = single.iter().chain(&plan.gaps).filter(|has| **has);
            1 + plan.room + plan.list + single.count() as u16
        };
        for answers in 0..=8 {
            for height in 1..80 {
                let plan = Plan::new(height, answers);
                assert_eq!(rows(&plan), height, "{height}, {answers}: {plan:?}");
                // Without its head or its feet, there is rather no Cuby.
                assert!(plan.room == 0 || plan.room >= 7, "{height}: {plan:?}");
            }
        }
        assert_eq!(Plan::new(7, 0).room, 0);
        assert_eq!(Plan::new(8, 0).room, 7);
        // A usual window, with 80 columns and 24 rows.
        let plan = Plan::new(22, 0);
        assert_eq!((plan.room, plan.labels, plan.under), (16, true, true));
        assert_eq!((plan.list, plan.hint, plan.gaps), (3, false, [false; 3]));
        // An answer is what the user wants to see.
        let plan = Plan::new(22, 8);
        assert_eq!((plan.room, plan.list), (11, 8));
        assert_eq!(Plan::new(26, 0).gaps, [true; 3]);
        // A big one has a bigger room, but not a hall.
        assert_eq!(Plan::new(60, 0).room, 22);
    }

    #[tokio::test]
    async fn cuby_is_always_in_the_picture() {
        let mut home = Home::with(&[]).await;
        for key in [None, Some(KeyCode::Right), Some(KeyCode::Right)]
            .into_iter()
            .chain([Some(KeyCode::Left); 3])
        {
            if let Some(key) = key {
                home.press(key).await;
            }
            home.wait(5);
            let (x, y) = home.room.place();
            for width in [16, 17, 30, 43, 80, 104, 105, 200] {
                for height in 7..30 {
                    let view = View::new(&home.room, Rect::new(5, 1, width, height));
                    let (x, y) = (x + view.x - view.left, y + view.y - view.top);
                    let (right, bottom) = (x + 16, y + 12);
                    assert!(x >= 0 && y >= 0, "{key:?}, {width}x{height}: {x}, {y}");
                    assert!(
                        right <= i32::from(width) && bottom <= 2 * i32::from(height),
                        "{key:?}, {width}x{height}: {x}, {y}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn everything_that_was_done_is_a_thing_in_its_place() {
        let shelf = (SHELF.0, SHELF.1, 26, 21);
        let jar = (JAR.0, JAR.1, 14, 13);
        let plant = (PLANT.0, PLANT.1, 12, 10);
        let empty = picture(&Home::with(&[]).await);
        for (kind, place, enough) in [
            ("decision", shelf, 36),
            ("bug_fix", jar, 40),
            ("feature", plant, 20),
        ] {
            let mut before = None;
            // Cuby is small in all of them.
            for count in [1, 6, 19] {
                let events = vec![("codex", kind, "a", 1); count];
                let now = picture(&Home::with(&events).await);
                let pixels = changed(before.as_ref().unwrap_or(&empty), &now);
                assert!(are_in(&pixels, place), "{count} {kind}: {pixels:?}");
                before = Some(now);
            }
            // It never overflows.
            let events = vec![("codex", kind, "a", 1); enough + 1];
            let more = picture(&Home::with(&events).await);
            let events = vec![("codex", kind, "a", 1); enough + 30];
            let most = picture(&Home::with(&events).await);
            // The jar gets no brighter, either.
            assert_eq!(changed(&more, &most), [], "{kind}");
        }

        let mut home = Home::with(&[]).await;
        home.wait(20);
        let before = picture(&home);
        for (title, frames) in [("a", 1), ("b", 1), ("c", 1), ("d", 0)] {
            home.add_note(title).await;
            home.notice().await;
            home.wait(20);
            let after = picture(&home);
            let mut board = changed(&before, &after);
            // What moves is Cuby.
            board.retain(|(_, y)| *y < 8);
            assert!(are_in(&board, (BOARD.0, BOARD.1, 21, 7)), "{title}");
            let cards = CARDS.map(|card| board.iter().any(|(x, y)| after.at(*x, *y) == Some(card)));
            let number = cards.iter().filter(|there| **there).count();
            assert!(number >= frames, "{title}: {cards:?}");
        }
        assert_eq!(home.room.count(Thing::Notes), 4);
    }

    #[tokio::test]
    async fn something_new_flies_in_a_curve_and_shines_when_it_is_there() {
        let mut home = Home::with(&[]).await;
        home.wait(20);
        home.add(("codex", "bug_fix", "a", 0)).await;
        home.notice().await;
        let jar = (JAR.0 + 7, JAR.1 + 6);
        assert_ne!(picture(&home).at(jar.0, jar.1), Some(YELLOW));
        // The highest point is in the middle between the laptop and the jar.
        home.wait(1);
        let frame = home.room.flights[0].frame;
        assert!((8..FLIGHT).contains(&frame), "{frame}");
        let picture_now = picture(&home);
        let light = |y| (0..WIDTH).find(|x| picture_now.at(*x, y) == Some(YELLOW));
        let (x, y) = (0..8).find_map(|y| Some((light(y)?, y))).unwrap();
        assert!((jar.0 + 5..DESK.0).contains(&x), "{x}, {y}");
        while home.room.just_landed().is_none() {
            home.step();
        }
        assert_eq!(picture(&home).at(jar.0, jar.1), Some(YELLOW));
        home.wait(3);
        assert_ne!(picture(&home).at(jar.0, jar.1), Some(YELLOW));
    }

    #[tokio::test]
    async fn cuby_shows_how_it_is_doing() {
        let mut home = Home::with(&[("codex", "note", "a", 5)]).await;
        home.wait(20);
        let has = |home: &Home, color: Color| {
            let picture = picture(home);
            let mut all = (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y)));
            all.any(|(x, y)| picture.at(x, y) == Some(color))
        };
        let theme = Theme::dark();
        let blue = home.room.pet.color_on(theme.bg_dark);
        // On the wall the colours are a bit softer.
        let wall = mix(theme.bg_dark, theme.blue, 0.07);
        let soft = |color| mix(wall, color, 0.8);
        assert!(has(&home, blue) && !has(&home, theme.red));
        assert!(!has(&home, soft(PINK)) && !has(&home, soft(PEACH)));
        home.keys("p").await;
        assert!(has(&home, soft(PINK)), "hearts");
        home.wait(3);
        assert!(!has(&home, soft(PINK)));
        home.keys("fa\n").await;
        assert!(has(&home, soft(PEACH)), "something to eat");
        home.wait(20);
        assert!(!has(&home, soft(PEACH)));

        assert!(!has(&home, soft(theme.text_muted)));
        for event in &mut home.all_events {
            event.timestamp -= chrono::Duration::hours(5);
            event.created_at = Some(event.timestamp);
        }
        home.wait(2);
        assert!(has(&home, soft(theme.text_muted)), "it snores");
        home.watch.stopped = Some(Stopped::Commits);
        assert!(has(&home, theme.red) && !has(&home, blue));
        assert!(!has(&home, soft(theme.text_muted)));
    }

    /// There is only one Cuby: the logo of the header is its face.
    #[tokio::test]
    async fn the_logo_has_the_same_eyes() {
        let mut home = Home::with(&[("codex", "bug_fix", "a", 1)]).await;
        let mut seen = Vec::new();
        let mut look = |home: &mut Home| {
            let logo = rows(&drawn(home, 80, 24)).swap_remove(0);
            let eyes = eyes(home).text();
            assert!(logo.starts_with(&format!("  {eyes} ")), "{eyes}: {logo}");
            seen.push(eyes);
        };
        look(&mut home);
        home.wait(20);
        look(&mut home);
        home.keys("anothing").await;
        look(&mut home);
        home.keys("\n").await;
        look(&mut home);
        home.keys("\u{1b}").await;
        home.work_for(20);
        look(&mut home);
        home.watch.stopped = Some(Stopped::Commits);
        look(&mut home);
        assert_eq!(seen, ["^ ^", "■ ■", "O O", "O O", "v v", "X X"]);
    }

    #[tokio::test]
    async fn it_is_night_in_the_window_when_it_is_where_you_are() {
        let home = Home::with(&[]).await;
        let view = View::new(&home.room, Rect::new(0, 0, WIDTH as u16, 16));
        let night = scene(&home, &Theme::dark(), &view, true);
        let window = (WINDOW.0, WINDOW.1, 20, 13);
        assert!(are_in(&changed(&night, &picture(&home)), window));
    }

    #[tokio::test]
    async fn the_laptop_is_on_while_claude_code_works() {
        let mut home = Home::with(&[]).await;
        home.wait(20);
        let quiet = picture(&home);
        home.work_for(20);
        let busy = picture(&home);
        let laptop = (DESK.0 + 13, DESK.1 - 4);
        let is_on = |picture: &Picture| {
            let light = picture.at(laptop.0, laptop.1).unwrap();
            [BLUE, rgb(0xdce8ff)].contains(&light)
        };
        assert!(!is_on(&quiet) && is_on(&busy));
        // What Cuby writes flies up beside it.
        let beside =
            [DESK.0 + 1, DESK.0 + 24].map(|x| (DESK.1 - 11..DESK.1 - 3).map(move |y| (x, y)));
        let mut beside = beside.into_iter().flatten();
        assert!(beside.any(|(x, y)| busy.at(x, y) != quiet.at(x, y)));
    }

    #[tokio::test]
    async fn the_things_have_their_names_and_the_near_one_says_what_enter_does() {
        let mut home = Home::with(&[
            ("codex", "decision", "a", 5),
            ("codex", "bug_fix", "b", 4),
            ("codex", "bug_fix", "c", 3),
        ])
        .await;
        home.wait(20);
        let labels = [
            "1 decision",
            "2 bugs fixed",
            "no features yet",
            "no open notes",
        ];
        let theme = Theme::dark();
        let buffer = drawn(&mut home, 104, 30);
        for label in labels {
            let (x, y) = find(&buffer, label).unwrap();
            assert_eq!(buffer[(x, y)].bg, theme.bg_dark, "{label}");
        }
        assert_eq!(find(&buffer, "Enter shows"), None);
        home.press(KeyCode::Left).await;
        let buffer = drawn(&mut home, 104, 30);
        let (x, y) = find(&buffer, "2 bugs fixed").unwrap();
        assert_eq!(buffer[(x, y)].bg, theme.sel_bg);
        let hint = find(&buffer, "Enter shows them").unwrap();
        assert_eq!(hint.1, y + 1);
        assert!(hint.0.abs_diff(x) < 8);
        home.press(KeyCode::Left).await;
        assert!(find(&drawn(&mut home, 104, 30), "Enter shows it").is_some());
        // There is nothing to show, so it does not say so.
        home.press(KeyCode::Right).await;
        home.press(KeyCode::Right).await;
        assert_eq!(find(&drawn(&mut home, 104, 30), "Enter shows"), None);

        // In a small window there is only room for some, but not for halves.
        for width in 16..104 {
            let buffer = drawn(&mut home, width, 30);
            assert!(find(&buffer, "no features yet").is_some(), "{width}");
            let y = find(&buffer, "no features yet").unwrap().1;
            let row = rows(&buffer).swap_remove(usize::from(y));
            for part in row
                .split("  ")
                .map(str::trim)
                .filter(|part| !part.is_empty())
            {
                assert!(labels.contains(&part), "{width}: {part}");
            }
        }
        // While Cuby is still on its way, the name of where it goes is there
        // already, at the edge. It takes the place of another one.
        home.press(KeyCode::Left).await;
        home.press(KeyCode::Left).await;
        home.wait(5);
        assert!(find(&drawn(&mut home, 50, 30), "2 bugs fixed").is_some());
        home.room.near = Some(Thing::Notes);
        let buffer = drawn(&mut home, 50, 30);
        assert!(find(&buffer, "no open notes").is_some());
        assert_eq!(find(&buffer, "2 bugs fixed"), None);
    }

    #[tokio::test]
    async fn a_small_cuby_stands_where_a_big_one_does() {
        /// The row of its feet, and twice the column between them.
        async fn feet(memories: usize) -> (i32, i32) {
            let mut home = Home::with(&vec![("codex", "note", "a", 1); memories]).await;
            home.wait(20);
            let picture = picture(&home);
            let color = home.room.pet.color_on(Theme::dark().bg_dark);
            let shade = mix(color, rgb(0x11111b), 0.36);
            let has = |x: i32, y: i32| picture.at(x, y) == Some(shade);
            let row = (0..HEIGHT).rfind(|y| (0..WIDTH).any(|x| has(x, *y)));
            let row = row.unwrap();
            let left = (0..WIDTH).find(|x| has(*x, row)).unwrap();
            let right = (0..WIDTH).rfind(|x| has(*x, row)).unwrap();
            (row, left + right)
        }
        assert_eq!(feet(1).await, feet(crate::room::GROWN_UP).await);
    }

    #[tokio::test]
    async fn the_memories_scroll_with_the_selected_one() {
        let titles = ["one", "two", "three", "four", "five", "six"];
        let events = titles.map(|title| ("codex", "note", title, 1));
        let mut home = Home::with(&events).await;
        home.wait(20);
        let shown = |home: &mut Home| {
            let rows = rows(&drawn(home, 80, 24));
            let is_shown = |title: &&&str| rows.iter().any(|row| row.contains(**title));
            titles.iter().filter(is_shown).copied().collect::<Vec<_>>()
        };
        assert_eq!(shown(&mut home), ["four", "five", "six"]);
        home.keys("jjj").await;
        assert_eq!(shown(&mut home), ["four", "five", "six"]);
        home.keys("j").await;
        assert_eq!(shown(&mut home), ["three", "four", "five"]);
        home.keys("jjj").await;
        assert_eq!(shown(&mut home), ["one", "two", "three"]);
        let buffer = drawn(&mut home, 80, 24);
        let (_, y) = find(&buffer, "one").unwrap();
        assert_eq!(buffer[(0, y)].symbol(), "▍");
        assert_eq!(buffer[(5, y)].bg, Theme::dark().sel_bg);
    }

    #[tokio::test]
    async fn a_memory_shows_who_did_what_and_when() {
        let title = "1a2b3c4 — fix: the login of the shop, which did not work in Safari";
        let mut home = Home::with(&[("git", "commit", title, 2)]).await;
        let row = |home: &mut Home, width| {
            let mut rows = rows(&drawn(home, width, 24));
            let row = rows.iter().position(|row| row.contains("fix:")).unwrap();
            rows.swap_remove(row).trim_end().to_owned()
        };
        let whole = row(&mut home, 110);
        assert!(whole.starts_with(" #1  ●  commit     fix: the login of the shop"));
        assert!(whole.contains("work in Safari") && whole.contains("  git  "));
        assert!(whole.ends_with("2h ago") && !whole.contains("1a2b3c4"));
        // The title is what counts in a narrow window.
        let narrow = row(&mut home, 43);
        assert!(narrow.starts_with(" #1  ●  fix: the login"), "{narrow}");
        assert!(
            narrow.contains('…') && narrow.ends_with("2h ago"),
            "{narrow}"
        );
        home.settings.event_ids = false;
        assert!(row(&mut home, 110).starts_with("  ●  commit"));
    }

    #[tokio::test]
    async fn of_what_is_typed_the_end_is_shown() {
        let mut home = Home::with(&[]).await;
        for (key, ask) in [
            ("a", "What do you want to know?"),
            ("f", "What should I remember?"),
            ("r", "What is my name?"),
        ] {
            home.keys(key).await;
            assert!(find(&drawn(&mut home, 80, 24), ask).is_some(), "{ask}");
            home.keys("\u{1b}").await;
        }
        home.keys("a").await;
        let start = find(&drawn(&mut home, 80, 24), "What do").unwrap();
        home.keys("Why did we ever keep all of the sessions in Redis?")
            .await;
        for width in [20, 43, 80, 110] {
            let buffer = drawn(&mut home, width, 24);
            assert!(find(&buffer, "Redis?█").is_some(), "{width}");
        }
        assert_eq!(find(&drawn(&mut home, 80, 24), "What do"), Some(start));
        assert!(find(&drawn(&mut home, 110, 24), "know? Why did").is_some());
    }

    #[tokio::test]
    async fn what_cuby_says_has_a_form_for_every_window() {
        let mut home = Home::with(&[]).await;
        home.wait(20);
        for width in 32..120 {
            let buffer = drawn(&mut home, width, 24);
            assert!(
                find(&buffer, "press f to feed me").is_some()
                    || find(&buffer, "“Press f to feed me").is_some(),
                "{width}"
            );
            assert!(find(&buffer, "a memory.”").is_some(), "{width}");
        }
        assert_eq!(fitting(&["a long one".into(), "short".into()], 9), "short");
        assert_eq!(fitting(&["a long one".into(), "short".into()], 3), "sh…");
        assert_eq!(fitting(&[], 9), "");
    }

    /// Terminals can be resized to anything.
    #[tokio::test]
    async fn every_size_can_be_drawn() {
        let events = vec![("claude-code", "bug_fix", "日本語のタイトル 👩‍💻", 1); 9];
        let mut home = Home::with(&events).await;
        home.add_note("n").await;
        for step in 0..6 {
            match step {
                0 => {}
                1 => drop(home.press(KeyCode::Left).await),
                2 => {
                    home.notice().await;
                    home.work_for(1);
                }
                3 => home.keys("a日本語のタイトル").await,
                4 => home.keys("\njjjj").await,
                _ => home.keys("?").await,
            }
            for width in [1, 2, 3, 9, 15, 16, 33, 60, 90, 104, 105, 200] {
                for height in [1, 2, 3, 5, 9, 10, 11, 24, 40, 60] {
                    drawn(&mut home, width, height);
                }
            }
        }
        assert_eq!(home.mode, AppMode::Cuby);
        live(&mut home).await;
    }
}
