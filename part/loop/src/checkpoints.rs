use serde_json::json;
use tipple_session::{Session, SessionEvent};
use tipple_tools::checkpoint::{CheckpointError, CheckpointRecord, CheckpointStore};

pub fn undo_last(
    session: &Session,
    store: &CheckpointStore,
    count: usize,
) -> Result<Vec<CheckpointRecord>, CheckpointError> {
    let reverted = store.undo_last(session.id(), count)?;
    if !reverted.is_empty() {
        let ids: Vec<u64> = reverted.iter().map(|record| record.id).collect();
        let _ = session.append_event(&SessionEvent::custom(
            "checkpoint_revert",
            json!({"count": reverted.len(), "checkpoints": ids}),
        ));
    }
    Ok(reverted)
}

pub fn list_checkpoints(
    session: &Session,
    store: &CheckpointStore,
) -> Result<Vec<CheckpointRecord>, CheckpointError> {
    store.list_checkpoints(session.id())
}
