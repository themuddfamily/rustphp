//! File URIs (`file:///var/www/a%20b.php`) and server path mappings between
//! the IDE's files and the paths the PHP engine sees.

use std::path::{Path, PathBuf};

use rustphp_project::php::remote::{map_to_local, map_to_remote, PathMapping};

/// `file://` URI of an engine-side path (`/srv/a b.php`, `C:\a\b.php`).
pub fn path_to_uri(path: &str) -> String {
    // A canonical Windows path in verbatim spelling (`\\?\C:\x`, `\\?\UNC\server\x`)
    // names the same file as `C:\x` / `\\server\x`; engines only know the latter.
    let path = if let Some(rest) = path.strip_prefix("\\\\?\\UNC\\") {
        format!("\\\\{rest}")
    } else {
        path.strip_prefix("\\\\?\\").unwrap_or(path).to_string()
    };
    let mut path = path.replace('\\', "/");
    if !path.starts_with('/') {
        // Windows drive path: `C:/x` → `/C:/x`.
        path.insert(0, '/');
    }
    let mut out = String::from("file://");
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~:@!$&'()*+,;=".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// The engine-side path of a `file://` URI (percent-decoded); other schemes
/// (`dbgp://` eval code) give `None`.
pub fn uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    // `file://host/path` is not used by Xdebug; keep the path part.
    let rest = if rest.starts_with('/') {
        rest
    } else {
        &rest[rest.find('/')?..]
    };
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let mut path = String::from_utf8_lossy(&out).into_owned();
    // `/C:/x` → `C:/x`.
    if path.len() > 3 && path.as_bytes()[2] == b':' && path.as_bytes()[1].is_ascii_alphabetic() {
        path.remove(0);
    }
    Some(path)
}

/// Translates between local files and engine URIs through path mappings;
/// without a matching mapping, paths are used as they are (local scripts).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PathMapper {
    pub mappings: Vec<PathMapping>,
}

impl PathMapper {
    pub fn new(mappings: Vec<PathMapping>) -> Self {
        PathMapper { mappings }
    }

    /// The engine URI of a local file.
    pub fn to_remote(&self, local: &Path) -> String {
        let remote = map_to_remote(&self.mappings, local)
            .unwrap_or_else(|| local.to_string_lossy().into_owned());
        path_to_uri(&remote)
    }

    /// The local file of an engine URI (`None` for `dbgp://` code).
    pub fn to_local(&self, uri: &str) -> Option<PathBuf> {
        let remote = uri_to_path(uri)?;
        Some(map_to_local(&self.mappings, &remote).unwrap_or_else(|| PathBuf::from(remote)))
    }

    /// Whether `uri` maps through an explicit mapping (or is a local file
    /// that exists): used to decide whether to ask for a mapping.
    pub fn is_mapped(&self, uri: &str) -> bool {
        let Some(remote) = uri_to_path(uri) else {
            return false;
        };
        map_to_local(&self.mappings, &remote).is_some() || Path::new(&remote).exists()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip() {
        for path in ["/var/www/a b/ü.php", "/t.php", "/x/%41.php"] {
            let uri = path_to_uri(path);
            assert!(uri.starts_with("file:///"), "{uri}");
            assert_eq!(uri_to_path(&uri).as_deref(), Some(path));
        }
        assert_eq!(path_to_uri("/a b.php"), "file:///a%20b.php");
        assert_eq!(path_to_uri("C:\\www\\a.php"), "file:///C:/www/a.php");
        assert_eq!(path_to_uri(r"\\?\C:\www\a.php"), "file:///C:/www/a.php");
        assert_eq!(
            path_to_uri(r"\\?\UNC\server\share\a.php"),
            "file:////server/share/a.php"
        );
        assert_eq!(
            uri_to_path("file:///C:/www/a.php").as_deref(),
            Some("C:/www/a.php")
        );
        assert_eq!(uri_to_path("dbgp://1"), None);
        assert_eq!(
            uri_to_path("file://host/srv/a.php").as_deref(),
            Some("/srv/a.php")
        );
    }

    #[test]
    fn mapper_uses_the_most_specific_mapping() {
        let mapper = PathMapper::new(vec![
            PathMapping::new("/home/u/app", "/var/www/html"),
            PathMapping::new("/home/u/libs", "/var/www/html/vendor"),
        ]);
        assert_eq!(
            mapper.to_remote(Path::new("/home/u/app/public/index.php")),
            "file:///var/www/html/public/index.php"
        );
        assert_eq!(
            mapper.to_local("file:///var/www/html/vendor/x/y.php"),
            Some(PathBuf::from("/home/u/libs/x/y.php"))
        );
        assert_eq!(
            mapper.to_local("file:///var/www/html/src/A.php"),
            Some(PathBuf::from("/home/u/app/src/A.php"))
        );
        // Unmapped paths stay as they are.
        assert_eq!(
            mapper.to_local("file:///opt/x.php"),
            Some(PathBuf::from("/opt/x.php"))
        );
        assert!(mapper.is_mapped("file:///var/www/html/index.php"));
        assert!(!mapper.is_mapped("file:///nonexistent/rustphp/x.php"));
    }
}
