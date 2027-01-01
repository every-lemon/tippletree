use std::path::PathBuf;
use std::sync::Arc;

use tipple_provider::Provider;
use tipple_tools::repo_overview;

use crate::run::{
    apply_agent_instructions, apply_agent_tools, loop_config, resolve_agent, select_model,
    select_provider, stream_agent_with_history_images, tool_registry_in,
};
use crate::{load_config, ExplainArgs, Output};

pub const EXPLAIN_AGENT: &str = "explore";
pub const EXPLAIN_MAX_TURNS: usize = 8;

pub async fn explain_command(args: ExplainArgs, demo: bool) -> Output {
    let cwd = match &args.path {
        Some(path) => {
            let path = PathBuf::from(path);
            if !path.is_dir() {
                return Output::error(format!(
                    "tipple: explain: not a directory: {}",
                    path.display()
                ));
            }
            path
        }
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let overview = repo_overview::scan_repo(&cwd);
    let overview_text = repo_overview::format_overview(&overview);
    let question = args
        .ask
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(question) = question else {
        if args.json {
            let value = repo_overview::overview_json(&overview);
            return Output::ok(format!(
                "{}\n",
                serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
            ));
        }
        return Output::ok(overview_text);
    };
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let selection = match resolve_agent(&cwd, Some(EXPLAIN_AGENT)) {
        Ok(selection) => selection,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let (provider_name, provider, model): (String, Arc<dyn Provider>, String) = if demo {
        (
            tipple_tui::demo::DEMO_PROVIDER.to_string(),
            Arc::new(tipple_tui::demo::DemoProvider),
            tipple_tui::demo::DEMO_MODEL.to_string(),
        )
    } else {
        let registry = tipple_provider::ProviderRegistry::from_config(&config);
        let available = registry.names();
        let provider_name = select_provider(
            &config,
            &available,
            args.provider.as_deref().or(selection.provider.as_deref()),
        );
        let provider = match registry.resolve(&provider_name) {
            Ok(provider) => provider,
            Err(err) => {
                return crate::friendly_error_output(&err.to_string(), Some(&provider_name), false)
            }
        };
        let model = select_model(
            &config,
            &provider_name,
            args.model.as_deref().or(selection.model.as_deref()),
        );
        (provider_name, provider, model)
    };
    let tools = apply_agent_tools(tool_registry_in(&config, &cwd), &selection);
    let loop_cfg = apply_agent_instructions(
        loop_config(&provider_name, &model, EXPLAIN_MAX_TURNS)
            .with_model_roles(&config.roles)
            .with_fallback_models(config.general.fallback_models.clone()),
        &tools,
        &selection,
    );
    let prompt = repo_overview::onboarding_prompt(question, &overview_text);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = stream_agent_with_history_images(
        provider,
        tools,
        loop_cfg,
        cwd,
        Vec::new(),
        prompt,
        Vec::new(),
        false,
        false,
        None,
        None,
        &mut out,
        &mut err,
    )
    .await;
    Output {
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
        code,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tipple-explain-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(root.join("src").join("main.rs"), "fn main() {}\n").unwrap();
        root
    }

    fn args(path: Option<String>, ask: Option<&str>, json: bool) -> ExplainArgs {
        ExplainArgs {
            path,
            ask: ask.map(str::to_string),
            json,
            model: None,
            provider: None,
        }
    }

    #[tokio::test]
    async fn rejects_non_directory_path_before_scanning() {
        let root = temp_repo("missing");
        let file = root.join("src").join("main.rs");
        let output =
            explain_command(args(Some(file.display().to_string()), None, false), false).await;
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_empty());
        assert!(
            output.stderr.contains("not a directory"),
            "{}",
            output.stderr
        );
        assert!(output.stderr.contains("main.rs"), "{}", output.stderr);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn blank_question_falls_back_to_overview_json() {
        let root = temp_repo("blank");
        let output = explain_command(
            args(Some(root.display().to_string()), Some("   "), true),
            false,
        )
        .await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        let value: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(value["languages"][0]["language"], "Rust");
        assert_eq!(value["entry_points"][0], "src/main.rs");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn blank_question_without_json_prints_text_overview() {
        let root = temp_repo("text");
        let output = explain_command(
            args(Some(root.display().to_string()), Some(""), false),
            false,
        )
        .await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(output.stdout.contains("Repository:"), "{}", output.stdout);
        assert!(output.stdout.contains("Languages:"), "{}", output.stdout);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn demo_provider_answers_question() {
        let root = temp_repo("demo");
        let output = explain_command(
            args(
                Some(root.display().to_string()),
                Some("how do tests run?"),
                false,
            ),
            true,
        )
        .await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(!output.stdout.trim().is_empty(), "{}", output.stderr);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(path: Option<String>, ask: Option<&str>, json: bool) -> ExplainArgs {
        ExplainArgs {
            path,
            ask: ask.map(str::to_string),
            json,
            model: None,
            provider: None,
        }
    }

    fn temp_repo(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tipple-explain-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        root
    }

    #[tokio::test]
    async fn missing_directory_reports_a_clean_error() {
        let missing = std::env::temp_dir().join("tipple-explain-does-not-exist");
        let output = explain_command(
            args(Some(missing.to_string_lossy().into_owned()), None, false),
            true,
        )
        .await;
        assert_ne!(output.code, 0);
        assert!(
            output.stderr.contains("not a directory"),
            "stderr: {}",
            output.stderr
        );
        assert!(output.stdout.is_empty());
    }

    #[tokio::test]
    async fn overview_json_lists_repository_files() {
        let root = temp_repo("json");
        let output = explain_command(
            args(Some(root.to_string_lossy().into_owned()), None, true),
            true,
        )
        .await;
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);
        let parsed: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert!(
            output.stdout.contains("main.rs"),
            "overview json: {}",
            output.stdout
        );
        assert!(parsed.is_object());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn overview_text_mentions_rust_and_entry_file() {
        let root = temp_repo("text");
        let output = explain_command(
            args(Some(root.to_string_lossy().into_owned()), None, false),
            true,
        )
        .await;
        assert_eq!(output.code, 0, "stderr: {}", output.stderr);
        assert!(
            output.stdout.contains("main.rs"),
            "overview text: {}",
            output.stdout
        );
        assert!(
            output.stdout.to_ascii_lowercase().contains("rust"),
            "language missing: {}",
            output.stdout
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
