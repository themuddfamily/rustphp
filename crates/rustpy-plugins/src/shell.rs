//! Just enough POSIX shell syntax for external tool commands. The IDE runs a
//! tool as `exec <program> <arguments>` in a script for `sh`, so the checks,
//! the `$PluginDir$` substitution and the IDE's macros must read a command the
//! way `sh` does: quotes, escapes, comments, `$(…)` and `(…)`, backquotes,
//! `${…}` and `$((…))`. Here-documents are not followed.

/// Splits `text` into words the way `sh` does (quote removal, backslash
/// escapes, line continuations; no expansions). Fails on an unterminated
/// quote or a trailing `\`.
pub(crate) fn split_words(text: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                let escaped = chars.next().ok_or("a trailing `\\` escapes nothing")?;
                // A backslash-newline is a line continuation: both go.
                if escaped != '\n' {
                    word.push(escaped);
                    in_word = true;
                }
            }
            (Some('\''), '\'') | (Some('"'), '"') => quote = None,
            (Some('"'), '\\') if chars.peek().copied().is_some_and(escapable_in_double) => {
                let escaped = chars.next().expect("peeked");
                if escaped != '\n' {
                    word.push(escaped);
                }
            }
            (_, c) => {
                word.push(c);
                in_word = true;
            }
        }
    }
    match quote {
        None => {
            if in_word {
                words.push(word);
            }
            Ok(words)
        }
        Some(q) => Err(format!("a `{q}` quote is not closed")),
    }
}

/// Characters a backslash escapes inside double quotes.
fn escapable_in_double(c: char) -> bool {
    matches!(c, '$' | '`' | '"' | '\\' | '\n')
}

/// A level of shell syntax a position of shell text is nested in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Frame {
    /// The command text itself.
    Script,
    /// `$(…)` or a `(…)` subshell: commands up to the matching `)`.
    Parens,
    /// `` `…` ``: commands up to the next unescaped backquote.
    Backquotes,
    /// `'…'`: everything is literal up to the closing quote.
    Single,
    /// `"…"`: `\` escapes `$`, `` ` ``, `"`, `\` and a line break.
    Double,
    /// `${…}`: quoted like the text around it. `word_at` is the position in
    /// the text where the word after its operator starts (`${x:-word}`);
    /// what comes before it, or everything without such a word, is a
    /// parameter name or text bash evaluates as arithmetic (`${a[i]}`,
    /// `${x:offset:length}`).
    Braces { word_at: Option<usize> },
    /// `$((…))` and bash's `((…))` command, with the number of parentheses
    /// open inside it.
    Arithmetic(u32),
    /// bash's `$[…]` arithmetic, with the number of brackets open inside it.
    Brackets(u32),
}

impl Frame {
    /// Frames of commands, where `#` starts a comment and `(` a subshell.
    fn holds_commands(self) -> bool {
        matches!(self, Frame::Script | Frame::Parens | Frame::Backquotes)
    }

    fn is_braces(self) -> bool {
        matches!(self, Frame::Braces { .. })
    }
}

