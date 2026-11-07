//! Whitespace-only PHPDoc layout. Type expressions and tag payload tokens
//! remain intact; examples, annotations and fenced/preformatted text are kept.
use rustphp_settings::php_style::PhpStyle;

#[derive(Clone)]
struct Tag {
    tag: String,
    ty: String,
    name: String,
    descriptions: Vec<String>,
}

enum Block {
    Blank,
    Text(Vec<String>),
    Tag(Tag),
    Literal(String),
}

pub(super) fn identity(text: &str) -> String {
    let Some(lines) = contents(text) else {
        return text.lines().map(str::trim).collect::<Vec<_>>().join("\n");
    };
    // Layout whitespace is insignificant, but quoted literal types and inline
    // code are content. Keep their bytes so verification catches accidental
    // changes such as turning a shape key 'a  b' into 'a b'. The layout keeps
    // every line with a quote verbatim, so a quote is literal only when it
    // closes on its own line: an apostrophe in prose (`'path.`) or a lone
    // backtick must not swallow the rest of the block, whose tag alignment
    // the layout may legitimately change.
    let mut out = String::new();
    let mut space = false;
    for line in &lines {
        let mut quote = None;
        let mut previous = None;
        let mut escaped = false;
        for (at, ch) in line.char_indices() {
            if let Some(active) = quote {
                out.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == active {
                    quote = None;
                }
            } else if ch.is_whitespace() {
                space = !out.is_empty();
            } else {
                if space {
                    out.push(' ');
                    space = false;
                }
                out.push(ch);
                if starts_quote(previous, ch) && closes_on_line(&line[at + ch.len_utf8()..], ch) {
                    quote = Some(ch);
                }
            }
            previous = Some(ch);
        }
        space = !out.is_empty();
    }
    out
}

