use std::ffi::OsStr;

use clap::builder::{PossibleValue, PossibleValuesParser, StringValueParser, TypedValueParser};
use clap::{Arg, Command, Parser, Subcommand};
use traz_core::event::{EVENT_TYPES, OWN_EVENT_TYPES};
use traz_core::note::{NOTE_PERSON, parse_note_id};
use traz_core::prompt::parse_prompt_id;
use traz_integrations::setup::Tool;
use traz_integrations::shell::Shell;

const CUBY_COMMANDS: [&str; 9] = [
    "play", "status", "ask", "feed", "talk", "mood", "pet", "sing", "dance",
];

/// How many prompts `traz prompts` lists.
pub const LISTED_PROMPTS: usize = 20;

#[derive(Parser, Debug)]
#[command(
    name = "traz",
    about = "A shared engineering context layer for AI coding tools",
    long_about = "traz is a local-first developer memory layer that captures debugging history,\n\
                  architectural decisions, and workflow traces — making that context available\n\
                  to every AI tool in your stack.\n\n\
                  No cloud. No auth. Everything stays on your machine.\n\n\
                  Run `traz` with no arguments to set up a project, or to enter interactive mode.",
    version,
    after_help = "Examples:\n  \
                  traz init\n  \
                  traz add --tool cursor --event-type bug_fix --title \"Fixed reconnect\"\n  \
                  traz boot\n  \
                  traz recent --limit 5\n  \
                  traz search \"memory leak\"\n  \
                  traz recap\n  \
                  traz context\n  \
                  traz show 42\n  \
                  traz note \"Try the new cache\"\n  \
                  traz notes\n  \
                  traz agents\n  \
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
    /// Creates the project's `.traz/` folder; in a git repository, installs hooks
    /// that record every commit, the commits a merging pull brings in (such as PRs
    /// merged on GitHub), branch switches and pushes; and connects the AI coding
    /// tools it finds (Claude Code, Codex, Antigravity, OpenCode, GitHub Copilot,
    /// Kiro, Warp, and Grok Build, which was called Cursor) to traz, asking first.
    /// Safe to run again: it repairs what is missing and leaves the rest.
    ///
    /// In a folder of a git repository, it sets up the whole repository, whose
    /// memory the git hooks use. Without a terminal (a script or an AI agent),
    /// it asks nothing, and connects no AI tools unless --yes is given.
    Init {
        /// Install the git hooks (the default; kept for older scripts)
        #[arg(long, default_value_t = false, hide = true)]
        hook: bool,

        /// Do not install git hooks
        #[arg(long, default_value_t = false, conflicts_with = "hook")]
        no_hooks: bool,

        /// Set up only these AI tools (comma-separated: claude, codex,
        /// grok, agy, opencode, copilot, kiro, warp, or gemini for Gemini
        /// CLI on a paid plan) instead of the ones found
        #[arg(long, value_name = "LIST")]
        tools: Option<String>,

        /// Do not set up any AI tools
        #[arg(long, default_value_t = false, conflicts_with = "tools")]
        no_tools: bool,

        /// Set up the AI tools, and bring back a lost memory, without asking
        #[arg(short, long, default_value_t = false)]
        yes: bool,

        /// Initialize with semantic search embeddings (fastembed model)
        #[arg(long, default_value_t = false)]
        with_embeddings: bool,

        /// Give this folder a memory of its own, though it is part of a repository
        ///
        /// The git hooks go on to use the memory of the whole repository.
        #[arg(long)]
        here: bool,
    },

    /// Show what an AI agent should know before it starts
    ///
    /// Whether your files are behind the remote branch, which coding agents are
    /// at work in this project, where the work stopped, what was done last, and
    /// how many internal notes are open. AI tools get the same from `traz_boot`.
    /// It only reads: it never fetches or pulls.
    Boot {
        /// Maximum token budget (what to check first is always shown)
        #[arg(long, default_value_t = traz_integrations::boot::MAX_TOKENS)]
        budget: usize,
    },

    /// Show recent engineering events (newest first)
    Recent {
        /// Maximum number of events to display
        #[arg(short, long, short_alias = 'n', default_value_t = 10)]
        limit: u32,

        /// Filter by tool
        #[arg(long)]
        tool: Option<String>,

        /// Filter by subagent
        #[arg(long)]
        agent_id: Option<String>,

        /// Filter by event type
        #[arg(long = "type", value_parser = stored_type(), hide_possible_values = true)]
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

        /// Filter by tool
        #[arg(long)]
        tool: Option<String>,

        /// Filter by subagent
        #[arg(long)]
        agent_id: Option<String>,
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

        /// Filter by subagent
        #[arg(long)]
        agent_id: Option<String>,

        /// Filter by event type
        #[arg(long = "type", value_parser = stored_type(), hide_possible_values = true)]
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
        #[arg(long, value_parser = Suggested::from(EVENT_TYPES), hide_possible_values = true)]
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

        /// Subagent of the tool that did the work
        #[arg(long)]
        agent_id: Option<String>,

        /// ID of the earlier event that this one replaces
        #[arg(long, value_name = "ID")]
        supersedes: Option<i64>,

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
        #[arg(
            long = "type",
            default_value = "decision",
            value_parser = Suggested::from(EVENT_TYPES),
            hide_possible_values = true
        )]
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
    ///
    /// Every day, a safety copy of a project's memory also goes to your user
    /// data folder, for when the project's `.traz` folder gets deleted. --list
    /// shows those too, and `traz init` brings the latest one back.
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

    /// Remove secrets that are still in the files of the memory
    ///
    /// traz hides secrets (keys, tokens, passwords) before it stores anything.
    /// What was stored before traz knew a kind of secret is only hidden when it
    /// is shown. This removes it from the database, its backups and its safety
    /// copies. Nothing else changes.
    ///
    /// Shows what holds secrets and asks before removing them, unless --yes is
    /// given. Without a terminal (a script or an AI agent), --yes is required.
    /// It cannot be undone, and no backup is taken, because a backup would hold
    /// the secrets again. Change them where they are used, too: AI tools may
    /// have read them.
    Scrub {
        /// Remove a text of your own, too: traz asks for it, and does not show it
        ///
        /// For a password or a name that nothing marks as a secret. It is
        /// replaced everywhere, exactly as you type it. A script can pipe in one
        /// or more, each on a line of its own.
        #[arg(long)]
        secret: bool,

        /// Show what holds secrets, and change nothing
        #[arg(long, conflicts_with = "yes")]
        dry_run: bool,

        /// Remove them without asking for confirmation
        #[arg(short, long)]
        yes: bool,

        /// To say what is wrong if somebody types the secret here.
        #[arg(hide = true)]
        typed: Vec<String>,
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

    /// Write an internal note: an idea, a to-do, something to remember
    ///
    /// Internal notes are kept apart from the timeline, and you and your AI
    /// agents can both read them. The first line is the note's title.
    ///
    /// Without any text, it opens an editor, or reads the note from a pipe:
    /// `git diff --stat | traz note`.
    Note {
        /// The note
        #[arg(value_name = "TEXT")]
        words: Vec<String>,

        /// Text below the title (`-` reads it from a pipe)
        #[arg(long, allow_hyphen_values = true)]
        text: Option<String>,

        /// Keep the note at the top of the list
        #[arg(long)]
        pin: bool,

        /// The AI agent that writes the note (it is yours without this)
        #[arg(long, default_value = NOTE_PERSON, hide_default_value = true)]
        tool: String,
    },

    /// Open the internal notes, or list, search and change them
    ///
    /// Without a command, it opens the notes page of the terminal UI. Where
    /// the output is not a terminal, it lists the open notes instead.
    Notes {
        #[command(subcommand)]
        command: Option<NotesCommand>,
    },

    /// List the prompts you gave Claude Code, or search and delete them
    ///
    /// traz saves them only after `traz prompts on`: each with the start of the
    /// reply, the branch, and the files that Claude Code changed. They are kept
    /// apart from the timeline.
    Prompts {
        #[command(subcommand)]
        command: Option<PromptsCommand>,
    },

    /// See what the coding agents on this computer are doing
    ///
    /// Shows every chat with Claude Code, Codex, Grok Build and others: whether it
    /// is running, waiting for you, completed, failed or stale, and its task,
    /// folder and process. `traz setup` adds the hooks for this.
    ///
    /// Without a command, it opens the agents page of the terminal UI. Where
    /// the output is not a terminal, it lists them instead.
    Agents {
        #[command(subcommand)]
        command: Option<AgentsCommand>,
    },

    /// Show full details of a specific event, an internal note or a saved prompt
    Show {
        /// Event ID, such as 42, an internal note's, such as n3, or a prompt's,
        /// such as p12
        #[arg(value_parser = shown)]
        id: Shown,

        /// Output as raw JSON
        #[arg(long, default_value_t = false)]
        json: bool,
    },

    /// Show the full code diff for a specific event
    Diff {
        /// Event ID to view the diff for
        id: i64,

        /// Only this file or folder. The end of a path is enough: main.rs
        file: Option<String>,
    },

    /// Generate a context summary for AI agents (markdown)
    Context {
        /// Optional semantic query to fetch only context relevant to your current task
        #[arg(short, long)]
        query: Option<String>,

        /// Number of recent events to include
        #[arg(short, long, short_alias = 'n', default_value_t = 10)]
        limit: u32,

        /// Filter by tool
        #[arg(long)]
        tool: Option<String>,

        /// Filter by subagent
        #[arg(long)]
        agent_id: Option<String>,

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
        /// Port to listen on, instead of `api_port` in config.toml or `$TRAZ_PORT`
        /// (4000 if nothing is set)
        #[arg(short, long)]
        port: Option<u16>,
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

    /// Connect one AI tool to traz, or show how where traz cannot do it
    Setup {
        /// The tool. An older name works, too, such as cursor for grok. For git
        /// and shell, traz only shows how
        #[arg(value_parser = tool_to_set_up())]
        tool: String,
    },

    /// Handle agent lifecycle hooks for automated context injection and observation capture
    Hook {
        /// Agent platform name (e.g., claude, cursor, gemini)
        platform: String,

        /// Lifecycle hook event type (e.g., session-init, context, observation, file-edit, summarize)
        event: String,
    },

    /// Print the code with which a shell tells traz about coding agents
    ///
    /// It is for the file that the shell reads when it starts: `traz setup
    /// shell` shows the line for each shell.
    ShellHook {
        /// The shell that you use
        #[arg(value_parser = shell(), ignore_case = true)]
        shell: Shell,
    },

    /// Let the Tab key complete traz's commands and options in your shell
    ///
    /// Prints the code for that. Without a shell, it shows the line to add to
    /// the file that each shell reads when it starts.
    #[command(alias = "completion")]
    Completions {
        /// The shell that you use
        #[arg(value_parser = shell(), ignore_case = true)]
        shell: Option<Shell>,
    },

    /// Generate embeddings for events that are missing them (e.g., from before semantic search was enabled)
    BackfillEmbeddings,

    /// Troubleshoot current traz installation (SQLite FTS5, embedding model files, data path)
    Doctor,

    /// Interact with Cuby, the context pet
    Cuby {
        /// Subcommand for Cuby: play (opens its room), status, ask, feed, talk, mood, pet, sing, dance
        #[arg(
            default_value = "status",
            value_parser = Suggested::from(CUBY_COMMANDS),
            hide_possible_values = true
        )]
        subcommand: String,

        /// Additional arguments for the Cuby subcommand
        #[arg(num_args = 0..)]
        args: Vec<String>,
    },
}

