use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ed25519_dalek::{Signer, SigningKey};
use tipple_config::{MarketplaceEntry, MarketplaceIndex};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-marketplace-signature-cli-{label}-{}-{}",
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

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("TIPPLETREE_KEYCHAIN_PROGRAM")
        .output()
        .unwrap()
}

fn write_plugin_dir(root: &Path, version: &str) -> PathBuf {
    let dir = root.join("work").join("demo-plugin");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join(".tipple-plugin.toml"),
        format!("name = \"demo\"\nversion = \"{version}\"\ndescription = \"demo plugin\"\n"),
    )
    .unwrap();
    dir
}

fn index_for(plugin_dir: &Path, version: &str, signature: Option<String>) -> MarketplaceIndex {
    MarketplaceIndex {
        version: 1,
        updated: "2027-01-01".to_string(),
        plugins: vec![MarketplaceEntry {
            name: "demo".to_string(),
            version: version.to_string(),
            kind: "plugin".to_string(),
            description: "demo plugin".to_string(),
            author: "every-lemon".to_string(),
            source: plugin_dir.display().to_string(),
            sha256: String::new(),
            tags: Vec::new(),
            signature: None,
        }],
        signature,
    }
}

fn sign_index(index: &mut MarketplaceIndex, key: &SigningKey) {
    let payload = tipple_config::canonical_index_bytes(index).unwrap();
    index.signature = Some(hex::encode(key.sign(&payload).to_bytes()));
}

