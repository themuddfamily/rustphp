//! Static discovery of PHPUnit test classes/methods and Pest `test()`/`it()`
//! calls inside `describe()` blocks, with the same ids the TeamCity output
//! produces (see [`super`]): `tests/Unit/FooTest.php::App\Tests\FooTest::testBar`
//! and `tests/Feature/X.php::group::it does y`.
use std::path::Path;

use crate::{TestItem, TestKind};

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Word(String),
    Str(String),
    Punct(char),
    /// `/** … */`
    Doc(String),
    /// `#[`
    AttrOpen,
}

/// A small PHP lexer: words, string literals, punctuation and doc comments;
/// other comments, whitespace and inline HTML are skipped.
fn tokens(source: &str) -> Vec<(Token, usize)> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // Skip inline HTML before the first `<?php`.
    if let Some(open) = source.find("<?php") {
        i = open + 5;
    } else if let Some(open) = source.find("<?") {
        i = open + 2;
    }
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'?' if bytes.get(i + 1) == Some(&b'>') => {
                // Inline HTML until the next open tag.
                match source[i..].find("<?php") {
                    Some(next) => i += next + 5,
                    None => break,
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'#' if bytes.get(i + 1) == Some(&b'[') => {
                out.push((Token::AttrOpen, i));
                i += 2;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = source[i + 2..]
                    .find("*/")
                    .map(|e| i + 2 + e + 2)
                    .unwrap_or(bytes.len());
                if bytes.get(i + 2) == Some(&b'*') {
                    out.push((Token::Doc(source[i..end].to_string()), i));
                }
                i = end;
            }
            b'\'' | b'"' => {
                let quote = c;
                let start = i;
                let mut value = String::new();
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        let next = bytes[i + 1];
                        if next == quote || next == b'\\' {
                            value.push(next as char);
                            i += 2;
                            continue;
                        }
                    }
                    let ch = source[i..].chars().next().unwrap_or(' ');
                    value.push(ch);
                    i += ch.len_utf8();
                }
                i += 1;
                out.push((Token::Str(value), start));
            }
            b'<' if source[i..].starts_with("<<<") => {
                // Heredoc / nowdoc: skip to the closing identifier.
                let rest = &source[i + 3..];
                let label: String = rest
                    .trim_start_matches(['\'', '"'])
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                let body_start = source[i..]
                    .find('\n')
                    .map(|n| i + n + 1)
                    .unwrap_or(bytes.len());
                let mut j = body_start;
                let mut end = bytes.len();
                while j < bytes.len() {
                    let line_end = source[j..].find('\n').map(|n| j + n).unwrap_or(bytes.len());
                    if !label.is_empty() && source[j..line_end].trim_start().starts_with(&label) {
                        end = line_end;
                        break;
                    }
                    j = line_end + 1;
                }
                out.push((Token::Str(String::new()), i));
                i = end;
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'\\' || c >= 0x80 => {
                let start = i;
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'_'
                        || bytes[i] == b'\\'
                        || bytes[i] >= 0x80)
                {
                    i += 1;
                }
                out.push((Token::Word(source[start..i].to_string()), start));
            }
            c if c.is_ascii_whitespace() => i += 1,
            b'$' => {
                // Variables are words with their sigil dropped.
                i += 1;
            }
            _ => {
                out.push((Token::Punct(c as char), i));
                i += 1;
            }
        }
    }
    out
}

fn line_of(source: &str, offset: usize) -> usize {
    source[..offset.min(source.len())].matches('\n').count() + 1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClassFlavor {
    PhpUnit,
    /// Codeception Cest: every public method not starting with `_`.
    Cest,
    /// PHPSpec: `it_*` / `its_*` examples.
    Spec,
}

/// Is `path` a PHP test file by name (`*Test.php`, `*.phpt`, files under `tests/`)?
pub fn is_php_test_file(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.ends_with("Test.php")
        || name.ends_with("Tests.php")
        || name.ends_with("Cest.php")
        || name.ends_with("Spec.php")
}

/// One PHPUnit/Pest test location in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpTest {
    pub id: String,
    pub name: String,
    pub kind: TestKind,
    /// 1-based line.
    pub line: usize,
    /// PHPUnit: data provider method names; Pest: named `->with('dataset')`
    /// references or `"with"` for inline datasets.
    pub data_providers: Vec<String>,
    pub groups: Vec<String>,
}

