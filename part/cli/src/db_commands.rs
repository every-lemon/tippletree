use std::path::PathBuf;

use serde_json::{json, Value};
use tipple_config::Config;
use tipple_tools::builtins::csv::render_table;
use tipple_tools::db::{
    apply_statements, draft_migration, introspect, query, ColumnSchema, DatabaseConnection,
    QueryResult, Schema, TableSchema, DEFAULT_TIMEOUT_MS, MAX_MAX_ROWS, MAX_TIMEOUT_MS,
};

use crate::{DbAction, DbArgs, Output};

pub fn db_command(args: DbArgs) -> Output {
    let action = args.action.unwrap_or(DbAction::List { json: false });
    crate::with_runtime(run(action))
}

async fn run(action: DbAction) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let config = tipple_config::load().unwrap_or_default();
    match action {
        DbAction::List { json } => list_command(&config, json),
        DbAction::Introspect { target, json } => {
            let connection = match resolve(&target, &config, &cwd) {
                Ok(connection) => connection,
                Err(err) => return Output::error(format!("tipple db: {err}")),
            };
            match introspect(&connection, DEFAULT_TIMEOUT_MS).await {
                Ok(schema) => Output::ok(format_schema(&connection, &schema, json)),
                Err(err) => Output::error(format!("tipple db: {err}")),
            }
        }
        DbAction::Query {
            target,
            sql,
            max_rows,
            format,
            write,
            timeout_ms,
        } => {
            let connection = match resolve(&target, &config, &cwd) {
                Ok(connection) => connection,
                Err(err) => return Output::error(format!("tipple db: {err}")),
            };
            let max_rows = max_rows.clamp(1, MAX_MAX_ROWS);
            let timeout_ms = timeout_ms.clamp(1, MAX_TIMEOUT_MS);
            match query(&connection, &sql, max_rows, write, timeout_ms).await {
                Ok(result) => match format_result(&result, &format) {
                    Ok(rendered) => {
                        Output::ok(format_query(&connection, &result, &rendered, max_rows))
                    }
                    Err(err) => Output::error(format!("tipple db: {err}")),
                },
                Err(err) => Output::error(format!("tipple db: {err}")),
            }
        }
        DbAction::Migrate {
            target,
            schema,
            apply,
            json,
        } => {
            let connection = match resolve(&target, &config, &cwd) {
                Ok(connection) => connection,
                Err(err) => return Output::error(format!("tipple db: {err}")),
            };
            let path = if schema.is_absolute() {
                schema
            } else {
                cwd.join(schema)
            };
            let desired = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => {
                    return Output::error(format!(
                        "tipple db: cannot read {}: {err}",
                        path.display()
                    ));
                }
            };
            let plan = match draft_migration(&connection, &desired, DEFAULT_TIMEOUT_MS).await {
                Ok(plan) => plan,
                Err(err) => return Output::error(format!("tipple db: {err}")),
            };
            if apply {
                match apply_statements(&connection, &plan.statements, DEFAULT_TIMEOUT_MS).await {
                    Ok(count) => {
                        if json {
                            let value = json!({
                                "connection": connection.display,
                                "applied": true,
                                "applied_count": count,
                                "statements": plan.statements,
                                "warnings": plan.warnings,
                            });
                            return Output::ok(pretty(value));
                        }
                        let mut out =
                            format!("applied {count} statement(s) to {}\n", connection.label());
                        for warning in &plan.warnings {
                            out.push_str(&format!("warning: {warning}\n"));
                        }
                        Output::ok(out)
                    }
                    Err(err) => Output::error(format!("tipple db: {err}")),
                }
            } else if json {
                let value = json!({
                    "connection": connection.display,
                    "applied": false,
                    "statements": plan.statements,
                    "warnings": plan.warnings,
                });
                Output::ok(pretty(value))
            } else {
                let mut out = format!(
                    "migration draft for {}: {} statement(s)\n",
                    connection.label(),
                    plan.statements.len()
                );
                for statement in &plan.statements {
                    out.push_str(&format!("  {statement}\n"));
                }
                for warning in &plan.warnings {
                    out.push_str(&format!("warning: {warning}\n"));
                }
                if plan.statements.is_empty() {
                    out.push_str("schema is up to date\n");
                } else {
                    out.push_str("(dry run; pass --apply to execute these statements)\n");
                }
                Output::ok(out)
            }
        }
    }
}

fn resolve(
    target: &str,
    config: &Config,
    cwd: &std::path::Path,
) -> Result<DatabaseConnection, String> {
    DatabaseConnection::resolve(target, config, cwd)
}

