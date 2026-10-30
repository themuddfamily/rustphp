//! WordPress (roadmap §8.3): the installation, hooks (`add_action` /
//! `add_filter` ↔ `do_action` / `apply_filters`, with dynamic hook names)
//! for completion, navigation and Find Usages, and hook callbacks.
use std::ops::Range;
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use super::scan::{self, Call};
#[path = "wordpress_config.rs"]
pub mod config;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HookKind {
    Action,
    Filter,
}

/// What a hook function does with the hook.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HookRole {
    /// `do_action` / `apply_filters` (and `_ref_array` / `_deprecated`).
    Fire,
    /// `add_action` / `add_filter`.
    Register,
    /// `remove_action` / `remove_filter` / `remove_all_*`.
    Remove,
    /// `has_*`, `did_*`, `doing_*`.
    Check,
}

/// The hook function `name` (case-insensitive): its kind and role.
pub fn hook_function(name: &str) -> Option<(HookKind, HookRole)> {
    use HookKind::*;
    use HookRole::*;
    Some(match name.to_ascii_lowercase().as_str() {
        "do_action" | "do_action_ref_array" | "do_action_deprecated" => (Action, Fire),
        "apply_filters" | "apply_filters_ref_array" | "apply_filters_deprecated" => (Filter, Fire),
        "add_action" => (Action, Register),
        "add_filter" => (Filter, Register),
        "remove_action" | "remove_all_actions" => (Action, Remove),
        "remove_filter" | "remove_all_filters" => (Filter, Remove),
        "has_action" | "did_action" | "doing_action" => (Action, Check),
        "has_filter" | "did_filter" | "doing_filter" | "current_filter" => (Filter, Check),
        _ => return None,
    })
}

/// A hook callback (`add_action('init', <callback>)`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callback {
    /// A function name (`'my_init'`).
    Function(String),
    /// `array( 'Class', 'method' )`, `[ $this, 'method' ]`, `'Class::method'`;
    /// the class is empty when it is an object (`$this`) — the enclosing class.
    Method { class: String, method: String },
}

/// One use of a hook in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookSite {
    /// The hook name; dynamic parts are `*` (`save_post_*`).
    pub name: String,
    pub dynamic: bool,
    pub kind: HookKind,
    pub role: HookRole,
    pub path: PathBuf,
    /// 0-based line.
    pub line: usize,
    /// Byte range of the name inside the quotes.
    pub range: Range<usize>,
    pub callback: Option<Callback>,
    /// Byte column of the name in its line.
    pub column: usize,
    /// The line (Find Usages rows).
    pub line_text: String,
}

/// The callback argument of a call (`array( 'C', 'm' )`, `[ $this, 'm' ]`, `'f'`).
fn callback_of(call: &Call) -> Option<Callback> {
    let arg = call.args.get(1)?;
    if let Some(s) = arg.string.as_ref().filter(|s| !s.dynamic) {
        return Some(match s.value.split_once("::") {
            Some((class, method)) => Callback::Method {
                class: class.trim_start_matches('\\').to_string(),
                method: method.to_string(),
            },
            None => Callback::Function(s.value.trim_start_matches('\\').to_string()),
        });
    }
    let text = arg.text.trim();
    let inner = text
        .strip_prefix("array")
        .map(str::trim_start)
        .and_then(|t| t.strip_prefix('('))
        .and_then(|t| t.strip_suffix(')'))
        .or_else(|| text.strip_prefix('[').and_then(|t| t.strip_suffix(']')))?;
    let (object, method) = inner.split_once(',')?;
    let method = method.trim().trim_matches(['\'', '"']);
    let object = object.trim();
    let class = if object.starts_with(['\'', '"']) {
        object
            .trim_matches(['\'', '"'])
            .trim_start_matches('\\')
            .to_string()
    } else if let Some(class) = object.strip_suffix("::class") {
        class.trim_start_matches('\\').to_string()
    } else {
        // `$this`, `__CLASS__`, `new Foo()`: the enclosing class.
        String::new()
    };
    (!method.is_empty()).then(|| Callback::Method {
        class,
        method: method.to_string(),
    })
}

