//! Advanced scheme controls; called from the existing Color Scheme page.
use crate::a11y::AccessibleCombo;
use egui::Ui;
use rustphp_highlight::{ColorScheme, HighlightTag, Rgb};
use std::io::Read;
use std::path::Path;

#[derive(Default)]
pub(super) struct State {
    pub path: String,
    pub message: String,
}

/// The scheme document of an `.icls`, `.jar` or JSON file (bounded; the
/// first `.icls` member of a JAR).
fn read_source(path: &Path) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    let maximum = if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("jar"))
    {
        8 * 1024 * 1024
    } else {
        1024 * 1024
    };
    std::fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(maximum + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > maximum {
        return Err("Scheme exceeds 1 MiB".into());
    }
    if bytes.starts_with(b"PK") {
        let archive = crate::data_archive::Archive::parse(bytes)?;
        let mut schemes: Vec<_> = archive
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.safe && entry.name.ends_with(".icls") && entry.size <= 1024 * 1024
            })
            .map(|(index, entry)| (entry.name.clone(), index))
            .collect();
        schemes.sort();
        let (_, index) = schemes
            .first()
            .ok_or("JAR contains no bounded .icls color scheme")?;
        bytes = archive.member(*index)?;
    }
    Ok(bytes)
}

pub(super) fn load(path: &Path) -> Result<ColorScheme, String> {
    let bytes = read_source(path)?;
    let scheme: ColorScheme = if bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'<') {
        import_icls(std::str::from_utf8(&bytes).map_err(|e| e.to_string())?)?
    } else {
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
    };
    if scheme.name.trim().is_empty() || scheme.name.len() > 128 {
        return Err("Invalid scheme name".into());
    }
    if scheme.styles.len() > 256 || scheme.inherits.len() > 256 || scheme.context_colors.len() > 128
    {
        return Err("Scheme has too many attributes".into());
    }
    let mut validated = scheme.clone();
    validated.inherits.clear();
    for (tag, parent) in &scheme.inherits {
        if !validated.inherit_style(*tag, *parent) {
            return Err("Cyclic or overly deep attribute inheritance".into());
        }
    }
    Ok(scheme)
}
/// What importing an IntelliJ/rustphp `.icls` or `.jar` scheme applies:
/// used by the Windows acceptance pack on schemes exported from rustphp.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SchemeImportReport {
    pub name: String,
    pub parent: String,
    pub dark: bool,
    /// `option` entries under `<attributes>`.
    pub attribute_keys: usize,
    /// Applied PHP, PHPDoc, Blade and Twig keys (`PHP_*`, `BLADE_*`, …).
    pub php_keys: Vec<String>,
    /// Applied general (inspection, `DEFAULT_*`) and Python keys.
    pub general_keys: usize,
    /// Applied language-default `DEFAULT_*` keys (also counted in
    /// `general_keys`); PHP keys the scheme leaves unset inherit them.
    pub default_keys: Vec<String>,
    /// Keys RustPHP has no attribute for (other languages, plugins).
    pub ignored_keys: Vec<String>,
    /// PHP styles survive export to `.icls` and import again unchanged.
    pub php_round_trip: bool,
}

/// Imports `path` like Settings › Color Scheme › Import scheme… and reports
/// which attribute keys were applied. JSON schemes are refused: only
/// IntelliJ formats carry external keys.
pub fn import_report(path: &Path) -> Result<SchemeImportReport, String> {
    let bytes = read_source(path)?;
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'<') {
        return Err("Not an IntelliJ .icls color scheme".into());
    }
    let source = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    let scheme = load(path)?;
    let document = roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 8192,
        },
    )
    .map_err(|e| e.to_string())?;
    let root = document.root_element();
    let keys: Vec<&str> = root
        .children()
        .filter(|node| node.has_tag_name("attributes"))
        .flat_map(|attributes| attributes.children())
        .filter(|node| node.has_tag_name("option"))
        .filter_map(|option| option.attribute("name"))
        .collect();
    let mut report = SchemeImportReport {
        name: scheme.name.clone(),
        parent: root.attribute("parent_scheme").unwrap_or("Darcula").into(),
        dark: scheme.dark,
        attribute_keys: keys.len(),
        php_keys: Vec::new(),
        general_keys: 0,
        default_keys: Vec::new(),
        ignored_keys: Vec::new(),
        php_round_trip: true,
    };
    let reimported = import_icls(&export_icls(&scheme))?;
    for key in keys {
        if let Some(tag) = rustphp_highlight::php_attribute_tag(key) {
            report.php_keys.push(key.into());
            report.php_round_trip &= reimported.style(tag) == scheme.style(tag);
        } else if rustphp_highlight::default_attribute_key(key).is_some() {
            report.default_keys.push(key.into());
            report.general_keys += 1;
        } else if external_key_tag(key).is_some()
            || scheme.general_attribute_style(key).is_some()
            || scheme.python_attribute_style(key).is_some()
        {
            report.general_keys += 1;
        } else {
            report.ignored_keys.push(key.into());
        }
    }
    // Keys the scheme leaves unset may inherit `DEFAULT_*` values: they
    // must survive the round trip too.
    report.php_round_trip &= rustphp_highlight::PHP_ATTRIBUTE_KEYS
        .iter()
        .all(|(_, tag, _)| reimported.style(*tag) == scheme.style(*tag));
    Ok(report)
}

