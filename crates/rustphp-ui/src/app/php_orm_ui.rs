//! Eloquent, Doctrine, the Laravel container/IDE-helper typing and PHP dev
//! environments in the IDE (roadmap "Eloquent", "Doctrine ORM", "Laravel
//! extras", "PHP dev environments"): the framework extensions of the PHP
//! semantic model, column / field name completion and navigation in ORM
//! calls, Laravel Tinker, and Sail as a Docker Compose interpreter.

use std::sync::Arc;

use rustphp_project::php::dev_environments::{self, DevEnvironment, DevEnvironmentKind};
use rustphp_semantic::php::doctrine::{self, Doctrine};
use rustphp_semantic::php::laravel::eloquent::Eloquent;
use rustphp_semantic::php::laravel::meta::LaravelMeta;
use rustphp_semantic::php::orm_context::{orm_context, OrmTarget};
use rustphp_semantic::php::PhpExtension;

use super::*;
use crate::i18n::tr_static;

/// The extensions built for a project root.
#[derive(Default)]
pub(super) struct OrmUi {
    root: Option<PathBuf>,
    dev_import: dev_interpreter_ui::State,
    pub(super) eloquent: Option<Arc<Eloquent>>,
    doctrine: Option<Arc<Doctrine>>,
    meta: Option<Arc<LaravelMeta>>,
    pest: Option<Arc<rustphp_semantic::php::pest::Pest>>,
    /// CakePHP / Yii / Laminas / CodeIgniter factory typing (§8.3).
    frameworks: Option<Arc<rustphp_semantic::php::cms::frameworks::FrameworkPlugins>>,
    pub(super) schema: php_eloquent_schema_ui::State,
}

/// Whether the project uses Doctrine ORM.
pub(super) fn uses_doctrine(root: &Path) -> bool {
    root.join("vendor/doctrine/orm").is_dir()
        || std::fs::read_to_string(root.join("composer.json")).is_ok_and(|t| {
            t.contains("\"doctrine/orm\"") || t.contains("\"doctrine/doctrine-bundle\"")
        })
}

impl IdeApp {
    /// The semantic-model extensions of the open project: Eloquent and the
    /// container typing for Laravel, Doctrine when installed, and fresh Symfony DI.
    pub(super) fn ensure_php_framework_extensions(&mut self) {
        let root = self.project_root();
        let laravel = self.laravel_project().is_some();
        if self.orm_ui.root.as_ref() != Some(&root) || self.orm_ui.eloquent.is_some() != laravel {
            let dev_import = std::mem::take(&mut self.orm_ui.dev_import);
            self.orm_ui = OrmUi {
                root: Some(root.clone()),
                dev_import,
                eloquent: laravel.then(|| Arc::new(Eloquent::new(&root))),
                doctrine: uses_doctrine(&root).then(|| Arc::new(Doctrine::new(&root))),
                meta: laravel.then(|| Arc::new(LaravelMeta::load(&root))),
                pest: Some(Arc::new(rustphp_semantic::php::pest::Pest::new(&root))),
                frameworks: rustphp_semantic::php::cms::frameworks::FrameworkPlugins::load(&root)
                    .map(Arc::new),
                schema: Default::default(),
            };
            self.php_native.reset();
            self.php_inspections.reset_framework_snapshot();
        }
    }

    pub(super) fn php_framework_extensions(&mut self) -> Vec<Arc<dyn PhpExtension>> {
        self.ensure_php_framework_extensions();
        self.sync_eloquent_cached_schema();
        let mut out: Vec<Arc<dyn PhpExtension>> = Vec::new();
        if let Some(e) = &self.orm_ui.eloquent {
            out.push(e.clone());
        }
        if let Some(d) = &self.orm_ui.doctrine {
            out.push(d.clone());
        }
        if let Some(m) = &self.orm_ui.meta {
            out.push(m.clone());
        }
        if let Some(pest) = &self.orm_ui.pest {
            out.push(pest.clone());
        }
        if let Some(container) = self.symfony_semantic_extension() {
            out.push(container);
        }
        if let Some(frameworks) = &self.orm_ui.frameworks {
            out.push(frameworks.clone());
        }
        if let Some(project) = self.drupal_project() {
            out.push(Arc::new(
                rustphp_semantic::php::cms::drupal_native::DrupalContext::new(project),
            ));
        }
        out
    }

    /// Forgets the extensions (settings or project changed); the next
    /// database picks up new ones.
    pub(super) fn reset_php_framework_extensions(&mut self) {
        self.orm_ui = OrmUi::default();
        self.php_native.reset();
        self.php_inspections.reset_framework_snapshot();
    }