fn list_command(config: &Config, json_output: bool) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut entries = Vec::new();
    for name in config.databases.keys() {
        match DatabaseConnection::resolve(name, config, &cwd) {
            Ok(connection) => entries.push(connection),
            Err(err) => {
                return Output::error(format!("tipple db: [databases.{name}]: {err}"));
            }
        }
    }
    if json_output {
        let items: Vec<Value> = entries
            .iter()
            .map(|connection| {
                json!({
                    "name": connection.name,
                    "engine": connection.engine.name(),
                    "url": connection.display,
                    "read_only": connection.read_only,
                })
            })
            .collect();
        return Output::ok(pretty(json!({ "databases": items })));
    }
    if entries.is_empty() {
        return Output::ok(
            "no database connections configured (add [databases.<name>] with url = ...)\n"
                .to_string(),
        );
    }
    let mut out = format!("database connections ({}):\n", entries.len());
    for connection in &entries {
        let mode = if connection.read_only {
            "read-only"
        } else {
            "read-write"
        };
        out.push_str(&format!(
            "  {} [{}] {} ({mode})\n",
            connection.name.as_deref().unwrap_or("-"),
            connection.engine.name(),
            connection.display
        ));
    }
    Output::ok(out)
}

fn format_schema(connection: &DatabaseConnection, schema: &Schema, json_output: bool) -> String {
    if json_output {
        let tables: Vec<Value> = schema.tables.iter().map(table_json).collect();
        let value = json!({
            "connection": connection.display,
            "engine": connection.engine.name(),
            "tables": tables,
        });
        return pretty(value);
    }
    let mut out = format!(
        "connection: {}\ntables: {}\n",
        connection.label(),
        schema.tables.len()
    );
    for table in &schema.tables {
        out.push_str(&format!("table {}\n", table.name));
        if table.columns.is_empty() {
            out.push_str("  columns: none\n");
        } else {
            out.push_str("  columns:\n");
            for column in &table.columns {
                out.push_str(&format!("    {}\n", column_line(column)));
            }
        }
        if !table.indexes.is_empty() {
            out.push_str("  indexes:\n");
            for index in &table.indexes {
                let unique = if index.unique { " UNIQUE" } else { "" };
                out.push_str(&format!(
                    "    {} ({}){}\n",
                    index.name,
                    index.columns.join(", "),
                    unique
                ));
            }
        }
    }
    out
}

fn column_line(column: &ColumnSchema) -> String {
    let mut line = column.name.clone();
    if !column.data_type.is_empty() {
        line.push(' ');
        line.push_str(&column.data_type);
    }
    if !column.nullable {
        line.push_str(" NOT NULL");
    }
    if column.primary_key_order > 0 {
        line.push_str(" PRIMARY KEY");
    }
    if let Some(default) = &column.default {
        line.push_str(&format!(" DEFAULT {default}"));
    }
    line
}

fn table_json(table: &TableSchema) -> Value {
    let columns: Vec<Value> = table
        .columns
        .iter()
        .map(|column| {
            json!({
                "name": column.name,
                "type": column.data_type,
                "nullable": column.nullable,
                "default": column.default,
                "primary_key": column.primary_key_order > 0,
            })
        })
        .collect();
    let indexes: Vec<Value> = table
        .indexes
        .iter()
        .map(|index| {
            json!({
                "name": index.name,
                "unique": index.unique,
                "columns": index.columns,
            })
        })
        .collect();
    json!({
        "name": table.name,
        "columns": columns,
        "indexes": indexes,
    })
}

fn format_result(result: &QueryResult, format: &str) -> Result<String, String> {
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
        "table" | "" => Ok(render_table(&result.columns, &result.rows)),
        other => Err(format!("unknown format: {other} (use table, json, or csv)")),
    }
}

fn format_query(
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
            "\n[result truncated at {max_rows} rows; add LIMIT or raise --max-rows]"
        ));
    }
    content.push('\n');
    content
}

