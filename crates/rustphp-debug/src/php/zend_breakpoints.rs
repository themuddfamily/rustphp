//! Eclipse PDT's native Zend breakpoint/READY fields, not DBGp semantics.
use super::{Reader, Writer};

/// Type/lifetime are SHORTS, unlike the surrounding request id/line integers.
/// Static=1, conditional=2, static+conditional=3; permanent lifetime=2.
/// https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/communication/CommunicationUtilities.java
/// https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/Breakpoint.java
pub(super) fn line_fields(
    file: &str,
    line: usize,
    condition: Option<&str>,
) -> Result<Writer, String> {
    if line == 0 || line > i32::MAX as usize {
        return Err("Invalid Zend Debugger breakpoint line; no breakpoint was installed".into());
    }
    if file.is_empty() || file.len() > 64 * 1024 || file.contains('\0') {
        return Err("Invalid Zend Debugger breakpoint path; no breakpoint was installed".into());
    }
    let condition = condition.map(str::trim).filter(|value| !value.is_empty());
    if condition.is_some_and(|value| value.len() > 64 * 1024 || value.contains('\0')) {
        return Err(
            "Invalid Zend Debugger breakpoint condition; no breakpoint was installed".into(),
        );
    }
    let mut fields = Writer::default()
        .short(if condition.is_some() { 3 } else { 1 })
        .short(2);
    if let Some(condition) = condition {
        fields = fields.string(condition);
    }
    Ok(fields.string(file).int(line as i32))
}

#[derive(Clone)]
pub(super) struct ReadyLocation {
    pub file: String,
    pub line: usize,
}
/// READY contains file, line and the (currently zero) watched-list length.
/// It contains neither a breakpoint id nor a reason: callers must not use
/// matching file/line alone to auto-continue or emulate hit counts/logpoints.
/// https://raw.githubusercontent.com/eclipse-pdt/pdt/763c2a80879ad9fc1c3f712efbb6da2998224179/plugins/org.eclipse.php.debug.core/src/org/eclipse/php/internal/debug/core/zend/debugger/messages/ReadyNotification.java
pub(super) fn ready_location(payload: &[u8]) -> Option<ReadyLocation> {
    let mut fields = Reader::new(payload);
    let file = fields.string()?;
    let line = usize::try_from(fields.int()?).ok()?;
    let watched = fields.int()?;
    if file.is_empty()
        || file.len() > 64 * 1024
        || file.contains('\0')
        || line == 0
        || watched != 0
        || !fields.0.is_empty()
    {
        return None;
    }
    Some(ReadyLocation { file, line })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain_and_native_conditional_fields_match_pdt_short_layout() {
        let plain = line_fields("/p.php", 4, None).unwrap();
        let mut expected = vec![0, 1, 0, 2];
        expected.extend_from_slice(&6i32.to_be_bytes());
        expected.extend_from_slice(b"/p.php");
        expected.extend_from_slice(&4i32.to_be_bytes());
        assert_eq!(plain.0, expected);
        let condition = "$seen++ > 1";
        let conditional = line_fields("/p.php", 4, Some(condition)).unwrap();
        let mut expected = vec![0, 3, 0, 2];
        expected.extend_from_slice(&(condition.len() as i32).to_be_bytes());
        expected.extend_from_slice(condition.as_bytes());
        expected.extend_from_slice(&6i32.to_be_bytes());
        expected.extend_from_slice(b"/p.php");
        expected.extend_from_slice(&4i32.to_be_bytes());
        assert_eq!(conditional.0, expected);
        assert_eq!(line_fields("/p.php", 4, Some("  ")).unwrap().0, plain.0);
    }
    #[test]
    fn ready_requires_complete_documented_fields_without_inventing_a_stop_reason() {
        let ready = Writer::default().string("/p.php").int(8).int(0);
        let location = ready_location(&ready.0).unwrap();
        assert_eq!((location.file.as_str(), location.line), ("/p.php", 8));
        assert!(ready_location(&Writer::default().string("/p.php").int(8).0).is_none());
        assert!(ready_location(&Writer::default().string("/p.php").int(8).int(1).0).is_none());
        assert!(
            ready_location(&Writer::default().string("/p.php").int(8).int(0).int(99).0).is_none()
        );
        assert!(line_fields("/p.php", 4, Some("$a\0bad")).is_err());
    }
}
