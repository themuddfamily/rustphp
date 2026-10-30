//! PHP code generation (roadmap "PHP Generate menu"): constructor (with
//! promoted properties, PHPDoc and the parent constructor call), getters and
//! setters (fluent option, field-name prefixes), implement / override methods
//! (`parent::` call, `#[\Override]`), `__toString` and PHPDoc blocks.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::query::{doc_comment, significant_token_at};
use rustphp_syntax::php::{parse, PhpNodeKind as N, PhpSyntaxNode, PhpTokenKind as T};
use rustphp_syntax::rowan::NodeOrToken;

use super::db::PhpDb;
use super::model::{ClassKind, MethodInfo, Visibility};
use super::names::NameContext;
use super::signature::{param_text, short_type};
use super::types::PhpType;
#[path = "generate_signature.rs"]
mod native;
pub use native::{
    accessors_checked, constructor_checked, method_stubs_checked, native_method_signature,
    to_string_checked, NativeMethodSignature, NativeParameter,
};

fn kind(node: &PhpSyntaxNode) -> Option<N> {
    node.kind().node()
}

fn ts(n: usize) -> TextSize {
    TextSize::new(n as u32)
}

fn significant_text(node: &PhpSyntaxNode) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for t in node
        .descendants_with_tokens()
        .filter_map(NodeOrToken::into_token)
    {
        if t.kind().is_trivia() {
            pending_space = !out.is_empty();
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push_str(t.text());
    }
    out
}

/// A property of the class at the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// Without `$`.
    pub name: String,
    /// The declared type as written (`?string`), if any.
    pub ty: Option<String>,
    pub visibility: String,
    pub is_static: bool,
    pub readonly: bool,
    pub has_default: bool,
    /// The declaration's lines (for promotion into the constructor).
    pub declaration: TextRange,
    /// The only property of its declaration.
    pub single: bool,
}

/// The class (or trait/enum) around the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassFacts {
    pub fqn: String,
    pub name: String,
    pub kind: ClassKind,
    pub parent: Option<String>,
    pub fields: Vec<Field>,
    /// Lower-case names of the declared methods.
    pub methods: Vec<String>,
    /// Where members go: the start of the closing brace's line.
    pub end: TextSize,
    /// After the last property / constant / trait use (or the opening brace).
    pub after_fields: TextSize,
    /// One indentation level of the members.
    pub indent: String,
    pub unit: String,
    pub names: NameContext,
}

fn line_start(text: &str, at: usize) -> usize {
    text[..at].rfind('\n').map_or(0, |i| i + 1)
}

fn line_end(text: &str, at: usize) -> usize {
    text[at..].find('\n').map_or(text.len(), |i| at + i)
}

