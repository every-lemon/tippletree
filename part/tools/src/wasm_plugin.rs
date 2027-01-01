use std::path::PathBuf;

use serde_json::{json, Value};
use tipple_config::{Permission, PluginToolSpec};
use wasmtime::{Config, Engine, Instance, Module, Store};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;
const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

pub struct WasmPluginTool {
    name: String,
    description: String,
    wasm_path: PathBuf,
    input_schema: Value,
    timeout_ms: u64,
}

impl WasmPluginTool {
    pub fn from_spec(spec: &PluginToolSpec) -> Self {
        let schema = spec.input_schema.clone().unwrap_or_else(|| {
            json!({
                "type": "object",
                "properties": {},
                "additionalProperties": true
            })
        });
        Self {
            name: spec.name.clone(),
            description: spec.description.clone(),
            wasm_path: spec.wasm_path.clone(),
            input_schema: schema,
            timeout_ms: spec.timeout_ms,
        }
    }

    pub fn wasm_path(&self) -> &std::path::Path {
        &self.wasm_path
    }
}

#[async_trait::async_trait]
impl Tool for WasmPluginTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        self.input_schema.clone()
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let request = json!({
            "tool": self.name,
            "input": input,
        });
        let request_bytes = match serde_json::to_vec(&request) {
            Ok(bytes) if bytes.len() <= MAX_REQUEST_BYTES => bytes,
            Ok(_) => {
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    format!("plugin: {}", self.name),
                    "request exceeds 1 MiB".to_string(),
                ))
            }
            Err(err) => {
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    format!("plugin: {}", self.name),
                    err.to_string(),
                ))
            }
        };
        let wasm_path = self.wasm_path.clone();
        let timeout_ms = self.timeout_ms;
        let outcome =
            tokio::task::spawn_blocking(move || call_wasm(&wasm_path, &request_bytes, timeout_ms))
                .await
                .unwrap_or_else(|err| Err(format!("plugin task failed: {err}")));
        match outcome {
            Ok((content, is_error)) => {
                let preview: String = content.chars().take(200).collect();
                let display = ToolDisplay::new(ToolKind::Other, format!("plugin: {}", self.name))
                    .with_preview(preview);
                if is_error {
                    Ok(ToolOutput::error(
                        ToolKind::Other,
                        format!("plugin: {}", self.name),
                        content,
                    ))
                } else {
                    Ok(ToolOutput::new(content, display))
                }
            }
            Err(message) => Ok(ToolOutput::error(
                ToolKind::Other,
                format!("plugin: {}", self.name),
                message,
            )),
        }
    }
}

