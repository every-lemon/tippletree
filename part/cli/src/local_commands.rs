use std::process::Stdio;

use tipple_config::Config;
use tipple_provider::local::{
    discover_local, discovered_model, format_bytes, host_port, local_launch_plan, resolve_runtime,
    supports_gpu_layers, LocalRuntime, LocalServerStatus,
};

use crate::{load_config, LocalAction, LocalArgs, Output};

pub async fn local_command(args: LocalArgs) -> Output {
    let action = args.action.unwrap_or(LocalAction::Status { json: false });
    match action {
        LocalAction::Status { json } => match load_config() {
            Ok(config) => status_command(&config, json).await,
            Err(output) => output,
        },
        LocalAction::Launch { dry_run } => match load_config() {
            Ok(config) => launch_command(&config, dry_run),
            Err(output) => output,
        },
        LocalAction::Use => match load_config() {
            Ok(config) => use_command(config).await,
            Err(output) => output,
        },
    }
}

async fn status_command(config: &Config, json: bool) -> Output {
    let status = discover_local(config).await;
    if json {
        let payload = status_json(config, &status);
        let mut out = payload.to_string();
        out.push('\n');
        return Output {
            stdout: out,
            stderr: String::new(),
            code: if status.reachable { 0 } else { 1 },
        };
    }
    let body = format_local_status(config, &status);
    if status.reachable {
        Output::ok(body)
    } else {
        Output {
            stdout: body,
            stderr: String::new(),
            code: 1,
        }
    }
}

fn runtime_label(config: &Config, runtime: LocalRuntime) -> String {
    let configured = config.local.runtime.trim();
    if configured.is_empty() || configured.eq_ignore_ascii_case("auto") {
        format!("{} (auto)", runtime.as_str())
    } else {
        runtime.as_str().to_string()
    }
}

fn status_json(config: &Config, status: &LocalServerStatus) -> serde_json::Value {
    let models: Vec<serde_json::Value> = status
        .models
        .iter()
        .map(|model| {
            serde_json::json!({
                "id": model.id,
                "size_bytes": model.size_bytes,
                "details": model.details,
            })
        })
        .collect();
    let loaded: Vec<serde_json::Value> = status
        .loaded
        .iter()
        .map(|model| {
            serde_json::json!({
                "name": model.name,
                "size_bytes": model.size_bytes,
                "vram_bytes": model.vram_bytes,
            })
        })
        .collect();
    serde_json::json!({
        "runtime": status.runtime.as_str(),
        "runtime_label": runtime_label(config, status.runtime),
        "endpoint": status.endpoint,
        "reachable": status.reachable,
        "version": status.version,
        "model": config.local.model,
        "discovered_model": discovered_model(status),
        "gpu_layers": config.local.gpu_layers,
        "ctx_size": config.local.ctx_size,
        "threads": config.local.threads,
        "flash_attn": config.local.flash_attn,
        "models": models,
        "loaded": loaded,
        "error": status.error,
    })
}

fn gpu_summary(config: &Config, runtime: LocalRuntime) -> String {
    if !supports_gpu_layers(runtime) {
        return "automatic (Ollama picks GPU layers)".to_string();
    }
    let mut parts = Vec::new();
    if let Some(layers) = config.local.gpu_layers {
        parts.push(format!("{layers} gpu layers"));
    }
    if let Some(ctx) = config.local.ctx_size {
        parts.push(format!("ctx {ctx}"));
    }
    if let Some(threads) = config.local.threads {
        parts.push(format!("{threads} threads"));
    }
    if config.local.flash_attn {
        parts.push("flash attention".to_string());
    }
    if parts.is_empty() {
        "server defaults (set [local] gpu_layers to offload)".to_string()
    } else {
        parts.join(", ")
    }
}

pub fn format_local_status(config: &Config, status: &LocalServerStatus) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "runtime: {}\n",
        runtime_label(config, status.runtime)
    ));
    out.push_str(&format!("endpoint: {}\n", status.endpoint));
    if status.reachable {
        match &status.version {
            Some(version) => out.push_str(&format!("reachable: yes (version {version})\n")),
            None => out.push_str("reachable: yes\n"),
        }
    } else {
        let reason = status
            .error
            .clone()
            .unwrap_or_else(|| "no response".to_string());
        out.push_str(&format!("reachable: no ({reason})\n"));
    }
    if let Some(model) = config
        .local
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let state = if !status.reachable {
            String::new()
        } else if status.models.iter().any(|entry| entry.id == model) {
            " (available)".to_string()
        } else {
            " (not on server)".to_string()
        };
        out.push_str(&format!("model: {model}{state}\n"));
    } else if status.reachable {
        if let Some(model) = discovered_model(status) {
            out.push_str(&format!("model: {model} (discovered)\n"));
        }
    }
    out.push_str(&format!(
        "gpu offload: {}\n",
        gpu_summary(config, status.runtime)
    ));
    for model in &status.loaded {
        let context = model
            .context
            .map(|ctx| format!(" ctx {ctx}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "loaded: {} {} ({} vram){}\n",
            model.name,
            format_bytes(model.size_bytes),
            format_bytes(model.vram_bytes),
            context
        ));
    }
    if !status.models.is_empty() {
        let names: Vec<String> = status
            .models
            .iter()
            .map(|model| match (&model.details, model.size_bytes) {
                (Some(details), Some(size)) => {
                    format!("{} ({} {details})", model.id, format_bytes(size))
                }
                (Some(details), None) => format!("{} ({details})", model.id),
                (None, Some(size)) => format!("{} ({})", model.id, format_bytes(size)),
                (None, None) => model.id.clone(),
            })
            .collect();
        out.push_str(&format!("models: {}\n", names.join(", ")));
    }
    out
}

