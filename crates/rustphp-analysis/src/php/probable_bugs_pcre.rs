//! Compile-only PHP PCRE validation. No matching, callbacks, PHP, or JIT.
//! Delimiter scanner/options follow php-src/ext/pcre/php_pcre.c and php.net
//! regexp.reference.delimiters / reference.pcre.pattern.modifiers.
use super::pcre2_ffi::*;
use std::{ptr::NonNull, sync::OnceLock};
const MAX_PATTERN: usize = 64 * 1024;
struct Context(NonNull<pcre2_compile_context_8>);
impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: uniquely owned live context from create_8.
        unsafe {
            pcre2_compile_context_free_8(self.0.as_ptr());
        }
    }
}
struct Code(NonNull<pcre2_code_8>);
impl Drop for Code {
    fn drop(&mut self) {
        // SAFETY: uniquely owned live compiled code from compile_8.
        unsafe {
            pcre2_code_free_8(self.0.as_ptr());
        }
    }
}
fn engine_version() -> Option<(u32, u32)> {
    static VERSION: OnceLock<Option<(u32, u32)>> = OnceLock::new();
    *VERSION.get_or_init(|| {
        // Query the required length first, before exposing the fixed buffer.
        let needed = unsafe { pcre2_config_8(PCRE2_CONFIG_VERSION, std::ptr::null_mut()) };
        if needed <= 0 || needed > 128 {
            return None;
        }
        let mut bytes = [0u8; 128];
        // SAFETY: PCRE2's version string fits its documented config buffer; this
        // fixed 128-byte writable buffer is larger than the version representation.
        if unsafe { pcre2_config_8(PCRE2_CONFIG_VERSION, bytes.as_mut_ptr().cast()) } < 0 {
            return None;
        }
        let text = std::str::from_utf8(&bytes[..bytes.iter().position(|b| *b == 0)?]).ok()?;
        let mut parts = text.split(['.', ' ']);
        Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
    })
}
/// None means valid OR intentionally unknown (limits, allocation, newer dialect).
pub(super) fn invalid(pattern: &str, level: (u8, u8)) -> Option<String> {
    if pattern.len() > MAX_PATTERN {
        return None;
    }
    let raw = pattern.as_bytes();
    let mut at = 0;
    while raw.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    let open = *raw.get(at)?;
    if open == 0 || open == b'\\' || open.is_ascii_alphanumeric() || open.is_ascii_whitespace() {
        return Some("Pattern delimiter must be a non-alphanumeric, non-backslash byte".into());
    }
    // PHP delimiters are bytes. A multi-byte Unicode delimiter cannot be valid.
    if !open.is_ascii() {
        return Some("Pattern delimiter must be a single-byte character".into());
    }
    let close = match open {
        b'(' => b')',
        b'[' => b']',
        b'{' => b'}',
        b'<' => b'>',
        b => b,
    };
    let start = at + 1;
    at = start;
    let mut nesting = 1usize;
    while at < raw.len() {
        if raw[at] == b'\\' && at + 1 < raw.len() {
            at += 2;
            continue;
        }
        if raw[at] == close {
            nesting -= 1;
            if nesting == 0 {
                break;
            }
        } else if open != close && raw[at] == open {
            nesting += 1;
        }
        at += 1;
    }
    if at == raw.len() {
        return Some("Pattern has no matching ending delimiter".into());
    }
    let body = &raw[start..at];
    let modifiers = &raw[at + 1..];
    let mut options = 0u32;
    let mut extra = 0u32;
    for flag in modifiers {
        options |= match flag {
            b'i' => PCRE2_CASELESS,
            b'm' => PCRE2_MULTILINE,
            b's' => PCRE2_DOTALL,
            b'x' => PCRE2_EXTENDED,
            b'A' => PCRE2_ANCHORED,
            b'D' => PCRE2_DOLLAR_ENDONLY,
            b'U' => PCRE2_UNGREEDY,
            b'u' => PCRE2_UTF | PCRE2_UCP,
            b'J' if level >= (7, 2) => PCRE2_DUPNAMES,
            b'n' if level >= (8, 2) => PCRE2_NO_AUTO_CAPTURE,
            b'r' if level >= (8, 4) => {
                if engine_version().is_some_and(|v| v >= (10, 43)) {
                    extra |= PCRE2_EXTRA_CASELESS_RESTRICT;
                }
                0
            }
            b'S' | b'X' | b' ' | b'\r' | b'\n' => 0,
            b'e' if level < (7, 0) => 0,
            _ => {
                return Some(format!(
                    "Unknown or unavailable pattern modifier '{}' at PHP {}.{}",
                    char::from(*flag),
                    level.0,
                    level.1
                ))
            }
        };
    }
    // PHP enabled this compatibility option until PHP 8.5 removed it.
    // php/doc-en appendices/migration85/incompatible.xml (PCRE).
    if level < (8, 5) && engine_version().is_some_and(|v| v >= (10, 38)) {
        extra |= PCRE2_EXTRA_ALLOW_LOOKAROUND_BSK;
    }
    if level < (7, 3) && !modifiers.contains(&b'X') {
        extra |= PCRE2_EXTRA_BAD_ESCAPE_IS_LITERAL;
    }
    // SAFETY: null selects the PCRE2 default allocator. Null return is handled as
    // unavailable, not an invalid source pattern. Context owns its allocation.
    let context = Context(NonNull::new(unsafe {
        pcre2_compile_context_create_8(std::ptr::null_mut())
    })?);
    // SAFETY: each call receives our unique live context, with finite limits.
    if unsafe { pcre2_set_max_pattern_length_8(context.0.as_ptr(), MAX_PATTERN) } != 0
        || unsafe { pcre2_set_parens_nest_limit_8(context.0.as_ptr(), 128) } != 0
        || unsafe { pcre2_set_compile_extra_options_8(context.0.as_ptr(), extra) } != 0
    {
        return None;
    }
    let mut error = 0;
    let mut offset = 0usize;
    // SAFETY: body pointer is readable for body.len() bytes (including embedded
    // NUL); output pointers refer to initialized stack variables; context is live.
    let code = unsafe {
        pcre2_compile_8(
            body.as_ptr(),
            body.len(),
            options,
            &mut error,
            &mut offset,
            context.0.as_ptr(),
        )
    };
    if let Some(code) = NonNull::new(code) {
        drop(Code(code));
        return None;
    }
    let code = u32::try_from(error).ok()?;
    if matches!(
        code,
        PCRE2_ERROR_HEAP_FAILED
            | PCRE2_ERROR_PARENTHESES_NEST_TOO_DEEP
            | PCRE2_ERROR_PATTERN_TOO_LARGE
            | PCRE2_ERROR_PATTERN_TOO_COMPLICATED
            | PCRE2_ERROR_INTERNAL_CODE_OVERFLOW
            | PCRE2_ERROR_BAD_OPTIONS
    ) {
        return None;
    }
    // A host PCRE2 older than the selected PHP's dialect cannot reject newer
    // syntax authoritatively. Portable structural failures still remain useful.
    let requested = if level >= (8, 5) {
        (10, 45)
    } else if level >= (8, 4) {
        (10, 44)
    } else {
        (10, 0)
    };
    if (level < (7, 3) || engine_version().is_none_or(|v| v < requested))
        && !matches!(code,101..=109|114|118|122|124|126..=129)
    {
        return None;
    }
    if level < (7, 3) && code == PCRE2_ERROR_UNKNOWN_ESCAPE && !modifiers.contains(&b'X') {
        return None;
    }
    let mut message = [0u8; 512];
    // SAFETY: writable fixed error buffer; PCRE2 receives its exact capacity.
    let length = unsafe { pcre2_get_error_message_8(error, message.as_mut_ptr(), message.len()) };
    if length < 0 {
        return None;
    }
    Some(format!(
        "Invalid PCRE pattern at decoded byte {offset}: {}",
        String::from_utf8_lossy(&message[..length as usize])
    ))
}