/// What to do with the internal notes.
#[derive(Subcommand, Debug)]
pub enum NotesCommand {
    /// List the open notes
    List {
        /// List the notes that are done instead
        #[arg(long, group = "which")]
        done: bool,

        /// List the recently deleted notes instead
        #[arg(long, group = "which")]
        deleted: bool,

        /// List the open, done and recently deleted notes
        #[arg(long, group = "which")]
        all: bool,

        /// Output as raw JSON
        #[arg(long)]
        json: bool,
    },

    /// Find the open and done notes that contain all of the given words
    Search {
        /// The words, in any order
        #[arg(required = true)]
        words: Vec<String>,

        /// Output as raw JSON
        #[arg(long)]
        json: bool,
    },

    /// Show a whole note
    Show {
        /// The note, such as n3
        #[arg(value_name = "NOTE", value_parser = note_id)]
        id: i64,

        /// Output as raw JSON
        #[arg(long)]
        json: bool,
    },

    /// Change a note
    ///
    /// Without an option, it opens the note in an editor.
    Edit {
        /// The note, such as n3
        #[arg(value_name = "NOTE", value_parser = note_id)]
        id: i64,

        /// Replace the title
        #[arg(long, allow_hyphen_values = true)]
        title: Option<String>,

        /// Replace the text below the title (`-` reads it from a pipe)
        #[arg(long, allow_hyphen_values = true, conflicts_with = "append")]
        text: Option<String>,

        /// Add this below the text (`-` reads it from a pipe)
        #[arg(long, allow_hyphen_values = true)]
        append: Option<String>,

        /// The AI agent that changes the note (it is you without this)
        #[arg(long, default_value = NOTE_PERSON, hide_default_value = true)]
        tool: String,
    },

