use crate::atomic_file::{write_atomic_bytes, FileLock};
use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

pub const MAX_KNOWLEDGE_ENTRIES: usize = 2000;
pub const MAX_KNOWLEDGE_TEXT_CHARS: usize = 4000;
pub const MAX_INGEST_FILE_BYTES: u64 = 512_000;
pub const MAX_INGEST_CHUNK_CHARS: usize = 1200;
pub const MAX_INGEST_FILES: usize = 2000;
pub const DOC_TAG: &str = "doc";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum KnowledgeScope {
    Global,
    #[default]
    Project,
}

impl KnowledgeScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "global" | "user" => Some(Self::Global),
            "project" | "repo" | "local" => Some(Self::Project),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnowledgeEntry {
    pub id: String,
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(skip)]
    pub scope: KnowledgeScope,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgePaths {
    pub global: PathBuf,
    pub project: PathBuf,
}

impl KnowledgePaths {
    pub fn resolve(project_root: &Path) -> Self {
        Self {
            global: crate::paths().config_dir.join("knowledge.json"),
            project: project_root.join(".tippletree").join("knowledge.json"),
        }
    }

    pub fn with_global(mut self, global: impl Into<PathBuf>) -> Self {
        self.global = global.into();
        self
    }
}

#[derive(Debug)]
pub enum KnowledgeError {
    Io(String),
    Invalid(String),
    Full(usize),
}

impl fmt::Display for KnowledgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "knowledge io error: {message}"),
            Self::Invalid(message) => write!(f, "invalid knowledge entry: {message}"),
            Self::Full(limit) => write!(f, "knowledge store is full (max {limit} entries)"),
        }
    }
}

impl std::error::Error for KnowledgeError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnowledgeHit {
    pub entry: KnowledgeEntry,
    pub score: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IngestReport {
    pub files_scanned: usize,
    pub files_ingested: usize,
    pub chunks_added: usize,
    pub chunks_unchanged: usize,
    pub entries_removed: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct KnowledgeFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    entries: Vec<KnowledgeEntry>,
}

fn default_version() -> u32 {
    1
}

#[derive(Debug, Clone)]
pub struct KnowledgeStore {
    paths: KnowledgePaths,
}

impl KnowledgeStore {
    pub fn new(paths: KnowledgePaths) -> Self {
        Self { paths }
    }

    pub fn from_project_root(project_root: impl AsRef<Path>) -> Self {
        Self::new(KnowledgePaths::resolve(project_root.as_ref()))
    }

    pub fn paths(&self) -> &KnowledgePaths {
        &self.paths
    }

    pub fn path_for(&self, scope: KnowledgeScope) -> &Path {
        match scope {
            KnowledgeScope::Global => &self.paths.global,
            KnowledgeScope::Project => &self.paths.project,
        }
    }

    pub fn list(&self) -> Result<Vec<KnowledgeEntry>, KnowledgeError> {
        let mut entries = self.read_scope(KnowledgeScope::Global)?;
        entries.extend(self.read_scope(KnowledgeScope::Project)?);
        Ok(entries)
    }

    pub fn list_scope(&self, scope: KnowledgeScope) -> Result<Vec<KnowledgeEntry>, KnowledgeError> {
        self.read_scope(scope)
    }

    pub fn add(
        &self,
        scope: KnowledgeScope,
        text: &str,
        tags: &[String],
        source: Option<&str>,
    ) -> Result<KnowledgeEntry, KnowledgeError> {
        let normalized = normalize_text(text);
        validate_text(&normalized)?;
        let _lock = FileLock::acquire(self.path_for(scope)).map_err(KnowledgeError::Io)?;
        let mut entries = self.read_scope(scope)?;
        if let Some(existing) = entries.iter().find(|entry| entry.text == normalized) {
            return Ok(existing.clone());
        }
        if entries.len() >= MAX_KNOWLEDGE_ENTRIES {
            return Err(KnowledgeError::Full(MAX_KNOWLEDGE_ENTRIES));
        }
        let now = now_secs();
        let entry = KnowledgeEntry {
            id: entry_id(scope, &normalized, source),
            text: normalized,
            tags: normalize_tags(tags),
            source: source
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            created_at: now,
            updated_at: now,
            scope,
        };
        entries.push(entry.clone());
        self.write_scope(scope, &entries)?;
        Ok(entry)
    }

