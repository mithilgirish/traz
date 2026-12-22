use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(
    name = "traz",
    about = "A shared engineering context layer for AI coding tools",
    long_about = "traz is a local-first developer memory layer that captures debugging history,\n\
                  architectural decisions, and workflow traces — making that context available\n\
                  to every AI tool in your stack.\n\n\
                  No cloud. No auth. Everything stays on your machine.\n\n\
                  Run `traz` with no arguments to enter interactive mode.",
    version,
    after_help = "Examples:\n  \
                  traz add --tool cursor --event-type bug_fix --title \"Fixed reconnect\"\n  \
                  traz recent --limit 5\n  \
                  traz search \"memory leak\"\n  \
                  traz recap\n  \
                  traz context\n  \
                  traz show 42\n  \
                  traz capture\n  \
                  traz setup claude\n  \
                  traz doctor\n  \
                  traz mcp"
)]
pub struct Cli {
    /// Print the shared data directory path and exit
    #[arg(long, default_value_t = false)]
    pub print_share_dir: bool,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Set up traz for this project, and connect your AI tools to it
    ///
    /// Creates the project's `.traz/` folder; in a git repository, installs
    /// hooks that record every commit, the commits a merging pull brings in
    /// (such as PRs merged on GitHub), branch switches and pushes; and connects the AI
    /// coding tools it finds (Claude Code, Codex, Cursor, Antigravity, Gemini
    /// CLI, OpenCode) to traz, asking first. Safe to run again: it repairs
    /// what is missing and leaves the rest.
    Init {
        /// Install the git hooks (the default; kept for older scripts)
        #[arg(long, default_value_t = false, hide = true)]
        hook: bool,

        /// Do not install git hooks
        #[arg(long, default_value_t = false, conflicts_with = "hook")]
        no_hooks: bool,

        /// Set up only these AI tools (comma-separated: claude, codex,
        /// cursor, agy, opencode, or gemini for Gemini CLI on a paid plan)
        /// instead of the ones found
        #[arg(long, value_name = "LIST")]
        tools: Option<String>,

        /// Do not set up any AI tools
        #[arg(long, default_value_t = false, conflicts_with = "tools")]
        no_tools: bool,

        /// Set up the AI tools without asking first
        #[arg(short, long, default_value_t = false)]
        yes: bool,

        /// Initialize with semantic search embeddings (fastembed model)
        #[arg(long, default_value_t = false)]
        with_embeddings: bool,
    },

    /// Show recent engineering events (newest first)
    Recent {
        /// Maximum number of events to display
        #[arg(short, long, short_alias = 'n', default_value_t = 10)]
        limit: u32,

        /// Filter by tool
        #[arg(long)]
        tool: Option<String>,

        /// Filter by event type
        #[arg(long = "type")]
        event_type: Option<String>,

        /// Output as raw JSON
        #[arg(long, default_value_t = false)]
        json: bool,

        /// Use dense AI-optimized format (~50-70% fewer tokens)
        #[arg(long, default_value_t = false)]
        dense: bool,

        /// Maximum token budget (truncates output to fit)
        #[arg(long)]
        budget: Option<usize>,

        /// Merge near-duplicate events
        #[arg(long, default_value_t = false)]
        deduplicate: bool,
    },

    /// Summarize recent events from a given timeframe (morning recap)
    Recap {
        /// Hours to recap
        #[arg(long, default_value_t = 24)]
        hours: u32,
    },

    /// Show the full chronological timeline (oldest first)
    Timeline {
        /// Maximum number of events
        #[arg(short, long, short_alias = 'n', default_value_t = 200)]
        limit: u32,

        /// Output as raw JSON
        #[arg(long, default_value_t = false)]
        json: bool,
    },

    /// Search events by keyword across titles, summaries, tools, and files
    Search {
        /// Search query
        query: String,

        /// Maximum results
        #[arg(short, long, short_alias = 'n', default_value_t = 10)]
        limit: u32,

        /// Filter by tool
        #[arg(long)]
        tool: Option<String>,

        /// Filter by event type
        #[arg(long = "type")]
        event_type: Option<String>,

        /// Filter by tag
        #[arg(long)]
        tag: Option<String>,

        /// Filter since a specific duration string (e.g. "1w" for one week ago, "3d" for 3 days ago)
        #[arg(long)]
        since: Option<String>,

        /// Output as raw JSON
        #[arg(long, default_value_t = false)]
        json: bool,
    },

    /// Add a new engineering event to the timeline
    Add {
        /// Source tool name (e.g. cursor, aider, claude, gemini)
        #[arg(long)]
        tool: String,

        /// Event category (e.g. bug_fix, refactor, feature, decision)
        #[arg(long)]
        event_type: String,

        /// Short descriptive title
        #[arg(long)]
        title: String,

        /// Longer summary explaining context and reasoning
        #[arg(long)]
        summary: Option<String>,

        /// Comma-separated list of affected files
        #[arg(long)]
        files: Option<String>,

        /// Comma-separated tags
        #[arg(long)]
        tags: Option<String>,

        /// Session identifier to group related events
        #[arg(long)]
        session: Option<String>,

        /// Capture uncommitted git diff automatically
        #[arg(long, default_value_t = false)]
        diff: bool,

        /// Custom JSON metadata string to associate with the event
        #[arg(long)]
        metadata: Option<String>,
    },

