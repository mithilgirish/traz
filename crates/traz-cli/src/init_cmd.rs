//! `traz init`, and what `traz` offers when it starts in a project that it does not
//! know yet.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use traz_core::TrazConfig;
use traz_db::Db;
use traz_integrations::git;
use traz_integrations::setup::{self, Env, Outcome, SERVER_STEP, Step, Tool};

use crate::confirm::Confirmation;
use crate::display::{self, print_info, print_success, print_warning};
use crate::{doctor_cmd, prompt_cmd, safety_cmd, scrub_cmd};

/// How many commits from before a new memory can start with.
const EARLIER_COMMITS: usize = 20;

/// What `traz init` was asked to do.
pub struct Init {
    pub git_hooks: bool,
    pub tools: Tools,
    pub yes: bool,
    pub with_embeddings: bool,
}

/// The AI tools to connect.
pub enum Tools {
    None,
    /// The ones on this computer, after a question.
    Found,
    /// The ones in this list, as `--tools` takes it, after a question.
    Named(String),
    /// These. The user has said yes to them.
    Agreed(Vec<Tool>),
}

// ── The folder ──────────────────────────────────────────────────────

/// Go to the project that `traz init` sets up, and give it a folder for its memory.
/// Returns the project if that is not the folder where traz runs.
///
/// `here` is for a part of a repository that should have a memory of its own.
pub fn enter_project(here: bool) -> Result<Option<PathBuf>> {
    let folder = std::env::current_dir().context("The current folder is gone")?;
    let project = match here {
        true => None,
        false => current_project(),
    };
    let project = project.unwrap_or_else(|| folder.clone());
    std::env::set_current_dir(&project)
        .with_context(|| format!("Could not go to {}", project.display()))?;
    let memory = Path::new(".traz");
    if !memory.exists() {
        std::fs::create_dir_all(memory)
            .with_context(|| format!("Could not create .traz in {}", project.display()))?;
        ignore_memory(Path::new(".gitignore"));
    }
    Ok((project != folder).then_some(project))
}

/// The project of the folder where traz runs, if it is in a git repository.
pub fn current_project() -> Option<PathBuf> {
    let folder = std::env::current_dir().ok()?;
    let lost = safety_cmd::lost_memory(&TrazConfig::resolve()).map(|lost| lost.project);
    project_of(&folder, setup::home_dir().as_deref(), lost.as_deref())
}

/// The project that `folder` is in, if it is in a git repository: the part of it with a
/// memory of its own, or else all of it. The part whose memory is `lost` counts, too,
/// because `traz init` brings that back.
///
/// A `home` folder that is a repository holds settings. With a memory in it, every
/// folder in it would seem to be part of one project.
fn project_of(folder: &Path, home: Option<&Path>, lost: Option<&Path>) -> Option<PathBuf> {
    let repository = repository_of(folder)?;
    if home.is_some_and(|home| is_same(home, repository)) {
        return None;
    }
    let is_lost = |dir: &Path| lost.is_some_and(|lost| is_same(lost, dir));
    let mut inside = folder
        .ancestors()
        .take_while(|dir| dir.starts_with(repository));
    let part = inside.find(|dir| dir.join(".traz").is_dir() || is_lost(dir));
    Some(part.unwrap_or(repository).to_path_buf())
}

/// The root of the git repository that `folder` is in.
fn repository_of(folder: &Path) -> Option<&Path> {
    folder.ancestors().find(|dir| dir.join(".git").exists())
}

/// Whether both paths lead to the same place.
fn is_same(a: &Path, b: &Path) -> bool {
    let full = |path: &Path| std::fs::canonicalize(path).ok();
    a == b || full(a).is_some_and(|a| Some(a) == full(b))
}

/// Keep the memory out of git.
fn ignore_memory(gitignore: &Path) {
    let contents = std::fs::read_to_string(gitignore).unwrap_or_default();
    if contents.contains(".traz/") {
        return;
    }
    let line = match contents.is_empty() || contents.ends_with('\n') {
        true => ".traz/\n",
        false => "\n.traz/\n",
    };
    let _ = crate::safe_write(gitignore, line, true);
}

