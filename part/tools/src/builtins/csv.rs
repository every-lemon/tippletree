use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};
use tipple_sandbox::PathMode;

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_OUTPUT_CHARS: usize = 40_000;
const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 5_000;
const MAX_COLUMN_WIDTH: usize = 48;

pub struct CsvTool;

pub struct Dataset {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

fn is_null_token(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.eq_ignore_ascii_case("na")
        || trimmed.eq_ignore_ascii_case("nan")
        || trimmed.eq_ignore_ascii_case("none")
}

pub fn parse_csv(content: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut record: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut chars = content.chars().peekable();
    let mut in_quotes = false;
    let mut pending = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
            pending = true;
            continue;
        }
        match ch {
            '"' if field.is_empty() => {
                in_quotes = true;
                pending = true;
            }
            c if c == delimiter => {
                record.push(std::mem::take(&mut field));
                pending = true;
            }
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
                pending = false;
            }
            '\n' => {
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
                pending = false;
            }
            other => {
                field.push(other);
                pending = true;
            }
        }
    }
    if pending || !field.is_empty() || !record.is_empty() {
        record.push(field);
        records.push(record);
    }
    records.retain(|row| !(row.len() == 1 && row[0].trim().is_empty()));
    records
}

pub fn load_dataset(content: &str, delimiter: char, has_header: bool) -> Result<Dataset, String> {
    let mut records = parse_csv(content, delimiter);
    if records.is_empty() {
        return Ok(Dataset {
            headers: Vec::new(),
            rows: Vec::new(),
        });
    }
    let headers: Vec<String> = if has_header {
        let header = records.remove(0);
        header
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                let trimmed = name.trim().to_string();
                if trimmed.is_empty() {
                    format!("column_{}", index + 1)
                } else {
                    trimmed
                }
            })
            .collect()
    } else {
        let width = records.iter().map(Vec::len).max().unwrap_or(0);
        (0..width)
            .map(|index| format!("column_{}", index + 1))
            .collect()
    };
    let width = headers.len();
    let mut rows = Vec::with_capacity(records.len());
    for mut record in records {
        if record.len() < width {
            record.resize(width, String::new());
        } else if record.len() > width {
            let extra: Vec<String> = record.drain(width..).collect();
            if let Some(last) = record.last_mut() {
                last.push_str(&extra.join(&delimiter.to_string()));
            }
        }
        rows.push(record);
    }
    Ok(Dataset { headers, rows })
}

pub fn render_table(headers: &[String], rows: &[Vec<String>]) -> String {
    if headers.is_empty() {
        return "(no columns)".to_string();
    }
    let mut widths: Vec<usize> = headers
        .iter()
        .map(|header| header.chars().count())
        .collect();
    let clipped: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| {
                    let single = cell.replace(['\r', '\n'], " ");
                    let trimmed: String = single.chars().take(MAX_COLUMN_WIDTH).collect();
                    if single.chars().count() > MAX_COLUMN_WIDTH {
                        format!("{trimmed}…")
                    } else {
                        trimmed
                    }
                })
                .collect()
        })
        .collect();
    for row in &clipped {
        for (index, cell) in row.iter().enumerate() {
            if index < widths.len() {
                widths[index] = widths[index].max(cell.chars().count());
            }
        }
    }
    let mut lines = Vec::new();
    let header_line = headers
        .iter()
        .enumerate()
        .map(|(index, header)| {
            let width = widths.get(index).copied().unwrap_or(0);
            format!("{header:<width$}")
        })
        .collect::<Vec<_>>()
        .join("  ");
    lines.push(header_line.trim_end().to_string());
    let separator = widths
        .iter()
        .map(|width| "-".repeat(*width))
        .collect::<Vec<_>>()
        .join("  ");
    lines.push(separator);
    for row in &clipped {
        let line = row
            .iter()
            .enumerate()
            .map(|(index, cell)| {
                let width = widths.get(index).copied().unwrap_or(0);
                format!("{cell:<width$}")
            })
            .collect::<Vec<_>>()
            .join("  ");
        lines.push(line.trim_end().to_string());
    }
    lines.join("\n")
}