/// Where the word of the parameter expansion at the start of `rest` (`${…`)
/// begins, as a byte offset in `rest`: after a `-`, `=`, `?` or `+` operator
/// (also with a `:` before it) or a `#`, `%`, `/`, `^` or `,` one (also
/// doubled). `None` when there is no such operator: then the text is a
/// parameter name or bash evaluates it as arithmetic (`${x:1:2}`), as it
/// does an array subscript (`${a[i]:-word}` has a word after the subscript).
fn braces_word_at(rest: &str) -> Option<usize> {
    let bytes = rest.as_bytes();
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let mut i = 2;
    // `${#x}` and `${!x}`: the length of `x`, and indirection.
    if matches!(bytes.get(i), Some(b'#' | b'!')) && bytes.get(i + 1).is_some_and(is_name) {
        i += 1;
    }
    match *bytes.get(i)? {
        b if is_name(&b) => {
            while bytes.get(i).is_some_and(is_name) {
                i += 1;
            }
        }
        b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!' => i += 1,
        _ => return None,
    }
    // An array subscript; nested brackets are counted.
    if bytes.get(i) == Some(&b'[') {
        let mut depth = 0;
        loop {
            match *bytes.get(i)? {
                b'[' => depth += 1,
                b']' if depth == 1 => break,
                b']' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        i += 1;
    }
    let operator = &rest[i..];
    let length = if [
        ":-", ":=", ":?", ":+", "##", "%%", "//", "/#", "/%", "^^", ",,",
    ]
    .iter()
    .any(|o| operator.starts_with(o))
    {
        2
    } else if operator.starts_with(['-', '=', '?', '+', '#', '%', '/', '^', ',']) {
        1
    } else {
        return None;
    };
    Some(i + length)
}

/// Whether the innermost backquoted command is inside `"…"`, where its text
/// also loses the `\` of `\"`.
fn backquotes_in_double(stack: &[Frame]) -> bool {
    let Some(at) = stack.iter().rposition(|f| *f == Frame::Backquotes) else {
        return false;
    };
    stack[..at].iter().rev().find(|f| !f.is_braces()) == Some(&Frame::Double)
}

/// How a macro is quoted where it stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Quoting {
    /// Bare shell words: the command line, `$(…)`, backquotes, `${x:-…}`.
    Bare,
    /// Inside `"…"` (also `"${x:-…}"` and `"$(…"…")"`).
    Double,
    /// Inside `'…'`.
    Single,
}

/// Where a macro stands in shell text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    quoting: Quoting,
    /// Where the shell expands the text and then evaluates it as an
    /// arithmetic expression, also within quotes: `$((…))`, and in bash
    /// `$[…]`, `((…))`, array subscripts and `${x:offset:length}` (bash even
    /// runs `$(…)` found in array subscripts of the text it evaluates).
    arithmetic: bool,
    /// How many backquoted command substitutions enclose it; each one removes
    /// a level of `\` escapes from its text before reading it.
    backquotes: usize,
}

impl Place {
    /// The place of position `at` of the text, inside the frames of `stack`.
    fn of(stack: &[Frame], at: usize) -> Place {
        let quoting =
            stack
                .iter()
                .rev()
                .find(|f| !f.is_braces())
                .map_or(Quoting::Bare, |f| match f {
                    Frame::Single => Quoting::Single,
                    Frame::Double => Quoting::Double,
                    _ => Quoting::Bare,
                });
        let arithmetic = stack
            .iter()
            .rev()
            .find_map(|f| match *f {
                Frame::Arithmetic(_) | Frame::Brackets(_) => Some(true),
                Frame::Braces { word_at } if word_at.is_none_or(|w| at < w) => Some(true),
                f if f.holds_commands() => Some(false),
                _ => None,
            })
            .unwrap_or(false);
        let backquotes = stack.iter().filter(|f| **f == Frame::Backquotes).count();
        Place {
            quoting,
            arithmetic,
            backquotes,
        }
    }
}

