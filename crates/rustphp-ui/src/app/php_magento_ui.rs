//! Pure Magento gutter adapter. App owns background capture, generation keys,
//! settings, registration and checked navigation; no filesystem reads per glyph.
use rustphp_core::{TextRange, TextSize};
use rustphp_semantic::{
    features::Location,
    php::cms::magento::di::{Kind, Snapshot},
};
use std::sync::Arc;
#[derive(Clone, Debug)]
pub(super) struct Link {
    pub location: Location,
    /// Original XML host baseline; navigation must refuse a stale destination.
    pub baseline: Arc<str>,
    pub subject: String,
    pub implementation: String,
    pub kind: Kind,
    pub module: Option<String>,
    pub area: String,
    pub certain: bool,
}
#[derive(Clone, Debug)]
pub(super) struct Marker {
    pub offset: TextSize,
    pub links: Vec<Link>,
}
/// `ancestors` must come from the same captured PHP index generation. The
/// adapter preserves XML baselines/ranges and emits no fabricated PHP offsets.
pub(super) fn markers(
    snapshot: &Snapshot,
    source: &str,
    mut ancestors: impl FnMut(&str) -> Vec<String>,
) -> Vec<Marker> {
    let mut markers = Vec::new();
    for symbol in rustphp_index::php::scan(source)
        .symbols
        .into_iter()
        .filter(|s| s.kind.is_class_like())
    {
        let mut links = Vec::new();
        for relation in snapshot.for_class(&symbol.fqn, &ancestors(&symbol.fqn)) {
            // `<plugin name="…" type="…"/>` puts the declaration and the
            // implementation reference on one line: one popup row, not two.
            let line_of = |site: &rustphp_semantic::php::cms::magento::di::Site| {
                snapshot.sources.get(&site.path).map(|text| {
                    text[..site.range.start.min(text.len())]
                        .bytes()
                        .filter(|b| *b == b'\n')
                        .count()
                })
            };
            let implementation = relation.implementation_site.iter().filter(|site| {
                !relation.declarations.iter().any(|declaration| {
                    declaration.path == site.path && line_of(declaration) == line_of(site)
                })
            });
            for site in relation.declarations.iter().chain(implementation) {
                let Some(baseline) = snapshot.sources.get(&site.path) else {
                    continue;
                };
                if baseline.get(site.range.clone()).is_none() || site.range.end > u32::MAX as usize
                {
                    continue;
                }
                let location = Location {
                    path: site.path.clone(),
                    range: TextRange::new(
                        TextSize::new(site.range.start as u32),
                        TextSize::new(site.range.end as u32),
                    ),
                    is_stub: false,
                };
                if links.iter().any(|link: &Link| {
                    link.location == location
                        && link.area == relation.area
                        && link.kind == relation.kind
                }) {
                    continue;
                }
                links.push(Link {
                    location,
                    baseline: baseline.clone(),
                    subject: relation.subject.clone(),
                    implementation: relation.implementation.clone(),
                    kind: relation.kind.clone(),
                    module: relation.module.clone(),
                    area: relation.area.clone(),
                    certain: relation.certain,
                });
            }
        }
        if !links.is_empty() {
            markers.push(Marker {
                offset: TextSize::new(symbol.start),
                links,
            });
        }
    }
    markers
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn class_markers_keep_xml_host_ranges_and_inherited_metadata() {
        let path = std::path::PathBuf::from("/project/etc/di.xml");
        let text: Arc<str> = Arc::from("<plugin name='log'/>");
        let start = text.find("log").unwrap();
        let mut snapshot = Snapshot::default();
        snapshot.sources.insert(path.clone(), text.clone());
        snapshot
            .relations
            .push(rustphp_semantic::php::cms::magento::di::Relation {
                subject: "App\\Base".into(),
                implementation: "App\\Logger".into(),
                kind: Kind::Plugin {
                    name: "log".into(),
                    disabled: true,
                    sort_order: Some(9),
                },
                area: "frontend".into(),
                module: Some("App_Log".into()),
                certain: true,
                subject_site: rustphp_semantic::php::cms::magento::di::Site {
                    path: path.clone(),
                    range: start..start + 3,
                },
                implementation_site: None,
                declarations: vec![rustphp_semantic::php::cms::magento::di::Site {
                    path: path.clone(),
                    range: start..start + 3,
                }],
            });
        let markers = markers(
            &snapshot,
            "<?php namespace App; class Child extends Base {} class Logger {}",
            |name| {
                if name == "App\\Child" {
                    vec!["App\\Base".into()]
                } else {
                    vec![]
                }
            },
        );
        assert_eq!(markers.len(), 2);
        assert_eq!(&markers[0].links[0].baseline[start..start + 3], "log");
        assert_eq!(markers[0].links[0].location.path, path);
        assert_eq!(markers[0].links[0].area, "frontend");
    }

    #[test]
    fn one_line_plugin_element_is_one_row_but_split_elements_keep_both_targets() {
        use rustphp_semantic::php::cms::magento::di::{Relation, Site};
        let path = std::path::PathBuf::from("/project/etc/di.xml");
        let relation = |text: &str| {
            let name = text.find("audit").unwrap();
            let class = text.find("App\\Audit").unwrap();
            let mut snapshot = Snapshot::default();
            snapshot.sources.insert(path.clone(), Arc::from(text));
            snapshot.relations.push(Relation {
                subject: "App\\Subject".into(),
                implementation: "App\\Audit".into(),
                kind: Kind::Plugin {
                    name: "audit".into(),
                    disabled: false,
                    sort_order: None,
                },
                area: String::new(),
                module: None,
                certain: true,
                subject_site: Site {
                    path: path.clone(),
                    range: 0..1,
                },
                implementation_site: Some(Site {
                    path: path.clone(),
                    range: class..class + 9,
                }),
                declarations: vec![Site {
                    path: path.clone(),
                    range: name..name + 5,
                }],
            });
            markers(
                &snapshot,
                "<?php namespace App; class Subject {}",
                |_| vec![],
            )[0]
            .links
            .len()
        };
        assert_eq!(relation("<plugin name='audit' type='App\\Audit'/>"), 1);
        assert_eq!(
            relation("<plugin name='audit'\n        type='App\\Audit'/>"),
            2
        );
    }
}
