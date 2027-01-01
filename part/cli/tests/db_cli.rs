use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-db-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn write_config(root: &Path) {
    let config = r#"[databases.local]
url = "app.db"
read_only = false

[databases.readonly]
url = "app.db"
read_only = true

[databases.prod]
url = "postgres://user:s3cret@db.example.invalid/app"
read_only = true
"#;
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        config,
    )
    .unwrap();
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn db_list_redacts_connection_credentials() {
    let root = temp_root("list");
    write_config(&root);
    let output = run_tipple(&root, &["db", "list"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("postgres://user:***@db.example.invalid/app"),
        "{text}"
    );
    assert!(!text.contains("s3cret"), "{text}");
    assert!(text.contains("read-only"), "{text}");
    assert!(text.contains("read-write"), "{text}");
    let json = run_tipple(&root, &["db", "list", "--json"]);
    assert!(json.status.success(), "{}", stderr(&json));
    let text = stdout(&json);
    assert!(text.contains("\"name\": \"prod\""), "{text}");
    assert!(!text.contains("s3cret"), "{text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn db_query_introspects_and_limits_sqlite() {
    let root = temp_root("query");
    write_config(&root);
    let create = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
            "--write",
        ],
    );
    assert!(create.status.success(), "{}", stderr(&create));
    let insert = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "INSERT INTO users (name) VALUES ('Ada'), ('Linus')",
            "--write",
        ],
    );
    assert!(insert.status.success(), "{}", stderr(&insert));
    let index = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "CREATE INDEX idx_users_name ON users (name)",
            "--write",
        ],
    );
    assert!(index.status.success(), "{}", stderr(&index));

    let rows = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "SELECT name FROM users ORDER BY name",
            "--format",
            "json",
        ],
    );
    assert!(rows.status.success(), "{}", stderr(&rows));
    let text = stdout(&rows);
    assert!(text.contains("\"name\": \"Ada\""), "{text}");
    assert!(text.contains("2 row(s) returned"), "{text}");

    let limited = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "SELECT name FROM users ORDER BY name",
            "--max-rows",
            "1",
        ],
    );
    assert!(limited.status.success(), "{}", stderr(&limited));
    let text = stdout(&limited);
    assert!(text.contains("1 row(s) returned"), "{text}");
    assert!(text.contains("result truncated at 1 rows"), "{text}");

    let refused = run_tipple(
        &root,
        &[
            "db",
            "query",
            "readonly",
            "INSERT INTO users (name) VALUES ('Nope')",
        ],
    );
    assert!(!refused.status.success());
    assert!(
        stderr(&refused).contains("read-only"),
        "{}",
        stderr(&refused)
    );

    let unconfirmed = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "INSERT INTO users (name) VALUES ('Nope')",
        ],
    );
    assert!(!unconfirmed.status.success());
    assert!(
        stderr(&unconfirmed).contains("pass --write"),
        "{}",
        stderr(&unconfirmed)
    );

    let introspect = run_tipple(&root, &["db", "introspect", "local", "--json"]);
    assert!(introspect.status.success(), "{}", stderr(&introspect));
    let text = stdout(&introspect);
    assert!(text.contains("\"name\": \"users\""), "{text}");
    assert!(text.contains("\"name\": \"idx_users_name\""), "{text}");
    assert!(text.contains("\"primary_key\": true"), "{text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn db_migrate_drafts_and_applies_sqlite_schema() {
    let root = temp_root("migrate");
    write_config(&root);
    let create = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "CREATE TABLE users (id INTEGER PRIMARY KEY)",
            "--write",
        ],
    );
    assert!(create.status.success(), "{}", stderr(&create));
    let desired = r#"CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL DEFAULT '', score REAL);
