use rustphp_format::php::{fingerprint, format_php};
use rustphp_settings::php_style::PhpStyle;
#[test]
fn native_php_original_corpus_preserves_program_comments_and_is_idempotent() {
    let style = PhpStyle::preset("PSR-12").unwrap();
    for source in [
        include_str!("fixtures/php/models.php"),
        include_str!("fixtures/php/control.php"),
        include_str!("fixtures/php/anonymous.php"),
    ] {
        let before = rustphp_syntax::php::parse(source);
        assert!(before.errors().is_empty());
        let once = format_php(source, &style).expect("format valid native PHP");
        let after = rustphp_syntax::php::parse(&once);
        assert!(after.errors().is_empty());
        assert_eq!(
            fingerprint(&before.syntax_node()),
            fingerprint(&after.syntax_node())
        );
        assert_eq!(once, format_php(&once, &style).expect("second format"));
    }
}
