use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::{Config, Permission};
use tipple_tools::{Execution, ToolContext, ToolOutput, ToolRegistry};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-data-e2e-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn registry_for(dir: &Path) -> ToolRegistry {
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    ToolRegistry::from_config_in(&config, dir)
}

fn completed(result: Execution) -> ToolOutput {
    match result {
        Execution::Completed(output) => output,
        Execution::PermissionRequired { tool, .. } => {
            panic!("unexpected permission request for {tool}")
        }
        Execution::Denied { tool, reason } => panic!("unexpected denial for {tool}: {reason}"),
    }
}

async fn run_tool(registry: &ToolRegistry, dir: &Path, name: &str, input: Value) -> ToolOutput {
    completed(
        registry
            .execute(name, input, &ToolContext::new(dir.to_path_buf()))
            .await,
    )
}

fn sample_notebook() -> Value {
    json!({
        "nbformat": 4,
        "nbformat_minor": 5,
        "metadata": {"kernelspec": {"name": "python3"}},
        "cells": [
            {"cell_type": "markdown", "metadata": {}, "source": ["# Analysis\n", "intro"]},
            {
                "cell_type": "code",
                "metadata": {},
                "execution_count": null,
                "source": ["rows = [1, 2, 3]\n", "print('total', sum(rows))\n", "sum(rows)"],
                "outputs": []
            },
            {
                "cell_type": "code",
                "metadata": {},
                "execution_count": null,
                "source": ["rows.append(4)\n", "len(rows)"],
                "outputs": []
            }
        ]
    })
}

