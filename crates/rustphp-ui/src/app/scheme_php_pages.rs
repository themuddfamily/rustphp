//! Version-pinned rustphp color-settings examples with native RustPHP
//! lexical styles and descriptor-proven semantic marker overlays.
mod demo_markup;
use super::IdeApp;
use demo_markup::Segment;
use rustphp_core::{TextRange, TextSize};
use rustphp_highlight::{
    php_attribute_page, php_attribute_tag, HighlightTag, PhpSchemePage, GENERAL_ATTRIBUTE_KEYS,
    PHP_REFERENCE_ATTRIBUTE_KEYS,
};
use std::{collections::BTreeMap, sync::OnceLock};

/// Inspection-driven attributes shown on the PHP page below the reference IDE's
/// pinned lexical catalogue: a native sample re-tagged the way the editor
/// paints unused, deprecated, unresolved and `@internal` symbols.
const SEMANTIC_DEMO: &str = "<?php\nuse App\\Unused;\nuse Acme\\Lib\\Thing;\n\n$x = 1;\nlegacy();\nnew Thing();\nmissing_fn();\n";

/// Sorted, disjoint `(range, attribute)` pairs.
type Attributed = Vec<(TextRange, HighlightTag)>;

/// `(range, attribute)` pairs of [`SEMANTIC_DEMO`]: replacements first,
/// then the background overlays.
fn semantic_demo_ranges() -> (Attributed, Attributed) {
    let at = |needle: &str, from: &str| {
        let base = SEMANTIC_DEMO.find(from).expect("demo text");
        let start = base + SEMANTIC_DEMO[base..].find(needle).expect("demo text");
        TextRange::at(
            TextSize::new(start as u32),
            TextSize::new(needle.len() as u32),
        )
    };
    (
        vec![
            (at("App\\Unused", "use "), HighlightTag::Unused),
            (at("$x", "$x"), HighlightTag::Unused),
            (at("legacy", "legacy"), HighlightTag::Deprecated),
            (at("missing_fn", "missing_fn"), HighlightTag::UnknownSymbol),
        ],
        vec![(at("Thing", "new "), HighlightTag::Warning)],
    )
}

fn semantic_demo() -> &'static RenderedDemo {
    static DEMO: OnceLock<RenderedDemo> = OnceLock::new();
    DEMO.get_or_init(|| {
        use crate::editor::diag_style::{overlay_segments, with_semantic};
        let (ranges, overlays) = semantic_demo_ranges();
        let spans = with_semantic(rustphp_highlight::highlight_php(SEMANTIC_DEMO), &ranges);
        let mut segments = Vec::new();
        let mut cursor = TextSize::new(0);
        let end = TextSize::new(SEMANTIC_DEMO.len() as u32);
        let mut push = |range: TextRange, foreground: Option<HighlightTag>| {
            for (piece, background) in overlay_segments(&overlays, range) {
                segments.push(Segment {
                    range: piece,
                    foreground,
                    background,
                });
            }
        };
        for span in spans.iter().filter(|span| span.range.end() <= end) {
            if span.range.start() > cursor {
                push(TextRange::new(cursor, span.range.start()), None);
            }
            if span.range.start() >= cursor {
                push(span.range, Some(span.tag));
                cursor = span.range.end();
            }
        }
        if cursor < end {
            push(TextRange::new(cursor, end), None);
        }
        RenderedDemo {
            text: SEMANTIC_DEMO,
            segments,
        }
    })
}

// RustPHP's own samples (scheme_php_pages/demo/). They exercise at least the
// attributes the reference colour pages do (`demo_coverage` in the provenance);
// the reference demo text itself is not distributed.
const PHP_MARKUP: &str = include_str!("scheme_php_pages/demo/php.markup.php");
const BLADE_DEMO: &str = include_str!("scheme_php_pages/demo/blade.blade.php");
const TWIG_DEMO: &str = include_str!("scheme_php_pages/demo/twig.twig");
/// The PHP sample without its markers. The reference registers one combined
/// PHP/PHPDoc page; RustPHP's PHPDoc page shows the same sample.
pub(super) fn php_demo() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        demo_markup::parse(PHP_MARKUP, &marker_bindings())
            .map(|parsed| parsed.text)
            .unwrap_or_else(|_| PHP_MARKUP.to_owned())
    })
}
const MARKER_DATA: &str = include_str!("scheme_php_pages/reference/php-marker-map.json");
#[cfg(test)]
const REFERENCE_DESCRIPTORS: &str =
    include_str!("scheme_php_pages/reference/attribute-descriptors.json");
