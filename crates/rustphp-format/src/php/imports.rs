//! Optimize Imports for PHP: removes unused `use` imports, splits comma
//! lists, sorts and groups (classes, functions, constants) the import block
//! of every namespace.
//!
//! Usage is found syntactically until the semantic model lands: an import
//! is used when its alias appears as the first segment of a class name
//! (`new`, types, static access, `instanceof`, attributes, `extends`, …), as
//! a called function name (`use function`), as a constant (`use const`), or
//! as a word in a PHPDoc comment of the namespace. Import blocks containing
//! comments are left untouched.

use std::collections::HashSet;

use rustphp_core::TextRange;
use rustphp_settings::php_style::PhpStyle;
use rustphp_syntax::php::{PhpNodeKind as N, PhpSyntaxNode, PhpSyntaxToken, PhpTokenKind as T};

use super::{apply, check_syntax, PhpEdit, PhpFormatError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum ImportKind {
    Class,
    Function,
    Const,
}

#[derive(Clone, Debug)]
struct Import {
    kind: ImportKind,
    /// The imported name as written (for group uses: with the prefix).
    name: String,
    alias: Option<String>,
    /// The `use` clause range (for unused-import reporting).
    range: TextRange,
}

impl Import {
    fn local_name(&self) -> &str {
        self.alias
            .as_deref()
            .unwrap_or_else(|| self.name.rsplit('\\').next().unwrap_or(&self.name))
    }

    fn render(&self, slash: LeadingSlash) -> String {
        let keyword = match self.kind {
            ImportKind::Class => "use ",
            ImportKind::Function => "use function ",
            ImportKind::Const => "use const ",
        };
        let name = slash.apply(&self.name);
        match &self.alias {
            Some(alias) => format!("{keyword}{name} as {alias};"),
            None => format!("{keyword}{name};"),
        }
    }
}

/// What Optimize Imports does with the leading `\\` of imported names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeadingSlash {
    Keep,
    Remove,
    Add,
}

impl LeadingSlash {
    fn from_style(style: &PhpStyle) -> Self {
        if style.flag("IMPORTS_ADD_LEADING_SLASH") {
            LeadingSlash::Add
        } else if style.flag("IMPORTS_REMOVE_LEADING_SLASH") {
            LeadingSlash::Remove
        } else {
            LeadingSlash::Keep
        }
    }

    fn apply(self, name: &str) -> String {
        match self {
            LeadingSlash::Keep => name.to_string(),
            LeadingSlash::Remove => name.trim_start_matches('\\').to_string(),
            LeadingSlash::Add => format!("\\{}", name.trim_start_matches('\\')),
        }
    }
}

/// Names used in a namespace (class aliases lower-cased).
#[derive(Default)]
struct Usage {
    classes: HashSet<String>,
    functions: HashSet<String>,
    consts: HashSet<String>,
}

impl Usage {
    fn uses(&self, import: &Import) -> bool {
        let local = import.local_name();
        match import.kind {
            ImportKind::Class => self.classes.contains(&local.to_ascii_lowercase()),
            ImportKind::Function => self.functions.contains(&local.to_ascii_lowercase()),
            ImportKind::Const => self.consts.contains(local),
        }
    }

    fn scan(&mut self, node: &PhpSyntaxNode) {
        for element in node.descendants_with_tokens() {
            let Some(token) = element.into_token() else {
                continue;
            };
            let kind = token.kind().token().unwrap_or(T::BadCharacter);
            if kind == T::DocComment {
                self.scan_doc(token.text());
                continue;
            }
            if !kind.is_name() || kind == T::NameFullyQualified || kind == T::NameRelative {
                continue;
            }
            let Some(name) = token.parent().filter(|p| p.kind() == N::Name) else {
                continue;
            };
            if name.ancestors().any(|a| a.kind() == N::UseDecl) {
                continue;
            }
            let text = token.text();
            let first = text.split('\\').next().unwrap_or(text);
            if kind == T::NameQualified {
                self.classes.insert(first.to_ascii_lowercase());
                continue;
            }
            let parent = name.parent();
            let parent_kind = parent.as_ref().and_then(|p| p.kind().node());
            let callee = parent_kind == Some(N::FuncCall)
                && parent.as_ref().and_then(|p| p.first_child()).as_ref() == Some(&name);
            if callee {
                self.functions.insert(text.to_ascii_lowercase());
            } else if parent_kind == Some(N::ConstFetch) {
                self.consts.insert(text.to_string());
            } else {
                self.classes.insert(text.to_ascii_lowercase());
            }
        }
    }

