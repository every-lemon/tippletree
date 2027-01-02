use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Running,
    Exited,
    Killed,
    Lost,
}

impl JobStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited => "exited",
            Self::Killed => "killed",
            Self::Lost => "lost",
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(self, Self::Running)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobRecord {
    pub id: String,
    pub command: String,
    pub cwd: String,
    pub pid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_start: Option<u64>,
    pub started_at_ms: u64,
    #[serde(default)]
    pub ended_at_ms: Option<u64>,
    pub status: JobStatus,
    #[serde(default)]
    pub exit_code: Option<i32>,
    pub log_path: String,
}

impl JobRecord {
    pub fn elapsed_ms(&self, now_ms: u64) -> u64 {
        self.ended_at_ms
            .unwrap_or(now_ms)
            .saturating_sub(self.started_at_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobError {
    Io(String),
    NotFound(String),
    InvalidId(String),
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "{message}"),
            Self::NotFound(id) => write!(f, "no background job with id {id}"),
            Self::InvalidId(id) => write!(f, "invalid job id {id}"),
        }
    }
}

impl std::error::Error for JobError {}

impl From<std::io::Error> for JobError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct JobRegistry {
    root: PathBuf,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn is_process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(unix)]
    {
        let result = unsafe { libc::kill(pid as i32, 0) };
        if result == 0 {
            return true;
        }
        std::io::Error::last_os_error()
            .raw_os_error()
            .map(|code| code == libc::EPERM)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(target_os = "linux")]
pub fn process_start_ticks(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.rsplit_once(')')?.1;
    rest.split_whitespace().nth(19)?.parse::<u64>().ok()
}

#[cfg(not(target_os = "linux"))]
pub fn process_start_ticks(_pid: u32) -> Option<u64> {
    None
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn shell_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    format!("'{}'", text.replace('\'', "'\\''"))
}

impl JobRegistry {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_env() -> Self {
        if let Ok(dir) = std::env::var("TIPPLE_JOBS_DIR") {
            if !dir.trim().is_empty() {
                return Self::new(dir);
            }
        }
        Self::new(tipple_config::paths().state_dir.join("jobs"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn record_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.json"))
    }

    fn exit_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.exit"))
    }

    pub fn log_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.log"))
    }

    fn next_id(&self) -> String {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let sequence = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let base = format!("job-{:x}-{:x}-{:x}", now_ms(), std::process::id(), sequence);
        if !self.record_path(&base).exists() {
            return base;
        }
        let mut suffix = 1u32;
        loop {
            let candidate = format!("{base}-{suffix}");
            if !self.record_path(&candidate).exists() {
                return candidate;
            }
            suffix += 1;
        }
    }