    pub fn remove(
        &self,
        scope: Option<KnowledgeScope>,
        target: &str,
    ) -> Result<usize, KnowledgeError> {
        let needle = target.trim().to_lowercase();
        if needle.is_empty() {
            return Err(KnowledgeError::Invalid("target is empty".to_string()));
        }
        let scopes: Vec<KnowledgeScope> = match scope {
            Some(scope) => vec![scope],
            None => vec![KnowledgeScope::Global, KnowledgeScope::Project],
        };
        let mut removed = 0;
        for scope in scopes {
            let _lock = FileLock::acquire(self.path_for(scope)).map_err(KnowledgeError::Io)?;
            let mut entries = self.read_scope(scope)?;
            let before = entries.len();
            entries.retain(|entry| {
                entry.id.to_lowercase() != needle
                    && entry.text.to_lowercase() != needle
                    && !entry.text.to_lowercase().contains(&needle)
            });
            if entries.len() != before {
                removed += before - entries.len();
                self.write_scope(scope, &entries)?;
            }
        }
        Ok(removed)
    }

    pub fn search(
        &self,
        query: &str,
        scope: Option<KnowledgeScope>,
        limit: usize,
    ) -> Result<Vec<KnowledgeHit>, KnowledgeError> {
        let tokens = query_tokens(query);
        if tokens.is_empty() {
            return Err(KnowledgeError::Invalid("query is empty".to_string()));
        }
        let entries = match scope {
            Some(scope) => self.read_scope(scope)?,
            None => self.list()?,
        };
        let query_lower = query.trim().to_lowercase();
        let mut hits: Vec<KnowledgeHit> = Vec::new();
        for entry in entries {
            let score = score_entry(&entry, &tokens, &query_lower);
            if score > 0 {
                hits.push(KnowledgeHit { entry, score });
            }
        }
        hits.sort_by(|a, b| {
            b.score
                .cmp(&a.score)
                .then_with(|| b.entry.updated_at.cmp(&a.entry.updated_at))
                .then_with(|| a.entry.id.cmp(&b.entry.id))
        });
        if hits.len() > limit {
            hits.truncate(limit);
        }
        Ok(hits)
    }

    pub fn ingest_docs(
        &self,
        root: &Path,
        scope: KnowledgeScope,
    ) -> Result<IngestReport, KnowledgeError> {
        let files = collect_doc_files(root);
        let mut report = IngestReport {
            files_scanned: files.len(),
            ..IngestReport::default()
        };
        let _lock = FileLock::acquire(self.path_for(scope)).map_err(KnowledgeError::Io)?;
        let mut entries = self.read_scope(scope)?;
        let mut seen_sources: BTreeSet<String> = BTreeSet::new();
        let now = now_secs();
        for file in files {
            let rel = match file.strip_prefix(root) {
                Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            let bytes = match fs::read(&file) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            if bytes.len() as u64 > MAX_INGEST_FILE_BYTES {
                continue;
            }
            let contents = String::from_utf8_lossy(&bytes).into_owned();
            let ext = file
                .extension()
                .and_then(|value| value.to_str())
                .unwrap_or("txt")
                .to_lowercase();
            let chunks = chunk_markdown(&contents);
            if chunks.is_empty() {
                continue;
            }
            seen_sources.insert(rel.clone());
            let mut kept_texts: BTreeSet<String> = BTreeSet::new();
            let mut changed = false;
            for chunk in chunks {
                let normalized = normalize_text(&chunk);
                if normalized.is_empty() || normalized.chars().count() > MAX_KNOWLEDGE_TEXT_CHARS {
                    continue;
                }
                kept_texts.insert(normalized.clone());
                if entries.iter().any(|entry| {
                    entry.text == normalized && entry.source.as_deref() == Some(rel.as_str())
                }) {
                    report.chunks_unchanged += 1;
                    continue;
                }
                if entries.len() >= MAX_KNOWLEDGE_ENTRIES {
                    report.truncated = true;
                    break;
                }
                entries.push(KnowledgeEntry {
                    id: entry_id(scope, &normalized, Some(&rel)),
                    text: normalized,
                    tags: vec![DOC_TAG.to_string(), ext.clone()],
                    source: Some(rel.clone()),
                    created_at: now,
                    updated_at: now,
                    scope,
                });
                report.chunks_added += 1;
                changed = true;
            }
            let before_file = entries.len();
            entries.retain(|entry| {
                let is_doc = entry.tags.iter().any(|tag| tag == DOC_TAG);
                if !is_doc || entry.source.as_deref() != Some(rel.as_str()) {
                    return true;
                }
                kept_texts.contains(&entry.text)
            });
            report.entries_removed += before_file - entries.len();
            if changed {
                report.files_ingested += 1;
            }
        }
        let before = entries.len();
        entries.retain(|entry| {
            let is_doc = entry.tags.iter().any(|tag| tag == DOC_TAG);
            if !is_doc {
                return true;
            }
            match &entry.source {
                Some(source) => seen_sources.contains(source),
                None => false,
            }
        });
        report.entries_removed += before - entries.len();
        self.write_scope(scope, &entries)?;
        Ok(report)
    }

    pub fn prompt(&self, query: &str, limit: usize, max_bytes: usize) -> String {
        let Ok(hits) = self.search(query, None, limit) else {
            return String::new();
        };
        format_hits(&hits, max_bytes)
    }

    fn read_scope(&self, scope: KnowledgeScope) -> Result<Vec<KnowledgeEntry>, KnowledgeError> {
        let path = self.path_for(scope);
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(KnowledgeError::Io(err.to_string())),
        };
        let file: KnowledgeFile = serde_json::from_slice(&bytes)
            .map_err(|err| KnowledgeError::Invalid(err.to_string()))?;
        Ok(file
            .entries
            .into_iter()
            .map(|mut entry| {
                entry.scope = scope;
                entry
            })
            .collect())
    }

