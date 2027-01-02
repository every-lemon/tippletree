use crate::canvas::Color;
use tipple_session::SessionState;

use crate::state::{Message, Part, Role, ToolCall, ToolStatus, TuiState};
use crate::theme::Theme;

pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn css_color(color: Color) -> String {
    match color {
        Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        Color::Indexed(0) => "#000000".to_string(),
        Color::Indexed(7) => "#cccccc".to_string(),
        Color::Indexed(8) => "#555555".to_string(),
        Color::Indexed(1) => "#ff5555".to_string(),
        Color::Indexed(9) => "#ff8888".to_string(),
        Color::Indexed(2) => "#50fa7b".to_string(),
        Color::Indexed(10) => "#88ff99".to_string(),
        Color::Indexed(3) => "#f1fa8c".to_string(),
        Color::Indexed(11) => "#ffff99".to_string(),
        Color::Indexed(4) => "#6272a4".to_string(),
        Color::Indexed(12) => "#88aaff".to_string(),
        Color::Indexed(5) => "#ff79c6".to_string(),
        Color::Indexed(13) => "#ff99dd".to_string(),
        Color::Indexed(6) => "#8be9fd".to_string(),
        Color::Indexed(14) => "#99ffff".to_string(),
        Color::Indexed(15) => "#ffffff".to_string(),
        Color::Default | Color::Indexed(_) => "#cccccc".to_string(),
    }
}

fn style_sheet(theme: &Theme) -> String {
    format!(
        "html,body{{margin:0;padding:0;background:{bg};color:{fg};font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;}}\
body{{max-width:980px;margin:0 auto;padding:28px 20px 48px;}}\
header{{border-bottom:1px solid {muted};padding-bottom:14px;margin-bottom:24px;}}\
header h1{{margin:0 0 6px;color:{accent};font-size:1.45rem;letter-spacing:0.02em;}}\
.meta{{color:{muted};font-size:0.85rem;display:flex;gap:16px;flex-wrap:wrap;}}\
.message{{margin:0 0 18px;padding:14px 16px;border-radius:10px;background:{code_bg};border-left:4px solid {muted};}}\
.message.user{{border-left-color:{user};}}\
.message.assistant{{border-left-color:{accent};}}\
.message.tool{{border-left-color:{tool};}}\
.message.system{{border-left-color:{muted};}}\
.role{{font-weight:700;font-size:0.78rem;letter-spacing:0.08em;text-transform:uppercase;margin-bottom:8px;}}\
.message.user .role{{color:{user};}}\
.message.assistant .role{{color:{accent};}}\
.message.tool .role{{color:{tool};}}\
.message.system .role{{color:{muted};}}\
.text p{{margin:0 0 10px;line-height:1.55;white-space:pre-wrap;word-break:break-word;}}\
.text p:last-child{{margin-bottom:0;}}\
code{{font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;}}\
.inline-code{{background:{background};color:{code_fg};padding:1px 4px;border-radius:4px;}}\
pre.code{{background:{background};color:{code_fg};padding:12px 14px;border-radius:8px;overflow-x:auto;line-height:1.45;}}\
pre.code code{{white-space:pre;}}\
.kw{{color:{accent};font-weight:600;}}\
.str{{color:{success};}}\
.num{{color:{warning};}}\
.com{{color:{muted};font-style:italic;}}\
details.reasoning{{margin:8px 0;padding:8px 10px;border-radius:8px;background:{background};color:{muted};}}\
details.reasoning summary{{cursor:pointer;color:{muted};font-style:italic;}}\
.reasoning-body{{white-space:pre-wrap;margin-top:6px;line-height:1.5;}}\
.tool-card{{margin:8px 0;padding:8px 10px;border-radius:8px;background:{background};border:1px solid {muted};}}\
.tool-card summary{{cursor:pointer;}}\
.tool-name{{color:{tool};font-weight:700;}}\
.tool-status{{font-size:0.78rem;padding:1px 6px;border-radius:999px;margin-left:8px;}}\
.tool-status.ok{{background:{success};color:{selected_fg};}}\
.tool-status.err{{background:{error};color:{selected_fg};}}\
.tool-status.run{{background:{warning};color:{selected_fg};}}\
.tool-summary{{color:{muted};}}\
.tool-output{{white-space:pre-wrap;margin:8px 0 0;color:{fg};font-size:0.9rem;}}\
.subagent{{margin:8px 0;padding:8px 10px;border-radius:8px;background:{background};color:{muted};}}\
footer{{margin-top:28px;padding-top:14px;border-top:1px solid {muted};color:{muted};font-size:0.85rem;display:flex;gap:18px;flex-wrap:wrap;}}\
footer strong{{color:{fg};}}\
",
        bg = css_color(theme.background),
        background = css_color(theme.background),
        fg = css_color(theme.foreground),
        accent = css_color(theme.accent),
        muted = css_color(theme.muted),
        user = css_color(theme.user),
        tool = css_color(theme.tool),
        success = css_color(theme.success),
        error = css_color(theme.error),
        warning = css_color(theme.warning),
        code_bg = css_color(theme.code_bg),
        code_fg = css_color(theme.code_fg),
        selected_fg = css_color(theme.selected_fg),
    )
}

