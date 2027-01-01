use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::staging::{cleanup_staging, read_manifest, verify_sha256, StagingManifest};
use crate::UpdateError;
use crate::{backup_path, format_verify_args, VerifyRequest};

pub const APPLY_FLAG: &str = "--apply-update";
pub const VERIFY_FLAG: &str = "--verify-update";

pub trait FileSystem {
    fn exists(&self, path: &Path) -> bool;
    fn read(&self, path: &Path) -> Result<Vec<u8>, UpdateError>;
    fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), UpdateError>;
    fn rename(&self, from: &Path, to: &Path) -> Result<(), UpdateError>;
    fn remove_file(&self, path: &Path) -> Result<(), UpdateError>;
    fn remove_dir_all(&self, path: &Path) -> Result<(), UpdateError>;
    fn create_dir_all(&self, path: &Path) -> Result<(), UpdateError>;
    fn set_executable(&self, path: &Path) -> Result<(), UpdateError>;
}

pub struct RealFs;

impl FileSystem for RealFs {
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, UpdateError> {
        fs::read(path).map_err(|err| UpdateError::Io(format!("{}: {err}", path.display())))
    }

    fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
        fs::write(path, bytes).map_err(|err| UpdateError::Io(format!("{}: {err}", path.display())))
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<(), UpdateError> {
        fs::rename(from, to).map_err(|err| {
            UpdateError::Io(format!("{} -> {}: {err}", from.display(), to.display()))
        })
    }

    fn remove_file(&self, path: &Path) -> Result<(), UpdateError> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(UpdateError::Io(format!("{}: {err}", path.display()))),
        }
    }

    fn remove_dir_all(&self, path: &Path) -> Result<(), UpdateError> {
        match fs::remove_dir_all(path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(UpdateError::Io(format!("{}: {err}", path.display()))),
        }
    }

    fn create_dir_all(&self, path: &Path) -> Result<(), UpdateError> {
        fs::create_dir_all(path)
            .map_err(|err| UpdateError::Io(format!("{}: {err}", path.display())))
    }

    #[cfg(unix)]
    fn set_executable(&self, path: &Path) -> Result<(), UpdateError> {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .map_err(|err| UpdateError::Io(format!("{}: {err}", path.display())))?
            .permissions()
            .mode();
        fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o111))
            .map_err(|err| UpdateError::Io(format!("{}: {err}", path.display())))
    }

    #[cfg(not(unix))]
    fn set_executable(&self, _path: &Path) -> Result<(), UpdateError> {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyRequest {
    pub target: PathBuf,
    pub staged: PathBuf,
    pub backup: PathBuf,
    pub staging_dir: PathBuf,
}

pub fn format_apply_args(request: &ApplyRequest) -> Vec<String> {
    vec![
        APPLY_FLAG.to_string(),
        request.staged.display().to_string(),
        "--target".to_string(),
        request.target.display().to_string(),
        "--backup".to_string(),
        request.backup.display().to_string(),
        "--staging".to_string(),
        request.staging_dir.display().to_string(),
    ]
}

pub fn parse_apply_args(args: &[String]) -> Result<ApplyRequest, UpdateError> {
    let args = if args.first().map(|arg| arg == APPLY_FLAG).unwrap_or(false) {
        &args[1..]
    } else {
        args
    };
    let mut target = None;
    let mut staged = None;
    let mut backup = None;
    let mut staging_dir = None;
    let mut index = 0;
    while index < args.len() {
        let key = args[index].as_str();
        if !key.starts_with("--") {
            if staged.is_some() {
                return Err(UpdateError::Parse(format!("unexpected argument: {key}")));
            }
            staged = Some(PathBuf::from(key));
            index += 1;
            continue;
        }
        let value = args
            .get(index + 1)
            .ok_or_else(|| UpdateError::Parse(format!("missing value for {key}")))?;
        match key {
            "--target" => target = Some(PathBuf::from(value)),
            "--staged" => staged = Some(PathBuf::from(value)),
            "--backup" => backup = Some(PathBuf::from(value)),
            "--staging" => staging_dir = Some(PathBuf::from(value)),
            other => {
                return Err(UpdateError::Parse(format!("unknown argument: {other}")));
            }
        }
        index += 2;
    }
    let staged = staged.ok_or_else(|| UpdateError::Parse("missing staged binary".to_string()))?;
    let target = match target {
        Some(target) => target,
        None => std::env::current_exe()
            .map_err(|err| UpdateError::Parse(format!("cannot locate target binary: {err}")))?,
    };
    let backup = backup.unwrap_or_else(|| backup_path(&target));
    let staging_dir = staging_dir.unwrap_or_else(|| {
        staged
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    });
    Ok(ApplyRequest {
        target,
        staged,
        backup,
        staging_dir,
    })
}

fn sibling_with_suffix(target: &Path, suffix: &str) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "tipple".to_string());
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{name}{suffix}"))
}

