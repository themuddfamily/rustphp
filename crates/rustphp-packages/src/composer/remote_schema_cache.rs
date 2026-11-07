//! Explicit asynchronous Composer schema retrieval. Validation/completion only
//! read compiled in-memory snapshots; no validator retriever performs network IO.
use super::{compile_project_schema, LoadedSchema};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const MAX_BYTES: u64 = 256 * 1024;
const MAX_WORKERS: usize = 4;
const MAX_PROJECTS: usize = 64;
const REFRESH: Duration = Duration::from_secs(300);
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
static REVISION: AtomicU64 = AtomicU64::new(1);
static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static NEXT: AtomicU64 = AtomicU64::new(1);
static CACHE: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();

struct Entry {
    url: String,
    ticket: u64,
    loaded: Option<Arc<LoadedSchema>>,
    error: Option<String>,
    requested: Instant,
    pending: bool,
}

fn state() -> &'static Mutex<HashMap<PathBuf, Entry>> {
    CACHE.get_or_init(Default::default)
}

/// Changes when custom schema contents or their authority changes.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}
pub fn pending() -> bool {
    ACTIVE.load(Ordering::Acquire) > 0
}

pub fn invalidate_project(project: &Path) {
    if let Ok(mut entries) = state().lock() {
        if entries.remove(project).is_some() {
            REVISION.fetch_add(1, Ordering::AcqRel);
        }
    }
}

fn reference(text: &str) -> Option<String> {
    if text.len() > 1024 * 1024 {
        return None;
    }
    super::json_members(text)
        .into_iter()
        .find(|member| member.path == ["$schema"])
        .and_then(|member| member.string_value)
        .filter(|url| {
            (url.starts_with("https://") || url.starts_with("http://"))
                && !matches!(
                    url.as_str(),
                    "https://getcomposer.org/schema.json" | "http://getcomposer.org/schema.json"
                )
        })
}

fn valid_url(url: &str) -> bool {
    url.len() <= 8192
        && !url.contains(['\0', '\r', '\n', '#', '@'])
        && (url.starts_with("https://") || url.starts_with("http://"))
}

fn cache_path(directory: &Path, project: &Path, url: &str) -> PathBuf {
    let digest = Sha256::digest(format!("{}\0{url}", project.display()).as_bytes());
    directory.join(format!("{digest:x}.json"))
}

fn disk_read(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_BYTES).then_some(bytes)
}

fn trim_disk_cache(directory: &Path) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            if name.len() != 69
                || !name.ends_with(".json")
                || !name.as_bytes()[..64]
                    .iter()
                    .all(|byte| byte.is_ascii_hexdigit())
            {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            metadata
                .is_file()
                .then(|| (metadata.modified().ok(), entry.path()))
        })
        .collect();
    files.sort_by_key(|(modified, _)| *modified);
    let remove = files.len().saturating_sub(128);
    for (_, path) in files.into_iter().take(remove) {
        let _ = std::fs::remove_file(path);
    }
}

fn compile(bytes: &[u8]) -> Result<Arc<LoadedSchema>, String> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Remote JSON schema exceeds 256 KiB".into());
    }
    let value =
        serde_json::from_slice(bytes).map_err(|_| "Remote JSON schema is not valid JSON")?;
    compile_project_schema(value).map(Arc::new)
}

fn fetch(url: &str) -> Result<Vec<u8>, String> {
    let response = match rustphp_net::agent_builder(url)
        .redirects(0)
        .timeout(FETCH_TIMEOUT)
        .build()
        .get(url)
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Status(..)) => {
            return Err("Remote JSON schema did not return HTTP 200".into());
        }
        Err(_) => {
            return Err(
                "Remote JSON schema fetch failed; using cached or bundled Composer schema".into(),
            );
        }
    };
    if response.status() != 200 {
        return Err("Remote JSON schema did not return HTTP 200".into());
    }
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read remote JSON schema response")?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Remote JSON schema exceeds 256 KiB".into());
    }
    Ok(bytes)
}

fn publish(
    project: &Path,
    url: &str,
    ticket: u64,
    loaded: Option<Arc<LoadedSchema>>,
    error: Option<String>,
    done: bool,
) -> bool {
    let Ok(mut entries) = state().lock() else {
        return false;
    };
    let Some(entry) = entries
        .get_mut(project)
        .filter(|entry| entry.ticket == ticket && entry.url == url)
    else {
        return false;
    };
    if let Some(loaded) = loaded {
        entry.loaded = Some(loaded);
    }
    entry.error = error;
    if done {
        entry.pending = false;
    }
    REVISION.fetch_add(1, Ordering::AcqRel);
    true
}