const PROVENANCE: &str = include_str!("scheme_php_pages/reference/provenance.json");
#[derive(serde::Deserialize)]
struct MarkerDescriptor {
    external_name: String,
}
fn marker_bindings() -> Vec<(&'static str, Option<HighlightTag>)> {
    static DATA: OnceLock<BTreeMap<String, MarkerDescriptor>> = OnceLock::new();
    DATA.get_or_init(|| {
        serde_json::from_str(MARKER_DATA).expect("committed color-page marker data")
    })
    .iter()
    .map(|(name, descriptor)| (name.as_str(), php_attribute_tag(&descriptor.external_name)))
    .collect()
}
fn reference_manifest() -> &'static serde_json::Value {
    static DATA: OnceLock<serde_json::Value> = OnceLock::new();
    DATA.get_or_init(|| serde_json::from_str(PROVENANCE).expect("committed color-page provenance"))
}
struct RenderedDemo {
    text: &'static str,
    segments: Vec<Segment>,
}
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum LanguagePage {
    Php,
    PhpDoc,
    Blade,
    Twig,
}
impl LanguagePage {
    fn title(self) -> &'static str {
        match self {
            Self::Php => "PHP",
            Self::PhpDoc => "PHPDoc",
            Self::Blade => "Blade",
            Self::Twig => "Twig",
        }
    }
    fn demo(self) -> &'static str {
        match self {
            Self::Php | Self::PhpDoc => php_demo(),
            Self::Blade => BLADE_DEMO,
            Self::Twig => TWIG_DEMO,
        }
    }
    fn rendered(self) -> &'static RenderedDemo {
        static PHP: OnceLock<RenderedDemo> = OnceLock::new();
        static BLADE: OnceLock<RenderedDemo> = OnceLock::new();
        static TWIG: OnceLock<RenderedDemo> = OnceLock::new();
        let cache = match self {
            Self::Php | Self::PhpDoc => &PHP,
            Self::Blade => &BLADE,
            Self::Twig => &TWIG,
        };
        cache.get_or_init(|| {
            let text = self.demo();
            let parsed = if matches!(self, Self::Php | Self::PhpDoc) {
                demo_markup::parse(PHP_MARKUP, &marker_bindings())
                    .ok()
                    .filter(|p| p.text == text)
            } else {
                None
            };
            // On corrupt developer reference data preserve exact plain source;
            // never display stripped text with offsets from a different sample.
            let parsed = parsed.unwrap_or_else(|| {
                demo_markup::parse(text, &[]).expect("small UTF-8 reference example")
            });
            let native = match self {
                Self::Php | Self::PhpDoc => rustphp_highlight::highlight_php(text),
                Self::Blade => rustphp_highlight::highlight_blade(text),
                Self::Twig => rustphp_highlight::highlight_twig(text),
            };
            RenderedDemo {
                text,
                segments: parsed.segments(native),
            }
        })
    }
    fn attribute_entries(self) -> Vec<(&'static str, HighlightTag, &'static str)> {
        PHP_REFERENCE_ATTRIBUTE_KEYS
            .iter()
            .copied()
            .filter(|(_, tag, _)| match self {
                Self::Php => matches!(
                    php_attribute_page(*tag),
                    Some(PhpSchemePage::Php | PhpSchemePage::PhpDoc)
                ),
                Self::PhpDoc => php_attribute_page(*tag) == Some(PhpSchemePage::PhpDoc),
                Self::Blade => php_attribute_page(*tag) == Some(PhpSchemePage::Blade),
                Self::Twig => php_attribute_page(*tag) == Some(PhpSchemePage::Twig),
            })
            .collect()
    }
    pub(super) fn attributes(self) -> Vec<HighlightTag> {
        self.attribute_entries()
            .iter()
            .map(|(_, tag, _)| *tag)
            .collect()
    }
    /// The inspection-driven general keys the PHP page also edits.
    pub(super) fn semantic_entries(self) -> &'static [(&'static str, HighlightTag, &'static str)] {
        match self {
            Self::Php => GENERAL_ATTRIBUTE_KEYS,
            _ => &[],
        }
    }
}

