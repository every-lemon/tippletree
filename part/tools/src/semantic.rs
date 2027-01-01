use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tipple_config::SemanticSearchConfig;

pub const INDEX_VERSION: u32 = 1;
pub const INDEX_DIR: &str = "semantic";
pub const INDEX_FILE: &str = "index.json";
pub const MAX_INDEX_FILES: usize = 5000;
const SNIPPET_CHARS: usize = 180;
const MAX_CHUNK_CHARS: usize = 4000;
const EMBED_BATCH: usize = 8;

const SKIPPED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    "vendor",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".cache",
];

const STOPWORDS: &[&str] = &[
    "the", "and", "for", "with", "this", "that", "from", "into", "are", "was", "were", "have",
    "has", "not", "but", "its", "you", "your", "our", "let", "mut", "pub", "fn", "struct", "impl",
    "enum", "trait", "return", "self", "true", "false", "none", "some", "ok", "err", "use", "mod",
    "const", "static", "where", "impl", "async", "await",
];

#[derive(Debug)]
pub enum SemanticError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Invalid(String),
    Request(String),
}

impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "semantic index io error at {}: {source}", path.display())
            }
            Self::Invalid(message) => write!(f, "semantic search: {message}"),
            Self::Request(message) => {
                write!(f, "semantic search embedding request failed: {message}")
            }
        }
    }
}

