pub mod cast;
pub mod diff;
pub mod error;
pub mod index;
pub mod ledger;
pub mod recovery;
pub mod store;

pub use cast::render_cast;
pub use diff::{diff_transcripts, DiffEntry, DiffOp, DiffOptions, TranscriptDiff, TranscriptSide};
pub use error::SessionError;
pub use index::{tokenize, IndexStats, SessionIndex};
pub use ledger::{DailyUsage, UsageLedger, UsageRecord, UsageSummary, UsageTotals};
pub use recovery::{
    detect_interrupted, repair_interrupted, InterruptedTurn, INTERRUPTED_TOOL_MESSAGE,
};
pub use store::{
    Session, SessionEvent, SessionExport, SessionInspection, SessionMeta, SessionSearchFilter,
    SessionSearchResult, SessionState, SessionStore, SessionSummary, SessionTodo,
};
