//! Declarations of a PHP file for the project index: classes, interfaces,
//! traits, enums, functions, constants (`const` and `define()`) and class
//! members, with fully qualified names.
//!
//! [`DeclarationScanner`] is the seam: [`TokenScanner`] reads the native
//! lexer's tokens and tracks only namespaces, `use` imports, braces and
//! declaration keywords, which is enough for an index (it never needs
//! expressions). The CST-based PHP parser can replace it without changing the
//! index.

use rustphp_syntax::php::{tokenize, PhpToken, PhpTokenKind as K};
use serde::{Deserialize, Serialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PhpSymbolKind {
    Class,
    Interface,
    Trait,
    Enum,
    Function,
    Constant,
    Method,
    Property,
    ClassConstant,
    EnumCase,
}

impl PhpSymbolKind {
    /// Classes, interfaces, traits and enums (Go to Class).
    pub fn is_class_like(self) -> bool {
        matches!(
            self,
            PhpSymbolKind::Class
                | PhpSymbolKind::Interface
                | PhpSymbolKind::Trait
                | PhpSymbolKind::Enum
        )
    }
    pub fn is_member(self) -> bool {
        matches!(
            self,
            PhpSymbolKind::Method
                | PhpSymbolKind::Property
                | PhpSymbolKind::ClassConstant
                | PhpSymbolKind::EnumCase
        )
    }
}

/// One declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpSymbol {
    pub kind: PhpSymbolKind,
    /// Short name (`Request`, `handle`, `$name` for properties).
    pub name: String,
    /// Fully qualified name without a leading `\`: `App\Http\Request`,
    /// `App\helper`; members are `App\Http\Request::handle`.
    pub fqn: String,
    /// Byte range of the name token.
    pub start: u32,
    pub end: u32,
    /// 0-based line of the name.
    pub line: u32,
    /// `extends` (a class's parent, an interface's parents), resolved
    /// through `use` imports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extends: Vec<String>,
    /// `implements` (classes, enums).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub implements: Vec<String>,
    /// Traits the class body `use`s.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<String>,
    /// End of the class body or function/method body (0 when there is none:
    /// abstract and interface methods).
    #[serde(default)]
    pub body_end: u32,
    /// PHP runtime stubs `#[…StubsElementAvailable]`: first PHP version
    /// (`8.0`) and last PHP version (`7.4`) that have this declaration.
    pub available_from: Option<String>,
    pub available_to: Option<String>,
    /// PHPDoc `@since` / `@removed` (in stubs: PHP versions).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub removed: Option<String>,
    /// PHPDoc `@deprecated` or `#[Deprecated]`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deprecated: bool,
}

/// A class referenced in a PHPDoc type slot, resolved with that file's imports.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpDocTypeRef {
    pub fqn: String,
    /// The last class-name segment in the source comment (byte offsets).
    pub start: u32,
    pub end: u32,
}

/// Everything declared in one file.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhpFileSymbols {
    pub symbols: Vec<PhpSymbol>,
    /// Namespaces declared in the file, in order (`` for the global one).
    pub namespaces: Vec<String>,
    /// Lower-case short names the file mentions: class/function/constant
    /// names in code, member names after `->`/`::`, PHPDoc type words and
    /// class names in string literals (sorted, unique). Find Usages and the
    /// refactorings read only the files that mention a name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    /// Resolved PHPDoc class references in type slots, including generic bounds.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub doc_types: Vec<PhpDocTypeRef>,
    /// `TODO` / `FIXME` comments: (0-based line, text).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<(u32, String)>,
}

/// Produces the declarations of a PHP source file.
pub trait DeclarationScanner: Send + Sync {
    fn scan(&self, src: &str) -> PhpFileSymbols;
}

/// Lexer-token based scanner (see the module docs).
#[derive(Copy, Clone, Debug, Default)]
pub struct TokenScanner;

impl DeclarationScanner for TokenScanner {
    fn scan(&self, src: &str) -> PhpFileSymbols {
        scan(src)
    }
}

/// [`TokenScanner`] as a function.
pub fn scan(src: &str) -> PhpFileSymbols {
    scan_with_target(src, None).0
}

/// The class name at `offset` resolved like PHP resolves it there (namespace
/// and `use` imports), for a name token under the caret.
pub fn class_name_at(src: &str, offset: u32) -> Option<String> {
    scan_with_target(src, Some(offset)).1
}