// ── The setup ───────────────────────────────────────────────────────

/// Set up the project of the current folder, whose memory is `db`.
pub async fn run(db: &Db, config: &TrazConfig, db_existed: bool, init: Init) -> Result<()> {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();

    if db_existed {
        let count = db.count_events().await?;
        println!(
            "  {GREEN}✓{RESET} {BOLD}Traz already initialized{RESET} (DB: {}, {} events)",
            config.db_path.display(),
            count
        );
    } else {
        println!("  {GREEN}✓{RESET} {BOLD}Traz initialized{RESET}");
        println!("    {DIM}DB:{RESET}   {}", config.db_path.display());
    }
    if let Some(dir) = db.safety_dir() {
        println!("    {DIM}Copy:{RESET} {} (every day)", dir.display());
    }
    safety_cmd::offer_lost_memory(db, Confirmation::usually_yes(init.yes)).await;
    if db_existed && let Some(hint) = scrub_cmd::hint(db).await {
        print_warning(&hint);
    }

    if init.with_embeddings {
        enable_embeddings(db, config).await;
    }

    if let Err(e) = config.clone().set_git_hooks(init.git_hooks) {
        print_warning(&format!("Could not save the choice about git hooks: {e:#}"));
    }
    let mut next = Vec::new();
    if init.git_hooks {
        next.extend(install_git_hooks(config));
    }

    if !matches!(init.tools, Tools::None) {
        let project =
            git::repo_root_of_cwd().unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
        let env = Env::new(project)?;
        next.extend(connect(&env, init.tools, init.yes, init.git_hooks)?);
        prompt_cmd::offer(db, &env.project, Confirmation::from_yes(init.yes))?;
    }
    if init.git_hooks && matches!(db.count_events().await, Ok(0)) {
        let commits = git::newest_commits(Path::new("."), EARLIER_COMMITS + 1);
        next.extend(earlier_commits(commits));
    }
    print_next(&next);
    Ok(())
}