    /// Mark notes as done
    Done {
        /// The notes, such as n3 n5
        #[arg(value_name = "NOTE", required = true, value_parser = note_id)]
        ids: Vec<i64>,
    },

    /// Mark notes that are done as open again
    Open {
        /// The notes, such as n3 n5
        #[arg(value_name = "NOTE", required = true, value_parser = note_id)]
        ids: Vec<i64>,
    },

    /// Keep notes at the top of the list
    Pin {
        /// The notes, such as n3 n5
        #[arg(value_name = "NOTE", required = true, value_parser = note_id)]
        ids: Vec<i64>,
    },

    /// Stop keeping notes at the top of the list
    Unpin {
        /// The notes, such as n3 n5
        #[arg(value_name = "NOTE", required = true, value_parser = note_id)]
        ids: Vec<i64>,
    },

    /// Delete notes; `traz notes restore` can bring them back for 30 days
    Delete {
        /// The notes, such as n3 n5
        #[arg(value_name = "NOTE", required = true, value_parser = note_id)]
        ids: Vec<i64>,

        /// Delete them for good, after asking
        #[arg(long)]
        forever: bool,

        /// With --forever, delete without asking for confirmation
        #[arg(short, long, requires = "forever")]
        yes: bool,
    },

    /// Bring deleted notes back
    Restore {
        /// The notes, such as n3 n5
        #[arg(value_name = "NOTE", required = true, value_parser = note_id)]
        ids: Vec<i64>,
    },
}

