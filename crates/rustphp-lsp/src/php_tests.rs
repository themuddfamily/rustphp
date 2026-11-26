//! A scripted LSP client against `rustphp lsp` on a PHP project: the
//! native PHP engine answers diagnostics, completion, hover, signature
//! help, definition, references, rename, formatting and document symbols.

use std::time::{Duration, Instant};

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use serde_json::{json, Value};

use crate::{run, ServerOptions};

const TIMEOUT: Duration = Duration::from_secs(60);

struct PhpClient {
    conn: Connection,
    server: Option<std::thread::JoinHandle<anyhow::Result<()>>>,
    next: i32,
    notes: Vec<Notification>,
    dir: tempfile::TempDir,
    capabilities: Value,
}

/// Shuts the server down and joins it (and, through it, its background work)
/// before the temporary project with the index cache is removed; otherwise a
/// late cache write recreates the deleted directory and leaks it.
impl Drop for PhpClient {
    fn drop(&mut self) {
        let Some(server) = self.server.take() else {
            return;
        };
        let _ = self
            .conn
            .sender
            .send(lsp_server::Message::Request(lsp_server::Request {
                id: lsp_server::RequestId::from(i32::MAX),
                method: "shutdown".into(),
                params: serde_json::Value::Null,
            }));
        let _ = self.conn.sender.send(lsp_server::Message::Notification(
            lsp_server::Notification::new("exit".into(), serde_json::Value::Null),
        ));
        let _ = server.join();
    }
}

impl PhpClient {
    fn start(files: &[(&str, &str)]) -> PhpClient {
        Self::start_with_workspace(files, true)
    }

    fn start_with_workspace(files: &[(&str, &str)], workspace: bool) -> PhpClient {
        Self::start_configured(files, workspace, None, None)
    }

    fn start_configured(
        files: &[(&str, &str)],
        workspace: bool,
        settings: Option<rustphp_settings::Settings>,
        capabilities: Option<Value>,
    ) -> PhpClient {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for (rel, text) in files {
            let p = root.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let (server_conn, conn) = Connection::memory();
        let mut settings = settings.unwrap_or_default();
        settings.code_style.php = rustphp_settings::php_style::PhpStyle::preset("PSR-12").unwrap();
        let options = ServerOptions {
            settings: Some(settings),
            stub_dir: Some(root.join(".cache")),
        };
        let server = std::thread::spawn(move || run(server_conn, options));
        let mut client = PhpClient {
            conn,
            server: Some(server),
            next: 0,
            notes: Vec::new(),
            dir,
            capabilities: Value::Null,
        };
        let root_uri = client.uri("");
        let init = client.request(
            "initialize",
            json!({
                "processId": null,
                "capabilities": capabilities.unwrap_or_else(|| json!({"textDocument": {"completion": {"completionItem": {"snippetSupport": false}}}})),
                "workspaceFolders": if workspace { json!([{"uri": root_uri, "name": "project"}]) } else { Value::Null },
                "initializationOptions": {"interpreter": "none"},
            }),
        );
        assert!(
            init["capabilities"]["completionProvider"]["triggerCharacters"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "$")
        );
        assert_eq!(init["capabilities"]["semanticTokensProvider"]["full"], true);
        assert_eq!(
            init["capabilities"]["semanticTokensProvider"]["range"],
            true
        );
        assert_ne!(init["capabilities"]["inlayHintProvider"], Value::Null);
        client.capabilities = init["capabilities"].clone();
        client.notify("initialized", json!({}));
        client
    }

    fn uri(&self, rel: &str) -> String {
        let path = self.dir.path().canonicalize().unwrap().join(rel);
        crate::paths::uri_from_path(&path)
            .unwrap()
            .as_str()
            .to_string()
    }

    fn notify(&self, method: &str, params: Value) {
        self.conn
            .sender
            .send(Message::Notification(Notification::new(
                method.into(),
                params,
            )))
            .unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next += 1;
        let id = RequestId::from(self.next);
        self.conn
            .sender
            .send(Message::Request(Request {
                id: id.clone(),
                method: method.into(),
                params,
            }))
            .unwrap();
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self
                .conn
                .receiver
                .recv_timeout(left)
                .expect("answered in time")
            {
                Message::Response(r) if r.id == id => {
                    let value = serde_json::to_value(&r).unwrap();
                    assert!(
                        value.get("error").is_none_or(Value::is_null),
                        "{method} failed: {value}"
                    );
                    return value.get("result").cloned().unwrap_or(Value::Null);
                }
                Message::Response(_) => {}
                Message::Notification(n) => self.notes.push(n),
                Message::Request(r) => self
                    .conn
                    .sender
                    .send(Message::Response(Response::new_ok(r.id, ())))
                    .unwrap(),
            }
        }
    }

