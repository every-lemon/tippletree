use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use tipple_tools::http_mock::{MockRoute, MockRouteTable, MockServer};

use crate::{MockAction, Output};

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct AliasRoutesFile {
    routes: Vec<MockRoute>,
}

pub fn default_routes_path() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    cwd.join(".tippletree").join("mock-routes.toml")
}

pub fn parse_routes(text: &str, label: &str) -> Result<Vec<MockRoute>, String> {
    match MockRouteTable::parse(text) {
        Ok(routes) => Ok(routes),
        Err(primary) => match toml::from_str::<AliasRoutesFile>(text) {
            Ok(file) if !file.routes.is_empty() => Ok(file.routes),
            _ => Err(format!("{label}: {primary}")),
        },
    }
}

pub fn load_routes(path: &Path) -> Result<Vec<MockRoute>, String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    parse_routes(&text, &path.display().to_string())
}

pub fn format_routes(routes: &[MockRoute]) -> String {
    let mut out = String::new();
    for route in routes {
        out.push_str(&format!(
            "{} {} -> {} ({})\n",
            route.method,
            route.path,
            route.status,
            if route.body.trim().is_empty() {
                "empty body".to_string()
            } else {
                format!("{} bytes", route.body.len())
            }
        ));
    }
    out
}

pub async fn mock_command(action: MockAction) -> Output {
    match action {
        MockAction::Check { routes, json } => {
            let path = routes
                .map(PathBuf::from)
                .unwrap_or_else(default_routes_path);
            match load_routes(&path) {
                Ok(list) => {
                    if json {
                        let body =
                            serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into());
                        return Output::ok(format!("{body}\n"));
                    }
                    Output::ok(format!(
                        "{} defines {} routes\n{}",
                        path.display(),
                        list.len(),
                        format_routes(&list)
                    ))
                }
                Err(err) => Output::error(format!("tipple mock: {err}")),
            }
        }
        MockAction::Serve {
            routes,
            host,
            port,
            quiet,
        } => {
            let path = routes
                .map(PathBuf::from)
                .unwrap_or_else(default_routes_path);
            let list = match load_routes(&path) {
                Ok(list) => list,
                Err(err) => return Output::error(format!("tipple mock: {err}")),
            };
            let addr = format!("{host}:{port}");
            let server = match MockServer::start_on(&addr, list) {
                Ok(server) => server,
                Err(err) => return Output::error(format!("tipple mock: {err}")),
            };
            if quiet {
                eprintln!("tipple mock: serving on {}", server.base_url());
            } else {
                eprintln!("mock server listening on {}", server.base_url());
            }
            loop {
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "tipple-mock-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn loads_both_route_table_spellings() {
        let root = temp_root("load");
        let path = root.join("routes.toml");
        fs::write(
            &path,
            "[[route]]\nmethod = \"GET\"\npath = \"/v1/health\"\nstatus = 200\nbody = '{\"ok\":true}'\n",
        )
        .unwrap();
        let loaded = load_routes(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].path, "/v1/health");
        assert!(format_routes(&loaded).contains("GET /v1/health -> 200"));

        fs::write(
            &path,
            "[[routes]]\nmethod = \"POST\"\npath = \"/v1/items\"\nstatus = 201\nbody = '{}'\n",
        )
        .unwrap();
        let loaded = load_routes(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].method, "POST");
        assert_eq!(loaded[0].status, 201);

        fs::write(&path, "route = []\n").unwrap();
        let err = load_routes(&path).unwrap_err();
        assert!(err.contains("no [[route]] entries"), "{err}");
        assert!(load_routes(&root.join("missing.toml"))
            .unwrap_err()
            .contains("cannot read"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_aliases_and_reports_empty_tables() {
        let routes = parse_routes("[[routes]]\npath = \"/a\"\n", "inline").unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].path, "/a");
        assert!(
            parse_routes("[[route]]\npath = \"/b\"\n", "inline")
                .unwrap()
                .len()
                == 1
        );
        let err = parse_routes("not toml at all [", "inline").unwrap_err();
        assert!(err.starts_with("inline: "), "{err}");
        assert!(parse_routes("route = []\n", "inline").is_err());
    }
}
