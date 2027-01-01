use serde_json::Value;

pub const MAX_ARGUMENT_STRING_BYTES: usize = 1_048_576;
pub const MAX_ARGUMENT_DEPTH: usize = 24;

fn type_matches(spec: &Value, value: &Value) -> bool {
    match spec {
        Value::String(name) => name_matches(name, value),
        Value::Array(names) => names.iter().any(|name| {
            name.as_str()
                .map(|name| name_matches(name, value))
                .unwrap_or(true)
        }),
        _ => true,
    }
}

fn name_matches(name: &str, value: &Value) -> bool {
    match name {
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => match value {
            Value::Number(number) => number.is_i64() || number.is_u64(),
            _ => false,
        },
        "boolean" => value.is_boolean(),
        "array" => value.is_array(),
        "object" => value.is_object(),
        "null" => value.is_null(),
        _ => true,
    }
}

fn json_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn describe_types(spec: &Value) -> String {
    match spec {
        Value::String(name) => name.clone(),
        Value::Array(names) => names
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" or "),
        _ => "any type".to_string(),
    }
}

pub fn validate_arguments(schema: &Value, input: &Value) -> Result<(), String> {
    validate_value(schema, input, "arguments", 0)
}

fn validate_value(schema: &Value, value: &Value, path: &str, depth: usize) -> Result<(), String> {
    if depth > MAX_ARGUMENT_DEPTH {
        return Err(format!(
            "{path} is nested more than {MAX_ARGUMENT_DEPTH} levels deep"
        ));
    }
    if let Some(spec) = schema.get("type") {
        if !type_matches(spec, value) {
            return Err(format!(
                "{path} must be {} but was {}",
                describe_types(spec),
                json_type_name(value)
            ));
        }
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array) {
        if !options.is_empty() && !options.iter().any(|option| option == value) {
            let allowed: Vec<String> = options.iter().map(Value::to_string).collect();
            return Err(format!(
                "{path} must be one of {} but was {}",
                allowed.join(", "),
                value
            ));
        }
    }
    match value {
        Value::String(text) => {
            let limit = schema
                .get("maxLength")
                .and_then(Value::as_u64)
                .map(|limit| limit as usize)
                .unwrap_or(MAX_ARGUMENT_STRING_BYTES);
            if text.len() > limit {
                return Err(format!(
                    "{path} is too long ({} bytes, limit {limit} bytes)",
                    text.len()
                ));
            }
            Ok(())
        }
        Value::Array(items) => {
            if let Some(limit) = schema.get("maxItems").and_then(Value::as_u64) {
                if items.len() as u64 > limit {
                    return Err(format!("{path} has {} items, limit {limit}", items.len()));
                }
            }
            if let Some(item_schema) = schema.get("items") {
                if item_schema.is_object() {
                    for (index, item) in items.iter().enumerate() {
                        validate_value(item_schema, item, &format!("{path}[{index}]"), depth + 1)?;
                    }
                }
            }
            Ok(())
        }
        Value::Object(object) => validate_object(schema, object, path, depth),
        _ => Ok(()),
    }
}

fn validate_object(
    schema: &Value,
    object: &serde_json::Map<String, Value>,
    path: &str,
    depth: usize,
) -> Result<(), String> {
    if let Some(required) = schema.get("required").and_then(Value::as_array) {
        for key in required.iter().filter_map(Value::as_str) {
            if !object.contains_key(key) {
                return Err(match path {
                    "arguments" => format!("missing required argument `{key}`"),
                    other => format!("missing required argument `{other}.{key}`"),
                });
            }
        }
    }
    let properties = schema.get("properties").and_then(Value::as_object);
    let additional = schema.get("additionalProperties");
    for (key, value) in object {
        let label = match path {
            "arguments" => key.clone(),
            other => format!("{other}.{key}"),
        };
        if let Some(property_schema) = properties.and_then(|props| props.get(key)) {
            validate_value(property_schema, value, &label, depth + 1)?;
            continue;
        }
        match additional {
            Some(Value::Bool(true)) => {}
            Some(Value::Object(map)) => {
                validate_value(&Value::Object(map.clone()), value, &label, depth + 1)?
            }
            None if properties.is_none() => {}
            _ => {
                return Err(format!(
                    "unknown argument `{label}`; allowed arguments: {}",
                    properties
                        .map(|props| {
                            let mut names: Vec<&str> = props.keys().map(String::as_str).collect();
                            names.sort_unstable();
                            names.join(", ")
                        })
                        .unwrap_or_default()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema() -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "limit": {"type": "integer"},
                "mode": {"type": "string", "enum": ["read", "write"]},
                "tags": {"type": "array", "items": {"type": "string"}},
                "options": {
                    "type": "object",
                    "properties": {"deep": {"type": "boolean"}}
                }
            },
            "required": ["path"]
        })
    }

    #[test]
    fn accepts_valid_arguments() {
        validate_arguments(
            &schema(),
            &json!({"path": "a.rs", "limit": 3, "mode": "read", "tags": ["x"], "options": {"deep": true}}),
        )
        .unwrap();
    }

    #[test]
    fn rejects_missing_mistyped_unknown_and_oversized_arguments() {
        let missing = validate_arguments(&schema(), &json!({})).unwrap_err();
        assert_eq!(missing, "missing required argument `path`");
        let mistyped = validate_arguments(&schema(), &json!({"path": 7})).unwrap_err();
        assert_eq!(mistyped, "path must be string but was integer");
        let nested = validate_arguments(
            &schema(),
            &json!({"path": "a.rs", "options": {"deep": "yes"}}),
        )
        .unwrap_err();
        assert_eq!(nested, "options.deep must be boolean but was string");
        let unknown =
            validate_arguments(&schema(), &json!({"path": "a.rs", "nope": 1})).unwrap_err();
        assert!(
            unknown.starts_with(
                "unknown argument `nope`; allowed arguments: limit, mode, options, path, tags"
            ),
            "{unknown}"
        );
        let bad_enum =
            validate_arguments(&schema(), &json!({"path": "a.rs", "mode": "chmod"})).unwrap_err();
        assert_eq!(
            bad_enum,
            "mode must be one of \"read\", \"write\" but was \"chmod\""
        );
        let bad_item =
            validate_arguments(&schema(), &json!({"path": "a.rs", "tags": [1]})).unwrap_err();
        assert_eq!(bad_item, "tags[0] must be string but was integer");
        let big = "x".repeat(MAX_ARGUMENT_STRING_BYTES + 1);
        let oversized = validate_arguments(&schema(), &json!({"path": big})).unwrap_err();
        assert!(oversized.contains("is too long"), "{oversized}");
        let not_object = validate_arguments(&schema(), &json!([])).unwrap_err();
        assert_eq!(not_object, "arguments must be object but was array");
    }
}