CREATE TABLE posts (id INTEGER PRIMARY KEY, title TEXT NOT NULL);
CREATE INDEX idx_posts_title ON posts (title);
"#;
    fs::write(root.join("work").join("desired.sql"), desired).unwrap();

    let draft = run_tipple(
        &root,
        &["db", "migrate", "local", "--schema", "desired.sql"],
    );
    assert!(draft.status.success(), "{}", stderr(&draft));
    let text = stdout(&draft);
    assert!(
        text.contains("ALTER TABLE \"users\" ADD COLUMN \"email\" TEXT NOT NULL DEFAULT '';"),
        "{text}"
    );
    assert!(text.contains("CREATE TABLE \"posts\""), "{text}");
    assert!(
        text.contains("CREATE INDEX \"idx_posts_title\" ON \"posts\" (\"title\");"),
        "{text}"
    );
    assert!(text.contains("dry run"), "{text}");

    let unchanged = run_tipple(&root, &["db", "introspect", "local", "--json"]);
    let text = stdout(&unchanged);
    assert!(!text.contains("\"email\""), "{text}");

    let applied = run_tipple(
        &root,
        &[
            "db",
            "migrate",
            "local",
            "--schema",
            "desired.sql",
            "--apply",
        ],
    );
    assert!(applied.status.success(), "{}", stderr(&applied));
    assert!(
        stdout(&applied).contains("applied 4 statement(s)"),
        "{}",
        stdout(&applied)
    );

    let after = run_tipple(&root, &["db", "introspect", "local", "--json"]);
    let text = stdout(&after);
    assert!(text.contains("\"email\""), "{text}");
    assert!(text.contains("\"posts\""), "{text}");
    assert!(text.contains("\"idx_posts_title\""), "{text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn db_postgres_queries_when_test_url_is_set() {
    let Ok(url) = std::env::var("TIPPLETREE_TEST_POSTGRES_URL") else {
        return;
    };
    let root = temp_root("postgres");
    write_config(&root);
    let introspect = run_tipple(&root, &["db", "introspect", &url, "--json"]);
    assert!(introspect.status.success(), "{}", stderr(&introspect));
    assert!(
        stdout(&introspect).contains("\"tables\""),
        "{}",
        stdout(&introspect)
    );
    let rows = run_tipple(
        &root,
        &["db", "query", &url, "SELECT 1 AS one", "--format", "json"],
    );
    assert!(rows.status.success(), "{}", stderr(&rows));
    assert!(
        stdout(&rows).contains("\"one\": \"1\""),
        "{}",
        stdout(&rows)
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn db_read_only_blocks_write_paths_and_limits_rows() {
    let root = temp_root("readonly");
    write_config(&root);
    let create = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
            "--write",
        ],
    );
    assert!(create.status.success(), "{}", stderr(&create));
    let seed = run_tipple(
        &root,
        &[
            "db",
            "query",
            "local",
            "WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt WHERE x < 500) INSERT INTO users (name) SELECT 'user-' || x FROM cnt",
            "--write",
        ],
    );
    assert!(seed.status.success(), "{}", stderr(&seed));

    for statement in [
        "DELETE FROM users",
        "PRAGMA user_version = 5",
        "ATTACH DATABASE 'side.db' AS side",
        "WITH x AS (SELECT 1) DELETE FROM users",
    ] {
        let attempt = run_tipple(&root, &["db", "query", "readonly", statement]);
        assert!(
            !attempt.status.success(),
            "read-only connection accepted `{statement}`: {}",
            stdout(&attempt)
        );
    }

    let count = run_tipple(
        &root,
        &[
            "db",
            "query",
            "readonly",
            "SELECT count(*) AS total FROM users",
        ],
    );
    assert!(count.status.success(), "{}", stderr(&count));
    assert!(stdout(&count).contains("500"), "{}", stdout(&count));

    let limited = run_tipple(
        &root,
        &[
            "db",
            "query",
            "readonly",
            "SELECT name FROM users ORDER BY id",
            "--max-rows",
            "5",
        ],
    );
    assert!(limited.status.success(), "{}", stderr(&limited));
    let text = stdout(&limited);
    assert!(text.contains("5 row(s) returned"), "{text}");
    assert!(text.contains("result truncated at 5 rows"), "{text}");

    let timeout = run_tipple(
        &root,
        &[
            "db",
            "query",
            "readonly",
            "WITH RECURSIVE cnt(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM cnt WHERE x < 200000000) SELECT count(*) FROM cnt",
            "--timeout-ms",
            "20",
        ],
    );
    assert!(!timeout.status.success());
    assert!(
        stderr(&timeout).contains("timed out"),
        "{}",
        stderr(&timeout)
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn db_errors_and_config_show_never_leak_credentials() {
    let root = temp_root("secrets");
    write_config(&root);
    let failing = run_tipple(
        &root,
        &[
            "db",
            "query",
            "postgres://user:s3cret@127.0.0.1:1/app",
            "SELECT 1",
        ],
    );
    assert!(!failing.status.success());
    let combined = format!("{}{}", stdout(&failing), stderr(&failing));
    assert!(!combined.contains("s3cret"), "{combined}");

    let shown = run_tipple(&root, &["config", "show"]);
    assert!(shown.status.success(), "{}", stderr(&shown));
    let text = stdout(&shown);
    assert!(
        text.contains("postgres://user:***@db.example.invalid/app"),
        "{text}"
    );
    assert!(!text.contains("s3cret"), "{text}");
    let _ = fs::remove_dir_all(&root);
}