#[tokio::test]
async fn notebook_reads_executes_and_reports_errors_end_to_end() {
    let dir = temp_dir("notebook");
    let registry = registry_for(&dir);
    let path = dir.join("analysis.ipynb");
    std::fs::write(&path, serde_json::to_string(&sample_notebook()).unwrap()).unwrap();

    let read = run_tool(
        &registry,
        &dir,
        "notebook",
        json!({"path": "analysis.ipynb"}),
    )
    .await;
    assert!(!read.is_error, "{}", read.content);
    assert!(read.content.contains("nbformat 4.5, 3 cells"));
    assert!(read.content.contains("[0] markdown"));
    assert!(read.content.contains("[1] code"));

    let only_markdown = run_tool(
        &registry,
        &dir,
        "notebook",
        json!({"path": "analysis.ipynb", "cells": [0]}),
    )
    .await;
    assert!(!only_markdown.is_error);
    assert!(!only_markdown.content.contains("[1] code"));

    let executed = run_tool(
        &registry,
        &dir,
        "notebook",
        json!({"path": "analysis.ipynb", "action": "execute"}),
    )
    .await;
    assert!(!executed.is_error, "{}", executed.content);
    assert!(executed.content.contains("[1] ok execution_count=1"));
    assert!(executed.content.contains("total 6"));
    assert!(executed.content.contains("result: 6"));
    assert!(executed.content.contains("[2] ok execution_count=2"));
    assert!(executed.content.contains("result: 4"));
    assert!(executed
        .content
        .contains("wrote 2 executed cell(s) back to notebook"));

    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let first = &saved["cells"][1];
    assert_eq!(first["execution_count"], json!(1));
    let outputs = first["outputs"].as_array().unwrap();
    assert!(outputs
        .iter()
        .any(|item| item["output_type"] == "stream" && item["text"] == "total 6\n"));
    assert!(outputs
        .iter()
        .any(|item| item["output_type"] == "execute_result" && item["data"]["text/plain"] == "6"));
    assert_eq!(saved["cells"][2]["execution_count"], json!(2));

    let preview = run_tool(
        &registry,
        &dir,
        "notebook",
        json!({"path": "analysis.ipynb", "action": "execute", "write_back": false}),
    )
    .await;
    assert!(!preview.is_error);
    assert!(!preview.content.contains("wrote "));
    let unchanged: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(unchanged["cells"][1]["execution_count"], json!(1));

    let non_code = registry
        .execute(
            "notebook",
            json!({"path": "analysis.ipynb", "action": "execute", "cells": [0]}),
            &ToolContext::new(dir.clone()),
        )
        .await;
    assert!(non_code.is_err());

    let diverging = dir.join("broken.ipynb");
    std::fs::write(
        &diverging,
        serde_json::to_string(&json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {},
            "cells": [
                {"cell_type": "code", "metadata": {}, "execution_count": null, "source": ["1 / 0"], "outputs": []}
            ]
        }))
        .unwrap(),
    )
    .unwrap();
    let failed = run_tool(
        &registry,
        &dir,
        "notebook",
        json!({"path": "broken.ipynb", "action": "execute"}),
    )
    .await;
    assert!(failed.is_error);
    assert!(failed.content.contains("ZeroDivisionError"));

    std::fs::write(dir.join("invalid.ipynb"), "{not json").unwrap();
    let invalid = run_tool(
        &registry,
        &dir,
        "notebook",
        json!({"path": "invalid.ipynb"}),
    )
    .await;
    assert!(invalid.is_error);
    assert!(invalid.content.contains("invalid notebook JSON"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sql_queries_sqlite_and_reports_errors_end_to_end() {
    let dir = temp_dir("sql");
    let registry = registry_for(&dir);

    let created = run_tool(
        &registry,
        &dir,
        "sql",
        json!({
            "connection": "app.sqlite",
            "query": "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, score REAL)"
        }),
    )
    .await;
    assert!(!created.is_error, "{}", created.content);
    assert!(created.content.contains("affected_rows"));

    let inserted = run_tool(
        &registry,
        &dir,
        "sql",
        json!({
            "connection": "app.sqlite",
            "query": "INSERT INTO users (name, score) VALUES ('Ada', 91.5), ('Linus', 73.25)"
        }),
    )
    .await;
    assert!(!inserted.is_error, "{}", inserted.content);
    assert!(inserted.content.contains("2 row(s) returned"));

    let queried = run_tool(
        &registry,
        &dir,
        "sql",
        json!({
            "connection": "app.sqlite",
            "query": "SELECT name, score FROM users ORDER BY score DESC",
            "format": "json"
        }),
    )
    .await;
    assert!(!queried.is_error, "{}", queried.content);
    let rendered = queried
        .content
        .split_once("SELECT")
        .map(|(_, rest)| rest)
        .unwrap_or(&queried.content);
    let rows_start = rendered.find('[').unwrap();
    let rows: Value = serde_json::from_str(&rendered[rows_start..]).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], json!("Ada"));
    assert_eq!(rows[0]["score"], json!("91.5"));

    let limited = run_tool(
        &registry,
        &dir,
        "sql",
        json!({
            "connection": "app.sqlite",
            "query": "SELECT name FROM users ORDER BY name",
            "max_rows": 1
        }),
    )
    .await;
    assert!(!limited.is_error);
    assert!(limited.content.contains("1 row(s) returned"));
    assert!(limited.content.contains("result truncated at 1 rows"));

    let tables = run_tool(
        &registry,
        &dir,
        "sql",
        json!({"connection": "app.sqlite", "action": "tables"}),
    )
    .await;
    assert!(!tables.is_error);
    assert!(tables.content.contains("users"));

    let schema = run_tool(
        &registry,
        &dir,
        "sql",
        json!({"connection": "app.sqlite", "action": "schema", "format": "csv"}),
    )
    .await;
    assert!(!schema.is_error);
    assert!(schema
        .content
        .contains("table,column,type,not_null,default,primary_key"));
    assert!(schema.content.contains("users,score,REAL"));

    let missing_table = run_tool(
        &registry,
        &dir,
        "sql",
        json!({"connection": "app.sqlite", "query": "SELECT * FROM missing"}),
    )
    .await;
    assert!(missing_table.is_error);
    assert!(missing_table.content.contains("no such table"));

    let missing_query = registry
        .execute(
            "sql",
            json!({"connection": "app.sqlite"}),
            &ToolContext::new(dir.clone()),
        )
        .await;
    assert!(missing_query.is_err());

    let unsupported = registry
        .execute(
            "sql",
            json!({"connection": "oracle://db", "query": "SELECT 1"}),
            &ToolContext::new(dir.clone()),
        )
        .await;
    assert!(unsupported.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn csv_summarizes_filters_and_reports_errors_end_to_end() {
    let dir = temp_dir("csv");
    let registry = registry_for(&dir);
    std::fs::write(
        dir.join("people.csv"),
        "name,age,score,team\nAda,36,91.5,core\nGrace,45,88,core\n\"Hopper, Grace\",45,,edge\nLinus,24,73.25,edge\n",
    )
    .unwrap();

    let summary = run_tool(&registry, &dir, "csv", json!({"path": "people.csv"})).await;
    assert!(!summary.is_error, "{}", summary.content);
    assert!(summary.content.contains("4 rows, 4 columns"));
    assert!(summary
        .content
        .contains("age (integer): count=4 nulls=0 unique=3"));
    assert!(summary.content.contains("score (float)"));
    assert!(summary.content.contains("nulls=1"));

    let summary_json = run_tool(
        &registry,
        &dir,
        "csv",
        json!({"path": "people.csv", "format": "json"}),
    )
    .await;
    assert!(!summary_json.is_error);
    let payload = summary_json
        .content
        .split_once("\n")
        .map(|(_, rest)| rest)
        .unwrap();
    let parsed: Value = serde_json::from_str(payload).unwrap();
    assert_eq!(parsed["rows"], json!(4));
    assert_eq!(parsed["summaries"][1]["min"], json!("24"));
    assert_eq!(parsed["summaries"][1]["max"], json!("45"));

    let filtered = run_tool(
        &registry,
        &dir,
        "csv",
        json!({
            "path": "people.csv",
            "action": "filter",
            "filters": [{"column": "team", "op": "eq", "value": "core"}],
            "sort_by": "score",
            "descending": true,
            "columns": ["name", "score"],
            "format": "json"
        }),
    )
    .await;
    assert!(!filtered.is_error, "{}", filtered.content);
    let body = filtered
        .content
        .split_once("\n")
        .map(|(_, rest)| rest)
        .unwrap();
    let rows: Value = serde_json::from_str(body).unwrap();
    let rows = rows.as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["name"], json!("Ada"));
    assert_eq!(rows[0]["score"], json!("91.5"));
    assert_eq!(rows[1]["name"], json!("Grace"));

    let regex = run_tool(
        &registry,
        &dir,
        "csv",
        json!({
            "path": "people.csv",
            "action": "filter",
            "filters": [{"column": "name", "op": "regex", "value": "^[AG]"}],
            "format": "csv"
        }),
    )
    .await;
    assert!(!regex.is_error);
    assert!(regex.content.contains("Ada,36,91.5,core"));
    assert!(!regex.content.contains("Linus"));

    let head = run_tool(
        &registry,
        &dir,
        "csv",
        json!({"path": "people.csv", "action": "head", "limit": 2}),
    )
    .await;
    assert!(!head.is_error);
    assert!(head.content.contains("(2 of 4 rows matched, 4 total rows)"));

    let unknown_column = registry
        .execute(
            "csv",
            json!({
                "path": "people.csv",
                "action": "filter",
                "filters": [{"column": "missing", "op": "eq", "value": "1"}]
            }),
            &ToolContext::new(dir.clone()),
        )
        .await;
    assert!(unknown_column.is_err());

    let bad_op = registry
        .execute(
            "csv",
            json!({
                "path": "people.csv",
                "action": "filter",
                "filters": [{"column": "team", "op": "like", "value": "core"}]
            }),
            &ToolContext::new(dir.clone()),
        )
        .await;
    assert!(bad_op.is_err());

    let missing_file = registry
        .execute(
            "csv",
            json!({"path": "nope.csv"}),
            &ToolContext::new(dir.clone()),
        )
        .await;
    match missing_file {
        Err(_) => {}
        Ok(Execution::Completed(output)) => assert!(output.is_error),
        other => panic!("unexpected outcome for missing csv: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
