//! Lowers the native PHP CST to the normalized `nikic/php-parser` (v5) AST
//! that `support/php/nikic_dump.php` writes: every node is
//! `[type, subnodes…]` in nikic's sub-node order, lists are `["[]", …]`,
//! positions and comments are dropped and `Stmt_Nop` is omitted.

use rowan::NodeOrToken;
use rustphp_syntax::php::ast::{significant_tokens, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};
use serde_json::{json, Value};

type R = Result<Value, String>;

fn list(items: Vec<Value>) -> Value {
    let mut v = vec![json!("[]")];
    v.extend(items);
    Value::Array(v)
}

fn node(ty: &str, subnodes: Vec<Value>) -> Value {
    let mut v = vec![json!(ty)];
    v.extend(subnodes);
    Value::Array(v)
}

fn kind_of(n: &PhpSyntaxNode) -> N {
    n.kind().node().unwrap_or(N::Error)
}

fn tok_kind(t: &PhpSyntaxToken) -> Option<T> {
    t.kind().token()
}

fn first_tok(n: &PhpSyntaxNode) -> Option<PhpSyntaxToken> {
    significant_tokens(n).next()
}

fn has_tok(n: &PhpSyntaxNode, kind: T) -> bool {
    significant_tokens(n).any(|t| t.kind() == kind)
}

fn child_of(n: &PhpSyntaxNode, kind: N) -> Option<PhpSyntaxNode> {
    n.children().find(|c| kind_of(c) == kind)
}

fn children_of(n: &PhpSyntaxNode, kind: N) -> Vec<PhpSyntaxNode> {
    n.children().filter(|c| kind_of(c) == kind).collect()
}

fn is_expr(kind: N) -> bool {
    rustphp_syntax::php::ast::Expr::can_cast(kind.into())
}

fn exprs_of(n: &PhpSyntaxNode) -> Vec<PhpSyntaxNode> {
    n.children().filter(|c| is_expr(kind_of(c))).collect()
}

fn is_amp(t: &PhpSyntaxToken) -> bool {
    matches!(
        tok_kind(t),
        Some(T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg)
    )
}

fn by_ref(n: &PhpSyntaxNode) -> bool {
    significant_tokens(n).any(|t| is_amp(&t))
}

fn opt(v: Option<Value>) -> Value {
    v.unwrap_or(Value::Null)
}

// ----- strings and numbers --------------------------------------------------------

fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(A[(n >> 18) as usize & 63] as char);
        out.push(A[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            A[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            A[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

fn bytes_value(bytes: Vec<u8>) -> Value {
    match String::from_utf8(bytes) {
        Ok(s) => json!(s),
        Err(e) => json!(format!("b64:{}", b64(e.as_bytes()))),
    }
}

/// PHP double-quoted escape sequences (`quote`: the delimiter that `\`
/// escapes, if any).
fn unescape_double(s: &[u8], quote: Option<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c != b'\\' || i + 1 >= s.len() {
            out.push(c);
            i += 1;
            continue;
        }
        let n = s[i + 1];
        match n {
            b'\\' => {
                out.push(b'\\');
                i += 2;
            }
            b'$' => {
                out.push(b'$');
                i += 2;
            }
            b'n' => {
                out.push(b'\n');
                i += 2;
            }
            b'r' => {
                out.push(b'\r');
                i += 2;
            }
            b't' => {
                out.push(b'\t');
                i += 2;
            }
            b'f' => {
                out.push(0x0c);
                i += 2;
            }
            b'v' => {
                out.push(0x0b);
                i += 2;
            }
            b'e' => {
                out.push(0x1b);
                i += 2;
            }
            b'x' | b'X' if i + 2 < s.len() && s[i + 2].is_ascii_hexdigit() => {
                let mut j = i + 2;
                let mut v = 0u32;
                while j < s.len() && j < i + 4 && s[j].is_ascii_hexdigit() {
                    v = v * 16 + (s[j] as char).to_digit(16).unwrap();
                    j += 1;
                }
                out.push(v as u8);
                i = j;
            }
            b'0'..=b'7' => {
                let mut j = i + 1;
                let mut v = 0u32;
                while j < s.len() && j < i + 4 && (b'0'..=b'7').contains(&s[j]) {
                    v = v * 8 + u32::from(s[j] - b'0');
                    j += 1;
                }
                out.push((v & 0xff) as u8);
                i = j;
            }
            b'u' if s.get(i + 2) == Some(&b'{') => {
                let close = s[i + 3..].iter().position(|&b| b == b'}');
                match close {
                    Some(len)
                        if len > 0 && s[i + 3..i + 3 + len].iter().all(u8::is_ascii_hexdigit) =>
                    {
                        let hex = std::str::from_utf8(&s[i + 3..i + 3 + len]).unwrap();
                        let cp = u32::from_str_radix(hex, 16).unwrap_or(0);
                        out.extend(utf8_encode(cp));
                        i = i + 3 + len + 1;
                    }
                    _ => {
                        out.push(b'\\');
                        i += 1;
                    }
                }
            }
            q if Some(q) == quote => {
                out.push(q);
                i += 2;
            }
            _ => {
                out.push(b'\\');
                i += 1;
            }
        }
    }
    out
}

/// PHP's `\u{…}` encoding (also for code points UTF-8 forbids).
fn utf8_encode(cp: u32) -> Vec<u8> {
    if cp < 0x80 {
        vec![cp as u8]
    } else if cp < 0x800 {
        vec![0xc0 | (cp >> 6) as u8, 0x80 | (cp & 0x3f) as u8]
    } else if cp < 0x10000 {
        vec![
            0xe0 | (cp >> 12) as u8,
            0x80 | ((cp >> 6) & 0x3f) as u8,
            0x80 | (cp & 0x3f) as u8,
        ]
    } else {
        vec![
            0xf0 | (cp >> 18) as u8,
            0x80 | ((cp >> 12) & 0x3f) as u8,
            0x80 | ((cp >> 6) & 0x3f) as u8,
            0x80 | (cp & 0x3f) as u8,
        ]
    }
}

fn unescape_single(s: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == b'\\' && i + 1 < s.len() && (s[i + 1] == b'\\' || s[i + 1] == b'\'') {
            out.push(s[i + 1]);
            i += 2;
        } else {
            out.push(s[i]);
            i += 1;
        }
    }
    out
}

/// A `T_CONSTANT_ENCAPSED_STRING`.
fn string_literal(text: &str) -> Value {
    let b = text.as_bytes();
    let b = if matches!(b.first(), Some(b'b' | b'B')) {
        &b[1..]
    } else {
        b
    };
    if b.len() < 2 {
        return bytes_value(Vec::new());
    }
    let inner = &b[1..b.len() - 1];
    if b[0] == b'\'' {
        bytes_value(unescape_single(inner))
    } else {
        bytes_value(unescape_double(inner, Some(b'"')))
    }
}

fn int_value(text: &str) -> Value {
    let t: String = text.chars().filter(|&c| c != '_').collect();
    let lower = t.to_ascii_lowercase();
    let parse = |digits: &str, radix: u32| -> Value {
        match i64::from_str_radix(digits, radix) {
            Ok(v) => node("Scalar_Int", vec![json!(v)]),
            Err(_) => node("Scalar_Float", vec![float_json(int_as_f64(digits, radix))]),
        }
    };
    if let Some(h) = lower.strip_prefix("0x") {
        parse(h, 16)
    } else if let Some(b) = lower.strip_prefix("0b") {
        parse(b, 2)
    } else if let Some(o) = lower.strip_prefix("0o") {
        parse(o, 8)
    } else if lower.len() > 1 && lower.starts_with('0') {
        // Legacy octal; invalid digits end the number (as `octdec` does).
        let digits: String = lower[1..]
            .chars()
            .take_while(|c| ('0'..='7').contains(c))
            .collect();
        if digits.is_empty() {
            node("Scalar_Int", vec![json!(0)])
        } else {
            parse(&digits, 8)
        }
    } else {
        parse(&lower, 10)
    }
}

fn int_as_f64(digits: &str, radix: u32) -> f64 {
    digits
        .chars()
        .filter_map(|c| c.to_digit(radix))
        .fold(0.0, |acc, d| acc * f64::from(radix) + f64::from(d))
}

fn float_json(v: f64) -> Value {
    if v.is_finite() {
        json!(v)
    } else if v.is_nan() {
        json!(["float", "NAN"])
    } else if v > 0.0 {
        json!(["float", "INF"])
    } else {
        json!(["float", "-INF"])
    }
}

fn float_value(text: &str) -> Value {
    let t: String = text.chars().filter(|&c| c != '_').collect();
    let lower = t.to_ascii_lowercase();
    let v = if let Some(h) = lower.strip_prefix("0x") {
        int_as_f64(h, 16)
    } else if let Some(b) = lower.strip_prefix("0b") {
        int_as_f64(b, 2)
    } else if let Some(o) = lower.strip_prefix("0o") {
        int_as_f64(o, 8)
    } else if lower.len() > 1 && lower.starts_with('0') && lower.chars().all(|c| c.is_ascii_digit())
    {
        let digits: String = lower[1..]
            .chars()
            .take_while(|c| ('0'..='7').contains(c))
            .collect();
        int_as_f64(&digits, 8)
    } else {
        lower.parse::<f64>().unwrap_or(0.0)
    };
    node("Scalar_Float", vec![float_json(v)])
}

// ----- names ---------------------------------------------------------------------------

fn name_from_token(t: &PhpSyntaxToken) -> Value {
    let text = t.text();
    match tok_kind(t) {
        Some(T::NameFullyQualified) => node("Name_FullyQualified", vec![json!(&text[1..])]),
        Some(T::NameRelative) => node("Name_Relative", vec![json!(&text["namespace\\".len()..])]),
        _ => node("Name", vec![json!(text)]),
    }
}

fn name(n: &PhpSyntaxNode) -> R {
    let t = first_tok(n).ok_or("empty name")?;
    Ok(name_from_token(&t))
}

fn identifier(n: &PhpSyntaxNode) -> R {
    let t = first_tok(n).ok_or("empty identifier")?;
    Ok(node("Identifier", vec![json!(t.text())]))
}

const BUILTIN_TYPES: &[&str] = &[
    "bool", "int", "float", "string", "iterable", "void", "object", "null", "false", "mixed",
    "never", "true",
];

fn ty(n: &PhpSyntaxNode) -> R {
    Ok(match kind_of(n) {
        N::NamedType => {
            let name_node = child_of(n, N::Name).ok_or("type without name")?;
            let t = first_tok(&name_node).ok_or("empty type")?;
            match tok_kind(&t) {
                Some(T::Array | T::Callable) => {
                    node("Identifier", vec![json!(t.text().to_ascii_lowercase())])
                }
                Some(T::Static) => node("Name", vec![json!(t.text())]),
                Some(T::String)
                    if BUILTIN_TYPES.contains(&t.text().to_ascii_lowercase().as_str()) =>
                {
                    node("Identifier", vec![json!(t.text().to_ascii_lowercase())])
                }
                _ => name_from_token(&t),
            }
        }
        N::NullableType => node("NullableType", vec![ty(&type_child(n)?)?]),
        N::UnionType => node("UnionType", vec![list(type_children(n)?)]),
        N::IntersectionType => node("IntersectionType", vec![list(type_children(n)?)]),
        k => return Err(format!("not a type: {k:?}")),
    })
}

fn is_type(kind: N) -> bool {
    matches!(
        kind,
        N::NamedType | N::NullableType | N::UnionType | N::IntersectionType
    )
}

fn type_child(n: &PhpSyntaxNode) -> Result<PhpSyntaxNode, String> {
    n.children()
        .find(|c| is_type(kind_of(c)))
        .ok_or_else(|| "missing type".into())
}

fn type_children(n: &PhpSyntaxNode) -> Result<Vec<Value>, String> {
    n.children()
        .filter(|c| is_type(kind_of(c)))
        .map(|c| ty(&c))
        .collect()
}

fn opt_type(n: &PhpSyntaxNode) -> R {
    match n.children().find(|c| is_type(kind_of(c))) {
        Some(t) => ty(&t),
        None => Ok(Value::Null),
    }
}

fn return_type(n: &PhpSyntaxNode) -> R {
    match child_of(n, N::ReturnType) {
        Some(r) => ty(&type_child(&r)?),
        None => Ok(Value::Null),
    }
}

// ----- modifiers, attributes, params ---------------------------------------------------------

fn modifier_flags(n: &PhpSyntaxNode) -> i64 {
    let Some(list) = child_of(n, N::ModifierList) else {
        return 0;
    };
    significant_tokens(&list)
        .map(|t| match tok_kind(&t) {
            Some(T::Public) => 1,
            Some(T::Protected) => 2,
            Some(T::Private) => 4,
            Some(T::Static) => 8,
            Some(T::Abstract) => 16,
            Some(T::Final) => 32,
            Some(T::Readonly) => 64,
            Some(T::PublicSet) => 128,
            Some(T::ProtectedSet) => 256,
            Some(T::PrivateSet) => 512,
            _ => 0,
        })
        .sum()
}

fn attr_groups(n: &PhpSyntaxNode) -> R {
    let mut groups = Vec::new();
    for g in children_of(n, N::AttributeGroup) {
        let mut attrs = Vec::new();
        for a in children_of(&g, N::Attribute) {
            let nm = name(&child_of(&a, N::Name).ok_or("attribute without name")?)?;
            let args = match child_of(&a, N::ArgList) {
                Some(l) => args(&l)?,
                None => list(vec![]),
            };
            attrs.push(node("Attribute", vec![nm, args]));
        }
        groups.push(node("AttributeGroup", vec![list(attrs)]));
    }
    Ok(list(groups))
}

fn params(n: &PhpSyntaxNode) -> R {
    let Some(pl) = child_of(n, N::ParamList) else {
        return Ok(list(vec![]));
    };
    let mut out = Vec::new();
    for p in children_of(&pl, N::Param) {
        let var = significant_tokens(&p)
            .find(|t| t.kind() == T::Variable)
            .ok_or("param without variable")?;
        let default = exprs_of(&p).first().map(expr).transpose()?;
        out.push(node(
            "Param",
            vec![
                attr_groups(&p)?,
                json!(modifier_flags(&p)),
                opt_type(&p)?,
                json!(by_ref(&p)),
                json!(has_tok(&p, T::Ellipsis)),
                node("Expr_Variable", vec![json!(&var.text()[1..])]),
                opt(default),
                hooks(&p)?,
            ],
        ));
    }
    Ok(list(out))
}

fn hooks(n: &PhpSyntaxNode) -> R {
    let Some(hl) = child_of(n, N::PropertyHookList) else {
        return Ok(list(vec![]));
    };
    let mut out = Vec::new();
    for h in children_of(&hl, N::PropertyHook) {
        let body = if let Some(b) = child_of(&h, N::Block) {
            stmt_list(&b)?
        } else if let Some(e) = exprs_of(&h).first() {
            expr(e)?
        } else {
            Value::Null
        };
        let params = if child_of(&h, N::ParamList).is_some() {
            params(&h)?
        } else {
            list(vec![])
        };
        out.push(node(
            "PropertyHook",
            vec![
                attr_groups(&h)?,
                json!(modifier_flags(&h)),
                json!(by_ref(&h)),
                identifier(&child_of(&h, N::Identifier).ok_or("hook without name")?)?,
                params,
                body,
            ],
        ));
    }
    Ok(list(out))
}

fn args(l: &PhpSyntaxNode) -> R {
    let mut out = Vec::new();
    for a in l.children() {
        let name = child_of(&a, N::Identifier)
            .map(|i| identifier(&i))
            .transpose()?;
        match kind_of(&a) {
            N::VariadicPlaceholder => {
                out.push(node("VariadicPlaceholder", vec![]));
                continue;
            }
            N::ArgPlaceholder => {
                out.push(node("ArgPlaceholder", vec![opt(name)]));
                continue;
            }
            N::Arg => {}
            _ => continue,
        }
        let value = exprs_of(&a)
            .first()
            .map(expr)
            .transpose()?
            .ok_or("arg without value")?;
        out.push(node(
            "Arg",
            vec![
                opt(name),
                value,
                json!(false),
                json!(has_tok(&a, T::Ellipsis)),
            ],
        ));
    }
    Ok(list(out))
}

fn args_of(n: &PhpSyntaxNode) -> R {
    match child_of(n, N::ArgList) {
        Some(l) => args(&l),
        None => Ok(list(vec![])),
    }
}

// ----- statements -----------------------------------------------------------------------------

/// The statements of a list node (file, block, alt block, case clause, …).
fn stmt_list(n: &PhpSyntaxNode) -> R {
    let mut out = Vec::new();
    let nodes: Vec<PhpSyntaxNode> = n.children().collect();
    let mut i = 0;
    while i < nodes.len() {
        let c = &nodes[i];
        if kind_of(c) == N::NamespaceDecl && child_of(c, N::Block).is_none() {
            // Unbraced namespace: the following statements belong to it.
            let mut inner = Vec::new();
            let mut j = i + 1;
            while j < nodes.len()
                && !matches!(kind_of(&nodes[j]), N::NamespaceDecl | N::HaltCompilerStmt)
            {
                if let Some(s) = stmt(&nodes[j])? {
                    inner.push(s);
                }
                j += 1;
            }
            let nm = child_of(c, N::Name).map(|n| name(&n)).transpose()?;
            out.push(node("Stmt_Namespace", vec![opt(nm), list(inner)]));
            i = j;
            continue;
        }
        if let Some(s) = stmt(c)? {
            out.push(s);
        }
        i += 1;
    }
    Ok(list(out))
}

/// The statements of a control-flow body: a block, an alternative-syntax
/// block or a single statement.
fn body_stmts(n: &PhpSyntaxNode) -> R {
    match kind_of(n) {
        N::Block | N::AltBlock => stmt_list(n),
        _ => Ok(list(stmt(n)?.into_iter().collect())),
    }
}

/// The body of a node: its first statement-like child after the header.
fn body_of(n: &PhpSyntaxNode) -> R {
    let body = n
        .children()
        .filter(|c| rustphp_syntax::php::ast::Stmt::can_cast(c.kind()) || kind_of(c) == N::AltBlock)
        .last();
    match body {
        Some(b) => body_stmts(&b),
        None => Ok(list(vec![])),
    }
}

fn stmt(n: &PhpSyntaxNode) -> Result<Option<Value>, String> {
    Ok(Some(match kind_of(n) {
        N::EmptyStmt => return Ok(None),
        N::Error => return Err("error node".into()),
        N::ExprStmt => {
            let e = exprs_of(n)
                .first()
                .map(expr)
                .transpose()?
                .ok_or("empty statement")?;
            node("Stmt_Expression", vec![e])
        }
        N::EchoStmt => node(
            "Stmt_Echo",
            vec![list(
                exprs_of(n).iter().map(expr).collect::<Result<_, _>>()?,
            )],
        ),
        N::InlineHtml => node(
            "Stmt_InlineHTML",
            vec![json!(first_tok(n)
                .map(|t| t.text().to_string())
                .unwrap_or_default())],
        ),
        N::NamespaceDecl => {
            let nm = child_of(n, N::Name).map(|n| name(&n)).transpose()?;
            let stmts = match child_of(n, N::Block) {
                Some(b) => stmt_list(&b)?,
                None => list(vec![]),
            };
            node("Stmt_Namespace", vec![opt(nm), stmts])
        }
        N::UseDecl => use_decl(n)?,
        N::ConstDecl => {
            let consts = children_of(n, N::ConstItem)
                .iter()
                .map(const_item)
                .collect::<Result<_, _>>()?;
            node("Stmt_Const", vec![attr_groups(n)?, list(consts)])
        }
        N::FunctionDecl => node(
            "Stmt_Function",
            vec![
                attr_groups(n)?,
                json!(by_ref(n)),
                identifier(&child_of(n, N::Identifier).ok_or("function without name")?)?,
                params(n)?,
                return_type(n)?,
                stmt_list(&child_of(n, N::Block).ok_or("function without body")?)?,
            ],
        ),
        N::ClassDecl => class_node(n, false)?,
        N::InterfaceDecl => node(
            "Stmt_Interface",
            vec![
                attr_groups(n)?,
                identifier(&child_of(n, N::Identifier).ok_or("interface without name")?)?,
                list(clause_names(n, N::ExtendsClause)?),
                members(n)?,
            ],
        ),
        N::TraitDecl => node(
            "Stmt_Trait",
            vec![
                attr_groups(n)?,
                identifier(&child_of(n, N::Identifier).ok_or("trait without name")?)?,
                members(n)?,
            ],
        ),
        N::EnumDecl => {
            let scalar = match child_of(n, N::EnumBackingType) {
                Some(b) => ty(&type_child(&b)?)?,
                None => Value::Null,
            };
            node(
                "Stmt_Enum",
                vec![
                    attr_groups(n)?,
                    identifier(&child_of(n, N::Identifier).ok_or("enum without name")?)?,
                    scalar,
                    list(clause_names(n, N::ImplementsClause)?),
                    members(n)?,
                ],
            )
        }
        N::IfStmt => if_stmt(n)?,
        N::WhileStmt => {
            let cond = expr(exprs_of(n).first().ok_or("while without condition")?)?;
            node("Stmt_While", vec![cond, body_of(n)?])
        }
        N::DoWhileStmt => {
            let body = n
                .children()
                .find(|c| rustphp_syntax::php::ast::Stmt::can_cast(c.kind()))
                .ok_or("do without body")?;
            let cond = expr(exprs_of(n).last().ok_or("do without condition")?)?;
            node("Stmt_Do", vec![body_stmts(&body)?, cond])
        }
        N::ForStmt => {
            let parts: Vec<Value> = children_of(n, N::ForExprList)
                .iter()
                .map(|l| {
                    exprs_of(l)
                        .iter()
                        .map(expr)
                        .collect::<Result<Vec<_>, _>>()
                        .map(list)
                })
                .collect::<Result<_, _>>()?;
            let mut v = parts;
            v.push(body_of(n)?);
            node("Stmt_For", v)
        }
        N::ForeachStmt => foreach(n)?,
        N::SwitchStmt => {
            let cond = expr(exprs_of(n).first().ok_or("switch without condition")?)?;
            let mut cases = Vec::new();
            if let Some(cl) = child_of(n, N::CaseList) {
                for c in children_of(&cl, N::CaseClause) {
                    let cond = if has_tok(&c, T::Case) {
                        Some(expr(exprs_of(&c).first().ok_or("case without value")?)?)
                    } else {
                        None
                    };
                    // The statements after the `case …:` header.
                    let mut stmts = Vec::new();
                    let mut seen_header_expr = !has_tok(&c, T::Case);
                    for s in c.children() {
                        if !seen_header_expr && is_expr(kind_of(&s)) {
                            seen_header_expr = true;
                            continue;
                        }
                        if let Some(v) = stmt(&s)? {
                            stmts.push(v);
                        }
                    }
                    cases.push(node("Stmt_Case", vec![opt(cond), list(stmts)]));
                }
            }
            node("Stmt_Switch", vec![cond, list(cases)])
        }
        N::BreakStmt => node(
            "Stmt_Break",
            vec![opt(exprs_of(n).first().map(expr).transpose()?)],
        ),
        N::ContinueStmt => node(
            "Stmt_Continue",
            vec![opt(exprs_of(n).first().map(expr).transpose()?)],
        ),
        N::ReturnStmt => node(
            "Stmt_Return",
            vec![opt(exprs_of(n).first().map(expr).transpose()?)],
        ),
        N::GlobalStmt => node(
            "Stmt_Global",
            vec![list(
                exprs_of(n).iter().map(expr).collect::<Result<_, _>>()?,
            )],
        ),
        N::StaticVarStmt => {
            let vars = children_of(n, N::StaticVar)
                .iter()
                .map(|v| {
                    let var = significant_tokens(v)
                        .find(|t| t.kind() == T::Variable)
                        .ok_or("static without variable")?;
                    let default = exprs_of(v).first().map(expr).transpose()?;
                    Ok(node(
                        "StaticVar",
                        vec![
                            node("Expr_Variable", vec![json!(&var.text()[1..])]),
                            opt(default),
                        ],
                    ))
                })
                .collect::<Result<_, String>>()?;
            node("Stmt_Static", vec![list(vars)])
        }
        N::UnsetStmt => {
            let l = child_of(n, N::ArgList).ok_or("unset without arguments")?;
            let vars = children_of(&l, N::Arg)
                .iter()
                .map(|a| expr(exprs_of(a).first().ok_or("empty unset argument")?))
                .collect::<Result<_, _>>()?;
            node("Stmt_Unset", vec![list(vars)])
        }
        N::DeclareStmt => {
            let items = children_of(n, N::DeclareItem)
                .iter()
                .map(|d| {
                    Ok(node(
                        "DeclareItem",
                        vec![
                            identifier(&child_of(d, N::Identifier).ok_or("declare without key")?)?,
                            expr(exprs_of(d).first().ok_or("declare without value")?)?,
                        ],
                    ))
                })
                .collect::<Result<_, String>>()?;
            let body = n
                .children()
                .filter(|c| {
                    rustphp_syntax::php::ast::Stmt::can_cast(c.kind()) || kind_of(c) == N::AltBlock
                })
                .last();
            let stmts = match body {
                Some(b) if kind_of(&b) == N::EmptyStmt => Value::Null,
                Some(b) => body_stmts(&b)?,
                None => Value::Null,
            };
            node("Stmt_Declare", vec![list(items), stmts])
        }
        N::TryStmt => {
            let body = stmt_list(&child_of(n, N::Block).ok_or("try without body")?)?;
            let catches = children_of(n, N::CatchClause)
                .iter()
                .map(|c| {
                    let types = clause_list_names(c)?;
                    let var = significant_tokens(c)
                        .find(|t| t.kind() == T::Variable)
                        .map(|t| node("Expr_Variable", vec![json!(&t.text()[1..])]));
                    let stmts = stmt_list(&child_of(c, N::Block).ok_or("catch without body")?)?;
                    Ok(node("Stmt_Catch", vec![list(types), opt(var), stmts]))
                })
                .collect::<Result<_, String>>()?;
            let finally = match child_of(n, N::FinallyClause) {
                Some(f) => node(
                    "Stmt_Finally",
                    vec![stmt_list(
                        &child_of(&f, N::Block).ok_or("finally without body")?,
                    )?],
                ),
                None => Value::Null,
            };
            node("Stmt_TryCatch", vec![body, list(catches), finally])
        }
        N::GotoStmt => node(
            "Stmt_Goto",
            vec![identifier(
                &child_of(n, N::Identifier).ok_or("goto without label")?,
            )?],
        ),
        N::LabelStmt => node(
            "Stmt_Label",
            vec![identifier(
                &child_of(n, N::Identifier).ok_or("label without name")?,
            )?],
        ),
        N::HaltCompilerStmt => {
            let remaining = significant_tokens(n)
                .find(|t| t.kind() == T::InlineHtml)
                .map(|t| t.text().to_string())
                .unwrap_or_default();
            node("Stmt_HaltCompiler", vec![json!(remaining)])
        }
        N::Block => node("Stmt_Block", vec![stmt_list(n)?]),
        k => return Err(format!("unexpected statement node {k:?}")),
    }))
}

fn clause_list_names(n: &PhpSyntaxNode) -> Result<Vec<Value>, String> {
    match child_of(n, N::NameList) {
        Some(l) => children_of(&l, N::Name).iter().map(name).collect(),
        None => Ok(vec![]),
    }
}

fn clause_names(n: &PhpSyntaxNode, clause: N) -> Result<Vec<Value>, String> {
    match child_of(n, clause) {
        Some(c) => clause_list_names(&c),
        None => Ok(vec![]),
    }
}

fn const_item(c: &PhpSyntaxNode) -> R {
    Ok(node(
        "Const",
        vec![
            identifier(&child_of(c, N::Identifier).ok_or("const without name")?)?,
            expr(exprs_of(c).first().ok_or("const without value")?)?,
        ],
    ))
}

fn use_decl(n: &PhpSyntaxNode) -> R {
    let ty = if has_tok(n, T::Function) {
        2
    } else if has_tok(n, T::Const) {
        3
    } else {
        1
    };
    let item = |c: &PhpSyntaxNode, inherited: i64| -> R {
        let own = if has_tok(c, T::Function) {
            2
        } else if has_tok(c, T::Const) {
            3
        } else {
            inherited
        };
        let nm = child_of(c, N::Name).ok_or("use without name")?;
        let t = first_tok(&nm).ok_or("empty use name")?;
        let text = t.text().trim_start_matches('\\');
        let alias = child_of(c, N::UseAlias)
            .and_then(|a| child_of(&a, N::Identifier))
            .map(|i| identifier(&i))
            .transpose()?;
        Ok(node(
            "UseItem",
            vec![json!(own), node("Name", vec![json!(text)]), opt(alias)],
        ))
    };
    if let Some(g) = child_of(n, N::GroupUse) {
        let prefix = child_of(&g, N::Name).ok_or("group use without prefix")?;
        let t = first_tok(&prefix).ok_or("empty prefix")?;
        let text = t.text().trim_start_matches('\\');
        let typed = has_tok(n, T::Function) || has_tok(n, T::Const);
        let items = child_of(&g, N::UseClauseList)
            .map(|l| children_of(&l, N::UseClause))
            .unwrap_or_default()
            .iter()
            .map(|c| item(c, if typed { 0 } else { 1 }))
            .collect::<Result<_, _>>()?;
        return Ok(node(
            "Stmt_GroupUse",
            vec![
                json!(if typed { ty } else { 0 }),
                node("Name", vec![json!(text)]),
                list(items),
            ],
        ));
    }
    let items = children_of(n, N::UseClause)
        .iter()
        .map(|c| item(c, 0))
        .collect::<Result<_, _>>()?;
    Ok(node("Stmt_Use", vec![json!(ty), list(items)]))
}

fn class_node(n: &PhpSyntaxNode, anonymous: bool) -> R {
    let name = if anonymous {
        Value::Null
    } else {
        identifier(&child_of(n, N::Identifier).ok_or("class without name")?)?
    };
    let extends = clause_names(n, N::ExtendsClause)?.into_iter().next();
    Ok(node(
        "Stmt_Class",
        vec![
            attr_groups(n)?,
            json!(modifier_flags(n)),
            name,
            opt(extends),
            list(clause_names(n, N::ImplementsClause)?),
            members(n)?,
        ],
    ))
}

fn members(n: &PhpSyntaxNode) -> R {
    let Some(ml) = child_of(n, N::MemberList) else {
        return Ok(list(vec![]));
    };
    let mut out = Vec::new();
    for m in ml.children() {
        out.push(member(&m)?);
    }
    Ok(list(out))
}

fn member(m: &PhpSyntaxNode) -> R {
    Ok(match kind_of(m) {
        N::MethodDecl => node(
            "Stmt_ClassMethod",
            vec![
                attr_groups(m)?,
                json!(modifier_flags(m)),
                json!(by_ref(m)),
                identifier(&child_of(m, N::Identifier).ok_or("method without name")?)?,
                params(m)?,
                return_type(m)?,
                match child_of(m, N::Block) {
                    Some(b) => stmt_list(&b)?,
                    None => Value::Null,
                },
            ],
        ),
        N::PropertyDecl => {
            let props = children_of(m, N::PropertyItem)
                .iter()
                .map(|p| {
                    let var = significant_tokens(p)
                        .find(|t| t.kind() == T::Variable)
                        .ok_or("property without variable")?;
                    let default = exprs_of(p).first().map(expr).transpose()?;
                    Ok(node(
                        "PropertyItem",
                        vec![
                            node("VarLikeIdentifier", vec![json!(&var.text()[1..])]),
                            opt(default),
                        ],
                    ))
                })
                .collect::<Result<_, String>>()?;
            node(
                "Stmt_Property",
                vec![
                    attr_groups(m)?,
                    json!(modifier_flags(m)),
                    opt_type(m)?,
                    list(props),
                    hooks(m)?,
                ],
            )
        }
        N::ClassConstDecl => {
            let consts = children_of(m, N::ConstItem)
                .iter()
                .map(const_item)
                .collect::<Result<_, _>>()?;
            node(
                "Stmt_ClassConst",
                vec![
                    attr_groups(m)?,
                    json!(modifier_flags(m)),
                    opt_type(m)?,
                    list(consts),
                ],
            )
        }
        N::EnumCase => node(
            "Stmt_EnumCase",
            vec![
                attr_groups(m)?,
                identifier(&child_of(m, N::Identifier).ok_or("case without name")?)?,
                opt(exprs_of(m).first().map(expr).transpose()?),
            ],
        ),
        N::TraitUse => {
            let traits = clause_list_names(m)?;
            let mut adaptations = Vec::new();
            if let Some(al) = child_of(m, N::TraitAdaptationList) {
                for a in al.children() {
                    let r = child_of(&a, N::TraitMethodRef).ok_or("adaptation without method")?;
                    let trait_name = child_of(&r, N::Name).map(|n| name(&n)).transpose()?;
                    let method = identifier(&child_of(&r, N::Identifier).ok_or("no method name")?)?;
                    match kind_of(&a) {
                        N::TraitPrecedence => adaptations.push(node(
                            "Stmt_TraitUseAdaptation_Precedence",
                            vec![opt(trait_name), method, list(clause_list_names(&a)?)],
                        )),
                        N::TraitAlias => {
                            let flags = modifier_flags(&a);
                            let new_name = child_of(&a, N::Identifier)
                                .map(|i| identifier(&i))
                                .transpose()?;
                            adaptations.push(node(
                                "Stmt_TraitUseAdaptation_Alias",
                                vec![
                                    opt(trait_name),
                                    method,
                                    if flags == 0 {
                                        Value::Null
                                    } else {
                                        json!(flags)
                                    },
                                    opt(new_name),
                                ],
                            ))
                        }
                        k => return Err(format!("unexpected adaptation {k:?}")),
                    }
                }
            }
            node("Stmt_TraitUse", vec![list(traits), list(adaptations)])
        }
        k => return Err(format!("unexpected member {k:?}")),
    })
}

fn if_stmt(n: &PhpSyntaxNode) -> R {
    let cond = expr(exprs_of(n).first().ok_or("if without condition")?)?;
    let body = n
        .children()
        .find(|c| rustphp_syntax::php::ast::Stmt::can_cast(c.kind()) || kind_of(c) == N::AltBlock)
        .map(|b| body_stmts(&b))
        .transpose()?
        .unwrap_or_else(|| list(vec![]));
    let elseifs = children_of(n, N::ElseIfClause)
        .iter()
        .map(|c| {
            Ok(node(
                "Stmt_ElseIf",
                vec![
                    expr(exprs_of(c).first().ok_or("elseif without condition")?)?,
                    body_of(c)?,
                ],
            ))
        })
        .collect::<Result<_, String>>()?;
    let els = match child_of(n, N::ElseClause) {
        Some(c) => node("Stmt_Else", vec![body_of(&c)?]),
        None => Value::Null,
    };
    Ok(node("Stmt_If", vec![cond, body, list(elseifs), els]))
}

fn foreach(n: &PhpSyntaxNode) -> R {
    let exprs = exprs_of(n);
    let has_key = has_tok(n, T::DoubleArrow);
    let subject = expr(exprs.first().ok_or("foreach without subject")?)?;
    let (key, value) = if has_key {
        (
            Some(exprs.get(1).ok_or("foreach without key")?),
            exprs.get(2),
        )
    } else {
        (None, exprs.get(1))
    };
    let value = value.ok_or("foreach without value")?;
    // `&` before the value target.
    let by_ref = significant_tokens(n).any(|t| is_amp(&t));
    Ok(node(
        "Stmt_Foreach",
        vec![
            subject,
            opt(key.map(target).transpose()?),
            json!(by_ref),
            target(value)?,
            body_of(n)?,
        ],
    ))
}

// ----- expressions -----------------------------------------------------------------------------

/// A destructuring target: array literals become `Expr_List`.
fn target(n: &PhpSyntaxNode) -> R {
    match kind_of(n) {
        N::ArrayExpr | N::ListExpr => array_like(n, true),
        _ => expr(n),
    }
}

/// `[…]`, `array(…)`, `list(…)`.
fn array_like(n: &PhpSyntaxNode, as_list: bool) -> R {
    // Only `[…]` destructuring turns nested arrays into lists (nikic's
    // `fixupArrayDestructuring`); `list(…)` keeps nested `[…]` as arrays.
    let nested_lists = as_list && !has_tok(n, T::List);
    // Slots between commas; empty slots are `null` (lists only).
    let mut slots: Vec<Option<PhpSyntaxNode>> = vec![None];
    let mut depth = 0;
    for el in n.children_with_tokens() {
        match el {
            NodeOrToken::Token(t) => match tok_kind(&t) {
                Some(T::LBracket | T::LParen) => depth += 1,
                Some(T::RBracket | T::RParen) => depth -= 1,
                Some(T::Comma) if depth == 1 => slots.push(None),
                _ => {}
            },
            NodeOrToken::Node(c) if kind_of(&c) == N::ArrayItem => {
                *slots.last_mut().unwrap() = Some(c);
            }
            _ => {}
        }
    }
    // `[a, ]` ends with a trailing comma; `list(a, )` keeps an empty slot.
    if !has_tok(n, T::List) && slots.last().is_some_and(Option::is_none) {
        slots.pop();
    }
    let mut items = Vec::new();
    for slot in slots {
        match slot {
            None => items.push(Value::Null),
            Some(item) => items.push(array_item(&item, nested_lists)?),
        }
    }
    Ok(if as_list {
        node("Expr_List", vec![list(items)])
    } else {
        node("Expr_Array", vec![list(items)])
    })
}

fn array_item(item: &PhpSyntaxNode, as_list: bool) -> R {
    let exprs = exprs_of(item);
    let has_key = has_tok(item, T::DoubleArrow);
    let lower = |e: &PhpSyntaxNode| if as_list { target(e) } else { expr(e) };
    let (key, value) = if has_key {
        (
            Some(expr(&exprs[0])?),
            lower(exprs.get(1).ok_or("item without value")?)?,
        )
    } else {
        (None, lower(exprs.first().ok_or("empty item")?)?)
    };
    Ok(node(
        "ArrayItem",
        vec![
            opt(key),
            value,
            json!(by_ref(item)),
            json!(has_tok(item, T::Ellipsis)),
        ],
    ))
}

fn member_name_value(n: &PhpSyntaxNode, var_like: bool) -> R {
    match kind_of(n) {
        N::Identifier => identifier(n),
        N::Variable if var_like => {
            let t = first_tok(n).ok_or("empty variable")?;
            Ok(node("VarLikeIdentifier", vec![json!(&t.text()[1..])]))
        }
        // `A::$$b` / `A::${expr}`: the name expression.
        N::VariableVariable if var_like => expr(&first_expr(n)?),
        N::ParenExpr => expr(exprs_of(n).first().ok_or("empty member name")?),
        _ => expr(n),
    }
}

/// The class part of a static access / `new` / `instanceof`.
fn class_part(n: &PhpSyntaxNode) -> R {
    match kind_of(n) {
        N::Name => name(n),
        _ => expr(n),
    }
}

/// The member name child (after `->` / `::`): the last child node that is
/// not the arguments.
fn member_child(n: &PhpSyntaxNode) -> Result<PhpSyntaxNode, String> {
    n.children()
        .filter(|c| kind_of(c) != N::ArgList)
        .nth(1)
        .ok_or_else(|| "missing member name".into())
}

fn binary_type(op: T) -> Option<&'static str> {
    Some(match op {
        T::LogicalOr => "Expr_BinaryOp_LogicalOr",
        T::LogicalXor => "Expr_BinaryOp_LogicalXor",
        T::LogicalAnd => "Expr_BinaryOp_LogicalAnd",
        T::Coalesce => "Expr_BinaryOp_Coalesce",
        T::BooleanOr => "Expr_BinaryOp_BooleanOr",
        T::BooleanAnd => "Expr_BinaryOp_BooleanAnd",
        T::Bar => "Expr_BinaryOp_BitwiseOr",
        T::Caret => "Expr_BinaryOp_BitwiseXor",
        T::AmpersandFollowedByVarOrVararg | T::AmpersandNotFollowedByVarOrVararg => {
            "Expr_BinaryOp_BitwiseAnd"
        }
        T::IsEqual => "Expr_BinaryOp_Equal",
        T::IsNotEqual => "Expr_BinaryOp_NotEqual",
        T::IsIdentical => "Expr_BinaryOp_Identical",
        T::IsNotIdentical => "Expr_BinaryOp_NotIdentical",
        T::Spaceship => "Expr_BinaryOp_Spaceship",
        T::Lt => "Expr_BinaryOp_Smaller",
        T::Gt => "Expr_BinaryOp_Greater",
        T::IsSmallerOrEqual => "Expr_BinaryOp_SmallerOrEqual",
        T::IsGreaterOrEqual => "Expr_BinaryOp_GreaterOrEqual",
        T::Pipe => "Expr_BinaryOp_Pipe",
        T::Dot => "Expr_BinaryOp_Concat",
        T::Sl => "Expr_BinaryOp_ShiftLeft",
        T::Sr => "Expr_BinaryOp_ShiftRight",
        T::Plus => "Expr_BinaryOp_Plus",
        T::Minus => "Expr_BinaryOp_Minus",
        T::Star => "Expr_BinaryOp_Mul",
        T::Slash => "Expr_BinaryOp_Div",
        T::Percent => "Expr_BinaryOp_Mod",
        T::Pow => "Expr_BinaryOp_Pow",
        _ => return None,
    })
}

fn assign_type(op: T) -> Option<&'static str> {
    Some(match op {
        T::Eq => "Expr_Assign",
        T::PlusEqual => "Expr_AssignOp_Plus",
        T::MinusEqual => "Expr_AssignOp_Minus",
        T::MulEqual => "Expr_AssignOp_Mul",
        T::DivEqual => "Expr_AssignOp_Div",
        T::ConcatEqual => "Expr_AssignOp_Concat",
        T::ModEqual => "Expr_AssignOp_Mod",
        T::AndEqual => "Expr_AssignOp_BitwiseAnd",
        T::OrEqual => "Expr_AssignOp_BitwiseOr",
        T::XorEqual => "Expr_AssignOp_BitwiseXor",
        T::SlEqual => "Expr_AssignOp_ShiftLeft",
        T::SrEqual => "Expr_AssignOp_ShiftRight",
        T::PowEqual => "Expr_AssignOp_Pow",
        T::CoalesceEqual => "Expr_AssignOp_Coalesce",
        _ => return None,
    })
}

