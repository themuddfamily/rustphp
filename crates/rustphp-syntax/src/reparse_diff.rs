//! UTF-8-safe edit detection shared by Python and PHP incremental reparsing.

use rustphp_core::{TextRange, TextSize};

/// The single edit turning `old_text` into `new_text`: the range of
/// `old_text` between their longest common prefix and suffix, and the text of
/// `new_text` that replaces it. Boundaries never split a UTF-8 character.
pub fn diff_edit<'a>(old_text: &str, new_text: &'a str) -> (TextRange, &'a str) {
    let (a, b) = (old_text.as_bytes(), new_text.as_bytes());
    let mut prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old_text.is_char_boundary(prefix) || !new_text.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let max_suffix = a.len().min(b.len()) - prefix;
    let mut suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suffix)
        .take_while(|(x, y)| x == y)
        .count();
    while !old_text.is_char_boundary(a.len() - suffix)
        || !new_text.is_char_boundary(b.len() - suffix)
    {
        suffix -= 1;
    }
    (
        TextRange::new(
            TextSize::new(u32::try_from(prefix).expect("text larger than 4 GiB")),
            TextSize::new(u32::try_from(a.len() - suffix).expect("text larger than 4 GiB")),
        ),
        &new_text[prefix..b.len() - suffix],
    )
}
