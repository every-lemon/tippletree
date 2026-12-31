//! Self-update support for the Tippletree binary.

/// Channel the updater follows by default.
pub const DEFAULT_CHANNEL: &str = "stable";

/// Current build version the updater compares against.
pub fn current_version() -> &'static str {
    tt_core::VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_version_matches_core() {
        assert_eq!(current_version(), tt_core::VERSION);
    }
}