fn launch_command(config: &Config, dry_run: bool) -> Output {
    let plan = match local_launch_plan(config) {
        Ok(plan) => plan,
        Err(error) => return Output::error(format!("tipple local: {error}")),
    };
    if dry_run {
        return Output::ok(format!("{}\n", plan.command_line()));
    }
    let (host, port) = host_port(&plan.endpoint, plan.runtime.default_port());
    let mut command = std::process::Command::new(&plan.program);
    command.args(&plan.args);
    for (key, value) in &plan.env {
        command.env(key, value);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    match command.spawn() {
        Ok(child) => Output::ok(format!(
            "started: {}\npid: {}\nendpoint: {}\nlisten: {host}:{port}\n",
            plan.command_line(),
            child.id(),
            plan.endpoint
        )),
        Err(error) => Output::error(format!(
            "tipple local: failed to start {}: {error}",
            plan.program
        )),
    }
}

async fn use_command(mut config: Config) -> Output {
    let status = discover_local(&config).await;
    let runtime = if status.reachable {
        status.runtime
    } else {
        resolve_runtime(&config)
    };
    let configured = config
        .local
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let model = match configured {
        Some(model) => {
            if status.reachable
                && !status.models.is_empty()
                && !status.models.iter().any(|entry| entry.id == model)
            {
                let available: Vec<String> =
                    status.models.iter().map(|entry| entry.id.clone()).collect();
                return Output::error(format!(
                    "tipple local: model {model} is not available on {} (available: {})",
                    status.endpoint,
                    available.join(", ")
                ));
            }
            model
        }
        None => match discovered_model(&status) {
            Some(model) => model,
            None => {
                return Output::error(
                    "tipple local: set [local] model in config.toml before `tipple local use`"
                        .to_string(),
                );
            }
        },
    };
    config.general.default_provider = Some(runtime.provider_name().to_string());
    config.general.default_model = Some(model.clone());
    match tipple_config::save(&config) {
        Ok(()) => Output::ok(format!(
            "default_provider = {}\ndefault_model = {model}\n",
            runtime.provider_name()
        )),
        Err(error) => Output::error(format!("tipple local: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_config::LocalConfig;
    use tipple_provider::local::{LocalLoadedModel, LocalModelInfo};

    fn configured() -> Config {
        Config {
            local: LocalConfig {
                runtime: "llamacpp".to_string(),
                base_url: Some("http://gpu-box:8080".to_string()),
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
    fn status_reports_gpu_offload_and_models() {
        let config = configured();
        let status = LocalServerStatus {
            runtime: LocalRuntime::LlamaCpp,
            endpoint: "http://gpu-box:8080".to_string(),
            reachable: true,
            version: None,
            models: vec![LocalModelInfo {
                id: "qwen-coder".to_string(),
                size_bytes: Some(4 * 1024 * 1024 * 1024),
                details: None,
            }],
            loaded: vec![LocalLoadedModel {
                name: "qwen-coder".to_string(),
                size_bytes: 4 * 1024 * 1024 * 1024,
                vram_bytes: 3 * 1024 * 1024 * 1024,
                context: Some(16384),
            }],
            error: None,
        };
        let text = format_local_status(&config, &status);
        assert!(text.contains("runtime: llamacpp"));
        assert!(text.contains("endpoint: http://gpu-box:8080"));
        assert!(text.contains("reachable: yes"));
        assert!(text.contains("model: qwen-coder (available)"));
        assert!(text.contains("-1 gpu layers, ctx 16384, 8 threads, flash attention"));
        assert!(text.contains("loaded: qwen-coder 4.0 GiB (3.0 GiB vram) ctx 16384"));
        assert!(text.contains("models: qwen-coder (4.0 GiB)"));
    }

    #[test]
    fn status_marks_missing_models_and_errors() {
        let mut config = configured();
        config.local.runtime = "ollama".to_string();
        config.local.base_url = None;
        config.local.gpu_layers = None;
        let status = LocalServerStatus {
            runtime: LocalRuntime::Ollama,
            endpoint: "http://localhost:11434".to_string(),
            reachable: true,
            version: Some("0.12.3".to_string()),
            models: Vec::new(),
            loaded: Vec::new(),
            error: None,
        };
        let text = format_local_status(&config, &status);
        assert!(text.contains("reachable: yes (version 0.12.3)"));
        assert!(text.contains("model: qwen-coder (not on server)"));
        assert!(text.contains("gpu offload: automatic"));
        let offline = LocalServerStatus {
            reachable: false,
            error: Some("connection refused".to_string()),
            ..status
        };
        let text = format_local_status(&config, &offline);
        assert!(text.contains("reachable: no (connection refused)"));
    }

    #[test]
    fn json_status_is_machine_readable() {
        let config = configured();
        let status = LocalServerStatus {
            runtime: LocalRuntime::LlamaCpp,
            endpoint: "http://gpu-box:8080".to_string(),
            reachable: true,
            version: None,
            models: Vec::new(),
            loaded: Vec::new(),
            error: None,
        };
        let payload = status_json(&config, &status);
        assert_eq!(payload["runtime"], "llamacpp");
        assert_eq!(payload["gpu_layers"], -1);
        assert_eq!(payload["reachable"], true);
        assert_eq!(payload["model"], "qwen-coder");
    }
}
