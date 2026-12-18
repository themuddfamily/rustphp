# Packaging and distribution

How to turn the workspace into installable release artifacts (roadmap §8, "Cross-platform
builds"). Every artifact derives its version from `[workspace.package] version` in the root
`Cargo.toml`, so bump it there before tagging a release. MSIX package versions raise
the Cargo major by one and append a fourth component of zero (see below). Where the IDE keeps settings, logs
and per-project files is described in
[docs/configuration-directories.md](../docs/configuration-directories.md).

| Platform | Artifact | Built by |
|---|---|---|
| Linux (most distributions) | `RustPHP-<version>-<arch>.AppImage` | `packaging/linux/build-appimage.sh` |
| Debian, Ubuntu | `rustphp_<version>-1_<arch>.deb` | `packaging/linux/build-deb.sh` (cargo-deb) |
| Linux, from a checkout | `~/.local/bin/rustphp`, desktop entry and icon | `scripts/install.sh` |
| Windows | `rustphp-<version>-windows-<arch>-setup.exe`, `…-portable.zip` | `packaging/windows/build.ps1` (Inno Setup) |
| Windows, cross-built on Linux/WSL | `rustphp-windows-x86_64.zip` | `scripts/build-windows.sh` ([WINDOWS.md](../WINDOWS.md)) |
| macOS | `RustPHP.app`, `RustPHP-<version>-<arch>.dmg` | `packaging/macos/build-app.sh` |
| Fedora, RHEL, openSUSE | `rustphp-<version>-1.<arch>.rpm` | `packaging/linux/build-rpm.sh` (cargo-generate-rpm) |
| Linux | `rustphp-<version>-linux-<arch>.tar.gz` (the updater's archive layout) | `packaging/linux/build-tar.sh` |
| Linux sandboxes | Flatpak bundle, classic Snap | `packaging/linux/flatpak/build-flatpak.sh`, `packaging/linux/build-snap.sh` |
| Windows | `rustphp-<version>-windows-<arch>.msi` | `packaging/windows/build-msi.ps1` (WiX v4/v5) |
| Windows, Microsoft Store | `rustphp-<version>-windows-<arch>.msix`, `rustphp-<version>-windows.msixbundle` | `packaging/windows/build-msix.sh` (makemsix, Linux/WSL) or `build-msix.ps1` (makeappx, Windows) |
| Linux, macOS, Windows | all of the above, per architecture | `.github/workflows/release.yml` (manual; its jobs are disabled until a release operator enables them) |

```
packaging/
├── README.md               this file
├── generate-icons.py       renders every icon below from linux/rustphp.svg
├── release-notes-template.md  CHANGELOG / GitHub release body template
├── linux/
│   ├── rustphp.desktop      desktop entry (Exec=rustphp %F, Icon=rustphp, StartupWMClass=rustphp)
│   ├── rustphp.svg          the logo, a "P" and a prompt chevron on an indigo tile; source of every icon
│   ├── icons/hicolor/      PNG icon theme sizes 16-512 (generated)
│   ├── rustphp-mime.xml     MIME types for .phtml, .blade.php, .twig and composer.json
│   ├── pstorm              /usr/bin/pstorm: the common PHP-IDE launcher name, runs rustphp
│   ├── build-appimage.sh   AppDir + appimagetool
│   └── build-deb.sh        cargo-deb wrapper; the package metadata is in crates/rustphp/Cargo.toml
├── windows/
│   ├── rustphp.iss          Inno Setup script
│   ├── rustphp.ico          Windows icon 16-256 px (generated)
│   ├── pstorm.cmd          the common PHP-IDE launcher name next to rustphp.exe
│   ├── build.ps1           release build, icon, portable zip and installer
│   ├── rustphp.wxs          WiX v4/v5 MSI source (per user, feature tree)
│   ├── build-msi.ps1       MSI build (needs WiX and WixToolset.UI.wixext)
│   ├── msix/               MSIX manifest template, Partner Center identity, logos (Assets/)
│   ├── build-msix.sh       MSIX from cross-built exes with makemsix; test signing with osslsigncode
│   └── build-msix.ps1      MSIX and .msixbundle with makeappx; test signing with signtool
└── macos/
    ├── rustphp.icns         macOS icon 16-1024 px (generated)
    └── build-app.sh        RustPHP.app (Info.plist, icon), signing, .dmg, notarization
scripts/install.sh          per-user install from source (Linux)
```

Every script prints its usage with `--help` (`Get-Help packaging\windows\build.ps1` on Windows).

## What the binary needs at run time

`rustphp` links unixODBC (`libodbc.so.2`) as well as its C/runtime libraries.
Other linked dependencies depend on the enabled features; inspect the candidate
binary's dynamic dependencies before packaging. It needs a glibc at least as new
as the build machine's (2.39 when built on Ubuntu 24.04), so build Linux packages on
the oldest distribution you want to support. The windowing libraries are
opened at run time by winit and glutin: `libxkbcommon.so.0`; on X11 `libxkbcommon-x11.so.0`,
`libX11`, `libX11-xcb`, `libxcb`, `libXcursor`, `libXi` and `libXrender`; on Wayland
`libwayland-client` and `libwayland-egl`; and `libEGL` or `libGL`. Desktop systems have them
all. PHP, Composer, Git and the other tools the IDE drives are found at run time, never bundled.

The release profile keeps line-level debug info (`debug = 1`), so the scripts strip the
packaged binary (about 850 MB before, about 180 MB after `--strip-debug`; the compressed
packages are 35 to 60 MB): `strip --strip-debug` for the
AppImage and `install.sh`, which keeps symbol names for backtraces, and cargo-deb's
`--strip-unneeded` for the `.deb`. Pass `--no-strip` to keep everything.

## Linux

You need a Rust toolchain at least as new as `rust-version` in `Cargo.toml`, the development
headers (`libxkbcommon-dev libwayland-dev libgtk-3-dev unixodbc-dev`), `dpkg-dev` for the
`.deb`, and `curl` or `wget` to download appimagetool.

The mandatory database backend links unixODBC independently of
`native-web-preview`. On Debian/Ubuntu, `unixodbc-dev` supplies the build-time
headers and unversioned `libodbc.so` linker library; prebuilt executables require
`libodbc2`, which supplies `libodbc.so.2`. The runtime package alone cannot fix
`cannot find -lodbc`. On RPM-based systems the corresponding development package
is `unixODBC-devel`, and the installed runtime must provide `libodbc.so.2`.
Database-specific ODBC drivers are not included by installing the driver manager.

AppImage, tar archives and checkout/user-prefix installs do not bundle unixODBC;
install the host runtime before launching them (Debian/Ubuntu: `libodbc2`). The
Snap recipe explicitly builds against `unixodbc-dev` and stages `libodbc2`.
The GNOME runtime and SDK do not ship unixODBC, so the Flatpak manifest builds it
(2.3.12) as its own module into `/app/lib`; its configuration files are read from
`/app/etc`, and the host's `/etc/odbcinst.ini` and drivers are not visible in the sandbox.

### AppImage

```sh
packaging/linux/build-appimage.sh              # cargo build --locked --release -p rustphp, then package
packaging/linux/build-appimage.sh --no-build   # package the existing target/release/rustphp
packaging/linux/build-appimage.sh --out dist   # write to dist/ instead of target/appimage/
```

The script assembles `RustPHP.AppDir`: `AppRun`, `usr/bin/rustphp`, the desktop file and the icon
(in the AppDir root and under `usr/share`) and `.DirIcon`. It then looks for appimagetool in
`$APPIMAGETOOL` and on `PATH`, and otherwise downloads the continuous build into
`<target dir>/appimagetool` once (`APPIMAGETOOL_URL` changes the source). The result is
`RustPHP-<version>-<arch>.AppImage` for the host architecture, about 55 MB. appimagetool
validates the desktop file and downloads the AppImage runtime from GitHub. Because it runs with
`APPIMAGE_EXTRACT_AND_RUN=1`, it works in containers and CI without FUSE. Users run the file
directly after `chmod +x`. No libraries are bundled (see above).

### Debian and Ubuntu package

```sh
packaging/linux/build-deb.sh                   # installs cargo-deb if missing, builds, packages
packaging/linux/build-deb.sh --no-build        # package the existing target/release/rustphp
packaging/linux/build-deb.sh --target aarch64-unknown-linux-gnu
sudo apt install ./target/debian/rustphp_0.1.0-1_amd64.deb
```

`build-deb.sh` runs `cargo deb -p rustphp --locked --strip` with any arguments you add, which
can be cargo-deb's own options such as `--deb-revision`, `--dbgsym` or `-o`. Passing
`--no-strip`, `--separate-debug-symbols` or `--dbgsym` replaces the default `--strip`. The
script then prints the control fields and the file list. The `[package.metadata.deb]` section
of `crates/rustphp/Cargo.toml` defines the package:

- files: `/usr/bin/rustphp`, `/usr/bin/pstorm`, `/usr/share/applications/rustphp.desktop`,
  `/usr/share/icons/hicolor/scalable/apps/rustphp.svg` and the `<N>x<N>` PNG sizes, the
  AppStream metadata and the MIME types, plus the generated
  `/usr/share/doc/rustphp/copyright`;
- `Depends: $auto, libgtk-3-0 | libxkbcommon0, libodbc2`; `dpkg-shlibdeps`
  derives linked-library requirements such as `libc6`, `zlib1g` and unixODBC.
  The explicit ODBC runtime dependency must remain even when automatic discovery
  is unavailable; development headers belong on the build machine;
- `Recommends: php-cli, composer, libxkbcommon-x11-0, libegl1 | libgl1`;
- section `devel`. The maintainer address is a placeholder; replace it before publishing.

### Install for the current user from a checkout

```sh
scripts/install.sh                     # cargo build --locked --release -p rustphp, install into ~/.local
scripts/install.sh --prefix /opt/rustphp --no-build
scripts/install.sh --uninstall
```

The script installs three files:

- `<prefix>/bin/rustphp`, with debug info stripped unless you pass `--no-strip`;
- `<prefix>/share/icons/hicolor/scalable/apps/rustphp.svg`;
- `<prefix>/share/applications/rustphp.desktop`, with `Exec` and `TryExec` rewritten to the
  installed binary (quoted per the Desktop Entry spec when the path needs it). The menu entry
  therefore works even when `<prefix>/bin` is not on the desktop session's `PATH`.

It then runs `update-desktop-database` and refreshes an existing GTK icon cache when those
tools are present. If `<prefix>/bin` is missing from `PATH`, it tells you to add it.
`--uninstall` removes the three files and keeps your settings.

The desktop entry registers RustPHP for `application/x-php` (`.php`, `.phtml`), `text/x-blade`
(`.blade.php`), `text/x-twig` (`.twig`) and `application/x-composer-json` (`composer.json`;
`rustphp-mime.xml` defines the types the system database lacks), so it appears in *Open With*
for those files. The list is `FILE_ASSOCIATIONS` in `crates/rustphp-core/src/identity.rs`, whose
tests check every installer against it. It does not register folders, so it can never become the default
file manager; open a folder with `rustphp <dir>`.

## Windows

You need Rust with the MSVC toolchain (Visual Studio Build Tools) and
[Inno Setup 6.3 or newer](https://jrsoftware.org/isdl.php) for the installer. ImageMagick
(`magick`) is optional; with it, the installer gets an icon.

```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -NoBuild -SkipInstaller
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -Target aarch64-pc-windows-msvc
```

`build.ps1` builds `rustphp.exe` and renders `rustphp.ico` from the SVG when ImageMagick is
installed. It then writes `target\windows\rustphp-<version>-windows-<arch>-portable.zip`, which
holds `rustphp.exe`, a `README.txt` and `rustphp-portable.cmd`. That launcher points
`RUSTPHP_CONFIG_DIR` at a `config` folder next to the executable. Finally, if it finds
`ISCC.exe` (`$env:ISCC`, an `Inno Setup 6` folder under Program Files or
`%LOCALAPPDATA%\Programs`, or `PATH`), it compiles `rustphp.iss` into
`target\windows\rustphp-<version>-windows-<arch>-setup.exe`.

### Sign standalone Windows packages

On Windows, install the Windows SDK with `signtool.exe` on PATH, Inno Setup and
WiX with its UI extension. Use a trusted code-signing certificate with an accessible
private key in `CurrentUser\My`. Supply the certificate thumbprint and the issuer's
RFC 3161 service URL. Use an unused output directory for each target.

```powershell
.\packaging\windows\build-signed.ps1 -Target x86_64-pc-windows-msvc `
  -Thumbprint $env:RUSTPHP_SIGNER_THUMBPRINT -TimestampUrl $env:RUSTPHP_TIMESTAMP_URL `
  -OutDir .\target\signed-x64
```

For Arm64 use `aarch64-pc-windows-msvc` and a separate directory. The script signs
a staged copy of the release executable before packaging. It signs the setup EXE
and MSI, checks the signer and timestamp, and compares the portable ZIP's executable
with the signed copy. It leaves the Cargo binary unchanged. Use `-NoBuild` only
with a verified release build of the intended commit. Test the resulting packages
on Windows before generating release checksums. Store MSIX signing is separate.

### Inno Setup

The installer (`rustphp.iss`):

- installs per user into `%LOCALAPPDATA%\Programs\RustPHP` without administrator rights. An
  administrator can choose to install for all users (Program Files and HKLM) instead;
- creates the Start Menu shortcut and registers `rustphp.exe` under *App Paths*, so Win+R
  `rustphp` works;
- offers these tasks, all unchecked by default:
  - a desktop shortcut;
  - adding the installation folder to the user's (or, for all users, the system) `PATH`;
  - file associations for `.php` (which covers `.blade.php`), `.phtml`, `.twig` and `.json`
    (for `composer.json`: Windows types files by extension), each a `RustPHP.<ext>` ProgID
    under `<ext>\OpenWithProgids` and `Applications\rustphp.exe\SupportedTypes`. RustPHP then
    appears in *Open with* and in *Default apps*, and the current default handler stays the
    default;
  - Explorer context menu entries: *Open Folder as RustPHP Project* on folders and folder
    backgrounds, *Edit with RustPHP* on files;
- installs x64 builds on Windows on Arm as well (`x64compatible`). `-Target aarch64-…`
  produces a native arm64 installer;
- removes everything it registered on uninstall, and leaves the settings in
  `%APPDATA%\rustphp` alone.

To override the defaults, run `ISCC.exe` by hand with `/DMyAppVersion=…`, `/DBinDir=…`,
`/DOutDir=…`, `/DArch=x86_64|arm64` and `/DIconFile=…`. A `packaging\windows\rustphp.ico` next to
the script is used automatically. You can also cross-build a portable zip of the Windows
binary from Linux or WSL with `scripts/build-windows.sh` (see [WINDOWS.md](../WINDOWS.md)).

### MSI (WiX)

`build-msi.ps1 -Target x86_64-pc-windows-msvc` (or `aarch64-…`; `-NoBuild` reuses the
release binary) builds `target\windows\rustphp-<version>-windows-<arch>.msi` from
`rustphp.wxs`. It needs WiX 5.0.2 and the matching UI extension, both installed explicitly
(the script never downloads tools):

```powershell
dotnet tool install --global wix --version 5.0.2
wix extension add -g WixToolset.UI.wixext/5.0.2
```

The MSI installs per user into `%LOCALAPPDATA%\Programs\RustPHP` without elevation. The
interactive installer shows a feature tree (Welcome, features, Ready; no license page):

| Feature | Contents | Default |
|---|---|---|
| `Core` | `rustphp.exe`, `pstorm.cmd`, `THIRD-PARTY-NOTICES.txt`, install marker, Start menu shortcut, *Open with* registration (`Applications\rustphp.exe`) | required |
| `FileAssociations` | `.php`, `.phtml`, `.twig` → `RustPHP.php`, `RustPHP.phtml`, `RustPHP.twig` (default handler); `.json` → `RustPHP.json` (*Open with* only) | on |
| `ContextMenu` | Explorer *Open with RustPHP* (files), *Open Folder with RustPHP* (folders, backgrounds) | on |
| `AddToPath` | the install folder appended to the user `PATH` | on |

Silent installs pick features with the standard properties, or with convenience properties
that switch an optional feature off (feature level 0) whatever `ADDLOCAL` says:

```powershell
msiexec /i rustphp.msi /qn                                    # everything
msiexec /i rustphp.msi /qn ADDLOCAL=Core                      # only the IDE and its shortcut
msiexec /i rustphp.msi /qn ADDLOCAL=Core,ContextMenu,AddToPath  # no file associations
msiexec /i rustphp.msi /qn ADDLOCAL=ALL REMOVE=FileAssociations # the same
msiexec /i rustphp.msi /qn ASSOCIATE_FILES=0                  # the same
msiexec /i rustphp.msi /qn ASSOCIATE_FILES=0 CONTEXT_MENU=0 ADD_TO_PATH=0
msiexec /x rustphp.msi /qn                                    # uninstall
```

Upgrades keep the features chosen for the previous MSI version (`MajorUpgrade` migrates
feature states); the first upgrade from an MSI without features installs the defaults.
Features can be added or removed later with *Change* in *Installed apps*, or
`msiexec /i rustphp.msi /qn ADDLOCAL=FileAssociations` / `REMOVE=FileAssociations`.

### MSIX (Microsoft Store)

The Store build is a full-trust desktop package (`runFullTrust`, entry point
`Windows.FullTrustApplication`, `Windows.Desktop` 10.0.17763.0 or later) of the unmodified
`rustphp.exe`, for x64 and arm64. The manifest template is
`packaging/windows/msix/AppxManifest.xml.in`; the logos in `msix/Assets` are rendered from
`packaging/linux/rustphp.svg` by `msix/generate-assets.py` (only unqualified sizes; scale
and `targetsize` variants would need a `resources.pri` from makepri.exe).

**Store identity.** `packaging/windows/msix/identity.env` holds the Partner Center
identity set on 2026-12-14: package name `themuddfamily.RustPHP`, publisher
`CN=D6E05300-26F7-4142-ABF4-0B06050B88E5`, publisher display name `themuddfamily`
and reserved app name `RustPHP`. These values come from Partner Center › the app ›
*Product management › Product identity*:

| identity.env | Manifest | Partner Center field |
|---|---|---|
| `IDENTITY_NAME` | `Package/Identity/Name` | *Package/Identity/Name* (e.g. `12345RustPHP.RustPHP`) |
| `PUBLISHER` | `Package/Identity/Publisher` | *Package/Identity/Publisher* (`CN=<GUID>`) |
| `PUBLISHER_DISPLAY_NAME` | `Package/Properties/PublisherDisplayName` | *Package/Properties/PublisherDisplayName* |
| `DISPLAY_NAME` | `Properties/DisplayName`, `VisualElements/@DisplayName` | the reserved app name |

Each can also be set without editing the file through `RUSTPHP_MSIX_IDENTITY_NAME`,
`RUSTPHP_MSIX_PUBLISHER`, `RUSTPHP_MSIX_PUBLISHER_DISPLAY_NAME` and
`RUSTPHP_MSIX_DISPLAY_NAME` (for example as CI variables). The package version is the
`Cargo.toml` version as four parts with the last one 0 and the major raised by one,
because the Store rejects a leading 0 (`0.1.0` → `1.1.0.0`); every submission needs a higher version than the last one.

**Building on Linux/WSL** from the cargo-xwin cross builds:

```sh
cargo xwin build --release --target x86_64-pc-windows-msvc -p rustphp --features native-web-preview
packaging/windows/cross-build-arm64.sh
packaging/windows/build-msix.sh                    # every arch with a release rustphp.exe
packaging/windows/build-msix.sh --arch x64 --sign  # plus a test-signed copy and its .cer
```

It needs Microsoft's `makemsix` from the [msix-packaging](https://github.com/microsoft/msix-packaging)
SDK (`MAKEMSIX=/path/makemsix`, on `PATH`, or `--build-makemsix` to clone and build it into
`target/msix-tools`; the SDK needs CMake 3.29+, the script uses a pip copy when the system
one is older). makemsix writes the block map (SHA-256 per 64 KB block) and
`[Content_Types].xml` and validates the manifest against the AppX schemas. On Linux it can
only write flat bundles, so the `.msixbundle` comes from Windows.

**Building on Windows** with the Windows SDK's makeappx.exe (as `release.yml` does):

```powershell
packaging\windows\build-msix.ps1 -Target x86_64-pc-windows-msvc -NoBuild
packaging\windows\build-msix.ps1 -Target x86_64-pc-windows-msvc,aarch64-pc-windows-msvc -NoBuild -Bundle
packaging\windows\build-msix.ps1 -Target x86_64-pc-windows-msvc -NoBuild -TestSign
```

**Signing.** Store submissions are uploaded **unsigned**: the Store re-signs them with the
publisher certificate that matches `PUBLISHER`. Only sideloaded test packages need a
signature: `--sign` / `-TestSign` create a throw-away self-signed code-signing certificate
whose subject is exactly the manifest `Publisher`, sign a `*-test-signed.msix` copy
(osslsigncode 2.6+ on Linux, `apt install osslsigncode`; signtool on Windows) and export
`rustphp-msix-test.cer`. A tester trusts that certificate in `TrustedPeople` (never a root
store) before `Add-AppxPackage`; `qa/windows/run-msix-acceptance.ps1` does this and removes
it again.

The manual [Windows Arm64 package check](../.github/workflows/accept-windows-arm64-msix.yml)
builds a test-signed package on Windows on Arm, checks the executable and manifest
architecture, installs it, checks its alias and Store update policy, then removes it.
The expanded workflow also checks portable GUI startup with WARP and installs,
launches and removes the MSI and Inno packages. [All four formats passed](https://github.com/themuddfamily/rustphp/actions/runs/50316762850)
on Windows on Arm on December 18, 2026.

**Published on the [Microsoft Store](https://apps.microsoft.com/detail/9n1dzvsm34k6).**
The free listing was verified on 2026-12-18. The owner submitted package
`1.1.0.0` on December 14 after installation checks on windows-2025
(run `49273022260`). Check Partner Center for the current package version
before choosing the next one.

**Submission steps for subsequent releases:** keep `identity.env` aligned with the
reserved product; build the x64 and arm64 packages and the `.msixbundle` (or upload both
`.msix` files); run the Windows App Certification Kit on a Windows PC
(`appcert.exe test -appxpackagepath <bundle> -reportoutputpath report.xml`); create a
submission, upload the bundle under *Packages*, declare the `runFullTrust` restricted
capability and explain why (an IDE that runs interpreters, terminals and tools), fill in the
listing (description, screenshots, real artwork if the logo changes), age rating and
pricing, and submit for certification.

**What differs from the MSI:**

| | MSI | MSIX / Store |
|---|---|---|
| Install location | `%LOCALAPPDATA%\Programs\RustPHP` | read-only `C:\Program Files\WindowsApps\<package>`; nothing is written beside `rustphp.exe` |
| `rustphp` / `pstorm` in terminals | install folder (with `pstorm.cmd`) added to the user `PATH` | app execution aliases `rustphp.exe` and `pstorm.exe` in `%LOCALAPPDATA%\Microsoft\WindowsApps` (that folder is on `PATH` by default); no `PATH` edit |
| `.php`, `.phtml`, `.twig`, `.json` | optional feature that registers RustPHP ProgIds | declared file type associations: RustPHP is offered in *Open with* and *Settings › Apps › Default apps*; Windows never lets a package take a type over |
| Explorer *Open Folder with RustPHP* | `ContextMenu` feature (registry verbs) | not available: packaged context menus (`desktop4`/`desktop5` `FileExplorerContextMenus`) require a COM `IExplorerCommand` shell-extension DLL, which RustPHP does not ship |
| Updates | RustPHP's updater downloads the next `.msi` | the Store updates the package; RustPHP detects package identity (`GetCurrentPackageFullName`, falling back to `rustphp-install.kind` = `msix`), never checks or downloads updates itself and says *Updates are managed by the Microsoft Store* in Help › Check for Updates and Settings › Updates |
| Settings, caches, logs | `%APPDATA%\rustphp` | the same paths; Windows may redirect new `%APPDATA%` files of a packaged app into the package's private `LocalCache`, which is removed on uninstall |

`rustphp --verbose --version` prints the detected install kind (`install: msix`,
`package-identity: yes`, `updates: Microsoft Store`).

## macOS

You need the Xcode command line tools for `codesign`, `lipo` and `hdiutil`; `sips`, `iconutil`
and `qlmanage` ship with macOS. `create-dmg` (`brew install create-dmg`) and `rsvg-convert`
(`brew install librsvg`) are optional. To distribute beyond your own machines, you also need
an Apple Developer ID.

macOS has no ODBC driver manager, and the mandatory database backend links `libodbc`. Build
the one that the app bundles first (pinned unixODBC source, its own libltdl, both
architectures with `--universal`), and point the linker and the bundler at it:

```sh
packaging/macos/build-unixodbc.sh --universal   # target/macos-unixodbc/{lib,include,licenses}
export LIBRARY_PATH="$PWD/target/macos-unixodbc/lib" RUSTPHP_MACOS_DYLIB_DIR="$PWD/target/macos-unixodbc"
```

OpenSSL (needed by libssh2; macOS has none) is compiled into the macOS binary by git2's
`vendored-openssl` feature, which needs `perl` and `make` (both ship with the Xcode tools);
its licence is copied to `Contents/Resources/licenses`.

Without `RUSTPHP_MACOS_DYLIB_DIR`, `build-app.sh` bundles the libraries from the paths the
linker recorded (Homebrew's `unixodbc` and `libtool`, one architecture only, so not with
`--universal`) and reminds you to add their licences.

```sh
packaging/macos/build-app.sh                    # cargo build, RustPHP.app, RustPHP-<version>-arm64.dmg
packaging/macos/build-app.sh --universal        # arm64 + x86_64 merged with lipo
packaging/macos/build-app.sh --no-build --no-dmg
CODESIGN_IDENTITY="Developer ID Application: Example (TEAMID)" NOTARY_PROFILE=rustphp \
    packaging/macos/build-app.sh --universal
```

`target/macos/RustPHP.app` contains:

- `Contents/MacOS/rustphp` and `Contents/PkgInfo`;
- `Contents/bin/rustphp` and `Contents/bin/pstorm`, launcher scripts to link onto `PATH`;
- `Contents/Frameworks/libodbc.2.dylib` (and any other non-system library the binary loads),
  loaded through `@executable_path/../Frameworks`, so the app starts on a Mac without
  Homebrew; its licence and source reference are in `Contents/Resources/licenses`. Driver
  and data-source configuration is read from Homebrew's location for the running
  architecture (`/opt/homebrew/etc` or `/usr/local/etc`; `ODBCSYSINI`/`ODBCINI` override it);
- `Contents/Info.plist`: bundle id `dev.rustphp.RustPHP` (or `$BUNDLE_ID`), the version from
  `Cargo.toml`, the Developer Tools category, Retina support, automatic graphics switching
  and a minimum of macOS 11;
- document types: `.php` (`public.php-script`), `.phtml`, `.twig` and JSON (`composer.json`),
  all with the *Alternate* handler rank;
- `Contents/Resources/rustphp.icns`: `--icon FILE.icns`, else the committed
  `packaging/macos/rustphp.icns`, else rendered from the SVG (`rsvg-convert`, `magick` or
  Quick Look, then `sips` and `iconutil`).

The app is signed with `CODESIGN_IDENTITY` (hardened runtime, timestamp) or, without it, ad
hoc, which Apple Silicon requires. The disk image comes from `create-dmg` if installed (a
Finder window with an *Applications* drop link; the Finder scripting is skipped when `CI` is
set, as on GitHub Actions). Otherwise it comes from `hdiutil create -format UDZO`, with an
`Applications` symlink. With `NOTARY_PROFILE` (a profile saved by
`xcrun notarytool store-credentials`), the disk image is also notarized and stapled.
The script verifies the signed app and disk image and validates the stapled ticket.
A notarization request requires a signing identity and a disk image. Omit
`NOTARY_PROFILE` when building only the app with `--no-dmg`.

Apps started from Finder or the Dock inherit launchd's minimal `PATH`, so a Homebrew PHP in
`/opt/homebrew/bin` is not discovered. Select it in *Settings › PHP*, or start
`RustPHP.app/Contents/MacOS/rustphp` from a terminal. Finder's *Open With › RustPHP* arrives
as an "open documents" Apple Event, which `crates/rustphp-ui/src/macos_open.rs` handles.

## Icons

`packaging/linux/rustphp.svg` is the single source of every icon. It uses only filled shapes in
solid colours, so librsvg, resvg, browsers, Quick Look and ImageMagick's built-in renderer
all draw it the same way, and it stays legible at 16 px. `packaging/generate-icons.py`
(ImageMagick 7 and Pillow) renders the committed icons from it:

| Output | Sizes | Used by |
|---|---|---|
| `linux/icons/hicolor/<N>x<N>/apps/rustphp.png` | 16, 22, 24, 32, 48, 64, 128, 256, 512 | .deb, .rpm, AppImage, Snap, Flatpak, tar.gz |
| `windows/rustphp.ico` | 16-256 | Inno Setup, MSI shortcuts, file types |
| `macos/rustphp.icns` | 16-1024 | `RustPHP.app` |
| `windows/msix/Assets/*.png` | tiles, store logo, splash | MSIX |
| `crates/rustphp-ui/assets/icons/rustphp-256.png` | 256 | window icon, About dialog |

```sh
python3 packaging/generate-icons.py           # after changing the SVG; commit the results
python3 packaging/generate-icons.py --check   # every output exists
```

`crates/rustphp/build.rs` embeds the committed `rustphp.ico` in `rustphp.exe` when targeting
Windows, so Explorer and the taskbar show the RustPHP icon for portable copies too. The build
uses `rc.exe` from the Windows SDK on native MSVC, `llvm-rc` for MSVC cross-builds, or the
target's MinGW `windres`. Install the Windows SDK for native builds; set `RUSTPHP_RC` to an
alternate resource compiler path when needed. The installers use the same icon for shortcuts
and file types.

## Identity

| | Value |
|---|---|
| Application id (Flatpak, AppStream, macOS bundle id, Snap `common-id`) | `dev.rustphp.RustPHP` |
| Window class (X11 `WM_CLASS`, Wayland `app_id`, `StartupWMClass`) | `rustphp` (`$FLATPAK_ID` inside the Flatpak) |
| Launchers | `rustphp`, plus `pstorm` (common PHP-IDE launcher name) in every package |
| MSIX identity | Partner Center identity `themuddfamily.RustPHP` in `windows/msix/identity.env` (set 2026-12-14) |
| MSI `UpgradeCode` / Inno `AppId` | new in RustPHP; never RustPy's (tested) |
| Update feed | `https://api.github.com/repos/themuddfamily/rustphp/releases`, channels `release` (Stable Releases) and `eap` (Early Access Program) |
| Feedback / crash reports | issue drafts at `https://github.com/themuddfamily/rustphp/issues/new` (crashes with the `crash` label); nothing is uploaded by the IDE |
| Signing | macOS release credentials use `CODESIGN_IDENTITY` / `NOTARY_PROFILE`; the Store signs MSIX submissions, while local sideloading uses a temporary test certificate |

`crates/rustphp-core/src/identity.rs` holds these values; its tests compare them with the
files in this folder.

## Release checklist

For the first standalone release use the [0.1.0 draft](releases/v0.1.0-draft.md).
The manual `.github/workflows/release.yml` jobs remain disabled.

1. Confirm the workspace version, run strict Clippy, workspace tests and
   `scripts/smoke.sh`, and review platform acceptance on the intended commit.
2. Finalize `packaging/release-notes.md` and the AppStream entry in
   `linux/dev.rustphp.RustPHP.metainfo.xml`. Preview with `scripts/release-notes.sh X.Y.Z`.
3. Build and sign the packages. Inspect the Debian package contents, test Windows
   installation in a VM and assess the mounted macOS app with `spctl -a -vv RustPHP.app`.
4. Collect only standalone assets in a flat directory. Keep the Store bundle separate.
   Run the checksum and readiness commands in the draft. The gate requires both
   Linux tarballs, both Windows setup executables and the universal DMG. It also
   checks the hashes of every additional asset.
5. Once approved, tag the verified commit and publish the assets with the combined
   `SHA256SUMS` file. Check release discovery and updater selection.

## Bundled resource notices

`THIRD-PARTY-NOTICES.txt` preserves the retained licenses and notices for the
listed embedded resources and vendored GUI sources. Update it with
`python3 packaging/update-notices.py`; verify source-text drift with
`python3 packaging/update-notices.py --check` before packaging. Missing source
texts fail rather than producing an incomplete bundle. This is separate from
the Cargo dependency license/advisory gate.

Packages do not ship the tracked file as is: licence and provenance files that
travel inside a bundled archive (the PHP stubs archive under
`crates/rustphp-index/` carries independent runtime declarations under MIT, PHP-3.01,
CC-BY-3.0-or-later, BSD-3-Clause and Xdebug License 1.03, plus full source
licences and provenance) are left out
of the tracked file, which only points at the archive. Every package build runs
`python3 packaging/update-notices.py --packaged [OUT]` (default
`packaging/generated/THIRD-PARTY-NOTICES.txt`, ignored by Git) to write the full
notices — the tracked text plus LICENSE, LICENSE-*, THIRD_PARTY_REVISION
and all PHP_*_PROVENANCE.json / RUSTPHP_CORE_DOCS_PROVENANCE.json archive members — and installs that file
as `THIRD-PARTY-NOTICES.txt`. The Windows scripts call it through
`packaging/windows/notices.ps1` (needs `python3`, `python` or `py -3`). Self-tests:
`python3 packaging/test_update_notices.py`.

The archive/Windows installers ship the file beside the executable; macOS
ships it in `RustPHP.app/Contents/Resources`; Linux native packages, AppImage,
Snap, Flatpak and user-prefix installs ship it in `share/doc/rustphp` under their
respective install roots. Keep it when redistributing the binary. The source-only
Black test corpus retains its own license/provenance beside the fixtures.