fn closes_on_line(rest: &str, quote: char) -> bool {
    let mut escaped = false;
    for ch in rest.chars() {
        if escaped {
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == quote {
            return true;
        }
    }
    false
}

fn starts_quote(previous: Option<char>, ch: char) -> bool {
    ch == '`'
        || (matches!(ch, '\'' | '"')
            && previous.is_none_or(|previous| !previous.is_alphanumeric() && previous != '_'))
}

fn quoted_prose(text: &str) -> bool {
    let mut previous = None;
    for ch in text.chars() {
        if starts_quote(previous, ch) {
            return true;
        }
        previous = Some(ch);
    }
    false
}

fn contents(text: &str) -> Option<Vec<String>> {
    let inner = text.strip_prefix("/**")?.strip_suffix("*/")?;
    if !inner.contains('\n') {
        return Some(vec![inner.trim().to_string()]);
    }
    let mut lines = Vec::new();
    for (number, line) in inner.lines().enumerate() {
        if number == 0 {
            if !line.trim().is_empty() {
                lines.push(line.trim().into());
            }
            continue;
        }
        let line = line.trim_start();
        if line.is_empty() {
            lines.push(String::new());
        } else {
            let line = line.strip_prefix('*')?;
            lines.push(line.strip_prefix(' ').unwrap_or(line).trim_end().into());
        }
    }
    // The whitespace between the last newline and */ is syntax, not a body line.
    if inner
        .rsplit('\n')
        .next()
        .is_some_and(|line| line.trim().is_empty())
    {
        lines.pop();
    }
    Some(lines)
}

pub(super) fn format(text: &str, indent: &str, column: usize, style: &PhpStyle) -> Option<String> {
    if text.len() > 65_536 || text.lines().count() > 512 {
        return None;
    }
    let lines = contents(text)?;
    let wrap = style.flag("PHPDOC_WRAP_LONG_LINES");
    let mut tag_context = false;
    for line in &lines {
        if line.starts_with('@') {
            tag_context = parse_tag(line).is_some();
        } else if line.trim().is_empty() {
            tag_context = false;
        }
        if line.contains("```")
            || line.contains("~~~")
            || line.contains("<pre")
            || line.contains("<code")
            || ((!tag_context) && (line.starts_with("    ") || line.starts_with('\t')))
            || (line.starts_with('@')
                && line.contains(['(', '{', '[', '<'])
                && parse_tag(line).is_none())
        {
            return None;
        }
    }
    if !text.contains('\n')
        && (!wrap || lines[0].chars().count() + column + 7 <= style.number("RIGHT_MARGIN"))
    {
        let tag = parse_tag(&lines[0])?;
        let (tag_space, type_space, desc_space) = spaces(style, &tag);
        let mut content = header(&tag, tag_space, type_space, 0);
        if let Some(description) = tag
            .descriptions
            .first()
            .filter(|description| !description.is_empty())
        {
            content.push_str(&" ".repeat(desc_space));
            content.push_str(description);
        }
        let result = format!("/** {content} */");
        return (result != text).then_some(result);
    }
    let mut blocks = Vec::new();
    let mut cursor = 0;
    while cursor < lines.len() {
        let line = &lines[cursor];
        if line.trim().is_empty() {
            if style.flag("PHPDOC_KEEP_BLANK_LINES") {
                blocks.push(Block::Blank);
            }
            cursor += 1;
        } else if let Some(mut tag) = parse_tag(line) {
            cursor += 1;
            while cursor < lines.len()
                && !lines[cursor].trim().is_empty()
                && !lines[cursor].trim_start().starts_with('@')
                && !literal_prose(&lines[cursor])
            {
                tag.descriptions.push(lines[cursor].clone());
                cursor += 1;
            }
            blocks.push(Block::Tag(tag));
        } else if line.starts_with('@') || literal_prose(line) {
            blocks.push(Block::Literal(line.clone()));
            cursor += 1;
        } else {
            let mut paragraph = vec![line.clone()];
            cursor += 1;
            while cursor < lines.len()
                && !lines[cursor].trim().is_empty()
                && !lines[cursor].starts_with('@')
                && !literal_prose(&lines[cursor])
            {
                paragraph.push(lines[cursor].clone());
                cursor += 1;
            }
            blocks.push(Block::Text(paragraph));
        }
    }
    let available = style
        .number("RIGHT_MARGIN")
        .clamp(20, 1000)
        .saturating_sub(column + 3)
        .max(8);
    // Align across tag separators as well: adding required blank lines must
    // not change the columns selected on a subsequent formatting pass.
    let all_tags: Vec<_> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::Tag(tag) => Some(tag),
            _ => None,
        })
        .collect();
    let name_column = if style.flag("ALIGN_PHPDOC_PARAM_NAMES") {
        all_tags
            .iter()
            .filter(|tag| !tag.name.is_empty())
            .map(|tag| {
                let (tag_space, type_space, _) = spaces(style, tag);
                tag.tag.chars().count()
                    + tag_space
                    + tag.ty.chars().count()
                    + usize::from(!tag.ty.is_empty()) * type_space
            })
            .max()
            .unwrap_or(0)
    } else {
        0
    };
    let description_column = if style.flag("ALIGN_PHPDOC_COMMENTS") {
        all_tags
            .iter()
            .map(|tag| {
                let (tag_space, type_space, desc_space) = spaces(style, tag);
                header(tag, tag_space, type_space, name_column)
                    .chars()
                    .count()
                    + desc_space
            })
            .max()
            .unwrap_or(0)
    } else {
        0
    };
    let mut seen_tag = false;
    let mut output = Vec::new();
    let mut at = 0;
    while at < blocks.len() {
        if matches!(blocks[at], Block::Tag(_)) {
            let start = at;
            while at < blocks.len() && matches!(blocks[at], Block::Tag(_)) && at - start < 64 {
                at += 1;
            }
            let tags: Vec<_> = blocks[start..at]
                .iter()
                .filter_map(|block| match block {
                    Block::Tag(tag) => Some(tag),
                    _ => None,
                })
                .collect();
            let headers: Vec<_> = tags
                .iter()
                .map(|tag| {
                    let (tag_space, type_space, _) = spaces(style, tag);
                    header(tag, tag_space, type_space, name_column)
                })
                .collect();
            for (offset, (tag, header)) in tags.iter().zip(headers).enumerate() {
                let parameter = tag.tag.ends_with("param");
                let previous_parameter = if offset > 0 {
                    tags[offset - 1].tag.ends_with("param")
                } else {
                    start.checked_sub(1).is_some_and(|previous| matches!(&blocks[previous], Block::Tag(tag) if tag.tag.ends_with("param")))
                };
                if style.flag("PHPDOC_BLANK_LINES_AROUND_PARAMETERS")
                    && parameter != previous_parameter
                    && (offset > 0 || !output.is_empty())
                {
                    blank(&mut output);
                }
                if style.flag("PHPDOC_BLANK_LINE_BEFORE_TAGS") && !seen_tag && !output.is_empty() {
                    blank(&mut output);
                }
                seen_tag = true;
                let (_, _, desc_space) = spaces(style, tag);
                let desc_column = description_column
                    .max(header.chars().count() + desc_space)
                    .min(256);
                if tag.descriptions.iter().all(|line| line.is_empty()) {
                    output.push(header);
                    continue;
                }
                let padding = " ".repeat(desc_column.saturating_sub(header.chars().count()).max(1));
                if wrap && tag.descriptions.iter().all(|line| !literal_prose(line)) {
                    let description = tag.descriptions.join(" ");
                    let continuation =
                        " ".repeat(desc_column.min(available.saturating_sub(12)).max(4));
                    output.extend(wrap_words(
                        &description,
                        &(header + &padding),
                        &continuation,
                        available,
                    ));
                } else {
                    let first = tag.descriptions.first().map(String::as_str).unwrap_or("");
                    output.push(if first.is_empty() {
                        header
                    } else {
                        header + &padding + first
                    });
                    // A description that starts on the line below its tag
                    // (Drupal style) is a block of its own: not aligned.
                    for continuation in tag.descriptions.iter().skip(1) {
                        output.push(
                            if style.flag("ALIGN_PHPDOC_COMMENTS") && !first.is_empty() {
                                " ".repeat(desc_column) + continuation.trim()
                            } else {
                                continuation.clone()
                            },
                        );
                    }
                }
            }
            if style.flag("PHPDOC_BLANK_LINES_AROUND_PARAMETERS")
                && tags.last().is_some_and(|tag| tag.tag.ends_with("param"))
                && at < blocks.len()
                && !matches!(blocks[at], Block::Blank)
                && !matches!(&blocks[at], Block::Tag(tag) if tag.tag.ends_with("param"))
            {
                blank(&mut output);
            }
        } else {
            match &blocks[at] {
                Block::Blank => output.push(String::new()),
                Block::Literal(line) => {
                    if line.starts_with('@') {
                        if style.flag("PHPDOC_BLANK_LINE_BEFORE_TAGS")
                            && !seen_tag
                            && !output.is_empty()
                        {
                            blank(&mut output);
                        }
                        seen_tag = true;
                    }
                    output.push(line.clone());
                }
                Block::Text(lines) if wrap => {
                    output.extend(wrap_words(&lines.join(" "), "", "", available))
                }
                Block::Text(lines) => output.extend(lines.clone()),
                Block::Tag(_) => unreachable!(),
            }
            at += 1;
        }
    }
    let mut result = "/**".to_string();
    for line in output {
        result.push('\n');
        result.push_str(indent);
        result.push_str(" *");
        if !line.is_empty() {
            result.push(' ');
            result.push_str(&line);
        }
    }
    result.push('\n');
    result.push_str(indent);
    result.push_str(" */");
    (result != text.replace("\r\n", "\n")).then_some(result)
}