/// The class declaration containing `offset`.
pub fn class_at(text: &str, offset: TextSize, unit: &str) -> Option<ClassFacts> {
    let root = parse(text).syntax_node();
    let token = significant_token_at(&root, offset)?;
    let decl = token.parent_ancestors().find(|a| {
        matches!(
            kind(a),
            Some(N::ClassDecl | N::TraitDecl | N::EnumDecl | N::InterfaceDecl)
        )
    })?;
    let names = NameContext::at(&root, decl.text_range().start());
    let name = decl
        .children()
        .find(|c| kind(c) == Some(N::Identifier))
        .and_then(|i| i.first_token())?
        .text()
        .to_string();
    let fqn = if names.namespace.is_empty() {
        name.clone()
    } else {
        format!("{}\\{name}", names.namespace)
    };
    let class_kind = match kind(&decl)? {
        N::InterfaceDecl => ClassKind::Interface,
        N::TraitDecl => ClassKind::Trait,
        N::EnumDecl => ClassKind::Enum,
        _ => ClassKind::Class,
    };
    let parent = decl
        .children()
        .find(|c| kind(c) == Some(N::ExtendsClause))
        .and_then(|e| e.descendants().find(|n| kind(n) == Some(N::Name)))
        .and_then(|n| n.first_token())
        .map(|t| names.resolve_class_name(t.text()));
    let members = decl.children().find(|c| kind(c) == Some(N::MemberList))?;
    let close = members
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .filter(|t| t.kind().token() == Some(T::RBrace))
        .last()?;
    let open = members
        .children_with_tokens()
        .filter_map(NodeOrToken::into_token)
        .find(|t| t.kind().token() == Some(T::LBrace))?;
    let decl_line = line_start(text, usize::from(decl.text_range().start()));
    let decl_indent: String = text[decl_line..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let close_at = usize::from(close.text_range().start());
    let close_line = line_start(text, close_at);
    let end = if text[close_line..close_at].trim().is_empty() {
        close_line
    } else {
        close_at
    };
    let mut fields = Vec::new();
    let mut methods = Vec::new();
    let mut after_fields = line_end(text, usize::from(open.text_range().end()));
    for m in members.children() {
        match kind(&m) {
            Some(N::PropertyDecl) => {
                let modifiers: Vec<String> = m
                    .children()
                    .find(|c| kind(c) == Some(N::ModifierList))
                    .map(|l| {
                        l.descendants_with_tokens()
                            .filter_map(NodeOrToken::into_token)
                            .filter(|t| !t.kind().is_trivia())
                            .map(|t| t.text().to_ascii_lowercase())
                            .collect()
                    })
                    .unwrap_or_default();
                let ty = m
                    .children()
                    .find(|c| {
                        matches!(
                            kind(c),
                            Some(
                                N::NamedType | N::NullableType | N::UnionType | N::IntersectionType
                            )
                        )
                    })
                    .map(|t| significant_text(&t));
                let items: Vec<PhpSyntaxNode> = m
                    .children()
                    .filter(|c| kind(c) == Some(N::PropertyItem))
                    .collect();
                let start = line_start(text, usize::from(m.text_range().start()));
                let decl_end = line_end(text, usize::from(m.text_range().end()));
                for item in &items {
                    let Some(var) = item
                        .children_with_tokens()
                        .filter_map(NodeOrToken::into_token)
                        .find(|t| t.kind().token() == Some(T::Variable))
                    else {
                        continue;
                    };
                    fields.push(Field {
                        name: var.text().trim_start_matches('$').to_string(),
                        ty: ty.clone(),
                        visibility: modifiers
                            .iter()
                            .find(|w| matches!(w.as_str(), "public" | "protected" | "private"))
                            .cloned()
                            .unwrap_or_else(|| "public".into()),
                        is_static: modifiers.iter().any(|w| w == "static"),
                        readonly: modifiers.iter().any(|w| w == "readonly"),
                        has_default: item
                            .children_with_tokens()
                            .any(|e| e.kind().token() == Some(T::Eq)),
                        declaration: TextRange::new(ts(start), ts((decl_end + 1).min(text.len()))),
                        single: items.len() == 1,
                    });
                }
                after_fields = decl_end;
            }
            Some(N::ClassConstDecl | N::TraitUse | N::EnumCase) => {
                after_fields = line_end(text, usize::from(m.text_range().end()));
            }
            Some(N::MethodDecl) => {
                if let Some(name) = m
                    .children()
                    .find(|c| kind(c) == Some(N::Identifier))
                    .and_then(|i| i.first_token())
                {
                    methods.push(name.text().to_ascii_lowercase());
                }
            }
            _ => {}
        }
    }
    Some(ClassFacts {
        fqn,
        name,
        kind: class_kind,
        parent,
        fields,
        methods,
        end: ts(end),
        after_fields: ts((after_fields + 1).min(text.len())),
        indent: format!("{decl_indent}{unit}"),
        unit: unit.to_string(),
        names,
    })
}

/// Generate a class docblock and an optional typed property in an existing
/// newly-created class. Both edits can be applied as a single undo step.
/// Returns `None` when the selected file template did not produce that class.
pub fn new_class_declarations(
    text: &str,
    class_name: &str,
    unit: &str,
    field: Option<(&str, &str)>,
    render: TemplateRenderer<'_>,
) -> Option<Vec<(TextRange, String)>> {
    let root = parse(text).syntax_node();
    let decl = root.descendants().find(|node| {
        kind(node) == Some(N::ClassDecl)
            && node
                .children()
                .find(|child| kind(child) == Some(N::Identifier))
                .and_then(|id| id.first_token())
                .is_some_and(|id| id.text() == class_name)
    })?;
    let at = usize::from(decl.text_range().start());
    let facts = class_at(text, ts(at), unit)?;
    let namespace = facts.names.namespace.clone();
    let field_name = field.map_or("", |(name, _)| name);
    let type_hint = field.map_or("", |(_, ty)| ty);
    let vars = [
        ("NAMESPACE", namespace),
        ("NAME", class_name.to_string()),
        ("CLASS_NAME", class_name.to_string()),
        ("TYPE_HINT", type_hint.to_string()),
        ("FIELD_NAME", field_name.to_string()),
    ];
    let mut edits = Vec::new();
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    // A custom file template may already include a class PHPDoc block.
    if doc_comment(&decl).is_none() {
        if let Some(doc) = render("PHP Class Doc Comment", &vars) {
            let start = line_start(text, at);
            let indent = &text[start..at];
            let doc = doc.replace("\r\n", "\n").replace('\r', "\n");
            edits.push((
                TextRange::empty(ts(start)),
                format!("{}\n", indent_block(doc.trim(), indent)).replace('\n', newline),
            ));
        }
    }
    if let Some((name, ty)) = field {
        if facts.fields.iter().any(|existing| existing.name == name) {
            return None;
        }
        let doc = render("PHP Field Doc Comment", &vars)
            .map(|doc| {
                let doc = doc.replace("\r\n", "\n").replace('\r', "\n");
                format!("{}\n", indent_block(doc.trim(), &facts.indent))
            })
            .unwrap_or_default();
        edits.push((
            TextRange::empty(facts.after_fields),
            format!("{doc}{}private {ty} ${name};\n", facts.indent).replace('\n', newline),
        ));
    }
    Some(edits)
}

/// A type for a generated PHP property must parse as exactly one typed
/// property; reject injected statements, malformed types and empty hints.
pub fn valid_new_field_type(ty: &str) -> bool {
    if ty.trim().is_empty() || ty.contains('\n') || ty.contains('\r') {
        return false;
    }
    let src = format!("<?php class Generated {{ private {ty} $field; }}");
    if !parse(&src).errors().is_empty() {
        return false;
    }
    class_at(&src, ts(src.find("$field").unwrap()), "    ")
        .is_some_and(|facts| facts.fields.len() == 1 && facts.fields[0].ty.is_some())
}

/// Options of the Generate actions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GenerateOptions {
    /// Constructor: promote the chosen properties into its parameters.
    pub promoted: bool,
    /// Constructor / methods: add a PHPDoc block.
    pub phpdoc: bool,
    /// Constructor: call `parent::__construct(...)`.
    pub parent_call: bool,
    /// Setters return `static` (`return $this;`).
    pub fluent: bool,
    /// Overrides get `#[\Override]` (PHP 8.3+).
    pub override_attribute: bool,
    /// Field-name prefixes stripped for accessor and parameter names.
    pub prefixes: Vec<String>,
}

fn strip_prefix<'a>(name: &'a str, prefixes: &[String]) -> &'a str {
    for p in prefixes {
        if let Some(rest) = name.strip_prefix(p.as_str()) {
            if !rest.is_empty() {
                return rest;
            }
        }
    }
    name
}

