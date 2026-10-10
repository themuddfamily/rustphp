//! Encrypted password database (`<config dir>/passwords.db`).
//!
//! The file is JSON: a header plus the AES-256-GCM encryption of
//! `{"entries": {key: secret}}`. The 256-bit key is either
//!
//! * derived from a master password with PBKDF2-HMAC-SHA256 (600 000
//!   iterations, random 16-byte salt) — the database must be unlocked with
//!   the password once per session; or
//! * 32 random bytes in a key file (`passwords.key`, owner-only on Unix), for
//!   when no master password is set: the database alone (backups, synced
//!   folders) reveals nothing.
//!
//! Every write uses a fresh random nonce; the header is authenticated as
//! associated data. Writes go to a temporary owner-only file that replaces the
//! database atomically.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::{Backend, SafeError};

const FORMAT: &str = "rustpy-passwords";
const VERSION: u32 = 1;
/// PBKDF2 iterations for new master passwords (OWASP 2023 guidance).
pub const DEFAULT_ITERATIONS: u32 = 600_000;
const SALT_LEN: usize = 16;

/// How the database key is obtained.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Protection {
    /// Random key in the key file.
    KeyFile,
    /// Key derived from the master password.
    MasterPassword,
}

impl Protection {
    fn tag(self) -> &'static str {
        match self {
            Protection::KeyFile => "key-file",
            Protection::MasterPassword => "master-password",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    version: u32,
    protection: String,
    #[serde(default)]
    salt: String,
    #[serde(default)]
    iterations: u32,
    nonce: String,
    data: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Contents {
    entries: BTreeMap<String, String>,
}

/// A master-password key, after unlocking.
#[derive(Clone)]
struct MasterKey {
    key: [u8; 32],
    salt: Vec<u8>,
    iterations: u32,
}

/// The encrypted database file.
pub struct EncryptedFile {
    path: PathBuf,
    key_file: PathBuf,
    iterations: u32,
    master: Mutex<Option<MasterKey>>,
    /// Serializes read-modify-write cycles of this process (threads storing
    /// different secrets at once would otherwise drop each other's change).
    writing: Mutex<()>,
}

impl std::fmt::Debug for EncryptedFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedFile").field("path", &self.path).field("key_file", &self.key_file).finish()
    }
}

fn aad(protection: Protection, salt: &str, iterations: u32) -> Vec<u8> {
    format!("{FORMAT}:{VERSION}:{}:{salt}:{iterations}", protection.tag()).into_bytes()
}

fn derive(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut key = [0u8; 32];
    let iterations = NonZeroU32::new(iterations.max(1)).unwrap_or(NonZeroU32::MIN);
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, iterations, salt, password.as_bytes(), &mut key);
    key
}

fn random<const N: usize>() -> Result<[u8; N], SafeError> {
    let mut b = [0u8; N];
    SystemRandom::new().fill(&mut b).map_err(|_| SafeError::Failed("no secure random numbers available".into()))?;
    Ok(b)
}

fn io_err(what: &str, path: &Path, e: std::io::Error) -> SafeError {
    SafeError::Failed(format!("cannot {what} {}: {e}", path.display()))
}

/// Writes `data` to `path` atomically, readable by the owner only (Unix).
pub(crate) fn write_private(path: &Path, data: &[u8]) -> Result<(), SafeError> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io_err("create", dir, e))?;
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut f = options.open(&tmp).map_err(|e| io_err("write", &tmp, e))?;
    f.write_all(data).and_then(|_| f.sync_all()).map_err(|e| io_err("write", &tmp, e))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        io_err("write", path, e)
    })
}

impl EncryptedFile {
    pub fn new(path: PathBuf, key_file: PathBuf) -> Self {
        Self::with_iterations(path, key_file, DEFAULT_ITERATIONS)
    }

    /// Like [`EncryptedFile::new`] with a custom PBKDF2 iteration count for new master passwords.
    pub fn with_iterations(path: PathBuf, key_file: PathBuf, iterations: u32) -> Self {
        EncryptedFile { path, key_file, iterations, master: Mutex::new(None), writing: Mutex::new(()) }
    }