/// Turn the search by meaning on, and download its model.
async fn enable_embeddings(db: &Db, config: &TrazConfig) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
    println!("  Downloading embedding model (all-MiniLM-L6-v2, ~90MB)...");
    let spinner_running = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let spinner_running_clone = spinner_running.clone();
    let spinner_handle = std::thread::spawn(move || {
        while spinner_running_clone.load(std::sync::atomic::Ordering::Relaxed) {
            print!(".");
            let _ = std::io::Write::flush(&mut std::io::stdout());
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
    let model = traz_embeddings::get_embedder();
    spinner_running.store(false, std::sync::atomic::Ordering::Relaxed);
    let _ = spinner_handle.join();
    println!();

    if let Err(e) = model {
        let _ = config.clone().set_embeddings_enabled(false);
        eprintln!(
            "Error: the embedding model could not be downloaded or started: {e:#}\n\
             Check your internet connection, and run `traz init --with-embeddings` again."
        );
        std::process::exit(1);
    }
    if let Err(e) = config.clone().set_embeddings_enabled(true) {
        eprintln!("Error saving configuration: {e:#}");
        std::process::exit(1);
    }
    println!(
        "  {GREEN}✓{RESET} {BOLD}Semantic search enabled{RESET}. Re-run `traz search` to use it."
    );
    println!(
        "  {YELLOW}[EXPERIMENTAL]{RESET} Semantic search is experimental in v0.1.\n\
        \x20\x20First search may be slow (model load ~2s). Report issues at github.com/mithilgirish/traz"
    );
    let missing = db.count_events_without_vector().await.unwrap_or(0);
    if missing > 0 {
        let missing = safety_cmd::count(missing, "older event");
        print_warning(&doctor_cmd::hint_to_backfill(&missing));
    }
}

/// Install the git hooks, and return what the user has to do then. `config` is that of
/// the memory that is set up.
fn install_git_hooks(config: &TrazConfig) -> Option<String> {
    let bin = std::env::current_exe().unwrap_or_else(|_| "traz".into());
    match git::install_hooks(Path::new("."), &bin) {
        Ok(installed) => {
            for problem in &installed.problems {
                print_warning(problem);
            }
            let dir = installed.paths.first()?.parent().unwrap_or(Path::new(""));
            let folder = std::env::current_dir().unwrap_or_default();
            let commits = Commits::of(repository_of(&folder).unwrap_or(&folder), config);
            let recorded = installed.paths.iter().filter_map(|path| {
                Some(match path.file_name()?.to_str()? {
                    "post-commit" => "commits",
                    "post-merge" => "merges and pulls (including PRs merged on GitHub)",
                    "post-checkout" => "branch switches",
                    "pre-push" => "pushes",
                    _ => return None,
                })
            });
            print_success(&format!(
                "Git hooks installed in {}: {} are recorded{}.",
                dir.strip_prefix(".").unwrap_or(dir).display(),
                joined(&recorded.collect::<Vec<_>>()),
                commits.place()
            ));
            return commits.next_step();
        }
        Err(_) if git::get_current_branch_normalized().is_none() => {
            #[allow(non_snake_case, unused_variables)]
            let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
            println!("    {DIM}Not a git repository, so no git hooks were installed.{RESET}");
        }
        Err(e) => print_warning(&format!("Could not install git hooks: {e}")),
    }
    None
}

/// The memory that the git hooks use. Git runs them in the root of the repository, so it
/// can be another one than that of a folder in it.
#[derive(Debug, PartialEq)]
enum Commits {
    /// The one that is set up.
    Here,
    /// The one of this project.
    In(PathBuf),
    /// The shared one, because the repository at this folder has none.
    Shared(PathBuf),
}

impl Commits {
    /// For the repository at `root`, while the memory of `config` is set up.
    fn of(root: &Path, config: &TrazConfig) -> Self {
        let hooks = TrazConfig::of_folder(root);
        if is_same(&hooks.db_path, &config.db_path) {
            return Self::Here;
        }
        match hooks.project_of(root) {
            Some(project) => Self::In(project),
            None => Self::Shared(root.to_path_buf()),
        }
    }

    /// What to add to "are recorded".
    fn place(&self) -> String {
        match self {
            Self::Here => String::new(),
            Self::In(project) => {
                format!(" in the memory of {}, not in this one", project.display())
            }
            Self::Shared(_) => " in the shared memory, not in this one".to_owned(),
        }
    }

    fn next_step(&self) -> Option<String> {
        match self {
            Self::Here | Self::In(_) => None,
            Self::Shared(root) => Some(format!(
                "Run `traz init` in {} to give the whole repository a memory, which its \
                 commits go to.",
                root.display()
            )),
        }
    }
}

// ── The AI tools ────────────────────────────────────────────────────

/// Connect `tools` to traz, and return what the user has to do then. `git_hooks` is
/// whether the user wants them.
fn connect(env: &Env, tools: Tools, yes: bool, git_hooks: bool) -> Result<Vec<String>> {
    let (chosen, agreed, list) = match tools {
        Tools::None => return Ok(Vec::new()),
        Tools::Found => (env.detected(), yes, None),
        Tools::Named(list) => (named(&list)?, yes, Some(list)),
        Tools::Agreed(tools) => (tools, true, None),
    };
    if chosen.is_empty() {
        return Ok(vec![format!(
            "Install an AI coding tool, since traz found none, and run `{}` again. Or name \
             yours: `{}`.",
            init_again(git_hooks, false, None),
            init_again(git_hooks, false, Some("claude"))
        )]);
    }
    let names = joined(&chosen.iter().map(|t| t.full_name()).collect::<Vec<_>>());
    let goes_ahead = match Confirmation::usually_yes(agreed) {
        Confirmation::Given => true,
        Confirmation::Ask(ask) => ask(&format!("\n  Connect traz to {names}?")),
        // A script or an AI agent runs this.
        Confirmation::Unavailable => {
            let command = init_again(git_hooks, true, list.as_deref());
            return Ok(vec![format!("Run `{command}` to connect traz to {names}.")]);
        }
    };
    Ok(match goes_ahead {
        true => set_up(env, &chosen).next_steps(),
        false => Vec::new(),
    })
}

/// The command to run next. It keeps to a no to the git hooks.
fn init_again(git_hooks: bool, yes: bool, tools: Option<&str>) -> String {
    let mut command = "traz init".to_owned();
    if yes {
        command.push_str(" --yes");
    }
    if !git_hooks {
        command.push_str(" --no-hooks");
    }
    if let Some(tools) = tools {
        command.push_str(&format!(" --tools {tools}"));
    }
    command
}

/// The tools in `list`, as `--tools` takes it.
fn named(list: &str) -> Result<Vec<Tool>> {
    let names = || Tool::ALL.map(Tool::command_name).join(", ");
    let mut wanted = list.split(',').map(str::trim).filter(|t| !t.is_empty());
    let first = wanted
        .next()
        .with_context(|| format!("`--tools` needs at least one tool: {}", names()))?;
    std::iter::once(first)
        .chain(wanted)
        .map(|name| {
            Tool::from_id(name)
                .with_context(|| format!("Unknown tool `{name}`. traz sets up: {}", names()))
        })
        .collect()
}

/// The names of the tools that need the user after [`set_up`].
#[derive(Default)]
pub struct SetUp {
    /// They load traz from their next start on.
    restart: Vec<&'static str>,
    /// traz could not add itself to them.
    unfinished: Vec<&'static str>,
}

impl SetUp {
    pub fn next_steps(&self) -> Vec<String> {
        let mut steps = Vec::new();
        if !self.unfinished.is_empty() {
            let (names, whose) = match self.unfinished.as_slice() {
                [name] => ((*name).to_owned(), "its name"),
                names => (joined(names), "their names"),
            };
            steps.push(format!(
                "Connect {names} yourself, as the lines below {whose} say."
            ));
        }
        if !self.restart.is_empty() {
            let load = match self.restart.len() {
                1 => "it loads",
                _ => "they load",
            };
            let names = joined(&self.restart);
            steps.push(format!("Restart {names}, so that {load} traz."));
        }
        steps
    }
}

/// Set up each of `tools` and print one line per tool saying what was done, with any
/// step it could not do and what to do instead.
pub fn set_up(env: &Env, tools: &[Tool]) -> SetUp {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
    println!();
    let width = tools.iter().map(|t| t.name().len()).max().unwrap_or(0);
    let mut all = SetUp::default();
    for &tool in tools {
        let steps = setup::setup(env, tool);
        let mark = if steps
            .iter()
            .any(|s| matches!(s.outcome, Outcome::Failed(_)))
        {
            format!("{MAGENTA}✗{RESET}")
        } else if steps
            .iter()
            .any(|s| matches!(s.outcome, Outcome::Manual(_)) || s.hint.is_some())
        {
            format!("{YELLOW}!{RESET}")
        } else {
            format!("{GREEN}✓{RESET}")
        };
        let parts: Vec<String> = steps
            .iter()
            .map(|s| match s.outcome {
                Outcome::Done => format!("{} added", s.what),
                Outcome::Unchanged => format!("{} {DIM}up to date{RESET}", s.what),
                Outcome::Manual(_) => format!("{} {YELLOW}needs you{RESET}", s.what),
                Outcome::Failed(_) => format!("{} {MAGENTA}failed{RESET}", s.what),
            })
            .collect();
        println!(
            "  {mark} {BOLD}{:<width$}{RESET}  {}",
            tool.name(),
            parts.join(", ")
        );
        for step in &steps {
            let how = match &step.outcome {
                Outcome::Manual(how) | Outcome::Failed(how) => Some(how.as_str()),
                _ => step.hint,
            };
            for line in how.unwrap_or_default().lines() {
                println!("      {DIM}{line}{RESET}");
            }
        }
        // One with a hint about the server has its own way to start traz.
        let has_own_way = |s: &Step| s.hint.is_some() && s.what == SERVER_STEP;
        let is_open = |s: &Step| {
            s.what == SERVER_STEP && matches!(s.outcome, Outcome::Manual(_) | Outcome::Failed(_))
        };
        if steps.iter().any(is_open) {
            all.unfinished.push(tool.name());
        } else if steps.iter().any(|s| s.outcome == Outcome::Done) && !steps.iter().any(has_own_way)
        {
            all.restart.push(tool.name());
        }
    }
    all
}

/// "Claude Code, Codex and Kiro".
fn joined(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [others @ .., last] => format!("{} and {last}", others.join(", ")),
    }
}

// ── What comes next ─────────────────────────────────────────────────

/// How a memory without events gets the last ones of `commits`, which is how many there
/// are, up to one more than [`EARLIER_COMMITS`].
fn earlier_commits(commits: usize) -> Option<String> {
    Some(match commits {
        0 => return None,
        1 => "Run `traz capture` to add your last commit.".to_owned(),
        // The first commit of all has none before it that a range could start from.
        more => format!(
            "Run `traz capture --range HEAD~{0}..HEAD` to add {1}, so that your AI tools know \
             about {2}.",
            more - 1,
            match more - 1 {
                1 => "your last commit".to_owned(),
                n => format!("your last {n} commits"),
            },
            if more == 2 { "it" } else { "them" },
        ),
    })
}

/// Say what to do after the setup. It is the last thing that people and AI agents read.
fn print_next(steps: &[String]) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
    println!();
    if !steps.is_empty() {
        println!("  {BOLD}Next{RESET}");
        for (step, number) in steps.iter().zip(1..) {
            println!("  {CYAN}{number}.{RESET} {step}");
        }
        println!();
    }
    println!(
        "  {DIM}`traz recent` shows what is recorded, and `traz doctor` whether everything \
         works.{RESET}\n"
    );
}

