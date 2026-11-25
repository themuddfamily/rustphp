#![no_main]
use libfuzzer_sys::fuzz_target;
fuzz_target!(|source: &str| {
    let _ = rustphp_syntax::php::tokenize(source);
    let parsed = rustphp_syntax::php::parse(source);
    assert_eq!(parsed.syntax_node().text().to_string(), source);
    if parsed.errors().is_empty() {
        let style = rustphp_settings::php_style::PhpStyle::default();
        if let Ok(formatted) = rustphp_format::php::format_php(source, &style) {
            let after = rustphp_syntax::php::parse(&formatted);
            assert!(after.errors().is_empty());
            // The public PHP fingerprint preserves comments and pure-PHP structure.
            // Mixed HTML uses the native formatter's checked HTML-fragment contract;
            // raw HTML whitespace is intentionally not an independent byte oracle.
            if !parsed
                .syntax_node()
                .descendants()
                .any(|n| n.kind() == rustphp_syntax::php::PhpNodeKind::InlineHtml)
            {
                // PHPDoc layout whitespace is reformatted on purpose (see the
                // formatter's own verification), so compare docs normalized.
                assert_eq!(
                    rustphp_format::php::fingerprint_normalizing_docs(&parsed.syntax_node()),
                    rustphp_format::php::fingerprint_normalizing_docs(&after.syntax_node())
                );
            }
            assert_eq!(
                formatted,
                rustphp_format::php::format_php(&formatted, &style)
                    .expect("second native PHP format")
            );
        }
    }
});
