use std::time::Duration;

use tipple_config::Config;

pub const OLLAMA_DEFAULT_URL: &str = "http://localhost:11434";
pub const LLAMACPP_DEFAULT_URL: &str = "http://localhost:8080";
pub const OLLAMA_DEFAULT_PORT: u16 = 11434;
pub const LLAMACPP_DEFAULT_PORT: u16 = 8080;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalRuntime {
    Ollama,
    LlamaCpp,
}

impl LocalRuntime {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "ollama" => Some(Self::Ollama),
            "llamacpp" | "llama-cpp" | "llama.cpp" | "llama-server" | "llama" => {
                Some(Self::LlamaCpp)
            }
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::LlamaCpp => "llamacpp",
        }
    }

    pub fn provider_name(self) -> &'static str {
        self.as_str()
    }

    pub fn default_root_url(self) -> &'static str {
        match self {
            Self::Ollama => OLLAMA_DEFAULT_URL,
            Self::LlamaCpp => LLAMACPP_DEFAULT_URL,
        }
    }

    pub fn default_port(self) -> u16 {
        match self {
            Self::Ollama => OLLAMA_DEFAULT_PORT,
            Self::LlamaCpp => LLAMACPP_DEFAULT_PORT,
        }
    }

    pub fn default_binary(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::LlamaCpp => "llama-server",
        }
    }
}

pub fn supports_gpu_layers(runtime: LocalRuntime) -> bool {
    matches!(runtime, LocalRuntime::LlamaCpp)
}

pub fn resolve_runtime(config: &Config) -> LocalRuntime {
    let configured = config.local.runtime.trim();
    if let Some(runtime) = LocalRuntime::parse(configured) {
        return runtime;
    }
    if config.local.model_path.is_some() {
        return LocalRuntime::LlamaCpp;
    }
    if let Some(url) = config.local.base_url.as_deref() {
        if url.contains(&format!(":{}", LLAMACPP_DEFAULT_PORT)) {
            return LocalRuntime::LlamaCpp;
        }
    }
    if config.providers.contains_key("llamacpp") && !config.providers.contains_key("ollama") {
        return LocalRuntime::LlamaCpp;
    }
    LocalRuntime::Ollama
}

pub fn local_root_url(config: &Config, runtime: LocalRuntime) -> String {
    let configured = config
        .local
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| {
            config
                .providers
                .get(runtime.provider_name())
                .and_then(|entry| entry.base_url.clone())
                .filter(|value| !value.trim().is_empty())
        });
    match configured {
        Some(url) => root_of(&url),
        None => runtime.default_root_url().to_string(),
    }
}

pub fn local_provider_base_url(config: &Config, runtime: LocalRuntime) -> String {
    format!("{}/v1", local_root_url(config, runtime))
}

pub fn root_of(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let without_v1 = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
    without_v1.trim_end_matches('/').to_string()
}

