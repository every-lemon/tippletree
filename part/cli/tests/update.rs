use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-update-test-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn staged_binary(dir: &Path, bytes: &[u8]) -> PathBuf {
    fs::create_dir_all(dir).unwrap();
    let binary = dir.join("tipple.staged");
    fs::write(&binary, bytes).unwrap();
    binary
}

fn write_manifest(staging: &Path, version: &str, sha256: &str) {
    let manifest = serde_json::json!({
        "version": version,
        "tag": format!("v{version}"),
        "asset_name": "tipple-linux-x86_64",
        "sha256": sha256,
    });
    fs::write(
        staging.join("manifest.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    fs::write(
        staging.join("checksums.txt"),
        format!("{sha256}  tipple-linux-x86_64\n"),
    )
    .unwrap();
}

#[test]
fn apply_update_replaces_binary_verifies_and_cleans_up() {
    let root = temp_root("apply");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let target = bin.join("tipple");
    let built = PathBuf::from(env!("CARGO_BIN_EXE_tipple"));
    let new_bytes = fs::read(&built).unwrap();
    fs::write(&target, b"old-binary").unwrap();
    let staging = root.join("state").join("tippletree").join("update");
    let staged = staged_binary(&staging, &new_bytes);
    let sha = tipple_updater::sha256_hex(&new_bytes);
    write_manifest(&staging, env!("CARGO_PKG_VERSION"), &sha);
    let backup = bin.join("tipple.backup");

    let output = Command::new(&built)
        .args([
            "--apply-update",
            staged.to_str().unwrap(),
            "--target",
            target.to_str().unwrap(),
            "--backup",
            backup.to_str().unwrap(),
            "--staging",
            staging.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stdout: {stdout} stderr: {stderr}");
    assert!(
        stdout.contains("verified staged update"),
        "stdout: {stdout}"
    );
    assert!(stdout.contains("health: ok"), "stdout: {stdout}");
    assert!(
        stdout.contains("installed and verified"),
        "stdout: {stdout}"
    );
    assert_eq!(fs::read(&target).unwrap(), new_bytes);
    assert!(!backup.exists());
    assert!(!staging.exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn apply_update_rejects_tampered_staged_binary() {
    let root = temp_root("tampered");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let target = bin.join("tipple");
    fs::write(&target, b"old-binary").unwrap();
    let staging = root.join("state").join("tippletree").join("update");
    let staged = staged_binary(&staging, b"tampered-binary");
    write_manifest(&staging, "0.0.1", &"0".repeat(64));
    let backup = bin.join("tipple.backup");

    let output = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "--apply-update",
            staged.to_str().unwrap(),
            "--target",
            target.to_str().unwrap(),
            "--backup",
            backup.to_str().unwrap(),
            "--staging",
            staging.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("checksum mismatch"), "stderr: {stderr}");
    assert_eq!(fs::read(&target).unwrap(), b"old-binary");
    assert!(!backup.exists());
    assert!(staged.exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn apply_update_accepts_only_staged_path_with_defaults() {
    let root = temp_root("defaults");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let target = bin.join("tipple");
    let built = PathBuf::from(env!("CARGO_BIN_EXE_tipple"));
    let new_bytes = fs::read(&built).unwrap();
    fs::write(&target, b"old-binary").unwrap();
    let staging = root.join("update");
    let staged = staged_binary(&staging, &new_bytes);
    let sha = tipple_updater::sha256_hex(&new_bytes);
    write_manifest(&staging, env!("CARGO_PKG_VERSION"), &sha);

    let output = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "--apply-update",
            staged.to_str().unwrap(),
            "--target",
            target.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(&target).unwrap(), new_bytes);
    assert!(!staging.exists());
    let _ = fs::remove_dir_all(&root);
}
