//! Editors of the PHP configuration types: PHP Script, PHP Console Command,
//! PHP Built-in Web Server, PHP Web Page and the legacy PHP HTTP Request.
use super::*;
use crate::a11y::AccessibleCombo;
use rustphp_project::configuration_types::ConfigurationSpec;
use rustphp_project::php_run::PhpDirective;

fn text_row(ui: &mut egui::Ui, label: &str, text: &mut String, hint: &str) -> bool {
    ui.label(crate::i18n::tr(label));
    let changed = ui
        .add(
            egui::TextEdit::singleline(text)
                .desired_width(FIELD_WIDTH)
                .hint_text(crate::i18n::tr(hint)),
        )
        .changed();
    ui.end_row();
    changed
}

/// `name=value` per line ⇄ the ordered `-d` directives.
fn directives_row(ui: &mut egui::Ui, directives: &mut Vec<PhpDirective>) -> bool {
    ui.label(crate::i18n::tr_static(
        "Directives (-d name=value, one per line)",
    ));
    let mut text = directives
        .iter()
        .map(|directive| format!("{}={}", directive.name, directive.value))
        .collect::<Vec<_>>()
        .join("\n");
    let changed = ui
        .add(
            egui::TextEdit::multiline(&mut text)
                .desired_width(FIELD_WIDTH)
                .desired_rows(2)
                .hint_text("memory_limit=1G\ndisplay_errors=stderr"),
        )
        .changed();
    if changed {
        *directives = parse_directives(&text);
    }
    ui.end_row();
    changed
}

pub(super) fn parse_directives(text: &str) -> Vec<PhpDirective> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let line = line.strip_prefix("-d").unwrap_or(line).trim();
            let (name, value) = line.split_once('=').unwrap_or((line, ""));
            PhpDirective {
                name: name.trim().into(),
                value: value.trim().into(),
            }
        })
        .collect()
}

/// Label of the interpreter choice: a configured name, an explicit executable, or the project default.
pub(super) fn interpreter_choice(spec: &ConfigurationSpec) -> String {
    if !spec.php.interpreter_id.trim().is_empty() {
        spec.php.interpreter_id.clone()
    } else if !spec.executable.as_os_str().is_empty() {
        crate::i18n::tr_fmt(
            "Executable: {path}",
            &[("path", &spec.executable.display())],
        )
    } else {
        crate::i18n::tr_static(PROJECT_DEFAULT).into()
    }
}

const PROJECT_DEFAULT: &str = "Project Default (Settings › PHP)";

fn interpreter_rows(ui: &mut egui::Ui, spec: &mut ConfigurationSpec, names: &[String]) -> bool {
    let mut changed = false;
    let label = ui.label(crate::i18n::tr_static("Interpreter"));
    let missing = !spec.php.interpreter_id.trim().is_empty()
        && !names
            .iter()
            .any(|name| name == spec.php.interpreter_id.trim());
    egui::ComboBox::from_id_salt("php_interpreter")
        .selected_text(interpreter_choice(spec))
        .width(FIELD_WIDTH)
        .show_ui(ui, |ui| {
            let default =
                spec.php.interpreter_id.is_empty() && spec.executable.as_os_str().is_empty();
            if ui
                .selectable_label(default, crate::i18n::tr_static(PROJECT_DEFAULT))
                .clicked()
            {
                spec.php.interpreter_id.clear();
                spec.executable = PathBuf::new();
                changed = true;
            }
            for name in names {
                if ui
                    .selectable_label(&spec.php.interpreter_id == name, name)
                    .clicked()
                {
                    spec.php.interpreter_id = name.clone();
                    changed = true;
                }
            }
        })
        .combo_labelled(&label);
    ui.end_row();
    if missing {
        ui.label("");
        ui.label(
            egui::RichText::new(crate::i18n::tr_static(
                "This interpreter is not configured (Settings › PHP)",
            ))
            .small(),
        );
        ui.end_row();
    }
    if spec.php.interpreter_id.trim().is_empty() {
        let mut path = spec.executable.display().to_string();
        ui.label(crate::i18n::tr_static("PHP executable"));
        if ui
            .add(
                egui::TextEdit::singleline(&mut path)
                    .desired_width(FIELD_WIDTH)
                    .hint_text(crate::i18n::tr_static(
                        "blank: the project interpreter, else php on PATH",
                    )),
            )
            .changed()
        {
            spec.executable = path.into();
            changed = true;
        }
        ui.end_row();
    }
    changed |= directives_row(ui, &mut spec.php.directives);
    changed
}

