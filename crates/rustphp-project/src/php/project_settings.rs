//! Per-project PHP settings in `.rustphp/php.xml` (shared through VCS):
//! language level, "Synchronize with composer.json" and the project's CLI
//! interpreter. Unknown components and attributes are preserved on save, so
//! later settings (include path, runtime extensions) can share the file.

use super::language_level::PhpLanguageLevel;
use std::path::{Path, PathBuf};

const COMPONENT: &str = "PhpProjectSharedConfiguration";
const INTERPRETER_COMPONENT: &str = "PhpInterpreterSelection";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhpProjectSettings {
    /// The configured level; with `synchronize_with_composer` the detected one
    /// takes precedence while `composer.json` declares `require.php`.
    pub language_level: PhpLanguageLevel,
    pub synchronize_with_composer: bool,
    /// Name of the selected CLI interpreter (shared or project).
    pub interpreter: Option<String>,
    document: Element,
}

impl Default for PhpProjectSettings {
    fn default() -> Self {
        Self {
            language_level: PhpLanguageLevel::LATEST,
            synchronize_with_composer: true,
            interpreter: None,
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
}
