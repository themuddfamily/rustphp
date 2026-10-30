//! Physical anonymous-class identities. Lookup keys are internal model handles,
//! never PHP runtime class names and never suitable for imports or declarations.
use rustphp_core::{TextRange, TextSize};
use std::{
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
};
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AnonymousClassId {
    path: PathBuf,
    start: u32,
    end: u32,
    revision: u64,
    key: String,
}
impl AnonymousClassId {
    pub(crate) fn new(path: &Path, range: TextRange, revision: u64) -> Option<Self> {
        let start = u32::from(range.start());
        let end = u32::from(range.end());
        let payload = serde_json::to_string(&(path, start, end, revision)).ok()?;
        let key = format!(
            "\0anonymous:{}",
            payload
                .as_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        );
        Some(Self {
            path: path.into(),
            start,
            end,
            revision,
            key,
        })
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn range(&self) -> TextRange {
        TextRange::new(TextSize::new(self.start), TextSize::new(self.end))
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub(crate) fn key(&self) -> &str {
        &self.key
    }
    pub(crate) fn from_key(key: &str) -> Option<Self> {
        let encoded = key.strip_prefix("\0anonymous:")?;
        if !encoded.is_ascii() || encoded.len() > 65536 || encoded.len() % 2 != 0 {
            return None;
        }
        let payload = (0..encoded.len())
            .step_by(2)
            .map(|offset| u8::from_str_radix(&encoded[offset..offset + 2], 16).ok())
            .collect::<Option<Vec<_>>>()?;
        let (path, start, end, revision): (PathBuf, u32, u32, u64) =
            serde_json::from_slice(&payload).ok()?;
        if start > end {
            return None;
        }
        let identity = Self::new(&path, TextRange::new(start.into(), end.into()), revision)?;
        (identity.key == key).then_some(identity)
    }
}
pub(crate) fn revision(text: &str) -> u64 {
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}

#[cfg(test)]
#[path = "anonymous_tests.rs"]
mod tests;
