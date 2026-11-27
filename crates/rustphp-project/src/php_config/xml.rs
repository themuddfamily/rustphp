//! XML configuration files of PHP tools: `phpunit.xml(.dist)`,
//! `psalm.xml(.dist)` and `phpcs.xml(.dist)` / `.phpcs.xml(.dist)` get their
//! XSD (the document's `xsi:noNamespaceSchemaLocation`, else the schema the
//! tool installs under `vendor/`) for completion and local XSD validation.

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
/// `dir` joined with a `/`-separated relative path, one segment at a time, so the result
/// uses the platform's separator (`C:\p\vendor\phpunit\…`, not `C:\p\vendor/phpunit/…`).
fn join_relative(dir: &Path, relative: &str) -> PathBuf {
    if Path::new(relative).is_absolute() {
        return PathBuf::from(relative);
    }
    let mut path = dir.to_path_buf();
    for segment in relative
        .split(['/', '\\'])
        .filter(|s| !s.is_empty() && *s != ".")
    {
        path.push(segment);
    }
    path
}

pub fn schema_for(source: &str, path: &Path) -> Option<String> {
    let tool = tool_of(path)?;
    let dir = path.parent().unwrap_or(Path::new("."));
    if let Some(declared) = declared_schema(source) {
        if declared.contains("://") {
            return Some(declared);
        }
        return Some(join_relative(dir, &declared).to_string_lossy().into_owned());
    }
    let candidates: &[&str] = match tool {
        "phpunit" => &["vendor/phpunit/phpunit/phpunit.xsd"],
        "psalm" => &["vendor/vimeo/psalm/config.xsd"],
        _ => &["vendor/squizlabs/php_codesniffer/phpcs.xsd"],
    };
    candidates
        .iter()
        .map(|c| join_relative(dir, c))
        .find(|p: &PathBuf| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Resolve an XSD for local, offline validation. The explicit path takes
/// precedence; otherwise PHP tool configurations use their completion schema.
/// Remote schemas remain available for completion but must not be fetched by
/// xmllint (including redirects or imported schemas).
pub fn validation_schema(source: &str, document: &Path, explicit: &str) -> Result<PathBuf, String> {
    let explicit = explicit.trim();
    let inferred = explicit.is_empty();
    let schema = if inferred {
        schema_for(source, document)
            .ok_or("No local XSD found; set an XSD path or install the tool's vendor schema")?
    } else {
        explicit.to_owned()
    };
    // `C:\x.xsd` parses as a URL with the scheme `c`: a one-letter scheme is a drive.
    let path = if let Some(url) = url::Url::parse(&schema)
        .ok()
        .filter(|url| url.scheme().len() > 1)
    {
        if url.scheme() != "file" {
            return Err(format!(
                "Cannot validate against remote XSD ({schema}); download it and select a local file"
            ));
        }
        url.to_file_path()
            .map_err(|_| "Invalid local XSD file URL".to_string())?
    } else {
        let path = Path::new(&schema);
        if path.is_absolute() || inferred {
            path.to_path_buf()
        } else {
            document.parent().unwrap_or(Path::new(".")).join(path)
        }
    };
    if !path.is_file() {
        return Err(format!("XSD file not found: {}", path.display()));
    }
    path.canonicalize()
        .map(|canonical| {
            // Windows' `\\?\C:\…` form is for the OS; tools and messages get `C:\…`.
            PathBuf::from(
                crate::php::remote::without_verbatim_prefix(&canonical.to_string_lossy()).as_ref(),
            )
        })
        .map_err(|error| format!("Cannot resolve XSD {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_paths::{abs, abs_str};

    #[test]
    fn finds_declared_and_vendor_schemas() {
        assert_eq!(tool_of(&abs("/p/phpunit.xml.dist")), Some("phpunit"));
        assert_eq!(tool_of(&abs("/p/.phpcs.xml")), Some("phpcs"));
        assert_eq!(tool_of(&abs("/p/pom.xml")), None);
        assert!(is_xml_dist(&abs("/p/phpunit.xml.dist")));
        let src = r#"<?xml version="1.0"?>
<phpunit xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
         xsi:noNamespaceSchemaLocation="vendor/phpunit/phpunit/phpunit.xsd" bootstrap="vendor/autoload.php">"#;
        assert_eq!(
            declared_schema(src).as_deref(),
            Some("vendor/phpunit/phpunit/phpunit.xsd")
        );
        assert_eq!(
            schema_for(src, &abs("/p/phpunit.xml")).as_deref(),
            Some(abs_str("/p/vendor/phpunit/phpunit/phpunit.xsd").as_str())
        );
        let url = r#"<psalm xsi:noNamespaceSchemaLocation='https://getpsalm.org/schema/config'>"#;
        assert_eq!(
            schema_for(url, &abs("/p/psalm.xml")).as_deref(),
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

    #[test]
    fn offline_validation_resolves_declared_vendor_and_explicit_schemas() {
        let dir = tempfile::tempdir().unwrap();
        for (name, vendor, root) in [
            (
                "phpunit.xml.dist",
                "vendor/phpunit/phpunit/phpunit.xsd",
                "phpunit",
            ),
            ("psalm.xml", "vendor/vimeo/psalm/config.xsd", "psalm"),
            (
                "phpcs.xml",
                "vendor/squizlabs/php_codesniffer/phpcs.xsd",
                "ruleset",
            ),
        ] {
            let document = dir.path().join(name);
            let schema = dir.path().join(vendor);
            std::fs::create_dir_all(schema.parent().unwrap()).unwrap();
            std::fs::write(
                &schema,
                format!(r###"<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="{root}"><xs:complexType><xs:attribute name="version" type="xs:integer" use="required"/><xs:anyAttribute namespace="##other" processContents="lax"/></xs:complexType></xs:element></xs:schema>"###),
            )
            .unwrap();
            let declared = format!(
                r#"<{root} xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="{vendor}" version="1"/>"#
            );
            assert_eq!(validation_schema(&declared, &document, "").unwrap(), schema);
            assert_eq!(
                validation_schema(&format!("<{root}/>"), &document, "").unwrap(),
                schema
            );
            assert_eq!(validation_schema("", &document, vendor).unwrap(), schema);
            let url = url::Url::from_file_path(&schema).unwrap();
            assert_eq!(
                validation_schema("", &document, url.as_str()).unwrap(),
                schema
            );
            assert!(
                validation_schema("", &document, "https://example.com/config.xsd")
                    .unwrap_err()
                    .contains("remote XSD")
            );
            assert!(validation_schema("", &document, "missing.xsd")
                .unwrap_err()
                .contains("not found"));

            // Execute real XSD constraints when xmllint is installed, not just
            // well-formedness: required attributes and integer types differ.
            if which::which("xmllint").is_ok() {
                for (xml, valid) in [
                    (declared.clone(), true),
                    (format!(r#"<{root} version="oops"/>"#), false),
                    (format!("<{root}/>"), false),
                ] {
                    let output = std::process::Command::new("xmllint")
                        .args(["--nonet", "--noout", "--schema"])
                        .arg(&schema)
                        .arg("-")
                        .stdin(std::process::Stdio::piped())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::piped())
                        .spawn()
                        .unwrap();
                    let mut child = output;
                    use std::io::Write;
                    child
                        .stdin
                        .take()
                        .unwrap()
                        .write_all(xml.as_bytes())
                        .unwrap();
                    let result = child.wait_with_output().unwrap();
                    assert_eq!(
                        result.status.success(),
                        valid,
                        "{}: {}",
                        name,
                        String::from_utf8_lossy(&result.stderr)
                    );
                }
            }
        }
    }
}
