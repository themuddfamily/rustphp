//! Opaque-island coordination, including structured-data value validation.
use super::*;
fn markdown(source: &str) -> String {
    let lines: Vec<_> = source.split_inclusive('\n').collect();
    let mut opaque = vec![false; lines.len()];
    let mut fence = false;
    for (i, line) in lines.iter().enumerate() {
        if line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~") {
            opaque[i] = true;
            fence = !fence;
        } else {
            opaque[i] = fence || line.starts_with("    ") || line.starts_with('\t');
        }
    }
    let cells = |line: &str| {
        line.trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let mut table = std::collections::HashSet::new();
    for i in 1..lines.len() {
        if opaque[i] || opaque[i - 1] || lines[i].contains(['`', '\\']) {
            continue;
        }
        let values = cells(lines[i]);
        if values.len() < 2
            || !values
                .iter()
                .all(|v| v.contains('-') && v.chars().all(|c| matches!(c, '-' | ':' | ' ')))
        {
            continue;
        }
        if cells(lines[i - 1]).len() != values.len() {
            continue;
        }
        table.insert(i - 1);
        table.insert(i);
        let mut n = i + 1;
        while n < lines.len()
            && !opaque[n]
            && !lines[n].contains(['`', '\\'])
            && cells(lines[n]).len() == values.len()
        {
            table.insert(n);
            n += 1;
        }
    }
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if !table.contains(&i) || line.contains(['`', '\\']) {
            out.push_str(line);
            continue;
        }
        let nl = if line.ends_with("\r\n") {
            "\r\n"
        } else if line.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        let body = line.trim_end_matches(['\r', '\n']);
        let values = cells(body);
        if body.trim_start().starts_with('|') {
            out.push('|');
        }
        out.push(' ');
        out.push_str(&values.join(" | "));
        out.push(' ');
        if body.trim_end().ends_with('|') {
            out.push('|');
        }
        out.push_str(nl);
    }
    out
}
pub(super) fn format(
    source: &str,
    islands: &[Range<usize>],
    options: &Options<'_>,
) -> Result<String, Error> {
    let language = options.outer_language.to_ascii_lowercase();
    if !options.style.format_outer_data || source.contains("@formatter:off") {
        return Ok(source.into());
    }
    if matches!(language.as_str(), "html" | "xml") {
        let tags = html_tags(source, islands, options)?;
        return outer_layout::format(&tags, options);
    }
    // Whitespace control can consume data beyond an island. Without an outer
    // grammar for the rendered expansion, leave those neighboring bytes exact.
    if options.language == Language::Twig
        && ["{{-", "{%-", "{#-", "-}}", "-%}", "-#}"]
            .iter()
            .any(|marker| source.contains(marker))
    {
        return Ok(source.into());
    }
    if options
        .range
        .is_some_and(|r| r.start() != TextSize::from(0) || usize::from(r.end()) != source.len())
    {
        return Ok(source.into());
    }
    if matches!(language.as_str(), "text" | "plain" | "plaintext" | "") {
        return Ok(source.into());
    }
    if islands.len() > 1024 || source.contains("RUSTPHPFORMATISLAND") {
        return Ok(source.into());
    }
    let json = language == "json";
    let mut quote = false;
    let mut escaped = false;
    let mut at = 0;
    let mut edits = Vec::new();
    for (i, r) in islands.iter().enumerate() {
        if json {
            for ch in source[at..r.start].chars() {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == '"' {
                    quote = !quote;
                }
            }
        }
        let key = format!("RUSTPHPFORMATISLAND{i}END");
        let marker = if json && !quote {
            format!("\"{key}\"")
        } else {
            key
        };
        edits.push(Edit {
            range: r.clone(),
            text: marker,
        });
        at = r.end;
    }
    let masked = apply(source, &mut edits)?;
    let rendered = match language.as_str() {
        "json" | "javascript" | "js" | "css" => outer_code::format(
            &masked,
            if language == "js" {
                "javascript"
            } else {
                &language
            },
            options,
        ),
        "sql" => crate::fragments::format(
            crate::fragments::Language::Sql,
            &masked,
            crate::fragments::Options {
                indent: options.style.outer_indent,
                line_width: options.style.right_margin,
            },
        )
        .ok(),
        "markdown" | "md" => Some(markdown(&masked)),
        _ => None,
    };
    let Some(mut rendered) = rendered else {
        return Ok(source.into());
    };
    let mut previous = 0;
    for (i, r) in islands.iter().enumerate() {
        let key = &edits[i].text;
        if rendered.matches(key).count() != 1 {
            return Err(Error::Unsafe);
        }
        let pos = rendered.find(key).ok_or(Error::Unsafe)?;
        if pos < previous {
            return Err(Error::Unsafe);
        }
        rendered.replace_range(pos..pos + key.len(), &source[r.clone()]);
        previous = pos + source[r.clone()].len();
    }
    Ok(rendered)
}