/// Copies shell `text`, replacing each occurrence of one of `tokens` by
/// `replace(index of the token, where it stands)`. Tokens behind a backslash
/// escape and in comments stay as written; replacements are not searched for
/// tokens again. Where tokens overlap, the first listed one that matches wins.
fn substitute_with(
    text: &str,
    tokens: &[&str],
    mut replace: impl FnMut(usize, Place) -> String,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut stack = vec![Frame::Script];
    let mut prev: Option<char> = None;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let at = text.len() - rest.len();
        if let Some(i) = tokens
            .iter()
            .position(|t| !t.is_empty() && rest.starts_with(t))
        {
            out.push_str(&replace(i, Place::of(&stack, at)));
            prev = tokens[i].chars().last();
            rest = &rest[tokens[i].len()..];
            continue;
        }
        let top = *stack.last().expect("the script frame is never closed");
        let next = rest[c.len_utf8()..].chars().next();
        let in_backquotes = stack.contains(&Frame::Backquotes);
        let mut taken = c.len_utf8();
        match c {
            // A comment runs to the end of the line (in backquotes: to their end).
            '#' if top.holds_commands()
                && prev.is_none_or(|p| p.is_whitespace() || ";&|()<>`".contains(p)) =>
            {
                let end = if in_backquotes { "\n`" } else { "\n" };
                taken = rest.find(|ch| end.contains(ch)).unwrap_or(rest.len());
            }
            // In backquotes inside "…", `\"` is a `"` of the backquoted command:
            // the shell removes the `\` before reading that command.
            '\\' if next == Some('"') && in_backquotes && backquotes_in_double(&stack) => {}
            '\\' => {
                // Backquotes remove a level of `\` before `$`, `` ` `` and `\`
                // even inside quotes; `"…"` escapes only a few characters.
                let escapes = match top {
                    Frame::Single => in_backquotes && next.is_some_and(|n| "$`\\".contains(n)),
                    Frame::Double => next.is_some_and(escapable_in_double),
                    _ => next.is_some(),
                };
                if escapes {
                    taken += next.map_or(0, char::len_utf8);
                }
                // `\\` in backquotes is a single `\` of the backquoted command,
                // which escapes the character after it there.
                if escapes && in_backquotes && next == Some('\\') && top != Frame::Single {
                    let after = &rest[taken..];
                    let unescaped = if backquotes_in_double(&stack) {
                        "$`\\\""
                    } else {
                        "$`\\"
                    };
                    let (escaped, length) =
                        match after.strip_prefix('\\').and_then(|a| a.chars().next()) {
                            Some(e) if unescaped.contains(e) => (Some(e), 1 + e.len_utf8()),
                            _ => after
                                .chars()
                                .next()
                                .map_or((None, 0), |e| (Some(e), e.len_utf8())),
                        };
                    if escaped.is_some_and(|e| top != Frame::Double || escapable_in_double(e)) {
                        taken += length;
                    }
                }
            }
            // The first unescaped backquote ends a backquoted command, even inside quotes.
            '`' if in_backquotes => while stack.pop() != Some(Frame::Backquotes) {},
            '`' if top != Frame::Single => stack.push(Frame::Backquotes),
            '\'' => match top {
                Frame::Single => {
                    stack.pop();
                }
                // Literal inside "…", also in "${x:-'…'}", and in arithmetic,
                // where the shell still expands `$(…)` between quotes.
                Frame::Double | Frame::Arithmetic(_) | Frame::Brackets(_) => {}
                Frame::Braces { .. } if Place::of(&stack, at).quoting == Quoting::Double => {}
                _ => stack.push(Frame::Single),
            },
            '"' => match top {
                Frame::Single => {}
                Frame::Double => {
                    stack.pop();
                }
                _ => stack.push(Frame::Double),
            },
            '$' if top != Frame::Single => {
                if rest.starts_with("$((") {
                    stack.push(Frame::Arithmetic(0));
                    taken = 3;
                } else if rest.starts_with("$(") {
                    stack.push(Frame::Parens);
                    taken = 2;
                } else if rest.starts_with("${") {
                    let word_at = braces_word_at(rest).map(|w| at + w);
                    stack.push(Frame::Braces { word_at });
                    taken = 2;
                } else if rest.starts_with("$[") {
                    stack.push(Frame::Brackets(0));
                    taken = 2;
                }
            }
            // bash reads `((` where a command starts as an arithmetic command.
            '(' if top.holds_commands() && next == Some('(') => {
                stack.push(Frame::Arithmetic(0));
                taken = 2;
            }
            '(' => match top {
                Frame::Arithmetic(depth) => {
                    *stack.last_mut().expect("top") = Frame::Arithmetic(depth + 1)
                }
                f if f.holds_commands() => stack.push(Frame::Parens),
                _ => {}
            },
            ')' => match top {
                Frame::Parens => {
                    stack.pop();
                }
                Frame::Arithmetic(0) => {
                    stack.pop();
                    if next == Some(')') {
                        taken += 1;
                    }
                }
                Frame::Arithmetic(depth) => {
                    *stack.last_mut().expect("top") = Frame::Arithmetic(depth - 1)
                }
                _ => {}
            },
            '[' => {
                if let Frame::Brackets(depth) = top {
                    *stack.last_mut().expect("top") = Frame::Brackets(depth + 1);
                }
            }
            ']' => match top {
                Frame::Brackets(0) => {
                    stack.pop();
                }
                Frame::Brackets(depth) => {
                    *stack.last_mut().expect("top") = Frame::Brackets(depth - 1)
                }
                _ => {}
            },
            '}' if top.is_braces() => {
                stack.pop();
            }
            _ => {}
        }
        out.push_str(&rest[..taken]);
        prev = rest[..taken].chars().last().or(prev);
        rest = &rest[taken..];
    }
    out
}

/// Replaces every `token` in shell text with `value`, quoted for the place it
/// appears: shell-quoted when bare, escaped inside `"…"` and `'…'` (and for
/// the backquotes around it). So `$PluginDir$/bin/x`, `"$PluginDir$/bin/x"`
/// and `'$PluginDir$/bin/x'` all stay one word naming the same file whatever
/// characters `value` contains. A `token` behind a backslash escape is left
/// alone. Not for untrusted values where the shell evaluates the text as
/// arithmetic (`$((…))`): plugin tools cannot write that (`$` is only for
/// macros, parentheses are rejected), and the IDE's macros go through
/// [`tool_script`].
pub(crate) fn substitute(text: &str, token: &str, value: &str) -> String {
    substitute_with(text, &[token], |_, place| literal(value, place))
}

