//! Server certificates the user accepted (Tools › Server Certificates) and the
//! operating system's CA bundle.
//!
//! Accepted certificates are PEM files in `<config dir>/certs`, one per
//! certificate, named after the start of the SHA-256 fingerprint, with comment
//! lines saying when and for which host the certificate was accepted. Any PEM
//! or DER certificate file dropped into that folder is trusted as well.
//!
//! A connection trusts a certificate the system cannot verify when it is
//! exactly an accepted certificate (pinning), or when it chains to an accepted
//! certificate authority.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, RwLock};

use base64::Engine as _;
use ureq::rustls::pki_types::pem::PemObject;
use ureq::rustls::pki_types::CertificateDer;

use crate::x509::{format_time, sha256, CertificateInfo};

/// Largest certificate file read from the certificates folder.
const MAX_FILE: u64 = 4 * 1024 * 1024;

/// All `CERTIFICATE` blocks of a PEM text, as DER.
pub fn pem_certificates(data: &[u8]) -> Vec<Vec<u8>> {
    CertificateDer::pem_slice_iter(data).filter_map(Result::ok).map(|c| c.as_ref().to_vec()).collect()
}

/// Certificates in a file's contents: PEM blocks, or a single DER certificate.
pub fn read_certificates(data: &[u8]) -> Vec<Vec<u8>> {
    let pem = pem_certificates(data);
    if !pem.is_empty() {
        return pem;
    }
    // DER: a SEQUENCE that parses as a certificate.
    if data.first() == Some(&0x30) && CertificateInfo::from_der(data).parse_error.is_none() {
        return vec![data.to_vec()];
    }
    Vec::new()
}

/// PEM encoding of a DER certificate (64-character lines).
pub fn to_pem(der: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str("-----END CERTIFICATE-----\n");
    out
}

/// An accepted certificate.
#[derive(Clone, Debug)]
pub struct AcceptedCertificate {
    /// The file it is stored in (None: accepted for this session only).
    pub path: Option<PathBuf>,
    pub der: Vec<u8>,
    pub info: CertificateInfo,
    /// "Accepted for example.com on 2026-10-10" (from the file's comments).
    pub note: String,
}

/// Certificates accepted while no certificates folder is configured.
static SESSION: Mutex<Vec<(Vec<u8>, String)>> = Mutex::new(Vec::new());
/// SHA-256 fingerprints of every accepted certificate (folder + session).
static ACCEPTED: RwLock<Option<HashSet<[u8; 32]>>> = RwLock::new(None);

/// Whether the certificate with this SHA-256 fingerprint was accepted.
pub(crate) fn is_accepted(fingerprint: &[u8; 32]) -> bool {
    ACCEPTED.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|s| s.contains(fingerprint))
}

/// Reloads the fingerprint set from `store`.
pub(crate) fn refresh_accepted(store: &CertStore) {
    let set: HashSet<[u8; 32]> = store.ders().iter().map(|d| sha256(d)).collect();
    *ACCEPTED.write().unwrap_or_else(|e| e.into_inner()) = Some(set);
}

fn note_of(text: &str) -> String {
    text.lines().filter_map(|l| l.strip_prefix('#')).map(str::trim).find(|l| l.starts_with("Accepted")).unwrap_or_default().to_string()
}

fn now_unix() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Accepted certificates: a folder (`<config dir>/certs`), or memory only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertStore {
    dir: Option<PathBuf>,
}

impl CertStore {
    pub fn new(dir: Option<PathBuf>) -> Self {
        CertStore { dir }
    }

    pub fn dir(&self) -> Option<&Path> {
        self.dir.as_deref()
    }