    /// PHPDoc types and `{@see Foo}`-style references: every word.
    fn scan_doc(&mut self, text: &str) {
        let mut word = String::new();
        for c in text.chars().chain(std::iter::once(' ')) {
            if c.is_ascii_alphanumeric() || c == '_' || c == '\\' || !c.is_ascii() {
                word.push(c);
            } else if !word.is_empty() {
                let trimmed = word.trim_start_matches('\\');
                if !word.starts_with('\\') {
                    if let Some(first) = trimmed.split('\\').next().filter(|f| !f.is_empty()) {
                        self.classes.insert(first.to_ascii_lowercase());
                    }
                }
                word.clear();
            }
        }
    }
}

fn token_text(node: &PhpSyntaxNode) -> String {
    node.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| !t.kind().is_trivia() && t.kind() != T::Whitespace)
        .map(|t| t.text().to_string())
        .collect()
}

fn clause_kind(tokens: &[PhpSyntaxToken], default: ImportKind) -> ImportKind {
    for token in tokens {
        match token.kind().token() {
            Some(T::Function) => return ImportKind::Function,
            Some(T::Const) => return ImportKind::Const,
            _ => {}
        }
    }
    default
}

fn direct_tokens(node: &PhpSyntaxNode) -> Vec<PhpSyntaxToken> {
    node.children_with_tokens()
        .filter_map(|e| e.into_token())
        .collect()
}

fn clause(node: &PhpSyntaxNode, kind: ImportKind, prefix: &str) -> Option<Import> {
    let kind = clause_kind(&direct_tokens(node), kind);
    let name = node.children().find(|c| c.kind() == N::Name)?;
    let alias = node
        .children()
        .find(|c| c.kind() == N::UseAlias)
        .and_then(|a| a.children().find(|c| c.kind() == N::Identifier))
        .map(|id| token_text(&id));
    let name = token_text(&name);
    Some(Import {
        kind,
        name: if prefix.is_empty() {
            name
        } else {
            format!("{prefix}\\{name}")
        },
        alias,
        range: node.text_range(),
    })
}

/// One `use` statement: its imports (a group use is kept as one unit).
#[derive(Clone, Debug)]
enum Statement {
    Single(Import),
    Group {
        prefix: String,
        kind: ImportKind,
        items: Vec<Import>,
    },
}

impl Statement {
    fn sort_key(&self) -> (ImportKind, String) {
        match self {
            Statement::Single(import) => (
                import.kind,
                import.name.trim_start_matches('\\').to_ascii_lowercase(),
            ),
            Statement::Group { prefix, kind, .. } => {
                (*kind, prefix.trim_start_matches('\\').to_ascii_lowercase())
            }
        }
    }

    fn render(&self, slash: LeadingSlash) -> String {
        match self {
            Statement::Single(import) => import.render(slash),
            Statement::Group {
                prefix,
                kind,
                items,
            } => {
                let keyword = match kind {
                    ImportKind::Class => "use ",
                    ImportKind::Function => "use function ",
                    ImportKind::Const => "use const ",
                };
                let full_prefix = format!("{prefix}\\");
                let prefix = slash.apply(prefix);
                let inner: Vec<String> = items
                    .iter()
                    .map(|item| {
                        let name = item.name.strip_prefix(&full_prefix).unwrap_or(&item.name);
                        let kind = match (kind, item.kind) {
                            (ImportKind::Class, ImportKind::Function) => "function ",
                            (ImportKind::Class, ImportKind::Const) => "const ",
                            _ => "",
                        };
                        match &item.alias {
                            Some(alias) => format!("{kind}{name} as {alias}"),
                            None => format!("{kind}{name}"),
                        }
                    })
                    .collect();
                format!("{keyword}{prefix}\\{{{}}};", inner.join(", "))
            }
        }
    }
}