const KEYWORDS: [&str; 40] = [
    "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "use", "mod", "if", "else",
    "match", "for", "while", "loop", "return", "break", "continue", "const", "static", "type",
    "async", "await", "move", "where", "self", "Self", "true", "false", "def", "class", "import",
    "from", "try", "except", "with", "yield", "None", "True",
];

pub fn highlight_code(code: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = code.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '"' || ch == '\'' {
            let quote = ch;
            let start = index;
            index += 1;
            while index < chars.len() {
                if chars[index] == '\\' {
                    index += 2;
                    continue;
                }
                if chars[index] == quote {
                    index += 1;
                    break;
                }
                index += 1;
            }
            let segment: String = chars[start..index.min(chars.len())].iter().collect();
            out.push_str(&format!(
                "<span class=\"str\">{}</span>",
                escape_html(&segment)
            ));
            continue;
        }
        if ch == '/' && index + 1 < chars.len() && chars[index + 1] == '/' {
            let start = index;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            let segment: String = chars[start..index].iter().collect();
            out.push_str(&format!(
                "<span class=\"com\">{}</span>",
                escape_html(&segment)
            ));
            continue;
        }
        if ch == '#' && (index == 0 || chars[index - 1] == '\n') {
            let start = index;
            while index < chars.len() && chars[index] != '\n' {
                index += 1;
            }
            let segment: String = chars[start..index].iter().collect();
            out.push_str(&format!(
                "<span class=\"com\">{}</span>",
                escape_html(&segment)
            ));
            continue;
        }
        if ch.is_ascii_digit() {
            let start = index;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric()
                    || chars[index] == '.'
                    || chars[index] == '_')
            {
                index += 1;
            }
            let segment: String = chars[start..index].iter().collect();
            out.push_str(&format!(
                "<span class=\"num\">{}</span>",
                escape_html(&segment)
            ));
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = index;
            while index < chars.len()
                && (chars[index].is_ascii_alphanumeric() || chars[index] == '_')
            {
                index += 1;
            }
            let segment: String = chars[start..index].iter().collect();
            if KEYWORDS.contains(&segment.as_str()) {
                out.push_str(&format!(
                    "<span class=\"kw\">{}</span>",
                    escape_html(&segment)
                ));
            } else {
                out.push_str(&escape_html(&segment));
            }
            continue;
        }
        out.push_str(&escape_html(&ch.to_string()));
        index += 1;
    }
    out
}

fn inline_markdown(escaped_line: &str) -> String {
    let mut out = String::new();
    for (index, segment) in escaped_line.split('`').enumerate() {
        if index % 2 == 1 {
            out.push_str(&format!("<code class=\"inline-code\">{segment}</code>"));
        } else {
            out.push_str(segment);
        }
    }
    out
}