fn column_type(values: &[&str]) -> &'static str {
    let non_null: Vec<&str> = values
        .iter()
        .filter(|value| !is_null_token(value))
        .map(|value| value.trim())
        .collect();
    if non_null.is_empty() {
        return "empty";
    }
    if non_null.iter().all(|value| value.parse::<i64>().is_ok()) {
        return "integer";
    }
    if non_null.iter().all(|value| value.parse::<f64>().is_ok()) {
        return "float";
    }
    if non_null.iter().all(|value| {
        matches!(
            value.to_ascii_lowercase().as_str(),
            "true" | "false" | "yes" | "no"
        )
    }) {
        return "boolean";
    }
    "string"
}

fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted.get(middle).copied().unwrap_or(0.0)
    } else {
        let low = sorted.get(middle.saturating_sub(1)).copied().unwrap_or(0.0);
        let high = sorted.get(middle).copied().unwrap_or(0.0);
        (low + high) / 2.0
    }
}

fn format_number(value: f64) -> String {
    if value.fract().abs() < 1e-9 && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{:.4}", value)
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

fn summarize(dataset: &Dataset, columns: &[String]) -> Value {
    let width = dataset.headers.len();
    let mut summaries = Vec::new();
    for (index, name) in dataset.headers.iter().enumerate() {
        if !columns.is_empty() && !columns.contains(name) {
            continue;
        }
        let values: Vec<&str> = dataset
            .rows
            .iter()
            .filter_map(|row| row.get(index).map(String::as_str))
            .collect();
        let nulls = values.iter().filter(|value| is_null_token(value)).count();
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for value in &values {
            let key = value.trim().to_string();
            *counts.entry(key).or_insert(0) += 1;
        }
        let mut top: Vec<(String, usize)> = counts
            .into_iter()
            .filter(|(key, _)| !is_null_token(key))
            .collect();
        top.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
        top.truncate(5);
        let kind = column_type(&values);
        let numerics: Vec<f64> = values
            .iter()
            .filter(|value| !is_null_token(value))
            .filter_map(|value| value.trim().parse::<f64>().ok())
            .collect();
        let mut entry = json!({
            "name": name,
            "type": kind,
            "count": values.len(),
            "nulls": nulls,
            "unique": top_unique_count(&values),
            "top": top
                .iter()
                .map(|(value, count)| json!({"value": value, "count": count}))
                .collect::<Vec<_>>(),
        });
        if kind == "integer" || kind == "float" {
            if let Some(map) = entry.as_object_mut() {
                let min = numerics.iter().copied().reduce(f64::min);
                let max = numerics.iter().copied().reduce(f64::max);
                let mean = if numerics.is_empty() {
                    None
                } else {
                    Some(numerics.iter().sum::<f64>() / numerics.len() as f64)
                };
                if let Some(min) = min {
                    map.insert("min".to_string(), json!(format_number(min)));
                }
                if let Some(max) = max {
                    map.insert("max".to_string(), json!(format_number(max)));
                }
                if let Some(mean) = mean {
                    map.insert("mean".to_string(), json!(format_number(mean)));
                }
                if !numerics.is_empty() {
                    map.insert(
                        "median".to_string(),
                        json!(format_number(median(&numerics))),
                    );
                }
            }
        }
        summaries.push(entry);
    }
    json!({
        "rows": dataset.rows.len(),
        "columns": width,
        "summaries": summaries
    })
}

fn top_unique_count(values: &[&str]) -> usize {
    let mut distinct: Vec<&str> = values
        .iter()
        .map(|value| value.trim())
        .filter(|value| !is_null_token(value))
        .collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.len()
}

fn summarize_text(dataset: &Dataset, summary: &Value) -> String {
    let mut lines = vec![format!(
        "{} rows, {} columns",
        dataset.rows.len(),
        dataset.headers.len()
    )];
    if let Some(entries) = summary.get("summaries").and_then(Value::as_array) {
        for entry in entries {
            let name = entry.get("name").and_then(Value::as_str).unwrap_or("");
            let kind = entry.get("type").and_then(Value::as_str).unwrap_or("");
            let nulls = entry.get("nulls").and_then(Value::as_u64).unwrap_or(0);
            let unique = entry.get("unique").and_then(Value::as_u64).unwrap_or(0);
            let count = entry.get("count").and_then(Value::as_u64).unwrap_or(0);
            lines.push(format!(
                "\n{name} ({kind}): count={count} nulls={nulls} unique={unique}"
            ));
            let mut stats = Vec::new();
            for key in ["min", "max", "mean", "median"] {
                if let Some(value) = entry.get(key).and_then(Value::as_str) {
                    stats.push(format!("{key}={value}"));
                }
            }
            if !stats.is_empty() {
                lines.push(format!("  {}", stats.join(" ")));
            }
            if let Some(top) = entry.get("top").and_then(Value::as_array) {
                let rendered: Vec<String> = top
                    .iter()
                    .filter_map(|item| {
                        let value = item.get("value").and_then(Value::as_str)?;
                        let count = item.get("count").and_then(Value::as_u64).unwrap_or(0);
                        Some(format!("{value} ({count})"))
                    })
                    .collect();
                if !rendered.is_empty() {
                    lines.push(format!("  top: {}", rendered.join(", ")));
                }
            }
        }
    }
    lines.join("\n")
}

fn compare_values(left: &str, right: &str) -> std::cmp::Ordering {
    match (left.trim().parse::<f64>(), right.trim().parse::<f64>()) {
        (Ok(left_number), Ok(right_number)) => left_number
            .partial_cmp(&right_number)
            .unwrap_or(std::cmp::Ordering::Equal),
        _ => left.cmp(right),
    }
}

fn valid_op(op: &str) -> bool {
    matches!(
        op,
        "eq" | "="
            | "=="
            | "ne"
            | "!="
            | "<>"
            | "gt"
            | ">"
            | "gte"
            | ">="
            | "lt"
            | "<"
            | "lte"
            | "<="
            | "contains"
            | "startswith"
            | "starts_with"
            | "endswith"
            | "ends_with"
            | "regex"
            | "matches"
    )
}

fn matches_filter(cell: &str, op: &str, expected: &str) -> Option<bool> {
    let candidate = cell.trim();
    let target = expected.trim();
    let outcome = match op {
        "eq" | "=" | "==" => compare_values(candidate, target) == std::cmp::Ordering::Equal,
        "ne" | "!=" | "<>" => compare_values(candidate, target) != std::cmp::Ordering::Equal,
        "gt" | ">" => compare_values(candidate, target) == std::cmp::Ordering::Greater,
        "gte" | ">=" => compare_values(candidate, target) != std::cmp::Ordering::Less,
        "lt" | "<" => compare_values(candidate, target) == std::cmp::Ordering::Less,
        "lte" | "<=" => compare_values(candidate, target) != std::cmp::Ordering::Greater,
        "contains" => candidate.contains(target),
        "startswith" | "starts_with" => candidate.starts_with(target),
        "endswith" | "ends_with" => candidate.ends_with(target),
        "regex" | "matches" => match regex::Regex::new(target) {
            Ok(pattern) => pattern.is_match(candidate),
            Err(_) => return None,
        },
        _ => return None,
    };
    Some(outcome)
}

fn parse_filters(input: &Value) -> Result<Vec<(String, String, String)>, ToolError> {
    let mut filters = Vec::new();
    let Some(raw) = input.get("filters") else {
        return Ok(filters);
    };
    if raw.is_null() {
        return Ok(filters);
    }
    let items = raw
        .as_array()
        .ok_or_else(|| ToolError::InvalidArgs("filters must be an array".to_string()))?;
    for item in items {
        let column = item
            .get("column")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("filter missing column".to_string()))?;
        let op = item
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("filter missing op".to_string()))?;
        let value = match item.get("value") {
            Some(Value::String(text)) => text.clone(),
            Some(Value::Null) | None => String::new(),
            Some(other) => other.to_string(),
        };
        filters.push((column.to_string(), op.to_string(), value));
    }
    Ok(filters)
}