/// What to do with the saved prompts.
#[derive(Subcommand, Debug)]
pub enum PromptsCommand {
    /// List the latest prompts
    List {
        /// How many to list
        #[arg(short = 'n', long, default_value_t = LISTED_PROMPTS)]
        limit: usize,

        /// Output as raw JSON
        #[arg(long)]
        json: bool,
    },

    /// Find the prompts that contain all of the given words
    ///
    /// Looks at the prompt, the reply, the branch and the names of the files.
    Search {
        /// The words, in any order
        #[arg(required = true)]
        words: Vec<String>,

        /// How many to list
        #[arg(short = 'n', long, default_value_t = LISTED_PROMPTS)]
        limit: usize,

        /// Output as raw JSON
        #[arg(long)]
        json: bool,
    },

    /// Show a whole prompt, and what came of it
    Show {
        /// The prompt, such as p12
        #[arg(value_name = "PROMPT", value_parser = prompt_id)]
        id: i64,

        /// Output as raw JSON
        #[arg(long)]
        json: bool,
    },

    /// Save every prompt you give Claude Code from now on
    On,

    /// Do not save prompts any more. The saved ones stay
    Off,

    /// Delete prompts for good, after asking
    Delete {
        /// The prompts, such as p12 p13
        #[arg(value_name = "PROMPT", required_unless_present = "all", value_parser = prompt_id)]
        ids: Vec<i64>,

        /// Delete all of them
        #[arg(long, conflicts_with = "ids")]
        all: bool,

        /// Delete without asking for confirmation
        #[arg(short, long)]
        yes: bool,
    },
}

/// What to do with the coding agents.
#[derive(Subcommand, Debug)]
pub enum AgentsCommand {
    /// List the open chats, and those that were closed in the last 24 hours
    List {
        /// Those that were closed earlier, too (traz keeps them for a week)
        #[arg(long)]
        all: bool,

        /// Output as raw JSON
        #[arg(long)]
        json: bool,
    },