    fn files(&self) -> Vec<PathBuf> {
        let Some(dir) = &self.dir else { return Vec::new() };
        let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut files: Vec<PathBuf> = rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("pem" | "crt" | "cer" | "der"))).collect();
        files.sort();
        files
    }

    /// Every accepted certificate, sorted by name.
    pub fn list(&self) -> Vec<AcceptedCertificate> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for path in self.files() {
            if std::fs::metadata(&path).map(|m| m.len() > MAX_FILE).unwrap_or(true) {
                continue;
            }
            let Ok(data) = std::fs::read(&path) else { continue };
            let note = note_of(&String::from_utf8_lossy(&data));
            for der in read_certificates(&data) {
                if seen.insert(sha256(&der)) {
                    out.push(AcceptedCertificate { path: Some(path.clone()), info: CertificateInfo::from_der(&der), der, note: note.clone() });
                }
            }
        }
        for (der, note) in SESSION.lock().unwrap_or_else(|e| e.into_inner()).iter() {
            if seen.insert(sha256(der)) {
                out.push(AcceptedCertificate { path: None, info: CertificateInfo::from_der(der), der: der.clone(), note: note.clone() });
            }
        }
        out.sort_by_key(|c| c.info.display_name().to_lowercase());
        out
    }

    /// DER of every accepted certificate.
    pub fn ders(&self) -> Vec<Vec<u8>> {
        self.list().into_iter().map(|c| c.der).collect()
    }

    /// Accepts a certificate (for `host`, shown in the note). Idempotent.
    pub fn add(&self, der: &[u8], host: &str) -> io::Result<()> {
        let fp = sha256(der);
        let date = &format_time(now_unix())[..10];
        let note = if host.is_empty() { format!("Accepted on {date}") } else { format!("Accepted for {host} on {date}") };
        match &self.dir {
            Some(dir) => {
                if !self.list().iter().any(|c| c.info.sha256 == fp) {
                    std::fs::create_dir_all(dir)?;
                    let info = CertificateInfo::from_der(der);
                    let hex: String = fp.iter().take(8).map(|b| format!("{b:02x}")).collect();
                    let text = format!("# {note}\n# Subject: {}\n# Issuer: {}\n# SHA-256: {}\n{}", info.subject, info.issuer, info.sha256_hex(), to_pem(der));
                    let path = dir.join(format!("{hex}.pem"));
                    let tmp = dir.join(format!(".{hex}.pem.tmp"));
                    std::fs::write(&tmp, text)?;
                    std::fs::rename(&tmp, &path)?;
                }
            }
            None => {
                let mut session = SESSION.lock().unwrap_or_else(|e| e.into_inner());
                if !session.iter().any(|(d, _)| sha256(d) == fp) {
                    session.push((der.to_vec(), format!("{note} (this session only)")));
                }
            }
        }
        ACCEPTED.write().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(fp);
        crate::bump_generation();
        Ok(())
    }

    /// Imports the certificates of a PEM/DER file; returns how many were added.
    pub fn import_file(&self, path: &Path) -> Result<usize, String> {
        let meta = std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if meta.len() > MAX_FILE {
            return Err(format!("{} is too large for a certificate file", path.display()));
        }
        let data = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let ders = read_certificates(&data);
        if ders.is_empty() {
            return Err(format!("{} contains no PEM or DER certificate", path.display()));
        }
        for der in &ders {
            self.add(der, "").map_err(|e| format!("cannot store the certificate: {e}"))?;
        }
        Ok(ders.len())
    }

    /// Removes the certificate with this fingerprint (its file is deleted, or the
    /// certificate is dropped from a multi-certificate file).
    pub fn remove(&self, fingerprint: &[u8; 32]) -> io::Result<()> {
        for path in self.files() {
            let Ok(data) = std::fs::read(&path) else { continue };
            let ders = read_certificates(&data);
            if !ders.iter().any(|d| sha256(d) == *fingerprint) {
                continue;
            }
            let rest: Vec<&Vec<u8>> = ders.iter().filter(|d| sha256(d) != *fingerprint).collect();
            if rest.is_empty() {
                std::fs::remove_file(&path)?;
            } else {
                let text: String = rest.iter().map(|d| to_pem(d)).collect();
                std::fs::write(&path, text)?;
            }
        }
        SESSION.lock().unwrap_or_else(|e| e.into_inner()).retain(|(d, _)| sha256(d) != *fingerprint);
        if let Some(set) = ACCEPTED.write().unwrap_or_else(|e| e.into_inner()).as_mut() {
            set.remove(fingerprint);
        }
        crate::bump_generation();
        Ok(())
    }
}

/// Bundle files of the common Linux distributions, BSDs and macOS.
const SYSTEM_BUNDLES: &[&str] = &[
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/etc/ssl/ca-bundle.pem",
    "/etc/pki/tls/cacert.pem",
    "/etc/ssl/cert.pem",
    "/usr/local/etc/ssl/cert.pem",
    "/usr/local/share/certs/ca-root-nss.crt",
];