// ── The first start ─────────────────────────────────────────────────

/// What the user said to the setup that `traz` offers when it starts for the first time.
pub enum First {
    /// Set up this project with these tools.
    SetUp(Vec<Tool>),
    /// Go on without it.
    GoOn,
    /// There is nothing more to do here.
    End,
}

/// Offer to set up the project of this folder, which traz does not know yet.
pub fn first_start() -> Result<First> {
    println!("  Welcome to traz, one memory for all your AI coding tools.\n");
    let somebody_answers = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let Some(project) = current_project() else {
        println!("{}", in_no_project());
        return Ok(match somebody_answers {
            true => First::End,
            false => First::GoOn,
        });
    };
    if !somebody_answers {
        println!(
            "  traz is not set up in this project yet: {}\n  \
             `traz init` does it and asks first. `traz init --yes` does it without a question.\n",
            project.display()
        );
        return Ok(First::GoOn);
    }
    let tools = Env::new(project.clone())?.detected();
    let Confirmation::Ask(ask) = Confirmation::usually_yes(false) else {
        return Ok(First::GoOn);
    };
    if ask(&offer(&project, &tools)) {
        println!();
        return Ok(First::SetUp(tools));
    }
    println!();
    print_info(
        "Nothing was changed. `traz init` sets it up whenever you want. Until then, traz uses \
         the shared memory here.",
    );
    println!();
    Ok(First::GoOn)
}

