use std::fs;
use std::path::Path;

use serde_json::{json, Map, Value};
use tipple_provider::{Content, Message, Role};

use crate::error::SessionError;
use crate::store::{Session, SessionState, SessionStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportFormat {
    Auto,
    OpenAi,
    Anthropic,
}

impl ImportFormat {
    pub fn parse(input: &str) -> Result<Self, SessionError> {
        match input.trim().to_ascii_lowercase().as_str() {
            "" | "auto" => Ok(Self::Auto),
            "openai" => Ok(Self::OpenAi),
            "anthropic" => Ok(Self::Anthropic),
            other => Err(SessionError::Parse(format!(
                "unknown message format: {other} (use auto, openai, or anthropic)"
            ))),
        }
    }
}

fn text_of(content: &[Content]) -> String {
    let mut parts = Vec::new();
    for block in content {
        if let Content::Text { text } = block {
            if !text.trim().is_empty() {
                parts.push(text.clone());
            }
        }
    }
    parts.join("\n")
}

fn openai_messages(state: &SessionState) -> Vec<Value> {
    let mut out = Vec::new();
    for message in &state.messages {
        match message.role {
            Role::System => {
                let text = text_of(&message.content);
                if !text.is_empty() {
                    out.push(json!({"role": "system", "content": text}));
                }
            }
            Role::User => {
                let mut parts = Vec::new();
                let mut non_text = false;
                for block in &message.content {
                    match block {
                        Content::Text { text } => {
                            if !text.is_empty() {
                                parts.push(json!({"type": "text", "text": text}));
                            }
                        }
                        Content::Image(image) => match &image.source {
                            tipple_provider::image::ImageSource::Base64 { data } => {
                                non_text = true;
                                parts.push(json!({
                                    "type": "image_url",
                                    "image_url": {
                                        "url": format!("data:{};base64,{data}", image.media_type)
                                    }
                                }));
                            }
                            tipple_provider::image::ImageSource::Path { path } => {
                                parts.push(
                                    json!({"type": "text", "text": format!("[image: {path}]")}),
                                );
                            }
                        },
                        _ => {}
                    }
                }
                if parts.is_empty() {
                    continue;
                }
                if non_text {
                    out.push(json!({"role": "user", "content": parts}));
                } else {
                    let text = parts
                        .iter()
                        .filter_map(|part| part.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n");
                    out.push(json!({"role": "user", "content": text}));
                }
            }
            Role::Assistant => {
                let mut text_parts = Vec::new();
                let mut tool_calls = Vec::new();
                for block in &message.content {
                    match block {
                        Content::Text { text } => {
                            if !text.trim().is_empty() {
                                text_parts.push(text.clone());
                            }
                        }
                        Content::ToolUse { id, name, input } => {
                            let arguments =
                                serde_json::to_string(input).unwrap_or_else(|_| "{}".to_string());
                            tool_calls.push(json!({
                                "id": id,
                                "type": "function",
                                "function": {"name": name, "arguments": arguments}
                            }));
                        }
                        _ => {}
                    }
                }
                if text_parts.is_empty() && tool_calls.is_empty() {
                    continue;
                }
                let mut entry = Map::new();
                entry.insert("role".to_string(), json!("assistant"));
                let text = text_parts.join("\n");
                if text.is_empty() {
                    entry.insert("content".to_string(), Value::Null);
                } else {
                    entry.insert("content".to_string(), json!(text));
                }
                if !tool_calls.is_empty() {
                    entry.insert("tool_calls".to_string(), Value::Array(tool_calls));
                }
                out.push(Value::Object(entry));
            }
            Role::Tool => {
                for block in &message.content {
                    if let Content::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } = block
                    {
                        let content = if *is_error {
                            format!("error: {content}")
                        } else {
                            content.clone()
                        };
                        out.push(json!({
                            "role": "tool",
                            "tool_call_id": tool_use_id,
                            "content": content
                        }));
                    }
                }
            }
        }
    }
    out
}

pub fn render_openai(state: &SessionState) -> String {
    let mut payload = Map::new();
    if !state.model.trim().is_empty() {
        payload.insert("model".to_string(), json!(state.model));
    }
    payload.insert("messages".to_string(), Value::Array(openai_messages(state)));
    serde_json::to_string_pretty(&Value::Object(payload)).unwrap_or_else(|_| "{}".to_string())
}

fn push_anthropic(out: &mut Vec<Value>, role: &str, blocks: Vec<Value>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut().and_then(Value::as_object_mut) {
        if last.get("role").and_then(Value::as_str) == Some(role) {
            if let Some(existing) = last.get_mut("content").and_then(Value::as_array_mut) {
                existing.extend(blocks);
                return;
            }
        }
    }
    out.push(json!({"role": role, "content": blocks}));
}

fn anthropic_blocks(state: &SessionState) -> (Vec<String>, Vec<Value>) {
    let mut system = Vec::new();
    let mut out = Vec::new();
    for message in &state.messages {
        match message.role {
            Role::System => {
                let text = text_of(&message.content);
                if !text.is_empty() {
                    system.push(text);
                }
            }
            Role::User => {
                let mut blocks = Vec::new();
                for block in &message.content {
                    match block {
                        Content::Text { text } => {
                            if !text.is_empty() {
                                blocks.push(json!({"type": "text", "text": text}));
                            }
                        }
                        Content::Image(image) => match &image.source {
                            tipple_provider::image::ImageSource::Base64 { data } => {
                                blocks.push(json!({
                                    "type": "image",
                                    "source": {
                                        "type": "base64",
                                        "media_type": image.media_type,
                                        "data": data
                                    }
                                }));
                            }
                            tipple_provider::image::ImageSource::Path { path } => {
                                blocks.push(
                                    json!({"type": "text", "text": format!("[image: {path}]")}),
                                );
                            }
                        },
                        _ => {}
                    }
                }
                push_anthropic(&mut out, "user", blocks);
            }
            Role::Assistant => {
                let mut blocks = Vec::new();
                for block in &message.content {
                    match block {
                        Content::Text { text } => {
                            if !text.is_empty() {
                                blocks.push(json!({"type": "text", "text": text}));
                            }
                        }
                        Content::ToolUse { id, name, input } => {
                            blocks.push(json!({
                                "type": "tool_use",
                                "id": id,
                                "name": name,
                                "input": input
                            }));
                        }
                        Content::Thinking {
                            thinking,
                            signature,
                        } => {
                            if !thinking.trim().is_empty() {
                                let mut block = json!({"type": "thinking", "thinking": thinking});
                                if let Some(signature) = signature {
                                    block["signature"] = json!(signature);
                                }
                                blocks.push(block);
                            }
                        }
                        _ => {}
                    }
                }
                push_anthropic(&mut out, "assistant", blocks);
            }
            Role::Tool => {
                let mut blocks = Vec::new();
                for block in &message.content {
                    if let Content::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    } = block
                    {
                        blocks.push(json!({
                            "type": "tool_result",
                            "tool_use_id": tool_use_id,
                            "content": content,
                            "is_error": is_error
                        }));
                    }
                }
                push_anthropic(&mut out, "user", blocks);
            }
        }
    }
    (system, out)
}

