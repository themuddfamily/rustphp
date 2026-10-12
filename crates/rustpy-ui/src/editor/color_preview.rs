//! CSS source-color swatches; byte ranges never include selectors or strings.
use super::Language;
use rustpy_core::{TextRange, TextSize};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColorPreview {
    pub range: TextRange,
    pub rgba: [u8; 4],
}

/// CSS declarations, or HTML style elements/quoted style attributes only.
pub fn previews(source: &str, language: Language) -> Vec<ColorPreview> {
    let mut out = Vec::new();
    match language {
        Language::Css => scan_css(source, 0, false, &mut out),
        Language::Html => scan_html(source, &mut out),
        _ => {}
    }
    out
}
fn emit(out: &mut Vec<ColorPreview>, start: usize, end: usize, rgba: [u8; 4]) {
    out.push(ColorPreview {
        range: TextRange::new(TextSize::new(start as u32), TextSize::new(end as u32)),
        rgba,
    });
}
fn ident(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-') || b >= 128
}
fn skip_quote(b: &[u8], mut i: usize) -> usize {
    let quote = b[i];
    i += 1;
    while i < b.len() {
        if b[i] == b'\\' {
            i = (i + 2).min(b.len());
        } else if b[i] == quote {
            return i + 1;
        } else {
            i += 1;
        }
    }
    i
}
fn scan_css(s: &str, base: usize, inline: bool, out: &mut Vec<ColorPreview>) {
    scan_css_inner(s, base, inline, out, 16)
}
fn scan_css_inner(s: &str, base: usize, inline: bool, out: &mut Vec<ColorPreview>, budget: usize) {
    let b = s.as_bytes();
    let mut i = 0;
    let mut depth = usize::from(inline);
    let mut value = false;
    let mut segment = 0;
    let mut named_allowed = false;
    while i < b.len() {
        if b[i..].starts_with(b"/*") {
            let only_prefix_space = !value && s[segment..i].trim().is_empty();
            i = s[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
            if only_prefix_space {
                segment = i;
            }
            continue;
        }
        match b[i] {
            b'\'' | b'"' => {
                i = skip_quote(b, i);
                continue;
            }
            b'{' => {
                depth += 1;
                value = false;
                segment = i + 1;
            }
            b'}' => {
                depth = depth.saturating_sub(1);
                value = false;
                segment = i + 1;
            }
            b';' => {
                value = false;
                segment = i + 1;
            }
            b':' if depth > 0 => {
                let property = s[segment..i].trim();
                value = !property.is_empty() && property.bytes().all(ident);
                let property = property.to_ascii_lowercase();
                named_allowed = property.starts_with("--")
                    || property.contains("color")
                    || matches!(
                        property.as_str(),
                        "background"
                            | "background-image"
                            | "border"
                            | "border-top"
                            | "border-right"
                            | "border-bottom"
                            | "border-left"
                            | "outline"
                            | "box-shadow"
                            | "text-shadow"
                            | "fill"
                            | "stroke"
                    );
                if value {
                    let tail = &s[i + 1..];
                    if tail
                        .find('{')
                        .is_some_and(|open| tail.find([';', '}']).is_none_or(|stop| open < stop))
                    {
                        value = false;
                    }
                }
            }
            b'#' if value => {
                let start = i;
                i += 1;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
                if (i == b.len() || !ident(b[i])) && matches!(i - start - 1, 3 | 4 | 6 | 8) {
                    if let Some(color) = hex(&s[start + 1..i]) {
                        emit(out, base + start, base + i, color);
                    }
                }
                continue;
            }
            c if ident(c) => {
                let start = i;
                while i < b.len() && ident(b[i]) {
                    i += 1;
                }
                let name = s[start..i].to_ascii_lowercase();
                if value {
                    if i < b.len() && b[i] == b'(' {
                        let open = i;
                        let mut level = 1;
                        i += 1;
                        while i < b.len() && level > 0 {
                            match b[i] {
                                b'\'' | b'"' => {
                                    i = skip_quote(b, i);
                                    continue;
                                }
                                b'(' => level += 1,
                                b')' => level -= 1,
                                _ => {}
                            };
                            i += 1;
                        }
                        if level == 0 {
                            if let Some(color) = function(&name, &s[open + 1..i - 1]) {
                                emit(out, base + start, base + i, color);
                            } else if budget > 0
                                && matches!(
                                    name.as_str(),
                                    "linear-gradient"
                                        | "radial-gradient"
                                        | "conic-gradient"
                                        | "repeating-linear-gradient"
                                        | "repeating-radial-gradient"
                                        | "repeating-conic-gradient"
                                )
                            {
                                scan_css_value(
                                    &s[open + 1..i - 1],
                                    base + open + 1,
                                    out,
                                    budget - 1,
                                );
                            }
                        }
                    } else if named_allowed {
                        if let Some(color) = named(&name) {
                            emit(out, base + start, base + i, color);
                        }
                    }
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
}
fn scan_css_value(s: &str, base: usize, out: &mut Vec<ColorPreview>, budget: usize) {
    // Supply declaration context without changing returned source ranges.
    let wrapped = format!("color:{s}");
    let mut marks = Vec::new();
    scan_css_inner(&wrapped, 0, true, &mut marks, budget);
    for mark in marks {
        let start = usize::from(mark.range.start());
        let end = usize::from(mark.range.end());
        if start >= 6 {
            emit(out, base + start - 6, base + end - 6, mark.rgba);
        }
    }
}
fn hex(s: &str) -> Option<[u8; 4]> {
    let mut out = [0, 0, 0, 255];
    match s.len() {
        3 | 4 => {
            for (i, c) in s.bytes().enumerate() {
                out[i] = (c as char).to_digit(16)? as u8 * 17;
            }
        }
        6 | 8 => {
            for (i, channel) in out.iter_mut().enumerate().take(s.len() / 2) {
                *channel = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
            }
        }
        _ => return None,
    };
    Some(out)
}
fn number(s: &str) -> Option<f64> {
    let n = s.parse::<f64>().ok()?;
    n.is_finite().then_some(n)
}
fn byte(n: f64) -> u8 {
    n.clamp(0.0, 255.0).round() as u8
}
fn alpha(s: &str) -> Option<u8> {
    Some(byte(if let Some(p) = s.strip_suffix('%') {
        number(p)? * 255.0 / 100.0
    } else {
        number(s)? * 255.0
    }))
}
fn channel(s: &str) -> Option<u8> {
    Some(byte(if let Some(p) = s.strip_suffix('%') {
        number(p)? * 255.0 / 100.0
    } else {
        number(s)?
    }))
}
fn function(name: &str, s: &str) -> Option<[u8; 4]> {
    if !matches!(name, "rgb" | "rgba" | "hsl" | "hsla") {
        return None;
    }
    let normalized = s.replace('/', " / ");
    let comma = s.contains(',');
    let pieces: Vec<_> = if comma {
        s.split(',').map(str::trim).collect()
    } else {
        normalized.split_whitespace().collect()
    };
    let (c, a) = if comma {
        if pieces.len() == 3 {
            (&pieces[..], 255)
        } else if pieces.len() == 4 {
            (&pieces[..3], alpha(pieces[3])?)
        } else {
            return None;
        }
    } else {
        if pieces.len() == 3 {
            (&pieces[..], 255)
        } else if pieces.len() == 5 && pieces[3] == "/" {
            (&pieces[..3], alpha(pieces[4])?)
        } else {
            return None;
        }
    };
    if name.starts_with("rgb") {
        if comma && c.iter().any(|v| v.ends_with('%')) && !c.iter().all(|v| v.ends_with('%')) {
            return None;
        }
        return Some([channel(c[0])?, channel(c[1])?, channel(c[2])?, a]);
    }
    let hue_token = c[0].to_ascii_lowercase();
    let hue = if let Some(n) = hue_token.strip_suffix("turn") {
        number(n)? * 360.0
    } else if let Some(n) = hue_token.strip_suffix("grad") {
        number(n)? * 0.9
    } else if let Some(n) = hue_token.strip_suffix("rad") {
        number(n)?.to_degrees()
    } else {
        number(hue_token.strip_suffix("deg").unwrap_or(&hue_token))?
    };
    let sat = number(c[1].strip_suffix('%')?)?.clamp(0.0, 100.0) / 100.0;
    let light = number(c[2].strip_suffix('%')?)?.clamp(0.0, 100.0) / 100.0;
    let h = hue.rem_euclid(360.0) / 60.0;
    let chroma = (1.0 - (2.0 * light - 1.0).abs()) * sat;
    let x = chroma * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (chroma, x, 0.0),
        1 => (x, chroma, 0.0),
        2 => (0.0, chroma, x),
        3 => (0.0, x, chroma),
        4 => (x, 0.0, chroma),
        _ => (chroma, 0.0, x),
    };
    let m = light - chroma / 2.0;
    Some([
        byte((r + m) * 255.0),
        byte((g + m) * 255.0),
        byte((b + m) * 255.0),
        a,
    ])
}
fn named(name: &str) -> Option<[u8; 4]> {
    Some(match name {
        "transparent" => [0, 0, 0, 0],
        "black" => [0, 0, 0, 255],
        "silver" => [192, 192, 192, 255],
        "gray" | "grey" => [128, 128, 128, 255],
        "white" => [255, 255, 255, 255],
        "maroon" => [128, 0, 0, 255],
        "red" => [255, 0, 0, 255],
        "purple" => [128, 0, 128, 255],
        "fuchsia" | "magenta" => [255, 0, 255, 255],
        "green" => [0, 128, 0, 255],
        "lime" => [0, 255, 0, 255],
        "olive" => [128, 128, 0, 255],
        "yellow" => [255, 255, 0, 255],
        "navy" => [0, 0, 128, 255],
        "blue" => [0, 0, 255, 255],
        "teal" => [0, 128, 128, 255],
        "aqua" | "cyan" => [0, 255, 255, 255],
        "orange" => [255, 165, 0, 255],
        "rebeccapurple" => [102, 51, 153, 255],
        _ => return None,
    })
}

fn html_quote(b: &[u8], i: usize) -> usize {
    let quote = b[i];
    b[i + 1..]
        .iter()
        .position(|c| *c == quote)
        .map_or(b.len(), |n| i + n + 2)
}
fn scan_html(s: &str, out: &mut Vec<ColorPreview>) {
    let lower = s.to_ascii_lowercase();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"<!--") {
            i = s[i + 4..].find("-->").map_or(b.len(), |n| i + 4 + n + 3);
            continue;
        }
        if b[i] != b'<' {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_alphanumeric() {
            j += 1;
        }
        let tag = &lower[i + 1..j];
        if tag.is_empty() {
            i += 1;
            continue;
        }
        let mut end = j;
        while end < b.len() {
            if matches!(b[end], b'\'' | b'"') {
                end = html_quote(b, end);
            } else if b[end] == b'>' {
                break;
            } else {
                end += 1;
            }
        }
        if end == b.len() {
            break;
        }
        let mut attr = j;
        while attr < end {
            while attr < end && b[attr].is_ascii_whitespace() {
                attr += 1;
            }
            let start = attr;
            while attr < end && (ident(b[attr]) || b[attr] == b':') {
                attr += 1;
            }
            if start == attr {
                attr += 1;
                continue;
            }
            let name = &lower[start..attr];
            while attr < end && b[attr].is_ascii_whitespace() {
                attr += 1;
            }
            if attr >= end || b[attr] != b'=' {
                continue;
            }
            attr += 1;
            while attr < end && b[attr].is_ascii_whitespace() {
                attr += 1;
            }
            if attr < end && matches!(b[attr], b'\'' | b'"') {
                let value = attr + 1;
                let finish = html_quote(b, attr).min(end);
                if name == "style" && finish > value {
                    scan_css(&s[value..finish - 1], value, true, out);
                }
                attr = finish;
            } else {
                while attr < end && !b[attr].is_ascii_whitespace() {
                    attr += 1;
                }
            }
        }
        i = end + 1;
        if matches!(tag, "style" | "script") {
            let close = format!("</{tag}");
            let finish = lower[i..].find(&close).map_or(b.len(), |n| i + n);
            if tag == "style" {
                scan_css(&s[i..finish], i, false, out);
            }
            i = finish;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn colors(s: &str) -> Vec<[u8; 4]> {
        previews(s, Language::Css)
            .into_iter()
            .map(|p| p.rgba)
            .collect()
    }
    #[test]
    fn hex_alpha_and_exact_utf8_ranges() {
        let s = ".α { color:#aBc; background:#1234; border:1px solid #123456; outline:#abcdef80 }";
        let marks = previews(s, Language::Css);
        assert_eq!(
            marks.iter().map(|p| p.rgba).collect::<Vec<_>>(),
            vec![
                [170, 187, 204, 255],
                [17, 34, 51, 68],
                [18, 52, 86, 255],
                [171, 205, 239, 128]
            ]
        );
        assert_eq!(
            marks
                .iter()
                .map(|p| &s[usize::from(p.range.start())..usize::from(p.range.end())])
                .collect::<Vec<_>>(),
            vec!["#aBc", "#1234", "#123456", "#abcdef80"]
        );
    }
    #[test]
    fn function_formats_percentage_alpha_hue_units_and_clamping() {
        assert_eq!(colors("a { c:rgb(255,0,128); d:rgba(100%, 0%, 50%, 25%); e:hsl(120,100%,50%); f:hsla(.5turn 100% 50% / .5); g:rgb(300 -5 0 / 200%); }"),vec![[255,0,128,255],[255,0,128,64],[0,255,0,255],[0,255,255,128],[255,0,0,255]]);
        assert_eq!(
            colors("a { c:hsl(400grad 100% 50%); }"),
            vec![[255, 0, 0, 255]]
        );
    }
    #[test]
    fn comments_strings_selectors_urls_and_invalid_forms_are_excluded() {
        assert!(colors("#abc { content:'red #fff'; x:url(#fff); c:#12; d:#fffff; e:#fffffff; f:#fffffffff; g:rgb(1,2); h:hsl(0,1,2); i:rgba(NaN,0,0,1); /* c:blue */ }").is_empty());
        assert_eq!(
            colors("a { background:linear-gradient(red, rgba(0,0,255,.5)); }"),
            vec![[255, 0, 0, 255], [0, 0, 255, 128]]
        );
        assert!(previews("# red #abc\nx='rgb(1,2,3)'", Language::Python).is_empty());
    }
    #[test]
    fn html_embedded_style_and_attribute_contexts_only() {
        let s="<!-- <style>a{c:red}</style> --><script>const x='<style>a{c:blue}</style>';</script><div data-color='red' style='color:#0f08; content:\"blue\"'>red</div><style>.x {color:rebeccapurple}</style>";
        let m = previews(s, Language::Html);
        assert_eq!(
            m.iter().map(|p| p.rgba).collect::<Vec<_>>(),
            vec![[0, 255, 0, 136], [102, 51, 153, 255]]
        );
        assert_eq!(
            m.iter()
                .map(|p| &s[usize::from(p.range.start())..usize::from(p.range.end())])
                .collect::<Vec<_>>(),
            vec!["#0f08", "rebeccapurple"]
        );
    }
    #[test]
    fn named_colors_and_identifier_boundaries() {
        assert_eq!(
            colors("a{color:TRANSPARENT;background:grey;outline:orange;fill:aquamarineish;stroke:redness;font-family:red;animation-name:blue}"),
            vec![[0, 0, 0, 0], [128, 128, 128, 255], [255, 165, 0, 255]]
        );
    }
}
