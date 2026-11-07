//! Symfony quick fixes for the unknown-reference inspection (roadmap
//! "Framework/quality-tool fixes", §8): Create template, Create route,
//! Create service, Create parameter and Create translation. Each fix is a
//! [`FileFix`] the IDE applies to project files.

use std::path::{Path, PathBuf};

use rustphp_core::file_fix::{FileChange, FileFix};

use super::context::{self, RefKind};
use super::SymfonyProject;

/// The quick fixes for the unknown Symfony reference under `caret` of the
/// document `path` (`text`). `read` returns the current text of a
/// project-relative file (an open buffer, else the disk) or `None`.
pub fn fixes(
    root: &Path,
    templates_dir: &Path,
    path: &Path,
    text: &str,
    caret: usize,
    project: &SymfonyProject,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Vec<FileFix> {
    let unknown = context::unknown_references(path, text, project, templates_dir);
    context::references(path, text)
        .into_iter()
        .filter(|r| r.range.start <= caret && caret <= r.range.end)
        .filter(|r| unknown.iter().any(|(range, _)| *range == r.range))
        .filter_map(|r| match r.kind {
            RefKind::Template => create_template(root, templates_dir, &r.name, read),
            RefKind::Route => create_route(&r.name, read),
            RefKind::Service => create_service(&r.name, read),
            RefKind::Parameter => create_parameter(&r.name, read),
            RefKind::Translation => create_translation(&r.name, read),
            _ => None,
        })
        .collect()
}

fn plain(name: &str, extra: &[char]) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || extra.contains(&c))
}

