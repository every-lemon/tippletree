use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::builtins::csv::parse_csv;
use tipple_config::Config;

pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
pub const MAX_TIMEOUT_MS: u64 = 300_000;
pub const DEFAULT_MAX_ROWS: usize = 200;
pub const MAX_MAX_ROWS: usize = 5_000;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const SQLITE_RUNNER: &str = r#"import json
import sqlite3
import sys


def quote_ident(name):
    return '"' + name.replace('"', '""') + '"'


def render_value(value):
    if isinstance(value, bytes):
        return value.hex()
    if value is None or isinstance(value, (int, float, str)):
        return value
    return str(value)


def table_names(conn):
    return [
        row[0]
        for row in conn.execute(
            "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') "
            "AND name NOT LIKE 'sqlite_%' ORDER BY name"
        ).fetchall()
    ]


def introspect(conn):
    tables = []
    for name in table_names(conn):
        columns = []
        for info in conn.execute("PRAGMA table_info(%s)" % quote_ident(name)).fetchall():
            columns.append(
                {
                    "name": info[1],
                    "type": info[2] or "",
                    "nullable": not bool(info[3]),
                    "default": None if info[4] is None else str(info[4]),
                    "primary_key": int(info[5] or 0),
                }
            )
        indexes = []
        for idx in conn.execute("PRAGMA index_list(%s)" % quote_ident(name)).fetchall():
            idx_name = idx[1]
            if idx_name.startswith("sqlite_autoindex"):
                continue
            idx_cols = [
                row[2]
                for row in conn.execute("PRAGMA index_info(%s)" % quote_ident(idx_name)).fetchall()
                if row[2] is not None
            ]
            indexes.append(
                {
                    "name": idx_name,
                    "unique": bool(idx[2]),
                    "columns": idx_cols,
                }
            )
        tables.append({"name": name, "columns": columns, "indexes": indexes})
    return {"tables": tables}


def main():
    if len(sys.argv) < 2:
        sys.stderr.write("usage: db_runner.py <result-path>\n")
        return 2
    result_path = sys.argv[1]
    request = json.load(sys.stdin)
    output = {}
    try:
        action = request.get("action", "query")
        if action == "parse_schema":
            conn = sqlite3.connect(":memory:")
            conn.executescript(request.get("schema", ""))
            output = introspect(conn)
        else:
            path = request["path"]
            if request.get("read_only"):
                conn = sqlite3.connect("file:" + path + "?mode=ro", uri=True)
                conn.execute("PRAGMA query_only = ON")
            else:
                conn = sqlite3.connect(path)
            if action == "introspect":
                output = introspect(conn)
            elif action == "query":
                cursor = conn.execute(request.get("query", ""))
                max_rows = int(request.get("max_rows") or 200)
                if cursor.description is not None:
                    columns = [item[0] for item in cursor.description]
                    fetched = cursor.fetchmany(max_rows + 1)
                    truncated = len(fetched) > max_rows
                    fetched = fetched[:max_rows]
                    output = {
                        "columns": columns,
                        "rows": [[render_value(value) for value in row] for row in fetched],
                        "truncated": truncated,
                    }
                else:
                    conn.commit()
                    affected = (
                        cursor.rowcount
                        if cursor.rowcount is not None and cursor.rowcount >= 0
                        else 0
                    )
                    output = {
                        "columns": ["affected_rows"],
                        "rows": [[affected]],
                        "truncated": False,
                    }
            else:
                output = {"error": "unknown action: %s" % action}
            conn.close()
    except Exception as error:
        output = {"error": "%s: %s" % (type(error).__name__, error)}
    with open(result_path, "w", encoding="utf-8") as handle:
        json.dump(output, handle, default=str)
    return 0


if __name__ == "__main__":
    sys.exit(main())
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatabaseEngine {
    Sqlite(PathBuf),
    Postgres,
}

impl DatabaseEngine {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Sqlite(_) => "sqlite",
            Self::Postgres => "postgres",
        }
    }
}

#[derive(Debug, Clone)]
pub struct DatabaseConnection {
    pub name: Option<String>,
    pub target: String,
    pub display: String,
    pub engine: DatabaseEngine,
    pub read_only: bool,
}

