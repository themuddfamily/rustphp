//! Magento 2 and Joomla! (roadmap §8.3, *opt*): detection, Magento module
//! structure, and class references in `di.xml` / `events.xml` / layout XML
//! (preferences, plugins, types, virtual types, observers, object arguments).
pub mod di;

use std::ops::Range;
use std::path::{Path, PathBuf};

/// Whether `root` is a Magento 2 installation or module.
pub fn detect(root: &Path) -> bool {
    root.join("app/etc/di.xml").is_file()
        || (root.join("registration.php").is_file() && root.join("etc/module.xml").is_file())
        || super::composer_requires(
            root,
            &[
                "magento/framework",
                "magento/product-community-edition",
                "magento/magento2-base",
            ],
        )
}

/// A Magento module: `Vendor_Module` and its directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub dir: PathBuf,
}

/// The modules below `app/code` (and a module project's own root).
pub fn modules(root: &Path) -> Vec<Module> {
    let mut out = Vec::new();
    let mut add = |dir: PathBuf| {
        let Ok(xml) = std::fs::read_to_string(dir.join("etc/module.xml")) else {
            return;
        };
        if let Some(name) = xml
            .split("<module")
            .nth(1)
            .and_then(|m| attribute_value(m, "name"))
        {
            out.push(Module { name, dir });
        }
    };
    add(root.to_path_buf());
    for vendor in std::fs::read_dir(root.join("app/code"))
        .into_iter()
        .flatten()
        .flatten()
    {
        for module in std::fs::read_dir(vendor.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            add(module.path());
        }
    }
    out
}

fn attribute_value(tag: &str, name: &str) -> Option<String> {
    let at = tag.find(&format!("{name}=\""))? + name.len() + 2;
    let end = tag[at..].find('"')?;
    Some(tag[at..at + end].to_string())
}

/// The class named at `offset` in a Magento XML file: attributes `for`,
/// `type`, `instance`, `class`, `<type name="…">`, `<preference>`, and the
/// text of `<argument xsi:type="object">…</argument>` / `<item xsi:type="object">`.
/// Generated `\Proxy` / `\Interceptor` suffixes are dropped.
pub fn class_at(src: &str, offset: usize) -> Option<(String, Range<usize>)> {
    let offset = offset.min(src.len());
    let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '\\';
    let start = src[..offset]
        .rfind(|c: char| !is_part(c))
        .map_or(0, |i| i + 1);
    let end = src[offset..]
        .find(|c: char| !is_part(c))
        .map_or(src.len(), |i| offset + i);
    let word = &src[start..end];
    if !word.contains('\\') && !word.chars().next().is_some_and(char::is_uppercase) {
        return None;
    }
    let before = &src[..start];
    let ok = if let Some(attr) = before.strip_suffix('"') {
        // `name="…"`: which attribute, on which element.
        let attr_start = attr
            .rfind(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':' || c == '-' || c == '='))
            .map_or(0, |i| i + 1);
        let attr_name = attr[attr_start..].trim_end_matches('=');
        let element = before
            .rfind('<')
            .map(|i| {
                before[i + 1..]
                    .split(|c: char| c.is_whitespace())
                    .next()
                    .unwrap_or("")
            })
            .unwrap_or("");
        matches!(attr_name, "for" | "type" | "instance" | "class")
            || (attr_name == "name" && element == "type")
    } else if before.ends_with('>') {
        let tag_start = before.rfind('<').unwrap_or(0);
        let tag = &before[tag_start..];
        tag.contains("xsi:type=\"object\"")
    } else {
        false
    };
    if !ok {
        return None;
    }
    let class = word
        .trim_start_matches('\\')
        .trim_end_matches("\\Proxy")
        .trim_end_matches("\\Interceptor")
        .to_string();
    Some((class, start..end))
}

/// Whether `root` is a Joomla! installation or extension.
pub fn detect_joomla(root: &Path) -> bool {
    joomla_installation(root).is_some()
        || std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "xml"))
            .any(|e| {
                std::fs::read_to_string(e.path())
                    .is_ok_and(|t| t.contains("<extension") && t.contains("type=\""))
            })
}