pub fn render_anthropic(state: &SessionState) -> String {
    let (system, messages) = anthropic_blocks(state);
    let mut payload = Map::new();
    if !state.model.trim().is_empty() {
        payload.insert("model".to_string(), json!(state.model));
    }
    payload.insert("max_tokens".to_string(), json!(4096));
    if !system.is_empty() {
        payload.insert("system".to_string(), json!(system.join("\n\n")));
    }
    payload.insert("messages".to_string(), Value::Array(messages));
    serde_json::to_string_pretty(&Value::Object(payload)).unwrap_or_else(|_| "{}".to_string())
}

pub fn detect_format(value: &Value) -> ImportFormat {
    if value.get("system").is_some() {
        return ImportFormat::Anthropic;
    }
    let messages = value
        .get("messages")
        .and_then(Value::as_array)
        .or_else(|| value.as_array());
    if let Some(items) = messages {
        for item in items {
            match item.get("role").and_then(Value::as_str) {
                Some("tool") | Some("function") => return ImportFormat::OpenAi,
                _ => {}
            }
            if item.get("tool_calls").is_some() {
                return ImportFormat::OpenAi;
            }
            if let Some(parts) = item.get("content").and_then(Value::as_array) {
                for part in parts {
                    if matches!(
                        part.get("type").and_then(Value::as_str),
                        Some("tool_use") | Some("tool_result")
                    ) {
                        return ImportFormat::Anthropic;
                    }
                }
            }
        }
    }
    if value.get("max_tokens").is_some() && value.get("messages").is_some() {
        return ImportFormat::Anthropic;
    }
    ImportFormat::OpenAi
}

