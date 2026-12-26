pub mod config;
pub mod diff;
pub mod errors;
pub mod event;
pub mod live;
pub mod note;
pub mod prompt;
pub mod redact;
pub mod terminal;
pub mod tokenopt;
pub mod tui_settings;

pub use config::TrazConfig;
pub use errors::TrazError;
pub use event::{Event, EventOwner};
pub use live::{
    Doing, LiveAgent, LiveNews, LiveProcess, LiveReport, LiveStatus, OwnWord, short_span,
};
pub use note::{Note, NoteState, NoteText, NoteTextError};
pub use prompt::Prompt;
pub use tokenopt::{
    OutputFormat, TokenBudget, build_optimized_context, deduplicate_events, estimate_tokens,
    format_event_dense, summarize_diff,
};
pub use tui_settings::{TuiSetting, TuiSettings, TuiTheme};