fn call_wasm(
    path: &std::path::Path,
    request: &[u8],
    timeout_ms: u64,
) -> Result<(String, bool), String> {
    let mut config = Config::new();
    config.consume_fuel(true);
    let engine = Engine::new(&config).map_err(|err| format!("wasm engine error: {err}"))?;
    let module = Module::from_file(&engine, path)
        .map_err(|err| format!("cannot load wasm module {}: {err}", path.display()))?;
    let mut store = Store::new(&engine, ());
    let fuel = timeout_ms.saturating_mul(20_000).clamp(10_000, 500_000_000);
    store
        .set_fuel(fuel)
        .map_err(|err| format!("wasm fuel error: {err}"))?;
    let instance = Instance::new(&mut store, &module, &[])
        .map_err(|err| format!("cannot instantiate wasm module: {err}"))?;
    let memory = instance
        .get_memory(&mut store, "memory")
        .ok_or_else(|| "wasm module must export its linear memory as `memory`".to_string())?;
    let alloc = instance
        .get_typed_func::<i32, i32>(&mut store, "tipple_alloc")
        .map_err(|_| "wasm module must export `tipple_alloc(size: i32) -> i32`".to_string())?;
    let run = instance
        .get_typed_func::<(i32, i32), i32>(&mut store, "tipple_tool")
        .map_err(|_| {
            "wasm module must export `tipple_tool(ptr: i32, len: i32) -> i32`".to_string()
        })?;
    let request_len =
        i32::try_from(request.len()).map_err(|_| "request is too large for wasm".to_string())?;
    let ptr = alloc
        .call(&mut store, request_len)
        .map_err(|err| format!("wasm alloc failed: {err}"))?;
    if ptr < 0 {
        return Err("wasm alloc returned a negative pointer".to_string());
    }
    let ptr = ptr as usize;
    memory
        .write(&mut store, ptr, request)
        .map_err(|err| format!("wasm request write failed: {err}"))?;
    let response_ptr = run
        .call(&mut store, (ptr as i32, request_len))
        .map_err(|err| format!("wasm tool call failed: {err}"))?;
    if response_ptr < 0 {
        return Err("wasm tool returned a negative pointer".to_string());
    }
    let response_ptr = response_ptr as usize;
    let data = memory.data(&store);
    let header_end = response_ptr
        .checked_add(4)
        .ok_or_else(|| "wasm response pointer overflow".to_string())?;
    if header_end > data.len() {
        return Err("wasm response header is out of bounds".to_string());
    }
    let mut length_bytes = [0u8; 4];
    length_bytes.copy_from_slice(&data[response_ptr..header_end]);
    let response_len = u32::from_le_bytes(length_bytes) as usize;
    if response_len > MAX_RESPONSE_BYTES {
        return Err(format!("wasm response exceeds {MAX_RESPONSE_BYTES} bytes"));
    }
    let response_end = header_end
        .checked_add(response_len)
        .ok_or_else(|| "wasm response length overflow".to_string())?;
    if response_end > data.len() {
        return Err("wasm response body is out of bounds".to_string());
    }
    let raw = String::from_utf8_lossy(&data[header_end..response_end]).into_owned();
    Ok(decode_response(&raw))
}

fn decode_response(raw: &str) -> (String, bool) {
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) {
        if let Some(error) = map.get("error").and_then(Value::as_str) {
            return (error.to_string(), true);
        }
        if let Some(output) = map.get("output").and_then(Value::as_str) {
            let is_error = map
                .get("is_error")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return (output.to_string(), is_error);
        }
        if let Some(content) = map.get("content").and_then(Value::as_str) {
            return (content.to_string(), false);
        }
    }
    if let Ok(Value::String(text)) = serde_json::from_str::<Value>(raw) {
        return (text, false);
    }
    (raw.to_string(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-wasm-plugin-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn echo_wat() -> &'static str {
        r#"(module
  (memory (export "memory") 1)
  (data (i32.const 0) "\11\00\00\00{\"output\":\"pong\"}")
  (func (export "tipple_alloc") (param i32) (result i32) i32.const 1024)
  (func (export "tipple_tool") (param i32 i32) (result i32) i32.const 0)
)"#
    }

    #[test]
    fn invokes_wasm_tool_and_decodes_output() {
        let dir = temp_dir("call");
        let wasm = dir.join("tool.wasm");
        fs::write(&wasm, echo_wat()).unwrap();
        let result = call_wasm(&wasm, br#"{"tool":"echo","input":{}}"#, 1000).unwrap();
        assert_eq!(result.0, "pong");
        assert!(!result.1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_missing_exports() {
        let dir = temp_dir("missing");
        let wasm = dir.join("tool.wasm");
        fs::write(&wasm, r#"(module (memory (export "memory") 1))"#).unwrap();
        let err = call_wasm(&wasm, b"{}", 1000).unwrap_err();
        assert!(err.contains("tipple_alloc"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decode_response_handles_plain_and_structured_output() {
        assert_eq!(decode_response("hello"), ("hello".to_string(), false));
        assert_eq!(decode_response("\"quoted\""), ("quoted".to_string(), false));
        assert_eq!(
            decode_response(r#"{"output":"done"}"#),
            ("done".to_string(), false)
        );
        assert_eq!(
            decode_response(r#"{"error":"bad"}"#),
            ("bad".to_string(), true)
        );
    }
}
