//! Native source-category/session fixtures. Never invoke PHP or an external tool.
use super::*;
use rustphp_search::usages::results::Kind;

fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, IdeApp) {
    let root = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = root.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let mut settings = Settings::default();
    settings.trust_project(root.path());
    settings.php_language_server.automatic = false;
    settings.php_language_server.engine = rustphp_settings::php_language_server::Engine::Native;
    let mut app = IdeApp::new(settings, Some(root.path().to_path_buf()));
    for (name, _) in files {
        app.open_file(&root.path().join(name));
    }
    (root, app)
}
#[test]
fn native_docs_and_strings_flags_filter_actual_categories_independently() {
    let target = "<?php namespace App; class Target {}";
    let uses = r#"<?php namespace App;
/** @param Target $value A Target mentioned in prose */
function consume($value) {}
$name = 'App\\Target';
new Target();
"#;
    let (root, mut app) = project(&[("Target.php", target), ("Uses.php", uses)]);
    let path = root.path().join("Target.php");
    let offset = TextSize::new((target.find("Target").unwrap() + 1) as u32);
    let mut options = NativePhpUsageOptions {
        docs: false,
        strings: false,
        potential: false,
        ..Default::default()
    };
    assert!(app.php_native_find_usages_at(&path, offset, None, options));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .all(|hit| !matches!(hit.kind, Kind::Comment | Kind::String)));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .any(|hit| hit.usage.line_text.contains("new Target")));
    options.docs = true;
    assert!(app.php_native_find_usages_at(&path, offset, None, options));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .any(|hit| hit.kind == Kind::Comment));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .all(|hit| hit.kind != Kind::String));
    options.docs = false;
    options.strings = true;
    assert!(app.php_native_find_usages_at(&path, offset, None, options));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .any(|hit| hit.kind == Kind::String));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .all(|hit| hit.kind != Kind::Comment));
}
#[test]
fn unresolved_calls_are_potential_with_reasons_and_callable_strings_respect_strings_flag() {
    let source = r#"<?php
class Known { public function save() {} }
class Other { public function save() {} }
function run(Known $known, $unknown) {
    $known->save();
    $unknown->save();
    $callback = [$unknown, 'save'];
}
"#;
    let (root, mut app) = project(&[("main.php", source)]);
    let path = root.path().join("main.php");
    let offset = TextSize::new((source.find("save()").unwrap() + 1) as u32);
    let all = NativePhpUsageOptions::default();
    assert!(app.php_native_find_usages_at(&path, offset, None, all));
    let hits = &app.usage_ui.session.hits;
    assert!(hits
        .iter()
        .any(|hit| hit.usage.line_text.contains("$known->save") && !hit.usage.dynamic));
    assert!(hits
        .iter()
        .any(|hit| hit.usage.line_text.contains("$unknown->save")
            && hit.kind == Kind::Dynamic
            && hit.class == "Potential references"
            && !hit.module.is_empty()));
    assert!(hits
        .iter()
        .any(|hit| hit.usage.line_text.contains("$callback")
            && hit.usage.dynamic
            && hit.usage.non_code));
    let mut seen = std::collections::HashSet::new();
    assert!(hits
        .iter()
        .all(|hit| seen.insert((hit.usage.path.clone(), hit.usage.range))));
    assert!(app.php_native_find_usages_at(
        &path,
        offset,
        None,
        NativePhpUsageOptions {
            strings: false,
            ..all
        }
    ));
    assert!(app.usage_ui.session.hits.iter().any(|hit| hit
        .usage
        .line_text
        .contains("$unknown->save")
        && hit.usage.dynamic));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .all(|hit| !hit.usage.non_code));
    assert!(app.php_native_find_usages_at(
        &path,
        offset,
        None,
        NativePhpUsageOptions {
            potential: false,
            ..all
        }
    ));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .all(|hit| !hit.usage.dynamic));
}
#[test]
fn native_rerun_keeps_original_target_carets_and_independent_pinned_options() {
    let source =
        "<?php class Model {} /** @return Model */ function factory() { return new Model(); }";
    let other = "<?php $unrelated = 1;";
    let (root, mut app) = project(&[("Model.phtml", source), ("other.php", other)]);
    let path = root.path().join("Model.phtml");
    let offset = TextSize::new((source.find("Model").unwrap() + 1) as u32);
    let all = NativePhpUsageOptions::default();
    assert!(app.php_native_find_usages_at(&path, offset, None, all));
    app.usage_ui.php_partial = true;
    app.usage_ui.pin();
    let first = app.usage_ui.active_pin.unwrap();
    let original_key = app.usage_ui.php_target_key.clone();
    let second_options = NativePhpUsageOptions {
        docs: false,
        strings: false,
        potential: false,
        ..Default::default()
    };
    assert!(app.php_native_find_usages_at(&path, offset, None, second_options));
    app.usage_ui.pin();
    app.settings.php_find_usages = second_options;
    assert!(app.usage_ui.activate_pin(first));
    assert_eq!(app.usage_ui.php_options, Some(all));
    assert_eq!(app.usage_ui.php_target_key, original_key);
    assert!(app.usage_ui.php_partial);
    let active = app.active;
    let carets: Vec<_> = app
        .tabs
        .iter()
        .map(|tab| tab.state.primary().head())
        .collect();
    app.rerun_usages();
    assert_eq!(app.active, active);
    assert_eq!(
        app.tabs
            .iter()
            .map(|tab| tab.state.primary().head())
            .collect::<Vec<_>>(),
        carets
    );
    assert_eq!(app.usage_ui.php_options, Some(all));
    assert_eq!(app.usage_ui.active_pin, Some(first));
    assert_eq!(app.usage_ui.pinned[first].php_options, Some(all));
    assert_eq!(
        app.settings.php_find_usages, second_options,
        "A pinned query must not overwrite global defaults"
    );
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .any(|hit| hit.kind == Kind::Comment));
    assert!(app.usage_ui.activate_pin(1));
    assert_eq!(app.usage_ui.php_options, Some(second_options));
    assert!(!app.usage_ui.php_partial);
}
#[test]
fn native_projected_doc_slots_are_suppressed_when_docs_are_disabled() {
    let model = "<?php namespace App; class Model {}";
    let blade =
        "@php /** @var \\App\\Model $item */ $item = new \\App\\Model(); @endphp\n{{ $item }}";
    let (root, mut app) = project(&[("Model.php", model), ("view.blade.php", blade)]);
    let path = root.path().join("Model.php");
    let offset = TextSize::new((model.find("Model").unwrap() + 1) as u32);
    assert!(app.php_native_find_usages_at(
        &path,
        offset,
        None,
        NativePhpUsageOptions {
            docs: false,
            strings: false,
            potential: false,
            ..Default::default()
        }
    ));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .all(|hit| hit.kind != Kind::Comment));
    let blade_path = root.path().join("view.blade.php");
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .filter(|hit| hit.usage.path == blade_path)
        .all(|hit| !hit.usage.non_code));
}
#[test]
fn native_controls_accept_real_checkbox_input_and_round_trip_saved_values() {
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    let mut options = NativePhpUsageOptions::default();
    let mut time = 0.0;
    let mut draw = |events: Vec<egui::Event>, options: &mut NativePhpUsageOptions| {
        time += 0.02;
        ctx.run_ui(
            egui::RawInput {
                time: Some(time),
                events,
                focused: true,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 200.0))),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| native_php_usage_controls(ui, options));
            },
        )
    };
    let out = draw(vec![], &mut options);
    let rect = out
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "PHPDoc type references" => {
                Some(Rect::from_min_size(text.pos, text.galley.size()))
            }
            _ => None,
        })
        .unwrap();
    out.drop_without_applying_deltas();
    for pressed in [true, false] {
        draw(
            vec![
                egui::Event::PointerMoved(rect.center()),
                egui::Event::PointerButton {
                    pos: rect.center(),
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut options,
        )
        .drop_without_applying_deltas();
    }
    assert!(!options.docs && options.strings && options.potential);
    assert_eq!(
        serde_json::from_str::<NativePhpUsageOptions>(&serde_json::to_string(&options).unwrap())
            .unwrap(),
        options
    );
}

#[test]
fn rerun_rejects_same_named_member_when_its_declaring_namespace_changed() {
    let source = "<?php namespace A; class C { public function save() {} }";
    let (root, mut app) = project(&[("main.php", source)]);
    let path = root.path().join("main.php");
    let offset = TextSize::new((source.find("save()").unwrap() + 1) as u32);
    assert!(app.php_native_find_usages_at(&path, offset, None, NativePhpUsageOptions::default()));
    let key = app.usage_ui.php_target_key.clone();
    let index = app.tab_of(&path).unwrap();
    let start = TextSize::new(source.find("A;").unwrap() as u32);
    app.tabs[index].state.apply_text_edits(
        vec![(TextRange::new(start, start + TextSize::new(1)), "B".into())],
        "Change namespace",
    );
    app.tabs[index]
        .state
        .set_carets(vec![crate::editor::Caret::at(TextSize::new(0))]);
    app.rerun_usages();
    assert_eq!(
        app.usage_ui.php_target_key, key,
        "Same spelling is not the same declaring symbol"
    );
    assert_eq!(app.tabs[index].state.primary().head(), TextSize::new(0));
    assert!(app.usage_ui.session.hits.iter().any(|hit|hit.usage.line_text.contains("namespace A")),"A rejected rerun must preserve the old snapshot rather than publish results for B\\C::save");
}
#[test]
fn target_key_ignores_new_override_family_members_but_preserves_declaring_identity() {
    use super::super::php_navigation_ui::NativeTargetKey;
    use rustphp_refactor::php::occurrences::Symbol;
    let mut symbol = Symbol::Member {
        kind: rustphp_semantic::php::MemberKind::Method,
        name: "save".into(),
        declaring: "App\\Model".into(),
        family: ["app\\model".into()].into_iter().collect(),
    };
    let before = NativeTargetKey::from(&symbol);
    if let Symbol::Member { family, .. } = &mut symbol {
        family.insert("app\\newchild".into());
    }
    assert_eq!(NativeTargetKey::from(&symbol), before);
    if let Symbol::Member { declaring, .. } = &mut symbol {
        *declaring = "App\\Other".into();
    }
    assert_ne!(NativeTargetKey::from(&symbol), before);
}

#[test]
fn overriding_option_limits_the_member_family_and_text_occurrences_scan_project_files() {
    let base = "<?php namespace App;\nclass Base { public function run(): void {} }\n";
    let child = "<?php namespace App;\nclass Child extends Base { public function run(): void {} }\n(new Child())->run();\n";
    let readme = "# Notes\nCall run on the model; `running` is a different word.\n";
    let (root, mut app) = project(&[
        ("Base.php", base),
        ("Child.php", child),
        ("README.md", readme),
    ]);
    let path = root.path().join("Base.php");
    let offset = TextSize::new((base.find("run").unwrap() + 1) as u32);
    let family = NativePhpUsageOptions {
        potential: false,
        ..Default::default()
    };
    assert!(app.php_native_find_usages_at(&path, offset, None, family));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .any(|hit| hit.usage.path.ends_with("Child.php") && hit.kind != Kind::Text));
    assert!(app
        .usage_ui
        .session
        .hits
        .iter()
        .all(|hit| hit.kind != Kind::Text));

    let declaring_only = NativePhpUsageOptions {
        potential: false,
        overriding: false,
        ..Default::default()
    };
    assert!(app.php_native_find_usages_at(&path, offset, None, declaring_only));
    assert!(
        app.usage_ui
            .session
            .hits
            .iter()
            .all(|hit| hit.usage.path.ends_with("Base.php")),
        "the override and its call belong to Child when the family is off"
    );

    let with_text = NativePhpUsageOptions {
        text: true,
        ..declaring_only
    };
    assert!(app.php_native_find_usages_at(&path, offset, None, with_text));
    let text: Vec<_> = app
        .usage_ui
        .session
        .hits
        .iter()
        .filter(|hit| hit.kind == Kind::Text)
        .collect();
    assert!(text.iter().any(
        |hit| hit.usage.path.ends_with("README.md") && hit.usage.line_text.contains("Call run")
    ));
    assert!(
        text.iter()
            .all(|hit| !hit.usage.line_text.contains("different word")
                || hit.usage.range.len() == TextSize::new(3)),
        "`running` is not a whole-word match"
    );
    assert!(text.iter().any(|hit| hit.usage.path.ends_with("Child.php")
        && hit.usage.line_text.contains("->run()")
        && hit.usage.non_code
        && hit.class == "Text occurrences"));
    assert!(text.iter().all(|hit| !hit.usage.path.ends_with("Base.php")));
}