fn xdebug_rows(ui: &mut egui::Ui, spec: &mut ConfigurationSpec) -> bool {
    let mut changed = false;
    ui.label("Xdebug");
    ui.horizontal(|ui| {
        changed |= ui
            .checkbox(&mut spec.php.use_xdebug, crate::i18n::tr_static("Use Xdebug"))
            .on_hover_text(crate::i18n::tr_static("Adds -dxdebug.mode=debug and the client host/port/IDE key directives (the debugger client arrives in a later release)"))
            .changed();
        if spec.php.use_xdebug {
            ui.label(crate::i18n::tr_static("Port"));
            changed |= ui
                .add(egui::DragValue::new(&mut spec.php.xdebug_port).range(1..=65535))
                .changed();
            ui.label(crate::i18n::tr_static("IDE key"));
            changed |= ui
                .add(egui::TextEdit::singleline(&mut spec.php.ide_key).desired_width(100.0))
                .changed();
        }
    });
    ui.end_row();
    changed
}

fn arguments_row(ui: &mut egui::Ui, spec: &mut ConfigurationSpec, label: &str) -> bool {
    let mut args = rustphp_project::configuration_types::quote_arguments(&spec.arguments);
    let changed = text_row(ui, label, &mut args, "");
    if changed {
        spec.arguments = RunConfig::split_args(&args);
    }
    changed
}

fn server_rows(ui: &mut egui::Ui, spec: &mut ConfigurationSpec) -> bool {
    let mut changed = text_row(
        ui,
        "Server name (Settings › PHP › Servers)",
        &mut spec.php.server_name,
        "optional",
    );
    changed |= text_row(
        ui,
        if spec.kind == ConfigurationType::PhpWebPage {
            "Server URL (fallback when no server is selected)"
        } else {
            "Server URL"
        },
        &mut spec.php.server_url,
        "http://localhost:8000",
    );
    changed
}

/// Remote Debug: the server (Settings › PHP › Servers) whose path mappings
/// apply to connections of this configuration; blank asks on each unknown
/// connection. A name that is no longer configured stays editable.
fn server_choice(ui: &mut egui::Ui, spec: &mut ConfigurationSpec, servers: &[String]) -> bool {
    let mut changed = false;
    let label = ui.label(crate::i18n::tr_static("Server (Settings › PHP › Servers)"));
    let selected = spec.php.server_name.trim().to_string();
    let missing = !selected.is_empty() && !servers.contains(&selected);
    let shown = if selected.is_empty() {
        crate::i18n::tr_static("<none: ask on incoming connection>").to_string()
    } else if missing {
        crate::i18n::tr_fmt("{name} (not configured)", &[("name", &selected)])
    } else {
        selected.clone()
    };
    egui::ComboBox::from_id_salt("php_remote_debug_server")
        .selected_text(shown)
        .width(FIELD_WIDTH)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(
                    selected.is_empty(),
                    crate::i18n::tr_static("<none: ask on incoming connection>"),
                )
                .clicked()
            {
                spec.php.server_name.clear();
                changed = true;
            }
            for name in servers {
                if ui.selectable_label(selected == *name, name).clicked() {
                    spec.php.server_name = name.clone();
                    changed = true;
                }
            }
            if missing && ui.selectable_label(true, &selected).clicked() {
                changed = true;
            }
        })
        .combo_labelled(&label);
    ui.end_row();
    changed
}