fn parse_openai_content(item: &Value) -> Vec<Content> {
    match item.get("content") {
        Some(Value::String(text)) => {
            if text.is_empty() {
                Vec::new()
            } else {
                vec![Content::Text { text: text.clone() }]
            }
        }
        Some(Value::Array(parts)) => {
            let mut blocks = Vec::new();
            for part in parts {
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    blocks.push(Content::Text {
                        text: text.to_string(),
                    });
                } else if part.get("type").and_then(Value::as_str) == Some("image_url") {
                    match openai_image(part) {
                        Some(image) => blocks.push(Content::Image(image)),
                        None => blocks.push(Content::Text {
                            text: "[image]".to_string(),
                        }),
                    }
                }
            }
            blocks
        }
        _ => Vec::new(),
    }
}

fn openai_image(part: &Value) -> Option<tipple_provider::image::ImageContent> {
    let url = match part.get("image_url") {
        Some(Value::String(url)) => url.as_str(),
        Some(Value::Object(map)) => map.get("url").and_then(Value::as_str).unwrap_or(""),
        _ => "",
    };
    let rest = url.strip_prefix("data:")?;
    let (media_type, data) = rest.split_once(";base64,")?;
    if media_type.is_empty() || data.is_empty() {
        return None;
    }
    Some(tipple_provider::image::ImageContent {
        media_type: media_type.to_string(),
        source: tipple_provider::image::ImageSource::Base64 {
            data: data.to_string(),
        },
        hash: None,
        size_bytes: None,
    })
}

fn parse_openai(value: &Value) -> Result<(Option<String>, Vec<Message>), SessionError> {
    let items = value
        .get("messages")
        .and_then(Value::as_array)
        .or_else(|| value.as_array())
        .ok_or_else(|| SessionError::Parse("expected an OpenAI chat messages array".to_string()))?;
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut messages = Vec::new();
    for item in items {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        match role {
            "system" | "developer" => {
                let content = parse_openai_content(item);
                if !content.is_empty() {
                    messages.push(Message::new(Role::System, content));
                }
            }
            "user" => {
                let content = parse_openai_content(item);
                if !content.is_empty() {
                    messages.push(Message::new(Role::User, content));
                }
            }
            "assistant" => {
                let mut content = parse_openai_content(item);
                if let Some(calls) = item.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let id = call.get("id").and_then(Value::as_str).unwrap_or("");
                        let function = call.get("function");
                        let name = function
                            .and_then(|value| value.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if name.is_empty() {
                            continue;
                        }
                        let input = match function
                            .and_then(|value| value.get("arguments"))
                            .and_then(Value::as_str)
                        {
                            Some(arguments) => serde_json::from_str(arguments)
                                .unwrap_or_else(|_| Value::String(arguments.to_string())),
                            None => json!({}),
                        };
                        content.push(Content::ToolUse {
                            id: if id.is_empty() {
                                format!("call_{name}")
                            } else {
                                id.to_string()
                            },
                            name: name.to_string(),
                            input,
                        });
                    }
                }
                if !content.is_empty() {
                    messages.push(Message::new(Role::Assistant, content));
                }
            }
            "tool" | "function" => {
                let tool_use_id = item
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .or_else(|| item.get("name").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();
                if tool_use_id.is_empty() {
                    continue;
                }
                let text = match item.get("content") {
                    Some(Value::String(text)) => text.clone(),
                    Some(Value::Array(parts)) => parts
                        .iter()
                        .filter_map(|part| part.get("text").and_then(Value::as_str))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    _ => String::new(),
                };
                let (content, is_error) = match text.strip_prefix("error: ") {
                    Some(rest) => (rest.to_string(), true),
                    None => (text, false),
                };
                messages.push(Message::new(
                    Role::Tool,
                    vec![Content::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                    }],
                ));
            }
            _ => {}
        }
    }
    Ok((model, messages))
}

