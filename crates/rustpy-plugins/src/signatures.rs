//! Optional Ed25519 publisher authentication, independent of archive checksums.
//! Authority is owned by IDE settings, never by plugin or project files.
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Read, path::Path};

pub const SIGNATURE_FILE: &str = "plugin.signature.json";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetachedSignature {
    pub publisher: String,
    pub signature: String,
}

pub fn verify(
    payload: &[u8],
    signature: &DetachedSignature,
    publishers: &BTreeMap<String, String>,
) -> Result<(), String> {
    let public = publishers
        .get(&signature.publisher)
        .ok_or("Publisher is not trusted in IDE settings")?;
    let bytes: [u8; 32] = STANDARD
        .decode(public)
        .map_err(|_| "Invalid publisher public key")?
        .try_into()
        .map_err(|_| "Ed25519 public keys must be 32 bytes")?;
    let key = VerifyingKey::from_bytes(&bytes).map_err(|e| e.to_string())?;
    let signature = Signature::from_slice(
        &STANDARD
            .decode(&signature.signature)
            .map_err(|_| "Invalid detached signature")?,
    )
    .map_err(|e| e.to_string())?;
    key.verify_strict(payload, &signature)
        .map_err(|_| "Publisher signature verification failed".into())
}

fn bytes(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > limit {
        return Err("Signed plugin exceeds its byte budget".into());
    }
    Ok(bytes)
}

/// Canonical content inventory: domain + length-prefixed UTF-8 relative paths
/// and SHA256 content digests, sorted by path. File mode and timestamps are not
/// signed; symbolic links, devices and paths outside the directory are refused.
pub fn inventory(root: &Path) -> Result<Vec<u8>, String> {
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let mut pending = vec![(root.clone(), 0)];
    let mut files = BTreeMap::new();
    let mut count = 0;
    let mut total = 0;
    while let Some((directory, depth)) = pending.pop() {
        if depth > 32 {
            return Err("Signed plugin nesting exceeds 32 levels".into());
        }
        for entry in std::fs::read_dir(directory).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            count += 1;
            if count > 5000 {
                return Err("Signed plugin contains too many entries".into());
            }
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_symlink() {
                return Err("Signed plugins cannot contain symbolic links".into());
            }
            if kind.is_dir() {
                pending.push((path, depth + 1));
                continue;
            }
            if !kind.is_file() {
                return Err("Signed plugins may contain only regular files".into());
            }
            let relative = path
                .strip_prefix(&root)
                .map_err(|e| e.to_string())?
                .to_str()
                .ok_or("Signed plugin paths must be UTF-8")?
                .replace('\\', "/");
            if relative == SIGNATURE_FILE {
                continue;
            }
            crate::paths::safe_relative_path(&relative)?;
            let file = crate::paths::existing_file_inside(&root, &relative)?;
            let data = bytes(&file, 8 * 1024 * 1024)?;
            total += data.len();
            if total > 64 * 1024 * 1024 {
                return Err("Signed plugin exceeds 64 MiB".into());
            }
            files.insert(relative, crate::sha256_hex(&data));
        }
    }
    let mut payload = b"RustPy plugin publisher signature v1\0".to_vec();
    for (path, digest) in files {
        payload.extend_from_slice(&(path.len() as u32).to_be_bytes());
        payload.extend_from_slice(path.as_bytes());
        payload.extend_from_slice(digest.as_bytes());
    }
    Ok(payload)
}

pub fn verify_directory(
    root: &Path,
    policy: &rustpy_settings::plugins::Settings,
) -> Result<Option<String>, String> {
    let path = root.join(SIGNATURE_FILE);
    if !path.exists() {
        if policy.require_signatures {
            return Err("This IDE requires a trusted publisher signature".into());
        }
        return Ok(None);
    }
    let path = crate::paths::existing_file_inside(root, SIGNATURE_FILE)?;
    let signature: DetachedSignature =
        serde_json::from_slice(&bytes(&path, 8192)?).map_err(|e| e.to_string())?;
    verify(&inventory(root)?, &signature, &policy.publishers)?;
    Ok(Some(signature.publisher))
}

pub(crate) fn policy(config_dir: &Path) -> Result<rustpy_settings::plugins::Settings, String> {
    let path = config_dir.join("settings.json");
    if !path.exists() {
        return Ok(Default::default());
    }
    let settings: serde_json::Value =
        serde_json::from_slice(&bytes(&path, 8 * 1024 * 1024)?).map_err(|e| e.to_string())?;
    serde_json::from_value(
        settings
            .get("plugins")
            .cloned()
            .unwrap_or_else(|| serde_json::json!({})),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod fixtures {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    #[test]
    fn signatures_require_user_publisher_authority_and_cover_payload_changes() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let mut publishers = BTreeMap::new();
        let signature = DetachedSignature {
            publisher: "publisher".into(),
            signature: STANDARD.encode(key.sign(b"original").to_bytes()),
        };
        assert!(verify(b"original", &signature, &publishers).is_err());
        publishers.insert(
            "publisher".into(),
            STANDARD.encode(key.verifying_key().to_bytes()),
        );
        assert!(verify(b"original", &signature, &publishers).is_ok());
        assert!(verify(b"changed", &signature, &publishers).is_err());
    }
}