/// The PHP type's own fields; `true` when something changed.
pub(super) fn fields(
    ui: &mut egui::Ui,
    spec: &mut ConfigurationSpec,
    interpreters: &[String],
    php_servers: &[String],
    behat_discovery: Option<&rustphp_test::php::behat::Discovery>,
) -> bool {
    let mut changed = false;
    egui::Grid::new("php_configuration_options")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| match spec.kind {
            ConfigurationType::PhpScript => {
                changed |= text_row(
                    ui,
                    "File",
                    &mut spec.target,
                    "index.php or an absolute path",
                );
                changed |= arguments_row(ui, spec, "Arguments");
                changed |= interpreter_rows(ui, spec, interpreters);
                changed |= xdebug_rows(ui, spec);
            }
            ConfigurationType::PhpConsole => {
                ui.label(crate::i18n::tr_static("Console"));
                let current = rustphp_project::php_run::CONSOLE_TOOLS
                    .iter()
                    .find(|(id, _, _)| *id == spec.php.console_tool)
                    .map_or("Custom script", |(_, name, _)| *name);
                egui::ComboBox::from_id_salt("php_console_tool")
                    .selected_text(crate::i18n::tr_static(current))
                    .show_ui(ui, |ui| {
                        for (id, name, _) in rustphp_project::php_run::CONSOLE_TOOLS {
                            if ui
                                .selectable_label(spec.php.console_tool == *id, crate::i18n::tr_static(name))
                                .clicked()
                            {
                                spec.php.console_tool = (*id).into();
                                changed = true;
                            }
                        }
                        if ui
                            .selectable_label(spec.php.console_tool.is_empty(), crate::i18n::tr_static("Custom script"))
                            .clicked()
                        {
                            spec.php.console_tool.clear();
                            changed = true;
                        }
                    })
                    .combo_named(crate::i18n::tr_static("Console"));
                ui.end_row();
                let default = rustphp_project::php_run::console_default(&spec.php.console_tool);
                changed |= text_row(
                    ui,
                    "Script",
                    &mut spec.php.console_script,
                    if default.is_empty() { "path to the console" } else { default },
                );
                changed |= text_row(ui, "Command", &mut spec.target, "cache:clear, plugin list, cr");
                changed |= arguments_row(ui, spec, "Arguments");
                changed |= interpreter_rows(ui, spec, interpreters);
                changed |= xdebug_rows(ui, spec);
            }
            ConfigurationType::Artisan => {
                changed |= text_row(ui, "Artisan script", &mut spec.php.console_script, "artisan");
                changed |= text_row(ui, "Command", &mut spec.target, "route:list, migrate, make:model");
                changed |= arguments_row(ui, spec, "Arguments");
                ui.label(crate::i18n::tr_static("Sail"));
                changed |= ui
                    .checkbox(
                        &mut spec.php.sail,
                        crate::i18n::tr_static("Run through Laravel Sail (vendor/bin/sail artisan …)"),
                    )
                    .changed();
                ui.end_row();
                if !spec.php.sail {
                    changed |= interpreter_rows(ui, spec, interpreters);
                    changed |= xdebug_rows(ui, spec);
                }
            }
            ConfigurationType::PhpBuiltInServer => {
                changed |= text_row(ui, "Host", &mut spec.host, "localhost");
                ui.label(crate::i18n::tr_static("Port"));
                changed |= ui
                    .add(egui::DragValue::new(&mut spec.port).range(1..=65535))
                    .changed();
                ui.end_row();
                changed |= text_row(
                    ui,
                    "Document root",
                    &mut spec.php.document_root,
                    "blank: the working directory",
                );
                changed |= text_row(
                    ui,
                    "Router script",
                    &mut spec.php.router_script,
                    "optional, e.g. public/router.php",
                );
                changed |= interpreter_rows(ui, spec, interpreters);
                changed |= xdebug_rows(ui, spec);
                ui.label(crate::i18n::tr_static("On start"));
                changed |= ui
                    .checkbox(&mut spec.php.open_in_browser, crate::i18n::tr_static("Open in browser"))
                    .changed();
                ui.end_row();
                if spec.php.open_in_browser {
                    changed |= text_row(
                        ui,
                        "Browser profile",
                        &mut spec.php.browser,
                        "blank: Settings › Tools › Web Browsers default",
                    );
                }
            }
            ConfigurationType::Behat => {
                changed |= text_row(ui, "Test scope", &mut spec.target, "blank: all; a feature file, directory or scenario id");
                changed |= text_row(ui, "Configuration file", &mut spec.php.test_configuration, "blank: Behat auto-discovery");
                // A previous config snapshot must never supply choices for an
                // edited configuration path, even within this same frame.
                let discovery = behat_discovery.filter(|d| d.requested == spec.php.test_configuration);
                let profiles: Vec<String> = discovery.map(|d| d.profiles.keys().cloned().collect()).unwrap_or_default();
                changed |= behat_choice(ui, "Behat profile", &mut spec.php.behat_profile, &profiles);
                let suites = discovery.map(|d| d.suites(&spec.php.behat_profile)).unwrap_or_default();
                changed |= behat_choice(ui, "Test suite", &mut spec.php.test_suite, &suites);
                if let Some(discovery) = discovery {
                    for warning in &discovery.unknown { ui.label(egui::RichText::new(crate::i18n::tr(warning)).small()); ui.end_row(); }
                }
                changed |= arguments_row(ui, spec, "Test runner options");
                changed |= interpreter_rows(ui, spec, interpreters);
            }
            ConfigurationType::Codeception => {
                changed |= text_row(ui, "Test scope", &mut spec.target, "blank: all; a directory, file or test id (tests/Unit/FooCest.php::FooCest::tryIt)");
                changed |= text_row(ui, "Configuration file", &mut spec.php.test_configuration, "blank: Test Frameworks default / codeception.yml");
                changed |= text_row(ui, "Test suite", &mut spec.php.test_suite, "Unit, Functional, Acceptance");
                changed |= text_row(ui, "Groups", &mut spec.php.test_groups, "comma separated (-g)");
                changed |= arguments_row(ui, spec, "Test runner options");
                changed |= interpreter_rows(ui, spec, interpreters);
            }
            ConfigurationType::PhpSpec => {
                changed |= text_row(ui, "Test scope", &mut spec.target, "blank: all; a spec directory, file or example id");
                changed |= text_row(ui, "Configuration file", &mut spec.php.test_configuration, "blank: Test Frameworks default / phpspec.yml");
                changed |= arguments_row(ui, spec, "Test runner options");
                changed |= interpreter_rows(ui, spec, interpreters);
            }
            ConfigurationType::Infection => {
                changed |= text_row(ui, "Source filter", &mut spec.target, "blank: all; files or directories to mutate (--filter)");
                changed |= text_row(ui, "Configuration file", &mut spec.php.test_configuration, "blank: Test Frameworks default / infection.json5");
                changed |= arguments_row(ui, spec, "Infection options");
                changed |= interpreter_rows(ui, spec, interpreters);
            }
            ConfigurationType::PhpUnit | ConfigurationType::Pest => {
                changed |= text_row(
                    ui,
                    "Test scope",
                    &mut spec.target,
                    "blank: all; a directory, file or test id (tests/Unit/FooTest.php::App\\FooTest::testBar)",
                );
                changed |= text_row(
                    ui,
                    "Configuration file",
                    &mut spec.php.test_configuration,
                    "blank: Test Frameworks default / phpunit.xml(.dist)",
                );
                changed |= text_row(ui, "Bootstrap file", &mut spec.php.test_bootstrap, "optional");
                changed |= text_row(ui, "Groups", &mut spec.php.test_groups, "comma separated (--group)");
                if spec.kind == ConfigurationType::PhpUnit {
                    changed |= text_row(ui, "Test suite", &mut spec.php.test_suite, "--testsuite");
                }
                changed |= arguments_row(ui, spec, "Test runner options");
                changed |= interpreter_rows(ui, spec, interpreters);
            }
            ConfigurationType::PhpWebPage => {
                changed |= server_rows(ui, spec);
                changed |= text_row(ui, "Start URL", &mut spec.target, "/index.php");
                changed |= text_row(
                    ui,
                    "Browser profile",
                    &mut spec.php.browser,
                    "blank: Settings › Tools › Web Browsers default",
                );
                changed |= text_row(ui, "Xdebug IDE key", &mut spec.php.ide_key, "RUSTPHP");
            }
            ConfigurationType::PhpHttpRequest => {
                ui.label(
                    egui::RichText::new(crate::i18n::tr_static("Legacy type: HTTP Client .http files are preferred"))
                        .small(),
                );
                ui.end_row();
                changed |= server_rows(ui, spec);
                changed |= text_row(ui, "Method", &mut spec.php.method, "GET");
                changed |= text_row(ui, "URL", &mut spec.target, "/api/items");
                changed |= text_row(ui, "Query", &mut spec.php.query, "a=1&b=2");
                ui.label(crate::i18n::tr_static("Request body"));
                changed |= ui
                    .add(
                        egui::TextEdit::multiline(&mut spec.php.body)
                            .desired_width(FIELD_WIDTH)
                            .desired_rows(3),
                    )
                    .changed();
                ui.end_row();
                changed |= text_row(ui, "Xdebug IDE key", &mut spec.php.ide_key, "RUSTPHP");
            }
            ConfigurationType::PhpRemoteDebug => {
                changed |= server_choice(ui, spec, php_servers);
                ui.label(crate::i18n::tr_static("Connections"));
                changed |= ui
                    .checkbox(
                        &mut spec.php.filter_by_ide_key,
                        crate::i18n::tr_static("Filter debug connection by IDE key"),
                    )
                    .changed();
                ui.end_row();
                changed |= text_row(ui, "IDE key (session id)", &mut spec.php.ide_key, "RUSTPHP");
                ui.label(egui::RichText::new(crate::i18n::tr_static("DBGp proxy")).strong());
                ui.label(
                    egui::RichText::new(crate::i18n::tr_static(
                        "Registered with the proxy when debugging starts",
                    ))
                    .small(),
                );
                ui.end_row();
                changed |= text_row(
                    ui,
                    "Proxy host",
                    &mut spec.php.proxy_host,
                    "blank: no proxy; e.g. debug-proxy",
                );
                ui.label(crate::i18n::tr_static("Proxy port"));
                let mut port = if spec.php.proxy_port == 0 {
                    rustphp_project::php_run::DBGP_PROXY_PORT
                } else {
                    spec.php.proxy_port
                };
                if ui
                    .add(egui::DragValue::new(&mut port).range(1..=65535))
                    .changed()
                {
                    spec.php.proxy_port = port;
                    changed = true;
                }
                ui.end_row();
                changed |= text_row(
                    ui,
                    "Proxy IDE key",
                    &mut spec.php.proxy_ide_key,
                    "blank: the IDE key above",
                );
            }
            _ => {}
        });
    if let Err(problem) = spec.validate() {
        ui.label(egui::RichText::new(problem).small());
    }
    changed
}

