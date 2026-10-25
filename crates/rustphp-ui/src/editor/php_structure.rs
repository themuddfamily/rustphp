//! Native PHP Structure view and File Structure (roadmap "PHP Structure
//! view & File Structure", P4 native part): class-likes (with `extends`,
//! `implements`, kind), their methods (parameters, return type), properties
//! (type), constants, enum cases and trait uses, and top-level functions
//! and constants. Visibility shows as a `+`/`#`/`-` marker in the detail;
//! inherited members are added by the Structure view from the PHP model.

use rustphp_core::TextRange;
use rustphp_syntax::php::ast::{self, ClassLike, FunctionLike, Member, Modifier, PhpAstNode};
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode};

use super::syntax_support::{StructureItem, StructureKind as K};

fn compact(node: &PhpSyntaxNode) -> String {
    node.text()
        .to_string()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn visibility(modifiers: Option<ast::ModifierList>) -> &'static str {
    match modifiers {
        Some(m) if m.has(Modifier::Private) => "-",
        Some(m) if m.has(Modifier::Protected) => "#",
        _ => "+",
    }
}

fn line_of(text: &str, range: TextRange) -> usize {
    text[..usize::from(range.start()).min(text.len())]
        .bytes()
        .filter(|b| *b == b'\n')
        .count()
}

fn push(
    out: &mut Vec<StructureItem>,
    text: &str,
    item: (String, String, K, TextRange, TextRange, usize),
) {
    let (name, detail, kind, range, name_range, depth) = item;
    out.push(StructureItem {
        name,
        detail,
        kind,
        range,
        name_range,
        depth,
        line: line_of(text, name_range),
    });
}

fn function_detail(func: &FunctionLike) -> (String, String) {
    let params = func
        .syntax()
        .children()
        .find(|c| c.kind().node() == Some(N::ParamList))
        .map(|p| compact(&p))
        .unwrap_or_else(|| "()".into());
    let ret = func
        .return_type()
        .map(|t| format!(": {}", compact(t.syntax())))
        .unwrap_or_default();
    (params, ret)
}

fn members(out: &mut Vec<StructureItem>, text: &str, class: &ClassLike, depth: usize) {
    for member in class.members() {
        match member {
            Member::MethodDecl(m) => {
                let Some(name) = m.name() else { continue };
                let (params, ret) = function_detail(&FunctionLike::MethodDecl(m.clone()));
                let modifiers = m.modifiers();
                let stat = if modifiers.as_ref().is_some_and(|x| x.has(Modifier::Static)) {
                    " static"
                } else {
                    ""
                };
                let abs = if modifiers
                    .as_ref()
                    .is_some_and(|x| x.has(Modifier::Abstract))
                {
                    " abstract"
                } else {
                    ""
                };
                push(
                    out,
                    text,
                    (
                        format!("{}{params}", name.name()),
                        format!("{ret}  {}{stat}{abs}", visibility(modifiers)),
                        K::Method,
                        m.syntax().text_range(),
                        name.syntax().text_range(),
                        depth,
                    ),
                );
            }
            Member::PropertyDecl(p) => {
                let ty = p
                    .ty()
                    .map(|t| format!(": {}", compact(t.syntax())))
                    .unwrap_or_default();
                let vis = visibility(p.modifiers());
                for item in p.items() {
                    let (Some(name), Some(var)) = (item.name(), item.variable()) else {
                        continue;
                    };
                    push(
                        out,
                        text,
                        (
                            format!("${name}"),
                            format!("{ty}  {vis}"),
                            K::Variable,
                            item.syntax().text_range(),
                            var.text_range(),
                            depth,
                        ),
                    );
                }
            }
            Member::ClassConstDecl(c) => {
                let vis = visibility(c.modifiers());
                for item in c.items() {
                    let Some(name) = item.name() else { continue };
                    let value = item
                        .value()
                        .map(|v| {
                            let v = compact(v.syntax());
                            let short: String = v.chars().take(30).collect();
                            format!(" = {short}")
                        })
                        .unwrap_or_default();
                    push(
                        out,
                        text,
                        (
                            name.name(),
                            format!("{value}  {vis} const"),
                            K::Variable,
                            item.syntax().text_range(),
                            name.syntax().text_range(),
                            depth,
                        ),
                    );
                }
            }
            Member::EnumCase(c) => {
                let Some(name) = c.name() else { continue };
                let value = c
                    .value()
                    .map(|v| format!(" = {}", compact(v.syntax())))
                    .unwrap_or_default();
                push(
                    out,
                    text,
                    (
                        name.name(),
                        format!("{value}  case"),
                        K::Variable,
                        c.syntax().text_range(),
                        name.syntax().text_range(),
                        depth,
                    ),
                );
            }
            Member::TraitUse(u) => {
                for t in u.traits() {
                    push(
                        out,
                        text,
                        (
                            format!("use {}", compact(t.syntax())),
                            String::new(),
                            K::Import,
                            u.syntax().text_range(),
                            t.syntax().text_range(),
                            depth,
                        ),
                    );
                }
            }
        }
    }
}

