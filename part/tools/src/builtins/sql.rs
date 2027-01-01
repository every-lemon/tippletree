use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::builtins::csv::{parse_csv, render_table};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};
use tipple_sandbox::PathMode;

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 300_000;
const DEFAULT_MAX_ROWS: usize = 200;
const MAX_MAX_ROWS: usize = 5_000;
const MAX_OUTPUT_CHARS: usize = 40_000;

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


def main():
    if len(sys.argv) < 2:
        sys.stderr.write("usage: sqlite_runner.py <result-path>\n")
        return 2
    result_path = sys.argv[1]
    request = json.load(sys.stdin)
    output = {}
    try:
        conn = sqlite3.connect(request["path"])
        action = request.get("action", "query")
        max_rows = int(request.get("max_rows") or 200)
        if action == "tables":
            cursor = conn.execute(
                "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') "
                "AND name NOT LIKE 'sqlite_%' ORDER BY name"
            )
            rows = [[render_value(value) for value in row] for row in cursor.fetchall()]
            output = {"columns": ["name"], "rows": rows, "truncated": False}
        elif action == "schema":
            tables = [
                row[0]
                for row in conn.execute(
                    "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') "
                    "AND name NOT LIKE 'sqlite_%' ORDER BY name"
                ).fetchall()
            ]
            rows = []
            for table in tables:
                info = conn.execute("PRAGMA table_info(%s)" % quote_ident(table)).fetchall()
                for column in info:
                    rows.append([table] + [render_value(value) for value in column[1:]])
            output = {
                "columns": ["table", "column", "type", "not_null", "default", "primary_key"],
                "rows": rows,
                "truncated": False,
            }
        elif action == "indexes":
            rows = []
            for table in [
                row[0]
                for row in conn.execute(
                    "SELECT name FROM sqlite_master WHERE type IN ('table', 'view') "
                    "AND name NOT LIKE 'sqlite_%' ORDER BY name"
                ).fetchall()
            ]:
                for idx in conn.execute("PRAGMA index_list(%s)" % quote_ident(table)).fetchall():
                    idx_name = idx[1]
                    if idx_name.startswith("sqlite_autoindex"):
                        continue
                    idx_cols = [
                        row[2]
                        for row in conn.execute(
                            "PRAGMA index_info(%s)" % quote_ident(idx_name)
                        ).fetchall()
                        if row[2] is not None
                    ]
                    rows.append(
                        [table, idx_name, "yes" if idx[2] else "no", ", ".join(idx_cols)]
                    )
            output = {
                "columns": ["table", "index", "unique", "columns"],
                "rows": rows,
                "truncated": False,
            }
        else:
            cursor = conn.execute(request.get("query", ""))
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
                affected = cursor.rowcount if cursor.rowcount is not None and cursor.rowcount >= 0 else 0
                output = {"columns": ["affected_rows"], "rows": [[affected]], "truncated": False}
        conn.close()
    except Exception as error:
        output = {"error": "%s: %s" % (type(error).__name__, error)}
    with open(result_path, "w", encoding="utf-8") as handle:
        json.dump(output, handle, default=str)
    return 0


if __name__ == "__main__":
    sys.exit(main())
"#;

pub struct SqlTool;

enum Engine {
    Sqlite(PathBuf),
    Postgres(String),
    Mysql(MysqlTarget),
}

struct MysqlTarget {
    host: String,
    port: u16,
    user: String,
    password: Option<String>,
    database: String,
}

