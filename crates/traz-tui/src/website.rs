//! The pictures of `traz tui` on the website. traz draws them itself, so they show what
//! it really looks like. After a change to one of the pages, run this and commit the file:
//!
//! ```bash
//! cargo test -p traz-tui website -- --ignored
//! ```

use std::fmt::Write;

use chrono::{TimeDelta, Utc};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier};
use serde_json::{Value, json};
use traz_core::note::NOTE_PERSON;
use traz_core::{Event, LiveNews, LiveReport};
use traz_db::{LiveStore, NoteChange};

use crate::agents;
use crate::agents::tests::{asked, done, says};
use crate::app::{App, AppMode};
use crate::notes;
use crate::room::tests::Home;

const FILE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../docs/.vitepress/theme/screens.json"
);

/// The columns on a computer and on a phone, and the rows of both.
const WIDTHS: [(&str, u16); 2] = [("wide", 104), ("narrow", 52)];
const HEIGHT: u16 = 28;

const HOUR: i64 = 60;
const DAY: i64 = 24 * HOUR;

/// Who did what on which branch, and how many minutes ago.
const EVENTS: [(&str, &str, &str, &str, i64); 27] = [
    (
        "claude-code",
        "decision",
        "Prices are whole cents",
        "main",
        9 * DAY + 50,
    ),
    (
        "claude-code",
        "feature",
        "Add the product pages",
        "main",
        9 * DAY,
    ),
    ("grok-build", "feature", "Add the cart", "main", 8 * DAY),
    (
        "codex",
        "bug_fix",
        "Round the tax once, at the end",
        "main",
        7 * DAY + 90,
    ),
    (
        "codex",
        "decision",
        "One table for all orders",
        "main",
        7 * DAY,
    ),
    (
        "claude-code",
        "feature",
        "Send a receipt by email",
        "main",
        6 * DAY,
    ),
    (
        "grok-build",
        "bug_fix",
        "Keep the cart after a login",
        "main",
        5 * DAY + 40,
    ),
    (
        "opencode",
        "refactor",
        "Split the checkout into steps",
        "main",
        5 * DAY,
    ),
    (
        "claude-code",
        "decision",
        "Retry a payment three times",
        "main",
        4 * DAY + 70,
    ),
    (
        "claude-code",
        "feature",
        "Add the order history",
        "main",
        4 * DAY,
    ),
    (
        "codex",
        "bug_fix",
        "Do not charge twice on a double click",
        "main",
        3 * DAY + 80,
    ),
    ("cli", "decision", "No accounts for guests", "main", 3 * DAY),
    (
        "grok-build",
        "feature",
        "Search the products",
        "main",
        2 * DAY + 200,
    ),
    (
        "codex",
        "bug_fix",
        "Show the price with its currency",
        "main",
        2 * DAY + 60,
    ),
    (
        "claude-code",
        "feature",
        "Add login with Google",
        "main",
        2 * DAY,
    ),
    ("codex", "test", "Cover the refund rules", "main", DAY + 210),
    (
        "grok-build",
        "decision",
        "Dark mode follows the system",
        "main",
        DAY + 150,
    ),
    (
        "claude-code",
        "bug_fix",
        "Fix the logout on Safari",
        "main",
        DAY + 95,
    ),
    (
        "git",
        "commit",
        "7e41c09 — fix: log out on Safari, too",
        "main",
        DAY + 90,
    ),
    (
        "claude-code",
        "checkpoint",
        "Login works, the token refresh does not",
        "main",
        DAY,
    ),
    (
        "codex",
        "decision",
        "Keep sessions in SQLite, not Redis",
        "main",
        200,
    ),
    (
        "claude-code",
        "bug_fix",
        "Fix the token refresh race",
        "main",
        172,
    ),
    (
        "git",
        "commit",
        "a1b2c3d — fix: guard token refresh with a mutex",
        "main",
        170,
    ),
    (
        "grok-build",
        "feature",
        "Pay with Apple Pay",
        "feat/pay",
        74,
    ),
    (
        "git",
        "commit",
        "5d20fe8 — feat: Apple Pay in the checkout",
        "feat/pay",
        71,
    ),
    ("codex", "test", "Cover the token refresh", "main", 26),
    (
        "claude-code",
        "refactor",
        "Move the prices to one module",
        "feat/cart",
        9,
    ),
];

fn events() -> Vec<Event> {
    let event = |(tool, kind, title, branch, minutes): (&str, &str, &str, &str, i64)| {
        let at = Some(Utc::now() - TimeDelta::minutes(minutes));
        Event::new(tool.into(), kind.into(), title.into(), None, None, at)
            .with_branch(Some(branch.into()))
    };
    EVENTS.map(event).into()
}

fn note<'a>(title: &'a str, text: &'a str, pinned: bool) -> NoteChange<'a> {
    NoteChange {
        title: Some(title),
        text: Some(text),
        pinned: Some(pinned),
        ..Default::default()
    }
}