pub(super) fn save(path: &Path, scheme: &ColorScheme) -> Result<(), String> {
    let bytes = if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("jar"))
    {
        stored_jar(&export_icls(scheme))?
    } else if path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("icls"))
    {
        export_icls(scheme).into_bytes()
    } else {
        serde_json::to_vec_pretty(scheme).map_err(|e| e.to_string())?
    };
    if bytes.len() > 1024 * 1024 {
        return Err("Scheme exceeds 1 MiB".into());
    }
    std::fs::write(path, bytes).map_err(|e| e.to_string())
}
fn color(ui: &mut Ui, label: &str, value: &mut Rgb) {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut rgb = [value.0, value.1, value.2];
        if ui.color_edit_button_srgb(&mut rgb).changed() {
            *value = Rgb(rgb[0], rgb[1], rgb[2]);
        }
    });
}

pub(super) fn show(
    ui: &mut Ui,
    scheme: &mut ColorScheme,
    tag: Option<HighlightTag>,
    state: &mut State,
) {
    ui.collapsing("Effects, inheritance and scheme files",|ui|{
        if let Some(tag)=tag {
            let mut style=scheme.style(tag);
            let mut changed=false;
            changed|=ui.checkbox(&mut style.wave,"Wave underline").changed();
            changed|=ui.checkbox(&mut style.bold_underline,"Bold underline").changed();
            changed|=ui.checkbox(&mut style.strikeout,"Strikeout").changed();
            changed|=ui.checkbox(&mut style.border,"Border").changed();
            let mut effect=style.effect_color.unwrap_or(scheme.editor.foreground);
            let old=effect;color(ui,"Effect color",&mut effect);
            if effect!=old{style.effect_color=Some(effect);changed=true;}
            if changed{scheme.inherits.remove(&tag);scheme.styles.insert(tag,style);}
            let mut tags:Vec<_>=scheme.styles.keys().copied().collect();
            tags.extend(rustphp_highlight::PYTHON_ATTRIBUTE_KEYS.iter().map(|(_,tag)|*tag));tags.sort();tags.dedup();
            let current=scheme.inherits.get(&tag).copied();
            egui::ComboBox::from_id_salt("scheme_inherit").selected_text(current.map(|tag|format!("Inherit {tag:?}")).unwrap_or_else(||"Language default / explicit style".into())).show_ui(ui,|ui|{
                if ui.selectable_label(current.is_none(),"Explicit style").clicked(){scheme.inherits.remove(&tag);}
                for parent in tags {if parent!=tag && ui.selectable_label(current==Some(parent),format!("{parent:?}")).clicked() && !scheme.inherit_style(tag,parent){state.message="Inheritance would form a cycle".into();}}
            }).combo_named(crate::i18n::tr_static("Inherit style"));
            if ui.button("Restore language default").clicked(){scheme.reset_style(tag);}
        }
        ui.horizontal(|ui|{ui.text_edit_singleline(&mut state.path);
            if ui.button("Import scheme…").clicked(){match load(Path::new(state.path.trim())).and_then(install_import){Ok(imported)=>{*scheme=imported;state.message="Scheme imported; Apply selects it".into();},Err(error)=>state.message=error}}
            if ui.button("Export scheme…").clicked(){state.message=match save(Path::new(state.path.trim()),scheme){Ok(())=>"Scheme exported".into(),Err(error)=>error};}
        });
        ui.label("Import/export IntelliJ .icls, .jar color-scheme archives or portable JSON. For multi-scheme JARs, the first .icls member in filename order is imported; archive members are never extracted to disk.");
        ui.label(&state.message);
    });
    ui.collapsing("Editor, debugger, diff and VCS colors", |ui| {
        color(ui, "Background", &mut scheme.editor.background);
        color(ui, "Foreground", &mut scheme.editor.foreground);
        color(ui, "Selection", &mut scheme.editor.selection);
        color(ui, "Added line", &mut scheme.editor.added_line);
        color(ui, "Modified line", &mut scheme.editor.modified_line);
        color(ui, "Deleted line", &mut scheme.editor.deleted_line);
        color(ui, "Execution / caret row", &mut scheme.editor.caret_row);
        for key in [
            "console.background",
            "console.selection",
            "console.search",
            "console.search.current",
            "console.text",
            "console.stderr",
            "console.system",
            "console.link",
            "debugger.execution",
            "vcs.added",
            "vcs.modified",
            "vcs.deleted",
            "file.unmodified",
            "file.added",
            "file.deleted",
            "file.renamed",
            "file.conflicted",
            "file.ignored",
            "file.modified",
            "file.untracked",
            "diff.inserted",
            "diff.deleted",
        ] {
            let fallback = crate::diff_view::diff_color_default(key)
                .map_or(scheme.editor.foreground, |[r, g, b]| Rgb(r, g, b));
            let mut value = scheme.context_color(key, fallback);
            let old = value;
            color(ui, key, &mut value);
            if old != value {
                scheme.context_colors.insert(key.into(), value);
            }
        }
    });
}

