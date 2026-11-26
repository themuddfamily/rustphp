#[cfg(not(feature = "python"))]
use rustphp_format::FormatError;
use rustphp_format::{format_range, format_source, FormatOptions};
use rustphp_settings::php_style::PhpStyle;
use rustphp_syntax::{TextRange, TextSize};

#[test]
fn native_php_formatter_remains_available_in_both_feature_modes() {
    let result = rustphp_format::php::format_php("<?php\n$value=1;\n", &PhpStyle::default())
        .expect("native PHP formatting must remain available");
    assert!(result.contains("$value = 1;"), "{result}");
}

#[cfg(not(feature = "python"))]
#[test]
fn python_entry_points_refuse_without_compiling_black() {
    let source = "value=1\n";
    let options = FormatOptions::black();
    let error = FormatError::SyntaxError("Python formatting requires the 'python' feature".into());
    assert_eq!(format_source(source, &options), Err(error.clone()));
    assert_eq!(
        format_range(
            source,
            TextRange::new(TextSize::new(0), TextSize::new(source.len() as u32)),
            &options,
        ),
        Err(error),
    );
    assert!(rustphp_format::semantic_fingerprint(source).is_none());
    let tags = rustphp_format::FormatterTags {
        off: "@formatter:off".into(),
        on: "@formatter:on".into(),
    };
    assert!(tags.has_start("<?php // @formatter:off\n$value=1;"));
    assert!(!tags.has_start("<?php $value=1;"));
}

#[cfg(feature = "python")]
#[test]
fn python_entry_points_keep_the_black_and_range_paths() {
    let source = "value=1\n";
    let options = FormatOptions::black();
    assert_eq!(format_source(source, &options).unwrap(), "value = 1\n");
    assert!(!format_range(
        source,
        TextRange::new(TextSize::new(0), TextSize::new(source.len() as u32)),
        &options,
    )
    .unwrap()
    .is_empty());
}
