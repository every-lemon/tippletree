use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tipple_config::Telemetry;

use crate::{BugAction, BugArgs, Output, TelemetryAction, TelemetryArgs};

pub fn telemetry_command(args: TelemetryArgs) -> Output {
    let telemetry = Telemetry::from_env();
    match args.action.unwrap_or(TelemetryAction::Status) {
        TelemetryAction::Status => {
            let summary = telemetry.summary();
            let mut out = format!(
                "telemetry: {}\npath: {}\nevents: {}\n",
                if telemetry.enabled() {
                    "enabled (local only)"
                } else {
                    "disabled"
                },
                telemetry.path().display(),
                summary.total
            );
            for (name, count) in summary.names.iter().take(8) {
                out.push_str(&format!("  {name}: {count}\n"));
            }
            Output::ok(out)
        }
        TelemetryAction::Summary { json } => {
            let summary = telemetry.summary();
            if json {
                Output::ok(
                    serde_json::to_string_pretty(&summary.to_json())
                        .unwrap_or_else(|_| "{}".to_string()),
                )
            } else {
                let mut out = format!("events: {}\n", summary.total);
                if let (Some(first), Some(last)) = (summary.first_ts, summary.last_ts) {
                    out.push_str(&format!("span: {first} .. {last}\n"));
                }
                out.push_str("by kind:\n");
                for (kind, count) in &summary.kinds {
                    out.push_str(&format!("  {kind}: {count}\n"));
                }
                out.push_str("top events:\n");
                for (name, count) in summary.names.iter().take(20) {
                    out.push_str(&format!("  {name}: {count}\n"));
                }
                Output::ok(out)
            }
        }
        TelemetryAction::Clear => {
            let had_events = telemetry.path().exists();
            match telemetry.clear() {
                Ok(()) if had_events => {
                    Output::ok(format!("cleared {}", telemetry.path().display()))
                }
                Ok(()) => Output::ok(format!(
                    "no telemetry events at {}",
                    telemetry.path().display()
                )),
                Err(err) => Output::error(format!("tipple telemetry: {err}")),
            }
        }
    }
}

pub fn bug_command(args: BugArgs) -> Output {
    match args.action.unwrap_or(BugAction::Bundle { out: None }) {
        BugAction::Bundle { out } => match write_bundle(out.as_deref()) {
            Ok((path, files)) => Output::ok(format!(
                "wrote bug bundle {} ({} files: {})\n",
                path.display(),
                files.len(),
                files.join(", ")
            )),
            Err(err) => Output::error(format!("tipple bug: {err}")),
        },
    }
}

