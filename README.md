# RustPHP

RustPHP is a PHP IDE modelled on reference-vendor reference-ide, written in Rust with an
[egui](https://github.com/emilk/egui) user interface. It was forked from the RustPy
Python IDE at commit 52d68af3. [roadmap.md](roadmap.md) lists every reference-ide-parity
feature and marks it done (`[x]`), partial (`[~]`) or open (`[ ]`).

> Status: early fork. The language-neutral platform inherited from RustPy (editor, navigation,
> VCS, terminal, tool windows, settings) works; PHP language support is still being built, and
> the Python-specific features listed below are RustPy's and are being moved behind cargo
> features. The roadmap is the source of truth for what is done.

![Editor](docs/images/editor.png)

## Highlights

- **Editor:** multi-caret editing, block selection, smart keys, folding, soft wrap, sticky lines,
  inlay hints, rainbow brackets and semantic highlighting, live/postfix/surround templates, macros,
  drag-and-drop, local history, Markdown preview, image viewer, rich-text copy.
- **Code insight** (own parser and type inference, typeshed stubs): completion (basic, smart,
  second-press auto-import, usage-ranked), parameter info, quick documentation, ~60 inspections
  with quick fixes, intentions, grammar checks, regex injection, run-time type collection.
- **Navigation and refactoring:** Search Everywhere, go to class/file/symbol/action (with
  "Include non-project items" over persistent library indexes and shared index bundles), find usages,
  structural search and replace, type/method/call hierarchies, rename (in place), extract
  variable/method/constant, inline, change signature, move, pull up/push down, safe delete.
- **Run, debug, test:** run configurations, debugpy-based debugger (breakpoints, frames, variables,
  watches, evaluate), pytest/unittest runner, branch coverage, profiler, Python Console with
  variables, a DataFrame viewer, Execute Selection (Alt+Shift+E), Run File in Console and
  Jupyter-style `# %%` code cells.
- **Tools:** Git (commit, diff, log/graph, branches, merge/rebase basics, stash, blame, conflicts),
  terminal, Python Packages (pip or uv) with PyPI and OSV vulnerability checks, HTTP client, SQLite
  database tools, Docker in Services, Endpoints (Flask/FastAPI/Django), Jinja2/Django templates,
  remote interpreters (SSH/Docker/WSL), Deployment (SFTP/rsync/FTP/local folders: upload, sync,
  remote browser), Tasks & Contexts, a Features Trainer.
- **Data science and BDD:** Jupyter notebook editor (cells, outputs, images, kernel), SciView table
  viewer for console variables, Gherkin `.feature` files with step navigation and behave runs.
- **Proofreading and web:** spelling and grammar checks, Emmet abbreviations in HTML/CSS/templates.
- **Other editors:** `rustphp lsp` serves the same inspections, completion, navigation, rename and
  formatting to Neovim, Helix, VS Code or Emacs over the Language Server Protocol; see
  [docs/lsp.md](docs/lsp.md).
- **AI Assistant:** chat with editor context, AI actions (explain, refactor, tests, docstrings,
  fix errors) and commit-message generation through Anthropic Messages or a configured compatible Chat Completions provider.
  Select your actual endpoint/model and password-safe credential in Settings › Tools › AI Assistant.
- **Network and secrets:** HTTP proxy settings (none, from the environment, or a manual
  HTTP/SOCKS proxy with "no proxy for" list and authentication) for PyPI and vulnerability
  lookups, the AI Assistant, the HTTP Client and issue trackers, also passed to pip and uv (Git
  and FTP deployment only follow the environment's proxy variables), server certificate
  management with an "untrusted certificate" prompt, and a password safe (OS keyring or an
  AES-encrypted file, optional master password) for the AI key and proxy and deployment
  passwords.

| Debugger | AI Assistant |
|---|---|
| ![Debugger](docs/images/debugger.png) | ![AI Assistant](docs/images/ai-assistant.png) |

Read the [user guide and help index](docs/README.md), [keymap reference](docs/keymap.md),
[architecture](docs/architecture.md) and [contributing guide](docs/contributing.md).
The [quality plan](docs/quality.md) separates authored checks from deferred verification.

## Build and run

Requirements: Rust 1.95 or newer, a C toolchain (for libgit2 and SQLite), and Python 3 for
running and analysing code. On Debian/Ubuntu:

```bash
sudo apt-get install -y build-essential pkg-config libxkbcommon-dev libwayland-dev libgtk-3-dev unixodbc-dev
cargo run --release -- /path/to/python/project
```

The database backend links unixODBC even when using SQLite or building without
`native-web-preview`. Debian/Ubuntu builds need `unixodbc-dev` for the linker
library (`libodbc.so`); running a prebuilt binary needs `libodbc2`
(`libodbc.so.2`). Installing only the runtime package does not satisfy linking.
Database-specific ODBC drivers are separate requirements for ODBC connections.

Useful command-line options: `--open-file <file>` opens a file, `--verbose` enables debug
logging, and `--welcome` starts on the welcome screen. Settings, logs and per-project files are
described in [docs/configuration-directories.md](docs/configuration-directories.md); set
`RUSTPHP_CONFIG_DIR` to use a separate configuration directory. The UI language follows the
locale environment variables (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`); Windows and macOS
apps usually get none of them, so there it starts in English. Settings › Appearance › Language
picks another one. Chinese, Japanese and Korean need a system CJK font such as Noto Sans CJK
(`fonts-noto-cjk`).

Installers and portable builds: see [packaging/README.md](packaging/README.md) (AppImage, `.deb`,
Inno Setup, macOS app bundle) and [WINDOWS.md](WINDOWS.md) for cross-building Windows binaries
from WSL.

## Development

The workspace is split into crates under [crates/](crates):

| Crate | Purpose |
|---|---|
| `rustphp` | Binary entry point and logging |
| `rustphp-ui` | The egui application: editor, tool windows, dialogs, settings |
| `rustphp-syntax` | Lossless Python lexer and parser (rowan CST) |
| `rustphp-semantic` | Scopes, module resolution, type inference, inspections, refactorings, completion |
| `rustphp-highlight` | Syntax highlighters for Python and other languages, color schemes |
| `rustphp-text` | Rope-backed documents with undo/redo |
| `rustphp-format` | Black / PEP 8 style formatter |
| `rustphp-run`, `rustphp-debug`, `rustphp-test` | Run configurations and processes, debugpy (DAP) client, test runners, coverage and profiler |
| `rustphp-console`, `rustphp-terminal` | Python Console backend, embedded PTY terminal |
| `rustphp-vcs` | Git integration (libgit2) |
| `rustphp-packages`, `rustphp-http`, `rustphp-db`, `rustphp-docker` | pip/PyPI/OSV, HTTP client, SQLite tools, Docker CLI |
| `rustphp-search`, `rustphp-templates`, `rustphp-regex`, `rustphp-grammar` | Find in files, live templates, regex injection, grammar checks |
| `rustphp-index` | Persistent symbol indexes of interpreter libraries and projects, shared index bundles |
| `rustphp-ai` | AI Assistant backend (Anthropic and compatible Chat Completions, streaming) |
| `rustphp-i18n` | UI translations (Simplified Chinese, Japanese, Korean, German, French, Spanish, Brazilian Portuguese, Russian), plural rules, system locale and CJK font lookup |
| `rustphp-plugins` | Declarative plugins (Settings › Plugins): manifests, install/enable/uninstall, Marketplace catalog, contributed templates, schemes, keymaps, tools |
| `rustphp-net`, `rustphp-secrets` | HTTP proxy and certificate trust for the IDE's own HTTP(S) requests, password safe |
| `rustphp-lsp` | Language server (`rustphp lsp`) exposing the engine to other editors |
| `rustphp-settings`, `rustphp-core` | Settings and project files, shared types |

Checks run by CI ([.github/workflows/ci.yml](.github/workflows/ci.yml)):

```bash
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### Headless UI testing

`scripts/smoke.sh` runs the IDE on a virtual X display (Xvfb) and saves a screenshot, so UI checks
never open a window on your desktop:

```bash
RUSTPHP_CONFIG_DIR=$(mktemp -d) RUSTPHP_SMOKE_DELAY=5 \
  scripts/smoke.sh <project-dir> --open-file main.py --input-script steps.txt --screenshot out.png
```

`--action <ActionId>` runs IDE actions and `--tool <name>` opens tool windows. `--input-script`
replays mouse and keyboard input (`click`, `dclick`, `rclick`, `drag`, `key S ctrl`, `type text`,
`paste`, `wait`); see [crates/rustphp-ui/src/input_script.rs](crates/rustphp-ui/src/input_script.rs).

## License

The crates declare the Apache-2.0 license in their manifests. Bundled third-party assets keep
their own licenses: reference-vendor Mono (SIL OFL, `crates/rustphp-ui/assets/fonts/OFL.txt`) and
typeshed stubs (Apache-2.0/MIT, `crates/rustphp-semantic/typeshed/LICENSE`).