    fn open(&self, rel: &str) -> String {
        let text = std::fs::read_to_string(self.dir.path().join(rel)).unwrap();
        let uri = self.uri(rel);
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": "php", "version": 1, "text": text}}),
        );
        uri
    }

    /// The latest diagnostics published for `uri` that satisfy `accept`.
    fn diagnostics(&mut self, uri: &str, accept: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            while let Some(i) = self.notes.iter().position(|n| {
                n.method == "textDocument/publishDiagnostics" && n.params["uri"] == uri
            }) {
                let n = self.notes.remove(i);
                let list = n.params["diagnostics"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                if accept(&list) {
                    return list;
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self
                .conn
                .receiver
                .recv_timeout(left)
                .expect("diagnostics in time")
            {
                Message::Notification(n) => self.notes.push(n),
                Message::Request(r) => self
                    .conn
                    .sender
                    .send(Message::Response(Response::new_ok(r.id, ())))
                    .unwrap(),
                Message::Response(_) => {}
            }
        }
    }

    fn shutdown(mut self) {
        self.request("shutdown", Value::Null);
        self.notify("exit", Value::Null);
        let result = self.server.take().unwrap().join().unwrap();
        assert!(result.is_ok(), "{result:?}");
    }
}

fn position(text: &str, needle: &str, delta: usize) -> Value {
    let offset = text.find(needle).unwrap_or_else(|| panic!("{needle}")) + delta;
    let line = text[..offset].matches('\n').count();
    let col = offset - text[..offset].rfind('\n').map_or(0, |i| i + 1);
    json!({"line": line, "character": col})
}

const USER: &str = "<?php\n\nnamespace App\\Models;\n\nclass User\n{\n    /** The display name. */\n    public function displayName(string $prefix): string\n    {\n        return $prefix;\n    }\n}\n";
const SERVICE: &str = "<?php\n\nnamespace App;\n\nuse App\\Models\\User;\n\nclass Service\n{\n    public function greet(User $user): string\n    {\n        new Missing();\n        return $user->displayName('Hi ');\n    }\n}\n";

/// Runs with both the PHP-only default and `--features python`: the shared
/// PHP engine must survive a ranged edit and publish diagnostics for the new version.
#[test]
fn php_incremental_edit_preserves_native_diagnostics_in_both_modes() {
    let mut client = PhpClient::start(&[("main.php", "<?php\nclass Example {}\n")]);
    let uri = client.open("main.php");
    let updated = "<?php\nclass Example {\n";
    client.notify("textDocument/didChange", json!({
        "textDocument": {"uri": uri, "version": 2},
        "contentChanges": [{"range": {"start": {"line": 1, "character": 15}, "end": {"line": 1, "character": 16}}, "text": "{\n"}]
    }));
    // A full replacement following an incremental edit must use the latest buffer.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": {"uri": uri, "version": 3},
            "contentChanges": [{"text": updated}]
        }),
    );
    let diagnostics = client.diagnostics(&uri, |items| !items.is_empty());
    assert!(
        diagnostics.iter().any(|item| item["message"].is_string()),
        "{diagnostics:?}"
    );
    client.shutdown();
}

/// In both feature modes PHP requests stay on the native server; the Python
/// formatter's organize-imports action must never run on a PHP document.
#[test]
fn php_code_actions_do_not_invoke_python_import_optimizer_in_either_mode() {
    let mut client =
        PhpClient::start(&[("main.php", "<?php\nuse Missing\\Thing;\nclass Example {}\n")]);
    let uri = client.open("main.php");
    let actions = client.request(
        "textDocument/codeAction",
        json!({
            "textDocument": {"uri": uri},
            "range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 0}},
            "context": {"diagnostics": [], "only": ["source.organizeImports"]}
        }),
    );
    let action = actions
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["kind"] == "source.organizeImports")
        .expect("native PHP organize imports");
    let edits = &action["edit"]["changes"][&uri];
    assert!(!edits[0]["newText"].as_str().unwrap().contains("Missing"));
    let formatting = client.request(
        "textDocument/formatting",
        json!({
            "textDocument": {"uri": uri},
            "options": {"tabSize": 4, "insertSpaces": true}
        }),
    );
    assert!(
        formatting.is_array(),
        "PHP formatting remains available: {formatting}"
    );
    client.shutdown();
}

