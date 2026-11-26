//! RustPHP patch: AccessKit keyboard shortcuts as AT-SPI action key bindings.
//!
//! AT-SPI (and Orca) expect `<mnemonic>;<key sequence>;<accelerator>` with GTK
//! accelerator names, e.g. `;;<Control>s`; Orca turns that into "Ctrl+S".
//! AccessKit carries the shortcut as display text ("Ctrl+Shift+F10",
//! "Ctrl+K, Ctrl+C"). A single chord becomes the accelerator; a sequence of
//! chords becomes the key sequence (chords separated by `:`).

/// `"Ctrl+S"` → `";;<Control>s"`; `"Ctrl+K, Ctrl+C"` → `";<Control>k:<Control>c;"`.
/// Text that is not a recognisable chord is passed through as the accelerator.
pub fn from_shortcut(shortcut: &str) -> String {
    let chords: Vec<Option<String>> = shortcut
        .split(", ")
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(chord)
        .collect();
    if chords.is_empty() {
        return String::new();
    }
    if chords.iter().any(Option::is_none) {
        return format!(";;{}", shortcut.trim());
    }
    let chords: Vec<String> = chords.into_iter().flatten().collect();
    if chords.len() == 1 {
        format!(";;{}", chords[0])
    } else {
        format!(";{};", chords.join(":"))
    }
}

fn chord(text: &str) -> Option<String> {
    // "Ctrl++" names the plus key.
    let (mods, key) = if let Some(head) = text.strip_suffix("++") {
        (head, "+")
    } else {
        match text.rsplit_once('+') {
            Some((m, k)) => (m, k),
            None => ("", text),
        }
    };
    let mut out = String::new();
    for m in mods.split('+').filter(|m| !m.is_empty()) {
        out.push_str(match m.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => "<Control>",
            "shift" => "<Shift>",
            "alt" | "option" | "opt" => "<Alt>",
            "meta" | "super" | "cmd" | "command" | "win" | "⌘" => "<Super>",
            _ => return None,
        });
    }
    out.push_str(&key_name(key.trim())?);
    Some(out)
}

fn key_name(key: &str) -> Option<String> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        if c.is_ascii_alphanumeric() {
            return Some(c.to_ascii_lowercase().to_string());
        }
    }
    let lower = key.to_ascii_lowercase();
    if let Some(n) = lower.strip_prefix('f') {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return Some(format!("F{n}"));
        }
    }
    Some(
        match lower.as_str() {
            "enter" | "return" => "Return",
            "esc" | "escape" => "Escape",
            "del" | "delete" => "Delete",
            "backspace" => "BackSpace",
            "tab" => "Tab",
            "space" => "space",
            "up" | "arrowup" => "Up",
            "down" | "arrowdown" => "Down",
            "left" | "arrowleft" => "Left",
            "right" | "arrowright" => "Right",
            "pgup" | "pageup" => "Page_Up",
            "pgdn" | "pagedown" => "Page_Down",
            "home" => "Home",
            "end" => "End",
            "ins" | "insert" => "Insert",
            "/" | "slash" => "slash",
            "\\" | "backslash" => "backslash",
            "`" | "backtick" => "grave",
            "," | "comma" => "comma",
            "." | "period" => "period",
            "-" | "minus" => "minus",
            "=" | "equals" => "equal",
            "+" | "plus" => "plus",
            "[" | "openbracket" => "bracketleft",
            "]" | "closebracket" => "bracketright",
            ";" | "semicolon" => "semicolon",
            "'" | "quote" => "apostrophe",
            _ => return None,
        }
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::from_shortcut;

    #[test]
    fn single_chords_become_gtk_accelerators() {
        assert_eq!(from_shortcut("Ctrl+S"), ";;<Control>s");
        assert_eq!(from_shortcut("Ctrl+Shift+F10"), ";;<Control><Shift>F10");
        assert_eq!(from_shortcut("Alt+Enter"), ";;<Alt>Return");
        assert_eq!(from_shortcut("Ctrl+Slash"), ";;<Control>slash");
        assert_eq!(from_shortcut("Ctrl+Backtick"), ";;<Control>grave");
        assert_eq!(from_shortcut("Ctrl++"), ";;<Control>plus");
        assert_eq!(from_shortcut("F2"), ";;F2");
        assert_eq!(from_shortcut("Cmd+Shift+A"), ";;<Super><Shift>a");
    }

    #[test]
    fn sequences_become_key_sequences_and_unknown_text_passes_through() {
        assert_eq!(from_shortcut("Ctrl+K, Ctrl+C"), ";<Control>k:<Control>c;");
        assert_eq!(from_shortcut("Hyper+Q"), ";;Hyper+Q");
        assert_eq!(from_shortcut(""), "");
    }
}
