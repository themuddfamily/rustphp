//! RustPHP product identity: the names, ids, URLs and file associations that the UI, the
//! command line and every installer in `packaging/` must agree on. The tests below read the
//! packaging sources and fail when one of them drifts from these values.

/// The product name shown in titles, menus and installers.
pub const PRODUCT_NAME: &str = "RustPHP";
/// One-line description (About dialog, AppStream summary, installers).
pub const TAGLINE: &str = "PHP IDE written in Rust";
/// Longer description: what RustPHP is modelled on.
pub const DESCRIPTION: &str = "A PHP IDE written in Rust";
/// Reverse-DNS application id: Flatpak app id, AppStream component id, macOS bundle id.
pub const APP_ID: &str = "dev.rustphp.RustPHP";
/// X11 `WM_CLASS` / Wayland `app_id` of every window; the desktop entry's
/// `StartupWMClass` and the desktop file / icon name.
pub const WINDOW_CLASS: &str = "rustphp";
/// The window class to use: [`APP_ID`] inside the RustPHP Flatpak (whose exported desktop
/// file is `dev.rustphp.RustPHP.desktop`), [`WINDOW_CLASS`] everywhere else.
pub fn window_class() -> &'static str {
    window_class_for(std::env::var("FLATPAK_ID").ok().as_deref())
}

fn window_class_for(flatpak_id: Option<&str>) -> &'static str {
    if flatpak_id == Some(APP_ID) {
        APP_ID
    } else {
        WINDOW_CLASS
    }
}

/// The command-line launcher (`rustphp`, `rustphp.cmd` on Windows).
pub const LAUNCHER: &str = "rustphp";
/// The reference IDE's command-line launcher name, installed as a shim that runs [`LAUNCHER`].
pub const PSTORM_SHIM: &str = "pstorm";

/// Source repository: releases, issues and online help live there.
pub const REPOSITORY_URL: &str = "https://github.com/themuddfamily/rustphp";
/// `owner/name` of the GitHub repository the update check reads releases from.
pub const UPDATE_REPOSITORY: &str = "themuddfamily/rustphp";
/// The update feed: the GitHub Releases API of [`UPDATE_REPOSITORY`].
pub const UPDATE_FEED_URL: &str = "https://api.github.com/repos/themuddfamily/rustphp/releases";
/// Release channels as `(setting value, display name)`, IntelliJ's channel codes and names.
pub const UPDATE_CHANNELS: [(&str, &str); 2] = [
    ("release", "Stable Releases"),
    ("eap", "Early Access Program"),
];
/// Online help.
pub const HELP_URL: &str = "https://github.com/themuddfamily/rustphp#readme";
/// Help › Submit Feedback / Contact Support: a pre-filled issue draft the user reviews in
/// the browser. Nothing is sent by the IDE.
pub const FEEDBACK_URL: &str = "https://github.com/themuddfamily/rustphp/issues/new";
/// Crash reports: the issue dialog requests the `crash` label when the user selects it.
/// The browser opens a draft without automatically attaching any local crash data.
pub const CRASH_REPORT_URL: &str =
    "https://github.com/themuddfamily/rustphp/issues/new?labels=crash";

/// How a file association matches a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Match {
    /// A file name suffix without the leading dot (`php`, `blade.php`).
    Extension(&'static str),
    /// An exact file name (`composer.json`).
    FileName(&'static str),
}

/// A file type the installers offer to open with RustPHP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileAssociation {
    pub matches: Match,
    /// Shared MIME type (freedesktop.org); RustPHP defines the ones marked `x-` that the
    /// system database lacks in `packaging/linux/rustphp-mime.xml`.
    pub mime: &'static str,
    /// Human-readable type name.
    pub description: &'static str,
}