fn import_icls(source: &str) -> Result<ColorScheme, String> {
    let document = roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 8192,
        },
    )
    .map_err(|e| e.to_string())?;
    let root = document.root_element();
    if root.tag_name().name() != "scheme" {
        return Err("Expected a scheme document".into());
    }
    let base = root.attribute("parent_scheme").unwrap_or("Darcula");
    let mut scheme = ColorScheme::by_name(base)
        .or_else(|| {
            match base {
                "Default" => ColorScheme::by_name("IntelliJ Light"),
                // The new UI's default dark scheme (reference-ide 2023.3+) extends Darcula.
                "Dark" => ColorScheme::by_name("Darcula"),
                _ => None,
            }
        })
        .ok_or("Unknown parent scheme")?;
    scheme.name = root.attribute("name").unwrap_or("Imported").into();
    let parent = scheme.clone();
    let options: Vec<_> = root
        .children()
        .filter(|node| node.has_tag_name("attributes"))
        .flat_map(|attributes| attributes.children())
        .filter(|node| node.has_tag_name("option"))
        .filter_map(|option| Some((option.attribute("name")?, option)))
        .collect();
    // Language defaults first: language keys set by the scheme override them.
    let mut defaults = std::collections::BTreeMap::new();
    for (key, option) in &options {
        let Some((generic, _)) = rustphp_highlight::default_attribute_key(key) else {
            continue;
        };
        if option.attribute("baseAttributes").is_some() {
            continue;
        }
        let start = generic.map_or_else(rustphp_highlight::TextStyle::default, |tag| {
            scheme.unlayered_style(tag)
        });
        let style = read_style(*option, start)?;
        if let Some(tag) = generic {
            scheme.inherits.remove(&tag);
            scheme.styles.insert(tag, style);
        }
        defaults.insert(*key, style);
    }
    for (key, option) in &options {
        if rustphp_highlight::default_attribute_key(key).is_some() {
            continue;
        }
        let python = scheme.python_attribute_style(key).is_some();
        let general = !python && scheme.general_attribute_style(key).is_some();
        let found = scheme
            .python_attribute_style(key)
            .or_else(|| scheme.general_attribute_style(key))
            .or_else(|| scheme.php_attribute_style(key));
        let Some(style) = found else {
            continue;
        };
        if let Some(base_key) = option.attribute("baseAttributes") {
            let Some(tag) = external_key_tag(key) else {
                continue;
            };
            if let Some(parent) = external_key_tag(base_key) {
                if !scheme.inherit_style(tag, parent) {
                    return Err("Cyclic inherited attributes".into());
                }
            } else if let Some(style) = defaults.get(base_key) {
                // A language default RustPHP has no generic attribute for.
                scheme.inherits.remove(&tag);
                scheme.styles.insert(tag, *style);
            }
            continue;
        }
        let style = read_style(*option, style)?;
        if python {
            scheme.set_python_attribute_style(key, style);
        } else if general {
            scheme.set_general_attribute_style(key, style);
        } else {
            scheme.set_php_attribute_style(key, style);
        }
    }
    // reference-ide's fallback chain: a PHP, PHPDoc or Twig key the scheme leaves
    // unset inherits its `DEFAULT_*` base, unless the parent scheme gives the
    // key its own style (the PHP plugin's scheme overlays).
    let set_by_scheme = |tag: rustphp_highlight::HighlightTag| {
        options
            .iter()
            .any(|(key, _)| rustphp_highlight::php_attribute_tag(key) == Some(tag))
    };
    for (key, generic, dependents) in rustphp_highlight::DEFAULT_ATTRIBUTE_KEYS {
        let Some(style) = defaults.get(key) else {
            continue;
        };
        for &tag in *dependents {
            if set_by_scheme(tag) {
                continue;
            }
            match generic {
                Some(base) if parent.unlayered_style(tag) == parent.unlayered_style(*base) => {
                    scheme.inherits.remove(&tag);
                    if !scheme.inherit_style(tag, *base) {
                        return Err("Cyclic inherited attributes".into());
                    }
                }
                Some(_) => {}
                None => {
                    scheme.inherits.remove(&tag);
                    scheme.styles.insert(tag, *style);
                }
            }
        }
    }
    Ok(scheme)
}