impl DatabaseConnection {
    pub fn resolve(target: &str, config: &Config, cwd: &Path) -> Result<Self, String> {
        let configured = config.databases.get(target);
        let raw = match configured {
            Some(entry) => entry.url.clone(),
            None => target.to_string(),
        };
        if raw.trim().is_empty() {
            return Err(format!("database `{target}` has no url configured"));
        }
        let engine = parse_engine(&raw, cwd)?;
        let display = redact_url(&raw);
        Ok(Self {
            name: configured.map(|_| target.to_string()),
            target: raw,
            display,
            engine,
            read_only: configured.map(|entry| entry.read_only).unwrap_or(true),
        })
    }

    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => format!("{name} ({})", self.display),
            None => self.display.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryResult {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ColumnSchema {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
    pub primary_key_order: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexSchema {
    pub name: String,
    pub unique: bool,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableSchema {
    pub name: String,
    pub columns: Vec<ColumnSchema>,
    pub indexes: Vec<IndexSchema>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Schema {
    pub tables: Vec<TableSchema>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MigrationPlan {
    pub statements: Vec<String>,
    pub warnings: Vec<String>,
}

pub fn parse_engine(raw: &str, cwd: &Path) -> Result<DatabaseEngine, String> {
    if raw.starts_with("postgres://") || raw.starts_with("postgresql://") {
        return Ok(DatabaseEngine::Postgres);
    }
    if let Some(rest) = raw.strip_prefix("sqlite://") {
        return Ok(DatabaseEngine::Sqlite(resolve_db_path(rest, cwd)));
    }
    if let Some(rest) = raw.strip_prefix("sqlite:") {
        return Ok(DatabaseEngine::Sqlite(resolve_db_path(rest, cwd)));
    }
    if raw.contains("://") {
        return Err(format!(
            "unsupported database connection `{}` (use a sqlite file path, sqlite://, or postgres://)",
            redact_url(raw)
        ));
    }
    Ok(DatabaseEngine::Sqlite(resolve_db_path(raw, cwd)))
}

fn resolve_db_path(path: &str, cwd: &Path) -> PathBuf {
    let path = PathBuf::from(path);
    if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    }
}

pub fn redact_url(input: &str) -> String {
    let Some(scheme_end) = input.find("://") else {
        return redact_query(input);
    };
    let prefix = &input[..scheme_end + 3];
    let rest = &input[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let tail = &rest[authority_end..];
    let authority = match authority.rsplit_once('@') {
        Some((userinfo, host)) if userinfo.contains(':') => {
            let user = userinfo.split(':').next().unwrap_or("");
            format!("{user}:***@{host}")
        }
        _ => authority.to_string(),
    };
    redact_query(&format!("{prefix}{authority}{tail}"))
}

fn redact_query(input: &str) -> String {
    let Some((head, query)) = input.split_once('?') else {
        return input.to_string();
    };
    let (query, fragment) = match query.split_once('#') {
        Some((query, fragment)) => (query, Some(fragment)),
        None => (query, None),
    };
    let pairs = query
        .split('&')
        .map(|pair| {
            let Some((key, _)) = pair.split_once('=') else {
                return pair.to_string();
            };
            if sensitive_query_key(&key) {
                format!("{key}=***")
            } else {
                pair.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("&");
    match fragment {
        Some(fragment) => format!("{head}?{pairs}#{fragment}"),
        None => format!("{head}?{pairs}"),
    }
}

fn sensitive_query_key(key: &str) -> bool {
    matches!(
        key.trim().to_ascii_lowercase().as_str(),
        "password" | "pass" | "pwd" | "secret" | "token" | "api_key" | "api-key" | "apikey"
    )
}

fn extract_secrets(target: &str) -> Vec<String> {
    let Ok(parsed) = reqwest::Url::parse(target) else {
        return Vec::new();
    };
    let mut secrets = Vec::new();
    if let Some(password) = parsed.password() {
        if !password.is_empty() {
            secrets.push(password.to_string());
        }
    }
    for (key, value) in parsed.query_pairs() {
        if sensitive_query_key(&key) && !value.is_empty() {
            secrets.push(value.to_string());
        }
    }
    secrets
}

pub fn sanitize_message(message: &str, connection: &DatabaseConnection) -> String {
    let mut out = message.to_string();
    if !connection.target.is_empty() {
        out = out.replace(&connection.target, &connection.display);
    }
    for secret in extract_secrets(&connection.target) {
        out = out.replace(&secret, "***");
    }
    out
}

const READ_ONLY_PRAGMAS: &[&str] = &[
    "table_info",
    "table_xinfo",
    "table_list",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "foreign_key_check",
    "database_list",
    "compile_options",
    "integrity_check",
    "quick_check",
    "schema_version",
    "user_version",
    "application_id",
    "page_count",
    "freelist_count",
    "encoding",
    "collation_list",
    "function_list",
    "module_list",
    "pragma_list",
];

fn strip_leading_comments(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("--") {
            match after.find('\n') {
                Some(index) => rest = after[index + 1..].trim_start(),
                None => return "",
            }
        } else if let Some(after) = rest.strip_prefix("/*") {
            match after.find("*/") {
                Some(index) => rest = after[index + 2..].trim_start(),
                None => return "",
            }
        } else {
            return rest;
        }
    }
}

fn pragma_is_read_only(sql: &str) -> bool {
    if sql.contains('=') {
        return false;
    }
    let rest = sql.trim_start();
    let rest = rest["PRAGMA".len()..].trim_start();
    let token = rest
        .split(|ch: char| ch == '(' || ch == ';' || ch.is_whitespace())
        .next()
        .unwrap_or("");
    let name = token.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    READ_ONLY_PRAGMAS.contains(&name.as_str())
}

fn contains_write_keyword(sql: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "REPLACE", "CREATE", "DROP", "ALTER", "ATTACH", "DETACH",
        "VACUUM", "REINDEX", "TRUNCATE", "INTO",
    ];
    let mut word = String::new();
    let mut quote: Option<char> = None;
    let mut chars = sql.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '-' && chars.peek() == Some(&'-') {
            word.clear();
            for next in chars.by_ref() {
                if next == '\n' {
                    break;
                }
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            word.clear();
            chars.next();
            let mut prev = ' ';
            for next in chars.by_ref() {
                if prev == '*' && next == '/' {
                    break;
                }
                prev = next;
            }
            continue;
        }
        if ch == '\'' || ch == '"' || ch == '`' {
            quote = Some(ch);
            word.clear();
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            word.push(ch.to_ascii_uppercase());
        } else if !word.is_empty() {
            if KEYWORDS.contains(&word.as_str()) {
                return true;
            }
            word.clear();
        }
    }
    !word.is_empty() && KEYWORDS.contains(&word.as_str())
}

pub fn is_read_only_sql(sql: &str) -> bool {
    let trimmed = strip_leading_comments(sql);
    let trimmed = trimmed.trim_start_matches(|ch: char| ch == '(' || ch.is_whitespace());
    let first: String = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_uppercase();
    match first.as_str() {
        "SELECT" | "VALUES" | "SHOW" | "DESCRIBE" => !contains_write_keyword(trimmed),
        "EXPLAIN" => !contains_write_keyword(trimmed),
        "PRAGMA" => pragma_is_read_only(trimmed),
        "WITH" => !contains_write_keyword(trimmed),
        _ => false,
    }
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

async fn run_python(request: Value, timeout_ms: u64) -> Result<Value, String> {
    let scratch = std::env::temp_dir().join(format!(
        "tipple-db-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&scratch).map_err(|err| err.to_string())?;
    let runner_path = scratch.join("runner.py");
    let result_path = scratch.join("result.json");
    if let Err(err) = std::fs::write(&runner_path, SQLITE_RUNNER) {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(err.to_string());
    }
    let mut command = tokio::process::Command::new("python3");
    command
        .arg(&runner_path)
        .arg(&result_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&scratch);
            return Err(format!("failed to start python3: {err}"));
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(err) = stdin.write_all(request.to_string().as_bytes()).await {
            let _ = std::fs::remove_dir_all(&scratch);
            return Err(err.to_string());
        }
    }
    let output =
        match tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => {
                let _ = std::fs::remove_dir_all(&scratch);
                return Err(err.to_string());
            }
            Err(_) => {
                let _ = std::fs::remove_dir_all(&scratch);
                return Err(format!("query timed out after {timeout_ms} ms"));
            }
        };
    let stdout_text = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr_text = String::from_utf8_lossy(&output.stderr).to_string();
    let text = match std::fs::read_to_string(&result_path) {
        Ok(text) => text,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&scratch);
            return Err(format!(
                "sqlite runner produced no result (exit {}): {err}\n{stdout_text}{stderr_text}",
                output.status.code().unwrap_or(-1)
            ));
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    serde_json::from_str(&text).map_err(|err| format!("invalid runner output: {err}"))
}

fn parse_runner_query(value: &Value) -> Result<QueryResult, String> {
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(error.to_string());
    }
    let columns = value
        .get("columns")
        .and_then(Value::as_array)
        .map(|items| items.iter().map(value_to_string).collect::<Vec<_>>())
        .unwrap_or_default();
    let rows = value
        .get("rows")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|row| {
                    row.as_array()
                        .map(|cells| cells.iter().map(value_to_string).collect::<Vec<_>>())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let truncated = value
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(QueryResult {
        columns,
        rows,
        truncated,
    })
}

fn parse_schema_value(value: &Value) -> Result<Schema, String> {
    if let Some(error) = value.get("error").and_then(Value::as_str) {
        return Err(error.to_string());
    }
    let mut tables = Vec::new();
    for table in value
        .get("tables")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let mut columns = Vec::new();
        for column in table
            .get("columns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            columns.push(ColumnSchema {
                name: column
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                data_type: column
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                nullable: column
                    .get("nullable")
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                default: column
                    .get("default")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                primary_key_order: column
                    .get("primary_key")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize,
            });
        }
        let mut indexes = Vec::new();
        for index in table
            .get("indexes")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            indexes.push(IndexSchema {
                name: index
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                unique: index
                    .get("unique")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                columns: index
                    .get("columns")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        }
        tables.push(TableSchema {
            name: table
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            columns,
            indexes,
        });
    }
    Ok(Schema { tables })
}

fn parse_output(text: &str, delimiter: char, max_rows: usize) -> QueryResult {
    let mut records = parse_csv(text.trim_end_matches('\n'), delimiter);
    if records.is_empty() {
        return QueryResult::default();
    }
    let columns = records.remove(0);
    let truncated = records.len() > max_rows;
    records.truncate(max_rows);
    QueryResult {
        columns,
        rows: records,
        truncated,
    }
}

fn psql_parts(url: &str) -> Result<(String, Option<String>), String> {
    let parsed = reqwest::Url::parse(url).map_err(|err| format!("invalid postgres url: {err}"))?;
    let password = parsed.password().map(str::to_string);
    let mut stripped = parsed;
    let _ = stripped.set_password(None);
    Ok((stripped.to_string(), password))
}

async fn run_psql(
    sql: &str,
    url: &str,
    read_only: bool,
    max_rows: usize,
    timeout_ms: u64,
) -> Result<QueryResult, String> {
    let (target, password) = psql_parts(url)?;
    let mut command = tokio::process::Command::new("psql");
    command
        .args([
            "-X",
            "-q",
            "--csv",
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            sql,
            target.as_str(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(password) = &password {
        command.env("PGPASSWORD", password);
    }
    if read_only {
        command.env("PGOPTIONS", "-c default_transaction_read_only=on");
    }
    let child = command
        .spawn()
        .map_err(|err| format!("failed to start psql: {err}"))?;
    let output =
        match tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => return Err(err.to_string()),
            Err(_) => return Err(format!("query timed out after {timeout_ms} ms")),
        };
    if !output.status.success() {
        let stderr_text = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout_text = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let message = if stderr_text.is_empty() {
            stdout_text
        } else {
            stderr_text
        };
        return Err(format!(
            "psql exited with status {}: {message}",
            output.status.code().unwrap_or(-1)
        ));
    }
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    Ok(parse_output(&text, ',', max_rows))
}

pub async fn introspect(
    connection: &DatabaseConnection,
    timeout_ms: u64,
) -> Result<Schema, String> {
    match &connection.engine {
        DatabaseEngine::Sqlite(path) => {
            let request = json!({
                "path": path.to_string_lossy(),
                "action": "introspect",
                "read_only": true,
            });
            let value = run_python(request, timeout_ms)
                .await
                .map_err(|err| sanitize_message(&err, connection))?;
            parse_schema_value(&value).map_err(|err| sanitize_message(&err, connection))
        }
        DatabaseEngine::Postgres => introspect_postgres(connection, timeout_ms).await,
    }
}

async fn introspect_postgres(
    connection: &DatabaseConnection,
    timeout_ms: u64,
) -> Result<Schema, String> {
    let tables_sql = "SELECT table_name FROM information_schema.tables WHERE table_schema = current_schema() ORDER BY table_name";
    let columns_sql = "SELECT table_name, column_name, data_type, is_nullable, column_default FROM information_schema.columns WHERE table_schema = current_schema() ORDER BY table_name, ordinal_position";
    let indexes_sql = "SELECT tablename, indexname, indexdef FROM pg_indexes WHERE schemaname = current_schema() ORDER BY tablename, indexname";
    let tables = run_psql(
        tables_sql,
        &connection.target,
        true,
        MAX_MAX_ROWS,
        timeout_ms,
    )
    .await
    .map_err(|err| sanitize_message(&err, connection))?;
    let columns = run_psql(
        columns_sql,
        &connection.target,
        true,
        MAX_MAX_ROWS,
        timeout_ms,
    )
    .await
    .map_err(|err| sanitize_message(&err, connection))?;
    let indexes = run_psql(
        indexes_sql,
        &connection.target,
        true,
        MAX_MAX_ROWS,
        timeout_ms,
    )
    .await
    .map_err(|err| sanitize_message(&err, connection))?;

    let mut by_name: BTreeMap<String, TableSchema> = BTreeMap::new();
    for row in &tables.rows {
        if let Some(name) = row.first() {
            by_name.insert(
                name.clone(),
                TableSchema {
                    name: name.clone(),
                    columns: Vec::new(),
                    indexes: Vec::new(),
                },
            );
        }
    }
    for row in &columns.rows {
        let name = row.first().cloned().unwrap_or_default();
        let column = ColumnSchema {
            name: row.get(1).cloned().unwrap_or_default(),
            data_type: row.get(2).cloned().unwrap_or_default(),
            nullable: row.get(3).map(|value| value == "YES").unwrap_or(true),
            default: row.get(4).filter(|value| !value.is_empty()).cloned(),
            primary_key_order: 0,
        };
        let table = by_name.entry(name.clone()).or_insert_with(|| TableSchema {
            name,
            columns: Vec::new(),
            indexes: Vec::new(),
        });
        table.columns.push(column);
    }
    for row in &indexes.rows {
        let table_name = row.first().cloned().unwrap_or_default();
        let index_name = row.get(1).cloned().unwrap_or_default();
        let definition = row.get(2).cloned().unwrap_or_default();
        let table = by_name
            .entry(table_name.clone())
            .or_insert_with(|| TableSchema {
                name: table_name,
                columns: Vec::new(),
                indexes: Vec::new(),
            });
        table.indexes.push(IndexSchema {
            name: index_name,
            unique: definition
                .trim_start()
                .to_ascii_uppercase()
                .starts_with("CREATE UNIQUE"),
            columns: index_columns(&definition),
        });
    }
    Ok(Schema {
        tables: by_name.into_values().collect(),
    })
}

fn index_columns(definition: &str) -> Vec<String> {
    let Some(start) = definition.find('(') else {
        return Vec::new();
    };
    let Some(end) = definition.rfind(')') else {
        return Vec::new();
    };
    if end <= start {
        return Vec::new();
    }
    definition[start + 1..end]
        .split(',')
        .map(|part| part.trim().trim_matches('"').to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

pub async fn query(
    connection: &DatabaseConnection,
    sql: &str,
    max_rows: usize,
    allow_write: bool,
    timeout_ms: u64,
) -> Result<QueryResult, String> {
    let max_rows = max_rows.clamp(1, MAX_MAX_ROWS);
    let write = !is_read_only_sql(sql);
    if write {
        if connection.read_only {
            return Err(format!(
                "connection {} is read-only; set read_only = false in [databases] to allow writes",
                connection.label()
            ));
        }
        if !allow_write {
            return Err(
                "writes are disabled by default; pass --write to run a modifying statement"
                    .to_string(),
            );
        }
    }
    match &connection.engine {
        DatabaseEngine::Sqlite(path) => {
            let request = json!({
                "path": path.to_string_lossy(),
                "action": "query",
                "query": sql,
                "max_rows": max_rows,
                "read_only": !write,
            });
            let value = run_python(request, timeout_ms)
                .await
                .map_err(|err| sanitize_message(&err, connection))?;
            parse_runner_query(&value).map_err(|err| sanitize_message(&err, connection))
        }
        DatabaseEngine::Postgres => run_psql(sql, &connection.target, !write, max_rows, timeout_ms)
            .await
            .map_err(|err| sanitize_message(&err, connection)),
    }
}

pub async fn parse_desired_schema(desired_sql: &str, timeout_ms: u64) -> Result<Schema, String> {
    let request = json!({
        "action": "parse_schema",
        "schema": desired_sql,
    });
    let value = run_python(request, timeout_ms).await?;
    parse_schema_value(&value)
}

pub async fn draft_migration(
    connection: &DatabaseConnection,
    desired_sql: &str,
    timeout_ms: u64,
) -> Result<MigrationPlan, String> {
    let desired = parse_desired_schema(desired_sql, timeout_ms).await?;
    let live = introspect(connection, timeout_ms).await?;
    Ok(diff_schemas(&live, &desired))
}

pub fn diff_schemas(live: &Schema, desired: &Schema) -> MigrationPlan {
    let mut statements = Vec::new();
    let mut warnings = Vec::new();
    let live_tables: BTreeMap<&str, &TableSchema> = live
        .tables
        .iter()
        .map(|table| (table.name.as_str(), table))
        .collect();
    let desired_names: BTreeSet<&str> = desired
        .tables
        .iter()
        .map(|table| table.name.as_str())
        .collect();
    for table in &desired.tables {
        match live_tables.get(table.name.as_str()) {
            None => {
                statements.push(create_table_sql(table));
                for index in &table.indexes {
                    statements.push(create_index_sql(table, index));
                }
            }
            Some(existing) => {
                let live_columns: BTreeSet<&str> = existing
                    .columns
                    .iter()
                    .map(|column| column.name.as_str())
                    .collect();
                let desired_columns: BTreeSet<&str> = table
                    .columns
                    .iter()
                    .map(|column| column.name.as_str())
                    .collect();
                for column in &table.columns {
                    if live_columns.contains(column.name.as_str()) {
                        continue;
                    }
                    let mut definition = column_definition(column, false);
                    if !column.nullable && column.default.is_none() && column.primary_key_order == 0
                    {
                        definition = column_definition(column, true);
                        warnings.push(format!(
                            "column {}.{} is NOT NULL without a default; adding it as nullable",
                            table.name, column.name
                        ));
                    }
                    statements.push(format!(
                        "ALTER TABLE {} ADD COLUMN {definition};",
                        quote_ident(&table.name)
                    ));
                }
                for column in &existing.columns {
                    if !desired_columns.contains(column.name.as_str()) {
                        warnings.push(format!(
                            "column {}.{} exists in the database but not in the desired schema; leaving it in place",
                            table.name, column.name
                        ));
                    }
                }
                let live_indexes: BTreeSet<&str> = existing
                    .indexes
                    .iter()
                    .map(|index| index.name.as_str())
                    .collect();
                for index in &table.indexes {
                    if !live_indexes.contains(index.name.as_str()) {
                        statements.push(create_index_sql(table, index));
                    }
                }
            }
        }
    }
    for table in &live.tables {
        if !desired_names.contains(table.name.as_str()) {
            warnings.push(format!(
                "table {} exists in the database but not in the desired schema; not dropping it",
                table.name
            ));
        }
    }
    MigrationPlan {
        statements,
        warnings,
    }
}

pub async fn apply_statements(
    connection: &DatabaseConnection,
    statements: &[String],
    timeout_ms: u64,
) -> Result<usize, String> {
    if connection.read_only {
        return Err(format!(
            "connection {} is read-only; set read_only = false in [databases] to apply migrations",
            connection.label()
        ));
    }
    for statement in statements {
        query(connection, statement, 1, true, timeout_ms).await?;
    }
    Ok(statements.len())
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn column_definition(column: &ColumnSchema, relax_null: bool) -> String {
    let data_type = if column.data_type.trim().is_empty() {
        "TEXT"
    } else {
        column.data_type.trim()
    };
    let mut definition = format!("{} {}", quote_ident(&column.name), data_type);
    if !column.nullable && !relax_null {
        definition.push_str(" NOT NULL");
    }
    if let Some(default) = &column.default {
        if !default.trim().is_empty() {
            definition.push_str(&format!(" DEFAULT {}", default.trim()));
        }
    }
    definition
}

fn create_table_sql(table: &TableSchema) -> String {
    let mut parts: Vec<String> = table
        .columns
        .iter()
        .map(|column| column_definition(column, false))
        .collect();
    let mut primary: Vec<&ColumnSchema> = table
        .columns
        .iter()
        .filter(|column| column.primary_key_order > 0)
        .collect();
    primary.sort_by_key(|column| column.primary_key_order);
    if !primary.is_empty() {
        let names = primary
            .iter()
            .map(|column| quote_ident(&column.name))
            .collect::<Vec<_>>()
            .join(", ");
        parts.push(format!("PRIMARY KEY ({names})"));
    }
    format!(
        "CREATE TABLE {} ({});",
        quote_ident(&table.name),
        parts.join(", ")
    )
}

fn create_index_sql(table: &TableSchema, index: &IndexSchema) -> String {
    let unique = if index.unique { "UNIQUE " } else { "" };
    let columns = index
        .columns
        .iter()
        .map(|column| quote_ident(column))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "CREATE {unique}INDEX {} ON {} ({columns});",
        quote_ident(&index.name),
        quote_ident(&table.name)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_credentials_in_urls_and_queries() {
        assert_eq!(
            redact_url("postgres://user:s3cret@db.example:5432/app"),
            "postgres://user:***@db.example:5432/app"
        );
        assert_eq!(
            redact_url("postgresql://db.example/app?password=s3cret&sslmode=require"),
            "postgresql://db.example/app?password=***&sslmode=require"
        );
        assert_eq!(redact_url("data/app.db"), "data/app.db");
        assert_eq!(
            redact_url("postgres://user@db.example/app"),
            "postgres://user@db.example/app"
        );
    }

    #[test]
    fn resolves_engines_and_connection_names() {
        let root = Path::new("/tmp/db-test");
        assert_eq!(
            parse_engine("postgres://user:pass@localhost/app", root).unwrap(),
            DatabaseEngine::Postgres
        );
        assert_eq!(
            parse_engine("data/app.db", root).unwrap(),
            DatabaseEngine::Sqlite(root.join("data/app.db"))
        );
        assert_eq!(
            parse_engine("sqlite:///tmp/x.db", root).unwrap(),
            DatabaseEngine::Sqlite(PathBuf::from("/tmp/x.db"))
        );
        assert!(parse_engine("mysql://root@localhost/shop", root).is_err());
        let mut config = Config::default();
        config.databases.insert(
            "prod".to_string(),
            tipple_config::DatabaseConfig {
                url: "postgres://user:secret@db.example/app".to_string(),
                read_only: true,
            },
        );
        let connection = DatabaseConnection::resolve("prod", &config, root).unwrap();
        assert_eq!(connection.name.as_deref(), Some("prod"));
        assert_eq!(connection.display, "postgres://user:***@db.example/app");
        assert!(connection.read_only);
        assert!(!connection.label().contains("secret"));
    }

    #[test]
    fn sanitize_message_masks_every_query_secret() {
        let root = Path::new("/tmp/db-test");
        let mut config = Config::default();
        config.databases.insert(
            "api".to_string(),
            tipple_config::DatabaseConfig {
                url: "postgres://user:pw1@db.example/app?api_key=key1&token=tok1".to_string(),
                read_only: true,
            },
        );
        let connection = DatabaseConnection::resolve("api", &config, root).unwrap();
        let cleaned = sanitize_message("failed calling db.example with pw1 key1 tok1", &connection);
        assert!(!cleaned.contains("pw1"));
        assert!(!cleaned.contains("key1"));
        assert!(!cleaned.contains("tok1"));
        assert!(cleaned.contains("***"));
        assert_eq!(
            redact_url("postgres://db.example/app?api-key=key1"),
            "postgres://db.example/app?api-key=***"
        );
    }

    #[test]
    fn recognizes_read_only_statements() {
        assert!(is_read_only_sql("SELECT * FROM t"));
        assert!(is_read_only_sql("  WITH x AS (SELECT 1) SELECT * FROM x"));
        assert!(is_read_only_sql("PRAGMA table_info(t)"));
        assert!(is_read_only_sql("PRAGMA main.index_list(users)"));
        assert!(is_read_only_sql("-- explain the plan\nSELECT 1"));
        assert!(is_read_only_sql("/* block */ SELECT 1"));
        assert!(!is_read_only_sql("INSERT INTO t VALUES (1)"));
        assert!(!is_read_only_sql("ALTER TABLE t ADD COLUMN c TEXT"));
        assert!(!is_read_only_sql("PRAGMA user_version = 5"));
        assert!(!is_read_only_sql("PRAGMA journal_mode(WAL)"));
        assert!(!is_read_only_sql("ATTACH DATABASE 'side.db' AS side"));
        assert!(!is_read_only_sql("DETACH DATABASE side"));
        assert!(!is_read_only_sql("WITH x AS (SELECT 1) DELETE FROM t"));
        assert!(!is_read_only_sql("WITH x AS (SELECT 1) UPDATE t SET c = 1"));
        assert!(is_read_only_sql("SELECT 'delete from t' AS note"));
        assert!(!is_read_only_sql("EXPLAIN ANALYZE DELETE FROM t"));
        assert!(!is_read_only_sql(
            "EXPLAIN QUERY PLAN INSERT INTO t VALUES (1)"
        ));
        assert!(!is_read_only_sql("SELECT * INTO backup FROM t"));
        assert!(is_read_only_sql("EXPLAIN SELECT * FROM t"));
        assert!(is_read_only_sql("SELECT 1 -- delete from t"));
        assert!(is_read_only_sql("SELECT /* update */ 1"));
    }

    #[test]
    fn diffs_schemas_into_safe_migration_statements() {
        let live = Schema {
            tables: vec![TableSchema {
                name: "users".to_string(),
                columns: vec![
                    ColumnSchema {
                        name: "id".to_string(),
                        data_type: "INTEGER".to_string(),
                        nullable: false,
                        default: None,
                        primary_key_order: 1,
                    },
                    ColumnSchema {
                        name: "legacy".to_string(),
                        data_type: "TEXT".to_string(),
                        nullable: true,
                        default: None,
                        primary_key_order: 0,
                    },
                ],
                indexes: Vec::new(),
            }],
        };
        let desired = Schema {
            tables: vec![
                TableSchema {
                    name: "users".to_string(),
                    columns: vec![
                        ColumnSchema {
                            name: "id".to_string(),
                            data_type: "INTEGER".to_string(),
                            nullable: false,
                            default: None,
                            primary_key_order: 1,
                        },
                        ColumnSchema {
                            name: "email".to_string(),
                            data_type: "TEXT".to_string(),
                            nullable: false,
                            default: None,
                            primary_key_order: 0,
                        },
                    ],
                    indexes: vec![IndexSchema {
                        name: "idx_users_email".to_string(),
                        unique: true,
                        columns: vec!["email".to_string()],
                    }],
                },
                TableSchema {
                    name: "posts".to_string(),
                    columns: vec![
                        ColumnSchema {
                            name: "id".to_string(),
                            data_type: "INTEGER".to_string(),
                            nullable: false,
                            default: None,
                            primary_key_order: 1,
                        },
                        ColumnSchema {
                            name: "title".to_string(),
                            data_type: "TEXT".to_string(),
                            nullable: false,
                            default: None,
                            primary_key_order: 0,
                        },
                    ],
                    indexes: Vec::new(),
                },
            ],
        };
        let plan = diff_schemas(&live, &desired);
        assert_eq!(
            plan.statements,
            vec![
                "ALTER TABLE \"users\" ADD COLUMN \"email\" TEXT;".to_string(),
                "CREATE UNIQUE INDEX \"idx_users_email\" ON \"users\" (\"email\");".to_string(),
                "CREATE TABLE \"posts\" (\"id\" INTEGER NOT NULL, \"title\" TEXT NOT NULL, PRIMARY KEY (\"id\"));".to_string(),
            ]
        );
        assert!(plan
            .warnings
            .iter()
            .any(|warning| warning.contains("users.legacy")));
    }
}
