mod backup;
#[cfg(test)]
mod backup_tests;
mod database;
mod health;
mod live;
mod queries;
mod safety;
mod scrub;
#[cfg(test)]
mod scrub_tests;

pub use backup::{Backup, BackupError, BackupKind, BackupSummary, RestoreOutcome};
pub use database::Db;
pub use health::MEMORY_FORMAT;
pub use live::LiveStore;
pub use queries::compress::{
    CompressError, CompressOutcome, CompressPreview, DEFAULT_COMPRESS_DAYS, MAX_COMPRESS_DAYS,
    MAX_COMPRESS_SUMMARY, check_compress_summary,
};
pub use queries::helpers::MAX_FIELD_LEN;
pub use queries::notes::{
    NOTE_TRASH_DAYS, NoteChange, NoteCounts, NoteError, SavedNote, note_time_left,
};
pub use queries::prompts::{NewPrompt, PromptAnswer};
pub use queries::read::{Found, Headline, SearchFilters};
pub use queries::rewind::{
    RewindError, RewindOutcome, RewindPreview, RewindScope, describe_branch,
};
pub use queries::rollback::{RollbackError, RollbackOutcome, RollbackPreview};
pub use queries::rollup::{
    RollupError, RollupOutcome, RollupPreview, RollupScope, check_rollup_summary,
};
pub use queries::vectors::{ADDED_BY_A_SEARCH, Embedded};
pub use safety::{LostMemory, lost_memory};
pub use scrub::{CopyResult, Finding, Item, Scrubbed, ScrubbedCopies};