/// Preserve the existing safe prose/tag separator even when an annotation's
/// internal DSL prevents richer PHPDoc alignment or wrapping.
pub(super) fn separator(text: &str, indent: &str, style: &PhpStyle) -> Option<String> {
    if !style.flag("PHPDOC_BLANK_LINE_BEFORE_TAGS")
        || text.len() > 65_536
        || text.contains("```")
        || text.contains("~~~")
        || text.contains("<pre")
    {
        return None;
    }
    let mut out = text.replace("\r\n", "\n");
    let lines: Vec<_> = out.lines().collect();
    let tag = lines.iter().position(|line| {
        // A tag starts its line (`* @param`); an indented `*   @link` inside
        // a paragraph is prose, as for [`format`].
        line.trim()
            .strip_prefix('*')
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .and_then(|line| line.strip_prefix('@'))
            .is_some_and(|tag| {
                tag.chars()
                    .next()
                    .is_some_and(|ch| ch.is_ascii_alphabetic())
            })
    })?;
    if tag > 1 && lines[tag - 1].trim().starts_with("* ") {
        let at = out.match_indices('\n').nth(tag - 1)?.0;
        out.insert_str(at + 1, &format!("{indent} *\n"));
        Some(out)
    } else {
        None
    }
}

fn blank(lines: &mut Vec<String>) {
    if lines.last().is_some_and(|line| !line.is_empty()) {
        lines.push(String::new());
    }
}

fn literal_prose(line: &str) -> bool {
    quoted_prose(line)
        || line.contains('<')
        || line.contains('[')
        || line.split_whitespace().any(|word| {
            word.starts_with(['-', '+', '*', '|', '>'])
                || word.split_once('.').is_some_and(|(number, _)| {
                    !number.is_empty() && number.chars().all(|c| c.is_ascii_digit())
                })
        })
}

/// The "Spaces" options of the PHPDoc tab apply to `@param` tags (as in
/// rustphp, whose group is the parameter-tag layout; Laravel writes
/// `@param  string  $key` but `@var string` and `@return void`). Other tags
/// use single spaces.
fn spaces(style: &PhpStyle, tag: &Tag) -> (usize, usize, usize) {
    if !tag.tag.ends_with("param") {
        return (1, 1, 1);
    }
    let get = |key| style.number(key).clamp(1, 16);
    (
        get("PHPDOC_PARAM_SPACES_BETWEEN_TAG_AND_TYPE"),
        get("PHPDOC_PARAM_SPACES_BETWEEN_TYPE_AND_NAME"),
        get("PHPDOC_PARAM_SPACES_BETWEEN_NAME_AND_DESCRIPTION"),
    )
}