fn ucfirst(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

fn lcfirst(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Indents every non-empty line of `code` by `indent`.
fn indent_block(code: &str, indent: &str) -> String {
    code.lines()
        .map(|l| {
            if l.is_empty() {
                String::new()
            } else {
                format!("{indent}{l}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The edits generating a constructor for `fields` (names) of `facts`.
pub fn constructor(
    facts: &ClassFacts,
    fields: &[String],
    parent_params: Option<&[super::model::ParamInfo]>,
    options: &GenerateOptions,
) -> Vec<(TextRange, String)> {
    constructor_with(facts, fields, parent_params, options, &|_, _| None)
}

/// Constructor generated through the active PHP code and function-doc templates.
pub fn constructor_with(
    facts: &ClassFacts,
    fields: &[String],
    parent_params: Option<&[super::model::ParamInfo]>,
    options: &GenerateOptions,
    render: TemplateRenderer,
) -> Vec<(TextRange, String)> {
    constructor_impl(facts, fields, parent_params, None, options, render)
}

fn constructor_impl(
    facts: &ClassFacts,
    fields: &[String],
    parent_params: Option<&[super::model::ParamInfo]>,
    native_parent: Option<&[NativeParameter]>,
    options: &GenerateOptions,
    render: TemplateRenderer,
) -> Vec<(TextRange, String)> {
    let u = &facts.unit;
    let chosen: Vec<&Field> = facts
        .fields
        .iter()
        .filter(|f| fields.contains(&f.name) && !f.is_static)
        .collect();
    let mut params: Vec<String> = Vec::new();
    let mut optional_params = Vec::new();
    let mut variadic_params = Vec::new();
    let promoted_names: Vec<String> = chosen
        .iter()
        .filter(|f| options.promoted && f.single && !f.has_default)
        .map(|f| f.name.clone())
        .collect();
    let mut field_parameters = Vec::new();
    for f in &chosen {
        let promoted = options.promoted && f.single && !f.has_default;
        let mut name = if promoted {
            f.name.clone()
        } else {
            lcfirst(strip_prefix(&f.name, &options.prefixes))
        };
        if name.is_empty() {
            name = f.name.clone();
        }
        let base = name.clone();
        let mut suffix = 2;
        while !promoted && (promoted_names.contains(&name) || field_parameters.contains(&name)) {
            name = format!("{base}{suffix}");
            suffix += 1;
        }
        field_parameters.push(name);
    }
    let mut used = field_parameters.clone();
    used.extend(chosen.iter().map(|f| f.name.clone()));
    let mut doc: Vec<String> = Vec::new();
    let mut body: Vec<String> = Vec::new();
    let mut edits = Vec::new();
    if let (true, Some(parent)) = (options.parent_call, parent_params) {
        let mut args = Vec::new();
        for (index, original) in parent.iter().enumerate() {
            let mut p = original.clone();
            let base = p.name.clone();
            let mut suffix = 2;
            while used.contains(&p.name) {
                p.name = format!("{base}{suffix}");
                suffix += 1;
            }
            used.push(p.name.clone());
            let rendered = native_parent
                .and_then(|ps| ps.get(index))
                .map(|n| {
                    let mut n = n.clone();
                    n.name = p.name.clone();
                    n.render()
                })
                .unwrap_or_else(|| {
                    let mut native = p.clone();
                    native.ty = native.ty.base_type();
                    param_text(&native, &facts.names)
                });
            if p.variadic {
                variadic_params.push(rendered);
            } else if p.has_default {
                optional_params.push(rendered);
            } else {
                params.push(rendered);
            }
            args.push(format!(
                "{}${}",
                if p.variadic { "..." } else { "" },
                p.name
            ));
            if options.phpdoc {
                doc.push(format!(
                    " * @param {} ${}",
                    short_type(&p.ty, &facts.names),
                    p.name
                ));
            }
        }
        body.push(format!("parent::__construct({});", args.join(", ")));
    }
    for (index, f) in chosen.iter().enumerate() {
        let pname = &field_parameters[index];
        let ty = f.ty.clone().map(|t| format!("{t} ")).unwrap_or_default();
        if options.promoted && f.single && !f.has_default {
            let readonly = if f.readonly { "readonly " } else { "" };
            params.push(format!("{} {readonly}{ty}${}", f.visibility, f.name));
            edits.push((f.declaration, String::new()));
        } else {
            params.push(format!("{ty}${pname}"));
            body.push(format!("$this->{} = ${pname};", f.name));
        }
        if options.phpdoc {
            doc.push(format!(
                " * @param {}${pname}",
                f.ty.clone()
                    .map(|t| format!("{t} "))
                    .unwrap_or_else(|| "mixed ".into())
            ));
        }
    }
    params.extend(optional_params);
    params.extend(variadic_params);
    let mut code = String::new();
    if options.phpdoc && !doc.is_empty() {
        let vars = [
            ("PARAM_DOC", doc.join("\n")),
            ("TYPE_HINT", "void".to_string()),
            ("THROWS_DOC", String::new()),
        ];
        let comment = render("PHP Function Doc Comment", &vars)
            .unwrap_or_else(|| format!("/**\n{}\n */", doc.join("\n")));
        code.push_str(comment.trim_end());
        code.push('\n');
    }
    let one_line = params.join(", ");
    let params_text = if one_line.len() > 80 {
        format!(
            "\n{}\n",
            params
                .iter()
                .map(|p| format!("{u}{p},"))
                .collect::<Vec<_>>()
                .join("\n")
                .trim_end_matches(',')
        )
    } else {
        one_line.clone()
    };
    let body_text = body
        .iter()
        .map(|line| format!("    {line}"))
        .collect::<Vec<_>>()
        .join("\n");
    let template_params = if one_line.len() > 80 {
        format!(
            "\n{}\n",
            params
                .iter()
                .map(|p| format!("    {p},"))
                .collect::<Vec<_>>()
                .join("\n")
                .trim_end_matches(',')
        )
    } else {
        params_text.clone()
    };
    let vars = [
        ("PARAM_LIST", template_params),
        ("BODY", body_text),
        ("NAME", facts.name.clone()),
    ];
    if let Some(template) = render("PHP Constructor", &vars) {
        code.push_str(&unit_indent(template.trim_end(), u));
        code.push('\n');
    } else {
        code.push_str(&format!("public function __construct({params_text})\n{{\n"));
        for line in &body {
            code.push_str(&format!("{u}{line}\n"));
        }
        code.push_str("}\n");
    }
    let at = if facts.fields.is_empty() {
        facts.end
    } else {
        facts.after_fields
    };
    let code = format!("\n{}\n", indent_block(&code, &facts.indent));
    edits.push((TextRange::empty(at), code));
    edits
}

/// Renders a code template ("PHP Getter Method" / "PHP Setter Method")
/// with variables; `None` uses the built-in shape.
pub type TemplateRenderer<'a> = &'a dyn Fn(&str, &[(&str, String)]) -> Option<String>;

/// Getters and/or setters for `fields`.
pub fn accessors(
    facts: &ClassFacts,
    fields: &[String],
    getters: bool,
    setters: bool,
    options: &GenerateOptions,
) -> String {
    accessors_with(facts, fields, getters, setters, options, &|_, _| None)
}

/// [`accessors`] through the "PHP Getter Method" / "PHP Setter Method"
/// code templates (fluent setters keep the built-in shape: the template
/// has no `return $this`).
pub fn accessors_with(
    facts: &ClassFacts,
    fields: &[String],
    getters: bool,
    setters: bool,
    options: &GenerateOptions,
    render: TemplateRenderer,
) -> String {
    accessors_impl(facts, fields, getters, setters, options, (8, 4), render)
}

fn accessors_impl(
    facts: &ClassFacts,
    fields: &[String],
    getters: bool,
    setters: bool,
    options: &GenerateOptions,
    version: (u8, u8),
    render: TemplateRenderer,
) -> String {
    let u = &facts.unit;
    let mut out = String::new();
    for f in facts.fields.iter().filter(|f| fields.contains(&f.name)) {
        let base = ucfirst(strip_prefix(&f.name, &options.prefixes));
        let pname = lcfirst(&base);
        let ty = f.ty.clone();
        let getter_ty = if version >= (7, 0) { ty.clone() } else { None };
        let target = if f.is_static {
            format!("self::${}", f.name)
        } else {
            format!("$this->{}", f.name)
        };
        let stat = if f.is_static { "static " } else { "" };
        let bool_like = ty
            .as_deref()
            .is_some_and(|t| matches!(t.trim_start_matches('?'), "bool" | "true" | "false"));
        if getters {
            let getter = if bool_like && !base.starts_with("Is") {
                format!("is{base}")
            } else {
                format!("get{base}")
            };
            if !facts.methods.contains(&getter.to_ascii_lowercase()) {
                let vars = [
                    (
                        "STATIC",
                        if f.is_static {
                            "static".to_string()
                        } else {
                            String::new()
                        },
                    ),
                    ("GET_OR_IS", getter[..getter.len() - base.len()].to_string()),
                    ("NAME", base.clone()),
                    ("RETURN_TYPE", getter_ty.clone().unwrap_or_default()),
                    ("TYPE_HINT", ty.clone().unwrap_or_default()),
                    ("FIELD_NAME", f.name.clone()),
                ];
                match render("PHP Getter Method", &vars) {
                    Some(text) => out.push_str(&format!("\n{}\n", unit_indent(&text, u))),
                    None => {
                        let ret = getter_ty
                            .as_ref()
                            .map(|t| format!(": {t}"))
                            .unwrap_or_default();
                        out.push_str(&format!(
                            "\npublic {stat}function {getter}(){ret}\n{{\n{u}return {target};\n}}\n"
                        ));
                    }
                }
            }
        }
        if setters && !f.readonly {
            let setter = format!("set{base}");
            if !facts.methods.contains(&setter.to_ascii_lowercase()) {
                let pty = ty.as_ref().map(|t| format!("{t} ")).unwrap_or_default();
                let (ret, tail) = if options.fluent && !f.is_static {
                    (
                        if version >= (8, 0) { ": static" } else { "" },
                        format!("\n{u}return $this;"),
                    )
                } else {
                    (if version >= (7, 1) { ": void" } else { "" }, String::new())
                };
                let vars = [
                    (
                        "STATIC",
                        if f.is_static {
                            "static".to_string()
                        } else {
                            String::new()
                        },
                    ),
                    ("NAME", base.clone()),
                    ("RETURN_TYPE", ret.trim_start_matches(": ").to_string()),
                    (
                        "FLUENT_RETURN",
                        if options.fluent && !f.is_static {
                            "return $this;".to_string()
                        } else {
                            String::new()
                        },
                    ),
                    ("SCALAR_TYPE_HINT", ty.clone().unwrap_or_default()),
                    ("TYPE_HINT", ty.clone().unwrap_or_default()),
                    ("PARAM_NAME", pname.clone()),
                    ("FIELD_NAME", f.name.clone()),
                ];
                let templated = render("PHP Setter Method", &vars);
                match templated {
                    Some(mut text) => {
                        // Fluent setters still return the receiver when an older user
                        // override does not use the optional FLUENT_RETURN variable.
                        if options.fluent && !f.is_static && !text.contains("return $this;") {
                            if let Some(close) = text.rfind('}') {
                                text.insert_str(close, "    return $this;\n");
                            }
                        }
                        out.push_str(&format!("\n{}\n", unit_indent(&text, u)));
                    }
                    None => out.push_str(&format!(
                        "\npublic {stat}function {setter}({pty}${pname}){ret}\n{{\n{u}{target} = ${pname};{tail}\n}}\n"
                    )),
                }
            }
        }
    }
    indent_block(&out, &facts.indent) + "\n"
}

/// Template text indented with four spaces → the class's indent unit.
fn unit_indent(text: &str, unit: &str) -> String {
    text.lines()
        .map(|line| {
            let spaces = line.chars().take_while(|c| *c == ' ').count();
            let levels = spaces / 4;
            format!("{}{}", unit.repeat(levels), &line[levels * 4..])
        })
        .collect::<Vec<_>>()
        .join("\n")
        // `public  function` when STATIC is empty.
        .replace("public  function", "public function")
}

/// `__toString()` listing `fields`.
pub fn to_string_method(facts: &ClassFacts, fields: &[String]) -> String {
    let u = &facts.unit;
    let parts: Vec<String> = facts
        .fields
        .iter()
        .filter(|f| fields.contains(&f.name) && !f.is_static)
        .map(|f| f.name.clone())
        .collect();
    let body = if parts.is_empty() {
        format!("{u}return '{}';", facts.name)
    } else {
        let format = parts
            .iter()
            .map(|p| format!("{p}=%s"))
            .collect::<Vec<_>>()
            .join(", ");
        let args = parts
            .iter()
            .map(|p| format!("$this->{p}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{u}return sprintf('{}({format})', {args});", facts.name)
    };
    indent_block(
        &format!("\npublic function __toString(): string\n{{\n{body}\n}}\n"),
        &facts.indent,
    ) + "\n"
}

/// A method that can be implemented or overridden: `(owner, method)`.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub owner: String,
    pub owner_kind: ClassKind,
    pub method: MethodInfo,
    /// Source-native signature rebound to this generation context.
    pub native: NativeMethodSignature,
}

impl Candidate {
    pub fn abstract_(&self) -> bool {
        self.method.is_abstract || self.owner_kind == ClassKind::Interface
    }
}

/// Methods of the supertypes the class does not declare: abstract ones to
/// implement (`implement`), or overridable ones.
pub fn candidates(db: &PhpDb, facts: &ClassFacts, implement: bool) -> Vec<Candidate> {
    let mut out: Vec<Candidate> = Vec::new();
    let Some(class) = db.class(&facts.fqn) else {
        return out;
    };
    for (i, (h, _)) in db.hierarchy(&class.self_type()).iter().enumerate() {
        if i == 0 {
            continue;
        }
        for m in &h.methods {
            let lower = m.name.to_ascii_lowercase();
            if m.magic
                || m.is_final
                || m.visibility == Visibility::Private
                || facts.methods.contains(&lower)
                || out
                    .iter()
                    .any(|c| c.method.name.eq_ignore_ascii_case(&m.name))
            {
                continue;
            }
            let abstract_ = m.is_abstract || h.kind == ClassKind::Interface;
            // A concrete implementation further up satisfies an interface.
            if implement && !abstract_ {
                continue;
            }
            let Ok(native) = native_method_signature(db, &h.fqn, m, &facts.names, (8, 4)) else {
                continue;
            };
            out.push(Candidate {
                owner: h.fqn.clone(),
                owner_kind: h.kind,
                method: m.clone(),
                native,
            });
        }
    }
    if implement {
        // Drop abstract methods already implemented by a parent class.
        let concrete: Vec<String> = db
            .hierarchy(&class.self_type())
            .iter()
            .skip(1)
            .filter(|(h, _)| h.kind == ClassKind::Class)
            .flat_map(|(h, _)| {
                h.methods
                    .iter()
                    .filter(|m| !m.is_abstract && !m.magic)
                    .map(|m| m.name.to_ascii_lowercase())
            })
            .collect();
        out.retain(|c| !concrete.contains(&c.method.name.to_ascii_lowercase()));
    }
    out
}

/// The method stubs for `chosen`.
pub fn method_stubs(facts: &ClassFacts, chosen: &[Candidate], options: &GenerateOptions) -> String {
    method_stubs_with(facts, chosen, options, &|_, _| None)
}

/// Implement/override method bodies from PHP code templates; without a
/// matching template the built-in parent call or TODO body is used.
pub fn method_stubs_with(
    facts: &ClassFacts,
    chosen: &[Candidate],
    options: &GenerateOptions,
    render: TemplateRenderer,
) -> String {
    let u = &facts.unit;
    let mut out = String::new();
    for c in chosen {
        let m = &c.method;
        let params: Vec<String> = c
            .native
            .params
            .iter()
            .map(NativeParameter::render)
            .collect();
        let ret = c
            .native
            .return_type
            .as_ref()
            .map(|t| format!(": {t}"))
            .unwrap_or_default();
        let visibility = match m.visibility {
            Visibility::Public => "public",
            Visibility::Protected => "protected",
            Visibility::Private => "private",
        };
        let stat = if m.is_static { "static " } else { "" };
        if options.phpdoc {
            let vars = [
                ("NAME", m.name.clone()),
                ("PARAM_DOC", " * @inheritDoc".to_string()),
                ("TYPE_HINT", "void".to_string()),
                ("THROWS_DOC", String::new()),
            ];
            let doc = render("PHP Function Doc Comment", &vars)
                .unwrap_or_else(|| "/**\n * @inheritDoc\n */".into());
            out.push('\n');
            out.push_str(doc.trim_end());
        }
        if options.override_attribute && !c.abstract_() {
            out.push_str("\n#[\\Override]");
        }
        let args: Vec<String> = m
            .params
            .iter()
            .map(|p| format!("{}${}", if p.variadic { "..." } else { "" }, p.name))
            .collect();
        let void = matches!(m.declared_return, Some(PhpType::Void | PhpType::Never))
            || m.name == "__construct";
        let vars = [
            ("NAME", m.name.clone()),
            ("PARAM_LIST", args.join(", ")),
            (
                "RETURN",
                if void {
                    String::new()
                } else {
                    "return ".into()
                },
            ),
        ];
        let template = if c.abstract_() {
            render("PHP Implemented Method Body", &vars)
        } else {
            render("PHP Overridden Method Body", &vars)
        };
        let body = if let Some(template) = template {
            unit_indent(template.trim_end(), u)
                .lines()
                .map(|line| {
                    if line.is_empty() {
                        String::new()
                    } else {
                        format!("{u}{line}")
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else if c.abstract_() {
            format!("{u}// TODO: Implement {}() method.", m.name)
        } else {
            let call = format!("parent::{}({})", m.name, args.join(", "));
            if void {
                format!("{u}{call};")
            } else {
                format!("{u}return {call};")
            }
        };
        out.push_str(&format!(
            "\n{visibility} {stat}function {}{}({}){ret}\n{{\n{body}\n}}\n",
            if m.by_ref { "&" } else { "" },
            m.name,
            params.join(", ")
        ));
    }
    indent_block(&out, &facts.indent) + "\n"
}

/// A PHPDoc block for the function or method at `offset` (none when it
/// has one): where it goes and its text.
pub fn phpdoc_at(text: &str, offset: TextSize) -> Option<(TextSize, String)> {
    let root = parse(text).syntax_node();
    let token = significant_token_at(&root, offset)?;
    let func = token
        .parent_ancestors()
        .find(|a| matches!(kind(a), Some(N::FunctionDecl | N::MethodDecl)))?;
    if doc_comment(&func).is_some() {
        return None;
    }
    let names = NameContext::at(&root, func.text_range().start());
    let start = usize::from(func.text_range().start());
    let ls = line_start(text, start);
    let indent: String = text[ls..]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();
    let mut lines = Vec::new();
    for p in func.descendants().filter(|n| kind(n) == Some(N::Param)) {
        let ty = p
            .children()
            .find(|c| {
                matches!(
                    kind(c),
                    Some(N::NamedType | N::NullableType | N::UnionType | N::IntersectionType)
                )
            })
            .map(|t| significant_text(&t))
            .unwrap_or_else(|| "mixed".into());
        let var = p
            .children_with_tokens()
            .filter_map(NodeOrToken::into_token)
            .find(|t| t.kind().token() == Some(T::Variable))?;
        let variadic = p
            .children_with_tokens()
            .any(|e| e.kind().token() == Some(T::Ellipsis));
        lines.push(format!(
            "@param {ty} {}{}",
            if variadic { "..." } else { "" },
            var.text()
        ));
    }
    if let Some(rt) = func.children().find(|c| kind(c) == Some(N::ReturnType)) {
        let ty = significant_text(&rt)
            .trim_start_matches(':')
            .trim()
            .to_string();
        if ty != "void" || lines.is_empty() {
            lines.push(format!("@return {ty}"));
        }
    }
    // Thrown classes.
    let mut thrown: Vec<String> = Vec::new();
    for t in func.descendants().filter(|n| kind(n) == Some(N::ThrowExpr)) {
        if t.ancestors().skip(1).take_while(|a| *a != func).any(|a| {
            matches!(
                kind(&a),
                Some(N::Closure | N::ArrowFunction | N::FunctionDecl)
            )
        }) {
            continue;
        }
        if let Some(name) = t
            .descendants()
            .find(|n| kind(n) == Some(N::NewExpr))
            .and_then(|n| n.children().find(|c| kind(c) == Some(N::Name)))
            .and_then(|n| n.first_token())
        {
            let fqn = names.resolve_class_name(name.text());
            let short = short_type(&PhpType::named(fqn), &names);
            if !thrown.contains(&short) {
                thrown.push(short);
            }
        }
    }
    for t in thrown {
        lines.push(format!("@throws {t}"));
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    let mut doc = format!("{indent}/**\n");
    for l in lines {
        if l.is_empty() {
            doc.push_str(&format!("{indent} *\n"));
        } else {
            doc.push_str(&format!("{indent} * {l}\n"));
        }
    }
    doc.push_str(&format!("{indent} */\n"));
    // Above the attributes / modifiers of the declaration.
    Some((ts(ls), doc))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::db::MemorySource;
    use std::sync::Arc;

    #[test]
    fn class_and_field_doc_templates_insert_valid_declarations() {
        let source = "<?php\nnamespace Shop\\Catalog;\n\nclass Item\n{\n\n}\n";
        let render = |name: &str, vars: &[(&str, String)]| {
            let get = |key| vars.iter().find(|(k, _)| *k == key).unwrap().1.as_str();
            match name {
                "PHP Class Doc Comment" => Some(format!(
                    "/**\n * {} in {}\n */",
                    get("NAME"),
                    get("NAMESPACE")
                )),
                "PHP Field Doc Comment" => Some(format!(
                    "/**\n * {} ${}\n */",
                    get("TYPE_HINT"),
                    get("FIELD_NAME")
                )),
                _ => None,
            }
        };
        let edits =
            new_class_declarations(source, "Item", "    ", Some(("sku", "?string")), &render)
                .unwrap();
        assert_eq!(edits.len(), 2);
        let mut output = source.to_string();
        for (range, inserted) in edits.into_iter().rev() {
            output.insert_str(usize::from(range.start()), &inserted);
        }
        assert!(
            output.contains(" * Item in Shop\\Catalog\n */\nclass Item"),
            "{output}"
        );
        assert!(
            output.contains("    /**\n     * ?string $sku\n     */\n    private ?string $sku;"),
            "{output}"
        );
        assert!(parse(&output).errors().is_empty(), "{output}");
        assert!(valid_new_field_type("?string"));
        assert!(valid_new_field_type("Foo|Bar"));
        assert!(!valid_new_field_type(""));
        assert!(!valid_new_field_type("int; public $oops"));
        assert!(!valid_new_field_type("int\npublic"));
    }

    #[test]
    fn new_class_docs_preserve_crlf_and_existing_docblock() {
        let source = "<?php\r\n/** Existing documentation */\r\nclass Item\r\n{\r\n}\r\n";
        let render = |name: &str, _: &[(&str, String)]| match name {
            "PHP Class Doc Comment" => Some("/** Replacement */".into()),
            "PHP Field Doc Comment" => Some("/**\r\n * Description\n */".into()),
            _ => None,
        };
        let edits =
            new_class_declarations(source, "Item", "    ", Some(("sku", "string")), &render)
                .unwrap();
        assert_eq!(edits.len(), 1);
        let mut output = source.to_string();
        for (range, inserted) in edits.into_iter().rev() {
            output.insert_str(usize::from(range.start()), &inserted);
        }
        assert!(output.contains("/** Existing documentation */\r\nclass Item"));
        assert!(!output.contains("Replacement"));
        assert!(output
            .contains("    /**\r\n     * Description\r\n     */\r\n    private string $sku;\r\n"));
        assert!(!output.replace("\r\n", "").contains('\n'));
        assert!(parse(&output).errors().is_empty(), "{output}");
    }

    #[test]
    fn crlf_doc_templates_do_not_leak_carriage_returns_into_lf_files() {
        let source = "<?php\nclass Item\n{\n}\n";
        let render = |name: &str, _: &[(&str, String)]| match name {
            "PHP Class Doc Comment" => Some("/**\r\n * Class\r\n */".into()),
            "PHP Field Doc Comment" => Some("/**\r\n * Field\r\n */".into()),
            _ => None,
        };
        let output = apply(
            source,
            new_class_declarations(source, "Item", "    ", Some(("sku", "string")), &render)
                .unwrap(),
        );
        assert!(
            output.contains("/**\n * Class\n */\nclass Item"),
            "{output}"
        );
        assert!(output.contains("    /**\n     * Field\n     */\n    private string $sku;"));
        assert!(!output.contains('\r'));
        assert!(parse(&output).errors().is_empty(), "{output}");
    }

    const CLASS: &str = "<?php\nnamespace App;\n\nclass User extends Model\n{\n    private string $name;\n    protected ?int $m_age = null;\n    private bool $active;\n    public static int $count = 0;\n\n    public function getName(): string\n    {\n        return $this->name;\n    }\n}\n";

    fn apply(text: &str, mut edits: Vec<(TextRange, String)>) -> String {
        edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
        let mut out = text.to_string();
        for (r, s) in edits {
            out.replace_range(std::ops::Range::<usize>::from(r), &s);
        }
        out
    }

    #[test]
    fn accessors_follow_the_getter_and_setter_code_templates() {
        let src = "<?php\nclass Cart {\n    private int $total;\n}\n";
        let facts = class_at(
            src,
            TextSize::new(src.find("total").unwrap() as u32),
            "    ",
        )
        .unwrap();
        let render = |name: &str, vars: &[(&str, String)]| {
            let get = |k: &str| {
                vars.iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            };
            Some(match name {
                "PHP Getter Method" => format!(
                    "/** custom */\npublic function {}{}(): {}\n{{\n    return $this->{};\n}}",
                    get("GET_OR_IS"),
                    get("NAME"),
                    get("RETURN_TYPE"),
                    get("FIELD_NAME")
                ),
                _ => format!(
                    "public function set{}(${})\n{{\n    $this->{} = ${};\n}}",
                    get("NAME"),
                    get("PARAM_NAME"),
                    get("FIELD_NAME"),
                    get("PARAM_NAME")
                ),
            })
        };
        let out = accessors_with(
            &facts,
            &["total".to_string()],
            true,
            true,
            &GenerateOptions::default(),
            &render,
        );
        assert!(out.contains("/** custom */"), "{out}");
        assert!(out.contains("public function getTotal(): int"), "{out}");
        assert!(out.contains("public function setTotal($total)"), "{out}");
        // Without templates: the built-in shape.
        let plain = accessors(
            &facts,
            &["total".to_string()],
            true,
            false,
            &GenerateOptions::default(),
        );
        assert!(plain.contains("public function getTotal(): int"), "{plain}");
    }

    #[test]
    fn constructor_uses_code_and_function_doc_templates_with_promotion() {
        let src = "<?php\nclass Cart\n{\n    private int $total;\n}\n";
        let facts = class_at(src, ts(src.find("total").unwrap()), "    ").unwrap();
        let render = |name: &str, vars: &[(&str, String)]| {
            let value = |key| vars.iter().find(|(k, _)| *k == key).unwrap().1.clone();
            match name {
                "PHP Constructor" => Some(format!(
                    "public function __construct({})\n{{\n    // from project template\n{}\n}}",
                    value("PARAM_LIST"),
                    value("BODY")
                )),
                "PHP Function Doc Comment" => Some(format!(
                    "/**\n * custom documentation\n{}\n */",
                    value("PARAM_DOC")
                )),
                _ => None,
            }
        };
        let options = GenerateOptions {
            promoted: true,
            phpdoc: true,
            ..Default::default()
        };
        let out = apply(
            src,
            constructor_with(&facts, &["total".into()], None, &options, &render),
        );
        assert!(!out.contains("private int $total;"), "{out}");
        assert!(
            out.contains("     * custom documentation\n     * @param int $total\n     */"),
            "{out}"
        );
        assert!(out.contains("    // from project template"), "{out}");
        assert!(out.contains("__construct(private int $total)"), "{out}");
    }

    #[test]
    fn fluent_setter_keeps_custom_template_and_returns_receiver() {
        let src = "<?php\nclass Cart\n{\n    private int $total;\n}\n";
        let facts = class_at(src, ts(src.find("total").unwrap()), "    ").unwrap();
        let render = |name: &str, vars: &[(&str, String)]| {
            (name == "PHP Setter Method").then(|| {
                let ret = vars.iter().find(|(k, _)| *k == "RETURN_TYPE").unwrap().1.as_str();
                format!("public function setTotal(int $total): {ret}\n{{\n    // custom setter\n    $this->total = $total;\n}}")
            })
        };
        let code = accessors_with(
            &facts,
            &["total".into()],
            false,
            true,
            &GenerateOptions {
                fluent: true,
                ..Default::default()
            },
            &render,
        );
        assert!(code.contains("// custom setter"), "{code}");
        assert!(code.contains(": static\n"), "{code}");
        assert!(code.contains("        return $this;\n    }"), "{code}");
    }

    #[test]
    fn class_facts() {
        let f = class_at(CLASS, ts(CLASS.find("getName").unwrap()), "    ").unwrap();
        assert_eq!(f.fqn, "App\\User");
        assert_eq!(f.parent.as_deref(), Some("App\\Model"));
        let fields: Vec<(&str, Option<&str>)> = f
            .fields
            .iter()
            .map(|x| (x.name.as_str(), x.ty.as_deref()))
            .collect();
        assert_eq!(
            fields,
            vec![
                ("name", Some("string")),
                ("m_age", Some("?int")),
                ("active", Some("bool")),
                ("count", Some("int"))
            ]
        );
        assert_eq!(f.methods, vec!["getname".to_string()]);
        assert_eq!(&CLASS[usize::from(f.end)..], "}\n");
        assert!(CLASS[..usize::from(f.after_fields)].ends_with("$count = 0;\n"));
    }

    #[test]
    fn constructors_accessors_and_to_string() {
        let f = class_at(CLASS, ts(CLASS.find("getName").unwrap()), "    ").unwrap();
        let options = GenerateOptions {
            prefixes: vec!["m_".into()],
            ..Default::default()
        };
        let out = apply(
            CLASS,
            constructor(&f, &["name".into(), "m_age".into()], None, &options),
        );
        assert!(out.contains("    public static int $count = 0;\n\n    public function __construct(string $name, ?int $age)\n    {\n        $this->name = $name;\n        $this->m_age = $age;\n    }\n\n"), "{out}");
        let promoted = GenerateOptions {
            promoted: true,
            phpdoc: true,
            parent_call: true,
            ..options.clone()
        };
        let parent = [crate::php::model::ParamInfo {
            name: "id".into(),
            ty: PhpType::Int,
            has_default: false,
            default: None,
            variadic: false,
            by_ref: false,
            promoted: false,
        }];
        let out = apply(
            CLASS,
            constructor(&f, &["name".into()], Some(&parent), &promoted),
        );
        assert!(!out.contains("private string $name;"), "{out}");
        assert!(out.contains("    /**\n     * @param int $id\n     * @param string $name\n     */\n    public function __construct(int $id, private string $name)\n    {\n        parent::__construct($id);\n    }\n"), "{out}");
        let acc = accessors(
            &f,
            &[
                "name".into(),
                "m_age".into(),
                "active".into(),
                "count".into(),
            ],
            true,
            true,
            &GenerateOptions {
                fluent: true,
                ..options.clone()
            },
        );
        assert!(!acc.contains("function getName"), "existing getter kept");
        assert!(acc.contains("    public function setName(string $name): static\n    {\n        $this->name = $name;\n        return $this;\n    }"), "{acc}");
        assert!(
            acc.contains("    public function getAge(): ?int\n"),
            "{acc}"
        );
        assert!(
            acc.contains("    public function isActive(): bool\n"),
            "{acc}"
        );
        assert!(acc.contains("    public static function setCount(int $count): void\n    {\n        self::$count = $count;\n    }"), "{acc}");
        let s = to_string_method(&f, &["name".into(), "active".into()]);
        assert!(
            s.contains("return sprintf('User(name=%s, active=%s)', $this->name, $this->active);"),
            "{s}"
        );
    }

    #[test]
    fn implement_and_override() {
        let source = MemorySource::new();
        source.insert("/p/Model.php", "<?php namespace App;\nabstract class Model implements \\JsonSerializable {\n public function save(array $options = []): bool { return true; }\n abstract protected function table(): string;\n final public function key() {}\n private function hidden() {}\n public function jsonSerialize(): mixed { return []; }\n}\n");
        source.insert(
            "/p/Json.php",
            "<?php\ninterface JsonSerializable { public function jsonSerialize(): mixed; }\n",
        );
        let db = PhpDb::new(Arc::new(source));
        let text = "<?php\nnamespace App;\n\nclass Admin extends Model\n{\n}\n";
        db.set_overlay("/p/Admin.php", text);
        let f = class_at(text, ts(text.find("Admin").unwrap()), "    ").unwrap();
        let implement = candidates(&db, &f, true);
        assert_eq!(
            implement
                .iter()
                .map(|c| c.method.name.as_str())
                .collect::<Vec<_>>(),
            vec!["table"]
        );
        let overridable = candidates(&db, &f, false);
        let names: Vec<&str> = overridable.iter().map(|c| c.method.name.as_str()).collect();
        assert!(
            names.contains(&"save")
                && names.contains(&"table")
                && !names.contains(&"key")
                && !names.contains(&"hidden"),
            "{names:?}"
        );
        let options = GenerateOptions {
            override_attribute: true,
            ..Default::default()
        };
        let save: Vec<Candidate> = overridable
            .into_iter()
            .filter(|c| c.method.name == "save")
            .collect();
        let code = method_stubs(&f, &save, &options);
        assert!(code.contains("    #[\\Override]\n    public function save(array $options = []): bool\n    {\n        return parent::save($options);\n    }"), "{code}");
        let code = method_stubs(&f, &implement, &options);
        assert!(code.contains("    protected function table(): string\n    {\n        // TODO: Implement table() method.\n    }"), "{code}");
        assert!(!code.contains("Override"));
        let custom = method_stubs_with(&f, &implement, &options, &|name, vars| {
            (name == "PHP Implemented Method Body")
                .then(|| format!("// custom implementation of {}", vars[0].1))
        });
        assert!(
            custom.contains("        // custom implementation of table"),
            "{custom}"
        );
        let documented = method_stubs_with(
            &f,
            &save,
            &GenerateOptions {
                phpdoc: true,
                ..options
            },
            &|name, vars| match name {
                "PHP Function Doc Comment" => Some(format!(
                    "/**\n * custom docs for {}\n */",
                    vars.iter().find(|(k, _)| *k == "NAME").unwrap().1
                )),
                "PHP Overridden Method Body" => Some("return false;".into()),
                _ => None,
            },
        );
        assert!(
            documented.contains("     * custom docs for save"),
            "{documented}"
        );
        assert!(documented.contains("        return false;"), "{documented}");
    }

    #[test]
    fn phpdoc_blocks() {
        let text = "<?php\nnamespace App;\nclass A {\n    public function f(int $a, ?User $u, string ...$rest): bool\n    {\n        throw new NotFound();\n    }\n}\n";
        let (at, doc) = phpdoc_at(text, ts(text.find("$a").unwrap())).unwrap();
        assert_eq!(&text[usize::from(at)..usize::from(at) + 10], "    public");
        assert_eq!(doc, "    /**\n     * @param int $a\n     * @param ?User $u\n     * @param string ...$rest\n     * @return bool\n     * @throws NotFound\n     */\n");
        let documented = "<?php\n/** Doc. */\nfunction g() {}\n";
        assert!(phpdoc_at(documented, ts(documented.find("g()").unwrap())).is_none());
    }
    #[test]
    fn generated_implementations_and_overrides_keep_return_by_reference() {
        let files = MemorySource::new();
        files.insert("/p/Base.php","<?php interface Contract {public function &required(int &$value):int;} abstract class Base implements Contract {public function &optional(int &$value):int{return $value;}}");
        let text = "<?php class Child extends Base {}";
        files.insert("/p/Child.php", text);
        let db = PhpDb::new(Arc::new(files));
        let facts = class_at(text, ts(text.find("Child").unwrap()), "    ").unwrap();
        for (implement, name) in [(true, "required"), (false, "optional")] {
            let chosen = candidates(&db, &facts, implement)
                .into_iter()
                .filter(|c| c.method.name == name)
                .collect::<Vec<_>>();
            assert_eq!(chosen.len(), 1);
            let generated = method_stubs(&facts, &chosen, &GenerateOptions::default());
            assert!(
                generated.contains(&format!("function &{name}(int &$value): int")),
                "{generated}"
            );
            let custom =
                method_stubs_with(&facts, &chosen, &GenerateOptions::default(), &|_, _| {
                    Some("return $value;".into())
                });
            assert!(
                custom.contains(&format!("function &{name}(int &$value): int")),
                "{custom}"
            );
            if !implement {
                assert!(generated.contains("return parent::optional($value);"));
            }
            assert!(
                rustphp_syntax::php::parse(&format!("<?php class Generated {{{custom}}}"))
                    .errors()
                    .is_empty()
            );
        }
    }
}