fn scan_with_target(src: &str, target: Option<u32>) -> (PhpFileSymbols, Option<String>) {
    let (tokens, _) = tokenize(src);
    let tokens: Vec<PhpToken> = tokens
        .into_iter()
        .filter(|t| {
            !matches!(
                t.kind,
                K::Whitespace | K::Comment | K::InlineHtml | K::OpenTag | K::CloseTag
            )
        })
        .collect();
    let mut scanner = Scanner {
        src,
        tokens: &tokens,
        at: 0,
        line_starts: std::iter::once(0)
            .chain(src.match_indices('\n').map(|(at, _)| at as u32 + 1))
            .collect(),
        namespace: String::new(),
        namespace_depth: None,
        imports: Imports::default(),
        depth: 0,
        parens: 0,
        classes: Vec::new(),
        available: None,
        until: None,
        doc: None,
        pending_body: None,
        bodies: Vec::new(),
        deprecated: false,
        target,
        resolved: None,
        out: PhpFileSymbols::default(),
    };
    scanner.run();
    (scanner.out, scanner.resolved)
}

#[derive(Default)]
struct Imports {
    classes: Vec<(String, String)>,
    functions: Vec<(String, String)>,
    constants: Vec<(String, String)>,
}

struct OpenClass {
    fqn: String,
    /// Index of the class symbol (None: anonymous class).
    symbol: Option<usize>,
    /// Brace depth inside the class body.
    depth: usize,
    is_enum: bool,
}

struct Scanner<'a> {
    src: &'a str,
    tokens: &'a [PhpToken],
    at: usize,
    line_starts: Vec<u32>,
    namespace: String,
    /// Depth of a braced `namespace X { … }` body.
    namespace_depth: Option<usize>,
    imports: Imports,
    depth: usize,
    parens: usize,
    classes: Vec<OpenClass>,
    /// Pending `#[…StubsElementAvailable]` for the next declaration.
    available: Option<(Option<String>, Option<String>)>,
    /// Exclusive upper bound from php-src stub #[Until].
    until: Option<String>,
    /// Pending PHPDoc of the next declaration.
    doc: Option<&'a str>,
    /// Pending `#[Deprecated]`.
    deprecated: bool,
    /// [`class_name_at`]: the offset and the name resolved there.
    target: Option<u32>,
    resolved: Option<String>,
    /// A function/method whose body `{` comes next.
    pending_body: Option<usize>,
    /// Open function/method bodies: (symbol, brace depth inside).
    bodies: Vec<(usize, usize)>,
    out: PhpFileSymbols,
}

/// The first `@tag value` of a doc comment.
pub(super) fn doc_tag<'a>(doc: &'a str, tag: &str) -> Option<&'a str> {
    doc.lines().find_map(|line| {
        let line = line
            .trim_start()
            .trim_start_matches(['/', '*'])
            .trim_start();
        let rest = line.strip_prefix(tag)?;
        if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
            return None;
        }
        Some(rest.split_whitespace().next().unwrap_or(""))
    })
}

fn qualify(namespace: &str, name: &str) -> String {
    if namespace.is_empty() {
        name.to_owned()
    } else {
        format!("{namespace}\\{name}")
    }
}