fn worker(
    project: &Path,
    url: &str,
    ticket: u64,
    directory: &Path,
    get: impl FnOnce(&str) -> Result<Vec<u8>, String>,
) {
    let path = cache_path(directory, project, url);
    if let Some(loaded) = disk_read(&path).and_then(|bytes| compile(&bytes).ok()) {
        if !publish(project, url, ticket, Some(loaded), None, false) {
            return;
        }
    }
    if !state().lock().is_ok_and(|entries| {
        entries
            .get(project)
            .is_some_and(|entry| entry.ticket == ticket && entry.url == url)
    }) {
        return;
    }
    // Fetch and compile outside every cache lock and outside the render thread.
    match get(url).and_then(|bytes| compile(&bytes).map(|loaded| (bytes, loaded))) {
        Ok((bytes, loaded)) => {
            if publish(project, url, ticket, Some(loaded), None, true) {
                // Cache only successfully compiled resources; atomic replacement.
                if std::fs::create_dir_all(directory).is_ok() {
                    let temporary = path.with_extension(format!("{ticket}.tmp"));
                    if std::fs::write(&temporary, bytes).is_ok() {
                        let _ = std::fs::rename(&temporary, &path);
                        let _ = std::fs::remove_file(temporary);
                        trim_disk_cache(directory);
                    }
                }
            }
        }
        Err(error) => {
            publish(project, url, ticket, None, Some(error), true);
        }
    }
}

/// Schedules one bounded worker for the document's explicit HTTP(S) schema.
/// Calling with an untrusted, changed or removed reference invalidates authority
/// immediately; stale workers cannot publish into that project afterward.
pub fn request_document(text: &str, project: &Path, trusted: bool) {
    if !trusted {
        invalidate_project(project);
        return;
    }
    let Some(url) = reference(text) else {
        invalidate_project(project);
        return;
    };
    request_url(&url, project, trusted);
}

fn request_url(url: &str, project: &Path, trusted: bool) {
    if !trusted {
        invalidate_project(project);
        return;
    }
    let Ok(mut entries) = state().try_lock() else {
        return;
    };
    if entries.get(project).is_some_and(|entry| {
        entry.url == url && (entry.pending || entry.requested.elapsed() < REFRESH)
    }) {
        return;
    }
    // Changing URL always revokes the prior document's schema, even at capacity.
    if entries.get(project).is_some_and(|entry| entry.url != url) {
        entries.remove(project);
        REVISION.fetch_add(1, Ordering::AcqRel);
    }
    if !valid_url(url) || ACTIVE.load(Ordering::Acquire) >= MAX_WORKERS {
        return;
    }
    if entries.len() >= MAX_PROJECTS && !entries.contains_key(project) {
        return;
    }
    let ticket = NEXT.fetch_add(1, Ordering::AcqRel);
    let loaded = entries.remove(project).and_then(|entry| entry.loaded);
    entries.insert(
        project.to_path_buf(),
        Entry {
            url: url.into(),
            ticket,
            loaded,
            error: None,
            requested: Instant::now(),
            pending: true,
        },
    );
    ACTIVE.fetch_add(1, Ordering::AcqRel);
    drop(entries);
    let directory = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("rustphp/composer-schemas");
    let failed_project = project.to_path_buf();
    let project = project.to_path_buf();
    let url = url.to_string();
    let spawned = std::thread::Builder::new()
        .name("composer-schema".into())
        .spawn(move || {
            worker(&project, &url, ticket, &directory, fetch);
            ACTIVE.fetch_sub(1, Ordering::AcqRel);
        });
    if spawned.is_err() {
        ACTIVE.fetch_sub(1, Ordering::AcqRel);
        if let Ok(mut entries) = state().lock() {
            if let Some(entry) = entries.get_mut(failed_project.as_path()) {
                entry.pending = false;
            }
        }
    }
}

pub(super) fn cached(
    project: &Path,
    url: &str,
    trusted: bool,
) -> Result<Arc<LoadedSchema>, String> {
    if !trusted {
        invalidate_project(project);
        return Err(
            "Trust the project to use its remote JSON schema; using bundled Composer schema".into(),
        );
    }
    if !valid_url(url) {
        return Err("Remote JSON schema URL must use HTTP(S) without credentials or fragments; using bundled Composer schema".into());
    }
    let entries = state()
        .lock()
        .map_err(|_| "Remote JSON schema cache is busy; using bundled Composer schema")?;
    let entry = entries
        .get(project)
        .filter(|entry| entry.url == url)
        .ok_or("Remote JSON schema is unavailable offline; using bundled Composer schema")?;
    entry.loaded.clone().ok_or_else(|| {
        entry.error.clone().unwrap_or_else(|| {
            "Remote JSON schema is loading; using bundled Composer schema".into()
        })
    })
}