    fn write_scope(
        &self,
        scope: KnowledgeScope,
        entries: &[KnowledgeEntry],
    ) -> Result<(), KnowledgeError> {
        let path = self.path_for(scope);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| KnowledgeError::Io(err.to_string()))?;
        }
        let file = KnowledgeFile {
            version: 1,
            entries: entries.to_vec(),
        };
        let data =
            serde_json::to_vec_pretty(&file).map_err(|err| KnowledgeError::Io(err.to_string()))?;
        write_atomic_bytes(path, &data).map_err(KnowledgeError::Io)
    }
}

pub fn format_hits(hits: &[KnowledgeHit], max_bytes: usize) -> String {
    let mut out = String::new();
    for hit in hits {
        let mut line = format!("- [{}", hit.entry.scope.as_str());
        if let Some(source) = &hit.entry.source {
            line.push_str(&format!(" | {source}"));
        }
        if !hit.entry.tags.is_empty() {
            line.push_str(&format!(" | {}", hit.entry.tags.join(",")));
        }
        line.push_str("] ");
        line.push_str(&hit.entry.text.replace('\n', " "));
        line.push('\n');
        if out.len() + line.len() > max_bytes && !out.is_empty() {
            break;
        }
        out.push_str(&line);
    }
    out
}

fn validate_text(normalized: &str) -> Result<(), KnowledgeError> {
    if normalized.is_empty() {
        return Err(KnowledgeError::Invalid("entry is empty".to_string()));
    }
    if normalized.chars().count() > MAX_KNOWLEDGE_TEXT_CHARS {
        return Err(KnowledgeError::Invalid(format!(
            "entry exceeds {MAX_KNOWLEDGE_TEXT_CHARS} characters"
        )));
    }
    Ok(())
}