fn cast_type(text: &str) -> &'static str {
    let inner: String = text
        .trim_matches(|c| c == '(' || c == ')')
        .trim()
        .to_ascii_lowercase();
    match inner.as_str() {
        "int" | "integer" => "Expr_Cast_Int",
        "double" | "float" | "real" => "Expr_Cast_Double",
        "string" | "binary" => "Expr_Cast_String",
        "array" => "Expr_Cast_Array",
        "object" => "Expr_Cast_Object",
        "bool" | "boolean" => "Expr_Cast_Bool",
        "unset" => "Expr_Cast_Unset",
        "void" => "Expr_Cast_Void",
        _ => "Expr_Cast_Unknown",
    }
}

fn magic_type(op: T) -> &'static str {
    match op {
        T::Line => "Scalar_MagicConst_Line",
        T::File => "Scalar_MagicConst_File",
        T::Dir => "Scalar_MagicConst_Dir",
        T::ClassC => "Scalar_MagicConst_Class",
        T::TraitC => "Scalar_MagicConst_Trait",
        T::MethodC => "Scalar_MagicConst_Method",
        T::FuncC => "Scalar_MagicConst_Function",
        T::NsC => "Scalar_MagicConst_Namespace",
        _ => "Scalar_MagicConst_Property",
    }
}

