//! Security checks (roadmap "Security (P4)"): `eval` of dynamic code and
//! `assert()` with a string, `unserialize()` without `allowed_classes`,
//! shell commands built from interpolated or concatenated variables,
//! `extract()` of request data, SQL built by concatenating superglobals,
//! `md5`/`sha1` for passwords, non-cryptographic randomness for tokens,
//! disabled TLS verification (cURL, Guzzle, stream contexts), and
//! hardcoded credentials (the secrets detector of the Python inspections).

use rustphp_core::TextRange;
use rustphp_syntax::php::ast::{self, Expr, PhpAstNode};
use rustphp_syntax::php::{PhpSyntaxNode, PhpTokenKind as T};

use super::registry::*;
use super::smells::trimmed;
use super::{kind, name_text, Cx, N};
use crate::inspections::secret_names::{is_placeholder_secret, is_secret_name};

const SUPERGLOBALS: &[&str] = &[
    "$_GET",
    "$_POST",
    "$_REQUEST",
    "$_COOKIE",
    "$_FILES",
    "$_SERVER",
];
const SHELL: &[&str] = &[
    "exec",
    "shell_exec",
    "system",
    "passthru",
    "popen",
    "proc_open",
    "pcntl_exec",
];

/// Whether `node` builds a string from variables (interpolation or `.`),
/// not escaped with `escapeshellarg()` / `escapeshellcmd()`.
fn dynamic_string(node: &PhpSyntaxNode) -> bool {
    let has_variable = node.descendants().any(|d| {
        matches!(
            kind(&d),
            Some(N::Variable | N::PropertyFetch | N::ArrayDimFetch)
        ) && !d.ancestors().any(|a| {
            ast::FuncCall::cast(a)
                .and_then(|c| c.name())
                .is_some_and(|n| {
                    let n = name_text(n.syntax()).to_ascii_lowercase();
                    n.ends_with("escapeshellarg") || n.ends_with("escapeshellcmd")
                })
        })
    });
    let builds = matches!(
        kind(node),
        Some(N::InterpolatedString | N::Heredoc | N::ShellExec)
    ) || (kind(node) == Some(N::BinaryExpr)
        && ast::BinaryExpr::cast(node.clone())
            .and_then(|b| b.op())
            .is_some_and(|o| o.kind().token() == Some(T::Dot)));
    builds && has_variable
}

fn literal_text(expr: &Expr) -> Option<String> {
    let Expr::Literal(l) = expr else { return None };
    let token = l.token()?;
    if token.kind().token() != Some(T::ConstantEncapsedString) {
        return None;
    }
    let t = token.text();
    Some(t[1..t.len().saturating_sub(1)].to_string())
}

fn is_false(expr: &Expr) -> bool {
    let text = expr.syntax().text().to_string().trim().to_ascii_lowercase();
    text == "false" || text == "0"
}

