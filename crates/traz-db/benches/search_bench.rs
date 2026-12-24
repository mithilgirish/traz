//! Search latency at different history sizes (#10).
//!
//! Run with `cargo bench -p traz-db --bench search_bench`. Each scale gets its
//! own database, seeded once through `Db::insert_event`, so redaction,
//! validation and DAG linking run exactly as they do in real use.
//!
//! - `TRAZ_BENCH_SCALES`: comma-separated event counts (default `1000,10000`).
//! - `TRAZ_BENCH_SKIP_SEMANTIC=1`: skip the benchmarks that need the embedding
//!   model. They are also skipped, with a notice, when the model is not
//!   downloaded (`traz init --with-embeddings`).
//!
//! Event embeddings are synthetic: a random unit vector per event, written
//! straight into `event_embeddings`, because embedding thousands of events
//! with the model would take minutes per scale. Scanning them costs the same
//! as scanning real vectors. The query is still embedded by the real model,
//! and `semantic/embed_query` measures that step alone, so the scan cost is
//! `semantic/search` minus `semantic/embed_query`. Random vectors fall below
//! hybrid search's similarity cutoff, so `hybrid/*` measures the semantic
//! scan but not the merging of semantic hits.
//!
//! A query that fails stops the run: an error comes back quickly, so timing it
//! would look like a speedup.

use criterion::{BenchmarkId, Criterion, SamplingMode, criterion_group, criterion_main};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use traz_core::{Event, OutputFormat};
use traz_db::{Db, SearchFilters};

/// Dimensions of all-MiniLM-L6-v2, the model traz uses.
const EMBEDDING_DIM: usize = 384;
const DEFAULT_SCALES: &[usize] = &[1_000, 10_000];
/// Results asked for: the default of `traz search` and of `traz_context`.
const LIMIT: u32 = 10;

const TOOLS: &[&str] = &["claude-code", "git", "cursor", "codex", "cli"];
const TYPES: &[&str] = &[
    "commit", "bug_fix", "feature", "refactor", "decision", "debug", "test",
];
/// The branch the branch-scoped benchmarks query: an active feature branch,
/// cut from main after three quarters of the history.
const BENCH_BRANCH: &str = "feature/search";
/// Feature branches with events throughout the history.
const OTHER_BRANCHES: &[&str] = &[
    "feature/mcp-tools",
    "fix/windows-paths",
    "feature/tui",
    "fix/backup-restore",
    "docs/site",
    "feature/embeddings",
];
/// Benchmark name, query, and whether the query finds anything.
const KEYWORD_QUERIES: &[(&str, &str, bool)] = &[
    ("one_term", "authentication", true),
    ("two_terms", "token refresh", true),
    ("rare_term", "#42", true),
    ("no_match", "kubernetes", false),
];
const SUBJECTS: &[&str] = &[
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
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[(self.next() % items.len() as u64) as usize]
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }
}

fn scales() -> Vec<usize> {
    match std::env::var("TRAZ_BENCH_SCALES") {
        Ok(raw) => raw
            .split(',')
            .map(|s| {
                s.trim()
                    .replace('_', "")
                    .parse()
                    .expect("TRAZ_BENCH_SCALES must be comma-separated integers")
            })
            .collect(),
        Err(_) => DEFAULT_SCALES.to_vec(),
    }
}

