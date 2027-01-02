use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const REPO_MANIFEST_FILE: &str = ".tippletree/repos.toml";
pub const MAX_MANIFEST_REPOS: usize = 32;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoManifest {
    pub workspace: RepoSettings,
    pub repo: Vec<RepoEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoSettings {
    pub name: Option<String>,
    pub base: Option<String>,
    pub branch: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoEntry {
    pub name: String,
    pub path: String,
    pub branch: Option<String>,
    pub role: Option<String>,
}

impl RepoEntry {
    pub fn branch_name<'a>(&'a self, settings: &'a RepoSettings) -> Option<&'a str> {
        self.branch
            .as_deref()
            .map(str::trim)
            .filter(|branch| !branch.is_empty())
            .or_else(|| {
                settings
                    .branch
                    .as_deref()
                    .map(str::trim)
                    .filter(|branch| !branch.is_empty())
            })
    }
}

pub fn manifest_path(root: &Path) -> PathBuf {
    root.join(REPO_MANIFEST_FILE)
}

pub fn find_repo_manifest(start: &Path) -> Option<PathBuf> {
    let mut current = Some(start);
    while let Some(dir) = current {
        let candidate = manifest_path(dir);
        if candidate.is_file() {
            return Some(candidate);
        }
        current = dir.parent();
    }
    None
}

pub fn load_manifest(path: &Path) -> Result<RepoManifest, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("cannot read repo manifest {}: {err}", path.display()))?;
    parse_manifest(&text, &path.display().to_string())
}

pub fn parse_manifest(text: &str, label: &str) -> Result<RepoManifest, String> {
    let mut manifest: RepoManifest =
        toml::from_str(text).map_err(|err| format!("cannot parse repo manifest {label}: {err}"))?;
    trim_manifest(&mut manifest);
    validate_manifest(&manifest, label)?;
    Ok(manifest)
}

fn trim_manifest(manifest: &mut RepoManifest) {
    for entry in &mut manifest.repo {
        entry.name = entry.name.trim().to_string();
        entry.path = entry.path.trim().to_string();
        entry.branch = entry.branch.take().map(|value| value.trim().to_string());
        entry.role = entry.role.take().map(|value| value.trim().to_string());
    }
    manifest.workspace.name = manifest
        .workspace
        .name
        .take()
        .map(|value| value.trim().to_string());
    manifest.workspace.base = manifest
        .workspace
        .base
        .take()
        .map(|value| value.trim().to_string());
    manifest.workspace.branch = manifest
        .workspace
        .branch
        .take()
        .map(|value| value.trim().to_string());
}