impl std::error::Error for SemanticError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chunk {
    pub start_line: usize,
    pub end_line: usize,
    pub symbol: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChunkEntry {
    pub start_line: usize,
    pub end_line: usize,
    pub symbol: Option<String>,
    pub text: String,
    pub embedding: Option<Vec<f32>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub size: u64,
    pub modified_ms: u64,
    pub hash: u64,
    pub chunks: Vec<ChunkEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SemanticIndex {
    pub version: u32,
    pub root: String,
    pub head: Option<String>,
    pub backend: String,
    pub files: BTreeMap<String, FileEntry>,
}

impl SemanticIndex {
    fn fresh(root: &str, backend: &str) -> Self {
        Self {
            version: INDEX_VERSION,
            root: root.to_string(),
            head: None,
            backend: backend.to_string(),
            files: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefreshStats {
    pub files_indexed: usize,
    pub files_reused: usize,
    pub files_updated: usize,
    pub files_removed: usize,
    pub files_skipped: usize,
    pub chunks: usize,
    pub chunks_embedded: usize,
    pub rebuilt: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SemanticHit {
    pub path: String,
    pub start_line: usize,
    pub end_line: usize,
    pub symbol: Option<String>,
    pub score: f32,
    pub snippet: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SemanticOutcome {
    pub hits: Vec<SemanticHit>,
    pub ranking: String,
    pub backend: String,
    pub stats: RefreshStats,
    pub warnings: Vec<String>,
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn index_path(state_dir: &Path, root: &Path) -> PathBuf {
    let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let key = format!("{:016x}", fnv1a(canonical.to_string_lossy().as_bytes()));
    state_dir.join(INDEX_DIR).join(key).join(INDEX_FILE)
}

pub fn load_index(state_dir: &Path, root: &Path) -> Option<SemanticIndex> {
    let path = index_path(state_dir, root);
    let contents = fs::read_to_string(path).ok()?;
    let index: SemanticIndex = serde_json::from_str(&contents).ok()?;
    if index.version != INDEX_VERSION {
        return None;
    }
    Some(index)
}

fn save_index(state_dir: &Path, root: &Path, index: &SemanticIndex) -> Result<(), SemanticError> {
    let path = index_path(state_dir, root);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| SemanticError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let contents =
        serde_json::to_string(index).map_err(|err| SemanticError::Invalid(err.to_string()))?;
    let temp = path.with_extension("json.tmp");
    fs::write(&temp, contents).map_err(|source| SemanticError::Io {
        path: temp.clone(),
        source,
    })?;
    fs::rename(&temp, &path).map_err(|source| SemanticError::Io {
        path: path.clone(),
        source,
    })
}

fn git_head(root: &Path) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let head = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if head.is_empty() {
        None
    } else {
        Some(head)
    }
}

pub fn list_index_files(root: &Path) -> Vec<String> {
    if let Ok(output) = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "--cached", "--others", "--exclude-standard"])
        .output()
    {
        if output.status.success() {
            let mut files: Vec<String> = String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect();
            files.sort();
            files.dedup();
            return files;
        }
    }
    let mut files = Vec::new();
    walk_fallback(root, root, &mut files);
    files.sort();
    files
}

fn walk_fallback(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .collect();
    children.sort();
    for path in children {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if SKIPPED_DIRS.contains(&name) {
                continue;
            }
            walk_fallback(root, &path, out);
        } else if meta.is_file() {
            if let Ok(relative) = path.strip_prefix(root) {
                out.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(2048).any(|byte| *byte == 0)
}

fn modified_ms(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn symbol_at(line: &str) -> Option<String> {
    let trimmed = line.trim_start();
    if trimmed.is_empty()
        || trimmed.starts_with("//")
        || trimmed.starts_with("/*")
        || trimmed.starts_with('*')
    {
        return None;
    }
    let ends_like_definition =
        trimmed.contains('(') || trimmed.ends_with('{') || trimmed.ends_with(':');
    let mut tokens = trimmed.split_whitespace();
    let mut keyword = tokens.next()?;
    while matches!(
        keyword,
        "pub"
            | "async"
            | "unsafe"
            | "static"
            | "export"
            | "default"
            | "declare"
            | "public"
            | "private"
            | "protected"
            | "override"
            | "extern"
    ) {
        keyword = tokens.next()?;
    }
    let keyword_trimmed = keyword.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    if keyword_trimmed.starts_with("pub(") {
        keyword = tokens.next()?;
    }
    let is_definition_keyword = matches!(
        keyword,
        "fn" | "struct"
            | "enum"
            | "trait"
            | "impl"
            | "class"
            | "def"
            | "function"
            | "interface"
            | "func"
    );
    let is_value_keyword = matches!(keyword, "const" | "static" | "type" | "module" | "mod");
    if !is_definition_keyword && !is_value_keyword {
        return None;
    }
    if !ends_like_definition && !matches!(keyword, "struct" | "enum" | "trait" | "impl") {
        return None;
    }
    let raw_name = tokens.next()?;
    let name: String = raw_name
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    if name.is_empty() {
        return None;
    }
    if keyword == "impl" {
        Some(format!("impl {name}"))
    } else {
        Some(name)
    }
}

pub fn chunk_content(content: &str, chunk_lines: usize) -> Vec<Chunk> {
    let max_lines = chunk_lines.max(5);
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() {
        return Vec::new();
    }
    let mut boundaries: Vec<(usize, Option<String>)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if let Some(symbol) = symbol_at(line) {
            if index == 0 && boundaries.is_empty() {
                boundaries.push((0, Some(symbol)));
            } else {
                boundaries.push((index, Some(symbol)));
            }
        }
    }
    if boundaries.first().map(|(index, _)| *index).unwrap_or(1) != 0 {
        boundaries.insert(0, (0, None));
    }
    let mut chunks = Vec::new();
    for (position, (start, symbol)) in boundaries.iter().enumerate() {
        let end = boundaries
            .get(position + 1)
            .map(|(next, _)| *next)
            .unwrap_or(lines.len());
        if end <= *start {
            continue;
        }
        let mut offset = *start;
        while offset < end {
            let piece_end = (offset + max_lines).min(end);
            let mut trimmed_end = piece_end;
            while trimmed_end > offset && lines[trimmed_end - 1].trim().is_empty() {
                trimmed_end -= 1;
            }
            if trimmed_end > offset {
                let text: String = lines[offset..trimmed_end]
                    .join("\n")
                    .chars()
                    .take(MAX_CHUNK_CHARS)
                    .collect();
                if !text.trim().is_empty() {
                    chunks.push(Chunk {
                        start_line: offset + 1,
                        end_line: trimmed_end,
                        symbol: symbol.clone(),
                        text,
                    });
                }
            }
            offset = piece_end;
        }
    }
    chunks
}

fn split_camel(token: &str, out: &mut Vec<String>) {
    let mut current = String::new();
    let mut previous_lower = false;
    let chars: Vec<char> = token.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        let next_is_lower = chars
            .get(index + 1)
            .map(|next| next.is_lowercase())
            .unwrap_or(false);
        if ch.is_uppercase() && !current.is_empty() && (previous_lower || next_is_lower) {
            out.push(current.clone());
            current.clear();
        }
        previous_lower = ch.is_lowercase();
        current.push(ch.to_ascii_lowercase());
    }
    if !current.is_empty() {
        out.push(current);
    }
}

pub fn tokenize(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw in text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
        if raw.is_empty() {
            continue;
        }
        for part in raw.split('_') {
            if part.is_empty() {
                continue;
            }
            let mut pieces = Vec::new();
            split_camel(part, &mut pieces);
            for piece in pieces {
                if piece.len() >= 2 && !STOPWORDS.contains(&piece.as_str()) {
                    tokens.push(piece);
                }
            }
        }
    }
    tokens
}

pub fn fallback_scores(query: &str, path: &str, symbol: Option<&str>, text: &str) -> (f32, String) {
    let mut query_tokens: Vec<String> = Vec::new();
    for token in tokenize(query) {
        if !query_tokens.contains(&token) {
            query_tokens.push(token);
        }
    }
    if query_tokens.is_empty() {
        return (0.0, String::new());
    }
    let chunk_tokens = tokenize(text);
    let symbol_tokens: BTreeSet<String> = symbol
        .map(tokenize)
        .unwrap_or_default()
        .into_iter()
        .collect();
    let path_tokens: BTreeSet<String> = tokenize(path).into_iter().collect();
    let mut score = 0.0f32;
    let mut matched: Vec<String> = Vec::new();
    for query_token in &query_tokens {
        let tf = chunk_tokens
            .iter()
            .filter(|token| *token == query_token)
            .count()
            .min(3) as f32;
        let mut hit = false;
        if tf > 0.0 {
            score += tf;
            hit = true;
        }
        if symbol_tokens.contains(query_token) {
            score += 3.0;
            hit = true;
        }
        if path_tokens.contains(query_token) {
            score += 0.5;
            hit = true;
        }
        if hit {
            matched.push(query_token.clone());
        }
    }
    let lowered_query = query.trim().to_lowercase();
    let lowered_text = text.to_lowercase();
    if lowered_query.len() >= 3 && lowered_text.contains(&lowered_query) {
        score += 2.0;
    }
    if matched.is_empty() {
        return (score, String::new());
    }
    let mut reason = format!("matched: {}", matched.join(", "));
    if let Some(name) = symbol {
        let name_tokens = tokenize(name);
        if !name.is_empty() && matched.iter().any(|token| name_tokens.contains(token)) {
            reason.push_str(&format!(" (symbol {name})"));
        }
    }
    (score, reason)
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut norm_a = 0.0f32;
    let mut norm_b = 0.0f32;
    for (left, right) in a.iter().zip(b.iter()) {
        dot += left * right;
        norm_a += left * left;
        norm_b += right * right;
    }
    if norm_a == 0.0 || norm_b == 0.0 {
        return 0.0;
    }
    dot / (norm_a.sqrt() * norm_b.sqrt())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct EmbedBackend {
    kind: String,
    base_url: String,
    model: String,
}

impl EmbedBackend {
    fn label(&self) -> String {
        format!("{}:{}:{}", self.kind, self.base_url, self.model)
    }
}

fn resolve_backend(config: &SemanticSearchConfig) -> Result<Option<EmbedBackend>, SemanticError> {
    let backend = config.backend.trim().to_ascii_lowercase();
    let base_url = config
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let model = config
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match backend.as_str() {
        "fallback" | "off" | "lexical" | "none" => Ok(None),
        "ollama" | "llama.cpp" | "llamacpp" | "local" => Ok(Some(EmbedBackend {
            kind: "ollama".to_string(),
            base_url: base_url.unwrap_or("http://127.0.0.1:11434").to_string(),
            model: model.unwrap_or("nomic-embed-text").to_string(),
        })),
        "openai" => Ok(Some(EmbedBackend {
            kind: "openai".to_string(),
            base_url: base_url.unwrap_or("http://127.0.0.1:8080/v1").to_string(),
            model: model.unwrap_or("local").to_string(),
        })),
        "auto" => {
            if base_url.is_none() && model.is_none() {
                return Ok(None);
            }
            let url = base_url.unwrap_or("http://127.0.0.1:11434");
            let kind = if url.contains("/v1") {
                "openai"
            } else {
                "ollama"
            };
            Ok(Some(EmbedBackend {
                kind: kind.to_string(),
                base_url: url.to_string(),
                model: model
                    .unwrap_or(if kind == "openai" {
                        "local"
                    } else {
                        "nomic-embed-text"
                    })
                    .to_string(),
            }))
        }
        other => Err(SemanticError::Invalid(format!(
            "unknown backend `{other}` (expected auto, fallback, ollama, or openai)"
        ))),
    }
}

fn embed_texts(
    backend: &EmbedBackend,
    texts: &[String],
    timeout_ms: u64,
) -> Result<Vec<Vec<f32>>, String> {
    if texts.is_empty() {
        return Ok(Vec::new());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_millis(timeout_ms.max(100)))
        .build()
        .map_err(|err| err.to_string())?;
    match backend.kind.as_str() {
        "openai" => {
            let url = format!("{}/embeddings", backend.base_url.trim_end_matches('/'));
            let response = client
                .post(&url)
                .json(&serde_json::json!({"model": backend.model, "input": texts}))
                .send()
                .map_err(|err| err.to_string())?;
            if !response.status().is_success() {
                return Err(format!(
                    "embeddings endpoint returned {}",
                    response.status()
                ));
            }
            let value: serde_json::Value = response.json().map_err(|err| err.to_string())?;
            let data = value
                .get("data")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| "embeddings response missing data".to_string())?;
            let mut vectors = Vec::new();
            for item in data {
                let vector = item
                    .get("embedding")
                    .and_then(serde_json::Value::as_array)
                    .ok_or_else(|| "embedding item missing vector".to_string())?;
                let parsed: Vec<f32> = vector
                    .iter()
                    .filter_map(serde_json::Value::as_f64)
                    .map(|value| value as f32)
                    .collect();
                if parsed.is_empty() {
                    return Err("empty embedding vector".to_string());
                }
                vectors.push(parsed);
            }
            if vectors.len() != texts.len() {
                return Err(format!(
                    "expected {} embeddings, got {}",
                    texts.len(),
                    vectors.len()
                ));
            }
            Ok(vectors)
        }
        _ => {
            let url = format!("{}/api/embeddings", backend.base_url.trim_end_matches('/'));
            let mut vectors = Vec::new();
            for text in texts {
                let response = client
                    .post(&url)
                    .json(&serde_json::json!({"model": backend.model, "prompt": text}))
                    .send()
                    .map_err(|err| err.to_string())?;
                if !response.status().is_success() {
                    return Err(format!(
                        "embeddings endpoint returned {}",
                        response.status()
                    ));
                }
                let value: serde_json::Value = response.json().map_err(|err| err.to_string())?;
                let vector = value
                    .get("embedding")
                    .and_then(serde_json::Value::as_array)
                    .ok_or_else(|| "embeddings response missing embedding".to_string())?;
                let parsed: Vec<f32> = vector
                    .iter()
                    .filter_map(serde_json::Value::as_f64)
                    .map(|value| value as f32)
                    .collect();
                if parsed.is_empty() {
                    return Err("empty embedding vector".to_string());
                }
                vectors.push(parsed);
            }
            Ok(vectors)
        }
    }
}

pub fn refresh_index(
    root: &Path,
    state_dir: &Path,
    config: &SemanticSearchConfig,
    rebuild: bool,
    progress: Option<&dyn Fn(&str)>,
) -> Result<(SemanticIndex, RefreshStats), SemanticError> {
    let root = if root.is_file() {
        root.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        root.to_path_buf()
    };
    let canonical = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    if !canonical.is_dir() {
        return Err(SemanticError::Invalid(format!(
            "{} is not a directory",
            canonical.display()
        )));
    }
    let backend = resolve_backend(config)?;
    let backend_label = backend
        .as_ref()
        .map(EmbedBackend::label)
        .unwrap_or_else(|| "fallback".to_string());
    let mut stats = RefreshStats {
        rebuilt: rebuild,
        ..RefreshStats::default()
    };
    let mut index = if rebuild {
        SemanticIndex::fresh(&canonical.to_string_lossy(), &backend_label)
    } else {
        match load_index(state_dir, &canonical) {
            Some(existing) if existing.root == canonical.to_string_lossy() => existing,
            _ => SemanticIndex::fresh(&canonical.to_string_lossy(), &backend_label),
        }
    };
    if index.backend != backend_label {
        index.backend = backend_label.clone();
        for entry in index.files.values_mut() {
            for chunk in &mut entry.chunks {
                chunk.embedding = None;
            }
        }
    }
    index.head = git_head(&canonical);
    let mut previous = std::mem::take(&mut index.files);
    let mut files = list_index_files(&canonical);
    if files.len() > MAX_INDEX_FILES {
        files.truncate(MAX_INDEX_FILES);
        stats.warnings.push(format!(
            "indexed the first {MAX_INDEX_FILES} files; narrow the workspace to cover more"
        ));
    }
    let total = files.len();
    if let Some(report) = progress {
        report(&format!("semantic index: checking {total} files"));
    }
    let mut next_files: BTreeMap<String, FileEntry> = BTreeMap::new();
    for (position, relative) in files.iter().enumerate() {
        let full = canonical.join(relative);
        let Ok(meta) = fs::metadata(&full) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let modified = modified_ms(&meta);
        if size as usize > config.max_file_bytes {
            stats.files_skipped += 1;
            if let Some(old) = previous.remove(relative) {
                let _ = old;
            }
            continue;
        }
        let unchanged = previous
            .get(relative)
            .map(|old| !rebuild && old.size == size && old.modified_ms == modified)
            .unwrap_or(false);
        if unchanged {
            if let Some(old) = previous.remove(relative) {
                stats.files_reused += 1;
                next_files.insert(relative.clone(), old);
                continue;
            }
        }
        let bytes = match fs::read(&full) {
            Ok(bytes) => bytes,
            Err(_) => {
                stats.files_skipped += 1;
                previous.remove(relative);
                continue;
            }
        };
        if is_binary(&bytes) {
            stats.files_skipped += 1;
            previous.remove(relative);
            continue;
        }
        let hash = fnv1a(&bytes);
        let same_hash = previous
            .get(relative)
            .map(|old| !rebuild && old.hash == hash)
            .unwrap_or(false);
        if same_hash {
            if let Some(mut old) = previous.remove(relative) {
                old.size = size;
                old.modified_ms = modified;
                stats.files_reused += 1;
                next_files.insert(relative.clone(), old);
                continue;
            }
        }
        previous.remove(relative);
        let content = String::from_utf8_lossy(&bytes);
        let chunks: Vec<ChunkEntry> = chunk_content(&content, config.chunk_lines)
            .into_iter()
            .map(|chunk| ChunkEntry {
                start_line: chunk.start_line,
                end_line: chunk.end_line,
                symbol: chunk.symbol,
                text: chunk.text,
                embedding: None,
            })
            .collect();
        stats.files_indexed += 1;
        stats.files_updated += 1;
        next_files.insert(
            relative.clone(),
            FileEntry {
                size,
                modified_ms: modified,
                hash,
                chunks,
            },
        );
        if let Some(report) = progress {
            if position + 1 == total || (position + 1) % 25 == 0 {
                report(&format!(
                    "semantic index: scanned {}/{total} files",
                    position + 1
                ));
            }
        }
    }
    stats.files_removed = previous.len();
    index.files = next_files;

    if let Some(backend) = &backend {
        let missing: usize = index
            .files
            .values()
            .map(|entry| {
                entry
                    .chunks
                    .iter()
                    .filter(|chunk| {
                        chunk
                            .embedding
                            .as_ref()
                            .map(|v| v.is_empty())
                            .unwrap_or(true)
                    })
                    .count()
            })
            .sum();
        if missing > 0 {
            if let Some(report) = progress {
                report(&format!("semantic index: embedding {missing} chunks"));
            }
            let mut embedded = 0usize;
            'files: for entry in index.files.values_mut() {
                let mut cursor = 0usize;
                while cursor < entry.chunks.len() {
                    let batch: Vec<usize> = (cursor..entry.chunks.len())
                        .filter(|index| {
                            entry.chunks[*index]
                                .embedding
                                .as_ref()
                                .map(|vector| vector.is_empty())
                                .unwrap_or(true)
                        })
                        .take(EMBED_BATCH)
                        .collect();
                    if batch.is_empty() {
                        break;
                    }
                    let texts: Vec<String> = batch
                        .iter()
                        .map(|index| entry.chunks[*index].text.clone())
                        .collect();
                    match embed_texts(backend, &texts, config.timeout_ms) {
                        Ok(vectors) => {
                            for (slot, vector) in batch.into_iter().zip(vectors.into_iter()) {
                                entry.chunks[slot].embedding = Some(vector);
                                embedded += 1;
                                stats.chunks_embedded += 1;
                            }
                        }
                        Err(err) => {
                            stats.warnings.push(format!(
                                "embedding backend unavailable ({err}); using the offline ranking"
                            ));
                            break 'files;
                        }
                    }
                    cursor += EMBED_BATCH;
                    if let Some(report) = progress {
                        if embedded % 32 == 0 {
                            report(&format!("semantic index: embedded {embedded} chunks"));
                        }
                    }
                }
            }
        }
    }

    stats.chunks = index.files.values().map(|entry| entry.chunks.len()).sum();
    save_index(state_dir, &canonical, &index)?;
    if let Some(report) = progress {
        report(&format!(
            "semantic index ready: {} files, {} chunks",
            index.files.len(),
            stats.chunks
        ));
    }
    Ok((index, stats))
}

fn snippet_for(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= SNIPPET_CHARS {
        collapsed
    } else {
        let mut snippet: String = collapsed.chars().take(SNIPPET_CHARS).collect();
        snippet.push('…');
        snippet
    }
}

pub fn search(
    root: &Path,
    state_dir: &Path,
    config: &SemanticSearchConfig,
    query: &str,
    limit: Option<usize>,
    rebuild: bool,
    progress: Option<&dyn Fn(&str)>,
) -> Result<SemanticOutcome, SemanticError> {
    if !config.enabled {
        return Err(SemanticError::Invalid(
            "semantic search is disabled (set semantic_search.enabled = true)".to_string(),
        ));
    }
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Err(SemanticError::Invalid("empty query".to_string()));
    }
    let root = if root.is_file() {
        root.parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    } else {
        root.to_path_buf()
    };
    let (index, stats) = refresh_index(&root, state_dir, config, rebuild, progress)?;
    let max = limit.unwrap_or(config.max_results).clamp(1, 50);
    let mut warnings = stats.warnings.clone();
    let mut ranking = "fallback".to_string();
    let mut hits: Vec<SemanticHit> = Vec::new();
    if let Ok(Some(backend)) = resolve_backend(config) {
        match embed_texts(&backend, &[trimmed.to_string()], config.timeout_ms) {
            Ok(mut vectors) => {
                let query_vector = vectors.pop().unwrap_or_default();
                if !query_vector.is_empty() {
                    let mut scored: Vec<(f32, &str, &ChunkEntry)> = Vec::new();
                    for (path, entry) in &index.files {
                        for chunk in &entry.chunks {
                            let Some(embedding) = chunk.embedding.as_ref() else {
                                continue;
                            };
                            if embedding.len() != query_vector.len() {
                                continue;
                            }
                            let score = cosine(&query_vector, embedding);
                            if score > 0.0 {
                                scored.push((score, path.as_str(), chunk));
                            }
                        }
                    }
                    if !scored.is_empty() {
                        ranking = format!("embeddings ({})", backend.label());
                        scored.sort_by(|left, right| {
                            right
                                .0
                                .partial_cmp(&left.0)
                                .unwrap_or(std::cmp::Ordering::Equal)
                                .then_with(|| left.1.cmp(right.1))
                                .then_with(|| left.2.start_line.cmp(&right.2.start_line))
                        });
                        for (score, path, chunk) in scored.into_iter().take(max) {
                            hits.push(SemanticHit {
                                path: path.to_string(),
                                start_line: chunk.start_line,
                                end_line: chunk.end_line,
                                symbol: chunk.symbol.clone(),
                                score,
                                snippet: snippet_for(&chunk.text),
                                reason: format!("cosine similarity {score:.2}"),
                            });
                        }
                    }
                }
            }
            Err(err) => {
                warnings.push(format!(
                    "embedding query failed ({err}); using the offline ranking"
                ));
            }
        }
    }
    if ranking == "fallback" {
        let mut scored: Vec<(f32, String, &str, &ChunkEntry)> = Vec::new();
        for (path, entry) in &index.files {
            for chunk in &entry.chunks {
                let (score, reason) =
                    fallback_scores(trimmed, path, chunk.symbol.as_deref(), &chunk.text);
                if score > 0.0 {
                    scored.push((score, reason, path.as_str(), chunk));
                }
            }
        }
        scored.sort_by(|left, right| {
            right
                .0
                .partial_cmp(&left.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.2.cmp(right.2))
                .then_with(|| left.3.start_line.cmp(&right.3.start_line))
        });
        for (score, reason, path, chunk) in scored.into_iter().take(max) {
            hits.push(SemanticHit {
                path: path.to_string(),
                start_line: chunk.start_line,
                end_line: chunk.end_line,
                symbol: chunk.symbol.clone(),
                score,
                snippet: snippet_for(&chunk.text),
                reason: if reason.is_empty() {
                    "matched: text".to_string()
                } else {
                    reason
                },
            });
        }
    }
    let backend_label = resolve_backend(config)?
        .map(|backend| backend.label())
        .unwrap_or_else(|| "fallback".to_string());
    Ok(SemanticOutcome {
        hits,
        ranking,
        backend: backend_label,
        stats,
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(label: &str) -> (PathBuf, PathBuf) {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "tipple-semantic-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        (root.join("repo"), root.join("state"))
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?}: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init", "-q"]);
        git(dir, &["config", "user.name", "Test"]);
        git(dir, &["config", "user.email", "test@example.invalid"]);
    }

    #[test]
    fn chunks_code_by_symbol_and_splits_long_functions() {
        let content = "fn alpha() {\n    let x = 1;\n}\n\nstruct Beta {\n    value: u64,\n}\n\nfn gamma() {\n    println!(\"gamma\");\n}\n";
        let chunks = chunk_content(content, 10);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].symbol.as_deref(), Some("alpha"));
        assert_eq!(chunks[0].start_line, 1);
        assert_eq!(chunks[0].end_line, 3);
        assert_eq!(chunks[1].symbol.as_deref(), Some("Beta"));
        assert_eq!(chunks[1].start_line, 5);
        assert_eq!(chunks[2].symbol.as_deref(), Some("gamma"));
        assert_eq!(chunks[2].start_line, 9);

        let body: String = (0..25)
            .map(|index| format!("    let value_{index} = {index};"))
            .collect::<Vec<_>>()
            .join("\n");
        let long = format!("fn huge() {{\n{body}\n}}\n");
        let long_chunks = chunk_content(&long, 10);
        assert!(
            long_chunks.len() >= 3,
            "expected split chunks, got {}",
            long_chunks.len()
        );
        assert_eq!(long_chunks[0].start_line, 1);
        assert_eq!(long_chunks[0].end_line, 10);
        assert_eq!(long_chunks[1].start_line, 11);
        assert!(long_chunks
            .iter()
            .all(|chunk| chunk.symbol.as_deref() == Some("huge")));
        assert!(chunk_content("   \n\n   ", 10).is_empty());
    }

    #[test]
    fn incremental_refresh_reuses_unchanged_and_tracks_edits() {
        let (repo, state) = temp_root("incremental");
        init_repo(&repo);
        fs::write(
            repo.join("lib.rs"),
            "fn parse_config() {\n    let value = 1;\n}\n",
        )
        .unwrap();
        fs::write(
            repo.join("other.rs"),
            "fn render_widget() {\n    let value = 2;\n}\n",
        )
        .unwrap();
        let config = SemanticSearchConfig::default();
        let (index, stats) = refresh_index(&repo, &state, &config, false, None).unwrap();
        assert_eq!(stats.files_indexed, 2);
        assert_eq!(stats.files_updated, 2);
        assert_eq!(index.files.len(), 2);
        assert!(index_path(&state, &repo).is_file());

        let (_, stats) = refresh_index(&repo, &state, &config, false, None).unwrap();
        assert_eq!(stats.files_reused, 2);
        assert_eq!(stats.files_updated, 0);

        std::thread::sleep(Duration::from_millis(5));
        fs::write(
            repo.join("lib.rs"),
            "fn parse_config() {\n    let value = 1;\n}\n\nfn extra_helper() {\n    let value = 3;\n}\n",
        )
        .unwrap();
        let (index, stats) = refresh_index(&repo, &state, &config, false, None).unwrap();
        assert_eq!(stats.files_updated, 1);
        assert_eq!(stats.files_reused, 1);
        assert_eq!(
            index.files.get("lib.rs").map(|entry| entry.chunks.len()),
            Some(2)
        );

        fs::remove_file(repo.join("other.rs")).unwrap();
        let (_, stats) = refresh_index(&repo, &state, &config, false, None).unwrap();
        assert_eq!(stats.files_removed, 1);
        assert_eq!(stats.files_reused, 1);

        let (_, rebuilt) = refresh_index(&repo, &state, &config, true, None).unwrap();
        assert!(rebuilt.rebuilt);
        assert_eq!(rebuilt.files_updated, 1);
    }

    #[test]
    fn refresh_respects_gitignore_and_skips_binary_and_large_files() {
        let (repo, state) = temp_root("ignore");
        init_repo(&repo);
        fs::write(repo.join(".gitignore"), "ignored.txt\nsecret/\n").unwrap();
        fs::write(repo.join("src.rs"), "fn visible_function() {}\n").unwrap();
        fs::write(repo.join("ignored.txt"), "fn hidden_function() {}\n").unwrap();
        fs::create_dir_all(repo.join("secret")).unwrap();
        fs::write(repo.join("secret/keys.rs"), "fn secret_function() {}\n").unwrap();
        fs::write(repo.join("blob.bin"), [0u8, 1, 2, 3, 0, 4]).unwrap();
        fs::write(repo.join("huge.txt"), "a".repeat(300_000)).unwrap();
        let config = SemanticSearchConfig {
            max_file_bytes: 10_000,
            ..SemanticSearchConfig::default()
        };
        let (index, stats) = refresh_index(&repo, &state, &config, false, None).unwrap();
        let names: Vec<&str> = index.files.keys().map(String::as_str).collect();
        assert_eq!(names, vec![".gitignore", "src.rs"]);
        assert!(stats.files_skipped >= 2);
    }

    #[test]
    fn offline_fallback_ranking_orders_best_symbol_matches_first() {
        let (repo, state) = temp_root("ranking");
        init_repo(&repo);
        fs::write(
            repo.join("config.rs"),
            "fn parse_config(path: &str) -> Config {\n    let parsed = load_toml(path);\n    parsed\n}\n\nfn render_widget() {\n    draw();\n}\n",
        )
        .unwrap();
        fs::write(
            repo.join("render.rs"),
            "fn render_widget() {\n    draw_widget();\n    let color = theme();\n}\n",
        )
        .unwrap();
        let config = SemanticSearchConfig {
            backend: "fallback".to_string(),
            ..SemanticSearchConfig::default()
        };
        let outcome = search(&repo, &state, &config, "parse config", None, false, None).unwrap();
        assert_eq!(outcome.ranking, "fallback");
        assert!(!outcome.hits.is_empty());
        assert_eq!(outcome.hits[0].path, "config.rs");
        assert_eq!(outcome.hits[0].symbol.as_deref(), Some("parse_config"));
        assert!(outcome.hits[0].reason.contains("matched:"));
        assert!(outcome.hits[0].reason.contains("parse"));
        assert!(outcome.hits[0].snippet.contains("parse_config"));

        let widget = search(&repo, &state, &config, "widget color", None, false, None).unwrap();
        assert_eq!(widget.hits[0].path, "render.rs");
    }

    #[test]
    fn search_reports_disabled_and_empty_queries() {
        let (repo, state) = temp_root("disabled");
        let disabled = SemanticSearchConfig {
            enabled: false,
            ..SemanticSearchConfig::default()
        };
        let err = search(&repo, &state, &disabled, "anything", None, false, None).unwrap_err();
        assert!(err.to_string().contains("disabled"));
        let err = search(
            &repo,
            &state,
            &SemanticSearchConfig::default(),
            "  ",
            None,
            false,
            None,
        )
        .unwrap_err();
        assert!(err.to_string().contains("empty query"));
        let bad = SemanticSearchConfig {
            backend: "mystery".to_string(),
            ..SemanticSearchConfig::default()
        };
        let err = search(&repo, &state, &bad, "anything", None, false, None).unwrap_err();
        assert!(err.to_string().contains("unknown backend"));
    }

    #[test]
    fn progress_lines_are_emitted_while_indexing() {
        let (repo, state) = temp_root("progress");
        init_repo(&repo);
        fs::write(repo.join("main.rs"), "fn main() {}\n").unwrap();
        let seen = std::sync::Mutex::new(Vec::new());
        let collect = |message: &str| {
            if let Ok(mut guard) = seen.lock() {
                guard.push(message.to_string());
            }
        };
        refresh_index(
            &repo,
            &state,
            &SemanticSearchConfig::default(),
            false,
            Some(&collect),
        )
        .unwrap();
        let lines = seen.into_inner().unwrap_or_default();
        assert!(lines.iter().any(|line| line.contains("checking")));
        assert!(lines.iter().any(|line| line.contains("ready")));
    }

    #[test]
    fn tokenizer_splits_identifiers_and_drops_stopwords() {
        let tokens = tokenize("parseHTTPResponse for the config_file");
        assert!(tokens.contains(&"parse".to_string()));
        assert!(tokens.contains(&"http".to_string()));
        assert!(tokens.contains(&"response".to_string()));
        assert!(tokens.contains(&"config".to_string()));
        assert!(!tokens.contains(&"the".to_string()));
        assert!(!tokens.contains(&"for".to_string()));
    }
}
