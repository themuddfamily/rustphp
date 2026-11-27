//! Template debugging (roadmap "Template & JS debugging"): breakpoints in
//! Blade and Twig templates through their compiled PHP.
//!
//! * Blade: Laravel compiles `resources/views/x.blade.php` into
//!   `storage/framework/views/<hash>.php`, ending with
//!   `/**PATH /abs/x.blade.php ENDPATH**/`. Literal template text is copied
//!   verbatim, but echoes add a newline and components / Livewire tags expand
//!   to many lines, so template and compiled lines are aligned
//!   ([`blade_line_map`]): verbatim lines anchor the alignment and a line with
//!   Blade constructs maps to the first compiled line that starts with the
//!   same literal prefix followed by `<?php`.
//! * Twig: compiled classes (`var/cache/<env>/twig/xx/<hash>.php`) name their
//!   template in `getSourceContext()` (`new Source("<code>", "name",
//!   "/abs/path")`; the code is embedded in debug mode) and map compiled lines
//!   to template lines in `getDebugInfo()` (`return array (45 => 3, …);`).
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
    /// `(compiled line, template line)` anchors (1-based). Twig: the
    /// `getDebugInfo()` map. Blade: filled by [`blade_line_map`] when the
    /// template text is available (empty means lines are taken as equal).
    pub lines: Vec<(usize, usize)>,
}

/// Reads the template a compiled file comes from (`None` for other PHP).
/// Blade line anchors are not computed here (see [`blade_line_map`]).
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
    // `new Source("<code>", "name", "/abs/path")`: the third argument. The
    // embedded code may contain any character, so the literals are scanned.
    let context = compiled_text.find("function getSourceContext")?;
    let source = compiled_text[context..].find("new Source(")? + context;
    let strings = php_string_args(&compiled_text[source + "new Source(".len()..]);
    let template = strings.get(2).filter(|p| !p.is_empty())?.clone();
    Some(Compiled {
        template: PathBuf::from(template),
        kind: TemplateKind::Twig,
        lines: twig_debug_info(compiled_text),
    })
}

/// The string literal arguments of a PHP call, up to its closing `)`.
fn php_string_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            ')' => break,
            '"' | '\'' => {
                let mut s = String::new();
                while let Some(d) = chars.next() {
                    if d == c {
                        break;
                    }
                    if d != '\\' {
                        s.push(d);
                        continue;
                    }
                    let Some(e) = chars.next() else { break };
                    match (c, e) {
                        ('"', 'n') => s.push('\n'),
                        ('"', 't') => s.push('\t'),
                        ('"', 'r') => s.push('\r'),
                        ('"', '0') => s.push('\0'),
                        ('"', 'x') => {
                            let mut hex = String::new();
                            while hex.len() < 2
                                && chars.peek().is_some_and(|h| h.is_ascii_hexdigit())
                            {
                                hex.extend(chars.next());
                            }
                            match u8::from_str_radix(&hex, 16) {
                                Ok(b) => s.push(char::from(b)),
                                Err(_) => s.push_str("\\x"),
                            }
                        }
                        ('"', '"' | '\\' | '$') | ('\'', '\'' | '\\') => s.push(e),
                        _ => {
                            s.push('\\');
                            s.push(e);
                        }
                    }
                }
                out.push(s);
            }
            _ => {}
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

/// Above this many line pairs the Blade alignment falls back to equal lines.
const MAX_ALIGNMENT_CELLS: usize = 16_000_000;

/// The literal text of a Blade line before its first construct, or `None`
/// when the line has no construct (it is then copied verbatim).
fn blade_prefix(line: &str) -> Option<&str> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let rest = &line[i..];
        let directive = bytes[i] == b'@'
            && bytes.get(i + 1).is_some_and(|b| b.is_ascii_alphabetic())
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric());
        if directive
            || rest.starts_with("{{")
            || rest.starts_with("{!!")
            || rest.starts_with("<x-")
            || rest.starts_with("</x-")
            || rest.starts_with("<livewire:")
            || rest.starts_with("</livewire:")
        {
            return Some(&line[..i]);
        }
        i += rest.chars().next().map_or(1, char::len_utf8);
    }
    None
}

/// Alignment score of template line `t` against compiled line `c`.
fn blade_score(t: &str, c: &str) -> u32 {
    let t = t.trim_end();
    let c = c.trim_end();
    if t == c {
        return if t.trim().is_empty() { 1 } else { 1000 };
    }
    let Some(prefix) = blade_prefix(t) else {
        return 0;
    };
    let Some(mut after) = c.strip_prefix(prefix) else {
        return 0;
    };
    // An indentation-only prefix may gain whitespace left over from the
    // previous construct (component renders keep a trailing space).
    if prefix.trim().is_empty() {
        after = after.trim_start();
    }
    if after.starts_with("<?php") || after.starts_with("<?=") {
        10
    } else {
        0
    }
}

