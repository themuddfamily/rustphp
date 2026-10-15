//! Shared scope language and captured-file policy. No enumeration or filesystem IO.
//! Syntax: https://www.rustphp.com/help/pycharm/scope-language-syntax-reference.html
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PredefinedScope {
    #[default]
    Project,
    Production,
    Tests,
    Open,
    Changed,
    Current,
    ScratchesConsoles,
    AllPlaces,
    RecentlyViewed,
    RecentlyChanged,
}
impl PredefinedScope {
    pub const ALL: &'static [Self] = &[
        Self::Project,
        Self::Production,
        Self::Tests,
        Self::Open,
        Self::Changed,
        Self::Current,
        Self::ScratchesConsoles,
        Self::AllPlaces,
        Self::RecentlyViewed,
        Self::RecentlyChanged,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Project => "Project Files",
            Self::Production => "Project Production Files",
            Self::Tests => "Project Test Files",
            Self::Open => "Open Files",
            Self::Changed => "Changed Files",
            Self::Current => "Current File",
            Self::ScratchesConsoles => "Scratches and Consoles",
            Self::AllPlaces => "All Places",
            Self::RecentlyViewed => "Recently Viewed Files",
            Self::RecentlyChanged => "Recently Changed Files",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScopeSelection {
    Predefined(PredefinedScope),
    Named(String),
    Custom(String),
}
impl Default for ScopeSelection {
    fn default() -> Self {
        Self::Predefined(PredefinedScope::Project)
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamedScope {
    pub name: String,
    pub pattern: String,
    pub color: Option<[u8; 3]>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScopeSettings {
    pub named: Vec<NamedScope>,
    pub todo: ScopeSelection,
    pub inspections: ScopeSelection,
    pub project_view: ScopeSelection,
    pub file_colors_enabled: bool,
}
impl Default for ScopeSettings {
    fn default() -> Self {
        Self {
            named: Vec::new(),
            todo: ScopeSelection::default(),
            inspections: ScopeSelection::default(),
            project_view: ScopeSelection::Predefined(PredefinedScope::AllPlaces),
            file_colors_enabled: false,
        }
    }
}
#[derive(Clone, Debug, Default)]
pub struct ScopeContext {
    pub root: PathBuf,
    /// Sorted authoritative ProjectScope/FileIndex catalogue, shared without copying.
    pub project_files: Arc<Vec<PathBuf>>,
    pub test_roots: Vec<PathBuf>,
    pub open_files: BTreeSet<PathBuf>,
    pub changed_files: BTreeSet<PathBuf>,
    pub current_file: Option<PathBuf>,
    pub recently_viewed: BTreeSet<PathBuf>,
    pub recently_changed: BTreeSet<PathBuf>,
    pub scratch_roots: Vec<PathBuf>,
    pub modules: BTreeMap<String, PathBuf>,
}
impl ScopeContext {
    pub fn is_project(&self, path: &Path) -> bool {
        self.project_files
            .binary_search_by(|entry| entry.as_path().cmp(path))
            .is_ok()
    }
    fn is_test(&self, path: &Path) -> bool {
        self.test_roots.iter().any(|root| path.starts_with(root))
            || (self.test_roots.is_empty()
                && (path
                    .components()
                    .any(|part| matches!(part.as_os_str().to_str(), Some("tests" | "test")))
                    || path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.starts_with("test_") || name.ends_with("_test.py")
                        })))
    }
    pub fn predefined(&self, scope: PredefinedScope, path: &Path) -> bool {
        match scope {
            PredefinedScope::Project => self.is_project(path),
            PredefinedScope::Production => self.is_project(path) && !self.is_test(path),
            PredefinedScope::Tests => self.is_project(path) && self.is_test(path),
            PredefinedScope::Open => self.open_files.contains(path),
            PredefinedScope::Changed => self.changed_files.contains(path),
            PredefinedScope::Current => self.current_file.as_deref() == Some(path),
            PredefinedScope::ScratchesConsoles => {
                self.scratch_roots.iter().any(|root| path.starts_with(root))
            }
            PredefinedScope::AllPlaces => true,
            PredefinedScope::RecentlyViewed => self.recently_viewed.contains(path),
            PredefinedScope::RecentlyChanged => self.recently_changed.contains(path),
        }
    }
}
#[derive(Clone, Debug)]
enum Expr {
    Pattern {
        pattern: String,
        module: Option<String>,
    },
    Predefined(PredefinedScope),
    Not(Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
}
#[derive(Clone, Debug)]
pub struct CompiledScope(Expr);
impl ScopeSettings {
    pub fn label(&self, selection: &ScopeSelection) -> String {
        match selection {
            ScopeSelection::Predefined(scope) => scope.label().into(),
            ScopeSelection::Named(name) => name.clone(),
            ScopeSelection::Custom(pattern) => format!("Custom: {pattern}"),
        }
    }
    pub fn compile(&self, selection: &ScopeSelection) -> Result<CompiledScope, String> {
        if self.named.len() > 128 {
            return Err("At most 128 named scopes are supported".into());
        }
        let mut names = BTreeSet::new();
        for scope in &self.named {
            if scope.name.trim().is_empty()
                || scope.name.len() > 128
                || !names.insert(scope.name.as_str())
                || PredefinedScope::ALL
                    .iter()
                    .any(|predefined| predefined.label() == scope.name)
            {
                return Err(
                    "Scope names must be unique and distinct from predefined scopes".into(),
                );
            }
        }
        let mut budget = 256;
        self.expand(selection, &mut Vec::new(), &mut budget)
            .map(CompiledScope)
    }
    fn expand(
        &self,
        selection: &ScopeSelection,
        chain: &mut Vec<String>,
        budget: &mut usize,
    ) -> Result<Expr, String> {
        match selection {
            ScopeSelection::Predefined(scope) => Ok(Expr::Predefined(*scope)),
            ScopeSelection::Named(name) => {
                if chain.len() >= 16 || chain.contains(name) {
                    return Err("Scope reference cycle/depth limit".into());
                }
                if let Some(scope) = PredefinedScope::ALL
                    .iter()
                    .find(|scope| scope.label() == name)
                {
                    return Ok(Expr::Predefined(*scope));
                }
                let named = self
                    .named
                    .iter()
                    .find(|scope| scope.name == *name)
                    .ok_or_else(|| format!("Unknown scope: {name}"))?;
                chain.push(name.clone());
                let result = self.parse(&named.pattern, chain, budget);
                chain.pop();
                result
            }
            ScopeSelection::Custom(pattern) => self.parse(pattern, chain, budget),
        }
    }
    fn parse(
        &self,
        pattern: &str,
        chain: &mut Vec<String>,
        budget: &mut usize,
    ) -> Result<Expr, String> {
        if pattern.trim().is_empty() || pattern.len() > 4096 {
            return Err("Scope pattern must contain 1–4096 bytes".into());
        }
        let mut parser = Parser {
            text: pattern,
            at: 0,
            settings: self,
            chain,
            budget,
        };
        let expr = parser.expression(0, 0)?;
        parser.space();
        if parser.at != pattern.len() {
            return Err("Unexpected scope syntax".into());
        }
        Ok(expr)
    }
    pub fn matches(
        &self,
        selection: &ScopeSelection,
        path: &Path,
        context: &ScopeContext,
    ) -> Result<bool, String> {
        Ok(self.compile(selection)?.matches(path, context))
    }
    pub fn filter_paths(
        &self,
        selection: &ScopeSelection,
        paths: &[PathBuf],
        context: &ScopeContext,
    ) -> Result<Vec<PathBuf>, String> {
        let scope = self.compile(selection)?;
        Ok(paths
            .iter()
            .filter(|path| scope.matches(path, context))
            .cloned()
            .collect())
    }
    /// Last matching named color wins, matching the editor's ordered scope list.
    pub fn color(&self, path: &Path, context: &ScopeContext) -> Option<[u8; 3]> {
        if !self.file_colors_enabled {
            return None;
        }
        self.named
            .iter()
            .rev()
            .filter_map(|scope| scope.color.map(|color| (scope, color)))
            .find_map(|(scope, color)| {
                self.compile(&ScopeSelection::Named(scope.name.clone()))
                    .ok()
                    .filter(|scope| scope.matches(path, context))
                    .map(|_| color)
            })
    }
}
struct Parser<'a, 'b> {
    text: &'a str,
    at: usize,
    settings: &'b ScopeSettings,
    chain: &'b mut Vec<String>,
    budget: &'b mut usize,
}
impl Parser<'_, '_> {
    fn space(&mut self) {
        while self
            .text
            .as_bytes()
            .get(self.at)
            .is_some_and(u8::is_ascii_whitespace)
        {
            self.at += 1;
        }
    }
    fn expression(&mut self, depth: usize, min: u8) -> Result<Expr, String> {
        self.space();
        if depth > 32 || *self.budget == 0 {
            return Err("Scope complexity limit".into());
        }
        *self.budget -= 1;
        let mut left = if self.text[self.at..].starts_with('!') {
            self.at += 1;
            Expr::Not(Box::new(self.expression(depth + 1, 3)?))
        } else if self.text[self.at..].starts_with('(') {
            self.at += 1;
            let inner = self.expression(depth + 1, 0)?;
            self.space();
            if !self.text[self.at..].starts_with(')') {
                return Err("Missing scope ')'".into());
            }
            self.at += 1;
            inner
        } else {
            self.atom()?
        };
        loop {
            self.space();
            let rest = &self.text[self.at..];
            let (op, precedence) = if rest.starts_with("&&") {
                (true, 2)
            } else if rest.starts_with("||") {
                (false, 1)
            } else {
                break;
            };
            if precedence < min {
                break;
            }
            self.at += 2;
            let right = self.expression(depth + 1, precedence + 1)?;
            left = if op {
                Expr::And(Box::new(left), Box::new(right))
            } else {
                Expr::Or(Box::new(left), Box::new(right))
            };
        }
        Ok(left)
    }
    fn atom(&mut self) -> Result<Expr, String> {
        let start = self.at;
        let mut quote = false;
        let mut escaped = false;
        for ch in self.text[self.at..].chars() {
            if !quote && matches!(ch, '!' | '&' | '|' | '(' | ')') {
                break;
            }
            self.at += ch.len_utf8();
            if escaped {
                escaped = false;
            } else if ch == '\\' && quote {
                escaped = true;
            } else if ch == '"' {
                quote = !quote;
            }
        }
        if quote {
            return Err("Unclosed quoted scope pattern".into());
        }
        let token = self.text[start..self.at].trim();
        if token.is_empty() {
            return Err("Missing scope operand".into());
        }
        if let Some(name) = token.strip_prefix('$') {
            let name = decode(name)?;
            return self
                .settings
                .expand(&ScopeSelection::Named(name), self.chain, self.budget);
        }
        let token = decode(token)?;
        let (module, pattern) = if let Some(rest) = token.strip_prefix("file[") {
            let end = rest.find("]:").ok_or("Expected file[module]:pattern")?;
            (Some(rest[..end].to_string()), rest[end + 2..].to_string())
        } else {
            (
                None,
                token.strip_prefix("file:").unwrap_or(&token).to_string(),
            )
        };
        if pattern.is_empty() || pattern.len() > 1024 || pattern.contains(':') {
            return Err("Invalid file scope pattern".into());
        }
        Ok(Expr::Pattern { pattern, module })
    }
}
fn decode(text: &str) -> Result<String, String> {
    if text.starts_with('"') {
        serde_json::from_str(text).map_err(|_| "Invalid quoted scope operand".into())
    } else {
        Ok(text.to_string())
    }
}
impl CompiledScope {
    /// Allows enumeration consumers to avoid loading libraries/scratches for
    /// project-only expressions; all actual membership still uses matches().
    pub fn includes_non_project(&self) -> bool {
        fn outside(expr: &Expr) -> bool {
            match expr {
                Expr::Predefined(
                    PredefinedScope::Project | PredefinedScope::Production | PredefinedScope::Tests,
                ) => false,
                Expr::And(a, b) => outside(a) && outside(b),
                Expr::Or(a, b) => outside(a) || outside(b),
                _ => true,
            }
        }
        outside(&self.0)
    }
    pub fn matches(&self, path: &Path, context: &ScopeContext) -> bool {
        fn eval(expr: &Expr, path: &Path, context: &ScopeContext) -> bool {
            match expr {
                Expr::Predefined(scope) => context.predefined(*scope, path),
                Expr::Not(value) => !eval(value, path, context),
                Expr::And(a, b) => eval(a, path, context) && eval(b, path, context),
                Expr::Or(a, b) => eval(a, path, context) || eval(b, path, context),
                Expr::Pattern { pattern, module } => {
                    let root = match module {
                        Some(name) => match context.modules.get(name) {
                            Some(root) => root,
                            None => return false,
                        },
                        None => &context.root,
                    };
                    if module.is_some() && !path.starts_with(root) {
                        return false;
                    }
                    let relative = path
                        .strip_prefix(root)
                        .unwrap_or(path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    let value = if pattern.contains('/') {
                        relative.as_str()
                    } else {
                        path.file_name()
                            .and_then(|name| name.to_str())
                            .unwrap_or("")
                    };
                    glob(pattern, value)
                }
            }
        }
        eval(&self.0, path, context)
    }
}
fn glob(pattern: &str, value: &str) -> bool {
    if pattern.len() > 1024 || value.len() > 16384 {
        return false;
    }
    let mut pattern = pattern.replace("//", "/**/");
    if pattern.starts_with("*/") {
        pattern.insert(0, '*');
    }
    let p: Vec<_> = pattern.chars().collect();
    let v: Vec<_> = value.chars().collect();
    if p.len() * v.len() > 1_000_000 {
        return false;
    }
    let mut row = vec![false; v.len() + 1];
    row[0] = true;
    let mut i = 0;
    while i < p.len() {
        let mut next = vec![false; row.len()];
        if p[i] == '*' {
            let cross = p.get(i + 1) == Some(&'*');
            if cross {
                i += 1;
            }
            next[0] = row[0];
            if cross && p.get(i + 1) == Some(&'/') {
                let mut reached = row[0];
                for j in 1..row.len() {
                    next[j] = row[j] || (reached && v[j - 1] == '/');
                    reached |= row[j];
                }
                i += 1;
            } else {
                for j in 1..row.len() {
                    next[j] = row[j] || (next[j - 1] && (cross || v[j - 1] != '/'));
                }
            }
        } else {
            for j in 1..row.len() {
                next[j] = row[j - 1] && (p[i] == v[j - 1] || (p[i] == '?' && v[j - 1] != '/'));
            }
        }
        row = next;
        i += 1;
    }
    row[v.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context() -> ScopeContext {
        let mut files = vec![
            PathBuf::from("/p/src/pkg/a.py"),
            PathBuf::from("/p/src/pkg/sub/b.py"),
            PathBuf::from("/p/src/pkg/test_bad.py"),
            PathBuf::from("/p/tests/test_a.py"),
            PathBuf::from("/p/readme.md"),
        ];
        files.sort();
        ScopeContext {
            root: "/p".into(),
            project_files: Arc::new(files),
            test_roots: vec!["/p/tests".into()],
            open_files: BTreeSet::from(["/p/src/pkg/a.py".into()]),
            changed_files: BTreeSet::from(["/p/src/pkg/sub/b.py".into()]),
            current_file: Some("/p/src/pkg/a.py".into()),
            recently_viewed: BTreeSet::from(["/p/readme.md".into()]),
            recently_changed: BTreeSet::from(["/p/src/pkg/sub/b.py".into()]),
            scratch_roots: vec!["/scratch".into()],
            modules: BTreeMap::from([("p".into(), "/p".into())]),
        }
    }
    #[test]
    fn actual_scope_example_has_recursive_directory_exclusion_and_boolean_precedence() {
        let settings = ScopeSettings::default();
        let context = context();
        let scope = settings
            .compile(&ScopeSelection::Custom(
                "file:src/*//*.py&&!file:*/test*".into(),
            ))
            .unwrap();
        for path in ["/p/src/pkg/a.py", "/p/src/pkg/sub/b.py"] {
            assert!(scope.matches(Path::new(path), &context));
        }
        for path in [
            "/p/src/pkg/test_bad.py",
            "/p/tests/test_a.py",
            "/p/readme.md",
        ] {
            assert!(!scope.matches(Path::new(path), &context));
        }
        let shallow = settings
            .compile(&ScopeSelection::Custom("file:src/pkg/*".into()))
            .unwrap();
        assert!(shallow.matches(Path::new("/p/src/pkg/a.py"), &context));
        assert!(!shallow.matches(Path::new("/p/src/pkg/sub/b.py"), &context));
        let union = settings
            .compile(&ScopeSelection::Custom(
                "(file:*.md||file:*.py)&&!file:*bad*".into(),
            ))
            .unwrap();
        assert!(union.matches(Path::new("/p/readme.md"), &context));
        assert!(!union.matches(Path::new("/p/src/pkg/test_bad.py"), &context));
    }
    #[test]
    fn named_references_cycles_quoted_paths_module_identity_and_complexity_are_guarded() {
        let mut settings = ScopeSettings::default();
        let context = context();
        settings.named.push(NamedScope {
            name: "Python source".into(),
            pattern: "file:src//*.py".into(),
            color: None,
        });
        let selected = ScopeSelection::Custom("$\"Python source\"&&!file:*bad*".into());
        assert!(
            settings
                .matches(&selected, Path::new("/p/src/pkg/a.py"), &context)
                .unwrap()
        );
        let module = settings
            .compile(&ScopeSelection::Custom("file[p]:src//*".into()))
            .unwrap();
        assert!(module.matches(Path::new("/p/src/pkg/a.py"), &context));
        assert!(!module.matches(Path::new("/other/src/pkg/a.py"), &context));
        settings.named.push(NamedScope {
            name: "cycle".into(),
            pattern: "$cycle".into(),
            color: None,
        });
        assert!(
            settings
                .compile(&ScopeSelection::Named("cycle".into()))
                .is_err()
        );
        for invalid in [
            "",
            "file:src//*&&",
            "(file:*.py",
            "$missing",
            "file[broken:*.py",
        ] {
            assert!(
                settings
                    .compile(&ScopeSelection::Custom(invalid.into()))
                    .is_err(),
                "{invalid}"
            );
        }
        assert!(
            settings
                .compile(&ScopeSelection::Custom(format!(
                    "{}file:*.py{}",
                    "(".repeat(40),
                    ")".repeat(40)
                )))
                .is_err()
        );
    }
    #[test]
    fn all_predefined_scopes_use_captured_authority_and_ordered_file_colors_roundtrip() {
        let mut settings = ScopeSettings::default();
        let context = context();
        for (scope, path) in [
            (PredefinedScope::Project, "/p/readme.md"),
            (PredefinedScope::Production, "/p/src/pkg/a.py"),
            (PredefinedScope::Tests, "/p/tests/test_a.py"),
            (PredefinedScope::Open, "/p/src/pkg/a.py"),
            (PredefinedScope::Changed, "/p/src/pkg/sub/b.py"),
            (PredefinedScope::Current, "/p/src/pkg/a.py"),
            (PredefinedScope::ScratchesConsoles, "/scratch/session.py"),
            (PredefinedScope::AllPlaces, "/library/third_party.py"),
            (PredefinedScope::RecentlyViewed, "/p/readme.md"),
            (PredefinedScope::RecentlyChanged, "/p/src/pkg/sub/b.py"),
        ] {
            assert!(context.predefined(scope, Path::new(path)), "{scope:?}");
        }
        assert!(!context.predefined(PredefinedScope::Project, Path::new("/p/ignored.py")));
        assert!(!context.predefined(PredefinedScope::Production, Path::new("/p/tests/test_a.py")));
        settings.file_colors_enabled = true;
        settings.named = vec![
            NamedScope {
                name: "All python".into(),
                pattern: "file:*.py".into(),
                color: Some([1, 2, 3]),
            },
            NamedScope {
                name: "Source".into(),
                pattern: "file:src//*".into(),
                color: Some([4, 5, 6]),
            },
        ];
        assert_eq!(
            settings.color(Path::new("/p/src/pkg/a.py"), &context),
            Some([4, 5, 6])
        );
        assert_eq!(
            settings.color(Path::new("/p/tests/test_a.py"), &context),
            Some([1, 2, 3])
        );
        let encoded = serde_json::to_string(&settings).unwrap();
        assert_eq!(
            serde_json::from_str::<ScopeSettings>(&encoded).unwrap(),
            settings
        );
        assert!(
            !settings
                .compile(&ScopeSelection::Predefined(PredefinedScope::Project))
                .unwrap()
                .includes_non_project()
        );
    }
}
