use std::path::PathBuf;

use serde_json::{json, Map, Value};
use tipple_tools::registry::{Execution, ToolRegistry};
use tipple_tools::validation::MAX_ARGUMENT_STRING_BYTES;
use tipple_tools::ToolContext;

fn temp_workspace(label: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let path = std::env::temp_dir().join(format!(
        "tipple-validation-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn schema_types(schema: &Value) -> Vec<String> {
    match schema.get("type") {
        Some(Value::String(name)) => vec![name.clone()],
        Some(Value::Array(names)) => names
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

fn placeholder(schema: &Value) -> Value {
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if let Some(first) = options.first() {
            return first.clone();
        }
    }
    for kind in schema_types(schema) {
        match kind.as_str() {
            "string" => return json!("x"),
            "integer" | "number" => return json!(1),
            "boolean" => return json!(true),
            "array" => return json!([]),
            "null" => return json!(null),
            "object" => {
                let mut object = Map::new();
                let required: Vec<String> = schema
                    .get("required")
                    .and_then(Value::as_array)
                    .map(|keys| {
                        keys.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                let properties = schema.get("properties").and_then(Value::as_object);
                for key in required {
                    let member = properties
                        .and_then(|props| props.get(&key))
                        .map(placeholder)
                        .unwrap_or(json!("x"));
                    object.insert(key, member);
                }
                return Value::Object(object);
            }
            _ => {}
        }
    }
    json!("x")
}

fn wrong_value(schema: &Value) -> Option<Value> {
    let types = schema_types(schema);
    if types.is_empty() {
        return None;
    }
    for candidate in ["string", "integer", "boolean", "array", "object"] {
        let covered = types.iter().any(|kind| kind == candidate)
            || (candidate == "integer" && types.iter().any(|kind| kind == "number"));
        if !covered {
            return Some(match candidate {
                "string" => json!("not-the-right-type"),
                "integer" => json!(12345),
                "boolean" => json!(true),
                "array" => json!(["not-the-right-type"]),
                _ => json!({"not": "the-right-type"}),
            });
        }
    }
    None
}

fn base_input(schema: &Value, properties: &Map<String, Value>) -> Map<String, Value> {
    let mut object = Map::new();
    let required: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|keys| {
            keys.iter()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    for key in required {
        let member = properties.get(&key).map(placeholder).unwrap_or(json!("x"));
        object.insert(key, member);
    }
    object
}

fn error_reason(result: Execution) -> Option<String> {
    match result {
        Execution::Completed(output) if output.is_error => Some(output.content),
        Execution::Completed(output) => Some(format!("accepted: {}", output.content)),
        Execution::PermissionRequired { reason, .. } => Some(format!("permission gate: {reason}")),
        Execution::Denied { reason, .. } => Some(format!("denied: {reason}")),
    }
}

async fn check(
    registry: &ToolRegistry,
    ctx: &ToolContext,
    tool: &str,
    label: &str,
    input: Value,
    expect: &str,
    failures: &mut Vec<String>,
) {
    match error_reason(registry.execute(tool, input, ctx).await) {
        Some(reason) if reason.starts_with("invalid arguments for") && reason.contains(expect) => {}
        Some(reason) => failures.push(format!(
            "{tool} ({label}): expected `{expect}` in a validation error, got: {reason}"
        )),
        None => failures.push(format!("{tool} ({label}): no result")),
    }
}

#[tokio::test]
async fn every_builtin_tool_rejects_malformed_arguments() {
    let workspace = temp_workspace("builtins");
    let registry = ToolRegistry::with_builtins();
    let ctx = ToolContext::new(&workspace);
    let mut failures: Vec<String> = Vec::new();
    let mut checked = 0usize;

    for name in registry.names() {
        let tool = match registry.get(&name) {
            Some(tool) => tool,
            None => continue,
        };
        let schema = tool.input_schema();
        let properties = schema.get("properties").and_then(Value::as_object).cloned();
        let required: Vec<String> = schema
            .get("required")
            .and_then(Value::as_array)
            .map(|keys| {
                keys.iter()
                    .filter_map(Value::as_str)
                    .map(String::from)
                    .collect()
            })
            .unwrap_or_default();

        if !required.is_empty() {
            checked += 1;
            check(
                &registry,
                &ctx,
                &name,
                "empty input",
                json!({}),
                "missing required argument",
                &mut failures,
            )
            .await;
        }

        let Some(properties) = properties else {
            continue;
        };
        let base = base_input(&schema, &properties);

        for (property, property_schema) in &properties {
            if let Some(wrong) = wrong_value(property_schema) {
                let mut input = base.clone();
                input.insert(property.clone(), wrong);
                checked += 1;
                check(
                    &registry,
                    &ctx,
                    &name,
                    &format!("mistyped `{property}`"),
                    Value::Object(input),
                    "must be",
                    &mut failures,
                )
                .await;
            }
            if schema_types(property_schema)
                .iter()
                .any(|kind| kind == "string")
            {
                let mut input = base.clone();
                input.insert(
                    property.clone(),
                    json!("x".repeat(MAX_ARGUMENT_STRING_BYTES + 64)),
                );
                let expected = if property_schema.get("enum").is_some() {
                    "must be one of"
                } else {
                    "is too long"
                };
                checked += 1;
                check(
                    &registry,
                    &ctx,
                    &name,
                    &format!("oversized `{property}`"),
                    Value::Object(input),
                    expected,
                    &mut failures,
                )
                .await;
            }
        }

        let allows_extra = matches!(
            schema.get("additionalProperties"),
            Some(Value::Bool(true)) | Some(Value::Object(_))
        );
        if !allows_extra {
            let mut input = base.clone();
            input.insert("zz_unknown_argument".to_string(), json!("surprise"));
            checked += 1;
            check(
                &registry,
                &ctx,
                &name,
                "unknown argument",
                Value::Object(input),
                "unknown argument `zz_unknown_argument`",
                &mut failures,
            )
            .await;
        }
    }

    assert!(
        checked > 50,
        "expected to check many tools, checked {checked}"
    );
    assert!(
        failures.is_empty(),
        "{} of {checked} malformed-argument checks failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let _ = std::fs::remove_dir_all(&workspace);
}