/// The hook sites of a PHP file.
pub fn scan_hooks(path: &Path, src: &str) -> Vec<HookSite> {
    if !(src.contains("_action") || src.contains("_filter")) {
        return Vec::new();
    }
    let lines: Vec<&str> = src.lines().collect();
    scan::scan(src)
        .calls
        .iter()
        .filter(|c| c.receiver.is_none())
        .filter_map(|call| {
            let (kind, role) = hook_function(&call.name)?;
            let name = call.arg_string(0)?;
            if name.value.is_empty() || name.value == "*" {
                return None;
            }
            let line = scan::line_of(src, name.content.start);
            Some(HookSite {
                name: name.value.clone(),
                dynamic: name.dynamic,
                kind,
                role,
                path: path.to_path_buf(),
                line,
                range: name.content.clone(),
                callback: (role == HookRole::Register)
                    .then(|| callback_of(call))
                    .flatten(),
                column: name.content.start
                    - src[..name.content.start].rfind('\n').map_or(0, |i| i + 1),
                line_text: lines.get(line).map(|l| l.to_string()).unwrap_or_default(),
            })
        })
        .collect()
}

/// Whether hook `name` matches `pattern` (`*` stands for any text).
pub fn matches(pattern: &str, name: &str) -> bool {
    if !pattern.contains('*') {
        return pattern == name;
    }
    let parts: Vec<&str> = pattern.split('*').collect();
    let (first, last) = (parts[0], parts[parts.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for part in &parts[1..parts.len() - 1] {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    true
}

/// Every hook site of a set of files (the project, the WordPress core).
#[derive(Clone, Debug, Default)]
pub struct HookIndex {
    pub sites: Vec<HookSite>,
    by_name: FxHashMap<String, Vec<usize>>,
    dynamic: Vec<usize>,
}

impl HookIndex {
    pub fn new(sites: Vec<HookSite>) -> Self {
        let mut by_name: FxHashMap<String, Vec<usize>> = FxHashMap::default();
        let mut dynamic = Vec::new();
        for (i, site) in sites.iter().enumerate() {
            if site.dynamic {
                dynamic.push(i);
            } else {
                by_name.entry(site.name.clone()).or_default().push(i);
            }
        }
        HookIndex {
            sites,
            by_name,
            dynamic,
        }
    }

    /// Scans `files` (in parallel; unreadable files are skipped).
    pub fn build(files: &[PathBuf]) -> Self {
        let sites: Vec<HookSite> = files
            .par_iter()
            .flat_map_iter(|path| {
                std::fs::read(path)
                    .ok()
                    .and_then(|bytes| String::from_utf8(bytes).ok())
                    .map(|text| scan_hooks(path, &text))
                    .unwrap_or_default()
            })
            .collect();
        Self::new(sites)
    }

    /// Replaces the sites of `path` (an edited file).
    pub fn update_file(&mut self, path: &Path, src: &str) {
        let mut sites: Vec<HookSite> = std::mem::take(&mut self.sites)
            .into_iter()
            .filter(|s| s.path != path)
            .collect();
        sites.extend(scan_hooks(path, src));
        *self = Self::new(sites);
    }

    /// Sites of hook `name`: exact uses and dynamic hooks matching it (a
    /// dynamic `name` matches the sites its pattern matches).
    pub fn sites_of(&self, name: &str) -> Vec<&HookSite> {
        if name.contains('*') {
            return self
                .sites
                .iter()
                .filter(|s| s.name == name || (!s.dynamic && matches(name, &s.name)))
                .collect();
        }
        let mut out: Vec<&HookSite> = self
            .by_name
            .get(name)
            .into_iter()
            .flatten()
            .map(|&i| &self.sites[i])
            .collect();
        // Dynamic hooks with too little literal text (`{$old}_{$new}`)
        // would match every name.
        out.extend(
            self.dynamic
                .iter()
                .map(|&i| &self.sites[i])
                .filter(|s| s.name.chars().filter(|c| *c != '*').count() >= 4)
                .filter(|s| matches(&s.name, name)),
        );
        out
    }

    /// Where hook `name` is fired (Go to Declaration from `add_action`).
    pub fn declarations(&self, name: &str) -> Vec<&HookSite> {
        self.sites_of(name)
            .into_iter()
            .filter(|s| s.role == HookRole::Fire)
            .collect()
    }

    /// Where hook `name` gets callbacks (from `do_action`).
    pub fn handlers(&self, name: &str) -> Vec<&HookSite> {
        self.sites_of(name)
            .into_iter()
            .filter(|s| s.role == HookRole::Register)
            .collect()
    }

    /// Hook names for completion: `(name, kind, detail)`, fired hooks first,
    /// sorted; dynamic hooks keep their `*`.
    pub fn names(&self, kind: Option<HookKind>) -> Vec<(String, HookKind, String)> {
        let mut seen: FxHashMap<&str, (HookKind, bool, &HookSite)> = FxHashMap::default();
        for site in &self.sites {
            if kind.is_some_and(|k| k != site.kind) {
                continue;
            }
            let entry = seen
                .entry(site.name.as_str())
                .or_insert((site.kind, false, site));
            if site.role == HookRole::Fire && !entry.1 {
                *entry = (site.kind, true, site);
            }
        }
        let mut out: Vec<(String, HookKind, String, bool)> = seen
            .into_iter()
            .map(|(name, (kind, fired, site))| {
                let file = site
                    .path
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (
                    name.to_string(),
                    kind,
                    format!(
                        "{} · {file}:{}",
                        if kind == HookKind::Action {
                            "action"
                        } else {
                            "filter"
                        },
                        site.line + 1
                    ),
                    fired,
                )
            })
            .collect();
        out.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
        out.into_iter().map(|(n, k, d, _)| (n, k, d)).collect()
    }
}

/// A hook reference at a caret: the hook function, the name and its range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookRef {
    pub name: String,
    pub range: Range<usize>,
    pub kind: HookKind,
    pub role: HookRole,
}

/// The hook name string at `offset` (the first argument of a hook function).
pub fn hook_at(src: &str, offset: usize) -> Option<HookRef> {
    let call = scan::caret_call(src, offset)?;
    if call.receiver.is_some() || call.arg != 0 {
        return None;
    }
    let (kind, role) = hook_function(&call.name)?;
    let range = call.string?;
    Some(HookRef {
        name: src[range.clone()].to_string(),
        range,
        kind,
        role,
    })
}

/// The callback name at `offset`: `'fn'` / `'method'` in the second argument
/// of `add_action` / `add_filter` (with the class of an `array( 'C', 'm' )`).
pub fn callback_at(src: &str, offset: usize) -> Option<(Callback, Range<usize>)> {
    let caret = scan::caret_call(src, offset)?;
    let range = caret.string.clone()?;
    let value = src[range.clone()].to_string();
    let role = hook_function(&caret.name).map(|(_, r)| r);
    if caret.receiver.is_none() && caret.arg == 1 && role.is_some() {
        if role != Some(HookRole::Register) && role != Some(HookRole::Remove) {
            return None;
        }
        let callback = match value.split_once("::") {
            Some((class, method)) => Callback::Method {
                class: class.trim_start_matches('\\').into(),
                method: method.into(),
            },
            None => Callback::Function(value.trim_start_matches('\\').into()),
        };
        return Some((callback, range));
    }
    // `array( 'Class', 'method' )` / `[ $this, 'method' ]` as the second
    // argument: find the scanned call that contains the caret.
    let scan = scan::scan(src);
    let call = scan.calls.iter().find(|c| {
        c.receiver.is_none()
            && hook_function(&c.name).is_some_and(|(_, r)| r == HookRole::Register)
            && c.args
                .get(1)
                .is_some_and(|a| a.range.start <= offset && offset <= a.range.end)
    })?;
    match callback_of(call)? {
        Callback::Method { class, method } if method == value => {
            Some((Callback::Method { class, method }, range))
        }
        _ => None,
    }
}

/// Whether `root` is (inside) a WordPress installation, plugin or theme.
pub fn detect(root: &Path) -> bool {
    installation(root).is_some()
        || ["wp-content", "wp-includes"]
            .iter()
            .any(|d| root.join(d).is_dir())
        || is_plugin_or_theme(root)
        || super::composer_requires(
            root,
            &[
                "johnpbloch/wordpress",
                "johnpbloch/wordpress-core",
                "roots/wordpress",
                "roots/wordpress-no-content",
                "wpackagist-plugin/",
            ],
        )
}

/// A plugin (a root PHP file with a `Plugin Name:` header) or a theme
/// (`style.css` with `Theme Name:`).
pub fn is_plugin_or_theme(root: &Path) -> bool {
    let header = |path: &Path, key: &str| {
        std::fs::read(path).ok().is_some_and(|bytes| {
            String::from_utf8_lossy(&bytes[..bytes.len().min(8192)]).contains(key)
        })
    };
    if header(&root.join("style.css"), "Theme Name:") {
        return true;
    }
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "php"))
        .any(|p| header(&p, "Plugin Name:"))
}

