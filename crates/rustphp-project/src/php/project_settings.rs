//! Per-project PHP settings in `.rustphp/php.xml` (shared through VCS):
//! language level, "Synchronize with composer.json" and the project's CLI
//! interpreter, the include path and the PHP runtime extensions. Unknown
//! components and attributes are preserved on save.

use super::language_level::PhpLanguageLevel;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const COMPONENT: &str = "PhpProjectSharedConfiguration";
const INTERPRETER_COMPONENT: &str = "PhpInterpreterSelection";
const INCLUDE_PATH_COMPONENT: &str = "PhpIncludePathManager";
const RUNTIME_COMPONENT: &str = "PhpRuntimeConfiguration";
/// Prefix of include-path entries inside the project.
pub const PROJECT_DIR_MACRO: &str = "$PROJECT_DIR$";

/// Extensions every PHP build has; always enabled for code insight.
pub const CORE_EXTENSIONS: &[&str] = &[
    "Core",
    "date",
    "hash",
    "json",
    "pcre",
    "random",
    "Reflection",
    "SPL",
    "standard",
];

/// Bundled stub extensions offered in Settings › PHP › PHP Runtime.
pub const KNOWN_EXTENSIONS: &[&str] = &[
    "amqp",
    "apcu",
    "bcmath",
    "bz2",
    "calendar",
    "ctype",
    "curl",
    "dom",
    "exif",
    "fileinfo",
    "filter",
    "ftp",
    "gd",
    "gettext",
    "gmp",
    "iconv",
    "igbinary",
    "imagick",
    "imap",
    "intl",
    "ldap",
    "libxml",
    "mbstring",
    "memcached",
    "mongodb",
    "mysqli",
    "mysqlnd",
    "openssl",
    "pcntl",
    "pcov",
    "PDO",
    "pdo_mysql",
    "pdo_pgsql",
    "pdo_sqlite",
    "pgsql",
    "Phar",
    "posix",
    "readline",
    "redis",
    "session",
    "shmop",
    "SimpleXML",
    "soap",
    "sockets",
    "sodium",
    "sqlite3",
    "swoole",
    "sysvmsg",
    "sysvsem",
    "sysvshm",
    "tidy",
    "tokenizer",
    "xdebug",
    "xml",
    "xmlreader",
    "xmlwriter",
    "xsl",
    "yaml",
    "Zend OPcache",
    "zip",
    "zlib",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpProjectSettings {
    /// The configured level; with `synchronize_with_composer` the detected one
    /// takes precedence while `composer.json` declares `require.php`.
    pub language_level: PhpLanguageLevel,
    pub synchronize_with_composer: bool,
    /// Name of the selected CLI interpreter (shared or project).
    pub interpreter: Option<String>,
    /// Include path entries: absolute, or `$PROJECT_DIR$/…` inside the project.
    pub include_path: Vec<String>,
    /// PHP Runtime overrides: extension → enabled. Extensions without an
    /// override follow detection (interpreter `php -m`, composer `ext-*`).
    pub extensions: BTreeMap<String, bool>,
    document: Element,
}

impl Default for PhpProjectSettings {
    fn default() -> Self {
        Self {
            language_level: PhpLanguageLevel::LATEST,
            synchronize_with_composer: true,
            interpreter: None,
            include_path: Vec::new(),
            extensions: BTreeMap::new(),
            document: Element::new("project"),
        }
    }
}

pub fn settings_path(project_root: &Path) -> PathBuf {
    project_root.join(".rustphp").join("php.xml")
}

impl PhpProjectSettings {
    pub fn load(project_root: &Path) -> Self {
        std::fs::read_to_string(settings_path(project_root))
            .ok()
            .and_then(|text| Self::from_xml(&text))
            .unwrap_or_default()
    }

    pub fn save(&self, project_root: &Path) -> std::io::Result<()> {
        let path = settings_path(project_root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temp = path.with_extension("xml.tmp");
        std::fs::write(&temp, self.to_xml())?;
        std::fs::rename(temp, path)
    }

    pub fn from_xml(text: &str) -> Option<Self> {
        let document = parse(text)?;
        if document.name != "project" {
            return None;
        }
        let mut settings = Self {
            document,
            ..Self::default()
        };
        if let Some(component) = settings.document.component(COMPONENT) {
            if let Some(level) = component
                .attr("php_language_level")
                .and_then(PhpLanguageLevel::parse)
            {
                settings.language_level = level;
            }
            if let Some(sync) = component.attr("synchronize_with_composer") {
                settings.synchronize_with_composer = sync != "false";
            }
        }
        settings.interpreter = settings
            .document
            .component(INTERPRETER_COMPONENT)
            .and_then(|c| c.attr("interpreter_name"))
            .filter(|n| !n.is_empty())
            .map(str::to_string);
        if let Some(component) = settings.document.component(INCLUDE_PATH_COMPONENT) {
            settings.include_path = component
                .children
                .iter()
                .filter(|c| c.name == "include_path")
                .flat_map(|c| &c.children)
                .filter(|c| c.name == "path")
                .filter_map(|c| c.attr("value"))
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .collect();
        }
        if let Some(component) = settings.document.component(RUNTIME_COMPONENT) {
            settings.extensions = component
                .children
                .iter()
                .filter(|c| c.name == "extensions")
                .flat_map(|c| &c.children)
                .filter(|c| c.name == "extension")
                .filter_map(|c| {
                    Some((
                        c.attr("name")?.to_string(),
                        c.attr("enabled") != Some("false"),
                    ))
                })
                .collect();
        }
        Some(settings)
    }

    pub fn to_xml(&self) -> String {
        let mut document = self.document.clone();
        let component = document.component_mut(COMPONENT);
        component.set_attr("php_language_level", &self.language_level.to_string());
        component.set_attr(
            "synchronize_with_composer",
            if self.synchronize_with_composer {
                "true"
            } else {
                "false"
            },
        );
        match &self.interpreter {
            Some(name) => document
                .component_mut(INTERPRETER_COMPONENT)
                .set_attr("interpreter_name", name),
            None => document
                .children
                .retain(|c| c.name != "component" || c.attr("name") != Some(INTERPRETER_COMPONENT)),
        }
        let remove = |document: &mut Element, name: &str| {
            document
                .children
                .retain(|c| c.name != "component" || c.attr("name") != Some(name))
        };
        if self.include_path.is_empty() {
            remove(&mut document, INCLUDE_PATH_COMPONENT);
        } else {
            let mut list = Element::new("include_path");
            for path in &self.include_path {
                let mut entry = Element::new("path");
                entry.set_attr("value", path);
                list.children.push(entry);
            }
            let component = document.component_mut(INCLUDE_PATH_COMPONENT);
            component.children.retain(|c| c.name != "include_path");
            component.children.push(list);
        }
        if self.extensions.is_empty() {
            remove(&mut document, RUNTIME_COMPONENT);
        } else {
            let mut list = Element::new("extensions");
            for (name, enabled) in &self.extensions {
                let mut entry = Element::new("extension");
                entry.set_attr("name", name);
                entry.set_attr("enabled", if *enabled { "true" } else { "false" });
                list.children.push(entry);
            }
            let component = document.component_mut(RUNTIME_COMPONENT);
            component.children.retain(|c| c.name != "extensions");
            component.children.push(list);
        }
        let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        document.write(&mut out, 0);
        out
    }

    /// The level from `composer.json` when synchronisation is on and the
    /// file declares `require.php`.
    pub fn composer_level(&self, project_root: &Path) -> Option<PhpLanguageLevel> {
        if !self.synchronize_with_composer {
            return None;
        }
        detect_composer_level(project_root)
    }

    /// The level analysis uses.
    pub fn effective_level(&self, project_root: &Path) -> PhpLanguageLevel {
        self.composer_level(project_root)
            .unwrap_or(self.language_level)
    }

    /// Include path entries as absolute directories.
    pub fn include_path_dirs(&self, project_root: &Path) -> Vec<PathBuf> {
        self.include_path
            .iter()
            .map(|entry| match entry.strip_prefix(PROJECT_DIR_MACRO) {
                Some(rest) => {
                    let mut path = project_root.to_path_buf();
                    for part in rest.split(['/', '\\']).filter(|p| !p.is_empty()) {
                        path.push(part);
                    }
                    path
                }
                None => PathBuf::from(entry),
            })
            .collect()
    }

    /// Adds a directory (stored with `$PROJECT_DIR$` inside the project);
    /// false when it is listed already.
    pub fn add_include_path(&mut self, project_root: &Path, dir: &Path) -> bool {
        let entry = match dir.strip_prefix(project_root) {
            Ok(rest) => {
                let rest: Vec<String> = rest
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect();
                if rest.is_empty() {
                    PROJECT_DIR_MACRO.to_string()
                } else {
                    format!("{PROJECT_DIR_MACRO}/{}", rest.join("/"))
                }
            }
            Err(_) => dir.to_string_lossy().into_owned(),
        };
        if self.include_path.contains(&entry) {
            return false;
        }
        self.include_path.push(entry);
        true
    }

    /// "Add from composer": the `include-path` entries of `composer.json` and
    /// the installed package directories under `vendor`. Returns how many
    /// entries were added.
    pub fn add_include_path_from_composer(&mut self, project_root: &Path) -> usize {
        let Some(autoload) = super::composer_autoload::ComposerAutoload::load(project_root) else {
            return 0;
        };
        let mut dirs = autoload.include_path.clone();
        dirs.extend(
            super::composer_autoload::installed_package_dirs(&autoload.vendor_dir)
                .into_iter()
                .map(|(_, dir)| dir),
        );
        dirs.into_iter()
            .filter(|dir| self.add_include_path(project_root, dir))
            .count()
    }

    /// Extensions code insight uses: the core ones, those detected (interpreter
    /// `php -m`, composer `ext-*`), adjusted by the PHP Runtime overrides.
    pub fn effective_extensions(&self, detected: &[String]) -> BTreeSet<String> {
        let mut out: BTreeSet<String> = CORE_EXTENSIONS.iter().map(|e| e.to_string()).collect();
        out.extend(detected.iter().cloned());
        for (name, enabled) in &self.extensions {
            if *enabled {
                out.insert(name.clone());
            } else if !CORE_EXTENSIONS.contains(&name.as_str()) {
                out.remove(name);
            }
        }
        out
    }

    /// Stores the detected composer level (after `composer.json` changed);
    /// returns whether the stored level changed.
    pub fn synchronize(&mut self, project_root: &Path) -> bool {
        match self.composer_level(project_root) {
            Some(level) if level != self.language_level => {
                self.language_level = level;
                true
            }
            _ => false,
        }
    }
}

/// The level `composer.json` `require.php` allows, whatever the sync option.
pub fn detect_composer_level(project_root: &Path) -> Option<PhpLanguageLevel> {
    let text = std::fs::read_to_string(project_root.join("composer.json")).ok()?;
    PhpLanguageLevel::from_composer_json(&text)
}

/// A minimal XML element: attributes and child elements (text is dropped).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Element>,
}

impl Element {
    fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }
    fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    fn set_attr(&mut self, key: &str, value: &str) {
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value.into(),
            None => self.attrs.push((key.into(), value.into())),
        }
    }
    fn component(&self, name: &str) -> Option<&Element> {
        self.children
            .iter()
            .find(|c| c.name == "component" && c.attr("name") == Some(name))
    }
    fn component_mut(&mut self, name: &str) -> &mut Element {
        let index = match self
            .children
            .iter()
            .position(|c| c.name == "component" && c.attr("name") == Some(name))
        {
            Some(index) => index,
            None => {
                let mut component = Element::new("component");
                component.set_attr("name", name);
                self.children.push(component);
                self.children.len() - 1
            }
        };
        &mut self.children[index]
    }
    fn write(&self, out: &mut String, depth: usize) {
        out.push_str(&"  ".repeat(depth));
        out.push('<');
        out.push_str(&self.name);
        for (key, value) in &self.attrs {
            out.push_str(&format!(" {key}=\"{}\"", escape(value)));
        }
        if self.children.is_empty() {
            out.push_str(" />\n");
            return;
        }
        out.push_str(">\n");
        for child in &self.children {
            child.write(out, depth + 1);
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(&format!("</{}>\n", self.name));
    }
}

