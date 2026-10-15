//! Shared non-Python inspection consumers. No tool execution or schema downloads.
use super::super::Problem;
use super::*;
use std::collections::{HashMap, HashSet};
fn push(out: &mut Vec<Problem>, range: TextRange, code: &str, message: impl Into<String>) {
    out.push(Problem {
        diagnostic: rustpy_core::Diagnostic::warning(range, code, message),
        fixes: vec![],
    });
}
/// Inspect a complete immutable document. Syntactic validation is retained by
/// the language parser; this adds schema/configuration obligations only.
pub fn inspect(source: &str, path: &Path) -> Vec<Problem> {
    inspect_with_inputs(source, path, &Inputs::default())
}
pub fn inspect_with_inputs(source: &str, path: &Path, inputs: &Inputs) -> Vec<Problem> {
    if source.len() > 2 * 1024 * 1024 {
        return vec![];
    }
    let mut out = Vec::new();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if (name.starts_with("requirements") && name.ends_with(".txt")) || name == "constraints.txt" {
        let parsed = rustpy_packages::requirements_file::parse(source);
        if let Some(installed) = &inputs.installed {
            for requirement in rustpy_packages::parse_requirements(source)
                .into_iter()
                .filter(|r| r.marker.is_none())
                .take(2048)
            {
                let key = rustpy_packages::normalize_name(&requirement.name);
                let actual = installed
                    .iter()
                    .find(|(name, _)| rustpy_packages::normalize_name(name) == key);
                if actual.is_none_or(|(_, v)| {
                    !rustpy_packages::requirements::is_satisfied_by(&requirement, v)
                }) {
                    let spec = format!(
                        "{}{}",
                        requirement.name,
                        requirement.specifier.as_deref().unwrap_or("")
                    );
                    push(
                        &mut out,
                        position(source, requirement.line),
                        "PyPackageRequirements",
                        format!("Package requirement '{spec}' is not satisfied"),
                    );
                    out.last_mut().unwrap().fixes.push(QuickFix {
                        title: super::super::install_package_title(&spec),
                        edits: vec![],
                    });
                }
            }
        }
        for error in parsed.diagnostics {
            push(
                &mut out,
                TextRange::new(
                    TextSize::new(error.range.start as u32),
                    TextSize::new(error.range.end as u32),
                ),
                "PyRequirementSpecifier",
                error.message,
            );
        }
    }
    if inputs.django_complete
        && (ext == "djhtml"
            || (matches!(ext, "html" | "txt")
                && path.components().any(|p| p.as_os_str() == "templates")))
    {
        django_template(source, inputs, &mut out);
    }
    if ext == "toml" {
        match toml::from_str::<toml::Value>(source) {
            Err(error) => {
                let range = error.span().unwrap_or(0..0);
                push(
                    &mut out,
                    TextRange::new(
                        TextSize::new(range.start as u32),
                        TextSize::new(range.end as u32),
                    ),
                    "TomlSchema",
                    error.message(),
                );
            }
            Ok(value) if name == "pyproject.toml" => pyproject(source, &value, &mut out),
            _ => {}
        }
    }
    if ext == "json" {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(source) {
            let named_schema = match name {
                "package.json" => Some("https://json.schemastore.org/package.json"),
                "tsconfig.json" | "jsconfig.json" => {
                    Some("https://json.schemastore.org/tsconfig.json")
                }
                ".eslintrc.json" => Some("https://json.schemastore.org/eslintrc.json"),
                _ => None,
            };
            let url = value
                .get("$schema")
                .and_then(|v| v.as_str())
                .or(named_schema);
            if let Some(schema) = url
                .and_then(|url| inputs.schemas.iter().find(|(key, _)| key == url))
                .and_then(|(_, text)| serde_json::from_str::<serde_json::Value>(text).ok())
            {
                out.extend(inspect_json_schema(source, &schema));
            }

            if let Some(schema) = value.get("$schema").and_then(|v| v.as_str()) {
                // Explicit local schemas only: URLs use a client's already-cached
                // SchemaStore document through inspect_json_schema below.
                let schema_path = Path::new(schema);
                if schema_path.components().count() == 1 && !schema.contains(':') {
                    if let Some(text) = path.parent().and_then(|p| read(&p.join(schema_path))) {
                        if let Ok(schema) = serde_json::from_str(&text) {
                            out.extend(inspect_json_schema(source, &schema));
                        }
                    }
                }
            }
        }
    }
    if matches!(ext, "yaml" | "yml") && path.components().any(|p| p.as_os_str() == ".github") {
        github(source, &mut out);
    }
    if name.starts_with("Dockerfile") || ext == "dockerfile" {
        docker(source, &mut out);
    }
    if name == ".env" || name.starts_with(".env.") {
        duplicates(source, false, &mut out);
    }
    if matches!(name, ".gitignore" | ".dockerignore" | ".ignore") {
        duplicates(source, true, &mut out);
    }
    if name == ".editorconfig" {
        editorconfig(source, &mut out);
    }
    if matches!(ext, "md" | "markdown") {
        markdown(source, path, &mut out);
    }
    for (i, line) in source.lines().enumerate().take(20000) {
        let comment = line.trim_start();
        if (comment.starts_with('#')
            || comment.starts_with("//")
            || comment.starts_with("<!--")
            || comment.starts_with(".. "))
            && (comment.contains("TODO") || comment.contains("FIXME"))
        {
            push(
                &mut out,
                position(source, i + 1),
                "TodoComment",
                "Unfinished TODO/FIXME comment",
            );
        }
    }
    out.retain(|p| {
        !inputs
            .disabled
            .iter()
            .any(|code| code == p.diagnostic.code.as_str())
    });
    if let Some(policy) = &inputs.document_policy {
        policy.apply(path, &mut out);
    }
    out.truncate(128);
    out
}
fn pyproject(source: &str, value: &toml::Value, out: &mut Vec<Problem>) {
    let zero = TextRange::empty(TextSize::new(0));
    if let Some(project) = value.get("project") {
        let Some(project) = project.as_table() else {
            push(out, zero, "PyProjectSchema", "project must be a table");
            return;
        };
        if !project
            .get("name")
            .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
        {
            push(
                out,
                zero,
                "PyProjectSchema",
                "project.name must be a nonempty string",
            );
        }
        for key in [
            "name",
            "version",
            "description",
            "requires-python",
            "readme",
        ] {
            if let Some(v) = project.get(key) {
                if v.as_str().is_none() && !(key == "readme" && v.as_table().is_some()) {
                    push(
                        out,
                        zero,
                        "PyProjectSchema",
                        format!("project.{key} must be a string"),
                    );
                }
            }
        }
        let dynamic = project.get("dynamic").and_then(|v| v.as_array());
        if !project.contains_key("version")
            && !dynamic.is_some_and(|v| v.iter().any(|v| v.as_str() == Some("version")))
        {
            push(
                out,
                zero,
                "PyProjectSchema",
                "Declare project.version or list version as dynamic",
            );
        }
        if let Some(dynamic) = dynamic {
            for key in dynamic.iter().filter_map(|v| v.as_str()) {
                if project.contains_key(key) {
                    push(
                        out,
                        zero,
                        "PyProjectSchema",
                        format!("project.{key} cannot be both static and dynamic"),
                    );
                }
            }
        }
        let mut dependencies = Vec::new();
        if let Some(v) = project.get("dependencies") {
            if let Some(values) = v.as_array() {
                dependencies.extend(values.iter());
            } else {
                push(
                    out,
                    zero,
                    "PyProjectSchema",
                    "project.dependencies must be an array of PEP 508 strings",
                );
            }
        }
        if let Some(groups) = project.get("optional-dependencies") {
            if let Some(groups) = groups.as_table() {
                for values in groups.values() {
                    if let Some(values) = values.as_array() {
                        dependencies.extend(values.iter());
                    } else {
                        push(
                            out,
                            zero,
                            "PyProjectSchema",
                            "Optional dependencies must be arrays",
                        );
                    }
                }
            } else {
                push(
                    out,
                    zero,
                    "PyProjectSchema",
                    "project.optional-dependencies must be a table",
                );
            }
        }
        for value in dependencies.into_iter().take(2048) {
            if !value
                .as_str()
                .is_some_and(|v| rustpy_packages::requirements_file::parse_named(v).is_ok())
            {
                push(
                    out,
                    zero,
                    "PyRequirementSpecifier",
                    format!("Invalid package requirement {value}"),
                );
            }
        }
        if let Some(python) = project.get("requires-python").and_then(|v| v.as_str()) {
            if rustpy_packages::requirements_file::parse_named(&format!("python{python}")).is_err()
            {
                push(
                    out,
                    zero,
                    "PyRequirementSpecifier",
                    "Invalid requires-python version specifier",
                );
            }
        }
    }
    if let Some(build) = value.get("build-system") {
        if !build
            .get("requires")
            .and_then(|v| v.as_array())
            .is_some_and(|v| {
                v.iter().all(|v| {
                    v.as_str()
                        .is_some_and(|s| rustpy_packages::requirements_file::parse_named(s).is_ok())
                })
            })
        {
            push(
                out,
                zero,
                "PyProjectSchema",
                "build-system.requires must be an array of valid requirements",
            );
        }
        if build
            .get("build-backend")
            .is_some_and(|v| v.as_str().is_none())
        {
            push(
                out,
                zero,
                "PyProjectSchema",
                "build-system.build-backend must be a string",
            );
        }
    }
    let _ = source;
}
fn duplicates(source: &str, ignore: bool, out: &mut Vec<Problem>) {
    let mut seen = HashSet::new();
    for (i, line) in source.lines().enumerate() {
        let text = line.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        let key = if ignore {
            text
        } else {
            let text = text.strip_prefix("export ").unwrap_or(text);
            let Some((key, _)) = text.split_once('=') else {
                push(
                    out,
                    position(source, i + 1),
                    "EnvFile",
                    "Expected KEY=value assignment",
                );
                continue;
            };
            key.trim()
        };
        if !seen.insert(key.to_string()) {
            let range = position(source, i + 1);
            push(
                out,
                range,
                if ignore {
                    "GitIgnorePattern"
                } else {
                    "EnvFile"
                },
                format!(
                    "Duplicate {} '{key}'",
                    if ignore {
                        "ignore pattern"
                    } else {
                        "environment variable"
                    }
                ),
            );
            let end = usize::from(range.end());
            let end = if source.as_bytes().get(end) == Some(&b'\n') {
                end + 1
            } else {
                end
            };
            if let Some(last) = out.last_mut() {
                last.fixes.push(QuickFix {
                    title: "Remove duplicate entry".into(),
                    edits: vec![(
                        TextRange::new(range.start(), TextSize::new(end as u32)),
                        String::new(),
                    )],
                });
            }
        }
    }
}
fn editorconfig(source: &str, out: &mut Vec<Problem>) {
    let mut keys = HashSet::new();
    for (i, line) in source.lines().enumerate() {
        let text = line.trim();
        if text.starts_with('[') {
            keys.clear();
            continue;
        }
        if text.starts_with(['#', ';']) {
            continue;
        }
        let Some((key, value)) = text.split_once('=') else {
            continue;
        };
        let key = key.trim().to_lowercase();
        let value = value.trim().to_lowercase();
        if !keys.insert(key.clone()) {
            push(
                out,
                position(source, i + 1),
                "EditorConfig",
                "Duplicate property in this section",
            );
        }
        let valid = match key.as_str() {
            "root" | "insert_final_newline" | "trim_trailing_whitespace" => {
                matches!(value.as_str(), "true" | "false" | "unset")
            }
            "indent_style" => matches!(value.as_str(), "tab" | "space" | "unset"),
            "end_of_line" => matches!(value.as_str(), "lf" | "cr" | "crlf" | "unset"),
            "charset" => matches!(
                value.as_str(),
                "latin1" | "utf-8" | "utf-8-bom" | "utf-16be" | "utf-16le" | "unset"
            ),
            "indent_size" | "tab_width" | "max_line_length" => {
                matches!(value.as_str(), "unset" | "tab" | "off")
                    || value.parse::<u32>().is_ok_and(|n| n > 0)
            }
            _ => true,
        };
        if !valid {
            push(
                out,
                position(source, i + 1),
                "EditorConfig",
                format!("Invalid {key} value '{value}'"),
            );
        }
    }
}
fn docker(source: &str, out: &mut Vec<Problem>) {
    let mut aliases = HashSet::new();
    for (i, line) in source.lines().enumerate() {
        let parts: Vec<_> = line.split_whitespace().collect();
        if !parts
            .first()
            .is_some_and(|p| p.eq_ignore_ascii_case("FROM"))
        {
            continue;
        }
        let Some(image) = parts.iter().skip(1).find(|p| !p.starts_with("--")) else {
            push(
                out,
                position(source, i + 1),
                "Dockerfile",
                "FROM requires an image",
            );
            continue;
        };
        if *image != "scratch"
            && !image.contains('$')
            && !image.contains('@')
            && !image.rsplit('/').next().is_some_and(|n| n.contains(':'))
            && !aliases.contains(*image)
        {
            push(
                out,
                position(source, i + 1),
                "Dockerfile",
                "Pin the FROM image to an explicit tag or digest",
            );
        }
        if let Some(index) = parts.iter().position(|p| p.eq_ignore_ascii_case("AS")) {
            if let Some(alias) = parts.get(index + 1) {
                aliases.insert((*alias).to_string());
            }
        }
    }
}
fn markdown(source: &str, path: &Path, out: &mut Vec<Problem>) {
    let mut previous = 0;
    let mut fenced = false;
    let mut link_budget = 512usize;
    for (i, line) in source.lines().enumerate() {
        let text = line.trim();
        if text.starts_with("```") || text.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let level = text.chars().take_while(|c| *c == '#').count();
        if (1..=6).contains(&level) && text.as_bytes().get(level) == Some(&b' ') {
            if previous > 0 && level > previous + 1 {
                push(
                    out,
                    position(source, i + 1),
                    "Markdown",
                    "Heading skips a level",
                );
            }
            previous = level;
        }
        let mut rest = text;
        while let Some(start) = rest.find("](") {
            if link_budget == 0 {
                break;
            }
            link_budget -= 1;
            let after = &rest[start + 2..];
            let Some(end) = after.find(')') else {
                break;
            };
            let target = after[..end].split_whitespace().next().unwrap_or("");
            let target = target.split('#').next().unwrap_or("");
            if !target.is_empty()
                && !target.contains(':')
                && !target.contains(['{', '}'])
                && !target.starts_with('/')
                && !path
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join(target)
                    .exists()
            {
                push(
                    out,
                    position(source, i + 1),
                    "Markdown",
                    format!("Unresolved local link '{target}'"),
                );
            }
            rest = &after[end + 1..];
        }
    }
}
fn github(source: &str, out: &mut Vec<Problem>) {
    use rustpy_syntax::yaml::{Document, Kind};
    fn map<'a>(doc: &'a Document, id: usize) -> Option<HashMap<&'a str, usize>> {
        let Kind::Mapping(entries) = &doc.nodes.get(id)?.kind else {
            return None;
        };
        Some(
            entries
                .iter()
                .filter_map(|(k, v)| match &doc.nodes.get(*k)?.kind {
                    Kind::Scalar { value, .. } => Some((value.as_str(), *v)),
                    _ => None,
                })
                .collect(),
        )
    }
    let Ok(docs) = rustpy_syntax::yaml::parse(source) else {
        return;
    };
    for doc in docs {
        let Some(root) = map(&doc, doc.root) else {
            continue;
        };
        let Some(jobs) = root.get("jobs").and_then(|id| map(&doc, *id)) else {
            push(
                out,
                TextRange::empty(TextSize::new(0)),
                "YamlSchema",
                "GitHub workflow requires a jobs mapping",
            );
            continue;
        };
        for id in jobs.values() {
            let Some(job) = map(&doc, *id) else {
                push(
                    out,
                    position(source, doc.nodes[*id].line),
                    "YamlSchema",
                    "Job must be a mapping",
                );
                continue;
            };
            if !job.contains_key("uses") && !job.contains_key("runs-on") {
                push(
                    out,
                    position(source, doc.nodes[*id].line),
                    "YamlSchema",
                    "Job requires runs-on or reusable workflow uses",
                );
            }
            if let Some(steps) = job.get("steps") {
                if let Kind::Sequence(steps) = &doc.nodes[*steps].kind {
                    for step in steps {
                        if let Some(stepmap) = map(&doc, *step) {
                            if stepmap.contains_key("run") == stepmap.contains_key("uses") {
                                push(
                                    out,
                                    position(source, doc.nodes[*step].line),
                                    "YamlSchema",
                                    "Step requires exactly one of run or uses",
                                );
                            }
                        }
                    }
                } else {
                    push(
                        out,
                        position(source, doc.nodes[*steps].line),
                        "YamlSchema",
                        "steps must be a sequence",
                    );
                }
            }
        }
    }
}
/// Apply an already-captured local or SchemaStore JSON schema. The schema is
/// data, not executable code; recursion and aggregate work are bounded.
pub fn inspect_json_schema(source: &str, schema: &serde_json::Value) -> Vec<Problem> {
    if source.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_str::<serde_json::Value>(source) else {
        return vec![];
    };
    if !admit(&value) || !admit(schema) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut budget = 4096;
    validate(&value, schema, schema, "$", 0, &mut budget, &mut out);
    out.truncate(128);
    out
}
fn validate(
    value: &serde_json::Value,
    schema: &serde_json::Value,
    root: &serde_json::Value,
    path: &str,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<Problem>,
) {
    if depth > 32 || *budget == 0 || out.len() >= 128 {
        return;
    }
    *budget -= 1;
    let zero = TextRange::empty(TextSize::new(0));
    if schema == &serde_json::Value::Bool(false) {
        push(
            out,
            zero,
            "JsonSchema",
            format!("{path}: value is not permitted"),
        );
        return;
    }
    if let Some(reference) = schema
        .get("$ref")
        .and_then(|v| v.as_str())
        .and_then(|v| v.strip_prefix('#'))
    {
        if let Some(target) = root.pointer(reference) {
            validate(value, target, root, path, depth + 1, budget, out);
        }
        return;
    }
    let matches = |kind: &str| match kind {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "number" => value.is_number(),
        "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
        "boolean" => value.is_boolean(),
        "null" => value.is_null(),
        _ => true,
    };
    if let Some(kind) = schema.get("type") {
        let valid = kind
            .as_str()
            .map(&matches)
            .or_else(|| {
                kind.as_array()
                    .map(|v| v.iter().filter_map(|v| v.as_str()).any(matches))
            })
            .unwrap_or(true);
        if !valid {
            push(out, zero, "JsonSchema", format!("{path}: expected {kind}"));
            return;
        }
    }
    if schema
        .get("enum")
        .and_then(|v| v.as_array())
        .is_some_and(|v| !v.contains(value))
    {
        push(
            out,
            zero,
            "JsonSchema",
            format!("{path}: value is not in enum"),
        );
    }
    if schema.get("const").is_some_and(|v| v != value) {
        push(
            out,
            zero,
            "JsonSchema",
            format!("{path}: value differs from const"),
        );
    }
    if let Some(object) = value.as_object() {
        if let Some(required) = schema.get("required").and_then(|v| v.as_array()) {
            for key in required.iter().filter_map(|v| v.as_str()) {
                if !object.contains_key(key) {
                    push(
                        out,
                        zero,
                        "JsonSchema",
                        format!("{path}: missing required property '{key}'"),
                    );
                }
            }
        }
        for (key, value) in object {
            if *budget == 0 {
                break;
            }
            if let Some(property) = schema.get("properties").and_then(|p| p.get(key)) {
                validate(
                    value,
                    property,
                    root,
                    &format!("{path}.{key}"),
                    depth + 1,
                    budget,
                    out,
                );
            } else if let Some(additional) = schema.get("additionalProperties") {
                validate(
                    value,
                    additional,
                    root,
                    &format!("{path}.{key}"),
                    depth + 1,
                    budget,
                    out,
                );
            }
        }
    }
    if let Some(array) = value.as_array() {
        if let Some(items) = schema.get("items") {
            for (index, value) in array.iter().enumerate() {
                if *budget == 0 {
                    break;
                }
                validate(
                    value,
                    items,
                    root,
                    &format!("{path}[{index}]"),
                    depth + 1,
                    budget,
                    out,
                );
            }
        }
    }
}