fn attribute_string(tokens: &[(Token, usize)], from: usize, name: &str) -> Option<String> {
    // `#[DataProvider('x')]` / `#[\PHPUnit\…\Group('x')]`
    let word = match &tokens.get(from)?.0 {
        Token::Word(word) => word.rsplit('\\').next().unwrap_or(word).to_string(),
        _ => return None,
    };
    if word != name {
        return None;
    }
    match (&tokens.get(from + 1)?.0, &tokens.get(from + 2)?.0) {
        (Token::Punct('('), Token::Str(value)) => Some(value.clone()),
        _ => None,
    }
}

fn doc_tags(doc: &str, tag: &str) -> Vec<String> {
    doc.lines()
        .filter_map(|line| {
            let line = line.trim().trim_start_matches(['/', '*']).trim();
            line.strip_prefix(tag)
                .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
                .map(|rest| rest.split_whitespace().next().unwrap_or("").to_string())
        })
        .collect()
}

/// PHPUnit test classes and methods of a file (`rel` is the file's id part).
/// Whether `source` contains one of `words` (ASCII case-insensitive, as PHP
/// keywords and function names are) as a whole identifier. A conservative
/// pre-check: a file without them has no tests, and is not lexed.
fn mentions_word(source: &str, words: &[&str]) -> bool {
    let bytes = source.as_bytes();
    let ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    let mut start = None;
    for (i, &b) in bytes.iter().chain(std::iter::once(&b' ')).enumerate() {
        match (ident(b), start) {
            (true, None) => start = Some(i),
            (false, Some(from)) => {
                let word = &bytes[from..i];
                if words
                    .iter()
                    .any(|w| word.eq_ignore_ascii_case(w.as_bytes()))
                {
                    return true;
                }
                start = None;
            }
            _ => {}
        }
    }
    false
}

