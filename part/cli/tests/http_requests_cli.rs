use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-http-requests-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree").join("http-requests")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work").join(".tippletree").join("http-requests")).unwrap();
    root
}

fn run_tipple(root: &PathBuf, cwd: &PathBuf, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .unwrap()
}

#[test]
fn http_list_and_show_saved_requests() {
    let root = temp_root("list");
    let work = root.join("work");
    fs::write(
        root.join("config")
            .join("tippletree")
            .join("http-requests")
            .join("api.toml"),
        "[get_user]\ndescription = \"global user\"\nurl = \"https://api.example.test/users/{{id}}\"\n",
    )
    .unwrap();
    fs::write(
        work.join(".tippletree")
            .join("http-requests")
            .join("api.toml"),
        "[get_user]\ndescription = \"project user\"\nmethod = \"post\"\nurl = \"https://api.example.test/users/{{id}}\"\nheaders = { Authorization = \"Bearer top-secret\", Accept = \"application/json\" }\nparams = { id = \"1\" }\n\n[health]\nurl = \"https://api.example.test/health\"\n",
    )
    .unwrap();

    let list = run_tipple(&root, &work, &["http", "list"]);
    assert!(list.status.success());
    let stdout = String::from_utf8_lossy(&list.stdout);
    assert!(stdout.contains("get_user\tPOST\thttps://api.example.test/users/{{id}}\tproject user"));
    assert!(stdout.contains("health\tGET\thttps://api.example.test/health"));

    let show = run_tipple(&root, &work, &["http", "show", "get_user"]);
    assert!(show.status.success());
    let stdout = String::from_utf8_lossy(&show.stdout);
    assert!(stdout.contains("name: get_user"));
    assert!(stdout.contains("method: POST"));
    assert!(stdout.contains("Authorization: ***"));
    assert!(stdout.contains("Accept: application/json"));
    assert!(stdout.contains("id: 1"));
    assert!(!stdout.contains("top-secret"));
}

#[test]
fn http_empty_list_and_unknown_request_errors() {
    let root = temp_root("empty");
    let work = root.join("work");
    let list = run_tipple(&root, &work, &["http", "list"]);
    assert!(list.status.success());
    assert!(String::from_utf8_lossy(&list.stdout).contains("no saved requests"));

    fs::write(
        work.join(".tippletree")
            .join("http-requests")
            .join("api.toml"),
        "[get_user]\nurl = \"https://api.example.test/users/{{id}}\"\n",
    )
    .unwrap();
    let missing = run_tipple(&root, &work, &["http", "show", "nope"]);
    assert!(!missing.status.success());
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("no saved request named `nope`"));
    assert!(stderr.contains("available: get_user"));

    let missing_param = run_tipple(&root, &work, &["http", "run", "get_user"]);
    assert!(!missing_param.status.success());
    assert!(String::from_utf8_lossy(&missing_param.stderr).contains("missing parameter: id"));
}

#[test]
fn http_run_saved_request_against_mock_server() {
    use std::collections::BTreeMap;
    use tipple_tools::http_mock::{MockRoute, MockServer};

    let root = temp_root("run");
    let work = root.join("work");
    let server = MockServer::start(vec![MockRoute {
        method: "GET".to_string(),
        path: "/users/42".to_string(),
        status: 200,
        headers: BTreeMap::from([("Content-Type".to_string(), "application/json".to_string())]),
        body: r#"{"id":42,"name":"Ada"}"#.to_string(),
    }])
    .unwrap();
    fs::write(
        work.join(".tippletree")
            .join("http-requests")
            .join("api.toml"),
        format!(
            "[get_user]\ndescription = \"mock user\"\nurl = \"{{{{base}}}}/users/{{{{id}}}}\"\nparams = {{ base = \"{}\" }}\n",
            server.base_url()
        ),
    )
    .unwrap();

    let run = run_tipple(
        &root,
        &work,
        &[
            "http",
            "run",
            "get_user",
            "--param",
            "id=42",
            "--allow-private",
        ],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(stdout.contains("HTTP 200"), "{stdout}");
    assert!(stdout.contains("\"name\": \"Ada\""), "{stdout}");

    let records = server.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].method, "GET");
    assert_eq!(records[0].path, "/users/42");
}