fn escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Parses the element tree of a small settings document. Returns `None` on
/// malformed input rather than guessing.
fn parse(text: &str) -> Option<Element> {
    let mut stack: Vec<Element> = Vec::new();
    let mut rest = text;
    let mut root = None;
    while let Some(start) = rest.find('<') {
        rest = &rest[start..];
        if rest.starts_with("<?") {
            rest = &rest[rest.find("?>")? + 2..];
        } else if rest.starts_with("<!--") {
            rest = &rest[rest.find("-->")? + 3..];
        } else if rest.starts_with("<![CDATA[") {
            rest = &rest[rest.find("]]>")? + 3..];
        } else if rest.starts_with("<!") {
            rest = &rest[rest.find('>')? + 1..];
        } else if let Some(close) = rest.strip_prefix("</") {
            let end = close.find('>')?;
            let name = close[..end].trim();
            let element = stack.pop()?;
            if element.name != name {
                return None;
            }
            match stack.last_mut() {
                Some(parent) => parent.children.push(element),
                None => root = Some(element),
            }
            rest = &close[end + 1..];
        } else {
            let (element, self_closing, after) = parse_tag(&rest[1..])?;
            rest = after;
            if self_closing {
                match stack.last_mut() {
                    Some(parent) => parent.children.push(element),
                    None => root = Some(element),
                }
            } else {
                stack.push(element);
            }
        }
    }
    if stack.is_empty() {
        root
    } else {
        None
    }
}