/// Overlays an attribute option's `<value>` fields on `style`.
fn read_style(
    option: roxmltree::Node,
    mut style: rustphp_highlight::TextStyle,
) -> Result<rustphp_highlight::TextStyle, String> {
    for field in option
        .children()
        .filter(|node| node.has_tag_name("value"))
        .flat_map(|value| value.children())
        .filter(|node| node.has_tag_name("option"))
    {
        let value = field.attribute("value").unwrap_or("");
        match field.attribute("name").unwrap_or("") {
            "FOREGROUND" => style.fg = Some(hex(value)?),
            "BACKGROUND" => style.bg = Some(hex(value)?),
            "EFFECT_COLOR" => style.effect_color = Some(hex(value)?),
            "FONT_TYPE" => {
                let flags = value.parse::<u8>().map_err(|e| e.to_string())?;
                style.bold = flags & 1 != 0;
                style.italic = flags & 2 != 0;
            }
            "EFFECT_TYPE" => {
                style.underline = false;
                style.bold_underline = false;
                style.wave = false;
                style.strikeout = false;
                style.border = false;
                match value {
                    "0" => style.border = true,
                    "1" => style.underline = true,
                    "2" => style.wave = true,
                    "3" => style.strikeout = true,
                    "4" => style.bold_underline = true,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(style)
}

/// Tag of a Python (`PY.*`), general, PHP (`PHP_*`) or language-default
/// (`DEFAULT_*`) external attribute key.
fn external_key_tag(key: &str) -> Option<HighlightTag> {
    rustphp_highlight::PYTHON_ATTRIBUTE_KEYS
        .iter()
        .find(|(name, _)| *name == key)
        .map(|(_, tag)| *tag)
        .or_else(|| rustphp_highlight::general_attribute_tag(key))
        .or_else(|| rustphp_highlight::php_attribute_tag(key))
        .or_else(|| rustphp_highlight::default_attribute_tag(key))
}
fn hex(value: &str) -> Result<Rgb, String> {
    if value.is_empty() || value.len() > 6 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("Invalid RGB value".into());
    }
    u32::from_str_radix(value, 16)
        .map(Rgb::hex)
        .map_err(|e| e.to_string())
}
fn xml(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn export_icls(scheme: &ColorScheme) -> String {
    let mut out = format!(
        "<scheme name=\"{}\" parent_scheme=\"{}\" version=\"142\"><attributes>",
        xml(&scheme.name),
        if scheme.dark { "Darcula" } else { "Default" }
    );
    let keys = rustphp_highlight::DEFAULT_ATTRIBUTE_KEYS
        .iter()
        .filter_map(|(key, tag, _)| Some((*key, (*tag)?)))
        .chain(rustphp_highlight::PYTHON_ATTRIBUTE_KEYS.iter().copied())
        .chain(
            rustphp_highlight::GENERAL_ATTRIBUTE_KEYS
                .iter()
                .map(|(key, tag, _)| (*key, *tag)),
        )
        .chain(
            rustphp_highlight::PHP_ATTRIBUTE_KEYS
                .iter()
                .map(|(key, tag, _)| (*key, *tag)),
        );
    for (key, tag) in keys {
        let style = scheme.style(tag);
        out.push_str(&format!("<option name=\"{key}\"><value>"));
        for (name, color) in [
            ("FOREGROUND", style.fg),
            ("BACKGROUND", style.bg),
            ("EFFECT_COLOR", style.effect_color),
        ] {
            if let Some(Rgb(r, g, b)) = color {
                out.push_str(&format!(
                    "<option name=\"{name}\" value=\"{r:02x}{g:02x}{b:02x}\"/>"
                ));
            }
        }
        out.push_str(&format!(
            "<option name=\"FONT_TYPE\" value=\"{}\"/>",
            u8::from(style.bold) + 2 * u8::from(style.italic)
        ));
        if style.wave || style.strikeout || style.border || style.underline || style.bold_underline
        {
            let effect = if style.bold_underline {
                4
            } else if style.wave {
                2
            } else if style.strikeout {
                3
            } else if style.border {
                0
            } else {
                1
            };
            out.push_str(&format!(
                "<option name=\"EFFECT_TYPE\" value=\"{effect}\"/>"
            ));
        }
        out.push_str("</value></option>");
    }
    out.push_str("</attributes></scheme>");
    out
}

fn install_import(mut scheme: ColorScheme) -> Result<ColorScheme, String> {
    if scheme.name.contains(['/', '\\', '\0']) || matches!(scheme.name.as_str(), "." | "..") {
        return Err("Scheme name cannot contain a path".into());
    }
    if ColorScheme::builtin_names().contains(&scheme.name.as_str()) {
        scheme.name.push_str(" Imported");
    }
    let directory = rustphp_settings::Settings::config_dir().join("colors");
    std::fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    save(&directory.join(format!("{}.json", scheme.name)), &scheme)?;
    Ok(scheme)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unset_diff_keys_fall_back_to_viewer_defaults() {
        use crate::diff_view::{diff_color_default, DIFF_DELETED, DIFF_INSERTED};
        assert_eq!(diff_color_default("diff.inserted"), Some(DIFF_INSERTED.1));
        assert_eq!(diff_color_default("diff.deleted"), Some(DIFF_DELETED.1));
        assert_eq!(diff_color_default("vcs.added"), None);
        let scheme = ColorScheme::darcula();
        let [r, g, b] = DIFF_INSERTED.1;
        assert_eq!(
            scheme.context_color("diff.inserted", Rgb(r, g, b)),
            Rgb(r, g, b)
        );
    }
    #[test]
    fn actual_json_files_roundtrip_all_effects_inheritance_and_context_colors() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("custom.jar.json");
        let mut scheme = ColorScheme::darcula();
        scheme.name = "Custom".into();
        let mut style = scheme.style(HighlightTag::String);
        style.wave = true;
        style.border = true;
        style.strikeout = true;
        style.effect_color = Some(Rgb::hex(0x123456));
        scheme.styles.insert(HighlightTag::String, style);
        assert!(scheme.inherit_style(HighlightTag::Bytes, HighlightTag::String));
        scheme
            .context_colors
            .insert("console.stderr".into(), Rgb::hex(0x654321));
        save(&path, &scheme).unwrap();
        assert_eq!(load(&path).unwrap(), scheme);
    }
    #[test]
    fn import_report_lists_applied_php_and_ignored_keys() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Exported.icls");
        std::fs::write(
            &path,
            r#"<scheme name="Exported" version="142" parent_scheme="Darcula"><attributes><option name="PHP_VAR"><value><option name="FOREGROUND" value="abcdef"/></value></option><option name="PHP_THIS_VAR" baseAttributes="PHP_KEYWORD"/><option name="WARNING_ATTRIBUTES"><value><option name="BACKGROUND" value="5e5339"/></value></option><option name="DEFAULT_KEYWORD"><value><option name="FOREGROUND" value="cc7832"/></value></option><option name="RUBY_SYMBOL"><value><option name="FOREGROUND" value="123456"/></value></option></attributes></scheme>"#,
        )
        .unwrap();
        let report = import_report(&path).unwrap();
        assert_eq!(report.name, "Exported");
        assert!(report.dark);
        assert_eq!(report.attribute_keys, 5);
        assert_eq!(report.php_keys, ["PHP_VAR", "PHP_THIS_VAR"]);
        assert_eq!(report.general_keys, 2);
        assert_eq!(report.ignored_keys, ["RUBY_SYMBOL"]);
        assert_eq!(report.default_keys, ["DEFAULT_KEYWORD"]);
        assert!(report.php_round_trip);
        std::fs::write(
            &path,
            r#"<scheme name="NewUi" version="142" parent_scheme="Dark"><attributes/></scheme>"#,
        )
        .unwrap();
        let report = import_report(&path).unwrap();
        assert!(report.dark && report.attribute_keys == 0 && report.php_keys.is_empty());
        let json = directory.path().join("scheme.json");
        save(&json, &ColorScheme::darcula()).unwrap();
        assert!(import_report(&json).is_err());
    }
    #[test]
    fn php_keys_inherit_imported_language_defaults() {
        use rustphp_highlight::{HighlightTag as T, Rgb};
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("Defaults.icls");
        // Only the language defaults change: PHP and Twig keywords and
        // strings follow, like reference-ide's PHP_KEYWORD → DEFAULT_KEYWORD.
        std::fs::write(
            &path,
            r#"<scheme name="Defaults" version="142" parent_scheme="Darcula"><colors><option name="CARET_ROW_COLOR" value="323232"/></colors><attributes><option name="DEFAULT_KEYWORD"><value><option name="FOREGROUND" value="ff0088"/><option name="FONT_TYPE" value="1"/></value></option><option name="DEFAULT_STRING"><value><option name="FOREGROUND" value="00aa44"/></value></option><option name="DEFAULT_CONSTANT"><value><option name="FOREGROUND" value="112233"/></value></option></attributes></scheme>"#,
        )
        .unwrap();
        let scheme = load(&path).unwrap();
        let darcula = ColorScheme::darcula();
        for tag in [T::Keyword, T::PhpKeyword, T::TwigKeyword] {
            let style = scheme.unlayered_style(tag);
            assert_eq!(style.fg, Some(Rgb::hex(0xff0088)), "{tag:?}");
            assert!(style.bold, "{tag:?}");
        }
        for tag in [T::String, T::PhpString, T::TwigString] {
            assert_eq!(
                scheme.unlayered_style(tag).fg,
                Some(Rgb::hex(0x00aa44)),
                "{tag:?}"
            );
        }
        // No generic attribute: copied onto PHP_CONSTANT.
        assert_eq!(
            scheme.unlayered_style(T::PhpConstant).fg,
            Some(Rgb::hex(0x112233))
        );
        // The PHP scripting background layer still applies.
        assert_eq!(
            scheme.style(T::PhpKeyword).bg,
            darcula.style(T::PhpKeyword).bg
        );
        // Keys based on other defaults keep the parent's styles.
        for tag in [T::PhpVar, T::PhpNumber, T::PhpComment, T::PhpFunction] {
            assert_eq!(scheme.style(tag), darcula.style(tag), "{tag:?}");
        }
        let report = import_report(&path).unwrap();
        assert_eq!(
            report.default_keys,
            ["DEFAULT_KEYWORD", "DEFAULT_STRING", "DEFAULT_CONSTANT"]
        );
        assert!(report.ignored_keys.is_empty());
        assert!(report.php_round_trip);

        // Export and import again (ICLS and JAR): every PHP style survives.
        for name in ["Defaults-out.icls", "Defaults-out.jar"] {
            let out = directory.path().join(name);
            save(&out, &scheme).unwrap();
            let text = String::from_utf8_lossy(&std::fs::read(&out).unwrap()).to_string();
            if name.ends_with(".icls") {
                assert!(text.contains(r#"<option name="DEFAULT_KEYWORD"><value><option name="FOREGROUND" value="ff0088"/>"#), "{text}");
            }
            let again = load(&out).unwrap();
            for (key, tag, _) in rustphp_highlight::PHP_ATTRIBUTE_KEYS {
                assert_eq!(again.style(*tag), scheme.style(*tag), "{key}");
            }
            for (key, tag, _) in rustphp_highlight::DEFAULT_ATTRIBUTE_KEYS {
                if let Some(tag) = tag {
                    assert_eq!(again.style(*tag), scheme.style(*tag), "{key}");
                }
            }
        }

        // A language key set by the scheme wins over its default, and an
        // explicit `baseAttributes` on a default without a generic attribute
        // takes that default's style.
        std::fs::write(
            &path,
            r#"<scheme name="Defaults" version="142" parent_scheme="Darcula"><attributes><option name="DEFAULT_KEYWORD"><value><option name="FOREGROUND" value="ff0088"/></value></option><option name="PHP_KEYWORD"><value><option name="FOREGROUND" value="445566"/></value></option><option name="DEFAULT_LABEL"><value><option name="FOREGROUND" value="778899"/></value></option><option name="GOTO_LABEL" baseAttributes="DEFAULT_LABEL"/><option name="PHP_THIS_VAR" baseAttributes="DEFAULT_KEYWORD"/></attributes></scheme>"#,
        )
        .unwrap();
        let scheme = load(&path).unwrap();
        assert_eq!(
            scheme.unlayered_style(T::PhpKeyword).fg,
            Some(Rgb::hex(0x445566))
        );
        assert_eq!(
            scheme.unlayered_style(T::TwigKeyword).fg,
            Some(Rgb::hex(0xff0088))
        );
        assert_eq!(
            scheme.unlayered_style(T::PhpThis).fg,
            Some(Rgb::hex(0xff0088))
        );
        assert_eq!(
            scheme.unlayered_style(T::PhpGotoLabel).fg,
            Some(Rgb::hex(0x778899))
        );
    }

    #[test]
    fn php_keys_import_and_export_through_icls() {
        let source = r#"<scheme name="PhpCustom" parent_scheme="Darcula"><attributes><option name="PHP_VAR"><value><option name="FOREGROUND" value="abcdef"/><option name="FONT_TYPE" value="1"/></value></option><option name="PHP_THIS_VAR" baseAttributes="PHP_KEYWORD"/><option name="PHP_PARAMETER" baseAttributes="PHP_VAR"/></attributes></scheme>"#;
        let scheme = import_icls(source).unwrap();
        let var = scheme.style(HighlightTag::PhpVar);
        assert_eq!(var.fg, Some(Rgb::hex(0xabcdef)));
        assert!(var.bold);
        assert_eq!(
            scheme.style(HighlightTag::PhpThis),
            scheme.style(HighlightTag::PhpKeyword)
        );
        // Explicit baseAttributes overrides the canonical parent parameter style.
        assert_eq!(scheme.style(HighlightTag::PhpParameter).fg, var.fg);
        let exported = export_icls(&scheme);
        assert!(exported.contains(
            r#"<option name="PHP_VAR"><value><option name="FOREGROUND" value="abcdef"/>"#
        ));
        assert_eq!(
            import_icls(&exported).unwrap().style(HighlightTag::PhpVar),
            var
        );
    }
    #[test]
    fn general_error_and_warning_keys_import_and_export_through_icls() {
        let source = r#"<scheme name="Semantic" parent_scheme="Darcula"><attributes><option name="DEPRECATED_ATTRIBUTES"><value><option name="FOREGROUND" value="777777"/><option name="EFFECT_COLOR" value="777777"/><option name="EFFECT_TYPE" value="3"/></value></option><option name="WRONG_REFERENCES_ATTRIBUTES"><value><option name="FOREGROUND" value="ff3333"/><option name="EFFECT_TYPE" value="2"/></value></option><option name="NOT_USED_ELEMENT_ATTRIBUTES"><value><option name="FOREGROUND" value="606060"/></value></option><option name="WARNING_ATTRIBUTES"><value><option name="BACKGROUND" value="665500"/></value></option></attributes></scheme>"#;
        let scheme = import_icls(source).unwrap();
        let deprecated = scheme.style(HighlightTag::Deprecated);
        assert!(deprecated.strikeout);
        assert_eq!(deprecated.fg, Some(Rgb::hex(0x777777)));
        let unknown = scheme.style(HighlightTag::UnknownSymbol);
        assert_eq!(unknown.fg, Some(Rgb::hex(0xff3333)));
        assert!(unknown.wave);
        assert_eq!(
            scheme.style(HighlightTag::Unused).fg,
            Some(Rgb::hex(0x606060))
        );
        assert_eq!(
            scheme.style(HighlightTag::Warning).bg,
            Some(Rgb::hex(0x665500))
        );
        let exported = export_icls(&scheme);
        for key in [
            "NOT_USED_ELEMENT_ATTRIBUTES",
            "DEPRECATED_ATTRIBUTES",
            "WRONG_REFERENCES_ATTRIBUTES",
            "WARNING_ATTRIBUTES",
        ] {
            assert_eq!(
                exported
                    .matches(&format!("<option name=\"{key}\">"))
                    .count(),
                1
            );
        }
        let restored = import_icls(&exported).unwrap();
        for tag in [
            HighlightTag::Unused,
            HighlightTag::Deprecated,
            HighlightTag::UnknownSymbol,
            HighlightTag::Warning,
        ] {
            assert_eq!(restored.style(tag), scheme.style(tag), "{tag:?}");
        }
        // Untouched schemes still export reference-ide's strike-through default.
        let darcula = ColorScheme::by_name("Darcula").unwrap();
        assert!(export_icls(&darcula).contains(
            r#"<option name="DEPRECATED_ATTRIBUTES"><value><option name="FONT_TYPE" value="0"/><option name="EFFECT_TYPE" value="3"/>"#
        ));
    }
    #[test]
    fn canonical_parameter_style_is_independent_unless_import_declares_inheritance() {
        let parent = ColorScheme::by_name("Darcula").unwrap();
        let variable_only = import_icls(
            r#"<scheme name="VariableOnly" parent_scheme="Darcula"><attributes><option name="PHP_VAR"><value><option name="FOREGROUND" value="abcdef"/></value></option></attributes></scheme>"#,
        ).unwrap();
        assert_eq!(
            variable_only.style(HighlightTag::PhpVar).fg,
            Some(Rgb::hex(0xabcdef))
        );
        assert_eq!(
            variable_only.style(HighlightTag::PhpParameter),
            parent.style(HighlightTag::PhpParameter)
        );

        let independent = import_icls(
            r#"<scheme name="Independent" parent_scheme="Darcula"><attributes><option name="PHP_PARAMETER"><value><option name="FOREGROUND" value="123456"/></value></option><option name="PHP_VAR"><value><option name="FOREGROUND" value="abcdef"/></value></option></attributes></scheme>"#,
        ).unwrap();
        assert_eq!(
            independent.style(HighlightTag::PhpVar).fg,
            Some(Rgb::hex(0xabcdef))
        );
        assert_eq!(
            independent.style(HighlightTag::PhpParameter).fg,
            Some(Rgb::hex(0x123456))
        );
        let restored = import_icls(&export_icls(&independent)).unwrap();
        assert_eq!(
            restored.style(HighlightTag::PhpVar),
            independent.style(HighlightTag::PhpVar)
        );
        assert_eq!(
            restored.style(HighlightTag::PhpParameter),
            independent.style(HighlightTag::PhpParameter)
        );
    }
    #[test]
    fn actual_icls_import_and_export_preserve_external_key_effects() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("custom.icls");
        std::fs::write(&path,r#"<scheme name="Custom" parent_scheme="Darcula"><attributes><option name="PY.STRING.U"><value><option name="FOREGROUND" value="123456"/><option name="EFFECT_COLOR" value="654321"/><option name="EFFECT_TYPE" value="2"/><option name="FONT_TYPE" value="3"/></value></option></attributes></scheme>"#).unwrap();
        let scheme = load(&path).unwrap();
        let style = scheme.style(HighlightTag::String);
        assert_eq!(style.fg, Some(Rgb::hex(0x123456)));
        assert!(style.wave && style.bold && style.italic);
        assert_eq!(scheme.style(HighlightTag::FString), style);
        save(&path, &scheme).unwrap();
        assert_eq!(load(&path).unwrap().style(HighlightTag::String), style);
    }
    #[test]
    fn malformed_inheritance_and_external_entities_are_refused() {
        assert!(import_icls("<!DOCTYPE scheme [<!ENTITY x SYSTEM 'file:///etc/passwd'>]><scheme name='&x;' parent_scheme='Darcula'/>").is_err());
        assert!(import_icls("<not-a-scheme/>").is_err());
    }
}

fn stored_jar(xml: &str) -> Result<Vec<u8>, String> {
    if xml.len() > 1024 * 1024 {
        return Err("Scheme exceeds 1 MiB".into());
    }
    let name = b"colors/RustPHP.icls";
    let data = xml.as_bytes();
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb88320u32 & 0u32.wrapping_sub(crc & 1));
        }
    }
    let crc = !crc;
    fn u16le(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }
    fn u32le(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }
    let mut out = Vec::new();
    u32le(&mut out, 0x04034b50);
    for value in [20, 0, 0, 0, 0] {
        u16le(&mut out, value);
    }
    u32le(&mut out, crc);
    u32le(&mut out, data.len() as u32);
    u32le(&mut out, data.len() as u32);
    u16le(&mut out, name.len() as u16);
    u16le(&mut out, 0);
    out.extend_from_slice(name);
    out.extend_from_slice(data);
    let central = out.len();
    u32le(&mut out, 0x02014b50);
    for value in [20, 20, 0, 0, 0, 0] {
        u16le(&mut out, value);
    }
    u32le(&mut out, crc);
    u32le(&mut out, data.len() as u32);
    u32le(&mut out, data.len() as u32);
    u16le(&mut out, name.len() as u16);
    for _ in 0..4 {
        u16le(&mut out, 0);
    }
    u32le(&mut out, 0);
    u32le(&mut out, 0);
    out.extend_from_slice(name);
    let size = out.len() - central;
    u32le(&mut out, 0x06054b50);
    for value in [0, 0, 1, 1] {
        u16le(&mut out, value);
    }
    u32le(&mut out, size as u32);
    u32le(&mut out, central as u32);
    u16le(&mut out, 0);
    Ok(out)
}
#[cfg(test)]
mod archive_fixture {
    use super::*;
    #[test]
    fn actual_jar_roundtrip_and_member_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("scheme.jar");
        let scheme = ColorScheme::darcula();
        save(&path, &scheme).unwrap();
        assert!(std::fs::read(&path).unwrap().starts_with(b"PK"));
        let imported = load(&path).unwrap();
        assert_eq!(imported.name, scheme.name);
        assert_eq!(imported.editor.foreground, scheme.editor.foreground);
    }
}
