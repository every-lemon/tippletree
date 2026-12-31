
use tt_protocol::Hello;

pub fn banner() -> String {
    format!(
        "{} (protocol v{})",
        tt_core::version_string(),
        Hello::current().protocol_version
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn banner_names_protocol() {
        assert!(banner().contains("protocol v"));
    }
}
