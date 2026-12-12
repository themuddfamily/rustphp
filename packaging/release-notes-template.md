<!--
  RustPHP release notes template. Copy the section below into packaging/release-notes.md under a
  "## [X.Y.Z] - YYYY-MM-DD" heading (or "## [X.Y.Z-eap.N]" for an Early Access build), fill it
  in and delete empty headings. `scripts/release-notes.sh X.Y.Z` prints that section for the
  GitHub release body, and the IDE's Help › What's New shows the same text. Also add a
  <release version="X.Y.Z" date="YYYY-MM-DD"/> entry to
  packaging/linux/dev.rustphp.RustPHP.metainfo.xml (type="development" for EAP builds).
-->
## [X.Y.Z] - YYYY-MM-DD

Channel: Stable Releases | Early Access Program

### Highlights
- One or two sentences per headline feature, for PHP developers coming from rustphp.

### PHP
- Language support, inspections, refactorings, PHP versions.

### Frameworks and tools
- Composer, Laravel, Symfony, WordPress, PHPUnit / Pest, Xdebug, Docker, databases.

### Editor and IDE
- Editing, navigation, VCS, terminal, UI and keymaps.

### Packaging
- Installers, file associations, launchers (`rustphp`, `pstorm`), update channel changes.

### Fixed
- Bug fixes, with issue links: https://github.com/themuddfamily/rustphp/issues/NNN

### Known issues
- Anything users should know before upgrading.

### Downloads
| Platform | File |
|---|---|
| Linux x86_64 / arm64 | `rustphp-X.Y.Z-linux-<arch>.tar.gz`, `.AppImage`, `.deb`, `.rpm` |
| Windows x86_64 / arm64 | `rustphp-X.Y.Z-windows-<arch>-setup.exe`, `.msi`, `-portable.zip` |
| macOS (universal) | `RustPHP-X.Y.Z-universal.dmg` |

Verify a download with `sha256sum -c SHA256SUMS --ignore-missing`. Installed copies update
themselves from Help › Check for Updates (Microsoft Store and Linux package-manager installs
are updated by the store or the package manager).