fn first_expr(n: &PhpSyntaxNode) -> Result<PhpSyntaxNode, String> {
    exprs_of(n)
        .into_iter()
        .next()
        .ok_or_else(|| format!("{:?} without operand", n.kind()))
}

pub fn expr(n: &PhpSyntaxNode) -> R {
    Ok(match kind_of(n) {
        N::Variable => {
            let t = first_tok(n).ok_or("empty variable")?;
            match tok_kind(&t) {
                Some(T::StringVarname) => node("Expr_Variable", vec![json!(t.text())]),
                _ => node("Expr_Variable", vec![json!(&t.text()[1..])]),
            }
        }
        N::VariableVariable => {
            let inner = first_expr(n)?;
            node("Expr_Variable", vec![expr(&inner)?])
        }
        N::ParenExpr => expr(&first_expr(n)?)?,
        N::Literal => {
            let t = first_tok(n).ok_or("empty literal")?;
            match tok_kind(&t) {
                Some(T::LNumber) => int_value(t.text()),
                Some(T::DNumber) => float_value(t.text()),
                Some(T::ConstantEncapsedString) => {
                    node("Scalar_String", vec![string_literal(t.text())])
                }
                Some(k) if k.is_magic_constant() => node(magic_type(k), vec![]),
                Some(k) => return Err(format!("unexpected literal token {k:?}")),
                None => return Err("literal without token".into()),
            }
        }
        N::InterpolatedString => node(
            "Scalar_InterpolatedString",
            vec![list(encaps_parts(n, Some(b'"'), None)?)],
        ),
        N::ShellExec => node(
            "Expr_ShellExec",
            vec![list(encaps_parts(n, Some(b'`'), None)?)],
        ),
        N::Heredoc => heredoc(n)?,
        N::StringInterpolation => {
            // Handled by `encaps_parts`; reached for nested uses only.
            expr(&first_expr(n)?)?
        }
        N::ConstFetch => node(
            "Expr_ConstFetch",
            vec![name(&child_of(n, N::Name).ok_or("const without name")?)?],
        ),
        N::ArrayExpr => array_like(n, false)?,
        N::ListExpr => array_like(n, true)?,
        N::ArrayDimFetch => {
            let mut c = n.children();
            let var = c.next().ok_or("dim fetch without variable")?;
            let dim = c.next().map(|d| expr(&d)).transpose()?;
            node("Expr_ArrayDimFetch", vec![expr(&var)?, opt(dim)])
        }
        N::PropertyFetch | N::NullsafePropertyFetch => {
            let var = n.first_child().ok_or("fetch without object")?;
            let ty = if kind_of(n) == N::PropertyFetch {
                "Expr_PropertyFetch"
            } else {
                "Expr_NullsafePropertyFetch"
            };
            node(
                ty,
                vec![expr(&var)?, member_name_value(&member_child(n)?, false)?],
            )
        }
        N::StaticPropertyFetch => {
            let class = n.first_child().ok_or("static fetch without class")?;
            node(
                "Expr_StaticPropertyFetch",
                vec![
                    class_part(&class)?,
                    member_name_value(&member_child(n)?, true)?,
                ],
            )
        }
        N::ClassConstFetch => {
            let class = n.first_child().ok_or("const fetch without class")?;
            node(
                "Expr_ClassConstFetch",
                vec![
                    class_part(&class)?,
                    member_name_value(&member_child(n)?, false)?,
                ],
            )
        }
        N::FuncCall => {
            let callee = n.first_child().ok_or("call without callee")?;
            node("Expr_FuncCall", vec![class_part(&callee)?, args_of(n)?])
        }
        N::MethodCall | N::NullsafeMethodCall => {
            let var = n.first_child().ok_or("call without object")?;
            let ty = if kind_of(n) == N::MethodCall {
                "Expr_MethodCall"
            } else {
                "Expr_NullsafeMethodCall"
            };
            node(
                ty,
                vec![
                    expr(&var)?,
                    member_name_value(&member_child(n)?, false)?,
                    args_of(n)?,
                ],
            )
        }
        N::StaticCall => {
            let class = n.first_child().ok_or("static call without class")?;
            node(
                "Expr_StaticCall",
                vec![
                    class_part(&class)?,
                    member_name_value(&member_child(n)?, false)?,
                    args_of(n)?,
                ],
            )
        }
        N::NewExpr => {
            if let Some(anon) = child_of(n, N::AnonymousClass) {
                node("Expr_New", vec![class_node(&anon, true)?, args_of(&anon)?])
            } else {
                let class = n.first_child().ok_or("new without class")?;
                node("Expr_New", vec![class_part(&class)?, args_of(n)?])
            }
        }
        N::CloneExpr => match child_of(n, N::ArgList) {
            Some(l) => call_like("clone", n, &l)?,
            None => node("Expr_Clone", vec![expr(&first_expr(n)?)?]),
        },
        N::InstanceofExpr => {
            let mut c = n.children();
            let lhs = c.next().ok_or("instanceof without operand")?;
            let class = c.next().ok_or("instanceof without class")?;
            node("Expr_Instanceof", vec![expr(&lhs)?, class_part(&class)?])
        }
        N::TernaryExpr => {
            let parts = exprs_of(n);
            match parts.len() {
                2 => node(
                    "Expr_Ternary",
                    vec![expr(&parts[0])?, Value::Null, expr(&parts[1])?],
                ),
                3 => node(
                    "Expr_Ternary",
                    vec![expr(&parts[0])?, expr(&parts[1])?, expr(&parts[2])?],
                ),
                _ => return Err("malformed ternary".into()),
            }
        }
        N::BinaryExpr => {
            let op = first_tok(n)
                .and_then(|t| tok_kind(&t))
                .ok_or("binary without operator")?;
            let parts = exprs_of(n);
            if parts.len() != 2 {
                return Err("malformed binary".into());
            }
            node(
                binary_type(op).ok_or("unknown binary operator")?,
                vec![expr(&parts[0])?, expr(&parts[1])?],
            )
        }
        N::PrefixExpr => {
            let op = first_tok(n)
                .and_then(|t| tok_kind(&t))
                .ok_or("prefix without operator")?;
            let ty = match op {
                T::Bang => "Expr_BooleanNot",
                T::Tilde => "Expr_BitwiseNot",
                T::Minus => "Expr_UnaryMinus",
                T::Plus => "Expr_UnaryPlus",
                T::At => "Expr_ErrorSuppress",
                T::Inc => "Expr_PreInc",
                T::Dec => "Expr_PreDec",
                _ => return Err(format!("unknown prefix operator {op:?}")),
            };
            node(ty, vec![expr(&first_expr(n)?)?])
        }
        N::PostfixExpr => {
            let op = significant_tokens(n).last().and_then(|t| tok_kind(&t));
            let ty = if op == Some(T::Inc) {
                "Expr_PostInc"
            } else {
                "Expr_PostDec"
            };
            node(ty, vec![expr(&first_expr(n)?)?])
        }
        N::CastExpr => {
            let t = first_tok(n).ok_or("cast without operator")?;
            node(cast_type(t.text()), vec![expr(&first_expr(n)?)?])
        }
        N::AssignExpr => {
            let parts = exprs_of(n);
            let op = significant_tokens(n)
                .find(|t| assign_type(tok_kind(t).unwrap_or(T::Semicolon)).is_some())
                .and_then(|t| tok_kind(&t))
                .ok_or("assignment without operator")?;
            let by_ref = op == T::Eq && by_ref(n);
            let ty = if by_ref {
                "Expr_AssignRef"
            } else {
                assign_type(op).unwrap()
            };
            let lhs = parts.first().ok_or("assignment without target")?;
            let lhs = if op == T::Eq {
                target(lhs)?
            } else {
                expr(lhs)?
            };
            node(
                ty,
                vec![lhs, expr(parts.get(1).ok_or("assignment without value")?)?],
            )
        }
        N::Closure => {
            let uses = child_of(n, N::ClosureUseList)
                .map(|l| children_of(&l, N::ClosureUse))
                .unwrap_or_default()
                .iter()
                .map(|u| {
                    let var = significant_tokens(u)
                        .find(|t| t.kind() == T::Variable)
                        .ok_or("use without variable")?;
                    Ok(node(
                        "ClosureUse",
                        vec![
                            node("Expr_Variable", vec![json!(&var.text()[1..])]),
                            json!(by_ref(u)),
                        ],
                    ))
                })
                .collect::<Result<_, String>>()?;
            node(
                "Expr_Closure",
                vec![
                    attr_groups(n)?,
                    json!(has_tok(n, T::Static)),
                    json!(by_ref(n)),
                    params(n)?,
                    list(uses),
                    return_type(n)?,
                    stmt_list(&child_of(n, N::Block).ok_or("closure without body")?)?,
                ],
            )
        }
        N::ArrowFunction => node(
            "Expr_ArrowFunction",
            vec![
                attr_groups(n)?,
                json!(has_tok(n, T::Static)),
                json!(by_ref(n)),
                params(n)?,
                return_type(n)?,
                expr(&first_expr(n)?)?,
            ],
        ),
        N::MatchExpr => {
            let cond = expr(&first_expr(n)?)?;
            let arms = child_of(n, N::MatchArmList)
                .map(|l| children_of(&l, N::MatchArm))
                .unwrap_or_default()
                .iter()
                .map(|a| {
                    let exprs = exprs_of(a);
                    let (body, conds) = exprs.split_last().ok_or("empty match arm")?;
                    let conds = if has_tok(a, T::Default) {
                        Value::Null
                    } else {
                        list(conds.iter().map(expr).collect::<Result<_, _>>()?)
                    };
                    Ok(node("MatchArm", vec![conds, expr(body)?]))
                })
                .collect::<Result<_, String>>()?;
            node("Expr_Match", vec![cond, list(arms)])
        }
        N::ThrowExpr => node("Expr_Throw", vec![expr(&first_expr(n)?)?]),
        N::YieldExpr => {
            let parts = exprs_of(n);
            match parts.len() {
                0 => node("Expr_Yield", vec![Value::Null, Value::Null]),
                1 => node("Expr_Yield", vec![Value::Null, expr(&parts[0])?]),
                _ => node("Expr_Yield", vec![expr(&parts[0])?, expr(&parts[1])?]),
            }
        }
        N::YieldFromExpr => node("Expr_YieldFrom", vec![expr(&first_expr(n)?)?]),
        N::PrintExpr => node("Expr_Print", vec![expr(&first_expr(n)?)?]),
        N::IssetExpr => {
            let l = child_of(n, N::ArgList).ok_or("isset without arguments")?;
            let vars = children_of(&l, N::Arg)
                .iter()
                .map(|a| expr(&first_expr(a)?))
                .collect::<Result<_, _>>()?;
            node("Expr_Isset", vec![list(vars)])
        }
        N::EmptyExpr | N::EvalExpr => {
            let l = child_of(n, N::ArgList).ok_or("missing arguments")?;
            let a = child_of(&l, N::Arg).ok_or("missing argument")?;
            let ty = if kind_of(n) == N::EmptyExpr {
                "Expr_Empty"
            } else {
                "Expr_Eval"
            };
            node(ty, vec![expr(&first_expr(&a)?)?])
        }
        N::IncludeExpr => {
            let op = first_tok(n).and_then(|t| tok_kind(&t));
            let ty = match op {
                Some(T::Include) => 1,
                Some(T::IncludeOnce) => 2,
                Some(T::Require) => 3,
                _ => 4,
            };
            node("Expr_Include", vec![expr(&first_expr(n)?)?, json!(ty)])
        }
        N::ExitExpr => match child_of(n, N::ArgList) {
            Some(l) => call_like("exit", n, &l)?,
            None => node("Expr_Exit", vec![Value::Null]),
        },
        k => return Err(format!("unexpected expression node {k:?}")),
    })
}