fn header(tag: &Tag, tag_space: usize, type_space: usize, name_column: usize) -> String {
    let mut out = tag.tag.clone();
    if !tag.ty.is_empty() {
        out.push_str(&" ".repeat(tag_space));
        out.push_str(&tag.ty);
    }
    if !tag.name.is_empty() {
        let minimum = if tag.ty.is_empty() {
            tag_space
        } else {
            type_space
        };
        out.push_str(
            &" ".repeat(
                name_column
                    .saturating_sub(out.chars().count())
                    .max(minimum)
                    .min(128),
            ),
        );
        out.push_str(&tag.name);
    }
    out
}

fn parse_tag(line: &str) -> Option<Tag> {
    let (tag, rest) = line
        .trim()
        .split_once(char::is_whitespace)
        .unwrap_or((line.trim(), ""));
    let name_tag = matches!(
        tag,
        "@param"
            | "@property"
            | "@property-read"
            | "@property-write"
            | "@var"
            | "@phpstan-param"
            | "@psalm-param"
    );
    let typed = name_tag
        || matches!(
            tag,
            "@return" | "@throws" | "@phpstan-return" | "@psalm-return"
        );
    if !typed
        && !matches!(
            tag,
            "@deprecated" | "@see" | "@since" | "@author" | "@version"
        )
    {
        return None;
    }
    let rest = rest.trim();
    if !typed {
        return Some(Tag {
            tag: tag.into(),
            ty: String::new(),
            name: String::new(),
            descriptions: vec![rest.into()],
        });
    }
    let type_end = type_prefix_end(rest)?;
    let first = &rest[..type_end];
    let (ty, name, description) = if !name_tag {
        (first, "", rest[type_end..].trim())
    } else if variable_name(first) {
        // A typeless `@param $x`.
        ("", first, rest[type_end..].trim())
    } else {
        // The name is the whitespace-delimited word right after the type. A
        // variable later in the prose (`Class::$property`) and a name glued
        // to its type (`string$text`) are not layout tokens: rewriting them
        // would change the comment's text.
        let after = rest[type_end..].trim_start();
        let name_end = after.find(char::is_whitespace).unwrap_or(after.len());
        let candidate = &after[..name_end];
        if variable_name(candidate) {
            (first, candidate, after[name_end..].trim())
        } else if tag == "@var" {
            // A @var without a name is a type-only tag; malformed @param blocks stay intact.
            (first, "", rest[type_end..].trim())
        } else {
            return None;
        }
    };
    Some(Tag {
        tag: tag.into(),
        ty: ty.into(),
        name: name.into(),
        descriptions: vec![description.into()],
    })
}

/// `$name`, `...$name`, `&$name` or `&...$name`.
fn variable_name(word: &str) -> bool {
    let name = word.trim_start_matches(['.', '&']);
    matches!(&word[..word.len() - name.len()], "" | "..." | "&" | "&...")
        && name.strip_prefix('$').is_some_and(|name| {
            !name.is_empty() && name.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
        })
}

fn type_prefix_end(text: &str) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote = None;
    let mut escaped = false;
    for (at, ch) in text.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == active {
                quote = None;
            }
            continue;
        }
        if matches!(ch, '\'' | '"') {
            quote = Some(ch);
            continue;
        }
        if matches!(ch, '(' | '[' | '{' | '<') {
            depth += 1;
        }
        if matches!(ch, ')' | ']' | '}' | '>') {
            depth -= 1;
        }
        if depth < 0 {
            return None;
        }
        if depth == 0 && ch.is_whitespace() {
            let previous = text[..at].trim_end().chars().next_back();
            let next = text[at..].trim_start();
            // `A & B` continues the type; `&$ref` and `&...$rest` start the name.
            let continues = next.starts_with('|')
                || (next.starts_with('&') && !next[1..].starts_with(['$', '.']));
            if !matches!(previous, Some('|' | '&' | ':')) && !continues {
                return Some(at);
            }
        }
    }
    (depth == 0 && quote.is_none()).then_some(text.len())
}

fn wrap_words(text: &str, first: &str, continuation: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = first.to_string();
    for word in text.split_whitespace() {
        let separator = usize::from(!current.is_empty() && !current.ends_with(' '));
        if !current.trim().is_empty()
            && current.chars().count() + separator + word.chars().count() > width
        {
            lines.push(current.trim_end().into());
            current = continuation.into();
        }
        if !current.is_empty() && !current.ends_with(' ') {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.trim().is_empty() {
        lines.push(current.trim_end().into());
    }
    lines
}
