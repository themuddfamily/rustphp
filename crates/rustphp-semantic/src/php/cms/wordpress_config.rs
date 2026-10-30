//! WordPress config references without exposing configuration values.
use super::scan;
use rustphp_syntax::php::{self, PhpNodeKind as N, PhpTokenKind as T};
use std::ops::Range;
/// Global constant identifiers or WordPress's global table prefix. Method,
/// property, class-constant names, comments and arbitrary strings are excluded.
pub fn reference_at(text: &str, offset: usize) -> Option<(String, Range<usize>)> {
    if let Some(call) = scan::caret_call(text, offset) {
        if call.receiver.is_none()
            && call.arg == 0
            && matches!(
                call.name
                    .trim_start_matches('\\')
                    .to_ascii_lowercase()
                    .as_str(),
                "defined" | "constant" | "define"
            )
        {
            let range = call.string?;
            return Some((text.get(range.clone())?.into(), range));
        }
    }
    let root = php::parse(text).syntax_node();
    let node = root
        .descendants()
        .filter(|node| matches!(node.kind().node(), Some(N::ConstFetch | N::Variable)))
        .find(|node| {
            usize::from(node.text_range().start()) <= offset
                && offset <= usize::from(node.text_range().end())
        })?;
    let token = node
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
        .find(|token| !token.kind().is_trivia())?;
    let name = token.text().trim_start_matches('\\').to_string();
    if node.kind().node() == Some(N::Variable) && name != "$table_prefix" {
        return None;
    }
    let start =
        usize::from(token.text_range().start()) + usize::from(token.text().starts_with('\\'));
    Some((name, start..usize::from(token.text_range().end())))
}
/// Caret replacement range and prefix, including incomplete quoted names.
pub fn completion_at(text: &str, offset: usize) -> Option<(String, Range<usize>)> {
    if let Some((name, range)) = reference_at(text, offset) {
        let end = offset.min(range.end).max(range.start);
        let prefix = text
            .get(range.start..end)?
            .trim_start_matches('\\')
            .to_string();
        if name.starts_with('$') && !"$table_prefix".starts_with(&prefix) {
            return None;
        }
        return Some((prefix, range));
    }
    // An incomplete variable token such as $table_p is not yet a reference.
    let lexed = php::lex(text, php::LexOptions::default());
    let token = lexed.tokens().iter().find(|token| {
        token.kind == T::Variable
            && usize::from(token.range.start()) <= offset
            && offset <= usize::from(token.range.end())
    })?;
    let range = usize::from(token.range.start())..usize::from(token.range.end());
    let prefix = text.get(range.start..offset)?;
    "$table_prefix"
        .starts_with(prefix)
        .then(|| (prefix.into(), range))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_references_are_contextual_and_do_not_claim_members_or_comments() {
        for source in [
            "<?php echo DB_NAME;",
            "<?php defined('DB_NAME');",
            "<?php constant('DB_NAME');",
        ] {
            let offset = source.find("DB_NAME").unwrap() + 3;
            assert_eq!(reference_at(source, offset).unwrap().0, "DB_NAME");
        }
        for source in [
            "<?php $o->DB_NAME;",
            "<?php C::DB_NAME;",
            "<?php // DB_NAME\n",
            "<?php echo 'DB_NAME';",
        ] {
            assert!(reference_at(source, source.find("DB_NAME").unwrap() + 3).is_none());
        }
        let source = "<?php echo $table_p";
        assert_eq!(completion_at(source, source.len()).unwrap().0, "$table_p");
    }
}
