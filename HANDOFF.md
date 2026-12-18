# RustPHP handoff

RustPHP is a PHP IDE in Rust, forked from RustPy at commit 52d68af3 on
2026-10-22. This handoff reflects the roadmap through 2026-12-18. Consult
[roadmap.md](roadmap.md) for feature scope and the latest evidence.

## Current implementation

RustPHP is published on the [Microsoft Store](https://apps.microsoft.com/detail/9n1dzvsm34k6).
The free listing was verified on 2026-12-18. Store installations receive updates
through Microsoft. The standalone updater uses a separate GitHub Releases feed.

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
- [CI on 4cfaf7a12](https://github.com/themuddfamily/rustphp/actions/runs/50327226691)
  passed on Linux, Windows and macOS. The separate dependency audit remains disabled.
- Local Linux verification through 4cfaf7a12 passed formatting, strict Clippy in
  both configurations, the product build, binary gating, 6,801 workspace tests
  (123 ignored), 8,020 Python-enabled library tests (94 ignored), 49 script and
  harness tests, the notices check, release note extraction and PowerShell parsing.
- Five roadmap rows remain partial. The two completed rows cover the bundled PHP
  runtime and documentation. Pinned regeneration reproduced the v3 archive exactly.
  The 175 groups include Brotli, Zstandard and OpenTelemetry. Third-party coverage
  depends on upstream declarations. Manual-derived constant values are placeholders
  and the index uses the first signature. See [PHP help](docs/help/php.md).
- The Linux GUI check in `scripts/qa/php-docs-gui.sh` verified PHP availability,
  an APCu overload and the URL delivered by Shift+F1 to an intercepted opener.
  The check caught a false Composer ext-zend warning and disabled native URL handling.
  Both fixes passed the GUI rerun. The x86-64 Linux tarball built from 4cfaf7a12
  passed checksum, extraction, launcher and GUI checks with native web preview enabled.

## Remaining work

- **Product identity.** GitHub returned HTTP 200 for the empty release feed.
  The feedback and crash links reached sign-in with the correct return addresses.
  No issues were submitted. The [first standalone draft](packaging/releases/v0.1.0-draft.md)
  includes the offline asset and checksum checks. After publication, run
  `python3 scripts/qa/probe_identity_endpoints.py --output endpoints.json` again.
- **Packaging identity.** Production signing for standalone Windows packages remains
  open. [Staged signing](packaging/README.md#sign-standalone-windows-packages)
  passed mock tests. A trusted certificate and timestamp service are still required.
  The Store submission used the `themuddfamily.RustPHP` identity.
- **Distribution.** [Windows Arm64 packages](https://github.com/themuddfamily/rustphp/actions/runs/50316762850)
  and [Windows x64 packages](https://github.com/themuddfamily/rustphp/actions/runs/49781435641)
  passed, including DX12 WARP fallback. The initial x64 run had an intermittent
  version-only PHP probe result. The same packages passed on a second runner.
  Arm64 passed portable GUI, MSI, Inno and test-signed MSIX checks on b102bfea4.
  macOS Developer ID signing, notarization and physical hardware checks remain. See [WINDOWS.md](WINDOWS.md).
- **Performance.** Retain the previous Linux results. The [Windows 10k untracked
  workload](https://github.com/themuddfamily/rustphp/actions/runs/50308017707)
  on 279667c12 missed typing in two runs and completion in all three.
  After the keymap and cancellation changes, [macOS](https://github.com/themuddfamily/rustphp/actions/runs/50316767691)
  recorded 50 cancellation samples across six runs. One 100k-file run missed
  completion at 105 ms. [Windows](https://github.com/themuddfamily/rustphp/actions/runs/50316772903)
  missed typing once at 16.0398 ms. Commit 4cfaf7a12 defers hint and Code Vision
  preparation when input is waiting. The [first Windows run](https://github.com/themuddfamily/rustphp/actions/runs/50324655480)
  on that change had incomplete samples. A [second runner](https://github.com/themuddfamily/rustphp/actions/runs/50330480206)
  used the same binary and script and collected all samples. Typing p95 was
  8.8, 10.1 and 17.8 ms. Popup p95 was 85.0, 111.9 and 75.1 ms. Cancellation passed
  all three runs. Inspect PHP inspection scheduling, search synchronization and
  editor drawing in the slow frames before making further performance changes.
  The [macOS rerun on 4cfaf7a12](https://github.com/themuddfamily/rustphp/actions/runs/50330300524)
  passed all three 10k-file runs and all typing and cancellation checks.
  The three 100k-file popup p95 results were 111.2, 118.3 and 104.0 ms against
  the 100 ms target. Physical Windows and Mac hardware and GPU acceptance remain outstanding.
- **Accessibility.** Orca has prior passing evidence. [NVDA](https://github.com/themuddfamily/rustphp/actions/runs/50308017707)
  passed 68/68 steps and [default VoiceOver](https://github.com/themuddfamily/rustphp/actions/runs/49784512777)
  passed 52/52 steps including Settings. In the [native text probe](https://github.com/themuddfamily/rustphp/actions/runs/50316767691)
  the editor retained AXTextArea focus. A macOS prompt requesting VoiceOver
  control was visible during the probe. Speech and caret ranges were unavailable
  during those steps. The harness leaves permission prompts untouched.
  Keep `RUSTPHP_MACOS_NATIVE_EDITOR_TEXT=1` opt-in. Repeat with
  `native_editor_text=true` on a Mac with setup dialogs cleared to verify
  caret tracking and typed echo. By-ear checks remain outstanding.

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