/// `value` written so that the shell reads exactly `value` at `place` (as
/// one word, or part of one). An empty value outside quotes is no text at
/// all, like an empty variable in `sh`.
fn literal(value: &str, place: Place) -> String {
    let quoted = match place.quoting {
        Quoting::Bare if value.is_empty() => String::new(),
        Quoting::Bare => quote(value),
        Quoting::Single => value.replace('\'', r"'\''"),
        // A line break stays as it is: inside "…" only backslash-newline is
        // special (a line continuation, which the shell removes).
        Quoting::Double => value
            .chars()
            .flat_map(|c| {
                let escape = (c != '\n' && escapable_in_double(c)).then_some('\\');
                escape.into_iter().chain(std::iter::once(c))
            })
            .collect(),
    };
    (0..place.backquotes).fold(quoted, |text, _| {
        text.chars()
            .flat_map(|c| {
                let escape = matches!(c, '$' | '`' | '\\').then_some('\\');
                escape.into_iter().chain(std::iter::once(c))
            })
            .collect()
    })
}

/// Quotes `s` for a POSIX shell when it contains anything but [plain](is_plain) characters.
pub(crate) fn quote(s: &str) -> String {
    if is_plain(s) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// Text that reads the same at every place of shell text: letters, digits
/// and `/._-+:@%=`.
fn is_plain(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+:@%=".contains(c))
}

/// The `sh` script that runs an external tool: `exec <program> <arguments>`
/// with the IDE's macros filled in. `values` pairs macro names with their
/// values (`("FilePath", "/p/my file.py")` for `$FilePath$`).
///
/// Macro values come from file names, which anyone can choose, so they never
/// become shell syntax. A value that is a plain word (letters, digits and
/// `/._-+:@%=`) is written in place. Any other value is assigned to a shell
/// variable at the top of the script (`rustpy_FilePath='…'`), and the command
/// refers to that variable, quoted for the place the macro stands: bare,
/// inside `"…"` or `'…'`, `$(…)`, backquotes or `${…}`. The shell never
/// reads the value of a variable as commands, so a file name with spaces,
/// quotes, `;`, `$(…)` or backquotes is passed on as text (one argument
/// where the macro is one word) and never runs as a command. That holds
/// unless the tool's own command evaluates text as code: `sh -c '…'`,
/// `eval`, bash's `let` and `[[ … -eq … ]]`, or arithmetic on what a command
/// substitution prints (`$(( $(echo $FilePath$) ))`). Where the shell
/// evaluates the text itself as arithmetic, a macro must be a number, and
/// anything else is an error: in `$((…))`, and bash's `$[…]`, `((…))`, array
/// subscripts and `${x:offset:length}`. An empty value outside quotes is no
/// argument at all, like an empty variable in `sh`. Values are not searched
/// for macros again; macros without a value stay as written.
///
/// ```
/// let script = rustpy_plugins::tool_script(
///     "ruff",
///     "check $FilePath$ --line=$LineNumber$",
///     &[("FilePath", "/p/my $(odd) file.py"), ("LineNumber", "7")],
/// )
/// .unwrap();
/// assert_eq!(
///     script,
///     "#!/bin/sh\nrustpy_FilePath='/p/my $(odd) file.py'\nexec ruff check \"${rustpy_FilePath}\" --line=7\n"
/// );
/// ```
pub fn tool_script(
    program: &str,
    arguments: &str,
    values: &[(&str, &str)],
) -> Result<String, String> {
    let tokens: Vec<String> = values.iter().map(|(name, _)| format!("${name}$")).collect();
    let tokens: Vec<&str> = tokens.iter().map(String::as_str).collect();
    let variables = variable_names(values);
    let mut used = vec![false; values.len()];
    let mut error: Option<String> = None;
    // One text, as `sh` reads it: a quote opened in the program may close in the arguments.
    let command = substitute_with(&format!("{program} {arguments}"), &tokens, |i, place| {
        let (name, value) = values[i];
        if value.is_empty() {
            return String::new();
        }
        if place.arithmetic {
            if value.chars().all(|c| c.is_ascii_digit()) {
                return value.to_string();
            }
            error.get_or_insert_with(|| {
                format!(
                    "`${name}$` stands where the shell evaluates text as arithmetic \
                     (`$((…))` or the like), and its value {value:?} is not a number"
                )
            });
            return String::new();
        }
        if is_plain(value) {
            return value.to_string();
        }
        used[i] = true;
        let variable = &variables[i];
        match place.quoting {
            Quoting::Bare => format!("\"${{{variable}}}\""),
            Quoting::Double => format!("${{{variable}}}"),
            Quoting::Single => format!("'\"${{{variable}}}\"'"),
        }
    });
    if let Some(error) = error {
        return Err(error);
    }
    let mut script = String::from("#!/bin/sh\n");
    for (i, variable) in variables.iter().enumerate().filter(|(i, _)| used[*i]) {
        let value = values[i].1.replace('\'', r"'\''");
        script.push_str(&format!("{variable}='{value}'\n"));
    }
    script.push_str(&format!("exec {command}\n"));
    Ok(script)
}

/// Shell variable names for the macro values: `rustpy_FilePath`.
fn variable_names(values: &[(&str, &str)]) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(values.len());
    for (i, (name, _)) in values.iter().enumerate() {
        let clean: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let mut variable = format!("rustpy_{clean}");
        if names.contains(&variable) {
            variable = format!("{variable}_{i}");
        }
        names.push(variable);
    }
    names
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
        // Backslash-newline is a line continuation, outside quotes and in "…".
        assert_eq!(words("a\\\nb \"c\\\nd\" \\\n"), ["ab", "cd"]);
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
        // A line break inside "…" is written as it is, not as a line continuation.
        assert_eq!(substitute("\"$D$\"", t, "/p/a\nb"), "\"/p/a\nb\"");
    }

    #[test]
    fn places_follow_nesting() {
        let place = |text: &str| {
            let mut found = Vec::new();
            substitute_with(text, &["$M$"], |_, place| {
                found.push(place);
                String::new()
            });
            found
        };
        let bare = Place {
            quoting: Quoting::Bare,
            arithmetic: false,
            backquotes: 0,
        };
        let double = Place {
            quoting: Quoting::Double,
            ..bare
        };
        let single = Place {
            quoting: Quoting::Single,
            ..bare
        };
        assert_eq!(place("$M$ \"$M$\" '$M$'"), [bare, double, single]);
        // Inside $(…) the shell reads commands again, also within "…".
        assert_eq!(place("\"$(basename $M$)\""), [bare]);
        assert_eq!(place("\"$(dirname \"$M$\")\" $M$"), [double, bare]);
        assert_eq!(place("\"$(a \"$(b '$M$')\")\""), [single]);
        assert_eq!(place("(cd x; echo $M$) \"$M$\""), [bare, double]);
        // Backquotes, also inside "…"; quotes in them do not hide the closing one.
        let in_backquotes = Place {
            backquotes: 1,
            ..bare
        };
        assert_eq!(place("`basename $M$` $M$"), [in_backquotes, bare]);
        assert_eq!(
            place("\"`basename \"$M$\"`\""),
            [Place {
                backquotes: 1,
                ..double
            }]
        );
        // ${…} is quoted like the text around it; '…' is literal in "${…}".
        assert_eq!(place("${X:-$M$} \"${X:-$M$}\""), [bare, double]);
        assert_eq!(place("\"${X:-'$M$'}\" ${X:-'$M$'}"), [double, single]);
        // $((…)), also with parentheses and quotes inside, but not in $(…) there.
        let arithmetic = Place {
            arithmetic: true,
            ..bare
        };
        assert_eq!(place("$(( ($M$ + 1) * 2 )) $M$"), [arithmetic, bare]);
        assert_eq!(
            place("$(( \"$M$\" )) $(( $(wc -l $M$) ))"),
            [
                Place {
                    arithmetic: true,
                    ..double
                },
                bare
            ]
        );
        // bash's other arithmetic: $[…], the ((…)) command, array subscripts
        // and substring offsets, but not the word of ${x:-word}.
        let arithmetic_in_double = Place {
            arithmetic: true,
            ..double
        };
        assert_eq!(
            place("$[ $M$ + a[1] ] $M$ \"$[ \"$M$\" ]\""),
            [arithmetic, bare, arithmetic_in_double]
        );
        assert_eq!(
            place("$( (( $M$ > 1 )) && echo $M$ ) ( ($M$) )"),
            [arithmetic, bare, bare]
        );
        assert_eq!(
            place("${X:$M$} \"${X:1:$M$}\" ${A[$M$]} ${A[$M$]:-$M$} ${#A[$M$]}"),
            [
                arithmetic,
                arithmetic_in_double,
                arithmetic,
                arithmetic,
                bare,
                arithmetic
            ]
        );
        assert_eq!(
            place("${X:-$M$} ${X-$M$} ${X:+$M$} ${X#$M$} ${X%%$M$} ${X/$M$/$M$} ${X: -$M$}"),
            [bare, bare, bare, bare, bare, bare, bare, arithmetic]
        );
        assert_eq!(
            place("${X:\"$M$\"} ${X:-\"$M$\"}"),
            [arithmetic_in_double, double]
        );
        // In backquotes inside "…", `\"` quotes for the backquoted command and
        // `\\` is one backslash there, which escapes what follows.
        let backquoted = |quoting| Place {
            quoting,
            backquotes: 1,
            ..bare
        };
        assert_eq!(
            place("\"`basename \\\"$M$\\\"` `echo \\\\\\\"$M$\\\\\\\"`\""),
            [backquoted(Quoting::Double), backquoted(Quoting::Bare)]
        );
        assert_eq!(
            place("`echo \\\"$M$\\\"` `echo \"\\\\$M$\"`"),
            [backquoted(Quoting::Bare)]
        );
        // Escaped macros and comments are not macros; '…' and "…" in a comment are no quotes.
        assert_eq!(place("\\$M$ \"\\$M$\" # it's $M$\n$M$"), [bare]);
        assert_eq!(place("a#b $M$"), [bare]);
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
        // A comma could take part in bash's brace expansion.
        assert_eq!(quote("a,b"), "'a,b'");
    }

    fn exec_line(script: &str) -> &str {
        script.lines().last().unwrap()
    }

    #[test]
    fn tool_scripts_pass_values_that_are_not_plain_words_in_variables() {
        let values = [
            ("FilePath", "/p/my file.py"),
            ("LineNumber", "12"),
            ("FileDir", "/p"),
        ];
        let script = tool_script(
            "check",
            "$FilePath$ --line $LineNumber$ --dir=$FileDir$",
            &values,
        )
        .unwrap();
        assert_eq!(
            script,
            "#!/bin/sh\nrustpy_FilePath='/p/my file.py'\nexec check \"${rustpy_FilePath}\" --line 12 --dir=/p\n"
        );
        let script =
            tool_script("echo", "\"$FilePath$\" '$FilePath$' x$FilePath$", &values).unwrap();
        assert_eq!(
            exec_line(&script),
            "exec echo \"${rustpy_FilePath}\" ''\"${rustpy_FilePath}\"'' x\"${rustpy_FilePath}\""
        );
        // Values are not expanded again; macros without a value stay as written.
        let tricky = [("FilePath", "/p/$LineNumber$.py"), ("LineNumber", "3")];
        let script = tool_script("echo", "$FilePath$ $LineNumber$ $Other$", &tricky).unwrap();
        assert_eq!(
            script,
            "#!/bin/sh\nrustpy_FilePath='/p/$LineNumber$.py'\nexec echo \"${rustpy_FilePath}\" 3 $Other$\n"
        );
        assert_eq!(
            tool_script("plain", "", &[]).unwrap(),
            "#!/bin/sh\nexec plain \n"
        );
        // An empty value is no argument bare, an empty one when quoted.
        let empty = [("FilePath", "")];
        assert_eq!(
            exec_line(&tool_script("check", "$FilePath$ --x \"$FilePath$\"", &empty).unwrap()),
            "exec check  --x \"\""
        );
        // Quotes the user opened in the program may close in the arguments.
        assert_eq!(
            exec_line(&tool_script("sh -c 'echo", "$FilePath$'", &values).unwrap()),
            "exec sh -c 'echo '\"${rustpy_FilePath}\"''"
        );
    }

    #[test]
    fn arithmetic_takes_only_numbers() {
        let values = [("LineNumber", "41"), ("FilePath", "/p/a[$(touch x)]")];
        assert_eq!(
            exec_line(&tool_script("echo", "$(( $LineNumber$ + 1 ))", &values).unwrap()),
            "exec echo $(( 41 + 1 ))"
        );
        for text in [
            "$(( $FilePath$ ))",
            "$(( \"$FilePath$\" ))",
            "$(( '$FilePath$' ))",
            // bash evaluates these as arithmetic too.
            "$[ $FilePath$ ]",
            "\"$[ \"$FilePath$\" ]\"",
            "$( (( $FilePath$ )) && echo y)",
            "\"${HOME:$FilePath$}\"",
            "\"${HOME:0:\"$FilePath$\"}\"",
            "${A[$FilePath$]}",
        ] {
            let error = tool_script("echo", text, &values).unwrap_err();
            assert!(
                error.contains("`$FilePath$`") && error.contains("not a number"),
                "{text}: {error}"
            );
        }
        for (text, expected) in [
            ("$[ $LineNumber$ + 1 ]", "$[ 41 + 1 ]"),
            ("\"${HOME:$LineNumber$}\"", "\"${HOME:41}\""),
            (
                "\"${UNSET:-$FilePath$}\"",
                "\"${UNSET:-${rustpy_FilePath}}\"",
            ),
        ] {
            assert_eq!(
                exec_line(&tool_script("echo", text, &values).unwrap()),
                format!("exec echo {expected}")
            );
        }
        // In a command substitution inside $((…)) the value is an argument again.
        assert_eq!(
            exec_line(&tool_script("echo", "$(( $(wc -l < $FilePath$) + 1 ))", &values).unwrap()),
            "exec echo $(( $(wc -l < \"${rustpy_FilePath}\") + 1 ))"
        );
    }

    /// Shells to run scripts with: `sh`, and bash when it is installed (it is
    /// `/bin/sh` on several systems and reads more syntax than POSIX).
    #[cfg(unix)]
    fn shells() -> Vec<&'static str> {
        let mut shells = vec!["sh"];
        if std::path::Path::new("/bin/bash").exists() {
            shells.push("/bin/bash");
        }
        shells
    }

    /// Runs `script` with `shell`; returns stdout.
    #[cfg(unix)]
    fn run(shell: &str, dir: &std::path::Path, script: &str) -> String {
        let path = dir.join("tool.sh");
        std::fs::write(&path, script).unwrap();
        let out = std::process::Command::new(shell)
            .arg(&path)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{shell} {script:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// File names that try to run `touch <marker>` in every way shell syntax allows.
    #[cfg(unix)]
    fn hostile_names(marker: &std::path::Path) -> Vec<String> {
        let m = marker.display();
        vec![
            format!("/p/a $(touch {m}) b.py"),
            format!("/p/x`touch {m}`.py"),
            format!("/p/y; touch {m} #.py"),
            format!("/p/x;touch {m};.py"),
            format!("/p/a\"$(touch {m})\".py"),
            format!("/p/q'$(touch {m})'.py"),
            format!("/p/b}}$(touch {m}){{.py"),
            format!("/p/c)$(touch {m})(.py"),
            format!("/p/d\\'; touch {m}; #.py"),
            format!("/p/e\nX\ntouch {m}\n.py"),
            // bash runs `$(…)` in array subscripts of text it evaluates as arithmetic.
            format!("a[$(touch {m})]"),
            "/p/it's \"quoted\" \\ $HOME * [x].py".to_string(),
            "/p/line\nbreak.py".to_string(),
            "/p/tab\there.py".to_string(),
            "/p/ünïcode ✓.py".to_string(),
        ]
    }

    #[cfg(unix)]
    fn file_name(path: &str) -> String {
        path.rsplit('/').next().unwrap().to_string()
    }

    #[cfg(unix)]
    fn parent(path: &str) -> String {
        path.rsplit_once('/').unwrap().0.to_string()
    }

    /// File names with shell syntax reach the program as text when the tool
    /// runs the way the IDE runs it, wherever the macro stands: bare, quoted,
    /// inside command substitutions (also nested in "…"), backquotes or ${…}.
    #[cfg(unix)]
    #[test]
    fn hostile_file_names_reach_the_program_as_text() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let same = |n: &str| n.to_string();
        // What the program gets for a file name.
        type Expected = fn(&str) -> String;
        let contexts: [(&str, Expected); 16] = [
            ("$FilePath$", same),
            ("\"$FilePath$\"", same),
            ("'$FilePath$'", same),
            ("--file=$FilePath$", |n| format!("--file={n}")),
            ("\"[$FilePath$]\"", |n| format!("[{n}]")),
            ("\"$(basename $FilePath$)\"", file_name),
            ("\"$(basename \"$FilePath$\")\"", file_name),
            ("\"$(dirname \"$FilePath$\")\"", parent),
            ("\"$(printf '%s' \"$(basename '$FilePath$')\")\"", file_name),
            ("\"`basename $FilePath$`\"", file_name),
            ("\"`basename \"$FilePath$\"`\"", file_name),
            // The classic way to quote inside "`…`": the shell turns `\"` into `"`.
            ("\"`basename \\\"$FilePath$\\\"`\"", file_name),
            ("\"`printf '%s' \\\"<$FilePath$>\\\"`\"", |n| {
                format!("<{n}>")
            }),
            ("\"${UNSET_X:-$FilePath$}\"", same),
            ("${UNSET_X:-\"$FilePath$\"}", same),
            ("\"${UNSET_X:-${UNSET_Y:-'$FilePath$'}}\"", |n| {
                format!("'{n}'")
            }),
        ];
        for shell in shells() {
            for name in hostile_names(&marker) {
                for (args, expected) in &contexts {
                    let script =
                        tool_script("printf '[%s]\\n'", args, &[("FilePath", &name)]).unwrap();
                    let out = run(shell, tmp.path(), &script);
                    assert!(
                        !marker.exists(),
                        "{shell}: {args} with {name:?} ran a command:\n{script}"
                    );
                    assert_eq!(
                        out,
                        format!("[{}]\n", expected(&name)),
                        "{shell}: {args} with {name:?}:\n{script}"
                    );
                }
            }
        }
    }

    /// Review finding: inside "…" a line break of a value was written as
    /// backslash-newline, which the shell removes as a line continuation
    /// (`"$PluginDir$"` named `/p/ab` for `/p/a<newline>b`).
    #[cfg(unix)]
    #[test]
    fn line_breaks_in_values_reach_the_program() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = "/p/a\nb c\\\n";
        for shell in shells() {
            for text in ["$D$/x", "\"$D$/x\"", "'$D$/x'", "\"[$D$]\"/x"] {
                let script = format!("printf '[%s]\\n' {}\n", substitute(text, "$D$", dir));
                let expected = if text.contains('[') {
                    format!("[[{dir}]/x]\n")
                } else {
                    format!("[{dir}/x]\n")
                };
                assert_eq!(
                    run(shell, tmp.path(), &script),
                    expected,
                    "{shell}: {text}\n{script}"
                );
            }
            let script =
                tool_script("printf '[%s]\\n'", "\"$FilePath$\"", &[("FilePath", dir)]).unwrap();
            assert_eq!(
                run(shell, tmp.path(), &script),
                format!("[{dir}]\n"),
                "{shell}\n{script}"
            );
        }
    }

    /// Numbers still work where bash evaluates arithmetic; anything else is
    /// refused there (`arithmetic_takes_only_numbers`).
    #[cfg(unix)]
    #[test]
    fn bash_arithmetic_gets_numbers() {
        if !std::path::Path::new("/bin/bash").exists() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let values = [("LineNumber", "3"), ("FilePath", "/p/abcdefgh.py")];
        for (args, expected) in [
            ("\"$(( $LineNumber$ * 2 ))\"", "6"),
            ("\"$[ $LineNumber$ + 1 ]\"", "4"),
            ("\"$( (( $LineNumber$ > 2 )) && echo big)\"", "big"),
            ("\"$(x=abcdefgh; echo ${x:1:$LineNumber$})\"", "bcd"),
            ("\"$(a='x y z'; set -- $a; echo ${@:$LineNumber$})\"", "z"),
        ] {
            let script = tool_script("printf '[%s]\\n'", args, &values).unwrap();
            let out = run("/bin/bash", tmp.path(), &script);
            assert_eq!(out, format!("[{expected}]\n"), "{args}\n{script}");
        }
    }

    /// Syntax the scanner does not follow (here-documents, `case` patterns
    /// inside `$(…)`, bash's `$'…'`) can get a value quoted for the wrong
    /// place, but the value is still never read as commands.
    #[cfg(unix)]
    #[test]
    fn values_never_run_in_syntax_the_scanner_does_not_follow() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("ran");
        let contexts = [
            "\"$(cat <<X\n$FilePath$\nX\n)\"",
            "\"$(cat <<'X'\n$FilePath$\nX\n)\"",
            "\"$(case x in x) printf '%s' $FilePath$;; esac)\"",
            "$'$FilePath$'",
            "$'a\\'$FilePath$'",
        ];
        for shell in shells() {
            for name in hostile_names(&marker) {
                for args in contexts {
                    let script =
                        tool_script("printf '[%s]\\n'", args, &[("FilePath", &name)]).unwrap();
                    let path = tmp.path().join("tool.sh");
                    std::fs::write(&path, &script).unwrap();
                    let _ = std::process::Command::new(shell)
                        .arg(&path)
                        .current_dir(tmp.path())
                        .output()
                        .unwrap();
                    assert!(
                        !marker.exists(),
                        "{shell}: {args:?} with {name:?} ran a command:\n{script}"
                    );
                }
            }
        }
    }
}