/// Parses a `use` declaration into statements (one per clause; group uses
/// stay together).
fn statements(decl: &PhpSyntaxNode) -> Vec<Statement> {
    let kind = clause_kind(&direct_tokens(decl), ImportKind::Class);
    let mut out = Vec::new();
    let mut singles = Vec::new();
    for child in decl.children() {
        match child.kind().node() {
            Some(N::UseClause) => {
                if let Some(import) = clause(&child, kind, "") {
                    singles.push(import);
                }
            }
            Some(N::GroupUse) => {
                let prefix = child
                    .children()
                    .find(|c| c.kind() == N::Name)
                    .map(|n| token_text(&n))
                    .unwrap_or_default();
                let items = child
                    .children()
                    .find(|c| c.kind() == N::UseClauseList)
                    .map(|list| {
                        list.children()
                            .filter(|c| c.kind() == N::UseClause)
                            .filter_map(|c| clause(&c, kind, &prefix))
                            .collect()
                    })
                    .unwrap_or_default();
                out.push(Statement::Group {
                    prefix,
                    kind,
                    items,
                });
            }
            _ => {}
        }
    }
    out.extend(singles.into_iter().map(Statement::Single));
    out
}

/// A run of consecutive `use` declarations and the namespace body it
/// belongs to.
struct Block {
    decls: Vec<PhpSyntaxNode>,
    /// The nodes of the scope (for the usage scan).
    scope: Vec<PhpSyntaxNode>,
}

fn blocks(root: &PhpSyntaxNode) -> Vec<Block> {
    let mut out = Vec::new();
    let mut scopes: Vec<Vec<PhpSyntaxNode>> = vec![Vec::new()];
    for child in root.children() {
        if child.kind() == N::NamespaceDecl {
            if let Some(block) = child.children().find(|c| c.kind() == N::Block) {
                scopes.push(block.children().collect());
                scopes.push(Vec::new());
                continue;
            }
            scopes.push(Vec::new());
            continue;
        }
        scopes.last_mut().expect("scope").push(child);
    }
    for scope in scopes {
        let mut runs: Vec<Vec<PhpSyntaxNode>> = Vec::new();
        let mut previous_was_use = false;
        for node in &scope {
            if node.kind() == N::UseDecl {
                if previous_was_use {
                    runs.last_mut().expect("run").push(node.clone());
                } else {
                    runs.push(vec![node.clone()]);
                }
                previous_was_use = true;
            } else {
                previous_was_use = false;
            }
        }
        // Several runs in one scope: only the first one is the import block.
        if let Some(decls) = runs.into_iter().next() {
            out.push(Block {
                decls,
                scope: scope.clone(),
            });
        }
    }
    out
}

fn has_comment_between(first: &PhpSyntaxNode, last: &PhpSyntaxNode) -> bool {
    let range = TextRange::new(first.text_range().start(), last.text_range().end());
    let root = first.ancestors().last().expect("root");
    root.descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .filter(|t| range.contains_range(t.text_range()))
        .any(|t| matches!(t.kind().token(), Some(T::Comment | T::DocComment)))
}

fn usage(block: &Block) -> Usage {
    let mut usage = Usage::default();
    for node in &block.scope {
        if node.kind() != N::UseDecl {
            usage.scan(node);
        }
    }
    // Leading doc comments of the scope's statements are trivia of the
    // parent; scan them too.
    if let Some(parent) = block.scope.first().and_then(|n| n.parent()) {
        for token in parent.children_with_tokens().filter_map(|e| e.into_token()) {
            if token.kind() == T::DocComment {
                usage.scan_doc(token.text());
            }
        }
    }
    usage
}