    fn write_lock(&self) -> std::sync::MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn envelope(&self) -> Result<Option<Envelope>, SafeError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_err("read", &self.path, e)),
        };
        let env: Envelope = serde_json::from_str(&text).map_err(|e| SafeError::Failed(format!("{} is not a password database: {e}", self.path.display())))?;
        if env.format != FORMAT || env.version != VERSION {
            return Err(SafeError::Failed(format!("{} has an unsupported format", self.path.display())));
        }
        Ok(Some(env))
    }

    fn protection_of(env: &Envelope) -> Result<Protection, SafeError> {
        match env.protection.as_str() {
            "key-file" => Ok(Protection::KeyFile),
            "master-password" => Ok(Protection::MasterPassword),
            other => Err(SafeError::Failed(format!("unknown password database protection '{other}'"))),
        }
    }

    /// The protection of the existing database (None when there is no file yet).
    pub fn protection(&self) -> Result<Option<Protection>, SafeError> {
        self.envelope()?.map(|e| Self::protection_of(&e)).transpose()
    }

    /// The database is protected by a master password that was not entered yet.
    pub fn is_locked(&self) -> bool {
        matches!(self.protection(), Ok(Some(Protection::MasterPassword))) && self.master.lock().unwrap_or_else(|e| e.into_inner()).is_none()
    }

    fn key_file_key(&self, create: bool) -> Result<[u8; 32], SafeError> {
        match std::fs::read(&self.key_file) {
            Ok(b) if b.len() == 32 => {
                let mut k = [0u8; 32];
                k.copy_from_slice(&b);
                Ok(k)
            }
            Ok(_) => Err(SafeError::Failed(format!("the key file {} is damaged", self.key_file.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                let k: [u8; 32] = random()?;
                write_private(&self.key_file, &k)?;
                Ok(k)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(SafeError::Failed(format!("the key file {} is missing, so the password database cannot be decrypted", self.key_file.display()))),
            Err(e) => Err(io_err("read", &self.key_file, e)),
        }
    }

    fn decrypt(env: &Envelope, key: &[u8; 32], protection: Protection) -> Result<Contents, SafeError> {
        let nonce: [u8; NONCE_LEN] = B64.decode(&env.nonce).ok().and_then(|n| n.try_into().ok()).ok_or_else(|| SafeError::Failed("damaged password database (nonce)".into()))?;
        let mut data = B64.decode(&env.data).map_err(|_| SafeError::Failed("damaged password database (data)".into()))?;
        let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| SafeError::Failed("bad key".into()))?);
        let plain = k.open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(aad(protection, &env.salt, env.iterations)), &mut data).map_err(|_| match protection {
            Protection::MasterPassword => SafeError::WrongPassword,
            Protection::KeyFile => SafeError::Failed("the password database cannot be decrypted with the key file (was the key file replaced?)".into()),
        })?;
        serde_json::from_slice(plain).map_err(|e| SafeError::Failed(format!("damaged password database: {e}")))
    }

    fn encrypt(contents: &Contents, key: &[u8; 32], protection: Protection, salt: &[u8], iterations: u32) -> Result<Vec<u8>, SafeError> {
        let salt = B64.encode(salt);
        let nonce: [u8; NONCE_LEN] = random()?;
        let mut data = serde_json::to_vec(contents).map_err(|e| SafeError::Failed(e.to_string()))?;
        let k = LessSafeKey::new(UnboundKey::new(&AES_256_GCM, key).map_err(|_| SafeError::Failed("bad key".into()))?);
        k.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(aad(protection, &salt, iterations)), &mut data).map_err(|_| SafeError::Failed("encryption failed".into()))?;
        let env = Envelope { format: FORMAT.into(), version: VERSION, protection: protection.tag().into(), salt, iterations, nonce: B64.encode(nonce), data: B64.encode(&data) };
        let mut text = serde_json::to_vec_pretty(&env).map_err(|e| SafeError::Failed(e.to_string()))?;
        text.push(b'\n');
        Ok(text)
    }

    /// Unlocks a master-password database (checks the password by decrypting).
    pub fn unlock(&self, password: &str) -> Result<(), SafeError> {
        let Some(env) = self.envelope()? else { return Ok(()) };
        if Self::protection_of(&env)? != Protection::MasterPassword {
            return Ok(());
        }
        let salt = B64.decode(&env.salt).map_err(|_| SafeError::Failed("damaged password database (salt)".into()))?;
        let key = derive(password, &salt, env.iterations);
        Self::decrypt(&env, &key, Protection::MasterPassword)?;
        *self.master.lock().unwrap_or_else(|e| e.into_inner()) = Some(MasterKey { key, salt, iterations: env.iterations });
        Ok(())
    }

    /// Takes over the master key `other` was unlocked with when both are the same
    /// database (a new safe for the same file does not ask again).
    pub fn adopt_unlocked(&self, other: &EncryptedFile) {
        if self.path != other.path {
            return;
        }
        let key = other.master.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut mine = self.master.lock().unwrap_or_else(|e| e.into_inner());
        if mine.is_none() {
            *mine = key;
        }
    }

    /// Forgets the unlocked master key.
    pub fn lock(&self) {
        *self.master.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn load(&self) -> Result<Contents, SafeError> {
        let Some(env) = self.envelope()? else { return Ok(Contents::default()) };
        match Self::protection_of(&env)? {
            Protection::KeyFile => Self::decrypt(&env, &self.key_file_key(false)?, Protection::KeyFile),
            Protection::MasterPassword => {
                let master = self.master.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or(SafeError::Locked)?;
                Self::decrypt(&env, &master.key, Protection::MasterPassword)
            }
        }
    }

    /// Saves with the database's current protection (key file for a new database).
    fn store(&self, contents: &Contents) -> Result<(), SafeError> {
        let protection = self.protection()?.unwrap_or(Protection::KeyFile);
        let bytes = match protection {
            Protection::KeyFile => Self::encrypt(contents, &self.key_file_key(true)?, Protection::KeyFile, &[], 0)?,
            Protection::MasterPassword => {
                let m = self.master.lock().unwrap_or_else(|e| e.into_inner()).clone().ok_or(SafeError::Locked)?;
                Self::encrypt(contents, &m.key, Protection::MasterPassword, &m.salt, m.iterations)?
            }
        };
        write_private(&self.path, &bytes)
    }

    /// Sets (`Some`) or removes (`None`: key file protection) the master
    /// password, re-encrypting the entries. A locked database must be unlocked first.
    pub fn set_master_password(&self, password: Option<&str>) -> Result<(), SafeError> {
        let _w = self.write_lock();
        let contents = self.load()?;
        let bytes = match password {
            Some(pw) => {
                let salt: [u8; SALT_LEN] = random()?;
                let key = derive(pw, &salt, self.iterations);
                let bytes = Self::encrypt(&contents, &key, Protection::MasterPassword, &salt, self.iterations)?;
                *self.master.lock().unwrap_or_else(|e| e.into_inner()) = Some(MasterKey { key, salt: salt.to_vec(), iterations: self.iterations });
                bytes
            }
            None => {
                let bytes = Self::encrypt(&contents, &self.key_file_key(true)?, Protection::KeyFile, &[], 0)?;
                self.lock();
                bytes
            }
        };
        write_private(&self.path, &bytes)
    }

    /// Deletes the database file (all entries). The key file is kept.
    pub fn clear(&self) -> Result<(), SafeError> {
        let _w = self.write_lock();
        self.lock();
        match std::fs::remove_file(&self.path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io_err("delete", &self.path, e)),
            _ => Ok(()),
        }
    }
}