struct QueryResult {
    columns: Vec<String>,
    rows: Vec<Vec<String>>,
    truncated: bool,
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

fn sqlite_path(connection: &str) -> Option<String> {
    if let Some(rest) = connection.strip_prefix("sqlite://") {
        return Some(rest.to_string());
    }
    if let Some(rest) = connection.strip_prefix("sqlite:") {
        return Some(rest.to_string());
    }
    if connection.contains("://") {
        return None;
    }
    Some(connection.to_string())
}

fn resolve_engine(connection: &str, ctx: &ToolContext) -> Result<Engine, ToolError> {
    if connection.starts_with("postgres://") || connection.starts_with("postgresql://") {
        return Ok(Engine::Postgres(connection.to_string()));
    }
    if connection.starts_with("mysql://") || connection.starts_with("mariadb://") {
        let url = reqwest::Url::parse(connection)
            .map_err(|err| ToolError::InvalidArgs(format!("invalid mysql url: {err}")))?;
        let host = url.host_str().unwrap_or("localhost").to_string();
        let port = url.port().unwrap_or(3306);
        let user = url.username().to_string();
        let password = url.password().map(str::to_string);
        let database = url.path().trim_start_matches('/').to_string();
        return Ok(Engine::Mysql(MysqlTarget {
            host,
            port,
            user,
            password,
            database,
        }));
    }
    let Some(raw_path) = sqlite_path(connection) else {
        return Err(ToolError::InvalidArgs(format!(
            "unsupported connection: {connection} (use a sqlite file path, sqlite://, postgres://, or mysql://)"
        )));
    };
    let resolved = ctx.resolve(&raw_path);
    Ok(Engine::Sqlite(resolved))
}

fn strip_sql_literals(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\'' || ch == '"' || ch == '[' {
            let close = if ch == '[' { ']' } else { ch };
            i += 1;
            while i < chars.len() {
                if chars[i] == close {
                    if close != ']' && i + 1 < chars.len() && chars[i + 1] == close {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if ch == '-' && i + 1 < chars.len() && chars[i + 1] == '-' {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            out.push(' ');
            continue;
        }
        if ch == '/' && i + 1 < chars.len() && chars[i + 1] == '*' {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            out.push(' ');
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn sql_words(sql: &str) -> Vec<String> {
    sql.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .filter(|word| !word.is_empty())
        .map(|word| word.to_ascii_lowercase())
        .collect()
}

fn statement_is_read_only(statement: &str) -> bool {
    let words = sql_words(statement);
    let Some(first) = words.first().map(String::as_str) else {
        return false;
    };
    match first {
        "select" | "values" | "explain" => true,
        "with" => !words.iter().any(|word| {
            matches!(
                word.as_str(),
                "insert" | "update" | "delete" | "replace" | "create" | "drop" | "alter"
            )
        }),
        "pragma" => {
            if statement.contains('=') {
                return false;
            }
            !matches!(
                words.get(1).map(String::as_str),
                Some("optimize" | "incremental_vacuum" | "wal_checkpoint" | "shrink_memory")
            )
        }
        _ => false,
    }
}

fn is_read_only_sql(sql: &str) -> bool {
    let cleaned = strip_sql_literals(sql);
    let mut saw_statement = false;
    for statement in cleaned.split(';') {
        let trimmed = statement.trim();
        if trimmed.is_empty() {
            continue;
        }
        saw_statement = true;
        if !statement_is_read_only(trimmed) {
            return false;
        }
    }
    saw_statement
}

async fn run_python(
    script: &str,
    request: Value,
    timeout_ms: u64,
    ctx: &ToolContext,
) -> Result<Value, String> {
    let scratch = std::env::temp_dir().join(format!(
        "tipple-sql-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&scratch).map_err(|err| err.to_string())?;
    let runner_path = scratch.join("runner.py");
    let result_path = scratch.join("result.json");
    if let Err(err) = std::fs::write(&runner_path, script) {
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
    if let Some(sandbox) = &ctx.sandbox {
        command.env_clear();
        for (key, value) in sandbox.scrubbed_env() {
            command.env(key, value);
        }
    }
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

fn outcome_text(result: &QueryResult, format: &str) -> Result<String, ToolError> {
    match format {
        "json" => {
            let items: Vec<Value> = result
                .rows
                .iter()
                .map(|row| {
                    let mut map = serde_json::Map::new();
                    for (index, column) in result.columns.iter().enumerate() {
                        map.insert(
                            column.clone(),
                            Value::String(row.get(index).cloned().unwrap_or_default()),
                        );
                    }
                    Value::Object(map)
                })
                .collect();
            serde_json::to_string_pretty(&Value::Array(items))
                .map_err(|err| ToolError::Other(err.to_string()))
        }
        "csv" => {
            let escape = |value: &str| -> String {
                if value.contains([',', '"', '\n', '\r']) {
                    format!("\"{}\"", value.replace('"', "\"\""))
                } else {
                    value.to_string()
                }
            };
            let mut lines = vec![result
                .columns
                .iter()
                .map(|column| escape(column))
                .collect::<Vec<_>>()
                .join(",")];
            for row in &result.rows {
                lines.push(
                    row.iter()
                        .map(|cell| escape(cell))
                        .collect::<Vec<_>>()
                        .join(","),
                );
            }
            Ok(lines.join("\n"))
        }
        "table" | "" => Ok(render_table(&result.columns, &result.rows)),
        other => Err(ToolError::InvalidArgs(format!(
            "unknown format: {other} (use table, json, or csv)"
        ))),
    }
}

fn parse_runner_result(value: &Value) -> Result<QueryResult, String> {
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

fn cli_sql(action: &str, query: Option<&str>, engine: &Engine) -> Result<String, ToolError> {
    let sql = match (action, query) {
        ("query", Some(sql)) => sql.to_string(),
        ("query", None) => {
            return Err(ToolError::InvalidArgs(
                "missing query for action=query".to_string(),
            ));
        }
        ("tables", _) => match engine {
            Engine::Postgres(_) => "SELECT table_schema, table_name FROM information_schema.tables WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY 1, 2".to_string(),
            Engine::Mysql(target) => {
                if target.database.is_empty() {
                    "SELECT table_schema, table_name FROM information_schema.tables WHERE table_schema NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') ORDER BY 1, 2".to_string()
                } else {
                    "SELECT table_schema, table_name FROM information_schema.tables WHERE table_schema = DATABASE() ORDER BY 2".to_string()
                }
            }
            Engine::Sqlite(_) => String::new(),
        },
        ("indexes", _) => match engine {
            Engine::Postgres(_) => "SELECT tablename, indexname, indexdef FROM pg_indexes WHERE schemaname NOT IN ('pg_catalog', 'information_schema') ORDER BY 1, 2".to_string(),
            Engine::Mysql(target) => {
                if target.database.is_empty() {
                    "SELECT table_schema, table_name, index_name, column_name FROM information_schema.statistics WHERE table_schema NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') ORDER BY 1, 2, 3, seq_in_index".to_string()
                } else {
                    "SELECT table_name, index_name, column_name FROM information_schema.statistics WHERE table_schema = DATABASE() ORDER BY 1, 2, seq_in_index".to_string()
                }
            }
            Engine::Sqlite(_) => String::new(),
        },
        ("schema", _) => match engine {
            Engine::Postgres(_) => "SELECT table_name, column_name, data_type, is_nullable FROM information_schema.columns WHERE table_schema NOT IN ('pg_catalog', 'information_schema') ORDER BY table_name, ordinal_position".to_string(),
            Engine::Mysql(target) => {
                if target.database.is_empty() {
                    "SELECT table_schema, table_name, column_name, data_type FROM information_schema.columns WHERE table_schema NOT IN ('mysql', 'information_schema', 'performance_schema', 'sys') ORDER BY table_schema, table_name, ordinal_position".to_string()
                } else {
                    "SELECT table_name, column_name, data_type, is_nullable FROM information_schema.columns WHERE table_schema = DATABASE() ORDER BY table_name, ordinal_position".to_string()
                }
            }
            Engine::Sqlite(_) => String::new(),
        },
        (other, _) => {
            return Err(ToolError::InvalidArgs(format!(
                "unknown action: {other}"
            )));
        }
    };
    Ok(sql)
}

async fn run_cli(
    binary: &str,
    args: &[String],
    envs: &[(String, String)],
    timeout_ms: u64,
    ctx: &ToolContext,
    delimiter: char,
    max_rows: usize,
) -> Result<QueryResult, String> {
    let mut command = tokio::process::Command::new(binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(sandbox) = &ctx.sandbox {
        command.env_clear();
        for (key, value) in sandbox.scrubbed_env() {
            command.env(key, value);
        }
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    let child = command
        .spawn()
        .map_err(|err| format!("failed to start {binary}: {err}"))?;
    let output =
        match tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => return Err(err.to_string()),
            Err(_) => return Err(format!("query timed out after {timeout_ms} ms")),
        };
    let stdout_text = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr_text = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
        let message = stderr_text.trim();
        let message = if message.is_empty() {
            stdout_text.trim().to_string()
        } else {
            message.to_string()
        };
        return Err(format!(
            "{binary} exited with status {}: {message}",
            output.status.code().unwrap_or(-1)
        ));
    }
    let mut records = parse_csv(stdout_text.trim_end_matches('\n'), delimiter);
    if records.is_empty() {
        return Ok(QueryResult {
            columns: Vec::new(),
            rows: Vec::new(),
            truncated: false,
        });
    }
    let columns = records.remove(0);
    let truncated = records.len() > max_rows;
    records.truncate(max_rows);
    Ok(QueryResult {
        columns,
        rows: records,
        truncated,
    })
}

#[async_trait::async_trait]
impl Tool for SqlTool {
    fn name(&self) -> &str {
        "sql"
    }

    fn description(&self) -> &str {
        "Run SQL against SQLite files (via python3's sqlite3), PostgreSQL (psql), or MySQL (mysql): query rows, list tables, describe schemas, or list indexes"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "connection": {
                    "type": "string",
                    "description": "SQLite file path, sqlite://path, postgres://user:pass@host/db, or mysql://user:pass@host/db"
                },
                "action": {
                    "type": "string",
                    "enum": ["query", "tables", "schema", "indexes"],
                    "description": "Operation to perform (default query)"
                },
                "query": {"type": "string", "description": "SQL statement for action=query"},
                "max_rows": {"type": "integer", "description": "Maximum rows to return (default 200, max 5000)"},
                "format": {"type": "string", "enum": ["table", "json", "csv"], "description": "Row output format (default table)"},
                "timeout_ms": {"type": "integer", "description": "Query timeout in milliseconds (default 30000)"}
            },
            "required": ["connection"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let connection = input
            .get("connection")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing connection".to_string()))?;
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("query");
        let query = input.get("query").and_then(Value::as_str);
        let max_rows = input
            .get("max_rows")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_MAX_ROWS)
            .min(MAX_MAX_ROWS);
        let format = input
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("table");
        let timeout_ms = input
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .min(MAX_TIMEOUT_MS);
        let engine = resolve_engine(connection, ctx)?;
        let label = match &engine {
            Engine::Sqlite(path) => path.to_string_lossy().to_string(),
            Engine::Postgres(_) => "postgres".to_string(),
            Engine::Mysql(_) => "mysql".to_string(),
        };
        let kind = if action == "query" {
            match &engine {
                Engine::Sqlite(_) => ToolKind::Write,
                _ => ToolKind::Read,
            }
        } else {
            ToolKind::Read
        };
        let result = match &engine {
            Engine::Sqlite(path) => {
                let mode = if action == "query" {
                    match query {
                        Some(sql) if is_read_only_sql(sql) => PathMode::Read,
                        Some(_) => PathMode::Write,
                        None => PathMode::Read,
                    }
                } else {
                    PathMode::Read
                };
                let checked = ctx.check_path(&path.to_string_lossy(), mode)?;
                if action == "query" && query.is_none() {
                    return Err(ToolError::InvalidArgs(
                        "missing query for action=query".to_string(),
                    ));
                }
                let request = json!({
                    "path": checked.to_string_lossy(),
                    "action": action,
                    "query": query,
                    "max_rows": max_rows
                });
                match run_python(SQLITE_RUNNER, request, timeout_ms, ctx).await {
                    Ok(value) => match parse_runner_result(&value) {
                        Ok(result) => result,
                        Err(message) => {
                            return Ok(ToolOutput::error(
                                ToolKind::Read,
                                label,
                                format!("query failed: {message}"),
                            ));
                        }
                    },
                    Err(message) => {
                        return Ok(ToolOutput::error(ToolKind::Read, label, message));
                    }
                }
            }
            Engine::Postgres(url) => {
                let sql = cli_sql(action, query, &engine)?;
                let args = vec![
                    "-X".to_string(),
                    "-q".to_string(),
                    "--csv".to_string(),
                    "-v".to_string(),
                    "ON_ERROR_STOP=1".to_string(),
                    "-c".to_string(),
                    sql,
                    url.clone(),
                ];
                match run_cli("psql", &args, &[], timeout_ms, ctx, ',', max_rows).await {
                    Ok(result) => result,
                    Err(message) => {
                        return Ok(ToolOutput::error(ToolKind::Read, label, message));
                    }
                }
            }
            Engine::Mysql(target) => {
                let sql = cli_sql(action, query, &engine)?;
                let mut args = vec![
                    "--batch".to_string(),
                    "--raw".to_string(),
                    format!("--host={}", target.host),
                    format!("--port={}", target.port),
                    format!("--user={}", target.user),
                ];
                if !target.database.is_empty() {
                    args.push(target.database.clone());
                }
                args.push("-e".to_string());
                args.push(sql);
                let mut envs = Vec::new();
                if let Some(password) = &target.password {
                    envs.push(("MYSQL_PWD".to_string(), password.clone()));
                }
                match run_cli("mysql", &args, &envs, timeout_ms, ctx, '\t', max_rows).await {
                    Ok(result) => result,
                    Err(message) => {
                        return Ok(ToolOutput::error(ToolKind::Read, label, message));
                    }
                }
            }
        };
        let kind_for_error = kind;
        let rendered = outcome_text(&result, format)?;
        let mut content = format!(
            "connection: {label}\n{} row(s) returned\n{}",
            result.rows.len(),
            rendered
        );
        if result.truncated {
            content.push_str(&format!(
                "\n[result truncated at {max_rows} rows; add LIMIT or raise max_rows]"
            ));
        }
        let content = truncate_output(content.trim_end(), MAX_OUTPUT_CHARS);
        Ok(ToolOutput {
            is_error: false,
            display: ToolDisplay::new(kind_for_error, label).with_preview(first_lines(&content, 8)),
            content,
            images: Vec::new(),
            usage: None,
            cost_usd: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-sql-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn detects_read_only_statements() {
        assert!(is_read_only_sql("SELECT * FROM t"));
        assert!(is_read_only_sql("  with x as (select 1) select * from x"));
        assert!(is_read_only_sql("PRAGMA table_info(t)"));
        assert!(!is_read_only_sql("DELETE FROM t"));
        assert!(!is_read_only_sql("INSERT INTO t VALUES (1)"));
        assert!(!is_read_only_sql("DROP TABLE t"));
        assert!(!is_read_only_sql(
            "WITH gone AS (SELECT id FROM t) DELETE FROM t WHERE id IN (SELECT id FROM gone)"
        ));
        assert!(!is_read_only_sql("SELECT 1; DELETE FROM t"));
        assert!(!is_read_only_sql("PRAGMA journal_mode=WAL"));
        assert!(!is_read_only_sql("PRAGMA optimize"));
        assert!(is_read_only_sql("SELECT replace(name, 'a', 'b') FROM t"));
        assert!(is_read_only_sql("SELECT 'delete from t' AS note"));
        assert!(is_read_only_sql("-- delete rows\nSELECT * FROM t"));
        assert!(is_read_only_sql("/* update */ SELECT * FROM t;"));
    }

    #[test]
    fn resolves_engines_from_connection_strings() {
        let root = temp_dir("engines");
        let ctx = ToolContext::new(&root);
        let sqlite = resolve_engine("data/app.db", &ctx).unwrap();
        match sqlite {
            Engine::Sqlite(path) => assert_eq!(path, root.join("data/app.db")),
            _ => panic!("expected sqlite engine"),
        }
        let prefixed = resolve_engine("sqlite:///tmp/x.db", &ctx).unwrap();
        match prefixed {
            Engine::Sqlite(path) => assert_eq!(path, PathBuf::from("/tmp/x.db")),
            _ => panic!("expected sqlite engine"),
        }
        assert!(matches!(
            resolve_engine("postgres://user:pass@localhost/db", &ctx).unwrap(),
            Engine::Postgres(_)
        ));
        match resolve_engine("mysql://root:secret@localhost:3307/shop", &ctx).unwrap() {
            Engine::Mysql(target) => {
                assert_eq!(target.host, "localhost");
                assert_eq!(target.port, 3307);
                assert_eq!(target.user, "root");
                assert_eq!(target.database, "shop");
                assert_eq!(target.password.as_deref(), Some("secret"));
            }
            _ => panic!("expected mysql engine"),
        }
    }

    #[tokio::test]
    async fn queries_tables_schema_and_writes_on_sqlite() {
        let root = temp_dir("sqlite");
        let tool = SqlTool;
        let ctx = ToolContext::new(&root);
        let create = tool
            .execute(
                json!({
                    "connection": "app.db",
                    "query": "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, score REAL)"
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!create.is_error, "{}", create.content);
        let insert = tool
            .execute(
                json!({
                    "connection": "app.db",
                    "query": "INSERT INTO users (name, score) VALUES ('Ada', 91.5), ('Linus', 73.25)"
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!insert.is_error, "{}", insert.content);
        assert!(insert.content.contains("affected_rows"));
        let query = tool
            .execute(
                json!({
                    "connection": "app.db",
                    "query": "SELECT name, score FROM users ORDER BY score DESC",
                    "format": "json"
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!query.is_error, "{}", query.content);
        assert!(query.content.contains("\"name\": \"Ada\""));
        assert!(query.content.contains("\"score\": \"91.5\""));
        let tables = tool
            .execute(json!({"connection": "app.db", "action": "tables"}), &ctx)
            .await
            .unwrap();
        assert!(tables.content.contains("users"));
        let schema = tool
            .execute(json!({"connection": "app.db", "action": "schema"}), &ctx)
            .await
            .unwrap();
        assert!(schema.content.contains("score"));
        assert!(schema.content.contains("REAL"));
        tool.execute(
            json!({"connection": "app.db", "query": "CREATE INDEX idx_users_name ON users (name)"}),
            &ctx,
        )
        .await
        .unwrap();
        let indexes = tool
            .execute(json!({"connection": "app.db", "action": "indexes"}), &ctx)
            .await
            .unwrap();
        assert!(!indexes.is_error, "{}", indexes.content);
        assert!(
            indexes.content.contains("idx_users_name"),
            "{}",
            indexes.content
        );
        assert!(indexes.content.contains("name"), "{}", indexes.content);
    }

    #[tokio::test]
    async fn reports_sql_errors_and_truncation() {
        let root = temp_dir("errors");
        let tool = SqlTool;
        let ctx = ToolContext::new(&root);
        let failed = tool
            .execute(
                json!({"connection": "app.db", "query": "SELECT * FROM missing_table"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(failed.is_error);
        assert!(failed.content.contains("no such table"));
        tool.execute(
            json!({"connection": "app.db", "query": "CREATE TABLE n (v INTEGER)"}),
            &ctx,
        )
        .await
        .unwrap();
        tool.execute(
            json!({"connection": "app.db", "query": "INSERT INTO n VALUES (1), (2), (3), (4)"}),
            &ctx,
        )
        .await
        .unwrap();
        let truncated = tool
            .execute(
                json!({"connection": "app.db", "query": "SELECT v FROM n ORDER BY v", "max_rows": 2}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!truncated.is_error);
        assert!(truncated.content.contains("2 row(s) returned"));
        assert!(truncated.content.contains("result truncated at 2 rows"));
    }
}