/// The operating system's CA certificates (read once): `SSL_CERT_FILE`, else
/// the first bundle file found, plus the files of `SSL_CERT_DIR`. Empty on
/// Windows, where only the bundled Mozilla roots and accepted certificates apply.
pub fn system_certificates() -> &'static [Vec<u8>] {
    static CERTS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    CERTS.get_or_init(|| {
        let env = |n: &str| std::env::var_os(n).filter(|v| !v.is_empty());
        let file = env("SSL_CERT_FILE").map(PathBuf::from).or_else(|| SYSTEM_BUNDLES.iter().map(PathBuf::from).find(|p| p.is_file()));
        let mut out = Vec::new();
        if let Some(f) = file {
            if let Ok(data) = std::fs::read(&f) {
                out.extend(pem_certificates(&data));
            }
        }
        if let Some(dirs) = env("SSL_CERT_DIR") {
            for dir in std::env::split_paths(&dirs) {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for entry in rd.flatten() {
                    let p = entry.path();
                    if p.is_file() && std::fs::metadata(&p).is_ok_and(|m| m.len() <= MAX_FILE) {
                        if let Ok(data) = std::fs::read(&p) {
                            out.extend(read_certificates(&data));
                        }
                    }
                }
            }
        }
        log::debug!("{} system CA certificates", out.len());
        out
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_certs::*;

    #[test]
    fn pem_round_trip_and_der_files() {
        let der = pem_to_der(SELF_SIGNED_PEM);
        let pem = to_pem(&der);
        assert!(pem.lines().all(|l| l.len() <= 64));
        assert_eq!(pem_certificates(pem.as_bytes()), vec![der.clone()]);
        assert_eq!(read_certificates(&der), vec![der.clone()]);
        let bundle = format!("junk\n{CA_PEM}\n# comment\n{LEAF_PEM}");
        assert_eq!(read_certificates(bundle.as_bytes()).len(), 2);
        assert!(read_certificates(b"\x30\x03\x02\x01\x00").is_empty());
        assert!(read_certificates(b"hello").is_empty());
    }

    #[test]
    fn folder_store_add_list_remove() {
        let _g = crate::test_lock();
        let dir = tempfile::tempdir().unwrap();
        let store = CertStore::new(Some(dir.path().join("certs")));
        assert!(store.list().is_empty());
        let der = pem_to_der(SELF_SIGNED_PEM);
        store.add(&der, "localhost:8443").unwrap();
        store.add(&der, "again").unwrap();
        let list = store.list();
        assert_eq!(list.len(), 1, "accepting twice keeps one file");
        assert!(list[0].note.starts_with("Accepted for localhost:8443 on "), "{}", list[0].note);
        assert_eq!(list[0].info.subject.common_name(), Some("localhost"));
        assert!(is_accepted(&sha256(&der)));
        let file = std::fs::read_to_string(list[0].path.as_ref().unwrap()).unwrap();
        assert!(file.contains("# SHA-256: ") && file.contains("BEGIN CERTIFICATE"));
        // A bundle file dropped into the folder is read too; removing one of its
        // certificates rewrites the file.
        std::fs::write(dir.path().join("certs/corp.crt"), format!("{CA_PEM}{LEAF_PEM}")).unwrap();
        assert_eq!(store.list().len(), 3);
        let ca = pem_to_der(CA_PEM);
        store.remove(&sha256(&ca)).unwrap();
        let names: Vec<String> = store.list().iter().map(|c| c.info.display_name()).collect();
        assert_eq!(names, vec!["leaf.test".to_string(), "localhost".to_string()]);
        store.remove(&sha256(&der)).unwrap();
        assert!(!is_accepted(&sha256(&der)));
        assert_eq!(store.list().len(), 1);
        // Import.
        let src = dir.path().join("rsa.pem");
        std::fs::write(&src, RSA_PEM).unwrap();
        assert_eq!(store.import_file(&src).unwrap(), 1);
        assert!(store.import_file(&dir.path().join("missing.pem")).is_err());
        std::fs::write(dir.path().join("empty.pem"), "nothing").unwrap();
        assert!(store.import_file(&dir.path().join("empty.pem")).unwrap_err().contains("no PEM"));
    }

    #[test]
    fn session_store_without_folder() {
        let _g = crate::test_lock();
        let store = CertStore::new(None);
        let der = pem_to_der(RSA_PEM);
        store.add(&der, "rsa.test:443").unwrap();
        let list = store.list();
        let entry = list.iter().find(|c| c.der == der).unwrap();
        assert!(entry.path.is_none() && entry.note.contains("this session only"));
        store.remove(&sha256(&der)).unwrap();
        assert!(!store.list().iter().any(|c| c.der == der));
    }
}
