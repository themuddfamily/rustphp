//! WordPress core download for the "WordPress" project type: the latest
//! release from the WordPress.org version API, its `.tar.gz` package checked
//! against the SHA-1 wordpress.org publishes next to it, unpacked into the
//! project directory (without the archive's `wordpress/` folder).

use sha1::{Digest, Sha1};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// The WordPress.org core version API.
pub const VERSION_API: &str = "https://api.wordpress.org/core/version-check/1.7/";
/// Upper bound of a downloaded core package.
const MAX_PACKAGE: u64 = 128 << 20;

/// A WordPress release to download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub package: String,
    pub sha1_url: String,
}

/// The latest release from a version API answer.
pub fn parse_version_check(json: &str) -> Result<Release, String> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("Invalid WordPress.org answer: {e}"))?;
    let offer = value["offers"]
        .as_array()
        .and_then(|offers| {
            offers
                .iter()
                .find(|o| o["response"] == "upgrade" || o["response"] == "latest")
                .or_else(|| offers.first())
        })
        .ok_or("WordPress.org listed no release")?;
    let version = offer["current"]
        .as_str()
        .or_else(|| offer["version"].as_str())
        .filter(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.') && !v.is_empty())
        .ok_or("WordPress.org listed no version")?
        .to_string();
    let package = format!("https://wordpress.org/wordpress-{version}.tar.gz");
    Ok(Release {
        sha1_url: format!("{package}.sha1"),
        package,
        version,
    })
}

/// SHA-1 hex digest.
pub fn sha1_hex(bytes: &[u8]) -> String {
    Sha1::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Checks `archive` against `expected_sha1` and unpacks it into `dest`,
/// dropping the leading `wordpress/` folder. Refuses absolute paths, `..`,
/// links and existing files. Returns the number of files written.
pub fn verify_and_unpack(
    archive: &[u8],
    expected_sha1: &str,
    dest: &Path,
) -> Result<usize, String> {
    let expected = expected_sha1.trim().to_ascii_lowercase();
    let actual = sha1_hex(archive);
    if expected.len() != 40 || actual != expected {
        return Err(format!(
            "The WordPress package checksum does not match (expected {expected}, got {actual})"
        ));
    }
    let decoder = flate2::read::GzDecoder::new(archive);
    let mut tar = tar::Archive::new(decoder);
    let mut written = 0;
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        let mut parts = path.components();
        if !matches!(parts.next(), Some(Component::Normal(first)) if first == "wordpress") {
            continue;
        }
        let relative: PathBuf = parts.collect();
        if relative.as_os_str().is_empty() {
            continue;
        }
        if relative
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(format!("Unsafe path in the package: {}", path.display()));
        }
        let target = dest.join(&relative);
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            std::fs::create_dir_all(&target).map_err(|e| e.to_string())?;
        } else if kind.is_file() {
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)
                .map_err(|e| format!("{}: {e}", target.display()))?;
            std::io::copy(&mut entry, &mut file).map_err(|e| e.to_string())?;
            written += 1;
        } else {
            return Err(format!(
                "Unsupported entry in the package: {}",
                path.display()
            ));
        }
    }
    if written == 0 {
        return Err("The WordPress package is empty".into());
    }
    Ok(written)
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let agent = rustphp_net::agent_builder(url)
        .timeout_connect(std::time::Duration::from_secs(20))
        .timeout_read(std::time::Duration::from_secs(60))
        .redirects(5)
        .build();
    let response = agent
        .get(url)
        .set("User-Agent", "RustPHP")
        .call()
        .map_err(|e| format!("{url}: {e}"))?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{url}: {e}"))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{url}: the download is too large"));
    }
    Ok(bytes)
}

/// Downloads the latest WordPress into `dest`, reporting progress lines.
pub fn download_latest(dest: &Path, progress: &dyn Fn(String)) -> Result<Release, String> {
    progress(format!("Asking {VERSION_API} for the latest release…"));
    let answer = get(VERSION_API, 1 << 20)?;
    let release = parse_version_check(&String::from_utf8_lossy(&answer))?;
    progress(format!(
        "Downloading WordPress {} from {}…",
        release.version, release.package
    ));
    let sha1 = String::from_utf8_lossy(&get(&release.sha1_url, 1024)?)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    let archive = get(&release.package, MAX_PACKAGE)?;
    progress(format!("Checking SHA-1 {sha1} and unpacking…"));
    let files = verify_and_unpack(&archive, &sha1, dest)?;
    progress(format!(
        "WordPress {} unpacked: {files} files",
        release.version
    ));
    Ok(release)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(entries: &[(&str, &str)]) -> Vec<u8> {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        for (path, contents) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, path, contents.as_bytes())
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn version_answer_names_the_package() {
        let json = r#"{"offers":[{"response":"upgrade","download":"https://downloads.wordpress.org/release/wordpress-6.6.2.zip","current":"6.6.2","version":"6.6.2"}]}"#;
        let release = parse_version_check(json).unwrap();
        assert_eq!(release.version, "6.6.2");
        assert_eq!(
            release.package,
            "https://wordpress.org/wordpress-6.6.2.tar.gz"
        );
        assert_eq!(
            release.sha1_url,
            "https://wordpress.org/wordpress-6.6.2.tar.gz.sha1"
        );
        assert!(parse_version_check(r#"{"offers":[]}"#).is_err());
        assert!(parse_version_check(r#"{"offers":[{"current":"6.6; rm"}]}"#).is_err());
    }

    #[test]
    fn verified_archives_unpack_without_the_wordpress_folder() {
        let bytes = archive(&[
            ("wordpress/index.php", "<?php // front controller\n"),
            (
                "wordpress/wp-includes/version.php",
                "<?php $wp_version = '6.6.2';\n",
            ),
        ]);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            verify_and_unpack(&bytes, &sha1_hex(&bytes), dir.path()),
            Ok(2)
        );
        assert!(dir.path().join("wp-includes/version.php").is_file());
        let other = tempfile::tempdir().unwrap();
        let error = verify_and_unpack(&bytes, &"0".repeat(40), other.path()).unwrap_err();
        assert!(error.contains("checksum"), "{error}");
        assert!(!other.path().join("index.php").exists());
    }

    /// `RUSTPHP_NETWORK_TESTS=1`: downloads the real latest WordPress.
    #[test]
    fn real_download() {
        if std::env::var_os("RUSTPHP_NETWORK_TESTS").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let release = download_latest(dir.path(), &|line| eprintln!("{line}")).unwrap();
        let version = std::fs::read_to_string(dir.path().join("wp-includes/version.php")).unwrap();
        assert!(
            version.contains(&format!("'{}'", release.version)),
            "{}",
            release.version
        );
        assert!(dir.path().join("wp-config-sample.php").is_file());
    }
}