fn segment_style(
    scheme: &rustphp_highlight::ColorScheme,
    segment: &Segment,
) -> rustphp_highlight::TextStyle {
    let mut style = segment
        .foreground
        .map(|tag| scheme.style(tag))
        .unwrap_or_default();
    if let Some(tag) = segment.background {
        // Inspection markers (general keys) sit above the language background
        // a lexical attribute inherits; language backgrounds only fill gaps.
        let marker = php_attribute_page(tag).is_none();
        if marker || style.bg.is_none() {
            style.bg = scheme.style(tag).bg.or(style.bg);
        }
    }
    style
}

impl IdeApp {
    pub(super) fn page_scheme_language(&mut self, ui: &mut egui::Ui, page: LanguagePage) {
        let theme = self.theme.clone();
        ui.heading(page.title());
        ui.label(
            egui::RichText::new(crate::i18n::tr_fmt(
                "Scheme: {name} (choose the scheme on the Color Scheme page)",
                &[("name", &self.scheme.name.as_str())],
            ))
            .color(theme.text_dim)
            .small(),
        );
        ui.label(
            egui::RichText::new(crate::i18n::tr_fmt(
                "Reference demo: {version} ({build}), bundled English",
                &[
                    (
                        "version",
                        &reference_manifest()["version"].as_str().unwrap_or(""),
                    ),
                    (
                        "build",
                        &reference_manifest()["build"].as_str().unwrap_or(""),
                    ),
                ],
            ))
            .color(theme.text_dim)
            .small(),
        );
        ui.label(
            egui::RichText::new(crate::i18n::tr_static(
                "Reference text is version-pinned; preview colors use the selected RustPHP scheme.",
            ))
            .color(theme.text_dim)
            .small(),
        );
        ui.separator();
        self.scheme_reference_preview(ui, page.rendered());
        ui.separator();
        let mut tags = page.attributes();
        tags.extend(page.semantic_entries().iter().map(|(_, tag, _)| *tag));
        if self
            .settings_ui
            .scheme_tag
            .is_some_and(|tag| !tags.contains(&tag))
        {
            self.settings_ui.scheme_tag = None;
        }
        ui.columns(2, |cols| {
            egui::ScrollArea::vertical()
                .id_salt(("scheme_language_tags", page.title()))
                .max_height(320.0)
                .show(&mut cols[0], |ui| {
                    for (_, tag, label) in page.attribute_entries() {
                        let style = self.scheme.style(tag);
                        let color = style.fg.map(crate::theme::rgb).unwrap_or(theme.text);
                        let mut text = egui::RichText::new(crate::i18n::tr(label)).color(color);
                        if style.bold {
                            text = text.strong();
                        }
                        if style.italic {
                            text = text.italics();
                        }
                        if ui
                            .selectable_label(self.settings_ui.scheme_tag == Some(tag), text)
                            .clicked()
                        {
                            self.settings_ui.scheme_tag = Some(tag);
                        }
                    }
                });
            self.scheme_tag_editor(&mut cols[1]);
        });
        if !page.semantic_entries().is_empty() {
            self.scheme_semantic_section(ui, page);
        }
    }