fn semantic_available() -> bool {
    if std::env::var_os("TRAZ_BENCH_SKIP_SEMANTIC").is_some() {
        eprintln!("search_bench: TRAZ_BENCH_SKIP_SEMANTIC is set, skipping semantic benchmarks");
        return false;
    }
    if !traz_embeddings::is_embedding_model_downloaded() {
        eprintln!(
            "search_bench: embedding model not downloaded, skipping semantic benchmarks \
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
    let branch = match rng.next() % 4 {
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

/// Create a database at `path` holding `n` events and, if `with_vectors`,
/// one synthetic embedding per event.
async fn seed(path: &Path, n: usize, with_vectors: bool) -> Db {
    let started = Instant::now();
    let mut db = Db::open(path).await.expect("open bench database");
    // Seed without the model: vectors are written below.
    db.config.embeddings_enabled = false;

    let mut rng = Rng(0x7A2A_5EED ^ n as u64);
    for i in 0..n {
        db.insert_event(&make_event(&mut rng, i, n))
            .await
            .expect("insert event");
    }

    if with_vectors {
        let raw = libsql::Builder::new_local(path.to_str().unwrap())
            .build()
            .await
            .unwrap();
        let conn = raw.connect().unwrap();
        let tx = conn.transaction().await.unwrap();
        let created_at = chrono::Utc::now().to_rfc3339();
        for id in 1..=n as i64 {
            let mut v: Vec<f32> = (0..EMBEDDING_DIM).map(|_| rng.unit()).collect();
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.iter_mut().for_each(|x| *x /= norm);
            let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
            tx.execute(
                "INSERT INTO event_embeddings (event_id, vector, model_version, created_at)
                 VALUES (?1, ?2, 'synthetic', ?3)",
                libsql::params![id, bytes, created_at.clone()],
            )
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
    }

    eprintln!(
        "search_bench: seeded {n} events{} in {:.1?}",
        if with_vectors { " with vectors" } else { "" },
        started.elapsed()
    );
    db
}

fn bench_search(c: &mut Criterion) {
    let rt = Runtime::new().unwrap();
    let semantic = semantic_available();
    let dir = tempfile::tempdir().unwrap();

    if semantic {
        // Load the model before timing anything, and time the query
        // embedding on its own.
        traz_embeddings::embed_text("warm up").expect("load embedding model");
        c.bench_function("semantic/embed_query", |b| {
            b.iter(|| traz_embeddings::embed_text("token refresh race").unwrap())
        });
    }

    for n in scales() {
        let path = dir.path().join(format!("bench-{n}.db"));
        let mut db = rt.block_on(seed(&path, n, semantic));
        let all = SearchFilters::default();
        let branch_only = SearchFilters {
            branch_names: Some(vec![BENCH_BRANCH, "main"]),
            ..Default::default()
        };

        let mut g = c.benchmark_group("keyword");
        g.sampling_mode(SamplingMode::Flat);
        for &(name, query, has_hits) in KEYWORD_QUERIES {
            // A search that wrongly finds nothing is fast too. Histories below
            // 1,000 events may not contain every term.
            let hits = rt.block_on(db.search_events(query, &all, LIMIT)).unwrap();
            assert!(
                n < 1_000 || hits.is_empty() != has_hits,
                "keyword/{name}: {} hits for {query:?} in {n} events",
                hits.len()
            );
            g.bench_with_input(BenchmarkId::new(name, n), &query, |b, q| {
                b.to_async(&rt)
                    .iter(|| async { db.search_events(q, &all, LIMIT).await.unwrap() })
            });
        }
        g.bench_with_input(BenchmarkId::new("one_term_branch", n), &n, |b, _| {
            b.to_async(&rt).iter(|| async {
                db.search_events("authentication", &branch_only, LIMIT)
                    .await
                    .unwrap()
            })
        });
        g.finish();

        let mut g = c.benchmark_group("branch");
        // main holds half of the history, so its newest events take longest to
        // find. Every insert on main does the same lookup for its parent.
        for (name, branch) in [("recent", BENCH_BRANCH), ("recent_main", "main")] {
            g.bench_with_input(BenchmarkId::new(name, n), &branch, |b, branch| {
                b.to_async(&rt).iter(|| async {
                    db.get_recent_events_for_branch(LIMIT, branch)
                        .await
                        .unwrap()
                })
            });
        }
        g.bench_with_input(BenchmarkId::new("ancestors", n), &n, |b, _| {
            b.to_async(&rt)
                .iter(|| async { db.get_ancestor_branches(BENCH_BRANCH).await.unwrap() })
        });
        g.finish();

        let mut g = c.benchmark_group("hybrid");
        g.sampling_mode(SamplingMode::Flat);
        db.config.embeddings_enabled = false;
        g.bench_with_input(BenchmarkId::new("keyword_only", n), &n, |b, _| {
            b.to_async(&rt).iter(|| async {
                db.hybrid_search("token refresh", &all, LIMIT)
                    .await
                    .unwrap()
            })
        });
        if semantic {
            db.config.embeddings_enabled = true;
            g.bench_with_input(BenchmarkId::new("with_semantic", n), &n, |b, _| {
                b.to_async(&rt).iter(|| async {
                    db.hybrid_search("token refresh", &all, LIMIT)
                        .await
                        .unwrap()
                })
            });
            g.bench_with_input(BenchmarkId::new("with_semantic_branch", n), &n, |b, _| {
                b.to_async(&rt).iter(|| async {
                    db.hybrid_search("token refresh", &branch_only, LIMIT)
                        .await
                        .unwrap()
                })
            });
        }
        g.finish();

        if semantic {
            let mut g = c.benchmark_group("semantic");
            g.sampling_mode(SamplingMode::Flat);
            g.bench_with_input(BenchmarkId::new("search", n), &n, |b, _| {
                b.to_async(&rt).iter(|| async {
                    db.semantic_search("token refresh", &all, LIMIT as usize)
                        .await
                        .unwrap()
                })
            });
            g.finish();
        }

        // What the MCP traz_context tool runs for a query on a feature branch,
        // without and with embeddings. They have their own names because
        // Criterion compares runs by name.
        let mut g = c.benchmark_group("context");
        g.sampling_mode(SamplingMode::Flat);
        for (name, embeddings) in [
            ("rag_dense_2k_keyword_only", false),
            ("rag_dense_2k_with_semantic", true),
        ] {
            if embeddings && !semantic {
                continue;
            }
            db.config.embeddings_enabled = embeddings;
            g.bench_with_input(BenchmarkId::new(name, n), &n, |b, _| {
                b.to_async(&rt).iter(|| async {
                    db.get_context_optimized(
                        Some("token refresh"),
                        LIMIT,
                        OutputFormat::Dense,
                        Some(2_000),
                        true,
                        &SearchFilters {
                            branch_names: Some(vec![BENCH_BRANCH, "main"]),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap()
                })
            });
        }
        g.finish();
    }
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .sample_size(30)
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(4));
    targets = bench_search
}
criterion_main!(benches);
