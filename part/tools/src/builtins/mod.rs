pub mod edit;
pub mod glob;
pub mod grep;
pub mod read;
pub mod shell;
pub mod write;

use std::sync::Arc;

use crate::registry::Tool;

pub fn all_builtin_tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(shell::ShellTool),
        Arc::new(read::ReadTool),
        Arc::new(write::WriteTool),
        Arc::new(edit::EditTool),
        Arc::new(glob::GlobTool),
        Arc::new(grep::GrepTool),
    ]
}