pub fn normalize_text(text: &str) -> String {
    text.lines()
        .map(|line| line.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn normalize_tags(tags: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for tag in tags {
        let value = tag.trim().to_lowercase();
        if value.is_empty() {
            continue;
        }
        if seen.insert(value.clone()) {
            out.push(value);
        }
    }
    out
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn entry_id(scope: KnowledgeScope, text: &str, source: Option<&str>) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mut feed = |value: &str| {
        for byte in value.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    };
    feed(scope.as_str());
    feed("\n");
    feed(source.unwrap_or(""));
    feed("\n");
    feed(text);
    format!("k{:016x}", hash)
}

fn query_tokens(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for token in query.lowercase_split() {
        if token.len() >= 2 && !tokens.contains(&token) {
            tokens.push(token);
        }
    }
    tokens
}

trait LowercaseSplit {
    fn lowercase_split(&self) -> Vec<String>;
}

impl LowercaseSplit for str {
    fn lowercase_split(&self) -> Vec<String> {
        self.to_lowercase()
            .split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
            .map(|value| value.trim_matches('-').to_string())
            .filter(|value| !value.is_empty())
            .collect()
    }
}

fn score_entry(entry: &KnowledgeEntry, tokens: &[String], query_lower: &str) -> usize {
    let text = entry.text.to_lowercase();
    let mut score = 0;
    if query_lower.len() >= 2 && text.contains(query_lower) {
        score += 5;
    }
    for token in tokens {
        let count = text.matches(token.as_str()).count();
        if count > 0 {
            score += 2 * count.min(5);
        }
        if entry.tags.iter().any(|tag| tag.contains(token.as_str())) {
            score += 3;
        }
        if let Some(source) = &entry.source {
            if source.to_lowercase().contains(token.as_str()) {
                score += 2;
            }
        }
    }
    score
}

fn collect_doc_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth > 8 || files.len() >= MAX_INGEST_FILES {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        for path in paths.into_iter().rev() {
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                if matches!(
                    name,
                    "target" | "node_modules" | "vendor" | "dist" | "build" | "coverage" | "out"
                ) {
                    continue;
                }
                stack.push((path, depth + 1));
                continue;
            }
            if !path.is_file() || files.len() >= MAX_INGEST_FILES {
                continue;
            }
            let is_doc = match path.extension().and_then(|value| value.to_str()) {
                Some(ext) => matches!(
                    ext.to_lowercase().as_str(),
                    "md" | "mdx" | "rst" | "txt" | "adoc"
                ),
                None => false,
            };
            if is_doc {
                files.push(path);
            }
        }
    }
    files.sort();
    files
}

fn chunk_markdown(contents: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        let is_heading =
            trimmed.starts_with('#') && trimmed.chars().filter(|c| *c == '#').count() <= 6;
        if is_heading && !current.trim().is_empty() {
            flush_chunk(&mut chunks, &mut current);
        }
        if !current.is_empty() {
            current.push('\n');
        }
        current.push_str(line);
        if current.chars().count() >= MAX_INGEST_CHUNK_CHARS {
            flush_chunk(&mut chunks, &mut current);
        }
    }
    flush_chunk(&mut chunks, &mut current);
    chunks
}

fn flush_chunk(chunks: &mut Vec<String>, current: &mut String) {
    let trimmed = current.trim();
    if trimmed.is_empty() {
        current.clear();
        return;
    }
    for piece in split_long_chunk(trimmed) {
        chunks.push(piece.to_string());
    }
    current.clear();
}

