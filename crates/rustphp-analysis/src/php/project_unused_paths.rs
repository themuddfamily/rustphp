//! Frozen physical and Phar source identities. Never probes the filesystem.
use super::{Snapshot, UnavailableReason};
use rustphp_index::php::phar::{phar_url, split_phar_url};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub(super) struct Rules<'a> {
    aliases: HashMap<&'a str, &'a PathBuf>,
    archives: HashSet<&'a Path>,
}
impl<'a> Rules<'a> {
    pub(super) fn new(snapshot: &'a Snapshot) -> Result<Self, UnavailableReason> {
        if snapshot.archive_aliases.len() > 1024 {
            return Err(UnavailableReason::Budget);
        }
        let mut rules = Self::default();
        for (alias, archive) in &snapshot.archive_aliases {
            if normalize_physical(archive).as_ref() != Some(archive)
                || alias.is_empty()
                || alias.len() > 65535
            {
                return Err(UnavailableReason::InvalidSnapshot);
            }
            let physical = archive.to_str().ok_or(UnavailableReason::InvalidSnapshot)?;
            if alias != physical
                && (alias.contains(['/', '\\', ':', '\0']) || alias.chars().any(char::is_control))
            {
                return Err(UnavailableReason::InvalidSnapshot);
            }
            if rules
                .aliases
                .insert(alias, archive)
                .is_some_and(|previous| previous != archive)
            {
                return Err(UnavailableReason::InvalidSnapshot);
            }
            if alias == physical {
                rules.archives.insert(archive.as_path());
            }
        }
        if snapshot
            .archive_aliases
            .iter()
            .any(|(_, archive)| !rules.registered(archive))
        {
            return Err(UnavailableReason::InvalidSnapshot);
        }
        Ok(rules)
    }
    fn registered(&self, archive: &Path) -> bool {
        self.archives.contains(&archive)
    }
    fn split(&self, path: &Path) -> Option<(PathBuf, String)> {
        let text = path.to_str()?;
        let rest = text.strip_prefix("phar://")?;
        // Longest registered prefix handles physical archive paths without
        // guessing that a directory ending in .phar is itself an archive.
        let mut registered = None;
        for (at, ch) in rest.char_indices() {
            if ch == '/' {
                if let Some(archive) = self.aliases.get(&rest[..at]) {
                    registered = Some(((*archive).clone(), rest[at + 1..].to_string()));
                }
            }
        }
        registered.or_else(|| split_phar_url(text))
    }
    pub(super) fn normalize(&self, path: &Path) -> Option<PathBuf> {
        if !path.to_str()?.starts_with("phar://") {
            return normalize_physical(path);
        }
        let (archive, entry) = self.split(path)?;
        let archive = normalize_physical(&archive)?;
        let entry = normalize_entry(&entry)?;
        if entry == ".phar/stub.php" && self.registered(&archive) {
            return Some(archive);
        }
        Some(PathBuf::from(phar_url(&archive, &entry)))
    }
    pub(super) fn source_identity(&self, path: &Path) -> bool {
        if path
            .to_str()
            .is_some_and(|text| text.starts_with("phar://"))
        {
            let Some((archive, entry)) = self.split(path) else {
                return false;
            };
            self.registered(&archive)
                && entry != ".phar/stub.php"
                && self.normalize(path).as_deref() == Some(path)
        } else {
            normalize_physical(path).as_deref() == Some(path)
        }
    }
    pub(super) fn rewrite(&self, path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
        if path.to_str()?.starts_with("phar://") {
            let (archive, entry) = self.split(path)?;
            let suffix = archive.strip_prefix(from).ok()?;
            let archive = normalize_physical(&to.join(suffix))?;
            self.normalize(Path::new(&phar_url(&archive, &entry)))
        } else {
            self.normalize(&to.join(path.strip_prefix(from).ok()?))
        }
    }
}
fn normalize_entry(entry: &str) -> Option<String> {
    if entry.is_empty() || entry.starts_with('/') || entry.contains(['\\', '\0', ':']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in entry.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}
fn normalize_physical(path: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || path.to_str()?.contains('\0') {
        return None;
    }
    let mut result = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                if !result.pop() {
                    return None;
                }
            }
            std::path::Component::CurDir => {}
            part => result.push(part.as_os_str()),
        }
    }
    Some(result)
}
