use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::error::SessionError;
use crate::store::{
    extract_snippet, searchable_text, RawLine, SessionSearchFilter, SessionSearchResult,
    SessionState, SessionStore,
};

const INDEX_VERSION: u32 = 1;
const INDEX_FILE: &str = ".search-index.json";
const MAX_CANDIDATES: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexStats {
    pub sessions: usize,
    pub documents: usize,
    pub terms: usize,
    pub rebuilt: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexDoc {
    session: String,
    turn: usize,
    title: bool,
    length: u32,
    ts: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexSession {
    size: u64,
    mtime: u64,
    title: Option<String>,
    cwd: String,
    model: String,
    updated_at: u64,
    docs: Vec<u32>,
    #[serde(default)]
    indexed_bytes: u64,
    #[serde(default)]
    messages: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IndexFile {
    version: u32,
    sessions: BTreeMap<String, IndexSession>,
    docs: Vec<IndexDoc>,
    #[serde(default)]
    free: Vec<u32>,
    postings: BTreeMap<String, Vec<(u32, u32)>>,
}

impl IndexFile {
    fn empty() -> Self {
        Self {
            version: INDEX_VERSION,
            sessions: BTreeMap::new(),
            docs: Vec::new(),
            free: Vec::new(),
            postings: BTreeMap::new(),
        }
    }

    fn stats(&self) -> IndexStats {
        IndexStats {
            sessions: self.sessions.len(),
            documents: self.sessions.values().map(|entry| entry.docs.len()).sum(),
            terms: self.postings.len(),
            rebuilt: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SessionIndex {
    root: PathBuf,
}

impl SessionIndex {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_store(store: &SessionStore) -> Self {
        Self::new(store.root())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self) -> PathBuf {
        self.root.join(INDEX_FILE)
    }

    pub fn read_stats(&self) -> IndexStats {
        match self.load_file() {
            Some(index) => index.stats(),
            None => IndexStats::default(),
        }
    }

    pub fn refresh(&self) -> Result<IndexStats, SessionError> {
        let files = self.session_files()?;
        let (mut index, mut changed) = match self.load_file() {
            Some(index) if index.version == INDEX_VERSION => (index, false),
            _ => (IndexFile::empty(), true),
        };
        let mut rebuilt = 0usize;
        let stale: Vec<String> = index
            .sessions
            .keys()
            .filter(|id| !files.contains_key(*id))
            .cloned()
            .collect();
        for id in stale {
            remove_session(&mut index, &id);
            changed = true;
        }
        for (id, (size, mtime)) in &files {
            if let Some(entry) = index.sessions.get(id) {
                if entry.size == *size && entry.mtime == *mtime {
                    continue;
                }
            }
            if self.index_session(&mut index, id).is_ok() {
                rebuilt += 1;
                changed = true;
            }
        }
        if changed {
            self.save_file(&index)?;
        }
        let mut stats = index.stats();
        stats.rebuilt = rebuilt;
        Ok(stats)
    }

    pub fn reindex(&self) -> Result<IndexStats, SessionError> {
        let files = self.session_files()?;
        let mut index = IndexFile::empty();
        for id in files.keys() {
            let _ = self.index_session(&mut index, id);
        }
        self.save_file(&index)?;
        let mut stats = index.stats();
        stats.rebuilt = files.len();
        Ok(stats)
    }

    pub fn refresh_session(&self, id: &str) -> Result<(), SessionError> {
        if !self.path().is_file() {
            return Ok(());
        }
        let mut index = self.load_file().unwrap_or_else(IndexFile::empty);
        if index.version != INDEX_VERSION {
            index = IndexFile::empty();
        }
        let path = self.root.join(format!("{id}.jsonl"));
        if !path.is_file() {
            remove_session(&mut index, id);
        } else {
            self.index_session(&mut index, id)?;
        }
        self.save_file(&index)
    }

    pub fn remove_session(&self, id: &str) -> Result<(), SessionError> {
        if !self.path().is_file() {
            return Ok(());
        }
        let mut index = self.load_file().unwrap_or_else(IndexFile::empty);
        remove_session(&mut index, id);
        self.save_file(&index)
    }

    pub fn search(
        &self,
        query: &str,
        filter: &SessionSearchFilter,
        limit: usize,
    ) -> Result<Vec<SessionSearchResult>, SessionError> {
        let parsed = parse_query(query);
        if parsed.terms.is_empty() {
            return Ok(Vec::new());
        }
        self.refresh()?;
        let index = self.load_file().unwrap_or_else(IndexFile::empty);
        if index.docs.is_empty() {
            return Ok(Vec::new());
        }
        let mut candidates: Option<BTreeSet<u32>> = None;
        for term in &parsed.terms {
            let Some(list) = index.postings.get(term) else {
                return Ok(Vec::new());
            };
            let ids: BTreeSet<u32> = list.iter().map(|(doc, _)| *doc).collect();
            candidates = Some(match candidates {
                Some(current) => current.intersection(&ids).copied().collect(),
                None => ids,
            });
            if candidates
                .as_ref()
                .map(|set| set.is_empty())
                .unwrap_or(false)
            {
                return Ok(Vec::new());
            }
        }
        let mut scored = score(
            &index,
            parsed.terms.as_slice(),
            candidates.unwrap_or_default(),
        );
        scored.sort_by(|left, right| {
            right
                .1
                .partial_cmp(&left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| left.0.cmp(&right.0))
        });
        scored.truncate(MAX_CANDIDATES);
        let store = SessionStore::new(&self.root);
        let mut state_cache: HashMap<String, SessionState> = HashMap::new();
        let mut seen_sessions: HashSet<String> = HashSet::new();
        let mut message_best: HashMap<String, (u32, f64)> = HashMap::new();
        for (doc_id, score) in &scored {
            let Some(doc) = index.docs.get(*doc_id as usize) else {
                continue;
            };
            if doc.title {
                continue;
            }
            message_best
                .entry(doc.session.clone())
                .and_modify(|current| {
                    if *score > current.1 {
                        *current = (*doc_id, *score);
                    }
                })
                .or_insert((*doc_id, *score));
        }
        let mut results = Vec::new();
        for (raw_doc_id, raw_score) in scored {
            let mut doc_id = raw_doc_id;
            let mut score = raw_score;
            if index
                .docs
                .get(doc_id as usize)
                .map(|doc| doc.title)
                .unwrap_or(false)
            {
                if let Some(session) = index
                    .docs
                    .get(doc_id as usize)
                    .map(|doc| doc.session.clone())
                {
                    if let Some((best_id, best_score)) = message_best.get(&session) {
                        doc_id = *best_id;
                        score = *best_score;
                    }
                }
            }
            let Some(doc) = index.docs.get(doc_id as usize) else {
                continue;
            };
            if seen_sessions.contains(&doc.session) {
                continue;
            }
            let Some(entry) = index.sessions.get(&doc.session) else {
                continue;
            };
            if !matches_filter(entry, filter) {
                continue;
            }
            if !state_cache.contains_key(&doc.session) {
                match store.load(&doc.session) {
                    Ok(state) => {
                        state_cache.insert(doc.session.clone(), state);
                    }
                    Err(_) => continue,
                }
            }
            let Some(state) = state_cache.get(&doc.session) else {
                continue;
            };
            let text = if doc.title {
                entry.title.clone().unwrap_or_default()
            } else {
                match state.messages.get(doc.turn) {
                    Some(message) => searchable_text(message),
                    None => continue,
                }
            };
            if !matches_phrases(&text, &parsed.phrases) {
                continue;
            }
            let needle = parsed
                .needle
                .as_deref()
                .map(str::to_lowercase)
                .unwrap_or_default();
            let snippet = if doc.title {
                format!("title: {}", text.trim())
            } else {
                extract_snippet(&text, &needle).unwrap_or_else(|| {
                    text.split_whitespace()
                        .take(12)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
            };
            seen_sessions.insert(doc.session.clone());
            results.push(SessionSearchResult {
                session_id: doc.session.clone(),
                title: entry.title.clone(),
                last_used: entry.updated_at,
                snippet,
                message_index: doc.turn,
                score,
            });
            if limit > 0 && results.len() >= limit {
                break;
            }
        }
        Ok(results)
    }

    fn index_session(&self, index: &mut IndexFile, id: &str) -> Result<(), SessionError> {
        let path = self.root.join(format!("{id}.jsonl"));
        let (size, mtime) = stamp(&path)?;
        if self.index_tail(index, id, &path, size, mtime) {
            return Ok(());
        }
        let store = SessionStore::new(&self.root);
        let state = store.load(id)?;
        remove_session(index, id);
        let mut doc_ids = Vec::new();
        if let Some(title) = state
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            let tokens = tokenize(title);
            if !tokens.is_empty() {
                doc_ids.push(add_doc(
                    index,
                    IndexDoc {
                        session: id.to_string(),
                        turn: 0,
                        title: true,
                        length: tokens.len() as u32,
                        ts: state.updated_at,
                    },
                    &tokens,
                    2,
                ));
            }
        }
        let message_count = state.messages.len();
        for (turn, message) in state.messages.iter().enumerate() {
            let text = searchable_text(message);
            let tokens = tokenize(&text);
            if tokens.is_empty() {
                continue;
            }
            doc_ids.push(add_doc(
                index,
                IndexDoc {
                    session: id.to_string(),
                    turn,
                    title: false,
                    length: tokens.len() as u32,
                    ts: state.updated_at,
                },
                &tokens,
                1,
            ));
        }
        index.sessions.insert(
            id.to_string(),
            IndexSession {
                size,
                mtime,
                title: state.title,
                cwd: state.cwd,
                model: state.model,
                updated_at: state.updated_at,
                docs: doc_ids,
                indexed_bytes: size,
                messages: message_count as u32,
            },
        );
        Ok(())
    }

    fn index_tail(
        &self,
        index: &mut IndexFile,
        id: &str,
        path: &Path,
        size: u64,
        mtime: u64,
    ) -> bool {
        let Some(mut entry) = index.sessions.remove(id) else {
            return false;
        };
        let done = self.index_tail_entry(index, &mut entry, id, path, size, mtime);
        index.sessions.insert(id.to_string(), entry);
        done
    }

    fn index_tail_entry(
        &self,
        index: &mut IndexFile,
        entry: &mut IndexSession,
        id: &str,
        path: &Path,
        size: u64,
        mtime: u64,
    ) -> bool {
        if entry.indexed_bytes == 0 && entry.size == 0 && entry.docs.is_empty() {
            return false;
        }
        if entry.indexed_bytes == size && entry.mtime == mtime {
            return true;
        }
        let start = entry.indexed_bytes;
        if start == 0 || size < start || size == start {
            return false;
        }
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        if bytes.len() as u64 != size {
            return false;
        }
        let Ok(tail) = std::str::from_utf8(&bytes[start as usize..]) else {
            return false;
        };
        let Some(end) = tail.rfind('\n') else {
            return true;
        };
        let complete = &tail[..=end];
        let mut messages: Vec<(u64, String)> = Vec::new();
        let mut updated_at = entry.updated_at;
        for line in complete.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<RawLine>(line) {
                Ok(RawLine::Message { ts, message }) => {
                    updated_at = updated_at.max(ts);
                    messages.push((ts, searchable_text(&message)));
                }
                Ok(RawLine::Usage { ts, .. })
                | Ok(RawLine::Todos { ts, .. })
                | Ok(RawLine::AgentMode { ts, .. }) => {
                    updated_at = updated_at.max(ts);
                }
                Ok(RawLine::Custom { ts, name, .. }) => {
                    if name == "title" || name == "compaction" {
                        return false;
                    }
                    updated_at = updated_at.max(ts);
                }
                Ok(RawLine::Meta { .. }) => return false,
                Err(_) => return false,
            }
        }
        let mut turn = entry.messages as usize;
        for (ts, text) in messages {
            let tokens = tokenize(&text);
            if tokens.is_empty() {
                turn += 1;
                continue;
            }
            let doc_id = add_doc(
                index,
                IndexDoc {
                    session: id.to_string(),
                    turn,
                    title: false,
                    length: tokens.len() as u32,
                    ts,
                },
                &tokens,
                1,
            );
            entry.docs.push(doc_id);
            turn += 1;
        }
        entry.messages = turn as u32;
        entry.updated_at = updated_at;
        entry.indexed_bytes = start + complete.len() as u64;
        entry.size = size;
        entry.mtime = mtime;
        true
    }

    fn session_files(&self) -> Result<BTreeMap<String, (u64, u64)>, SessionError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(err) => return Err(SessionError::Io(err.to_string())),
        };
        let mut files = BTreeMap::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            let Some(id) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if let Ok(stamp) = stamp(&path) {
                files.insert(id.to_string(), stamp);
            }
        }
        Ok(files)
    }

    fn load_file(&self) -> Option<IndexFile> {
        let contents = fs::read_to_string(self.path()).ok()?;
        serde_json::from_str::<IndexFile>(&contents).ok()
    }

    fn save_file(&self, index: &IndexFile) -> Result<(), SessionError> {
        fs::create_dir_all(&self.root).map_err(|err| SessionError::Io(err.to_string()))?;
        let serialized =
            serde_json::to_string(index).map_err(|err| SessionError::Parse(err.to_string()))?;
        let target = self.path();
        let temp = self
            .root
            .join(format!("{INDEX_FILE}.{}.tmp", std::process::id()));
        fs::write(&temp, serialized).map_err(|err| SessionError::Io(err.to_string()))?;
        fs::rename(&temp, &target).map_err(|err| SessionError::Io(err.to_string()))
    }
}

fn stamp(path: &Path) -> Result<(u64, u64), SessionError> {
    let meta = fs::metadata(path).map_err(|err| SessionError::Io(err.to_string()))?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as u64)
        .unwrap_or(0);
    Ok((meta.len(), mtime))
}

fn remove_session(index: &mut IndexFile, id: &str) {
    let Some(entry) = index.sessions.remove(id) else {
        return;
    };
    let removed: HashSet<u32> = entry.docs.iter().copied().collect();
    for list in index.postings.values_mut() {
        list.retain(|(doc, _)| !removed.contains(doc));
    }
    index.postings.retain(|_, list| !list.is_empty());
    for doc_id in entry.docs {
        if let Some(slot) = index.docs.get_mut(doc_id as usize) {
            *slot = IndexDoc {
                session: String::new(),
                turn: 0,
                title: false,
                length: 0,
                ts: 0,
            };
        }
        index.free.push(doc_id);
    }
}

fn add_doc(index: &mut IndexFile, doc: IndexDoc, tokens: &[String], weight: u32) -> u32 {
    let doc_id = match index.free.pop() {
        Some(id) => {
            index.docs[id as usize] = doc;
            id
        }
        None => {
            index.docs.push(doc);
            (index.docs.len() - 1) as u32
        }
    };
    let mut counts: BTreeMap<&str, u32> = BTreeMap::new();
    for token in tokens {
        *counts.entry(token.as_str()).or_insert(0) += 1;
    }
    for (term, tf) in counts {
        index
            .postings
            .entry(term.to_string())
            .or_default()
            .push((doc_id, tf * weight));
    }
    doc_id
}

fn matches_filter(entry: &IndexSession, filter: &SessionSearchFilter) -> bool {
    if let Some(cwd) = &filter.cwd {
        if entry.cwd != *cwd {
            return false;
        }
    }
    if let Some(model) = &filter.model {
        if entry.model != *model {
            return false;
        }
    }
    if let Some(since) = filter.since {
        if entry.updated_at < since {
            return false;
        }
    }
    true
}

fn matches_phrases(text: &str, phrases: &[String]) -> bool {
    if phrases.is_empty() {
        return true;
    }
    let joined = format!(" {} ", tokenize(text).join(" "));
    phrases.iter().all(|phrase| {
        let needle = format!(" {} ", tokenize(phrase).join(" "));
        joined.contains(&needle)
    })
}

fn score(index: &IndexFile, terms: &[String], candidates: BTreeSet<u32>) -> Vec<(u32, f64)> {
    let total_docs = index.docs.len().max(1) as f64;
    let total_len: f64 = index.docs.iter().map(|doc| doc.length as f64).sum();
    let avg_len = (total_len / total_docs).max(1.0);
    let k1 = 1.2;
    let b = 0.75;
    let mut scored = Vec::with_capacity(candidates.len());
    for doc_id in candidates {
        let Some(doc) = index.docs.get(doc_id as usize) else {
            continue;
        };
        let mut score = 0.0;
        for term in terms {
            let Some(list) = index.postings.get(term) else {
                continue;
            };
            let Some((_, tf)) = list.iter().find(|(id, _)| *id == doc_id) else {
                continue;
            };
            let df = list.len() as f64;
            let idf = (1.0 + (total_docs - df + 0.5) / (df + 0.5)).ln();
            let tf = *tf as f64;
            let denom = tf + k1 * (1.0 - b + b * (doc.length as f64) / avg_len);
            score += idf * (tf * (k1 + 1.0) / denom);
        }
        scored.push((doc_id, score));
    }
    scored
}

pub fn tokenize(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|token| !token.is_empty())
        .map(|token| token.to_lowercase())
        .filter(|token| token.chars().count() <= 64)
        .collect()
}

struct ParsedQuery {
    terms: Vec<String>,
    phrases: Vec<String>,
    needle: Option<String>,
}

fn parse_query(query: &str) -> ParsedQuery {
    let mut segments: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut in_quote = false;
    for ch in query.chars() {
        if ch == '"' {
            if !current.trim().is_empty() {
                segments.push((current.clone(), in_quote));
            }
            current.clear();
            in_quote = !in_quote;
            continue;
        }
        if !in_quote && ch.is_whitespace() {
            if !current.trim().is_empty() {
                segments.push((current.clone(), false));
            }
            current.clear();
            continue;
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        segments.push((current, in_quote));
    }
    let mut terms: Vec<String> = Vec::new();
    let mut phrases: Vec<String> = Vec::new();
    for (segment, is_phrase) in segments {
        let tokens = tokenize(&segment);
        if tokens.is_empty() {
            continue;
        }
        if is_phrase && tokens.len() > 1 {
            phrases.push(segment.clone());
        }
        for token in tokens {
            if !terms.contains(&token) {
                terms.push(token);
            }
        }
    }
    let needle = phrases.first().cloned().or_else(|| terms.first().cloned());
    ParsedQuery {
        terms,
        phrases,
        needle,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tipple_provider::Message;

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-index-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn ranks_best_session_first_with_score_and_turn() {
        let dir = TestDir::new("rank");
        let store = SessionStore::new(&dir.path);
        let weak = store.create("/work/a", "model-a").unwrap();
        weak.append_message(&Message::user("cache is mentioned once"))
            .unwrap();
        let strong = store.create("/work/b", "model-b").unwrap();
        strong
            .append_message(&Message::user("unrelated opening"))
            .unwrap();
        strong
            .append_message(&Message::user("render cache cache cache hit"))
            .unwrap();
        let results = store.search("cache").unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].session_id, strong.id());
        assert_eq!(results[0].message_index, 1);
        assert!(results[0].score > results[1].score);
        assert!(results[0].snippet.contains("cache"));
        assert!(results[0].score > 0.0);
    }

    #[test]
    fn phrase_quotes_and_missing_terms_filter_results() {
        let dir = TestDir::new("phrase");
        let store = SessionStore::new(&dir.path);
        let split = store.create("/work/a", "model-a").unwrap();
        split
            .append_message(&Message::user("the cache is warm after render"))
            .unwrap();
        let adjacent = store.create("/work/b", "model-b").unwrap();
        adjacent
            .append_message(&Message::user("render cache warm now"))
            .unwrap();
        let phrase = store.search("\"render cache\"").unwrap();
        assert_eq!(phrase.len(), 1);
        assert_eq!(phrase[0].session_id, adjacent.id());
        let both = store.search("render warm").unwrap();
        assert_eq!(both.len(), 2);
        assert!(store.search("render missingword").unwrap().is_empty());
    }

    #[test]
    fn title_matches_are_indexed() {
        let dir = TestDir::new("title");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/a", "model-a").unwrap();
        session
            .append_message(&Message::user("nothing related"))
            .unwrap();
        session.set_title("Graphql schema migration").unwrap();
        let results = store.search("graphql").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].session_id, session.id());
        assert_eq!(
            results[0].title.as_deref(),
            Some("Graphql schema migration")
        );
        assert!(results[0].snippet.contains("Graphql schema migration"));
    }

    #[test]
    fn incremental_writes_and_rebuild_keep_index_current() {
        let dir = TestDir::new("incremental");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/a", "model-a").unwrap();
        session
            .append_message(&Message::user("first note"))
            .unwrap();
        assert!(store.search("second").unwrap().is_empty());
        let index_path = SessionIndex::new(&dir.path).path();
        assert!(index_path.is_file());
        session
            .append_message(&Message::user("second unique marker"))
            .unwrap();
        let raw = fs::read_to_string(&index_path).unwrap();
        assert!(raw.contains("\"marker\""));
        let results = store.search("marker").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].message_index, 1);
        let stats = store.reindex().unwrap();
        assert_eq!(stats.sessions, 1);
        assert_eq!(stats.documents, 2);
        assert!(stats.terms >= 4);
        store.delete(session.id()).unwrap();
        assert!(store.search("marker").unwrap().is_empty());
    }

    #[test]
    fn corrupt_index_rebuilds_and_filters_work() {
        let dir = TestDir::new("corrupt");
        let store = SessionStore::new(&dir.path);
        let alpha = store.create("/work/alpha", "model-a").unwrap();
        alpha
            .append_message(&Message::user("indexed token"))
            .unwrap();
        let beta = store.create("/work/beta", "model-b").unwrap();
        beta.append_message(&Message::user("indexed token"))
            .unwrap();
        let index_path = SessionIndex::new(&dir.path).path();
        fs::write(&index_path, "not json").unwrap();
        let results = store.search("indexed").unwrap();
        assert_eq!(results.len(), 2);
        let filtered = store
            .search_with(
                "indexed",
                &SessionSearchFilter {
                    cwd: Some("/work/alpha".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].session_id, alpha.id());
        let limited = store
            .search_limited("indexed", &SessionSearchFilter::default(), 1)
            .unwrap();
        assert_eq!(limited.len(), 1);
        let stats = SessionIndex::new(&dir.path).refresh().unwrap();
        assert_eq!(stats.sessions, 2);
    }

    #[test]
    fn title_hits_report_the_best_message_score() {
        let dir = TestDir::new("best");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/a", "model-a").unwrap();
        session.set_title("cache report").unwrap();
        session
            .append_message(&Message::user(
                "cache mentioned once among plenty of other words here",
            ))
            .unwrap();
        session
            .append_message(&Message::user("cache cache cache"))
            .unwrap();
        let index = SessionIndex::new(&dir.path);
        index.reindex().unwrap();
        let results = index
            .search("cache", &SessionSearchFilter::default(), 0)
            .unwrap();
        assert_eq!(results.len(), 1);
        let file = index.load_file().unwrap();
        let candidates: BTreeSet<u32> = file
            .docs
            .iter()
            .enumerate()
            .filter(|(_, doc)| !doc.title && doc.session == *session.id())
            .map(|(position, _)| position as u32)
            .collect();
        let best = score(&file, &["cache".to_string()], candidates)
            .into_iter()
            .map(|(_, score)| score)
            .fold(f64::MIN, f64::max);
        assert!(
            (results[0].score - best).abs() < 1e-9,
            "title hit scored {} instead of the best message score {best}",
            results[0].score
        );
    }
}
