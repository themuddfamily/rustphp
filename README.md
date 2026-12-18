# RustPHP

RustPHP is a PHP IDE written in Rust with an
[egui](https://github.com/emilk/egui) user interface. It combines native PHP language
analysis with Composer, framework and template support, debugging, testing, and web tools.
The project was forked from the RustPy Python IDE at commit `52d68af3`.

The default build is PHP-only. Inherited Python IDE functionality is available through the
optional `python` Cargo feature. [roadmap.md](roadmap.md) tracks implemented and verified
features (`[x]`), partial items or outstanding verification (`[~]`), and open work (`[ ]`).
Platform acceptance, release ownership and remaining limitations are recorded there.

Windows users can [install RustPHP for free from the Microsoft Store](https://apps.microsoft.com/detail/9n1dzvsm34k6).

![Editor](docs/images/editor.png)

## Highlights

- **Editor:** multi-caret editing, block selection, smart keys, folding, soft wrap, sticky lines,
  inlay hints, rainbow brackets and semantic highlighting, live/postfix/surround templates, macros,
  drag-and-drop, local history, Markdown preview, image viewer, rich-text copy.
- **PHP code insight:** a lossless native PHP parser, symbol resolution, PHPDoc and generic
  type inference, PHP-version-aware stubs, completion, parameter info, quick documentation,
  inspections and quick fixes. An external PHP language server remains an optional backend.
- **Navigation and refactoring:** Search Everywhere, go to class/file/symbol/action, find usages,
  structural search and replace, type/method/call hierarchies, rename, extract, inline, change
  signature, move and safe delete. Persistent project/library indexes and shared index bundles
  support navigation beyond project sources.
- **PHP projects and packages:** PHP CLI interpreter and language-level settings, include paths,
  PSR-4 indexing, Composer/Packagist integration, and local or remote interpreter workflows
  through Docker/Compose, SSH, WSL and Vagrant.
- **Run, debug, test:** PHP scripts, the built-in PHP web server and web-page run configurations;
  Xdebug/DBGp and Zend debugging with breakpoints, stepping, frames, variables, watches and
  evaluation; PHPUnit and Pest runners, coverage and Xdebug profiler snapshots; PHP Console.
- **Frameworks and templates:** Laravel, Symfony, WordPress and Drupal integration, Blade,
  Twig and Smarty support, framework endpoints, and JavaScript/TypeScript and web editing.
  Quality-tool integration includes PHPStan, Psalm, PHP_CodeSniffer, PHP CS Fixer, PHPMD and Pint.
- **Tools:** Git (commit, diff, log/graph, branches, merge/rebase basics, stash, blame, conflicts),
  terminal, HTTP client, database tools, Docker in Services, Deployment
  (SFTP/rsync/FTP/local folders: upload, sync, remote browser), Tasks & Contexts, and a
  Features Trainer with PHP lessons.
- **Proofreading and web:** spelling and grammar checks, Emmet abbreviations in HTML/CSS/templates.
- **Other editors:** `rustphp lsp` serves the same inspections, completion, navigation, rename and
  formatting to Neovim, Helix, VS Code or Emacs over the Language Server Protocol; see
  [docs/lsp.md](docs/lsp.md).
- **AI Assistant:** chat with editor context, AI actions (explain, refactor, tests, docstrings,
  fix errors) and commit-message generation through Anthropic Messages or a configured compatible Chat Completions provider.
  Select your actual endpoint/model and password-safe credential in Settings › Tools › AI Assistant.
- **Network and secrets:** HTTP proxy settings (none, from the environment, or a manual
  HTTP/SOCKS proxy with "no proxy for" list and authentication) for package and vulnerability
  lookups, the AI Assistant, the HTTP Client and issue trackers, also passed to supported external tools (Git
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

Requirements: Rust 1.95 or newer and a C toolchain (for libgit2 and SQLite). Install a PHP CLI
interpreter to run PHP code and Composer for dependency workflows; configure their paths in
Settings › Languages & Frameworks › PHP. Python is not required for the default product.
On Debian/Ubuntu:

```bash
sudo apt-get install -y build-essential pkg-config libxkbcommon-dev libwayland-dev libgtk-3-dev unixodbc-dev php-cli composer
cargo run --locked --release -p rustphp -- /path/to/php/project
```

The database backend links unixODBC even when using SQLite or building without
`native-web-preview`. Debian/Ubuntu builds need `unixodbc-dev` for the linker
library (`libodbc.so`); running a prebuilt binary needs `libodbc2`
(`libodbc.so.2`). Installing only the runtime package does not satisfy linking.
Database-specific ODBC drivers are separate requirements for ODBC connections.

Plain `cargo build` or `cargo run` selects the PHP product through the workspace's
`default-members`. Python support is opt-in:

```bash
cargo run --locked --release -p rustphp --features python -- /path/to/project
```

That feature adds the inherited Python parser/analysis, Python interpreters and packages,
Python Console, debugpy, pytest/unittest, and notebook/data-science tools. Running those tools
requires the corresponding Python interpreter and packages. `--workspace` selects all crates;
it does not itself enable Python. `native-web-preview` is another optional feature; see the
[build and contribution guide](docs/contributing.md) for platform dependencies.

Useful command-line options: `--open-file <file>` opens a file, `--verbose` enables debug
logging, and `--welcome` starts on the welcome screen. Settings, logs and per-project files are
described in [docs/configuration-directories.md](docs/configuration-directories.md); set
`RUSTPHP_CONFIG_DIR` to use a separate configuration directory. The UI language follows the
locale environment variables (`LANGUAGE`, `LC_ALL`, `LC_MESSAGES`, `LANG`); Windows and macOS
apps usually get none of them, so there it starts in English. Settings › Appearance › Language
picks another one. Chinese, Japanese and Korean need a system CJK font such as Noto Sans CJK
(`fonts-noto-cjk`).

Installers and portable builds: see [packaging/README.md](packaging/README.md) (AppImage, `.deb`,
RPM, Inno Setup, MSIX, macOS app bundle) and [WINDOWS.md](WINDOWS.md) for cross-building Windows binaries
from WSL.

## Development

The workspace is split into crates under [crates/](crates):

| Crate | Purpose |
|---|---|
| `rustphp` | Binary entry point and logging |
| `rustphp-ui` | The egui application: editor, tool windows, dialogs, settings |
| `rustphp-syntax` | Lossless PHP lexer/parser and CST; optional Python syntax |
| `rustphp-semantic`, `rustphp-analysis`, `rustphp-refactor` | PHP resolution, type inference, completion, inspections and refactorings; optional Python engines |
| `rustphp-project` | PHP interpreters, language levels, Composer projects and framework configuration |
| `rustphp-highlight` | Syntax highlighters for PHP, templates and other languages, color schemes |
| `rustphp-text` | Rope-backed documents with undo/redo |
| `rustphp-format` | Native PHP PSR-12/PER formatting and external formatters; optional Python formatting |
| `rustphp-run`, `rustphp-debug`, `rustphp-test` | PHP run configurations, DBGp debugging, test runners, coverage and profiler; optional Python adapters |
| `rustphp-console`, `rustphp-terminal` | Console backends and embedded PTY terminal (PHP Console orchestration lives in UI/run) |
| `rustphp-vcs` | Git integration (libgit2) |
| `rustphp-packages`, `rustphp-http`, `rustphp-db`, `rustphp-docker` | Composer/Packagist and optional Python packages, HTTP client, database tools, Docker CLI |
| `rustphp-search`, `rustphp-templates`, `rustphp-regex`, `rustphp-grammar` | Find in files, live templates, regex injection, grammar checks |
| `rustphp-index` | Persistent PHP project/library indexes and shared index bundles; optional Python indexes |
| `rustphp-ai` | AI Assistant backend (Anthropic and compatible Chat Completions, streaming) |
| `rustphp-i18n` | UI translations (six complete catalogs; Brazilian Portuguese and Russian are partial), plural rules, system locale and CJK font lookup |
| `rustphp-plugins` | Declarative plugins (Settings › Plugins): manifests, install/enable/uninstall, Marketplace catalog, contributed templates, schemes, keymaps, tools |
| `rustphp-net`, `rustphp-secrets` | HTTP proxy and certificate trust for the IDE's own HTTP(S) requests, password safe |
| `rustphp-lsp` | Language server (`rustphp lsp`) exposing the engine to other editors |
| `rustphp-settings`, `rustphp-core` | Settings and project files, shared types |

The manually dispatched [CI workflow](.github/workflows/ci.yml) checks formatting, strict
Clippy, workspace tests, PHP-only feature gating and the binary build on Linux, Windows and
macOS. Linux also checks the opt-in Python configuration. The repository's resource-capped
verification driver provides PHP and opt-in Python check groups:

```bash
scripts/dev/verify.sh php
scripts/dev/verify.sh python  # add --full for Python integration tests
```

Follow [AGENTS.md](AGENTS.md) for local resource limits and the current verification schedule;
see [docs/quality.md](docs/quality.md) for evidence and deferred checks.

### Headless UI testing

`scripts/smoke.sh` runs the IDE on a virtual X display (Xvfb) and saves a screenshot, so UI checks
never open a window on your desktop:

```bash
RUSTPHP_CONFIG_DIR=/path/to/isolated/config RUSTPHP_SMOKE_DELAY=5 \
  scripts/smoke.sh /path/to/php/project --open-file index.php --input-script steps.txt --screenshot out.png
```

`--action <ActionId>` runs IDE actions and `--tool <name>` opens tool windows. `--input-script`
replays mouse and keyboard input (`click`, `dclick`, `rclick`, `drag`, `key S ctrl`, `type text`,
`paste`, `wait`); see [crates/rustphp-ui/src/input_script.rs](crates/rustphp-ui/src/input_script.rs).

## License

The crates declare the Apache-2.0 license in their manifests. Bundled third-party assets keep
their own licenses: the bundled fonts (licence files beside them in `crates/rustphp-ui/assets/fonts/`) and
typeshed stubs for optional Python support (Apache-2.0/MIT,
`crates/rustphp-semantic/typeshed/LICENSE`). See the packaging third-party notices for other
bundled components.
