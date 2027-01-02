pub mod app;
pub mod backend;
pub mod canvas;
pub mod core;
pub mod demo;
pub mod diagnostics;
pub mod diff_review;
pub mod errors;
pub mod export_html;
pub mod export_pdf;
pub mod fileopen;
pub mod git_panel;
pub mod i18n;
pub mod keymap;
pub mod memory;
pub mod mentions;
pub mod mock;
pub mod palette;
pub mod permissions;
pub mod prefs;
pub mod search;
pub mod snapshot;
pub mod state;
pub mod stats;
pub mod terminal;
pub mod theme;
pub mod ui;
pub mod update;
pub mod usage;
pub mod workspace;
pub mod workspaces;

use tipple_core::protocol::Hello;

pub fn banner() -> String {
    format!(
        "{} (protocol v{})",
        tipple_core::version_string(),
        Hello::current().protocol_version
    )
}

pub fn run() -> std::io::Result<()> {
    app::run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_names_protocol() {
        assert!(banner().contains("protocol v"));
    }
}
