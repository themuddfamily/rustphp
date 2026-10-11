//! Endpoints tool window backend: HTTP routes declared with Flask, FastAPI
//! (and Starlette-style routers) or Django URLconfs.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub framework: &'static str,
    /// Upper-case HTTP methods ("GET", "POST", …) or "ANY"/"WS".
    pub methods: Vec<String>,
    pub path: String,
    /// Handler function (or view expression for Django).
    pub handler: String,
    pub file: PathBuf,
    /// 0-based line of the handler definition / URL pattern.
    pub line: usize,
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("valid endpoint regex"))
}

static DECORATOR: OnceLock<Regex> = OnceLock::new();
static CTOR: OnceLock<Regex> = OnceLock::new();
static METHODS: OnceLock<Regex> = OnceLock::new();
static QUOTED: OnceLock<Regex> = OnceLock::new();
static PREFIX_ARG: OnceLock<Regex> = OnceLock::new();
static DEF: OnceLock<Regex> = OnceLock::new();
static DJANGO: OnceLock<Regex> = OnceLock::new();

/// Scans one Python source file.
pub fn scan_file(file: &Path, text: &str) -> Vec<Endpoint> {
    let decorator = re(
        &DECORATOR,
        r#"^\s*@\s*([A-Za-z_][\w]*)\.(route|get|post|put|delete|patch|head|options|api_route|websocket)\(\s*(?:rule\s*=\s*|path\s*=\s*)?[rRbBuU]?(['"])(.*?)['"](.*)$"#,
    );
    let ctor = re(
        &CTOR,
        r"^\s*([A-Za-z_]\w*)\s*(?::\s*[\w\.\[\]]+\s*)?=\s*(?:[\w\.]+\.)?(Flask|Blueprint|FastAPI|APIRouter|Quart|Sanic)\((.*)$",
    );
    let methods_re = re(&METHODS, r"methods\s*=\s*[\[\(\{]([^\]\)\}]*)[\]\)\}]");
    let quoted = re(&QUOTED, r#"['"]([A-Za-z]+)['"]"#);
    let prefix_arg = re(
        &PREFIX_ARG,
        r#"(?:url_prefix|prefix)\s*=\s*['"]([^'"]*)['"]"#,
    );
    let def_re = re(&DEF, r"^\s*(?:async\s+)?def\s+([A-Za-z_]\w*)");
    let django = re(
        &DJANGO,
        r#"^\s*(re_path|path|url)\(\s*[rR]?(['"])(.*?)['"]\s*,\s*([\w\.]+(?:\(\))?)"#,
    );

    let lines: Vec<&str> = text.lines().collect();
    // Variables bound to app/router objects: name -> (framework, prefix)
    let mut objects: HashMap<String, (&'static str, String)> = HashMap::new();
    for l in &lines {
        if let Some(c) = ctor.captures(l) {
            let fw = match &c[2] {
                "Flask" | "Blueprint" | "Quart" => "Flask",
                "Sanic" => "Sanic",
                _ => "FastAPI",
            };
            let prefix = prefix_arg
                .captures(&c[3])
                .map(|p| p[1].to_string())
                .unwrap_or_default();
            objects.insert(c[1].to_string(), (fw, prefix));
        }
    }
    let mut out = Vec::new();
    let is_urls = file.file_name().is_some_and(|n| n == "urls.py");
    for (i, l) in lines.iter().enumerate() {
        if let Some(c) = decorator.captures(l) {
            let obj = c[1].to_string();
            let kind = &c[2];
            let route = c[4].to_string();
            let rest = &c[5];
            let (fw, prefix) = objects.get(&obj).cloned().unwrap_or((
                if matches!(kind, "route") {
                    "Flask"
                } else {
                    "FastAPI"
                },
                String::new(),
            ));
            let methods: Vec<String> = match kind {
                "route" | "api_route" => {
                    let m: Vec<String> = methods_re
                        .captures(rest)
                        .map(|m| {
                            quoted
                                .captures_iter(&m[1])
                                .map(|q| q[1].to_uppercase())
                                .collect()
                        })
                        .unwrap_or_default();
                    if m.is_empty() {
                        vec![if kind == "route" {
                            "GET".into()
                        } else {
                            "ANY".into()
                        }]
                    } else {
                        m
                    }
                }
                "websocket" => vec!["WS".into()],
                k => vec![k.to_uppercase()],
            };
            // The handler is the next `def` after the decorator stack.
            let (handler, line) = lines
                .iter()
                .enumerate()
                .skip(i + 1)
                .take(20)
                .find_map(|(j, l)| def_re.captures(l).map(|d| (d[1].to_string(), j)))
                .unwrap_or_else(|| ("?".into(), i));
            out.push(Endpoint {
                framework: fw,
                methods,
                path: join_route(&prefix, &route),
                handler,
                file: file.to_path_buf(),
                line,
            });
        } else if is_urls {
            if let Some(c) = django.captures(l) {
                let route = c[3].to_string();
                let path = if &c[1] == "path" {
                    format!("/{}", route.trim_start_matches('/'))
                } else {
                    route
                };
                out.push(Endpoint {
                    framework: "Django",
                    methods: vec!["ANY".into()],
                    path,
                    handler: c[4].to_string(),
                    file: file.to_path_buf(),
                    line: i,
                });
            }
        }
    }
    out
}

fn join_route(prefix: &str, route: &str) -> String {
    if prefix.is_empty() {
        return route.to_string();
    }
    format!(
        "{}/{}",
        prefix.trim_end_matches('/'),
        route.trim_start_matches('/')
    )
    .trim_end_matches('/')
    .to_string()
    .replace("//", "/")
}

/// Scans all files, applying `include_router(x, prefix=…)` / `register_blueprint(x, url_prefix=…)` prefixes by variable name.
pub fn scan_project(files: &[(PathBuf, String)]) -> Vec<Endpoint> {
    static INCLUDE: OnceLock<Regex> = OnceLock::new();
    let include = re(
        &INCLUDE,
        r#"\.(?:include_router|register_blueprint)\(\s*(?:[\w\.]+\.)?([A-Za-z_]\w*)\s*,[^)]*?(?:url_prefix|prefix)\s*=\s*['"]([^'"]*)['"]"#,
    );
    let mut mount: HashMap<String, String> = HashMap::new();
    for (_, text) in files {
        for c in include.captures_iter(text) {
            mount.insert(c[1].to_string(), c[2].to_string());
        }
    }
    let mut out = Vec::new();
    for (path, text) in files {
        let mut eps = scan_file(path, text);
        if !mount.is_empty() {
            // Re-derive the router variable of each decorator to apply its mount prefix.
            let decorator = re(
                &DECORATOR,
                r#"^\s*@\s*([A-Za-z_][\w]*)\.(route|get|post|put|delete|patch|head|options|api_route|websocket)\(\s*(?:rule\s*=\s*|path\s*=\s*)?[rRbBuU]?(['"])(.*?)['"](.*)$"#,
            );
            let lines: Vec<&str> = text.lines().collect();
            for e in &mut eps {
                if e.framework == "Django" {
                    continue;
                }
                let var = (0..=e.line).rev().take(25).find_map(|k| {
                    lines
                        .get(k)
                        .and_then(|l| decorator.captures(l))
                        .map(|c| c[1].to_string())
                });
                if let Some(p) = var.and_then(|v| mount.get(&v)) {
                    e.path = join_route(p, &e.path);
                }
            }
        }
        out.extend(eps);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.methods.cmp(&b.methods)));
    out
}

/// A request skeleton for the HTTP Client (`.http` syntax).
pub fn http_request(e: &Endpoint, base_url: &str) -> String {
    let method = match e.methods.first().map(String::as_str) {
        Some("ANY") | Some("WS") | None => "GET",
        Some(m) => m,
    };
    // `{id}` (FastAPI) and `<int:id>` (Flask) placeholders become HTTP Client variables.
    let mut path = String::new();
    let mut chars = e.path.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '<' => {
                let inner: String = chars.by_ref().take_while(|&c| c != '>').collect();
                let name = inner.rsplit(':').next().unwrap_or("value");
                path.push_str(&format!("{{{{{name}}}}}"));
            }
            '{' => {
                let inner: String = chars.by_ref().take_while(|&c| c != '}').collect();
                let name = inner.split(':').next().unwrap_or("value");
                path.push_str(&format!("{{{{{name}}}}}"));
            }
            c => path.push(c),
        }
    }
    let mut req = format!(
        "### {} {}\n{} {}{}\n",
        e.handler,
        e.path,
        method,
        base_url.trim_end_matches('/'),
        path
    );
    if matches!(method, "POST" | "PUT" | "PATCH") {
        req.push_str("Content-Type: application/json\n\n{}\n");
    }
    req
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flask_routes_with_methods_and_blueprint_prefix() {
        let src = "from flask import Flask, Blueprint\napp = Flask(__name__)\nbp = Blueprint('api', __name__, url_prefix='/api')\n\n@app.route('/')\ndef index():\n    return 'hi'\n\n@bp.route('/items/<int:item_id>', methods=['GET', 'DELETE'])\n@login_required\ndef item(item_id):\n    pass\n\n@app.post('/login')\ndef login():\n    pass\n";
        let eps = scan_file(Path::new("app.py"), src);
        assert_eq!(eps.len(), 3);
        assert_eq!(
            (
                eps[0].path.as_str(),
                eps[0].methods.clone(),
                eps[0].handler.as_str(),
                eps[0].line
            ),
            ("/", vec!["GET".to_string()], "index", 5)
        );
        assert_eq!(
            (
                eps[1].path.as_str(),
                eps[1].methods.clone(),
                eps[1].handler.as_str()
            ),
            (
                "/api/items/<int:item_id>",
                vec!["GET".to_string(), "DELETE".to_string()],
                "item"
            )
        );
        assert_eq!(
            (eps[2].framework, eps[2].methods[0].as_str()),
            ("Flask", "POST")
        );
    }

    #[test]
    fn fastapi_routers_and_include_prefix() {
        let main = "from fastapi import FastAPI\nfrom . import users\napp = FastAPI()\napp.include_router(users.router, prefix='/users')\n\n@app.get('/health')\nasync def health():\n    return {}\n";
        let users = "from fastapi import APIRouter\nrouter = APIRouter(prefix='/v1')\n\n@router.get('/{user_id}')\nasync def get_user(user_id: int):\n    ...\n\n@router.websocket('/ws')\nasync def ws(sock):\n    ...\n";
        let eps = scan_project(&[
            (PathBuf::from("main.py"), main.into()),
            (PathBuf::from("users.py"), users.into()),
        ]);
        let paths: Vec<(String, String)> = eps
            .iter()
            .map(|e| (e.methods.join(","), e.path.clone()))
            .collect();
        assert_eq!(
            paths,
            vec![
                ("GET".to_string(), "/health".to_string()),
                ("WS".to_string(), "/users/v1/ws".to_string()),
                ("GET".to_string(), "/users/v1/{user_id}".to_string())
            ]
        );
        assert!(eps.iter().all(|e| e.framework == "FastAPI"));
    }

    #[test]
    fn django_urlconf() {
        let src = "from django.urls import path, re_path\nfrom . import views\n\nurlpatterns = [\n    path('articles/<int:year>/', views.year_archive, name='year'),\n    re_path(r'^about/$', views.AboutView.as_view()),\n]\n";
        let eps = scan_file(Path::new("blog/urls.py"), src);
        assert_eq!(eps.len(), 2);
        assert_eq!(
            (eps[0].path.as_str(), eps[0].handler.as_str(), eps[0].line),
            ("/articles/<int:year>/", "views.year_archive", 4)
        );
        assert_eq!(eps[1].handler, "views.AboutView.as_view()");
        assert!(
            scan_file(Path::new("other.py"), src).is_empty(),
            "only urls.py files are URLconfs"
        );
    }

    #[test]
    fn http_request_skeletons() {
        let e = Endpoint {
            framework: "Flask",
            methods: vec!["POST".into()],
            path: "/items/<int:item_id>".into(),
            handler: "item".into(),
            file: PathBuf::new(),
            line: 0,
        };
        assert_eq!(http_request(&e, "http://127.0.0.1:5000/"), "### item /items/<int:item_id>\nPOST http://127.0.0.1:5000/items/{{item_id}}\nContent-Type: application/json\n\n{}\n");
        let f = Endpoint {
            framework: "FastAPI",
            methods: vec!["GET".into()],
            path: "/users/{user_id}".into(),
            handler: "get_user".into(),
            file: PathBuf::new(),
            line: 0,
        };
        assert!(http_request(&f, "http://localhost:8000")
            .contains("GET http://localhost:8000/users/{{user_id}}\n"));
    }
}
