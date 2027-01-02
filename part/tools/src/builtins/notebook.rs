use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};
use tipple_sandbox::PathMode;

pub const DEFAULT_TIMEOUT_MS: u64 = 120_000;
pub const MAX_TIMEOUT_MS: u64 = 600_000;
const MAX_NOTEBOOK_BYTES: u64 = 16 * 1024 * 1024;
const MAX_OUTPUT_CHARS: usize = 40_000;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const RUNNER_SCRIPT: &str = r#"import ast
import contextlib
import io
import json
import sys
import traceback


def run_cell(index, source, namespace):
    entry = {"index": index, "stdout": "", "stderr": "", "result": None, "error": None}
    stdout = io.StringIO()
    stderr = io.StringIO()
    try:
        tree = ast.parse(source, filename="<cell %s>" % index, mode="exec")
        last_expr = None
        if tree.body and isinstance(tree.body[-1], ast.Expr):
            last_expr = ast.Expression(body=tree.body.pop().value)
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            if tree.body:
                exec(compile(tree, "<cell %s>" % index, "exec"), namespace)
            if last_expr is not None:
                value = eval(compile(last_expr, "<cell %s>" % index, "eval"), namespace)
                if value is not None:
                    namespace["_"] = value
                    entry["result"] = repr(value)
    except BaseException:
        exc = sys.exc_info()[1]
        entry["error"] = {
            "ename": type(exc).__name__ if exc is not None else "Error",
            "evalue": str(exc),
            "traceback": traceback.format_exc().splitlines(),
        }
    entry["stdout"] = stdout.getvalue()
    entry["stderr"] = stderr.getvalue()
    return entry


def main():
    if len(sys.argv) < 2:
        sys.stderr.write("usage: runner.py <result-path>\n")
        return 2
    result_path = sys.argv[1]
    request = json.load(sys.stdin)
    namespace = {"__name__": "__main__", "__builtins__": __builtins__}
    results = []
    for cell in request.get("cells", []):
        entry = run_cell(cell.get("index"), cell.get("source", ""), namespace)
        results.append(entry)
        if entry["error"] is not None:
            break
    with open(result_path, "w", encoding="utf-8") as handle:
        json.dump({"results": results}, handle)
    return 0


if __name__ == "__main__":
    sys.exit(main())
"#;

pub struct NotebookTool;

struct CellError {
    ename: String,
    evalue: String,
    traceback: Vec<String>,
}

struct CellRun {
    index: usize,
    stdout: String,
    stderr: String,
    result: Option<String>,
    error: Option<CellError>,
}

fn source_text(cell: &Value) -> String {
    match cell.get("source") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts.iter().filter_map(Value::as_str).collect(),
        _ => String::new(),
    }
}

