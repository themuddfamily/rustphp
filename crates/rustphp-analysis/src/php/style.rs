//! Code style (roadmap "Code style (P4)"): PSR naming conventions (opt-in),
//! `array()` → `[]`, missing `declare(strict_types=1)` (opt-in), stray
//! semicolons, a closing `?>` at the end of a pure PHP file, Yoda
//! conditions (opt-in), several class-likes in one file, and PSR-4 file
//! name / namespace vs directory mismatches against `composer.json`.

use rustphp_core::{TextRange, TextSize};
use rustphp_syntax::php::ast::{self, ClassLike, Expr, PhpAstNode};
use rustphp_syntax::php::{PhpSyntaxNode, PhpTokenKind as T};

use super::registry::*;
use super::smells::trimmed;
use super::{kind, name_text, Cx, N};
use crate::inspections::QuickFix;

fn studly(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_alphanumeric())
}

fn camel(name: &str) -> bool {
    name.starts_with("__")
        || (name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && name.chars().all(|c| c.is_ascii_alphanumeric()))
}

fn upper(name: &str) -> bool {
    name.chars().next().is_some_and(|c| c.is_ascii_uppercase())
        && name
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

impl Cx<'_> {
    pub(super) fn style(&mut self, node: &PhpSyntaxNode) {
        match kind(node) {
            Some(N::ClassDecl | N::InterfaceDecl | N::TraitDecl | N::EnumDecl) => {
                if let Some(name) = ClassLike::cast(node.clone()).and_then(|c| c.name()) {
                    let text = name.name();
                    if !studly(&text) {
                        self.problem(
                            NAMING_CONVENTION,
                            name.syntax().text_range(),
                            format!("Class name '{text}' should be in StudlyCaps (PSR-1)"),
                        );
                    }
                }
            }
            Some(N::MethodDecl) => {
                if let Some(name) = ast::MethodDecl::cast(node.clone()).and_then(|m| m.name()) {
                    let text = name.name();
                    let test = text.starts_with("test_") || text.starts_with("it_");
                    if !camel(&text) && !test {
                        self.problem(
                            NAMING_CONVENTION,
                            name.syntax().text_range(),
                            format!("Method name '{text}' should be in camelCase (PSR-1)"),
                        );
                    }
                }
            }
            Some(N::ClassConstDecl) => {
                for item in ast::ClassConstDecl::cast(node.clone())
                    .map(|c| c.items().collect::<Vec<_>>())
                    .unwrap_or_default()
                {
                    if let Some(name) = item.name() {
                        let text = name.name();
                        if !upper(&text) {
                            self.problem(
                                NAMING_CONVENTION,
                                name.syntax().text_range(),
                                format!("Constant name '{text}' should be in UPPER_CASE (PSR-1)"),
                            );
                        }
                    }
                }
            }
            Some(N::ArrayExpr) => self.long_array(node),
            Some(N::EmptyStmt) => self.stray_semicolon(node),
            Some(N::BinaryExpr) => self.yoda(node),
            _ => {}
        }
    }

    fn long_array(&mut self, node: &PhpSyntaxNode) {
        let tokens: Vec<_> = ast::significant_tokens(node).collect();
        let (Some(first), Some(open), Some(close)) = (tokens.first(), tokens.get(1), tokens.last())
        else {
            return;
        };
        if first.kind().token() != Some(T::Array)
            || open.kind().token() != Some(T::LParen)
            || close.kind().token() != Some(T::RParen)
        {
            return;
        }
        self.fix(
            LONG_ARRAY_SYNTAX,
            first.text_range(),
            "Traditional 'array()' syntax: use '[]'".into(),
            "Convert to short array syntax",
            vec![
                (
                    TextRange::new(first.text_range().start(), open.text_range().end()),
                    "[".into(),
                ),
                (close.text_range(), "]".into()),
            ],
        );
    }

    fn stray_semicolon(&mut self, node: &PhpSyntaxNode) {
        let Some(token) = super::first_token(node) else {
            return;
        };
        if token.kind().token() != Some(T::Semicolon) {
            return;
        }
        let in_list = node.parent().is_some_and(|p| {
            matches!(
                kind(&p),
                Some(N::Block | N::SourceFile | N::MemberList | N::AltBlock | N::CaseClause)
            )
        });
        if !in_list {
            return;
        }
        self.fix(
            UNNECESSARY_SEMICOLON,
            token.text_range(),
            "Unnecessary semicolon".into(),
            "Remove the semicolon",
            vec![(token.text_range(), String::new())],
        );
    }

    fn yoda(&mut self, node: &PhpSyntaxNode) {
        let Some(binary) = ast::BinaryExpr::cast(node.clone()) else {
            return;
        };
        let Some(op) = binary.op() else { return };
        if !matches!(
            op.kind().token(),
            Some(T::IsEqual | T::IsIdentical | T::IsNotEqual | T::IsNotIdentical)
        ) {
            return;
        }
        let (Some(lhs), Some(rhs)) = (binary.lhs(), binary.rhs()) else {
            return;
        };
        let constant = |e: &Expr| {
            matches!(
                e,
                Expr::Literal(_) | Expr::ConstFetch(_) | Expr::ClassConstFetch(_)
            )
        };
        if constant(&lhs) && !constant(&rhs) {
            let (_, l) = trimmed(lhs.syntax());
            let (_, r) = trimmed(rhs.syntax());
            self.fix(
                YODA_CONDITION,
                node.text_range(),
                "Yoda condition: put the constant on the right".into(),
                "Flip the comparison",
                vec![(node.text_range(), format!("{r} {} {l}", op.text()))],
            );
        }
    }

    /// Whole-file checks: `strict_types`, `?>` at the end, class-likes per
    /// file, PSR-4 names.
    pub(super) fn file_style(&mut self) {
        let tokens: Vec<_> = self
            .root
            .descendants_with_tokens()
            .filter_map(|e| e.into_token())
            .collect();
        let Some(open) = tokens
            .first()
            .filter(|t| t.kind().token() == Some(T::OpenTag))
        else {
            return;
        };
        let pure = !tokens
            .iter()
            .any(|t| t.kind().token() == Some(T::InlineHtml) && !t.text().trim().is_empty());
        // `declare(strict_types=1)`.
        if pure && !super::signature::strict_types(&self.root) {
            let at = open.text_range().end();
            let newline = if open.text().ends_with('\n') {
                ""
            } else {
                "\n"
            };
            self.fix(
                MISSING_STRICT_TYPES,
                open.text_range(),
                "Missing 'declare(strict_types=1);'".into(),
                "Add 'declare(strict_types=1);'",
                vec![(
                    TextRange::empty(at),
                    format!("{newline}\ndeclare(strict_types=1);\n"),
                )],
            );
        }
        // `?>` ending a pure PHP file.
        let significant: Vec<_> = tokens
            .iter()
            .filter(|t| {
                !t.kind().is_trivia()
                    && !(t.kind().token() == Some(T::InlineHtml) && t.text().trim().is_empty())
            })
            .collect();
        if let Some(close) = significant
            .last()
            .filter(|t| t.kind().token() == Some(T::CloseTag))
        {
            if pure {
                let range = TextRange::new(close.text_range().start(), TextSize::of(self.text));
                self.fix(
                    CLOSING_TAG,
                    close.text_range(),
                    "Closing tag '?>' at the end of a PHP-only file: trailing output may leak"
                        .into(),
                    "Remove the closing tag",
                    vec![(range, "\n".into())],
                );
            }
        }
        // Class-likes per file and PSR-4.
        let classes: Vec<ClassLike> = self
            .root
            .descendants()
            .filter_map(ClassLike::cast)
            .filter(|c| c.name().is_some())
            .collect();
        for extra in classes.iter().skip(1) {
            if let Some(name) = extra.name() {
                self.problem(
                    MULTIPLE_CLASSES_IN_FILE,
                    name.syntax().text_range(),
                    format!(
                        "'{}' is the second class-like in this file (PSR-1: one per file)",
                        name.name()
                    ),
                );
            }
        }
        if classes.len() == 1 {
            self.psr4(&classes[0]);
        }
    }

    fn psr4(&mut self, class: &ClassLike) {
        let mut roots: Vec<(String, std::path::PathBuf)> = self
            .options
            .composer
            .as_ref()
            .map(|facts| {
                facts
                    .psr4
                    .iter()
                    .map(|(p, d, _)| (p.clone(), d.clone()))
                    .collect()
            })
            .unwrap_or_default();
        roots.extend(self.options.root_prefixes.iter().cloned());
        let Some(name) = class.name() else { return };
        let path = self.path.to_path_buf();
        let Some((prefix, dir)) = roots
            .iter()
            .enumerate()
            .filter(|(_, (_, dir))| path.starts_with(dir))
            // The root marked in Project Structure comes after Composer and
            // overrides its prefix when both designate the same directory.
            .max_by_key(|(index, (_, dir))| (dir.components().count(), *index))
            .map(|(_, (p, d))| (p.clone(), d.clone()))
        else {
            return;
        };
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            return;
        };
        let class_name = name.name();
        if stem != class_name {
            let range = name.syntax().text_range();
            self.fix(
                PSR4_MISMATCH,
                range,
                format!("Class '{class_name}' must be declared in '{class_name}.php' (PSR-4), not '{stem}.php'"),
                &format!("Rename the class to '{stem}'"),
                vec![(range, stem.to_string())],
            );
            let target = path.with_file_name(format!("{class_name}.php"));
            let project = self
                .options
                .composer
                .as_ref()
                .map(|facts| facts.root.as_path());
            let vendor = self
                .options
                .composer
                .as_ref()
                .map(|facts| facts.vendor_dir.as_path());
            let writable = |path: &std::path::Path| {
                rustphp_semantic::php::create_guard::writable_target(
                    path,
                    project,
                    &self.options.root_prefixes,
                    vendor,
                ) && !rustphp_semantic::php::create_guard::symlink_in_owned_path(
                    path,
                    project,
                    &self.options.root_prefixes,
                )
            };
            if (project.is_some() || !self.options.root_prefixes.is_empty())
                && path.is_file()
                && !target.exists()
                && self.db.text(&target).is_none()
                && writable(&path)
                && writable(&target)
            {
                self.problems.last_mut().unwrap().fixes.push(QuickFix {
                    title: format!("{MOVE_PSR4_FILE_PREFIX}{class_name}.php"),
                    edits: Vec::new(),
                });
            }
        }
        let relative = path.parent().and_then(|p| p.strip_prefix(&dir).ok());
        let Some(relative) = relative else { return };
        let mut expected = prefix.trim_matches('\\').to_string();
        for part in relative.components() {
            let part = part.as_os_str().to_string_lossy();
            if !expected.is_empty() {
                expected.push('\\');
            }
            expected.push_str(&part);
        }
        let namespace = self.root.descendants().find_map(ast::NamespaceDecl::cast);
        let declared = namespace
            .as_ref()
            .and_then(|n| n.name())
            .map(|n| name_text(n.syntax()))
            .unwrap_or_default();
        if !declared.eq_ignore_ascii_case(&expected) {
            match namespace.and_then(|n| n.name()) {
                Some(n) => {
                    let range = n.syntax().text_range();
                    self.fix(
                        PSR4_MISMATCH,
                        range,
                        format!("Namespace '{declared}' does not match the directory: PSR-4 expects '{expected}'"),
                        &format!("Change the namespace to '{expected}'"),
                        vec![(range, expected.clone())],
                    );
                }
                None if !expected.is_empty() => {
                    self.problem(
                        PSR4_MISMATCH,
                        name.syntax().text_range(),
                        format!("The file declares no namespace: PSR-4 expects '{expected}'"),
                    );
                }
                None => {}
            }
        }
    }
}