fn parse_columns(input: &Value) -> Result<Vec<String>, ToolError> {
    let Some(raw) = input.get("columns") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let items = raw
        .as_array()
        .ok_or_else(|| ToolError::InvalidArgs("columns must be an array".to_string()))?;
    let mut columns = Vec::with_capacity(items.len());
    for item in items {
        let name = item
            .as_str()
            .ok_or_else(|| ToolError::InvalidArgs("columns must be strings".to_string()))?;
        columns.push(name.to_string());
    }
    Ok(columns)
}

fn column_index(dataset: &Dataset, name: &str) -> Result<usize, ToolError> {
    dataset
        .headers
        .iter()
        .position(|header| header == name)
        .ok_or_else(|| {
            ToolError::InvalidArgs(format!(
                "unknown column: {name} (available: {})",
                dataset.headers.join(", ")
            ))
        })
}

fn to_json_rows(headers: &[String], rows: &[Vec<String>]) -> Value {
    let items: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut map = serde_json::Map::new();
            for (index, header) in headers.iter().enumerate() {
                let cell = row.get(index).cloned().unwrap_or_default();
                map.insert(header.clone(), Value::String(cell));
            }
            Value::Object(map)
        })
        .collect();
    Value::Array(items)
}

fn to_csv_text(headers: &[String], rows: &[Vec<String>]) -> String {
    let escape = |value: &str| -> String {
        if value.contains([',', '"', '\n', '\r']) {
            format!("\"{}\"", value.replace('"', "\"\""))
        } else {
            value.to_string()
        }
    };
    let mut lines = vec![headers
        .iter()
        .map(|header| escape(header))
        .collect::<Vec<_>>()
        .join(",")];
    for row in rows {
        lines.push(
            row.iter()
                .map(|cell| escape(cell))
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    lines.join("\n")
}

fn render_rows(
    headers: &[String],
    rows: &[Vec<String>],
    format: &str,
) -> Result<String, ToolError> {
    match format {
        "json" => serde_json::to_string_pretty(&to_json_rows(headers, rows))
            .map_err(|err| ToolError::Other(err.to_string())),
        "csv" => Ok(to_csv_text(headers, rows)),
        "table" | "" => Ok(render_table(headers, rows)),
        other => Err(ToolError::InvalidArgs(format!(
            "unknown format: {other} (use table, json, or csv)"
        ))),
    }
}

#[async_trait::async_trait]
impl Tool for CsvTool {
    fn name(&self) -> &str {
        "csv"
    }

    fn description(&self) -> &str {
        "Analyze a CSV file: column summaries with types and numeric stats, preview rows, or filter, sort, and project rows"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the CSV file"},
                "action": {
                    "type": "string",
                    "enum": ["summary", "head", "rows", "filter"],
                    "description": "Operation to perform (default summary)"
                },
                "delimiter": {"type": "string", "description": "Field delimiter (default comma)"},
                "has_header": {"type": "boolean", "description": "First row contains column names (default true)"},
                "columns": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Column names to summarize or include"
                },
                "filters": {
                    "type": "array",
                    "description": "Row filters for action=filter",
                    "items": {
                        "type": "object",
                        "properties": {
                            "column": {"type": "string"},
                            "op": {"type": "string", "description": "eq, ne, gt, gte, lt, lte, contains, startswith, endswith, or regex"},
                            "value": {"type": "string"}
                        },
                        "required": ["column", "op"]
                    }
                },
                "sort_by": {"type": "string", "description": "Column to sort rows by"},
                "descending": {"type": "boolean", "description": "Sort descending (default false)"},
                "limit": {"type": "integer", "description": "Maximum rows to return (default 20, max 5000)"},
                "format": {"type": "string", "enum": ["table", "json", "csv"], "description": "Row output format (default table)"}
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
            .unwrap_or("summary");
        let delimiter = match input.get("delimiter") {
            None | Some(Value::Null) => ',',
            Some(value) => {
                let parsed = value.as_str().and_then(|text| {
                    let mut chars = text.chars();
                    match (chars.next(), chars.next()) {
                        (Some(ch), None) => Some(ch),
                        _ => None,
                    }
                });
                match parsed {
                    Some(ch) => ch,
                    None => {
                        return Err(ToolError::InvalidArgs(
                            "delimiter must be a single character".to_string(),
                        ));
                    }
                }
            }
        };
        let has_header = input
            .get("has_header")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let format = input
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("table");
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_LIMIT)
            .min(MAX_LIMIT);
        let full_path = ctx.check_path(path, PathMode::Read)?;
        let metadata =
            std::fs::metadata(&full_path).map_err(|err| ToolError::Io(err.to_string()))?;
        if metadata.len() > MAX_FILE_BYTES {
            return Err(ToolError::InvalidArgs(format!(
                "csv exceeds {MAX_FILE_BYTES} bytes"
            )));
        }
        let content = tipple_sandbox::read_to_string_no_follow(&full_path)
            .map_err(|err| ToolError::Io(err.to_string()))?;
        let dataset =
            load_dataset(&content, delimiter, has_header).map_err(ToolError::InvalidArgs)?;
        let selected = parse_columns(&input)?;
        for name in &selected {
            column_index(&dataset, name)?;
        }
        let rendered = match action {
            "summary" => {
                let summary = summarize(&dataset, &selected);
                if format == "json" {
                    serde_json::to_string_pretty(&summary)
                        .map_err(|err| ToolError::Other(err.to_string()))?
                } else {
                    summarize_text(&dataset, &summary)
                }
            }
            "head" | "rows" | "filter" => {
                let filters = parse_filters(&input)?;
                let mut resolved = Vec::new();
                for (column, op, value) in &filters {
                    let index = column_index(&dataset, column)?;
                    if !valid_op(op) {
                        return Err(ToolError::InvalidArgs(format!("unknown filter op: {op}")));
                    }
                    if matches!(op.as_str(), "regex" | "matches") {
                        regex::Regex::new(value).map_err(|err| {
                            ToolError::InvalidArgs(format!("invalid filter regex: {err}"))
                        })?;
                    }
                    resolved.push((index, op.clone(), value.clone()));
                }
                let mut rows: Vec<Vec<String>> = dataset
                    .rows
                    .iter()
                    .filter(|row| {
                        resolved.iter().all(|(index, op, value)| {
                            let cell = row.get(*index).map(String::as_str).unwrap_or("");
                            matches_filter(cell, op, value).unwrap_or(false)
                        })
                    })
                    .cloned()
                    .collect();
                if let Some(sort_column) = input.get("sort_by").and_then(Value::as_str) {
                    let index = column_index(&dataset, sort_column)?;
                    let descending = input
                        .get("descending")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    rows.sort_by(|left, right| {
                        let left_cell = left.get(index).map(String::as_str).unwrap_or("");
                        let right_cell = right.get(index).map(String::as_str).unwrap_or("");
                        let ordering = compare_values(left_cell, right_cell);
                        if descending {
                            ordering.reverse()
                        } else {
                            ordering
                        }
                    });
                }
                let total = rows.len();
                rows.truncate(limit);
                let projection: Vec<usize> = if selected.is_empty() {
                    (0..dataset.headers.len()).collect()
                } else {
                    selected
                        .iter()
                        .map(|name| column_index(&dataset, name))
                        .collect::<Result<Vec<_>, ToolError>>()?
                };
                let headers: Vec<String> = projection
                    .iter()
                    .filter_map(|index| dataset.headers.get(*index).cloned())
                    .collect();
                let projected: Vec<Vec<String>> = rows
                    .iter()
                    .map(|row| {
                        projection
                            .iter()
                            .map(|index| row.get(*index).cloned().unwrap_or_default())
                            .collect()
                    })
                    .collect();
                let table = render_rows(&headers, &projected, format)?;
                let shown = projected.len();
                if format == "table" {
                    format!(
                        "{table}\n\n({shown} of {total} rows matched, {} total rows)",
                        dataset.rows.len()
                    )
                } else {
                    table
                }
            }
            other => {
                return Err(ToolError::InvalidArgs(format!("unknown action: {other}")));
            }
        };
        let content = truncate_output(
            &format!("csv: {path}\n{}", rendered.trim_end()),
            MAX_OUTPUT_CHARS,
        );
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-csv-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    const SAMPLE: &str =
        "name,age,score,team\nAda,36,91.5,core\nGrace,45,88,core\n\"Hopper, Grace\",45,,edge\nLinus,24,73.25,edge\n";

    #[test]
    fn parses_quoted_fields_and_newlines() {
        let records = parse_csv(
            "a,b\n\"x, y\",\"line1\nline2\"\n\"say \"\"hi\"\"\",z\n",
            ',',
        );
        assert_eq!(records.len(), 3);
        assert_eq!(records[1], vec!["x, y", "line1\nline2"]);
        assert_eq!(records[2], vec!["say \"hi\"", "z"]);
    }

    #[tokio::test]
    async fn summarizes_columns_with_numeric_stats() {
        let root = temp_dir("summary");
        std::fs::write(root.join("people.csv"), SAMPLE).unwrap();
        let tool = CsvTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(json!({"path": "people.csv"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("4 rows, 4 columns"));
        assert!(output
            .content
            .contains("age (integer): count=4 nulls=0 unique=3"));
        assert!(output.content.contains("mean=37.5"));
        assert!(output.content.contains("score (float)"));
        assert!(output.content.contains("nulls=1"));
        assert!(output.content.contains("team (string)"));
    }

    #[tokio::test]
    async fn filters_sorts_and_projects_rows() {
        let root = temp_dir("filter");
        std::fs::write(root.join("people.csv"), SAMPLE).unwrap();
        let tool = CsvTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(
                json!({
                    "path": "people.csv",
                    "action": "filter",
                    "filters": [{"column": "team", "op": "eq", "value": "core"}],
                    "sort_by": "score",
                    "descending": true,
                    "columns": ["name", "score"],
                    "format": "json"
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert!(output.content.contains("\"name\": \"Ada\""));
        assert!(output.content.contains("\"score\": \"91.5\""));
        assert!(!output.content.contains("Linus"));
    }

    #[tokio::test]
    async fn rejects_unknown_column_filters() {
        let root = temp_dir("bad-column");
        std::fs::write(root.join("people.csv"), SAMPLE).unwrap();
        let tool = CsvTool;
        let ctx = ToolContext::new(&root);
        let error = tool
            .execute(
                json!({
                    "path": "people.csv",
                    "action": "filter",
                    "filters": [{"column": "missing", "op": "eq", "value": "1"}]
                }),
                &ctx,
            )
            .await;
        assert!(error.is_err());
    }

    #[tokio::test]
    async fn rejects_invalid_regex_filter() {
        let root = temp_dir("bad-regex");
        std::fs::write(root.join("people.csv"), SAMPLE).unwrap();
        let tool = CsvTool;
        let ctx = ToolContext::new(&root);
        let error = tool
            .execute(
                json!({
                    "path": "people.csv",
                    "action": "filter",
                    "filters": [{"column": "team", "op": "regex", "value": "("}]
                }),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("invalid filter regex"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_invalid_delimiter() {
        let root = temp_dir("bad-delimiter");
        std::fs::write(root.join("people.csv"), SAMPLE).unwrap();
        let tool = CsvTool;
        let ctx = ToolContext::new(&root);
        for delimiter in ["", "ab", "\t\t"] {
            let error = tool
                .execute(json!({"path": "people.csv", "delimiter": delimiter}), &ctx)
                .await
                .unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("delimiter must be a single character"),
                "{error}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_invalid_columns() {
        let root = temp_dir("bad-columns");
        std::fs::write(root.join("people.csv"), SAMPLE).unwrap();
        let tool = CsvTool;
        let ctx = ToolContext::new(&root);
        let unknown = tool
            .execute(
                json!({"path": "people.csv", "action": "summary", "columns": ["missing"]}),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(unknown.to_string().contains("unknown column: missing"));
        let not_strings = tool
            .execute(json!({"path": "people.csv", "columns": ["name", 1]}), &ctx)
            .await
            .unwrap_err();
        assert!(not_strings.to_string().contains("columns must be strings"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reads_head_without_header() {
        let root = temp_dir("no-header");
        std::fs::write(root.join("raw.csv"), "1,2\n3,4\n5,6\n").unwrap();
        let tool = CsvTool;
        let ctx = ToolContext::new(&root);
        let output = tool
            .execute(
                json!({"path": "raw.csv", "action": "head", "has_header": false, "limit": 2}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("column_1"));
        assert!(output
            .content
            .contains("(2 of 3 rows matched, 3 total rows)"));
    }
}
