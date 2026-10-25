//! Template debugging (roadmap "Template & JS debugging"): breakpoints in
//! Blade and Twig templates through their compiled PHP.
//!
//! * Blade: Laravel compiles `resources/views/x.blade.php` into
//!   `storage/framework/views/<hash>.php`, ending with
//!   `/**PATH /abs/x.blade.php ENDPATH**/`; directives compile in place, so
//!   template lines and compiled lines correspond one to one.
//! * Twig: compiled classes (`var/cache/<env>/twig/xx/<hash>.php`) name their
//!   template in `getSourceContext()` (`new Source("", "name", "/abs/path")`)
//!   and map compiled lines to template lines in `getDebugInfo()`
//!   (`return array (45 => 3, 40 => 1, …);`).
//!
//! A breakpoint in a template is set on the matching lines of its compiled
//! files; frames in compiled files are shown at the template line.

use std::path::{Path, PathBuf};

/// A template language.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TemplateKind {
    Blade,
    Twig,
}

/// Whether `path` is a Blade or Twig template.
pub fn template_kind(path: &Path) -> Option<TemplateKind> {
    let name = path.file_name()?.to_str()?;
    if name.ends_with(".blade.php") {
        Some(TemplateKind::Blade)
    } else if name.ends_with(".twig") {
        Some(TemplateKind::Twig)
    } else {
        None
    }
}

/// The project directory (with `composer.json`) above `path`.
pub fn project_root(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .find(|dir| dir.join("composer.json").is_file())
        .map(Path::to_path_buf)
}

/// What a compiled template file says about its template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compiled {
    pub template: PathBuf,
    pub kind: TemplateKind,
    /// `(compiled line, template line)`; empty for Blade (lines are equal).
    pub lines: Vec<(usize, usize)>,
}

/// Reads the template a compiled file comes from (`None` for other PHP).
pub fn compiled_info(compiled_text: &str) -> Option<Compiled> {
    if let Some(at) = compiled_text.rfind("/**PATH ") {
        let rest = &compiled_text[at + "/**PATH ".len()..];
        let end = rest.find(" ENDPATH**/")?;
        return Some(Compiled {
            template: PathBuf::from(rest[..end].trim()),
            kind: TemplateKind::Blade,
            lines: Vec::new(),
        });
    }
    if !compiled_text.contains("class __TwigTemplate_") {
        return None;
    }
    // `new Source("", "name", "/abs/path")`: the third argument.
    let source = compiled_text.find("new Source(")?;
    let args = &compiled_text[source + "new Source(".len()..];
    let strings: Vec<String> = quoted_strings(&args[..args.find(')').unwrap_or(args.len())]);
    let template = strings.get(2).filter(|p| !p.is_empty())?.clone();
    Some(Compiled {
        template: PathBuf::from(template),
        kind: TemplateKind::Twig,
        lines: twig_debug_info(compiled_text),
    })
}

fn quoted_strings(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((_, c)) = chars.next() {
        if c == '"' || c == '\'' {
            let mut s = String::new();
            while let Some((_, d)) = chars.next() {
                if d == '\\' {
                    if let Some((_, e)) = chars.next() {
                        s.push(e);
                    }
                    continue;
                }
                if d == c {
                    break;
                }
                s.push(d);
            }
            out.push(s);
        }
    }
    out
}

/// The `getDebugInfo()` map: `(compiled line, template line)`.
pub fn twig_debug_info(text: &str) -> Vec<(usize, usize)> {
    let Some(at) = text.find("function getDebugInfo") else {
        return Vec::new();
    };
    let body = &text[at..];
    let Some(ret) = body.find("return") else {
        return Vec::new();
    };
    let body = &body[ret..];
    let end = body.find(';').unwrap_or(body.len());
    let mut out = Vec::new();
    for pair in body[..end].split(',') {
        let Some((a, b)) = pair.split_once("=>") else {
            continue;
        };
        let digits = |s: &str| -> Option<usize> {
            let d: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
            d.parse().ok()
        };
        if let (Some(c), Some(t)) = (digits(a), digits(b)) {
            out.push((c, t));
        }
    }
    out
}

/// Directories holding compiled templates of the project at `root`.
fn cache_dirs(root: &Path, kind: TemplateKind) -> Vec<PathBuf> {
    match kind {
        TemplateKind::Blade => vec![root.join("storage/framework/views")],
        TemplateKind::Twig => {
            let mut out = Vec::new();
            if let Ok(envs) = std::fs::read_dir(root.join("var/cache")) {
                for env in envs.flatten() {
                    let twig = env.path().join("twig");
                    if twig.is_dir() {
                        out.push(twig);
                    }
                }
            }
            out.sort();
            out
        }
    }
}

fn php_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            php_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "php") {
            out.push(p);
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || match (a.canonicalize(), b.canonicalize()) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
}

