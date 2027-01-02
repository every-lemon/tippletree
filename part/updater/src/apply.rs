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

pub fn temp_sibling(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "tipple".to_string());
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{name}.new"))
}

pub fn old_sibling(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "tipple".to_string());
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{name}.old"))
}

fn clear_old_sibling(fs: &dyn FileSystem, target: &Path) {
    let old = old_sibling(target);
    if fs.exists(&old) {
        let _ = fs.remove_file(&old);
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
        fs.set_executable(backup)?;
    }
    let temp = temp_sibling(target);
    fs.write(&temp, &staged_bytes)?;
    fs.set_executable(&temp)?;
    if let Err(err) = fs.rename(&temp, target) {
        if !fs.exists(target) {
            let _ = fs.remove_file(&temp);
            return Err(err);
        }
        let old = old_sibling(target);
        clear_old_sibling(fs, target);
        if let Err(aside_err) = fs.rename(target, &old) {
            let _ = fs.remove_file(&temp);
            return Err(aside_err);
        }
        if let Err(swap_err) = fs.rename(&temp, target) {
            let _ = fs.rename(&old, target);
            let _ = fs.remove_file(&temp);
            return Err(swap_err);
        }
        let _ = fs.remove_file(&old);
    }
    Ok(())
}

pub fn restore_backup(
    fs: &dyn FileSystem,
    target: &Path,
    backup: &Path,
) -> Result<(), UpdateError> {
    if !fs.exists(backup) {
        return Ok(());
    }
    if let Err(err) = fs.rename(backup, target) {
        if !fs.exists(target) {
            return Err(err);
        }
        let old = old_sibling(target);
        clear_old_sibling(fs, target);
        fs.rename(target, &old)?;
        if let Err(restore_err) = fs.rename(backup, target) {
            let _ = fs.rename(&old, target);
            return Err(restore_err);
        }
        let _ = fs.remove_file(&old);
    }
    fs.set_executable(target)?;
    Ok(())
}

pub const RECOVERY_GUARD_ENV: &str = "TIPPLETREE_SKIP_UPDATE_RECOVERY";

pub fn recover_interrupted_update(
    fs: &dyn FileSystem,
    exe: &Path,
    healthy: &dyn Fn(&Path) -> bool,
) -> Option<bool> {
    let backup = backup_path(exe);
    if !fs.exists(&backup) {
        return None;
    }
    if healthy(exe) {
        let _ = fs.remove_file(&backup);
        return Some(false);
    }
    if restore_backup(fs, exe, &backup).is_ok() {
        return Some(true);
    }
    None
}

pub fn recover_on_startup(exe: &Path) -> Option<bool> {
    if std::env::var_os(RECOVERY_GUARD_ENV).is_some() {
        return None;
    }
    recover_interrupted_update(&RealFs, exe, &binary_reports_version)
}

