//! PHP postfix templates (roadmap "PHP postfix templates"): `$expr.if`,
//! `.not`, `.nn`, `.foreach`, `.return`, … expand the expression before the
//! dot (PHP's `.` is also concatenation, so the expansion is offered from
//! completion only).

use rustphp_core::{TextRange, TextSize};

/// One template: key, description and expansion (`$EXPR$` is the
/// expression, `$END$` the caret, `\t` one indent level, `\n` a new line at
/// the statement's indentation; `$NAME$` a name derived from the expression).
pub struct PostfixTemplate {
    pub key: &'static str,
    pub description: &'static str,
    pub expansion: &'static str,
    /// Replaces the whole statement (only at a statement start).
    pub statement: bool,
}

const fn t(
    key: &'static str,
    description: &'static str,
    expansion: &'static str,
    statement: bool,
) -> PostfixTemplate {
    PostfixTemplate {
        key,
        description,
        expansion,
        statement,
    }
}

pub const TEMPLATES: &[PostfixTemplate] = &[
    t("if", "if (expr) {}", "if ($EXPR$) {\n\t$END$\n}", true),
    t("not", "!expr", "!$EXPR$$END$", false),
    t(
        "nn",
        "if (expr !== null) {}",
        "if ($EXPR$ !== null) {\n\t$END$\n}",
        true,
    ),
    t(
        "notnull",
        "if (expr !== null) {}",
        "if ($EXPR$ !== null) {\n\t$END$\n}",
        true,
    ),
    t(
        "null",
        "if (expr === null) {}",
        "if ($EXPR$ === null) {\n\t$END$\n}",
        true,
    ),
    t(
        "isset",
        "if (isset(expr)) {}",
        "if (isset($EXPR$)) {\n\t$END$\n}",
        true,
    ),
    t(
        "empty",
        "if (empty(expr)) {}",
        "if (empty($EXPR$)) {\n\t$END$\n}",
        true,
    ),
    t("isnot", "if (!expr) {}", "if (!$EXPR$) {\n\t$END$\n}", true),
    t("unset", "unset(expr);", "unset($EXPR$);$END$", true),
    t("return", "return expr;", "return $EXPR$;$END$", true),
    t("echo", "echo expr;", "echo $EXPR$;$END$", true),
    t("var", "$name = expr;", "$$NAME$$END$ = $EXPR$;", true),
    t("const", "const NAME = expr;", "const $END$ = $EXPR$;", true),
    t(
        "field",
        "$this->name = expr;",
        "$this->$NAME$$END$ = $EXPR$;",
        true,
    ),
    t(
        "f",
        "foreach (expr as $item) {}",
        "foreach ($EXPR$ as $$ITEM$) {\n\t$END$\n}",
        true,
    ),
    t(
        "fore",
        "foreach (expr as $item) {}",
        "foreach ($EXPR$ as $$ITEM$) {\n\t$END$\n}",
        true,
    ),
    t(
        "forek",
        "foreach (expr as $key => $value) {}",
        "foreach ($EXPR$ as $key => $value) {\n\t$END$\n}",
        true,
    ),
    t("par", "(expr)", "($EXPR$)$END$", false),
    t("new", "new Expr()", "new $EXPR$($END$)", false),
    t("throw", "throw expr;", "throw $EXPR$;$END$", true),
    t(
        "switch",
        "switch (expr) {}",
        "switch ($EXPR$) {\n\tcase $END$:\n\t\tbreak;\n}",
        true,
    ),
    t(
        "match",
        "match (expr) {}",
        "match ($EXPR$) {\n\t$END$ => null,\n}",
        false,
    ),
    t(
        "inst",
        "expr instanceof X",
        "$EXPR$ instanceof $END$",
        false,
    ),
    t(
        "sprintf",
        "sprintf(expr, …)",
        "sprintf($EXPR$, $END$)",
        false,
    ),
    t("dd", "dd(expr);", "dd($EXPR$);$END$", true),
    t("dump", "dump(expr);", "dump($EXPR$);$END$", true),
];

