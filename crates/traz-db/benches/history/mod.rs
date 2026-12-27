//! A made-up history of a project, for the benchmarks of `traz-db` and of `traz` itself.

use std::path::Path;
use std::time::Instant;
use traz_core::Event;
use traz_db::Db;

const TOOLS: &[&str] = &["claude-code", "git", "cursor", "codex", "cli"];
const TYPES: &[&str] = &[
    "commit", "bug_fix", "feature", "refactor", "decision", "debug", "test",
];
/// The branch the branch-scoped benchmarks query: an active feature branch,
/// cut from main after three quarters of the history.
pub const BENCH_BRANCH: &str = "feature/search";
/// Feature branches with events throughout the history.
const OTHER_BRANCHES: &[&str] = &[
    "feature/mcp-tools",
    "fix/windows-paths",
    "feature/tui",
    "fix/backup-restore",
    "docs/site",
    "feature/embeddings",
];
/// What the events are about. A search for one of these finds many.
pub const SUBJECTS: &[&str] = &[
    "authentication",
    "token refresh",
    "database migration",
    "FTS5 index",
    "embedding cache",
    "MCP handshake",
    "backup restore",
    "branch detection",
    "redaction regex",
    "TUI layout",
    "REST endpoint",
    "git hook",
    "config loader",
    "release pipeline",
    "Windows path handling",
    "rate limiter",
];
const VERBS: &[&str] = &[
    "Fix", "Add", "Refactor", "Speed up", "Document", "Test", "Remove", "Rework",
];
const DETAILS: &[&str] = &[
    "The previous approach failed when the connection was reused across requests.",
    "Callers now get an actionable error instead of a panic.",
    "This keeps the hot path allocation-free and halves the latency.",
    "Covered by a regression test that reproduces the original report.",
    "The old behaviour is kept behind a flag for one release.",
    "Benchmarks showed the cache was never hit after a restart.",
    "Windows uses a different separator, so paths are normalised first.",
    "Agents can now call this without an interactive prompt.",
];

/// Small deterministic generator, so every run seeds the same history.
pub struct Rng(pub u64);

impl Rng {
    pub fn number(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.number() % items.len() as u64) as usize]
    }
}

/// Whether to run what needs the embedding model.
pub fn semantic_available() -> bool {
    if std::env::var_os("TRAZ_BENCH_SKIP_SEMANTIC").is_some() {
        eprintln!("TRAZ_BENCH_SKIP_SEMANTIC is set, skipping semantic benchmarks");
        return false;
    }
    if !traz_embeddings::is_embedding_model_downloaded() {
        eprintln!(
            "embedding model not downloaded, skipping semantic benchmarks \
             (run `traz init --with-embeddings` to include them)"
        );
        return false;
    }
    true
}

fn make_event(rng: &mut Rng, i: usize, n: usize) -> Event {
    let subject = rng.pick(SUBJECTS);
    let title = format!("{} {} (#{})", rng.pick(VERBS), subject, i);
    let summary = format!(
        "{} {} Touches the {} code.",
        rng.pick(DETAILS),
        rng.pick(DETAILS),
        subject
    );
    let files = vec![
        format!(
            "crates/traz-{}/src/lib.rs",
            rng.pick(&["db", "core", "mcp", "cli"])
        ),
        format!("docs/{}.md", subject.replace(' ', "_")),
    ];
    // One event every ten minutes, ending now, oldest first.
    let timestamp = chrono::Utc::now() - chrono::Duration::minutes(10 * (n - i) as i64);
    // Half of history on main, the rest on feature branches. The benchmarked
    // branch starts late, so finding its ancestors walks through the events on
    // main before it, as it does for a real branch.
    let branch = match rng.number() % 4 {
        0 | 1 => "main",
        2 if i >= n / 4 * 3 => BENCH_BRANCH,
        _ => rng.pick(OTHER_BRANCHES),
    };
    Event::new(
        rng.pick(TOOLS).to_string(),
        rng.pick(TYPES).to_string(),
        title,
        Some(summary),
        Some(files),
        Some(timestamp),
    )
    .with_branch(Some(branch.to_string()))
}

/// Create a database at `path` holding `n` events, without vectors.
pub async fn seed(path: &Path, n: usize) -> Db {
    let started = Instant::now();
    let mut db = Db::open(path).await.expect("open bench database");
    // Seed without the model.
    db.config.embeddings_enabled = false;

    let mut rng = Rng(0x7A2A_5EED ^ n as u64);
    for i in 0..n {
        db.insert_event(&make_event(&mut rng, i, n))
            .await
            .expect("insert event");
    }
    eprintln!("seeded {n} events in {:.1?}", started.elapsed());
    db
}