#[test]
fn install_and_update_refuse_unsigned_indexes_when_a_key_is_configured() {
    let root = temp_root("enforce");
    let key = SigningKey::from_bytes(&[7u8; 32]);
    let public_key = hex::encode(key.verifying_key().to_bytes());
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        format!("[marketplace]\npublic_key = \"{public_key}\"\n"),
    )
    .unwrap();

    let plugin_dir = write_plugin_dir(&root, "1.0.0");
    let index_path = root.join("work").join("index.json");
    let unsigned = index_for(&plugin_dir, "1.0.0", None);
    fs::write(
        &index_path,
        serde_json::to_string_pretty(&unsigned).unwrap(),
    )
    .unwrap();
    let refused = run_tipple(
        &root,
        &[
            "plugins",
            "install",
            "demo",
            "--index",
            index_path.to_str().unwrap(),
        ],
    );
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(stderr.contains("missing a signature"), "{stderr}");
    assert!(!root.join("config/tippletree/plugins/demo").exists());

    let mut signed = unsigned.clone();
    sign_index(&mut signed, &key);
    fs::write(&index_path, serde_json::to_string_pretty(&signed).unwrap()).unwrap();
    let installed = run_tipple(
        &root,
        &[
            "plugins",
            "install",
            "demo",
            "--index",
            index_path.to_str().unwrap(),
        ],
    );
    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );

    let plugin_dir = write_plugin_dir(&root, "1.2.0");
    let unsigned_update = index_for(&plugin_dir, "1.2.0", None);
    fs::write(
        &index_path,
        serde_json::to_string_pretty(&unsigned_update).unwrap(),
    )
    .unwrap();
    let refused_update = run_tipple(
        &root,
        &[
            "plugins",
            "update",
            "demo",
            "--index",
            index_path.to_str().unwrap(),
        ],
    );
    assert!(!refused_update.status.success());
    let stderr = String::from_utf8_lossy(&refused_update.stderr).into_owned();
    assert!(stderr.contains("missing a signature"), "{stderr}");
    let manifest =
        tipple_config::PluginManifest::load(&root.join("config/tippletree/plugins/demo")).unwrap();
    assert_eq!(manifest.version, "1.0.0");

    let mut signed_update = unsigned_update;
    sign_index(&mut signed_update, &key);
    fs::write(
        &index_path,
        serde_json::to_string_pretty(&signed_update).unwrap(),
    )
    .unwrap();
    let updated = run_tipple(
        &root,
        &[
            "plugins",
            "update",
            "demo",
            "--index",
            index_path.to_str().unwrap(),
        ],
    );
    assert!(
        updated.status.success(),
        "{}",
        String::from_utf8_lossy(&updated.stderr)
    );
    let manifest =
        tipple_config::PluginManifest::load(&root.join("config/tippletree/plugins/demo")).unwrap();
    assert_eq!(manifest.version, "1.2.0");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_remote_index_without_a_configured_public_key() {
    let root = temp_root("remote-unverified");
    for args in [
        vec![
            "plugins",
            "install",
            "demo",
            "--index",
            "https://example.test/index.json",
        ],
        vec![
            "plugins",
            "update",
            "demo",
            "--index",
            "https://example.test/index.json",
        ],
    ] {
        let output = run_tipple(&root, &args);
        assert!(!output.status.success(), "{args:?} should be refused");
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(
            stderr.contains("no marketplace public key is configured"),
            "{stderr}"
        );
    }
    assert!(!root.join("config/tippletree/plugins/demo").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn update_skips_malformed_index_entries_and_reports_the_installed_plugin() {
    let root = temp_root("invalid-entry");
    let plugin_dir = write_plugin_dir(&root, "1.0.0");
    let index_path = root.join("work").join("index.json");
    let initial = index_for(&plugin_dir, "1.0.0", None);
    fs::write(&index_path, serde_json::to_string_pretty(&initial).unwrap()).unwrap();
    let installed = run_tipple(
        &root,
        &[
            "plugins",
            "install",
            "demo",
            "--index",
            index_path.to_str().unwrap(),
        ],
    );
    assert!(
        installed.status.success(),
        "{}",
        String::from_utf8_lossy(&installed.stderr)
    );

    let plugin_dir = write_plugin_dir(&root, "1.2.0");
    let mut with_broken = index_for(&plugin_dir, "1.2.0", None);
    with_broken.plugins.push(MarketplaceEntry {
        name: "broken".to_string(),
        version: "1.0.0".to_string(),
        kind: "plugin".to_string(),
        description: "broken entry".to_string(),
        author: "every-lemon".to_string(),
        source: "https://example.test/broken-1.0.0.tar.gz".to_string(),
        sha256: "not-a-hash".to_string(),
        tags: Vec::new(),
        signature: None,
    });
    fs::write(
        &index_path,
        serde_json::to_string_pretty(&with_broken).unwrap(),
    )
    .unwrap();
    let updated = run_tipple(
        &root,
        &["plugins", "update", "--index", index_path.to_str().unwrap()],
    );
    assert!(
        updated.status.success(),
        "one malformed entry must not block the other plugins: {}",
        String::from_utf8_lossy(&updated.stderr)
    );
    let manifest =
        tipple_config::PluginManifest::load(&root.join("config/tippletree/plugins/demo")).unwrap();
    assert_eq!(manifest.version, "1.2.0");

    let mut broken_installed = with_broken.clone();
    broken_installed.plugins[0].sha256 = "not-a-hash".to_string();
    fs::write(
        &index_path,
        serde_json::to_string_pretty(&broken_installed).unwrap(),
    )
    .unwrap();
    let failed = run_tipple(
        &root,
        &["plugins", "update", "--index", index_path.to_str().unwrap()],
    );
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr).into_owned();
    assert!(stderr.contains("failed: demo"), "{stderr}");
    assert!(stderr.contains("invalid sha256"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn refuses_plain_http_marketplace_sources() {
    let root = temp_root("plain-http");
    let plugin_dir = write_plugin_dir(&root, "1.0.0");
    let index_path = root.join("work").join("index.json");
    let mut index = index_for(&plugin_dir, "1.0.0", None);
    index.plugins[0].source = "http://example.test/demo-1.0.0.tar.gz".to_string();
    fs::write(&index_path, serde_json::to_string_pretty(&index).unwrap()).unwrap();
    let refused = run_tipple(
        &root,
        &[
            "plugins",
            "install",
            "demo",
            "--index",
            index_path.to_str().unwrap(),
        ],
    );
    assert!(!refused.status.success());
    let stderr = String::from_utf8_lossy(&refused.stderr).into_owned();
    assert!(stderr.contains("plain http"), "{stderr}");
    assert!(!root.join("config/tippletree/plugins/demo").exists());

    let remote = run_tipple(
        &root,
        &[
            "plugins",
            "search",
            "demo",
            "--index",
            "http://example.test/index.json",
        ],
    );
    assert!(!remote.status.success());
    let stderr = String::from_utf8_lossy(&remote.stderr).into_owned();
    assert!(stderr.contains("plain http"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}