pub fn host_port(root: &str, default_port: u16) -> (String, u16) {
    let without_scheme = root.split_once("://").map(|(_, rest)| rest).unwrap_or(root);
    let authority = without_scheme.split('/').next().unwrap_or(without_scheme);
    match authority.rsplit_once(':') {
        Some((host, port)) => match port.parse::<u16>() {
            Ok(port) if !host.is_empty() => (host.to_string(), port),
            _ => (authority.to_string(), default_port),
        },
        None if !authority.is_empty() => (authority.to_string(), default_port),
        None => ("127.0.0.1".to_string(), default_port),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalLaunchPlan {
    pub runtime: LocalRuntime,
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub endpoint: String,
}

impl LocalLaunchPlan {
    pub fn command_line(&self) -> String {
        let mut parts = Vec::new();
        for (key, value) in &self.env {
            parts.push(format!("{key}={value}"));
        }
        parts.push(shell_quote(&self.program));
        parts.extend(self.args.iter().map(|arg| shell_quote(arg)));
        parts.join(" ")
    }
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || "-_./:=+,@".contains(ch))
        && !value.is_empty()
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

pub fn local_launch_plan(config: &Config) -> Result<LocalLaunchPlan, String> {
    let runtime = resolve_runtime(config);
    let root = local_root_url(config, runtime);
    let binary = config
        .local
        .binary
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(runtime.default_binary())
        .to_string();
    match runtime {
        LocalRuntime::LlamaCpp => {
            let model_path = config
                .local
                .model_path
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    "set [local] model_path to the GGUF file llama-server should load".to_string()
                })?;
            let (host, port) = host_port(&root, runtime.default_port());
            let mut args = vec![
                "-m".to_string(),
                model_path.to_string(),
                "--host".to_string(),
                host,
                "--port".to_string(),
                port.to_string(),
            ];
            if let Some(layers) = config.local.gpu_layers {
                args.push("-ngl".to_string());
                args.push(layers.to_string());
            }
            if let Some(ctx) = config.local.ctx_size {
                args.push("--ctx-size".to_string());
                args.push(ctx.to_string());
            }
            if let Some(threads) = config.local.threads {
                args.push("-t".to_string());
                args.push(threads.to_string());
            }
            if config.local.flash_attn {
                args.push("--flash-attn".to_string());
            }
            if let Some(model) = config
                .local
                .model
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                args.push("--alias".to_string());
                args.push(model.to_string());
            }
            args.extend(config.local.extra_args.iter().cloned());
            Ok(LocalLaunchPlan {
                runtime,
                program: binary,
                args,
                env: Vec::new(),
                endpoint: root,
            })
        }
        LocalRuntime::Ollama => {
            let mut args = vec!["serve".to_string()];
            args.extend(config.local.extra_args.iter().cloned());
            Ok(LocalLaunchPlan {
                runtime,
                program: binary,
                args,
                env: vec![("OLLAMA_HOST".to_string(), root.clone())],
                endpoint: root,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalModelInfo {
    pub id: String,
    pub size_bytes: Option<u64>,
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalLoadedModel {
    pub name: String,
    pub size_bytes: u64,
    pub vram_bytes: u64,
    pub context: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServerStatus {
    pub runtime: LocalRuntime,
    pub endpoint: String,
    pub reachable: bool,
    pub version: Option<String>,
    pub models: Vec<LocalModelInfo>,
    pub loaded: Vec<LocalLoadedModel>,
    pub error: Option<String>,
}

fn probe_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

async fn get_json(client: &reqwest::Client, url: &str) -> Result<serde_json::Value, String> {
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|err| err.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{} returned {}", url, response.status().as_u16()));
    }
    response
        .json::<serde_json::Value>()
        .await
        .map_err(|err| err.to_string())
}

pub async fn probe_local(runtime: LocalRuntime, root: &str) -> LocalServerStatus {
    let root = root_of(root);
    let client = probe_client();
    let mut status = LocalServerStatus {
        runtime,
        endpoint: root.clone(),
        reachable: false,
        version: None,
        models: Vec::new(),
        loaded: Vec::new(),
        error: None,
    };
    match runtime {
        LocalRuntime::Ollama => {
            match get_json(&client, &format!("{root}/api/tags")).await {
                Ok(tags) => {
                    status.reachable = true;
                    status.models = parse_ollama_tags(&tags);
                }
                Err(err) => {
                    status.error = Some(err);
                    return status;
                }
            }
            if let Ok(version) = get_json(&client, &format!("{root}/api/version")).await {
                status.version = version
                    .get("version")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
            }
            if let Ok(ps) = get_json(&client, &format!("{root}/api/ps")).await {
                status.loaded = parse_ollama_ps(&ps);
            }
        }
        LocalRuntime::LlamaCpp => match get_json(&client, &format!("{root}/v1/models")).await {
            Ok(models) => {
                status.reachable = true;
                status.models = parse_openai_models(&models);
            }
            Err(err) => {
                status.error = Some(err);
                return status;
            }
        },
    }
    status
}

pub fn discovered_model(status: &LocalServerStatus) -> Option<String> {
    status
        .loaded
        .first()
        .map(|model| model.name.clone())
        .or_else(|| status.models.first().map(|model| model.id.clone()))
}

pub async fn discover_local(config: &Config) -> LocalServerStatus {
    let runtime = resolve_runtime(config);
    let status = probe_local(runtime, &local_root_url(config, runtime)).await;
    if status.reachable {
        return status;
    }
    let configured = config.local.runtime.trim();
    let auto = configured.is_empty() || configured.eq_ignore_ascii_case("auto");
    let custom_base = config
        .local
        .base_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    if !auto || custom_base {
        return status;
    }
    let alternative = match runtime {
        LocalRuntime::Ollama => LocalRuntime::LlamaCpp,
        LocalRuntime::LlamaCpp => LocalRuntime::Ollama,
    };
    let alternative_status = probe_local(alternative, &local_root_url(config, alternative)).await;
    if alternative_status.reachable {
        alternative_status
    } else {
        status
    }
}

fn parse_ollama_tags(payload: &serde_json::Value) -> Vec<LocalModelInfo> {
    let mut models = Vec::new();
    let Some(items) = payload.get("models").and_then(serde_json::Value::as_array) else {
        return models;
    };
    for item in items {
        let Some(name) = item.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let details = item.get("details").and_then(|details| {
            let parameter_size = details
                .get("parameter_size")
                .and_then(serde_json::Value::as_str);
            let quantization = details
                .get("quantization_level")
                .and_then(serde_json::Value::as_str);
            match (parameter_size, quantization) {
                (Some(size), Some(quant)) => Some(format!("{size} {quant}")),
                (Some(size), None) => Some(size.to_string()),
                (None, Some(quant)) => Some(quant.to_string()),
                (None, None) => None,
            }
        });
        models.push(LocalModelInfo {
            id: name.to_string(),
            size_bytes: item.get("size").and_then(serde_json::Value::as_u64),
            details,
        });
    }
    models
}

fn parse_ollama_ps(payload: &serde_json::Value) -> Vec<LocalLoadedModel> {
    let mut loaded = Vec::new();
    let Some(items) = payload.get("models").and_then(serde_json::Value::as_array) else {
        return loaded;
    };
    for item in items {
        let Some(name) = item.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        loaded.push(LocalLoadedModel {
            name: name.to_string(),
            size_bytes: item
                .get("size")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            vram_bytes: item
                .get("size_vram")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0),
            context: item
                .get("context_length")
                .and_then(serde_json::Value::as_u64),
        });
    }
    loaded
}

fn parse_openai_models(payload: &serde_json::Value) -> Vec<LocalModelInfo> {
    let mut models = Vec::new();
    let Some(items) = payload.get("data").and_then(serde_json::Value::as_array) else {
        return models;
    };
    for item in items {
        if let Some(id) = item.get("id").and_then(serde_json::Value::as_str) {
            models.push(LocalModelInfo {
                id: id.to_string(),
                size_bytes: None,
                details: None,
            });
        }
    }
    models
}

pub fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    let value = bytes as f64;
    if value >= KIB * KIB * KIB {
        format!("{:.1} GiB", value / (KIB * KIB * KIB))
    } else if value >= KIB * KIB {
        format!("{:.0} MiB", value / (KIB * KIB))
    } else if value >= KIB {
        format!("{:.0} KiB", value / KIB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_config::{Config, LocalConfig};

    fn llamacpp_config() -> Config {
        Config {
            local: LocalConfig {
                runtime: "llamacpp".to_string(),
                model: Some("qwen-coder".to_string()),
                model_path: Some("/models/qwen.gguf".to_string()),
                gpu_layers: Some(-1),
                ctx_size: Some(16384),
                threads: Some(8),
                flash_attn: true,
                ..LocalConfig::default()
            },
            ..Config::default()
        }
    }

    #[test]
    fn llamacpp_plan_carries_gpu_offload_flags() {
        let plan = local_launch_plan(&llamacpp_config()).expect("plan");
        assert_eq!(plan.runtime, LocalRuntime::LlamaCpp);
        assert_eq!(plan.program, "llama-server");
        let args = plan.args.join(" ");
        assert!(args.contains("-m /models/qwen.gguf"));
        assert!(args.contains("--host localhost"));
        assert!(args.contains("--port 8080"));
        assert!(args.contains("-ngl -1"));
        assert!(args.contains("--ctx-size 16384"));
        assert!(args.contains("-t 8"));
        assert!(args.contains("--flash-attn"));
        assert!(args.contains("--alias qwen-coder"));
    }

    #[test]
    fn llamacpp_plan_requires_model_path() {
        let mut config = llamacpp_config();
        config.local.model_path = None;
        assert!(local_launch_plan(&config).is_err());
    }

    #[test]
    fn ollama_plan_serves_configured_host() {
        let mut config = Config::default();
        config.local.runtime = "ollama".to_string();
        config.local.base_url = Some("http://127.0.0.1:11500/v1".to_string());
        let plan = local_launch_plan(&config).expect("plan");
        assert_eq!(plan.runtime, LocalRuntime::Ollama);
        assert_eq!(plan.program, "ollama");
        assert_eq!(plan.args, vec!["serve".to_string()]);
        assert_eq!(
            plan.env,
            vec![(
                "OLLAMA_HOST".to_string(),
                "http://127.0.0.1:11500".to_string()
            )]
        );
    }

    #[test]
    fn auto_runtime_detects_llamacpp_from_model_path() {
        let mut config = Config::default();
        assert_eq!(resolve_runtime(&config), LocalRuntime::Ollama);
        config.local.model_path = Some("/models/a.gguf".to_string());
        assert_eq!(resolve_runtime(&config), LocalRuntime::LlamaCpp);
    }

    #[test]
    fn local_base_url_feeds_the_provider_endpoint() {
        let config = llamacpp_config();
        assert_eq!(
            local_provider_base_url(&config, LocalRuntime::LlamaCpp),
            "http://localhost:8080/v1"
        );
        let mut custom = llamacpp_config();
        custom.local.base_url = Some("http://gpu-box:9000/v1/".to_string());
        assert_eq!(
            local_provider_base_url(&custom, LocalRuntime::LlamaCpp),
            "http://gpu-box:9000/v1"
        );
    }

    #[test]
    fn host_port_parses_urls_and_defaults() {
        assert_eq!(
            host_port("http://gpu-box:9000", 8080),
            ("gpu-box".to_string(), 9000)
        );
        assert_eq!(
            host_port("http://localhost", 11434),
            ("localhost".to_string(), 11434)
        );
        assert_eq!(
            host_port("localhost", 8080),
            ("localhost".to_string(), 8080)
        );
    }

    #[test]
    fn parses_ollama_tags_and_ps() {
        let tags = serde_json::json!({
            "models": [
                {
                    "name": "qwen2.5-coder:7b",
                    "size": 4_700_000_000u64,
                    "details": {"parameter_size": "7.6B", "quantization_level": "Q4_K_M"}
                }
            ]
        });
        let models = parse_ollama_tags(&tags);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].id, "qwen2.5-coder:7b");
        assert_eq!(models[0].details.as_deref(), Some("7.6B Q4_K_M"));
        let ps = serde_json::json!({
            "models": [{"name": "qwen2.5-coder:7b", "size": 4_700_000_000u64, "size_vram": 3_500_000_000u64}]
        });
        let loaded = parse_ollama_ps(&ps);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].vram_bytes, 3_500_000_000);
    }

    #[test]
    fn discovered_model_prefers_loaded_models() {
        let mut status = LocalServerStatus {
            runtime: LocalRuntime::Ollama,
            endpoint: "http://localhost:11434".to_string(),
            reachable: true,
            version: None,
            models: vec![LocalModelInfo {
                id: "qwen2.5-coder:7b".to_string(),
                size_bytes: None,
                details: None,
            }],
            loaded: Vec::new(),
            error: None,
        };
        assert_eq!(
            discovered_model(&status).as_deref(),
            Some("qwen2.5-coder:7b")
        );
        status.loaded.push(LocalLoadedModel {
            name: "llama3:8b".to_string(),
            size_bytes: 0,
            vram_bytes: 0,
            context: None,
        });
        assert_eq!(discovered_model(&status).as_deref(), Some("llama3:8b"));
        status.loaded.clear();
        status.models.clear();
        assert_eq!(discovered_model(&status), None);
    }

    async fn serve_once(body: &'static str) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock server");
        let addr = listener.local_addr().expect("local addr");
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("accept");
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf).await;
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).await.expect("write");
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn auto_discovers_running_runtime_and_model() {
        let (url, handle) = serve_once(r#"{"data":[{"id":"qwen-coder"}]}"#).await;
        let mut config = Config::default();
        config.local.runtime = "auto".to_string();
        config.providers.insert(
            "ollama".to_string(),
            tipple_config::ProviderConfig {
                base_url: Some("http://127.0.0.1:9".to_string()),
                ..Default::default()
            },
        );
        config.providers.insert(
            "llamacpp".to_string(),
            tipple_config::ProviderConfig {
                base_url: Some(format!("{url}/v1")),
                ..Default::default()
            },
        );
        let status = discover_local(&config).await;
        assert!(status.reachable);
        assert_eq!(status.runtime, LocalRuntime::LlamaCpp);
        assert_eq!(discovered_model(&status).as_deref(), Some("qwen-coder"));
        handle.await.expect("mock server");
    }

    #[tokio::test]
    async fn explicit_runtime_does_not_fall_back() {
        let mut config = Config::default();
        config.local.runtime = "llamacpp".to_string();
        config.providers.insert(
            "llamacpp".to_string(),
            tipple_config::ProviderConfig {
                base_url: Some("http://127.0.0.1:9/v1".to_string()),
                ..Default::default()
            },
        );
        let status = discover_local(&config).await;
        assert!(!status.reachable);
        assert_eq!(status.runtime, LocalRuntime::LlamaCpp);
    }

    #[test]
    fn formats_byte_counts() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(4 * 1024 * 1024), "4 MiB");
        assert_eq!(format_bytes(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }
}