/// What to do in a folder that is in no git repository, or in one of the home folder.
fn in_no_project() -> &'static str {
    "  traz keeps a memory for each project, and this folder does not look like one.\n\n  \
     Go to your project, and start traz there:\n\n    \
     cd <your project>\n    \
     traz\n\n  \
     A project without git works, too: run `traz init` in its folder.\n"
}

/// The one question of the first start, which says everything that a yes changes.
fn offer(project: &Path, tools: &[Tool]) -> String {
    let name = project.file_name().unwrap_or(project.as_os_str());
    let tools = if tools.is_empty() {
        "connects no AI coding tool yet, because traz found none".to_owned()
    } else {
        let names: Vec<_> = tools.iter().map(|t| t.full_name()).collect();
        let mut rules: Vec<_> = tools.iter().map(|t| t.rules_file()).collect();
        rules.sort_unstable();
        rules.dedup();
        format!(
            "connects {}: adds traz to {} settings, and a few rules to {}",
            joined(&names),
            if names.len() == 1 { "its" } else { "their" },
            joined(&rules)
        )
    };
    format!(
        "  Set up traz for {}? This\n\n  \
         - keeps its memory in `.traz/`, on this computer only\n  \
         - records your commits, branch switches and pushes with git hooks\n  \
         - {tools}\n\n  \
         Go ahead?",
        name.to_string_lossy()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with `inside` in it.
    fn folder(inside: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        for path in inside {
            std::fs::create_dir_all(dir.path().join(path)).unwrap();
        }
        let path = dir.path().to_path_buf();
        (dir, path)
    }

    #[test]
    fn a_project_is_the_whole_repository() {
        let (_dir, root) = folder(&["repo/.git", "repo/src/deep", "elsewhere"]);
        let repo = root.join("repo");
        for inside in ["repo", "repo/src", "repo/src/deep"] {
            assert_eq!(
                project_of(&root.join(inside), None, None),
                Some(repo.clone())
            );
        }
        assert_eq!(project_of(&root.join("elsewhere"), None, None), None);

        // In a worktree, and in a submodule, `.git` is a file.
        std::fs::create_dir_all(repo.join("worktree/src")).unwrap();
        std::fs::write(repo.join("worktree/.git"), "gitdir: ../.git").unwrap();
        let worktree = repo.join("worktree");
        assert_eq!(
            project_of(&worktree.join("src"), None, None),
            Some(worktree)
        );
    }

    #[test]
    fn a_part_of_a_repository_can_have_its_own_memory() {
        let (_dir, root) = folder(&[".traz", "repo/.git", "repo/app/.traz", "repo/app/src"]);
        let repo = root.join("repo");
        let app = repo.join("app");
        assert_eq!(project_of(&app.join("src"), None, None), Some(app.clone()));
        assert_eq!(project_of(&app, None, None), Some(app));
        // The memory of a folder around the repository is not its own.
        assert_eq!(project_of(&repo, None, None), Some(repo));
    }

    #[test]
    fn a_home_folder_is_no_project() {
        let (_dir, home) = folder(&[".git", "notes", "repo/.git"]);
        assert_eq!(project_of(&home, Some(&home), None), None);
        assert_eq!(project_of(&home.join("notes"), Some(&home), None), None);
        let repo = home.join("repo");
        assert_eq!(project_of(&repo, Some(&home), None), Some(repo));
    }

    #[test]
    fn a_part_that_lost_its_memory_is_found_again() {
        let (_dir, root) = folder(&["repo/.git", "repo/.traz", "repo/app/src", "other"]);
        let repo = root.join("repo");
        let app = repo.join("app");
        for inside in [&app, &app.join("src")] {
            assert_eq!(project_of(inside, None, Some(&app)), Some(app.clone()));
        }
        // One around the repository, or beside it, is another project.
        for lost in [&root, &root.join("other"), &root.join("gone")] {
            assert_eq!(project_of(&app, None, Some(lost)), Some(repo.clone()));
        }
    }

    #[test]
    fn a_folder_with_its_own_memory_does_not_get_the_commits() {
        let (_dir, root) = folder(&["repo/.git", "repo/app/.traz"]);
        let repo = root.join("repo");
        let config_of = |dir: &Path| {
            let config = TrazConfig::of_folder(dir);
            std::fs::write(&config.db_path, "").unwrap();
            config
        };
        let app = config_of(&repo.join("app"));
        assert_ne!(Commits::of(&repo, &app), Commits::Here);
        let commits = Commits::Shared(repo.clone());
        assert!(commits.place().contains("not in this one"));
        let step = commits.next_step().unwrap();
        assert!(step.contains(&format!("`traz init` in {}", repo.display())));

        std::fs::create_dir(repo.join(".traz")).unwrap();
        let commits = Commits::of(&repo, &app);
        assert_eq!(commits, Commits::In(repo.clone()));
        assert!(commits.place().contains(&repo.display().to_string()));
        assert_eq!(commits.next_step(), None);

        let commits = Commits::of(&repo, &config_of(&repo));
        assert_eq!(commits, Commits::Here);
        assert_eq!((commits.place().as_str(), commits.next_step()), ("", None));
    }

    #[test]
    fn the_next_command_keeps_to_what_the_user_wants() {
        assert_eq!(init_again(true, false, None), "traz init");
        assert_eq!(init_again(true, true, None), "traz init --yes");
        assert_eq!(
            init_again(false, true, Some("claude,codex")),
            "traz init --yes --no-hooks --tools claude,codex"
        );
    }

    #[test]
    fn git_ignores_the_memory() {
        let (_dir, root) = folder(&[]);
        let file = root.join(".gitignore");
        for (before, after) in [
            ("", ".traz/\n"),
            ("target\n", "target\n.traz/\n"),
            ("target", "target\n.traz/\n"),
            (".traz/\ntarget", ".traz/\ntarget"),
        ] {
            std::fs::write(&file, before).unwrap();
            ignore_memory(&file);
            assert_eq!(std::fs::read_to_string(&file).unwrap(), after);
        }
    }

    #[test]
    fn tools_are_named_in_a_list() {
        let tools = named(" claude, cursor,,").unwrap();
        assert_eq!(tools, [Tool::ClaudeCode, Tool::Cursor]);
        for (list, problem) in [
            (
                "claude,emacs",
                "Unknown tool `emacs`. traz sets up: claude,",
            ),
            (" , ", "`--tools` needs at least one tool: claude,"),
        ] {
            let error = named(list).unwrap_err().to_string();
            assert!(error.starts_with(problem), "{error}");
        }
    }

    #[test]
    fn the_question_says_what_a_yes_changes() {
        let project = Path::new("code").join("shop");
        let text = offer(&project, &[Tool::ClaudeCode, Tool::Codex, Tool::OpenCode]);
        for part in [
            "Set up traz for shop?",
            "`.traz/`",
            "git hooks",
            "connects Claude Code, Codex and OpenCode: adds traz to their settings",
            "a few rules to AGENTS.md and CLAUDE.md",
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        let text = offer(&project, &[Tool::Codex]);
        assert!(text.contains("connects Codex: adds traz to its settings"));
        assert!(offer(&project, &[]).contains("no AI coding tool"));
    }

    #[test]
    fn the_next_steps_fit_what_there_is() {
        let steps = |restart: &[&'static str], unfinished: &[&'static str]| {
            let [restart, unfinished] = [restart, unfinished].map(<[_]>::to_vec);
            SetUp {
                restart,
                unfinished,
            }
            .next_steps()
        };
        assert!(steps(&[], &[]).is_empty());
        assert_eq!(
            steps(&["Codex"], &["Kiro"]),
            [
                "Connect Kiro yourself, as the lines below its name say.",
                "Restart Codex, so that it loads traz.",
            ]
        );
        assert_eq!(
            steps(&["Claude Code", "Codex", "Kiro"], &[]),
            ["Restart Claude Code, Codex and Kiro, so that they load traz."]
        );
        assert_eq!(
            steps(&[], &["Claude Code", "Codex"]),
            ["Connect Claude Code and Codex yourself, as the lines below their names say."]
        );

        assert_eq!(earlier_commits(0), None);
        for (commits, command) in [
            (1, "`traz capture` to add your last commit."),
            (
                2,
                "`traz capture --range HEAD~1..HEAD` to add your last commit,",
            ),
            (
                21,
                "`traz capture --range HEAD~20..HEAD` to add your last 20 commits,",
            ),
        ] {
            let step = earlier_commits(commits).unwrap();
            assert!(step.contains(command), "{step}");
        }
    }
}