pub fn discover_phpunit(source: &str, rel: &str) -> Vec<(PhpTest, Vec<PhpTest>)> {
    // Test methods live in classes.
    if !mentions_word(source, &["class"]) {
        return Vec::new();
    }
    let tokens = tokens(source);
    let mut namespace = String::new();
    let mut out = Vec::new();
    let mut depth = 0usize;
    // (class index in `out`, depth inside its body)
    let mut current: Option<(usize, usize)> = None;
    // Codeception Cests and PHPSpec specs take their methods by other rules.
    let mut flavor = ClassFlavor::PhpUnit;
    // Attributes/doc seen since the last member.
    let mut pending_test = false;
    let mut pending_providers: Vec<String> = Vec::new();
    let mut pending_groups: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let (token, offset) = &tokens[i];
        match token {
            Token::Punct('{') => depth += 1,
            Token::Punct('}') => {
                depth = depth.saturating_sub(1);
                if current.is_some_and(|(_, body)| depth < body) {
                    current = None;
                }
            }
            Token::Punct(';') | Token::Punct('=')
                if current.is_some() && depth == current.unwrap().1 =>
            {
                pending_test = false;
                pending_providers.clear();
                pending_groups.clear();
            }
            Token::Doc(doc) => {
                pending_test |= !doc_tags(doc, "@test").is_empty();
                pending_providers.extend(doc_tags(doc, "@dataProvider"));
                pending_groups.extend(doc_tags(doc, "@group"));
            }
            Token::AttrOpen => {
                if let Some((Token::Word(word), _)) = tokens.get(i + 1) {
                    if word.rsplit('\\').next() == Some("Test") {
                        pending_test = true;
                    }
                }
                if let Some(provider) = attribute_string(&tokens, i + 1, "DataProvider") {
                    pending_providers.push(provider);
                }
                if let Some(group) = attribute_string(&tokens, i + 1, "Group") {
                    pending_groups.push(group);
                }
            }
            Token::Word(word) if word == "namespace" && depth == 0 => {
                let mut name = String::new();
                let mut j = i + 1;
                while let Some((Token::Word(part), _)) = tokens.get(j) {
                    name.push_str(part);
                    j += 1;
                }
                namespace = name.trim_matches('\\').to_string();
            }
            Token::Word(word) if word == "class" && current.is_none() => {
                // `X::class` is not a declaration.
                let previous = i.checked_sub(1).map(|p| &tokens[p].0);
                let abstract_class =
                    i.checked_sub(3)
                        .map(|start| &tokens[start..i])
                        .is_some_and(|before| {
                            before
                                .iter()
                                .any(|(t, _)| matches!(t, Token::Word(w) if w == "abstract"))
                        });
                if matches!(previous, Some(Token::Punct(':')))
                    || !matches!(tokens.get(i + 1), Some((Token::Word(_), _)))
                {
                    i += 1;
                    continue;
                }
                let Token::Word(name) = &tokens[i + 1].0 else {
                    unreachable!()
                };
                let mut extends = String::new();
                let mut j = i + 2;
                while let Some((t, _)) = tokens.get(j) {
                    match t {
                        Token::Punct('{') => break,
                        Token::Word(w) if w == "extends" => {
                            if let Some((Token::Word(base), _)) = tokens.get(j + 1) {
                                extends = base.clone();
                            }
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let base = extends.rsplit('\\').next().unwrap_or("");
                let class_flavor = if name.ends_with("Cest") {
                    ClassFlavor::Cest
                } else if name.ends_with("Spec") || base == "ObjectBehavior" {
                    ClassFlavor::Spec
                } else {
                    ClassFlavor::PhpUnit
                };
                let is_test = !abstract_class
                    && (name.ends_with("Test")
                        || name.ends_with("Tests")
                        || base.ends_with("TestCase")
                        || class_flavor != ClassFlavor::PhpUnit);
                if is_test {
                    let fq = if namespace.is_empty() {
                        name.clone()
                    } else {
                        format!("{namespace}\\{name}")
                    };
                    out.push((
                        PhpTest {
                            id: format!("{rel}::{fq}"),
                            name: name.clone(),
                            kind: TestKind::Class,
                            line: line_of(source, *offset),
                            data_providers: Vec::new(),
                            groups: std::mem::take(&mut pending_groups),
                        },
                        Vec::new(),
                    ));
                    current = Some((out.len() - 1, depth + 1));
                    flavor = class_flavor;
                }
                pending_test = false;
                pending_providers.clear();
                pending_groups.clear();
            }
            Token::Word(word) if word == "function" => {
                if let (Some((class, body)), Some((Token::Word(name), _))) =
                    (current, tokens.get(i + 1))
                {
                    if depth == body {
                        // Only public methods: look back for a visibility word.
                        let private = (i.saturating_sub(4)..i).any(|k| {
                            matches!(&tokens[k].0, Token::Word(w) if w == "private" || w == "protected")
                        });
                        let is_static = (i.saturating_sub(3)..i)
                            .any(|k| matches!(&tokens[k].0, Token::Word(w) if w == "static"));
                        let accepted = match flavor {
                            ClassFlavor::PhpUnit => name.starts_with("test") || pending_test,
                            ClassFlavor::Cest => !name.starts_with('_'),
                            ClassFlavor::Spec => {
                                name.starts_with("it_") || name.starts_with("its_")
                            }
                        };
                        if !private && !is_static && accepted {
                            let class_id = out[class].0.id.clone();
                            out[class].1.push(PhpTest {
                                id: format!("{class_id}::{name}"),
                                name: name.clone(),
                                kind: TestKind::Function,
                                line: line_of(source, *offset),
                                data_providers: std::mem::take(&mut pending_providers),
                                groups: std::mem::take(&mut pending_groups),
                            });
                        }
                    }
                }
                pending_test = false;
                pending_providers.clear();
                pending_groups.clear();
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// Read literal groups and dataset markers from a Pest call's modifier chain.
/// Only modifiers attached to this call count; nested callback bodies and
/// unrelated statements must not lend it their `with` or `group` calls.
fn pest_modifiers(
    tokens: &[(Token, usize)],
    call: usize,
) -> (Vec<String>, Vec<String>, Option<Vec<String>>) {
    let mut nesting = 0usize;
    let mut end = call + 1;
    while let Some((token, _)) = tokens.get(end) {
        match token {
            Token::Punct('(') | Token::Punct('{') | Token::Punct('[') => nesting += 1,
            Token::Punct(')') | Token::Punct('}') | Token::Punct(']') => {
                nesting = nesting.saturating_sub(1);
                if nesting == 0 {
                    end += 1;
                    break;
                }
            }
            _ => {}
        }
        end += 1;
    }
    let mut providers = Vec::new();
    let mut groups = Vec::new();
    let mut paths = None;
    while matches!(tokens.get(end).map(|t| &t.0), Some(Token::Punct('-')))
        && matches!(tokens.get(end + 1).map(|t| &t.0), Some(Token::Punct('>')))
    {
        let Some((Token::Word(method), _)) = tokens.get(end + 2) else {
            break;
        };
        if !matches!(tokens.get(end + 3).map(|t| &t.0), Some(Token::Punct('('))) {
            break;
        }
        let with = method == "with";
        let group = method == "group";
        if with {
            let provider = match (tokens.get(end + 4), tokens.get(end + 5)) {
                (Some((Token::Str(name), _)), Some((Token::Punct(')'), _))) => name.clone(),
                _ => "with".into(),
            };
            providers.push(provider);
        }
        let in_path = method == "in";
        if in_path {
            paths = Some(Vec::new());
        }
        end += 4;
        let mut depth = 1usize;
        while let Some((token, _)) = tokens.get(end) {
            match token {
                Token::Punct('(') | Token::Punct('[') | Token::Punct('{') => depth += 1,
                Token::Punct(')') | Token::Punct(']') | Token::Punct('}') => {
                    depth -= 1;
                    if depth == 0 {
                        end += 1;
                        break;
                    }
                }
                Token::Str(name) if group && depth == 1 => groups.push(name.clone()),
                Token::Str(name) if in_path && depth == 1 => {
                    paths
                        .as_mut()
                        .expect("in modifier has paths")
                        .push(name.clone());
                }
                _ => {}
            }
            end += 1;
        }
        if depth != 0 {
            break;
        }
    }
    (providers, groups, paths)
}

/// Pest tests of a file: `test('x')`, `it('x')` (named `it x`), nested in
/// `describe('group')` blocks; `->with(…)` marks datasets. Literal `->group`
/// modifiers and file-level `uses()->group(…)` annotate each discovered test.
pub fn discover_pest(source: &str, rel: &str) -> Vec<PhpTest> {
    // Pest tests are `it(…)`, `test(…)` and `describe(…)` calls.
    if !mentions_word(source, &["it", "test", "describe"]) {
        return Vec::new();
    }
    let tokens = tokens(source);
    let mut out = Vec::new();
    let mut file_groups = Vec::new();
    let mut depth = 0usize;
    // (describe name, depth of its closure body)
    let mut describes: Vec<(String, usize)> = Vec::new();
    let mut pending_describe: Option<String> = None;
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i].0 {
            Token::Punct('{') => {
                depth += 1;
                if let Some(name) = pending_describe.take() {
                    describes.push((name, depth));
                }
            }
            Token::Punct('}') => {
                if describes.last().is_some_and(|(_, d)| *d == depth) {
                    describes.pop();
                }
                depth = depth.saturating_sub(1);
            }
            Token::Word(word)
                if word == "uses"
                    && depth == 0
                    && !matches!(
                        i.checked_sub(1).map(|p| &tokens[p].0),
                        Some(Token::Punct('>')) | Some(Token::Punct(':')) | Some(Token::Word(_))
                    )
                    && matches!(tokens.get(i + 1), Some((Token::Punct('('), _))) =>
            {
                let (_, groups, paths) = pest_modifiers(&tokens, i);
                if paths.is_none() {
                    file_groups.extend(groups);
                }
            }
            Token::Word(word)
                if matches!(word.as_str(), "it" | "test" | "describe")
                    && !matches!(
                        i.checked_sub(1).map(|p| &tokens[p].0),
                        Some(Token::Punct('>')) | Some(Token::Punct(':')) | Some(Token::Word(_))
                    ) =>
            {
                if let (Some((Token::Punct('('), _)), Some((Token::Str(title), _))) =
                    (tokens.get(i + 1), tokens.get(i + 2))
                {
                    if word == "describe" {
                        pending_describe = Some(title.clone());
                    } else {
                        let name = if word == "it" {
                            format!("it {title}")
                        } else {
                            title.clone()
                        };
                        let mut id = rel.to_string();
                        for (group, _) in &describes {
                            id.push_str("::");
                            id.push_str(group);
                        }
                        id.push_str("::");
                        id.push_str(&name);
                        let (providers, groups, _) = pest_modifiers(&tokens, i);
                        out.push(PhpTest {
                            id,
                            name,
                            kind: TestKind::Function,
                            line: line_of(source, tokens[i].1),
                            data_providers: providers,
                            groups,
                        });
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    for test in &mut out {
        for group in &file_groups {
            if !test.groups.contains(group) {
                test.groups.push(group.clone());
            }
        }
    }
    out
}

fn pest_scope_matches(scope: &Path, patterns: Option<&[String]>) -> bool {
    let Some(patterns) = patterns else {
        return true;
    };
    patterns.iter().any(|pattern| {
        let normalized = pattern.replace('\\', "/");
        let selected = Path::new(&normalized);
        selected.components().all(|component| {
            matches!(
                component,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        }) && scope.starts_with(selected)
    })
}

fn pest_extension_groups(source: &str, scope: &Path) -> Vec<String> {
    let tokens = tokens(source);
    let mut groups = Vec::new();
    let mut depth = 0usize;
    for (i, (token, _)) in tokens.iter().enumerate() {
        match token {
            Token::Punct('{') => depth += 1,
            Token::Punct('}') => depth = depth.saturating_sub(1),
            Token::Word(word)
                if word == "uses"
                    && depth == 0
                    && !matches!(
                        i.checked_sub(1).map(|p| &tokens[p].0),
                        Some(Token::Punct('>')) | Some(Token::Punct(':')) | Some(Token::Word(_))
                    )
                    && matches!(tokens.get(i + 1), Some((Token::Punct('('), _))) =>
            {
                let (_, selected, paths) = pest_modifiers(&tokens, i);
                if pest_scope_matches(scope, paths.as_deref()) {
                    for group in selected {
                        if !groups.contains(&group) {
                            groups.push(group);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    groups
}

/// Discover a Pest test file with path-scoped `uses()->group()->in()` from
/// ancestor `Pest.php` files, relative to each configuration's directory.
pub fn discover_pest_in_project(root: &Path, path: &Path, source: &str) -> Vec<PhpTest> {
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let mut tests = discover_pest(source, &rel);
    let Some(mut directory) = path.strip_prefix(root).ok().and_then(Path::parent) else {
        return tests;
    };
    loop {
        let config = root.join(directory).join("Pest.php");
        if config != path
            && std::fs::metadata(&config).is_ok_and(|metadata| metadata.len() <= 1024 * 1024)
        {
            if let Ok(source) = std::fs::read_to_string(&config) {
                let scope = path.strip_prefix(root.join(directory)).unwrap_or(path);
                let groups = pest_extension_groups(&source, scope);
                for test in &mut tests {
                    for group in &groups {
                        if !test.groups.contains(group) {
                            test.groups.push(group.clone());
                        }
                    }
                }
            }
        }
        let Some(parent) = directory.parent() else {
            break;
        };
        directory = parent;
    }
    tests
}

/// The discovered tests of one file as tree items (PHPUnit classes or Pest tests).
pub fn discover_php_file(root: &Path, path: &Path, source: &str) -> Option<TestItem> {
    let rel = path
        .strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let classes = discover_phpunit(source, &rel);
    let mut children: Vec<TestItem> = classes
        .into_iter()
        .map(|(class, methods)| TestItem {
            id: class.id,
            name: class.name,
            kind: TestKind::Class,
            path: path.to_path_buf(),
            line: class.line,
            children: methods
                .into_iter()
                .map(|method| TestItem {
                    id: method.id,
                    name: method.name,
                    kind: TestKind::Function,
                    path: path.to_path_buf(),
                    line: method.line,
                    children: Vec::new(),
                })
                .collect(),
        })
        .collect();
    if children.is_empty() {
        children = pest_items(path, &discover_pest_in_project(root, path, source), &rel);
    }
    (!children.is_empty()).then(|| TestItem {
        id: rel.clone(),
        name: rel,
        kind: TestKind::Module,
        path: path.to_path_buf(),
        line: 1,
        children,
    })
}

/// Pest tests nested under `describe` group items.
fn pest_items(path: &Path, tests: &[PhpTest], rel: &str) -> Vec<TestItem> {
    let mut items: Vec<TestItem> = Vec::new();
    for test in tests {
        let parts: Vec<&str> = test.id[rel.len() + 2..].split("::").collect();
        let mut level = &mut items;
        let mut prefix = rel.to_string();
        for group in &parts[..parts.len() - 1] {
            prefix = format!("{prefix}::{group}");
            let index = match level.iter().position(|item| item.id == prefix) {
                Some(index) => index,
                None => {
                    level.push(TestItem {
                        id: prefix.clone(),
                        name: group.to_string(),
                        kind: TestKind::Class,
                        path: path.to_path_buf(),
                        line: test.line,
                        children: Vec::new(),
                    });
                    level.len() - 1
                }
            };
            level = &mut level[index].children;
        }
        level.push(TestItem {
            id: test.id.clone(),
            name: test.name.clone(),
            kind: TestKind::Function,
            path: path.to_path_buf(),
            line: test.line,
            children: Vec::new(),
        });
    }
    items
}

/// Test files under the project's test directories (`tests/`, `test/`, and
/// `*Test.php` anywhere outside `vendor/`), discovered statically.
pub fn discover_php_project(root: &Path) -> Vec<TestItem> {
    let mut items = Vec::new();
    let walker = ignore::WalkBuilder::new(root)
        .hidden(true)
        .filter_entry(|entry| {
            !matches!(
                entry.file_name().to_str(),
                Some("vendor" | "node_modules" | ".git" | ".rustphp")
            )
        })
        .build();
    for entry in walker.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "php") {
            continue;
        }
        let in_tests = path
            .strip_prefix(root)
            .ok()
            .and_then(|rel| rel.components().next())
            .is_some_and(|first| {
                matches!(first.as_os_str().to_str(), Some("tests" | "test" | "spec"))
            });
        if !in_tests && !is_php_test_file(path) {
            continue;
        }
        let Ok(source) = std::fs::read_to_string(path) else {
            continue;
        };
        if let Some(item) = discover_php_file(root, path, &source) {
            items.push(item);
        }
    }
    items.sort_by(|a, b| a.id.cmp(&b.id));
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole-word pre-check skips only files that cannot hold tests:
    /// keywords in any case still reach the lexer, parts of longer names
    /// do not count.
    #[test]
    fn files_without_test_words_are_not_lexed_and_keywords_in_any_case_are() {
        assert!(!mentions_word(
            "<?php $classic = 1; $results = 2;",
            &["class"]
        ));
        assert!(mentions_word(
            "<?php CLASS FooTest extends TestCase {}",
            &["class"]
        ));
        assert!(!mentions_word(
            "<?php $item = $edit_test2;",
            &["it", "test"]
        ));
        assert!(mentions_word(
            "<?php IT ('works', fn () => 1);",
            &["it", "test"]
        ));
        let script: String = (0..200)
            .map(|i| format!("$value_{i:04} = {i};\n"))
            .collect();
        assert!(discover_phpunit(&format!("<?php\n{script}"), "a.php").is_empty());
        assert!(discover_pest(&format!("<?php\n{script}"), "a.php").is_empty());
        let pest = "<?php\ntest('adds', function () {\n    expect(1)->toBe(1);\n});\n";
        assert_eq!(discover_pest(pest, "tests/A.php").len(), 1);
        let unit = "<?php\nfinal class ATest extends \\PHPUnit\\Framework\\TestCase {\n    public function testIt(): void {}\n}\n";
        assert_eq!(discover_phpunit(unit, "tests/ATest.php").len(), 1);
    }

    const PHPUNIT: &str = r#"<?php
namespace Tests\Unit;

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

/** Not a test: abstract. */
abstract class BaseTest extends TestCase {}

final class CalcTest extends TestCase
{
    private string $s = '{';

    public function testAdd(): void { $x = "}"; }

    #[DataProvider('sums')]
    #[\PHPUnit\Framework\Attributes\Group('slow')]
    public function testSums(int $a): void {}

    /**
     * @test
     * @dataProvider other
     */
    public function itWorks(): void {}

    public static function sums(): array { return []; }
    private function testHelper(): void {}
    public function helper(): string { return Foo::class; }
}
"#;

    #[test]
    fn phpunit_classes_methods_providers() {
        let found = discover_phpunit(PHPUNIT, "tests/Unit/CalcTest.php");
        assert_eq!(found.len(), 1);
        let (class, methods) = &found[0];
        assert_eq!(class.id, "tests/Unit/CalcTest.php::Tests\\Unit\\CalcTest");
        assert_eq!(class.line, 10);
        let names: Vec<_> = methods.iter().map(|m| (m.name.as_str(), m.line)).collect();
        assert_eq!(names, [("testAdd", 14), ("testSums", 18), ("itWorks", 24)]);
        assert_eq!(methods[1].data_providers, ["sums"]);
        assert_eq!(methods[1].groups, ["slow"]);
        assert_eq!(methods[2].data_providers, ["other"]);
    }

    #[test]
    fn pest_tests_in_describe_blocks() {
        let source = r#"<?php
use App\Calc;

it('adds numbers', function () {
    expect(1)->toBe(1);
});

test("fails on purpose", fn () => expect(1)->toBe(2));

describe('division', function () {
    it('divides', function () {
        expect(['{'])->toHaveCount(1);
    });
    describe('nested', function () {
        test('deep', function () {})->skip();
    });
});

it('sums', function (int $a) {})->with([[1], [2]]);
$x->it('not a test');
"#;
        let tests = discover_pest(source, "tests/P.php");
        let found: Vec<_> = tests.iter().map(|t| (t.id.as_str(), t.line)).collect();
        assert_eq!(
            found,
            [
                ("tests/P.php::it adds numbers", 4),
                ("tests/P.php::fails on purpose", 8),
                ("tests/P.php::division::it divides", 11),
                ("tests/P.php::division::nested::deep", 15),
                ("tests/P.php::it sums", 19),
            ]
        );
        assert_eq!(tests[4].data_providers, ["with"]);
        assert!(tests[0].data_providers.is_empty());
        let item = discover_php_file(Path::new("/p"), Path::new("/p/tests/P.php"), source).unwrap();
        assert_eq!(item.children[2].id, "tests/P.php::division");
        assert_eq!(item.children[2].children[1].children[0].name, "deep");
    }

    #[test]
    fn pest_dataset_chains_keep_names_and_ignore_unrelated_with_calls() {
        let source = r#"<?php
            dataset('numbers', [[1], [2]]);
            it('named', fn ($n) => expect($n)->toBeInt())->with('numbers');
            test('inline', function ($n) { with($n); })->with([[1], [2]]);
            it('multiple', fn ($x) => expect($x)->toBeTruthy())
                ->with('first')->with('second');
            it('without dataset', function () { with('not a dataset'); });
            test('not a chain', function () {}); with('also not a dataset');
        "#;
        let tests = discover_pest(source, "tests/Datasets.php");
        assert_eq!(tests.len(), 5);
        assert_eq!(tests[0].data_providers, ["numbers"]);
        assert_eq!(tests[1].data_providers, ["with"]);
        assert_eq!(tests[2].data_providers, ["first", "second"]);
        assert!(tests[3].data_providers.is_empty());
        assert!(tests[4].data_providers.is_empty());
    }

    #[test]
    fn pest_extension_groups_and_modifier_chains() {
        let source = include_str!("../../tests/fixtures/php/pest_extension.php");
        let found = discover_pest(source, "tests/Feature/Extension.php");
        assert_eq!(found.len(), 3);
        assert_eq!(found[0].id, "tests/Feature/Extension.php::first");
        assert_eq!(found[0].data_providers, ["with"]);
        assert_eq!(found[0].groups, ["fast", "database", "feature"]);
        assert_eq!(
            found[1].id,
            "tests/Feature/Extension.php::nested::it inherits the file group"
        );
        assert!(found[1].data_providers.is_empty());
        assert_eq!(found[1].groups, ["database", "feature"]);
        assert_eq!(found[2].groups, ["nested", "database", "feature"]);
    }

    #[test]
    fn pest_does_not_borrow_modifiers_from_another_statement() {
        let found = discover_pest(
            "<?php test('one', fn () => true); helper()->with([1])->group('foreign'); test('two', fn () => true)->skip()->group('own');",
            "tests/P.php",
        );
        assert_eq!(found.len(), 2);
        assert!(found[0].data_providers.is_empty());
        assert!(found[0].groups.is_empty());
        assert_eq!(found[1].groups, ["own"]);
    }

    #[test]
    fn pest_project_extensions_apply_to_only_selected_paths() {
        let root = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/php/pest-project"
        ));
        let feature = root.join("tests/Feature/ExampleTest.php");
        let source = std::fs::read_to_string(&feature).unwrap();
        let found = discover_pest_in_project(root, &feature, &source);
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].groups,
            ["shared", "local", "feature", "everywhere"]
        );
        assert!(!found[0].groups.contains(&"unit".into()));
        assert!(!found[0].groups.contains(&"unresolved".into()));

        let unit = root.join("tests/Unit/ExampleTest.php");
        let source = std::fs::read_to_string(&unit).unwrap();
        let found = discover_pest_in_project(root, &unit, &source);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].groups, ["unit", "shared", "everywhere"]);
        assert!(!found[0].groups.contains(&"feature".into()));

        let items = discover_php_project(root);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|item| item.children.len() == 1));
    }

    #[test]
    fn pest_in_scopes_match_directory_boundaries() {
        assert!(pest_scope_matches(
            Path::new("Feature/Sub/Test.php"),
            Some(&["Feature".into()])
        ));
        assert!(!pest_scope_matches(
            Path::new("Featured/Test.php"),
            Some(&["Feature".into()])
        ));
        assert!(!pest_scope_matches(
            Path::new("Feature/Test.php"),
            Some(&["../Feature".into()])
        ));
        assert!(!pest_scope_matches(
            Path::new("Feature/Test.php"),
            Some(&[])
        ));
    }
}
