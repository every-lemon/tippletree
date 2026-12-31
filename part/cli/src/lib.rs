use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

#[derive(Parser, Debug)]
#[command(
    name = "tipple",
    about = "Tippletree coding agent",
    disable_version_flag = true,
    arg_required_else_help = false
)]
pub struct Cli {
    #[arg(short = 'V', long = "version", help = "Print version")]
    pub version: bool,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    #[command(about = "Run a prompt in one shot")]
    Run {
        #[arg(help = "Prompt to send")]
        prompt: Option<String>,
        #[arg(short, long, help = "Model to use")]
        model: Option<String>,
    },
    #[command(about = "List available models")]
    Models,
    #[command(about = "Manage provider authentication")]
    Auth,
    #[command(about = "List saved sessions")]
    Sessions,
    #[command(about = "Check for and apply updates")]
    Update,
    #[command(about = "Print the resolved config path")]
    Config,
    #[command(about = "Generate shell completions")]
    Completions {
        #[arg(help = "Target shell")]
        shell: Shell,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

impl Output {
    fn ok(stdout: String) -> Self {
        Self {
            stdout,
            stderr: String::new(),
            code: 0,
        }
    }
}

pub fn splash() -> String {
    format!(
        "{}\nTippleTree interactive terminal UI\nThis placeholder will become the live TUI.\nRun `tipple --help` for available commands.",
        tipple_tui::banner()
    )
}

pub fn default_config_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
        .unwrap_or_else(|| PathBuf::from(".config"));
    base.join("tippletree").join("config.toml")
}

pub fn execute(cli: Cli) -> Output {
    if cli.version {
        return Output::ok(tipple_core::version_string());
    }
    match cli.command {
        None => Output::ok(splash()),
        Some(Command::Run { prompt, model }) => {
            let prompt = prompt.unwrap_or_default();
            let model = model.unwrap_or_else(|| "default".to_string());
            Output::ok(format!(
                "tipple run: prompt queued for core (model: {model}): {prompt}\nThe agent loop is not wired yet."
            ))
        }
        Some(Command::Models) => Output::ok(
            "tipple models: model listing is not wired yet. Providers land with the provider crate."
                .to_string(),
        ),
        Some(Command::Auth) => Output::ok(
            "tipple auth: authentication is not wired yet. Credentials will be managed by the provider crate."
                .to_string(),
        ),
        Some(Command::Sessions) => Output::ok(
            "tipple sessions: session listing is not wired yet. Persistence lands with the session crate."
                .to_string(),
        ),
        Some(Command::Update) => Output::ok(format!(
            "tipple update: current version {} (channel {}). Update checks are not wired yet.",
            tipple_updater::current_version(),
            tipple_updater::DEFAULT_CHANNEL
        )),
        Some(Command::Config) => Output::ok(format!(
            "tipple config: {}\nConfig loading is not wired yet; this is the default location.",
            default_config_path().display()
        )),
        Some(Command::Completions { shell }) => {
            let mut buffer: Vec<u8> = Vec::new();
            let mut command = Cli::command();
            clap_complete::generate(shell, &mut command, "tipple", &mut buffer);
            Output::ok(String::from_utf8_lossy(&buffer).into_owned())
        }
    }
}

pub fn launch_tui() -> Output {
    match tipple_tui::run() {
        Ok(()) => Output {
            stdout: String::new(),
            stderr: String::new(),
            code: 0,
        },
        Err(err) => Output {
            stdout: String::new(),
            stderr: format!("tipple: failed to start TUI: {err}\n"),
            code: 1,
        },
    }
}

pub fn run<I, T>(args: I) -> Output
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    match Cli::try_parse_from(args) {
        Ok(cli) => {
            if !cli.version
                && cli.command.is_none()
                && std::io::stdout().is_terminal()
                && std::io::stdin().is_terminal()
            {
                launch_tui()
            } else {
                execute(cli)
            }
        }
        Err(err) => {
            let code = err.exit_code();
            let rendered = err.render().to_string();
            if code == 0 {
                Output {
                    stdout: rendered,
                    stderr: String::new(),
                    code,
                }
            } else {
                Output {
                    stdout: String::new(),
                    stderr: rendered,
                    code,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_prints_name_and_version() {
        let output = run(["tipple", "--version"]);
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout, "tippletree 0.0.1");
    }

    #[test]
    fn short_version_flag_matches_long() {
        assert_eq!(run(["tipple", "-V"]).stdout, "tippletree 0.0.1");
    }

    #[test]
    fn invoked_as_tt_keeps_behaviour() {
        let output = run(["tt", "--version"]);
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout, "tippletree 0.0.1");
    }

    #[test]
    fn bare_invocation_prints_splash() {
        let output = run(["tipple"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("TippleTree"));
        assert!(output.stdout.contains("protocol v"));
    }

    #[test]
    fn run_captures_prompt_and_model() {
        let output = run(["tipple", "run", "fix the build", "--model", "demo"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("fix the build"));
        assert!(output.stdout.contains("demo"));
    }

    #[test]
    fn run_without_prompt_is_ok() {
        let output = run(["tipple", "run"]);
        assert_eq!(output.code, 0);
    }

    #[test]
    fn every_subcommand_parses_and_exits_zero() {
        for args in [
            vec!["tipple", "models"],
            vec!["tipple", "auth"],
            vec!["tipple", "sessions"],
            vec!["tipple", "update"],
            vec!["tipple", "config"],
            vec!["tipple", "completions", "bash"],
        ] {
            let output = run(args);
            assert_eq!(output.code, 0);
            assert!(output.stderr.is_empty());
        }
    }

    #[test]
    fn unknown_subcommand_reports_error_exit_code() {
        let output = run(["tipple", "frobnicate"]);
        assert_eq!(output.code, 2);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.contains("frobnicate"));
    }

    #[test]
    fn unknown_flag_reports_error_exit_code() {
        let output = run(["tipple", "--nope"]);
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("--nope"));
    }

    #[test]
    fn help_exits_zero_on_stdout() {
        let output = run(["tipple", "--help"]);
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("Usage"));
        assert!(output.stdout.contains("run"));
    }

    #[test]
    fn completions_generate_for_each_shell() {
        for shell in ["bash", "zsh", "fish"] {
            let output = run(["tipple", "completions", shell]);
            assert_eq!(output.code, 0);
            assert!(output.stdout.contains("tipple"));
        }
    }

    #[test]
    fn config_prints_a_toml_path() {
        let output = run(["tipple", "config"]);
        assert!(output.stdout.contains("config.toml"));
    }

    #[test]
    fn command_factory_has_expected_names() {
        let command = Cli::command();
        let names: Vec<&str> = command.get_subcommands().map(|s| s.get_name()).collect();
        for expected in [
            "run",
            "models",
            "auth",
            "sessions",
            "update",
            "config",
            "completions",
        ] {
            assert!(names.contains(&expected));
        }
    }
}
