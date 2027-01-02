use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use tipple_config::{Config, PolicyPreset};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WizardPlan {
    pub provider: String,
    pub model: String,
    pub preset: PolicyPreset,
    pub workspace: PathBuf,
}

fn write_line(writer: &mut dyn Write, line: &str) -> Result<(), String> {
    writeln!(writer, "{line}").map_err(|err| format!("cannot write prompt: {err}"))
}

fn read_line(reader: &mut dyn BufRead) -> Result<String, String> {
    let mut line = String::new();
    let read = reader
        .read_line(&mut line)
        .map_err(|err| format!("cannot read answer: {err}"))?;
    if read == 0 {
        return Err("input ended before the wizard finished".to_string());
    }
    Ok(line)
}

fn choose(
    reader: &mut dyn BufRead,
    writer: &mut dyn Write,
    title: &str,
    options: &[String],
    default_index: usize,
) -> Result<usize, String> {
    write_line(writer, title)?;
    for (index, option) in options.iter().enumerate() {
        let marker = if index == default_index {
            " (default)"
        } else {
            ""
        };
        write_line(writer, &format!("  {}) {option}{marker}", index + 1))?;
    }
    loop {
        write!(writer, "> ").map_err(|err| format!("cannot write prompt: {err}"))?;
        writer
            .flush()
            .map_err(|err| format!("cannot write prompt: {err}"))?;
        let answer = read_line(reader)?;
        let trimmed = answer.trim();
        if trimmed.is_empty() {
            return Ok(default_index);
        }
        if let Ok(number) = trimmed.parse::<usize>() {
            if number >= 1 && number <= options.len() {
                return Ok(number - 1);
            }
        }
        if let Some(index) = options
            .iter()
            .position(|option| option.eq_ignore_ascii_case(trimmed))
        {
            return Ok(index);
        }
        write_line(
            writer,
            &format!(
                "pick a number between 1 and {} or a name from the list",
                options.len()
            ),
        )?;
    }
}

fn ask(
    reader: &mut dyn BufRead,
    writer: &mut dyn Write,
    prompt: &str,
    default: &str,
) -> Result<String, String> {
    write!(writer, "{prompt} [{default}]: ")
        .map_err(|err| format!("cannot write prompt: {err}"))?;
    writer
        .flush()
        .map_err(|err| format!("cannot write prompt: {err}"))?;
    let answer = read_line(reader)?;
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        Ok(default.to_string())
    } else {
        Ok(trimmed.to_string())
    }
}

pub fn run_wizard(
    reader: &mut dyn BufRead,
    writer: &mut dyn Write,
    defaults: &Config,
    default_workspace: &Path,
) -> Result<WizardPlan, String> {
    write_line(writer, "Tipple setup: four questions, then a ready config.")?;

    let providers: Vec<String> = tipple_provider::known_providers()
        .iter()
        .map(|name| name.to_string())
        .collect();
    let default_provider_index = defaults
        .general
        .default_provider
        .as_ref()
        .and_then(|current| {
            providers
                .iter()
                .position(|provider| provider.eq_ignore_ascii_case(current))
        })
        .unwrap_or(0);
    let provider_index = choose(
        reader,
        writer,
        "Which provider should Tipple use?",
        &providers,
        default_provider_index,
    )?;
    let provider = providers[provider_index].clone();

    let models: Vec<String> = tipple_provider::curated_models_for(&provider)
        .into_iter()
        .map(|model| model.id)
        .collect();
    let model_default = defaults
        .general
        .default_model
        .as_deref()
        .unwrap_or_default();
    let model = if models.is_empty() {
        ask(
            reader,
            writer,
            &format!("Model for {provider}"),
            if model_default.is_empty() {
                "default"
            } else {
                model_default
            },
        )?
    } else {
        let default_model_index = models
            .iter()
            .position(|model| model.eq_ignore_ascii_case(model_default))
            .unwrap_or(0);
        let model_index = choose(
            reader,
            writer,
            &format!("Which {provider} model should it start with?"),
            &models,
            default_model_index,
        )?;
        models[model_index].clone()
    };

    let presets: Vec<String> = [
        PolicyPreset::Strict,
        PolicyPreset::Balanced,
        PolicyPreset::Yolo,
    ]
    .iter()
    .map(|preset| preset.label().to_string())
    .collect();
    let default_preset_index = presets
        .iter()
        .position(|preset| preset == defaults.policy.preset.label())
        .unwrap_or(1);
    let preset_index = choose(
        reader,
        writer,
        "Which policy preset should new sessions use?",
        &presets,
        default_preset_index,
    )?;
    let preset = PolicyPreset::parse(&presets[preset_index]).unwrap_or_default();

    let workspace_default = default_workspace.display().to_string();
    let workspace_answer = ask(
        reader,
        writer,
        "Which workspace should Tipple initialize?",
        &workspace_default,
    )?;
    let workspace_path = PathBuf::from(&workspace_answer);
    let workspace = if workspace_path.is_absolute() {
        workspace_path
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(workspace_path)
    };

    Ok(WizardPlan {
        provider,
        model,
        preset,
        workspace,
    })
}

fn load_existing(config_path: &Path) -> Result<Config, String> {
    if !config_path.exists() {
        return Ok(Config::default());
    }
    tipple_config::load_from(config_path)
        .map_err(|err| format!("cannot read {}: {err}", config_path.display()))
}