fn text_value(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts.iter().filter_map(Value::as_str).collect(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn cell_summary(cell: &Value) -> String {
    let kind = cell
        .get("cell_type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    match cell.get("execution_count").and_then(Value::as_u64) {
        Some(count) if kind == "code" => format!("{kind} (execution_count={count})"),
        _ => kind.to_string(),
    }
}

fn format_output(output: &Value) -> String {
    let kind = output
        .get("output_type")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    match kind {
        "stream" => {
            let name = output
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("stdout");
            format!(
                "stream/{name}: {}",
                text_value(output.get("text")).trim_end()
            )
        }
        "execute_result" | "display_data" => {
            let rendered = output
                .get("data")
                .and_then(Value::as_object)
                .and_then(|map| map.get("text/plain"))
                .map(|value| text_value(Some(value)))
                .unwrap_or_else(|| "(no text/plain representation)".to_string());
            format!("{kind}: {}", rendered.trim_end())
        }
        "error" => {
            let ename = output
                .get("ename")
                .and_then(Value::as_str)
                .unwrap_or("Error");
            let evalue = output.get("evalue").and_then(Value::as_str).unwrap_or("");
            format!("error: {ename}: {evalue}")
        }
        other => format!("{other}: {}", text_value(output.get("text")).trim_end()),
    }
}

fn format_notebook(notebook: &Value, selected: Option<&[usize]>, path: &str) -> String {
    let cells = notebook
        .get("cells")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let nbformat = notebook
        .get("nbformat")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let minor = notebook
        .get("nbformat_minor")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let kernel = notebook
        .get("metadata")
        .and_then(|metadata| metadata.get("kernelspec"))
        .and_then(|spec| spec.get("name"))
        .and_then(Value::as_str);
    let mut text = format!(
        "notebook: {path} (nbformat {nbformat}.{minor}, {} cells",
        cells.len()
    );
    if let Some(kernel) = kernel {
        text.push_str(&format!(", kernel {kernel}"));
    }
    text.push_str(")\n");
    for (index, cell) in cells.iter().enumerate() {
        if let Some(selected) = selected {
            if !selected.contains(&index) {
                continue;
            }
        }
        text.push_str(&format!("\n[{index}] {}\n", cell_summary(cell)));
        for line in source_text(cell).lines() {
            text.push_str("  ");
            text.push_str(line);
            text.push('\n');
        }
        if let Some(outputs) = cell.get("outputs").and_then(Value::as_array) {
            if !outputs.is_empty() {
                text.push_str("  outputs:\n");
                for output in outputs {
                    for line in format_output(output).lines() {
                        text.push_str("    ");
                        text.push_str(line);
                        text.push('\n');
                    }
                }
            }
        }
    }
    text.trim_end().to_string()
}

fn parse_cells(input: &Value) -> Result<Option<Vec<usize>>, ToolError> {
    match input.get("cells") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut indices = Vec::new();
            for item in items {
                let index = item.as_u64().ok_or_else(|| {
                    ToolError::InvalidArgs("cells must be non-negative integers".to_string())
                })?;
                indices.push(index as usize);
            }
            Ok(Some(indices))
        }
        Some(_) => Err(ToolError::InvalidArgs(
            "cells must be an array of cell indices".to_string(),
        )),
    }
}

fn read_notebook(full_path: &Path) -> Result<Value, ToolError> {
    let metadata = std::fs::metadata(full_path).map_err(|err| ToolError::Io(err.to_string()))?;
    if metadata.len() > MAX_NOTEBOOK_BYTES {
        return Err(ToolError::InvalidArgs(format!(
            "notebook exceeds {MAX_NOTEBOOK_BYTES} bytes"
        )));
    }
    let content = tipple_sandbox::read_to_string_no_follow(full_path)
        .map_err(|err| ToolError::Io(err.to_string()))?;
    let notebook: Value = serde_json::from_str(&content)
        .map_err(|err| ToolError::InvalidArgs(format!("invalid notebook JSON: {err}")))?;
    let cells = notebook
        .get("cells")
        .and_then(Value::as_array)
        .ok_or_else(|| ToolError::InvalidArgs("notebook has no cells array".to_string()))?;
    for (index, cell) in cells.iter().enumerate() {
        if !cell.is_object() {
            return Err(ToolError::InvalidArgs(format!(
                "notebook cell {index} is not an object"
            )));
        }
        match cell.get("cell_type").and_then(Value::as_str) {
            Some(kind) if !kind.trim().is_empty() => {}
            _ => {
                return Err(ToolError::InvalidArgs(format!(
                    "notebook cell {index} is missing cell_type"
                )));
            }
        }
    }
    Ok(notebook)
}

