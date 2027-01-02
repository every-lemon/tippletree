use serde_json::{json, Value};

use crate::builtins::csv::render_table;
use crate::db::{
    is_read_only_sql, query, DatabaseConnection, DatabaseEngine, QueryResult, DEFAULT_MAX_ROWS,
    DEFAULT_TIMEOUT_MS, MAX_MAX_ROWS, MAX_TIMEOUT_MS,
};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};
use tipple_sandbox::PathMode;

const MAX_OUTPUT_CHARS: usize = 40_000;

pub struct DbQueryTool;

fn render_rows(result: &QueryResult, format: &str) -> Result<String, String> {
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
                .map_err(|err| format!("cannot render json: {err}"))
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
        "table" => Ok(render_table(&result.columns, &result.rows)),
        other => Err(format!("unknown format: {other} (use table, json, or csv)")),
    }
}

fn format_output(
    connection: &DatabaseConnection,
    result: &QueryResult,
    rendered: &str,
    max_rows: usize,
) -> String {
    let mut content = format!(
        "connection: {}\n{} row(s) returned\n{}",
        connection.label(),
        result.rows.len(),
        rendered
    );
    if result.truncated {
        content.push_str(&format!(
            "\n[result truncated at {max_rows} rows; add LIMIT or raise max_rows]"
        ));
    }
    content
}

#[async_trait::async_trait]
impl Tool for DbQueryTool {
    fn name(&self) -> &str {
        "db_query"
    }

    fn description(&self) -> &str {
        "Run a read-only SQL query against a SQLite or PostgreSQL database: a [databases.<name>] connection from config.toml, a SQLite file path, or a postgres:// URL; writes are refused and calls follow the configured tool policy"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "connection": {
                    "type": "string",
                    "description": "Connection name from [databases.<name>] in config.toml, a SQLite file path, or a postgres:// URL"
                },
                "sql": {"type": "string", "description": "Read-only SQL statement to run"},
                "max_rows": {"type": "integer", "description": "Maximum rows to return (default 200, max 5000)"},
                "format": {"type": "string", "enum": ["table", "json", "csv"], "description": "Row output format (default table)"},
                "timeout_ms": {"type": "integer", "description": "Query timeout in milliseconds (default 30000)"}
            },
            "required": ["connection", "sql"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let target = input
            .get("connection")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("missing connection".to_string()))?;
        let sql = input
            .get("sql")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("missing sql".to_string()))?;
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
        if !matches!(format, "table" | "json" | "csv") {
            return Err(ToolError::InvalidArgs(format!(
                "unknown format: {format} (use table, json, or csv)"
            )));
        }
        let timeout_ms = input
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .min(MAX_TIMEOUT_MS);
        let config = tipple_config::load().unwrap_or_default();
        let connection = match DatabaseConnection::resolve(target, &config, &ctx.cwd) {
            Ok(connection) => connection,
            Err(message) => return Ok(ToolOutput::error(ToolKind::Read, "db_query", message)),
        };
        if let DatabaseEngine::Sqlite(path) = &connection.engine {
            ctx.check_path(&path.to_string_lossy(), PathMode::Read)?;
        }
        if !is_read_only_sql(sql) {
            return Ok(ToolOutput::error(
                ToolKind::Read,
                "db_query",
                "db_query is read-only: only SELECT, VALUES, SHOW, DESCRIBE, EXPLAIN, read-only PRAGMA lookups, and WITH queries without modifying keywords are allowed".to_string(),
            ));
        }
        let result = match query(&connection, sql, max_rows, false, timeout_ms).await {
            Ok(result) => result,
            Err(message) => return Ok(ToolOutput::error(ToolKind::Read, "db_query", message)),
        };
        let rendered = match render_rows(&result, format) {
            Ok(rendered) => rendered,
            Err(message) => return Ok(ToolOutput::error(ToolKind::Read, "db_query", message)),
        };
        let content = truncate_output(
            &format_output(&connection, &result, &rendered, max_rows),
            MAX_OUTPUT_CHARS,
        );
        let display = ToolDisplay::new(ToolKind::Read, format!("db_query {}", connection.label()))
            .with_preview(first_lines(&content, 8));
        Ok(ToolOutput::new(content, display))
    }
}
