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
        let (scheme, rest) = url
            .split_once("://")
            .ok_or_else(|| crate::error::SandboxError::InvalidPath("missing url scheme".to_string()))?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return Err(crate::error::SandboxError::Network(format!(
                "scheme {scheme} is not allowed"
            )));
        }
        let authority = rest
            .split(['/', '?', '#'])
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
        let host = host.trim_end_matches('.').to_ascii_lowercase();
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

fn is_private_host(host: &str) -> bool {
    if host == "localhost"
        || host.ends_with(".localhost")
        || host == "metadata.google.internal"
        || host.ends_with(".local")
    {
        return true;
    }
    if let Ok(ipv4) = host.parse::<std::net::Ipv4Addr>() {
        return ipv4.is_loopback()
            || ipv4.is_private()
            || ipv4.is_link_local()
            || ipv4.is_unspecified()
            || ipv4.is_multicast()
            || ipv4.is_broadcast();
    }
    if let Ok(ipv6) = host.parse::<std::net::Ipv6Addr>() {
        return ipv6.is_loopback()
            || ipv6.is_unspecified()
            || ipv6.is_multicast()
            || (ipv6.segments()[0] & 0xfe00) == 0xfc00
            || (ipv6.segments()[0] & 0xffc0) == 0xfe80;
    }
    false
}