pub fn temp_sibling(target: &Path) -> PathBuf {
    sibling_with_suffix(target, ".new")
}

pub fn stale_sibling(target: &Path) -> PathBuf {
    sibling_with_suffix(target, ".old")
}

fn swap_aside_running_binary(fs: &dyn FileSystem, target: &Path) -> Result<(), UpdateError> {
    let stale = stale_sibling(target);
    if fs.exists(&stale) {
        fs.remove_file(&stale)?;
    }
    fs.rename(target, &stale)
}

fn install_over(fs: &dyn FileSystem, source: &Path, target: &Path) -> Result<(), UpdateError> {
    let direct = match fs.rename(source, target) {
        Ok(()) => return Ok(()),
        Err(err) => err,
    };
    if swap_aside_running_binary(fs, target).is_err() {
        return Err(direct);
    }
    match fs.rename(source, target) {
        Ok(()) => {
            let _ = fs.remove_file(&stale_sibling(target));
            Ok(())
        }
        Err(err) => {
            let _ = fs.rename(&stale_sibling(target), target);
            Err(err)
        }
    }
}

pub fn verify_staged(
    fs: &dyn FileSystem,
    staged: &Path,
    staging_dir: &Path,
) -> Result<StagingManifest, UpdateError> {
    let manifest = read_manifest(fs, staging_dir)?;
    let bytes = fs.read(staged)?;
    verify_sha256(&bytes, &manifest.sha256)?;
    Ok(manifest)
}

pub fn replace_binary(
    fs: &dyn FileSystem,
    target: &Path,
    staged: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    let staged_bytes = fs.read(staged)?;
    if let Some(parent) = target.parent() {
        fs.create_dir_all(parent)?;
    }
    if fs.exists(target) {
        let current = fs.read(target)?;
        fs.write(backup, &current)?;
    }
    let temp = temp_sibling(target);
    fs.write(&temp, &staged_bytes)?;
    fs.set_executable(&temp)?;
    if let Err(err) = install_over(fs, &temp, target) {
        let _ = fs.remove_file(&temp);
        return Err(err);
    }
    Ok(())
}

pub fn restore_backup(
    fs: &dyn FileSystem,
    target: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    if fs.exists(backup) {
        install_over(fs, backup, target)?;
    }
    Ok(())
}

pub fn finalize_verify(
    fs: &dyn FileSystem,
    healthy: bool,
    target: &Path,
    backup: &Path,
    staging_dir: &Path,
) -> Result<String, UpdateError> {
    if healthy {
        let _ = fs.remove_file(backup);
        let _ = fs.remove_file(&stale_sibling(target));
        cleanup_staging(fs, staging_dir);
        Ok("update verified".to_string())
    } else {
        restore_backup(fs, target, backup)?;
        Err(UpdateError::Verify(
            "new binary failed its health check; previous binary restored".to_string(),
        ))
    }
}

pub fn verify_args_request(args: &[String]) -> Result<VerifyRequest, UpdateError> {
    let args = if args.first().map(|arg| arg == VERIFY_FLAG).unwrap_or(false) {
        &args[1..]
    } else {
        args
    };
    let mut target = None;
    let mut backup = None;
    let mut staging_dir = None;
    let mut index = 0;
    while index < args.len() {
        let key = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| UpdateError::Parse(format!("missing value for {key}")))?;
        match key {
            "--target" => target = Some(PathBuf::from(value)),
            "--backup" => backup = Some(PathBuf::from(value)),
            "--staging" => staging_dir = Some(PathBuf::from(value)),
            other => {
                return Err(UpdateError::Parse(format!("unknown argument: {other}")));
            }
        }
        index += 2;
    }
    Ok(VerifyRequest {
        target: target.ok_or_else(|| UpdateError::Parse("missing --target".to_string()))?,
        backup: backup.ok_or_else(|| UpdateError::Parse("missing --backup".to_string()))?,
        staging_dir: staging_dir
            .ok_or_else(|| UpdateError::Parse("missing --staging".to_string()))?,
    })
}