    /// The ORM name string at `offset` of the active PHP editor.
    fn orm_context_at(
        &mut self,
        offset: usize,
    ) -> Option<rustphp_semantic::php::orm_context::OrmContext> {
        let i = self.php_native_tab()?;
        let path = self.tabs[i].state.path.clone()?;
        let text = self.tabs[i].state.doc.text();
        // ORM names live in single-quoted string literals: a lexical check
        // first keeps every other keystroke from re-parsing and re-modelling
        // the file on the UI thread.
        let (tokens, _) = rustphp_syntax::php::tokenize(&text);
        let in_string = tokens.iter().any(|token| {
            token.kind == rustphp_syntax::php::PhpTokenKind::ConstantEncapsedString
                && usize::from(token.range.start()) < offset
                && offset <= usize::from(token.range.end())
        });
        if !in_string {
            return None;
        }
        let db = self.php_db();
        db.set_overlay(path.clone(), &text);
        orm_context(
            &db,
            &path,
            offset,
            self.orm_ui.eloquent.as_deref(),
            self.orm_ui.doctrine.as_deref(),
        )
    }

    /// Column completion in `where('…')` / `orderBy('…')` (Eloquent) and
    /// field completion in `findBy(['…'])` / DQL `alias.…` (Doctrine).
    pub(super) fn open_orm_completion(&mut self, explicit: bool) -> bool {
        let Some(i) = self.active else { return false };
        if self.tabs[i].state.language != Language::Php {
            return false;
        }
        let caret = usize::from(self.tabs[i].state.primary().head());
        let Some(ctx) = self.orm_context_at(caret) else {
            return false;
        };
        let db = self.php_db();
        let lower = ctx.prefix.to_lowercase();
        let mut items: Vec<CompletionItem> = match &ctx.target {
            OrmTarget::EloquentColumn(model) => self
                .orm_ui
                .eloquent
                .as_ref()
                .map(|e| e.column_names(&db, model))
                .unwrap_or_default()
                .into_iter()
                .map(|c| CompletionItem {
                    label: c.name.as_str().into(),
                    insert: c.name.clone(),
                    detail: format!("{}{}", if c.nullable { "?" } else { "" }, c.ty),
                    kind: CompletionKind::Property,
                    caret_offset: None,
                    priority: 0,
                })
                .collect(),
            OrmTarget::DoctrineEntity => self
                .orm_ui
                .doctrine
                .as_ref()
                .map(|d| d.entity_names(&db, &ctx.prefix))
                .unwrap_or_default()
                .into_iter()
                .map(|name| CompletionItem {
                    label: name.as_str().into(),
                    insert: name.replace('\\', "\\\\"),
                    detail: tr_static("Doctrine entity").into(),
                    kind: CompletionKind::Class,
                    caret_offset: None,
                    priority: 0,
                })
                .collect(),
            OrmTarget::DoctrineField(entity) => self
                .orm_ui
                .doctrine
                .as_ref()
                .and_then(|d| d.entity(&db, entity))
                .map(|e| {
                    e.fields
                        .iter()
                        .map(|f| (f.name.clone(), f.column_type.clone()))
                        .chain(e.associations.iter().map(|a| {
                            (
                                a.name.clone(),
                                format!(
                                    "{} {}",
                                    a.kind,
                                    a.target
                                        .as_deref()
                                        .map(|t| t.rsplit('\\').next().unwrap_or(t))
                                        .unwrap_or("")
                                ),
                            )
                        }))
                        .map(|(name, detail)| CompletionItem {
                            label: name.as_str().into(),
                            insert: name,
                            detail,
                            kind: CompletionKind::Property,
                            caret_offset: None,
                            priority: 0,
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        items.retain(|it| {
            it.insert
                .replace("\\\\", "\\")
                .to_lowercase()
                .contains(&lower)
        });
        items.sort_by_key(|it| {
            !it.insert
                .replace("\\\\", "\\")
                .to_lowercase()
                .starts_with(&lower)
        });
        if items.is_empty() {
            return explicit;
        }
        let tab = &self.tabs[i];
        self.completion = CompletionPopup {
            visible: true,
            imports: vec![None; items.len()],
            items,
            selected: if self.settings.completion.preselect_first {
                0
            } else {
                usize::MAX
            },
            prefix_start: ctx.range.start(),
            doc_version: tab.state.doc.version(),
            caret: tab.state.primary().head(),
            rect: None,
            explicit,
        };
        self.completion_ui.paths = true;
        self.import_completion = None;
        self.completion_ui.due = None;
        true
    }

    /// Ctrl+Click on a column (its migration) or an entity field (its mapping).
    pub(super) fn orm_navigation(&mut self, offset: TextSize) -> bool {
        let Some(i) = self.active else { return false };
        if self.tabs[i].state.language != Language::Php {
            return false;
        }
        let offset = usize::from(offset);
        let text = self.tabs[i].state.doc.text();
        // The whole name under the caret, not just the typed prefix.
        let Some(ctx) = self.orm_context_at(offset) else {
            return false;
        };
        let entity_name = matches!(ctx.target, OrmTarget::DoctrineEntity);
        let end = text[offset..]
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || entity_name && c == '\\'))
            .map_or(text.len(), |n| offset + n);
        let raw_name = &text[usize::from(ctx.range.start())..end];
        let decoded_name = raw_name.replace("\\\\", "\\");
        let name = decoded_name.as_str();
        let db = self.php_db();
        let target = match &ctx.target {
            OrmTarget::EloquentColumn(model) => self.orm_ui.eloquent.as_ref().and_then(|e| {
                e.column_names(&db, model)
                    .into_iter()
                    .find(|c| c.name == name)
                    .map(|c| (c.file, c.range))
            }),
            OrmTarget::DoctrineEntity => db
                .declared_class(name)
                .map(|c| (c.location.path.clone(), c.location.range)),
            OrmTarget::DoctrineField(entity) => self
                .orm_ui
                .doctrine
                .as_ref()
                .and_then(|d| d.entity(&db, entity))
                .and_then(|e| {
                    e.fields
                        .iter()
                        .map(|f| (f.name.as_str(), f.range))
                        .chain(e.associations.iter().map(|a| (a.name.as_str(), a.range)))
                        .find(|(n, _)| *n == name)
                        .map(|(_, range)| (e.file.clone(), range))
                }),
        };
        match target {
            Some((file, range)) => self.navigate_to(&file, range),
            None => self.set_status(format!("Cannot find the declaration of '{name}'")),
        }
        true
    }

    /// Tools › Laravel Tinker: `php artisan tinker` in the Run tool window
    /// (input goes to the REPL).
    pub(super) fn open_laravel_tinker(&mut self) {
        if self.laravel_project().is_none() {
            self.set_status("Laravel Tinker: the project is not a Laravel application");
            return;
        }
        self.run_artisan("tinker");
    }

    /// The dev environments of the project.
    pub(super) fn dev_environments(&self) -> Vec<DevEnvironment> {
        self.project
            .as_ref()
            .map(|p| dev_environments::detect(&p.root))
            .unwrap_or_default()
    }

    /// Adds Sail's Docker Compose interpreter to the project and selects it,
    /// so Artisan, Composer, tests and debugging run inside Sail.
    pub(super) fn use_sail_interpreter(&mut self) -> Result<String, String> {
        let root = self.project_root();
        let sail = dev_environments::detect_sail(&root)
            .ok_or("Laravel Sail is not installed (vendor/bin/sail and a Compose file)")?;
        let interpreter = dev_environments::sail_interpreter(&root, &sail);
        let name = interpreter.name.clone();
        let mut interpreters = rustphp_project::php::PhpInterpreters::load(Some(&root));
        interpreters.interpreters.retain(|i| i.name != name);
        interpreters.interpreters.push(interpreter);
        interpreters.save(Some(&root)).map_err(|e| e.to_string())?;
        let mut settings = rustphp_project::php::project_settings::PhpProjectSettings::load(&root);
        settings.interpreter = Some(name.clone());
        settings.save(&root).map_err(|e| e.to_string())?;
        Ok(format!("CLI interpreter set to {name}"))
    }

    /// Settings › PHP › Frameworks: dev environments and ORM status.
    pub(super) fn page_php_dev_environments(&mut self, ui: &mut egui::Ui) {
        let dim = self.theme.text_dim;
        ui.add_space(6.0);
        ui.label(egui::RichText::new(tr_static("Dev environments")).strong());
        let environments = self.dev_environments();
        if environments.is_empty() {
            ui.label(
                egui::RichText::new(tr_static(
                    "No Laravel Sail, DDEV, Lando or Dev Container configuration found.",
                ))
                .color(dim),
            );
        }
        for env in &environments {
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{}{}",
                    env.kind.label(),
                    env.php_version
                        .as_deref()
                        .map(|v| format!(" · PHP {v}"))
                        .unwrap_or_default()
                ));
                ui.label(
                    egui::RichText::new(
                        env.config
                            .strip_prefix(self.project_root())
                            .unwrap_or(&env.config)
                            .display()
                            .to_string(),
                    )
                    .color(dim),
                );
                if env.kind == DevEnvironmentKind::Sail
                    && ui
                        .button(tr_static("Use the Sail interpreter"))
                        .on_hover_text(tr_static(
                            "Adds a Docker Compose interpreter for Sail's service (project mounted at /var/www/html) and selects it for Artisan, Composer, tests and debugging",
                        ))
                        .clicked()
                {
                    let message = self.use_sail_interpreter().unwrap_or_else(|e| e);
                    self.set_status(message);
                    self.reset_php_framework_extensions();
                }
            });
        }
        self.php_dev_interpreter_controls(ui);
        let root = self.project_root();
        if uses_doctrine(&root) {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(tr_static(
                    "Doctrine ORM: entity mappings (attributes, annotations, XML) type repositories and complete fields.",
                ))
                .color(dim),
            );
        }
        let _ = doctrine::ENTITY_REPOSITORY;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIGRATION: &str = "<?php\nuse Illuminate\\Support\\Facades\\Schema;\nreturn new class {\n    public function up(): void\n    {\n        Schema::create('users', function ($table) {\n            $table->id();\n            $table->string('email');\n            $table->boolean('is_admin');\n        });\n    }\n};\n";

    fn app_with(root: &Path, file: &str, text: &str) -> IdeApp {
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write(
            "composer.json",
            r#"{"require": {"laravel/framework": "^11.0"}}"#,
        );
        write("database/migrations/0001_create_users.php", MIGRATION);
        write(
            "vendor/laravel/framework/src/Model.php",
            "<?php\nnamespace Illuminate\\Database\\Eloquent;\nabstract class Model {}\n/** @template TModel */\nclass Builder { /** @return $this */ public function where($c, $v = null) { return $this; } }\n",
        );
        write(
            "app/Models/User.php",
            "<?php\nnamespace App\\Models;\nuse Illuminate\\Database\\Eloquent\\Model;\nclass User extends Model {}\n",
        );
        write(file, text);
        let mut settings = Settings::default();
        settings.trust_project(root);
        let mut app = IdeApp::new(settings, Some(root.to_path_buf()));
        app.open_file(&root.join(file));
        app
    }

    #[test]
    fn completes_and_navigates_eloquent_columns() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let src = "<?php\nuse App\\Models\\User;\n$admins = User::where('is');\n$u = User::where('email', 'a@b.c');\n";
        let mut app = app_with(root, "app/Http/Controllers/C.php", src);
        // The database reads the project files through the index; in tests
        // the open buffers and these files are given directly.
        let db = app.php_db();
        for rel in [
            "app/Models/User.php",
            "vendor/laravel/framework/src/Model.php",
        ] {
            db.set_overlay(
                root.join(rel),
                &std::fs::read_to_string(root.join(rel)).unwrap(),
            );
        }
        let at = src.find("'is").unwrap() + 3;
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(at as u32))]);
        assert!(app.open_orm_completion(true));
        let labels: Vec<_> = app
            .completion
            .items
            .iter()
            .map(|i| i.label.to_string())
            .collect();
        assert_eq!(labels, ["is_admin"]);
        assert_eq!(app.completion.items[0].detail, "bool");
        let email = src.find("email").unwrap() + 2;
        assert!(app.orm_navigation(TextSize::new(email as u32)));
        let i = app.active.unwrap();
        assert!(app.tabs[i]
            .state
            .path
            .as_ref()
            .unwrap()
            .ends_with("0001_create_users.php"));
    }

    #[test]
    fn sail_becomes_the_project_interpreter() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("vendor/bin")).unwrap();
        std::fs::write(root.join("vendor/bin/sail"), "").unwrap();
        std::fs::write(
            root.join("docker-compose.yml"),
            "services:\n    laravel.test:\n        image: 'sail-8.4/app'\n",
        )
        .unwrap();
        let mut app = app_with(root, "routes/web.php", "<?php\n");
        let envs = app.dev_environments();
        assert_eq!(envs[0].kind, DevEnvironmentKind::Sail);
        let message = app.use_sail_interpreter().unwrap();
        assert!(message.contains("Sail PHP 8.4"), "{message}");
        let settings = rustphp_project::php::project_settings::PhpProjectSettings::load(root);
        let name = settings.interpreter.unwrap();
        let interpreters = rustphp_project::php::PhpInterpreters::load(Some(root));
        assert!(interpreters.find(&name).unwrap().target.is_remote());
    }
}

#[path = "php_dev_interpreter_ui.rs"]
mod dev_interpreter_ui;