impl<'a> Scanner<'a> {
    fn kind(&self, at: usize) -> Option<K> {
        self.tokens.get(at).map(|t| t.kind)
    }
    fn text(&self, at: usize) -> &'a str {
        self.tokens.get(at).map_or("", |t| t.text(self.src))
    }
    fn line(&self, offset: u32) -> u32 {
        self.line_starts.partition_point(|start| *start <= offset) as u32 - 1
    }
    /// Whether token `at` covers the [`class_name_at`] offset.
    fn covers_target(&self, at: usize) -> bool {
        self.target.is_some_and(|target| {
            let range = self.tokens[at].range;
            u32::from(range.start()) <= target && target <= u32::from(range.end())
        })
    }

    /// The named class whose body the scanner is directly in.
    fn class_body(&self) -> Option<&OpenClass> {
        self.classes
            .last()
            .filter(|class| class.depth == self.depth && self.parens == 0 && !class.fqn.is_empty())
    }

    fn push(&mut self, kind: PhpSymbolKind, at: usize, name: String, fqn: String) -> usize {
        let token = self.tokens[at];
        let (from, to) = self.available.take().unwrap_or_default();
        let doc = self.doc.take();
        let version = |tag: &str| {
            doc.and_then(|doc| doc_tag(doc, tag))
                .filter(|value| value.starts_with(|c: char| c.is_ascii_digit()))
                .map(str::to_owned)
        };
        let since = version("@since");
        let removed = self.until.take().or_else(|| version("@removed"));
        let deprecated = std::mem::take(&mut self.deprecated)
            || doc.is_some_and(|doc| doc_tag(doc, "@deprecated").is_some());
        self.out.symbols.push(PhpSymbol {
            kind,
            name,
            fqn,
            start: token.range.start().into(),
            end: token.range.end().into(),
            line: self.line(token.range.start().into()),
            extends: Vec::new(),
            implements: Vec::new(),
            uses: Vec::new(),
            body_end: 0,
            available_from: from,
            available_to: to,
            since,
            removed,
            deprecated,
        });
        self.out.symbols.len() - 1
    }

    /// Resolves a class name written in the current namespace.
    fn resolve_class(&self, name: &str) -> String {
        if let Some(full) = name.strip_prefix('\\') {
            return full.to_owned();
        }
        if let Some(rest) = name.strip_prefix("namespace\\") {
            return qualify(&self.namespace, rest);
        }
        let (first, rest) = match name.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (name, None),
        };
        if let Some((_, target)) = self
            .imports
            .classes
            .iter()
            .find(|(alias, _)| alias.eq_ignore_ascii_case(first))
        {
            return match rest {
                Some(rest) => format!("{target}\\{rest}"),
                None => target.clone(),
            };
        }
        qualify(&self.namespace, name)
    }

    /// Reads a (possibly qualified) name at `self.at`.
    fn name(&mut self) -> Option<String> {
        let kind = self.kind(self.at)?;
        if kind.is_name() || kind.is_keyword() {
            let text = self.text(self.at).to_owned();
            self.at += 1;
            Some(text)
        } else {
            None
        }
    }

    fn run(&mut self) {
        while let Some(kind) = self.kind(self.at) {
            if let Some(target) = self.target {
                let range = self.tokens[self.at].range;
                if u32::from(range.start()) <= target
                    && target <= u32::from(range.end())
                    && kind.is_name()
                {
                    let previous = self.at.checked_sub(1).and_then(|at| self.kind(at));
                    // A declaration's own name is its namespace's.
                    let text = self.text(self.at);
                    self.resolved = Some(
                        if matches!(previous, Some(K::Class | K::Interface | K::Trait | K::Enum)) {
                            qualify(&self.namespace, text)
                        } else {
                            self.resolve_class(text)
                        },
                    );
                    return;
                }
                if u32::from(range.start()) > target {
                    return;
                }
            }
            match kind {
                K::HaltCompiler => break,
                K::LBrace | K::CurlyOpen | K::DollarOpenCurlyBraces => {
                    self.doc = None;
                    self.depth += 1;
                    if kind == K::LBrace && self.parens == 0 {
                        if let Some(symbol) = self.pending_body.take() {
                            self.bodies.push((symbol, self.depth));
                        }
                    }
                    self.at += 1;
                }
                K::RBrace => {
                    self.doc = None;
                    self.depth = self.depth.saturating_sub(1);
                    let end: u32 = self.tokens[self.at].range.end().into();
                    while self.classes.last().is_some_and(|c| c.depth > self.depth) {
                        if let Some(symbol) = self.classes.pop().and_then(|c| c.symbol) {
                            self.out.symbols[symbol].body_end = end;
                        }
                    }
                    while self
                        .bodies
                        .last()
                        .is_some_and(|(_, depth)| *depth > self.depth)
                    {
                        let (symbol, _) = self.bodies.pop().unwrap();
                        self.out.symbols[symbol].body_end = end;
                    }
                    if self.namespace_depth.is_some_and(|d| d > self.depth) {
                        self.namespace_depth = None;
                        self.namespace.clear();
                        self.imports = Imports::default();
                    }
                    self.at += 1;
                }
                K::LParen => {
                    self.parens += 1;
                    self.at += 1;
                }
                K::RParen => {
                    self.parens = self.parens.saturating_sub(1);
                    self.at += 1;
                }
                K::Semicolon => {
                    if self.parens == 0 {
                        // `abstract function f();`
                        self.pending_body = None;
                    }
                    self.available = None;
                    self.until = None;
                    self.doc = None;
                    self.deprecated = false;
                    self.at += 1;
                }
                K::DocComment => {
                    self.doc = Some(self.text(self.at));
                    self.at += 1;
                }
                K::Attribute => self.attribute(),
                K::Namespace
                    if self.classes.is_empty()
                        && self.kind(self.at + 1) != Some(K::NsSeparator) =>
                {
                    self.namespace_decl()
                }
                K::Use
                    if self.classes.is_empty()
                        && self.depth == self.namespace_depth.unwrap_or(0) =>
                {
                    self.use_decl()
                }
                K::Use if self.class_body().is_some() => self.trait_use(),
                K::Class | K::Interface | K::Trait | K::Enum => self.class_decl(kind),
                K::Function => self.function_decl(),
                K::Const if self.parens == 0 => self.const_decl(),
                K::Case if self.class_body().is_some_and(|c| c.is_enum) => {
                    self.at += 1;
                    if self
                        .kind(self.at)
                        .is_some_and(|k| k.is_name() || k.is_keyword())
                    {
                        let class = self.classes.last().unwrap().fqn.clone();
                        let name = self.text(self.at).to_owned();
                        self.push(
                            PhpSymbolKind::EnumCase,
                            self.at,
                            name.clone(),
                            format!("{class}::{name}"),
                        );
                        self.at += 1;
                    }
                }
                K::Variable if self.class_body().is_some() => {
                    let class = self.classes.last().unwrap().fqn.clone();
                    let name = self.text(self.at).to_owned();
                    self.push(
                        PhpSymbolKind::Property,
                        self.at,
                        name.clone(),
                        format!("{class}::{name}"),
                    );
                    self.at += 1;
                    // Skip a default value up to `,` or `;` at this level.
                    let (depth, parens) = (self.depth, self.parens);
                    while let Some(kind) = self.kind(self.at) {
                        match kind {
                            K::Comma | K::Semicolon
                                if self.depth == depth && self.parens == parens =>
                            {
                                break;
                            }
                            K::LBrace => {
                                // Property hooks `{ get => … }`.
                                break;
                            }
                            K::LParen | K::LBracket => self.parens += 1,
                            K::RParen | K::RBracket => self.parens = self.parens.saturating_sub(1),
                            _ => {}
                        }
                        self.at += 1;
                    }
                }
                _ if kind.is_name()
                    && self.classes.is_empty()
                    && self
                        .text(self.at)
                        .trim_start_matches('\\')
                        .eq_ignore_ascii_case("define")
                    && self.kind(self.at + 1) == Some(K::LParen)
                    && !matches!(
                        self.at.checked_sub(1).and_then(|at| self.kind(at)),
                        Some(
                            K::ObjectOperator
                                | K::NullsafeObjectOperator
                                | K::DoubleColon
                                | K::Function
                        )
                    ) =>
                {
                    self.at += 2;
                    self.parens += 1;
                    if self.kind(self.at) == Some(K::ConstantEncapsedString) {
                        let text = self.text(self.at);
                        let name = text[1..text.len().saturating_sub(1)].replace("\\\\", "\\");
                        let name = name.trim_start_matches('\\').to_owned();
                        if !name.is_empty() && !name.contains('$') {
                            let short = name.rsplit('\\').next().unwrap_or(&name).to_owned();
                            self.push(PhpSymbolKind::Constant, self.at, short, name);
                        }
                        self.at += 1;
                    }
                }
                _ => self.at += 1,
            }
        }
    }

    /// `#[…]`: records `…StubsElementAvailable(from:, to:)` and skips the rest.
    fn attribute(&mut self) {
        self.at += 1;
        let mut nesting = 1usize;
        let mut available = None::<(Option<String>, Option<String>)>;
        let mut in_available = false;
        let mut boundary = None;
        let mut until = None;
        let mut argument = 0usize;
        let mut named: Option<String> = None;
        while let Some(kind) = self.kind(self.at) {
            match kind {
                K::LBracket | K::LParen => nesting += 1,
                K::RBracket | K::RParen => {
                    nesting -= 1;
                    if nesting == 0 {
                        self.at += 1;
                        break;
                    }
                    if nesting == 1 {
                        in_available = false;
                    }
                }
                _ if kind.is_name() && nesting == 1 => {
                    let name = self.text(self.at);
                    if name.rsplit('\\').next() == Some("Deprecated") && self.parens == 0 {
                        self.deprecated = true;
                    }
                    let short = name.trim_start_matches('\\');
                    boundary = match short {
                        "Since" => Some(false),
                        "Until" => Some(true),
                        _ => None,
                    };
                    in_available = rustphp_core::php_names::is_availability_attribute(name)
                        || boundary.is_some();
                    if in_available {
                        available.get_or_insert((None, None));
                        argument = 0;
                    }
                }
                K::Comma if in_available && nesting == 2 => {
                    argument += 1;
                    named = None;
                }
                K::String
                    if in_available && nesting == 2 && self.kind(self.at + 1) == Some(K::Colon) =>
                {
                    named = Some(self.text(self.at).to_owned());
                }
                K::ConstantEncapsedString if in_available && nesting == 2 => {
                    let text = self.text(self.at);
                    let value = text[1..text.len().saturating_sub(1)].to_owned();
                    if boundary == Some(true) {
                        until = Some(value);
                    } else if let Some((from, to)) = available.as_mut() {
                        match named.as_deref() {
                            Some("from") => *from = Some(value),
                            Some("to") => *to = Some(value),
                            None if argument == 0 => *from = Some(value),
                            None if argument == 1 => *to = Some(value),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            self.at += 1;
        }
        // Attributes on parameters do not describe the next declaration.
        if self.parens == 0 {
            if until.is_some() {
                self.until = until;
            }
            if let Some((from, to)) = available {
                let pending = self.available.get_or_insert((None, None));
                if from.is_some() {
                    pending.0 = from;
                }
                if to.is_some() {
                    pending.1 = to;
                }
            }
        }
    }

    fn namespace_decl(&mut self) {
        self.at += 1;
        let name = if self.kind(self.at).is_some_and(|k| k.is_name()) {
            self.name().unwrap_or_default()
        } else {
            String::new()
        };
        self.namespace = name.trim_start_matches('\\').to_owned();
        self.imports = Imports::default();
        if !self.out.namespaces.contains(&self.namespace) {
            self.out.namespaces.push(self.namespace.clone());
        }
        if self.kind(self.at) == Some(K::LBrace) {
            self.namespace_depth = Some(self.depth + 1);
        }
    }

    /// `use A\B [as C], …;`, `use function …`, `use const …`, group uses.
    fn use_decl(&mut self) {
        self.at += 1;
        let mut kind = 0u8; // 0 class, 1 function, 2 const
        match self.kind(self.at) {
            Some(K::Function) => {
                kind = 1;
                self.at += 1;
            }
            Some(K::Const) => {
                kind = 2;
                self.at += 1;
            }
            _ => {}
        }
        while let Some(name) = self.name() {
            let name = name.trim_start_matches('\\').to_owned();
            if self.kind(self.at) == Some(K::NsSeparator)
                && self.kind(self.at + 1) == Some(K::LBrace)
            {
                // Group use: `use A\{B, C as D};`
                self.at += 2;
                loop {
                    let mut item_kind = kind;
                    match self.kind(self.at) {
                        Some(K::Function) => {
                            item_kind = 1;
                            self.at += 1;
                        }
                        Some(K::Const) => {
                            item_kind = 2;
                            self.at += 1;
                        }
                        _ => {}
                    }
                    let Some(item) = self.name() else { break };
                    self.import(item_kind, format!("{name}\\{item}"));
                    if self.kind(self.at) == Some(K::Comma) {
                        self.at += 1;
                        continue;
                    }
                    break;
                }
                if self.kind(self.at) == Some(K::RBrace) {
                    self.at += 1;
                }
            } else {
                self.import(kind, name);
            }
            if self.kind(self.at) == Some(K::Comma) {
                self.at += 1;
                continue;
            }
            break;
        }
    }
    /// `use A, B { … }` in a class body: the traits it uses.
    fn trait_use(&mut self) {
        self.at += 1;
        let symbol = self.classes.last().and_then(|class| class.symbol);
        let mut traits = Vec::new();
        while let Some(kind) = self.kind(self.at) {
            match kind {
                K::Semicolon | K::LBrace => break,
                _ if kind.is_name() => {
                    let resolved = self.resolve_class(self.text(self.at));
                    if self.covers_target(self.at) {
                        self.resolved = Some(resolved);
                        self.at = self.tokens.len();
                        return;
                    }
                    traits.push(resolved);
                }
                _ => {}
            }
            self.at += 1;
        }
        if let Some(symbol) = symbol {
            self.out.symbols[symbol].uses.extend(traits);
        }
    }
    fn import(&mut self, kind: u8, target: String) {
        let mut alias = target.rsplit('\\').next().unwrap_or(&target).to_owned();
        if self.kind(self.at) == Some(K::As) {
            self.at += 1;
            if let Some(name) = self.name() {
                alias = name;
            }
        }
        let list = match kind {
            1 => &mut self.imports.functions,
            2 => &mut self.imports.constants,
            _ => &mut self.imports.classes,
        };
        list.push((alias, target));
    }

    fn class_decl(&mut self, keyword: K) {
        let previous = self.at.checked_sub(1).and_then(|at| self.kind(at));
        self.at += 1;
        if previous == Some(K::New) {
            // An anonymous class: its members belong to no named class.
            while let Some(token) = self.kind(self.at) {
                match token {
                    K::LBrace => {
                        self.depth += 1;
                        self.at += 1;
                        self.classes.push(OpenClass {
                            fqn: String::new(),
                            symbol: None,
                            depth: self.depth,
                            is_enum: false,
                        });
                        return;
                    }
                    K::LParen => self.parens += 1,
                    K::RParen => self.parens = self.parens.saturating_sub(1),
                    K::Semicolon => return,
                    _ => {}
                }
                self.at += 1;
            }
            return;
        }
        // `Foo::class`, `$x->class`, and `enum` used as a name.
        if matches!(
            previous,
            Some(K::DoubleColon | K::ObjectOperator | K::NullsafeObjectOperator)
        ) || !self.kind(self.at).is_some_and(|k| {
            k == K::String || k.is_keyword() && k != K::Extends && k != K::Implements
        }) {
            return;
        }
        let name = self.text(self.at).to_owned();
        if self.covers_target(self.at) {
            self.resolved = Some(qualify(&self.namespace, &name));
            self.at = self.tokens.len();
            return;
        }
        let kind = match keyword {
            K::Interface => PhpSymbolKind::Interface,
            K::Trait => PhpSymbolKind::Trait,
            K::Enum => PhpSymbolKind::Enum,
            _ => PhpSymbolKind::Class,
        };
        let fqn = qualify(&self.namespace, &name);
        let index = self.push(kind, self.at, name, fqn.clone());
        self.at += 1;
        let (mut extends, mut implements) = (Vec::new(), Vec::new());
        // A backed enum's `: string` is not a supertype.
        if keyword == K::Enum && self.kind(self.at) == Some(K::Colon) {
            self.at += 2;
        }
        let mut in_implements = false;
        while let Some(token) = self.kind(self.at) {
            match token {
                K::LBrace => break,
                K::Semicolon => return,
                K::Extends => in_implements = false,
                K::Implements => in_implements = true,
                _ if token.is_name() => {
                    let resolved = self.resolve_class(self.text(self.at));
                    if self.covers_target(self.at) {
                        self.resolved = Some(resolved);
                        self.at = self.tokens.len();
                        return;
                    }
                    if in_implements {
                        implements.push(resolved);
                    } else {
                        extends.push(resolved);
                    }
                }
                _ => {}
            }
            self.at += 1;
        }
        self.out.symbols[index].extends = extends;
        self.out.symbols[index].implements = implements;
        if self.kind(self.at) == Some(K::LBrace) {
            self.depth += 1;
            self.at += 1;
            self.classes.push(OpenClass {
                fqn,
                symbol: Some(index),
                depth: self.depth,
                is_enum: keyword == K::Enum,
            });
        }
    }

    fn function_decl(&mut self) {
        self.at += 1;
        if matches!(
            self.kind(self.at),
            Some(K::AmpersandFollowedByVarOrVararg | K::AmpersandNotFollowedByVarOrVararg)
        ) {
            self.at += 1;
        }
        let Some(kind) = self.kind(self.at) else {
            return;
        };
        if kind != K::String && !kind.is_keyword() {
            // A closure: `function (…) use (…) {}`.
            self.available = None;
            return;
        }
        let name = self.text(self.at).to_owned();
        if let Some(class) = self.class_body() {
            let fqn = format!("{}::{name}", class.fqn);
            self.pending_body = Some(self.push(PhpSymbolKind::Method, self.at, name, fqn));
        } else if self.classes.is_empty() {
            let fqn = qualify(&self.namespace, &name);
            self.pending_body = Some(self.push(PhpSymbolKind::Function, self.at, name, fqn));
        }
        self.at += 1;
    }

    /// `const A = 1, B = 2;` (namespace or class level, optionally typed).
    fn const_decl(&mut self) {
        self.at += 1;
        let class = self.class_body().map(|class| class.fqn.clone());
        if class.is_none() && !self.classes.is_empty() {
            return;
        }
        loop {
            // A typed class constant `const string NAME = …`: the name is the
            // token before `=`.
            let mut name_at = None;
            while let Some(kind) = self.kind(self.at) {
                if kind == K::Eq {
                    break;
                }
                if kind == K::Semicolon {
                    return;
                }
                if kind == K::String || kind.is_keyword() {
                    name_at = Some(self.at);
                }
                self.at += 1;
            }
            let Some(name_at) = name_at else { return };
            let name = self.text(name_at).to_owned();
            match &class {
                Some(class) => {
                    let fqn = format!("{class}::{name}");
                    self.push(PhpSymbolKind::ClassConstant, name_at, name, fqn);
                }
                None => {
                    let fqn = qualify(&self.namespace, &name);
                    self.push(PhpSymbolKind::Constant, name_at, name, fqn);
                }
            }
            // Skip the value to `,` or `;` at this nesting.
            let mut nesting = 0usize;
            while let Some(kind) = self.kind(self.at) {
                match kind {
                    K::LParen | K::LBracket | K::LBrace => nesting += 1,
                    K::RParen | K::RBracket | K::RBrace => {
                        if nesting == 0 {
                            return;
                        }
                        nesting -= 1;
                    }
                    K::Comma if nesting == 0 => break,
                    K::Semicolon if nesting == 0 => return,
                    _ => {}
                }
                self.at += 1;
            }
            self.at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(src: &str) -> Vec<(PhpSymbolKind, String)> {
        scan(src)
            .symbols
            .into_iter()
            .map(|symbol| (symbol.kind, symbol.fqn))
            .collect()
    }

    #[test]
    fn declarations_get_fully_qualified_names_and_members() {
        use PhpSymbolKind::*;
        let src = r#"<?php
namespace App\Http;

use Illuminate\Foundation\Http\FormRequest as Base;
use Psr\{Log\LoggerInterface, Container\ContainerInterface as Container};

const VERSION = '1.0', NAME = "app";
define('APP_ROOT', __DIR__);
\define('App\\Http\\DEBUG', true);

#[Attribute]
final class Request extends Base implements LoggerInterface, \Countable, Container
{
    use HasThings;
    public const string KIND = 'request';
    private static ?array $cache = [1, 2], $other;
    public function __construct(private int $promoted = 0) {}
    public function &handle(array $input = []): static { $f = function () {}; return $this; }
    public function class(): string { return self::class; }
}

interface Contract { public function run(); }
trait HasThings { protected $things; }
enum Suit: string implements Contract {
    case Hearts = 'H';
    case Spades = 'S';
    const Wild = self::Spades;
    public function run() { return match($this) { Suit::Hearts => 1, default => 2 }; }
}

function helper(): void {}
if (!function_exists('polyfill')) { function polyfill() {} }
$anonymous = new class extends Base { public function inner() {} };
echo Request::class;
"#;
        let found = names(src);
        let expected: Vec<(PhpSymbolKind, &str)> = vec![
            (Constant, "App\\Http\\VERSION"),
            (Constant, "App\\Http\\NAME"),
            (Constant, "APP_ROOT"),
            (Constant, "App\\Http\\DEBUG"),
            (Class, "App\\Http\\Request"),
            (ClassConstant, "App\\Http\\Request::KIND"),
            (Property, "App\\Http\\Request::$cache"),
            (Property, "App\\Http\\Request::$other"),
            (Method, "App\\Http\\Request::__construct"),
            (Method, "App\\Http\\Request::handle"),
            (Method, "App\\Http\\Request::class"),
            (Interface, "App\\Http\\Contract"),
            (Method, "App\\Http\\Contract::run"),
            (Trait, "App\\Http\\HasThings"),
            (Property, "App\\Http\\HasThings::$things"),
            (Enum, "App\\Http\\Suit"),
            (EnumCase, "App\\Http\\Suit::Hearts"),
            (EnumCase, "App\\Http\\Suit::Spades"),
            (ClassConstant, "App\\Http\\Suit::Wild"),
            (Method, "App\\Http\\Suit::run"),
            (Function, "App\\Http\\helper"),
            (Function, "App\\Http\\polyfill"),
        ];
        assert_eq!(
            found,
            expected
                .into_iter()
                .map(|(kind, name)| (kind, name.to_string()))
                .collect::<Vec<_>>()
        );
        let symbols = scan(src).symbols;
        let request = symbols.iter().find(|s| s.name == "Request").unwrap();
        assert_eq!(
            request.extends,
            ["Illuminate\\Foundation\\Http\\FormRequest"]
        );
        assert_eq!(
            request.implements,
            [
                "Psr\\Log\\LoggerInterface",
                "Countable",
                "Psr\\Container\\ContainerInterface"
            ]
        );
        assert_eq!(request.uses, ["App\\Http\\HasThings"]);
        assert_eq!(
            &src[request.body_end as usize - 1..request.body_end as usize],
            "}"
        );
        let handle = symbols.iter().find(|s| s.name == "handle").unwrap();
        assert!(src[handle.end as usize..handle.body_end as usize].ends_with("return $this; }"));
        let run = symbols
            .iter()
            .find(|s| s.fqn == "App\\Http\\Contract::run")
            .unwrap();
        assert_eq!(run.body_end, 0, "interface methods have no body");
        let suit = symbols.iter().find(|s| s.name == "Suit").unwrap();
        assert_eq!(suit.implements, ["App\\Http\\Contract"]);
        assert!(suit.extends.is_empty(), "the backing type is not a parent");
        assert_eq!(request.line, 11);
        assert_eq!(
            &src[request.start as usize..request.end as usize],
            "Request"
        );
    }

    #[test]
    fn braced_namespaces_and_global_code() {
        let src = "<?php\nnamespace A { class X {} }\nnamespace { function g() {} class Y {} }\n";
        assert_eq!(
            names(src),
            [
                (PhpSymbolKind::Class, "A\\X".to_string()),
                (PhpSymbolKind::Function, "g".to_string()),
                (PhpSymbolKind::Class, "Y".to_string()),
            ]
        );
        assert_eq!(scan(src).namespaces, ["A", ""]);
        // HTML templates and halted files.
        let src =
            "<html><?php class T { function a() { ?><b><?php } } __halt_compiler(); class Z {}";
        assert_eq!(names(src).len(), 2);
    }

    #[test]
    fn rustphp_stubs_availability_attributes_apply_to_the_next_declaration() {
        let src = &crate::php::stubs::expand_stub_names(
            r#"<?php
#[@AVAILABLE@(from: '8.0')]
function str_contains(string $haystack, string $needle): bool {}
#[@AVAILABLE@('5.3', '7.4')]
function each(array &$array) {}
class ArrayObject {
    #[@AVAILABLE@(to: '7.4')]
    public function method(#[@AVAILABLE@(from: '8.0')] $arg) {}
    public function plain() {}
}
"#,
        );
        let symbols = scan(src).symbols;
        let get = |name: &str| symbols.iter().find(|s| s.name == name).unwrap();
        assert_eq!(get("str_contains").available_from.as_deref(), Some("8.0"));
        assert_eq!(get("str_contains").available_to, None);
        assert_eq!(get("each").available_from.as_deref(), Some("5.3"));
        assert_eq!(get("each").available_to.as_deref(), Some("7.4"));
        assert_eq!(get("method").available_to.as_deref(), Some("7.4"));
        assert_eq!(get("method").available_from, None);
        assert_eq!(get("plain").available_to, None);
        assert_eq!(get("ArrayObject").available_from, None);
    }

    #[test]
    fn php_src_version_boundaries_merge_across_attribute_groups() {
        let src = r"<?php
#[\Since('8.1')]
#[\Until('8.4')]
#[\Deprecated]
function old_variant() {}
#[\Since('8.4')]
function new_variant() {}
function plain() {}
";
        let symbols = scan(src).symbols;
        let old = &symbols[0];
        assert_eq!(old.available_from.as_deref(), Some("8.1"));
        assert_eq!(old.removed.as_deref(), Some("8.4"));
        assert!(old.deprecated);
        assert_eq!(symbols[1].available_from.as_deref(), Some("8.4"));
        assert!(symbols[1].removed.is_none());
        assert!(symbols[2].available_from.is_none());
    }

    #[test]
    fn phpdoc_since_removed_and_deprecation_are_recorded() {
        let src = "<?php\n/**\n * Finds a substring.\n * @since 8.0\n */\n#[Pure]\nfunction str_contains() {}\n/** @removed 8.0\n * @deprecated 7.2 use foreach */\nfunction each() {}\n/** @since 1.2.3-beta of mylib */\nclass Lib {}\n#[Deprecated(reason: 'x')]\nfunction old() {}\n/** stale */\n$x = 1;\nfunction plain() {}\n";
        let symbols = scan(src).symbols;
        let get = |name: &str| symbols.iter().find(|s| s.name == name).unwrap();
        assert_eq!(get("str_contains").since.as_deref(), Some("8.0"));
        assert!(!get("str_contains").deprecated);
        assert_eq!(get("each").removed.as_deref(), Some("8.0"));
        assert!(get("each").deprecated);
        assert_eq!(get("Lib").since.as_deref(), Some("1.2.3-beta"));
        assert!(get("old").deprecated);
        assert!(get("plain").since.is_none() && !get("plain").deprecated);
    }

    #[test]
    fn names_at_an_offset_resolve_through_namespace_and_imports() {
        let src = "<?php\nnamespace App\\Http;\nuse Illuminate\\Http\\Request as Base;\nclass Request extends Base implements \\Countable, Contracts\\Shape {}\n";
        let at = |needle: &str| class_name_at(src, src.find(needle).unwrap() as u32 + 1);
        assert_eq!(at("Request extends").as_deref(), Some("App\\Http\\Request"));
        assert_eq!(
            at("Base implements").as_deref(),
            Some("Illuminate\\Http\\Request")
        );
        assert_eq!(at("Countable").as_deref(), Some("Countable"));
        assert_eq!(
            at("Contracts\\Shape").as_deref(),
            Some("App\\Http\\Contracts\\Shape")
        );
        assert_eq!(class_name_at(src, 2), None);
    }
}