fn create_template(
    root: &Path,
    templates_dir: &Path,
    name: &str,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Option<FileFix> {
    let dir = templates_dir.strip_prefix(root).ok()?;
    if !plain(name, &['.', '/']) || name.split('/').any(|s| s.is_empty() || s == "..") {
        return None;
    }
    let path = dir.join(name);
    if read(&path).is_some() {
        return None;
    }
    let (contents, caret) = if read(&dir.join("base.html.twig")).is_some() {
        let text = "{% extends 'base.html.twig' %}\n\n{% block body %}\n    \n{% endblock %}\n";
        (text.to_string(), text.find("    \n").unwrap_or(0) + 4)
    } else {
        (String::from("\n"), 0)
    };
    Some(FileFix {
        title: format!("Create template '{name}'"),
        changes: vec![FileChange::Create {
            path: path.clone(),
            contents,
        }],
        open: Some((path, caret)),
    })
}

/// A route rendering `<uri>.html.twig` through the framework's
/// `TemplateController`, appended to `config/routes.yaml`.
fn create_route(name: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    if !plain(name, &['.']) {
        return None;
    }
    let path = PathBuf::from("config/routes.yaml");
    let text = read(&path)?;
    let uri = name
        .split(['_', '.'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("/");
    let lead = if text.is_empty() || text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let insert = format!(
        "{lead}{name}:\n    path: /{uri}\n    controller: Symfony\\Bundle\\FrameworkBundle\\Controller\\TemplateController\n    defaults:\n        template: '{uri}.html.twig'\n"
    );
    let caret = text.len() + insert.find("path: ").unwrap_or(0) + 6;
    Some(FileFix {
        title: format!("Create route '{name}'"),
        changes: vec![FileChange::Insert {
            path: path.clone(),
            offset: text.len(),
            text: insert,
        }],
        open: Some((path, caret)),
    })
}

fn create_service(id: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    if !plain(id, &['.', '\\']) || id.starts_with('\\') {
        return None;
    }
    let entry: Vec<(usize, String)> = if id.contains('\\') {
        vec![(1, format!("{id}: ~"))]
    } else {
        vec![
            (1, format!("{id}:")),
            (2, "class: stdClass # TODO: the service class".into()),
        ]
    };
    services_entry(format!("Create service '{id}'"), "services", &entry, read)
}

fn create_parameter(name: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    if !plain(name, &['.']) {
        return None;
    }
    let entry = [(1, format!("{name}: ''"))];
    services_entry(
        format!("Create parameter '{name}'"),
        "parameters",
        &entry,
        read,
    )
}

fn services_entry(
    title: String,
    section: &str,
    entry: &[(usize, String)],
    read: &dyn Fn(&Path) -> Option<String>,
) -> Option<FileFix> {
    let path = PathBuf::from("config/services.yaml");
    let text = read(&path)?;
    let (offset, insert, caret) = yaml_section_insert(&text, section, entry)?;
    Some(FileFix {
        title,
        changes: vec![FileChange::Insert {
            path: path.clone(),
            offset,
            text: insert,
        }],
        open: Some((path, offset + caret)),
    })
}

/// `key: key` in `translations/messages.<default locale>.yaml`.
fn create_translation(key: &str, read: &dyn Fn(&Path) -> Option<String>) -> Option<FileFix> {
    if key.trim().is_empty() || key.contains(['\n', '\r']) {
        return None;
    }
    let locale = read(Path::new("config/packages/translation.yaml"))
        .and_then(|text| {
            text.lines().find_map(|line| {
                let value = line.trim().strip_prefix("default_locale:")?;
                let value = value.trim().trim_matches(['\'', '"']);
                plain(value, &[]).then(|| value.to_string())
            })
        })
        .unwrap_or_else(|| "en".into());
    let yaml = PathBuf::from(format!("translations/messages.{locale}.yaml"));
    let yml = PathBuf::from(format!("translations/messages.{locale}.yml"));
    let line = format!("{}: {}", yaml_scalar(key), yaml_scalar(key));
    let title = format!("Create translation '{key}'");
    let existing = read(&yaml)
        .map(|text| (yaml.clone(), text))
        .or_else(|| read(&yml).map(|text| (yml, text)));
    Some(match existing {
        Some((path, text)) => {
            let lead = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let insert = format!("{lead}{line}\n");
            FileFix {
                title,
                open: Some((path.clone(), text.len() + insert.len() - 1)),
                changes: vec![FileChange::Insert {
                    path,
                    offset: text.len(),
                    text: insert,
                }],
            }
        }
        None => FileFix {
            title,
            open: Some((yaml.clone(), line.len())),
            changes: vec![FileChange::Create {
                path: yaml,
                contents: format!("{line}\n"),
            }],
        },
    })
}

/// A YAML plain scalar when safe, else a single-quoted one.
fn yaml_scalar(value: &str) -> String {
    let simple = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
        && value
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic());
    if simple {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', "''"))
    }
}

/// Inserts `entry` (`(depth, line)`, depth 1 = a child of the section)
/// at the end of the top-level mapping `section` of a YAML file (the
/// section is appended when missing): `(offset, text, caret in text)`.
pub fn yaml_section_insert(
    text: &str,
    section: &str,
    entry: &[(usize, String)],
) -> Option<(usize, String, usize)> {
    let mut lines = Vec::new();
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        lines.push((at, line));
        at += line.len();
    }
    let header = lines.iter().position(|(_, line)| {
        line.strip_prefix(section)
            .and_then(|rest| rest.strip_prefix(':'))
            .is_some_and(|rest| {
                let rest = rest.trim();
                rest.is_empty() || rest.starts_with('#') || rest == "~" || rest == "null"
            })
    });
    let render = |unit: &str| -> (String, usize) {
        let mut out = String::new();
        let mut caret = 0;
        for (depth, line) in entry {
            out.push_str(&unit.repeat(*depth));
            out.push_str(line);
            caret = out.len();
            out.push('\n');
        }
        (out, caret)
    };
    let Some(header) = header else {
        let lead = if text.is_empty() || text.ends_with('\n') {
            "\n"
        } else {
            "\n\n"
        };
        let head = format!("{lead}{section}:\n");
        let (body, caret) = render("    ");
        return Some((text.len(), format!("{head}{body}"), head.len() + caret));
    };
    if !lines[header].1.trim_end().ends_with(':') && !lines[header].1.contains('#') {
        // `section: ~` holds no mapping to extend.
        return None;
    }
    let mut unit = None;
    let mut last = header;
    for (index, (_, line)) in lines.iter().enumerate().skip(header + 1) {
        if line.trim().is_empty() {
            continue;
        }
        if !line.starts_with([' ', '\t']) {
            break;
        }
        last = index;
        if unit.is_none() && !line.trim_start().starts_with('#') {
            unit = Some(
                line.chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect::<String>(),
            );
        }
    }
    let unit = unit.unwrap_or_else(|| "    ".into());
    let (start, line) = lines[last];
    let offset = start + line.len();
    let lead = if line.ends_with('\n') { "" } else { "\n" };
    let (body, caret) = render(&unit);
    Some((offset, format!("{lead}{body}"), lead.len() + caret))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::php::symfony::scan;
    use rustphp_core::file_fix::apply_insert;

    const SERVICES: &str = "parameters:\n\nservices:\n    _defaults:\n        autowire: true\n\n    App\\:\n        resource: '../src/'\n\n# trailing\n";

    #[test]
    fn yaml_entries_extend_existing_and_missing_sections() {
        let entry = [
            (1, "app.mailer:".to_string()),
            (2, "class: stdClass".to_string()),
        ];
        let (at, text, caret) = yaml_section_insert(SERVICES, "services", &entry).unwrap();
        let out = apply_insert(SERVICES, at, &text).unwrap();
        assert!(out.contains(
            "        resource: '../src/'\n    app.mailer:\n        class: stdClass\n\n# trailing\n"
        ));
        assert_eq!(&out[at + caret - 8..at + caret], "stdClass");
        let (at, text, _) =
            yaml_section_insert(SERVICES, "parameters", &[(1, "x: ''".into())]).unwrap();
        assert!(apply_insert(SERVICES, at, &text)
            .unwrap()
            .starts_with("parameters:\n    x: ''\n\nservices:"));
        let (at, text, _) =
            yaml_section_insert("a: 1", "parameters", &[(1, "x: 1".into())]).unwrap();
        assert_eq!(
            apply_insert("a: 1", at, &text).unwrap(),
            "a: 1\n\nparameters:\n    x: 1\n"
        );
    }

    #[test]
    fn fixes_resolve_unknown_routes_services_parameters_templates_and_translations() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let write = |rel: &str, text: &str| {
            let path = root.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("config/services.yaml", SERVICES);
        write("config/routes.yaml", "home:\n    path: /\n");
        write(
            "config/packages/translation.yaml",
            "framework:\n    default_locale: fr\n",
        );
        write("templates/base.html.twig", "{% block body %}{% endblock %}");
        write("translations/messages.fr.yaml", "app.title: Titre\n");
        let mut project = SymfonyProject::default();
        project.routes.push(super::super::Route {
            name: "home".into(),
            path: "/".into(),
            ..Default::default()
        });
        project.services.push(super::super::Service {
            id: "app.known".into(),
            ..Default::default()
        });
        project.parameters.insert("known".into(), "1".into());
        project
            .translations
            .insert("app.title".into(), "Titre".into());
        let controller = "<?php\nclass C extends AbstractController {\n    public function a() {\n        $this->redirectToRoute('blog_archive');\n        $this->getParameter('app.limit');\n        $this->container->get('app.mailer');\n        $this->render('blog/archive.html.twig');\n        $this->translator->trans('app.subtitle');\n    }\n}\n";
        let read = |rel: &Path| std::fs::read_to_string(root.join(rel)).ok();
        let at = |needle: &str| controller.find(needle).unwrap() + 2;
        let fix = |needle: &str| {
            let fixes = fixes(
                root,
                &root.join("templates"),
                &root.join("src/Controller/C.php"),
                controller,
                at(needle),
                &project,
                &read,
            );
            assert_eq!(fixes.len(), 1, "{needle}: {fixes:?}");
            assert!(fixes[0].is_safe());
            fixes.into_iter().next().unwrap()
        };
        let route = fix("blog_archive");
        assert_eq!(route.title, "Create route 'blog_archive'");
        let service = fix("app.mailer");
        assert_eq!(service.title, "Create service 'app.mailer'");
        let parameter = fix("app.limit");
        assert_eq!(parameter.title, "Create parameter 'app.limit'");
        let template = fix("blog/archive");
        assert_eq!(template.title, "Create template 'blog/archive.html.twig'");
        let translation = fix("app.subtitle");
        assert_eq!(translation.title, "Create translation 'app.subtitle'");
        // Apply them one after the other (services.yaml twice).
        for fix in [&route, &service, &template, &translation] {
            for change in &fix.changes {
                let full = root.join(change.path());
                let new = match change {
                    FileChange::Create { contents, .. } => {
                        assert!(!full.exists());
                        contents.clone()
                    }
                    FileChange::Insert { offset, text, .. } => {
                        apply_insert(&std::fs::read_to_string(&full).unwrap(), *offset, text)
                            .unwrap()
                    }
                };
                std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                std::fs::write(full, new).unwrap();
            }
        }
        let parameter = fix("app.limit");
        let FileChange::Insert { offset, text, .. } = &parameter.changes[0] else {
            panic!()
        };
        let services = apply_insert(
            &std::fs::read_to_string(root.join("config/services.yaml")).unwrap(),
            *offset,
            text,
        )
        .unwrap();
        let mut sources = scan::Sources::default();
        scan::scan_services_yaml(Path::new("services.yaml"), &services, &mut sources);
        assert!(sources.services.iter().any(|s| s.id == "app.mailer"));
        let routes = std::fs::read_to_string(root.join("config/routes.yaml")).unwrap();
        let mut sources = scan::Sources::default();
        scan::scan_routes_yaml(Path::new("routes.yaml"), &routes, &mut sources);
        let created = sources.routes.iter().find(|r| r.name == "blog_archive");
        assert_eq!(created.map(|r| r.path.as_str()), Some("/blog/archive"));
        let messages = std::fs::read_to_string(root.join("translations/messages.fr.yaml")).unwrap();
        assert_eq!(messages, "app.title: Titre\napp.subtitle: app.subtitle\n");
        let page = std::fs::read_to_string(root.join("templates/blog/archive.html.twig")).unwrap();
        assert!(page.starts_with("{% extends 'base.html.twig' %}"));
        assert!(root.join("templates/blog/archive.html.twig").is_file());
    }
}