fn parse_tag(text: &str) -> Option<(Element, bool, &str)> {
    let name_end = text.find(|c: char| c.is_whitespace() || c == '>' || c == '/')?;
    let mut element = Element::new(&text[..name_end]);
    if element.name.is_empty() {
        return None;
    }
    let mut rest = &text[name_end..];
    loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            return Some((element, true, after));
        }
        if let Some(after) = rest.strip_prefix('>') {
            return Some((element, false, after));
        }
        let eq = rest.find('=')?;
        let key = rest[..eq].trim().to_string();
        rest = rest[eq + 1..].trim_start();
        let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let value_end = rest[1..].find(quote)? + 1;
        element.attrs.push((key, unescape(&rest[1..value_end])));
        rest = &rest[value_end + 1..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_unknown_components() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- shared -->
<project version="4">
  <component name="PhpIncludePathManager">
    <include_path>
      <path value="$PROJECT_DIR$/vendor/a &amp; b" />
    </include_path>
  </component>
  <component name="PhpProjectSharedConfiguration" php_language_level="7.4" synchronize_with_composer="false" extra='x' />
</project>
"#;
        let mut settings = PhpProjectSettings::from_xml(text).unwrap();
        assert_eq!(settings.language_level, PhpLanguageLevel::Php74);
        assert!(!settings.synchronize_with_composer);
        settings.language_level = PhpLanguageLevel::Php82;
        settings.interpreter = Some("PHP <8.4>".into());
        let xml = settings.to_xml();
        assert!(
            xml.contains(r#"<path value="$PROJECT_DIR$/vendor/a &amp; b" />"#),
            "{xml}"
        );
        assert!(xml.contains(r#"php_language_level="8.2""#));
        assert!(xml.contains(r#"extra="x""#));
        let again = PhpProjectSettings::from_xml(&xml).unwrap();
        assert_eq!(again.interpreter.as_deref(), Some("PHP <8.4>"));
        assert_eq!(again.to_xml(), xml);
        assert!(PhpProjectSettings::from_xml("<project><a></b></project>").is_none());
        assert!(PhpProjectSettings::from_xml("<other/>").is_none());
    }

    #[test]
    fn composer_synchronisation_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut settings = PhpProjectSettings::load(root);
        assert_eq!(settings, PhpProjectSettings::default());
        std::fs::write(
            root.join("composer.json"),
            r#"{"require":{"php":">=8.1 <8.4"}}"#,
        )
        .unwrap();
        assert_eq!(settings.effective_level(root), PhpLanguageLevel::Php81);
        assert!(settings.synchronize(root));
        assert!(!settings.synchronize(root));
        settings.save(root).unwrap();
        let loaded = PhpProjectSettings::load(root);
        assert_eq!(loaded.language_level, PhpLanguageLevel::Php81);
        assert!(loaded.synchronize_with_composer);
        let mut manual = loaded;
        manual.synchronize_with_composer = false;
        manual.language_level = PhpLanguageLevel::Php56;
        assert_eq!(manual.effective_level(root), PhpLanguageLevel::Php56);
    }

    #[test]
    fn include_path_and_runtime_extensions_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("vendor/composer")).unwrap();
        std::fs::write(
            root.join("composer.json"),
            r#"{"include-path":["lib/"],"require":{"ext-intl":"*"}}"#,
        )
        .unwrap();
        std::fs::write(
            root.join("vendor/composer/installed.json"),
            r#"{"packages":[{"name":"psr/log","install-path":"../psr/log"}]}"#,
        )
        .unwrap();
        let mut settings = PhpProjectSettings::default();
        assert_eq!(settings.add_include_path_from_composer(root), 2);
        assert_eq!(settings.add_include_path_from_composer(root), 0);
        assert!(settings.add_include_path(root, Path::new("/usr/share/php")));
        assert_eq!(
            settings.include_path,
            [
                "$PROJECT_DIR$/lib",
                "$PROJECT_DIR$/vendor/psr/log",
                "/usr/share/php"
            ]
        );
        assert_eq!(
            settings.include_path_dirs(root)[1],
            root.join("vendor").join("psr").join("log")
        );
        settings.extensions.insert("xdebug".into(), false);
        settings.extensions.insert("redis".into(), true);
        settings.extensions.insert("json".into(), false);
        settings.save(root).unwrap();
        let loaded = PhpProjectSettings::load(root);
        assert_eq!(loaded.include_path, settings.include_path);
        assert_eq!(loaded.extensions, settings.extensions);
        let detected = vec!["intl".to_string(), "xdebug".to_string()];
        let effective = loaded.effective_extensions(&detected);
        assert!(effective.contains("intl") && effective.contains("redis"));
        assert!(!effective.contains("xdebug"));
        assert!(effective.contains("json"), "core extensions stay on");
        // Clearing removes the components.
        let mut cleared = loaded;
        cleared.include_path.clear();
        cleared.extensions.clear();
        let xml = cleared.to_xml();
        assert!(
            !xml.contains(INCLUDE_PATH_COMPONENT) && !xml.contains(RUNTIME_COMPONENT),
            "{xml}"
        );
    }
}