/// `exit(…)` / `clone(…)`: the classic node for zero or one plain argument,
/// otherwise a function call named as written (nikic's `createExitExpr`).
fn call_like(kind: &str, n: &PhpSyntaxNode, l: &PhpSyntaxNode) -> R {
    let args_nodes = children_of(l, N::Arg);
    // `clone(…)` with an argument list (only parsed for a comma, a
    // placeholder or a named argument) is always a call.
    let simple = kind == "exit"
        && child_of(l, N::VariadicPlaceholder).is_none()
        && child_of(l, N::ArgPlaceholder).is_none()
        && args_nodes.len() <= 1
        && args_nodes
            .iter()
            .all(|a| child_of(a, N::Identifier).is_none() && !has_tok(a, T::Ellipsis));
    if simple {
        let value = args_nodes
            .first()
            .map(|a| first_expr(a).and_then(|e| expr(&e)))
            .transpose()?;
        return Ok(if kind == "exit" {
            node("Expr_Exit", vec![opt(value)])
        } else {
            node("Expr_Clone", vec![value.ok_or("clone without operand")?])
        });
    }
    let keyword = first_tok(n).ok_or("missing keyword")?;
    Ok(node(
        "Expr_FuncCall",
        vec![node("Name", vec![json!(keyword.text())]), args(l)?],
    ))
}

