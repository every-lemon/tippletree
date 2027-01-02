use std::fs;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
pub const STALE_LOCK_AGE: Duration = Duration::from_secs(30);

pub fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    write_atomic_bytes(path, contents.as_bytes())
}

pub fn write_atomic_bytes(path: &Path, contents: &[u8]) -> Result<(), String> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "state.json".to_string());
    let temp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    fs::write(&temp, contents).map_err(|err| err.to_string())?;
    match fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&temp);
            Err(err.to_string())
        }
    }
}

pub struct FileLock {
    path: PathBuf,
}

impl FileLock {
    pub fn acquire(target: &Path) -> Result<Self, String> {
        let lock_path = lock_path_for(target);
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let deadline = Instant::now() + LOCK_TIMEOUT;
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(_) => return Ok(Self { path: lock_path }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if lock_is_stale(&lock_path) {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "timed out waiting for the lock at {}",
                            lock_path.display()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(err) => return Err(err.to_string()),
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub fn lock_path_for(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "state".to_string());
    target.with_file_name(format!("{name}.lock"))
}

pub fn lock_is_stale(path: &Path) -> bool {
    lock_is_stale_within(path, STALE_LOCK_AGE)
}

pub fn lock_is_stale_within(path: &Path, age_limit: Duration) -> bool {
    let Ok(modified) = fs::metadata(path).and_then(|meta| meta.modified()) else {
        return true;
    };
    match SystemTime::now().duration_since(modified) {
        Ok(age) => age > age_limit,
        Err(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_path(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tipple-atomic-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("state.json")
    }

    #[test]
    fn write_atomic_replaces_the_file_and_leaves_no_temp_files() {
        let path = temp_path("write");
        fs::write(&path, "old").unwrap();
        write_atomic(&path, "new").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        let leftovers: Vec<String> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn lock_is_exclusive_and_removed_on_drop() {
        let path = temp_path("lock");
        let lock_path = lock_path_for(&path);
        {
            let _lock = FileLock::acquire(&path).unwrap();
            assert!(lock_path.exists());
            assert!(!lock_is_stale(&lock_path));
            assert!(lock_is_stale_within(&lock_path, Duration::ZERO));
        }
        assert!(!lock_path.exists());
        assert!(lock_is_stale(&lock_path));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn concurrent_writers_serialize_through_the_lock() {
        let path = temp_path("concurrent");
        let shared = std::sync::Arc::new(std::sync::Mutex::new(Vec::<u32>::new()));
        let mut handles = Vec::new();
        for index in 0..8u32 {
            let path = path.clone();
            let shared = shared.clone();
            handles.push(std::thread::spawn(move || {
                let _lock = FileLock::acquire(&path).unwrap();
                let mut guard = shared.lock().unwrap();
                guard.push(index);
                let snapshot = guard.clone();
                drop(guard);
                let body: Vec<String> = snapshot.iter().map(|value| value.to_string()).collect();
                write_atomic(&path, &body.join(",")).unwrap();
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let entries: Vec<u32> = fs::read_to_string(&path)
            .unwrap()
            .split(',')
            .filter_map(|part| part.parse().ok())
            .collect();
        assert_eq!(entries.len(), 8, "{entries:?}");
        assert!(!lock_path_for(&path).exists());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