#[test]
fn php_documents_are_served_by_the_native_engine() {
    let mut c = PhpClient::start(&[
        (
            "composer.json",
            r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
        ),
        ("src/Models/User.php", USER),
        ("src/Service.php", SERVICE),
    ]);
    let service = c.open("src/Service.php");
    // Diagnostics: the undefined class, once the index knows the project.
    let diags = c.diagnostics(&service, |d| {
        d.iter()
            .any(|x| x["message"].as_str().unwrap_or("").contains("Missing"))
            && d.iter()
                .all(|x| !x["message"].as_str().unwrap_or("").contains("User"))
    });
    assert!(
        diags
            .iter()
            .any(|d| d["code"] == "PhpUndefinedClassInspection"),
        "{diags:?}"
    );
    let td = json!({"uri": service});
    // Definition across files.
    let def = c.request(
        "textDocument/definition",
        json!({"textDocument": td, "position": position(SERVICE, "displayName", 2)}),
    );
    assert!(
        def[0]["uri"]
            .as_str()
            .unwrap()
            .ends_with("src/Models/User.php"),
        "{def}"
    );
    // Hover shows the documentation.
    let hover = c.request(
        "textDocument/hover",
        json!({"textDocument": td, "position": position(SERVICE, "displayName", 2)}),
    );
    assert!(
        hover["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("display name"),
        "{hover}"
    );
    // Completion after `$user->`.
    let completion = c.request(
        "textDocument/completion",
        json!({"textDocument": td, "position": position(SERVICE, "displayName", 0)}),
    );
    let labels: Vec<&str> = completion["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["label"].as_str())
        .collect();
    assert!(labels.contains(&"displayName"), "{labels:?}");
    // Signature help inside the call.
    let help = c.request(
        "textDocument/signatureHelp",
        json!({"textDocument": td, "position": position(SERVICE, "'Hi ')", 1)}),
    );
    assert!(
        help["signatures"][0]["label"]
            .as_str()
            .unwrap()
            .contains("$prefix"),
        "{help}"
    );
    // References and rename span both files.
    let refs = c.request("textDocument/references", json!({"textDocument": td, "position": position(SERVICE, "displayName", 2), "context": {"includeDeclaration": true}}));
    assert_eq!(refs.as_array().unwrap().len(), 2, "{refs}");
    let edit = c.request("textDocument/rename", json!({"textDocument": td, "position": position(SERVICE, "displayName", 2), "newName": "fullName"}));
    let changes = edit["documentChanges"].as_array().unwrap();
    assert_eq!(changes.len(), 2, "{edit}");
    // Formatting with the PSR-12 style.
    let user_uri = c.uri("src/Models/User.php");
    c.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": user_uri, "languageId": "php", "version": 1, "text": "<?php\nclass  A{\nfunction f(){return 1;}\n}\n"}}),
    );
    let formatting = c.request(
        "textDocument/formatting",
        json!({"textDocument": {"uri": user_uri}, "options": {"tabSize": 4, "insertSpaces": true}}),
    );
    assert!(!formatting.as_array().unwrap().is_empty());
    // Document symbols.
    let symbols = c.request("textDocument/documentSymbol", json!({"textDocument": td}));
    assert_eq!(symbols[0]["name"], "Service");
    assert_eq!(symbols[0]["children"][0]["name"], "greet");
    c.shutdown();
}

#[test]
fn php_workspace_symbols_follow_unsaved_declarations_and_members() {
    let mut client = PhpClient::start(&[(
        "main.php",
        "<?php\nclass First { public function member() {} }\n",
    )]);
    let uri = client.open("main.php");
    let symbols = client.request("workspace/symbol", json!({"query": "member"}));
    assert!(
        symbols
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "member"
                && s["containerName"] == "First"
                && s["location"]["uri"] == uri),
        "{symbols}"
    );
    client.notify("textDocument/didChange", json!({"textDocument": {"uri": uri, "version": 2}, "contentChanges": [{"text": "<?php\nclass Replacement {}\n"}]}));
    let symbols = client.request("workspace/symbol", json!({"query": "Replacement"}));
    assert!(
        symbols
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "Replacement"),
        "{symbols}"
    );
    let old = client.request("workspace/symbol", json!({"query": "First"}));
    assert!(old.as_array().unwrap().is_empty(), "{old}");
}

#[test]
fn php_quick_fix_uses_native_inspection_ranges_and_filters_kinds() {
    let mut client = PhpClient::start(&[("main.php", "<?php\n$value = (int) 42;\n")]);
    let uri = client.open("main.php");
    let params = json!({"textDocument": {"uri": uri}, "range": {"start": {"line": 1, "character": 10}, "end": {"line": 1, "character": 10}}, "context": {"diagnostics": [], "only": ["quickfix"]}});
    let actions = client.request("textDocument/codeAction", params.clone());
    let fix = actions
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Remove the cast")
        .expect("native redundant cast fix");
    assert_eq!(fix["kind"], "quickfix");
    assert_eq!(fix["edit"]["changes"][&uri][0]["newText"], "42");
    assert_eq!(fix["diagnostics"][0]["source"], "rustphp");
    assert_eq!(fix["diagnostics"][0]["code"], "PhpRedundantCastInspection");
    assert_eq!(
        fix["diagnostics"][0]["range"],
        json!({"start": {"line": 1, "character": 9}, "end": {"line": 1, "character": 14}})
    );
    assert_eq!(
        fix["edit"]["changes"][&uri][0]["range"],
        json!({"start": {"line": 1, "character": 9}, "end": {"line": 1, "character": 17}})
    );
    let mut params = params;
    params["context"]["only"] = json!(["refactor"]);
    let actions = client.request("textDocument/codeAction", params);
    assert!(actions
        .as_array()
        .unwrap()
        .iter()
        .all(|a| a["kind"] == "refactor.rewrite"));
}