/// A stale but valid cached schema may remain usable while offline. Surface the
/// refresh failure separately instead of silently hiding unsupported resources.
pub(super) fn warning(project: &Path, url: &str) -> Option<String> {
    state()
        .try_lock()
        .ok()?
        .get(project)
        .filter(|entry| entry.url == url && entry.loaded.is_some())?
        .error
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::editing::{
        complete_with_local_schema, validate_with_local_schema, NoPackages,
    };

    fn admit(project: &Path, url: &str) -> u64 {
        let ticket = NEXT.fetch_add(1, Ordering::AcqRel);
        state().lock().unwrap().insert(
            project.to_path_buf(),
            Entry {
                url: url.into(),
                ticket,
                loaded: None,
                error: None,
                requested: Instant::now(),
                pending: true,
            },
        );
        ticket
    }

    fn schema(kind: &str, description: &str) -> Vec<u8> {
        serde_json::json!({"type":"object","properties":{
            "$schema":{"type":"string"},
            "remote-option":{"type":kind,"description":description}
        }})
        .to_string()
        .into_bytes()
    }

    #[test]
    fn fake_fetch_populates_compiled_completion_and_diagnostics_then_refreshes_content() {
        let project = tempfile::tempdir().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let url = "https://schema.example.invalid/composer.json";
        let ticket = admit(project.path(), url);
        worker(project.path(), url, ticket, directory.path(), |requested| {
            assert_eq!(requested, url);
            Ok(schema("string", "before"))
        });
        let source = format!(r#"{{"$schema":"{url}","remote-option":42}}"#);
        assert!(
            validate_with_local_schema(&source, Some(project.path()), true)
                .iter()
                .any(|problem| problem.message.contains("remote-option"))
        );
        let completion = format!(r#"{{"$schema":"{url}","remo"}}"#);
        let offset = completion.rfind("remo").unwrap() + 4;
        assert!(complete_with_local_schema(
            &completion,
            offset,
            Some(project.path()),
            true,
            &NoPackages
        )
        .iter()
        .any(|item| item.label == "remote-option" && item.detail == "before"));
        let revision_before = revision();
        let ticket = admit(project.path(), url);
        worker(project.path(), url, ticket, directory.path(), |_| {
            Ok(schema("integer", "after"))
        });
        assert!(revision() > revision_before);
        assert!(
            !validate_with_local_schema(&source, Some(project.path()), true)
                .iter()
                .any(|problem| problem.message.contains("remote-option"))
        );
        invalidate_project(project.path());
    }

    #[test]
    fn offline_cache_and_bundled_fallback_do_not_compile_or_fetch_on_hot_paths() {
        let project = tempfile::tempdir().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let url = "https://schema.example.invalid/offline.json";
        let path = cache_path(directory.path(), project.path(), url);
        std::fs::write(&path, schema("integer", "cached")).unwrap();
        let ticket = admit(project.path(), url);
        worker(project.path(), url, ticket, directory.path(), |_| {
            Err("offline fixture".into())
        });
        assert!(cached(project.path(), url, true).is_ok());
        assert_eq!(
            warning(project.path(), url).as_deref(),
            Some("offline fixture")
        );
        invalidate_project(project.path());
        let source = format!(r#"{{"$schema":"{url}","config":{{"process-timeout":"wrong"}}}}"#);
        let problems = validate_with_local_schema(&source, Some(project.path()), true);
        assert!(problems
            .iter()
            .any(|problem| problem.message.contains("unavailable offline")));
        assert!(problems
            .iter()
            .any(|problem| problem.message.contains("config.process-timeout")));
    }

    #[test]
    fn trust_or_changed_document_url_revokes_pending_result_and_disk_publication() {
        let project = tempfile::tempdir().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let first = "https://schema.example.invalid/first.json";
        let second = "https://schema.example.invalid/second.json";
        let stale = admit(project.path(), first);
        let current = admit(project.path(), second);
        worker(project.path(), first, stale, directory.path(), |_| {
            panic!("stale document caused network access")
        });
        assert!(cached(project.path(), first, true).is_err());
        assert!(!publish(
            project.path(),
            first,
            stale,
            Some(compile(&schema("string", "stale")).unwrap()),
            None,
            true
        ));
        request_document(
            &format!(r#"{{"$schema":"{second}"}}"#),
            project.path(),
            false,
        );
        assert!(!publish(
            project.path(),
            second,
            current,
            Some(compile(&schema("string", "untrusted")).unwrap()),
            None,
            true
        ));
        assert!(std::fs::read_dir(directory.path())
            .unwrap()
            .next()
            .is_none());
        assert!(cached(project.path(), second, false).is_err());
    }

    /// A one-shot loopback HTTP server: answers `responses` in order, then exits.
    fn loopback(responses: Vec<(u16, Vec<u8>)>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut socket, _) = listener.accept().unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut byte = [0];
                while !request.ends_with(b"\r\n\r\n") {
                    socket.read_exact(&mut byte).unwrap();
                    request.push(byte[0]);
                    assert!(request.len() <= 16384);
                }
                requests.push(String::from_utf8(request).unwrap());
                let reason = if status == 200 { "OK" } else { "Not Found" };
                write!(
                    socket,
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .unwrap();
                socket.write_all(&body).unwrap();
            }
            requests
        });
        (format!("http://{address}"), server)
    }

    #[test]
    fn loopback_http_schema_is_fetched_once_cached_on_disk_and_used_offline() {
        let project = tempfile::tempdir().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (base, server) = loopback(vec![(200, schema("integer", "served"))]);
        let url = format!("{base}/composer-schema.json");
        let ticket = admit(project.path(), &url);
        worker(project.path(), &url, ticket, directory.path(), fetch);
        let requests = server.join().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].starts_with("GET /composer-schema.json HTTP/1.1"));
        assert!(cached(project.path(), &url, true).is_ok());
        assert_eq!(warning(project.path(), &url), None);
        let path = cache_path(directory.path(), project.path(), &url);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            schema("integer", "served"),
            "successful fetch is cached on disk"
        );
        let source = format!(r#"{{"$schema":"{url}","remote-option":"text"}}"#);
        assert!(
            validate_with_local_schema(&source, Some(project.path()), true)
                .iter()
                .any(|problem| problem.message.contains("remote-option")),
            "validation uses the fetched schema"
        );
        // The server is gone: the refresh fails but the disk copy keeps serving.
        let ticket = admit(project.path(), &url);
        worker(project.path(), &url, ticket, directory.path(), fetch);
        assert!(cached(project.path(), &url, true).is_ok());
        assert!(
            warning(project.path(), &url).is_some_and(|message| message.contains("fetch failed"))
        );
        assert!(
            validate_with_local_schema(&source, Some(project.path()), true)
                .iter()
                .any(|problem| problem.message.contains("remote-option")),
            "offline validation keeps the cached schema"
        );
        invalidate_project(project.path());
    }

    #[test]
    fn loopback_http_error_status_and_oversized_bodies_fall_back_to_bundled_schema() {
        let project = tempfile::tempdir().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let (base, server) = loopback(vec![
            (404, b"missing".to_vec()),
            (200, vec![b' '; MAX_BYTES as usize + 1]),
        ]);
        for (name, expected) in [("missing.json", "HTTP 200"), ("huge.json", "256 KiB")] {
            let url = format!("{base}/{name}");
            let ticket = admit(project.path(), &url);
            worker(project.path(), &url, ticket, directory.path(), fetch);
            let error = cached(project.path(), &url, true).err().unwrap();
            assert!(error.contains(expected), "{name}: {error}");
            assert!(
                !cache_path(directory.path(), project.path(), &url).exists(),
                "{name}: failures are never cached"
            );
            // Bundled Composer schema still validates the document.
            let source = format!(r#"{{"$schema":"{url}","config":{{"process-timeout":"wrong"}}}}"#);
            let problems = validate_with_local_schema(&source, Some(project.path()), true);
            assert!(problems
                .iter()
                .any(|problem| problem.message.contains("config.process-timeout")));
            invalidate_project(project.path());
        }
        assert_eq!(server.join().unwrap().len(), 2);
    }

    #[test]
    fn external_refs_are_explicitly_unsupported_and_never_retrieved() {
        for reference in [
            "https://example.invalid/other.json",
            "other.json",
            "file:///etc/passwd",
        ] {
            let bytes = serde_json::json!({"properties":{"field":{"$ref":reference}}}).to_string();
            assert!(compile(bytes.as_bytes())
                .err()
                .unwrap()
                .contains("External $ref"));
        }
        assert!(compile(br##"{"definitions":{"value":{"type":"string"}},"properties":{"field":{"$ref":"#/definitions/value"}}}"##).is_ok());
        assert!(!valid_url("file:///schema.json"));
        assert!(!valid_url("https://schema.example.invalid/schema#fragment"));
        assert!(compile(&vec![b' '; MAX_BYTES as usize + 1]).is_err());
    }
}
