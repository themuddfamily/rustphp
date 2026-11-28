//! Laravel and Symfony quick fixes in Alt+Enter (roadmap "Framework/
//! quality-tool fixes", §8): Create view / route / config key /
//! translation key / `.env` variable for Laravel's unresolved keys and
//! Create template / route / service / parameter / translation for
//! Symfony's unknown references. The plans come from
//! `rustphp_semantic::php::laravel::fixes` and
//! `rustphp_run::php::symfony::fixes`; this module applies them: new
//! files through the checked project writer, insertions into open
//! documents through their buffers (then saved) and into other files on
//! disk.

use std::collections::BTreeMap;

use rustphp_core::file_fix::{apply_insert, FileChange, FileFix};
use rustphp_semantic::php::laravel;

use super::*;

impl IdeApp {
    /// The current text of a project file: its open buffer, else the disk.
    fn project_file_texts(&self, root: &Path) -> BTreeMap<PathBuf, String> {
        self.tabs
            .iter()
            .filter_map(|tab| {
                let path = tab.state.path.as_deref()?;
                let relative = path.strip_prefix(root).ok()?;
                Some((relative.to_path_buf(), tab.state.doc.text()))
            })
            .collect()
    }

    /// The Laravel and Symfony fixes for the unresolved reference under the
    /// caret, offered as context actions (applied by title).
    pub(super) fn php_framework_fixes(&mut self, i: usize) -> Vec<QuickFix> {
        let plans = self.framework_file_fixes(i);
        let fixes = plans
            .iter()
            .map(|fix| QuickFix {
                title: fix.title.clone(),
                edits: Vec::new(),
            })
            .collect();
        self.laravel_ui.fix_plans = plans;
        fixes
    }

    fn framework_file_fixes(&mut self, i: usize) -> Vec<FileFix> {
        let Some(tab) = self.tabs.get(i) else {
            return Vec::new();
        };
        let language = tab.state.language;
        if !matches!(language, Language::Php | Language::Blade | Language::Twig)
            || usize::from(tab.state.doc.len()) > 2 * 1024 * 1024
        {
            return Vec::new();
        }
        let root = self.project_root();
        let Some(path) = tab.state.path.clone().filter(|p| p.starts_with(&root)) else {
            return Vec::new();
        };
        let caret = tab.state.primary().head();
        let text = tab.state.doc.text();
        let open = self.project_file_texts(&root);
        let read = |relative: &Path| -> Option<String> {
            open.get(relative)
                .cloned()
                .or_else(|| std::fs::read_to_string(root.join(relative)).ok())
        };
        let mut out = Vec::new();
        if language != Language::Twig {
            if let Some(index) = self.laravel_index() {
                let keys = if language == Language::Blade {
                    laravel::context::blade_key_strings(&text)
                } else {
                    laravel::context::key_strings(&text)
                };
                for key in keys.iter().filter(|k| k.range.contains_inclusive(caret)) {
                    out.extend(laravel::fixes::fixes(&index, key, &read));
                }
            }
        }
        if language != Language::Blade {
            if let Some(project) = self.symfony_project() {
                let templates = self
                    .symfony_settings()
                    .map(|(owner, settings)| settings.templates_dir(&owner))
                    .unwrap_or_else(|| root.join("templates"));
                out.extend(rustphp_run::php::symfony::fixes::fixes(
                    &root,
                    &templates,
                    &path,
                    &text,
                    usize::from(caret),
                    &project,
                    &read,
                ));
            }
        }
        out.retain(FileFix::is_safe);
        out
    }

    /// Applies the framework fix offered under `title`; `false` when the
    /// title is not one.
    pub(super) fn apply_framework_fix(&mut self, title: &str) -> bool {
        let Some(fix) = self
            .laravel_ui
            .fix_plans
            .iter()
            .find(|fix| fix.title == title)
            .cloned()
        else {
            return false;
        };
        self.laravel_ui.fix_plans.clear();
        let root = self.project_root();
        match self.write_file_fix(&root, &fix) {
            Ok(()) => {
                self.refresh_project_files();
                self.laravel_ui.invalidate();
                self.symfony_sources_changed();
                if let Some((path, offset)) = &fix.open {
                    let full = root.join(path);
                    self.open_file(&full);
                    if let Some(tab) = self
                        .active
                        .and_then(|i| self.tabs.get_mut(i))
                        .filter(|t| t.state.path.as_deref() == Some(full.as_path()))
                    {
                        let at =
                            TextSize::new((*offset).min(usize::from(tab.state.doc.len())) as u32);
                        tab.state.reveal_offset(at);
                        tab.state.set_carets(vec![crate::editor::Caret::at(at)]);
                    }
                }
                self.set_status(fix.title.clone());
                self.focus_editor = true;
            }
            Err(error) => self.set_status(format!("{}: {error}", fix.title)),
        }
        true
    }