#[test]
fn php_watched_disk_changes_refresh_workspace_symbols() {
    let mut client = PhpClient::start(&[("main.php", "<?php\nclass BeforeRefresh {}\n")]);
    let uri = client.open("main.php");
    // Closing removes the overlay so subsequent requests use the refreshed disk model.
    client.notify(
        "textDocument/didClose",
        json!({"textDocument": {"uri": uri}}),
    );
    std::fs::write(
        client.dir.path().join("main.php"),
        "<?php\nclass AfterRefresh {}\n",
    )
    .unwrap();
    client.notify(
        "workspace/didChangeWatchedFiles",
        json!({"changes": [{"uri": uri, "type": 2}]}),
    );
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let symbols = client.request("workspace/symbol", json!({"query": "AfterRefresh"}));
        if symbols
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "AfterRefresh")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "disk symbol index did not refresh: {symbols}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let old = client.request("workspace/symbol", json!({"query": "BeforeRefresh"}));
    assert!(old.as_array().unwrap().is_empty(), "stale overlay: {old}");
}

/// Exercise the standalone server's own watcher, without client file events.
#[cfg(not(feature = "python"))]
#[test]
fn php_workspace_replacement_rebinds_watcher_and_discards_old_project() {
    let mut client = PhpClient::start(&[
        ("main.php", "<?php\nclass PreviousProject {}\n"),
        (
            "next/composer.json",
            "{\"autoload\":{\"psr-4\":{\"Next\\\\\":\"src/\"}}}",
        ),
        (
            "next/src/main.php",
            "<?php\nnamespace Next; class CurrentProject {}\n",
        ),
    ]);
    let old_uri = client.uri("");
    let next_uri = client.uri("next");
    client.notify("workspace/didChangeWorkspaceFolders", json!({"event": {"removed": [{"uri": old_uri, "name": "project"}], "added": [{"uri": next_uri, "name": "next"}]}}));
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let symbols = client.request("workspace/symbol", json!({"query": "CurrentProject"}));
        if symbols
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "CurrentProject")
        {
            break;
        }
        assert!(Instant::now() < deadline, "new project index did not load");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        client.request("workspace/symbol", json!({"query": "PreviousProject"})),
        json!([])
    );
    std::fs::write(
        client.dir.path().join("next/src/created.php"),
        "<?php\nclass WatchedInNewProject {}\n",
    )
    .unwrap();
    loop {
        let symbols = client.request("workspace/symbol", json!({"query": "WatchedInNewProject"}));
        if symbols
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["name"] == "WatchedInNewProject")
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "watcher was not rebound to the new root"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // A Composer-triggered reload must continue to use the selected root.
    std::fs::write(
        client.dir.path().join("next/composer.lock"),
        "{\"packages\":[]}",
    )
    .unwrap();
    client.notify("workspace/didChangeWatchedFiles", json!({"changes": [{"uri": client.uri("next/composer.lock"), "type": 1}, {"uri": client.uri("next/composer.json"), "type": 2}]}));
    client.notify(
        "workspace/didChangeWorkspaceFolders",
        json!({"event": {"removed": [{"uri": next_uri, "name": "next"}], "added": []}}),
    );
    // Even a queued Composer rebuild must not reinstall the removed project.
    for _ in 0..3 {
        assert_eq!(
            client.request("workspace/symbol", json!({"query": "Project"})),
            json!([])
        );
    }
}