fn split_long_chunk(text: &str) -> Vec<&str> {
    if text.chars().count() <= MAX_KNOWLEDGE_TEXT_CHARS {
        return vec![text];
    }
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut count = 0;
    for (index, ch) in text.char_indices() {
        if count >= MAX_KNOWLEDGE_TEXT_CHARS {
            pieces.push(text[start..index].trim());
            start = index;
            count = 0;
        }
        if ch == '\n' && count > MAX_KNOWLEDGE_TEXT_CHARS / 2 {
            pieces.push(text[start..index].trim());
            start = index + ch.len_utf8();
            count = 0;
            continue;
        }
        count += 1;
    }
    if start < text.len() {
        pieces.push(text[start..].trim());
    }
    pieces
        .into_iter()
        .filter(|piece| !piece.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_store(label: &str) -> (KnowledgeStore, PathBuf) {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-knowledge-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = KnowledgeStore::new(KnowledgePaths {
            global: dir.join("global").join("knowledge.json"),
            project: dir.join("project").join("knowledge.json"),
        });
        (store, dir)
    }

    #[test]
    fn concurrent_adds_keep_every_entry() {
        let (store, dir) = temp_store("concurrent");
        let mut handles = Vec::new();
        for index in 0..12 {
            let store = store.clone();
            handles.push(std::thread::spawn(move || {
                for round in 0..3 {
                    store
                        .add(
                            KnowledgeScope::Project,
                            &format!("fact {index}-{round} about the build"),
                            &[],
                            None,
                        )
                        .unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let entries = store.list_scope(KnowledgeScope::Project).unwrap();
        assert_eq!(entries.len(), 36);
        let path = store.path_for(KnowledgeScope::Project).to_path_buf();
        assert!(!crate::atomic_file::lock_path_for(&path).exists());
        let parsed: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(parsed["entries"].as_array().unwrap().len(), 36);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_searches_and_removes_entries() {
        let (store, dir) = temp_store("search");
        let added = store
            .add(
                KnowledgeScope::Project,
                "The release script writes artifacts into dist/",
                &["release".to_string(), "build".to_string()],
                Some("AGENTS.md"),
            )
            .unwrap();
        assert!(added.id.starts_with('k'));
        assert_eq!(
            store
                .add(
                    KnowledgeScope::Project,
                    "The release script writes artifacts into dist/",
                    &[],
                    None,
                )
                .unwrap()
                .id,
            added.id
        );
        let hits = store.search("release artifacts", None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].score > 0);
        let hits = store
            .search("release", Some(KnowledgeScope::Global), 5)
            .unwrap();
        assert!(hits.is_empty());
        let removed = store
            .remove(Some(KnowledgeScope::Project), "artifacts")
            .unwrap();
        assert_eq!(removed, 1);
        assert!(store.list().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ingests_markdown_chunks_and_replaces_changed_docs() {
        let (store, dir) = temp_store("ingest");
        let docs = dir.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(
            docs.join("guide.md"),
            "# Setup\n\nRun cargo build to compile the workspace.\n\n# Deploy\n\nUse the release script for deployment.\n",
        )
        .unwrap();
        fs::write(dir.join("skip.bin"), [0u8, 1, 2]).unwrap();
        let report = store.ingest_docs(&dir, KnowledgeScope::Project).unwrap();
        assert_eq!(report.files_scanned, 1);
        assert!(report.chunks_added >= 1);
        let entries = store.list_scope(KnowledgeScope::Project).unwrap();
        assert!(entries
            .iter()
            .any(|entry| entry.source.as_deref() == Some("docs/guide.md")));
        assert!(entries
            .iter()
            .all(|entry| entry.tags.contains(&DOC_TAG.to_string())));
        fs::write(
            docs.join("guide.md"),
            "# Setup\n\nRun cargo build to compile the workspace, then run cargo test.\n",
        )
        .unwrap();
        let report = store.ingest_docs(&dir, KnowledgeScope::Project).unwrap();
        assert!(report.entries_removed >= 1);
        let hits = store.search("deployment", None, 5).unwrap();
        assert!(hits.is_empty());
        let hits = store.search("cargo test", None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn identical_doc_chunks_stay_indexed_per_source() {
        let (store, dir) = temp_store("duplicate-chunks");
        let docs = dir.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let shared = "# Shared\n\nRun cargo build to compile the workspace.\n";
        fs::write(docs.join("first.md"), shared).unwrap();
        fs::write(docs.join("second.md"), shared).unwrap();
        store.ingest_docs(&dir, KnowledgeScope::Project).unwrap();
        let entries = store.list_scope(KnowledgeScope::Project).unwrap();
        assert!(
            entries
                .iter()
                .any(|entry| entry.source.as_deref() == Some("docs/second.md")),
            "{entries:?}"
        );
        fs::remove_file(docs.join("first.md")).unwrap();
        store.ingest_docs(&dir, KnowledgeScope::Project).unwrap();
        let entries = store.list_scope(KnowledgeScope::Project).unwrap();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].source.as_deref(), Some("docs/second.md"));
        assert!(entries[0].text.contains("cargo build"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn scopes_parse_and_errors_format() {
        assert_eq!(KnowledgeScope::Global.as_str(), "global");
        assert_eq!(KnowledgeScope::Project.as_str(), "project");
        assert_eq!(KnowledgeScope::default(), KnowledgeScope::Project);
        assert_eq!(
            KnowledgeScope::parse(" USER "),
            Some(KnowledgeScope::Global)
        );
        assert_eq!(KnowledgeScope::parse("repo"), Some(KnowledgeScope::Project));
        assert_eq!(
            KnowledgeScope::parse("local"),
            Some(KnowledgeScope::Project)
        );
        assert_eq!(KnowledgeScope::parse("other"), None);
        assert!(KnowledgeError::Io("disk".to_string())
            .to_string()
            .contains("disk"));
        assert!(KnowledgeError::Invalid("bad".to_string())
            .to_string()
            .contains("bad"));
        assert!(KnowledgeError::Full(2000).to_string().contains("2000"));
    }

    #[test]
    fn paths_resolve_and_scope_lookup() {
        let (_store, dir) = temp_store("paths");
        let root = dir.join("project-root");
        let paths = KnowledgePaths::resolve(&root).with_global(dir.join("custom-global.json"));
        assert_eq!(paths.global, dir.join("custom-global.json"));
        assert_eq!(
            paths.project,
            root.join(".tippletree").join("knowledge.json")
        );
        let store = KnowledgeStore::new(paths);
        assert_eq!(store.path_for(KnowledgeScope::Global), store.paths().global);
        assert_eq!(
            store.path_for(KnowledgeScope::Project),
            store.paths().project
        );
    }

    #[test]
    fn tags_search_limits_and_prompt_formatting() {
        let (store, dir) = temp_store("prompt");
        let entry = store
            .add(
                KnowledgeScope::Project,
                "Deploy pipeline uses release tags",
                &[
                    "Release".to_string(),
                    "release".to_string(),
                    " ".to_string(),
                    "Deploy".to_string(),
                ],
                Some(" docs/release.md "),
            )
            .unwrap();
        assert_eq!(
            entry.tags,
            vec!["release".to_string(), "deploy".to_string()]
        );
        assert_eq!(entry.source.as_deref(), Some("docs/release.md"));
        store
            .add(
                KnowledgeScope::Project,
                "Unrelated note about tests",
                &[],
                None,
            )
            .unwrap();
        let hits = store.search("release tag", None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].score >= 5);
        assert!(store
            .search("release", Some(KnowledgeScope::Global), 5)
            .unwrap()
            .is_empty());
        assert!(store.search("", None, 5).is_err());
        assert!(store.search("   ", None, 5).is_err());
        assert!(store.remove(None, "   ").is_err());
        let limited = store.search("release tests", None, 1).unwrap();
        assert_eq!(limited.len(), 1);
        let prompt = store.prompt("release", 5, 500);
        assert!(prompt.contains("[project | docs/release.md | release,deploy]"));
        assert!(store.prompt("", 5, 500).is_empty());
        let formatted = format_hits(&hits, 0);
        assert!(formatted.contains("Deploy pipeline uses release tags"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn chunking_and_doc_collection_skip_ignored_paths() {
        let (store, dir) = temp_store("chunks");
        let chunks = chunk_markdown("# One\nbody\n## Two\nmore");
        assert_eq!(chunks.len(), 2);
        assert!(chunks[0].starts_with("# One"));
        assert!(chunks[1].starts_with("## Two"));
        let long = "x".repeat(MAX_KNOWLEDGE_TEXT_CHARS + 200);
        let pieces = chunk_markdown(&long);
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().all(|piece| !piece.is_empty()));

        fs::write(dir.join("keep.md"), "# Keep\nDocumentation text").unwrap();
        fs::write(dir.join("ignore.bin"), "binary").unwrap();
        fs::write(dir.join(".hidden.md"), "hidden").unwrap();
        fs::create_dir_all(dir.join("node_modules")).unwrap();
        fs::write(dir.join("node_modules").join("skip.md"), "skip").unwrap();
        let files = collect_doc_files(&dir);
        assert_eq!(files, vec![dir.join("keep.md")]);
        let report = store.ingest_docs(&dir, KnowledgeScope::Project).unwrap();
        assert_eq!(report.files_scanned, 1);
        assert_eq!(report.files_ingested, 1);
        let again = store.ingest_docs(&dir, KnowledgeScope::Project).unwrap();
        assert_eq!(again.files_ingested, 0);
        assert!(again.chunks_unchanged >= 1);
        fs::remove_file(dir.join("keep.md")).unwrap();
        let removed = store.ingest_docs(&dir, KnowledgeScope::Project).unwrap();
        assert!(removed.entries_removed >= 1);
        assert!(store
            .list_scope(KnowledgeScope::Project)
            .unwrap()
            .is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupted_store_reports_invalid_json() {
        let (store, dir) = temp_store("corrupt");
        let path = store.path_for(KnowledgeScope::Global).to_path_buf();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{not valid json").unwrap();
        assert!(matches!(
            store.list_scope(KnowledgeScope::Global),
            Err(KnowledgeError::Invalid(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_and_oversized_entries() {
        let (store, dir) = temp_store("limits");
        assert!(store
            .add(KnowledgeScope::Project, "   ", &[], None)
            .is_err());
        let long = "x".repeat(MAX_KNOWLEDGE_TEXT_CHARS + 1);
        assert!(store
            .add(KnowledgeScope::Project, &long, &[], None)
            .is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
