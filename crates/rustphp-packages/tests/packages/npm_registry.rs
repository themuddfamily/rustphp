//! npm registry version lookups (`package.json` version completion).
//!
//! The local-server tests run offline. The real-registry acceptance test is
//! opt-in: `RUSTPHP_NPM_REGISTRY_ACCEPTANCE=1 cargo test -p rustphp-packages
//! --test packages -- --ignored npm_registry::`.
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use rustphp_packages::npm;

/// Serves `responses` (status, body) to successive requests on 127.0.0.1 and
/// reports each request's path and `Accept` header.
fn serve(responses: Vec<(u16, String)>) -> (String, mpsc::Receiver<(String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for (status, body) in responses {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let mut accept = String::new();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':') {
                    if name.eq_ignore_ascii_case("accept") {
                        accept = value.trim().to_string();
                    }
                }
            }
            tx.send((path, accept)).unwrap();
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    (address, rx)
}

const PACKUMENT: &str = r#"{"name":"@acme/ui","dist-tags":{"latest":"2.1.0","next":"3.0.0-rc.10"},
"versions":{"1.9.0":{},"2.0.0":{},"2.1.0":{},"3.0.0-rc.2":{},"3.0.0-rc.10":{}}}"#;

#[test]
fn custom_registry_serves_scoped_packument_404_and_errors() {
    let (address, requests) = serve(vec![
        (200, PACKUMENT.into()),
        (404, r#"{"error":"Not found"}"#.into()),
        (500, "boom".into()),
        (200, "<html>proxy login</html>".into()),
    ]);
    // A registry URL with a path and a trailing slash (e.g. a Verdaccio or
    // Artifactory repository).
    let registry = format!("{address}/npm/");
    let packument = npm::registry_packument(&registry, "@acme/ui")
        .unwrap()
        .unwrap();
    let (path, accept) = requests.recv().unwrap();
    assert_eq!(path, "/npm/@acme%2fui");
    assert_eq!(accept, "application/vnd.npm.install-v1+json");
    assert_eq!(
        packument.versions,
        ["3.0.0-rc.10", "3.0.0-rc.2", "2.1.0", "2.0.0", "1.9.0"]
    );
    assert_eq!(packument.dist_tags["latest"], "2.1.0");
    assert_eq!(packument.dist_tags["next"], "3.0.0-rc.10");
    assert_eq!(
        &npm::version_proposals(&packument.versions, "")[..2],
        ["^2.1.0", "~2.1.0"]
    );

    // 404: no such package (not an error).
    assert_eq!(npm::registry_packument(&registry, "missing").unwrap(), None);
    assert_eq!(requests.recv().unwrap().0, "/npm/missing");

    let error = npm::registry_versions(&registry, "left-pad").unwrap_err();
    assert!(error.to_string().contains("HTTP 500"), "{error}");
    let error = npm::registry_versions(&registry, "left-pad").unwrap_err();
    assert!(error.to_string().contains("not JSON"), "{error}");
}

#[test]
fn unreachable_registry_reports_a_transport_error() {
    // Bind then drop: nothing listens on the port.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let error = npm::registry_versions(&format!("http://127.0.0.1:{port}"), "left-pad")
        .unwrap_err()
        .to_string();
    assert!(error.contains("cannot reach the npm registry"), "{error}");
}

fn assert_newest_first(versions: &[String]) {
    for pair in versions.windows(2) {
        assert_eq!(
            npm::compare_versions(&pair[0], &pair[1]),
            std::cmp::Ordering::Greater,
            "{} before {}",
            pair[0],
            pair[1]
        );
    }
}

/// Real registry.npmjs.org: unscoped and scoped packages, dist-tags, ordering,
/// 404 and the default registry given as an explicit URL.
#[test]
#[ignore = "requires RUSTPHP_NPM_REGISTRY_ACCEPTANCE=1 and network access to registry.npmjs.org"]
fn real_npm_registry_versions() {
    assert_eq!(
        std::env::var("RUSTPHP_NPM_REGISTRY_ACCEPTANCE").as_deref(),
        Ok("1")
    );
    // left-pad: unpublished-then-restored, frozen at 1.3.0 since 2018.
    let left_pad = npm::registry_packument("", "left-pad").unwrap().unwrap();
    assert_eq!(left_pad.dist_tags["latest"], "1.3.0");
    assert_eq!(left_pad.versions[0], "1.3.0");
    for v in ["0.0.0", "1.0.0", "1.1.3", "1.2.0", "1.3.0"] {
        assert!(left_pad.versions.iter().any(|x| x == v), "left-pad {v}");
    }
    assert_newest_first(&left_pad.versions);
    assert_eq!(left_pad.versions.len(), 15);
    assert_eq!(
        &npm::version_proposals(&left_pad.versions, "")[..2],
        ["^1.3.0", "~1.3.0"]
    );
    assert_eq!(
        npm::version_proposals(&left_pad.versions, "^1.2"),
        ["1.2.0"]
    );
    assert_eq!(
        npm::version_proposals(&left_pad.versions, "1.1."),
        ["1.1.3", "1.1.2", "1.1.1", "1.1.0"]
    );

    // Scoped: @vue/reactivity has hundreds of releases and pre-releases.
    let vue = npm::registry_packument("", "@vue/reactivity")
        .unwrap()
        .unwrap();
    assert!(vue.versions.len() > 200, "{}", vue.versions.len());
    assert_newest_first(&vue.versions);
    let latest = &vue.dist_tags["latest"];
    assert!(latest.starts_with("3."), "{latest}");
    // The proposals' `^latest` is the registry's latest dist-tag.
    assert_eq!(
        &npm::version_proposals(&vue.versions, "")[..2],
        [format!("^{latest}"), format!("~{latest}")]
    );
    // Every dist-tag points at a listed version.
    for (tag, version) in &vue.dist_tags {
        assert!(vue.versions.contains(version), "{tag} -> {version}");
    }
    // Numeric pre-release identifiers sort numerically (3.0.0-rc.13 > rc.2).
    let position = |v: &str| vue.versions.iter().position(|x| x == v).unwrap();
    assert!(position("3.0.0-rc.13") < position("3.0.0-rc.2"));
    assert!(position("3.0.0") < position("3.0.0-rc.13"));
    assert!(position("3.0.0-rc.1") < position("3.0.0-beta.24"));

    // Nonexistent package: the registry's 404 means no versions.
    let missing = "rustphp-acceptance-no-such-package-7f3c9a";
    assert_eq!(npm::registry_packument("", missing).unwrap(), None);
    assert!(npm::registry_versions("", missing).unwrap().is_empty());
    let scoped_missing = "@rustphp-acceptance-no-such-scope/nothing";
    assert_eq!(npm::registry_packument("", scoped_missing).unwrap(), None);

    // The default registry given explicitly (trailing slash) matches.
    let explicit = npm::registry_versions("https://registry.npmjs.org/", "left-pad").unwrap();
    assert_eq!(explicit, left_pad.versions);
}
