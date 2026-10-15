//! Source-preserving template links shared by navigation and inspections.
use rustpy_core::{TextRange, TextSize};
use std::path::{Path, PathBuf};
#[derive(Clone, Debug)]
pub struct Link {
    pub kind: String,
    pub name: String,
    pub range: TextRange,
}
pub fn links(source: &str) -> Vec<Link> {
    if source.len() > 2 * 1024 * 1024 {
        return Vec::new();
    }
    let doc = rustpy_syntax::template::parse(source, rustpy_syntax::template::Dialect::Jinja);
    let mut out = Vec::new();
    for region in doc
        .regions
        .iter()
        .filter(|region| region.kind == rustpy_syntax::template::Kind::Statement)
        .take(8192)
    {
        let body = &source[region.content.clone()];
        let kind = body.trim().split_whitespace().next().unwrap_or("");
        if ![
            "extends", "include", "import", "from", "static", "block", "endblock", "macro",
        ]
        .contains(&kind)
        {
            continue;
        }
        let offset = region.content.start;
        if matches!(kind, "block" | "endblock" | "macro") {
            if let Some(name) = body.trim().split_whitespace().nth(1) {
                let name = name.split('(').next().unwrap_or(name);
                if let Some(start) = body.find(name) {
                    out.push(Link {
                        kind: kind.into(),
                        name: name.into(),
                        range: TextRange::new(
                            TextSize::new((offset + start) as u32),
                            TextSize::new((offset + start + name.len()) as u32),
                        ),
                    });
                }
            }
        } else {
            let Some(start) = body.find(['\'', '"']) else {
                continue;
            };
            let delimiter = body.as_bytes()[start] as char;
            let Some(end) = body[start + 1..].find(delimiter) else {
                continue;
            };
            let name = &body[start + 1..start + 1 + end];
            if safe(name) {
                out.push(Link {
                    kind: kind.into(),
                    name: name.into(),
                    range: TextRange::new(
                        TextSize::new((offset + start + 1) as u32),
                        TextSize::new((offset + start + 1 + end) as u32),
                    ),
                });
            }
        }
    }
    out
}
pub fn safe(name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['\0', '\\', ':'])
        && Path::new(name)
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
}
pub fn target<'a>(
    link: &Link,
    paths: &'a [PathBuf],
    directories: &[PathBuf],
) -> Option<&'a PathBuf> {
    if !safe(&link.name) {
        return None;
    }
    paths
        .iter()
        .filter(|path| {
            directories
                .iter()
                .any(|directory| path.starts_with(directory))
        })
        .find(|path| path.ends_with(Path::new(&link.name)))
}
#[cfg(test)]
mod fixtures {
    use super::*;
    #[test]
    fn links_keep_unicode_ranges_and_refuse_traversal() {
        let source = "π {% extends 'base.html' %}{% block content %}{% include '../secret' %}";
        let links = links(source);
        assert_eq!(links.len(), 2);
        assert_eq!(
            &source[usize::from(links[0].range.start())..usize::from(links[0].range.end())],
            "base.html"
        );
    }
}