/// Three agents of two projects, one of which waits for the user.
async fn meet_agents(app: &mut App, store: &LiveStore) {
    let edited = |file: &str| LiveNews::Edited { file: file.into() };
    let may = LiveNews::NeedsUser {
        what: Some("may it run `npm test`?".into()),
    };
    let (shop, blog) = ("/work/shop", "/work/blog");
    for (agent, project, branch, news) in [
        (
            "cursor",
            blog,
            "main",
            vec![(72, asked("Write the release post")), (60, done())],
        ),
        (
            "claude",
            shop,
            "feat/cart",
            vec![
                (4, asked("Fix the login form on mobile")),
                (3, edited("src/login.css")),
                (2, edited("src/login.tsx")),
            ],
        ),
        (
            "codex",
            shop,
            "feat/cart",
            vec![
                (6, asked("Add a discount code to the cart")),
                (4, edited("src/cart.ts")),
                (3, edited("src/discount.ts")),
                (1, may),
            ],
        ),
    ] {
        for (minutes, news) in news {
            let report = LiveReport::new(agent, agent, news);
            says(store, report, TimeDelta::minutes(minutes), project, branch).await;
        }
    }
    app.agents.store = Some(store.path().to_path_buf());
    app.agents.project = Some(shop.into());
}

/// The colours of all pictures. A cell names one by its place in the list.
#[derive(Default)]
struct Colors(Vec<String>);

impl Colors {
    fn place(&mut self, color: Color) -> usize {
        let name = match color {
            Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
            Color::White => "#ffffff".into(),
            // The terminal's own: the picture has none there.
            Color::Reset => "none".into(),
            other => panic!("which colour is {other:?} on the website?"),
        };
        let known = self.0.iter().position(|color| *color == name);
        known.unwrap_or_else(|| {
            self.0.push(name);
            self.0.len() - 1
        })
    }

    /// A row as `[text, colour, background, bold]` for each part that looks the same.
    fn row(&mut self, cells: &[Cell]) -> Value {
        let mut parts: Vec<(String, usize, usize, bool)> = Vec::new();
        for cell in cells {
            let look = (
                self.place(cell.fg),
                self.place(cell.bg),
                cell.modifier.contains(Modifier::BOLD),
            );
            match parts.last_mut() {
                // Of a space, only the background shows.
                Some((text, fg, bg, bold))
                    if (*fg, *bg, *bold) == look || (cell.symbol() == " " && *bg == look.1) =>
                {
                    text.push_str(cell.symbol());
                }
                _ => parts.push((cell.symbol().into(), look.0, look.1, look.2)),
            }
        }
        json!(parts)
    }
}

/// The page that is open, in both widths.
fn draw(app: &mut App, name: &str, colors: &mut Colors, file: &mut String) {
    for (size, width) in WIDTHS {
        let mut terminal = Terminal::new(TestBackend::new(width, HEIGHT)).unwrap();
        terminal.draw(|f| crate::ui::draw(f, app)).unwrap();
        let cells = terminal.backend().buffer().content.chunks(width.into());
        let rows: Vec<_> = cells.map(|row| colors.row(row).to_string()).collect();
        let rows = rows.join(",\n");
        writeln!(
            file,
            "\"{name}-{size}\": {{\"columns\": {width}, \"rows\": [\n{rows}\n]}},"
        )
        .unwrap();
    }
}

#[tokio::test]
#[ignore = "writes the pictures for the website"]
async fn pictures() {
    let mut home = Home::after(
        &events(),
        &[
            (note("Ask about the refund rules", "", false), NOTE_PERSON),
            (note("Try the checkout on a small phone", "", false), NOTE_PERSON),
            (note("Login test is flaky on Windows", "Failed twice in CI today.", false), "codex"),
            (
                note(
                    "Release day",
                    "Version 2.0 goes out on Friday.\n\n- [x] update the changelog\n- [x] test the upgrade\n- [ ] write the release post\n- [ ] tell the beta testers",
                    true,
                ),
                "claude-code",
            ),
        ],
    )
    .await;
    let dir = tempfile::tempdir().unwrap();
    let store = LiveStore::open(&dir.path().join("live.db")).await.unwrap();
    meet_agents(&mut home, &store).await;
    agents::open(&mut home).await;

    let (mut colors, mut file) = (Colors::default(), String::from("{\n"));
    draw(&mut home, "agents", &mut colors, &mut file);
    home.mode = AppMode::List;
    draw(&mut home, "timeline", &mut colors, &mut file);
    notes::open(&mut home).await;
    draw(&mut home, "notes", &mut colors, &mut file);
    home.mode = AppMode::Cuby;
    // Cuby has said hello by then.
    home.wait(30);
    home.work_on(&["src/login.css", "src/login.tsx"], 20);
    draw(&mut home, "cuby", &mut colors, &mut file);

    writeln!(file, "\"colors\": {}\n}}", json!(colors.0)).unwrap();
    assert!(serde_json::from_str::<Value>(&file).is_ok(), "{file}");
    std::fs::write(FILE, file).unwrap();
}
