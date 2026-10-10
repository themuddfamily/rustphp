//! Catalog completeness and quality.
//!
//! The UI vocabulary is extracted from the `rustpy-ui` sources at test time
//! (see `support/mod.rs`): adding an action, menu, tool window or settings
//! page without translating it into every complete locale fails
//! `complete_locales_translate_every_ui_string`. To fix it, add the string
//! to `locales/en.json` and translate it in `zh-CN`, `ja`, `ko`, `de`, `fr`
//! and `es`; `cargo run -p rustpy-i18n --example i18n_extract -- --missing
//! <locale>` prints what a locale lacks.

mod support;

use std::collections::{HashMap, HashSet};

use support::{
    placeholders, read_catalog, tokenize, Entry, Tok, UiStrings, COMPLETE_LOCALES, PARTIAL_LOCALES,
};

fn ui() -> UiStrings {
    UiStrings::from_workspace().unwrap_or_else(|e| panic!("cannot extract the UI strings: {e}"))
}

fn catalog(code: &str) -> Vec<(String, Entry)> {
    read_catalog(code).unwrap_or_else(|e| panic!("{e}"))
}

fn catalog_map(code: &str) -> HashMap<String, Entry> {
    catalog(code).into_iter().collect()
}

fn all_locales() -> impl Iterator<Item = &'static str> {
    COMPLETE_LOCALES.iter().chain(PARTIAL_LOCALES).copied()
}

/// Whether `entry` translates its source (non-empty text or plural forms).
fn is_translated(entry: Option<&Entry>) -> bool {
    match entry {
        Some(Entry::Text(s)) => !s.is_empty(),
        Some(Entry::Plural(forms)) => forms.values().any(|f| !f.is_empty()),
        None => false,
    }
}

fn report(problems: &[String]) -> String {
    let shown: Vec<&str> = problems.iter().take(40).map(String::as_str).collect();
    let more = problems.len().saturating_sub(shown.len());
    format!(
        "{}{}",
        shown.join("\n"),
        if more > 0 {
            format!("\n… and {more} more")
        } else {
            String::new()
        }
    )
}

#[test]
fn extraction_finds_the_ui_vocabulary() {
    let ui = ui();
    // Every `Name => ("Id", "Text", [...])` line of the actions! table.
    let actions_rs =
        std::fs::read_to_string(support::ui_crate_dir().join("src/actions.rs")).unwrap();
    assert_eq!(
        ui.actions.len(),
        actions_rs.matches(" => (\"").count(),
        "one text per action"
    );
    assert!(ui.actions.len() > 300);
    for text in [
        "New File…",
        "Find Action…",
        "Save All",
        "Go to Line:Column…",
        "Keyboard Shortcuts PDF",
    ] {
        assert!(ui.actions.iter().any(|a| a == text), "{text}");
    }
    for menu in [
        "File", "Edit", "View", "Navigate", "Code", "Refactor", "Run", "Tools", "Git", "Window",
        "Help",
    ] {
        assert!(
            ui.menus.iter().any(|m| m == menu),
            "top-level menu {menu} in {:?}",
            ui.menus
        );
    }
    assert!(
        ui.submenus.iter().any(|m| m == "Tool Windows"),
        "{:?}",
        ui.submenus
    );
    assert!(
        !ui.submenus.iter().any(|m| m == "File"),
        "top-level menus are not submenus"
    );
    assert!(
        ui.menu_toggles.iter().any(|m| m == "Status Bar"),
        "{:?}",
        ui.menu_toggles
    );
    for title in ["Terminal", "Python Console", "HTTP Client", "Endpoints"] {
        assert!(
            ui.tool_windows.iter().any(|t| t == title),
            "tool window {title} in {:?}",
            ui.tool_windows
        );
    }
    assert!(ui.settings_pages.len() >= 20, "{:?}", ui.settings_pages);
    for page in [
        "Appearance & Behavior › Appearance",
        "Editor › General",
        "Project › Python Interpreter",
        "Plugins",
    ] {
        assert!(
            ui.settings_pages.iter().any(|p| p == page),
            "settings page {page}"
        );
    }
    assert!(
        ui.settings_tree.iter().any(|p| p == "Live Templates"),
        "{:?}",
        ui.settings_tree
    );
    let all = ui.all();
    assert_eq!(
        all.len(),
        all.iter().collect::<HashSet<_>>().len(),
        "deduplicated"
    );
    println!("{} strings extracted from crates/rustpy-ui:", all.len());
    for (origin, strings) in ui.groups() {
        println!("  {:>4} {origin}", strings.len());
    }
}

#[test]
fn source_catalog_lists_every_ui_string() {
    let source = catalog_map("en");
    let missing: Vec<String> = ui()
        .all()
        .into_iter()
        .filter(|s| !source.contains_key(*s))
        .map(|s| format!("  {s:?}"))
        .collect();
    assert!(
        missing.is_empty(),
        "locales/en.json lacks {} UI strings; add them (mapped to themselves) and translate them in every complete locale:\n{}",
        missing.len(),
        report(&missing)
    );
}

