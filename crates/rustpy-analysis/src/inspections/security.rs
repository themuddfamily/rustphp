//! Security weak warnings (`PySecurity*`): dangerous calls and hardcoded secrets.

use std::sync::Arc;

use rustpy_core::Severity;
use rustpy_syntax::ast::{self, AstNode};
use rustpy_syntax::SyntaxKind;

use super::Sink;
use rustpy_semantic::db::FileInfo;

const SECRET_WORDS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "secret",
    "token",
    "api_key",
    "apikey",
    "private_key",
    "access_key",
    "auth_key",
    "client_secret",
];
const NOT_SECRET_SUFFIXES: &[&str] = &[
    "_name",
    "_header",
    "_field",
    "_param",
    "_file",
    "_path",
    "_url",
    "_env",
    "_prefix",
    "_type",
    "_label",
    "_key_name",
    "_var",
    "_option",
    "_arg",
    "_help",
    "_prompt",
    "_title",
    "_message",
    "_msg",
    "_text",
    "_format",
    "_pattern",
    "_regex",
    "_re",
];

pub(super) fn run(file: &Arc<FileInfo>, sink: &mut Sink) {
    let root = file.parse.syntax_node();
    for node in root.descendants() {
        match node.kind() {
            SyntaxKind::CALL_EXPR => {
                if let Some(call) = ast::CallExpr::cast(node.clone()) {
                    check_call(&call, sink);
                }
            }
            SyntaxKind::ASSIGN_STMT => {
                if let Some(a) = ast::AssignStmt::cast(node.clone()) {
                    if let Some(v) = a.value() {
                        for t in a.targets() {
                            let name = match &t {
                                ast::Expr::Name(n) => n.name_text(),
                                ast::Expr::Attribute(at) => at.attr_text(),
                                _ => continue,
                            };
                            check_secret(&name, &v, sink);
                        }
                    }
                }
            }
            SyntaxKind::ANN_ASSIGN_STMT => {
                if let Some(a) = ast::AnnAssignStmt::cast(node.clone()) {
                    if let (Some(ast::Expr::Name(n)), Some(v)) = (a.target(), a.value()) {
                        check_secret(&n.name_text(), &v, sink);
                    }
                }
            }
            _ => {}
        }
    }
}

fn callee_names(call: &ast::CallExpr) -> (String, String) {
    match call.callee() {
        Some(ast::Expr::Name(n)) => (String::new(), n.name_text()),
        Some(ast::Expr::Attribute(a)) => (
            a.object()
                .map(|o| o.syntax().text().to_string())
                .unwrap_or_default(),
            a.attr_text(),
        ),
        _ => (String::new(), String::new()),
    }
}

fn keyword<'a>(args: &'a [ast::AnyArg], name: &str) -> Option<&'a ast::KeywordArg> {
    args.iter().find_map(|a| match a {
        ast::AnyArg::Keyword(k) if k.name_text() == name => Some(k),
        _ => None,
    })
}

fn is_string_literal(e: &ast::Expr) -> bool {
    matches!(
        e.clone().unparen(),
        ast::Expr::String(_) | ast::Expr::ConcatString(_)
    )
}

fn check_call(call: &ast::CallExpr, sink: &mut Sink) {
    let (obj, name) = callee_names(call);
    let args: Vec<ast::AnyArg> = call
        .arg_list()
        .map(|l| l.args().collect())
        .unwrap_or_default();
    let first = args.first().and_then(|a| a.value());
    let range = call
        .callee()
        .map(|c| c.text_range())
        .unwrap_or(call.text_range());
    match (obj.as_str(), name.as_str()) {
        ("", "eval" | "exec") => {
            if first.as_ref().is_some_and(|f| !is_string_literal(f)) {
                sink.push(
                    range,
                    Severity::WeakWarning,
                    "PySecurityEval",
                    format!("Use of '{name}' with a non-literal argument is a security risk"),
                    Vec::new(),
                );
            }
        }
        (_, "run" | "call" | "check_call" | "check_output" | "Popen")
            if obj == "subprocess" || obj.is_empty() =>
        {
            if let Some(k) = keyword(&args, "shell") {
                if k.value().map(|v| v.syntax().text().to_string()) == Some("True".into()) {
                    sink.push(
                        k.text_range(),
                        Severity::WeakWarning,
                        "PySecurityShellInjection",
                        "subprocess call with shell=True may allow shell injection",
                        Vec::new(),
                    );
                }
            }
        }
        ("pickle" | "cPickle" | "marshal" | "shelve" | "dill", "load" | "loads") => {
            sink.push(
                range,
                Severity::WeakWarning,
                "PySecurityUnsafeDeserialization",
                format!("Deserializing untrusted data with {obj}.{name} is a security risk"),
                Vec::new(),
            );
        }
        ("yaml", "load") => {
            if keyword(&args, "Loader").is_none() {
                sink.push(
                    range,
                    Severity::WeakWarning,
                    "PySecurityUnsafeDeserialization",
                    "yaml.load without an explicit Loader is unsafe; use yaml.safe_load",
                    Vec::new(),
                );
            }
        }
        ("tempfile", "mktemp") => sink.push(
            range,
            Severity::WeakWarning,
            "PySecurityTempfile",
            "tempfile.mktemp is insecure; use mkstemp or NamedTemporaryFile",
            Vec::new(),
        ),
        ("os", "system" | "popen") => sink.push(
            range,
            Severity::WeakWarning,
            "PySecurityOsSystem",
            format!("os.{name} runs a shell; prefer subprocess.run with a list of arguments"),
            Vec::new(),
        ),
        _ => {}
    }
    for a in &args {
        if let ast::AnyArg::Keyword(k) = a {
            if let Some(v) = k.value() {
                check_secret(&k.name_text(), &v, sink);
            }
        }
    }
}

fn check_secret(name: &str, value: &ast::Expr, sink: &mut Sink) {
    let lower = name.to_lowercase();
    if !SECRET_WORDS.iter().any(|w| lower.contains(w))
        || NOT_SECRET_SUFFIXES.iter().any(|s| lower.ends_with(s))
    {
        return;
    }
    let ast::Expr::String(s) = value.clone().unparen() else {
        return;
    };
    if s.is_bytes() {
        return;
    }
    let v = s.value();
    let placeholder = v.trim().is_empty()
        || v.starts_with('<')
        || v.starts_with('{')
        || v.starts_with('$')
        || v.chars()
            .all(|c| c == '*' || c == 'x' || c == 'X' || c == '.')
        || v.eq_ignore_ascii_case("changeme")
        || v.eq_ignore_ascii_case("none");
    if placeholder {
        return;
    }
    sink.push(
        value.text_range(),
        Severity::WeakWarning,
        "PySecurityHardcodedSecret",
        format!("Hardcoded secret '{name}' in source code"),
        Vec::new(),
    );
}