/// The WordPress installation of `root`: `root` itself, an ancestor (a
/// plugin or theme inside `wp-content`), or `wordpress/` / `web/wp/` /
/// `wp/` below it (Composer installs).
pub fn installation(root: &Path) -> Option<PathBuf> {
    let is_wp = |dir: &Path| dir.join("wp-includes/version.php").is_file();
    root.ancestors()
        .find(|dir| is_wp(dir))
        .map(Path::to_path_buf)
        .or_else(|| {
            ["wordpress", "wp", "web/wp", "public/wp", "htdocs"]
                .iter()
                .map(|d| root.join(d))
                .find(|d| is_wp(d))
        })
}

/// `$wp_version` of an installation (`wp-includes/version.php`).
pub fn version(install: &Path) -> Option<String> {
    let text = std::fs::read_to_string(install.join("wp-includes/version.php")).ok()?;
    let line = text
        .lines()
        .find(|l| l.trim_start().starts_with("$wp_version"))?;
    let value = line.split(['\'', '"']).nth(1)?;
    Some(value.to_string())
}

/// The WordPress hook function names, for completion of the call itself.
pub const HOOK_FUNCTIONS: &[&str] = &[
    "add_action",
    "add_filter",
    "do_action",
    "do_action_ref_array",
    "apply_filters",
    "apply_filters_ref_array",
    "remove_action",
    "remove_filter",
    "has_action",
    "has_filter",
    "did_action",
];