fn pretty(value: Value) -> String {
    format!(
        "{}\n",
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::Path;
    use tipple_tools::db::{DatabaseEngine, IndexSchema};

    fn sqlite_connection() -> DatabaseConnection {
        DatabaseConnection {
            name: Some("app".to_string()),
            target: "app.db".to_string(),
            display: "app.db".to_string(),
            engine: DatabaseEngine::Sqlite(PathBuf::from("app.db")),
            read_only: true,
        }
    }

    #[test]
    fn column_line_formats_constraints_and_defaults() {
        let primary = ColumnSchema {
            name: "id".to_string(),
            data_type: "INTEGER".to_string(),
            nullable: false,
            default: None,
            primary_key_order: 1,
        };
        assert_eq!(column_line(&primary), "id INTEGER NOT NULL PRIMARY KEY");
        let defaulted = ColumnSchema {
            name: "name".to_string(),
            data_type: "TEXT".to_string(),
            nullable: true,
            default: Some("'unknown'".to_string()),
            primary_key_order: 0,
        };
        assert_eq!(column_line(&defaulted), "name TEXT DEFAULT 'unknown'");
        let bare = ColumnSchema {
            name: "note".to_string(),
            data_type: String::new(),
            nullable: true,
            default: None,
            primary_key_order: 0,
        };
        assert_eq!(column_line(&bare), "note");
    }

    #[test]
    fn format_schema_text_and_json_include_indexes() {
        let connection = sqlite_connection();
        let schema = Schema {
            tables: vec![TableSchema {
                name: "users".to_string(),
                columns: vec![ColumnSchema {
                    name: "id".to_string(),
                    data_type: "INTEGER".to_string(),
                    nullable: false,
                    default: None,
                    primary_key_order: 1,
                }],
                indexes: vec![IndexSchema {
                    name: "idx_users_email".to_string(),
                    unique: true,
                    columns: vec!["email".to_string()],
                }],
            }],
        };
        let text = format_schema(&connection, &schema, false);
        assert!(text.contains("connection: app (app.db)"), "{text}");
        assert!(text.contains("tables: 1"), "{text}");
        assert!(text.contains("table users"), "{text}");
        assert!(text.contains("idx_users_email (email) UNIQUE"), "{text}");
        let json_text = format_schema(&connection, &schema, true);
        let value: Value = serde_json::from_str(&json_text).unwrap();
        assert_eq!(value["connection"], "app.db");
        assert_eq!(value["engine"], "sqlite");
        assert_eq!(value["tables"][0]["columns"][0]["primary_key"], true);
        assert_eq!(value["tables"][0]["indexes"][0]["unique"], true);
    }

    #[test]
    fn format_result_handles_table_json_csv_and_unknown() {
        let result = QueryResult {
            columns: vec!["id".to_string(), "name".to_string()],
            rows: vec![vec!["1".to_string(), "Ada, J".to_string()]],
            truncated: false,
        };
        let json_text = format_result(&result, "json").unwrap();
        let parsed: Value = serde_json::from_str(&json_text).unwrap();
        assert_eq!(parsed[0]["name"], "Ada, J");
        let csv = format_result(&result, "csv").unwrap();
        assert_eq!(csv, "id,name\n1,\"Ada, J\"");
        let table = format_result(&result, "table").unwrap();
        assert!(table.contains("id"));
        assert!(table.contains("Ada, J"));
        assert!(format_result(&result, "yaml")
            .unwrap_err()
            .contains("unknown format"));
    }

    #[test]
    fn format_query_reports_truncation() {
        let connection = sqlite_connection();
        let result = QueryResult {
            columns: vec!["v".to_string()],
            rows: vec![vec!["1".to_string()], vec!["2".to_string()]],
            truncated: true,
        };
        let text = format_query(&connection, &result, "v\n1\n2", 2);
        assert!(text.contains("connection: app (app.db)"), "{text}");
        assert!(text.contains("2 row(s) returned"), "{text}");
        assert!(text.contains("result truncated at 2 rows"), "{text}");
        let complete = QueryResult {
            columns: vec!["v".to_string()],
            rows: vec![vec!["1".to_string()]],
            truncated: false,
        };
        let text = format_query(&connection, &complete, "v\n1", 5);
        assert!(!text.contains("truncated"), "{text}");
    }

    #[test]
    fn list_command_shows_redacted_connections_and_empty_state() {
        let empty = list_command(&Config::default(), false);
        assert_eq!(empty.code, 0);
        assert!(empty.stdout.contains("no database connections configured"));
        let mut config = Config::default();
        config.databases.insert(
            "prod".to_string(),
            tipple_config::DatabaseConfig {
                url: "postgres://user:s3cret@db.example/app".to_string(),
                read_only: true,
            },
        );
        let text = list_command(&config, false);
        assert!(
            text.stdout
                .contains("[postgres] postgres://user:***@db.example/app (read-only)"),
            "{}",
            text.stdout
        );
        assert!(!text.stdout.contains("s3cret"));
        let json_output = list_command(&config, true);
        let value: Value = serde_json::from_str(&json_output.stdout).unwrap();
        assert_eq!(value["databases"][0]["name"], "prod");
        assert_eq!(value["databases"][0]["read_only"], true);
        assert!(!json_output.stdout.contains("s3cret"));
    }

    #[test]
    fn resolve_rejects_unknown_schemes() {
        let config = Config::default();
        let error = resolve("mysql://root@localhost/app", &config, Path::new("/tmp")).unwrap_err();
        assert!(error.contains("unsupported database connection"), "{error}");
    }
}