/// The compiled files of `template` with what they say about it.
pub fn compiled_files(template: &Path) -> Vec<(PathBuf, Compiled)> {
    let Some(kind) = template_kind(template) else {
        return Vec::new();
    };
    let Some(root) = project_root(template) else {
        return Vec::new();
    };
    let mut files = Vec::new();
    for dir in cache_dirs(&root, kind) {
        php_files(&dir, &mut files);
    }
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        if let Some(info) = compiled_info(&text) {
            if same_file(&info.template, template) {
                out.push((f, info));
            }
        }
    }
    out
}

/// Where to set the engine breakpoints for line `line` (1-based) of `template`.
pub fn breakpoint_lines(template: &Path, line: usize) -> Vec<(PathBuf, usize)> {
    compiled_files(template)
        .into_iter()
        .filter_map(|(file, info)| match info.kind {
            TemplateKind::Blade => Some((file, line)),
            TemplateKind::Twig => info
                .lines
                .iter()
                .filter(|(_, t)| *t == line)
                .map(|(c, _)| *c)
                .min()
                .map(|c| (file, c)),
        })
        .collect()
}

/// The template position of line `line` of the compiled file `compiled`.
pub fn template_location(compiled: &Path, line: usize) -> Option<(PathBuf, usize)> {
    let text = std::fs::read_to_string(compiled).ok()?;
    let info = compiled_info(&text)?;
    let line = match info.kind {
        TemplateKind::Blade => line,
        // The nearest mapped compiled line at or before `line`.
        TemplateKind::Twig => info
            .lines
            .iter()
            .filter(|(c, _)| *c <= line)
            .max_by_key(|(c, _)| *c)
            .map(|(_, t)| *t)
            .unwrap_or(1),
    };
    Some((info.template, line))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWIG: &str = "<?php\nuse Twig\\Source;\n\n/* index.html.twig */\nclass __TwigTemplate_abc extends Template\n{\n    protected function doDisplay(array $context, array $blocks = []): iterable\n    {\n        // line 1\n        yield \"<h1>\";\n        // line 2\n        yield $this->env->getRuntime()->escape($context[\"title\"]);\n        // line 4\n        yield \"</h1>\";\n    }\n\n    public function getDebugInfo(): array\n    {\n        return array (  14 => 4,  12 => 2,  10 => 1,);\n    }\n\n    public function getSourceContext(): Source\n    {\n        return new Source(\"\", \"index.html.twig\", \"TEMPLATE\");\n    }\n}\n";

    #[test]
    fn blade_and_twig_mapping() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("composer.json"), "{}").unwrap();
        let blade = root.join("resources/views/welcome.blade.php");
        std::fs::create_dir_all(blade.parent().unwrap()).unwrap();
        std::fs::write(&blade, "<h1>{{ $title }}</h1>\n@if($x)\n  ok\n@endif\n").unwrap();
        let views = root.join("storage/framework/views");
        std::fs::create_dir_all(&views).unwrap();
        let compiled = views.join("0a1b2c.php");
        std::fs::write(
            &compiled,
            format!(
                "<h1><?php echo e($title); ?></h1>\n<?php if($x): ?>\n  ok\n<?php endif; ?>\n<?php /**PATH {} ENDPATH**/ ?>\n",
                blade.display()
            ),
        )
        .unwrap();
        std::fs::write(
            views.join("other.php"),
            "<?php /**PATH /elsewhere.blade.php ENDPATH**/ ?>",
        )
        .unwrap();
        assert_eq!(template_kind(&blade), Some(TemplateKind::Blade));
        assert_eq!(breakpoint_lines(&blade, 2), vec![(compiled.clone(), 2)]);
        assert_eq!(template_location(&compiled, 3), Some((blade.clone(), 3)));

        let twig = root.join("templates/index.html.twig");
        std::fs::create_dir_all(twig.parent().unwrap()).unwrap();
        std::fs::write(&twig, "<h1>\n{{ title }}\n\n</h1>\n").unwrap();
        let cache = root.join("var/cache/dev/twig/ab");
        std::fs::create_dir_all(&cache).unwrap();
        let compiled_twig = cache.join("abcdef.php");
        std::fs::write(
            &compiled_twig,
            TWIG.replace("TEMPLATE", &twig.display().to_string()),
        )
        .unwrap();
        assert_eq!(twig_debug_info(TWIG), vec![(14, 4), (12, 2), (10, 1)]);
        assert_eq!(
            breakpoint_lines(&twig, 2),
            vec![(compiled_twig.clone(), 12)]
        );
        assert_eq!(breakpoint_lines(&twig, 3), Vec::<(PathBuf, usize)>::new());
        assert_eq!(
            template_location(&compiled_twig, 13),
            Some((twig.clone(), 2))
        );
        assert_eq!(template_location(&root.join("composer.json"), 1), None);
    }
}