/// Aligns a Blade template with its compiled view: `(compiled line,
/// template line)` anchors (1-based, increasing). Template lines without an
/// anchor are interpolated by [`blade_compiled_line`] / [`blade_template_line`].
pub fn blade_line_map(template: &str, compiled: &str) -> Vec<(usize, usize)> {
    let t: Vec<&str> = template.lines().collect();
    // Drop the trailing PATH marker line.
    let mut c: Vec<&str> = compiled.lines().collect();
    if c.last().is_some_and(|l| l.contains("/**PATH ")) {
        let last = c.pop().unwrap_or_default();
        if let Some(at) = last.find("<?php /**PATH ") {
            if at > 0 {
                c.push(&last[..at]);
            }
        }
    }
    let (n, m) = (t.len(), c.len());
    if n == 0 || m == 0 || n.saturating_mul(m) > MAX_ALIGNMENT_CELLS {
        return Vec::new();
    }
    // best[i][j]: best score aligning t[i..] with c[j..].
    let w = m + 1;
    let mut best = vec![0u32; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let s = blade_score(t[i], c[j]);
            let diag = if s > 0 {
                s + best[(i + 1) * w + j + 1]
            } else {
                0
            };
            best[i * w + j] = diag.max(best[(i + 1) * w + j]).max(best[i * w + j + 1]);
        }
    }
    // Walk forward preferring the earliest compiled line for each match.
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        let here = best[i * w + j];
        if here == 0 {
            break;
        }
        let s = blade_score(t[i], c[j]);
        if s > 0 && here == s + best[(i + 1) * w + j + 1] {
            out.push((j + 1, i + 1));
            i += 1;
            j += 1;
        } else if here == best[i * w + j + 1] {
            j += 1;
        } else {
            i += 1;
        }
    }
    out
}

/// The compiled line for template line `line` given Blade anchors.
pub fn blade_compiled_line(anchors: &[(usize, usize)], line: usize) -> usize {
    if anchors.is_empty() {
        return line;
    }
    if let Some((c, _)) = anchors.iter().find(|(_, t)| *t == line) {
        return *c;
    }
    let prev = anchors.iter().rev().find(|(_, t)| *t < line).copied();
    let next = anchors.iter().find(|(_, t)| *t > line).copied();
    let (pc, pt) = prev.unwrap_or((0, 0));
    let guess = pc + (line - pt);
    match next {
        Some((nc, _)) if guess >= nc => (pc + 1).min(nc.saturating_sub(1)).max(1),
        _ => guess.max(1),
    }
}

/// The template line of compiled line `line` given Blade anchors: lines
/// between anchors belong to the expansion of the preceding template line.
pub fn blade_template_line(anchors: &[(usize, usize)], line: usize) -> usize {
    if anchors.is_empty() {
        return line;
    }
    match anchors.iter().rev().find(|(c, _)| *c <= line) {
        Some((c, t)) if *c == line => *t,
        Some((c, t)) => {
            // Unanchored template lines right after `t` take compiled lines
            // one to one before the expansion of `t` is assumed to continue.
            let next_t = anchors
                .iter()
                .find(|(ac, _)| *ac > line)
                .map_or(usize::MAX, |(_, nt)| *nt);
            let gap = next_t.saturating_sub(*t + 1);
            let offset = line - c;
            if offset <= gap {
                t + offset
            } else {
                *t
            }
        }
        None => 1,
    }
}

