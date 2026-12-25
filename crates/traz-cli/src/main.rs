mod agents_cmd;
mod backup_cmd;
mod banner;
mod cli;
mod confirm;
mod cuby;
mod delete_cmd;
mod display;
mod note_cmd;
mod prompt_cmd;
mod safety_cmd;
mod scrub_cmd;

use anyhow::{Context, Result};
use clap::Parser;
use cli::{Cli, Commands, Shown};
use confirm::Confirmation;
use display::{
    print_context, print_diff, print_empty, print_event_detail, print_events, print_events_json,
    print_header, print_success, print_warning,
};
use std::sync::Arc;
use tokio::net::TcpListener;
use traz_core::{Event, TrazConfig};
use traz_db::Db;

/// Owner recorded for events written by CLI commands that do not take `--tool`.
const CLI_TOOL: &str = "cli";

/// Stack for the program, in bytes: what Linux and macOS give the main thread.
/// Windows gives it 1 MB, and in a debug build the definition of the command
/// line alone takes more than that.
const STACK_SIZE: usize = 8 * 1024 * 1024;

fn main() -> Result<()> {
    std::thread::Builder::new()
        .name("main".to_owned())
        .stack_size(STACK_SIZE)
        .spawn(run)?
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

#[tokio::main]
async fn run() -> Result<()> {
    let cli = Cli::parse();

    if cli.print_share_dir {
        let config = TrazConfig::resolve();
        println!("{}", config.data_dir().display());
        return Ok(());
    }

    let command = match cli.command {
        Some(command) => match agents_cmd::run_without_memory(command).await? {
            None => return Ok(()),
            command => command,
        },
        None => None,
    };

    let mut config = TrazConfig::resolve();

    // Handle project-local initialization before opening the database
    if let Some(Commands::Init { .. }) = &command {
        let local_dir = std::path::Path::new(".traz");
        if !local_dir.exists() {
            std::fs::create_dir_all(local_dir)?;
            let gitignore_path = std::path::Path::new(".gitignore");
            let contents = std::fs::read_to_string(gitignore_path).unwrap_or_default();
            if !contents.contains(".traz/") {
                let to_append = if !contents.ends_with('\n') && !contents.is_empty() {
                    "\n.traz/\n"
                } else {
                    ".traz/\n"
                };
                let _ = safe_write(gitignore_path, to_append, true);
            }
            // Re-resolve so we pick up the new local directory
            config = TrazConfig::resolve();
        }
    }

    match command {
        Some(command) => {
            let needs_tracing = matches!(&command, Commands::Serve { .. } | Commands::Mcp);
            if needs_tracing {
                // Logs MUST go to stderr: for `traz mcp`, stdout is the JSON-RPC channel
                // and any log line written there corrupts the protocol stream.
                tracing_subscriber::fmt()
                    .with_writer(std::io::stderr)
                    .init();
            }

            let db_existed = config.db_path.exists();
            let db = open_memory(&config).await?;
            safety_cmd::warn_about_loss(Some(&command), &config);
            if safety_cmd::runs_for_hours(&command) {
                safety_cmd::save_meanwhile(&db);
            }
            let saves_a_copy = safety_cmd::saves_a_copy(&command);
            run_command(command, &config, db.clone(), db_existed).await?;
            if saves_a_copy {
                safety_cmd::save(&db).await;
            }
        }
        None => {
            run_interactive().await?;
        }
    }

    Ok(())
}

/// Open the memory for the repository of the current directory.
async fn open_memory(config: &TrazConfig) -> Result<Arc<Db>> {
    let mut db = Db::open(&config.db_path).await?;
    db.config.main_branch = main_branch(config);
    Ok(Arc::new(db))
}

/// The branch that others start from in the repository of the current directory, by
/// the settings or else by its remote. `None` if both say nothing.
fn main_branch(config: &TrazConfig) -> Option<String> {
    let set = config.main_branch.as_deref().map(str::trim);
    let set = set.filter(|branch| !branch.is_empty());
    set.map(str::to_owned)
        .or_else(traz_integrations::git::main_branch)
}

async fn run_command(
    command: Commands,
    config: &TrazConfig,
    db: Arc<Db>,
    db_existed: bool,
) -> Result<()> {
    match command {
        // ── Project setup ───────────────────────────────────────────
        Commands::Init {
            hook: _,
            no_hooks,
            tools,
            no_tools,
            yes,
            with_embeddings,
        } => {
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
            let confirmation = if yes {
                Confirmation::Given
            } else if std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                Confirmation::Ask(&confirm_prompt)
            } else {
                Confirmation::Unavailable
            };
            safety_cmd::offer_lost_memory(&db, confirmation).await;
            if db_existed && let Some(hint) = scrub_cmd::hint(&db).await {
                print_warning(&hint);
            }

            if with_embeddings {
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

                match traz_embeddings::get_embedder() {
                    Ok(_) => {
                        spinner_running.store(false, std::sync::atomic::Ordering::Relaxed);
                        let _ = spinner_handle.join();
                        println!();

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
                    }
                    Err(e) => {
                        spinner_running.store(false, std::sync::atomic::Ordering::Relaxed);
                        let _ = spinner_handle.join();
                        println!();

                        let _ = config.clone().set_embeddings_enabled(false);

                        eprintln!("Error initializing embedding model: {}", e);
                        std::process::exit(1);
                    }
                }
            }

            if let Err(e) = config.clone().set_git_hooks(!no_hooks) {
                print_warning(&format!("Could not save the choice about git hooks: {e:#}"));
            }
            if !no_hooks {
                let bin = std::env::current_exe().unwrap_or_else(|_| "traz".into());
                match traz_integrations::git::install_hooks(std::path::Path::new("."), &bin) {
                    Ok(paths) => {
                        let dir = paths
                            .first()
                            .and_then(|p| p.parent())
                            .map(|d| d.display().to_string())
                            .unwrap_or_default();
                        print_success(&format!(
                            "Git hooks installed in {dir}: commits, merges and pulls \
                             (including PRs merged on GitHub), branch switches and pushes \
                             are recorded."
                        ));
                    }
                    Err(_) if traz_integrations::git::get_current_branch_normalized().is_none() => {
                        println!(
                            "    {DIM}Not a git repository, so no git hooks were installed.{RESET}"
                        );
                    }
                    Err(e) => print_warning(&format!("Could not install git hooks: {e}")),
                }
            }

            if !no_tools {
                let project = traz_integrations::git::repo_root_of_cwd()
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                let env = traz_integrations::setup::Env::new(project)?;
                let chosen = match tools.as_deref() {
                    Some(list) if list.split(',').all(|t| t.trim().is_empty()) => {
                        anyhow::bail!(
                            "`--tools` needs at least one tool: {}",
                            traz_integrations::setup::Tool::ALL
                                .iter()
                                .map(|t| t.command_name())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    }
                    Some(list) => list
                        .split(',')
                        .filter(|t| !t.trim().is_empty())
                        .map(|t| {
                            traz_integrations::setup::Tool::from_id(t).with_context(|| {
                                format!(
                                    "Unknown tool `{}`. traz sets up: {}",
                                    t.trim(),
                                    traz_integrations::setup::Tool::ALL
                                        .iter()
                                        .map(|t| t.command_name())
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                )
                            })
                        })
                        .collect::<Result<Vec<_>>>()?,
                    None => env.detected(),
                };
                let names = chosen
                    .iter()
                    .map(|t| t.full_name())
                    .collect::<Vec<_>>()
                    .join(", ");
                if chosen.is_empty() {
                    println!(
                        "\n    {DIM}No AI coding tools found. Install one, then run `traz init` again,\n    \
                         or name it: `traz init --tools claude`.{RESET}"
                    );
                } else if yes
                    || (std::io::IsTerminal::is_terminal(&std::io::stdin())
                        && confirm_prompt(&format!("\n  Connect traz to {names}?")))
                {
                    setup_tools(&env, &chosen);
                } else if !yes && !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
                    println!(
                        "\n    {DIM}Found {names}. Run `traz init --yes{}` to connect traz to {}.{RESET}",
                        tools
                            .as_deref()
                            .map(|t| format!(" --tools {t}"))
                            .unwrap_or_default(),
                        if chosen.len() == 1 { "it" } else { "them" }
                    );
                }
                prompt_cmd::offer(&db, &env.project, Confirmation::from_yes(yes))?;
            }
            println!();
        }

        // ── Read commands ───────────────────────────────────────────
        Commands::Boot { budget } => {
            let dir = std::env::current_dir()?;
            let others = agents_cmd::others_at_work(config, &dir).await;
            let boot = traz_integrations::boot::Boot::read(&db, &dir, others).await;
            print!("{}", boot.text(budget));
        }

        Commands::Recent {
            limit,
            tool,
            agent_id,
            event_type,
            json,
            dense,
            budget,
            deduplicate,
        } => {
            let filters = traz_db::SearchFilters {
                event_types: event_type.as_deref().into_iter().collect(),
                ..traz_db::SearchFilters::written_by(tool.as_deref(), agent_id.as_deref())
            };
            let events = db.get_filtered_events(limit, &filters).await?;
            if events.is_empty() {
                print_empty(if filters.whose().is_some() || event_type.is_some() {
                    "No events match these filters."
                } else {
                    "No events yet. Add one with `traz add`."
                });
            } else if json {
                print_events_json(&events);
            } else if dense {
                let format = traz_core::OutputFormat::Dense;
                let mut token_budget = match budget {
                    Some(n) => traz_core::TokenBudget::new(n),
                    None => traz_core::TokenBudget::unlimited(),
                };
                let output = traz_core::build_optimized_context(
                    events,
                    format,
                    &mut token_budget,
                    deduplicate,
                    Some("Recent Events"),
                );
                println!("{}", output);
            } else {
                print_header(&format!("Recent Events ({})", events.len()));
                print_events(&events);
                println!();
            }
        }

        Commands::Recap {
            hours,
            tool,
            agent_id,
        } => {
            #[allow(non_snake_case, unused_variables)]
            let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
            let limit = 100;
            let since = chrono::Utc::now()
                - chrono::Duration::try_hours(hours as i64).unwrap_or(chrono::Duration::zero());
            let filters = traz_db::SearchFilters {
                since: Some(since),
                ..traz_db::SearchFilters::written_by(tool.as_deref(), agent_id.as_deref())
            };
            let events = db.get_filtered_events(limit, &filters).await?;
            if events.is_empty() {
                print_empty(&match filters.whose() {
                    Some(whose) => format!("No events of {whose} in the last {hours} hours."),
                    None => {
                        format!("No events found in the last {hours} hours. You're starting fresh!")
                    }
                });
            } else {
                print_header(&format!("Morning Recap (Last {} hours)", hours));
                print_events(&events);
                println!();
                println!(
                    "  {DIM}Tip: Feed this into Claude or Codex to quickly catch them up.{RESET}"
                );
                println!();
            }
        }

        Commands::Timeline { limit, json } => {
            let events = db.get_timeline(limit).await?;
            if events.is_empty() {
                print_empty("Timeline is empty.");
            } else if json {
                print_events_json(&events);
            } else {
                print_header(&format!("Timeline ({} events)", events.len()));
                print_events(&events);
                println!();
            }
        }

        Commands::Search {
            query,
            limit,
            tool,
            agent_id,
            event_type,
            tag,
            since,
            json,
        } => {
            let limit = limit.min(50);
            #[allow(non_snake_case, unused_variables)]
            let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();

            let since_dt = since.as_deref().and_then(parse_duration);
            let branch_name = traz_integrations::git::get_current_branch_normalized();
            let branch_refs_owned: Vec<String> = if let Some(ref bn) = branch_name {
                db.get_ancestor_branches(bn)
                    .await
                    .unwrap_or_else(|_| vec![bn.clone()])
            } else {
                Vec::new()
            };
            let branch_refs: Vec<&str> = branch_refs_owned.iter().map(|s| s.as_str()).collect();
            let filters = traz_db::SearchFilters {
                event_types: event_type.as_deref().into_iter().collect(),
                tag: tag.as_deref(),
                since: since_dt,
                branch_names: if branch_refs.is_empty() {
                    None
                } else {
                    Some(branch_refs)
                },
                ..traz_db::SearchFilters::written_by(tool.as_deref(), agent_id.as_deref())
            };

            let results = db.hybrid_search(&query, &filters, limit).await?;

            if results.is_empty() {
                print_empty(&format!("No events matching \"{}\".", query));
            } else if json {
                let events: Vec<_> = results.into_iter().map(|(e, _)| e).collect();
                print_events_json(&events);
            } else {
                print_header(&format!(
                    "[search] Search: \"{}\" ({} results)",
                    query,
                    results.len()
                ));

                // Results are ordered by RRF score; raw RRF values are not percentages.
                for (idx, (event, _)) in results.iter().enumerate() {
                    let num = idx + 1;
                    let age = display::relative_time(&event.timestamp);
                    let tags_str = event
                        .tags
                        .as_ref()
                        .map(|t| {
                            t.iter()
                                .map(|s| format!("#{s}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default();

                    let highlighted_title = highlight_term(&event.title, &query);

                    println!("  {:>2}. {}", num, highlighted_title);
                    println!(
                        "      {DIM}Tool:{RESET} {:<12} {DIM}Type:{RESET} {:<12} {DIM}Age:{RESET} {:<10} {DIM}Tags:{RESET} {}",
                        event.owner().to_string(),
                        event.event_type,
                        age,
                        tags_str
                    );
                    println!();
                }
            }
        }

        Commands::BackfillEmbeddings => {
            #[allow(non_snake_case, unused_variables)]
            let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
            println!("{BOLD}Backfilling embeddings for missing events...{RESET}");
            match db.backfill_missing_embeddings().await {
                Ok(count) => println!(
                    "  {GREEN}✓{RESET} Generated embeddings for {BOLD}{count}{RESET} events."
                ),
                Err(e) => eprintln!("  {MAGENTA}✗{RESET} Error: {}", e),
            }
        }

        // ── Write commands ──────────────────────────────────────────
        Commands::Add {
            tool,
            event_type,
            title,
            summary,
            files,
            tags,
            session,
            agent_id,
            supersedes,
            diff,
            metadata,
        } => {
            let files_vec = files.map(|s| {
                s.split(',')
                    .map(|f| f.trim().to_string())
                    .filter(|f| !f.is_empty())
                    .collect::<Vec<String>>()
            });

            let tags_vec = tags.map(|s| {
                s.split(',')
                    .map(|t| t.trim().to_string())
                    .filter(|t| !t.is_empty())
                    .collect::<Vec<String>>()
            });

            let current_branch = traz_integrations::git::get_current_branch_normalized();
            let mut event = Event::new(tool, event_type, title, summary, files_vec, None)
                .with_branch(current_branch);
            if let Some(t) = tags_vec {
                event = event.with_tags(t);
            }
            if let Some(s) = session {
                event = event.with_session(s);
            }
            if let Some(agent) = agent_id.filter(|agent| !agent.trim().is_empty()) {
                event = event.with_agent(agent.trim().to_owned());
            }
            if let Some(id) = supersedes {
                event = event.with_superseded(&db.event_to_supersede(id).await?);
            }
            if let Some(m) = metadata {
                let parsed: serde_json::Value = serde_json::from_str(&m)
                    .map_err(|e| anyhow::anyhow!("Invalid metadata JSON: {}", e))?;
                event = event.with_metadata(parsed);
            }
            if diff && let Ok(Some(d)) = traz_integrations::git::get_uncommitted_diff() {
                event = event.with_diff(d);
            }

            let id = db.insert_event(&event).await?;
            print_success(&format!("Event #{} added.", id));
        }

        Commands::Log {
            message,
            summary,
            files,
            event_type,
            tool,
            diff,
        } => {
            let message_trimmed = message.trim();
            if message_trimmed.is_empty() {
                anyhow::bail!("Event title/message cannot be empty.");
            }

            let current_branch = traz_integrations::git::get_current_branch_normalized();
            let summary = summary
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let mut files: Option<Vec<String>> = files.map(|f| {
                f.split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            });
            if diff && files.is_none() {
                files = traz_integrations::git::uncommitted_files()
                    .ok()
                    .filter(|f| !f.is_empty());
            }
            let mut event = Event::new(
                tool.clone(),
                event_type.clone(),
                message_trimmed.to_string(),
                summary,
                files.filter(|f| !f.is_empty()),
                None,
            )
            .with_branch(current_branch);
            if diff {
                match traz_integrations::git::get_uncommitted_diff() {
                    Ok(Some(d)) => {
                        event = event.with_diff(d);
                    }
                    Ok(None) => {}
                    Err(_) => {
                        print_warning("No git repo found, logging without diff");
                    }
                }
            }
            let id = db.insert_event(&event).await?;

            #[allow(non_snake_case, unused_variables)]
            let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
            println!(
                "  {GREEN}✓{RESET} Logged [{MAGENTA}{event_type}{RESET}] \"{BOLD}{message_trimmed}{RESET}\" (id: {CYAN}#{id}{RESET}, just now)"
            );
        }

        Commands::Delete { id, yes } => {
            delete_cmd::run_delete(&db, id, Confirmation::from_yes(yes)).await?;
        }

        Commands::Undo { yes } => {
            delete_cmd::run_undo(&db, Confirmation::from_yes(yes)).await?;
        }

        Commands::Compress { days, summary, yes } => {
            delete_cmd::run_compress(&db, days, &summary, Confirmation::from_yes(yes)).await?;
        }

        Commands::Rewind {
            id,
            all_branches,
            yes,
        } => {
            // Detect the branch only when the rewind is limited to it, so
            // `--all-branches` still works where git is broken.
            let branch = if all_branches {
                None
            } else {
                traz_integrations::git::branch_for_deletion()?
            };
            let scope = if all_branches {
                traz_db::RewindScope::AllBranches
            } else {
                traz_db::RewindScope::Branch(branch.as_deref())
            };
            delete_cmd::run_rewind(&db, id, scope, Confirmation::from_yes(yes)).await?;
        }

        Commands::Backup { list } => {
            backup_cmd::run_backup(&db, list).await?;
        }

        Commands::Restore { backup, yes } => {
            backup_cmd::run_restore(&db, &backup, Confirmation::from_yes(yes)).await?;
        }

        Commands::Scrub {
            secret,
            dry_run,
            yes,
            typed,
        } => {
            let options = scrub_cmd::Options {
                secret,
                dry_run,
                typed,
            };
            scrub_cmd::run_scrub(&db, options, Confirmation::from_yes(yes)).await?;
        }

        Commands::Checkpoint {
            message,
            tool,
            agent_id,
        } => {
            let owner = cli_owner(&tool, agent_id)?;
            let branch = traz_integrations::git::get_current_branch_normalized();
            let id = db
                .mark_checkpoint(branch.as_deref(), message, &owner)
                .await?;
            print_success(&format!(
                "Memory checkpoint created {} by {} (Event #{})",
                traz_db::describe_branch(branch.as_deref()),
                owner,
                id
            ));
        }

        Commands::Rollback {
            tool,
            agent_id,
            yes,
        } => {
            let owner = cli_owner(&tool, agent_id)?;
            let branch = traz_integrations::git::branch_for_deletion()?;
            let confirmation = Confirmation::from_yes(yes);
            delete_cmd::run_rollback(&db, &owner, branch.as_deref(), confirmation).await?;
        }

        Commands::Rollup {
            agent_id,
            summary,
            target_tool,
            yes,
        } => {
            let branch = traz_integrations::git::branch_for_deletion()?;
            delete_cmd::run_rollup(
                &db,
                &agent_id,
                target_tool.as_deref(),
                &summary,
                branch.as_deref(),
                Confirmation::from_yes(yes),
            )
            .await?;
        }

        Commands::Note {
            words,
            text,
            pin,
            tool,
        } => {
            note_cmd::run_note(&db, &config.db_path, &words, text, pin, &tool).await?;
        }

        Commands::Notes { command } => {
            note_cmd::run_notes(&db, &config.db_path, command).await?;
        }

        Commands::Prompts { command } => prompt_cmd::run_prompts(&db, command).await?,

        // Only the page is left of these: see `agents_cmd::run_without_memory`.
        Commands::Agents { .. } => traz_tui::run_agents(config.db_path.clone()).await?,

        Commands::ShellHook { .. } => {}

        Commands::Show {
            id: Shown::Note(id),
            json,
        } => note_cmd::run_show(&db, id, json).await?,

        Commands::Show {
            id: Shown::Prompt(id),
            json,
        } => prompt_cmd::run_show(&db, id, json).await?,

        Commands::Show {
            id: Shown::Event(id),
            json,
        } => match db.get_event(id).await? {
            Some(event) => {
                if json {
                    let j = serde_json::to_string_pretty(&event).unwrap_or_else(|_| "{}".into());
                    println!("{}", j);
                } else {
                    let (older, newer) = db.superseded(&event).await?;
                    print_event_detail(&event, older.as_ref(), &newer);
                }
            }
            None => {
                print_empty(&format!("Event #{} not found.", id));
            }
        },

        Commands::Diff { id, file } => {
            let Some(event) = db.get_event(id).await? else {
                print_empty(&format!("Event #{} not found.", id));
                return Ok(());
            };
            let Some(diff) = event.diff else {
                print_empty(&format!("Event #{} has no associated code diff.", id));
                return Ok(());
            };
            let Some(file) = file else {
                print_diff(&diff);
                return Ok(());
            };
            let files = traz_core::diff::split(&diff);
            let found = traz_core::diff::matching(&files, &file);
            if found.is_empty() {
                let names: Vec<String> = files.iter().map(|f| format!("  {f}")).collect();
                let cut = match traz_core::diff::is_cut(&diff) {
                    true => " Only its start was recorded.",
                    false => "",
                };
                anyhow::bail!(
                    "The change of event #{id} has no file {file}.{cut} It has:\n{}",
                    names.join("\n")
                );
            }
            for part in found {
                print_diff(part.patch);
            }
        }

        Commands::Context {
            query,
            limit,
            tool,
            agent_id,
            json,
            dense,
            budget,
            deduplicate,
        } => {
            let format = if dense {
                traz_core::OutputFormat::Dense
            } else {
                traz_core::OutputFormat::Markdown
            };
            // Outside git, events have a NULL branch: don't filter them out.
            let branch_names: Vec<String> =
                match traz_integrations::git::get_current_branch_normalized() {
                    Some(bn) => db
                        .get_ancestor_branches(&bn)
                        .await
                        .unwrap_or_else(|_| vec![bn.clone()]),
                    None => Vec::new(),
                };
            let branch_refs: Vec<&str> = branch_names.iter().map(|s| s.as_str()).collect();
            let branch_filter = if branch_refs.is_empty() {
                None
            } else {
                Some(branch_refs)
            };

            let ctx = db
                .get_context_optimized(
                    query.as_deref(),
                    limit,
                    format,
                    budget,
                    deduplicate,
                    &traz_db::SearchFilters {
                        branch_names: branch_filter,
                        ..traz_db::SearchFilters::written_by(tool.as_deref(), agent_id.as_deref())
                    },
                )
                .await?;
            if json {
                let data = serde_json::json!({
                    "context": ctx,
                    "format": if dense { "dense" } else { "markdown" },
                    "version": env!("CARGO_PKG_VERSION"),
                    "token_estimate": traz_core::estimate_tokens(&ctx),
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&data).unwrap_or_default()
                );
            } else {
                print_context(&ctx);
            }
        }

        Commands::Capture { commit, range } => {
            let revs = match (&commit, &range) {
                (_, Some(range)) => traz_integrations::git::commits_in_range(range)?,
                (Some(rev), None) => vec![rev.clone()],
                (None, None) => vec!["HEAD".to_string()],
            };
            let (mut added, mut known) = (Vec::new(), Vec::new());
            for rev in &revs {
                let full = traz_integrations::git::resolve_commit(rev)?;
                let short = full.chars().take(7).collect::<String>();
                // Check before reading the commit, so a pull that brings in
                // commits already recorded costs one lookup each.
                if let Some(id) = db.find_commit_event(&full).await? {
                    known.push((short, id));
                    continue;
                }
                let event = traz_integrations::git::capture_commit(&full)?;
                added.push((short, db.insert_event(&event).await?));
            }
            match (range, added.as_slice(), known.as_slice()) {
                (Some(range), [], []) => print_empty(&format!("No new commits in {range}.")),
                (Some(_), _, _) => print_success(&format!(
                    "Captured {} commit{} ({} already recorded).",
                    added.len(),
                    if added.len() == 1 { "" } else { "s" },
                    known.len()
                )),
                (None, [(hash, id)], _) => {
                    print_success(&format!("Captured commit {hash} as event #{id}."))
                }
                (None, _, [(hash, id)]) => {
                    print_empty(&format!("Commit {hash} is already recorded (event #{id})."))
                }
                (None, _, _) => {}
            }
        }

        // ── Info commands ───────────────────────────────────────────
        Commands::Stats { json } => {
            let count = db.count_events().await?;
            let notes = db.count_notes().await?;
            let prompts = db.count_prompts().await?;
            let by_tool = db.get_stats().await?;

            if json {
                let tools: serde_json::Value = by_tool
                    .iter()
                    .map(|(tool, cnt)| serde_json::json!({ "tool": tool, "count": cnt }))
                    .collect();
                let data = serde_json::json!({
                    "total_events": count,
                    "notes": { "open": notes.open, "done": notes.done },
                    "prompts": prompts,
                    "db_path": config.db_path.display().to_string(),
                    "by_tool": tools,
                    "version": env!("CARGO_PKG_VERSION"),
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&data).unwrap_or_default()
                );
            } else {
                print_header("traz stats");
                println!("  Total events:   {}", count);
                println!("  Internal notes: {}", note_cmd::describe_counts(notes));
                if prompts > 0 {
                    println!("  Saved prompts:  {prompts}");
                }
                println!("  Database:       {}", config.db_path.display());
                if !by_tool.is_empty() {
                    println!();
                    println!("  Events by tool:");
                    for (tool, cnt) in &by_tool {
                        println!("    {:<16} {}", tool, cnt);
                    }
                }
                println!();
            }
        }

        Commands::Status => {
            #[allow(non_snake_case, unused_variables)]
            let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();

            print_header("Traz Status");

            // 1. DB path
            println!(
                "  {BOLD}Database:{RESET}       {}",
                config.db_path.display()
            );

            // 2. Total count of events and notes
            let count = db.count_events().await?;
            println!("  {BOLD}Total events:{RESET}   {}", count);
            println!(
                "  {BOLD}Internal notes:{RESET} {}",
                note_cmd::describe_counts(db.count_notes().await?)
            );

            // 3. Last event details (handling empty DB safely)
            println!();
            println!("  {BOLD}Last Event:{RESET}");
            if let Some(last_id) = db.get_last_event_id().await? {
                if let Some(event) = db.get_event(last_id).await? {
                    let icon = display::type_icon(&event.event_type);
                    let rel = display::relative_time(&event.timestamp);
                    println!(
                        "    {} {BOLD}{}{RESET} {DIM}({} · {}){RESET}",
                        icon, event.title, event.tool, rel
                    );
                } else {
                    println!("    {DIM}(None){RESET}");
                }
            } else {
                println!("    {DIM}(No events recorded yet){RESET}");
            }

            // 4. Tool stats breakdown
            let by_tool = db.get_stats().await?;
            println!();
            println!("  {BOLD}Events by Tool:{RESET}");
            if by_tool.is_empty() {
                println!("    {DIM}(None){RESET}");
            } else {
                for (tool, cnt) in &by_tool {
                    println!("    {:<16} {}", tool, cnt);
                }
            }

            // 5. REST API status (use configured port, not hardcoded 4000)
            let api_port = config.api_port;
            let api_running = if let Ok(addr) =
                format!("127.0.0.1:{}", api_port).parse::<std::net::SocketAddr>()
            {
                if let Ok(res) = tokio::time::timeout(
                    std::time::Duration::from_millis(100),
                    tokio::net::TcpStream::connect(&addr),
                )
                .await
                {
                    res.is_ok()
                } else {
                    false
                }
            } else {
                false
            };

            println!();
            println!("  {BOLD}Services:{RESET}");
            if api_running {
                println!(
                    "    {GREEN}✓{RESET} {BOLD}REST API{RESET}      {GREEN}Running{RESET} on port {}",
                    api_port
                );
            } else {
                println!(
                    "    {DIM}✗{RESET} {BOLD}REST API{RESET}      {DIM}Not running{RESET} (start with `traz serve`)"
                );
            }

            // 6. MCP server instructions
            println!(
                "    {CYAN}ℹ{RESET} {BOLD}MCP Server{RESET}    Start with {CYAN}`traz mcp`{RESET} to connect to Claude Code/Codex/Grok Build"
            );
            println!();
        }

        Commands::Tui => {
            let db_path = config.db_path.clone();
            traz_tui::run(db_path).await?;
        }

        Commands::Export => {
            let events = db.get_all_events().await?;
            let json = serde_json::to_string_pretty(&events)?;
            println!("{}", json);
        }

        Commands::Import => {
            use std::io::Read;
            let mut input = String::new();
            std::io::stdin().read_to_string(&mut input)?;

            match do_import(&db, &input).await {
                Ok((imported, skipped)) => {
                    print_success(&format!(
                        "Imported {} events ({} skipped).",
                        imported, skipped
                    ));
                }
                Err(e) => {
                    return Err(e);
                }
            }
        }

        Commands::Setup { tool } => {
            let tool_lower = tool.to_lowercase();
            if let Some(known) = traz_integrations::setup::Tool::from_id(&tool_lower) {
                let project = traz_integrations::git::repo_root_of_cwd()
                    .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
                let env = traz_integrations::setup::Env::new(project)?;
                setup_tools(&env, &[known]);
            } else if tool_lower == "model" || tool_lower == "onnx" || tool_lower == "embeddings" {
                #[allow(non_snake_case, unused_variables)]
                let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
                if traz_embeddings::is_embedding_model_downloaded() {
                    println!(
                        "\n  {GREEN}✓{RESET} {BOLD}Embedding Model:{RESET} Already downloaded and active."
                    );
                } else {
                    println!(
                        "\n  {MAGENTA}✗{RESET} {BOLD}Embedding Model:{RESET} NOT downloaded.\n    Run {CYAN}`traz init --with-embeddings`{RESET} to download it."
                    );
                }
            } else {
                // Tools traz cannot configure itself: show how, and add the
                // project rules their agents read.
                let instructions = traz_integrations::adapters::setup_instructions(&tool)?;
                println!("\n{}\n", instructions);
                // For an unknown name (often a typo), show the generic steps,
                // but write nothing that no tool would read.
                let rule_file = (tool_lower == "aider").then_some("CONVENTIONS.md");
                if let Some(filename) = rule_file
                    && let Ok(cwd) = std::env::current_dir()
                {
                    let path = cwd.join(filename);
                    let existing = std::fs::read_to_string(&path).unwrap_or_default();
                    if !existing.contains("traz_add") {
                        let prompt = traz_integrations::adapters::active_sync_prompt();
                        let new_content = if existing.is_empty() {
                            format!("{}\n", prompt)
                        } else {
                            format!("{}\n\n{}\n", existing, prompt)
                        };
                        if let Some(parent) = path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        if safe_write(&path, &new_content, false).is_ok() {
                            print_success(&format!("Added traz's rules to {filename}."));
                        }
                    }
                }
            }
        }

        Commands::Doctor => {
            #[allow(non_snake_case, unused_variables)]
            let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();

            print_header("traz doctor");
            println!("  Diagnosing local-first engineering memory layer installation...\n");

            // 1. Check Data Directory & DB Path
            println!("  {BOLD}1. Directory & Storage Checks:{RESET}");
            println!("     - Shared Data Dir:  {}", config.data_dir().display());
            println!("     - Database Path:    {}", config.db_path.display());

            let db_status = if config.db_path.exists() {
                format!("{GREEN}✓ Exists & Active{RESET}")
            } else {
                format!("{YELLOW}⚠ Missing (will be created on first write){RESET}")
            };
            println!("     - SQLite Database:  {}", db_status);

            // 2. Check SQLite Connection and FTS5 Support
            println!("\n  {BOLD}2. Database Engine Checks:{RESET}");

            let mut db_healthy = false;
            let mut fts5_supported = false;
            let mut copies_work = true;
            let mut no_secrets = true;
            let mut readable = true;

            match Db::open(&config.db_path).await {
                Ok(database) => {
                    db_healthy = true;
                    println!("     - Connection:       {GREEN}✓ Connection Succeeded{RESET}");

                    // Run real FTS5 support check in-memory or on database connection
                    fts5_supported = database.check_fts5_support().await;

                    if fts5_supported {
                        println!("     - SQLite FTS5:      {GREEN}✓ Enabled & Compiled{RESET}");
                    } else {
                        println!(
                            "     - SQLite FTS5:      {MAGENTA}✗ Disabled/Missing{RESET}\n       {YELLOW}⚠️  [CRITICAL] Keyword search requires FTS5 support in your SQLite compilation.{RESET}"
                        );
                    }

                    print_doctor_backups(&database);
                    copies_work = safety_cmd::print_doctor_safety(&database).await;
                    print_doctor_capture(config.git_hooks);
                    if traz_integrations::git::get_current_branch_normalized().is_some() {
                        let main = main_branch(config).unwrap_or_else(|| {
                            "main or master (`main_branch` in config.toml names another)".to_owned()
                        });
                        println!("     - Main Branch:      {DIM}{main}{RESET}");
                    }
                    // A damaged memory is a reason to run this, not to stop.
                    match scrub_cmd::print_doctor_secrets(&database).await {
                        Ok(none) => no_secrets = none,
                        Err(_) => readable = false,
                    }
                    agents_cmd::print_doctor(config).await;
                    println!(
                        "     - Your Prompts:     {DIM}{}{RESET}",
                        prompt_cmd::describe(&database)
                            .await
                            .unwrap_or_else(|e| format!("cannot be read: {e:#}"))
                    );
                }
                Err(e) => {
                    println!(
                        "     - Connection:       {MAGENTA}✗ Failed to Open DB: {}{RESET}",
                        e
                    );
                    println!("     - SQLite FTS5:      {DIM}Skipped (DB failed to open){RESET}");
                }
            }

            // 3. Check Embedding Model (ONNX)
            println!("\n  {BOLD}3. Local Machine Learning Checks:{RESET}");
            let embeddings_enabled = config.embeddings_enabled;
            println!(
                "     - Config Status:    {}",
                if embeddings_enabled {
                    format!("{GREEN}Enabled{RESET}")
                } else {
                    format!("{DIM}Disabled{RESET}")
                }
            );

            let model_ok = traz_embeddings::is_embedding_model_downloaded();
            if model_ok {
                println!(
                    "     - ONNX Model:       {GREEN}✓ Downloaded & Ready{RESET} (all-MiniLM-L6-v2)"
                );
            } else {
                let msg = if embeddings_enabled {
                    format!(
                        "{MAGENTA}✗ Missing (Enabled in config but files missing){RESET}\n       {YELLOW}⚠️  [WARNING] Run `traz init --with-embeddings` to download the model files.{RESET}"
                    )
                } else {
                    format!(
                        "{DIM}Not Downloaded{RESET} (Optional, run `traz init --with-embeddings` to setup)"
                    )
                };
                println!("     - ONNX Model:       {}", msg);
            }

            // Summary
            println!("\n  ──────────────────────────────────────────────────────────");

            if db_healthy && !readable {
                println!(
                    "  {MAGENTA}❌ This memory cannot be read completely. `traz backup --list` shows its backups, and `traz restore` brings one back.{RESET}"
                );
            } else if db_healthy && fts5_supported && !copies_work {
                println!(
                    "  {YELLOW}⚠ No safety copy of this memory can be saved. The reason is above.{RESET}"
                );
            } else if db_healthy && fts5_supported && !no_secrets {
                println!(
                    "  {YELLOW}⚠ traz works, but there are still secrets in the file of this memory. `traz scrub` removes them.{RESET}"
                );
            } else if db_healthy && fts5_supported && (!embeddings_enabled || model_ok) {
                println!(
                    "  {GREEN}🎉 Everything looks solid! traz is fully healthy on this machine.{RESET}"
                );
            } else if !fts5_supported {
                println!(
                    "  {MAGENTA}❌ Installation issues found. SQLite FTS5 support is missing on this machine.{RESET}"
                );
            } else {
                println!(
                    "  {YELLOW}⚠ Setup incomplete. Run `traz init --with-embeddings` to enable semantic capabilities.{RESET}"
                );
            }
            println!();
        }

        // ── Server commands ─────────────────────────────────────────
        Commands::Serve { port } => {
            let token_path = traz_api::token::token_path(&config.db_path);
            let token = traz_api::token::load_or_create(&token_path)?;
            let app = traz_api::create_router(db, &token);

            let addr = format!("127.0.0.1:{}", port.unwrap_or(config.api_port));
            let listener = TcpListener::bind(&addr).await.with_context(|| {
                format!("Cannot listen on {addr}. Choose another port with `traz serve --port`")
            })?;

            eprintln!("🚀 traz API server listening on http://{}", addr);
            eprintln!(
                "   Every request except /health needs the token in {}:",
                token_path.display()
            );
            eprintln!("   Authorization: Bearer <token>");
            eprintln!("   Press Ctrl+C to stop.\n");
            axum::serve(listener, app).await?;
        }

        Commands::Mcp => {
            traz_mcp::run_mcp_server(db, safety_cmd::notice_of_loss(config)).await?;
        }

        Commands::Hook { platform, event } => {
            use std::io::Read;
            let mut stdin_data = String::new();
            let _ = std::io::stdin().read_to_string(&mut stdin_data);

            let others = agents_cmd::hear(&platform, &event, &stdin_data).await;
            use traz_integrations::hooks::handle_hook_with;
            match handle_hook_with(&db, &platform, &event, &stdin_data, others).await {
                Ok(response) => {
                    println!("{}", response);
                }
                Err(e) => {
                    eprintln!("Hook execution failed: {}", e);
                    let err_output = serde_json::json!({
                        "continue": true,
                        "systemMessage": format!("traz hook execution failed: {}", e)
                    });
                    println!("{}", err_output);
                }
            }
        }

        Commands::Cuby { subcommand, args } => {
            cuby::handle_cuby_command(&subcommand, &args, db).await?;
        }
    }

    Ok(())
}

/// Run a command that was typed in interactive mode.
async fn run_typed(command: Commands) -> Result<()> {
    let Some(command) = agents_cmd::run_without_memory(command).await? else {
        return Ok(());
    };
    // Read anew each time: `prompts on` changes the settings, and so can another
    // traz meanwhile.
    let config = TrazConfig::resolve();
    let db = open_memory(&config).await?;
    run_command(command, &config, db, true).await
}

async fn run_interactive() -> Result<()> {
    let config = TrazConfig::resolve();
    let db = open_memory(&config).await?;
    safety_cmd::warn_about_loss(None, &config);
    safety_cmd::save_meanwhile(&db);

    let is_first_run = db.count_events().await.unwrap_or(0) == 0;

    if is_first_run {
        banner::print_banner();
        println!("  Welcome to traz! The shared memory layer for AI coding tools.\n");
        use dialoguer::{Input, Select, theme::ColorfulTheme};
        let selections = &[
            "🔌 Setup an AI tool (Claude Code, Codex, etc)",
            "📝 Log my first manual event",
            "📖 Skip to interactive REPL",
            "🚪 Exit",
        ];
        let selection = Select::with_theme(&ColorfulTheme::default())
            .with_prompt("It looks like this is your first time here. What would you like to do?")
            .default(0)
            .items(&selections[..])
            .interact()?;

        println!();
        match selection {
            0 => {
                let tool: String = Input::with_theme(&ColorfulTheme::default())
                    .with_prompt(
                        "Which tool? (claude, codex, grok, agy, opencode, copilot, kiro, warp)",
                    )
                    .interact_text()?;
                run_typed(Commands::Setup {
                    tool: tool.to_lowercase(),
                })
                .await?;
            }
            1 => {
                let message: String = Input::with_theme(&ColorfulTheme::default())
                    .with_prompt("What are you working on right now?")
                    .interact_text()?;
                run_typed(Commands::Log {
                    message,
                    summary: None,
                    files: None,
                    event_type: "decision".to_string(),
                    tool: "cli".to_string(),
                    diff: false,
                })
                .await?;
            }
            3 => {
                banner::print_farewell();
                return Ok(());
            }
            _ => {}
        }
    } else {
        println!();
        println!("  \x1b[38;5;240m─────────────────────────────────────────────────────\x1b[0m");
        println!();
        banner::print_interactive_welcome();
    }

    // Set up Ctrl+C handler for graceful exit
    ctrlc::set_handler(move || {
        println!(); // newline after ^C
        banner::print_farewell();
        std::process::exit(0);
    })?;

    let stdin = std::io::stdin();
    let mut line_buf = String::new();

    loop {
        banner::print_prompt();

        line_buf.clear();
        let bytes = stdin.read_line(&mut line_buf)?;
        if bytes == 0 {
            banner::print_farewell();
            break;
        }

        let input = line_buf.trim();
        if input.is_empty() {
            continue;
        }

        match input {
            "/exit" | "/quit" | "/q" => {
                banner::print_farewell();
                break;
            }
            "help" | "h" | "?" => {
                banner::print_interactive_help();
                continue;
            }
            "clear" | "cls" => {
                print!("\x1b[2J\x1b[H");
                if is_first_run {
                    banner::print_banner();
                }
                continue;
            }
            "banner" => {
                banner::print_banner();
                continue;
            }
            "tui" => {
                let db_path = config.db_path.clone();
                if let Err(e) = traz_tui::run(db_path).await {
                    eprintln!("  \x1b[31m✗\x1b[0m Failed to launch TUI: {}", e);
                }
                continue;
            }
            _ => {}
        }

        let tokens = shell_split(input);
        let argv: Vec<&str> = std::iter::once("traz")
            .chain(tokens.iter().map(|s| s.as_str()))
            .collect();

        match Cli::try_parse_from(&argv) {
            Ok(parsed) => {
                if let Some(cmd) = parsed.command {
                    match &cmd {
                        Commands::Serve { .. } => {
                            eprintln!(
                                "  \x1b[33m⚠\x1b[0m Cannot run server inside interactive mode. Run `traz serve` directly."
                            );
                        }
                        Commands::Mcp => {
                            eprintln!(
                                "  \x1b[33m⚠\x1b[0m Cannot run MCP server inside interactive mode. Run `traz mcp` directly."
                            );
                        }
                        _ => {
                            if let Err(e) = run_typed(cmd).await {
                                eprintln!("  \x1b[31m✗\x1b[0m Error: {}", e);
                            }
                        }
                    }
                }
            }
            Err(e) => {
                let msg = e.to_string();
                if let Some(first_line) = msg.lines().find(|l| !l.trim().is_empty()) {
                    eprintln!("  \x1b[31m✗\x1b[0m {}", first_line.trim());
                } else {
                    eprintln!("  \x1b[31m✗\x1b[0m Invalid command. Type `help` for usage.");
                }
            }
        }
    }

    safety_cmd::save(&db).await;
    Ok(())
}

fn shell_split(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            ' ' | '\t' if !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => {
                current.push(ch);
            }
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }

    tokens
}

fn should_use_color() -> bool {
    display::use_color()
}

fn highlight_term(title: &str, query: &str) -> String {
    if query.is_empty() || !should_use_color() {
        return title.to_string();
    }

    let query_lower = query.to_lowercase();
    let title_lower = title.to_lowercase();

    // Byte offsets found in the lowercased strings are only valid in the originals
    // when lowercasing preserves byte lengths (always true for ASCII). Otherwise
    // skip highlighting rather than risk slicing inside a UTF-8 character.
    if title_lower.len() != title.len() || query_lower.len() != query.len() {
        return title.to_string();
    }

    let mut result = String::new();
    let mut last_idx = 0;

    while let Some(start_idx) = title_lower[last_idx..].find(&query_lower) {
        let match_start = last_idx + start_idx;
        let match_end = match_start + query.len();
        if match_end > title.len()
            || !title.is_char_boundary(match_start)
            || !title.is_char_boundary(match_end)
        {
            break;
        }

        result.push_str(&title[last_idx..match_start]);
        result.push_str("\x1b[1m");
        result.push_str(&title[match_start..match_end]);
        result.push_str("\x1b[0m");

        last_idx = match_end;
    }

    result.push_str(&title[last_idx..]);
    result
}

fn parse_duration(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let now = chrono::Utc::now();
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    let chars: String = s.chars().filter(|c| c.is_alphabetic()).collect();
    let num_str: String = s.chars().filter(|c| c.is_numeric()).collect();
    let num: i64 = num_str.parse().ok()?;

    match chars.as_str() {
        "d" | "day" | "days" => Some(now - chrono::Duration::try_days(num)?),
        "w" | "week" | "weeks" => Some(now - chrono::Duration::try_weeks(num)?),
        "m" | "month" | "months" => Some(now - chrono::Duration::try_days(num * 30)?),
        "y" | "year" | "years" => Some(now - chrono::Duration::try_days(num * 365)?),
        _ => None,
    }
}

/// Safely write or append to a file, aborting if the target is a symlink.
/// This mitigates symlink-overwrite attacks in cloned malicious repositories.
fn safe_write(path: &std::path::Path, content: &str, append: bool) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(std::io::Error::other(
            "Refusing to write to a symlink for security reasons",
        ));
    }

    if append {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        write!(file, "{}", content)
    } else {
        std::fs::write(path, content)
    }
}

/// Report whether git commits and Claude Code turns are being recorded
/// for the repository in the current directory, which may not want its
/// commits recorded.
fn print_doctor_capture(wants_git_hooks: bool) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
    let Some(root) = traz_integrations::git::repo_root_of_cwd() else {
        println!("     - Git Hooks:        {DIM}Not in a git repository{RESET}");
        return;
    };
    let list = |items: &[(&str, bool)], on: bool| {
        items
            .iter()
            .filter(|(_, i)| *i == on)
            .map(|(n, _)| *n)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match traz_integrations::git::installed_hooks(&root) {
        Ok(hooks) if hooks.iter().all(|(_, on)| *on) => {
            println!(
                "     - Git Hooks:        {GREEN}✓ {}{RESET}",
                list(&hooks, true)
            );
        }
        Ok(hooks) => match traz_integrations::git::custom_hooks_path(&root) {
            Some(custom) => println!(
                "     - Git Hooks:        {YELLOW}⚠ Not installed: git uses the hooks in `{custom}` \
                 (core.hooksPath).{RESET} Add `traz capture` to its post-commit hook to record commits."
            ),
            None if !wants_git_hooks && hooks.iter().all(|(_, on)| !on) => println!(
                "     - Git Hooks:        {DIM}Not installed. Run `traz init` if you want them after all.{RESET}"
            ),
            None => println!(
                "     - Git Hooks:        {YELLOW}⚠ Missing: {}{RESET}. Run `traz init` to install them.",
                list(&hooks, false)
            ),
        },
        Err(e) => println!("     - Git Hooks:        {MAGENTA}✗ {e:#}{RESET}"),
    }
    if let Some(err) = traz_integrations::git::last_hook_error(&root) {
        println!("     - Last Hook Error:  {YELLOW}{err}{RESET} (see .git/traz-hooks.log)");
    }
    let claude = traz_integrations::claude_settings::installed_claude_hooks(&root);
    if claude.iter().all(|(_, on)| *on) {
        println!(
            "     - Claude Code:      {GREEN}✓ Turns are recorded ({}){RESET}",
            list(&claude, true)
        );
    } else if claude.iter().any(|(_, on)| *on) {
        println!(
            "     - Claude Code:      {YELLOW}⚠ Hooks missing: {}{RESET}. Run `traz setup claude`.",
            list(&claude, false)
        );
    } else {
        println!(
            "     - Claude Code:      {DIM}Not recording turns. Run `traz setup claude` to add the hooks.{RESET}"
        );
    }
}

/// The backup lines of `traz doctor`.
fn print_doctor_backups(db: &Db) {
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
    let Some(dir) = db.backup_dir() else {
        println!("     - Backups:          {DIM}None (in-memory database){RESET}");
        return;
    };
    println!("     - Backup Folder:    {}", dir.display());
    let keep = db.config.backup_keep;
    let backups = match db.backups() {
        Ok(backups) => backups,
        Err(e) => {
            println!("     - Backups:          {MAGENTA}✗ Could not list: {e:#}{RESET}");
            return;
        }
    };
    let automatic = backups
        .iter()
        .filter(|b| b.kind == traz_db::BackupKind::Automatic)
        .count();
    let policy = if keep == 0 {
        format!("{YELLOW}automatic backups off (backup_keep = 0){RESET}")
    } else {
        format!("keeping the newest {keep} automatic")
    };
    println!(
        "     - Backups:          {} automatic, {} manual ({policy})",
        automatic,
        backups.len() - automatic
    );
    match backups.first() {
        Some(latest) => println!("     - Latest Backup:    {}", backup_cmd::describe(latest)),
        None => println!("     - Latest Backup:    {DIM}None yet{RESET}"),
    }
}

/// Helper to prompt the user for a Yes/No confirmation interactively.
/// Set up each of `tools` and print one line per tool saying what was
/// done, with any step it could not do and what to do instead.
fn setup_tools(env: &traz_integrations::setup::Env, tools: &[traz_integrations::setup::Tool]) {
    use traz_integrations::setup::Outcome;
    #[allow(non_snake_case, unused_variables)]
    let (RESET, BOLD, DIM, CYAN, GREEN, YELLOW, MAGENTA, BLUE) = display::get_colors();
    println!();
    let width = tools.iter().map(|t| t.name().len()).max().unwrap_or(0);
    let mut restart = Vec::new();
    for &tool in tools {
        let steps = traz_integrations::setup::setup(env, tool);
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
        let has_own_way = |s: &traz_integrations::setup::Step| {
            s.hint.is_some() && s.what == traz_integrations::setup::SERVER_STEP
        };
        if steps.iter().any(|s| s.outcome == Outcome::Done) && !steps.iter().any(has_own_way) {
            restart.push(tool.name());
        }
    }
    if !restart.is_empty() {
        println!(
            "\n    Restart {} so {} traz. Check everything any time with {CYAN}traz doctor{RESET}.",
            restart.join(", "),
            if restart.len() == 1 {
                "it loads"
            } else {
                "they load"
            }
        );
    }
}

fn confirm_prompt(prompt_msg: &str) -> bool {
    use std::io::Write;
    print!("{} [Y/n] ", prompt_msg);
    std::io::stdout().flush().ok();
    let mut response = String::new();
    std::io::stdin().read_line(&mut response).ok();
    let trimmed = response.trim().to_lowercase();
    trimmed.is_empty() || trimmed == "y" || trimmed == "yes"
}

pub async fn do_import(db: &traz_db::Db, input: &str) -> anyhow::Result<(usize, usize)> {
    let mut events: Vec<Event> = serde_json::from_str(input)?;
    let mut imported = 0;
    let mut skipped = 0;

    for event in &mut events {
        // Clear parent_event_id on import to bypass stale source-DB ID validation
        event.parent_event_id = None;

        // Skip if UUID already exists
        if let Ok(Some(_)) = db.get_event_by_uuid(&event.uuid).await {
            skipped += 1;
            continue;
        }
        match db.insert_event(event).await {
            Ok(_) => imported += 1,
            Err(e) => {
                print_warning(&format!("Skipped event \"{}\": {}", event.title, e));
                skipped += 1;
            }
        }
    }
    Ok((imported, skipped))
}

/// The owner given by `--tool` and `--agent-id`.
fn cli_owner(tool: &str, agent_id: Option<String>) -> Result<traz_core::EventOwner> {
    let tool = tool.trim();
    if tool.is_empty() {
        anyhow::bail!("--tool must not be empty");
    }
    Ok(traz_core::EventOwner::new(tool).with_agent(agent_id))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_settings_name_the_main_branch() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = traz_core::TrazConfig::load(dir.path().join("traz.db")).unwrap();
        config.main_branch = Some(" trunk ".into());
        assert_eq!(super::main_branch(&config).as_deref(), Some("trunk"));
        let of_remote = traz_integrations::git::main_branch();
        for nothing in [None, Some(" ".to_owned())] {
            config.main_branch = nothing;
            assert_eq!(super::main_branch(&config), of_remote);
        }
    }

    use super::*;

    #[tokio::test]
    async fn test_commands_import_clears_parent_id() {
        let temp_dir = tempfile::tempdir().unwrap();
        let db_path = temp_dir.path().join("traz.db");
        let db = traz_db::Db::open(&db_path).await.unwrap();

        let mut event = Event::new(
            "test_tool".to_string(),
            "test_type".to_string(),
            "Test import event".to_string(),
            None,
            None,
            None,
        );
        event.parent_event_id = Some(9999); // Non-existent parent ID

        let json_input = serde_json::to_string(&vec![event]).unwrap();

        // This should succeed because do_import clears parent_event_id
        let (imported, skipped) = do_import(&db, &json_input).await.unwrap();
        assert_eq!(imported, 1);
        assert_eq!(skipped, 0);
    }

    /// Events get other IDs in an import, and can arrive in any order.
    #[tokio::test]
    async fn an_import_keeps_which_event_replaces_which() {
        let dir = tempfile::tempdir().unwrap();
        let db = traz_db::Db::open(&dir.path().join("traz.db"))
            .await
            .unwrap();
        let event = |title: &str| {
            let [tool, kind, title] = ["cli", "decision", title].map(String::from);
            Event::new(tool, kind, title, None, None, None)
        };
        db.insert_event(&event("Already here")).await.unwrap();
        let old = event("Use SQLite");
        let new = event("Use libSQL").with_superseded(&old);
        let export = serde_json::to_string(&[&new, &old]).unwrap();
        assert_eq!(do_import(&db, &export).await.unwrap(), (2, 0));

        let old = db.get_event_by_uuid(&old.uuid).await.unwrap().unwrap();
        let (_, newer) = db.superseded(&old).await.unwrap();
        assert_eq!(newer[0].title, "Use libSQL");
    }

    #[test]
    fn one_agent_can_be_asked_for() {
        for command in [
            vec!["recent"],
            vec!["recap"],
            vec!["context"],
            vec!["search", "parser"],
            vec!["add", "--event-type", "test", "--title", "a"],
        ] {
            let given = ["--tool", "cursor", "--agent-id", "planner"];
            let args = ["traz"].iter().chain(&command).chain(&given);
            let cli = Cli::try_parse_from(args).unwrap();
            let (tool, agent_id) = match cli.command.unwrap() {
                Commands::Recent { tool, agent_id, .. }
                | Commands::Recap { tool, agent_id, .. }
                | Commands::Context { tool, agent_id, .. }
                | Commands::Search { tool, agent_id, .. } => (tool, agent_id),
                Commands::Add { tool, agent_id, .. } => (Some(tool), agent_id),
                _ => panic!("{command:?} is another command"),
            };
            assert_eq!(tool.as_deref(), Some("cursor"), "{command:?}");
            assert_eq!(agent_id.as_deref(), Some("planner"), "{command:?}");
        }
    }

    #[test]
    fn test_checkpoint_owner_defaults_to_cli() {
        let cli = Cli::try_parse_from(["traz", "checkpoint", "-m", "before refactor"]).unwrap();
        match cli.command {
            Some(Commands::Checkpoint {
                message,
                tool,
                agent_id,
            }) => {
                assert_eq!(message.as_deref(), Some("before refactor"));
                assert_eq!(tool, CLI_TOOL);
                assert!(agent_id.is_none());
            }
            other => panic!("expected checkpoint command, got {:?}", other.is_some()),
        }
    }

    #[test]
    fn test_checkpoint_owner_can_be_overridden() {
        let cli = Cli::try_parse_from([
            "traz",
            "checkpoint",
            "--tool",
            "claude-code",
            "--agent-id",
            "planner",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::Checkpoint { tool, agent_id, .. }) => {
                assert_eq!(tool, "claude-code");
                assert_eq!(agent_id.as_deref(), Some("planner"));
            }
            other => panic!("expected checkpoint command, got {:?}", other.is_some()),
        }
    }

    #[test]
    fn test_rollback_owner_defaults_to_cli() {
        let cli = Cli::try_parse_from(["traz", "rollback"]).unwrap();
        match cli.command {
            Some(Commands::Rollback { tool, agent_id, .. }) => {
                assert_eq!(tool, CLI_TOOL);
                assert_eq!(agent_id, None);
            }
            other => panic!("expected rollback command, got {:?}", other.is_some()),
        }
    }

    #[test]
    fn test_rollback_owner_can_be_overridden() {
        let cli = Cli::try_parse_from([
            "traz",
            "rollback",
            "--tool",
            "claude-code",
            "--agent-id",
            "planner",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::Rollback { tool, agent_id, .. }) => {
                assert_eq!(tool, "claude-code");
                assert_eq!(agent_id.as_deref(), Some("planner"));
            }
            other => panic!("expected rollback command, got {:?}", other.is_some()),
        }
    }

    #[test]
    fn test_cli_owner_trims_and_rejects_blank_tool() {
        assert!(cli_owner("  ", None).is_err());
        let owner = cli_owner(" cursor ", Some("planner".into())).unwrap();
        assert_eq!(owner.to_string(), "cursor/planner");
        assert_eq!(cli_owner("cli", Some("  ".into())).unwrap().agent_id, None);
    }

    #[tokio::test]
    async fn test_cli_checkpoint_and_rollback_share_an_owner() {
        let temp_dir = tempfile::tempdir().unwrap();
        let db = Db::open(&temp_dir.path().join("traz.db")).await.unwrap();
        let cli = cli_owner(CLI_TOOL, None).unwrap();
        db.mark_checkpoint(None, Some("cp".into()), &cli)
            .await
            .unwrap();
        for tool in [CLI_TOOL, "cursor"] {
            let e = Event::new(
                tool.into(),
                "note".into(),
                format!("{tool} after"),
                None,
                None,
                None,
            );
            db.insert_event(&e).await.unwrap();
        }

        let outcome = db.rollback_to_checkpoint(&cli, None).await.unwrap();
        assert_eq!(outcome.deleted_events, 1);
        let titles: Vec<String> = db
            .get_all_events()
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert!(titles.contains(&"cursor after".to_string()), "{titles:?}");
        assert!(!titles.contains(&"cli after".to_string()), "{titles:?}");
    }

    #[test]
    fn test_rewind_is_limited_to_the_current_branch_unless_asked() {
        match Cli::try_parse_from(["traz", "rewind", "7"])
            .unwrap()
            .command
        {
            Some(Commands::Rewind {
                id, all_branches, ..
            }) => {
                assert_eq!(id, 7);
                assert!(!all_branches);
            }
            other => panic!("expected rewind command, got {:?}", other.is_some()),
        }
        match Cli::try_parse_from(["traz", "rewind", "7", "--all-branches"])
            .unwrap()
            .command
        {
            Some(Commands::Rewind { all_branches, .. }) => assert!(all_branches),
            other => panic!("expected rewind command, got {:?}", other.is_some()),
        }
    }

    #[test]
    fn test_commands_that_delete_take_yes() {
        for command in [
            vec!["delete", "7"],
            vec!["undo"],
            vec!["rewind", "7"],
            vec!["rollback"],
            vec!["rollup", "-a", "planner", "-s", "done"],
            vec!["compress", "-s", "done"],
            vec!["scrub"],
        ] {
            for (flag, expected) in [(None, false), (Some("--yes"), true), (Some("-y"), true)] {
                let arguments = ["traz"].into_iter().chain(command.clone()).chain(flag);
                let given = match Cli::try_parse_from(arguments).unwrap().command {
                    Some(
                        Commands::Delete { yes, .. }
                        | Commands::Undo { yes }
                        | Commands::Rewind { yes, .. }
                        | Commands::Rollback { yes, .. }
                        | Commands::Rollup { yes, .. }
                        | Commands::Compress { yes, .. }
                        | Commands::Scrub { yes, .. },
                    ) => yes,
                    _ => panic!("parsed as another command: {command:?}"),
                };
                assert_eq!(given, expected, "{command:?} {flag:?}");
            }
        }
    }

    #[test]
    fn test_rollup_parses_target_tool() {
        let cli = Cli::try_parse_from([
            "traz",
            "rollup",
            "-a",
            "planner",
            "-s",
            "done",
            "--target-tool",
            "cursor",
        ])
        .unwrap();
        match cli.command {
            Some(Commands::Rollup {
                agent_id,
                target_tool,
                ..
            }) => {
                assert_eq!(agent_id, "planner");
                assert_eq!(target_tool.as_deref(), Some("cursor"));
            }
            other => panic!("expected rollup command, got {:?}", other.is_some()),
        }
        let cli = Cli::try_parse_from(["traz", "rollup", "-a", "planner", "-s", "done"]).unwrap();
        assert!(matches!(
            cli.command,
            Some(Commands::Rollup {
                target_tool: None,
                ..
            })
        ));
    }
}
