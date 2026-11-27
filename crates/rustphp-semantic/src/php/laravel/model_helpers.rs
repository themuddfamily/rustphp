//! Inert, admitted IDE Helper model documentation. Generated duplicate classes
//! are metadata counterparts, never replacements for physical Eloquent models.
use super::LaravelSettings;
use crate::php::{
    db::{PhpDb, SymbolScope},
    model::{ClassInfo, ClassKind},
    phpdoc::TemplateDeclaration,
};
use rustphp_core::vfs::PlainCanonicalize as _;
use rustphp_syntax::php::{PhpNodeKind as N, PhpTokenKind as T};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
const HEADER: &str = "A helper file for your Eloquent Models";
const MAX_BYTES: usize = 2 * 1024 * 1024;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelHelperPolicy {
    pub root: PathBuf,
    pub admitted: bool,
    pub files: Vec<PathBuf>,
}
fn read_small(path: &Path, limit: u64) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(limit + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() as u64 <= limit).then_some(text)
}
impl ModelHelperPolicy {
    /// Capture policy once at a trusted entry boundary. All later eligibility and
    /// merging reads exclusively through PhpDb/PhpSource, including overlays.
    pub fn from_project(root: &Path, trusted: bool) -> Option<Self> {
        let settings_path = super::settings::settings_path(root);
        let settings = match read_small(&settings_path, 65536) {
            Some(text) => serde_json::from_str::<LaravelSettings>(&text).ok(),
            None if !settings_path.exists() => Some(LaravelSettings::default()),
            None => None,
        };
        let valid = settings.is_some();
        let settings = settings.unwrap_or_else(|| LaravelSettings {
            use_ide_helpers: false,
            ..Default::default()
        });
        let required = read_small(&root.join("composer.json"), 2 * 1024 * 1024)
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .is_some_and(|json| {
                ["require", "require-dev"].iter().any(|section| {
                    json.get(section)
                        .and_then(|v| v.get("laravel/framework"))
                        .is_some()
                })
            });
        let enabled = settings
            .enabled
            .unwrap_or(required || root.join("vendor/laravel/framework").is_dir());
        let mut files = Vec::new();
        let mut safe = true;
        if settings.model_helper_files.len() > 8 {
            safe = false
        }
        for value in settings.model_helper_files.iter().take(8) {
            let path = Path::new(value);
            if value.len() > 1024
                || path.as_os_str().is_empty()
                || path
                    .components()
                    .any(|c| !matches!(c, Component::Normal(_)))
            {
                safe = false;
                continue;
            }
            let path = root.join(path);
            if let (Ok(base), Ok(file)) = (root.canonicalize_plain(), path.canonicalize_plain()) {
                if !file.starts_with(base) {
                    safe = false;
                    continue;
                }
            }
            if !files.contains(&path) {
                files.push(path)
            }
        }
        Some(Self {
            root: root.into(),
            admitted: trusted && valid && safe && enabled && settings.use_ide_helpers,
            files,
        })
    }
    fn contains(&self, path: &Path) -> bool {
        self.files.iter().any(|p| p == path)
    }
}
/// The leading bytes the header may start in (the first 8192 offsets), cut
/// at a character boundary. This check runs on every class lookup under a
/// helper policy, so it is a substring search rather than a window scan.
fn header_prefix(text: &str) -> &str {
    let mut end = text.len().min(8192 + HEADER.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
/// Strong generated provenance from the official ModelsCommand output, not a
/// filename heuristic. Every CST node must be inert namespace/import/empty
/// class syntax; executable members or statements disqualify the whole file.
/// https://github.com/barryvdh/laravel-ide-helper/blob/master/src/Console/ModelsCommand.php
pub(crate) fn generated(db: &PhpDb, path: &Path) -> bool {
    let Some(text) = db.text(path) else {
        return false;
    };
    if text.len() > MAX_BYTES || !header_prefix(&text).contains(HEADER) {
        return false;
    }
    let Some(parse) = db.parse(path) else {
        return false;
    };
    let root = parse.syntax_node();
    if !root
        .descendants_with_tokens()
        .filter_map(|e| e.into_token())
        .any(|t| {
            t.kind().token() == Some(T::DocComment)
                && u32::from(t.text_range().start()) < 8192
                && t.text().contains(HEADER)
        })
    {
        return false;
    }
    if root.descendants().any(|n| {
        !matches!(
            n.kind().node(),
            Some(
                N::SourceFile
                    | N::NamespaceDecl
                    | N::UseDecl
                    | N::UseClause
                    | N::GroupUse
                    | N::UseClauseList
                    | N::UseAlias
                    | N::Name
                    | N::Identifier
                    | N::NameList
                    | N::ClassDecl
                    | N::ExtendsClause
                    | N::ImplementsClause
                    | N::ModifierList
                    | N::MemberList
                    | N::Block
            )
        )
    }) {
        return false;
    }
    let Some(model) = db.file_model(path) else {
        return false;
    };
    !model.classes.is_empty()
        && model.classes.len() <= 4096
        && model.functions.is_empty()
        && model.constants.is_empty()
        && model.classes.iter().all(|class| {
            class.kind == ClassKind::Class
                && class.parent.as_deref().is_some_and(|p| {
                    p.eq_ignore_ascii_case("Eloquent")
                        || p.eq_ignore_ascii_case(super::eloquent::MODEL)
                })
                && class.methods.iter().all(|m| m.magic)
                && class.properties.iter().all(|p| p.magic)
                && class.constants.is_empty()
                && class.traits.is_empty()
        })
}
fn native_model(db: &PhpDb, class: &ClassInfo) -> bool {
    if class.kind != ClassKind::Class {
        return false;
    }
    let mut current = class.clone();
    let mut seen = BTreeSet::new();
    for _ in 0..16 {
        if !seen.insert(current.fqn.to_ascii_lowercase()) {
            return false;
        }
        let Some(parent) = &current.parent else {
            return false;
        };
        if parent.eq_ignore_ascii_case(super::eloquent::MODEL) {
            return true;
        }
        let candidates: Vec<_> = db
            .physical_class_declarations(parent)
            .into_iter()
            .filter(|c| !generated(db, &c.location.path))
            .collect();
        if candidates.len() != 1 {
            return false;
        }
        current = (*candidates[0]).clone();
    }
    false
}
/// A single verified documentation class paired with one real native model.
/// More than one helper/real declaration is intentionally ordinary ambiguity.
pub(crate) fn pair(
    db: &PhpDb,
    fqn: &str,
    policy: &ModelHelperPolicy,
) -> Option<(Arc<ClassInfo>, Arc<ClassInfo>)> {
    if !policy.admitted || policy.files.len() > 8 {
        return None;
    }
    let mut metadata = Vec::new();
    for path in &policy.files {
        if generated(db, path) {
            if let Some(model) = db.file_model(path) {
                metadata.extend(
                    model
                        .classes
                        .iter()
                        .filter(|c| c.fqn.eq_ignore_ascii_case(fqn))
                        .cloned(),
                );
            }
        }
    }
    if metadata.len() != 1 {
        return None;
    }
    let mut candidates = db.physical_class_declarations(fqn);
    for path in &policy.files {
        if let Some(model) = db.file_model(path) {
            for class in &model.classes {
                if class.fqn.eq_ignore_ascii_case(fqn)
                    && !candidates.iter().any(|c| c.location == class.location)
                {
                    candidates.push(class.clone())
                }
            }
        }
    }
    let (mut real, mut helper) = (Vec::new(), Vec::new());
    for class in candidates {
        if generated(db, &class.location.path) {
            if policy.contains(&class.location.path) {
                helper.push(class)
            }
        } else {
            real.push(class)
        }
    }
    if real.len() != 1 || helper.len() != 1 {
        return None;
    }
    let real = real.pop()?;
    let helper = helper.pop()?;
    if !real.location.path.starts_with(&policy.root)
        || policy.contains(&real.location.path)
        || matches!(
            db.source().origin(&real.location.path),
            Some(SymbolScope::Runtime | SymbolScope::Library)
        )
        || !native_model(db, &real)
    {
        return None;
    }
    Some((real, helper))
}
pub(crate) fn merge(base: &ClassInfo, current: &ClassInfo, helper: &ClassInfo) -> ClassInfo {
    let mut out = current.clone();
    if !base.templates.is_empty()
        && !helper.templates.is_empty()
        && base.templates != helper.templates
    {
        return out;
    }
    for property in &helper.properties {
        if base.properties.iter().any(|p| p.name == property.name)
            || out
                .properties
                .iter()
                .any(|p| p.name == property.name && !p.magic)
        {
            continue;
        }
        out.properties.retain(|p| p.name != property.name);
        out.properties.push(property.clone());
    }
    for method in &helper.methods {
        if base
            .methods
            .iter()
            .any(|m| m.name.eq_ignore_ascii_case(&method.name))
            || out
                .methods
                .iter()
                .any(|m| m.name.eq_ignore_ascii_case(&method.name) && !m.magic)
        {
            continue;
        }
        out.methods
            .retain(|m| !m.name.eq_ignore_ascii_case(&method.name));
        out.methods.push(method.clone());
    }
    if base.templates.is_empty() {
        out.templates = helper.templates.clone();
    }
    for (parent, args) in &helper.supertype_args {
        let native = base
            .parent
            .iter()
            .chain(base.interfaces.iter())
            .chain(base.traits.iter())
            .any(|p| p.eq_ignore_ascii_case(parent));
        if native
            && !out
                .supertype_args
                .iter()
                .any(|(p, _)| p.eq_ignore_ascii_case(parent))
        {
            out.supertype_args.push((parent.clone(), args.clone()));
        }
    }
    for mixin in &helper.mixins {
        if !out.mixins.contains(mixin) {
            out.mixins.push(mixin.clone())
        }
    }
    out
}
pub(crate) fn templates(db: &PhpDb, helper: &ClassInfo) -> Vec<TemplateDeclaration> {
    db.file_model(&helper.location.path)
        .and_then(|m| m.class_template_declarations.get(&helper.location).cloned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::{
        db::{MemorySource, PhpExtension},
        MemberKind, PhpType,
    };
    const ROOT: &str = "/model-helper";
    const MODEL: &str = "/model-helper/app/User.php";
    const HELPER: &str = "/model-helper/_ide_helper_models.php";
    const REAL: &str = r"<?php namespace App; class User extends \Illuminate\Database\Eloquent\Model { public int $native; public function physical():string{return 'ok';}}";
    fn helper(doc: &str) -> String {
        format!("<?php /** {HEADER} */ namespace App {{ /** {doc} */ class User extends \\Eloquent {{}} }}")
    }
    fn policy(admitted: bool) -> ModelHelperPolicy {
        ModelHelperPolicy {
            root: ROOT.into(),
            admitted,
            files: vec![HELPER.into()],
        }
    }
    fn setup(doc: &str) -> (Arc<MemorySource>, PhpDb) {
        let source = Arc::new(MemorySource::new());
        source.insert(HELPER, &helper(doc));
        source.insert(MODEL, REAL);
        let db = PhpDb::new(source.clone());
        db.set_model_helper_policy(Some(policy(true)));
        (source, db)
    }
    #[test]
    fn generated_duplicate_metadata_merges_without_changing_native_identity_or_source() {
        let(_,db)=setup("@property string $email\n * @method static \\App\\User findGenerated(int $id)\n * @property string $native\n * @method int physical()");
        let physical = db.declared_class("App\\User").unwrap();
        assert_eq!(physical.location.path, Path::new(MODEL));
        assert!(!physical.properties.iter().any(|p| p.name == "email"));
        let class = db.class("App\\User").unwrap();
        assert_eq!(class.location, physical.location);
        assert_eq!(class.parent, physical.parent);
        assert_eq!(
            class
                .properties
                .iter()
                .find(|p| p.name == "native")
                .unwrap()
                .ty,
            PhpType::Int
        );
        let email = db
            .member(&class.self_type(), MemberKind::Property, "email")
            .unwrap();
        assert!(email.magic);
        assert_eq!(email.ty, PhpType::String);
        assert_eq!(email.location.path, Path::new(HELPER));
        let method = db
            .member(&class.self_type(), MemberKind::Method, "physical")
            .unwrap();
        assert!(!method.magic);
        assert_eq!(method.location.path, Path::new(MODEL));
        assert_eq!(method.ty, PhpType::String);
        assert_eq!(
            db.class_declaration_files("App\\User"),
            [PathBuf::from(MODEL)]
        );
        assert!(db.is_model_helper_declaration("App\\User", Path::new(HELPER)));
        assert!(!db.is_model_helper_declaration("App\\User", Path::new(MODEL)));
        assert!(db
            .source()
            .read(Path::new(MODEL))
            .unwrap()
            .contains("public int $native"));
    }
    #[test]
    fn disabled_untrusted_unconfigured_and_non_model_pairs_never_become_overlay_metadata() {
        for admitted in [false, true] {
            let (source, db) = setup("@property string $generated");
            let mut p = policy(admitted);
            if admitted {
                p.files = vec![]
            }
            db.set_model_helper_policy(Some(p));
            assert_eq!(
                db.declared_class("App\\User").unwrap().location.path,
                Path::new(MODEL)
            );
            assert!(!db
                .class("App\\User")
                .unwrap()
                .properties
                .iter()
                .any(|p| p.name == "generated"));
            assert_eq!(db.class_declaration_files("App\\User").len(), 2);
            assert!(!db.is_model_helper_declaration("App\\User", Path::new(HELPER)));
            source.insert(MODEL, "<?php namespace App;class User{}");
            assert!(!db.is_model_helper_declaration("App\\User", Path::new(HELPER)));
        }
    }
    #[test]
    fn invalid_generated_shape_and_ordinary_duplicate_declarations_are_not_suppressed() {
        for body in ["public $x;", "public function run(){}", "use SomeTrait;"] {
            let (source, db) = setup("@property string $generated");
            source.insert(
                HELPER,
                &helper("@property string $generated")
                    .replace("\\Eloquent {}", &format!("\\Eloquent {{{body}}}")),
            );
            assert!(!generated(&db, Path::new(HELPER)));
            assert_eq!(db.class_declaration_files("App\\User").len(), 2);
            assert!(!db.is_model_helper_declaration("App\\User", Path::new(HELPER)));
        }
        let (source, db) = setup("@property string $generated");
        source.insert("/model-helper/app/Other.php", REAL);
        assert_eq!(db.class_declaration_files("App\\User").len(), 3);
        assert!(!db.is_model_helper_declaration("App\\User", Path::new(HELPER)));
    }
    #[test]
    fn helper_and_real_overlays_invalidate_members_and_eligibility_without_rebuilding_db() {
        let (_, db) = setup("@property string $first");
        assert!(db
            .class("App\\User")
            .unwrap()
            .properties
            .iter()
            .any(|p| p.name == "first"));
        db.set_overlay(HELPER, &helper("@property int $second"));
        let class = db.class("App\\User").unwrap();
        assert!(!class.properties.iter().any(|p| p.name == "first"));
        assert_eq!(
            class
                .properties
                .iter()
                .find(|p| p.name == "second")
                .unwrap()
                .ty,
            PhpType::Int
        );
        db.set_overlay(MODEL, "<?php namespace App;class User{}");
        assert!(!db.is_model_helper_declaration("App\\User", Path::new(HELPER)));
        assert!(!db
            .class("App\\User")
            .unwrap()
            .properties
            .iter()
            .any(|p| p.name == "second"));
        db.remove_overlay(Path::new(MODEL));
        assert!(db.is_model_helper_declaration("App\\User", Path::new(HELPER)));
    }
    #[test]
    fn standalone_generated_models_do_not_become_runtime_declarations() {
        let source = Arc::new(MemorySource::new());
        source.insert(HELPER, &helper("@property string $first"));
        let db = PhpDb::new(source);
        db.set_model_helper_policy(Some(policy(true)));
        assert!(db.declared_class("App\\User").is_none());
        assert_eq!(
            db.class_declaration_files("App\\User"),
            [PathBuf::from(HELPER)]
        );
    }
    #[test]
    fn generic_metadata_keeps_native_template_contract_and_parent_unchanged() {
        let (_, db) =
            setup("@template T\n * @property T $value\n * @extends \\UnrelatedParent<string>");
        let class = db.class("App\\User").unwrap();
        assert_eq!(class.templates.len(), 1);
        assert_eq!(class.templates[0].0, "T");
        assert_eq!(db.class_template_declarations("App\\User").len(), 1);
        assert!(!class
            .supertype_args
            .iter()
            .any(|(p, _)| p == "UnrelatedParent"));
        assert_eq!(class.parent.as_deref(), Some(super::super::eloquent::MODEL));
        db.set_overlay(MODEL,"<?php namespace App;/** @template Native */class User extends \\Illuminate\\Database\\Eloquent\\Model{}");
        let class = db.class("App\\User").unwrap();
        assert_eq!(class.templates[0].0, "Native");
        assert!(!class.properties.iter().any(|p| p.name == "value"));
    }
    struct Synthetic;
    impl PhpExtension for Synthetic {
        fn augment_class(&self, _: &PhpDb, class: &ClassInfo) -> Option<ClassInfo> {
            Some(class.clone())
        }
    }
    #[test]
    fn helper_refresh_is_not_hidden_by_framework_augmented_class_cache() {
        let (_, db) = setup("@property string $first");
        db.add_extension(Arc::new(Synthetic));
        assert!(db
            .class("App\\User")
            .unwrap()
            .properties
            .iter()
            .any(|p| p.name == "first"));
        db.set_overlay(HELPER, &helper("@property string $second"));
        assert!(db
            .class("App\\User")
            .unwrap()
            .properties
            .iter()
            .any(|p| p.name == "second"));
        db.set_model_helper_policy(Some(policy(false)));
        assert!(!db
            .class("App\\User")
            .unwrap()
            .properties
            .iter()
            .any(|p| p.name == "second"));
    }
    #[test]
    fn project_policy_is_bounded_fail_closed_and_captures_configured_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = LaravelSettings {
            enabled: Some(true),
            ..Default::default()
        };
        settings.save(dir.path()).unwrap();
        assert!(
            ModelHelperPolicy::from_project(dir.path(), true)
                .unwrap()
                .admitted
        );
        assert!(
            !ModelHelperPolicy::from_project(dir.path(), false)
                .unwrap()
                .admitted
        );
        settings.model_helper_files = vec!["generated/models.php".into()];
        settings.save(dir.path()).unwrap();
        assert_eq!(
            ModelHelperPolicy::from_project(dir.path(), true)
                .unwrap()
                .files,
            [dir.path().join("generated/models.php")]
        );
        settings.model_helper_files.push("../outside.php".into());
        settings.save(dir.path()).unwrap();
        assert!(
            !ModelHelperPolicy::from_project(dir.path(), true)
                .unwrap()
                .admitted
        );
        std::fs::write(
            super::super::settings::settings_path(dir.path()),
            "{invalid",
        )
        .unwrap();
        assert!(
            !ModelHelperPolicy::from_project(dir.path(), true)
                .unwrap()
                .admitted
        );
    }
}