#[test]
fn complete_locales_translate_every_ui_string() {
    let ui = ui();
    let mut problems = Vec::new();
    for code in COMPLETE_LOCALES {
        let catalog = catalog_map(code);
        let missing: Vec<&str> = ui
            .all()
            .into_iter()
            .filter(|s| !is_translated(catalog.get(*s)))
            .collect();
        if !missing.is_empty() {
            problems.push(format!(
                "{code}: {} untranslated: {missing:?}",
                missing.len()
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "complete locales must translate every UI string:\n{}",
        report(&problems)
    );
}

#[test]
fn complete_locales_translate_the_whole_source_catalog() {
    let source = catalog("en");
    let mut problems = Vec::new();
    for code in COMPLETE_LOCALES {
        let catalog = catalog_map(code);
        for (key, _) in &source {
            if !is_translated(catalog.get(key)) {
                problems.push(format!("{code}: {key:?}"));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "untranslated source strings:\n{}",
        report(&problems)
    );
}

#[test]
fn partial_locales_are_reported() {
    let source = catalog("en");
    for code in PARTIAL_LOCALES {
        let catalog = catalog_map(code);
        let done = source
            .iter()
            .filter(|(key, _)| is_translated(catalog.get(key)))
            .count();
        println!("{code}: {done}/{} strings translated", source.len());
        assert!(
            done > source.len() / 4,
            "{code} translates too little to be offered"
        );
    }
}

#[test]
fn catalogs_only_translate_source_strings() {
    let source = catalog_map("en");
    let mut problems = Vec::new();
    for code in all_locales() {
        for (key, _) in catalog(code) {
            if !source.contains_key(&key) {
                problems.push(format!(
                    "{code}: {key:?} is not in locales/en.json (typo or removed string?)"
                ));
            }
        }
    }
    assert!(problems.is_empty(), "{}", report(&problems));
}

#[test]
fn source_catalog_is_the_identity() {
    for (key, entry) in catalog("en") {
        match entry {
            Entry::Text(text) => assert_eq!(text, key, "en.json maps each string to itself"),
            Entry::Plural(forms) => {
                assert_eq!(
                    forms.keys().map(String::as_str).collect::<Vec<_>>(),
                    ["one", "other"],
                    "{key:?}"
                );
                assert_eq!(
                    forms["one"], key,
                    "the key of a plural entry is its singular form"
                );
                assert_ne!(forms["other"], key, "{key:?} needs a distinct plural form");
            }
        }
    }
}

#[test]
fn plural_entries_have_the_forms_of_the_locale() {
    let source = catalog_map("en");
    let mut problems = Vec::new();
    for code in all_locales() {
        let required: Vec<&str> = rustpy_i18n::plural_categories(code)
            .iter()
            .map(|c| c.name())
            .collect();
        let single_form = required == ["other"];
        for (key, entry) in catalog(code) {
            let source_is_plural = matches!(source.get(&key), Some(Entry::Plural(_)));
            match entry {
                Entry::Plural(forms) => {
                    if !source_is_plural {
                        problems.push(format!(
                            "{code}: {key:?} has plural forms but the source is a plain string"
                        ));
                    }
                    for (name, form) in &forms {
                        if rustpy_i18n::PluralCategory::from_name(name).is_none() {
                            problems.push(format!(
                                "{code}: {key:?} has an unknown plural category {name:?}"
                            ));
                        }
                        if form.is_empty() {
                            problems.push(format!("{code}: {key:?} has an empty {name:?} form"));
                        }
                    }
                    for name in &required {
                        if !forms.contains_key(*name) {
                            problems.push(format!(
                                "{code}: {key:?} lacks the {name:?} form ({required:?} needed)"
                            ));
                        }
                    }
                }
                Entry::Text(_) if source_is_plural && !single_form => {
                    problems.push(format!(
                        "{code}: {key:?} needs plural forms {required:?}, not a single string"
                    ));
                }
                Entry::Text(_) => {}
            }
        }
    }
    assert!(problems.is_empty(), "{}", report(&problems));
}

#[test]
fn translations_keep_placeholders_ellipses_and_breadcrumbs() {
    let mut problems = Vec::new();
    for code in all_locales() {
        for (key, entry) in catalog(code) {
            for form in entry.forms() {
                if form.is_empty() {
                    continue;
                }
                if placeholders(form) != placeholders(&key) {
                    problems.push(format!("{code}: {key:?} → {form:?}: placeholders differ"));
                }
                if key.ends_with('…') != form.ends_with('…') {
                    problems.push(format!(
                        "{code}: {key:?} → {form:?}: a trailing … (opens a dialog) must be kept"
                    ));
                }
                if form.trim() != form || form.contains("  ") {
                    problems.push(format!("{code}: {key:?} → {form:?}: stray whitespace"));
                }
                if key.matches(" › ").count() != form.matches(" › ").count() {
                    problems.push(format!(
                        "{code}: {key:?} → {form:?}: the › path must keep its segments"
                    ));
                }
                if form.contains("...") {
                    problems.push(format!("{code}: {key:?} → {form:?}: use … instead of ..."));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", report(&problems));
}

#[test]
fn cjk_locales_are_not_left_in_english() {
    // Product names and conventions kept in Latin script.
    const VERBATIM: &[&str] = &["Git", "TODO", "AI Assistant", "OK"];
    let is_cjk = |c: char| matches!(c, '\u{3000}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}' | '\u{FF00}'..='\u{FFEF}');
    let mut problems = Vec::new();
    for code in ["zh-CN", "ja", "ko"] {
        for (key, entry) in catalog(code) {
            for form in entry.forms() {
                if !VERBATIM.contains(&key.as_str()) && !form.chars().any(is_cjk) {
                    problems.push(format!("{code}: {key:?} → {form:?}"));
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "untranslated-looking CJK entries:\n{}",
        report(&problems)
    );
}

#[test]
fn settings_breadcrumbs_match_the_tree() {
    let mut problems = Vec::new();
    for code in all_locales() {
        let texts: HashMap<String, String> = catalog(code)
            .into_iter()
            .filter_map(|(k, e)| match e {
                Entry::Text(t) if !t.is_empty() => Some((k, t)),
                _ => None,
            })
            .collect();
        for (key, translation) in &texts {
            if !key.contains(" › ") {
                continue;
            }
            for (segment, translated) in key.split(" › ").zip(translation.split(" › ")) {
                if let Some(expected) = texts.get(segment) {
                    if expected != translated {
                        problems.push(format!("{code}: {key:?} → {translation:?}: {segment:?} is {expected:?} in the settings tree"));
                    }
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", report(&problems));
}

#[test]
fn every_catalog_file_is_a_registered_locale() {
    let mut files: Vec<String> = std::fs::read_dir(support::locales_dir())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            e.file_name()
                .to_str()?
                .strip_suffix(".json")
                .map(str::to_owned)
        })
        .collect();
    files.sort();
    let mut expected: Vec<String> = rustpy_i18n::available_locales()
        .into_iter()
        .map(|(code, _)| code.to_owned())
        .collect();
    expected.sort();
    assert_eq!(
        files, expected,
        "one locales/<code>.json per available locale (en.json is the source catalog)"
    );
    let mut listed: Vec<&str> = all_locales().collect();
    listed.push("en");
    listed.sort_unstable();
    assert_eq!(
        listed,
        expected.iter().map(String::as_str).collect::<Vec<_>>(),
        "every locale is complete or partial"
    );
}

#[test]
fn embedded_catalogs_match_the_files() {
    for code in all_locales() {
        for (key, entry) in catalog(code) {
            if let Entry::Text(text) = &entry {
                if !text.is_empty() {
                    assert_eq!(
                        rustpy_i18n::tr_in(code, &key),
                        text.as_str(),
                        "{code}: {key:?}"
                    );
                }
            }
        }
    }
    for code in COMPLETE_LOCALES {
        let (done, total) = rustpy_i18n::translation_coverage(code).unwrap();
        assert_eq!(done, total, "{code} coverage");
        assert_eq!(total, catalog("en").len());
    }
}

#[test]
fn extraction_tokenizes_rust_syntax() {
    let src = r####"
        // "commented out" => ("x", "y", [])
        /* block /* nested */ "also commented" */
        fn f<'a>(x: &'a str) -> char { let _ = '"'; let _ = '\''; let _ = '\u{2026}'; 'label: loop {} }
        const S: &str = "esc \"q\" \\ \u{2026} \x41 \
                         continued";
        const R: &str = r#"raw "quoted""#;
        const B: &[u8] = b"bytes";
    "####;
    let strings: Vec<String> = tokenize(src)
        .into_iter()
        .filter_map(|t| match t {
            Tok::Str(s) => Some(s),
            _ => None,
        })
        .collect();
    assert_eq!(
        strings,
        ["esc \"q\" \\ … A continued", "raw \"quoted\"", "bytes"]
    );

    let actions = r#"
        macro_rules! actions { ($( $variant:ident => ($id:literal, $text:literal, [$($chord:literal),*]) ),* $(,)?) => {}; }
        actions! {
            // ----- File -----
            NewFile => ("NewFile", "New File…", ["Ctrl+Alt+Insert"]),
            Split => (
                "Split",
                "Split \"Right\"",
                [],
            ),
        }
    "#;
    assert_eq!(
        support::action_texts(&tokenize(actions)),
        ["New File…", "Split \"Right\""]
    );

    let menus = r#"
        fn other() { ui.menu_button("Not a menu", |ui| {}); }
        fn menu_bar(&mut self, ui: &mut egui::Ui) {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    ui.menu_button("Recent Projects", |ui| { ui.label("(none)"); });
                    ui.checkbox(&mut self.flag, "Status Bar");
                });
                ui.menu_button(egui::RichText::new(label), |ui| {});
                ui.menu_button("Help", |ui| {});
            });
        }
    "#;
    let m = support::menu_strings(&tokenize(menus));
    assert_eq!(m.menus, ["File", "Help"]);
    assert_eq!(m.submenus, ["Recent Projects"]);
    assert_eq!(m.toggles, ["Status Bar"]);
}