/// The Joomla! installation of `root` (itself or an ancestor).
pub fn joomla_installation(root: &Path) -> Option<PathBuf> {
    root.ancestors()
        .find(|d| d.join("libraries/src/Version.php").is_file() && d.join("administrator").is_dir())
        .map(Path::to_path_buf)
}

/// `MAJOR.MINOR.PATCH` of a Joomla! installation.
pub fn joomla_version(install: &Path) -> Option<String> {
    let text = std::fs::read_to_string(install.join("libraries/src/Version.php")).ok()?;
    let number = |name: &str| {
        text.lines()
            .find(|l| l.contains(&format!("const {name}")))
            .and_then(|l| l.split('=').nth(1))
            .map(|v| v.trim().trim_end_matches(';').trim().to_string())
    };
    Some(format!(
        "{}.{}.{}",
        number("MAJOR_VERSION")?,
        number("MINOR_VERSION")?,
        number("PATCH_VERSION")?
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn di_xml_class_references() {
        let xml = "<config>\n  <preference for=\"Magento\\Customer\\Api\\Data\\CustomerInterface\" type=\"Vendor\\Demo\\Model\\Customer\"/>\n  <type name=\"Magento\\Catalog\\Model\\Product\">\n    <plugin name=\"demo_product\" type=\"Vendor\\Demo\\Plugin\\ProductPlugin\"/>\n    <arguments><argument name=\"logger\" xsi:type=\"object\">Psr\\Log\\LoggerInterface\\Proxy</argument></arguments>\n  </type>\n</config>\n";
        let at = |s: &str| xml.find(s).unwrap() + 3;
        assert_eq!(
            class_at(xml, at("Magento\\Customer")).unwrap().0,
            "Magento\\Customer\\Api\\Data\\CustomerInterface"
        );
        assert_eq!(
            class_at(xml, at("Vendor\\Demo\\Model")).unwrap().0,
            "Vendor\\Demo\\Model\\Customer"
        );
        assert_eq!(
            class_at(xml, at("Magento\\Catalog")).unwrap().0,
            "Magento\\Catalog\\Model\\Product"
        );
        assert_eq!(
            class_at(xml, at("Vendor\\Demo\\Plugin")).unwrap().0,
            "Vendor\\Demo\\Plugin\\ProductPlugin"
        );
        assert_eq!(
            class_at(xml, at("Psr\\Log")).unwrap().0,
            "Psr\\Log\\LoggerInterface"
        );
        // A plugin's name is not a class.
        assert!(class_at(xml, at("demo_product")).is_none());
    }

    #[test]
    fn module_layout() {
        let dir = tempfile::tempdir().unwrap();
        let module = dir.path().join("app/code/Vendor/Demo");
        std::fs::create_dir_all(module.join("etc")).unwrap();
        std::fs::write(
            module.join("etc/module.xml"),
            "<config><module name=\"Vendor_Demo\" setup_version=\"1.0.0\"/></config>",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("app/etc")).unwrap();
        std::fs::write(dir.path().join("app/etc/di.xml"), "<config/>").unwrap();
        assert!(detect(dir.path()));
        assert_eq!(
            modules(dir.path()),
            [Module {
                name: "Vendor_Demo".into(),
                dir: module
            }]
        );
        let joomla = dir.path().join("j");
        std::fs::create_dir_all(joomla.join("libraries/src")).unwrap();
        std::fs::create_dir_all(joomla.join("administrator")).unwrap();
        std::fs::write(joomla.join("libraries/src/Version.php"), "<?php\nfinal class Version {\n    public const MAJOR_VERSION = 5;\n    public const MINOR_VERSION = 2;\n    public const PATCH_VERSION = 1;\n}\n").unwrap();
        assert!(detect_joomla(&joomla));
        assert_eq!(joomla_version(&joomla).as_deref(), Some("5.2.1"));
    }
}