/// Keep manual selection available for dynamic configurations without claiming
/// it was discovered. Blank always delegates defaults to Behat itself.
fn behat_choice(ui: &mut egui::Ui, label: &str, selected: &mut String, choices: &[String]) -> bool {
    let accessible_label = ui.label(crate::i18n::tr(label));
    let mut changed = false;
    ui.horizontal(|ui| {
        changed |= ui
            .add(egui::TextEdit::singleline(selected).desired_width(170.0))
            .changed();
        egui::ComboBox::from_id_salt(label)
            .selected_text(crate::i18n::tr_static("Discover"))
            .show_ui(ui, |ui| {
                changed |= ui
                    .selectable_value(selected, String::new(), crate::i18n::tr_static("Default"))
                    .changed();
                for choice in choices {
                    changed |= ui
                        .selectable_value(selected, choice.clone(), choice)
                        .changed();
                }
            })
            .combo_labelled(&accessible_label);
    });
    ui.end_row();
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpreter_choice_labels() {
        let mut spec = ConfigurationSpec::new(ConfigurationType::PhpScript);
        assert_eq!(
            interpreter_choice(&spec),
            crate::i18n::tr_static(PROJECT_DEFAULT)
        );
        spec.executable = "/usr/bin/php8.4".into();
        assert_eq!(
            interpreter_choice(&spec),
            crate::i18n::tr_fmt(
                "Executable: {path}",
                &[("path", &spec.executable.display())]
            )
        );
        spec.php.interpreter_id = "PHP 8.4".into();
        assert_eq!(interpreter_choice(&spec), "PHP 8.4");
        // User-supplied interpreter names are identifiers, even if they match a UI key.
        spec.php.interpreter_id = "Project Default".into();
        assert_eq!(interpreter_choice(&spec), "Project Default");
        assert_eq!(spec.executable, PathBuf::from("/usr/bin/php8.4"));
    }

    #[test]
    fn directives_parse_with_or_without_the_d_prefix() {
        let parsed =
            parse_directives("memory_limit=1G\n\n-d display_errors = stderr\nshort_open_tag");
        assert_eq!(
            parsed
                .iter()
                .map(|d| (d.name.as_str(), d.value.as_str()))
                .collect::<Vec<_>>(),
            [
                ("memory_limit", "1G"),
                ("display_errors", "stderr"),
                ("short_open_tag", "")
            ]
        );
    }

    fn rendered_labels(kind: ConfigurationType) -> Vec<String> {
        let ctx = egui::Context::default();
        let mut spec = ConfigurationSpec::new(kind);
        let mut texts = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                fields(ui, &mut spec, &[], &[], None);
            });
            // No renderer frees the font atlas in this headless fixture.
            output.textures_delta.clear();
            texts.clear();
            for clipped in &output.shapes {
                collect_text(&clipped.shape, &mut texts);
            }
        }
        texts
    }

    fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_text(s, out)),
            _ => {}
        }
    }

    #[test]
    fn every_php_test_configuration_type_has_its_own_fields() {
        for (kind, expected) in [
            (
                ConfigurationType::PhpUnit,
                &[
                    "Test scope",
                    "Configuration file",
                    "Bootstrap file",
                    "Groups",
                    "Test suite",
                ][..],
            ),
            (
                ConfigurationType::Pest,
                &["Test scope", "Configuration file", "Groups"],
            ),
            (
                ConfigurationType::Codeception,
                &[
                    "Test scope",
                    "Configuration file",
                    "Test suite",
                    "Groups",
                    "Test runner options",
                ],
            ),
            (
                ConfigurationType::Behat,
                &[
                    "Test scope",
                    "Configuration file",
                    "Behat profile",
                    "Test suite",
                ],
            ),
            (
                ConfigurationType::PhpSpec,
                &["Test scope", "Configuration file", "Test runner options"],
            ),
            (
                ConfigurationType::Infection,
                &["Source filter", "Configuration file", "Infection options"],
            ),
        ] {
            let labels = rendered_labels(kind);
            for label in expected {
                let label = crate::i18n::tr(label);
                assert!(
                    labels.iter().any(|l| l.as_str() == label.as_ref()),
                    "{kind:?} lacks {label}: {labels:?}"
                );
            }
            assert!(
                labels
                    .iter()
                    .any(|l| l.contains("PHP interpreter") || l.contains("Interpreter")),
                "{kind:?}: {labels:?}"
            );
        }
    }
}