    /// Quickly log a manual event shorthand
    Log {
        /// Short descriptive title or message
        message: String,

        /// What was done and why (shown as the event's summary)
        #[arg(short, long)]
        summary: Option<String>,

        /// Comma-separated files the event is about (with --diff, the
        /// changed files are used when this is not given)
        #[arg(long)]
        files: Option<String>,

        /// Event category (defaults to decision)
        #[arg(long = "type", default_value = "decision")]
        event_type: String,

        /// Source tool (defaults to cli)
        #[arg(long, default_value = "cli")]
        tool: String,

        /// Capture uncommitted git diff automatically
        #[arg(long, default_value_t = false)]
        diff: bool,
    },

    /// Delete an event by its ID
    ///
    /// Shows the event and asks before deleting it, unless --yes is given.
    /// Without a terminal (a script or an AI agent), --yes is required.
    Delete {
        /// Event ID to delete
        id: i64,

        /// Delete without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },

    /// Undo the last event (deletes the most recent entry)
    ///
    /// Shows the event and asks before deleting it, unless --yes is given.
    /// Without a terminal (a script or an AI agent), --yes is required.
    Undo {
        /// Delete without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },

    /// Compress older events into a single summary epoch to save context size
    ///
    /// Replaces every event older than --days, on every branch and from every
    /// tool (earlier epochs excepted), with one epoch event. Its summary is
    /// --summary followed by a list of the events it replaced. A backup is
    /// taken first; restoring it with `traz restore` brings the events back
    /// (a restore replaces the whole database).
    ///
    /// Shows the events and asks before deleting them, unless --yes is given.
    /// Without a terminal (a script or an AI agent), --yes is required.
    Compress {
        /// Number of days old an event must be to be compressed (at most 36500)
        #[arg(short, long, default_value_t = 14)]
        days: u32,

        /// What the compressed work was (not empty, at most 5000 bytes)
        #[arg(short, long)]
        summary: String,

        /// Delete without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },

    /// Rewind the current branch to an event (deletes later events on this branch)
    ///
    /// Deletes every event recorded after <ID> on the current git branch, from
    /// every tool and agent, checkpoints included. Events on other branches are
    /// kept. <ID> must be on the current branch. Outside a git repository only
    /// events recorded outside git are affected. Refuses, deleting nothing, if
    /// git cannot tell which branch is checked out.
    ///
    /// Shows the events and asks before deleting them, unless --yes is given.
    /// Without a terminal (a script or an AI agent), --yes is required.
    Rewind {
        /// The event to rewind to (this event is kept)
        id: i64,

        /// Delete later events on every branch, not just the current one
        #[arg(long)]
        all_branches: bool,

        /// Delete without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },

    /// Back up the memory database, or list its backups
    ///
    /// traz also backs up automatically before anything deletes events
    /// (rollback, rewind, compress, rollup, delete, undo and restore) and keeps
    /// the newest `backup_keep` automatic backups (default 5; set it in
    /// config.toml, 0 turns them off). Manual backups are kept until you
    /// delete them. Backups are stored in a `backups` folder next to the
    /// database.
    Backup {
        /// List the backups, newest first, instead of taking one
        #[arg(long)]
        list: bool,
    },

    /// Replace all memory with the contents of a backup
    ///
    /// <BACKUP> is a file name from `traz backup --list`, or a path. The
    /// current memory is backed up first, so a restore can itself be undone.
    /// Asks for confirmation unless --yes is given.
    Restore {
        /// Backup file name or path
        backup: String,

        /// Restore without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },

    /// Mark the current state as a memory checkpoint
    Checkpoint {
        /// Optional message for the checkpoint
        #[arg(short, long)]
        message: Option<String>,

        /// Tool recorded as the checkpoint's owner (defaults to cli)
        #[arg(long, default_value = "cli")]
        tool: String,

        /// Subagent recorded as the checkpoint's owner
        #[arg(long)]
        agent_id: Option<String>,
    },

    /// Roll back one owner's memory to its last checkpoint on the current branch
    ///
    /// Deletes only the events the owner (`--tool`, plus `--agent-id` for a
    /// subagent) wrote after its own latest checkpoint on the current branch
    /// (or, outside git, among events with no branch). Other tools' and agents'
    /// events, other branches and all checkpoints are kept. Use the same
    /// `--tool` and `--agent-id` as the `traz checkpoint` you are returning to.
    ///
    /// Shows the events and asks before deleting them, unless --yes is given.
    /// Without a terminal (a script or an AI agent), --yes is required.
    Rollback {
        /// Tool whose memory to roll back (defaults to cli)
        #[arg(long, default_value = "cli")]
        tool: String,

        /// Subagent whose memory to roll back; omit for the tool's main agent
        #[arg(long)]
        agent_id: Option<String>,

        /// Delete without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },

    /// Rollup subagent memory into a single summary event and delete the subagent's episodic memory
    ///
    /// Only the subagent's events on the current branch (or, outside git, events
    /// with no branch) are deleted. Checkpoints are always kept. The summary event
    /// is recorded as written by `cli`.
    ///
    /// Shows the events and asks before deleting them, unless --yes is given.
    /// Without a terminal (a script or an AI agent), --yes is required.
    Rollup {
        /// The agent ID to rollup
        #[arg(short, long)]
        agent_id: String,

        /// The summary text for the rollup event
        #[arg(short, long)]
        summary: String,

        /// Tool whose subagent to roll up (e.g. cursor, claude-code). Needed when
        /// more than one tool has events for this agent ID; otherwise inferred.
        #[arg(long)]
        target_tool: Option<String>,

        /// Delete without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },

    /// Show full details of a specific event
    Show {
        /// Event ID to display
        id: i64,

        /// Output as raw JSON
        #[arg(long, default_value_t = false)]
        json: bool,
    },

    /// Show the full code diff for a specific event
    Diff {
        /// Event ID to view the diff for
        id: i64,
    },

    /// Generate a context summary for AI agents (markdown)
    Context {
        /// Optional semantic query to fetch only context relevant to your current task
        #[arg(short, long)]
        query: Option<String>,

        /// Number of recent events to include
        #[arg(short, long, short_alias = 'n', default_value_t = 10)]
        limit: u32,

        /// Output as raw JSON instead of markdown
        #[arg(long, default_value_t = false)]
        json: bool,

        /// Use dense AI-optimized format (~50-70% fewer tokens)
        #[arg(long, default_value_t = false)]
        dense: bool,

        /// Maximum token budget (truncates output to fit)
        #[arg(long)]
        budget: Option<usize>,

        /// Merge near-duplicate events
        #[arg(long, default_value_t = false)]
        deduplicate: bool,
    },

    /// Show database statistics and storage info
    Stats {
        /// Output as raw JSON
        #[arg(long, default_value_t = false)]
        json: bool,
    },

    /// Show current traz status and database stats
    Status,

    /// Start the interactive terminal timeline explorer (TUI dashboard)
    Tui,

    /// Import events from JSON on stdin
    Import,

    /// Start the local REST API server for tool integrations
    Serve {
        /// Port to listen on
        #[arg(short, long, default_value_t = 4000)]
        port: u16,
    },

    /// Record git commits as traz events
    ///
    /// Without options, records the latest commit (what the post-commit hook
    /// runs). Commits already recorded are skipped, so running it again is
    /// harmless.
    Capture {
        /// Record this commit (a hash, branch or tag) instead of HEAD
        #[arg(long, conflicts_with = "range")]
        commit: Option<String>,

        /// Record every commit in this range, such as `ORIG_HEAD..HEAD` or
        /// `main~20..main` (merge commits excepted; at most 200)
        #[arg(long)]
        range: Option<String>,
    },

    /// Start the MCP (Model Context Protocol) stdio server
    Mcp,

    /// Export all events as a JSON array to stdout
    Export,

    /// Show integration setup instructions for a specific tool
    Setup {
        /// Tool name: claude, codex, cursor, agy, opencode, gemini, copilot, aider, git
        tool: String,
    },

    /// Handle agent lifecycle hooks for automated context injection and observation capture
    Hook {
        /// Agent platform name (e.g., claude, cursor, gemini)
        platform: String,

        /// Lifecycle hook event type (e.g., session-init, context, observation, file-edit, summarize)
        event: String,
    },

    /// Generate embeddings for events that are missing them (e.g., from before semantic search was enabled)
    BackfillEmbeddings,

    /// Troubleshoot current traz installation (SQLite FTS5, embedding model files, data path)
    Doctor,

    /// Interact with Cuby, the context pet
    Cuby {
        /// Subcommand for Cuby: status, ask, feed, talk, mood
        #[arg(default_value = "status")]
        subcommand: String,

        /// Additional arguments for the Cuby subcommand
        #[arg(num_args = 0..)]
        args: Vec<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_well_formed() {
        // Catches clashing flags (such as two `-n`) in every build, not only
        // when a debug build happens to parse that subcommand.
        Cli::command().debug_assert();
    }

    #[test]
    fn n_is_short_for_limit() {
        for args in [
            &["traz", "recent", "-n", "3"][..],
            &["traz", "timeline", "-n", "3"],
            &["traz", "search", "x", "-n", "3"],
            &["traz", "context", "-n", "3"],
        ] {
            let cli = Cli::try_parse_from(args).unwrap();
            let limit = match cli.command {
                Some(Commands::Recent { limit, .. })
                | Some(Commands::Timeline { limit, .. })
                | Some(Commands::Search { limit, .. })
                | Some(Commands::Context { limit, .. }) => limit,
                other => panic!("{args:?} parsed as {other:?}"),
            };
            assert_eq!(limit, 3, "{args:?}");
        }
    }
}