    /// Errors and Warnings attributes the native PHP inspections drive, with
    /// a sample painted the way the editor paints them.
    fn scheme_semantic_section(&mut self, ui: &mut egui::Ui, page: LanguagePage) {
        let theme = self.theme.clone();
        ui.separator();
        ui.label(egui::RichText::new(crate::i18n::tr_static("Errors and Warnings")).strong());
        ui.label(
            egui::RichText::new(crate::i18n::tr_static(
                "Native inspections gray unused symbols, strike through deprecated ones, color unresolved ones and mark '@internal' usages; language servers never drive these.",
            ))
            .color(theme.text_dim)
            .small(),
        );
        self.scheme_reference_preview(ui, semantic_demo());
        for (_, tag, label) in page.semantic_entries() {
            let style = self.scheme.style(*tag);
            let color = style.fg.map(crate::theme::rgb).unwrap_or(theme.text);
            let mut text = egui::RichText::new(crate::i18n::tr(label)).color(color);
            if style.strikeout {
                text = text.strikethrough();
            }
            if let Some(bg) = style.bg {
                text = text.background_color(crate::theme::rgb(bg));
            }
            if ui
                .selectable_label(self.settings_ui.scheme_tag == Some(*tag), text)
                .clicked()
            {
                self.settings_ui.scheme_tag = Some(*tag);
            }
        }
    }

