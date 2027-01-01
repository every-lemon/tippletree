use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

struct Sandbox {
    root: PathBuf,
    bin: PathBuf,
}

impl Sandbox {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "tipple-platform-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bin = root.join("bin");
        fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        fs::create_dir_all(&bin).unwrap();
        Self { root, bin }
    }

    fn home(&self) -> PathBuf {
        self.root.clone()
    }

    fn write_config(&self, body: &str) {
        fs::write(
            self.root
                .join("config")
                .join("tippletree")
                .join("config.toml"),
            body,
        )
        .unwrap();
    }

    fn config_text(&self) -> String {
        fs::read_to_string(
            self.root
                .join("config")
                .join("tippletree")
                .join("config.toml"),
        )
        .unwrap_or_default()
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        let path = self.bin.join(name);
        fs::write(&path, body).unwrap();
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_mode(0o755);
        fs::set_permissions(&path, permissions).unwrap();
        path
    }

    fn command(&self, args: &[&str]) -> Output {
        let path = format!(
            "{}:{}",
            self.bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Command::new(env!("CARGO_BIN_EXE_tipple"))
            .args(args)
            .env("HOME", self.home())
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("PATH", path)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("OP_SERVICE_ACCOUNT_TOKEN")
            .env_remove("BW_SESSION")
            .output()
            .unwrap()
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

struct FakeOllama {
    port: u16,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl FakeOllama {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buffer = [0u8; 2048];
                        let read = stream.read(&mut buffer).unwrap_or(0);
                        let request = String::from_utf8_lossy(&buffer[..read]).into_owned();
                        let body = if request.contains("/api/tags") {
                            r#"{"models":[{"name":"qwen2.5-coder:7b","size":4700000000,"details":{"parameter_size":"7.6B","quantization_level":"Q4_K_M"}}]}"#
                        } else if request.contains("/api/version") {
                            r#"{"version":"0.12.3"}"#
                        } else if request.contains("/api/ps") {
                            r#"{"models":[{"name":"qwen2.5-coder:7b","size":4700000000,"size_vram":3500000000,"context_length":8192}]}"#
                        } else {
                            r#"{"data":[{"id":"qwen2.5-coder:7b"}]}"#
                        };
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(response.as_bytes());
                        let _ = stream.flush();
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            stop,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for FakeOllama {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn wait_for_file(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(path) {
            if !text.trim().is_empty() {
                return text;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("timed out waiting for {}", path.display());
}

#[test]
fn local_launch_dry_run_prints_gpu_offload_flags() {
    let sandbox = Sandbox::new("local-plan");
    sandbox.write_config(
        "config_version = 1\n\
         [local]\n\
         runtime = \"llamacpp\"\n\
         model = \"qwen2.5-coder\"\n\
         model_path = \"/models/qwen.gguf\"\n\
         gpu_layers = -1\n\
         ctx_size = 32768\n\
         threads = 8\n\
         flash_attn = true\n\
         extra_args = [\"--parallel\", \"1\"]\n",
    );
    let output = sandbox.command(&["local", "launch", "--dry-run"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert_eq!(
        stdout(&output).trim(),
        "llama-server -m /models/qwen.gguf --host localhost --port 8080 -ngl -1 --ctx-size 32768 -t 8 --flash-attn --alias qwen2.5-coder --parallel 1"
    );
}

#[test]
fn local_launch_starts_the_server_binary() {
    let sandbox = Sandbox::new("local-launch");
    let args_file = sandbox.root.join("launch-args.txt");
    sandbox.script(
        "llama-server",
        &format!("#!/bin/sh\necho \"$@\" > {}\n", args_file.display()),
    );
    sandbox.write_config(
        "config_version = 1\n\
         [local]\n\
         runtime = \"llamacpp\"\n\
         model_path = \"/models/qwen.gguf\"\n\
         gpu_layers = 99\n",
    );
    let output = sandbox.command(&["local", "launch"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("started: llama-server -m /models/qwen.gguf"));
    assert!(stdout(&output).contains("endpoint: http://localhost:8080"));
    let args = wait_for_file(&args_file);
    assert!(args.contains("-ngl 99"), "args: {args}");
    assert!(args.contains("--port 8080"), "args: {args}");
}

#[test]
fn local_launch_without_model_path_fails() {
    let sandbox = Sandbox::new("local-nomodel");
    sandbox.write_config("config_version = 1\n[local]\nruntime = \"llamacpp\"\n");
    let output = sandbox.command(&["local", "launch"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("model_path"),
        "stderr: {}",
        stderr(&output)
    );
}

#[test]
fn local_status_reports_an_unreachable_server() {
    let sandbox = Sandbox::new("local-offline");
    sandbox.write_config(
        "config_version = 1\n[local]\nruntime = \"ollama\"\nbase_url = \"http://127.0.0.1:9\"\n",
    );
    let text = sandbox.command(&["local", "status"]);
    assert_eq!(text.status.code(), Some(1));
    assert!(stdout(&text).contains("reachable: no"), "{}", stdout(&text));
    assert!(stdout(&text).contains("endpoint: http://127.0.0.1:9"));

    let json = sandbox.command(&["local", "status", "--json"]);
    assert_eq!(json.status.code(), Some(1));
    let payload: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(payload["reachable"], false);
    assert_eq!(payload["runtime"], "ollama");
    assert!(payload["error"].as_str().unwrap_or_default().len() > 0);
}

#[test]
fn local_status_reads_the_ollama_api() {
    let sandbox = Sandbox::new("local-ollama");
    let server = FakeOllama::start();
    sandbox.write_config(&format!(
        "config_version = 1\n\
         [local]\n\
         runtime = \"ollama\"\n\
         base_url = \"{}\"\n\
         model = \"qwen2.5-coder:7b\"\n",
        server.base_url()
    ));
    let json = sandbox.command(&["local", "status", "--json"]);
    assert_eq!(json.status.code(), Some(0), "stderr: {}", stderr(&json));
    let payload: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(payload["reachable"], true);
    assert_eq!(payload["version"], "0.12.3");
    assert_eq!(payload["model"], "qwen2.5-coder:7b");
    assert_eq!(payload["models"][0]["id"], "qwen2.5-coder:7b");
    assert_eq!(payload["loaded"][0]["vram_bytes"], 3_500_000_000u64);

    let text = sandbox.command(&["local", "status"]);
    assert_eq!(text.status.code(), Some(0));
    let body = stdout(&text);
    assert!(body.contains("reachable: yes (version 0.12.3)"), "{body}");
    assert!(
        body.contains("model: qwen2.5-coder:7b (available)"),
        "{body}"
    );
    assert!(
        body.contains("loaded: qwen2.5-coder:7b 4.4 GiB (3.3 GiB vram)"),
        "{body}"
    );
    assert!(body.contains("gpu offload: automatic"), "{body}");
}

#[test]
fn local_use_writes_the_default_route() {
    let sandbox = Sandbox::new("local-use");
    sandbox.write_config(
        "config_version = 1\n[local]\nruntime = \"llamacpp\"\nmodel = \"qwen-coder\"\n",
    );
    let output = sandbox.command(&["local", "use"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("default_provider = llamacpp"));
    let config = sandbox.config_text();
    assert!(
        config.contains("default_provider = \"llamacpp\""),
        "{config}"
    );
    assert!(
        config.contains("default_model = \"qwen-coder\""),
        "{config}"
    );

    sandbox.write_config("config_version = 1\n[local]\nruntime = \"llamacpp\"\n");
    let missing = sandbox.command(&["local", "use"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        stderr(&missing).contains("[local] model"),
        "{}",
        stderr(&missing)
    );
}

#[test]
fn local_config_validation_flags_bad_values() {
    let sandbox = Sandbox::new("local-validate");
    sandbox.write_config(
        "config_version = 1\n[local]\nruntime = \"vllm\"\ngpu_layers = -5\nctx_size = 0\n",
    );
    let output = sandbox.command(&["config", "validate"]);
    assert_eq!(output.status.code(), Some(1));
    let text = stdout(&output);
    assert!(
        text.contains("error: local.runtime: unknown local runtime `vllm`"),
        "{text}"
    );
    assert!(text.contains("error: local.gpu_layers:"), "{text}");
    assert!(text.contains("error: local.ctx_size:"), "{text}");
}

#[test]
fn mcp_catalog_lists_searches_and_emits_json() {
    let sandbox = Sandbox::new("mcp-catalog");
    let listed = sandbox.command(&["mcp", "catalog"]);
    assert_eq!(listed.status.code(), Some(0));
    let text = stdout(&listed);
    assert!(text.contains("filesystem  stdio"), "{text}");
    assert!(text.contains("github  http  "), "{text}");

    let searched = sandbox.command(&["mcp", "catalog", "browser"]);
    let hits = stdout(&searched);
    assert!(hits.contains("playwright"), "{hits}");
    assert!(!hits.contains("filesystem"), "{hits}");

    let empty = sandbox.command(&["mcp", "catalog", "zzz-nothing"]);
    assert!(stdout(&empty).contains("no MCP servers match"));

    let json = sandbox.command(&["mcp", "catalog", "--json"]);
    let payload: Vec<serde_json::Value> = serde_json::from_str(&stdout(&json)).unwrap();
    let filesystem = payload
        .iter()
        .find(|entry| entry["name"] == "filesystem")
        .expect("filesystem entry");
    assert_eq!(filesystem["transport"], "stdio");
    assert_eq!(filesystem["args"][0], "-y");
    let github = payload
        .iter()
        .find(|entry| entry["name"] == "github")
        .expect("github entry");
    assert_eq!(github["env"][0], "GITHUB_TOKEN");
}

#[test]
fn mcp_install_requires_values_and_writes_config() {
    let sandbox = Sandbox::new("mcp-install");
    let missing = sandbox.command(&["mcp", "install", "github"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        stderr(&missing).contains("--env GITHUB_TOKEN=<value>"),
        "{}",
        stderr(&missing)
    );
    assert!(sandbox.config_text().is_empty());

    let unknown = sandbox.command(&["mcp", "install", "not-a-server"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(stderr(&unknown).contains("tipple mcp catalog"));

    let installed =
        sandbox.command(&["mcp", "install", "github", "--env", "GITHUB_TOKEN=ghp_test"]);
    assert_eq!(
        installed.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&installed)
    );
    assert!(stdout(&installed).contains("added MCP server github (http)"));
    let config = sandbox.config_text();
    assert!(config.contains("[mcp.github]"), "{config}");
    assert!(
        config.contains("url = \"https://api.githubcopilot.com/mcp/\""),
        "{config}"
    );
    assert!(config.contains("Bearer ghp_test"), "{config}");

    let duplicate =
        sandbox.command(&["mcp", "install", "github", "--env", "GITHUB_TOKEN=ghp_test"]);
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(stderr(&duplicate).contains("already exists"));

    let aliased = sandbox.command(&["mcp", "install", "filesystem", "--alias", "fs"]);
    assert_eq!(
        aliased.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&aliased)
    );
    assert!(sandbox.config_text().contains("[mcp.fs]"));

    let listed = sandbox.command(&["mcp", "list"]);
    let listing = stdout(&listed);
    assert!(listing.contains("fs  enabled  stdio"), "{listing}");
    assert!(listing.contains("github  enabled  http"), "{listing}");
}

#[test]
fn bench_run_report_and_pick_round_trip() {
    let sandbox = Sandbox::new("bench");
    sandbox.write_config("config_version = 1\n");
    let run = sandbox.command(&[
        "bench",
        "run",
        "core",
        "--models",
        "ollama/qwen2.5-coder:7b,anthropic/claude-sonnet-4-5",
        "--role",
        "coder",
        "--demo",
        "--json",
    ]);
    assert_eq!(run.status.code(), Some(0), "stderr: {}", stderr(&run));
    let payload: serde_json::Value = serde_json::from_str(&stdout(&run)).unwrap();
    assert_eq!(payload["suite"], "core");
    assert_eq!(payload["role"], "coder");
    let routes = payload["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 2, "routes: {routes:?}");
    for route in routes {
        assert!(route["cases"].as_u64().unwrap() > 0);
        assert!(route["passed"].as_u64().unwrap() <= route["cases"].as_u64().unwrap());
        let provider = route["provider"].as_str().unwrap_or_default();
        assert!(
            provider == "ollama" || provider == "anthropic",
            "unexpected provider: {provider}"
        );
    }
    let providers: Vec<&str> = routes
        .iter()
        .map(|route| route["provider"].as_str().unwrap_or_default())
        .collect();
    assert!(providers.contains(&"ollama"), "{providers:?}");
    assert!(providers.contains(&"anthropic"), "{providers:?}");
    let run_id = payload["id"].as_str().unwrap().to_string();
    assert!(run_id.starts_with("bench-"));
    let saved = sandbox
        .root
        .join("state")
        .join("tippletree")
        .join("bench")
        .join(format!("{run_id}.json"));
    assert!(saved.is_file(), "missing {}", saved.display());

    let report = sandbox.command(&["bench", "report"]);
    assert_eq!(report.status.code(), Some(0));
    assert!(
        stdout(&report).contains(&format!("bench {run_id}")),
        "{}",
        stdout(&report)
    );
    assert!(stdout(&report).contains("best:"), "{}", stdout(&report));

    let report_json = sandbox.command(&["bench", "report", &run_id, "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&report_json)).unwrap();
    assert_eq!(parsed["id"], run_id);

    let pick = sandbox.command(&["bench", "pick", "--role", "coder", "--apply"]);
    assert_eq!(pick.status.code(), Some(0), "stderr: {}", stderr(&pick));
    let picked = stdout(&pick);
    assert!(picked.contains("role coder:"), "{picked}");
    let picked_ollama = picked.contains("roles.coder: set to ollama / qwen2.5-coder:7b");
    let picked_anthropic = picked.contains("roles.coder: set to anthropic / claude-sonnet-4-5");
    assert!(picked_ollama || picked_anthropic, "{picked}");
    let config = sandbox.config_text();
    assert!(config.contains("roles.coder"), "{config}");
    assert!(
        config.contains("qwen2.5-coder:7b") || config.contains("claude-sonnet-4-5"),
        "{config}"
    );

    let pick_json = sandbox.command(&["bench", "pick", "--role", "coder", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&pick_json)).unwrap();
    assert_eq!(parsed["role"], "coder");
    let picked_model = parsed["model"].as_str().unwrap_or_default();
    assert!(
        picked_model == "qwen2.5-coder:7b" || picked_model == "claude-sonnet-4-5",
        "{parsed}"
    );

    let missing = sandbox.command(&["bench", "report", "bench-nope"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr(&missing).contains("no benchmark run with id"));
}

#[test]
fn bench_run_rejects_bad_input() {
    let sandbox = Sandbox::new("bench-bad");
    sandbox.write_config("config_version = 1\n");
    let empty = sandbox.command(&["bench", "run", "core", "--models", ",", "--demo"]);
    assert_eq!(empty.status.code(), Some(1));
    assert!(
        stderr(&empty).contains("at least one route"),
        "{}",
        stderr(&empty)
    );

    let role = sandbox.command(&[
        "bench",
        "run",
        "core",
        "--models",
        "ollama/qwen2.5-coder:7b",
        "--role",
        "wizard",
        "--demo",
    ]);
    assert_eq!(role.status.code(), Some(1));
    assert!(
        stderr(&role).contains("unknown role `wizard`"),
        "{}",
        stderr(&role)
    );

    let suite = sandbox.command(&[
        "bench",
        "run",
        "not-a-suite",
        "--models",
        "ollama/qwen2.5-coder:7b",
        "--demo",
    ]);
    assert_eq!(suite.status.code(), Some(1));
    assert!(
        stderr(&suite).contains("unknown eval suite"),
        "{}",
        stderr(&suite)
    );

    let report = sandbox.command(&["bench", "report"]);
    assert_eq!(report.status.code(), Some(1));
    assert!(stderr(&report).contains("no benchmark runs saved yet"));
}

#[test]
fn secret_manager_reference_is_read_through_the_cli() {
    let sandbox = Sandbox::new("secrets-op");
    let args_file = sandbox.root.join("op-args.txt");
    sandbox.script(
        "op",
        &format!(
            "#!/bin/sh\necho \"$@\" > {}\necho sk-ant-from-1password\n",
            args_file.display()
        ),
    );
    sandbox.write_config(
        "config_version = 1\n\
         [secrets]\n\
         provider = \"auto\"\n\
         [secrets.refs]\n\
         anthropic = \"op://Private/Anthropic/credential\"\n",
    );
    let models = sandbox.command(&["models", "anthropic"]);
    assert_eq!(models.status.code(), Some(0), "stderr: {}", stderr(&models));
    let args = wait_for_file(&args_file);
    assert_eq!(args.trim(), "read op://Private/Anthropic/credential");
}

#[test]
fn secret_manager_status_shows_sources_and_validation_flags_bad_refs() {
    let sandbox = Sandbox::new("secrets-status");
    sandbox.write_config(
        "config_version = 1\n\
         [secrets]\n\
         provider = \"auto\"\n\
         [secrets.refs]\n\
         anthropic = \"op://Private/Anthropic/credential\"\n\
         groq = \"bw:groq-key\"\n",
    );
    let status = sandbox.command(&["auth", "status"]);
    assert_eq!(status.status.code(), Some(0), "stderr: {}", stderr(&status));
    let text = stdout(&status);
    assert!(
        text.contains("anthropic    1password (op://Private/Anthropic/credential)"),
        "{text}"
    );
    assert!(
        text.contains("groq         bitwarden (bw:groq-key)"),
        "{text}"
    );
    assert!(text.contains("openai       not set"), "{text}");

    sandbox.write_config(
        "config_version = 1\n\
         [secrets]\n\
         provider = \"off\"\n\
         [secrets.refs]\n\
         anthropic = \"op://Private/Anthropic/credential\"\n",
    );
    let disabled = sandbox.command(&["auth", "status"]);
    let text = stdout(&disabled);
    assert!(text.contains("anthropic    not set"), "{text}");

    sandbox.write_config(
        "config_version = 1\n\
         [secrets]\n\
         provider = \"vault\"\n\
         [secrets.refs]\n\
         openai = \"plain-token\"\n",
    );
    let validate = sandbox.command(&["config", "validate"]);
    assert_eq!(validate.status.code(), Some(1));
    let text = stdout(&validate);
    assert!(
        text.contains("error: secrets.provider: unknown secret manager"),
        "{text}"
    );
    assert!(
        text.contains("error: secrets.refs.openai: unsupported secret reference"),
        "{text}"
    );
}

fn marketplace_archive(dest: &Path, name: &str, version: &str) {
    let manifest = format!("name = \"{name}\"\nversion = \"{version}\"\ndescription = \"demo\"\n");
    let mut builder = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(manifest.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    let entry_path = format!("{name}-{version}/.tipple-plugin.toml");
    builder
        .append_data(&mut header, entry_path, manifest.as_bytes())
        .unwrap();
    let tar_bytes = builder.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&tar_bytes).unwrap();
    fs::write(dest, encoder.finish().unwrap()).unwrap();
}

#[test]
fn marketplace_search_and_install_round_trip() {
    let sandbox = Sandbox::new("marketplace");
    let archive = sandbox.root.join("rust-review-1.0.0.tar.gz");
    marketplace_archive(&archive, "rust-review", "1.0.0");
    let hash = tipple_updater::sha256_hex(&fs::read(&archive).unwrap());
    let index_path = sandbox.root.join("index.json");
    let index_body = format!(
        "{{\"version\":1,\"updated\":\"2027-01-01\",\"plugins\":[{{\"name\":\"rust-review\",\"version\":\"1.0.0\",\"kind\":\"plugin\",\"description\":\"Review Rust diffs\",\"author\":\"every-lemon\",\"source\":\"{}\",\"sha256\":\"{hash}\",\"tags\":[\"rust\"]}}]}}",
        archive.display()
    );
    fs::write(&index_path, &index_body).unwrap();
    sandbox.write_config(&format!(
        "config_version = 1\n[marketplace]\nindex = \"{}\"\n",
        index_path.display()
    ));

    let search = sandbox.command(&["plugins", "search", "rust"]);
    assert_eq!(search.status.code(), Some(0), "stderr: {}", stderr(&search));
    let text = stdout(&search);
    assert!(
        text.contains("rust-review 1.0.0  plugin  Review Rust diffs  by every-lemon"),
        "{text}"
    );
    assert!(text.contains(&format!("sha256 {}", &hash[..12])), "{text}");

    let install = sandbox.command(&["plugins", "install", "rust-review"]);
    assert_eq!(
        install.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&install)
    );
    let text = stdout(&install);
    assert!(
        text.contains("installed plugin rust-review v1.0.0 at "),
        "{text}"
    );
    assert!(
        text.contains(&format!("(sha256 {})", &hash[..12])),
        "{text}"
    );
    assert!(sandbox
        .root
        .join("config")
        .join("tippletree")
        .join("plugins")
        .join("rust-review")
        .join(".tipple-plugin.toml")
        .is_file());

    let list = sandbox.command(&["plugins", "list"]);
    assert_eq!(list.status.code(), Some(0), "stderr: {}", stderr(&list));
    let text = stdout(&list);
    assert!(text.contains("rust-review  enabled  v1.0.0"), "{text}");

    let tampered = index_body.replace(&hash, &"e".repeat(64));
    fs::write(&index_path, tampered).unwrap();
    let rejected = sandbox.command(&["plugins", "install", "rust-review", "--force"]);
    assert_eq!(rejected.status.code(), Some(1));
    let text = stderr(&rejected);
    assert!(text.contains("sha256 mismatch for"), "{text}");
    let list = sandbox.command(&["plugins", "list"]);
    assert!(stdout(&list).contains("rust-review  enabled  v1.0.0"));

    let missing = sandbox.command(&["plugins", "install", "nope"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        stderr(&missing).contains("no marketplace entry named `nope`"),
        "{}",
        stderr(&missing)
    );
    fs::write(&index_path, &index_body).unwrap();
    let json = sandbox.command(&["plugins", "install", "rust-review", "--json"]);
    assert_eq!(json.status.code(), Some(0), "stderr: {}", stderr(&json));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(parsed["name"], "rust-review");
    assert_eq!(parsed["version"], "1.0.0");
    assert_eq!(parsed["sha256"], hash);
}