fn binary_reports_version(exe: &Path) -> bool {
    Command::new(exe)
        .arg("--version")
        .env(RECOVERY_GUARD_ENV, "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

pub fn restore_installed_backup(fs: &dyn FileSystem, request: &ApplyRequest) -> bool {
    if !fs.exists(&request.backup) {
        return false;
    }
    restore_backup(fs, &request.target, &request.backup).is_ok()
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
        clear_old_sibling(fs, target);
        cleanup_staging(fs, staging_dir);
        Ok("update verified".to_string())
    } else {
        restore_backup(fs, target, backup)?;
        cleanup_staging(fs, staging_dir);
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
        cleanup_staging(&fs, &request.staging_dir);
        return 1;
    }
    let verify = VerifyRequest {
        target: request.target.clone(),
        backup: request.backup.clone(),
        staging_dir: request.staging_dir.clone(),
    };
    let code = match Command::new(&request.target)
        .args(format_verify_args(&verify))
        .spawn()
    {
        Ok(mut child) => match wait_for_verify_child(&mut child, VERIFY_TIMEOUT) {
            Some(code) => code,
            None => {
                eprintln!(
                    "tipple update: the new binary did not verify within {}s",
                    VERIFY_TIMEOUT.as_secs()
                );
                1
            }
        },
        Err(err) => {
            eprintln!("tipple update: failed to re-exec new binary: {err}");
            1
        }
    };
    finish_verify_run(&fs, &request.target, &request.backup, code)
}

const VERIFY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

fn wait_for_verify_child(
    child: &mut std::process::Child,
    timeout: std::time::Duration,
) -> Option<i32> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status.code().unwrap_or(1)),
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn finish_verify_run(fs: &dyn FileSystem, target: &Path, backup: &Path, code: i32) -> i32 {
    if code != 0 {
        let _ = restore_backup(fs, target, backup);
    }
    code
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
            println!("tipple {} installed and verified", tipple_core::VERSION);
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
    fn replace_binary_marks_the_backup_executable() {
        let target = PathBuf::from("/bin/tipple");
        let staged = PathBuf::from("/state/updates/tipple.staged");
        let backup = PathBuf::from("/bin/tipple.backup");
        let fs = mem_fs(&target, &staged, &backup);
        replace_binary(&fs, &target, &staged, &backup).unwrap();
        assert_eq!(fs.get(&backup).unwrap(), b"old-binary");
        assert!(fs.executable.borrow().contains(&backup));
    }

    #[cfg(unix)]
    #[test]
    fn verify_child_is_killed_after_the_timeout() {
        let mut quick = Command::new("sh").args(["-c", "exit 3"]).spawn().unwrap();
        assert_eq!(
            wait_for_verify_child(&mut quick, std::time::Duration::from_secs(5)),
            Some(3)
        );

        let mut stuck = Command::new("sh").args(["-c", "sleep 30"]).spawn().unwrap();
        let started = std::time::Instant::now();
        assert_eq!(
            wait_for_verify_child(&mut stuck, std::time::Duration::from_millis(80)),
            None
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(stuck.try_wait().unwrap().is_some());
    }

    #[test]
    fn restore_backup_keeps_the_restored_binary_executable() {
        let target = PathBuf::from("/bin/tipple");
        let backup = PathBuf::from("/bin/tipple.backup");
        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        restore_backup(&fs, &target, &backup).unwrap();
        assert_eq!(fs.get(&target).unwrap(), b"old-binary");
        assert!(fs.executable.borrow().contains(&target));
    }

    #[test]
    fn failed_verify_restores_backup() {
        let target = PathBuf::from("/bin/tipple");
        let backup = PathBuf::from("/bin/tipple.backup");
        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        assert_eq!(finish_verify_run(&fs, &target, &backup, 1), 1);
        assert_eq!(fs.get(&target).unwrap(), b"old-binary");
        assert!(!fs.contains(&backup));
    }

    #[test]
    fn healthy_verify_keeps_the_new_binary() {
        let target = PathBuf::from("/bin/tipple");
        let backup = PathBuf::from("/bin/tipple.backup");
        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        assert_eq!(finish_verify_run(&fs, &target, &backup, 0), 0);
        assert_eq!(fs.get(&target).unwrap(), b"new-binary");
        assert_eq!(fs.get(&backup).unwrap(), b"old-binary");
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

    struct NoOverwriteFs(MemoryFs);

    impl FileSystem for NoOverwriteFs {
        fn exists(&self, path: &Path) -> bool {
            self.0.exists(path)
        }
        fn read(&self, path: &Path) -> Result<Vec<u8>, UpdateError> {
            self.0.read(path)
        }
        fn write(&self, path: &Path, bytes: &[u8]) -> Result<(), UpdateError> {
            self.0.write(path, bytes)
        }
        fn rename(&self, from: &Path, to: &Path) -> Result<(), UpdateError> {
            if self.0.exists(to) {
                return Err(UpdateError::Io(
                    "Access is denied. (os error 5)".to_string(),
                ));
            }
            self.0.rename(from, to)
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

    #[test]
    fn replace_binary_swaps_running_exe_aside_when_overwrite_is_denied() {
        let target = PathBuf::from("/bin/tipple.exe");
        let staged = PathBuf::from("/state/updates/tipple.staged");
        let backup = PathBuf::from("/bin/tipple.backup");
        let fs = NoOverwriteFs(mem_fs(&target, &staged, &backup));
        replace_binary(&fs, &target, &staged, &backup).unwrap();
        assert_eq!(fs.0.get(&target).unwrap(), b"new-binary");
        assert_eq!(fs.0.get(&backup).unwrap(), b"old-binary");
        assert!(!fs.0.contains(&temp_sibling(&target)));
        assert!(!fs.0.contains(&old_sibling(&target)));

        let fs = NoOverwriteFs(MemoryFs::default());
        fs.0.put(target.clone(), b"new-binary");
        fs.0.put(backup.clone(), b"old-binary");
        restore_backup(&fs, &target, &backup).unwrap();
        assert_eq!(fs.0.get(&target).unwrap(), b"old-binary");
        assert!(!fs.0.contains(&old_sibling(&target)));
    }

    #[test]
    fn leftover_old_binary_is_cleared_before_the_swap() {
        let target = PathBuf::from("/bin/tipple.exe");
        let staged = PathBuf::from("/state/updates/tipple.staged");
        let backup = PathBuf::from("/bin/tipple.backup");
        let fs = NoOverwriteFs(mem_fs(&target, &staged, &backup));
        fs.0.put(old_sibling(&target), b"stale-binary");
        replace_binary(&fs, &target, &staged, &backup).unwrap();
        assert_eq!(fs.0.get(&target).unwrap(), b"new-binary");
        assert!(!fs.0.contains(&old_sibling(&target)));

        let fs = NoOverwriteFs(MemoryFs::default());
        fs.0.put(target.clone(), b"new-binary");
        fs.0.put(backup.clone(), b"old-binary");
        fs.0.put(old_sibling(&target), b"stale-binary");
        restore_backup(&fs, &target, &backup).unwrap();
        assert_eq!(fs.0.get(&target).unwrap(), b"old-binary");
        assert!(!fs.0.contains(&old_sibling(&target)));
    }

    #[test]
    fn healthy_verification_removes_a_leftover_old_binary() {
        let target = PathBuf::from("/bin/tipple");
        let backup = PathBuf::from("/bin/tipple.backup");
        let staging = PathBuf::from("/state/updates");
        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        fs.put(old_sibling(&target), b"stale-binary");
        let result = finalize_verify(&fs, true, &target, &backup, &staging).unwrap();
        assert_eq!(result, "update verified");
        assert!(!fs.contains(&old_sibling(&target)));
    }

    #[test]
    fn startup_recovery_restores_or_cleans_up_the_backup() {
        let exe = PathBuf::from("/bin/tipple");
        let backup = backup_path(&exe);

        let fs = MemoryFs::default();
        fs.put(exe.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        assert_eq!(
            recover_interrupted_update(&fs, &exe, &|_| false),
            Some(true)
        );
        assert_eq!(fs.get(&exe).unwrap(), b"old-binary");
        assert!(!fs.contains(&backup));

        let fs = MemoryFs::default();
        fs.put(exe.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        assert_eq!(
            recover_interrupted_update(&fs, &exe, &|_| true),
            Some(false)
        );
        assert_eq!(fs.get(&exe).unwrap(), b"new-binary");
        assert!(!fs.contains(&backup));

        let fs = MemoryFs::default();
        fs.put(exe.clone(), b"new-binary");
        assert_eq!(recover_interrupted_update(&fs, &exe, &|_| false), None);
        assert_eq!(fs.get(&exe).unwrap(), b"new-binary");
    }

    #[test]
    fn installed_backup_is_restored_after_a_killed_apply() {
        let target = PathBuf::from("/bin/tipple");
        let staged = PathBuf::from("/state/updates/tipple.staged");
        let backup = PathBuf::from("/bin/tipple.backup");
        let request = ApplyRequest {
            target: target.clone(),
            staged: staged.clone(),
            backup: backup.clone(),
            staging_dir: PathBuf::from("/state/updates"),
        };
        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        fs.put(backup.clone(), b"old-binary");
        assert!(restore_installed_backup(&fs, &request));
        assert_eq!(fs.get(&target).unwrap(), b"old-binary");
        assert!(!fs.contains(&backup));

        let fs = MemoryFs::default();
        fs.put(target.clone(), b"new-binary");
        assert!(!restore_installed_backup(&fs, &request));
        assert_eq!(fs.get(&target).unwrap(), b"new-binary");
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
        fs.put(staging.join("tipple.staged"), b"new-binary");
        fs.put(staging.join("manifest.json"), b"{}");
        let err = finalize_verify(&fs, false, &target, &backup, &staging).unwrap_err();
        assert!(matches!(err, UpdateError::Verify(_)));
        assert_eq!(fs.get(&target).unwrap(), b"old-binary");
        assert!(!fs.contains(&staging.join("tipple.staged")));
        assert!(!fs.contains(&staging.join("manifest.json")));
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