    /// Remove the agents whose task is over: completed, failed, stopped or stale
    ///
    /// One whose chat is still open comes back with its next task.
    Clear,

    /// Keep what the coding agents are doing (this is on from the start)
    On,

    /// Do not keep it any more, in any project, and forget what is there
    Off,
}

/// The shells that traz has code for.
fn shell() -> impl TypedValueParser<Value = Shell> {
    let names = Shell::ALL.map(|shell| match shell {
        Shell::PowerShell => PossibleValue::new(shell.name()).alias("pwsh"),
        _ => PossibleValue::new(shell.name()),
    });
    PossibleValuesParser::new(names)
        .try_map(|name| Shell::from_name(&name).ok_or("traz does not know this shell"))
}

/// Takes any text, and has some that the Tab key offers.
#[derive(Clone)]
struct Suggested(Vec<&'static str>);

impl<const N: usize> From<[&'static str; N]> for Suggested {
    fn from(texts: [&'static str; N]) -> Self {
        Self(texts.to_vec())
    }
}

impl TypedValueParser for Suggested {
    type Value = String;

    fn parse_ref(
        &self,
        command: &Command,
        arg: Option<&Arg>,
        value: &OsStr,
    ) -> Result<String, clap::Error> {
        StringValueParser::new().parse_ref(command, arg, value)
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(self.0.iter().copied().map(PossibleValue::new)))
    }
}

/// The type of an event that is already there.
fn stored_type() -> Suggested {
    Suggested([&EVENT_TYPES[..], &OWN_EVENT_TYPES].concat())
}

/// What `traz setup` takes.
fn tool_to_set_up() -> Suggested {
    let tools = Tool::ALL.map(Tool::command_name);
    Suggested([&tools[..], &["aider", "git", "shell"]].concat())
}

/// What `traz show` is to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    Event(i64),
    Note(i64),
    Prompt(i64),
}

fn shown(text: &str) -> Result<Shown, String> {
    if let Ok(id) = text.parse() {
        return Ok(Shown::Event(id));
    }
    let note = parse_note_id(text).map(Shown::Note);
    note.or_else(|| parse_prompt_id(text).map(Shown::Prompt))
        .ok_or_else(|| {
            "expected the number of an event, such as 42, of an internal note, such as n3, or \
             of a saved prompt, such as p12"
                .to_owned()
        })
}

fn prompt_id(text: &str) -> Result<i64, String> {
    parse_prompt_id(text).ok_or_else(|| "expected a prompt's number, such as p12".to_owned())
}

