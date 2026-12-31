pub const DEFAULT_CHANNEL: &str = "stable";

pub fn current_version() -> &'static str {
    tipple_core::VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_version_matches_core() {
        assert_eq!(current_version(), tipple_core::VERSION);
    }
}
