use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use tipple_provider::{Provider, ProviderQuota, ProviderRegistry};

use crate::Output;

pub const DEFAULT_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderStatus {
    pub provider: String,
    pub ok: bool,
    pub latency_ms: Option<u64>,
    pub models: Vec<String>,
    pub quota: Option<ProviderQuota>,
    pub error: Option<String>,
}

pub fn format_provider_status(rows: &[ProviderStatus]) -> String {
    if rows.is_empty() {
        return String::new();
    }
    let headers = ["provider", "status", "latency", "models", "quota"];
    let cells: Vec<[String; 5]> = rows
        .iter()
        .map(|row| {
            [
                row.provider.clone(),
                if row.ok { "ok" } else { "error" }.to_string(),
                row.latency_ms
                    .map(|ms| format!("{ms}ms"))
                    .unwrap_or_else(|| "-".to_string()),
                if row.ok {
                    row.models.len().to_string()
                } else {
                    "-".to_string()
                },
                match (&row.quota, &row.error) {
                    (Some(quota), _) if !quota.is_empty() => quota.summary(),
                    (_, Some(error)) => error.clone(),
                    _ => "-".to_string(),
                },
            ]
        })
        .collect();
    let mut widths = headers.map(str::len);
    for row in &cells {
        for (index, cell) in row.iter().enumerate() {
            widths[index] = widths[index].max(cell.len());
        }
    }
    let mut out = String::new();
    let line = |values: [&str; 5], out: &mut String| {
        out.push_str(&format!(
            "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}\n",
            values[0],
            values[1],
            values[2],
            values[3],
            values[4],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3]
        ));
    };
    line(headers, &mut out);
    for row in &cells {
        line([&row[0], &row[1], &row[2], &row[3], &row[4]], &mut out);
    }
    out
}

pub fn format_provider_status_json(rows: &[ProviderStatus]) -> String {
    let items: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            json!({
                "provider": row.provider,
                "ok": row.ok,
                "latency_ms": row.latency_ms,
                "models": row.models,
                "quota": row.quota,
                "error": row.error,
            })
        })
        .collect();
    let mut out =
        serde_json::to_string_pretty(&serde_json::Value::Array(items)).unwrap_or_default();
    out.push('\n');
    out
}

async fn probe_status(provider: &Arc<dyn Provider>, name: &str, timeout_ms: u64) -> ProviderStatus {
    let started = Instant::now();
    let result =
        tokio::time::timeout(Duration::from_millis(timeout_ms.max(1)), provider.probe()).await;
    let latency_ms = started.elapsed().as_millis() as u64;
    match result {
        Ok(Ok(probe)) => ProviderStatus {
            provider: name.to_string(),
            ok: true,
            latency_ms: Some(latency_ms),
            models: probe.models.into_iter().map(|model| model.id).collect(),
            quota: probe.quota,
            error: None,
        },
        Ok(Err(error)) => ProviderStatus {
            provider: name.to_string(),
            ok: false,
            latency_ms: Some(latency_ms),
            models: Vec::new(),
            quota: None,
            error: Some(error.to_string()),
        },
        Err(_) => ProviderStatus {
            provider: name.to_string(),
            ok: false,
            latency_ms: None,
            models: Vec::new(),
            quota: None,
            error: Some(format!("no reply within {timeout_ms}ms")),
        },
    }
}

pub async fn provider_status_command(
    provider: Option<&str>,
    json: bool,
    timeout_ms: u64,
) -> Output {
    let config = match crate::load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let registry = ProviderRegistry::from_config(&config);
    let names = match provider {
        Some(wanted) => {
            let wanted = wanted.trim();
            let known = registry
                .names()
                .into_iter()
                .find(|name| name.eq_ignore_ascii_case(wanted))
                .or_else(|| {
                    tipple_provider::known_providers()
                        .iter()
                        .find(|name| name.eq_ignore_ascii_case(wanted))
                        .map(|name| name.to_string())
                });
            match known {
                Some(name) => vec![name],
                None => {
                    return Output::usage(format!(
                        "tipple: unknown provider: {wanted} (known: {})",
                        tipple_provider::known_providers().join(", ")
                    ))
                }
            }
        }
        None => {
            let mut names = registry.names();
            names.sort();
            names
        }
    };
    if names.is_empty() {
        return Output::ok(
            "no providers configured — add a key with `tipple auth set <provider> <key>`\n"
                .to_string(),
        );
    }
    let mut rows = Vec::new();
    for name in names {
        match registry.get(&name) {
            Some(provider) => rows.push(probe_status(&provider, &name, timeout_ms).await),
            None => rows.push(ProviderStatus {
                provider: name,
                ok: false,
                latency_ms: None,
                models: Vec::new(),
                quota: None,
                error: Some("not configured".to_string()),
            }),
        }
    }
    let body = if json {
        format_provider_status_json(&rows)
    } else {
        format_provider_status(&rows)
    };
    Output::ok(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(provider: &str, ok: bool) -> ProviderStatus {
        ProviderStatus {
            provider: provider.to_string(),
            ok,
            latency_ms: if ok { Some(42) } else { None },
            models: if ok {
                vec![
                    "claude-sonnet-4-5".to_string(),
                    "claude-haiku-4-5".to_string(),
                ]
            } else {
                Vec::new()
            },
            quota: if ok {
                Some(ProviderQuota {
                    requests_limit: Some(50),
                    requests_remaining: Some(48),
                    tokens_limit: None,
                    tokens_remaining: None,
                })
            } else {
                None
            },
            error: if ok {
                None
            } else {
                Some("401 unauthorized".to_string())
            },
        }
    }

    #[test]
    fn status_table_reports_latency_models_and_quota() {
        let rows = vec![status("anthropic", true), status("openai", false)];
        let table = format_provider_status(&rows);
        let lines: Vec<&str> = table.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("provider"));
        assert!(lines[1].contains("anthropic"));
        assert!(lines[1].contains("ok"));
        assert!(lines[1].contains("42ms"));
        assert!(lines[1].contains("2"));
        assert!(lines[1].contains("requests 48/50"));
        assert!(lines[2].contains("openai"));
        assert!(lines[2].contains("error"));
        assert!(lines[2].contains("401 unauthorized"));
    }

    #[test]
    fn status_json_carries_every_field() {
        let rows = vec![status("anthropic", true)];
        let parsed: serde_json::Value =
            serde_json::from_str(&format_provider_status_json(&rows)).unwrap();
        assert_eq!(parsed[0]["provider"], "anthropic");
        assert_eq!(parsed[0]["ok"], true);
        assert_eq!(parsed[0]["latency_ms"], 42);
        assert_eq!(parsed[0]["models"][0], "claude-sonnet-4-5");
        assert_eq!(parsed[0]["quota"]["requests_remaining"], 48);
        assert!(parsed[0]["error"].is_null());
    }
}