    pub fn start(&self, command: &str, cwd: &Path) -> Result<JobRecord, JobError> {
        fs::create_dir_all(&self.root)?;
        let id = self.next_id();
        let log_path = self.log_path(&id);
        let exit_path = self.exit_path(&id);
        let log_file = fs::File::create(&log_path)?;
        let log_err = log_file.try_clone()?;
        let script = format!(
            "bash -c {}\n__tipple_job_status=$?\nprintf '%s' \"$__tipple_job_status\" > {}\nexit \"$__tipple_job_status\"\n",
            shell_quote(Path::new(command)),
            shell_quote(&exit_path)
        );
        let mut builder = Command::new("bash");
        builder
            .arg("-c")
            .arg(script)
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(log_err));
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            builder.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = match builder.spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = fs::remove_file(&log_path);
                return Err(err.into());
            }
        };
        let pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        let record = JobRecord {
            id: id.clone(),
            command: command.to_string(),
            cwd: cwd.to_string_lossy().to_string(),
            pid,
            pid_start: process_start_ticks(pid),
            started_at_ms: now_ms(),
            ended_at_ms: None,
            status: JobStatus::Running,
            exit_code: None,
            log_path: log_path.to_string_lossy().to_string(),
        };
        self.write_record(&record)?;
        Ok(record)
    }

    fn write_record(&self, record: &JobRecord) -> Result<(), JobError> {
        fs::create_dir_all(&self.root)?;
        let path = self.record_path(&record.id);
        let temp = path.with_extension("json.tmp");
        let body =
            serde_json::to_string_pretty(record).map_err(|err| JobError::Io(err.to_string()))?;
        fs::write(&temp, body)?;
        fs::rename(&temp, &path)?;
        Ok(())
    }

    fn reconcile(&self, record: &mut JobRecord) -> bool {
        if !record.status.is_running() {
            return false;
        }
        let exit_path = self.exit_path(&record.id);
        if let Ok(text) = fs::read_to_string(&exit_path) {
            let code = text.trim().parse::<i32>().ok();
            record.exit_code = code;
            record.ended_at_ms = Some(
                fs::metadata(&exit_path)
                    .and_then(|meta| meta.modified())
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_millis() as u64)
                    .unwrap_or_else(now_ms),
            );
            record.status = JobStatus::Exited;
            return true;
        }
        if !is_process_alive(record.pid) {
            record.status = JobStatus::Lost;
            record.ended_at_ms = Some(now_ms());
            return true;
        }
        if let (Some(recorded), Some(current)) = (record.pid_start, process_start_ticks(record.pid))
        {
            if recorded != current {
                record.status = JobStatus::Lost;
                record.ended_at_ms = Some(now_ms());
                return true;
            }
        }
        false
    }

    fn read_record(&self, id: &str) -> Result<Option<JobRecord>, JobError> {
        if !valid_id(id) {
            return Err(JobError::InvalidId(id.to_string()));
        }
        let path = self.record_path(id);
        let body = match fs::read_to_string(&path) {
            Ok(body) => body,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(JobError::Io(err.to_string())),
        };
        let record: JobRecord =
            serde_json::from_str(&body).map_err(|err| JobError::Io(err.to_string()))?;
        Ok(Some(record))
    }

    pub fn get(&self, id: &str) -> Result<Option<JobRecord>, JobError> {
        let Some(mut record) = self.read_record(id)? else {
            return Ok(None);
        };
        if self.reconcile(&mut record) {
            let _ = self.write_record(&record);
        }
        let log_path = self.log_path(id);
        if log_path.exists() {
            record.log_path = log_path.to_string_lossy().to_string();
        }
        Ok(Some(record))
    }

    pub fn list(&self) -> Result<Vec<JobRecord>, JobError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(JobError::Io(err.to_string())),
        };
        let mut records = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if !valid_id(id) {
                continue;
            }
            match self.get(id) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(JobError::Io(_)) => {}
                Err(err) => return Err(err),
            }
        }
        records.sort_by(|a, b| b.started_at_ms.cmp(&a.started_at_ms));
        Ok(records)
    }

    pub fn running(&self) -> Result<Vec<JobRecord>, JobError> {
        Ok(self
            .list()?
            .into_iter()
            .filter(|record| record.status.is_running())
            .collect())
    }

    pub fn tail(&self, id: &str, max_bytes: usize) -> Result<String, JobError> {
        if !valid_id(id) {
            return Err(JobError::InvalidId(id.to_string()));
        }
        let path = self.log_path(id);
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(String::new()),
            Err(err) => return Err(JobError::Io(err.to_string())),
        };
        let len = file.metadata()?.len();
        let max_bytes = max_bytes.max(1) as u64;
        let start = len.saturating_sub(max_bytes);
        file.seek(SeekFrom::Start(start))?;
        let mut buffer = Vec::new();
        file.read_to_end(&mut buffer)?;
        Ok(String::from_utf8_lossy(&buffer).into_owned())
    }

    pub fn tail_after(
        &self,
        id: &str,
        offset: u64,
        max_bytes: usize,
    ) -> Result<(String, u64), JobError> {
        if !valid_id(id) {
            return Err(JobError::InvalidId(id.to_string()));
        }
        let path = self.log_path(id);
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((String::new(), offset))
            }
            Err(err) => return Err(JobError::Io(err.to_string())),
        };
        let len = file.metadata()?.len();
        let start = offset.min(len);
        file.seek(SeekFrom::Start(start))?;
        let mut buffer = Vec::new();
        file.read_to_end(&mut buffer)?;
        if buffer.len() > max_bytes {
            let skip = buffer.len() - max_bytes;
            buffer.drain(0..skip);
            return Ok((String::from_utf8_lossy(&buffer).into_owned(), len));
        }
        Ok((String::from_utf8_lossy(&buffer).into_owned(), len))
    }

    pub fn wait(&self, id: &str, timeout_ms: u64) -> Result<JobRecord, JobError> {
        let deadline = now_ms().saturating_add(timeout_ms);
        loop {
            let record = self
                .get(id)?
                .ok_or_else(|| JobError::NotFound(id.to_string()))?;
            if !record.status.is_running() || now_ms() >= deadline {
                return Ok(record);
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    pub fn kill(&self, id: &str) -> Result<JobRecord, JobError> {
        let record = self
            .get(id)?
            .ok_or_else(|| JobError::NotFound(id.to_string()))?;
        if !record.status.is_running() {
            return Ok(record);
        }
        #[cfg(unix)]
        {
            let pid = record.pid as i32;
            unsafe {
                libc::kill(-pid, libc::SIGTERM);
                if is_process_alive(record.pid) {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            if !self.wait_for_exit(id, 1500) {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                    if is_process_alive(record.pid) {
                        libc::kill(pid, libc::SIGKILL);
                    }
                }
                self.wait_for_exit(id, 500);
            }
        }
        let mut updated = self
            .get(id)?
            .ok_or_else(|| JobError::NotFound(id.to_string()))?;
        if updated.ended_at_ms.is_none() {
            updated.ended_at_ms = Some(now_ms());
        }
        updated.status = JobStatus::Killed;
        self.write_record(&updated)?;
        Ok(updated)
    }

    #[cfg(unix)]
    fn wait_for_exit(&self, id: &str, timeout_ms: u64) -> bool {
        let deadline = now_ms().saturating_add(timeout_ms);
        loop {
            let exited = self
                .get(id)
                .ok()
                .flatten()
                .map(|record| !record.status.is_running())
                .unwrap_or(false);
            if exited {
                return true;
            }
            if now_ms() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    pub fn clear_finished(&self) -> Result<usize, JobError> {
        let mut removed = 0;
        for record in self.list()? {
            if record.status.is_running() {
                continue;
            }
            let _ = fs::remove_file(self.record_path(&record.id));
            let _ = fs::remove_file(self.log_path(&record.id));
            let _ = fs::remove_file(self.exit_path(&record.id));
            removed += 1;
        }
        Ok(removed)
    }
}

#[derive(Debug, Clone)]
pub struct LogFollower {
    path: PathBuf,
    offset: u64,
    file_id: Option<(u64, u64)>,
}

impl LogFollower {
    pub fn open(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            file_id: None,
        }
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn start_at_end(&mut self) {
        if let Ok(meta) = fs::metadata(&self.path) {
            self.file_id = Self::file_id(&meta);
            self.offset = meta.len();
        }
    }

    fn file_id(meta: &fs::Metadata) -> Option<(u64, u64)> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino()))
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            None
        }
    }

    pub fn poll(&mut self, max_bytes: usize) -> Result<(String, bool), JobError> {
        let meta = match fs::metadata(&self.path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((String::new(), false))
            }
            Err(err) => return Err(err.into()),
        };
        let current_id = Self::file_id(&meta);
        let mut rotated = false;
        if let Some(known) = self.file_id {
            if current_id.map(|id| id != known).unwrap_or(false) || meta.len() < self.offset {
                rotated = true;
            }
        }
        if rotated {
            self.offset = 0;
        }
        self.file_id = current_id;
        let mut file = fs::File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut buffer = Vec::new();
        file.take(max_bytes.max(1) as u64)
            .read_to_end(&mut buffer)?;
        self.offset += buffer.len() as u64;
        Ok((String::from_utf8_lossy(&buffer).into_owned(), rotated))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new(label: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-jobs-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn registry(label: &str) -> (TempRoot, JobRegistry) {
        let root = TempRoot::new(label);
        let registry = JobRegistry::new(root.path.join("jobs"));
        (root, registry)
    }

    fn sample_record(id: &str, pid: u32, status: JobStatus) -> JobRecord {
        JobRecord {
            id: id.to_string(),
            command: "echo hi".to_string(),
            cwd: "/tmp".to_string(),
            pid,
            pid_start: None,
            started_at_ms: 1000,
            ended_at_ms: None,
            status,
            exit_code: None,
            log_path: String::new(),
        }
    }

    #[test]
    fn status_labels_and_elapsed_ms() {
        assert_eq!(JobStatus::Running.label(), "running");
        assert_eq!(JobStatus::Exited.label(), "exited");
        assert_eq!(JobStatus::Killed.label(), "killed");
        assert_eq!(JobStatus::Lost.label(), "lost");
        assert!(JobStatus::Running.is_running());
        assert!(!JobStatus::Exited.is_running());
        let mut record = sample_record("job-1", 1, JobStatus::Running);
        assert_eq!(record.elapsed_ms(1500), 500);
        record.ended_at_ms = Some(1200);
        assert_eq!(record.elapsed_ms(9999), 200);
        record.started_at_ms = 5000;
        assert_eq!(record.elapsed_ms(1200), 0);
    }

    #[test]
    fn error_display_and_io_conversion() {
        assert_eq!(
            JobError::NotFound("abc".to_string()).to_string(),
            "no background job with id abc"
        );
        assert_eq!(
            JobError::InvalidId("bad/id".to_string()).to_string(),
            "invalid job id bad/id"
        );
        assert_eq!(
            JobError::Io("disk full".to_string()).to_string(),
            "disk full"
        );
        let converted: JobError =
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "nope").into();
        assert!(matches!(converted, JobError::Io(_)));
    }

    #[test]
    fn rejects_invalid_ids_and_missing_jobs() {
        let (_root, registry) = registry("ids");
        assert!(matches!(
            registry.get("../escape"),
            Err(JobError::InvalidId(_))
        ));
        assert!(matches!(registry.get(""), Err(JobError::InvalidId(_))));
        assert!(registry.get("missing").unwrap().is_none());
        assert!(matches!(
            registry.wait("missing", 10),
            Err(JobError::NotFound(_))
        ));
        assert!(registry.list().unwrap().is_empty());
        assert!(registry.running().unwrap().is_empty());
        assert_eq!(registry.tail("missing", 64).unwrap(), "");
        assert_eq!(
            registry.tail_after("missing", 5, 64).unwrap(),
            (String::new(), 5)
        );
        assert_eq!(registry.clear_finished().unwrap(), 0);
    }

    #[test]
    fn next_id_is_unique_for_back_to_back_calls() {
        let (_root, registry) = registry("unique-ids");
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..64 {
            let id = registry.next_id();
            assert!(valid_id(&id), "{id}");
            assert!(seen.insert(id.clone()), "duplicate job id {id}");
        }
    }

    #[test]
    fn failed_start_leaves_no_log_file() {
        let (_root, registry) = registry("failed-start");
        let missing = std::env::temp_dir().join(format!(
            "tipple-jobs-missing-cwd-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let err = registry.start("echo hi", &missing).unwrap_err();
        assert!(matches!(err, JobError::Io(_)), "{err}");
        let leftovers: Vec<String> = match fs::read_dir(registry.root()) {
            Ok(entries) => entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .collect(),
            Err(_) => Vec::new(),
        };
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
        assert!(registry.list().unwrap().is_empty());
    }

    #[test]
    fn log_follower_reads_new_bytes_and_handles_rotation() {
        let (_root, registry) = registry("follower");
        fs::create_dir_all(registry.root()).unwrap();
        let path = registry.log_path("job-follow");
        let mut follower = LogFollower::open(&path);
        let (text, rotated) = follower.poll(4096).unwrap();
        assert_eq!(text, "");
        assert!(!rotated);
        fs::write(&path, "one\ntwo\n").unwrap();
        let (text, rotated) = follower.poll(4096).unwrap();
        assert_eq!(text, "one\ntwo\n");
        assert!(!rotated);
        fs::write(&path, "one\ntwo\nthree\n").unwrap();
        let (text, rotated) = follower.poll(4096).unwrap();
        assert_eq!(text, "three\n");
        assert!(!rotated);
        fs::write(&path, "rot\n").unwrap();
        let (text, rotated) = follower.poll(4096).unwrap();
        assert_eq!(text, "rot\n");
        assert!(rotated);
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&path);
            fs::write(&path, "fresh\n").unwrap();
            let (text, rotated) = follower.poll(4096).unwrap();
            assert_eq!(text, "fresh\n");
            assert!(rotated);
        }
        let mut at_end = LogFollower::open(&path);
        at_end.start_at_end();
        assert_eq!(at_end.offset(), fs::metadata(&path).unwrap().len());
        let (text, _) = at_end.poll(4096).unwrap();
        assert_eq!(text, "");
        let _ = fs::remove_dir_all(registry.root());
    }

    #[test]
    fn start_wait_logs_and_clear_finished() {
        let (_root, registry) = registry("run");
        let cwd = std::env::temp_dir();
        let record = registry.start("printf 'hello from job\\n'", &cwd).unwrap();
        assert_eq!(record.status, JobStatus::Running);
        assert!(record.pid > 0);
        assert_eq!(registry.running().unwrap().len(), 1);
        let done = registry.wait(&record.id, 5000).unwrap();
        assert_eq!(done.status, JobStatus::Exited);
        assert_eq!(done.exit_code, Some(0));
        assert!(done.ended_at_ms.is_some());
        let log = registry.tail(&record.id, 4096).unwrap();
        assert!(log.contains("hello from job"));
        let listed = registry.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, record.id);
        assert!(registry.running().unwrap().is_empty());
        assert_eq!(registry.clear_finished().unwrap(), 1);
        assert!(registry.get(&record.id).unwrap().is_none());
        assert!(!registry.log_path(&record.id).exists());
    }

    #[test]
    fn failing_command_records_exit_code() {
        let (_root, registry) = registry("fail");
        let cwd = std::env::temp_dir();
        let record = registry.start("echo oops; exit 3", &cwd).unwrap();
        let done = registry.wait(&record.id, 5000).unwrap();
        assert_eq!(done.status, JobStatus::Exited);
        assert_eq!(done.exit_code, Some(3));
        assert!(registry.tail(&record.id, 4096).unwrap().contains("oops"));
    }

    #[test]
    fn kill_stops_running_job() {
        let (_root, registry) = registry("kill");
        let cwd = std::env::temp_dir();
        let record = registry.start("sleep 30", &cwd).unwrap();
        assert!(record.status.is_running());
        let killed = registry.kill(&record.id).unwrap();
        assert_eq!(killed.status, JobStatus::Killed);
        assert!(killed.ended_at_ms.is_some());
        assert!(!is_process_alive(record.pid));
        let again = registry.kill(&record.id).unwrap();
        assert_eq!(again.status, JobStatus::Killed);
    }

    #[test]
    #[cfg(unix)]
    fn kill_signals_a_pid_outside_its_process_group() {
        let (_root, registry) = registry("kill-fallback");
        let mut child = Command::new("sleep")
            .arg("30")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut record = sample_record("job-detached", pid, JobStatus::Running);
        record.pid_start = process_start_ticks(pid);
        registry.write_record(&record).unwrap();
        let killed = registry.kill("job-detached").unwrap();
        assert_eq!(killed.status, JobStatus::Killed);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut reaped = false;
        while std::time::Instant::now() < deadline {
            if child.try_wait().unwrap().is_some() {
                reaped = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !reaped {
            let _ = child.kill();
            let _ = child.wait();
        }
        assert!(
            reaped,
            "kill must stop a job whose pid is not a group leader"
        );
    }

    #[test]
    fn reconciles_exit_file_and_lost_process() {
        let (_root, registry) = registry("reconcile");
        let record = sample_record("job-exit", 0, JobStatus::Running);
        registry.write_record(&record).unwrap();
        fs::write(registry.exit_path("job-exit"), "7").unwrap();
        let reconciled = registry.get("job-exit").unwrap().unwrap();
        assert_eq!(reconciled.status, JobStatus::Exited);
        assert_eq!(reconciled.exit_code, Some(7));
        assert!(reconciled.ended_at_ms.is_some());
        let lost = sample_record("job-lost", 0, JobStatus::Running);
        registry.write_record(&lost).unwrap();
        let after = registry.get("job-lost").unwrap().unwrap();
        assert_eq!(after.status, JobStatus::Lost);
        assert!(after.ended_at_ms.is_some());
        let finished = sample_record("job-done", 0, JobStatus::Exited);
        registry.write_record(&finished).unwrap();
        assert_eq!(
            registry.get("job-done").unwrap().unwrap().status,
            JobStatus::Exited
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn reused_pid_is_reported_as_lost_after_restart() {
        let (_root, registry) = registry("pid-reuse");
        let own_pid = std::process::id();
        let mut reused = sample_record("job-reused", own_pid, JobStatus::Running);
        reused.pid_start = Some(0);
        registry.write_record(&reused).unwrap();
        let reconciled = registry.get("job-reused").unwrap().unwrap();
        assert_eq!(reconciled.status, JobStatus::Lost);
        assert!(reconciled.ended_at_ms.is_some());

        let mut living = sample_record("job-living", own_pid, JobStatus::Running);
        living.pid_start = process_start_ticks(own_pid);
        registry.write_record(&living).unwrap();
        let reconciled = registry.get("job-living").unwrap().unwrap();
        assert_eq!(reconciled.status, JobStatus::Running);
    }

    #[test]
    fn recovers_jobs_from_disk_after_restart() {
        let (_root, registry) = registry("restart");
        let finished = registry.start("printf hello", Path::new(".")).unwrap();
        let done = registry.wait(&finished.id, 10_000).unwrap();
        assert_eq!(done.status, JobStatus::Exited);
        assert_eq!(done.exit_code, Some(0));
        let running = registry.start("sleep 30", Path::new(".")).unwrap();
        let restarted = JobRegistry::new(registry.root());
        let jobs = restarted.list().unwrap();
        let listed_done = jobs
            .iter()
            .find(|job| job.id == finished.id)
            .expect("finished job kept after restart");
        assert_eq!(listed_done.status, JobStatus::Exited);
        assert_eq!(listed_done.exit_code, Some(0));
        assert!(restarted.tail(&finished.id, 100).unwrap().contains("hello"));
        let listed_running = jobs
            .iter()
            .find(|job| job.id == running.id)
            .expect("running job kept after restart");
        assert_eq!(listed_running.status, JobStatus::Running);
        let killed = restarted.kill(&running.id).unwrap();
        assert_eq!(killed.status, JobStatus::Killed);
        let after = restarted.get(&running.id).unwrap().unwrap();
        assert!(!after.status.is_running());
    }

    #[test]
    fn tail_and_tail_after_respect_offsets_and_caps() {
        let (_root, registry) = registry("tail");
        fs::create_dir_all(registry.root()).unwrap();
        fs::write(registry.log_path("job-tail"), "0123456789").unwrap();
        assert_eq!(registry.tail("job-tail", 4).unwrap(), "6789");
        assert_eq!(registry.tail("job-tail", 100).unwrap(), "0123456789");
        assert_eq!(registry.tail("job-tail", 0).unwrap(), "9");
        assert_eq!(
            registry.tail_after("job-tail", 6, 100).unwrap(),
            ("6789".to_string(), 10)
        );
        assert_eq!(
            registry.tail_after("job-tail", 100, 100).unwrap(),
            (String::new(), 10)
        );
        assert_eq!(
            registry.tail_after("job-tail", 0, 3).unwrap(),
            ("789".to_string(), 10)
        );
    }

    #[test]
    fn list_is_sorted_newest_first_and_validates_ids() {
        let (_root, registry) = registry("list");
        let mut older = sample_record("job-older", 0, JobStatus::Exited);
        older.started_at_ms = 100;
        let mut newer = sample_record("job-newer", 0, JobStatus::Exited);
        newer.started_at_ms = 500;
        registry.write_record(&older).unwrap();
        registry.write_record(&newer).unwrap();
        fs::write(registry.root().join("ignored.txt"), "x").unwrap();
        fs::write(registry.root().join("bad id.json"), "{}").unwrap();
        let listed = registry.list().unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].id, "job-newer");
        assert_eq!(listed[1].id, "job-older");
    }

    #[test]
    fn wait_returns_when_the_timeout_expires() {
        let (_root, registry) = registry("wait-timeout");
        let record = registry.start("sleep 30", Path::new(".")).unwrap();
        let started = std::time::Instant::now();
        let waiting = registry.wait(&record.id, 150).unwrap();
        assert_eq!(waiting.status, JobStatus::Running);
        assert!(started.elapsed().as_millis() >= 100);
        assert!(registry
            .running()
            .unwrap()
            .iter()
            .any(|job| job.id == record.id));
        registry.kill(&record.id).unwrap();
        let missing = registry.wait("job-missing", 50);
        assert!(matches!(missing, Err(JobError::NotFound(_))));
    }

    #[test]
    fn running_only_lists_live_jobs() {
        let (_root, registry) = registry("running");
        let live = registry.start("sleep 30", Path::new(".")).unwrap();
        let done = registry.start("printf done", Path::new(".")).unwrap();
        registry.wait(&done.id, 10_000).unwrap();
        let running = registry.running().unwrap();
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].id, live.id);
        registry.kill(&live.id).unwrap();
    }

    #[test]
    fn missing_logs_and_finished_kills_are_harmless() {
        let (_root, registry) = registry("missing");
        assert_eq!(registry.tail("job-absent", 64).unwrap(), "");
        assert_eq!(
            registry.tail_after("job-absent", 7, 64).unwrap(),
            (String::new(), 7)
        );
        let finished = sample_record("job-finished", 0, JobStatus::Exited);
        registry.write_record(&finished).unwrap();
        let killed = registry.kill("job-finished").unwrap();
        assert_eq!(killed.status, JobStatus::Exited);
        assert_eq!(killed.exit_code, None);
    }

    #[test]
    fn list_is_empty_before_the_first_job_and_skips_bad_records() {
        let (_root, registry) = registry("empty");
        assert!(registry.list().unwrap().is_empty());
        fs::create_dir_all(registry.root()).unwrap();
        fs::write(registry.root().join("job-broken.json"), "not json").unwrap();
        let healthy = sample_record("job-healthy", 0, JobStatus::Exited);
        registry.write_record(&healthy).unwrap();
        let listed = registry.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "job-healthy");
        assert!(matches!(registry.get("job-broken"), Err(JobError::Io(_))));
    }

    #[test]
    fn clear_finished_drops_records_and_exit_files() {
        let (_root, registry) = registry("clear");
        let finishing = registry.start("printf done", Path::new(".")).unwrap();
        registry.wait(&finishing.id, 10_000).unwrap();
        let live = registry.start("sleep 30", Path::new(".")).unwrap();
        let removed = registry.clear_finished().unwrap();
        assert_eq!(removed, 1);
        assert!(registry.get(&finishing.id).unwrap().is_none());
        assert!(!registry.exit_path(&finishing.id).exists());
        assert!(registry.get(&live.id).unwrap().is_some());
        registry.kill(&live.id).unwrap();
    }

    #[test]
    fn tail_reads_after_an_offset_that_exceeds_the_log() {
        let (_root, registry) = registry("tail-offset");
        fs::create_dir_all(registry.root()).unwrap();
        fs::write(registry.log_path("job-offset"), "abcdef").unwrap();
        let (text, offset) = registry.tail_after("job-offset", 999, 10).unwrap();
        assert_eq!(text, "");
        assert_eq!(offset, 6);
        let (text, offset) = registry.tail_after("job-offset", 3, 2).unwrap();
        assert_eq!(text, "ef");
        assert_eq!(offset, 6);
    }

    #[test]
    fn record_round_trips_json_with_optional_fields() {
        let record = sample_record("job-json", 42, JobStatus::Running);
        let body = serde_json::to_string(&record).unwrap();
        let parsed: JobRecord = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed, record);
        let minimal = r#"{"id":"j","command":"c","cwd":"/","pid":1,"started_at_ms":2,"status":"running","log_path":"l"}"#;
        let parsed: JobRecord = serde_json::from_str(minimal).unwrap();
        assert_eq!(parsed.ended_at_ms, None);
        assert_eq!(parsed.exit_code, None);
    }
}