pub fn validate_manifest(manifest: &RepoManifest, label: &str) -> Result<(), String> {
    if manifest.repo.is_empty() {
        return Err(format!("repo manifest {label} lists no repositories"));
    }
    if manifest.repo.len() > MAX_MANIFEST_REPOS {
        return Err(format!(
            "repo manifest {label} lists {} repositories, the limit is {MAX_MANIFEST_REPOS}",
            manifest.repo.len()
        ));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for entry in &manifest.repo {
        let name = entry.name.trim();
        if name.is_empty() {
            return Err(format!(
                "repo manifest {label}: every [[repo]] needs a name"
            ));
        }
        if !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        {
            return Err(format!(
                "repo manifest {label}: repository name `{name}` may only contain letters, digits, `-`, `_`, and `.`"
            ));
        }
        if !seen.insert(name.to_ascii_lowercase()) {
            return Err(format!(
                "repo manifest {label} lists `{name}` more than once"
            ));
        }
        if entry.path.trim().is_empty() {
            return Err(format!(
                "repo manifest {label}: repository `{name}` has no path"
            ));
        }
    }
    Ok(())
}

pub fn resolve_repo_dir(manifest: &Path, entry: &RepoEntry) -> PathBuf {
    let base = manifest
        .parent()
        .and_then(|dir| {
            if dir.file_name().and_then(|name| name.to_str()) == Some(".tippletree") {
                dir.parent()
            } else {
                Some(dir)
            }
        })
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let path = PathBuf::from(entry.path.trim());
    if path.is_absolute() {
        path
    } else {
        base.join(path)
    }
}

pub fn current_git_branch(repo: &Path) -> Option<String> {
    let git = repo.join(".git");
    let head = if git.is_dir() {
        fs::read_to_string(git.join("HEAD")).ok()?
    } else {
        let pointer = fs::read_to_string(&git).ok()?;
        let target = pointer.trim().strip_prefix("gitdir:")?.trim();
        let dir = if Path::new(target).is_absolute() {
            PathBuf::from(target)
        } else {
            repo.join(target)
        };
        fs::read_to_string(dir.join("HEAD")).ok()?
    };
    let head = head.trim();
    head.strip_prefix("ref: refs/heads/")
        .map(|branch| branch.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_text() -> &'static str {
        r#"[workspace]
name = "acme"
base = "main"
branch = "feature/retry-flag"

[[repo]]
name = "api"
path = "../api"
role = "service"

[[repo]]
name = "web"
path = "../web"
branch = "feature/web-retry"
"#
    }

    #[test]
    fn parses_repos_with_branches_and_defaults() {
        let manifest = parse_manifest(manifest_text(), "test").unwrap();
        assert_eq!(manifest.workspace.name.as_deref(), Some("acme"));
        assert_eq!(manifest.workspace.base.as_deref(), Some("main"));
        assert_eq!(manifest.repo.len(), 2);
        assert_eq!(manifest.repo[0].name, "api");
        assert_eq!(manifest.repo[0].role.as_deref(), Some("service"));
        assert_eq!(
            manifest.repo[0].branch_name(&manifest.workspace),
            Some("feature/retry-flag")
        );
        assert_eq!(
            manifest.repo[1].branch_name(&manifest.workspace),
            Some("feature/web-retry")
        );
    }

    #[test]
    fn rejects_empty_duplicate_and_invalid_entries() {
        let empty = parse_manifest("[workspace]\nname = \"acme\"\n", "test").unwrap_err();
        assert!(empty.contains("lists no repositories"), "{empty}");

        let duplicate = parse_manifest(
            "[[repo]]\nname = \"api\"\npath = \"../api\"\n\n[[repo]]\nname = \"API\"\npath = \"../api2\"\n",
            "test",
        )
        .unwrap_err();
        assert!(
            duplicate.contains("lists `API` more than once"),
            "{duplicate}"
        );

        let bad_name =
            parse_manifest("[[repo]]\nname = \"api/v2\"\npath = \"../api\"\n", "test").unwrap_err();
        assert!(bad_name.contains("may only contain letters"), "{bad_name}");

        let no_path = parse_manifest("[[repo]]\nname = \"api\"\n", "test").unwrap_err();
        assert!(no_path.contains("has no path"), "{no_path}");

        let broken = parse_manifest("[[repo]\nname = 'api'\n", "test").unwrap_err();
        assert!(broken.contains("cannot parse repo manifest"), "{broken}");
    }

    #[test]
    fn resolves_repo_paths_relative_to_the_workspace_root() {
        let manifest = parse_manifest(manifest_text(), "test").unwrap();
        let path = Path::new("/work/apps/.tippletree/repos.toml");
        assert_eq!(
            resolve_repo_dir(path, &manifest.repo[0]),
            PathBuf::from("/work/apps/../api")
        );
        let absolute = RepoEntry {
            name: "tools".to_string(),
            path: "/opt/tools".to_string(),
            ..RepoEntry::default()
        };
        assert_eq!(
            resolve_repo_dir(path, &absolute),
            PathBuf::from("/opt/tools")
        );
    }

    #[test]
    fn finds_a_manifest_above_a_deeply_nested_directory() {
        let root =
            std::env::temp_dir().join(format!("tipple-manifest-depth-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let manifest = manifest_path(&root);
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        fs::write(&manifest, "[[repo]]\nname = \"api\"\npath = \"../api\"\n").unwrap();
        let nested = root.join("a/b/c/d/e/f").join("checkout");
        fs::create_dir_all(&nested).unwrap();
        assert_eq!(find_repo_manifest(&nested), Some(manifest));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_the_git_branch_from_head() {
        let dir = std::env::temp_dir().join(format!("tipple-repo-branch-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(
            dir.join(".git").join("HEAD"),
            "ref: refs/heads/feature/retry-flag\n",
        )
        .unwrap();
        assert_eq!(
            current_git_branch(&dir).as_deref(),
            Some("feature/retry-flag")
        );
        fs::write(dir.join(".git").join("HEAD"), "0f1e2d3c4b5a\n").unwrap();
        assert_eq!(current_git_branch(&dir), None);
        assert_eq!(current_git_branch(&dir.join("missing")), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn trims_padded_names_paths_and_branches() {
        let manifest = parse_manifest(
            "[workspace]\nbase = \" main \"\nbranch = \" feature/shared \"\n\n[[repo]]\nname = \" api \"\npath = \"  ../api  \"\nrole = \" service \"\n",
            "test",
        )
        .unwrap();
        assert_eq!(manifest.repo[0].name, "api");
        assert_eq!(manifest.repo[0].path, "../api");
        assert_eq!(manifest.repo[0].role.as_deref(), Some("service"));
        assert_eq!(manifest.workspace.base.as_deref(), Some("main"));
        assert_eq!(
            manifest.repo[0].branch_name(&manifest.workspace),
            Some("feature/shared")
        );
    }

    #[test]
    fn rejects_padded_duplicate_names() {
        let err = parse_manifest(
            "[[repo]]\nname = \"api\"\npath = \"../api\"\n\n[[repo]]\nname = \" api \"\npath = \"../api-two\"\n",
            "test",
        )
        .unwrap_err();
        assert!(err.contains("more than once"), "{err}");
    }

    #[test]
    fn reads_the_git_branch_from_a_worktree_git_file() {
        let root =
            std::env::temp_dir().join(format!("tipple-repo-worktree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let checkout = root.join("checkout");
        let gitdir = root.join("main/.git/worktrees/checkout");
        fs::create_dir_all(&checkout).unwrap();
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(gitdir.join("HEAD"), "ref: refs/heads/feature/worktree\n").unwrap();
        fs::write(
            checkout.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        assert_eq!(
            current_git_branch(&checkout).as_deref(),
            Some("feature/worktree")
        );
        fs::write(checkout.join(".git"), "gitdir: missing\n").unwrap();
        assert_eq!(current_git_branch(&checkout), None);
        fs::write(checkout.join(".git"), "garbage\n").unwrap();
        assert_eq!(current_git_branch(&checkout), None);
        let _ = fs::remove_dir_all(&root);
    }
}
