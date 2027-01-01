use std::path::PathBuf;

use tipple_tools::http_client::{
    format_response, is_sensitive_header, parse_param_overrides, resolve_saved_request, send,
    SavedRequest, SavedRequestLoader, SavedRequestReport,
};
use tipple_tools::http_mock::{MockRouteTable, MockServer};

use crate::{load_config, HttpAction, HttpArgs, Output};

fn method_of(saved: &SavedRequest) -> String {
    let method = saved.spec.method.trim();
    if method.is_empty() {
        "GET".to_string()
    } else {
        method.to_ascii_uppercase()
    }
}

pub fn format_request_list(report: &SavedRequestReport) -> String {
    if report.requests.is_empty() {
        return "no saved requests (add a TOML file under .tippletree/http-requests/)\n"
            .to_string();
    }
    let mut out = String::new();
    for (name, saved) in &report.requests {
        let description = saved.description.trim();
        if description.is_empty() {
            out.push_str(&format!(
                "{}\t{}\t{}\n",
                name,
                method_of(saved),
                saved.spec.url
            ));
        } else {
            out.push_str(&format!(
                "{}\t{}\t{}\t{}\n",
                name,
                method_of(saved),
                saved.spec.url,
                description
            ));
        }
    }
    out
}

pub fn format_request_show(name: &str, saved: &SavedRequest) -> String {
    let mut out = format!("name: {name}\n");
    out.push_str(&format!("method: {}\n", method_of(saved)));
    out.push_str(&format!("url: {}\n", saved.spec.url));
    if !saved.description.trim().is_empty() {
        out.push_str(&format!("description: {}\n", saved.description.trim()));
    }
    if !saved.params.is_empty() {
        out.push_str("params:\n");
        for (key, value) in &saved.params {
            out.push_str(&format!("  {key}: {value}\n"));
        }
    }
    if !saved.spec.query.is_empty() {
        out.push_str("query:\n");
        for (key, value) in &saved.spec.query {
            out.push_str(&format!("  {key}: {value}\n"));
        }
    }
    if !saved.spec.headers.is_empty() {
        out.push_str("headers:\n");
        for (key, value) in &saved.spec.headers {
            let shown = if is_sensitive_header(key) {
                "***"
            } else {
                value.as_str()
            };
            out.push_str(&format!("  {key}: {shown}\n"));
        }
    }
    if let Some(auth) = &saved.spec.auth {
        out.push_str(&format!("auth: {} ({})\n", auth.kind, auth.secret));
    }
    if let Some(body) = &saved.spec.body {
        out.push_str("body:\n");
        for line in body.lines() {
            out.push_str(&format!("  {line}\n"));
        }
    }
    if let Some(json) = &saved.spec.json {
        out.push_str("json:\n");
        let text = serde_json::to_string_pretty(json).unwrap_or_else(|_| "{}".to_string());
        for line in text.lines() {
            out.push_str(&format!("  {line}\n"));
        }
    }
    if !saved.spec.form.is_empty() {
        out.push_str("form:\n");
        for (key, value) in &saved.spec.form {
            out.push_str(&format!("  {key}: {value}\n"));
        }
    }
    out
}

fn unknown_request_error(report: &SavedRequestReport, name: &str) -> Output {
    if report.requests.is_empty() {
        return Output::error(format!(
            "tipple: http: no saved request named `{}` (add one under .tippletree/http-requests/)",
            name.trim()
        ));
    }
    Output::error(format!(
        "tipple: http: no saved request named `{}` (available: {})",
        name.trim(),
        report.names().join(", ")
    ))
}

pub fn http_command(args: HttpArgs) -> Output {
    let action = args.action.unwrap_or(HttpAction::List);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let report = SavedRequestLoader::from_env(&cwd).load();
    let warnings = if report.warnings.is_empty() {
        String::new()
    } else {
        format!("{}\n", report.warnings.join("\n"))
    };
    match action {
        HttpAction::List => {
            let mut output = Output::ok(format_request_list(&report));
            output.stderr = warnings;
            output
        }
        HttpAction::Show { name } => match report.get(&name) {
            Some(saved) => {
                let label = report.name_of(&name).unwrap_or_else(|| name.clone());
                let mut output = Output::ok(format_request_show(&label, saved));
                output.stderr = warnings;
                output
            }
            None => unknown_request_error(&report, &name),
        },
        HttpAction::Run { name, params } => {
            let overrides = match parse_param_overrides(&params) {
                Ok(values) => values,
                Err(message) => return Output::error(format!("tipple: http: {message}")),
            };
            let spec = match resolve_saved_request(&report, &name, &overrides) {
                Ok(spec) => spec,
                Err(message) => {
                    if report.get(&name).is_none() {
                        return unknown_request_error(&report, &name);
                    }
                    return Output::error(format!("tipple: http: {message}"));
                }
            };
            let config = match load_config() {
                Ok(config) => config,
                Err(output) => return output,
            };
            if config.general.offline {
                return Output::error(
                    "tipple: http: offline mode: network access is disabled".to_string(),
                );
            }
            crate::with_runtime(async move {
                match send(&spec, &config).await {
                    Ok(response) => Output::ok(format_response(&response)),
                    Err(message) => Output::error(format!("tipple: http: {message}")),
                }
            })
        }
        HttpAction::Mock { routes, port } => {
            let text = match std::fs::read_to_string(&routes) {
                Ok(text) => text,
                Err(err) => {
                    return Output::error(format!(
                        "tipple: http: cannot read {}: {err}",
                        routes.display()
                    ))
                }
            };
            let routes = match MockRouteTable::parse(&text) {
                Ok(routes) => routes,
                Err(message) => return Output::error(format!("tipple: http: {message}")),
            };
            let addr = format!("127.0.0.1:{}", port.unwrap_or(0));
            let server = match MockServer::start_on(&addr, routes) {
                Ok(server) => server,
                Err(message) => return Output::error(format!("tipple: http: {message}")),
            };
            eprintln!("tipple: mock server listening on {}", server.base_url());
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
    }
}