#[cfg(not(feature = "python"))]
#[test]
fn php_single_file_root_discovery_attaches_filesystem_watcher() {
    let mut client =
        PhpClient::start_with_workspace(&[("main.php", "<?php\nclass SingleFile {}\n")], false);
    client.open("main.php");
    // Wait for an indexed sibling, so creating the next file cannot be covered
    // accidentally by the initial root-discovery scan.
    std::fs::write(
        client.dir.path().join("first.php"),
        "<?php\nclass FirstSibling {}\n",
    )
    .unwrap();
    let deadline = Instant::now() + TIMEOUT;
    for name in ["FirstSibling", "SecondSibling"] {
        if name == "SecondSibling" {
            std::fs::write(
                client.dir.path().join("second.php"),
                "<?php\nclass SecondSibling {}\n",
            )
            .unwrap();
        }
        loop {
            let symbols = client.request("workspace/symbol", json!({"query": name}));
            if symbols
                .as_array()
                .unwrap()
                .iter()
                .any(|s| s["name"] == name)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "single-file root watcher failed to index {name}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn decoded_php_tokens(tokens: &Value) -> Vec<(u32, u32, u32, u32, u32)> {
    let mut line = 0;
    let mut start = 0;
    tokens["data"]
        .as_array()
        .unwrap()
        .as_chunks::<5>()
        .0
        .iter()
        .map(|token| {
            let delta = token[0].as_u64().unwrap() as u32;
            line += delta;
            start = if delta == 0 {
                start + token[1].as_u64().unwrap() as u32
            } else {
                token[1].as_u64().unwrap() as u32
            };
            (
                line,
                start,
                token[2].as_u64().unwrap() as u32,
                token[3].as_u64().unwrap() as u32,
                token[4].as_u64().unwrap() as u32,
            )
        })
        .collect()
}

#[test]
fn php_semantic_tokens_encode_utf16_ranges_and_split_multiline_comments() {
    let text =
        "<?php\r\n/** Doc\r\n * comment */\r\nclass Demo {}\r\n$emoji = '😀'; $result = 42;\r\n";
    let mut client = PhpClient::start(&[("main.php", text)]);
    let uri = client.open("main.php");
    let response = client.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": uri}}),
    );
    let tokens = decoded_php_tokens(&response);
    let legend = client.capabilities["semanticTokensProvider"]["legend"]["tokenTypes"]
        .as_array()
        .unwrap();
    let comment = legend.iter().position(|t| t == "comment").unwrap() as u32;
    let class = legend.iter().position(|t| t == "class").unwrap() as u32;
    assert!(
        tokens
            .iter()
            .any(|t| t.0 == 3 && t.1 == 6 && t.2 == 4 && t.3 == class),
        "{tokens:?}"
    );
    assert!(tokens.iter().any(|t| t.0 == 1 && t.3 == comment));
    assert!(tokens.iter().any(|t| t.0 == 2 && t.3 == comment));
    for token in &tokens {
        let length = text
            .lines()
            .nth(token.0 as usize)
            .unwrap()
            .encode_utf16()
            .count() as u32;
        assert!(
            token.2 > 0 && token.1 + token.2 <= length,
            "multiline token: {token:?}"
        );
    }
    for pair in tokens.windows(2) {
        assert!(
            pair[0].0 < pair[1].0 || pair[0].1 + pair[0].2 <= pair[1].1,
            "overlapping tokens: {pair:?}"
        );
    }
    let line = text.lines().nth(4).unwrap();
    let start = line[..line.find("$result").unwrap()].encode_utf16().count();
    let response = client.request("textDocument/semanticTokens/range", json!({"textDocument": {"uri": uri}, "range": {"start": {"line": 4, "character": start}, "end": {"line": 4, "character": start + 7}}}));
    let ranged = decoded_php_tokens(&response);
    assert_eq!(ranged.len(), 1, "{ranged:?}");
    assert_eq!(
        (ranged[0].0, ranged[0].1, ranged[0].2),
        (4, start as u32, 7)
    );
}

#[test]
fn php_inlay_hints_use_native_signatures_utf16_positions_and_requested_range() {
    let text = "<?php\nfunction greet(string $name): string { return $name; }\n$emoji = '😀'; $result = greet('Ada');\n";
    let mut client = PhpClient::start(&[("main.php", text)]);
    let uri = client.open("main.php");
    let line = text.lines().nth(2).unwrap();
    let argument = line[..line.find("'Ada'").unwrap()].encode_utf16().count();
    let hints = client.request("textDocument/inlayHint", json!({"textDocument": {"uri": uri}, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 3, "character": 0}}}));
    assert!(
        hints
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["label"] == "name:"
                && h["kind"] == 2
                && h["position"] == json!({"line": 2, "character": argument})),
        "{hints}"
    );
    assert!(
        hints
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["label"] == ": string" && h["kind"] == 1),
        "{hints}"
    );
    let ranged = client.request("textDocument/inlayHint", json!({"textDocument": {"uri": uri}, "range": {"start": {"line": 2, "character": argument}, "end": {"line": 2, "character": argument + 1}}}));
    assert_eq!(ranged.as_array().unwrap().len(), 1, "{ranged}");
    assert_eq!(ranged[0]["label"], "name:");
}

#[test]
fn php_presentation_respects_client_tokens_and_disabled_hints() {
    let mut settings = rustphp_settings::Settings::default();
    settings.editor.show_inlay_hints = false;
    let client_caps = json!({"textDocument": {"semanticTokens": {"requests": {"full": true, "range": true}, "tokenTypes": ["keyword", "function"], "tokenModifiers": [], "formats": ["relative"]}}});
    let mut client = PhpClient::start_configured(
        &[(
            "main.php",
            "<?php\nfunction greet(string $name): string { return $name; }\ngreet('Ada');\n",
        )],
        true,
        Some(settings),
        Some(client_caps),
    );
    let uri = client.open("main.php");
    let response = client.request(
        "textDocument/semanticTokens/full",
        json!({"textDocument": {"uri": uri}}),
    );
    let tokens = decoded_php_tokens(&response);
    assert!(!tokens.is_empty());
    assert!(tokens.iter().any(|t| t.3 == 2), "{tokens:?}");
    assert!(
        tokens.iter().all(|t| (t.3 == 8 || t.3 == 2) && t.4 == 0),
        "{tokens:?}"
    );
    let hints = client.request("textDocument/inlayHint", json!({"textDocument": {"uri": uri}, "range": {"start": {"line": 0, "character": 0}, "end": {"line": 4, "character": 0}}}));
    assert_eq!(hints, json!([]));
}