impl Backend for EncryptedFile {
    fn name(&self) -> String {
        format!("encrypted file {}", self.path.display())
    }

    fn get(&self, key: &str) -> Result<Option<String>, SafeError> {
        Ok(self.load()?.entries.get(key).cloned())
    }

    fn set(&self, key: &str, secret: &str) -> Result<(), SafeError> {
        let _w = self.write_lock();
        let mut c = self.load()?;
        if c.entries.get(key).map(String::as_str) == Some(secret) {
            return Ok(());
        }
        c.entries.insert(key.to_string(), secret.to_string());
        self.store(&c)
    }

    fn delete(&self, key: &str) -> Result<(), SafeError> {
        let _w = self.write_lock();
        if !self.path.exists() {
            return Ok(());
        }
        let mut c = self.load()?;
        if c.entries.remove(key).is_some() {
            self.store(&c)?;
        }
        Ok(())
    }

    fn keys(&self) -> Result<Vec<String>, SafeError> {
        Ok(self.load()?.entries.into_keys().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db(dir: &Path) -> EncryptedFile {
        EncryptedFile::with_iterations(dir.join("passwords.db"), dir.join("passwords.key"), 1000)
    }

    #[test]
    fn key_file_round_trip_and_privacy() {
        let dir = tempfile::tempdir().unwrap();
        let f = db(dir.path());
        assert_eq!(f.get("a").unwrap(), None);
        assert_eq!(f.protection().unwrap(), None);
        f.delete("a").unwrap();
        assert!(!f.path().exists(), "deleting from a missing database creates nothing");
        f.set("ai", "sk-ant-secret").unwrap();
        f.set("ftp://u@h:21", "pä$$ wörd").unwrap();
        assert_eq!(f.protection().unwrap(), Some(Protection::KeyFile));
        let raw = std::fs::read_to_string(f.path()).unwrap();
        assert!(!raw.contains("sk-ant") && !raw.contains("ftp://"), "keys and secrets are encrypted: {raw}");
        // A fresh instance (next session) reads it with the key file.
        let g = db(dir.path());
        assert_eq!(g.get("ai").unwrap().as_deref(), Some("sk-ant-secret"));
        assert_eq!(g.get("ftp://u@h:21").unwrap().as_deref(), Some("pä$$ wörd"));
        assert_eq!(g.keys().unwrap(), vec!["ai".to_string(), "ftp://u@h:21".to_string()]);
        g.delete("ai").unwrap();
        assert_eq!(f.get("ai").unwrap(), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            for p in [f.path(), &dir.path().join("passwords.key")] {
                assert_eq!(std::fs::metadata(p).unwrap().permissions().mode() & 0o777, 0o600, "{}", p.display());
            }
        }
        // Without the key file the database cannot be read.
        std::fs::remove_file(dir.path().join("passwords.key")).unwrap();
        assert!(matches!(db(dir.path()).get("ftp://u@h:21"), Err(SafeError::Failed(m)) if m.contains("key file")));
    }

    #[test]
    fn master_password_lock_unlock_and_change() {
        let dir = tempfile::tempdir().unwrap();
        let f = db(dir.path());
        f.set("k", "v").unwrap();
        f.set_master_password(Some("correct horse")).unwrap();
        assert_eq!(f.protection().unwrap(), Some(Protection::MasterPassword));
        assert!(!f.is_locked(), "setting the password keeps the session unlocked");
        f.set("k2", "v2").unwrap();
        // Next session: locked until the password is entered.
        let g = db(dir.path());
        assert!(g.is_locked());
        assert_eq!(g.get("k"), Err(SafeError::Locked));
        assert_eq!(g.set("x", "y"), Err(SafeError::Locked));
        assert_eq!(g.unlock("wrong"), Err(SafeError::WrongPassword));
        assert!(g.is_locked());
        g.unlock("correct horse").unwrap();
        assert_eq!(g.get("k2").unwrap().as_deref(), Some("v2"));
        // Change, then remove the master password.
        g.set_master_password(Some("new pw")).unwrap();
        let h = db(dir.path());
        assert_eq!(h.unlock("correct horse"), Err(SafeError::WrongPassword));
        h.unlock("new pw").unwrap();
        h.set_master_password(None).unwrap();
        let i = db(dir.path());
        assert!(!i.is_locked());
        assert_eq!(i.get("k").unwrap().as_deref(), Some("v"));
        i.clear().unwrap();
        assert_eq!(i.get("k").unwrap(), None);
    }

    #[test]
    fn concurrent_writers_keep_every_entry() {
        let dir = tempfile::tempdir().unwrap();
        let f = std::sync::Arc::new(db(dir.path()));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let f = f.clone();
                std::thread::spawn(move || {
                    for j in 0..5 {
                        f.set(&format!("k{i}-{j}"), "v").unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(f.keys().unwrap().len(), 40);
    }

    #[test]
    fn tampering_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let f = db(dir.path());
        f.set("k", "v").unwrap();
        f.set_master_password(Some("pw")).unwrap();
        let text = std::fs::read_to_string(f.path()).unwrap();
        // Downgrading the header to key-file protection breaks authentication.
        let forged = text.replace("\"master-password\"", "\"key-file\"");
        std::fs::write(f.path(), forged).unwrap();
        assert!(db(dir.path()).get("k").is_err());
        std::fs::write(f.path(), "{not json").unwrap();
        assert!(matches!(db(dir.path()).get("k"), Err(SafeError::Failed(m)) if m.contains("not a password database")));
        std::fs::write(f.path(), text.replace("\"version\": 1", "\"version\": 9")).unwrap();
        assert!(matches!(db(dir.path()).get("k"), Err(SafeError::Failed(m)) if m.contains("unsupported")));
    }
}