/// The literal parts and interpolations of a string (`quote`: escaped
/// delimiter; `indent`: heredoc indentation to strip, with nowdoc flag).
fn encaps_parts(
    n: &PhpSyntaxNode,
    quote: Option<u8>,
    indent: Option<(&str, bool)>,
) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    let mut at_line_start = true;
    for el in n.children_with_tokens() {
        match el {
            NodeOrToken::Token(t) if tok_kind(&t) == Some(T::EncapsedAndWhitespace) => {
                let mut bytes = t.text().as_bytes().to_vec();
                if let Some((indent, _)) = indent {
                    bytes = strip_indent(&bytes, indent.len(), at_line_start);
                }
                at_line_start = bytes.last() == Some(&b'\n') || t.text().ends_with('\n');
                let value = match indent {
                    Some((_, true)) => bytes,
                    _ => unescape_double(&bytes, quote),
                };
                out.push((true, value, Value::Null));
            }
            NodeOrToken::Node(c) if kind_of(&c) == N::StringInterpolation => {
                at_line_start = false;
                let inner = c.first_child().ok_or("empty interpolation")?;
                let v = interpolation(&c, &inner)?;
                out.push((false, Vec::new(), v));
            }
            _ => {}
        }
    }
    // Heredocs drop the newline before the closing marker.
    if indent.is_some() {
        if let Some((true, bytes, _)) = out.last_mut() {
            if bytes.ends_with(b"\r\n") {
                bytes.truncate(bytes.len() - 2);
            } else if bytes.ends_with(b"\n") || bytes.ends_with(b"\r") {
                bytes.pop();
            }
        }
    }
    Ok(out
        .into_iter()
        .filter(|(literal, bytes, _)| !*literal || !bytes.is_empty())
        .map(|(literal, bytes, v)| {
            if literal {
                node("InterpolatedStringPart", vec![bytes_value(bytes)])
            } else {
                v
            }
        })
        .collect())
}

