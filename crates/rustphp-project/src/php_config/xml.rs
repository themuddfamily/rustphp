//! XML configuration files of PHP tools: `phpunit.xml(.dist)`,
//! `psalm.xml(.dist)` and `phpcs.xml(.dist)` / `.phpcs.xml(.dist)` get their
//! XSD (the document's `xsi:noNamespaceSchemaLocation`, else the schema the
//! tool installs under `vendor/`) for the IDE's XML schema completion.

use std::path::{Path, PathBuf};

/// The tool a configuration file belongs to.
pub fn tool_of(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let base = name.strip_suffix(".dist").unwrap_or(&name);
    match base {
        "phpunit.xml" => Some("phpunit"),
        "psalm.xml" => Some("psalm"),
        "phpcs.xml" | ".phpcs.xml" | "ruleset.xml" => Some("phpcs"),
        _ => None,
    }
}

/// Whether `path` is an XML configuration file with a `.dist` suffix
/// (`phpunit.xml.dist`): XML despite its extension.
pub fn is_xml_dist(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".xml.dist"))
}

/// The value of `xsi:noNamespaceSchemaLocation` in the root element.
pub fn declared_schema(source: &str) -> Option<String> {
    let head: String = source.chars().take(4096).collect();
    let at = head.find("noNamespaceSchemaLocation")?;
    let rest = head[at..].split_once('=')?.1.trim_start();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let value = rest[1..].split(quote).next()?;
    (!value.is_empty()).then(|| value.to_string())
}

/// The schema of a PHP tool configuration file: the declared location
/// (relative to the file, or a URL), else the XSD the tool ships in
/// `vendor/` when it is installed. `None` for other files.
pub fn schema_for(source: &str, path: &Path) -> Option<String> {
    let tool = tool_of(path)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    if let Some(declared) = declared_schema(source) {
        if declared.contains("://") {
            return Some(declared);
        }
        return Some(dir.join(declared).to_string_lossy().into_owned());
    }
    let candidates: &[&str] = match tool {
        "phpunit" => &["vendor/phpunit/phpunit/phpunit.xsd"],
        "psalm" => &["vendor/vimeo/psalm/config.xsd"],
        _ => &["vendor/squizlabs/php_codesniffer/phpcs.xsd"],
    };
    candidates
        .iter()
        .map(|c| dir.join(c))
        .find(|p: &PathBuf| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_declared_and_vendor_schemas() {
        assert_eq!(tool_of(Path::new("/p/phpunit.xml.dist")), Some("phpunit"));
        assert_eq!(tool_of(Path::new("/p/.phpcs.xml")), Some("phpcs"));
        assert_eq!(tool_of(Path::new("/p/pom.xml")), None);
        assert!(is_xml_dist(Path::new("/p/phpunit.xml.dist")));
        let src = r#"<?xml version="1.0"?>
<phpunit xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:noNamespaceSchemaLocation="vendor/phpunit/phpunit/phpunit.xsd" bootstrap="vendor/autoload.php">"#;
        assert_eq!(
            declared_schema(src).as_deref(),
            Some("vendor/phpunit/phpunit/phpunit.xsd")
        );
        assert_eq!(
            schema_for(src, Path::new("/p/phpunit.xml")).as_deref(),
            Some("/p/vendor/phpunit/phpunit/phpunit.xsd")
        );
        let url = r#"<psalm xsi:noNamespaceSchemaLocation='https://getpsalm.org/schema/config'>"#;
        assert_eq!(
            schema_for(url, Path::new("/p/psalm.xml")).as_deref(),
            Some("https://getpsalm.org/schema/config")
        );
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("vendor/squizlabs/php_codesniffer")).unwrap();
        std::fs::write(
            dir.path()
                .join("vendor/squizlabs/php_codesniffer/phpcs.xsd"),
            "<xs:schema/>",
        )
        .unwrap();
        assert!(schema_for("<ruleset>", &dir.path().join("phpcs.xml.dist"))
            .unwrap()
            .ends_with("phpcs.xsd"));
        assert_eq!(schema_for("<ruleset>", &dir.path().join("psalm.xml")), None);
    }
}