    fn write_file_fix(&mut self, root: &Path, fix: &FileFix) -> Result<(), String> {
        if !fix.is_safe() {
            return Err("the target is outside the project".into());
        }
        // Check every change before writing any.
        for change in &fix.changes {
            let full = root.join(change.path());
            match change {
                FileChange::Create { .. } if full.exists() => {
                    return Err(format!("{} already exists", change.path().display()));
                }
                FileChange::Insert { offset, .. } => {
                    let text = match self.tab_for(&full) {
                        Some(i) => self.tabs[i].state.doc.text(),
                        None => std::fs::read_to_string(&full).map_err(|e| e.to_string())?,
                    };
                    if *offset > text.len() || !text.is_char_boundary(*offset) {
                        return Err(format!("{} changed", change.path().display()));
                    }
                }
                FileChange::Create { .. } => {}
            }
        }
        let files: Vec<_> = fix
            .changes
            .iter()
            .filter_map(|change| match change {
                FileChange::Create { path, contents } => {
                    Some(rustphp_project::project_templates::TemplateFile {
                        path: template_relative(path),
                        contents: contents.clone(),
                    })
                }
                FileChange::Insert { .. } => None,
            })
            .collect();
        if !files.is_empty() {
            rustphp_project::project_templates::TemplatePlan {
                files,
                ..Default::default()
            }
            .write_new(root)
            .map_err(|e| e.to_string())?;
        }
        for change in &fix.changes {
            let FileChange::Insert { path, offset, text } = change else {
                continue;
            };
            let full = root.join(path);
            match self.tab_for(&full) {
                Some(i) => {
                    let at = TextSize::new(*offset as u32);
                    self.tabs[i]
                        .state
                        .apply_text_edits(vec![(TextRange::new(at, at), text.clone())], &fix.title);
                    if !self.save_tab(i) {
                        return Err(format!("cannot save {}", path.display()));
                    }
                }
                None => {
                    let base = std::fs::read_to_string(&full).map_err(|e| e.to_string())?;
                    let new = apply_insert(&base, *offset, text)
                        .ok_or_else(|| format!("{} changed", path.display()))?;
                    std::fs::write(&full, new).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }

    fn tab_for(&self, path: &Path) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.state.path.as_deref() == Some(path))
    }
}

/// A project-relative path in the `/`-separated spelling template plans accept:
/// fixes join a base directory with a `/` name, which Windows spells
/// `templates\blog/archive.html.twig`.
pub(super) fn template_relative(path: &Path) -> PathBuf {
    PathBuf::from(
        path.components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_paths_are_written_in_template_spelling() {
        let joined = Path::new("templates").join("blog/archive.html.twig");
        assert_eq!(
            template_relative(&joined),
            PathBuf::from("templates/blog/archive.html.twig")
        );
        let plan = rustphp_project::project_templates::TemplatePlan {
            files: vec![rustphp_project::project_templates::TemplateFile {
                path: template_relative(&Path::new("templates").join("blog").join("a.twig")),
                contents: String::new(),
            }],
            ..Default::default()
        };
        assert_eq!(plan.validate(), Ok(()));
    }

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn app_with(root: &Path, file: &str, text: &str) -> IdeApp {
        write(root, file, text);
        let mut settings = Settings::default();
        settings.trust_project(root);
        let mut app = IdeApp::new(settings, Some(root.into()));
        app.open_file(&root.join(file));
        app
    }

    fn caret_at(app: &mut IdeApp, offset: usize) {
        let i = app.active.unwrap();
        app.tabs[i]
            .state
            .set_carets(vec![crate::editor::Caret::at(TextSize::new(offset as u32))]);
    }

    fn apply(app: &mut IdeApp, title: &str) {
        app.open_intentions();
        let (fixes, _) = app.intentions.clone().expect("context actions");
        let idx = fixes
            .iter()
            .position(|f| f.title == title)
            .unwrap_or_else(|| {
                panic!(
                    "{title} in {:?}",
                    fixes.iter().map(|f| &f.title).collect::<Vec<_>>()
                )
            });
        app.apply_intention(idx);
    }

    #[test]
    fn laravel_create_view_and_translation_key_from_alt_enter() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "composer.json",
            r#"{"require":{"laravel/framework":"^11.0"}}"#,
        );
        write(
            root,
            "config/app.php",
            "<?php\nreturn [\n    'name' => 'App',\n];\n",
        );
        write(root, "resources/views/welcome.blade.php", "");
        write(
            root,
            "lang/en/messages.php",
            "<?php\nreturn [\n    'hi' => 'Hi',\n];\n",
        );
        write(
            root,
            "routes/web.php",
            "<?php\nuse Illuminate\\Support\\Facades\\Route;\nRoute::get('/', fn () => view('welcome'))->name('home');\n",
        );
        let src = "<?php\nfunction a() {\n    return view('reports.missing', ['t' => __('messages.bye')]);\n}\n";
        let mut app = app_with(root, "app/Http/A.php", src);
        caret_at(&mut app, src.find("reports.missing").unwrap() + 3);
        apply(&mut app, "Create view 'reports.missing'");
        let view = root.join("resources/views/reports/missing.blade.php");
        assert!(view.is_file());
        assert_eq!(
            app.tabs[app.active.unwrap()].state.path.as_deref(),
            Some(view.as_path())
        );
        // Back in the PHP file: the translation key is added to the open
        // (unsaved-buffer-aware) language file.
        app.open_file(&root.join("app/Http/A.php"));
        caret_at(&mut app, src.find("messages.bye").unwrap() + 3);
        apply(&mut app, "Create translation key 'messages.bye'");
        let lang = std::fs::read_to_string(root.join("lang/en/messages.php")).unwrap();
        assert_eq!(
            lang,
            "<?php\nreturn [\n    'hi' => 'Hi',\n    'bye' => 'bye',\n];\n"
        );
        // The key resolves now: no fix is offered any more.
        app.laravel_ui.invalidate();
        app.open_file(&root.join("app/Http/A.php"));
        caret_at(&mut app, src.find("messages.bye").unwrap() + 3);
        let i = app.active.unwrap();
        assert!(app.php_framework_fixes(i).is_empty());
    }