/// `$a`, `$a[0]`, `$a->b`, `{$expr}`, `${name}`, `${expr}`.
fn interpolation(wrapper: &PhpSyntaxNode, inner: &PhpSyntaxNode) -> R {
    let opener = wrapper
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| !t.kind().is_trivia())
        .and_then(|t| tok_kind(&t));
    if opener == Some(T::DollarOpenCurlyBraces) {
        // `${name}` / `${name[expr]}` name a variable; `${expr}` is a
        // variable variable.
        return match kind_of(inner) {
            N::Variable
                if first_tok(inner).and_then(|t| tok_kind(&t)) == Some(T::StringVarname) =>
            {
                expr(inner)
            }
            N::ArrayDimFetch
                if inner
                    .first_child()
                    .and_then(|v| first_tok(&v))
                    .and_then(|t| tok_kind(&t))
                    == Some(T::StringVarname) =>
            {
                expr(inner)
            }
            _ => Ok(node("Expr_Variable", vec![expr(inner)?])),
        };
    }
    match kind_of(inner) {
        N::ArrayDimFetch if opener == Some(T::Variable) => {
            // `"$a[0]"`, `"$a[foo]"`, `"$a[-1]"`, `"$a[$i]"`.
            let mut c = inner.children();
            let var = expr(&c.next().ok_or("missing variable")?)?;
            let offset = c.next().ok_or("missing offset")?;
            let dim = if kind_of(&offset) == N::Literal {
                let text: String = significant_tokens(&offset)
                    .map(|t| t.text().to_string())
                    .collect();
                let is_num =
                    significant_tokens(&offset).any(|t| tok_kind(&t) == Some(T::NumString));
                if is_num {
                    num_string(&text)
                } else {
                    node("Scalar_String", vec![json!(text)])
                }
            } else {
                expr(&offset)?
            };
            Ok(node("Expr_ArrayDimFetch", vec![var, dim]))
        }
        _ => expr(inner),
    }
}