pub fn render_markdown_html(text: &str) -> String {
    let mut out = String::from("<div class=\"text\">");
    let mut paragraph: Vec<String> = Vec::new();
    let mut code_lines: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in text.lines() {
        if let Some(rest) = line.trim_start().strip_prefix("```") {
            if in_code {
                let code = code_lines.join("\n");
                out.push_str(&format!(
                    "<pre class=\"code\" data-lang=\"{}\"><code>{}</code></pre>",
                    escape_html(rest.trim()),
                    highlight_code(&code)
                ));
                code_lines.clear();
                in_code = false;
            } else {
                if !paragraph.is_empty() {
                    out.push_str(&format!(
                        "<p>{}</p>",
                        paragraph
                            .iter()
                            .map(|line| inline_markdown(&escape_html(line)))
                            .collect::<Vec<_>>()
                            .join("\n")
                    ));
                    paragraph.clear();
                }
                in_code = true;
            }
            continue;
        }
        if in_code {
            code_lines.push(line.to_string());
        } else {
            paragraph.push(line.to_string());
        }
    }
    if in_code {
        let code = code_lines.join("\n");
        out.push_str(&format!(
            "<pre class=\"code\"><code>{}</code></pre>",
            highlight_code(&code)
        ));
    }
    if !paragraph.is_empty() {
        out.push_str(&format!(
            "<p>{}</p>",
            paragraph
                .iter()
                .map(|line| inline_markdown(&escape_html(line)))
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    out.push_str("</div>");
    out
}

fn reasoning_html(text: &str) -> String {
    format!(
        "<details class=\"reasoning\"><summary>Reasoning ({} chars)</summary><div class=\"reasoning-body\">{}</div></details>",
        text.chars().count(),
        escape_html(text)
    )
}

fn tool_html(name: &str, summary: &str, status: &str, output: &str) -> String {
    let (class, label) = match status {
        "ok" => ("ok", "completed"),
        "err" => ("err", "failed"),
        "call" => ("call", "call"),
        _ => ("run", "running"),
    };
    format!(
        "<details class=\"tool-card\"><summary><span class=\"tool-name\">{}</span><span class=\"tool-status {class}\">{label}</span> <span class=\"tool-summary\">{}</span></summary><pre class=\"tool-output\">{}</pre></details>",
        escape_html(name),
        escape_html(summary),
        escape_html(output)
    )
}

fn tool_status(status: ToolStatus) -> &'static str {
    match status {
        ToolStatus::Done => "ok",
        ToolStatus::Failed => "err",
        ToolStatus::Running | ToolStatus::Pending => "run",
    }
}

fn role_class(role: Role) -> &'static str {
    match role {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
        Role::System => "system",
        Role::Divider => "system",
    }
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::User => "You",
        Role::Assistant => "Assistant",
        Role::Tool => "Tool",
        Role::System => "System",
        Role::Divider => "Divider",
    }
}

fn message_html(message: &Message) -> String {
    let mut body = String::new();
    for part in &message.parts {
        match part {
            Part::Text(text) => body.push_str(&render_markdown_html(text)),
            Part::Reasoning(text) => body.push_str(&reasoning_html(text)),
            Part::Tool(call) => {
                let ToolCall {
                    name,
                    summary,
                    status,
                    output,
                    ..
                } = call;
                body.push_str(&tool_html(name, summary, tool_status(*status), output));
            }
            Part::Subagent(subagent) => body.push_str(&format!(
                "<details class=\"subagent\"><summary>Subagent {}</summary><pre class=\"tool-output\">{}</pre></details>",
                escape_html(&subagent.id),
                escape_html(&subagent.text)
            )),
        }
    }
    format!(
        "<article class=\"message {}\"><div class=\"role\">{}</div>{}</article>",
        role_class(message.role),
        role_label(message.role),
        body
    )
}

fn page_shell(theme: &Theme, title: &str, meta: &str, body: &str, footer: &str) -> String {
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>Tipple — {}</title>\n<style>{}</style>\n</head>\n<body>\n<header><h1>Tipple</h1><div class=\"meta\">{}</div></header>\n<main>\n{}\n</main>\n<footer>{}</footer>\n</body>\n</html>\n",
        escape_html(title),
        style_sheet(theme),
        meta,
        body,
        footer
    )
}

fn usage_footer(input: u64, output: u64, cost_usd: f64) -> String {
    format!(
        "<span><strong>Tokens</strong> {} in / {} out</span><span><strong>Cost</strong> ${:.4}</span>",
        input, output, cost_usd
    )
}

pub fn render_transcript_html(state: &TuiState, theme: &Theme) -> String {
    let title = state
        .session_title()
        .unwrap_or_else(|| "Transcript".to_string());
    let meta = format!(
        "<span>session {}</span><span>{}/{}</span><span>{}</span>",
        escape_html(if state.session_id.is_empty() {
            "new"
        } else {
            &state.session_id
        }),
        escape_html(&state.provider),
        escape_html(&state.model),
        escape_html(&state.cwd)
    );
    let body: String = state
        .messages
        .iter()
        .map(message_html)
        .collect::<Vec<_>>()
        .join("\n");
    let footer = usage_footer(
        state.input_tokens,
        state.output_tokens,
        state.cost_micros as f64 / 1_000_000.0,
    );
    page_shell(theme, &title, &meta, &body, &footer)
}