fn admit(value: &serde_json::Value) -> bool {
    let mut work = vec![(value, 0usize)];
    let mut count = 0usize;
    let mut bytes = 0usize;
    while let Some((value, depth)) = work.pop() {
        count += 1;
        if depth > 32 || count > 4096 {
            return false;
        }
        match value {
            serde_json::Value::String(s) => bytes = bytes.saturating_add(s.len()),
            serde_json::Value::Array(values) => {
                if count + work.len() + values.len() > 4096 {
                    return false;
                }
                work.extend(values.iter().map(|v| (v, depth + 1)));
            }
            serde_json::Value::Object(values) => {
                if count + work.len() + values.len() > 4096 {
                    return false;
                }
                for (key, value) in values {
                    bytes = bytes.saturating_add(key.len());
                    work.push((value, depth + 1));
                }
            }
            _ => {}
        }
        if bytes > 2 * 1024 * 1024 {
            return false;
        }
    }
    true
}

fn django_template(source: &str, inputs: &Inputs, out: &mut Vec<Problem>) {
    use rustpy_syntax::template::{self, Dialect, Kind};
    let document = template::parse(source, Dialect::Django);
    let mut tags: HashSet<_> = inputs.template_tags.iter().cloned().collect();
    let mut filters: HashSet<_> = inputs.template_filters.iter().cloned().collect();
    for region in document.regions.iter().take(10000) {
        if !matches!(region.kind, Kind::Statement | Kind::Expression) {
            continue;
        }
        let content = &source[region.content.clone()];
        let words: Vec<_> = content.split_whitespace().take(128).collect();
        let range = TextRange::new(
            TextSize::new(region.range.start as u32),
            TextSize::new(region.range.end as u32),
        );
        if region.kind == Kind::Statement {
            let name = words.first().copied().unwrap_or("");
            if name == "load" {
                let libraries: Vec<_> = if let Some(index) = words.iter().position(|w| *w == "from")
                {
                    words.get(index + 1).copied().into_iter().collect()
                } else {
                    words.iter().skip(1).copied().collect()
                };
                for library in libraries {
                    if let Some((_, libtags, libfilters)) = inputs
                        .template_libraries
                        .iter()
                        .find(|(name, _, _)| name == library)
                    {
                        tags.extend(libtags.iter().cloned());
                        filters.extend(libfilters.iter().cloned());
                    } else {
                        push(
                            out,
                            range,
                            "DjangoTemplate",
                            format!("Unknown template library '{library}'"),
                        );
                    }
                }
            } else if !name.starts_with("end")
                && !matches!(name, "else" | "elif" | "empty")
                && !tags.contains(name)
            {
                push(
                    out,
                    range,
                    "DjangoTemplate",
                    format!("Unresolved template tag '{name}'"),
                );
            }
            if name == "url" {
                if let Some(value) = words.get(1).filter(|s| s.starts_with(['\"', '\''])) {
                    let name = value.trim_matches(['\"', '\'']);
                    if !inputs.url_names.iter().any(|known| known == name) {
                        push(
                            out,
                            range,
                            "DjangoTemplate",
                            format!("Unresolved URL name '{name}'"),
                        );
                    }
                }
            }
        }
        let mut quote = None;
        let mut escaped = false;
        let mut rest = content.char_indices().peekable();
        while let Some((_, ch)) = rest.next() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            if let Some(open) = quote {
                if ch == open {
                    quote = None;
                }
                continue;
            }
            if matches!(ch, '\"' | '\'') {
                quote = Some(ch);
                continue;
            }
            if ch == '|' {
                let mut name = String::new();
                while let Some((_, ch)) = rest.peek() {
                    if ch.is_alphanumeric() || *ch == '_' {
                        name.push(*ch);
                        rest.next();
                    } else {
                        break;
                    }
                }
                if !name.is_empty() && !filters.contains(&name) {
                    push(
                        out,
                        range,
                        "DjangoTemplate",
                        format!("Unresolved template filter '{name}'"),
                    );
                }
            }
        }
    }
}