    /// Background-only reference attributes layer under native/semantic text
    /// formatting rather than replacing its foreground token classification.
    fn scheme_reference_preview(&self, ui: &mut egui::Ui, demo: &RenderedDemo) {
        let mut job = egui::text::LayoutJob::default();
        job.wrap.max_width = f32::INFINITY;
        let size = self.settings.editor.font_size.max(8.0);
        for segment in &demo.segments {
            let style = segment_style(&self.scheme, segment);
            let color = style
                .fg
                .map(crate::theme::rgb)
                .unwrap_or_else(|| crate::theme::rgb(self.scheme.editor.foreground));
            let effect = style.effect_color.map(crate::theme::rgb).unwrap_or(color);
            job.append(
                &demo.text[std::ops::Range::<usize>::from(segment.range)],
                0.0,
                egui::TextFormat {
                    font_id: egui::FontId::new(size, crate::theme::mono_family(style.bold, false)),
                    color,
                    italics: style.italic,
                    underline: if style.underline || style.bold_underline {
                        egui::Stroke::new(if style.bold_underline { 2.0 } else { 1.0 }, effect)
                    } else {
                        egui::Stroke::NONE
                    },
                    strikethrough: if style.strikeout {
                        egui::Stroke::new(1.0, effect)
                    } else {
                        egui::Stroke::NONE
                    },
                    background: style
                        .bg
                        .map(crate::theme::rgb)
                        .unwrap_or(egui::Color32::TRANSPARENT),
                    ..Default::default()
                },
            );
        }
        egui::Frame::new()
            .fill(crate::theme::rgb(self.scheme.editor.background))
            .inner_margin(egui::Margin::same(8))
            .corner_radius(4)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(job);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    #[test]
    fn newest_confirmed_reference_resources_match_one_pinned_artifact() {
        let manifest = reference_manifest();
        assert_eq!(manifest["build"], "PS-263.7307.117");
        let checksum = manifest["archive_sha256"].as_str().unwrap();
        assert!(checksum.len() == 64 && checksum.bytes().all(|b| b.is_ascii_hexdigit()));
        assert!(manifest["archive"]
            .as_str()
            .unwrap()
            .ends_with("build 263.7307.117"));
        for plugin in ["PHP", "Blade", "Twig"] {
            assert_eq!(manifest["bundled_plugins"][plugin], "263.7307.117");
        }
        for (name, text) in [
            ("php-marker-map.json", MARKER_DATA),
            ("attribute-descriptors.json", REFERENCE_DESCRIPTORS),
        ] {
            assert_eq!(
                manifest["inputs"][name]["utf8_bytes"].as_u64(),
                Some(text.len() as u64),
                "{name}"
            );
            assert_eq!(
                manifest["inputs"][name]["sha256"].as_str(),
                Some(format!("{:x}", Sha256::digest(text.as_bytes())).as_str()),
                "{name}"
            );
        }
    }
    #[test]
    fn combined_phpdoc_sample_drops_only_its_paired_markers() {
        let parsed = demo_markup::parse(PHP_MARKUP, &marker_bindings()).unwrap();
        assert_eq!(parsed.text, php_demo());
        assert_eq!(LanguagePage::PhpDoc.demo(), LanguagePage::Php.demo());
        // HTML and PHP tags are sample text, not markers.
        assert!(php_demo().contains("<b>racks</b>"));
        assert!(php_demo().contains("<span><?php echo 'Open'; ?></span>"));
        for (name, _) in marker_bindings() {
            assert!(!php_demo().contains(&format!("<{name}>")), "{name}");
        }
        assert!(std::ptr::eq(
            LanguagePage::Php.rendered(),
            LanguagePage::PhpDoc.rendered()
        ));
    }
    #[test]
    fn php_page_semantic_section_paints_general_keys_without_touching_the_pinned_catalogue() {
        assert_eq!(LanguagePage::Php.semantic_entries().len(), 4);
        assert!(LanguagePage::Twig.semantic_entries().is_empty());
        assert!(LanguagePage::PhpDoc.semantic_entries().is_empty());
        let demo = semantic_demo();
        let text = |segment: &Segment| &demo.text[std::ops::Range::<usize>::from(segment.range)];
        let with = |tag: HighlightTag| -> Vec<&str> {
            demo.segments
                .iter()
                .filter(|segment| segment.foreground == Some(tag))
                .map(text)
                .collect()
        };
        assert_eq!(with(HighlightTag::Unused), vec!["App\\Unused", "$x"]);
        assert_eq!(with(HighlightTag::Deprecated), vec!["legacy"]);
        assert_eq!(with(HighlightTag::UnknownSymbol), vec!["missing_fn"]);
        let internal: Vec<(&str, Option<HighlightTag>)> = demo
            .segments
            .iter()
            .filter(|segment| segment.background == Some(HighlightTag::Warning))
            .map(|segment| (text(segment), segment.foreground))
            .collect();
        assert_eq!(internal, vec![("Thing", Some(HighlightTag::PhpClass))]);
        // The segments tile the whole sample in order.
        let mut cursor = 0;
        for segment in &demo.segments {
            assert_eq!(usize::from(segment.range.start()), cursor);
            cursor = usize::from(segment.range.end());
        }
        assert_eq!(cursor, demo.text.len());
        let scheme = rustphp_highlight::ColorScheme::darcula();
        let struck = demo
            .segments
            .iter()
            .find(|segment| segment.foreground == Some(HighlightTag::Deprecated))
            .unwrap();
        assert!(segment_style(&scheme, struck).strikeout);
        let marked = demo
            .segments
            .iter()
            .find(|segment| segment.background == Some(HighlightTag::Warning))
            .unwrap();
        let style = segment_style(&scheme, marked);
        assert_eq!(style.bg, scheme.style(HighlightTag::Warning).bg);
        assert_eq!(style.fg, scheme.style(HighlightTag::PhpClass).fg);
    }
    #[test]
    fn canonical_attribute_order_keys_and_english_labels_match_actual_descriptors() {
        let descriptors: serde_json::Value = serde_json::from_str(REFERENCE_DESCRIPTORS).unwrap();
        for (page, group, count) in [
            (LanguagePage::Php, "PHP", 54),
            (LanguagePage::Twig, "Twig", 9),
            (LanguagePage::Blade, "Blade", 6),
        ] {
            let expected = descriptors[group].as_array().unwrap();
            let actual = page.attribute_entries();
            assert_eq!(actual.len(), count);
            for (raw, (key, tag, label)) in expected.iter().zip(actual) {
                assert_eq!(raw["external_name"].as_str(), Some(key));
                assert_eq!(raw["english_label"].as_str(), Some(label));
                assert_eq!(php_attribute_tag(key), Some(tag));
            }
        }
        for (name, tag) in marker_bindings() {
            assert!(
                tag.is_some() || matches!(name, "rainbow" | "rainbow_demo"),
                "missing canonical marker style: {name}"
            );
        }
    }
    #[test]
    fn blade_reference_external_names_include_the_runtime_factory_prefix() {
        let descriptors: serde_json::Value = serde_json::from_str(REFERENCE_DESCRIPTORS).unwrap();
        let keys: Vec<_> = descriptors["Blade"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["external_name"].as_str().unwrap())
            .collect();
        assert_eq!(
            keys,
            [
                "BLADE_DIRECTIVE",
                "BLADE_COMMENT",
                "BLADE_TEXT_BLOCK_BOUNDARY",
                "BLADE_BAD_CHARACTER",
                "BLADE_BACKGROUND",
                "BLADE_NO_HIGHLIGHTING"
            ]
        );
        assert_eq!(
            reference_manifest()["blade_attribute_key_construction"]["prefix"],
            "BLADE_"
        );
    }
    /// RustPHP's own samples show every attribute the reference colour pages
    /// exercise (recorded as `demo_coverage`, attribute identities only).
    #[test]
    fn own_samples_exercise_every_attribute_the_reference_pages_do() {
        for (page, name) in [
            (LanguagePage::Php, "PHP"),
            (LanguagePage::Blade, "Blade"),
            (LanguagePage::Twig, "Twig"),
        ] {
            let demo = page.rendered();
            let shown: std::collections::BTreeSet<&str> = demo
                .segments
                .iter()
                .flat_map(|s| [s.foreground, s.background])
                .flatten()
                .flat_map(|tag| {
                    PHP_REFERENCE_ATTRIBUTE_KEYS
                        .iter()
                        .filter(move |(_, t, _)| *t == tag)
                        .map(|(key, _, _)| *key)
                })
                .collect();
            let expected = reference_manifest()["demo_coverage"][name]
                .as_array()
                .unwrap_or_else(|| panic!("demo_coverage {name}"));
            assert!(!expected.is_empty(), "{name}");
            let missing: Vec<&str> = expected
                .iter()
                .map(|key| key.as_str().unwrap())
                .filter(|key| !shown.contains(key))
                .collect();
            assert!(missing.is_empty(), "{name} sample misses {missing:?}");
        }
    }
    #[test]
    fn reference_spans_are_nonoverlapping_complete_utf8_partitions() {
        for page in [
            LanguagePage::Php,
            LanguagePage::PhpDoc,
            LanguagePage::Blade,
            LanguagePage::Twig,
        ] {
            let demo = page.rendered();
            let mut cursor = 0;
            for segment in &demo.segments {
                assert_eq!(usize::from(segment.range.start()), cursor);
                cursor = usize::from(segment.range.end());
                assert!(demo.text.is_char_boundary(cursor));
            }
            assert_eq!(cursor, demo.text.len());
        }
    }
    #[test]
    fn actual_doc_and_dql_markers_preserve_distinct_styles_and_background_layers() {
        let demo = LanguagePage::Php.rendered();
        let contains = |text: &str, tag| {
            demo.segments.iter().any(|s| {
                s.foreground == Some(tag)
                    && &demo.text[std::ops::Range::<usize>::from(s.range)] == text
            })
        };
        assert!(contains("$tool", HighlightTag::PhpDocParameter));
        assert!(contains("TTool", HighlightTag::PhpDocTemplateParameter));
        assert!(contains("$racks", HighlightTag::PhpDocProperty));
        assert!(demo
            .segments
            .iter()
            .any(|s| s.foreground == Some(HighlightTag::PhpDqlPlaceholder)
                && s.background == Some(HighlightTag::PhpDqlExpression)));
        let mut scheme = rustphp_highlight::ColorScheme::darcula();
        scheme.styles.insert(
            HighlightTag::PhpString,
            rustphp_highlight::TextStyle::fg(0x112233).bold(),
        );
        let mut background = rustphp_highlight::TextStyle::fg(0xff0000);
        background.bg = Some(rustphp_highlight::Rgb::hex(0x445566));
        scheme
            .styles
            .insert(HighlightTag::PhpScriptingBackground, background);
        let segment = Segment {
            range: rustphp_core::TextRange::empty(0.into()),
            foreground: Some(HighlightTag::PhpString),
            background: Some(HighlightTag::PhpScriptingBackground),
        };
        let style = segment_style(&scheme, &segment);
        assert_eq!(style.fg, Some(rustphp_highlight::Rgb::hex(0x112233)));
        assert!(style.bold);
        assert_eq!(style.bg, background.bg);
    }
}