fn tool_result_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn parse_anthropic_blocks(blocks: &[Value]) -> (Vec<Content>, Vec<Content>) {
    let mut regular = Vec::new();
    let mut results = Vec::new();
    for block in blocks {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => {
                if let Some(text) = block.get("text").and_then(Value::as_str) {
                    if !text.is_empty() {
                        regular.push(Content::Text {
                            text: text.to_string(),
                        });
                    }
                }
            }
            "image" => {
                let source = block.get("source");
                let kind = source
                    .and_then(|source| source.get("type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let media_type = source
                    .and_then(|source| source.get("media_type"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let data = source
                    .and_then(|source| source.get("data"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if kind == "base64" && !media_type.is_empty() && !data.is_empty() {
                    regular.push(Content::Image(tipple_provider::image::ImageContent {
                        media_type: media_type.to_string(),
                        source: tipple_provider::image::ImageSource::Base64 {
                            data: data.to_string(),
                        },
                        hash: None,
                        size_bytes: None,
                    }));
                }
            }
            "thinking" => {
                if let Some(thinking) = block.get("thinking").and_then(Value::as_str) {
                    if !thinking.trim().is_empty() {
                        regular.push(Content::Thinking {
                            thinking: thinking.to_string(),
                            signature: block
                                .get("signature")
                                .and_then(Value::as_str)
                                .map(str::to_string),
                        });
                    }
                }
            }
            "tool_use" => {
                let id = block.get("id").and_then(Value::as_str).unwrap_or("");
                let name = block.get("name").and_then(Value::as_str).unwrap_or("");
                if !name.is_empty() {
                    regular.push(Content::ToolUse {
                        id: if id.is_empty() {
                            format!("call_{name}")
                        } else {
                            id.to_string()
                        },
                        name: name.to_string(),
                        input: block.get("input").cloned().unwrap_or_else(|| json!({})),
                    });
                }
            }
            "tool_result" => {
                let tool_use_id = block
                    .get("tool_use_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !tool_use_id.is_empty() {
                    results.push(Content::ToolResult {
                        tool_use_id,
                        content: tool_result_text(block.get("content")),
                        is_error: block
                            .get("is_error")
                            .and_then(Value::as_bool)
                            .unwrap_or(false),
                    });
                }
            }
            _ => {}
        }
    }
    (regular, results)
}

fn parse_anthropic(value: &Value) -> Result<(Option<String>, Vec<Message>), SessionError> {
    let items = value
        .get("messages")
        .and_then(Value::as_array)
        .ok_or_else(|| SessionError::Parse("expected an Anthropic messages array".to_string()))?;
    let model = value
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut messages = Vec::new();
    if let Some(system) = value.get("system") {
        let text = tool_result_text(Some(system));
        if !text.trim().is_empty() {
            messages.push(Message::new(Role::System, vec![Content::Text { text }]));
        }
    }
    for item in items {
        let role = item.get("role").and_then(Value::as_str).unwrap_or("");
        let blocks: Vec<Value> = match item.get("content") {
            Some(Value::String(text)) => vec![json!({"type": "text", "text": text})],
            Some(Value::Array(blocks)) => blocks.clone(),
            _ => continue,
        };
        let (regular, results) = parse_anthropic_blocks(&blocks);
        match role {
            "assistant" => {
                if !regular.is_empty() {
                    messages.push(Message::new(Role::Assistant, regular));
                }
            }
            "user" => {
                if !regular.is_empty() {
                    messages.push(Message::new(Role::User, regular));
                }
                if !results.is_empty() {
                    messages.push(Message::new(Role::Tool, results));
                }
            }
            _ => {}
        }
    }
    Ok((model, messages))
}

pub fn parse_messages(
    contents: &str,
    format: ImportFormat,
) -> Result<(Option<String>, Vec<Message>), SessionError> {
    let value: Value =
        serde_json::from_str(contents).map_err(|err| SessionError::Parse(err.to_string()))?;
    let format = match format {
        ImportFormat::Auto => detect_format(&value),
        other => other,
    };
    match format {
        ImportFormat::Anthropic => parse_anthropic(&value),
        ImportFormat::OpenAi | ImportFormat::Auto => parse_openai(&value),
    }
}

pub fn is_native_export(contents: &str) -> bool {
    let Ok(value) = serde_json::from_str::<Value>(contents) else {
        return false;
    };
    value.get("version").is_some()
        && value.get("exported_at").is_some()
        && value.get("messages").is_some()
}

impl SessionStore {
    pub fn export_openai(&self, id: &str) -> Result<String, SessionError> {
        let state = self.load(id)?;
        Ok(render_openai(&state))
    }

    pub fn export_anthropic(&self, id: &str) -> Result<String, SessionError> {
        let state = self.load(id)?;
        Ok(render_anthropic(&state))
    }

    pub fn import_messages(&self, contents: &str, format: &str) -> Result<Session, SessionError> {
        let format = ImportFormat::parse(format)?;
        let (model, messages) = parse_messages(contents, format)?;
        if messages.is_empty() {
            return Err(SessionError::Parse(
                "no messages found to import".to_string(),
            ));
        }
        let cwd = std::env::current_dir()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|_| ".".to_string());
        let model = model.unwrap_or_else(|| "imported".to_string());
        let session = self.create(&cwd, &model)?;
        for message in &messages {
            session.append_message(message)?;
        }
        Ok(session)
    }

    pub fn import_auto(&self, contents: &str) -> Result<Session, SessionError> {
        if is_native_export(contents) {
            return self.import_json(contents);
        }
        self.import_messages(contents, "auto")
    }

    pub fn import_auto_from(&self, path: &Path) -> Result<Session, SessionError> {
        let contents = fs::read_to_string(path).map_err(|err| SessionError::Io(err.to_string()))?;
        self.import_auto(&contents)
    }

    pub fn import_messages_from(&self, path: &Path, format: &str) -> Result<Session, SessionError> {
        let contents = fs::read_to_string(path).map_err(|err| SessionError::Io(err.to_string()))?;
        self.import_messages(&contents, format)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-formats-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn seed_store(dir: &TempDir) -> (SessionStore, String) {
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "claude-sonnet-4").unwrap();
        session
            .append_message(&Message::new(
                Role::System,
                vec![Content::text("You are helpful.")],
            ))
            .unwrap();
        session
            .append_message(&Message::user("List files"))
            .unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![
                    Content::text("Checking the workspace."),
                    Content::tool_use("call_1", "shell", json!({"command": "ls"})),
                ],
            ))
            .unwrap();
        session
            .append_message(&Message::new(
                Role::Tool,
                vec![Content::ToolResult {
                    tool_use_id: "call_1".to_string(),
                    content: "a.txt\nb.txt".to_string(),
                    is_error: false,
                }],
            ))
            .unwrap();
        session
            .append_message(&Message::assistant("Two files."))
            .unwrap();
        (store, session.id().to_string())
    }

    #[test]
    fn openai_export_has_chat_messages_and_tool_calls() {
        let dir = TempDir::new("openai-export");
        let (store, id) = seed_store(&dir);
        let exported = store.export_openai(&id).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(value["model"], "claude-sonnet-4");
        let messages = value["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 5);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[1]["content"], "List files");
        assert_eq!(messages[2]["tool_calls"][0]["id"], "call_1");
        assert_eq!(messages[2]["tool_calls"][0]["type"], "function");
        assert_eq!(messages[2]["tool_calls"][0]["function"]["name"], "shell");
        let arguments: Value = serde_json::from_str(
            messages[2]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(arguments["command"], "ls");
        assert_eq!(messages[3]["role"], "tool");
        assert_eq!(messages[3]["tool_call_id"], "call_1");
        assert_eq!(messages[4]["content"], "Two files.");
    }

    #[test]
    fn anthropic_export_uses_content_blocks_and_system_prompt() {
        let dir = TempDir::new("anthropic-export");
        let (store, id) = seed_store(&dir);
        let exported = store.export_anthropic(&id).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(value["system"], "You are helpful.");
        assert_eq!(value["max_tokens"], 4096);
        let messages = value["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"][0]["text"], "List files");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[1]["content"][1]["type"], "tool_use");
        assert_eq!(messages[1]["content"][1]["name"], "shell");
        assert_eq!(messages[2]["role"], "user");
        assert_eq!(messages[2]["content"][0]["type"], "tool_result");
        assert_eq!(messages[2]["content"][0]["tool_use_id"], "call_1");
        assert_eq!(messages[3]["role"], "assistant");
        assert_eq!(messages[3]["content"][0]["text"], "Two files.");
    }

    #[test]
    fn openai_export_keeps_path_image_attachments() {
        let dir = TempDir::new("openai-image-path");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "gpt-5").unwrap();
        session
            .append_message(&Message::new(
                Role::User,
                vec![Content::Image(tipple_provider::image::ImageContent {
                    media_type: "image/png".to_string(),
                    source: tipple_provider::image::ImageSource::Path {
                        path: "/tmp/shot.png".to_string(),
                    },
                    hash: None,
                    size_bytes: None,
                })],
            ))
            .unwrap();
        let exported = store.export_openai(session.id()).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        let messages = value["messages"].as_array().unwrap();
        assert_eq!(
            messages.len(),
            1,
            "a message with only a path image must not be dropped"
        );
        assert_eq!(messages[0]["content"], "[image: /tmp/shot.png]");
    }

    #[test]
    fn openai_import_round_trips_and_detects_format() {
        let dir = TempDir::new("openai-import");
        let (store, id) = seed_store(&dir);
        let exported = store.export_openai(&id).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(detect_format(&value), ImportFormat::OpenAi);
        let imported = store.import_messages(&exported, "auto").unwrap();
        let state = store.load(imported.id()).unwrap();
        assert_eq!(state.messages.len(), 5);
        assert_eq!(state.messages[0].role, Role::System);
        assert_eq!(state.messages[2].role, Role::Assistant);
        assert!(matches!(
            &state.messages[2].content[1],
            Content::ToolUse { id, name, input }
                if id == "call_1" && name == "shell" && input["command"] == "ls"
        ));
        assert!(matches!(
            &state.messages[3].content[0],
            Content::ToolResult { tool_use_id, content, is_error }
                if tool_use_id == "call_1" && content == "a.txt\nb.txt" && !is_error
        ));
    }

    #[test]
    fn anthropic_import_round_trips_and_detects_format() {
        let dir = TempDir::new("anthropic-import");
        let (store, id) = seed_store(&dir);
        let exported = store.export_anthropic(&id).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(detect_format(&value), ImportFormat::Anthropic);
        let imported = store.import_messages(&exported, "auto").unwrap();
        assert_eq!(imported.meta().model, "claude-sonnet-4");
        let state = store.load(imported.id()).unwrap();
        assert_eq!(state.messages.len(), 5);
        assert_eq!(state.messages[0].role, Role::System);
        assert_eq!(state.messages[1].role, Role::User);
        assert!(matches!(
            &state.messages[2].content[1],
            Content::ToolUse { id, name, .. } if id == "call_1" && name == "shell"
        ));
        assert_eq!(state.messages[3].role, Role::Tool);
        assert!(matches!(
            &state.messages[3].content[0],
            Content::ToolResult { tool_use_id, .. } if tool_use_id == "call_1"
        ));
    }

    #[test]
    fn import_message_formats_handles_bare_arrays_and_errors() {
        let dir = TempDir::new("bare");
        let store = SessionStore::new(&dir.path);
        let contents =
            r#"[{"role":"user","content":"Hello"},{"role":"assistant","content":"Hi there"}]"#;
        let session = store.import_messages(contents, "openai").unwrap();
        let state = store.load(session.id()).unwrap();
        assert_eq!(state.messages.len(), 2);
        assert!(state
            .messages
            .iter()
            .all(|message| message.role != Role::System));
        let error = store.import_messages("{}", "auto").unwrap_err();
        assert!(error.to_string().contains("messages"));
        let error = store.import_messages(contents, "unknown").unwrap_err();
        assert!(error.to_string().contains("unknown message format"));
        let error = store
            .import_messages(r#"{"messages":[]}"#, "openai")
            .unwrap_err();
        assert!(error.to_string().contains("no messages"));
    }

    #[test]
    fn openai_round_trip_keeps_error_flag_for_prefixed_tool_output() {
        let dir = TempDir::new("error-prefix");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "claude-sonnet-4").unwrap();
        session.append_message(&Message::user("run it")).unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![
                    Content::tool_use("call_1", "shell", json!({"command": "grep missing"})),
                    Content::tool_use("call_2", "shell", json!({"command": "grep boom"})),
                ],
            ))
            .unwrap();
        session
            .append_message(&Message::new(
                Role::Tool,
                vec![
                    Content::ToolResult {
                        tool_use_id: "call_1".to_string(),
                        content: "error:permission denied".to_string(),
                        is_error: true,
                    },
                    Content::ToolResult {
                        tool_use_id: "call_2".to_string(),
                        content: "error: boom".to_string(),
                        is_error: true,
                    },
                ],
            ))
            .unwrap();
        let exported = store.export_openai(session.id()).unwrap();
        let imported = store.import_messages(&exported, "openai").unwrap();
        let state = store.load(imported.id()).unwrap();
        assert!(
            matches!(
                &state.messages[2].content[0],
                Content::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } if tool_use_id == "call_1" && content == "error:permission denied" && *is_error
            ),
            "{:?}",
            state.messages[2]
        );
        assert!(
            matches!(
                &state.messages[3].content[0],
                Content::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } if tool_use_id == "call_2" && content == "error: boom" && *is_error
            ),
            "{:?}",
            state.messages[3]
        );
    }

    #[test]
    fn anthropic_export_keeps_thinking_signatures() {
        let dir = TempDir::new("thinking-signature");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "claude-sonnet-4").unwrap();
        session
            .append_message(&Message::user("Think about it"))
            .unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![
                    Content::Thinking {
                        thinking: "weighing options".to_string(),
                        signature: Some("sig-abc123".to_string()),
                    },
                    Content::text("Done."),
                ],
            ))
            .unwrap();
        let exported = store.export_anthropic(session.id()).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        let thinking = &value["messages"][1]["content"][0];
        assert_eq!(thinking["type"], "thinking");
        assert_eq!(thinking["thinking"], "weighing options");
        assert_eq!(thinking["signature"], "sig-abc123");

        let imported = store.import_messages(&exported, "anthropic").unwrap();
        let state = store.load(imported.id()).unwrap();
        let blocks = &state.messages[1].content;
        assert!(
            matches!(
                &blocks[0],
                Content::Thinking { thinking, signature }
                    if thinking == "weighing options"
                        && signature.as_deref() == Some("sig-abc123")
            ),
            "{blocks:?}"
        );
    }

    #[test]
    fn auto_import_keeps_the_exported_cwd_model_and_title() {
        let dir = TempDir::new("native-auto-import");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "claude-sonnet-4").unwrap();
        session
            .append_message(&Message::user("List files"))
            .unwrap();
        session.set_title("Demo session").unwrap();
        let id = session.id().to_string();
        let exported = store.export_json(&id).unwrap();
        let target = TempDir::new("native-auto-import-target");
        let other = SessionStore::new(&target.path);
        let imported = other.import_auto(&exported).unwrap();
        let state = other.load(imported.id()).unwrap();
        assert_eq!(state.cwd, "/workspace/demo");
        assert_eq!(state.model, "claude-sonnet-4");
        assert_eq!(state.title.as_deref(), Some("Demo session"));
        assert_eq!(state.messages.len(), 1);
    }

    #[test]
    fn anthropic_round_trip_keeps_user_images() {
        use tipple_provider::image::{ImageContent, ImageSource};
        let dir = TempDir::new("anthropic-image");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "claude-sonnet-4").unwrap();
        session
            .append_message(&Message::new(
                Role::User,
                vec![
                    Content::text("what is this"),
                    Content::Image(ImageContent {
                        media_type: "image/png".to_string(),
                        source: ImageSource::Base64 {
                            data: "aGVsbG8=".to_string(),
                        },
                        hash: None,
                        size_bytes: None,
                    }),
                ],
            ))
            .unwrap();
        let exported = store.export_anthropic(session.id()).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(value["messages"][0]["content"][1]["type"], "image");
        let imported = store.import_messages(&exported, "anthropic").unwrap();
        let state = store.load(imported.id()).unwrap();
        let blocks = &state.messages[0].content;
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        match &blocks[1] {
            Content::Image(image) => {
                assert_eq!(image.media_type, "image/png");
                assert!(
                    matches!(&image.source, ImageSource::Base64 { data } if data == "aGVsbG8="),
                    "{image:?}"
                );
            }
            other => panic!("unexpected block: {other:?}"),
        }
    }

    #[test]
    fn openai_round_trip_keeps_user_images() {
        use tipple_provider::image::{ImageContent, ImageSource};
        let dir = TempDir::new("openai-image");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "claude-sonnet-4").unwrap();
        session
            .append_message(&Message::new(
                Role::User,
                vec![
                    Content::text("what is this"),
                    Content::Image(ImageContent {
                        media_type: "image/png".to_string(),
                        source: ImageSource::Base64 {
                            data: "aGVsbG8=".to_string(),
                        },
                        hash: None,
                        size_bytes: None,
                    }),
                ],
            ))
            .unwrap();
        let exported = store.export_openai(session.id()).unwrap();
        let value: Value = serde_json::from_str(&exported).unwrap();
        let part = &value["messages"][0]["content"][1];
        assert_eq!(part["type"], "image_url");
        assert_eq!(part["image_url"]["url"], "data:image/png;base64,aGVsbG8=");
        let imported = store.import_messages(&exported, "openai").unwrap();
        let state = store.load(imported.id()).unwrap();
        let blocks = &state.messages[0].content;
        assert_eq!(blocks.len(), 2, "{blocks:?}");
        match &blocks[1] {
            Content::Image(image) => {
                assert_eq!(image.media_type, "image/png");
                assert!(
                    matches!(&image.source, ImageSource::Base64 { data } if data == "aGVsbG8="),
                    "{image:?}"
                );
            }
            other => panic!("unexpected block: {other:?}"),
        }
        let remote = store
            .import_messages(
                r#"{"messages":[{"role":"user","content":[{"type":"image_url","image_url":{"url":"https://example.com/a.png"}}]}]}"#,
                "openai",
            )
            .unwrap();
        let state = store.load(remote.id()).unwrap();
        assert_eq!(state.messages[0].text(), "[image]");
    }
}