#[test]
fn http_run_refuses_loopback_and_link_local_targets_without_opt_in() {
    use std::collections::BTreeMap;
    use tipple_tools::http_mock::{MockRoute, MockServer};

    let root = temp_root("private");
    let work = root.join("work");
    let server = MockServer::start(vec![MockRoute {
        method: "GET".to_string(),
        path: "/health".to_string(),
        status: 200,
        headers: BTreeMap::new(),
        body: "ok".to_string(),
    }])
    .unwrap();
    fs::write(
        work.join(".tippletree")
            .join("http-requests")
            .join("api.toml"),
        format!(
            "[health]\nurl = \"{{{{base}}}}/health\"\nparams = {{ base = \"{}\" }}\n\n[metadata]\nurl = \"http://169.254.169.254/latest/meta-data/\"\n",
            server.base_url()
        ),
    )
    .unwrap();

    let loopback = run_tipple(&root, &work, &["http", "run", "health"]);
    assert!(!loopback.status.success());
    let stderr = String::from_utf8_lossy(&loopback.stderr);
    assert!(stderr.contains("is a local or private address"), "{stderr}");
    assert!(stderr.contains("--allow-private"), "{stderr}");
    assert!(server.records().is_empty());

    let metadata = run_tipple(&root, &work, &["http", "run", "metadata"]);
    assert!(!metadata.status.success());
    let stderr = String::from_utf8_lossy(&metadata.stderr);
    assert!(stderr.contains("169.254.169.254"), "{stderr}");
}

#[test]
fn http_run_allows_redirects_to_private_hosts_with_the_opt_in() {
    use std::collections::BTreeMap;
    use tipple_tools::http_mock::{MockRoute, MockServer};

    let root = temp_root("private-redirect");
    let work = root.join("work");
    let server = MockServer::start(vec![
        MockRoute {
            method: "GET".to_string(),
            path: "/start".to_string(),
            status: 302,
            headers: BTreeMap::from([("Location".to_string(), "/final".to_string())]),
            body: String::new(),
        },
        MockRoute {
            method: "GET".to_string(),
            path: "/final".to_string(),
            status: 200,
            headers: BTreeMap::new(),
            body: "arrived".to_string(),
        },
    ])
    .unwrap();
    fs::write(
        work.join(".tippletree")
            .join("http-requests")
            .join("api.toml"),
        format!(
            "[hop]\nurl = \"{{{{base}}}}/start\"\nfollow_redirects = true\nparams = {{ base = \"{}\" }}\n",
            server.base_url()
        ),
    )
    .unwrap();

    let run = run_tipple(&root, &work, &["http", "run", "hop", "--allow-private"]);
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{stderr}");
    assert!(stdout.contains("HTTP 200"), "{stdout}");
    assert!(stdout.contains("arrived"), "{stdout}");
    let paths: Vec<String> = server.records().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, vec!["/start".to_string(), "/final".to_string()]);
}

#[test]
fn http_run_honours_offline_mode() {
    use std::collections::BTreeMap;
    use tipple_tools::http_mock::{MockRoute, MockServer};

    let root = temp_root("offline");
    let work = root.join("work");
    let server = MockServer::start(vec![MockRoute {
        method: "GET".to_string(),
        path: "/health".to_string(),
        status: 200,
        headers: BTreeMap::new(),
        body: "ok".to_string(),
    }])
    .unwrap();
    fs::write(
        work.join(".tippletree")
            .join("http-requests")
            .join("api.toml"),
        format!(
            "[health]\nurl = \"{{{{base}}}}/health\"\nparams = {{ base = \"{}\" }}\n",
            server.base_url()
        ),
    )
    .unwrap();

    let flag = run_tipple(
        &root,
        &work,
        &["--offline", "http", "run", "health", "--allow-private"],
    );
    assert!(!flag.status.success());
    let stderr = String::from_utf8_lossy(&flag.stderr);
    assert!(stderr.contains("offline mode"), "{stderr}");

    let env = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .current_dir(&work)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_OFFLINE", "1")
        .args(["http", "run", "health", "--allow-private"])
        .output()
        .unwrap();
    assert!(!env.status.success());
    let stderr = String::from_utf8_lossy(&env.stderr);
    assert!(stderr.contains("offline mode"), "{stderr}");
    assert!(server.records().is_empty());
}

#[test]
fn http_list_finds_project_requests_from_a_subdirectory() {
    let root = temp_root("nested");
    let work = root.join("work");
    fs::write(
        work.join(".tippletree")
            .join("http-requests")
            .join("api.toml"),
        "[health]\nurl = \"https://api.example.test/health\"\n",
    )
    .unwrap();
    let nested = work.join("src").join("deep");
    fs::create_dir_all(&nested).unwrap();
    let list = run_tipple(&root, &nested, &["http", "list"]);
    assert!(list.status.success());
    let stdout = String::from_utf8_lossy(&list.stdout);
    assert!(
        stdout.contains("health\tGET\thttps://api.example.test/health"),
        "{stdout}"
    );
}
