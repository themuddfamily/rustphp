use crate::*;
use std::collections::HashSet;
#[test]
fn authoritative_reference_keys_and_labels_are_distinct_in_exact_descriptor_order() {
    let expected = include_str!("../tests/fixtures/reference-ide-263.7307.117-attributes.tsv")
        .lines()
        .filter(|line| !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            (
                fields.next().unwrap(),
                fields.next().unwrap(),
                fields.next().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(expected.len(), 69);
    assert_eq!(PHP_REFERENCE_ATTRIBUTE_KEYS.len(), 69);
    let mut tags = HashSet::new();
    let mut keys = HashSet::new();
    for ((page, key, label), (actual, tag, name)) in
        expected.iter().zip(PHP_REFERENCE_ATTRIBUTE_KEYS)
    {
        assert_eq!((key, label), (actual, name));
        assert!(tags.insert(*tag), "shared canonical tag for {key}");
        assert!(keys.insert(*actual));
        let actual_page = php_attribute_page(*tag).unwrap();
        assert!(match *page {
            "PHP" => matches!(actual_page, PhpSchemePage::Php | PhpSchemePage::PhpDoc),
            "Twig" => actual_page == PhpSchemePage::Twig,
            "Blade" => actual_page == PhpSchemePage::Blade,
            _ => false,
        });
        assert_eq!(php_attribute_tag(key), Some(*tag));
    }
    assert_eq!(
        PHP_REFERENCE_ATTRIBUTE_KEYS
            .iter()
            .filter(|(_, tag, _)| php_attribute_page(*tag) == Some(PhpSchemePage::PhpDoc))
            .count(),
        9
    );
}
#[test]
fn canonical_styles_survive_serialization_independently_and_old_keys_remain_aliases() {
    let mut scheme = ColorScheme::darcula();
    for (index, (key, tag, _)) in PHP_REFERENCE_ATTRIBUTE_KEYS.iter().enumerate() {
        let color = Rgb::hex(0x102000 + index as u32);
        let style = if php_background_only(*tag) {
            TextStyle {
                bg: Some(color),
                ..TextStyle::default()
            }
        } else {
            TextStyle::fg(0x102000 + index as u32)
        };
        assert!(scheme.set_php_attribute_style(key, style));
    }
    let encoded = serde_json::to_string(&scheme).unwrap();
    let restored: ColorScheme = serde_json::from_str(&encoded).unwrap();
    for (index, (key, tag, _)) in PHP_REFERENCE_ATTRIBUTE_KEYS.iter().enumerate() {
        let color = Rgb::hex(0x102000 + index as u32);
        let style = restored.php_attribute_style(key).unwrap();
        assert_eq!(
            if php_background_only(*tag) {
                style.bg
            } else {
                style.fg
            },
            Some(color),
            "{key}"
        );
    }
    for (alias, canonical) in [
        ("DIRECTIVE", "BLADE_DIRECTIVE"),
        ("COMMENT", "BLADE_COMMENT"),
        ("BLADE_TEMPLATE_BRACES", "BLADE_TEXT_BLOCK_BOUNDARY"),
        ("TWIG_OPERATOR", "TWIG_OPERATION_SIGN"),
    ] {
        assert_eq!(php_attribute_tag(alias), php_attribute_tag(canonical));
        assert!(scheme.set_php_attribute_style(alias, TextStyle::fg(0x123456)));
        assert_eq!(
            scheme.php_attribute_style(canonical).unwrap().fg,
            Some(Rgb::hex(0x123456))
        );
        assert!(
            !PHP_ATTRIBUTE_KEYS.iter().any(|(key, _, _)| *key == alias),
            "export alias duplicated canonical row"
        );
    }
    for key in [
        "TWIG_VARIABLE",
        "TWIG_PROPERTY",
        "TWIG_FILTER",
        "TWIG_STATEMENT_BRACES",
    ] {
        assert!(
            scheme.php_attribute_style(key).is_some(),
            "lost supplemental control {key}"
        );
    }
}
#[test]
fn layer_backgrounds_do_not_replace_native_foregrounds_or_cross_language_fallbacks() {
    let mut scheme = ColorScheme::darcula();
    let keyword = scheme.style(HighlightTag::PhpKeyword);
    let variable = scheme.style(HighlightTag::TwigVariable);
    scheme.set_php_attribute_style(
        "PHP_SCRIPTING_BACKGROUND",
        TextStyle {
            fg: Some(Rgb::hex(0xff0000)),
            bg: Some(Rgb::hex(0x111122)),
            bold: true,
            ..TextStyle::default()
        },
    );
    assert_eq!(
        scheme.style(HighlightTag::PhpScriptingBackground),
        TextStyle {
            bg: Some(Rgb::hex(0x111122)),
            ..TextStyle::default()
        }
    );
    let painted = scheme.style(HighlightTag::PhpKeyword);
    assert_eq!(painted.fg, keyword.fg);
    assert_eq!(painted.bold, keyword.bold);
    assert_eq!(painted.bg, Some(Rgb::hex(0x111122)));
    assert_eq!(scheme.style(HighlightTag::TwigVariable), variable);
    scheme.set_php_attribute_style(
        "DQL_EXPR",
        TextStyle {
            bg: Some(Rgb::hex(0x334455)),
            ..TextStyle::default()
        },
    );
    assert_eq!(
        scheme.style(HighlightTag::PhpDqlPlaceholder).bg,
        Some(Rgb::hex(0x334455))
    );
    assert_eq!(
        scheme.style(HighlightTag::PhpString).bg,
        Some(Rgb::hex(0x111122))
    );
    scheme.set_php_attribute_style("PHP_FUNCTION", TextStyle::fg(0x224466));
    assert_eq!(
        scheme.style(HighlightTag::PhpDocMethod).fg,
        Some(Rgb::hex(0x224466))
    );
    scheme.set_php_attribute_style("DOC_METHOD_IDENTIFIER", TextStyle::fg(0x446688));
    scheme.set_php_attribute_style("PHP_FUNCTION", TextStyle::fg(0x6688aa));
    assert_eq!(
        scheme.style(HighlightTag::PhpDocMethod).fg,
        Some(Rgb::hex(0x446688))
    );
}

#[test]
fn all_authoritative_canonical_defaults_match_pinned_scheme_and_fallback_resolution() {
    fn color(text: &str) -> Option<Rgb> {
        (text != "-").then(|| Rgb::hex(u32::from_str_radix(text, 16).unwrap()))
    }
    let reference = include_str!("../tests/fixtures/reference-ide-263.7307.117-defaults.tsv");
    let mut count = 0;
    for line in reference.lines().filter(|line| !line.starts_with('#')) {
        let values = line.split('\t').collect::<Vec<_>>();
        let scheme = ColorScheme::by_name(values[0]).unwrap();
        let style = scheme.php_attribute_style(values[1]).unwrap();
        let font = values[4].parse::<u8>().unwrap();
        let effects = values[5].parse::<u8>().unwrap();
        assert_eq!(
            style,
            TextStyle {
                fg: color(values[2]),
                bg: color(values[3]),
                bold: font & 1 != 0,
                italic: font & 2 != 0,
                underline: effects & 1 != 0,
                wave: effects & 2 != 0,
                bold_underline: effects & 4 != 0,
                strikeout: effects & 8 != 0,
                border: effects & 16 != 0,
                effect_color: color(values[6])
            },
            "{}:{}",
            values[0],
            values[1]
        );
        count += 1;
    }
    assert_eq!(count, 3 * 69);
    let mut light = ColorScheme::intellij_light();
    assert!(light.style(HighlightTag::PhpConstant).italic);
    assert!(!light.style(HighlightTag::PhpConstant).bold);
    assert!(!light.style(HighlightTag::PhpTag).bold);
    assert_eq!(
        light.style(HighlightTag::PhpDocParameter).fg,
        Some(Rgb::hex(0x660000))
    );
    assert_eq!(
        light.style(HighlightTag::PhpDocIdentifier).fg,
        Some(Rgb::hex(0x000000))
    );
    light.set_php_attribute_style("PHP_VAR", TextStyle::fg(0x112233));
    assert_eq!(
        light.style(HighlightTag::PhpDocVar).fg,
        Some(Rgb::hex(0x112233))
    );
    light.set_php_attribute_style("PHP_PARAMETER", TextStyle::fg(0x334455));
    assert_eq!(
        light.style(HighlightTag::PhpDocParameter).fg,
        Some(Rgb::hex(0x334455))
    );
}
