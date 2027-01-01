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
        let base = format!("job-{:x}-{:x}", now_ms(), std::process::id());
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
        let mut child = builder.spawn()?;
        let pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        let record = JobRecord {
            id: id.clone(),
            command: command.to_string(),
            cwd: cwd.to_string_lossy().to_string(),
            pid,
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
        let body = serde_json::to_string_pretty(record)
            .map_err(|err| JobError::Io(err.to_string()))?;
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
            if let Some(record) = self.get(id)? {
                records.push(record);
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

    pub fn tail_after(&self, id: &str, offset: u64, max_bytes: usize) -> Result<(String, u64), JobError> {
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
            return Ok((
                String::from_utf8_lossy(&buffer).into_owned(),
                len,
            ));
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
                if !is_process_alive(record.pid) {
                    libc::kill(pid, libc::SIGTERM);
                }
            }
            if !self.wait_for_exit(id, 1500) {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                    if !is_process_alive(record.pid) {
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