/// The default file associations of the installers ("Open with RustPHP").
pub const FILE_ASSOCIATIONS: &[FileAssociation] = &[
    FileAssociation {
        matches: Match::Extension("php"),
        mime: "application/x-php",
        description: "PHP source file",
    },
    FileAssociation {
        matches: Match::Extension("phtml"),
        mime: "application/x-php",
        description: "PHP template",
    },
    FileAssociation {
        matches: Match::Extension("blade.php"),
        mime: "text/x-blade",
        description: "Laravel Blade template",
    },
    FileAssociation {
        matches: Match::Extension("twig"),
        mime: "text/x-twig",
        description: "Twig template",
    },
    FileAssociation {
        matches: Match::FileName("composer.json"),
        mime: "application/x-composer-json",
        description: "Composer manifest",
    },
];

/// The distinct MIME types of [`FILE_ASSOCIATIONS`], in order.
pub fn mime_types() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for a in FILE_ASSOCIATIONS {
        if !out.contains(&a.mime) {
            out.push(a.mime);
        }
    }
    out
}

/// The project types listed by the Welcome screen and New Project, as
/// `(name, description)`. Each opens New Project on the matching generator
/// (`rustphp_project::php::project_types::PhpProjectType::from_welcome_name`).
pub const PHP_PROJECT_TYPES: &[(&str, &str)] = &[
    ("Empty PHP Project", "A folder with an index.php"),
    ("Composer Project", "composer.json and PSR-4 autoloading"),
    ("Laravel", "composer create-project laravel/laravel"),
    ("Symfony", "composer create-project symfony/skeleton"),
    ("WordPress", "a WordPress plugin or theme"),
    ("Drupal", "a Drupal module"),
];

