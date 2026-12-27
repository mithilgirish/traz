//! How long traz takes, measured on the program itself as people and AI tools use it (#44).
//!
//! `cargo bench -p traz --bench performance --profile dist` builds traz as it is released, and
//! prints a table in Markdown. What needs the embedding model is skipped without it
//! (`traz init --with-embeddings`), or with `TRAZ_BENCH_SKIP_SEMANTIC=1`.
//!
//! A command starts anew each time, so a search by meaning has to load the model first.
//! `traz mcp` runs as long as the AI tool does, and loads it once.

#[path = "../tests/client/mod.rs"]
mod client;
#[path = "../../traz-db/benches/history/mod.rs"]
mod history;

use std::time::{Duration, Instant};

use client::{Client, Project};
use history::SUBJECTS;
use serde_json::json;
use tokio::runtime::Runtime;

/// The size of the memory that is searched.
const EVENTS: usize = 10_000;
/// How many events get their vectors in one run. With fewer, it is the time to load the
/// model that counts.
const BACKFILLED: usize = 500;

fn main() {
    println!("| | Runs | Median | p95 |\n|---|---:|---:|---:|");
    let project = project_with(EVENTS);
    report("`traz --version`", 100, |_| run(&project, &["--version"]));
    report("`traz recent`", 100, |_| run(&project, &["recent"]));
    report_searches(&project, "for the words");
    if !history::semantic_available() {
        return;
    }

    search_by_meaning(&project);
    run(&project, &["backfill-embeddings"]);
    report_searches(&project, "for words and meaning");

    let mut projects = std::iter::repeat_with(|| {
        let project = project_with(BACKFILLED);
        search_by_meaning(&project);
        project
    });
    let what = format!("`traz backfill-embeddings`, {BACKFILLED} events");
    let median = report_each(&what, 20, &mut projects, |project, _| {
        run(project, &["backfill-embeddings"]);
    });
    let per_second = BACKFILLED as f64 / median.as_secs_f64();
    println!("\nThat is {per_second:.0} events per second.");
}

fn project_with(events: usize) -> Project {
    let project = Project::new();
    let runtime = Runtime::new().unwrap();
    runtime.block_on(history::seed(&project.memory(), events));
    project
}

fn search_by_meaning(project: &Project) {
    project.configure("embeddings_enabled = true\n");
}

/// Run `traz`, which has to work, and with the model if that is on.
fn run(project: &Project, arguments: &[&str]) {
    let output = project.traz(arguments).output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout);
    let error = String::from_utf8_lossy(&output.stderr);
    let works = output.status.success() && !said.contains("Only searched for the words");
    assert!(works, "traz {arguments:?}: {said}{error}");
}

/// Search with a command each time, and then all the time with one `traz mcp`.
fn report_searches(project: &Project, how: &str) {
    report(&format!("`traz search` {how}"), 100, |query| {
        run(project, &["search", query]);
    });
    let mut client = Client::connect(project.mcp());
    report(&format!("MCP: `traz_search` {how}"), 500, |query| {
        let found = client.call("traz_search", json!({ "query": query }));
        assert!(found.starts_with("Search Results"), "{found}");
    });
    client.close();
}

/// Measure `work` so many times, each time with another query.
fn report(what: &str, runs: usize, mut work: impl FnMut(&str)) {
    report_each(what, runs, &mut std::iter::repeat(()), |(), query| {
        work(query);
    });
}

/// Measure `work` so many times, each time with the next of `things`, and print the line of
/// the table for it. Making the things does not count. Returns the median.
fn report_each<T>(
    what: &str,
    runs: usize,
    things: &mut impl Iterator<Item = T>,
    mut work: impl FnMut(&T, &str),
) -> Duration {
    let mut measure = |(thing, query): (T, &&str)| {
        let start = Instant::now();
        work(&thing, query);
        start.elapsed()
    };
    let mut works = things.zip(SUBJECTS.iter().cycle());
    // The first run fills caches, and the first search loads the model.
    if let Some(first) = works.next() {
        measure(first);
    }
    let mut times: Vec<Duration> = works.take(runs).map(measure).collect();
    times.sort_unstable();
    let at = |percent: usize| times[(runs * percent).div_ceil(100) - 1];
    let [median, p95] = [at(50), at(95)];
    println!("| {what} | {runs} | {median:.1?} | {p95:.1?} |");
    median
}