pub fn apply_main(args: &[String]) -> i32 {
    let request = match parse_apply_args(args) {
        Ok(request) => request,
        Err(err) => {
            eprintln!("tipple update: {err}");
            return 1;
        }
    };
    let fs = RealFs;
    match verify_staged(&fs, &request.staged, &request.staging_dir) {
        Ok(manifest) => {
            println!("verified staged update {}", manifest.version);
        }
        Err(err) => {
            eprintln!("tipple update: apply verification failed: {err}");
            return 1;
        }
    }
    if let Err(err) = replace_binary(&fs, &request.target, &request.staged, &request.backup) {
        eprintln!("tipple update: apply failed: {err}");
        return 1;
    }
    let verify = VerifyRequest {
        target: request.target.clone(),
        backup: request.backup.clone(),
        staging_dir: request.staging_dir.clone(),
    };
    match Command::new(&request.target)
        .args(format_verify_args(&verify))
        .status()
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(err) => {
            eprintln!("tipple update: failed to re-exec new binary: {err}");
            let _ = restore_backup(&fs, &request.target, &request.backup);
            1
        }
    }
}

pub fn verify_main(args: &[String]) -> i32 {
    let request = match verify_args_request(args) {
        Ok(request) => request,
        Err(err) => {
            eprintln!("tipple update: {err}");
            return 1;
        }
    };
    let fs = RealFs;
    let manifest = read_manifest(&fs, &request.staging_dir).ok();
    let manifest_matches = manifest
        .as_ref()
        .map(|manifest| manifest.version == tipple_core::VERSION)
        .unwrap_or(false);
    let healthy = !tipple_core::VERSION.is_empty() && manifest_matches;
    match finalize_verify(
        &fs,
        healthy,
        &request.target,
        &request.backup,
        &request.staging_dir,
    ) {
        Ok(_) => {
            println!("health: ok");
            println!("tippletree {} installed and verified", tipple_core::VERSION);
            0
        }
        Err(err) => {
            eprintln!("tipple update: {err}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    #[derive(Default)]
    struct MemoryFs {
        files: std::cell::RefCell<HashMap<PathBuf, Vec<u8>>>,
        executable: std::cell::RefCell<HashSet<PathBuf>>,
    }

    impl MemoryFs {
        fn put(&self, path: PathBuf, bytes: &[u8]) {
            self.files.borrow_mut().insert(path, bytes.to_vec());
        }

        fn get(&self, path: &Path) -> Option<Vec<u8>> {
            self.files.borrow().get(path).cloned()
        }

        fn contains(&self, path: &Path) -> bool {
            self.files.borrow().contains_key(path)
        }
    }

    impl FileSystem for MemoryFs {
        fn exists(&self, path: &Path) -> bool {
            self.files.borrow().contains_key(path)
        }

        fn read(&self, path: &Path) -> Result<Vec<u8>, UpdateError> {
            self.files
                .borrow()
                .get(path)
                .cloned()
                .ok_or_else(|| UpdateError::Io(format!("missing {}", path.display())))
        }

        fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
            self.files
                .borrow_mut()
                .insert(path.to_path_buf(), bytes.to_vec());
            Ok(())
        }

        fn rename(&self, from: &Path, to: &Path) -> Result<(), UpdateError> {
            let bytes = self.read(from)?;
            self.files.borrow_mut().remove(from);
            self.files.borrow_mut().insert(to.to_path_buf(), bytes);
            Ok(())
        }

        fn remove_file(&self, path: &Path) -> Result<(), UpdateError> {
            self.files.borrow_mut().remove(path);
            Ok(())
        }

        fn remove_dir_all(&self, path: &Path) -> Result<(), UpdateError> {
            self.files
                .borrow_mut()
                .retain(|key, _| !key.starts_with(path));
            Ok(())
        }

        fn create_dir_all(&self, _path: &Path) -> Result<(), UpdateError> {
            Ok(())
        }

        fn set_executable(&self, path: &Path) -> Result<(), UpdateError> {
            self.executable.borrow_mut().insert(path.to_path_buf());
            Ok(())
        }
    }

    fn mem_fs(target: &Path, staged: &Path, backup: &Path) -> MemoryFs {
        let fs = MemoryFs::default();
        fs.put(target.to_path_buf(), b"old-binary");
        fs.put(staged.to_path_buf(), b"new-binary");
        let _ = backup;
        fs
    }

    #[test]
    fn replace_binary_backs_up_and_swaps() {
        let target = PathBuf::from("/bin/tipple");
        let staged = PathBuf::from("/state/updates/tipple.staged");
        let backup = PathBuf::from("/bin/tipple.backup");
        let fs = mem_fs(&target, &staged, &backup);
        replace_binary(&fs, &target, &staged, &backup).unwrap();
        assert_eq!(fs.get(&target).unwrap(), b"new-binary");
        assert_eq!(fs.get(&backup).unwrap(), b"old-binary");
        assert!(fs.executable.borrow().contains(&temp_sibling(&target)));
    }

    #[test]
    fn failed_rename_leaves_target_untouched() {
        struct FailingFs(MemoryFs);
        impl FileSystem for FailingFs {
            fn exists(&self, path: &Path) -> bool {
                self.0.exists(path)
            }
            fn read(&self, path: &Path) -> Result<Vec<u8>, UpdateError> {
                self.0.read(path)
            }
            fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
                self.0.write(path, bytes)
            }
            fn rename(&self, _from: &Path, _to: &Path) -> Result<(), UpdateError> {
                Err(UpdateError::Io("rename denied".to_string()))
            }
            fn remove_file(&self, path: &Path) -> Result<(), UpdateError> {
                self.0.remove_file(path)
            }
            fn remove_dir_all(&self, path: &Path) -> Result<(), UpdateError> {
                self.0.remove_dir_all(path)
            }
            fn create_dir_all(&self, path: &Path) -> Result<(), UpdateError> {
                self.0.create_dir_all(path)
            }
            fn set_executable(&self, path: &Path) -> Result<(), UpdateError> {
                self.0.set_executable(path)
            }
        }
        let target = PathBuf::from("/bin/tipple");
        let staged = PathBuf::from("/state/updates/tipple.staged");
        let backup = PathBuf::from("/bin/tipple.backup");
        let inner = mem_fs(&target, &staged, &backup);
        let fs = FailingFs(inner);
        let err = replace_binary(&fs, &target, &staged, &backup).unwrap_err();
        assert!(matches!(err, UpdateError::Io(_)));
        assert_eq!(fs.0.get(&target).unwrap(), b"old-binary");
        assert!(!fs.0.contains(&temp_sibling(&target)));
    }

    #[test]
    fn locked_target_swaps_running_binary_aside() {
        struct LockedTargetFs {
            inner: MemoryFs,
            deny_install: bool,
        }
        impl FileSystem for LockedTargetFs {
            fn exists(&self, path: &Path) -> bool {
                self.inner.exists(path)
            }
            fn read(&self, path: &Path) -> Result<Vec<u8>, UpdateError> {
                self.inner.read(path)
            }
            fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
                self.inner.write(path, bytes)
            }
            fn rename(&self, from: &Path, to: &Path) -> Result<(), UpdateError> {
                let install = from
                    .file_name()
                    .map(|name| name.to_string_lossy().ends_with(".new"))
                    .unwrap_or(false);
                let aside = to
                    .file_name()
                    .map(|name| name.to_string_lossy().ends_with(".old"))
                    .unwrap_or(false);
                if (install && self.deny_install) || (!aside && self.inner.exists(to)) {
                    return Err(UpdateError::Io(format!(
                        "{}: Access is denied (os error 5)",
                        to.display()
                    )));
                }
                self.inner.rename(from, to)
            }
            fn remove_file(&self, path: &Path) -> Result<(), UpdateError> {
                self.inner.remove_file(path)
            }
            fn remove_dir_all(&self, path: &Path) -> Result<(), UpdateError> {
                self.inner.remove_dir_all(path)
            }
            fn create_dir_all(&self, path: &Path) -> Result<(), UpdateError> {
                self.inner.create_dir_all(path)
            }
            fn set_executable(&self, path: &Path) -> Result<(), UpdateError> {
                self.inner.set_executable(path)
            }
        }
        let target = PathBuf::from("/bin/tipple");
        let staged = PathBuf::from("/state/updates/tipple.staged");
        let backup = PathBuf::from("/bin/tipple.backup");

        let fs = LockedTargetFs {
            inner: mem_fs(&target, &staged, &backup),
            deny_install: false,
        };
        replace_binary(&fs, &target, &staged, &backup).unwrap();
        assert_eq!(fs.inner.get(&target).unwrap(), b"new-binary");
        assert_eq!(fs.inner.get(&backup).unwrap(), b"old-binary");
        assert!(!fs.inner.contains(&temp_sibling(&target)));
        assert!(!fs.inner.contains(&stale_sibling(&target)));

        let fs = LockedTargetFs {
            inner: mem_fs(&target, &staged, &backup),
            deny_install: true,
        };
        let err = replace_binary(&fs, &target, &staged, &backup).unwrap_err();
        assert!(matches!(err, UpdateError::Io(_)));
        assert_eq!(fs.inner.get(&target).unwrap(), b"old-binary");
        assert!(!fs.inner.contains(&temp_sibling(&target)));
        assert!(!fs.inner.contains(&stale_sibling(&target)));
    }

    #[test]
    fn verify_staged_detects_tampering_and_good_checksum() {
        let staging = PathBuf::from("/state/update");
        let staged = staging.join("tipple.staged");
        let fs = MemoryFs::default();
        let manifest = StagingManifest {
            version: "0.0.2".to_string(),
            tag: "v0.0.2".to_string(),
            asset_name: "tipple-linux-x86_64".to_string(),
            sha256: crate::sha256_hex(b"new-binary"),
        };
        fs.put(
            staging.join("manifest.json"),
            serde_json::to_string(&manifest).unwrap().as_bytes(),
        );
        fs.put(staged.clone(), b"new-binary");
        let loaded = verify_staged(&fs, &staged, &staging).unwrap();
        assert_eq!(loaded, manifest);
        fs.put(staged.clone(), b"tampered");
        let err = verify_staged(&fs, &staged, &staging).unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
    }

    #[test]
    fn verify_healthy_finalizes_and_unhealthy_restores() {
        let target = PathBuf::from("/bin/tipple");
        let backup = PathBuf::from("/bin/tipple.backup");
        let staging = PathBuf::from("/state/updates");
        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        fs.put(staging.join("tipple.staged"), b"new-binary");

        let result = finalize_verify(&fs, true, &target, &backup, &staging).unwrap();
        assert_eq!(result, "update verified");
        assert!(!fs.contains(&backup));
        assert!(!fs.contains(&staging.join("tipple.staged")));

        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        let err = finalize_verify(&fs, false, &target, &backup, &staging).unwrap_err();
        assert!(matches!(err, UpdateError::Verify(_)));
        assert_eq!(fs.get(&target).unwrap(), b"old-binary");
    }

    #[test]
    fn apply_args_round_trip() {
        let request = ApplyRequest {
            target: PathBuf::from("/bin/tipple"),
            staged: PathBuf::from("/state/updates/tipple.staged"),
            backup: PathBuf::from("/bin/tipple.backup"),
            staging_dir: PathBuf::from("/state/updates"),
        };
        let args = format_apply_args(&request);
        assert_eq!(args[0], APPLY_FLAG);
        let parsed = parse_apply_args(&args).unwrap();
        assert_eq!(parsed, request);
        assert!(parse_apply_args(&["--target".to_string()]).is_err());
        assert!(parse_apply_args(&["--bogus".to_string(), "x".to_string()]).is_err());
    }

    #[test]
    fn verify_args_round_trip() {
        let request = VerifyRequest {
            target: PathBuf::from("/bin/tipple"),
            backup: PathBuf::from("/bin/tipple.backup"),
            staging_dir: PathBuf::from("/state/updates"),
        };
        let args = format_verify_args(&request);
        assert_eq!(args[0], VERIFY_FLAG);
        let parsed = verify_args_request(&args).unwrap();
        assert_eq!(parsed, request);
    }

    #[test]
    fn temp_sibling_stays_in_same_directory() {
        let temp = temp_sibling(Path::new("/opt/bin/tipple"));
        assert_eq!(temp, PathBuf::from("/opt/bin/tipple.new"));
    }
}