#[cfg(test)]
mod tests {
    use super::*;

    const PLUGIN: &str = "<?php\n/* Plugin Name: Demo */\nadd_action( 'init', 'demo_init' );\nadd_filter( 'the_title', array( 'Demo', 'title' ), 10, 2 );\nadd_action( 'save_post_page', [ $this, 'saved' ] );\nfunction demo_init() { do_action( 'demo_ready', 1 ); }\n";
    const CORE: &str = "<?php\ndo_action( 'init' );\n$title = apply_filters( 'the_title', $title, $id );\ndo_action( \"save_post_{$post->post_type}\", $post_id, $post, $update );\n";

    fn index() -> HookIndex {
        let mut sites = scan_hooks(Path::new("/wp/demo.php"), PLUGIN);
        sites.extend(scan_hooks(Path::new("/wp/wp-includes/post.php"), CORE));
        HookIndex::new(sites)
    }

    #[test]
    fn sites_callbacks_and_dynamic_names() {
        let sites = scan_hooks(Path::new("/wp/demo.php"), PLUGIN);
        let rows: Vec<(&str, HookRole)> = sites.iter().map(|s| (s.name.as_str(), s.role)).collect();
        assert_eq!(
            rows,
            [
                ("init", HookRole::Register),
                ("the_title", HookRole::Register),
                ("save_post_page", HookRole::Register),
                ("demo_ready", HookRole::Fire)
            ]
        );
        assert_eq!(
            sites[0].callback,
            Some(Callback::Function("demo_init".into()))
        );
        assert_eq!(
            sites[1].callback,
            Some(Callback::Method {
                class: "Demo".into(),
                method: "title".into()
            })
        );
        assert_eq!(
            sites[2].callback,
            Some(Callback::Method {
                class: String::new(),
                method: "saved".into()
            })
        );
        assert_eq!(sites[0].line, 2);
        assert_eq!(&PLUGIN[sites[0].range.clone()], "init");
        let index = index();
        // add_action → do_action, and back.
        assert_eq!(
            index.declarations("init")[0].path,
            Path::new("/wp/wp-includes/post.php")
        );
        assert_eq!(index.handlers("the_title")[0].line, 3);
        // A dynamic core hook declares the concrete name.
        let declared = index.declarations("save_post_page");
        assert_eq!(declared.len(), 1);
        assert!(declared[0].dynamic && declared[0].name == "save_post_*");
        assert_eq!(index.handlers("save_post_*").len(), 1);
        let names: Vec<String> = index.names(None).into_iter().map(|n| n.0).collect();
        assert!(
            names.contains(&"demo_ready".to_string()) && names.contains(&"save_post_*".to_string())
        );
        assert!(matches("a*b*c", "a1b2c") && !matches("a*b", "ab_c") && matches("pre_*", "pre_x"));
    }

    #[test]
    fn hooks_and_callbacks_at_the_caret() {
        let at = PLUGIN.find("'the_title'").unwrap() + 3;
        let hook = hook_at(PLUGIN, at).unwrap();
        assert_eq!(
            (hook.name.as_str(), hook.role),
            ("the_title", HookRole::Register)
        );
        let at = PLUGIN.find("demo_init'").unwrap() + 2;
        assert_eq!(
            callback_at(PLUGIN, at).map(|c| c.0),
            Some(Callback::Function("demo_init".into()))
        );
        let at = PLUGIN.find("'title'").unwrap() + 2;
        assert_eq!(
            callback_at(PLUGIN, at).map(|c| c.0),
            Some(Callback::Method {
                class: "Demo".into(),
                method: "title".into()
            })
        );
        assert!(hook_at(PLUGIN, PLUGIN.find("demo_init'").unwrap()).is_none());
    }
}
