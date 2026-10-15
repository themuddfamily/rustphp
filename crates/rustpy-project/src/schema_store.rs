//! Bounded SchemaStore cache. Rendering only requests work and reads snapshots;
//! HTTPS/Proxy/certificate policy is the shared RustPy network authority.
use std::{
    collections::HashMap,
    io::Read,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
type Cache = HashMap<String, (Instant, String)>;
static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
static ACTIVE: Mutex<bool> = Mutex::new(false);
fn allowed(url: &str) -> bool {
    [
        "https://json.schemastore.org/",
        "https://www.schemastore.org/",
        "https://schemastore.org/",
    ]
    .iter()
    .any(|prefix| url.starts_with(*prefix))
        && !url.contains(['\r', '\n', '@'])
}
pub fn snapshot() -> Vec<(String, String)> {
    let Some(cache) = CACHE.get() else {
        return Vec::new();
    };
    let Ok(cache) = cache.try_lock() else {
        return Vec::new();
    };
    cache
        .iter()
        .filter(|(_, (at, _))| at.elapsed() < Duration::from_secs(3600))
        .map(|(url, (_, source))| (url.clone(), source.clone()))
        .collect()
}
pub fn request(url: &str, trusted: bool) {
    if !trusted || !allowed(url) || url.len() > 2048 {
        return;
    }
    let cache = CACHE.get_or_init(Default::default);
    if cache.try_lock().ok().is_some_and(|cache| {
        cache
            .get(url)
            .is_some_and(|(at, _)| at.elapsed() < Duration::from_secs(3600))
    }) {
        return;
    }
    let Ok(mut active) = ACTIVE.try_lock() else {
        return;
    };
    if *active {
        return;
    }
    *active = true;
    drop(active);
    let url = url.to_string();
    std::thread::spawn(move || {
        struct Release;
        impl Drop for Release {
            fn drop(&mut self) {
                if let Ok(mut active) = ACTIVE.lock() {
                    *active = false;
                }
            }
        }
        let _release = Release;
        let mut source = String::new();
        let response = rustpy_net::agent_builder(&url)
            .timeout(Duration::from_secs(3))
            .redirects(0)
            .build()
            .get(&url)
            .call();
        if let Ok(response) = response {
            let _ = response
                .into_reader()
                .take(2 * 1024 * 1024 + 1)
                .read_to_string(&mut source);
        }
        if source.len() > 2 * 1024 * 1024
            || serde_json::from_str::<serde_json::Value>(&source).is_err()
        {
            source.clear();
        }
        if let Ok(mut cache) = cache.lock() {
            if cache.len() >= 12 {
                cache.clear();
            }
            cache.insert(url, (Instant::now(), source));
        }
    });
}
/// Explicit schema reference wins; standard filenames use their maintained
/// SchemaStore schemas without having to write a $schema key into user data.
pub fn schema_url(source: &str, path: &std::path::Path) -> Option<String> {
    if source.len() > 2 * 1024 * 1024 {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(source) {
        if let Some(url) = value.get("$schema").and_then(|v| v.as_str()) {
            return allowed(url).then(|| url.to_string());
        }
    }
    let name = path.file_name()?.to_str()?;
    let schema = match name {
        "package.json" => "package.json",
        "tsconfig.json" | "jsconfig.json" => "tsconfig.json",
        ".eslintrc.json" => "eslintrc.json",
        ".prettierrc.json" => "prettierrc.json",
        "composer.json" => "composer.json",
        "renovate.json" => "renovate.json",
        _ => return None,
    };
    Some(format!("https://json.schemastore.org/{schema}"))
}
