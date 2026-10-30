//! Isolated native PHP view of a Blade document. Every query uses a private
//! database: project sources, editor overlays and extensions are copied in;
//! projection text never enters the shared host/index database.
use super::{
    completion::{self, CompletionOptions, PhpCompletion},
    db::{PhpExtension, PhpSource},
    docs,
    model::Location,
    query, signature, PhpDb, PhpType, Resolved,
};
use rustphp_core::{CancellationToken, TextRange, TextSize};
use rustphp_syntax::blade::php::Projection;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub struct Session {
    pub db: PhpDb,
    pub path: PathBuf,
    pub projection: Projection,
}
impl Session {
    pub fn new(
        source: Arc<dyn PhpSource>,
        path: &Path,
        text: &str,
        overlays: &[(PathBuf, String)],
        extensions: Vec<Arc<dyn PhpExtension>>,
        cancellation: Option<&CancellationToken>,
    ) -> Option<Self> {
        Self::with_directives(source, path, text, overlays, extensions, &[], cancellation)
    }
    pub fn with_directives(
        source: Arc<dyn PhpSource>,
        path: &Path,
        text: &str,
        overlays: &[(PathBuf, String)],
        extensions: Vec<Arc<dyn PhpExtension>>,
        custom: &[rustphp_syntax::blade::CustomDirective],
        cancellation: Option<&CancellationToken>,
    ) -> Option<Self> {
        let projection = rustphp_syntax::blade::php::project_with(text, custom, cancellation)?;
        let db = PhpDb::new(source);
        for (path, text) in overlays {
            db.set_overlay(path, text);
        }
        for extension in extensions {
            db.add_extension(extension);
        }
        db.set_overlay(path, &projection.text);
        Some(Self {
            db,
            path: path.into(),
            projection,
        })
    }
    /// Supply proven renderer variables in this request's private projection.
    /// Source mappings remain copied host bytes only; these are not definitions
    /// for Rename/refactoring. Providers keep backing declaration locations.
    pub fn seed_context(&mut self, bindings: &[(String, PhpType)]) {
        let mut php = String::new();
        for (name, ty) in bindings.iter().take(512) {
            if name.is_empty()
                || !name.bytes().enumerate().all(|(i, b)| {
                    b == b'_' || b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit()
                })
            {
                continue;
            }
            let ty = ty.to_string();
            if ty.contains("*/") || ty.contains(['\n', '\r']) {
                continue;
            }
            php.push_str(&format!("/** @var {ty} ${name} */ ${name};\n"));
        }
        if self.projection.prepend_context(&php) {
            self.db.set_overlay(&self.path, &self.projection.text);
        }
    }
    pub fn offset(&self, host: TextSize) -> Option<TextSize> {
        self.projection.host_to_php(host)
    }
    pub fn location(&self, mut location: Location) -> Option<Location> {
        if location.path == self.path {
            location.range = self.projection.host_range(location.range)?;
        }
        (!location.path.as_os_str().is_empty()).then_some(location)
    }
    pub fn completion(&self, host: TextSize, options: &CompletionOptions) -> Option<PhpCompletion> {
        let php = self.offset(host)?;
        let mut options = options.clone();
        // Auto-import cannot insert a PHP `use` into Blade markup. The native
        // engine's FQN insertion path preserves legitimate names without it.
        options.import_in_file = false;
        options.import_in_namespace = false;
        let mut result = completion::complete(
            &self.db,
            &self.path,
            &self.projection.text,
            usize::from(php),
            &options,
        );
        let replacement = self
            .projection
            .host_range(TextRange::new(result.prefix_start, php))?;
        result.prefix_start = replacement.start();
        if result.imports.iter().any(Option::is_some) {
            let mut items = Vec::new();
            let mut imports = Vec::new();
            for (item, import) in result.items.into_iter().zip(result.imports) {
                if import.is_none() {
                    items.push(item);
                    imports.push(None);
                }
            }
            result.items = items;
            result.imports = imports;
        }
        Some(result)
    }
    pub fn documentation(&self, host: TextSize) -> Option<docs::PhpDocumentation> {
        docs::documentation(&self.db, &self.path, self.offset(host)?)
    }
    pub fn signature(&self, host: TextSize) -> Option<(TextSize, crate::features::SignatureHelp)> {
        let php = self.offset(host)?;
        let help = signature::signature_help(&self.db, &self.path, php)?;
        let parsed = self.db.parse(&self.path)?;
        let (call, _, _) = signature::call_at(&parsed.syntax_node(), php)?;
        // The outer generated echo/array/predicate has no callable help.
        let at = self.projection.php_to_host(call.text_range().start())?;
        Some((at, help))
    }
    pub fn type_at(&self, host: TextSize) -> Option<PhpType> {
        query::type_at(&self.db, &self.path, self.offset(host)?)
    }
    pub fn resolve(&self, host: TextSize) -> Option<Resolved> {
        query::resolve_at(&self.db, &self.path, self.offset(host)?)
    }
    pub fn token_start(&self, host: TextSize) -> Option<TextSize> {
        let parse = self.db.parse(&self.path)?;
        let token = rustphp_syntax::php::query::significant_token_at(
            &parse.syntax_node(),
            self.offset(host)?,
        )?;
        self.projection
            .host_range(token.text_range())
            .map(|range| range.start())
    }
    /// All edits in a fix must fit copied segments. One generated edit makes
    /// the whole fix unavailable; a partial fix could change its meaning.
    pub fn edits(&self, edits: &[(TextRange, String)]) -> Option<Vec<(TextRange, String)>> {
        edits
            .iter()
            .map(|(range, text)| Some((self.projection.host_range(*range)?, text.clone())))
            .collect()
    }
}

#[cfg(test)]
#[path = "blade_tests.rs"]
mod tests;