/// The expression ending at the dot at byte `dot` of `text`: variables,
/// calls, property/static access chains, array access, names, literals and
/// parenthesized expressions.
pub fn expression_before_dot(text: &str, dot: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    if dot == 0 || dot > text.len() || bytes.get(dot) != Some(&b'.') {
        return None;
    }
    let mut i = dot;
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
    let mut parts = 0;
    loop {
        if i == 0 {
            break;
        }
        let c = bytes[i - 1];
        if c == b')' || c == b']' {
            // Balanced group.
            let (open, close) = if c == b')' {
                (b'(', b')')
            } else {
                (b'[', b']')
            };
            let mut depth = 0;
            let mut j = i;
            while j > 0 {
                j -= 1;
                let d = bytes[j];
                if d == close {
                    depth += 1;
                } else if d == open {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            if depth != 0 {
                return None;
            }
            i = j;
            parts += 1;
            continue;
        }
        if c == b'\'' || c == b'"' {
            let q = c;
            let mut j = i - 1;
            while j > 0 {
                j -= 1;
                if bytes[j] == q && (j == 0 || bytes[j - 1] != b'\\') {
                    break;
                }
            }
            if bytes[j] != q {
                return None;
            }
            i = j;
            parts += 1;
            continue;
        }
        if ident(c) {
            let mut j = i;
            while j > 0 && (ident(bytes[j - 1]) || bytes[j - 1] == b'\\') {
                j -= 1;
            }
            if j > 0 && bytes[j - 1] == b'$' {
                j -= 1;
            }
            i = j;
            parts += 1;
            // Continue through `->`, `?->`, `::`.
            if i >= 2 && &text[i - 2..i] == "->" {
                i -= 2;
                if i >= 1 && bytes[i - 1] == b'?' {
                    i -= 1;
                }
                continue;
            }
            if i >= 2 && &text[i - 2..i] == "::" {
                i -= 2;
                continue;
            }
            // `new X` / `clone $x`.
            let before = text[..i].trim_end();
            for kw in ["new", "clone"] {
                if before.ends_with(kw)
                    && before[..before.len() - kw.len()]
                        .chars()
                        .last()
                        .is_none_or(|p| !p.is_alphanumeric() && p != '_')
                {
                    i = before.len() - kw.len();
                }
            }
            break;
        }
        break;
    }
    (parts > 0 && i < dot).then_some(i)
}

/// A name for the expression's value (`$users` → `user` for foreach,
/// `getUser()` → `user`, `new Order()` → `order`).
fn name_for(expr: &str) -> String {
    let e = expr.trim();
    let tail = e
        .rsplit(['>', ':', '\\', ' '])
        .next()
        .unwrap_or(e)
        .trim_start_matches('$');
    let base: String = tail
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    let base = base
        .strip_prefix("get")
        .filter(|r| r.starts_with(char::is_uppercase))
        .unwrap_or(&base);
    let mut chars = base.chars();
    match chars.next() {
        Some(f) if !base.is_empty() => f.to_lowercase().chain(chars).collect(),
        _ => "value".into(),
    }
}

fn singular(name: &str) -> String {
    if let Some(stem) = name.strip_suffix("ies") {
        return format!("{stem}y");
    }
    if name.ends_with("ses") || name.ends_with("xes") {
        return name[..name.len() - 2].to_string();
    }
    match name.strip_suffix('s') {
        Some(stem) if !stem.is_empty() && !stem.ends_with('s') => stem.to_string(),
        _ => "item".into(),
    }
}

/// The edit of a postfix expansion.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PostfixEdit {
    pub range: TextRange,
    pub text: String,
    /// Caret offset within `text`.
    pub caret: usize,
}

/// Expands template `key` for the expression before the dot at `dot`
/// (the key follows the dot). `indent` is the line's indentation, `unit`
/// one indent level.
pub fn apply(text: &str, dot: usize, key: &str, indent: &str, unit: &str) -> Option<PostfixEdit> {
    let template = TEMPLATES.iter().find(|t| t.key == key)?;
    let start = expression_before_dot(text, dot)?;
    let expr = &text[start..dot];
    let key_end = dot
        + 1
        + text[dot + 1..]
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(text.len() - dot - 1);
    let mut end = key_end;
    // A statement template takes the `;` after the key.
    if template.statement && text[end..].starts_with(';') {
        end += 1;
    }
    let name = name_for(expr);
    let mut body = template
        .expansion
        .replace("$EXPR$", expr)
        .replace("$NAME$", &name)
        .replace("$ITEM$", &singular(&name));
    body = body
        .replace("\n", &format!("\n{indent}"))
        .replace('\t', unit);
    let caret = body.find("$END$").unwrap_or(body.len());
    body = body.replacen("$END$", "", 1);
    Some(PostfixEdit {
        range: TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32)),
        text: body,
        caret,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn expand(code: &str, key: &str) -> String {
        let dot = code.rfind(&format!(".{key}")).unwrap();
        let line_start = code[..dot].rfind('\n').map_or(0, |i| i + 1);
        let indent: String = code[line_start..]
            .chars()
            .take_while(|c| *c == ' ')
            .collect();
        let e = apply(code, dot, key, &indent, "    ").unwrap();
        let mut out = code.to_string();
        out.replace_range(std::ops::Range::<usize>::from(e.range), &e.text);
        out.insert(usize::from(e.range.start()) + e.caret, '|');
        out
    }

    #[test]
    fn expressions_before_the_dot() {
        let probe = |code: &str| {
            let dot = code.rfind('.').unwrap();
            expression_before_dot(code, dot).map(|s| code[s..dot].to_string())
        };
        assert_eq!(
            probe("$a = $user->posts()->first().").as_deref(),
            Some("$user->posts()->first()")
        );
        assert_eq!(probe("    $items['a'].").as_deref(), Some("$items['a']"));
        assert_eq!(
            probe("x(App\\User::find(1)?->name.").as_deref(),
            Some("App\\User::find(1)?->name")
        );
        assert_eq!(
            probe("return new Foo(1, 2).").as_deref(),
            Some("new Foo(1, 2)")
        );
        assert_eq!(probe("echo 'abc'.").as_deref(), Some("'abc'"));
        assert_eq!(probe("echo (1 + 2).").as_deref(), Some("(1 + 2)"));
        assert_eq!(probe("echo  ."), None);
    }

    #[test]
    fn expands_templates() {
        assert_eq!(
            expand("<?php\n    $user.if", "if"),
            "<?php\n    if ($user) {\n        |\n    }"
        );
        assert_eq!(
            expand("<?php\n$users.fore", "fore"),
            "<?php\nforeach ($users as $user) {\n    |\n}"
        );
        assert_eq!(
            expand("<?php\n$repo->getUser().var;", "var"),
            "<?php\n$user| = $repo->getUser();"
        );
        assert_eq!(
            expand("<?php\n$x.nn", "nn"),
            "<?php\nif ($x !== null) {\n    |\n}"
        );
        assert_eq!(expand("<?php\nf($ok.not)", "not"), "<?php\nf(!$ok|)");
        assert_eq!(expand("<?php\n$e.throw", "throw"), "<?php\nthrow $e;|");
        assert_eq!(expand("<?php\nUser.new", "new"), "<?php\nnew User(|)");
        assert_eq!(expand("<?php\n$x.dd", "dd"), "<?php\ndd($x);|");
        assert_eq!(expand("<?php\n$a.inst", "inst"), "<?php\n$a instanceof |");
        assert_eq!(
            expand("<?php\n$categories.forek", "forek"),
            "<?php\nforeach ($categories as $key => $value) {\n    |\n}"
        );
        assert_eq!(singular("categories"), "category");
        assert_eq!(singular("boxes"), "box");
    }
}