/// The Blade anchors of a compiled view, read from its template.
fn with_blade_lines(mut info: Compiled, compiled_text: &str) -> Compiled {
    if info.kind == TemplateKind::Blade && info.lines.is_empty() {
        if let Ok(template) = std::fs::read_to_string(&info.template) {
            info.lines = blade_line_map(&template, compiled_text);
        }
    }
    info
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
                out.push((f, with_blade_lines(info, &text)));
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
            TemplateKind::Blade => Some((file, blade_compiled_line(&info.lines, line))),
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
    let info = with_blade_lines(compiled_info(&text)?, &text);
    let line = match info.kind {
        TemplateKind::Blade => blade_template_line(&info.lines, line),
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
            TWIG.replace("TEMPLATE", &twig_string(&twig)),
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

    fn install(
        root: &Path,
        template: &str,
        text: &str,
        compiled: &str,
        compiled_text: &str,
    ) -> (PathBuf, PathBuf) {
        let template_path = root.join(template);
        std::fs::create_dir_all(template_path.parent().unwrap()).unwrap();
        std::fs::write(&template_path, text).unwrap();
        let compiled_path = root.join(compiled);
        std::fs::create_dir_all(compiled_path.parent().unwrap()).unwrap();
        // Twig writes the path as a double-quoted PHP string; Blade's `PATH` comment is raw.
        let path = if compiled_text.contains("\"TEMPLATE\"") {
            twig_string(&template_path)
        } else {
            template_path.display().to_string()
        };
        std::fs::write(&compiled_path, compiled_text.replace("TEMPLATE", &path)).unwrap();
        (template_path, compiled_path)
    }

    /// The template path as Twig's compiler escapes it in a double-quoted string
    /// (Windows backslashes doubled).
    fn twig_string(path: &Path) -> String {
        path.display().to_string().replace('\\', "\\\\")
    }

    /// Real Laravel 12 output: a Livewire tag expands to 26 lines and
    /// `@foreach` gains Livewire loop markers on one line.
    #[test]
    fn real_blade_livewire_view_maps_lines() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("composer.json"), "{}").unwrap();
        let (blade, compiled) = install(
            root,
            "resources/views/users/index.blade.php",
            include_str!("template_fixtures/users_index.blade.php"),
            "storage/framework/views/ad2f6518ac21eeba7318459e1aa8db9d.php",
            include_str!("template_fixtures/users_index.compiled.php"),
        );
        let bp = |line| breakpoint_lines(&blade, line);
        assert_eq!(bp(5), vec![(compiled.clone(), 5)]);
        assert_eq!(bp(8), vec![(compiled.clone(), 8)]);
        assert_eq!(bp(9), vec![(compiled.clone(), 34)]);
        assert_eq!(bp(10), vec![(compiled.clone(), 35)]);
        assert_eq!(bp(11), vec![(compiled.clone(), 36)]);
        assert_eq!(bp(13), vec![(compiled.clone(), 38)]);
        let at = |line| template_location(&compiled, line).map(|(_, l)| l);
        assert_eq!(at(21), Some(8));
        assert_eq!(at(33), Some(8));
        assert_eq!(at(34), Some(9));
        assert_eq!(at(35), Some(10));
        assert_eq!(at(36), Some(11));
        assert_eq!(template_location(&compiled, 35).unwrap().0, blade);
    }

    /// Real Laravel 12 output of the exception page: nested anonymous
    /// components, echo newlines and an `@if` block (39 lines -> 423).
    #[test]
    fn real_blade_component_view_maps_lines() {
        let template = include_str!("template_fixtures/show.blade.php");
        let compiled = include_str!("template_fixtures/show.compiled.php");
        let anchors = blade_line_map(template, compiled);
        let c = |line| blade_compiled_line(&anchors, line);
        assert_eq!(c(1), 1);
        assert_eq!(c(2), 13);
        assert_eq!(c(3), 25);
        assert_eq!(c(4), 47);
        assert_eq!(c(10), 115);
        assert_eq!(c(34), 377);
        assert_eq!(c(38), 422);
        assert_eq!(c(39), 423);
        let t = |line| blade_template_line(&anchors, line);
        assert_eq!(t(30), 3);
        assert_eq!(t(40), 3);
        assert_eq!(t(47), 4);
        assert_eq!(t(392), 36);
        assert_eq!(t(377), 34);
        // Monotonic anchors.
        assert!(anchors
            .windows(2)
            .all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1));
    }

    /// Real Symfony dev-cache output: the template code is embedded in
    /// `getSourceContext()` (with `)` and `\x27` escapes) before the path.
    #[test]
    fn real_twig_debug_template_maps_lines() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(root.join("composer.json"), "{}").unwrap();
        let (twig, compiled) = install(
            root,
            "templates/post/index.html.twig",
            include_str!("template_fixtures/post_index.html.twig"),
            "var/cache/dev/twig/61/612c492ce6e6972b41093a873f30395c.php",
            include_str!("template_fixtures/post_index.compiled.php"),
        );
        let text = std::fs::read_to_string(&compiled).unwrap();
        let info = compiled_info(&text).unwrap();
        assert_eq!(info.template, twig);
        assert_eq!(info.kind, TemplateKind::Twig);
        assert!(info.lines.contains(&(119, 7)));
        assert_eq!(breakpoint_lines(&twig, 7), vec![(compiled.clone(), 119)]);
        assert_eq!(breakpoint_lines(&twig, 6), vec![(compiled.clone(), 115)]);
        // `<ul>` is part of the previous yield: no code of its own.
        assert!(breakpoint_lines(&twig, 5).is_empty());
        assert_eq!(compiled_files(&twig).len(), 1);
        assert_eq!(template_location(&compiled, 122), Some((twig.clone(), 7)));
        assert_eq!(template_location(&compiled, 106), Some((twig, 4)));
    }

    #[test]
    fn php_string_args_decode_escapes() {
        assert_eq!(
            php_string_args(r#""a)\x27b\"\$", 'n\'m', "/p/x.twig") + rest"#),
            vec!["a)'b\"$".to_string(), "n'm".into(), "/p/x.twig".into()]
        );
    }
}
