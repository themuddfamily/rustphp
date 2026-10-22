# Changelog

All notable changes to RustPHP are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/). Early Access Program builds are tagged
`vX.Y.Z-eap.N` or `vX.Y.Z-beta.N` and published as GitHub pre-releases.

The section of a version becomes the notes of its GitHub release and the *What's New* page
that the IDE opens once after an update, so write the entries for users. When you release,
rename `[Unreleased]` to the new version and date, and start a new empty `[Unreleased]`
section above it (see [packaging/README.md](packaging/README.md#release-checklist)).

## [Unreleased]

### Changed

- RustPHP is forked from RustPy (a PyCharm-like Python IDE) at 52d68af3 and renamed: the
  `rustphp` binary, the `rustphp` configuration directory and `.rustphp` project folders.
  RustPy's configuration directory is never read; to bring RustPy settings over, export them
  in RustPy (File › Manage IDE Settings › Export Settings) and import that file in RustPHP.
  The entries below were written for RustPy and still describe its Python features.

### Added

- **Help › Check for Updates…** looks for a newer release on GitHub and shows its release
  notes, with **Download**, **Ignore This Update** and **Remind Me Later**.
- **Settings › Appearance & Behavior › System Settings › Updates**: check for updates on
  startup (at most once a day) on the *Stable Releases* or *Early Access Program* channel,
  the time of the last check, and the repository that releases come from.
- **Help › What's New in RustPHP** shows the changes of the running version; it opens by
  itself once after RustPHP is updated.
- Linux packages: `.rpm`, a Flatpak manifest, a Snap (classic confinement) and AppStream
  metadata for software centers; packages for 64-bit Arm (aarch64). *Open With* in file
  managers offers RustPHP for Python files and Jupyter notebooks.
- Windows: builds for Windows on Arm (arm64). The installer can associate `.py`, `.pyw`,
  `.pyi` and `.ipynb` files with RustPHP, add *Edit with RustPHP* and *Open Folder as RustPHP
  Project* to the Explorer context menu and add RustPHP to `PATH`; the uninstaller removes
  all of it again.
- macOS: one universal app for Apple silicon and Intel Macs. Finder's *Open With* lists
  RustPHP for `.py`, `.pyi` and `.ipynb` files, and the app bundle contains a `rustphp`
  command-line launcher.