impl Cx<'_> {
    pub(super) fn security(&mut self, node: &PhpSyntaxNode) {
        match kind(node) {
            Some(N::EvalExpr) => {
                let arg = node
                    .descendants()
                    .skip(1)
                    .filter(|d| !matches!(kind(d), Some(N::ParenExpr | N::ArgList | N::Arg)))
                    .find_map(Expr::cast);
                if arg.as_ref().is_some_and(|a| literal_text(a).is_none()) {
                    self.problem(
                        SECURITY_EVAL,
                        super::first_token(node).map_or(node.text_range(), |t| t.text_range()),
                        "'eval()' of dynamic code can execute injected code".into(),
                    );
                }
            }
            Some(N::FuncCall) => self.security_call(node),
            Some(N::ShellExec) => {
                if dynamic_string(node) {
                    self.problem(
                        SECURITY_SHELL,
                        node.text_range(),
                        "Shell command built from variables: escape them with escapeshellarg()"
                            .into(),
                    );
                }
            }
            Some(N::BinaryExpr | N::InterpolatedString | N::Heredoc) => {
                self.sql_concatenation(node)
            }
            Some(N::ArrayItem) => {
                self.tls_option(node);
                self.check_array_secret(node);
            }
            Some(N::AssignExpr) => self.secret_assignment(node),
            Some(N::PropertyItem | N::ConstItem) => self.secret_declaration(node),
            _ => {}
        }
    }

    fn security_call(&mut self, node: &PhpSyntaxNode) {
        let Some(call) = ast::FuncCall::cast(node.clone()) else {
            return;
        };
        let Some(name) = call.name() else { return };
        let lower = name_text(name.syntax())
            .trim_start_matches('\\')
            .to_ascii_lowercase();
        let args: Vec<ast::Arg> = call.args().map(|a| a.args().collect()).unwrap_or_default();
        let value = |i: usize| args.get(i).and_then(|a| a.value());
        let range = name.syntax().text_range();
        match lower.as_str() {
            "eval" => {
                if value(0).as_ref().is_some_and(|v| literal_text(v).is_none()) {
                    self.problem(
                        SECURITY_EVAL,
                        range,
                        "'eval()' of dynamic code can execute injected code".into(),
                    );
                }
            }
            "assert" => {
                if value(0).as_ref().and_then(literal_text).is_some() {
                    self.problem(
                        SECURITY_EVAL,
                        range,
                        "'assert()' with a string evaluates it as code".into(),
                    );
                }
            }
            "unserialize" if args.len() == 1 && !args[0].is_spread() => {
                let edits = call
                    .args()
                    .and_then(|a| ast::token(a.syntax(), T::RParen))
                    .map(|c| {
                        vec![(
                            TextRange::empty(c.text_range().start()),
                            ", ['allowed_classes' => false]".to_string(),
                        )]
                    })
                    .unwrap_or_default();
                self.fix(
                    SECURITY_UNSERIALIZE,
                    range,
                    "'unserialize()' without 'allowed_classes' can instantiate arbitrary objects"
                        .into(),
                    "Add ['allowed_classes' => false]",
                    edits,
                );
            }
            l if SHELL.contains(&l) => {
                if value(0).is_some_and(|v| dynamic_string(v.syntax())) {
                    self.problem(
                        SECURITY_SHELL,
                        range,
                        format!("'{l}()' with a command built from variables: escape them with escapeshellarg()"),
                    );
                }
            }
            "extract" => {
                if value(0).is_some_and(|v| {
                    let text = v.syntax().text().to_string();
                    SUPERGLOBALS.iter().any(|g| text.trim() == *g)
                }) {
                    self.problem(
                        SECURITY_EXTRACT,
                        range,
                        "'extract()' of request data lets the client overwrite any variable".into(),
                    );
                }
            }
            "md5" | "sha1" | "crc32" => {
                if value(0).is_some_and(|v| {
                    v.syntax()
                        .text()
                        .to_string()
                        .to_ascii_lowercase()
                        .contains("pass")
                }) {
                    self.problem(
                        SECURITY_WEAK_HASH,
                        range,
                        format!("'{lower}()' is not suitable for passwords: use password_hash()"),
                    );
                }
            }
            "rand" | "mt_rand" | "uniqid" | "lcg_value" | "str_shuffle" => {
                self.insecure_random(node, &lower)
            }
            "curl_setopt" => {
                let option = value(1).map(|v| v.syntax().text().to_string().trim().to_string());
                if matches!(
                    option.as_deref(),
                    Some("CURLOPT_SSL_VERIFYPEER" | "CURLOPT_SSL_VERIFYHOST")
                ) && value(2).as_ref().is_some_and(is_false)
                {
                    self.problem(
                        SECURITY_TLS,
                        node.text_range(),
                        "TLS certificate verification is disabled".into(),
                    );
                }
            }
            _ => {}
        }
    }

    fn insecure_random(&mut self, node: &PhpSyntaxNode, name: &str) {
        let target = node.ancestors().skip(1).find_map(|a| match kind(&a) {
            Some(N::AssignExpr) => a.first_child().map(|t| trimmed(&t).1),
            Some(N::ReturnStmt) => a
                .ancestors()
                .find(|f| matches!(kind(f), Some(N::FunctionDecl | N::MethodDecl)))
                .and_then(|f| f.children().find(|c| kind(c) == Some(N::Identifier)))
                .map(|i| i.text().to_string()),
            Some(N::ExprStmt | N::Block) => Some(String::new()),
            _ => None,
        });
        let Some(target) = target else { return };
        let lower = target.to_ascii_lowercase();
        if [
            "token", "secret", "nonce", "salt", "password", "csrf", "otp",
        ]
        .iter()
        .any(|w| lower.contains(w))
        {
            self.problem(
                SECURITY_RANDOM,
                node.text_range(),
                format!(
                    "'{name}()' is predictable: use random_bytes() or random_int() for secrets"
                ),
            );
        }
    }

    fn sql_concatenation(&mut self, node: &PhpSyntaxNode) {
        if node
            .parent()
            .is_some_and(|p| kind(&p) == Some(N::BinaryExpr))
        {
            return;
        }
        if kind(node) == Some(N::BinaryExpr)
            && !ast::BinaryExpr::cast(node.clone())
                .and_then(|b| b.op())
                .is_some_and(|o| o.kind().token() == Some(T::Dot))
        {
            return;
        }
        let text = node.text().to_string();
        let lower = text
            .trim_start_matches(['"', '\'', ' '])
            .trim_start()
            .to_ascii_lowercase();
        let sql = ["select ", "insert ", "update ", "delete ", "replace "]
            .iter()
            .any(|k| lower.starts_with(k))
            || lower.starts_with("<<<")
                && ["select ", "insert ", "update ", "delete "]
                    .iter()
                    .any(|k| lower.contains(k));
        if !sql {
            return;
        }
        let tainted = node.descendants().any(|d| {
            kind(&d) == Some(N::Variable)
                && SUPERGLOBALS.contains(&d.text().to_string().trim())
                && !d
                    .ancestors()
                    .any(|a| kind(&a) == Some(N::FuncCall) || kind(&a) == Some(N::CastExpr))
        });
        if tainted {
            self.problem(
                SECURITY_SQL,
                node.text_range(),
                "SQL built from request data: use a prepared statement with bound parameters"
                    .into(),
            );
        }
    }

    fn tls_option(&mut self, node: &PhpSyntaxNode) {
        let Some(item) = ast::ArrayItem::cast(node.clone()) else {
            return;
        };
        let (Some(key), Some(value)) = (item.key(), item.value()) else {
            return;
        };
        let key_text = literal_text(&key)
            .unwrap_or_else(|| key.syntax().text().to_string().trim().to_string());
        let disabled = match key_text.as_str() {
            "verify"
            | "verify_peer"
            | "verify_peer_name"
            | "CURLOPT_SSL_VERIFYPEER"
            | "CURLOPT_SSL_VERIFYHOST" => is_false(&value),
            _ => false,
        };
        if disabled {
            self.problem(
                SECURITY_TLS,
                node.text_range(),
                "TLS certificate verification is disabled".into(),
            );
        }
    }

    fn secret_assignment(&mut self, node: &PhpSyntaxNode) {
        let Some(assign) = ast::AssignExpr::cast(node.clone()) else {
            return;
        };
        let (Some(target), Some(value)) = (assign.target(), assign.value()) else {
            return;
        };
        let name = match &target {
            Expr::Variable(v) => v.name(),
            Expr::PropertyFetch(p) => p.name().map(|n| n.name()).unwrap_or_default(),
            Expr::ArrayDimFetch(_) => {
                let key = target.syntax().children().nth(1).and_then(Expr::cast);
                key.as_ref().and_then(literal_text).unwrap_or_default()
            }
            _ => return,
        };
        self.check_secret(&name, &value);
    }

    fn secret_declaration(&mut self, node: &PhpSyntaxNode) {
        let (name, value) = match kind(node) {
            Some(N::PropertyItem) => {
                let Some(item) = ast::PropertyItem::cast(node.clone()) else {
                    return;
                };
                (item.name().unwrap_or_default(), item.default())
            }
            _ => {
                let Some(item) = ast::ConstItem::cast(node.clone()) else {
                    return;
                };
                (
                    item.name().map(|n| n.name()).unwrap_or_default(),
                    item.value(),
                )
            }
        };
        if let Some(value) = value {
            self.check_secret(&name, &value);
        }
    }

    fn check_array_secret(&mut self, node: &PhpSyntaxNode) {
        if let Some(item) = ast::ArrayItem::cast(node.clone()) {
            if let (Some(key), Some(value)) = (item.key(), item.value()) {
                if let Some(name) = literal_text(&key) {
                    self.check_secret(&name, &value);
                }
            }
        }
    }

    fn check_secret(&mut self, name: &str, value: &Expr) {
        // camelCase → snake_case, so `passwordField` reads as `password_field`.
        // `API_KEY` is already snake case; only mixed-case names are split.
        let snake = if name.chars().any(|c| c.is_ascii_lowercase()) {
            let mut snake = String::new();
            for c in name.chars() {
                if c.is_ascii_uppercase() && !snake.is_empty() {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            }
            snake
        } else {
            name.to_ascii_lowercase()
        };
        // `$passwordHint`, `'token' => 'This token is invalid.'`: names that
        // describe a secret and values that read as prose are not secrets.
        const DESCRIPTIVE: &[&str] = &[
            "_hint",
            "_table",
            "_algorithm",
            "_algo",
            "_policy",
            "_length",
            "_class",
            "_form",
            "_placeholder",
            "_description",
        ];
        // `':secret:'` (an emoji map key) is not a variable-like name.
        // `'setPassword' => 'bool'` (a method-name key) names an accessor.
        const ACCESSOR: &[&str] = &["set_", "get_", "has_", "is_"];
        if !is_secret_name(&snake)
            || DESCRIPTIVE.iter().any(|d| snake.ends_with(d))
            || ACCESSOR.iter().any(|a| snake.starts_with(a))
            || !name.chars().all(|c| c.is_alphanumeric() || c == '_')
        {
            return;
        }
        let Some(text) = literal_text(value) else {
            return;
        };
        // Eloquent `casts()`: `'password' => 'hashed'` names a cast, not a value.
        const CASTS: &[&str] = &["hashed", "encrypted", "string", "datetime", "boolean"];
        if is_placeholder_secret(&text)
            || CASTS.contains(&text.as_str())
            || text.len() < 4
            || text.contains(char::is_whitespace)
            || looks_like_identifier(&text)
        {
            return;
        }
        if super::signature::is_stub_path(self.path) {
            return;
        }
        self.problem(
            SECURITY_SECRET,
            value.syntax().text_range(),
            format!("Hardcoded secret '{name}' in source code"),
        );
    }
}

/// `const PASSWORD_RESET = 'passwords.reset'`, `'token' => 'tokenUsage'`,
/// `'password' => 'FTP_PASS'`: a digit-free identifier, dotted key, camelCase
/// name, boolean word or UUID-shaped error code is a key, not a credential.
fn looks_like_identifier(text: &str) -> bool {
    if text.eq_ignore_ascii_case("true") || text.eq_ignore_ascii_case("false") {
        return true;
    }
    if text.starts_with('[') {
        return true;
    }
    let uuid = text.len() == 36
        && text.char_indices().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == '-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
    if uuid {
        return true;
    }
    if text.chars().any(|c| c.is_ascii_digit())
        || !text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
    {
        return false;
    }
    let camel = text.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && text.chars().skip(1).any(|c| c.is_ascii_uppercase());
    text.contains(['_', '.']) || camel
}