/// The UI theme and editor color scheme a fresh install starts with (the reference IDE's defaults).
pub const DEFAULT_THEME: &str = "Dark";
pub const DEFAULT_COLOR_SCHEME: &str = "Darcula";
/// The keymap a fresh install starts with ("Default" is IntelliJ's / the reference IDE's
/// Windows & Linux keymap).
pub const DEFAULT_KEYMAP: &str = "Default";

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo(path: &str) -> String {
        let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path);
        // A Windows checkout may convert the packaging files to CRLF.
        std::fs::read_to_string(&p)
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()))
            .replace("\r\n", "\n")
    }

    fn extensions() -> impl Iterator<Item = &'static str> {
        FILE_ASSOCIATIONS.iter().filter_map(|a| match a.matches {
            Match::Extension(e) => Some(e),
            Match::FileName(_) => None,
        })
    }

    /// Windows and macOS key associations on the last suffix only: `.blade.php` files
    /// already open as `.php`, and `composer.json` is offered through `.json`.
    fn windows_extensions() -> Vec<&'static str> {
        let mut out: Vec<&'static str> = extensions().filter(|e| !e.contains('.')).collect();
        out.push("json");
        out
    }

    #[test]
    fn ids_are_consistent() {
        assert_eq!(
            UPDATE_FEED_URL,
            format!("https://api.github.com/repos/{UPDATE_REPOSITORY}/releases")
        );
        assert!(REPOSITORY_URL.ends_with(UPDATE_REPOSITORY));
        for url in [HELP_URL, FEEDBACK_URL, CRASH_REPORT_URL] {
            assert!(url.starts_with(REPOSITORY_URL), "{url}");
        }
        assert_eq!(APP_ID.rsplit('.').next(), Some(PRODUCT_NAME));
        assert_eq!(mime_types().len(), 4);
        assert!(PHP_PROJECT_TYPES
            .iter()
            .any(|(n, _)| *n == "Empty PHP Project"));
        assert!(PHP_PROJECT_TYPES
            .iter()
            .any(|(n, _)| *n == "Composer Project"));
    }

    #[test]
    fn window_class_follows_the_flatpak() {
        assert_eq!(window_class_for(None), WINDOW_CLASS);
        assert_eq!(window_class_for(Some("org.other.App")), WINDOW_CLASS);
        assert_eq!(window_class_for(Some(APP_ID)), APP_ID);
        let flatpak = repo(&format!("packaging/linux/flatpak/{APP_ID}.yml"));
        assert!(flatpak.contains(&format!("--set-key=StartupWMClass --set-value={APP_ID}")));
    }

    #[test]
    fn linux_desktop_entry_and_mime_database() {
        let desktop = repo("packaging/linux/rustphp.desktop");
        assert!(desktop.contains(&format!("StartupWMClass={WINDOW_CLASS}\n")));
        assert!(desktop.contains(&format!("Icon={WINDOW_CLASS}\n")));
        let mime_line = desktop
            .lines()
            .find_map(|l| l.strip_prefix("MimeType="))
            .expect("MimeType=");
        let listed: Vec<&str> = mime_line.split(';').filter(|s| !s.is_empty()).collect();
        for mime in mime_types() {
            assert!(listed.contains(&mime), "{mime} missing from MimeType=");
        }
        assert!(!desktop.to_lowercase().contains("python"), "{desktop}");
        let db = repo("packaging/linux/rustphp-mime.xml");
        for a in FILE_ASSOCIATIONS {
            let glob = match a.matches {
                Match::Extension(e) => format!("<glob pattern=\"*.{e}\""),
                Match::FileName(n) => format!("<glob pattern=\"{n}\""),
            };
            // application/x-php's *.php glob comes from shared-mime-info itself.
            if a.matches != Match::Extension("php") {
                assert!(db.contains(&glob), "{glob} missing from rustphp-mime.xml");
            }
        }
    }

    #[test]
    fn appstream_metadata() {
        let meta = repo(&format!("packaging/linux/{APP_ID}.metainfo.xml"));
        assert!(meta.contains(&format!("<id>{APP_ID}</id>")));
        assert!(meta.contains(&format!("<summary>{TAGLINE}</summary>")));
        assert!(meta.contains(&format!("<binary>{LAUNCHER}</binary>")));
        assert!(meta.contains(&format!("<binary>{PSTORM_SHIM}</binary>")));
        for mime in mime_types() {
            assert!(
                meta.contains(&format!("<mediatype>{mime}</mediatype>")),
                "{mime}"
            );
        }
        assert!(!meta.contains("Python") && !meta.contains("PyCharm"));
        let flatpak = repo(&format!("packaging/linux/flatpak/{APP_ID}.yml"));
        assert!(flatpak.contains(&format!("id: {APP_ID}\n")));
        let snap = repo("packaging/linux/snap/snapcraft.yaml");
        assert!(snap.contains(&format!("common-id: {APP_ID}\n")));
        assert!(snap.contains(&format!("  {PSTORM_SHIM}:\n")));
    }

    #[test]
    fn windows_installers_associate_php_files() {
        let wxs = repo("packaging/windows/rustphp.wxs");
        let iss = repo("packaging/windows/rustphp.iss");
        let msix = repo("packaging/windows/msix/AppxManifest.xml.in");
        for ext in windows_extensions() {
            let key = format!(r"Software\Classes\.{ext}\OpenWithProgids");
            assert!(wxs.contains(&key), ".{ext} in rustphp.wxs");
            assert!(iss.contains(&key), ".{ext} in rustphp.iss");
            let file_type = format!("<uap:FileType>.{ext}</uap:FileType>");
            assert!(msix.contains(&file_type), ".{ext} in AppxManifest");
        }
        assert!(wxs.contains("Open with RustPHP"));
        assert!(iss.contains("Open with {#MyAppName}"));
        for text in [&wxs, &iss, &msix] {
            for python in [r"\.py", ".pyi", ".ipynb", "Python", "PyCharm"] {
                assert!(
                    !text.contains(python),
                    "{python} left in a Windows installer"
                );
            }
        }
        assert!(wxs.contains("pstorm.cmd") && iss.contains("pstorm.cmd"));
        assert!(msix.contains(r#"Alias="pstorm.exe""#));
        assert!(repo("packaging/windows/pstorm.cmd").contains(r#""%~dp0rustphp.exe" %*"#));
    }

    #[test]
    fn macos_bundle_declares_document_types() {
        let script = repo("packaging/macos/build-app.sh");
        assert!(script.contains(&format!("BUNDLE_ID:-{APP_ID}")));
        assert!(script.contains(&format!("Contents/bin/{PSTORM_SHIM}")));
        for ext in extensions().filter(|e| !e.contains('.')) {
            assert!(
                script.contains(&format!("<string>{ext}</string>")) || ext == "php",
                "{ext}"
            );
        }
        assert!(script.contains("<string>public.php-script</string>"));
        assert!(script.contains("<string>public.json</string>"));
        // No Python document types (the build itself may run python3 tools).
        assert!(!script.contains("public.python-script"));
        assert!(!script.contains("<string>py</string>"));
        assert!(!script.contains("<string>pyw</string>"));
    }

    #[test]
    fn linux_packages_ship_the_pstorm_shim_and_icons() {
        let cargo = repo("crates/rustphp/Cargo.toml");
        assert!(cargo.contains("packaging/linux/pstorm"));
        assert!(cargo.contains("icons/hicolor/256x256/apps/rustphp.png"));
        assert!(repo("packaging/linux/pstorm").contains("exec rustphp \"$@\""));
        assert!(repo("packaging/linux/build-tar.sh").contains(PSTORM_SHIM));
        assert!(repo("packaging/linux/build-appimage.sh").contains("icons/hicolor"));
    }

    #[test]
    fn committed_icons_exist() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        for n in [16, 22, 24, 32, 48, 64, 128, 256, 512] {
            let p = root.join(format!(
                "packaging/linux/icons/hicolor/{n}x{n}/apps/rustphp.png"
            ));
            let bytes = std::fs::read(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
            // IHDR width and height (big endian) at bytes 16..24.
            assert_eq!(u32::from_be_bytes(bytes[16..20].try_into().unwrap()), n);
            assert_eq!(u32::from_be_bytes(bytes[20..24].try_into().unwrap()), n);
        }
        let ico = std::fs::read(root.join("packaging/windows/rustphp.ico")).unwrap();
        assert_eq!(&ico[..4], &[0, 0, 1, 0]);
        assert!(
            u16::from_le_bytes([ico[4], ico[5]]) >= 6,
            "too few .ico sizes"
        );
        let icns = std::fs::read(root.join("packaging/macos/rustphp.icns")).unwrap();
        assert_eq!(&icns[..4], b"icns");
        assert!(root
            .join("crates/rustphp-ui/assets/icons/rustphp-256.png")
            .is_file());
        let svg = repo("packaging/linux/rustphp.svg");
        assert!(svg.contains("<title>RustPHP</title>") && !svg.contains("snake"));
    }

    /// The installer GUIDs were regenerated when RustPHP forked from RustPy (22c6ce1d):
    /// none of RustPy's (52d68af3) may come back, or Windows would treat RustPHP as an
    /// upgrade of RustPy.
    #[test]
    fn installer_guids_differ_from_rustpy() {
        const RUSTPY_GUIDS: [&str; 6] = [
            "1B9D4E72-A3C6-4D85-8F17-6E2C0B5A94D3",
            "418E653B-A5FC-4AA9-82F3-25A3AADF7EA4",
            "5D0C3E61-7F0B-4C1E-9A3C-0B8E2C6B9F21",
            "8F2A6C1D-3B47-4E9A-B5D2-7C1E0F94A3B6",
            "C4E7B2A9-61D5-4F38-9E0C-2A8B5D3F71E4",
            "8C1B9B9E-4B4E-4F7C-9D53-2A2B5E3C7F10",
        ];
        let wxs = repo("packaging/windows/rustphp.wxs").to_uppercase();
        let iss = repo("packaging/windows/rustphp.iss").to_uppercase();
        for guid in RUSTPY_GUIDS {
            assert!(
                !wxs.contains(guid) && !iss.contains(guid),
                "RustPy GUID {guid}"
            );
        }
        assert!(wxs.contains("UPGRADECODE=\"F1F533A1-AFA3-4A00-9383-6475058107D9\""));
        assert!(iss.contains("APPID={{51BF4178-916E-4112-97A6-4F82CB481F92}"));
        let msix = repo("packaging/windows/msix/identity.env");
        assert!(msix.contains("IDENTITY_NAME=themuddfamily.RustPHP\n") && !msix.contains("RustPy"));
    }
}
