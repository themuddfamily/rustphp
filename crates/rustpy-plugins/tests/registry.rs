//! Installing, enabling, disabling and uninstalling plugins in a temporary
//! config directory, and aggregating their contributions.

mod common;

use std::fs;

use common::{example_dir, plugins_dir_entries, write_files, write_plugin, write_tool_plugin};
use rustpy_plugins::{pack_bundle, PluginError, PluginRegistry, IDE_VERSION};
use serde_json::json;

const EXAMPLE_ID: &str = "com.example.solarized-theme";

#[test]
fn install_enable_disable_uninstall_round_trip() {
    let config = tempfile::tempdir().unwrap();
    let mut registry = PluginRegistry::load(config.path());
    assert!(registry.plugins().is_empty());
    assert!(registry.contributions().is_empty());
    assert!(registry.errors().is_empty());

    let outcome = registry.install_from_dir(&example_dir()).unwrap();
    assert_eq!(outcome.id, EXAMPLE_ID);
    assert_eq!(outcome.version, "1.0.0");
    assert_eq!(outcome.previous_version, None);
    assert_eq!(outcome.dir, config.path().join("plugins").join(EXAMPLE_ID));
    assert!(outcome.dir.join("plugin.json").is_file());
    assert!(outcome.dir.join("colors/solarized-dark.json").is_file());
    assert_eq!(
        plugins_dir_entries(config.path()),
        vec![EXAMPLE_ID],
        "no staging leftovers"
    );

    let plugin = registry.get(EXAMPLE_ID).expect("listed after install");
    assert!(plugin.enabled && plugin.is_valid() && plugin.is_active());
    assert_eq!(plugin.name(), "Solarized Theme");
    assert_eq!(plugin.dir, outcome.dir);

    let c = registry.contributions();
    assert_eq!(c.color_schemes.len(), 1);
    assert_eq!(c.live_templates.len(), 1);
    assert_eq!(c.all_live_templates().len(), 3);
    assert!(c.color_scheme("Solarized Dark").is_some());
    for path in [&c.color_schemes[0].path, &c.live_templates[0].path] {
        assert!(path.is_absolute() && path.is_file(), "{}", path.display());
        assert!(
            path.starts_with(&outcome.dir),
            "resolved inside the installed copy: {}",
            path.display()
        );
    }
    assert!(c.color_schemes.iter().all(|s| s.plugin_id == EXAMPLE_ID));

    registry.disable(EXAMPLE_ID).unwrap();
    assert!(!registry.is_enabled(EXAMPLE_ID));
    assert!(
        registry.contributions().is_empty(),
        "disabled plugins contribute nothing"
    );
    let state: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(config.path().join("plugins/state.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(state, json!({"enabled": {EXAMPLE_ID: false}}));

    // The state survives a reload (e.g. an IDE restart).
    let mut registry = PluginRegistry::load(config.path());
    assert!(!registry.get(EXAMPLE_ID).unwrap().enabled);
    assert!(registry.contributions().is_empty());

    registry.enable(EXAMPLE_ID).unwrap();
    assert!(registry.is_enabled(EXAMPLE_ID));
    assert_eq!(registry.contributions().color_schemes.len(), 1);
    assert!(PluginRegistry::load(config.path()).is_enabled(EXAMPLE_ID));

    registry.uninstall(EXAMPLE_ID).unwrap();
    assert!(registry.plugins().is_empty());
    assert!(!config.path().join("plugins").join(EXAMPLE_ID).exists());
    let state = fs::read_to_string(config.path().join("plugins/state.json")).unwrap();
    assert!(!state.contains(EXAMPLE_ID), "state entry removed: {state}");
    assert!(PluginRegistry::load(config.path()).plugins().is_empty());

    assert!(
        matches!(registry.uninstall(EXAMPLE_ID), Err(PluginError::NotInstalled(id)) if id == EXAMPLE_ID)
    );
    assert!(matches!(
        registry.enable("com.example.nope"),
        Err(PluginError::NotInstalled(_))
    ));
    assert!(matches!(
        registry.disable("../../etc"),
        Err(PluginError::NotInstalled(_))
    ));
}

#[test]
fn id_collisions_need_a_newer_version() {
    let config = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut registry = PluginRegistry::load(config.path());

    let v1 = write_plugin(
        src.path(),
        "v1",
        json!({"version": "1.0.0"}),
        &[("only-in-v1.txt", "old")],
    );
    registry.install_from_dir(&v1).unwrap();
    registry.disable("com.example.test").unwrap();

    for (folder, version) in [
        ("same", "1.0.0"),
        ("same-padded", "1.0"),
        ("older", "0.9.9"),
        ("pre", "1.0.0-rc.1"),
    ] {
        let dir = write_plugin(src.path(), folder, json!({"version": version}), &[]);
        match registry.install_from_dir(&dir) {
            Err(PluginError::AlreadyInstalled {
                id,
                installed,
                offered,
            }) => {
                assert_eq!(
                    (id.as_str(), installed.as_str(), offered.as_str()),
                    ("com.example.test", "1.0.0", version)
                );
            }
            other => panic!("{version}: expected AlreadyInstalled, got {other:?}"),
        }
    }

    let v2 = write_plugin(
        src.path(),
        "v2",
        json!({"version": "1.1.0"}),
        &[("only-in-v2.txt", "new")],
    );
    let outcome = registry.install_from_dir(&v2).unwrap();
    assert_eq!(outcome.previous_version.as_deref(), Some("1.0.0"));
    assert_eq!(outcome.version, "1.1.0");
    let dir = config.path().join("plugins/com.example.test");
    assert!(dir.join("only-in-v2.txt").is_file());
    assert!(
        !dir.join("only-in-v1.txt").exists(),
        "the old version's files are gone"
    );
    let plugin = registry.get("com.example.test").unwrap();
    assert_eq!(plugin.manifest.version, "1.1.0");
    assert!(!plugin.enabled, "an upgrade keeps the plugin disabled");
    assert_eq!(
        plugins_dir_entries(config.path()),
        vec!["com.example.test", "state.json"]
    );
}

#[test]
fn invalid_or_incompatible_plugins_are_not_installed() {
    let config = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut registry = PluginRegistry::load(config.path());

    let traversal = write_plugin(
        src.path(),
        "evil",
        json!({"contributes": {"color_schemes": ["../../outside.json"]}}),
        &[],
    );
    let err = registry.install_from_dir(&traversal).unwrap_err();
    assert!(
        err.to_string()
            .contains("points outside the plugin directory"),
        "{err}"
    );

    let future = write_plugin(
        src.path(),
        "future",
        json!({"min_ide_version": "999.0"}),
        &[],
    );
    match registry.install_from_dir(&future) {
        Err(PluginError::Incompatible {
            required, current, ..
        }) => {
            assert_eq!(required, "999.0");
            assert_eq!(current, IDE_VERSION);
        }
        other => panic!("expected Incompatible, got {other:?}"),
    }

    let missing = write_plugin(
        src.path(),
        "missing",
        json!({"contributes": {"keymaps": ["nope.json"]}}),
        &[],
    );
    assert!(registry
        .install_from_dir(&missing)
        .unwrap_err()
        .to_string()
        .contains("`nope.json` does not exist"));
    assert!(matches!(
        registry.install_from_dir(&src.path().join("absent")),
        Err(PluginError::Io { .. })
    ));
    let file = src.path().join("evil/plugin.json");
    assert!(registry
        .install_from_dir(&file)
        .unwrap_err()
        .to_string()
        .contains("not a directory"));

    assert!(registry.plugins().is_empty());
    assert!(
        plugins_dir_entries(config.path()).is_empty(),
        "{:?}",
        plugins_dir_entries(config.path())
    );
}

#[cfg(unix)]
#[test]
fn plugins_with_symlinks_are_not_installed() {
    let config = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let dir = write_plugin(src.path(), "linked", json!({}), &[]);
    std::os::unix::fs::symlink("/etc/hostname", dir.join("hostname")).unwrap();
    let mut registry = PluginRegistry::load(config.path());
    let err = registry.install_from_dir(&dir).unwrap_err();
    assert!(
        err.to_string().contains("`hostname` is a symbolic link"),
        "{err}"
    );
    assert!(registry.plugins().is_empty());
}

#[test]
fn installing_from_inside_the_plugins_directory_is_refused() {
    let config = tempfile::tempdir().unwrap();
    let mut registry = PluginRegistry::load(config.path());
    registry.install_from_dir(&example_dir()).unwrap();
    let installed = config.path().join("plugins").join(EXAMPLE_ID);
    let err = registry.install_from_dir(&installed).unwrap_err();
    assert!(
        err.to_string().contains("inside the plugins directory"),
        "{err}"
    );
    assert!(
        installed.join("plugin.json").is_file(),
        "the installed copy is untouched"
    );
}

#[test]
fn contributions_aggregate_enabled_valid_plugins_only() {
    let config = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let mut registry = PluginRegistry::load(config.path());
    registry.install_from_dir(&example_dir()).unwrap();
    registry
        .install_from_dir(&write_tool_plugin(
            src.path(),
            "tools",
            "com.example.tools",
            "1.0.0",
        ))
        .unwrap();

    // Plugins dropped into the directory by hand: a broken one and a misplaced one.
    write_files(
        &config.path().join("plugins/com.example.broken"),
        &[("plugin.json", "{ this is not json")],
    );
    write_tool_plugin(
        &config.path().join("plugins"),
        "com.example.wrong-dir",
        "com.example.other",
        "1.0.0",
    );
    write_files(
        &config.path().join("plugins"),
        &[("stray-file.txt", "ignored")],
    );
    registry.reload();

    let ids: Vec<&str> = registry.plugins().iter().map(|p| p.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            "com.example.broken",
            "com.example.solarized-theme",
            "com.example.tools",
            "com.example.wrong-dir"
        ]
    );

    let broken = registry.get("com.example.broken").unwrap();
    assert!(broken.enabled && !broken.is_valid() && !broken.is_active());
    assert!(
        broken.errors[0].starts_with("plugin.json: "),
        "{:?}",
        broken.errors
    );
    assert_eq!(broken.name(), "com.example.broken");
    assert!(broken.contributions().is_empty());

    let wrong = registry.get("com.example.wrong-dir").unwrap();
    assert!(
        wrong.errors[0].contains("holds the plugin `com.example.other`"),
        "{:?}",
        wrong.errors
    );

    let all = registry.contributions();
    assert_eq!(all.color_schemes.len(), 1);
    assert_eq!(all.keymaps.len(), 1, "only the valid tool plugin's keymap");
    assert_eq!(all.keymaps[0].plugin_id, "com.example.tools");
    assert_eq!(all.textmate_grammars[0].plugin_id, "com.example.tools");
    assert_eq!(all.external_tools[0].plugin_id, "com.example.tools");
    assert_eq!(all.file_templates[0].plugin_id, "com.example.tools");
    assert_eq!(all.live_templates[0].plugin_id, EXAMPLE_ID);
    for path in all
        .keymaps
        .iter()
        .map(|k| &k.path)
        .chain(all.textmate_grammars.iter().map(|g| &g.path))
        .chain(all.file_templates.iter().map(|t| &t.path))
    {
        assert!(
            path.is_absolute() && path.starts_with(config.path().join("plugins/com.example.tools")),
            "{}",
            path.display()
        );
    }

    registry.disable(EXAMPLE_ID).unwrap();
    let all = registry.contributions();
    assert!(all.color_schemes.is_empty() && all.live_templates.is_empty());
    assert_eq!(all.keymaps.len(), 1);
    registry.disable("com.example.tools").unwrap();
    assert!(registry.contributions().is_empty());

    // Broken plugins can still be removed.
    registry.uninstall("com.example.broken").unwrap();
    registry.uninstall("com.example.wrong-dir").unwrap();
    assert_eq!(registry.plugins().len(), 2);
}

#[test]
fn a_broken_install_can_be_replaced() {
    let config = tempfile::tempdir().unwrap();
    write_files(
        &config.path().join("plugins").join(EXAMPLE_ID),
        &[("plugin.json", "garbage")],
    );
    let mut registry = PluginRegistry::load(config.path());
    assert!(!registry.get(EXAMPLE_ID).unwrap().is_valid());
    let outcome = registry.install_from_path(&example_dir()).unwrap();
    assert_eq!(outcome.previous_version, None);
    assert!(registry.get(EXAMPLE_ID).unwrap().is_active());
}

#[test]
fn a_fresh_install_is_enabled_despite_a_stale_state_entry() {
    let config = tempfile::tempdir().unwrap();
    let state = format!(r#"{{"enabled": {{"{EXAMPLE_ID}": false, "com.example.other": false}}}}"#);
    write_files(&config.path().join("plugins"), &[("state.json", &state)]);
    let mut registry = PluginRegistry::load(config.path());
    registry.install_from_dir(&example_dir()).unwrap();
    assert!(registry.is_enabled(EXAMPLE_ID));
    let state = fs::read_to_string(config.path().join("plugins/state.json")).unwrap();
    assert!(
        !state.contains(EXAMPLE_ID) && state.contains("com.example.other"),
        "only the stale entry is dropped: {state}"
    );
}

#[test]
fn incompatible_installed_plugins_do_not_contribute() {
    let config = tempfile::tempdir().unwrap();
    write_plugin(
        &config.path().join("plugins"),
        "com.example.test",
        json!({"min_ide_version": "999.1"}),
        &[],
    );
    let registry = PluginRegistry::load(config.path());
    let plugin = registry.get("com.example.test").unwrap();
    assert!(
        plugin.errors[0].contains("requires RustPy 999.1 or newer"),
        "{:?}",
        plugin.errors
    );
    assert!(!plugin.is_active());
}

#[test]
fn a_corrupt_state_file_is_reported_and_plugins_stay_enabled() {
    let config = tempfile::tempdir().unwrap();
    let mut registry = PluginRegistry::load(config.path());
    registry.install_from_dir(&example_dir()).unwrap();
    fs::write(config.path().join("plugins/state.json"), "{ not json").unwrap();
    let mut registry = PluginRegistry::load(config.path());
    assert!(
        registry.errors()[0].contains("state.json"),
        "{:?}",
        registry.errors()
    );
    assert!(registry.is_enabled(EXAMPLE_ID));
    // Writing the state again repairs the file.
    registry.disable(EXAMPLE_ID).unwrap();
    let registry = PluginRegistry::load(config.path());
    assert!(registry.errors().is_empty());
    assert!(!registry.is_enabled(EXAMPLE_ID));
}

#[test]
fn bundles_round_trip() {
    let bytes = pack_bundle(&example_dir()).unwrap();
    assert_eq!(
        bytes,
        pack_bundle(&example_dir()).unwrap(),
        "packing is deterministic"
    );
    let doc: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(doc["format"], "rustpy-plugin");
    assert_eq!(doc["version"], 1);
    let files: Vec<&String> = doc["files"].as_object().unwrap().keys().collect();
    assert_eq!(
        files,
        vec![
            "colors/solarized-dark.json",
            "plugin.json",
            "templates/python.json"
        ]
    );

    let config = tempfile::tempdir().unwrap();
    let mut registry = PluginRegistry::load(config.path());
    let outcome = registry.install_bundle_bytes(&bytes).unwrap();
    assert_eq!(outcome.id, EXAMPLE_ID);
    let installed = config.path().join("plugins").join(EXAMPLE_ID);
    for rel in [
        "plugin.json",
        "colors/solarized-dark.json",
        "templates/python.json",
    ] {
        assert_eq!(
            fs::read(installed.join(rel)).unwrap(),
            fs::read(example_dir().join(rel)).unwrap(),
            "{rel} is identical after the round trip"
        );
    }
    assert_eq!(registry.contributions().all_live_templates().len(), 3);

    // Binary files survive as base64; a bundle file installs like the bytes.
    let src = tempfile::tempdir().unwrap();
    let dir = write_plugin(
        src.path(),
        "bin",
        json!({"version": "2.0.0", "id": "com.example.binary"}),
        &[],
    );
    let binary: Vec<u8> = (0..=255u8).rev().collect();
    fs::write(dir.join("icon.bin"), &binary).unwrap();
    let bundle_path = src.path().join("binary.rpplugin");
    fs::write(&bundle_path, pack_bundle(&dir).unwrap()).unwrap();
    registry.install_from_path(&bundle_path).unwrap();
    assert_eq!(
        fs::read(config.path().join("plugins/com.example.binary/icon.bin")).unwrap(),
        binary
    );

    let err = registry
        .install_bundle_bytes(b"{\"format\": \"zip\"}")
        .unwrap_err();
    assert!(matches!(err, PluginError::Bundle(_)), "{err}");
    assert_eq!(
        plugins_dir_entries(config.path()),
        vec!["com.example.binary", EXAMPLE_ID]
    );
}

#[test]
fn packing_refuses_invalid_plugins() {
    let src = tempfile::tempdir().unwrap();
    let dir = write_plugin(src.path(), "bad", json!({"version": "nope"}), &[]);
    assert!(matches!(
        pack_bundle(&dir),
        Err(PluginError::Invalid { .. })
    ));
}
