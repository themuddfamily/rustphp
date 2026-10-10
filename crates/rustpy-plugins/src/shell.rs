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
                    let escaped = chars.next().ok_or("a trailing `\\` escapes nothing")?;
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
    substitute_all(text, &[(token, value)])
}

/// [`substitute`] for several `(token, value)` pairs in one pass: inserted
/// values are never searched for tokens, so a value that happens to contain
/// a token (a file called `$LineNumber$.py`) stays as it is. Where tokens
/// overlap, the first listed one that matches wins.
pub(crate) fn substitute_all(text: &str, tokens: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut context = Context::Unquoted;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let found = tokens
            .iter()
            .find(|(token, _)| !token.is_empty() && rest.starts_with(token));
        if let Some((token, value)) = found {
            out.push_str(&quote_for(context, value));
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

/// Expands the IDE's tool macros in the program or the arguments of an
/// external tool, which the IDE runs through `sh` (`exec <program>
/// <arguments>`). `values` pairs macro names with their values
/// (`("FilePath", "/p/my file.py")` for `$FilePath$`). Each value is quoted
/// for the place its macro stands — bare, inside `"…"` or inside `'…'` — so
/// the shell reads exactly that text: a file name with spaces stays one
/// argument, and `$(…)`, `;` or backquotes in a file name never run. Values
/// are not searched for macros again; macros without a value stay as written.
///
/// ```
/// let args = rustpy_plugins::expand_tool_macros(
///     "check $FilePath$ --line=$LineNumber$",
///     &[("FilePath", "/p/my $(odd) file.py"), ("LineNumber", "7")],
/// );
/// assert_eq!(args, "check '/p/my $(odd) file.py' --line=7");
/// ```
pub fn expand_tool_macros(text: &str, values: &[(&str, &str)]) -> String {
    let tokens: Vec<(String, &str)> = values
        .iter()
        .map(|(name, value)| (format!("${name}$"), *value))
        .collect();
    let tokens: Vec<(&str, &str)> = tokens.iter().map(|(t, v)| (t.as_str(), *v)).collect();
    substitute_all(text, &tokens)
}

/// `value` written so that the shell reads exactly `value` at a place of
/// shell text in `context` (as one word, or part of one). An empty value
/// outside quotes is no text at all, like an empty variable in `sh`: a tool
/// run without a file gets no `$FilePath$` argument, not an empty one.
fn quote_for(context: Context, value: &str) -> String {
    match context {
        Context::Unquoted if value.is_empty() => String::new(),
        Context::Unquoted => quote(value),
        Context::Single => value.replace('\'', r"'\''"),
        Context::Double => value
            .chars()
            .flat_map(|c| {
                let escape = escapable_in_double(c).then_some('\\');
                escape.into_iter().chain(std::iter::once(c))
            })
            .collect(),
    }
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

    #[test]
    fn tool_macros_expand_once_with_the_quoting_of_their_context() {
        let values = [
            ("FilePath", "/p/my file.py"),
            ("LineNumber", "12"),
            ("FileDir", "/p"),
        ];
        assert_eq!(
            expand_tool_macros(
                "check $FilePath$ --line $LineNumber$ --dir=$FileDir$",
                &values
            ),
            "check '/p/my file.py' --line 12 --dir=/p"
        );
        assert_eq!(
            expand_tool_macros("\"$FilePath$\" '$FilePath$'", &values),
            "\"/p/my file.py\" '/p/my file.py'"
        );
        // Values are not expanded again; macros without a value stay as written.
        let tricky = [("FilePath", "/p/$LineNumber$.py"), ("LineNumber", "3")];
        assert_eq!(
            words(&expand_tool_macros(
                "$FilePath$ $LineNumber$ $Other$",
                &tricky
            )),
            ["/p/$LineNumber$.py", "3", "$Other$"]
        );
        assert_eq!(expand_tool_macros("plain", &[]), "plain");
        // An empty value is no argument bare, an empty one when quoted.
        let empty = [("FilePath", "")];
        assert_eq!(
            words(&expand_tool_macros("check $FilePath$ --x", &empty)),
            ["check", "--x"]
        );
        assert_eq!(
            words(&expand_tool_macros("check \"$FilePath$\"", &empty)),
            ["check", ""]
        );
    }

    /// File names with shell syntax reach the program as text when the tool
    /// runs the way the IDE runs it: `exec <program> <arguments>` in a script for `sh`.
    #[cfg(unix)]
    #[test]
    fn hostile_file_names_reach_the_program_as_text() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let m = marker.display();
        let names = [
            format!("/p/a $(touch {m}) b.py"),
            format!("/p/x`touch {m}`.py"),
            format!("/p/y; touch {m} #.py"),
            "/p/it's \"quoted\" \\ $HOME * [x].py".to_string(),
        ];
        let script = tmp.path().join("tool.sh");
        for name in &names {
            for (args, expected) in [
                ("$FilePath$", name.clone()),
                ("\"$FilePath$\"", name.clone()),
                ("'$FilePath$'", name.clone()),
                ("--file=$FilePath$", format!("--file={name}")),
            ] {
                let expanded = expand_tool_macros(args, &[("FilePath", name)]);
                std::fs::write(
                    &script,
                    format!("#!/bin/sh\nexec printf '%s\\n' {expanded}\n"),
                )
                .unwrap();
                let out = std::process::Command::new("sh")
                    .arg(&script)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{args} with {name:?}: {out:?}");
                assert_eq!(
                    String::from_utf8_lossy(&out.stdout),
                    format!("{expected}\n"),
                    "{args} with {name:?}"
                );
                assert!(!marker.exists(), "{args} with {name:?} ran a command");
            }
        }
    }
}