fn write_bundle(out: Option<&Path>) -> Result<(PathBuf, Vec<String>), String> {
    let paths = tipple_config::paths();
    let target = match out {
        Some(path) => path.to_path_buf(),
        None => paths.state_dir.join("bug-bundle.tar.gz"),
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let config = tipple_config::load().unwrap_or_default();
    let doctor_status = crate::doctor::collect_doctor();
    let doctor_text = crate::doctor::format_doctor(&doctor_status);
    let redacted_config = crate::config_commands::format_config_show(&config);
    let telemetry = Telemetry::from_env();
    let summary = telemetry.summary();
    let mut telemetry_text = format!(
        "telemetry: {}\nevents: {}\n",
        if telemetry.enabled() {
            "enabled"
        } else {
            "disabled"
        },
        summary.total
    );
    for (kind, count) in &summary.kinds {
        telemetry_text.push_str(&format!("kind {kind}: {count}\n"));
    }
    for (name, count) in summary.names.iter().take(20) {
        telemetry_text.push_str(&format!("event {name}: {count}\n"));
    }
    let environment = serde_json::json!({
        "version": tipple_core::version_string(),
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "portable": paths.portable,
        "config_path": paths.config_file.display().to_string(),
        "state_dir": paths.state_dir.display().to_string(),
        "telemetry_enabled": telemetry.enabled(),
        "generated_at": SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0),
    });
    let environment_text =
        serde_json::to_string_pretty(&environment).unwrap_or_else(|_| "{}".to_string());
    let secrets = crate::logging::crash_secrets(&config);
    let log_text = recent_log_tail(&paths.state_dir.join("logs"), 200, &secrets);
    let readme = "Tipple bug bundle\n\nContents:\n- doctor.txt: tipple doctor report\n- config.toml: effective configuration with secrets redacted\n- environment.json: version, platform, and paths\n- telemetry.txt: local telemetry summary\n- log.txt: tail of the newest log file (secrets scrubbed)\n\nNo session transcripts, shell history, or credentials are included.\n";
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("README.txt".to_string(), readme.as_bytes().to_vec()),
        ("doctor.txt".to_string(), doctor_text.into_bytes()),
        ("config.toml".to_string(), redacted_config.into_bytes()),
        (
            "environment.json".to_string(),
            environment_text.into_bytes(),
        ),
        ("telemetry.txt".to_string(), telemetry_text.into_bytes()),
    ];
    if let Some(log) = log_text {
        files.push(("log.txt".to_string(), log.into_bytes()));
    }
    let file = fs::File::create(&target)
        .map_err(|err| format!("cannot write {}: {err}", target.display()))?;
    let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
    let mut builder = tar::Builder::new(encoder);
    for (name, bytes) in &files {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0),
        );
        header.set_cksum();
        builder
            .append_data(&mut header, name, bytes.as_slice())
            .map_err(|err| format!("cannot add {name} to bundle: {err}"))?;
    }
    let encoder = builder
        .into_inner()
        .map_err(|err| format!("cannot finish bundle: {err}"))?;
    let mut file = encoder
        .finish()
        .map_err(|err| format!("cannot finish bundle: {err}"))?;
    let _ = file.flush();
    let names = files.into_iter().map(|(name, _)| name).collect();
    Ok((target, names))
}

fn recent_log_tail(dir: &Path, lines: usize, secrets: &[String]) -> Option<String> {
    let entries = fs::read_dir(dir).ok()?;
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let modified = metadata.modified().unwrap_or(UNIX_EPOCH);
        if newest
            .as_ref()
            .map(|(current, _)| modified > *current)
            .unwrap_or(true)
        {
            newest = Some((modified, path));
        }
    }
    let (_, path) = newest?;
    let content = fs::read_to_string(path).ok()?;
    let scrubbed = crate::logging::scrub_secrets(&content, secrets);
    let collected: Vec<&str> = scrubbed.lines().collect();
    let start = collected.len().saturating_sub(lines);
    Some(format!("{}\n", collected[start..].join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_contains_redacted_files() {
        let dir = std::env::temp_dir().join(format!("tipple-bug-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let target = dir.join("bundle.tar.gz");
        let (path, files) = write_bundle(Some(&target)).unwrap();
        assert_eq!(path, target);
        assert!(files.contains(&"doctor.txt".to_string()));
        assert!(files.contains(&"config.toml".to_string()));
        assert!(files.contains(&"environment.json".to_string()));
        assert!(files.contains(&"telemetry.txt".to_string()));
        let raw = fs::read(&target).unwrap();
        assert!(raw.len() > 32);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_tail_is_scrubbed_before_it_enters_the_bundle() {
        let dir = std::env::temp_dir().join(format!("tipple-bug-log-{}", std::process::id()));
        let logs = dir.join("logs");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&logs).unwrap();
        fs::write(
            logs.join("tippletree.log"),
            "first line\nrequest failed with tok-bundle-secret-value\nauthorization: Bearer abc123\nlast line\n",
        )
        .unwrap();
        std::env::set_var(
            "TIPPLE_TEST_BUG_BUNDLE_SECRET_TOKEN",
            "tok-bundle-secret-value",
        );
        let secrets = crate::logging::crash_secrets(&tipple_config::Config::default());
        std::env::remove_var("TIPPLE_TEST_BUG_BUNDLE_SECRET_TOKEN");
        let tail = recent_log_tail(&logs, 50, &secrets).unwrap();
        assert!(!tail.contains("tok-bundle-secret-value"), "{tail}");
        assert!(!tail.contains("abc123"), "{tail}");
        assert!(tail.contains("[REDACTED]"), "{tail}");
        assert!(tail.contains("last line"), "{tail}");
        let _ = fs::remove_dir_all(&dir);
    }
}