/// The ranges of unused `use` clauses (for the "Unused import" highlight).
pub fn unused_php_imports(text: &str) -> Vec<TextRange> {
    let Ok(root) = check_syntax(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for block in blocks(&root) {
        let usage = usage(&block);
        for decl in &block.decls {
            for statement in statements(decl) {
                let imports = match statement {
                    Statement::Single(import) => vec![import],
                    Statement::Group { items, .. } => items,
                };
                out.extend(
                    imports
                        .into_iter()
                        .filter(|i| !usage.uses(i))
                        .map(|i| i.range),
                );
            }
        }
    }
    out
}

/// Optimize Imports: the edits that rewrite each namespace's import block.
pub fn php_import_edits(text: &str, style: &PhpStyle) -> Result<Vec<PhpEdit>, PhpFormatError> {
    let root = check_syntax(text)?;
    let slash = LeadingSlash::from_style(style);
    let group = style.flag("IMPORTS_GROUP_BY_TYPE");
    let blank_lines = if style.flag("IMPORTS_BLANK_LINE_BETWEEN_GROUPS") {
        style.number("BLANK_LINES_BETWEEN_IMPORTS").max(1)
    } else {
        0
    };
    let remove_unused = style.flag("IMPORTS_REMOVE_UNUSED");
    let sort = style.choice("IMPORTS_SORT_ALGORITHM");
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut edits = Vec::new();
    for block in blocks(&root) {
        let (Some(first), Some(last)) = (block.decls.first(), block.decls.last()) else {
            continue;
        };
        if has_comment_between(first, last) {
            continue;
        }
        let usage = usage(&block);
        let mut kept: Vec<Statement> = Vec::new();
        let mut seen = HashSet::new();
        for decl in &block.decls {
            for statement in statements(decl) {
                match statement {
                    Statement::Single(import) => {
                        let key = (import.kind, import.local_name().to_ascii_lowercase());
                        if (!remove_unused || usage.uses(&import)) && seen.insert(key) {
                            kept.push(Statement::Single(import));
                        }
                    }
                    Statement::Group {
                        prefix,
                        kind,
                        items,
                    } => {
                        let items: Vec<Import> = items
                            .into_iter()
                            .filter(|i| !remove_unused || usage.uses(i))
                            .collect();
                        if !items.is_empty() {
                            kept.push(Statement::Group {
                                prefix,
                                kind,
                                items,
                            });
                        }
                    }
                }
            }
        }
        if group || sort != "none" {
            kept.sort_by(|a, b| {
                let (ka, na) = a.sort_key();
                let (kb, nb) = b.sort_key();
                let by_kind = if group {
                    ka.cmp(&kb)
                } else {
                    std::cmp::Ordering::Equal
                };
                let by_name = match sort.as_str() {
                    "alphabetic" => na.cmp(&nb),
                    "length" => na.len().cmp(&nb.len()).then(na.cmp(&nb)),
                    _ => std::cmp::Ordering::Equal,
                };
                by_kind.then(by_name)
            });
        }
        let indent = {
            let start = usize::from(first.text_range().start());
            let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
            let prefix = &text[line_start..start];
            if prefix.trim().is_empty() {
                prefix.to_string()
            } else {
                String::new()
            }
        };
        let mut rendered = String::new();
        let mut previous: Option<ImportKind> = None;
        for statement in &kept {
            let kind = statement.sort_key().0;
            if let Some(previous) = previous {
                rendered.push_str(newline);
                if group && previous != kind {
                    for _ in 0..blank_lines {
                        rendered.push_str(newline);
                    }
                }
                rendered.push_str(&indent);
            }
            rendered.push_str(&statement.render(slash));
            previous = Some(kind);
        }
        let mut range = TextRange::new(first.text_range().start(), last.text_range().end());
        if kept.is_empty() {
            // Drop the block with its lines (the next line keeps its indent).
            let start = usize::from(range.start());
            let end = usize::from(range.end());
            let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
            let start = if text[line_start..start].trim().is_empty() {
                line_start
            } else {
                start
            };
            let rest = &text[end..];
            let skip = rest.len() - rest.trim_start().len();
            let end = match rest[..skip].rfind('\n') {
                Some(i) if end + skip < text.len() => end + i + 1,
                _ => end + skip,
            };
            range = TextRange::new((start as u32).into(), (end as u32).into());
        }
        if text[range] != rendered {
            edits.push(PhpEdit {
                range,
                text: rendered,
            });
        }
    }
    edits.sort_by_key(|e| e.range.start());
    Ok(edits)
}

/// Optimize Imports on a whole file.
pub fn optimize_php_imports(text: &str, style: &PhpStyle) -> Result<String, PhpFormatError> {
    let edits = php_import_edits(text, style)?;
    Ok(apply(text, &edits))
}
