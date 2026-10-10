//! Just enough POSIX shell syntax for plugin tool commands: the IDE runs an
//! external tool as `exec <program> <arguments>` in a `sh` script, so the
//! checks and the `$PluginDir$` substitution must see quotes the way `sh` does.

/// Where a position of shell text is, quoting-wise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context {
    Unquoted,
    /// Inside `'…'`: everything is literal up to the closing quote.
    Single,
    /// Inside `"…"`: `\` escapes `$`, `` ` ``, `"`, `\` and a line break.
    Double,
}

/// Characters a backslash escapes inside double quotes.
fn escapable_in_double(c: char) -> bool {
    matches!(c, '$' | '`' | '"' | '\\' | '\n')
}

/// Splits `text` into words the way `sh` does (quote removal, backslash
/// escapes; no expansions). Fails on an unterminated quote or a trailing `\`.
pub(crate) fn split_words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut context = Context::Unquoted;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match context {
            Context::Unquoted => match c {
                c if c.is_whitespace() => {
                    if in_word {
                        words.push(std::mem::take(&mut word));
                        in_word = false;
                    }
                }
                '\'' => {
                    context = Context::Single;
                    in_word = true;
                }
                '"' => {
                    context = Context::Double;
                    in_word = true;
                }
                '\\' => {
                    let escaped = chars
                        .next()
                        .ok_or("a trailing `\\` escapes nothing")?;
                    word.push(escaped);
                    in_word = true;
                }
                c => {
                    word.push(c);
                    in_word = true;
                }
            },
            Context::Single => match c {
                '\'' => context = Context::Unquoted,
                c => word.push(c),
            },
            Context::Double => match c {
                '"' => context = Context::Unquoted,
                '\\' if chars.peek().copied().is_some_and(escapable_in_double) => {
                    word.extend(chars.next());
                }
                c => word.push(c),
            },
        }
    }
    match context {
        Context::Unquoted => {
            if in_word {
                words.push(word);
            }
            Ok(words)
        }
        Context::Single => Err("a `'` quote is not closed".into()),
        Context::Double => Err("a `\"` quote is not closed".into()),
    }
}

/// Replaces every `token` in shell text with `value`, quoted for the place it
/// appears: shell-quoted when unquoted, escaped inside `"…"` and `'…'`. So
/// `$PluginDir$/bin/x`, `"$PluginDir$/bin/x"` and `'$PluginDir$/bin/x'` all
/// stay one word naming the same file whatever characters `value` contains.
/// A `token` behind a backslash escape is left alone.
pub(crate) fn substitute(text: &str, token: &str, value: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut context = Context::Unquoted;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if !token.is_empty() && rest.starts_with(token) {
            out.push_str(&match context {
                Context::Unquoted => quote(value),
                Context::Single => value.replace('\'', r"'\''"),
                Context::Double => value
                    .chars()
                    .flat_map(|c| {
                        let escape = escapable_in_double(c).then_some('\\');
                        escape.into_iter().chain(std::iter::once(c))
                    })
                    .collect(),
            });
            rest = &rest[token.len()..];
            continue;
        }
        let mut taken = c.len_utf8();
        let next = rest[taken..].chars().next();
        match (context, c) {
            (Context::Unquoted, '\'') => context = Context::Single,
            (Context::Single, '\'') => context = Context::Unquoted,
            (Context::Unquoted, '"') => context = Context::Double,
            (Context::Double, '"') => context = Context::Unquoted,
            // An escape takes the next character with it.
            (Context::Unquoted, '\\') => taken += next.map_or(0, char::len_utf8),
            (Context::Double, '\\') if next.is_some_and(escapable_in_double) => {
                taken += next.map_or(0, char::len_utf8);
            }
            _ => {}
        }
        out.push_str(&rest[..taken]);
        rest = &rest[taken..];
    }
    out
}

/// Quotes `s` for a POSIX shell when it contains anything but safe characters.
pub(crate) fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+:@%,=".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        split_words(text).unwrap()
    }

    #[test]
    fn splits_like_sh() {
        assert_eq!(words("  check  --fix x.py "), ["check", "--fix", "x.py"]);
        assert_eq!(words(r#""a b" 'c d' e\ f"#), ["a b", "c d", "e f"]);
        assert_eq!(words(r#""$X$"/../.."#), ["$X$/../.."]);
        assert_eq!(words(r#"pre"mid"'post'"#), ["premidpost"]);
        assert_eq!(words(r#""say \"hi\" \n""#), [r#"say "hi" \n"#]);
        assert_eq!(words("'it'\\''s'"), ["it's"]);
        assert_eq!(words(r#""" ''"#), ["", ""]);
        assert!(words("").is_empty());
        assert!(split_words("'open").unwrap_err().contains("not closed"));
        assert!(split_words("\"open").unwrap_err().contains("not closed"));
        assert!(split_words("x\\").is_err());
    }

    #[test]
    fn substitutes_with_the_quoting_of_its_context() {
        let dir = "/Users/me/Library/Application Support/rustpy/plugins/com.x";
        let t = "$D$";
        assert_eq!(
            substitute("$D$/bin/tool", t, dir),
            format!("'{dir}'/bin/tool")
        );
        assert_eq!(
            substitute("\"$D$/bin/tool\"", t, dir),
            format!("\"{dir}/bin/tool\"")
        );
        assert_eq!(
            substitute("'$D$/bin/tool'", t, dir),
            format!("'{dir}/bin/tool'")
        );
        // Characters that matter to the shell are escaped for each context.
        let odd = "/tmp/it's \"$x\" `y` \\z";
        let script_word = |text: &str| split_words(&substitute(text, t, odd)).unwrap();
        for text in ["$D$/f", "\"$D$/f\"", "'$D$/f'", "--opt=\"$D$\"/f"] {
            let expected = if text.starts_with("--") {
                format!("--opt={odd}/f")
            } else {
                format!("{odd}/f")
            };
            assert_eq!(script_word(text), [expected], "{text}");
        }
        // Escaped tokens and plain text stay as written.
        assert_eq!(substitute("\\$D$ a'b'c", t, "/x"), "\\$D$ a'b'c");
        assert_eq!(substitute("no token", t, "/x"), "no token");
        assert_eq!(substitute("$D$ $D$", t, "/x y"), "'/x y' '/x y'");
    }

    #[test]
    fn quotes_only_when_needed() {
        assert_eq!(
            quote("/home/u/.config/rustpy/plugins/com.x"),
            "/home/u/.config/rustpy/plugins/com.x"
        );
        assert_eq!(
            quote("/Users/u/Library/Application Support/x"),
            "'/Users/u/Library/Application Support/x'"
        );
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }
}