pub fn write_wizard_config(plan: &WizardPlan, config_path: &Path) -> Result<String, String> {
    let mut config = load_existing(config_path)?;
    config.general.default_provider = Some(plan.provider.clone());
    config.general.default_model = Some(plan.model.clone());
    config.policy.preset = plan.preset;
    let body =
        toml::to_string_pretty(&config).map_err(|err| format!("cannot render config: {err}"))?;
    toml::from_str::<Config>(&body)
        .map_err(|err| format!("cannot verify rendered config: {err}"))?;
    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    std::fs::write(config_path, &body)
        .map_err(|err| format!("cannot write {}: {err}", config_path.display()))?;
    Ok(body)
}

pub fn describe_plan(plan: &WizardPlan, config_path: &Path) -> String {
    let mut out = String::new();
    out.push_str(&format!("provider: {}\n", plan.provider));
    out.push_str(&format!("model: {}\n", plan.model));
    out.push_str(&format!("policy preset: {}\n", plan.preset.label()));
    out.push_str(&format!("workspace: {}\n", plan.workspace.display()));
    out.push_str(&format!("config: {}\n", config_path.display()));
    out.push_str(&format!(
        "api key: set {} before the first run\n",
        tipple_config::env_var_for_provider(&plan.provider)
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn plan() -> WizardPlan {
        WizardPlan {
            provider: "openai".to_string(),
            model: "gpt-5".to_string(),
            preset: PolicyPreset::Strict,
            workspace: PathBuf::from("/tmp/tipple-wizard-workspace"),
        }
    }

    #[test]
    fn wizard_accepts_numbers_on_every_prompt() {
        let mut reader = Cursor::new(b"2\n1\n1\n/tmp/tipple-wizard-workspace\n".to_vec());
        let mut writer: Vec<u8> = Vec::new();
        let answers =
            run_wizard(&mut reader, &mut writer, &Config::default(), Path::new(".")).unwrap();
        assert_eq!(answers.provider, "openai");
        assert_eq!(answers.model, "gpt-5");
        assert_eq!(answers.preset, PolicyPreset::Strict);
        assert_eq!(
            answers.workspace,
            PathBuf::from("/tmp/tipple-wizard-workspace")
        );
        let prompt = String::from_utf8(writer).unwrap();
        assert!(prompt.contains("Which provider should Tipple use?"));
        assert!(prompt.contains("(default)"));
    }

    #[test]
    fn wizard_accepts_names_and_defaults() {
        let mut reader = Cursor::new(b"openai\ngpt-4.1\nyolo\n\n".to_vec());
        let mut writer: Vec<u8> = Vec::new();
        let answers = run_wizard(
            &mut reader,
            &mut writer,
            &Config::default(),
            Path::new("/tmp/wizard-default"),
        )
        .unwrap();
        assert_eq!(answers.provider, "openai");
        assert_eq!(answers.model, "gpt-4.1");
        assert_eq!(answers.preset, PolicyPreset::Yolo);
        assert!(answers.workspace.ends_with("wizard-default"));
    }

    #[test]
    fn wizard_reprompts_on_unknown_answer_and_fails_on_eof() {
        let mut reader = Cursor::new(b"nope\n999\n1\n1\n1\n\n".to_vec());
        let mut writer: Vec<u8> = Vec::new();
        let answers = run_wizard(
            &mut reader,
            &mut writer,
            &Config::default(),
            Path::new("/tmp/wizard-default"),
        )
        .unwrap();
        assert_eq!(answers.provider, "anthropic");
        let prompt = String::from_utf8(writer).unwrap();
        assert!(prompt.contains("pick a number between 1 and"));

        let mut empty = Cursor::new(Vec::new());
        let mut sink: Vec<u8> = Vec::new();
        let error =
            run_wizard(&mut empty, &mut sink, &Config::default(), Path::new(".")).unwrap_err();
        assert!(error.contains("input ended"));
    }

    #[test]
    fn wizard_config_is_valid_and_keeps_existing_settings() {
        let root = std::env::temp_dir().join(format!(
            "tipple-init-wizard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join("config.toml");
        std::fs::write(
            &config_path,
            "[general]\ntheme = \"light\"\ndefault_provider = \"anthropic\"\n",
        )
        .unwrap();

        let body = write_wizard_config(&plan(), &config_path).unwrap();
        let loaded: Config = toml::from_str(&body).unwrap();
        assert_eq!(loaded.general.theme, "light");
        assert_eq!(loaded.general.default_provider.as_deref(), Some("openai"));
        assert_eq!(loaded.general.default_model.as_deref(), Some("gpt-5"));
        assert_eq!(loaded.policy.preset, PolicyPreset::Strict);

        let text = std::fs::read_to_string(&config_path).unwrap();
        let reloaded = tipple_config::load_from(&config_path).unwrap();
        assert_eq!(reloaded.general.default_model.as_deref(), Some("gpt-5"));
        assert!(text.contains("[policy]"));
        assert!(text.contains("preset = \"strict\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_describes_the_plan_and_api_key_variable() {
        let text = describe_plan(&plan(), Path::new("/tmp/config.toml"));
        assert!(text.contains("provider: openai"));
        assert!(text.contains("model: gpt-5"));
        assert!(text.contains("policy preset: strict"));
        assert!(text.contains("config: /tmp/config.toml"));
        assert!(text.contains("OPENAI_API_KEY"));
    }
}