fn php_intention_params(uri: &str, text: &str, marker: &str) -> Value {
    let index = crate::line_index::LineIndex::new(text.to_string());
    let position = index.position(
        rustphp_core::TextSize::from((text.find(marker).unwrap() + 1) as u32),
        crate::line_index::Encoding::Utf16,
    );
    json!({"textDocument": {"uri": uri}, "range": {"start": position, "end": position}, "context": {"diagnostics": [], "only": ["refactor"]}})
}

/// A client for intention tests, returned once the server's project index is
/// loaded. Intentions that edit other files need the indexed project files
/// and declarations; the index loads in the background (scanning the project
/// and the bundled stubs), so under load an early request would see an empty
/// project. A sentinel declaration shows that the load has finished.
fn php_intention_client(
    files: &[(&str, &str)],
    document_changes: bool,
    operations: &[&str],
) -> PhpClient {
    // Outside the folders that decide whether the root is a PHP project.
    let sentinel = (
        "index-ready/IndexReadySentinel.php",
        "<?php\nclass IndexReadySentinel {}\n",
    );
    let mut all = files.to_vec();
    all.push(sentinel);
    let mut client = PhpClient::start_configured(
        &all,
        true,
        None,
        Some(
            json!({"workspace": {"workspaceEdit": {"documentChanges": document_changes, "resourceOperations": operations}}}),
        ),
    );
    // The Python-enabled server indexes only a root that looks like a PHP
    // project (the PHP-only server indexes every root): otherwise nothing to wait for.
    #[cfg(feature = "python")]
    if !crate::php::PhpState::is_php_project(&client.dir.path().canonicalize().unwrap()) {
        return client;
    }
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let symbols = client.request("workspace/symbol", json!({"query": "IndexReadySentinel"}));
        if symbols.as_array().is_some_and(|found| !found.is_empty()) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the PHP project index never loaded"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    client
}

#[test]
fn php_create_intentions_require_resource_capabilities_and_include_initial_content() {
    let text = "<?php\nnamespace App;\nnew Missing();\n";
    let composer = r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#;
    for (document_changes, operations, supported) in [
        (false, vec!["create"], false),
        (true, vec![], false),
        (true, vec!["create"], true),
    ] {
        let mut client = php_intention_client(
            &[("composer.json", composer), ("src/main.php", text)],
            document_changes,
            &operations,
        );
        let uri = client.open("src/main.php");
        let params = php_intention_params(&uri, text, "Missing");
        let actions = client.request("textDocument/codeAction", params.clone());
        let create = actions.as_array().unwrap().iter().find(|a| {
            a["title"]
                .as_str()
                .unwrap()
                .starts_with("Create class 'Missing'")
        });
        assert_eq!(create.is_some(), supported, "{actions}");
        if let Some(create) = create {
            assert_eq!(create["kind"], "refactor.rewrite");
            let changes = create["edit"]["documentChanges"].as_array().unwrap();
            assert_eq!(changes[0]["kind"], "create");
            assert_eq!(changes[0]["uri"], client.uri("src/Missing.php"));
            assert_eq!(changes[0]["options"]["overwrite"], false);
            assert_eq!(changes[1]["textDocument"]["uri"], changes[0]["uri"]);
            let content = changes[1]["edits"][0]["newText"].as_str().unwrap();
            assert!(
                content.contains("namespace App;") && content.contains("class Missing"),
                "{content}"
            );
            assert!(
                !client.dir.path().join("src/Missing.php").exists(),
                "request must only propose creation"
            );
        }
        let mut filtered = params;
        filtered["context"]["only"] = json!(["quickfix"]);
        assert!(client
            .request("textDocument/codeAction", filtered)
            .as_array()
            .unwrap()
            .iter()
            .all(|a| !a["title"].as_str().unwrap().starts_with("Create class")));
    }
}

fn apply_php_action_edits(text: &str, edits: &Value) -> String {
    let index = crate::line_index::LineIndex::new(text.to_string());
    let mut edits = edits
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            let range = index.text_range(
                serde_json::from_value(e["range"].clone()).unwrap(),
                crate::line_index::Encoding::Utf16,
            );
            (range, e["newText"].as_str().unwrap().to_string())
        })
        .collect::<Vec<_>>();
    edits.sort_by_key(|(r, _)| std::cmp::Reverse(r.start()));
    let mut result = text.to_string();
    for (range, replacement) in edits {
        result.replace_range(
            usize::from(range.start())..usize::from(range.end()),
            &replacement,
        );
    }
    result
}

