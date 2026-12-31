//! Wire protocol shared between the core engine and frontends.

use tt_core::VERSION;

/// Protocol revision spoken by this build.
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hello {
    pub protocol_version: u32,
    pub core_version: &'static str,
}

impl Hello {
    pub fn current() -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION,
            core_version: VERSION,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_carries_current_versions() {
        let hello = Hello::current();
        assert_eq!(hello.protocol_version, PROTOCOL_VERSION);
        assert_eq!(hello.core_version, tt_core::VERSION);
    }
}
