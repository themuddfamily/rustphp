# Release notes

All notable changes to RustPHP are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/). Early Access Program builds are tagged
`vX.Y.Z-eap.N` or `vX.Y.Z-beta.N` and published as GitHub pre-releases.

The section of a version becomes the notes of its GitHub release and the *What's New* page
that the IDE opens once after an update, so write the entries for users. When you release,
rename `[Unreleased]` to the new version and date, and start a new empty `[Unreleased]`
section above it (see the [release checklist](README.md#release-checklist)).

## [Unreleased]

### Highlights

- Navigate PHP code, inspect types and use Quick Documentation with bundled runtime
  signatures, version information and extension overloads.
- Work with Composer projects, Laravel, Symfony, Blade and Twig. Run PHPUnit and
  Pest tests and debug PHP with Xdebug.
- Use the integrated terminal, Git tools and database browser. Install PHP and
  Composer separately or configure a remote interpreter.

### Installation and updates

- [Install RustPHP from the Microsoft Store](https://apps.microsoft.com/detail/9n1dzvsm34k6)
  for Store-managed Windows updates. Standalone installations use GitHub Releases.
- Windows installers offer PHP, PHTML and Twig file associations and Explorer context
  menus. Use `--software-rendering` to start the IDE with Direct3D 12 WARP.
- The universal macOS build supports Intel and Apple silicon. Linux tarballs require
  the unixODBC runtime library.