#[test]
fn php_cross_file_intentions_use_unsaved_target_and_versioned_edits() {
    let source = "<?php\nfunction use_target(Target $target) { $target->missing('Ada'); }\n";
    let target = "<?php\nclass Target {}\n";
    let unsaved = "<?php\n// 😀 unsaved\nclass Target {\n    public string $marker;\n}\n";
    for versioned in [false, true] {
        let mut client = php_intention_client(
            &[("main.php", source), ("Target.php", target)],
            versioned,
            &[],
        );
        let uri = client.open("main.php");
        let target_uri = client.open("Target.php");
        client.notify("textDocument/didChange", json!({"textDocument": {"uri": target_uri, "version": 7}, "contentChanges": [{"text": unsaved}]}));
        let actions = client.request(
            "textDocument/codeAction",
            php_intention_params(&uri, source, "missing"),
        );
        let action = actions
            .as_array()
            .unwrap()
            .iter()
            .find(|a| {
                a["title"]
                    .as_str()
                    .unwrap()
                    .starts_with("Create method 'missing'")
            })
            .expect("cross-file native method intention");
        let edits = if versioned {
            let changes = action["edit"]["documentChanges"].as_array().unwrap();
            let change = changes
                .iter()
                .find(|c| c["textDocument"]["uri"] == target_uri)
                .unwrap();
            assert_eq!(change["textDocument"]["version"], 7);
            &change["edits"]
        } else {
            &action["edit"]["changes"][&target_uri]
        };
        let applied = apply_php_action_edits(unsaved, edits);
        assert!(
            applied.contains("function missing(")
                && applied.contains("public string $marker;")
                && applied.contains("😀 unsaved"),
            "{applied}"
        );
        assert!(
            rustphp_syntax::php::parse(&applied).errors().is_empty(),
            "{applied}"
        );
        assert_eq!(
            std::fs::read_to_string(client.dir.path().join("Target.php")).unwrap(),
            target
        );
        let outside = client.request(
            "textDocument/codeAction",
            php_intention_params(&uri, source, "function"),
        );
        assert!(
            outside.as_array().unwrap().iter().all(|a| !a["title"]
                .as_str()
                .unwrap()
                .starts_with("Create method 'missing'")),
            "{outside}"
        );
    }
}

#[test]
fn php_create_intentions_refuse_existing_and_unsaved_destinations() {
    let text = "<?php\nnamespace App;\nnew Missing();\n";
    for existing in [true, false] {
        let mut client = php_intention_client(
            &[
                (
                    "composer.json",
                    r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
                ),
                ("src/main.php", text),
            ],
            true,
            &["create"],
        );
        let uri = client.open("src/main.php");
        if existing {
            std::fs::write(
                client.dir.path().join("src/Missing.php"),
                "<?php // owned content",
            )
            .unwrap();
        } else {
            client.notify("textDocument/didOpen", json!({"textDocument": {"uri": client.uri("src/Missing.php"), "languageId": "php", "version": 4, "text": "<?php // unsaved destination"}}));
        }
        let actions = client.request(
            "textDocument/codeAction",
            php_intention_params(&uri, text, "Missing"),
        );
        assert!(
            actions.as_array().unwrap().iter().all(|a| !a["title"]
                .as_str()
                .unwrap()
                .starts_with("Create class 'Missing'")),
            "{actions}"
        );
    }
}

#[cfg(unix)]
#[test]
fn php_intentions_refuse_symlink_and_vendor_targets() {
    let source = "<?php\nnamespace App;\nnew Linked\\Missing();\n";
    let mut client = php_intention_client(
        &[
            (
                "composer.json",
                r#"{"autoload":{"psr-4":{"App\\":"src/"}}}"#,
            ),
            ("src/main.php", source),
            ("external/.keep", ""),
        ],
        true,
        &["create"],
    );
    std::os::unix::fs::symlink(
        client.dir.path().join("external"),
        client.dir.path().join("src/Linked"),
    )
    .unwrap();
    let uri = client.open("src/main.php");
    let actions = client.request(
        "textDocument/codeAction",
        php_intention_params(&uri, source, "Missing"),
    );
    assert!(
        actions.as_array().unwrap().iter().all(|a| !a["title"]
            .as_str()
            .unwrap()
            .starts_with("Create class 'Missing'")),
        "{actions}"
    );
    assert!(!client.dir.path().join("external/Missing.php").exists());
    let vendor_uri = client.uri("vendor/library.php");
    let vendor = "<?php\nmissing_vendor_function();\n";
    client.notify("textDocument/didOpen", json!({"textDocument": {"uri": vendor_uri, "languageId": "php", "version": 1, "text": vendor}}));
    let actions = client.request(
        "textDocument/codeAction",
        php_intention_params(&vendor_uri, vendor, "missing_vendor_function"),
    );
    assert!(actions.as_array().unwrap().is_empty(), "{actions}");
}

