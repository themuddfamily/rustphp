//! Native template code formatting with opaque outer-language islands. Rendered
//! text, comments, raw regions and whitespace-control delimiters retain bytes.
//! Preserve policy keeps markup text exact. Opt-in outer layout reindents
//! existing markup/template lines while protecting raw and trim-sensitive data.
//! Structured/code outer languages use masked islands and token/value checks.
mod blade;
mod outer;
mod outer_code;
mod outer_layout;
mod twig;
use rustphp_core::{TextRange, TextSize};
use rustphp_settings::{php_style::PhpStyle, template_style::TemplateStyle};
use std::ops::Range;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    Blade,
    Twig,
}
#[derive(Clone, Copy)]
pub struct Options<'a> {
    pub language: Language,
    pub style: &'a TemplateStyle,
    pub php: &'a PhpStyle,
    pub outer_language: &'a str,
    pub range: Option<TextRange>,
    pub php_directives: &'a [String],
    pub custom_directives: &'a [rustphp_syntax::blade::CustomDirective],
}
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("template formatter budget exceeded")]
    Budget,
    #[error("template syntax is incomplete: {0}")]
    Syntax(String),
    #[error("template equivalence check failed")]
    Unsafe,
}
#[derive(Clone)]
struct Edit {
    range: Range<usize>,
    text: String,
}
fn apply(source: &str, edits: &mut [Edit]) -> Result<String, Error> {
    edits.sort_by_key(|e| e.range.start);
    let mut out = String::new();
    let mut end = 0;
    for e in edits {
        if e.range.start < end {
            return Err(Error::Unsafe);
        }
        out.push_str(&source[end..e.range.start]);
        out.push_str(&e.text);
        end = e.range.end;
    }
    out.push_str(&source[end..]);
    Ok(out)
}
fn allowed(range: &Range<usize>, options: &Options<'_>, protected: &[Range<usize>]) -> bool {
    options
        .range
        .is_none_or(|r| usize::from(r.start()) <= range.start && range.end <= usize::from(r.end()))
        && !protected
            .iter()
            .any(|r| r.start < range.end && range.start < r.end)
}
fn protected(source: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(rel) = source[at..].find("@formatter:off") {
        let start = at + rel;
        let end = source[start..]
            .find("@formatter:on")
            .map_or(source.len(), |p| start + p + "@formatter:on".len());
        let line = source[..start].rfind('\n').map_or(0, |p| p + 1);
        out.push(line..end);
        at = end;
        if at == source.len() {
            break;
        }
    }
    let mut comment = 0;
    while let Some(relative) = source[comment..].find("<!--") {
        let start = comment + relative;
        let end = source[start + 4..]
            .find("-->")
            .map_or(source.len(), |at| start + 4 + at + 3);
        out.push(start..end);
        comment = end;
        if comment == source.len() {
            break;
        }
    }
    out
}
fn html_tags(
    source: &str,
    islands: &[Range<usize>],
    options: &Options<'_>,
) -> Result<String, Error> {
    if !options.style.format_outer_data
        || options.range.is_some()
        || source.contains("@formatter:off")
    {
        return Ok(source.into());
    }
    if islands.len() > 1024 || source.contains("RUSTPHPFORMATISLAND") {
        return Ok(source.into());
    }
    let mut edits: Vec<_> = islands
        .iter()
        .enumerate()
        .map(|(i, r)| Edit {
            range: r.clone(),
            text: format!("RUSTPHPFORMATISLAND{i}END"),
        })
        .collect();
    let masked = apply(source, &mut edits)?;
    // Dynamic unquoted attributes/tag names can change HTML grammar at runtime.
    // Only quoted attribute values and ordinary data positions are coordinated.
    let mut in_tag = false;
    let mut quote = None;
    for (at, ch) in masked.char_indices() {
        if in_tag && quote.is_none() && masked[at..].starts_with("RUSTPHPFORMATISLAND") {
            return Ok(source.into());
        }
        if let Some(delimiter) = quote {
            if ch == delimiter {
                quote = None;
            }
        } else if in_tag && matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        }
    }

    let Ok(mut rendered) = crate::fragments::format(
        crate::fragments::Language::Html,
        &masked,
        crate::fragments::Options {
            indent: options.style.continuation_indent,
            line_width: options.style.right_margin,
        },
    ) else {
        return Ok(source.into());
    };
    for (i, range) in islands.iter().enumerate() {
        let key = format!("RUSTPHPFORMATISLAND{i}END");
        if rendered.matches(&key).count() != 1 {
            return Err(Error::Unsafe);
        }
        rendered = rendered.replacen(&key, &source[range.clone()], 1);
    }
    Ok(rendered)
}
fn html(source: &str, islands: &[Range<usize>], options: &Options<'_>) -> Result<String, Error> {
    outer::format(source, islands, options)
}
fn mapped_options<'a>(options: &Options<'a>, edits: &[Edit]) -> Options<'a> {
    let mut mapped = *options;
    if let Some(range) = options.range {
        let delta: isize = edits
            .iter()
            .map(|e| e.text.len() as isize - (e.range.end - e.range.start) as isize)
            .sum();
        mapped.range = Some(TextRange::new(
            range.start(),
            TextSize::from((usize::from(range.end()) as isize + delta) as u32),
        ));
    }
    mapped
}
pub fn format(source: &str, options: &Options<'_>) -> Result<String, Error> {
    if source.len() > 128 * 1024 || source.contains('\0') {
        return Err(Error::Budget);
    }
    if !options.style.enabled {
        return Ok(source.into());
    }
    if options.language == Language::Blade {
        rustphp_syntax::blade::validate_directives(options.custom_directives)
            .map_err(Error::Syntax)?;
    }
    let result = match options.language {
        Language::Blade => blade::format(source, options),
        Language::Twig => twig::format(source, options),
    }?;
    if result.len() > 1024 * 1024 {
        return Err(Error::Budget);
    }
    Ok(result)
}
pub fn edits(source: &str, options: &Options<'_>) -> Result<Vec<crate::php::PhpEdit>, Error> {
    let output = format(source, options)?;
    if output == source {
        return Ok(Vec::new());
    }
    // Original-coordinate minimal changed span; protected island bytes remain
    // identical even when several selected code islands are formatted together.
    let mut start = source
        .bytes()
        .zip(output.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !source.is_char_boundary(start) || !output.is_char_boundary(start) {
        start -= 1;
    }
    let mut suffix = source[start..]
        .bytes()
        .rev()
        .zip(output[start..].bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !source.is_char_boundary(source.len() - suffix)
        || !output.is_char_boundary(output.len() - suffix)
    {
        suffix -= 1;
    }
    Ok(vec![crate::php::PhpEdit {
        range: TextRange::new(
            TextSize::from(start as u32),
            TextSize::from((source.len() - suffix) as u32),
        ),
        text: output[start..output.len() - suffix].into(),
    }])
}
#[cfg(test)]
mod outer_tests;
#[cfg(test)]
mod tests;