fn note_id(text: &str) -> Result<i64, String> {
    parse_note_id(text).ok_or_else(|| "expected a note's number, such as n3".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    fn parse(args: &[&str]) -> Result<Commands, String> {
        Cli::try_parse_from(std::iter::once("traz").chain(args.iter().copied()))
            .map(|cli| cli.command.expect("a command"))
            .map_err(|e| e.to_string())
    }

    #[test]
    fn a_shell_is_named_as_people_write_it() {
        for command in ["completions", "completion", "shell-hook"] {
            for (name, expected) in [
                ("zsh", Some(Shell::Zsh)),
                ("Bash", Some(Shell::Bash)),
                ("powershell", Some(Shell::PowerShell)),
                ("PWSH", Some(Shell::PowerShell)),
                ("tcsh", None),
            ] {
                let shell = match parse(&[command, name]) {
                    Ok(Commands::Completions { shell }) => shell,
                    Ok(Commands::ShellHook { shell }) => Some(shell),
                    Ok(other) => panic!("{other:?}"),
                    Err(e) => {
                        assert!(e.contains("zsh, bash, fish, powershell"), "{e}");
                        None
                    }
                };
                assert_eq!(shell, expected, "{command} {name}");
            }
        }
        let all = parse(&["completions"]).unwrap();
        assert!(matches!(all, Commands::Completions { shell: None }));
    }

    #[test]
    fn what_the_tab_key_offers_is_not_all_that_is_allowed() {
        let Commands::Recent { event_type, .. } = parse(&["recent", "--type", "idea"]).unwrap()
        else {
            panic!();
        };
        assert_eq!(event_type.as_deref(), Some("idea"));
        for name in ["cursor", "vscode", "emacs"] {
            let Commands::Setup { tool } = parse(&["setup", name]).unwrap() else {
                panic!();
            };
            assert_eq!(tool, name);
        }
        assert!(parse(&["log", "--type", "idea", "Use fewer words"]).is_ok());
        assert!(parse(&["cuby", "jump"]).is_ok());
        // Each one that is offered does something.
        let names = tool_to_set_up().0;
        assert!(names.contains(&"grok") && names.contains(&"shell"));
    }

    #[test]
    fn a_note_needs_no_quotes() {
        for args in [
            &["note", "buy", "milk", "--pin"][..],
            &["note", "--pin", "buy milk"],
        ] {
            let Commands::Note {
                words,
                text,
                pin,
                tool,
            } = parse(args).unwrap()
            else {
                panic!("{args:?}");
            };
            assert_eq!(words.join(" "), "buy milk");
            assert_eq!((text, pin, tool.as_str()), (None, true, "user"));
        }
        // A list as text starts with a hyphen.
        let Ok(Commands::Note { text, .. }) = parse(&["note", "List", "--text", "- a\n- b"]) else {
            panic!();
        };
        assert_eq!(text.as_deref(), Some("- a\n- b"));
        // A mistyped option is an error, not part of the note.
        let err = parse(&["note", "buy", "milk", "--pinn"]).unwrap_err();
        assert!(err.contains("--pinn"), "{err}");
    }

    #[test]
    fn prompts_are_deleted_by_number_or_all_at_once() {
        for (args, expected) in [
            (
                &["prompts", "delete", "p12", "3"][..],
                Some((vec![12, 3], false)),
            ),
            (&["prompts", "delete", "--all"], Some((vec![], true))),
            (&["prompts", "delete"], None),
            (&["prompts", "delete", "n3"], None),
            (&["prompts", "delete", "p1", "--all"], None),
        ] {
            let parsed = match parse(args) {
                Ok(Commands::Prompts {
                    command: Some(PromptsCommand::Delete { ids, all, .. }),
                }) => Some((ids, all)),
                Ok(other) => panic!("{other:?}"),
                Err(_) => None,
            };
            assert_eq!(parsed, expected, "{args:?}");
        }
    }

    #[test]
    fn notes_and_events_are_told_apart() {
        let id = |arg| match parse(&["show", arg]) {
            Ok(Commands::Show { id, .. }) => Ok(id),
            Ok(other) => panic!("{other:?}"),
            Err(e) => Err(e),
        };
        assert_eq!(id("3"), Ok(Shown::Event(3)));
        assert_eq!(id("n3"), Ok(Shown::Note(3)));
        assert_eq!(id("N3"), Ok(Shown::Note(3)));
        assert_eq!(id("p12"), Ok(Shown::Prompt(12)));
        let err = id("abc").unwrap_err();
        assert!(err.contains("such as n3"), "{err}");

        // Where only a note can be meant, a plain number will do.
        let Ok(Commands::Notes {
            command: Some(NotesCommand::Done { ids }),
        }) = parse(&["notes", "done", "n3", "5"])
        else {
            panic!();
        };
        assert_eq!(ids, [3, 5]);
        for args in [
            &["notes", "done"][..],
            &["notes", "done", "x"],
            &["notes", "list", "--done", "--all"],
            &["notes", "edit", "n1", "--text", "a", "--append", "b"],
            &["notes", "delete", "n1", "--yes"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn the_command_line_is_well_formed() {
        // Catches clashing flags (such as two `-n`) in every build, not only
        // when a debug build happens to parse that subcommand.
        Cli::command().debug_assert();
    }

    #[test]
    fn serve_takes_the_port_of_the_settings_unless_one_is_given() {
        for (args, given) in [
            (&["traz", "serve"][..], None),
            (&["traz", "serve", "--port", "7474"], Some(7474)),
            (&["traz", "serve", "-p", "7474"], Some(7474)),
        ] {
            let Some(Commands::Serve { port }) = Cli::try_parse_from(args).unwrap().command else {
                panic!("{args:?}");
            };
            assert_eq!(port, given, "{args:?}");
        }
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
