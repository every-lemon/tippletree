use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl Version {
    pub fn parse(input: &str) -> Option<Self> {
        let trimmed = input.trim();
        let trimmed = trimmed.strip_prefix('v').unwrap_or(trimmed);
        if trimmed.is_empty() {
            return None;
        }
        let without_build = trimmed.split('+').next().unwrap_or(trimmed);
        let (core, pre) = match without_build.split_once('-') {
            Some((core, pre)) => (core, Some(pre.to_string())),
            None => (without_build, None),
        };
        let mut parts = core.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next().unwrap_or("0").parse().ok()?;
        let patch = parts.next().unwrap_or("0").parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    pub fn is_newer_than(&self, current: &Version) -> bool {
        self > current
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pre {
            Some(pre) => write!(f, "{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(left), Some(right)) => left.cmp(right),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_prefixed_versions() {
        let version = Version::parse("v1.2.3").unwrap();
        assert_eq!((version.major, version.minor, version.patch), (1, 2, 3));
        assert_eq!(Version::parse("0.0.1").unwrap().patch, 1);
        assert_eq!(Version::parse("1.2").unwrap().minor, 2);
        assert_eq!(
            Version::parse("1.2.3-beta.1").unwrap().pre.as_deref(),
            Some("beta.1")
        );
        assert!(Version::parse("").is_none());
        assert!(Version::parse("1.2.3.4").is_none());
    }

    #[test]
    fn compares_semver_ordering() {
        let a = Version::parse("0.0.1").unwrap();
        let b = Version::parse("0.0.2").unwrap();
        let c = Version::parse("0.1.0").unwrap();
        let d = Version::parse("1.0.0").unwrap();
        assert!(b.is_newer_than(&a));
        assert!(c.is_newer_than(&b));
        assert!(d.is_newer_than(&c));
        assert!(!a.is_newer_than(&a));
        assert!(!a.is_newer_than(&b));
    }

    #[test]
    fn release_beats_prerelease() {
        let release = Version::parse("1.0.0").unwrap();
        let pre = Version::parse("1.0.0-rc.1").unwrap();
        assert!(release.is_newer_than(&pre));
        assert!(!pre.is_newer_than(&release));
        let older_pre = Version::parse("1.0.0-alpha").unwrap();
        assert!(pre.is_newer_than(&older_pre));
    }
}
