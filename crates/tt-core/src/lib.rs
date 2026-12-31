//! Core layer: provider abstraction, agent loop, tools, session store, config.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Version string reported by every Tippletree frontend.
pub fn version_string() -> String {
    format!("tippletree {VERSION}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_reported() {
        assert!(version_string().starts_with("tippletree "));
    }
}
