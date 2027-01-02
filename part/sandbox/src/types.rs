use serde::{Deserialize, Serialize};
use tipple_config::Permission;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

impl Decision {
    pub fn from_permission(permission: Permission) -> Self {
        match permission {
            Permission::Allow => Self::Allow,
            Permission::Ask => Self::Ask,
            Permission::Deny => Self::Deny,
        }
    }

    pub fn is_allow(&self) -> bool {
        matches!(self, Self::Allow)
    }

    pub(crate) fn priority(&self) -> u8 {
        match self {
            Self::Deny => 2,
            Self::Ask => 1,
            Self::Allow => 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub tool: String,
    pub pattern: String,
    pub decision: Decision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathMode {
    Read,
    Write,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResourceLimits {
    pub cpu_seconds: Option<u64>,
    pub address_space_bytes: Option<u64>,
    pub open_files: Option<u64>,
}

impl ResourceLimits {
    pub fn is_empty(&self) -> bool {
        self.cpu_seconds.is_none()
            && self.address_space_bytes.is_none()
            && self.open_files.is_none()
    }

    pub fn cpu_seconds(mut self, seconds: u64) -> Self {
        self.cpu_seconds = Some(seconds);
        self
    }

    pub fn address_space_bytes(mut self, bytes: u64) -> Self {
        self.address_space_bytes = Some(bytes);
        self
    }

    pub fn open_files(mut self, files: u64) -> Self {
        self.open_files = Some(files);
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebPolicy {
    pub allowed_hosts: Option<Vec<String>>,
    pub denied_hosts: Vec<String>,
    pub allow_private: bool,
}

impl WebPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allow_hosts(mut self, hosts: Vec<String>) -> Self {
        self.allowed_hosts = Some(
            hosts
                .into_iter()
                .map(|host| host.to_ascii_lowercase())
                .collect(),
        );
        self
    }

    pub fn deny_host(mut self, host: impl Into<String>) -> Self {
        self.denied_hosts.push(host.into().to_ascii_lowercase());
        self
    }

    pub fn allow_private(mut self, allow: bool) -> Self {
        self.allow_private = allow;
        self
    }

    pub fn check_url(&self, raw_url: &str) -> Result<(), crate::error::SandboxError> {
        let url = raw_url.trim();
        let cleaned: String = url
            .chars()
            .filter(|character| !matches!(character, '\t' | '\n' | '\r'))
            .collect();
        let url = cleaned.as_str();
        let (scheme, rest) = url.split_once("://").ok_or_else(|| {
            crate::error::SandboxError::InvalidPath("missing url scheme".to_string())
        })?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return Err(crate::error::SandboxError::Network(format!(
                "scheme {scheme} is not allowed"
            )));
        }
        let authority = rest
            .split(['/', '\\', '?', '#'])
            .next()
            .unwrap_or("")
            .rsplit('@')
            .next()
            .unwrap_or("");
        let host_port = authority;
        let host = if host_port.starts_with('[') {
            host_port
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
        } else {
            host_port.split(':').next().unwrap_or("")
        };
        let host = canonical_host(&host.trim_end_matches('.').to_ascii_lowercase());
        if host.is_empty() {
            return Err(crate::error::SandboxError::Network(
                "missing host".to_string(),
            ));
        }
        if self.denied_hosts.iter().any(|denied| denied == &host) {
            return Err(crate::error::SandboxError::Network(format!(
                "host {host} is denied"
            )));
        }
        if let Some(allowed) = &self.allowed_hosts {
            if !allowed.iter().any(|allowed| allowed == &host) {
                return Err(crate::error::SandboxError::Network(format!(
                    "host {host} is not in the allowlist"
                )));
            }
        }
        if !self.allow_private && is_private_host(&host) {
            return Err(crate::error::SandboxError::Network(format!(
                "host {host} is a local or private address"
            )));
        }
        Ok(())
    }
}

fn is_private_ipv4(ipv4: std::net::Ipv4Addr) -> bool {
    ipv4.is_loopback()
        || ipv4.is_private()
        || ipv4.is_link_local()
        || ipv4.is_unspecified()
        || ipv4.is_multicast()
        || ipv4.is_broadcast()
}

fn canonical_host(host: &str) -> String {
    match parse_whatwg_ipv4(host) {
        Some(ipv4) => ipv4.to_string(),
        None => host.to_string(),
    }
}

fn ends_in_number(host: &str) -> bool {
    if host.contains(':') {
        return false;
    }
    let mut parts: Vec<&str> = host.split('.').collect();
    if parts.last() == Some(&"") {
        if parts.len() > 1 {
            parts.pop();
        } else {
            return false;
        }
    }
    let Some(last) = parts.last() else {
        return false;
    };
    !last.is_empty() && last.chars().all(|character| character.is_ascii_digit())
}

fn parse_whatwg_ipv4(host: &str) -> Option<std::net::Ipv4Addr> {
    let mut parts: Vec<&str> = host.split('.').collect();
    if parts.last() == Some(&"") {
        if parts.len() > 1 {
            parts.pop();
        } else {
            return None;
        }
    }
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut numbers = Vec::with_capacity(parts.len());
    for part in parts {
        if part.is_empty() {
            return None;
        }
        let (radix, digits) =
            if let Some(rest) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
                (16, if rest.is_empty() { "0" } else { rest })
            } else if part.len() > 1 && part.starts_with('0') {
                (8, &part[1..])
            } else {
                (10, part)
            };
        let value = u32::from_str_radix(digits, radix).ok()?;
        numbers.push(value);
    }
    let last = numbers.pop()?;
    if numbers.iter().any(|number| *number > 255) {
        return None;
    }
    let limit = 1u64 << (8 * (4 - numbers.len()));
    if u64::from(last) >= limit {
        return None;
    }
    let mut value = u64::from(last);
    for (index, number) in numbers.iter().enumerate() {
        value += u64::from(*number) * (1u64 << (8 * (3 - index)));
    }
    Some(std::net::Ipv4Addr::from(value as u32))
}

fn is_private_host(host: &str) -> bool {
    if host == "localhost"
        || host.ends_with(".localhost")
        || host == "metadata.google.internal"
        || host.ends_with(".local")
    {
        return true;
    }
    if let Ok(ipv4) = host.parse::<std::net::Ipv4Addr>() {
        return is_private_ipv4(ipv4);
    }
    if let Some(ipv4) = parse_whatwg_ipv4(host) {
        return is_private_ipv4(ipv4);
    }
    if ends_in_number(host) {
        return true;
    }
    if let Ok(ipv6) = host.parse::<std::net::Ipv6Addr>() {
        if let Some(ipv4) = ipv6.to_ipv4() {
            if is_private_ipv4(ipv4) {
                return true;
            }
        }
        return ipv6.is_loopback()
            || ipv6.is_unspecified()
            || ipv6.is_multicast()
            || (ipv6.segments()[0] & 0xfe00) == 0xfc00
            || (ipv6.segments()[0] & 0xffc0) == 0xfe80;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SandboxError;

    #[test]
    fn web_policy_parses_hosts_and_schemes() {
        let policy = WebPolicy::new();
        assert!(policy.check_url("https://example.com").is_ok());
        assert!(policy.check_url("HTTPS://Example.COM./path").is_ok());
        assert!(policy.check_url("https://example.com:8443/x?y=1").is_ok());
        assert!(policy.check_url("https://user:pass@example.com/x").is_ok());
        assert!(policy.check_url("http://8.8.8.8").is_ok());
        assert!(policy.check_url("http://[2001:4860:4860::8888]/").is_ok());
        assert!(matches!(
            policy.check_url("example.com"),
            Err(SandboxError::InvalidPath(_))
        ));
        assert!(matches!(
            policy.check_url("ftp://example.com"),
            Err(SandboxError::Network(_))
        ));
        assert!(matches!(
            policy.check_url("https://"),
            Err(SandboxError::Network(_))
        ));
    }

    #[test]
    fn web_policy_matches_url_standard_normalization() {
        let policy = WebPolicy::new();
        assert!(matches!(
            policy.check_url("http://127.0.0.1\\@example.com/"),
            Err(SandboxError::Network(_))
        ));
        assert!(matches!(
            policy.check_url("http://127.0.0.1\t/"),
            Err(SandboxError::Network(_))
        ));
        assert!(matches!(
            policy.check_url("http://example.com\t@127.0.0.1/"),
            Err(SandboxError::Network(_))
        ));
        assert!(policy.check_url("https://example.com\\path").is_ok());
        assert!(policy.check_url("http://[::1]/").is_err());
    }

    #[test]
    fn web_policy_enforces_allow_and_deny_lists() {
        let policy = WebPolicy::new()
            .allow_hosts(vec!["Example.COM".to_string()])
            .deny_host("blocked.example.com");
        assert!(policy.check_url("https://example.com/a").is_ok());
        assert!(matches!(
            policy.check_url("https://other.com"),
            Err(SandboxError::Network(_))
        ));
        let denied = WebPolicy::new()
            .allow_hosts(vec!["blocked.example.com".to_string()])
            .deny_host("BLOCKED.example.com");
        assert!(matches!(
            denied.check_url("https://blocked.example.com"),
            Err(SandboxError::Network(_))
        ));
    }

    #[test]
    fn web_policy_blocks_private_hosts_unless_allowed() {
        let policy = WebPolicy::new();
        for url in [
            "http://localhost",
            "http://foo.localhost",
            "http://metadata.google.internal",
            "http://printer.local",
            "http://127.0.0.1",
            "http://10.1.2.3",
            "http://172.16.0.1",
            "http://192.168.1.10",
            "http://169.254.1.1",
            "http://0.0.0.0",
            "http://224.0.0.1",
            "http://255.255.255.255",
            "http://[::1]:8080",
            "http://[fc00::1]",
            "http://[fe80::1]",
            "http://[::ffff:127.0.0.1]:8080",
            "http://[::ffff:10.0.0.1]",
            "http://[::ffff:169.254.169.254]",
            "http://[::127.0.0.1]",
        ] {
            assert!(
                matches!(policy.check_url(url), Err(SandboxError::Network(_))),
                "{url}"
            );
        }
        assert!(policy.check_url("http://[::ffff:93.184.216.34]").is_ok());
        let permissive = WebPolicy::new().allow_private(true);
        assert!(permissive.check_url("http://localhost").is_ok());
        assert!(permissive.check_url("http://127.0.0.1").is_ok());
        assert!(permissive.check_url("http://192.168.1.10").is_ok());
    }

    #[test]
    fn web_policy_blocks_non_dotted_ipv4_host_forms() {
        let policy = WebPolicy::new();
        for url in [
            "http://2130706433/",
            "http://0x7f000001/",
            "http://0x7f.0.0.1/",
            "http://0177.0.0.1/",
            "http://127.1/",
            "http://127.0.1/",
            "http://2852039166/",
            "http://10.1/",
            "http://0/",
        ] {
            assert!(
                matches!(policy.check_url(url), Err(SandboxError::Network(_))),
                "{url}"
            );
        }
        assert!(policy.check_url("http://134744072/").is_ok());
        assert!(policy.check_url("http://0x08080808/").is_ok());
        let denied = WebPolicy::new().deny_host("10.0.0.1");
        assert!(matches!(
            denied.check_url("http://167772161/"),
            Err(SandboxError::Network(_))
        ));
        let permissive = WebPolicy::new().allow_private(true);
        assert!(permissive.check_url("http://2130706433/").is_ok());
    }

    #[test]
    fn decisions_map_permissions_and_prioritize_deny() {
        assert_eq!(
            Decision::from_permission(Permission::Allow),
            Decision::Allow
        );
        assert_eq!(Decision::from_permission(Permission::Ask), Decision::Ask);
        assert_eq!(Decision::from_permission(Permission::Deny), Decision::Deny);
        assert!(Decision::Allow.is_allow());
        assert!(!Decision::Ask.is_allow());
        assert!(!Decision::Deny.is_allow());
        assert!(Decision::Deny.priority() > Decision::Ask.priority());
        assert!(Decision::Ask.priority() > Decision::Allow.priority());
    }

    #[test]
    fn resource_limits_report_empty_until_set() {
        assert!(ResourceLimits::default().is_empty());
        assert!(!ResourceLimits::default().open_files(10).is_empty());
        assert!(!ResourceLimits::default().cpu_seconds(1).is_empty());
        assert!(!ResourceLimits::default().address_space_bytes(1).is_empty());
    }

    #[test]
    fn sandbox_errors_render_messages() {
        assert!(SandboxError::Escape("x".to_string())
            .to_string()
            .contains("escapes"));
        assert!(SandboxError::Sensitive("x".to_string())
            .to_string()
            .contains("protected"));
        assert!(SandboxError::InvalidPath("x".to_string())
            .to_string()
            .contains("invalid"));
        assert!(SandboxError::Network("x".to_string())
            .to_string()
            .contains("blocked"));
    }
}
