//! Explicit rendered-whitespace policy: reindent existing lines only. Raw
//! elements, comments, template code continuations and trim-adjacent lines stay
//! byte-identical. Static markup and declared template blocks share nesting.
use super::*;
fn extend_line(source: &str, r: Range<usize>) -> Range<usize> {
    let start = source[..r.start].rfind('\n').map_or(0, |p| p + 1);
    let end = source[r.end..]
        .find('\n')
        .map_or(source.len(), |p| r.end + p + 1);
    start..end
}
pub(super) fn format(source: &str, options: &Options<'_>) -> Result<String, Error> {
    if !options.style.reindent_outer {
        return Ok(source.into());
    }
    let mut events = Vec::<(usize, i32)>::new();
    let mut guards = protected(source);
    let mut islands = Vec::new();
    let mut branches = Vec::new();
    let mut intervals = Vec::new();
    let mut switches = Vec::new();
    let mut case_ends = std::collections::BTreeMap::new();
    let mut opened = std::collections::HashSet::new();
    match options.language {
        Language::Blade => {
            use rustphp_syntax::blade::{self, BladeKind as K};
            let tokens = blade::tokenize_with(source, options.custom_directives);
            let (blocks, problems) = blade::blocks_with(source, &tokens, options.custom_directives);
            if !problems.is_empty() {
                return Ok(source.into());
            }
            for b in blocks {
                let Some(close) = b.close else {
                    return Ok(source.into());
                };
                opened.insert(b.open.start);
                if b.name == "verbatim" {
                    islands.push(b.open.start..close.end);
                    guards.push(extend_line(source, b.open.start..close.end));
                } else {
                    events.push((b.open.end, 1));
                    events.push((close.start, -1));
                    if b.name == "switch" {
                        switches.push(b.open.end..close.start);
                    }
                    intervals.push(b.open.end..close.start);
                }
            }
            for token in tokens {
                if token.kind != K::Text {
                    islands.push(token.range.clone());
                }
                if matches!(
                    token.kind,
                    K::Php | K::DirectiveArgs | K::Comment | K::Escaped
                ) && source[token.range.clone()].contains('\n')
                {
                    guards.push(extend_line(source, token.range.clone()));
                }
                if token.kind == K::Directive {
                    let name = source[token.range.clone()].trim_start_matches('@');
                    if matches!(name, "case" | "default") {
                        if let Some(switch) = switches
                            .iter()
                            .filter(|r| r.start <= token.range.start && token.range.end <= r.end)
                            .max_by_key(|r| r.start)
                        {
                            if case_ends.insert(switch.start, switch.end).is_some() {
                                events.push((token.range.start, -1));
                            }
                            events.push((token.range.end, 1));
                        }
                    }
                    if !opened.contains(&token.range.start)
                        && matches!(name, "else" | "elseif" | "empty")
                        || options
                            .custom_directives
                            .iter()
                            .any(|d| d.branch.as_deref() == Some(name))
                    {
                        branches.push(token.range);
                    }
                }
            }
        }
        Language::Twig => {
            use rustphp_syntax::twig::{self, TwigKind as K};
            let tokens = twig::tokenize(source);
            let (blocks, problems) = twig::blocks(source, &tokens);
            if !problems.is_empty() {
                return Ok(source.into());
            }
            for b in blocks {
                let Some(close) = b.close else {
                    return Ok(source.into());
                };
                if b.name == "verbatim" {
                    guards.push(extend_line(source, b.open.start..close.end));
                } else {
                    events.push((b.open.end, 1));
                    events.push((close.start, -1));
                    intervals.push(b.open.end..close.start);
                }
            }
            let mut begin = None;
            for token in &tokens {
                if matches!(token.kind, K::TagOpen | K::VarOpen) {
                    begin = Some(token.range.start);
                }
                if matches!(token.kind, K::TagClose | K::VarClose) {
                    if let Some(start) = begin.take() {
                        let r = start..token.range.end;
                        if source[r.clone()].contains('\n') {
                            guards.push(extend_line(source, r.clone()));
                        }
                        islands.push(r);
                    }
                }
                if token.kind == K::TagName
                    && matches!(&source[token.range.clone()], "else" | "elseif")
                {
                    branches.push(begin.unwrap_or(token.range.start)..token.range.end);
                }
                if matches!(token.kind, K::Comment | K::Verbatim) {
                    guards.push(extend_line(source, token.range.clone()));
                    islands.push(token.range.clone());
                }
                if matches!(
                    token.kind,
                    K::TagOpen | K::VarOpen | K::TagClose | K::VarClose
                ) && source[token.range.clone()].contains(['-', '~'])
                {
                    let line = extend_line(source, token.range.clone());
                    let start = source[..line.start]
                        .trim_end_matches(['\r', '\n'])
                        .rfind('\n')
                        .map_or(0, |p| p + 1);
                    let end = source[line.end..]
                        .find('\n')
                        .map_or(source.len(), |p| line.end + p + 1);
                    guards.push(start..end);
                }
            }
        }
    }
    for end in case_ends.into_values() {
        events.push((end, -1));
    }
    for branch in branches {
        if intervals
            .iter()
            .any(|r| r.start <= branch.start && branch.end <= r.end)
        {
            events.push((branch.start, -1));
            events.push((branch.end, 1));
        }
    }
    islands.sort_by_key(|r| r.start);
    let mut masked = source.as_bytes().to_vec();
    for r in &islands {
        for byte in &mut masked[r.clone()] {
            if !matches!(*byte, b'\r' | b'\n') {
                *byte = b' ';
            }
        }
    }
    let masked = String::from_utf8(masked).map_err(|_| Error::Unsafe)?;
    let mut at = 0;
    let mut stack = Vec::<String>::new();
    let xml = options.outer_language.eq_ignore_ascii_case("xml");
    while let Some(rel) = masked[at..].find('<') {
        let start = at + rel;
        if masked[start..].starts_with("<!--") {
            let Some(close) = masked[start + 4..].find("-->") else {
                return Ok(source.into());
            };
            at = start + 4 + close + 3;
            continue;
        }
        let bytes = masked.as_bytes();
        let mut n = start + 1;
        let closing = bytes.get(n) == Some(&b'/');
        if closing {
            n += 1;
        }
        let name_start = n;
        while bytes
            .get(n)
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(*b, b'_' | b'-' | b':' | b'.'))
        {
            n += 1;
        }
        if n == name_start {
            if bytes.get(n).is_some_and(|b| matches!(*b, b'!' | b'?')) {
                at = n;
                continue;
            }
            return Ok(source.into());
        }
        let name = if xml {
            masked[name_start..n].to_string()
        } else {
            masked[name_start..n].to_ascii_lowercase()
        };
        let mut quote = None;
        while n < bytes.len() {
            let ch = bytes[n];
            if let Some(q) = quote {
                if ch == q {
                    quote = None;
                }
            } else if matches!(ch, b'\'' | b'"') {
                quote = Some(ch);
            } else if ch == b'>' {
                break;
            }
            n += 1;
        }
        if n >= bytes.len() {
            return Ok(source.into());
        }
        let end = n + 1;
        let self_close = masked[start..end]
            .trim_end_matches('>')
            .trim_end()
            .ends_with('/');
        let void = !xml
            && matches!(
                name.as_str(),
                "area"
                    | "base"
                    | "br"
                    | "col"
                    | "embed"
                    | "hr"
                    | "img"
                    | "input"
                    | "link"
                    | "meta"
                    | "param"
                    | "source"
                    | "track"
                    | "wbr"
            );
        if closing {
            if stack.pop().as_deref() != Some(name.as_str()) {
                return Ok(source.into());
            }
            events.push((start, -1));
        } else if !self_close && !void {
            if matches!(
                name.as_str(),
                "pre" | "textarea" | "script" | "style" | "title" | "xmp"
            ) {
                let needle = format!("</{name}");
                let lower = masked[end..].to_ascii_lowercase();
                let Some(offset) = lower.find(&needle) else {
                    return Ok(source.into());
                };
                let close_start = end + offset;
                let Some(close_end) = masked[close_start..].find('>') else {
                    return Ok(source.into());
                };
                at = close_start + close_end + 1;
                guards.push(extend_line(source, start..at));
                continue;
            }
            stack.push(name);
            events.push((end, 1));
        }
        if stack.len() > 128 {
            return Err(Error::Budget);
        }
        at = end;
    }
    if !stack.is_empty() {
        return Ok(source.into());
    }
    events.sort_by_key(|e| e.0);
    let mut cursor = 0;
    let mut depth = 0i32;
    let mut offset = 0;
    let mut edits = Vec::new();
    for line in source.split_inclusive('\n') {
        let prefix = line.len() - line.trim_start_matches([' ', '\t']).len();
        let first = offset + prefix;
        while cursor < events.len() && events[cursor].0 <= first {
            depth = (depth + events[cursor].1).max(0);
            cursor += 1;
        }
        if depth > 128 {
            return Err(Error::Budget);
        }
        if !line.trim().is_empty() {
            let range = offset..first;
            if allowed(&range, options, &guards)
                && !guards.iter().any(|g| g.start <= first && first < g.end)
            {
                let text = " ".repeat(depth as usize * options.style.outer_indent.clamp(1, 16));
                if source[range.clone()] != text {
                    edits.push(Edit { range, text });
                }
            }
        }
        offset += line.len();
    }
    apply(source, &mut edits)
}