/// The outline of a PHP file.
pub fn outline(text: &str) -> Vec<StructureItem> {
    let parse = rustphp_syntax::php::parse(text);
    let root = parse.syntax_node();
    let mut out = Vec::new();
    for node in root.descendants() {
        if out.len() > 20_000 {
            break;
        }
        // Only declarations at the file/namespace level (closures and
        // anonymous classes inside functions are not listed).
        let nested = node.ancestors().skip(1).any(|a| {
            matches!(
                a.kind().node(),
                Some(
                    N::FunctionDecl
                        | N::MethodDecl
                        | N::ClassDecl
                        | N::InterfaceDecl
                        | N::TraitDecl
                        | N::EnumDecl
                        | N::Closure
                        | N::ArrowFunction
                )
            )
        });
        if nested {
            continue;
        }
        if let Some(class) = ClassLike::cast(node.clone()) {
            let Some(name) = class.name() else { continue };
            let kind_word = match &class {
                ClassLike::ClassDecl(_) => "",
                ClassLike::InterfaceDecl(_) => "interface",
                ClassLike::TraitDecl(_) => "trait",
                ClassLike::EnumDecl(_) => "enum",
            };
            let mut detail = String::new();
            if !kind_word.is_empty() {
                detail.push_str(&format!("  {kind_word}"));
            }
            let extends: Vec<String> = class
                .extends()
                .iter()
                .map(|n| compact(n.syntax()))
                .collect();
            if !extends.is_empty() {
                detail.push_str(&format!(" extends {}", extends.join(", ")));
            }
            let implements: Vec<String> = class
                .implements()
                .iter()
                .map(|n| compact(n.syntax()))
                .collect();
            if !implements.is_empty() {
                detail.push_str(&format!(" implements {}", implements.join(", ")));
            }
            push(
                &mut out,
                text,
                (
                    name.name(),
                    detail,
                    K::Class,
                    node.text_range(),
                    name.syntax().text_range(),
                    0,
                ),
            );
            members(&mut out, text, &class, 1);
        } else if let Some(func) = ast::FunctionDecl::cast(node.clone()) {
            let Some(name) = func.name() else { continue };
            let (params, ret) = function_detail(&FunctionLike::FunctionDecl(func.clone()));
            push(
                &mut out,
                text,
                (
                    format!("{}{params}", name.name()),
                    ret,
                    K::Function,
                    node.text_range(),
                    name.syntax().text_range(),
                    0,
                ),
            );
        } else if let Some(decl) = ast::ConstDecl::cast(node.clone()) {
            for item in decl.items() {
                let Some(name) = item.name() else { continue };
                push(
                    &mut out,
                    text,
                    (
                        name.name(),
                        "  const".into(),
                        K::Variable,
                        item.syntax().text_range(),
                        name.syntax().text_range(),
                        0,
                    ),
                );
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_members_functions_and_constants() {
        let text = "<?php\nnamespace App;\n\nconst VERSION = '1';\n\ninterface Shape { public function area(): float; }\n\nfinal class Square implements Shape\n{\n    use HasName;\n    public const SIDES = 4;\n    private int $side = 1;\n    public function area(): float { $f = function () {}; return 1.0; }\n    protected static function make(int $side): static {}\n}\n\nenum Suit: string { case Hearts = 'H'; }\n\nfunction helper(string $a = 'x'): void {}\n";
        let rows: Vec<(String, String, usize)> = outline(text)
            .into_iter()
            .map(|i| (i.name, i.detail, i.depth))
            .collect();
        let expect: Vec<(&str, &str, usize)> = vec![
            ("VERSION", "  const", 0),
            ("Shape", "  interface", 0),
            ("area()", ": float  +", 1),
            ("Square", " implements Shape", 0),
            ("use HasName", "", 1),
            ("SIDES", " = 4  + const", 1),
            ("$side", ": int  -", 1),
            ("area()", ": float  +", 1),
            ("make(int $side)", ": static  # static", 1),
            ("Suit", "  enum", 0),
            ("Hearts", " = 'H'  case", 1),
            ("helper(string $a = 'x')", ": void", 0),
        ];
        let rows: Vec<(&str, &str, usize)> = rows
            .iter()
            .map(|(a, b, c)| (a.as_str(), b.as_str(), *c))
            .collect();
        assert_eq!(rows, expect);
    }
}