async fn run_python(
    cells: &[(usize, String)],
    timeout_ms: u64,
    ctx: &ToolContext,
) -> Result<Vec<CellRun>, String> {
    let scratch: PathBuf = std::env::temp_dir().join(format!(
        "tipple-notebook-{}-{}",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    std::fs::create_dir_all(&scratch).map_err(|err| err.to_string())?;
    let runner_path = scratch.join("runner.py");
    let result_path = scratch.join("result.json");
    if let Err(err) = std::fs::write(&runner_path, RUNNER_SCRIPT) {
        let _ = std::fs::remove_dir_all(&scratch);
        return Err(err.to_string());
    }
    let request = json!({
        "cells": cells
            .iter()
            .map(|(index, source)| json!({"index": index, "source": source}))
            .collect::<Vec<_>>()
    });
    let request_text = request.to_string();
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
        if let Err(err) = stdin.write_all(request_text.as_bytes()).await {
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
                return Err(format!("execution timed out after {timeout_ms} ms"));
            }
        };
    let stdout_text = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr_text = String::from_utf8_lossy(&output.stderr).to_string();
    let result_text = match std::fs::read_to_string(&result_path) {
        Ok(text) => text,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&scratch);
            return Err(format!(
                "python runner produced no result (exit {}): {err}\n{stdout_text}{stderr_text}",
                output.status.code().unwrap_or(-1)
            ));
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    let parsed: Value = serde_json::from_str(&result_text)
        .map_err(|err| format!("invalid runner output: {err}"))?;
    let entries = parsed
        .get("results")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut runs = Vec::new();
    for entry in entries {
        let error = entry
            .get("error")
            .filter(|value| !value.is_null())
            .map(|value| CellError {
                ename: value
                    .get("ename")
                    .and_then(Value::as_str)
                    .unwrap_or("Error")
                    .to_string(),
                evalue: value
                    .get("evalue")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                traceback: value
                    .get("traceback")
                    .and_then(Value::as_array)
                    .map(|lines| {
                        lines
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default(),
            });
        runs.push(CellRun {
            index: entry.get("index").and_then(Value::as_u64).unwrap_or(0) as usize,
            stdout: entry
                .get("stdout")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            stderr: entry
                .get("stderr")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            result: entry
                .get("result")
                .and_then(Value::as_str)
                .map(str::to_string),
            error,
        });
    }
    Ok(runs)
}

fn apply_runs(notebook: &mut Value, runs: &[CellRun]) -> String {
    let start = notebook
        .get("cells")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|cell| cell.get("execution_count").and_then(Value::as_u64))
        .max()
        .unwrap_or(0)
        + 1;
    let mut next_count = start;
    let mut report = String::new();
    let mut failed = false;
    if let Some(cells) = notebook.get_mut("cells").and_then(Value::as_array_mut) {
        for run in runs {
            let Some(cell) = cells.get_mut(run.index) else {
                continue;
            };
            if cell.get("cell_type").and_then(Value::as_str) != Some("code") {
                continue;
            }
            let count = next_count;
            next_count += 1;
            cell["execution_count"] = json!(count);
            let mut outputs = Vec::new();
            if !run.stdout.is_empty() {
                outputs
                    .push(json!({"output_type": "stream", "name": "stdout", "text": run.stdout}));
            }
            if !run.stderr.is_empty() {
                outputs
                    .push(json!({"output_type": "stream", "name": "stderr", "text": run.stderr}));
            }
            if let Some(result) = &run.result {
                outputs.push(json!({
                    "output_type": "execute_result",
                    "execution_count": count,
                    "data": {"text/plain": result},
                    "metadata": {}
                }));
            }
            if let Some(error) = &run.error {
                outputs.push(json!({
                    "output_type": "error",
                    "ename": error.ename,
                    "evalue": error.evalue,
                    "traceback": error.traceback
                }));
            }
            cell["outputs"] = Value::Array(outputs);
            let status = if run.error.is_some() { "error" } else { "ok" };
            report.push_str(&format!(
                "\n[{}] {status} execution_count={count}\n",
                run.index
            ));
            if !run.stdout.is_empty() {
                report.push_str(&format!("stdout:\n{}\n", run.stdout.trim_end()));
            }
            if !run.stderr.is_empty() {
                report.push_str(&format!("stderr:\n{}\n", run.stderr.trim_end()));
            }
            if let Some(result) = &run.result {
                report.push_str(&format!("result: {result}\n"));
            }
            if let Some(error) = &run.error {
                report.push_str(&format!("error: {}: {}\n", error.ename, error.evalue));
                if !error.traceback.is_empty() {
                    report.push_str(&error.traceback.join("\n"));
                    report.push('\n');
                }
                failed = true;
            }
        }
    }
    if failed {
        if let Some(last) = runs.last() {
            report.push_str(&format!(
                "\nstopped after error in cell {}; remaining cells were not executed\n",
                last.index
            ));
        }
    }
    report
}

#[async_trait::async_trait]
impl Tool for NotebookTool {
    fn name(&self) -> &str {
        "notebook"
    }

    fn description(&self) -> &str {
        "Read Jupyter notebook (.ipynb) cells and their stored outputs, or execute code cells in order with python3 and write the captured outputs back"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the .ipynb notebook"},
                "action": {
                    "type": "string",
                    "enum": ["read", "execute"],
                    "description": "Operation to perform (default read)"
                },
                "cells": {
                    "type": "array",
                    "items": {"type": "integer"},
                    "description": "Optional 0-based cell indices to read or execute"
                },
                "timeout_ms": {"type": "integer", "description": "Execution timeout in milliseconds (default 120000)"},
                "write_back": {"type": "boolean", "description": "Write captured outputs back to the notebook file when executing (default true)"}
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing path".to_string()))?;
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("read");
        let selected = parse_cells(&input)?;
        match action {
            "read" => {
                let full_path = ctx.check_path(path, PathMode::Read)?;
                let notebook = match read_notebook(&full_path) {
                    Ok(notebook) => notebook,
                    Err(ToolError::InvalidArgs(message)) => {
                        return Ok(ToolOutput::error(ToolKind::Read, path.to_string(), message));
                    }
                    Err(other) => return Err(other),
                };
                if let Some(list) = &selected {
                    let total = notebook
                        .get("cells")
                        .and_then(Value::as_array)
                        .map(Vec::len)
                        .unwrap_or(0);
                    for &index in list {
                        if index >= total {
                            return Err(ToolError::InvalidArgs(format!(
                                "cell {index} out of range"
                            )));
                        }
                    }
                }
                let text = format_notebook(&notebook, selected.as_deref(), path);
                let content = truncate_output(&text, MAX_OUTPUT_CHARS);
                Ok(ToolOutput {
                    is_error: false,
                    display: ToolDisplay::new(ToolKind::Read, path.to_string())
                        .with_preview(first_lines(&content, 8)),
                    content,
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                })
            }
            "execute" => {
                let write_back = input
                    .get("write_back")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                let timeout_ms = input
                    .get("timeout_ms")
                    .and_then(Value::as_u64)
                    .unwrap_or(DEFAULT_TIMEOUT_MS)
                    .min(MAX_TIMEOUT_MS);
                let mode = if write_back {
                    PathMode::Write
                } else {
                    PathMode::Read
                };
                let full_path = ctx.check_path(path, mode)?;
                let mut notebook = match read_notebook(&full_path) {
                    Ok(notebook) => notebook,
                    Err(ToolError::InvalidArgs(message)) => {
                        return Ok(ToolOutput::error(
                            ToolKind::Write,
                            path.to_string(),
                            message,
                        ));
                    }
                    Err(other) => return Err(other),
                };
                let cells = notebook
                    .get("cells")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let targets = match &selected {
                    Some(list) => list
                        .iter()
                        .map(|&index| {
                            let cell = cells.get(index).ok_or_else(|| {
                                ToolError::InvalidArgs(format!("cell {index} out of range"))
                            })?;
                            let kind = cell.get("cell_type").and_then(Value::as_str).unwrap_or("");
                            if kind != "code" {
                                return Err(ToolError::InvalidArgs(format!(
                                    "cell {index} is {kind}, not code"
                                )));
                            }
                            Ok((index, source_text(cell)))
                        })
                        .collect::<Result<Vec<_>, ToolError>>()?,
                    None => cells
                        .iter()
                        .enumerate()
                        .filter(|(_, cell)| {
                            cell.get("cell_type").and_then(Value::as_str) == Some("code")
                        })
                        .map(|(index, cell)| (index, source_text(cell)))
                        .collect(),
                };
                if targets.is_empty() {
                    return Ok(ToolOutput::error(
                        ToolKind::Write,
                        path.to_string(),
                        "no code cells to execute",
                    ));
                }
                let runs = match run_python(&targets, timeout_ms, ctx).await {
                    Ok(runs) => runs,
                    Err(message) => {
                        return Ok(ToolOutput::error(
                            ToolKind::Write,
                            path.to_string(),
                            message,
                        ));
                    }
                };
                let failed = runs.iter().any(|run| run.error.is_some());
                let report = apply_runs(&mut notebook, &runs);
                let mut content = format!("notebook: {path}\n{report}");
                if write_back {
                    let rendered = serde_json::to_string_pretty(&notebook)
                        .map_err(|err| ToolError::Io(err.to_string()))?;
                    let written = format!("{rendered}\n");
                    tipple_sandbox::write_file_no_follow(&full_path, written.as_bytes())
                        .map_err(|err| ToolError::Io(err.to_string()))?;
                    ctx.record_content(&full_path, &written);
                    content.push_str(&format!(
                        "\nwrote {} executed cell(s) back to notebook\n",
                        runs.len()
                    ));
                }
                let content = truncate_output(content.trim(), MAX_OUTPUT_CHARS);
                Ok(ToolOutput {
                    is_error: failed,
                    display: ToolDisplay::new(ToolKind::Write, path.to_string())
                        .with_preview(first_lines(&content, 8)),
                    content,
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                })
            }
            other => Err(ToolError::InvalidArgs(format!("unknown action: {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[cfg(unix)]
    #[test]
    fn read_notebook_refuses_a_symlink() {
        let dir = temp_dir_link();
        let target = dir.join("target.ipynb");
        std::fs::write(&target, sample_notebook().to_string()).unwrap();
        let link = dir.join("link.ipynb");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = read_notebook(&link).unwrap_err();
        let debug = format!("{err:?}");
        assert!(
            matches!(&err, ToolError::Io(text) if text.contains("Too many levels of symbolic links")),
            "{debug}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir_link() -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tipple-notebook-link-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-notebook-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn sample_notebook() -> Value {
        json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {"kernelspec": {"name": "python3", "display_name": "Python 3"}},
            "cells": [
                {"cell_type": "markdown", "metadata": {}, "source": ["# Demo\n", "text"]},
                {
                    "cell_type": "code",
                    "metadata": {},
                    "execution_count": 1,
                    "source": ["print('hello')"],
                    "outputs": [{"output_type": "stream", "name": "stdout", "text": "hello\n"}]
                }
            ]
        })
    }

    #[tokio::test]
    async fn reads_cells_and_stored_outputs() {
        let root = temp_dir("read");
        let path = root.join("demo.ipynb");
        std::fs::write(&path, serde_json::to_string(&sample_notebook()).unwrap()).unwrap();
        let tool = NotebookTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(json!({"path": "demo.ipynb"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("nbformat 4.5"));
        assert!(output.content.contains("[0] markdown"));
        assert!(output.content.contains("# Demo"));
        assert!(output.content.contains("[1] code (execution_count=1)"));
        assert!(output.content.contains("stream/stdout: hello"));
    }

    #[tokio::test]
    async fn rejects_out_of_range_cell_indices_when_reading() {
        let root = temp_dir("range");
        let path = root.join("demo.ipynb");
        std::fs::write(&path, serde_json::to_string(&sample_notebook()).unwrap()).unwrap();
        let tool = NotebookTool;
        let ctx = ToolContext::new(&root);
        let error = tool
            .execute(json!({"path": "demo.ipynb", "cells": [0, 9]}), &ctx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("cell 9 out of range"));
        let selected = tool
            .execute(json!({"path": "demo.ipynb", "cells": [1]}), &ctx)
            .await
            .unwrap();
        assert!(!selected.is_error);
        assert!(selected.content.contains("[1] code"));
        assert!(!selected.content.contains("[0] markdown"));
    }

    #[tokio::test]
    async fn execution_records_written_content_for_later_edits() {
        let root = temp_dir("fresh");
        let mut notebook = sample_notebook();
        notebook["cells"][1]["source"] = json!(["print('fresh')"]);
        let path = root.join("run.ipynb");
        std::fs::write(&path, serde_json::to_string(&notebook).unwrap()).unwrap();
        let ctx = ToolContext::new(&root);
        let read = crate::builtins::read::ReadTool;
        read.execute(json!({"path": "run.ipynb"}), &ctx)
            .await
            .unwrap();
        let executed = NotebookTool
            .execute(json!({"path": "run.ipynb", "action": "execute"}), &ctx)
            .await
            .unwrap();
        assert!(!executed.is_error, "{}", executed.content);
        let edit = crate::builtins::edit::EditTool;
        let edited = edit
            .execute(
                json!({"path": "run.ipynb", "old_string": "# Demo", "new_string": "# Renamed"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!edited.is_error, "{}", edited.content);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reports_invalid_notebook_json() {
        let root = temp_dir("invalid");
        std::fs::write(root.join("broken.ipynb"), "{not json").unwrap();
        let tool = NotebookTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(json!({"path": "broken.ipynb", "action": "read"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("invalid notebook JSON"));
    }

    #[tokio::test]
    async fn rejects_cells_without_a_cell_type_and_non_object_cells() {
        let root = temp_dir("cell-type");
        let tool = NotebookTool;
        let ctx = ToolContext::new(&root);
        let missing = root.join("missing.ipynb");
        let notebook = json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {},
            "cells": [
                {"source": ["x = 1"], "outputs": []},
                {"cell_type": "code", "metadata": {}, "execution_count": null, "source": ["x"], "outputs": []}
            ]
        });
        std::fs::write(&missing, serde_json::to_string(&notebook).unwrap()).unwrap();
        let read = tool
            .execute(json!({"path": "missing.ipynb"}), &ctx)
            .await
            .unwrap();
        assert!(read.is_error);
        assert!(
            read.content
                .contains("notebook cell 0 is missing cell_type"),
            "{}",
            read.content
        );
        let execute = tool
            .execute(json!({"path": "missing.ipynb", "action": "execute"}), &ctx)
            .await
            .unwrap();
        assert!(execute.is_error);
        assert!(
            execute
                .content
                .contains("notebook cell 0 is missing cell_type"),
            "{}",
            execute.content
        );
        let scalar = root.join("scalar.ipynb");
        let notebook = json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {},
            "cells": ["not a cell"]
        });
        std::fs::write(&scalar, serde_json::to_string(&notebook).unwrap()).unwrap();
        let read = tool
            .execute(json!({"path": "scalar.ipynb"}), &ctx)
            .await
            .unwrap();
        assert!(read.is_error);
        assert!(
            read.content.contains("notebook cell 0 is not an object"),
            "{}",
            read.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn executes_cells_and_writes_outputs_back() {
        let root = temp_dir("execute");
        let mut notebook = sample_notebook();
        notebook["cells"][1]["source"] =
            json!(["value = 2 + 3\n", "print('sum', value)\n", "value * 2"]);
        let path = root.join("run.ipynb");
        std::fs::write(&path, serde_json::to_string(&notebook).unwrap()).unwrap();
        let tool = NotebookTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(json!({"path": "run.ipynb", "action": "execute"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert!(output.content.contains("sum 5"));
        assert!(output.content.contains("result: 10"));
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let cell = &saved["cells"][1];
        assert_eq!(cell["execution_count"], json!(2));
        let outputs = cell["outputs"].as_array().unwrap();
        assert!(outputs
            .iter()
            .any(|item| item["output_type"] == "stream" && item["text"] == "sum 5\n"));
        assert!(outputs
            .iter()
            .any(|item| item["output_type"] == "execute_result"
                && item["data"]["text/plain"] == "10"));
    }

    #[tokio::test]
    async fn stops_at_first_failing_cell() {
        let root = temp_dir("failure");
        let notebook = json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {},
            "cells": [
                {"cell_type": "code", "metadata": {}, "execution_count": null, "source": ["1 / 0"], "outputs": []},
                {"cell_type": "code", "metadata": {}, "execution_count": null, "source": ["open('marker.txt', 'w').write('x')"], "outputs": []}
            ]
        });
        let path = root.join("fail.ipynb");
        std::fs::write(&path, serde_json::to_string(&notebook).unwrap()).unwrap();
        let tool = NotebookTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(json!({"path": "fail.ipynb", "action": "execute"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("ZeroDivisionError"));
        assert!(!root.join("marker.txt").exists());
    }

    #[tokio::test]
    async fn rejects_non_code_cell_selection() {
        let root = temp_dir("select");
        let path = root.join("demo.ipynb");
        std::fs::write(&path, serde_json::to_string(&sample_notebook()).unwrap()).unwrap();
        let tool = NotebookTool;
        let ctx = ToolContext::new(&root);
        let error = tool
            .execute(
                json!({"path": "demo.ipynb", "action": "execute", "cells": [0]}),
                &ctx,
            )
            .await;
        assert!(error.is_err());
    }
}