pub fn render_session_html(state: &SessionState, theme: &Theme) -> String {
    let title = state
        .title
        .clone()
        .unwrap_or_else(|| format!("Session {}", state.id));
    let meta = format!(
        "<span>session {}</span><span>model {}</span><span>cwd {}</span>",
        escape_html(&state.id),
        escape_html(&state.model),
        escape_html(&state.cwd)
    );
    let mut tool_names: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for message in &state.messages {
        for block in &message.content {
            if let tipple_provider::Content::ToolUse { id, name, .. } = block {
                tool_names.insert(id.as_str(), name.as_str());
            }
        }
    }
    let mut body = String::new();
    for message in &state.messages {
        let mut inner = String::new();
        let role = match message.role {
            tipple_provider::Role::User => Role::User,
            tipple_provider::Role::Assistant => Role::Assistant,
            tipple_provider::Role::System => Role::System,
            tipple_provider::Role::Tool => Role::Tool,
        };
        for block in &message.content {
            match block {
                tipple_provider::Content::Text { text } => {
                    inner.push_str(&render_markdown_html(text));
                }
                tipple_provider::Content::Thinking { thinking, .. } => {
                    inner.push_str(&reasoning_html(thinking));
                }
                tipple_provider::Content::ToolUse { name, input, .. } => {
                    inner.push_str(&tool_html(name, "", "call", &input.to_string()));
                }
                tipple_provider::Content::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let name = tool_names
                        .get(tool_use_id.as_str())
                        .copied()
                        .unwrap_or("tool result");
                    inner.push_str(&tool_html(
                        name,
                        "",
                        if *is_error { "err" } else { "ok" },
                        content,
                    ));
                }
                tipple_provider::Content::Image(image) => {
                    inner.push_str(&format!(
                        "<div class=\"subagent\">Image attachment ({})</div>",
                        escape_html(&image.media_type)
                    ));
                }
            }
        }
        body.push_str(&format!(
            "<article class=\"message {}\"><div class=\"role\">{}</div>{}</article>\n",
            role_class(role),
            role_label(role),
            inner
        ));
    }
    let footer = usage_footer(
        state.usage.input_tokens as u64,
        state.usage.output_tokens as u64,
        state.cost_usd.unwrap_or(0.0),
    );
    page_shell(theme, &title, &meta, &body, &footer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{now_millis, ToolCall};
    use crate::theme::theme_by_name;

    #[test]
    fn escapes_all_message_and_tool_text() {
        let mut state = TuiState::new();
        state.theme = theme_by_name("dark");
        state.session_id = "sess1".to_string();
        state.messages.push(Message::new(
            Role::User,
            "hello <script>alert(\"x\")</script> & friends",
        ));
        state.messages.push(Message::new(
            Role::Assistant,
            "answer <b>bold</b> `a<b>`\n```rust\nfn main() { let s = \"<tag>\"; }\n```",
        ));
        state.messages.push(Message {
            role: Role::Tool,
            parts: vec![Part::Tool(ToolCall {
                name: "shell".to_string(),
                summary: "echo \"<x>\"".to_string(),
                status: ToolStatus::Done,
                output: "<pre>injected</pre> & done".to_string(),
                expanded: false,
                started_ms: 0,
                checkpoint_id: None,
            })],
            streaming: false,
            timestamp: now_millis(),
        });
        let html = render_transcript_html(&state, &state.theme);
        assert!(!html.contains("<script>alert"));
        assert!(html.contains("&lt;script&gt;alert"));
        assert!(!html.contains("<b>bold</b>"));
        assert!(html.contains("&lt;b&gt;bold&lt;/b&gt;"));
        assert!(!html.contains("<tag>"));
        assert!(html.contains("&lt;tag&gt;"));
        assert!(!html.contains("<pre>injected</pre>"));
        assert!(html.contains("&lt;pre&gt;injected&lt;/pre&gt;"));
        assert!(html.contains("&amp; friends"));
    }

    #[test]
    fn renders_structure_theme_colours_and_no_external_assets() {
        let mut state = TuiState::new();
        let theme = theme_by_name("forest");
        state.theme = theme;
        state.session_id = "sess2".to_string();
        state.messages.push(Message::new(Role::User, "question"));
        state.messages.push(Message {
            role: Role::Assistant,
            parts: vec![
                Part::Reasoning("thinking <carefully>".to_string()),
                Part::Text("```rust\nfn demo() { let x = 1; }\n```".to_string()),
                Part::Tool(ToolCall {
                    name: "read".to_string(),
                    summary: "src/lib.rs".to_string(),
                    status: ToolStatus::Done,
                    output: "content".to_string(),
                    expanded: false,
                    started_ms: 0,
                    checkpoint_id: None,
                }),
            ],
            streaming: false,
            timestamp: now_millis(),
        });
        state.input_tokens = 120;
        state.output_tokens = 30;
        state.cost_micros = 1250;
        let html = render_transcript_html(&state, &state.theme);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<header><h1>Tipple</h1>"));
        assert!(html.contains("<details class=\"reasoning\">"));
        assert!(html.contains("tool-card"));
        assert!(html.contains("tool-status ok"));
        assert!(html.contains("pre class=\"code\""));
        assert!(html.contains("class=\"kw\""));
        assert!(html.contains("class=\"num\""));
        assert!(html.contains("Tokens</strong> 120 in / 30 out"));
        assert!(html.contains("$0.0013"));
        let accent = css_color(theme.accent);
        let background = css_color(theme.background);
        assert!(html.contains(&accent));
        assert!(html.contains(&background));
        assert!(!html.contains("http://"));
        assert!(!html.contains("https://"));
        assert!(!html.contains("@import"));
        assert!(!html.contains("url("));
        assert!(!html.contains("<script"));
        assert!(!html.contains("<link"));
    }

    #[test]
    fn renders_session_state_messages() {
        use tipple_provider::{
            Content, Message as ProviderMessage, Role as ProviderRole, TokenUsage,
        };
        let theme = theme_by_name("dark");
        let state = SessionState {
            schema_version: tipple_session::SESSION_SCHEMA_VERSION,
            id: "abc".to_string(),
            created_at: 1,
            updated_at: 2,
            cwd: "/repo".to_string(),
            model: "model-x".to_string(),
            parent_id: None,
            origin_id: None,
            label: None,
            title: Some("Fix <bug>".to_string()),
            agent_mode: Some("general".to_string()),
            tags: Vec::new(),
            pinned: false,
            folder: None,
            bookmarks: Vec::new(),
            messages: vec![
                ProviderMessage::user("run <cmd>"),
                ProviderMessage::new(
                    ProviderRole::Assistant,
                    vec![
                        Content::text("Checking"),
                        Content::thinking("why"),
                        Content::tool_use("c1", "shell", serde_json::json!({"command": "ls <x>"})),
                    ],
                ),
                ProviderMessage::new(
                    ProviderRole::Tool,
                    vec![Content::tool_result("c1", "output <err>", false)],
                ),
            ],
            todos: Vec::new(),
            usage: TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
            },
            cost_usd: Some(0.0005),
        };
        let html = render_session_html(&state, &theme);
        assert!(html.contains("<header><h1>Tipple</h1>"));
        assert!(html.contains("Fix &lt;bug&gt;"));
        assert!(html.contains("run &lt;cmd&gt;"));
        assert!(html.contains("output &lt;err&gt;"));
        assert!(html.contains("ls &lt;x&gt;"));
        assert!(html.contains("details class=\"reasoning\""));
        assert!(html.contains("Tokens</strong> 10 in / 5 out"));
        assert!(html.contains("$0.0005"));
        assert!(!html.contains("http://"));
    }

    #[test]
    fn session_html_labels_tool_results_with_the_tool_name() {
        use tipple_provider::{
            Content, Message as ProviderMessage, Role as ProviderRole, TokenUsage,
        };
        let theme = theme_by_name("dark");
        let state = SessionState {
            schema_version: tipple_session::SESSION_SCHEMA_VERSION,
            id: "abc".to_string(),
            created_at: 1,
            updated_at: 2,
            cwd: "/repo".to_string(),
            model: "model-x".to_string(),
            parent_id: None,
            origin_id: None,
            label: None,
            title: None,
            agent_mode: None,
            tags: Vec::new(),
            pinned: false,
            folder: None,
            bookmarks: Vec::new(),
            messages: vec![
                ProviderMessage::new(
                    ProviderRole::Assistant,
                    vec![Content::tool_use(
                        "c9",
                        "apply_patch",
                        serde_json::json!({"path": "a.rs"}),
                    )],
                ),
                ProviderMessage::new(
                    ProviderRole::Tool,
                    vec![Content::tool_result("c9", "patched", true)],
                ),
            ],
            todos: Vec::new(),
            usage: TokenUsage {
                input_tokens: 0,
                output_tokens: 0,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
            },
            cost_usd: None,
        };
        let html = render_session_html(&state, &theme);
        assert!(html.contains("tool-status call\">call</span>"));
        assert!(html.contains(
            "tool-name\">apply_patch</span><span class=\"tool-status err\">failed</span>"
        ));
        assert!(html.contains("{&quot;path&quot;:&quot;a.rs&quot;}"));
        assert!(html.contains("patched"));
    }
}