#[test]
fn php_local_intentions_use_current_version_and_import_unsaved_declarations() {
    let source = "<?php\nnamespace App;\nnew Helper();\n";
    let mut client = php_intention_client(
        &[("main.php", source), ("Helper.php", "<?php // original")],
        true,
        &[],
    );
    let uri = client.open("main.php");
    let helper_uri = client.open("Helper.php");
    client.notify("textDocument/didChange", json!({"textDocument": {"uri": helper_uri, "version": 4}, "contentChanges": [{"text": "<?php namespace Library; class Helper {}"}]}));
    let current = "<?php\n// 😀 current source\nnamespace App;\nnew Helper();\n";
    client.notify(
        "textDocument/didChange",
        json!({"textDocument": {"uri": uri, "version": 9}, "contentChanges": [{"text": current}]}),
    );
    let actions = client.request(
        "textDocument/codeAction",
        php_intention_params(&uri, current, "Helper"),
    );
    let import = actions
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["title"] == "Import class 'Library\\Helper'")
        .expect("import unsaved native declaration");
    let edit = &import["edit"]["documentChanges"][0];
    assert_eq!(edit["textDocument"]["uri"], uri);
    assert_eq!(edit["textDocument"]["version"], 9);
    let applied = apply_php_action_edits(current, &edit["edits"]);
    assert!(
        applied.contains("use Library\\Helper;") && applied.contains("😀 current source"),
        "{applied}"
    );
    assert!(
        rustphp_syntax::php::parse(&applied).errors().is_empty(),
        "{applied}"
    );
}

#[test]
fn php_intention_settings_disable_native_actions() {
    let source = "<?php\nmissing_function();\n";
    let mut settings = rustphp_settings::Settings::default();
    settings
        .disabled_intentions
        .push("Create function 'missing_function'".to_string());
    let mut client =
        PhpClient::start_configured(&[("main.php", source)], true, Some(settings), None);
    let uri = client.open("main.php");
    let actions = client.request(
        "textDocument/codeAction",
        php_intention_params(&uri, source, "missing_function"),
    );
    assert!(
        actions
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["title"] != "Create function 'missing_function'"),
        "{actions}"
    );
}

#[test]
fn php_cross_file_intentions_reject_declarations_outside_selected_root() {
    let source = "<?php\nfunction use_target(Target $target) { $target->missing(); }\n";
    let mut client = php_intention_client(
        &[
            ("project/main.php", source),
            ("outside/Target.php", "<?php class Target {}"),
        ],
        true,
        &[],
    );
    let old_root = client.uri("");
    let selected = client.uri("project");
    client.notify("workspace/didChangeWorkspaceFolders", json!({"event": {"removed": [{"uri": old_root, "name": "project"}], "added": [{"uri": selected, "name": "selected"}]}}));
    let uri = client.open("project/main.php");
    client.open("outside/Target.php");
    let actions = client.request(
        "textDocument/codeAction",
        php_intention_params(&uri, source, "missing"),
    );
    assert!(
        actions.as_array().unwrap().iter().all(|a| !a["title"]
            .as_str()
            .unwrap()
            .starts_with("Create method 'missing'")),
        "{actions}"
    );
}

#[test]
fn php_unchecked_configuration_updates_diagnostics_and_quickfixes_without_edits() {
    let text = "<?php\nnamespace App;\nclass Base extends \\Exception {}\nclass Child extends Base {}\nfunction run() { throw new Child(); }\n";
    let mut settings = rustphp_settings::Settings::default();
    settings.inspections.php_unchecked_exceptions = vec!["App\\Base".into()];
    let mut client = PhpClient::start_configured(&[("main.php", text)], true, Some(settings), None);
    let uri = client.open("main.php");
    let initial = client.diagnostics(&uri, |d| {
        !d.iter()
            .any(|d| d["code"] == "PhpUnhandledExceptionInspection")
    });
    assert!(!initial
        .iter()
        .any(|d| d["code"] == "PhpUnhandledExceptionInspection"));
    let mut params = php_intention_params(&uri, text, "Child();");
    params["context"]["only"] = json!(["quickfix"]);
    assert!(client
        .request("textDocument/codeAction", params.clone())
        .as_array()
        .unwrap()
        .iter()
        .all(|a| !a["title"].as_str().unwrap().starts_with("Add '@throws")));
    client.notify("workspace/didChangeConfiguration", json!({"settings": {"rustphp": {"settings": {"inspections": {"php_unchecked_exceptions": []}}}}}));
    let changed = client.diagnostics(&uri, |d| {
        d.iter()
            .any(|d| d["code"] == "PhpUnhandledExceptionInspection")
    });
    assert!(changed
        .iter()
        .any(|d| d["code"] == "PhpUnhandledExceptionInspection"));
    let actions = client.request("textDocument/codeAction", params.clone());
    assert!(
        actions
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["title"].as_str().unwrap().contains("@throws Child")),
        "{actions}"
    );
    client.notify("workspace/didChangeConfiguration", json!({"settings": {"rustphp": {"settings": {"inspections": {"php_unchecked_exceptions": ["\\aPP\\bASE"]}}}}}));
    let actions = client.request("textDocument/codeAction", params);
    assert!(
        actions
            .as_array()
            .unwrap()
            .iter()
            .all(|a| !a["title"].as_str().unwrap().starts_with("Add '@throws")),
        "{actions}"
    );
}