/// A `T_NUM_STRING` offset: an integer when canonical, else a string.
fn num_string(text: &str) -> Value {
    let canonical = text == "0"
        || (!text.starts_with('0')
            && !text.starts_with("-0")
            && text
                .trim_start_matches('-')
                .chars()
                .all(|c| c.is_ascii_digit()));
    match (canonical, text.parse::<i64>()) {
        (true, Ok(v)) => node("Scalar_Int", vec![json!(v)]),
        _ => node("Scalar_String", vec![json!(text)]),
    }
}

fn strip_indent(bytes: &[u8], width: usize, at_line_start: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut start = at_line_start;
    let mut i = 0;
    while i < bytes.len() {
        if start {
            let mut k = 0;
            while k < width && i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
                k += 1;
            }
            start = false;
            continue;
        }
        out.push(bytes[i]);
        if bytes[i] == b'\n' {
            start = true;
        }
        i += 1;
    }
    out
}

fn heredoc(n: &PhpSyntaxNode) -> R {
    let start = first_tok(n).ok_or("heredoc without start")?;
    let nowdoc = start.text().contains('\'');
    let end = significant_tokens(n)
        .find(|t| tok_kind(t) == Some(T::EndHeredoc))
        .ok_or("heredoc without end")?;
    let indent_len = end.text().len() - end.text().trim_start_matches([' ', '\t']).len();
    let indent = &end.text()[..indent_len];
    let interpolated = n.children().any(|c| kind_of(&c) == N::StringInterpolation);
    let parts = encaps_parts(n, None, Some((indent, nowdoc)))?;
    if interpolated {
        Ok(node("Scalar_InterpolatedString", vec![list(parts)]))
    } else {
        let value = parts
            .first()
            .and_then(|p| p.get(1).cloned())
            .unwrap_or_else(|| json!(""));
        Ok(node("Scalar_String", vec![value]))
    }
}

/// The whole file as nikic's statement list.
pub fn file(root: &PhpSyntaxNode) -> R {
    stmt_list(root)
}
