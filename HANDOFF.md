# RustPHP handoff

RustPHP is a PHP IDE in Rust, forked from RustPy at commit 52d68af3 on
2026-10-22. This handoff reflects the roadmap through 2026-12-15. Consult
[roadmap.md](roadmap.md) for feature scope and the latest evidence.

## Current implementation

- The rename and PHP retargeting are implemented. The default product is PHP-only;
  Python support is an explicit opt-in feature. Shared language-neutral infrastructure
  remains shared. See [docs/php-retargeting.md](docs/php-retargeting.md).
- Native PHP support includes parsing, Composer/autoload indexing, semantic analysis,
  completion, inspections, navigation, refactoring, formatting, generation and PHPDoc.
  External Intelephense/Phpactor support remains an optional backend.
- PHP interpreters and run configurations, Composer, Xdebug/DBGp and Zend debugging,
  profiling, PHPUnit/Pest and other PHP test tools, frameworks, template languages,
  quality tools and web-stack integrations are implemented; individual acceptance
  evidence and limitations are recorded in the roadmap.
- RustPHP never reads RustPy's configuration directory. RustPy settings come over only
  through an explicit Import Settings of a RustPy export; see
  [docs/configuration-directories.md](docs/configuration-directories.md).

## Verification state

- All 141 inherited completed rows were re-verified in RustPHP in November 2026;
  evidence lives in [qa/reverify/](qa/reverify/). RustPy's historical evidence remains
  available through `git show 52d68af3:HANDOFF.md` and `git show 52d68af3:roadmap.md`.
- The latest recorded three-OS CI matrix is green on Linux, Windows and macOS at
  17964ba18 (run 49017475947), following the December 12 performance and accessibility
  changes. This covers formatting, strict Clippy, full suites, PHP-only gating and
  binary builds. These are recorded results, not a fresh verification of later commits.
- Linux performance targets pass, including the quiet-machine GPU runs. Windows and
  macOS have hosted-runner measurements with remaining misses and acceptance gaps.
  Platform packaging and screen-reader evidence is linked from the roadmap.
- Seven roadmap rows remain partial. Preserve existing evidence and keep `[~]` until
  the remaining implementation and required acceptance checks are complete.

## December 15 implementation awaiting verification

The v3 PHP runtime bundle covers 175 groups including Brotli, Zstandard and
OpenTelemetry. Manual-derived constants use placeholder values. Quick Documentation
combines member and class availability and shows alternate signatures. The index
uses the first signature. See [PHP help](docs/help/php.md) for coverage limits.

The updater shares the product identity and default feed with the rest of the IDE.
Crash drafts require user action. The editor borrows keymaps, blame lines and cache
keys and reuses PHP test discovery. No new latency measurements are available.

- Run Windows packaging acceptance before adding Mesa as described in
  [WINDOWS.md](WINDOWS.md). Inspect `results/warp` for adapter traces and screenshots.
  Forced mode exercises Direct3D 12 WARP. Automatic retry needs a machine on which
  OpenGL startup fails. Also run the native Arm64 MSIX workflow and Windows
  performance with `perf_only=native10k-untracked`.
- Check VoiceOver Settings announcements and selection with the default editor.
  Repeat with `native_editor_text=true` to probe caret tracking and typed echo.
  The experimental editor is opt-in via `RUSTPHP_MACOS_NATIVE_EDITOR_TEXT=1`.
  Keep the default until native speech and editing behavior are confirmed.

## Remaining work

- Release services and identity: live acceptance of GitHub update, feedback and crash
  links and production release signing remain. The Partner Center identity is configured as `themuddfamily.RustPHP`;
  Store package 1.1.0.0 was install-verified and submitted by the owner on December 14.
  Certification is pending; do not describe the Store identity as a placeholder.
- Distribution: macOS Developer ID signing/notarization and real-hardware acceptance;
  Windows Arm acceptance and verification of software fallback without OpenGL 2.0.
- Performance: Windows typing tails on the software renderer, the Windows 10k-untracked
  files case, macOS cancellation samples and popup misses, and real Windows/Mac hardware
  and GPU acceptance. See [qa/performance/REPORT-php.md](qa/performance/REPORT-php.md).
- Accessibility: VoiceOver typed echo/caret tracking, its failing Settings Accessibility
  page selection step, and by-ear checks on real machines. Linux Orca and Windows NVDA
  already have passing automated acceptance evidence.
- Runtime stubs and bundled documentation: the independent bundle has narrower coverage
  for some third-party extensions and varying documentation/return-type precision;
  bundled-documentation GUI verification remains deferred.

## Continuing work

- Follow [AGENTS.md](AGENTS.md): bounded feature worktrees, explicit owned-file commits,
  integration by the orchestrator, and final verification before an agent-initiated push.
  Defer suites, GUI checks and benchmarks during feature implementation.
- Coordinate builds centrally. Local verification must use at most two CPU cores,
  two Cargo jobs, two Rayon workers and two Rust test threads at reduced priority,
  with inherited CPU affinity. Follow [docs/build-footprint.md](docs/build-footprint.md)
  to avoid stale worktree artifacts and unnecessary duplicate builds.
- Keep at most ten top-level RustPHP temporary folders and place isolated smoke/test
  `TMPDIR`s inside an existing RustPHP temporary root.
- [docs/architecture.md](docs/architecture.md) and
  [docs/contributing.md](docs/contributing.md) describe the workspace and change workflow.
  Read the latest progress within each roadmap row: older chronological notes may
  describe gaps subsequently closed.