    #[test]
    fn symfony_create_template_from_alt_enter() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            root,
            "composer.json",
            r#"{"require":{"symfony/framework-bundle":"^7.0"}}"#,
        );
        write(
            root,
            "templates/base.html.twig",
            "{% block body %}{% endblock %}",
        );
        write(root, "config/routes.yaml", "home:\n    path: /\n");
        let src = "<?php\nnamespace App\\Controller;\nclass C extends AbstractController {\n    public function a() { return $this->render('blog/archive.html.twig'); }\n}\n";
        let mut app = app_with(root, "src/Controller/C.php", src);
        // Load the model synchronously in tests.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while app.symfony_project().is_none() && std::time::Instant::now() < deadline {
            app.poll_symfony();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            app.symfony_project().is_some(),
            "Symfony model never loaded: {:?}",
            app.status
        );
        caret_at(&mut app, src.find("blog/archive").unwrap() + 3);
        apply(&mut app, "Create template 'blog/archive.html.twig'");
        let page = std::fs::read_to_string(root.join("templates/blog/archive.html.twig"))
            .unwrap_or_else(|error| panic!("{error}; status {:?}", app.status));
        assert!(page.starts_with("{% extends 'base.html.twig' %}"));
    }

    /// Typed completion of the built-in framework plugins on real projects
    /// (`composer install`ed CakePHP app, Yii 2 basic, Mezzio skeleton and
    /// CodeIgniter 4 appstarter under RUSTPHP_FW_PROJECTS, each with the
    /// smoke file whose first line ending in `->prefix` is completed).
    #[test]
    #[ignore = "needs real framework projects (RUSTPHP_FW_PROJECTS)"]
    fn real_framework_projects_complete_plugin_typed_members() {
        let base = PathBuf::from(std::env::var("RUSTPHP_FW_PROJECTS").unwrap());
        for (project, file, expected) in [
            (
                "cakephp",
                "src/Controller/SmokeController.php",
                "findPublished",
            ),
            ("yii2", "controllers/SmokeController.php", "validateAuthKey"),
            ("mezzio", "src/App/src/Handler/SmokeFactory.php", "addPath"),
            ("codeigniter", "app/Controllers/Smoke.php", "activeUsers"),
        ] {
            let root = base.join(project);
            let path = root.join(file);
            let code = std::fs::read_to_string(&path).unwrap();
            let cache = tempfile::tempdir().unwrap();
            let mut settings = Settings::default();
            settings.trust_project(&root);
            let mut app = IdeApp::new(settings, Some(root.clone()));
            app.php_index.sync(Some(&root), std::iter::empty());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(600);
            while app.php_index.current().is_none() {
                app.php_index.maintain(cache.path());
                assert!(std::time::Instant::now() < deadline, "PHP index");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            app.open_file(&path);
            let line_end = code
                .lines()
                .scan(0, |at, line| {
                    *at += line.len() + 1;
                    Some((*at - 1, line))
                })
                .find(|(_, line)| {
                    line.rsplit_once("->")
                        .is_some_and(|(_, tail)| tail.chars().all(char::is_alphanumeric))
                })
                .map(|(end, _)| end)
                .unwrap();
            caret_at(&mut app, line_end);
            let db = app.php_db();
            let arrow = code[..line_end].rfind("->").unwrap();
            eprintln!(
                "{project}: receiver {:?}",
                rustphp_semantic::php::query::type_at(&db, &path, TextSize::new(arrow as u32 - 1))
            );
            let direct = rustphp_semantic::php::completion::complete(
                &db,
                &path,
                &code,
                line_end,
                &Default::default(),
            );
            eprintln!(
                "{project}: direct {:?}",
                direct
                    .items
                    .iter()
                    .map(|i| i.label.to_string())
                    .take(10)
                    .collect::<Vec<_>>()
            );
            app.open_completion(true);
            let labels: Vec<String> = app
                .completion
                .items
                .iter()
                .map(|i| i.label.to_string())
                .collect();
            assert!(
                labels.contains(&expected.to_string()),
                "{project}: {labels:?}"
            );
        }
    }
}
