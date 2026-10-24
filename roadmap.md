# RustPHP — a rustphp clone written in Rust: Feature Roadmap

**RustPHP — rustphp-equivalent IDE in Rust, forked from RustPy at 52d68af3 (2026-10-22).**
The fork (commit 22c6ce1d) mechanically renamed every `rustpy`/`RustPy` identifier to
`rustphp`/`RustPHP`. Everything that is not tied to Python carries over as is. This document
lists every rustphp rustphp feature RustPHP aims to reproduce. rustphp bundles WebStorm's
web stack and DataGrip's database tools. The roadmap is the single source of truth for progress.

Legend: `[ ]` not started · `[~]` in progress / partial (implementation complete, verification
deferred, or only part done) · `[x]` done (implemented + verified)

- Rows marked "inherited from RustPy" are language-neutral platform features. RustPy verified
  them at 52d68af3. They stay `[x]` (or `[~]` if they were partial in RustPy), but they still need
  re-verification in RustPHP, which takes place in the final verification stage (see AGENTS.md).
  RustPy's detailed verification evidence lives in RustPy's history (`git show 52d68af3:roadmap.md`).
- `(P1)` … `(P5)` give the delivery phase of a new item (see the phase plan).
- *(opt)* marks optional/stretch items that rustphp supports only through plugins or at reduced depth.

---

## Phase plan

| Phase | Theme | Goal / exit criteria |
|------:|-------|----------------------|
| P1 | Rename & build green, product identity | Workspace builds and tests are green after the rename. The product identity (name, icons, config dirs, update feed, installers, CLI `rustphp`/`pstorm` shim) is rustphp-like. Python-only subsystems are feature-gated off and `.php` is the primary file type. |
| P2 | PHP basics on the platform | PHP lexer + highlighting (TextMate PHP grammar as fallback). PHP smart keys, live and file templates. An **LSP stopgap** (Intelephense / Phpactor through the existing LSP client (`rustphp_run::language_server`)) provides completion, navigation, diagnostics, rename and formatting. Also in this phase: PHP CLI interpreter discovery (local + Docker/Compose/WSL/SSH/Vagrant), language level, Composer, and the PHP Script / built-in web server / web page run configurations. |
| P3 | Debug & test | Xdebug (DBGp) step debugging with zero-configuration debugging, path mappings, validation and Zend Debugger. Xdebug profiler snapshots. PHPUnit and Pest runners with coverage. |
| P4 | Native PHP analysis | Lossless PHP parser, semantic model (PSR-4 index, rustphp-stubs, PHPDoc/generics type inference). Native completion, inspections, quick-fixes, refactorings, formatter (PSR-12/PER) and code generation replace the LSP stopgap (LSP stays as an optional backend). |
| P5 | Frameworks, templates, quality tools, web stack | Laravel, Symfony, WordPress and Drupal, plus Blade, Twig and Smarty. PHPStan, Psalm, PHP_CodeSniffer, PHP CS Fixer, PHPMD and Pint. Codeception, Behat and PHPSpec. SQL in PHP strings, endpoints, deeper JS/TS/Vue/React and Laravel Sail dev environments. |

---

## 0. Foundation & architecture

### 0.1 Workspace layout
- [x] Cargo workspace with one crate per subsystem (`rustphp-text`, `-syntax`, `-semantic`, `-analysis`, `-templates`, `-refactor`, `-format`, `-highlight`, `-project`, `-run`, `-debug`, `-test`, `-vcs`, `-search`, `-terminal`, `-console`, `-settings`, `-ui`, `-lsp`, `-db`, `-http`, `-docker`, `-deploy`, `-emmet`, `-spell`, `-grammar`, `-regex`, `-textmate`, `-index`, `-plugins`, `-updates`, `-net`, `-secrets`, `-i18n`, `-ai`, `-gherkin`, `-packages`, `-notebook`, `-cli`, `-core`, binary `rustphp`) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Shared `rustphp-core` utilities: file IDs, VFS abstraction, cancellation tokens, background task scheduler, event bus — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Virtual file system with change watching, external-change detection and reload prompts — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Persistent caches / indexes with invalidation ("Invalidate Caches") — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Logging, diagnostics bundle, crash reporting hooks — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] CI: `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, headless UI smoke test — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Mechanical rename** (P1): crates, binaries, config/system dirs, product strings and new installer GUIDs renamed in 22c6ce1d. Remaining work: a full build, `cargo test` and the Xvfb smoke must be green after the rename. Grep for `rustpy`/`PyCharm`/`charm` leftovers in strings, docs, packaging, `qa/` and `scripts/`. Migrate (or deliberately not import) RustPy config dirs. Verified 2026-10-22 at b6dccbb3: workspace build green; workspace tests 6700 pass (1 load-flaky `orphan_cleanup` SIGKILL case passes alone); leftovers fixed, `pstorm` shim, RustPy config dirs deliberately not read (explicit Import Settings of a RustPy export, tested); Xvfb smoke opens .php/.blade.php/.twig with RustPHP branding.
- [~] **Python subsystem gating** (P1): put the Python-only code behind cargo features or remove it from the default build. That covers the Python parser/semantic model, typeshed, the debugpy backend, the Python console helper, `rustphp-notebook`, Python package managers, Django/Flask/FastAPI adapters and Python inspections. The binary must start with no Python UI surfaced: no "Python Interpreter" widgets, no Python file templates, no Jupyter or SciView. Language-neutral tests stay enabled. Progress 2026-10-22 at b6dccbb3: `python` cargo feature (off in the `rustphp` binary) gates rustphp-notebook + typeshed and hides all Python UI (actions, tool windows, 12 settings pages, interpreter widget, templates, scratch languages, startup probes); both feature configs compile + clippy clean; 4360 tests pass; Xvfb smoke shows no Python UI. Missing: compile-level gating of the Python parser/semantic model, inspections, debugpy, console helper, package managers, framework adapters; `.py` files still get Python support; New Project dialog still Python-flavoured; Python-off config only compile-checked.
- [x] **Crate retargeting plan** (P1): document how each crate maps to PHP. `rustphp-syntax` gets the PHP lexer/parser, `rustphp-semantic` the PHP resolver/types, `rustphp-analysis` the PHP inspections, `rustphp-format` the PHP formatter, `rustphp-project` PHP interpreters, Composer and include paths, `rustphp-debug` DBGp, `rustphp-test` PHPUnit/Pest, and `rustphp-packages` Composer/Packagist. Write it as an architecture note in `docs/`. Verified 2026-10-22 at 7f763798: `docs/php-retargeting.md` covers all 41 crates (role, neutral vs Python-only, phase, new modules), layering diagram and LSP→native hand-over; linked from `docs/architecture.md` and `docs/README.md`.
- [~] **Product identity** (P1): RustPHP name, logo and app icons (all sizes, Windows `.ico`, macOS `.icns`, Linux hicolor), splash/About dialog, window class / desktop file / AppStream metadata, bundle ID, MSIX identity, update feed URL and channel names, crash/feedback endpoints, default `.php`/`.phtml`/`.blade.php`/`.twig` file associations in installers, `rustphp` launcher plus `pstorm` shim (rustphp's CLI name), default keymap/theme matching rustphp defaults, Welcome screen copy ("New Project" → PHP project types). Progress 2026-10-22 at ee632fce: logo + generated icons (hicolor/.ico/.icns/MSIX), `rustphp_core::identity` single source (app id `dev.rustphp.RustPHP`, window class, feed/channels, endpoints, associations, defaults; drift tests vs packaging), About/Welcome copy + PHP project-type list, window icon/class, `pstorm` shim, rustphp defaults; core/settings/cli/ui tests pass, clippy clean, Xvfb welcome screenshot by agent. Missing: splash window, embedded `rustphp.exe` icon resource.

### 0.2 Text buffer (`rustphp-text`)
- [x] Rope-backed document with O(log n) edits and line/column ⇄ offset mapping — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] UTF-8 storage with code-point and UTF-16 column conversions (for LSP/DAP) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Line-ending detection and normalization (LF / CRLF / CR), mixed endings warning — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Encoding detection (UTF-8 with/without BOM, UTF-16, Latin-1) and transcode on load/save — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP encoding specifics** (P2): warn on a UTF-8 BOM before `<?php` (it breaks headers), honour `declare(encoding='…')`, and a per-directory default encoding for legacy ISO-8859-x / Windows-125x PHP code. Progress 2026-10-24 at 90702c16: BOM-before-`<?php` warning, `declare(encoding=…)` honoured on read + mismatch warnings, legacy Windows-125x/ISO-8859-x/KOI8 codecs in per-directory rules; tests pass. Missing: legacy code pages in the status-bar encoding menu.
- [x] Edit transactions, command merging for typing — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Undo/redo tree with caret and selection restore, undo grouping per command — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Document versioning + change events for incremental consumers — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Marker/anchor ranges that survive edits — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Read-only documents, modification flag, "file changed on disk" states — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Trailing whitespace stripping and final newline enforcement on save — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Large-file mode — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 0.3 GUI shell (`rustphp-ui`)
- [x] eframe/egui application window, HiDPI/fractional scaling, Wayland + X11 — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Main layout: menu bar, toolbar, navigation bar, editor area, tool-window stripes, status bar — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Open folder as project, restore last session, multiple windows — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Editor widget: monospace rendering, ligatures toggle, font fallback, emoji — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Editor tabs with modified indicator; project file tree — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Keymap-driven shortcut dispatch and action system — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Command palette / Find Action — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Theme engine: Darcula, IntelliJ Light, High Contrast, custom JSON themes — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Headless mode for tests — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

---

## 1. Editor

### 1.1 Rendering & appearance
- [x] Syntax highlighting engine with color scheme attributes — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP highlighting attributes** (P2): keywords, `<?php`/`?>` tags, inline HTML (rendered with the HTML highlighter), variables, `$this`, superglobals, heredoc/nowdoc bodies and identifiers, interpolated variables/expressions inside double-quoted strings, escape sequences (valid/invalid), casts, attributes `#[…]`, PHPDoc tags/types/variables, constants, numbers, operators, named arguments, function/method/class/interface/trait/enum declarations and calls, static members, magic constants (`__DIR__`, `__CLASS__` …), magic methods. Default colors match rustphp's Darcula / IntelliJ Light / High Contrast. Progress 2026-10-22 at 68a82f52: `Language::Php` uses the native lexer; 38 `PHP_*` attribute keys with per-scheme defaults (Darcula spot-checked: vars 9876AA, keywords CC7832, fn decl FFC66D), `.icls` round trip; highlight+ui tests pass; Xvfb smoke shows coloured PHP. Missing: check explicitly set defaults (PHPDoc type/var, IntelliJ Light constants, PHP tag) against real rustphp schemes.
- [x] Semantic highlighting (rainbow locals/parameters) toggle — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Line numbers, current-line highlight, caret row — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Gutter: fold markers, breakpoints, bookmarks, run icons, VCS markers, implementation/override icons, quick-fix bulb — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Error stripe with inspection widget summary — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Indent guides, right-margin guides, hard-wrap at right margin — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Soft wrap, wrap indicator, soft-wrap indent — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Show whitespace, line separators, method separators, breadcrumbs, CSS color preview — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Code folding engine with outline, placeholders, collapsed-by-default options, custom region comments — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP folding** (P2): class/function/closure bodies, `use` import blocks (collapsed by default option), PHPDoc blocks, attribute lists, array literals, heredoc, `<?php … ?>` blocks inside HTML, `// region` / `// endregion` and `// <editor-fold desc="…">`. Progress 2026-10-24 at 90702c16: native folder (class/function/closure bodies, `use` blocks as imports, PHPDoc, attributes, arrays, heredoc, `<?php ?>` in HTML, region/editor-fold comments); LSP folding ranges ignored for PHP; tests pass; Xvfb smoke shows folded `use` block and method. Missing: GUI check of collapse-by-default for PHP.
- [x] Sticky lines (sticky scroll of enclosing scopes) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Inlay hints framework (parameter names, types, usages count / Code Vision, VCS author) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP inlay hints** (P4): parameter name hints at call sites (skip when the argument is a named argument or a same-named variable), inferred return types on closures/arrow functions, inferred `@var` types, method chain types, Code Vision usages/implementations counts on classes/methods.
- [x] Caret styles, zoom, ligatures, fallback fonts — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Reader mode for library/read-only files — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Rendered PHPDoc in reader mode** (P4): render `/** … */` blocks (summary, description Markdown, `@param`/`@return`/`@throws`/`@see`/`@link`/`{@inheritDoc}`) inline in vendor/stub files with the gutter toggle.
- [x] Scrollbars with error-stripe preview, smooth scrolling, scroll beyond end — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Highlight matching brace / tag, highlight current scope — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Highlight usages of element under caret (read/write) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP exit-point / exception highlighting** (P4): caret on `function` highlights `return`/`throw`/`yield`/`exit`. Caret on `catch (X $e)` highlights the statements that throw `X`. Caret on `throws` in PHPDoc highlights the throw sites.
- [x] Virtual space / column selection, sticky selection — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 1.2 Core editing operations
- [x] Language-neutral typing, indent/unindent, smart tabs, tab & indent size — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Smart Keys framework: auto-close brackets/quotes, surround selection, overtype, smart backspace/Home/End, camel humps, jump outside bracket with Tab, reformat on paste — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP smart keys** (P2): auto-indent after `{`, `(`, `[`, `:` (alternative syntax `if (): … endif;`), `case`/`default`. Auto-close `<?php` / `?>`. Insert a PHPDoc stub on `/**` + Enter (params, return, throws). Continue `*` inside PHPDoc. Typing `$` in a string keeps interpolation. Auto-insert `;`/`()` on completion of calls. "Insert `$` before variable names" when completing. Smart Enter between `{}`. Convert `'` → `"` when typing `$` in a single-quoted string is offered as an intention (no auto change). Settings › Editor › Smart Keys › PHP page. Progress 2026-10-24 at 90702c16: Enter indent/pair split, alternative syntax + case/default, PHPDoc continuation and `/**` stub (@param/@return/@throws/@var), closer re-indent, `<?` → `<?|?>`, `{$var}`, quote-conversion intention, `$`/`();` on completion, Smart Keys › PHP page; tests + Xvfb smoke of the stub. Missing: "$ in string keeps interpolation" beyond `{$`.
- [x] Multiple carets, selection extend/shrink framework, duplicate/delete/join/split lines, move line — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP structure-aware editing** (P4): extend selection over variable → expression → statement → block → method → class; move statement up/down across PHP statements and class members; move element left/right for arguments/array items/parameters; PHP-aware join lines (concatenations, `use` statements, chained calls).
- [x] Line/block comment actions — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP comments** (P2): `//` line comment (with `#` option), `/* */` block comment, comment inside `?>…<?php` HTML regions uses `<!-- -->`, PHPDoc `/** */` generation via Ctrl+Shift+/ on a declaration line. Progress 2026-10-24 at 90702c16: `//`/`#` line comments, `/* */`, `<!-- -->` in HTML regions, Ctrl+Shift+/ PHPDoc on declarations; unit tests pass. Missing: Xvfb check.
- [x] Toggle case, sort/reverse/dedupe lines, convert indents, trim whitespace — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Complete Current Statement for PHP** (P4): Ctrl+Shift+Enter adds a missing `;`, closes parentheses/brackets, adds `{}` after `if`/`foreach`/`function`/`class` and places the caret inside.
- [x] Live-template insertion and surround-with framework — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP surround / unwrap** (P2 templates, P4 unwrap): surround with `if`, `if/else`, `while`, `do/while`, `for`, `foreach`, `try/catch`, `try/finally`, `function`, closure, `<?php ?>`, region comments. Unwrap/remove `if`/`else`/`while`/`for`/`foreach`/`try`/braces.
- [x] Overwrite mode, drag & drop text, hippie completion, Emacs-style kill ring, column editing, scroll/caret navigation, read-only toggle — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 1.3 Clipboard
- [x] Cut/copy/paste, paste from history, paste simple, copy as rich text, multi-caret clipboard, large-paste warnings — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Copy Path variants (absolute, relative, path:line, file name, content/source root) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP Copy Reference** (P4): Ctrl+Alt+Shift+C copies an FQN such as `\App\Http\Controllers\UserController::store()`, `\App\Models\User::$fillable` or `\App\FOO`; pasting a copied reference into code inserts the short name plus a `use` import.
- [ ] **PHP smart paste** (P4): adjust indentation, and "Add imports on paste" (`use` statements for classes referenced in pasted code: always/ask/never). Also offer to escape pasted text inside strings, and to convert pasted PHP-less code inside `?>` regions.

### 1.4 Find / replace in editor
- [x] Find/replace bars with regex, preserve case, in-selection, context filters; find next/previous/word at caret; history; occurrence counter; incremental search; highlight usages; go to line:column — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 1.5 Editor tabs, splits, windows
- [x] Tabs (pin, limits, placement, coloring, drag), splits, detached windows, Recent Files / Recent Locations, Switcher, navigation history, preview tab, reopen closed tab, editor title actions — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Non-text editors: image viewer, hex viewer, large file viewer, SVG preview, Markdown preview, HTML web preview, CSV table, diff editors — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 1.6 Scratches, bookmarks & misc
- [x] Scratch files and buffers (any language), "Scratches and Consoles" node — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP scratch files** (P2): a PHP scratch runs with the project CLI interpreter (Run/Debug from the gutter) and is resolved against the project's autoloader so project classes are available. Progress 2026-10-24 at 90702c16: PHP scratches run with the project interpreter from the project root with `vendor/autoload.php` prepended (real run test). Missing: Debug from gutter (P3).
- [x] Bookmarks (mnemonic, lists, tool window), favorites merged into bookmarks — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] TODO patterns, highlighting and multi-line continuation — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Spell checking with bundled/user/project dictionaries — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP spelling data** (P2): replace typeshed-derived identifier words with PHP core/extension function/class names from rustphp-stubs; check PHP identifiers, comments, PHPDoc and string literals; suppress `$` prefix and snake/camel case per PHP naming.
- [x] Grammar checking in comments/docs/commit messages/Markdown — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Language injection framework (injection comments, temporary injections, edit fragment in separate editor, regex/HTML/JSON/YAML/Markdown injection) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP language injections** (P5): SQL in strings passed to PDO/mysqli/Doctrine/Eloquent `DB::raw`/`whereRaw`. Regex in `preg_*` patterns, with delimiters and modifiers understood. HTML/JS/CSS in strings and heredocs. Heredoc/nowdoc injection by label (`<<<SQL`, `<<<HTML`, `<<<JSON`, `<<<XML`, `<<<JS`). `/** @lang SQL */` and `// language=SQL` comments. `#[Language('SQL')]` attribute on parameters. Injection settings rules for PHP (function name + parameter index). XPath/JSON in strings.
- [x] Parameter Info popup framework — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP Parameter Info** (P2 via LSP, P4 native): Ctrl+P shows the signature with the current parameter highlighted, named-argument awareness, variadics, default values, overloads from `@method` tags/stubs. P2 via LSP done at 0a0530b7 (real Intelephense test); native P4 part outstanding.
- [x] Quick Documentation popup/tool window framework, Quick Definition, Context Info, error descriptions, intention bulb, external-change dialogs — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP Quick Documentation** (P2 via LSP, P4 native): render PHPDoc (Markdown descriptions, `@param`/`@return`/`@throws`/`@deprecated`/`@see`/`{@link}`), the signature with resolved types, inherited docs (`{@inheritDoc}` and parent lookup), php.net docs for core functions (bundled rustphp-stubs docs plus a configurable external documentation URL `https://www.php.net/manual/en/function.%s.php`), keyword documentation, Composer package info for vendor classes. P2 via LSP done at 0a0530b7 (real Intelephense test); native P4 part outstanding.
- [x] Code style application on typing/paste, EditorConfig support, encoding/line separator widgets, macros, quick lists, compare actions, reload/synchronize/autosave/safe write, accessibility basics — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 1.7 Live templates, postfix completion, Emmet
- [x] Live Templates engine (variables, `$END$`, `$SELECTION$`, predefined functions, contexts, groups, editor UI, import/export, surround templates) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP live template contexts & functions** (P2): contexts PHP (statement, expression, class member, comment, string, PHPDoc), HTML-in-PHP; functions `phpVar()`, `phpCollectionVar()` / `phpSuggestVariableName()`, `phpClassName()`, `phpNamespace()`, `phpFunctionName()`, `phpMethodName()`, `phpElementType()`.
- [ ] **Bundled PHP live templates** (P2): `fore`, `forek`, `fori`, `itar`, `if`, `else`, `ifel`, `sw`, `swc`, `tc`/`try`, `thr`, `ret`, `eco`, `inc`, `inco`, `rqr`, `rqro`, `pubf`, `prof`, `prif`, `pubsf`, `prosf`, `prisf`, `const`, `fn`/`fnc`, `__con`, `__get`, `__set`, `__isset`, `__unset`, `__call`, `__toString`, `__inv`, `rett`, `vdump`, `dd` (Laravel), `phpunit` test method, `pest` `it`/`test`, PHPDoc tag templates (`@param`, `@var`).
- [x] Postfix completion engine with enable/disable and custom templates — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP postfix templates** (P4): `.if`, `.not`, `.nn`/`.notnull`, `.null`, `.isset`, `.empty`, `.unset`, `.return`, `.echo`, `.var`, `.const`, `.field`, `.f`/`.fore`, `.forek`, `.par`, `.new`, `.throw`, `.switch`, `.match`, `.inst` (instanceof), `.isnot`, `.sprintf`, `.dd`/`.dump` (framework-aware).
- [x] Emmet for HTML/CSS/XML with preview, surround, filters, custom snippets — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Emmet in PHP/Blade/Twig** (P5): expand HTML abbreviations in inline-HTML regions of `.php` files and in Blade/Twig templates.

### 1.8 Code generation (Alt+Insert) & file templates
- [ ] **PHP Generate menu** (P4): Constructor (pick fields → constructor, optionally with promoted properties, PHPDoc and parent constructor call), Getters, Setters, Getters and Setters (fluent setters option, templates "PHP Getter Method"/"PHP Setter Method"), Implement Methods (Ctrl+I), Override Methods (Ctrl+O; with `parent::` call and `#[\Override]` attribute option for PHP 8.3+), PHPDoc blocks, `__toString`, Test (Create PHPUnit/Pest test), Copyright. Settings for field-name prefixes (`m_`, `_`).
- [x] File and Code Templates engine (Velocity-like syntax, includes, per-project templates, "Save File as Template", reformat) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Bundled PHP file templates** (P2): PHP File, PHP Class, PHP Interface, PHP Trait, PHP Enum (pure/backed), PHP Function File, PHPUnit Test, Pest Test, PHPSpec spec, Codeception test, Behat context, Blade view, Twig template, `composer.json`, `phpunit.xml.dist`, `.php-cs-fixer.php`, `phpstan.neon`. Includes "PHP File Header" and the code templates "PHP Class Doc Comment", "PHP Function Doc Comment", "PHP Field Doc Comment", "PHP Getter/Setter Method", "PHP Constructor", "PHP Implemented/Overridden Method Body". Variables `${NAMESPACE}`, `${NAME}`, `${CLASS_NAME}`, `${TYPE_HINT}`, `${STATIC}`, `${FIELD_NAME}`.
- [x] Copyright profiles and "Update Copyright" — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] "New" menu in Project View (file, directory, HTML, stylesheet, JS/TS, Data Source, HTTP Request, EditorConfig, scratch, edit file templates) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **New PHP Class dialog** (P2): New › PHP Class / Interface / Trait / Enum with name, namespace (pre-filled from the PSR-4 root of the target directory), file name, directory, parent class / interfaces, template; namespace autocompletion; creates the directory structure matching PSR-4.

---

## 2. PHP language intelligence

### 2.1 Lexer & parser (`rustphp-syntax`)
- [x] **PHP lexer** (P2): PHP 5.6–8.5 token set. Inline HTML, `<?php` / `<?=` / `?>` (and short `<?` when `short_open_tag` is on). Single/double-quoted strings with interpolation (`$a`, `$a->b`, `$a[0]`, `{$expr}`, `${name}`). Heredoc/nowdoc (flexible syntax from PHP 7.3). Casts and comments (`//`, `#`, `/* */`, `/** */`). `#[` attributes, `?->`, `...`, `<=>`, `??`, `??=`, `**`, `|>` pipe (8.5). Numeric literals (`0x`, `0b`, `0o` octal from 8.1, `_` separators). `__halt_compiler()`. Keyword-as-identifier contexts. Recovery from unterminated strings/comments. Verified 2026-10-22 at d0177c9c: `rustphp_syntax::php` lossless lexer; fixtures match PHP 8.4 `token_get_all()` and 790/790 Composer sources identical; 20k-input fuzz (lossless, no panic), 5k random-edit incremental relex == full lex; syntax+highlight tests 289/0, clippy clean.
- [x] **TextMate PHP grammar fallback** (P2): bundle the PHP (and Blade/Twig) TextMate grammars through `rustphp-textmate` so highlighting works before the native lexer lands. Verified 2026-10-22 at b6dccbb3: bundled VS Code PHP (+HTML/CSS/JS), Laravel Blade, Twig grammars with root-grammar injections; textmate+ui tests pass; Xvfb smoke shows highlighted .php, .blade.php (Blade) and .html.twig (Twig).
- [ ] **PHP parser with lossless CST + typed AST** (P4): namespaces (braced and unbraced), `use` (class/function/const, group use), declare, classes/interfaces/traits/enums (pure & backed, `implements`, constants, methods, cases), anonymous classes, readonly classes/properties, property hooks (`get`/`set`, PHP 8.4), asymmetric visibility (`public private(set)`, PHP 8.4), typed class constants (8.3), constructor property promotion, attributes everywhere, union/intersection/DNF types, `static`/`never`/`mixed`/`void`/`null`/`false`/`true` types, functions/closures (`use`, `static fn`), arrow functions, first-class callable syntax `strlen(...)`, named arguments, spread (incl. string keys), `match`, nullsafe `?->`, `new` in initializers, `new` without parentheses in member access (8.4), `throw` expression, `list()` / `[]` destructuring with keys and references, references `&`, alternative control syntax, `goto`/labels, `static`/`global` vars, `yield`/`yield from`, `clone` (with-expression in 8.5), `exit()` as a function (8.4), the pipe operator `|>` (8.5), `#[\NoDiscard]` (8.5), `final` promoted properties, inline HTML nodes.
- [ ] **Error recovery & diagnostics** (P4): best-effort tree with error nodes; precise messages (missing `;`, unexpected `}`, unclosed string, expected expression, "did you mean `=>`"); never panics (fuzzed); no false errors on a corpus (php-src tests accepted by `php -l`, Laravel, Symfony, WordPress, Drupal, Magento, top-1000 Packagist packages).
- [ ] **Incremental re-parse** (P4): reuse unchanged subtrees, results identical to a full parse (fuzz-checked), < 100 ms for 50k-line files.
- [ ] **Syntax tree query API** (P4): node kinds, traversal, find node at offset, enclosing class/function/statement, PHPDoc attachment to declarations.
- [~] **PHP language level** (P2 setting, P4 diagnostics): Settings › PHP › PHP language level 5.6 … 8.5. Auto-detected from `composer.json` `require.php` (lowest matching version) with a "Synchronize with composer.json" option. Status-bar widget. Per-project setting stored in `.rustphp/php.xml`. Version-gated diagnostics such as "Enums are available since PHP 8.1" with a "Switch to PHP 8.1 language level" fix. Progress 2026-10-22 at a06d8490: P2 setting done (`.rustphp/php.xml`, composer `require.php` lowest-match sync, Settings › PHP › Language Level; constraint parser tested). Missing: status-bar widget (in progress), P4 version diagnostics.
- [ ] **Auxiliary file parsers** (P2): `composer.json`/`composer.lock` (JSON schema), `phpunit.xml(.dist)` (XSD), `php.ini`/`.user.ini` (directive highlighting and completion of known directives), `.env`, `phpstan.neon`/`.neon` (NEON), `psalm.xml`, `.php-cs-fixer(.dist).php`, `phpcs.xml`, `.rustphp.meta.php`. Blade/Twig/Smarty come in P5.
- [ ] **Golden-file tests** (P4): AST compared with `nikic/php-parser` JSON dumps for php-src tests and the framework corpus; round-trip CST printer is byte-identical.

### 2.2 Semantic model (`rustphp-semantic`)
- [ ] **Autoload-aware project index** (P4): read `composer.json` `autoload`/`autoload-dev` (PSR-4, PSR-0, classmap, files) of the project and of every installed `vendor/*/*/composer.json`. Also read `vendor/composer/autoload_*.php` / `installed.json`. Include paths (Settings › PHP › Include Path), excluded dirs, and multiple PHP versions of the same class (duplicate class handling, prefer project over vendor).
- [ ] **PHP runtime stubs** (P4): bundle rustphp `rustphp-stubs` (Apache-2.0) for core and extensions. Settings › PHP › PHP Runtime enables/disables extensions, with auto-detection from the interpreter's `php -m` and `composer.json` `ext-*` requirements. Version-specific signatures via `#[rustphpStubsElementAvailable]`. Custom stub directories.
- [ ] **Symbol table & scopes** (P4): namespaces and name resolution rules (fully qualified, qualified, unqualified with global fallback for functions/constants, `namespace\` relative). `use` aliases. Classes/interfaces/traits/enums with members, trait `use` with `insteadof`/`as`, inheritance (single class, multiple interfaces, traits), magic members. Function scopes, closures with `use` capture (by value/by reference), arrow functions auto-capture, `global`/`static` variables, `compact`/`extract` awareness, `$GLOBALS`, variable variables (best-effort), `list()` destructuring, `foreach` key/value, `catch` variables, read/write classification and undefined/possibly-undefined flow analysis (CFG over if/switch/match/loops/try/finally/goto).
- [ ] **Type system** (P4): scalar types, `array`, `iterable`, `callable`, `object`, `mixed`, `void`, `never`, `null`, `false`, `true`, `static`, `self`, `parent`, nullable `?T`, union, intersection and DNF types, class types, enums, closures with signatures. Advanced PHPDoc types: `int<0, max>`, `positive-int`, `non-empty-string`, `class-string<T>`, `list<T>`, `array<K, V>`, `non-empty-array`, `array{key: T, 0: U, ...}` shapes, `object{…}`, `callable(int): string`, `Closure(T): U`, literal types, `key-of`/`value-of`, `T[K]` offset access, conditional types `($x is int ? A : B)`, `@psalm-`/`@phpstan-` prefixed variants (prefixed tags win over plain ones).
- [ ] **Generics** (P4): `@template` (+ `of` bound, `= default`, `-covariant`/`-contravariant`) on classes/interfaces/traits/functions/methods. `@extends`/`@implements`/`@use` with type arguments, `@template-extends`. Generic inference from arguments (incl. `class-string<T>`). Generic collections (Doctrine `Collection<TKey, TValue>`, Laravel `Collection`, `Generator<TKey, TValue, TSend, TReturn>`, `Iterator`, `ArrayAccess`).
- [ ] **Type inference** (P4): declared types plus PHPDoc (`@var` inline/block, `@param`, `@return`, `@property(-read/-write)`, `@method`, `@mixin`). Assignments, `new`, `clone`, operators, array literal shapes, calls (incl. dynamic `static::`, `new static`), return-type inference for untyped functions. Closures/arrow functions, `match`, ternary/`??`, generators. Narrowing: `instanceof`, `is_*()`, `isset`/`empty`/`null` checks, `assert()`, `@phpstan-assert`/`@psalm-assert(-if-true)`, early return/throw, `match(true)`, nullsafe chains. Recursion guards and cancellation.
- [ ] **rustphp metadata & attributes** (P4): `.rustphp.meta.php` files: `override()` with `map()`/`type()`/`elementType()`, `expectedArguments()`/`expectedReturnValues()`/`registerArgumentsSet()`, `exitPoint()`. rustphp attributes from `rustphp/rustphp-attributes`: `#[ArrayShape]`, `#[ExpectedValues]`, `#[Pure]`, `#[Immutable]`, `#[Deprecated]` (with replacement), `#[Language]`, `#[NoReturn]`, `#[ObjectShape]`.
- [ ] **Project-wide indexes** (P4): classes/interfaces/traits/enums by FQN and short name, functions, constants (incl. `define()`), class members, hierarchy (subclasses/implementors/trait users), overrides, string-literal class references, PHPDoc type references, word index for Find in Files, TODO index. "Dumb mode" while indexing, with partial features.
- [ ] **Performance** (P4): per-file analysis cache by content hash, parallel indexing (honouring the shared core caps), memory-bounded caches; target: Laravel app + vendor (~15k files) indexed < 60 s cold, < 3 s warm; Magento 2 (~60k files) usable.

### 2.3 Highlighting (`rustphp-highlight`)
- [~] **PHP lexical + semantic highlighting** (P2 lexical, P4 semantic): all rustphp PHP attribute keys (see §1.1), unused-symbol greying, deprecated strike-through, `@internal`/undefined highlighting from inspections. Progress 2026-10-22 at 68a82f52: P2 lexical part done (`$this`, superglobals, params, fields/static, calls/decls, classes, constants, named args, type hints, attributes, escapes, heredoc, PHPDoc, inline HTML). Missing: P4 semantic (unused/deprecated/`@internal`).
- [x] Bundled languages: JSON, YAML, TOML, INI, Markdown, reStructuredText, HTML/XML, CSS, JavaScript/TypeScript, SQL, Shell, Dockerfile, `.gitignore`, `.env`, Makefile, regex, diff — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] TextMate bundle import — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Rainbow brackets, matching brace attributes — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Color scheme editor (attributes, inheritance, import/export, console/diff/debugger/VCS colors) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP color-scheme pages** (P2): Settings › Editor › Color Scheme › PHP, PHPDoc, Blade, Twig with rustphp's demo text and attribute list. Progress 2026-10-22 at 68a82f52: Color Scheme › PHP and PHPDoc pages with demo text covering every attribute (tested); Blade/Twig pages are placeholders. Missing: Blade/Twig attribute lists from TextMate scopes; rustphp-exact demo text.

### 2.4 LSP stopgap (LSP client in `rustphp_run::language_server`; `rustphp-lsp` is the IDE's own server)
- [~] **PHP language server integration** (P2): use the existing LSP client to drive **Intelephense** (default, with an optional licence key for premium features) or **Phpactor**. Server discovery: bundled download into the system dir with checksum, `node` resolved from PATH or a configured Node interpreter, or a user path. Settings › PHP › Language Server lets the user pick Intelephense / Phpactor / native / off and pass init options (language level, include paths, stubs list, file associations, max memory). Progress 2026-10-22 at 0a0530b7: Intelephense (default, pinned 1.18.5 managed install with SHA-512 check, licence key in password safe)/Phpactor/native/off, Node + server discovery, Settings › PHP › Language Server; real managed download and real Intelephense test (diagnostics, definition, structure, docs, parameter info, usages, Go to Class, completion with `use` auto-import) pass. Missing: real Phpactor verification (in progress).
- [~] **LSP feature wiring** (P2): completion (with `use` auto-import edits), hover → Quick Documentation, signature help → Parameter Info, go to declaration/type/implementation, find references → Find Usages tool window, document/workspace symbols → Structure / Go to Class/Symbol, diagnostics → editor highlighting + Problems, code actions → Alt+Enter, rename → Shift+F6, formatting/range formatting → Reformat Code, folding ranges, semantic tokens, inlay hints, call/type hierarchy. Progress 2026-10-22 at 0a0530b7: all listed capabilities wired generically (capability-gated); fake-server stdio test + real Intelephense test pass; ui/run/settings 2506 tests pass. Missing: real-server check of licence-only features (rename, code actions, hierarchies, inlay hints, folding) — via Phpactor (in progress).
- [ ] **Stopgap hand-over** (P4): the native engine becomes the default per feature as each lands. LSP stays selectable ("Use language server for PHP") and is used for features the native engine lacks. Results from the two sources are never merged.

### 2.5 Code completion
- [x] Completion UI framework (popup, icons, tail text, docs side-panel, matching modes, sorting, settings page, per-item disabling) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP basic completion** (P4): variables in scope (with `$` prefix handling); members after `->`/`?->`/`::` filtered by visibility and static context; `parent::`/`self::`/`static::`. Class names from the whole index with automatic `use` import (or FQN, per settings). Functions/constants (global + namespaced, with import). Keywords by context (`instanceof`, `extends`, `implements`, `readonly`, `enum`, `match`, `fn`). Named arguments (`name:`). Array keys from shapes/literals/`#[ArrayShape]`. String literals from `expectedArguments`/`#[ExpectedValues]`. Magic methods and overridable members on typing `function` in a class body (generates the signature). Enum cases, class constants, `::class`. PHPDoc tags and types inside doc comments. Attributes after `#[`. Variable names suggested from type (`$user` for `User`). Namespaces after `namespace`/`use`.
- [ ] **PHP smart / type-matching completion** (P4): Ctrl+Shift+Space filters by expected type (argument, return, assignment to typed property), suggests `new` for classes, enum cases, matching variables, closures.
- [ ] **Second basic completion & auto-import settings** (P4): second Ctrl+Space shows non-imported and non-project items. Settings › Editor › General › Auto Import › PHP: "Enable auto-import in namespace scope" and in file scope, "Insert imports on paste", "Prefer FQN for global functions/constants", "Exclude namespaces/classes from import".
- [x] Postfix + live templates merged into lookup; statement completion framework — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 2.6 Inspections (`rustphp-analysis`)
- [x] Inspection infrastructure: registry, profiles (project/IDE, import/export), severities, scopes, suppression, "Inspect Code" batch with results tool window, "Run inspection by name", on-the-fly vs batch, offline view — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Undefined symbols** (P4): undefined class, interface, trait, enum, method, function, constant, field (with magic `__get`/`@property` awareness), variable (incl. "might not be defined"), namespace, goto label; multiple class declarations; class name case mismatch.
- [ ] **Type compatibility** (P4): parameter type mismatch, return type mismatch, property type mismatch, incompatible types in assignment, invalid array key type, `void` function result used, `never` function returns, nullable argument passed to non-nullable, array shape key access on unknown key, generic type mismatch (`@template` bounds), illegal string offset, invalid argument count.
- [ ] **Declaration & OOP rules** (P4): missing implementation of abstract/interface methods, incompatible signature with parent (LSP rules incl. covariance/contravariance), visibility weakening, abstract instantiation, final class extension / final method override, readonly property modification outside scope, enum restrictions (no properties, backed-type cases), property-hook rules, asymmetric-visibility rules, trait method collisions, duplicate member, constructor promotion in non-constructor, `#[\Override]` without parent method, interface constant override.
- [ ] **Control flow & probable bugs** (P4): unreachable statement, missing `return`, assignment in condition, `==` vs `===` suggestions, loop variable overwritten, `foreach` over non-iterable, suspicious `?:`/`??` precedence, comparison of incompatible types, `switch` fall-through, `match` missing arms on enums (non-exhaustive match), unused `match` result, `new` result unused, `static` call of instance method, `$this` in static context, infinite recursion, division by zero literal, `sprintf`/`printf` argument count vs format, `preg_*` invalid pattern.
- [ ] **Unused code** (P4): unused `use` import, unused private method/field/constant, unused local variable, unused parameter, unused closure `use` variable, unused declaration (global analysis across project, honouring entry points such as controllers/commands/tests and `@api`).
- [ ] **Redundant / code smell** (P4): redundant cast, redundant `?? null`, unnecessary fully qualified name, unnecessary `(…)`, redundant `else` after `return`, unnecessary `isset` chain, redundant PHPDoc (duplicates native types), redundant `@var`, unnecessary `return null` in `void`, `array_push` single element, `count()` in loop condition, `in_array` without strict flag, deprecated `each`/`create_function`, nested ternary without parentheses.
- [ ] **Language level & deprecations** (P4): feature unavailable at the selected language level. Deprecated in the selected version (dynamic properties 8.2, `${}` interpolation 8.2, implicitly nullable parameters 8.4, `utf8_encode`). Calls to `@deprecated` / `#[Deprecated]` elements, with quick-fix to the replacement. `@internal` usage outside the package.
- [ ] **PHPDoc** (P4): missing PHPDoc (configurable for public members), PHPDoc–signature mismatch (`@param` name/order/count, `@return` vs native), unresolved type in PHPDoc, invalid PHPDoc tag syntax, `@throws` missing for thrown checked exceptions ("Unhandled exception" analysis honouring `@throws`, with settings for unchecked exception classes and call-tree depth).
- [ ] **Code style** (P4): PSR naming conventions (class StudlyCaps, method camelCase, constant UPPER_CASE), long `array()` → `[]`, missing `declare(strict_types=1)` (opt-in), unnecessary semicolon, `?>` at end of file, Yoda conditions (opt-in), traditional syntax array literal, one class per file / PSR-4 file name vs class name and namespace vs directory mismatch (quick-fix: move/rename).
- [ ] **Composer** (P4): `composer.json` vs `composer.lock` out of sync, package not installed (quick-fix: `composer install`), class from `require-dev` used in production code, extension used but `ext-*` missing in `require`, unused/undeclared dependency (class used from a transitive package), invalid version constraint, `composer.json` schema validation.
- [ ] **Security** (P4): `eval`/`assert` with strings, `unserialize` without `allowed_classes`, shell exec with interpolated input, `extract($_REQUEST)`, SQL built by concatenating superglobals, `md5`/`sha1` for passwords, `mt_rand` for tokens, disabled TLS verification in curl/Guzzle, hardcoded credentials (inherited secrets detector applied to PHP).
- [ ] **Each PHP inspection** (P4) ships with a default severity, an HTML description, golden tests and its quick-fixes (§2.7); profile presets "rustphp default", "Strict".

### 2.7 Intentions & quick fixes (Alt+Enter)
- [x] Intention framework: grouped bulb popup, preview, intention settings page, fix-all-in-file, suppression actions, "Inject language", "Check RegExp", single-undo application — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Imports** (P4): import class/function/constant (choice popup when ambiguous), import with alias, simplify FQN to import, expand import to FQN, remove unused imports, optimize imports, group `use` statements, split group `use`.
- [ ] **Create from usage** (P4): create class/interface/enum (in PSR-4 location), method, static method, field, constant, function, parameter, enum case, local variable; add missing `use` in closure; add `@property`/`@method` to PHPDoc for magic access.
- [ ] **Types & declarations** (P4): add declared type from PHPDoc / from inference (parameters, return, property), add `void`/`never` return type, make nullable, convert PHPDoc type to native union, add `readonly`, make class `final`/`readonly`, convert to constructor property promotion and back, add `#[\Override]`, implement/override methods, add missing enum match arms, change visibility, make static/non-static, add `declare(strict_types=1)`, update PHPDoc from signature.
- [ ] **Code conversions** (P4): `array()` ↔ `[]`, `switch` ↔ `match`, closure ↔ arrow function, closure ↔ first-class callable, `isset($a) ? $a : $b` → `$a ?? $b`, `$a = $a ?? $b` → `??=`, concatenation ↔ interpolation ↔ `sprintf`, single ↔ double quotes, to heredoc/nowdoc, `list()` ↔ `[]`, `get_class($x)` → `$x::class`, `strpos(...) !== false` → `str_contains` (8.0), positional ↔ named arguments, `if` invert/merge/split, ternary ↔ `if`, flip binary operands, split declaration and assignment, introduce `else`, replace `define()` with `const`.
- [ ] **Framework/quality-tool fixes** (P5): apply PHP CS Fixer / PHPCS fixes per file, add PHPStan/Psalm ignore annotations or baseline entry, Laravel/Symfony-specific fixes (§8).

### 2.8 Navigation & search
- [x] Navigation framework: Go to Class/File/Symbol/Action, Search Everywhere, Go to Line, back/forward, Recent Files/Locations, breadcrumbs, navigation bar, file structure popup and Structure tool window, hierarchy tool window, Find Usages tool window, Find/Replace in Files, Structural Search engine, scopes, Project View features, gutter navigation icons — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP Go to Declaration / Implementation** (P2 via LSP, P4 native): declarations of variables, members, classes (to the PSR-4 file), functions, constants, `use` targets. String class names (`'App\\Foo'`, `Foo::class`), callable strings and arrays (`'Foo::bar'`, `[$obj, 'method']`), `.rustphp.meta.php` mappings, `parent::` methods. Go to Implementation (Ctrl+Alt+B) for interfaces/abstract methods, Go to Super Method (Ctrl+U), Go to Type Declaration (Ctrl+Shift+B), gutter icons for implements/overrides/is-implemented/is-overridden/trait-use with popups. P2 via LSP done at 0a0530b7 (real Intelephense test); native P4 part outstanding.
- [~] **PHP symbol providers** (P2 via LSP, P4 native): Go to Class shows classes/interfaces/traits/enums with namespace and Composer package. Go to Symbol shows methods/functions/constants/properties with `Class::method` and `Class->prop` queries. FQN queries with `\`. P2 via LSP done at 0a0530b7 (real Intelephense test); native P4 part outstanding.
- [~] **PHP Structure view & File Structure** (P2 via LSP, P4 native): namespace › class › members with visibility icons, inherited members toggle, fields/constants/methods filters, trait members, enum cases. P2 via LSP done at 0a0530b7 (real Intelephense test); native P4 part outstanding.
- [ ] **PHP hierarchies** (P4): Type Hierarchy (Ctrl+H, incl. traits and interfaces), Method Hierarchy, Call Hierarchy (callers/callees), PHP UML class diagrams through the inherited diagram engine.
- [~] **PHP Find Usages** (P2 via LSP, P4 native): usages grouped by read/write/import/new/static/instanceof/PHPDoc/string literal; options for overriding/implementing methods, usages in PHPDoc, text occurrences; dynamic member access shown as "potential usages". P2 via LSP done at 0a0530b7 (real Intelephense test); native P4 part outstanding.
- [ ] **PHP Structural Search & Replace templates** (P4): `$var$` placeholders over the PHP CST; bundled template library (e.g., "method calls", "static calls", "new expressions", "`try` without `catch`").
- [ ] **Go to Test / Related** (P3): Ctrl+Shift+T between class and PHPUnit/Pest test (`FooTest`, `tests/Unit/...` mirroring PSR-4), create test if missing; Go to Related Symbol for frameworks (P5: controller ↔ view, model ↔ migration).

### 2.9 Refactorings (`rustphp-refactor`)
- [x] Refactoring infrastructure: usage search, conflict detection, Refactoring Preview, single-step undo, in-place vs dialog, Refactor This popup, refactoring settings — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **Rename** (P2 via LSP, P4 native): variables, parameters (updates named arguments at call sites), properties (incl. promoted, PHPDoc `@property`, getters/setters rename prompt), methods (with hierarchy prompt), functions, constants, classes/interfaces/traits/enums (renames the file per PSR-4 and string references), namespaces (moves directories), PHPDoc references, text/comments occurrences option. P2 via LSP done at 0a0530b7 (real Intelephense test); native P4 part outstanding.
- [ ] **Change Signature** (P4): Ctrl+F6 to add/remove/reorder parameters, change types/defaults/by-ref/variadic, change return type, rename; propagate to overrides and call sites (positional + named arguments); default value for new params at call sites; PHPDoc update.
- [ ] **Extract** (P4): Method/Function (detect inputs/outputs, by-reference outputs, duplicate fragments replacement, static if possible), Variable (in-place, replace all occurrences), Constant (class or global `const`), Field (initialize in constructor/declaration/current method), Parameter (with default, updates callers), Interface (from selected public methods, with "use interface where possible"), Superclass / Abstract class, Trait (opt).
- [ ] **Inline** (P4): local variable, method/function (all or this call; handles returns and parameters), constant, field (opt).
- [ ] **Move** (P4): class/interface/trait/enum to another namespace (moves the file per PSR-4, updates `namespace`, `use` statements, FQN strings and references), namespace move (directory), static members to another class, instance method to a parameter/field class, functions/constants to another namespace/file.
- [ ] **Pull Members Up / Push Members Down** (P4): methods/fields/constants between class, parent class, interfaces and traits, with "make abstract" and dependency warnings.
- [ ] **Other refactorings** (P4): Copy class, Safe Delete (classes/members/parameters with usage checks), Make Static (with parameter for `$this` usages), Introduce Constructor Property Promotion, Convert anonymous function to method, Rename file ↔ class sync, Encapsulate field (getters/setters).

### 2.10 Code style & formatting (`rustphp-format`)
- [x] Code style settings model with schemes, per-language pages, EditorConfig import/export with `ij_*` keys — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP code style pages** (P4): Settings › Editor › Code Style › PHP with tabs Tabs and Indents, Spaces, Wrapping and Braces, Blank Lines, PHPDoc, Code Conversion (`true/false/null` case, short array, `elseif`), Arrangement, Other. "Set from…" presets PSR-12, PER Coding Style 2.0, PSR-1/PSR-2, Symfony2, Laravel, Drupal, WordPress, Joomla, Magento2, Zend, CakePHP. Preview pane. `ij_php_*` EditorConfig keys.
- [x] Reformat Code / Reformat File dialogs, format on paste/typing, "only VCS changed text" — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP formatter engine** (P4): deterministic, idempotent and comment-preserving formatter on the PHP CST honouring all options above. It formats mixed PHP/HTML files by delegating HTML regions to the HTML formatter. Conformance: PSR-12/PER output matches PHP CS Fixer `@PER-CS` on a corpus (best-effort).
- [x] External formatter integration framework (on reformat / on save, executable path, args, file masks) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP external formatters** (P5): PHP CS Fixer, PHP_CodeSniffer `phpcbf` and Laravel Pint selectable as "External formatter" (Settings › PHP › Quality Tools), running through the configured (local or remote) interpreter.
- [ ] **Optimize Imports for PHP** (P4): remove unused `use`, sort alphabetically or by length, group by type (class/function/const), add leading `\` setting, blank line handling, on save / on commit options.
- [x] Rearrange Code engine, Code Cleanup, indent detection, fill paragraph, EditorConfig — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP arrangement rules** (P4): default member order (constants, properties, constructor, methods by visibility; static first), grouping getters/setters, keep overridden methods together.

### 2.11 PHPDoc & documentation
- [ ] **PHPDoc generation** (P4): `/**` + Enter generates `@param` with types, `@return`, `@throws` (from analysis); "Generate PHPDoc blocks" for a selection or class; "Update PHPDoc comment" intention; settings for including/excluding native-type duplicates and `@throws`.
- [ ] **PHPDoc editing** (P4): highlighting, completion of tags (standard PSR-5/PSR-19, Psalm/PHPStan, framework tags), type completion, navigation from types and `@see`, folding, Markdown rendering in Quick Documentation, inline `{@link}`.
- [ ] **Bundled PHP documentation** (P4): php.net function/class docs shipped from rustphp-stubs PHPDoc with a per-version "since"/"removed" note; External Documentation (Shift+F1) opens php.net or the package's docs URL.

### 2.12 PHP interactive shell
- [ ] **PHP console** (P5, *opt*): a console tool window running `php -a`, **PsySH** or **Laravel Tinker** (`php artisan tinker`) with the project autoloader. Input history, completion through the PsySH protocol where available, "Execute selection in console", local and remote interpreters. rustphp has no built-in REPL, so this replaces RustPy's Python console only partially.
- [ ] **Debug evaluate console** (P3): during Xdebug sessions, an evaluate console executes PHP in the current frame (DBGp `eval`) with completion from frame variables.

### 2.13 PHP interpreters, Composer & project model (`rustphp-project`)
- [~] Remote execution targets (SSH, Docker image, Docker Compose service, WSL, Vagrant) with discovery, probes and path mapping — inherited from RustPy as partial at 52d68af3 (implementation complete; Windows/WSL/SSH/Docker/Vagrant external acceptance outstanding); re-verify in RustPHP
- [~] **CLI Interpreters** (P2): Settings › PHP › CLI Interpreter lists named interpreters, shared or per-project. Local discovery covers PATH, `/usr/bin/php[0-9.]*`, `/usr/local/bin`, Homebrew `php@8.x`, phpenv/phpbrew/asdf/mise, Windows XAMPP/WAMP/Laragon/MAMP/Herd/Scoop/Chocolatey, and Laravel Herd/Valet on macOS. Probing with `php -v`, `php -r` and `php -i` reports version, `php.ini` paths, loaded extensions, and Xdebug/Zend Debugger/PCOV versions and settings. Additional configuration options (`-d` directives) and an optional configuration file per interpreter. "Show phpinfo" opens a rendered `php -i`, and an "Invalid interpreter" state is shown when probing fails. Progress 2026-10-22 at a06d8490: `rustphp_project::php` model (shared/project), local discovery (PATH, versioned bins, Homebrew, phpenv/phpbrew/asdf/mise, Herd/MAMP, XAMPP/WAMP/Laragon/Scoop/Choco), `php -r` JSON probe (version, ini, extensions, Xdebug/PCOV), `php -i` sections, Settings › PHP › CLI Interpreters; real /usr/bin/php probe test passes. Missing: wiring into run/debug/test/quality tools, UI smoke.
- [~] **Remote PHP interpreters** (P2): Docker (image, network, volumes, `docker run` options), Docker Compose (service, `exec` vs `run`, env files, multiple compose files), WSL distribution, SSH (credentials from the inherited secrets store, path mappings, deployment-server linking), Vagrant (Vagrantfile, provider). Each probes via the remote target and supplies path mappings to run/debug/test/quality tools. Progress 2026-10-22 at a06d8490: Docker/Compose/WSL/SSH/Vagrant command lines + path mappings + probing, deployment-server linking; real `php:8.3-cli` Docker probe test passes. Missing: real WSL/SSH/Vagrant acceptance, compose volume → mapping import, Docker volume/WSL user editors.
- [x] **Project PHP settings** (P2): project language level + interpreter (status-bar widget), include path (Settings › PHP › Include Path, with "Add from composer"), PHP runtime extensions, `.rustphp/php.xml` persistence shared via VCS. Verified 2026-10-22 at daa39e71: `.rustphp/php.xml` (level, sync flag, interpreter, include path with `$PROJECT_DIR$`, runtime extension overrides; other content preserved), Add from composer (include-path + installed packages), extension list from probe + `ext-*`; project/settings/ui tests 2624 pass; Xvfb smoke shows `PHP: 8.1` from composer constraint.
- [~] **Composer integration** (P2): detect `composer.json` and offer "Initialize Composer" / "Install" / "Update" banners. Composer executable: `composer.phar` (download into the project), a system `composer`, or Composer through a remote interpreter. Run `init`, `install`, `update` (all / selected), `require`/`require-dev` (dialog with Packagist search, versions and descriptions), `remove`, `dump-autoload` (`-o`), `validate`, `outdated` and `audit`. Run scripts from `composer.json` with gutter run icons on `scripts` and a Composer script run configuration. Progress and output go to a console. Settings › PHP › Composer has "Synchronize IDE settings with composer.json" (PSR-4 roots → source/test roots with namespace prefixes, language level, excluded vendor dirs, framework detection) and an "Add packages as libraries" option. Progress 2026-10-22 at c6212e03: banners, init/install/update/require/remove/dump-autoload/validate/outdated/run-script in the Run console, executable phar (SHA-256 download)/system/interpreter, settings + composer.json sync; real Composer 2.10 workflow test (install, autoload, scripts, require/remove) passes; Xvfb smoke of Composer window. Missing: settings page in PHP tree (in progress), remote-interpreter real run.
- [~] **composer.json editing** (P2): schema-based completion and validation. Package name and version completion from Packagist (cached, offline fallback), constraint inspections, "Show package on Packagist" navigation, PSR-4 path completion and validation, gutter "Update package" actions, Ctrl+Click from package name to `vendor/<pkg>`. Progress 2026-10-22 at c6212e03: schema/Packagist completion (cached, offline fallback), validation (keys, types, names, constraints, PSR-4 dirs, scripts), Show on Packagist, Ctrl+Click to vendor, gutter update; live Packagist test passes. Missing: JSON-schema `$ref`-level validation, P4 constraint inspections.
- [x] Vulnerable dependencies checker framework (OSV advisories, severities, upgrade action) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Composer vulnerability check** (P2): feed `composer.lock` packages into the checker (OSV Packagist ecosystem + `composer audit` JSON); upgrade action runs `composer require pkg:^fixed`. Verified 2026-10-22 at c6212e03: OSV Packagist + `composer audit --format=json` merged by GHSA/CVE, upgrade via `composer require pkg:^fixed` (`--dev` aware); real test on guzzlehttp/psr7 2.4.1 finds advisories from both sources and suggests 2.12.3.
- [~] **Composer packages view** (P2, *opt*): a packages tool window built on the RustPy "Python Packages" UI. Lists installed packages (direct/dev/transitive), versions with available updates, Packagist search, install/remove/update and links to homepage/source. Progress 2026-10-22 at c6212e03: Composer tool window (direct/dev/transitive, updates, vulnerability badges, Packagist search, require/update/remove/upgrade); Xvfb smoke shows psr/log. Missing: homepage/source links check, real-UI install acceptance.
- [x] Project structure: content roots, source/test/resource/excluded roots, "Project Structure" settings page — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PSR-4 roots** (P2): source and test roots carry a package (namespace) prefix ("Edit Properties" on a root). The prefixes are set automatically from composer autoload and used by New PHP Class, Move, Rename and the namespace inspection. `vendor` is indexed but treated as library code, not project code. Progress 2026-10-22 at daa39e71: package prefixes on source/test roots, auto-sync from composer autoload/autoload-dev, vendor as library root, Edit Properties, namespace_for_dir; tests + Xvfb smoke. Missing: consumers (New PHP Class in progress, Move/Rename, namespace inspection).
- [x] New Project wizard framework (location, VCS init, templates) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP project types** (P2 basic, P5 frameworks): Empty PHP project, Composer package/project (from Packagist template such as `laravel/laravel` or `symfony/skeleton` via `composer create-project`), Laravel, Symfony, WordPress plugin/theme (download core), Drupal module, PHP project from existing files (with web server/deployment setup questions, as in rustphp). Also the inherited HTML5/Vue/React/Node web project types.
- [ ] **Phar support** (P4): open `.phar` archives as read-only virtual directories in Project View and include them in the index (classes inside `composer.phar`, `phpunit.phar`). Add a Phar to the include path. Run `php x.phar`. Show stub/manifest info.
- [ ] **php.ini support** (P2): highlighting, directive completion with documentation and value validation for known directives, "Open php.ini" from the interpreter info, Xdebug section templates.

---

## 3. Run, debug & test (`rustphp-run`, `rustphp-debug`, `rustphp-test`)

### 3.1 Run configurations
- [x] Run/Debug Configurations dialog: templates, folders, "Store as project file", parallel run, before-launch tasks, environment/working-dir macros, run widget — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP Script** (P2): file, arguments, interpreter (local/remote), interpreter options (`-d`), working dir, env vars. Run with the gutter ▶ on PHP files, or from the context menu "Run 'file.php'". Progress 2026-10-24 at 90702c16: run config type, editor, persistence, launch on configured/project/remote interpreters (command wrapping + path mapping); real php runs (script, `-S` server + curl) pass; Xvfb smoke of ▶ run. Missing: Debug mode (P3, in progress).
- [~] **PHP Built-in Web Server** (P2): host, port, document root, router script, interpreter and options, `-d` directives, "Use Xdebug" (adds the debug directives for P3), output to a console, open in browser on start, server listed in the Services tool window. Progress 2026-10-24 at 90702c16: run config type, editor, persistence, launch on configured/project/remote interpreters (command wrapping + path mapping); real php runs (script, `-S` server + curl) pass; Xvfb smoke of ▶ run. Missing: Debug mode (P3, in progress).
- [~] **PHP Web Page** (P2): server (from Settings › PHP › Servers), start URL, browser. It opens the URL and, in debug mode (P3), adds `XDEBUG_SESSION_START`/the debug cookie and starts listening. Progress 2026-10-24 at 90702c16: run config type, editor, persistence, launch on configured/project/remote interpreters (command wrapping + path mapping); real php runs (script, `-S` server + curl) pass; Xvfb smoke of ▶ run. Missing: Debug mode (P3, in progress).
- [~] **PHP HTTP Request** (P2, *legacy*): method/URL/query/body with an optional debug session. The inherited HTTP Client is preferred (§6). Progress 2026-10-24 at 90702c16: run config type, editor, persistence, launch on configured/project/remote interpreters (command wrapping + path mapping); real php runs (script, `-S` server + curl) pass; Xvfb smoke of ▶ run. Missing: Debug mode (P3, in progress).
- [ ] **PHP Remote Debug** (P3): server, IDE key, "Filter debug connection by IDE key", plus DBGp proxy settings.
- [~] **Composer script & framework console run configs** (P2 Composer, P5 artisan/bin console/WP-CLI/Drush): command, arguments, interpreter. Progress 2026-10-22 at c6212e03: Composer part done (`ComposerScript` run config, gutter ▶ on scripts, real run-script test). Missing: P5 artisan/bin console/WP-CLI/Drush.
- [ ] **Test configs** (P3 PHPUnit/Pest, P5 Codeception/Behat/PHPSpec/Infection): see §3.4.
- [~] **PHP gutter run icons** (P2/P3): ▶ on PHP script files, test classes/methods/data sets, Pest `it()`/`test()`/`describe()`, Composer scripts, with Run/Debug/Run with Coverage/Profile/Modify Run Configuration. Progress 2026-10-24 at 90702c16: P2 part done (▶ on PHP files, Run/Debug/Modify/Create, "Run file.php" menu, Project view Run). Missing: P3 test/Pest icons, Coverage/Profile.
- [x] Services tool window (run configurations, running processes, Docker, databases) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 3.2 Run tool window & process consoles
- [x] Console view: ANSI colors, hyperlinks, soft wraps, scroll to end, print, clear, search, folding of lines — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **PHP console filters** (P2): clickable `in /path/file.php on line N`, `/path/file.php:12`, `#0 /path/file.php(12): fn()` stack frames, PHPUnit/Pest failure locations, PHPStan/Psalm `file:line` output, with remote → local path mapping. Verified 2026-10-24 at 90702c16: `in X on line N` (incl. html_errors), `#N X(L):` frames, `X.php:L` (PHPUnit/Pest/PHPStan raw/Psalm) on real captured output; remote→local mapping via interpreter + config mappings; Xvfb smoke shows the clickable `thrown in …hello.php on line 7`.
- [x] Process management (env/cwd/args, kill tree, PTY, decoding) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

### 3.3 Debugger (`rustphp-debug`)
- [x] Debugger UI framework: Debug tool window, frames/threads, variables tree, watches, inline values, evaluate expression dialog, quick evaluate, breakpoints dialog (line/conditional/log/exception/temporary/dependent), mute breakpoints, stepping actions, run to cursor, set value, copy value, DAP client — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Xdebug DBGp client** (P3): DBGp protocol over TCP. Listen on port 9003 (configurable, plus 9000 for Xdebug 2), IPv4/IPv6 and multiple ports. Implement `init` with `fileuri`/`idekey`, `feature_get`/`feature_set` (`max_depth`, `max_children`, `max_data`, `show_hidden`, `notify_ok`, `resolved_breakpoints`, `extended_properties`), `status`, `run`, `step_into`/`step_over`/`step_out`, `stop`/`detach`, `break`, `stack_get`, `context_names`/`context_get` (Locals, Superglobals, User constants), `property_get`/`property_value`/`property_set` with paging, `typemap_get`, `eval`, `source`, `stdout`/`stderr` redirection, and `breakpoint_set`/`update`/`remove`/`list` (line, conditional, call, return, exception, watch). Handle notifications (`breakpoint_resolved`, `error`). Use the base64 data encoding, and support several simultaneous sessions (max simultaneous connections setting).
- [ ] **Start/stop listening & incoming connections** (P3): the "Start Listening for PHP Debug Connections" toolbar toggle. On an unknown connection, the "Incoming Connection From Xdebug" dialog lets the user pick or create a server with path mappings, accept, or ignore. Settings › PHP › Debug includes "Break at first line in PHP scripts", "Force break at first line when no path mapping specified", "Force break at first line when a script is outside the project", "Ignore external connections through unregistered server configurations", "Notify if debug session was finished without being paused", and "Resolve breakpoints if unavailable on current line".
- [ ] **Servers & path mappings** (P3): Settings › PHP › Servers (name = `PHP_IDE_CONFIG serverName`, host, port, debugger Xdebug/Zend, absolute path mappings per directory). Deployment server mappings and remote-interpreter (Docker/SSH/WSL/Vagrant) mappings are reused automatically. The `serverName` is matched from the request.
- [ ] **Zero-configuration debugging** (P3): an "Xdebug browser helper" page or bookmarklets generator ("Start debugger"/"Stop debugger"/"Debug this page") that sets the `XDEBUG_SESSION`/`XDEBUG_TRIGGER` cookie. Documented browser extensions. IDE-key filtering. A "Web Server Debug Validation" dialog that deploys/creates a validation script on the server and reports Xdebug mode, client host/port, `start_with_request`, discovery and IDE key problems with fixes.
- [ ] **CLI & test debugging** (P3): Debug PHP Script / built-in server / PHPUnit / Pest / Composer scripts by injecting `-dxdebug.mode=debug -dxdebug.client_host=… -dxdebug.client_port=… -dxdebug.start_with_request=yes` (or `XDEBUG_CONFIG` env for Xdebug 3, the Xdebug 2 equivalents, `-dzend_debugger...` for Zend). This works for local and remote interpreters (correct client host for Docker: `host.docker.internal` / gateway) and offers "Install Xdebug" hints when it is missing.
- [ ] **PHP-specific debugger features** (P3): exception breakpoints (PHP exception classes with subclasses, `Notice`/`Warning`/`Deprecated`/`Fatal error` categories), method breakpoints via DBGp `call`/`return`, step filters (skipped paths such as `vendor/`, skipped methods), "Evaluate expression" with PHP completion, inline values, a watches list, `$this`/static members/superglobals contexts, large array paging, "Set value", "Jump to source" for objects, a console tab for script output, "Pause script" support, debug of included/eval'd code, and multiple sessions in tabs.
- [ ] **Zend Debugger** (P3): Zend Debugger protocol (port 10137), `start_debug` query parameters/Zend toolbar cookie, "Start Debugger" for web pages; same UI as Xdebug.
- [ ] **DBGp proxy** (P3): "Register IDE"/"Cancel IDE registration" with host/port/IDE key (`proxyinit`/`proxystop`) for team debug proxies.
- [ ] **Template & JS debugging** (P5): breakpoints in Blade (compiled-view mapping) and Twig templates (`twig/...` cache mapping). Simultaneous PHP + JavaScript (browser) debugging through the inherited JS debugger.

### 3.4 Testing
- [x] Test runner tool window framework (tree, statuses, progress, durations, rerun failed, filters, history, export, auto-test), Coverage tool window framework (per-file/directory %, gutter coverage, HTML/XML reports, suite merging) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHPUnit** (P3): Settings › PHP › Test Frameworks configures PHPUnit per interpreter: from the Composer autoloader (`vendor/autoload.php`), from `phpunit.phar`, or from an include path. Default configuration file (`phpunit.xml(.dist)`) and bootstrap. Run scope: directory, class, method, data set (`@dataProvider`/`#[DataProvider]`), group (`@group`/`#[Group]`), test suite from XML, or "defined in configuration file". TeamCity output (`--teamcity`) parsed into the tree, with comparison diffs for `assertSame`/`assertEquals` failures ("Click to see difference"). Rerun failed tests, PHPUnit 9–12 attribute support, parallel runs via ParaTest (*opt*), and local/remote interpreters with path mapping.
- [ ] **Pest** (P3): detect `pestphp/pest` and run `it()`/`test()`/`describe()` blocks, datasets, architecture tests, `--parallel`, `->only()`. Gutter icons per test, TeamCity output, coverage, and live templates. Navigation from expectations to the matched function.
- [ ] **Coverage** (P3): Run with Coverage using Xdebug (`xdebug.mode=coverage`), PCOV or phpdbg; Clover XML import; line coverage in gutter; coverage view per file/class/method.
- [ ] **Create Test dialog** (P3): test file name/namespace/directory (from test PSR-4 root), superclass (`TestCase`), methods to generate (with `setUp`/`tearDown`), PHPUnit or Pest flavour.
- [ ] **Codeception** (P5): `codeception.yml` detection, run suites/tests/cests, Codeception test templates.
- [x] Gherkin `.feature` editing (highlighting, dialects, step navigation, undefined-step inspection, run icons) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Behat** (P5): `behat.yml` profiles/suites, step definitions from PHP attributes/annotations (`#[Given]`, `@Given`), Go to step definition, create step definition in a Context class, run/debug scenarios.
- [ ] **PHPSpec** (P5): run specs, `describe`/`run` templates, spec ↔ class navigation.
- [ ] **Infection mutation testing** (P5, *opt*): run configuration with mutation report.
- [x] Profiler UI framework (statistics table, call graph, callers/callees, navigate to source) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Xdebug profiler** (P3): "Run with Profile" (`xdebug.mode=profile`, output dir), Tools › Analyze Xdebug Profiler Snapshot (`cachegrind.out.*`, gz). Execution Statistics (own/total time, calls), Call Tree, Callees/Callers views, filtering, navigation to source with path mapping. Tideways/XHProf/SPX import (*opt*).
- [x] "Analyze Stack Trace or Thread Dump" dialog framework — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP stack trace analysis** (P3): parse PHP fatal errors, exception traces and Laravel/Symfony error pages (pasted text) into clickable frames.

---

## 4. Version control (`rustphp-vcs`)

### 4.1 Git & other VCS
- [x] VCS detection & mapping — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Local Changes / Commit tool window, changelists, commit checks — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP commit checks** (P5): before-commit "Reformat code", "Optimize imports", "Analyze code" with PHP inspections and quality tools (PHPStan/PHPCS), "Run tests" (PHPUnit/Pest configuration).
- [x] Git Log tool window — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Branches popup and operations — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Git operations (clone, fetch, pull, push, merge, rebase, cherry-pick, stash, shelve, blame, tags, submodules, worktrees) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Diff & merge viewers — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] GitHub / GitLab integration (accounts, PRs/MRs, gists, share project) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Other VCS: Mercurial, Subversion, Perforce — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Local History — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Changelists & tasks (Tasks & Contexts with issue trackers) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP

---

## 5. IDE shell, settings & customization (`rustphp-ui`, `rustphp-settings`)

### 5.1 Windows, layout & chrome
- [x] Welcome screen — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Main window, main menu, toolbar, navigation bar, status bar widgets — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **PHP status-bar widgets** (P2): PHP language level and CLI interpreter selectors (replacing the Python interpreter widget), "Listening for PHP debug connections" indicator (P3). Progress 2026-10-22 at daa39e71: language-level and CLI-interpreter widgets with menus (Xvfb smoke verified), `php-debug` widget hook via `php_debug_listening`. Missing: P3 debug-listening indicator wiring.
- [x] Tool windows framework — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Popups, dialogs, notifications, progress — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Keymaps (presets incl. Emacs/Eclipse/VS/NetBeans/Sublime/VS Code/Xcode, custom, conflicts) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Appearance & Behavior settings — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] Editor settings pages — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] **Languages & Frameworks › PHP settings tree** (P2 skeleton, filled per phase): PHP (language level, CLI interpreter, include path, PHP runtime), Composer, Debug (Xdebug/Zend options, DBGp proxy, templates, step filters), Servers, Test Frameworks, Quality Tools, Frameworks (Laravel, Symfony, WordPress, Drupal, Joomla), Blade, Twig, Smarty, Phing (*opt*), plus Smart Keys/Auto Import/Code Style/Color Scheme PHP pages. Progress 2026-10-22 at daa39e71: P2 skeleton (PHP page with level/interpreter/include path/runtime/PSR-4 tabs, CLI Interpreters, placeholders Composer/Debug/Servers/Test Frameworks/Quality Tools/Frameworks/Blade/Twig/Smarty/Phing). Missing: pages filled per phase.
- [x] Plugins (marketplace, install from disk, plugin host API) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Plugin API for PHP** (P4): expose PHP CST/semantic queries, inspections and completion contributors to plugins (framework plugins for CakePHP/Yii/CodeIgniter/Laminas can then live outside the core).
- [x] Help & onboarding (tips, feature trainer, keymap reference, diagnostics) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP onboarding content** (P5): PHP tips of the day, PHP feature-trainer lessons (completion, refactoring, Xdebug, PHPUnit), rustphp-mirroring help topics in `docs/`.

---

## 6. Tools & tool windows

- [x] **Terminal** (tabs, splits, shells, VT emulation, links, commands) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Project / Structure / Bookmarks / TODO / Problems / Find / Hierarchy / Documentation / Notifications** tool windows — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Markdown** editor with preview — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **reStructuredText** editing and preview — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Data file editors** (JSON with schema store, YAML, TOML, XML, CSV, `.env`, Dockerfile, Kubernetes, GitHub Actions) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **NEON & PHP config files** (P2): NEON highlighting/structure/schema for `phpstan.neon`, XML schema for `phpunit.xml`/`psalm.xml`/`phpcs.xml`.
- [x] **External Tools** — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **File Watchers** — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP file-watcher presets** (P5): PHP CS Fixer, Pint, SCSS/Less, TypeScript, Babel presets.
- [x] **Actions on Save** — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP actions on save** (P5): run PHP CS Fixer / PHPCBF / Pint, optimize PHP imports, upload to the default deployment server.
- [~] **Web Browsers and Preview** — inherited from RustPy as partial at 52d68af3 (WebView2/WKWebView/Safari platform acceptance outstanding); re-verify in RustPHP
- [~] **PHP preview in browser** (P2): "Open in browser" for `.php` files serves them through the built-in PHP web server (or the configured deployment server's web URL) instead of `file://`. Reload on save. Progress 2026-10-24 at 90702c16: Open in browser for .php uses the deployment web URL or an owned `php -S` with router + reload-on-save injection (real test: render, reload, static files, cleanup). Missing: remote-interpreter server port publishing; GUI smoke.
- [x] **Diff & Merge** standalone and compare actions — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Server Certificates, HTTP Proxy, Passwords** storage — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Tasks & Contexts, time tracking, Startup Tasks, Settings Sync** — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Shared indexes** framework — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP shared indexes** (P4): pre-built indexes for rustphp-stubs per PHP version and for popular Composer packages by `name@version` (laravel/framework, symfony/*, doctrine/*, phpunit/phpunit), with the project's own index export.
- [x] **Deployment** (SFTP/FTP/FTPS/local/mounted, mappings, upload/download/sync, auto-upload, Remote Host tool window) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP deployment workflows** (P2): use deployment servers as PHP Servers (web URL + path mappings) for Web Page runs and debugging, deploy before run, "Upload on save" for PHP projects, remote `php` via the SSH interpreter tied to a deployment server, "Compare with deployed version".
- [x] **Database tools** (data sources, drivers, console, data editor, import/export, ER diagrams) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **SQL in PHP** (P5): SQL injected into PHP strings and heredocs resolves against the attached data source. That gives table/column completion, inspections, run-from-string ("Run query in console") and parameter placeholders (`?`, `:name`). Data sources are detected from Laravel `.env`/`config/database.php` and Doctrine `DATABASE_URL`.
- [x] **HTTP Client** (`.http` files, environments, auth, WebSocket/GraphQL/gRPC, response handlers, history) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **HTTP Client + PHP** (P3): "Run with PHP debugger" for `.http` requests (adds `XDEBUG_SESSION` cookie and starts listening; also profiling via `XDEBUG_PROFILE`); Endpoints tool window fed by Laravel/Symfony routes (P5) with "Generate HTTP request".
- [x] **Docker** (images, containers, Compose, logs, exec, Kubernetes, Vagrant) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP dev environments** (P5): Laravel Sail (detect `vendor/bin/sail` and `docker-compose.yml`, run artisan/composer/tests through Sail, Sail interpreter as a Docker Compose interpreter), DDEV/Lando (*opt*), Dev Containers `devcontainer.json` with PHP features.
- [x] **Remote Development** (headless server + thin client, SSH/Docker/WSL/Dev Containers) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [x] **Code With Me & AI Assistant** — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **AI for PHP** (P5): PHP-aware context (current class, PHPDoc, Composer packages) for AI chat/completion; "Generate PHPUnit tests", "Explain PHPStan error", "Generate PHPDoc" actions.
- [x] **Diagrams** engine (UML/ER) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP diagrams** (P4): PHP class diagrams (classes/interfaces/traits/enums, members, inheritance/implementation/trait use), Doctrine/Eloquent entity diagrams (P5).

---

## 7. Quality tools (Settings › PHP › Quality Tools) — all (P5)

- [ ] **Quality-tool infrastructure** (P5): every tool can be configured per interpreter (local or remote: Docker/Compose/SSH/WSL/Vagrant with path mappings). The executable is auto-detected from `vendor/bin` or set by path. Tools run on the fly as external-annotator inspections with debounce and timeouts, in batch "Inspect Code", and on commit. Results map into the Problems view with severities, and a timeout/memory limit can be set per tool.
- [ ] **PHP_CodeSniffer** (P5): `phpcs` with coding standard (PSR-12, PSR-2, Squiz, PEAR, Zend, custom path, `phpcs.xml` from project), show sniff names, warnings as weak warnings, installed-paths; `phpcbf` "Fix the file" quick-fix and external formatter.
- [ ] **PHP CS Fixer** (P5): ruleset (`@PSR12`, `@PER-CS`, `@Symfony`, `@PhpCsFixer`, custom) or `.php-cs-fixer(.dist).php` config, allow risky rules, on-the-fly inspection with diff, "Fix" quick-fix, external formatter.
- [ ] **PHPStan** (P5): config file (`phpstan.neon(.dist)`), level (0–max/10), memory limit, autoload file, baseline awareness (generate/update baseline action), on-the-fly per-file analysis with full-project result caching, error identifiers, "Ignore this error" quick-fixes (`@phpstan-ignore identifier`).
- [ ] **Psalm** (P5): `psalm.xml` config, show info, find unused code, threads, `@psalm-suppress` quick-fix, baseline, taint-analysis results.
- [ ] **PHP Mess Detector** (P5): rulesets (cleancode, codesize, controversial, design, naming, unusedcode, custom XML), on-the-fly inspection.
- [ ] **Laravel Pint** (P5): `pint.json` preset (`laravel`, `psr12`, `per`, `symfony`), on-the-fly inspection, "Fix with Pint", external formatter.
- [ ] **Rector & Deptrac** (P5, *opt*): run Rector with a diff preview of proposed changes; Deptrac layer violations as inspections.

---

## 8. Frameworks & template languages — all (P5)

### 8.1 Laravel
- [ ] **Laravel detection & settings** (P5): detect `laravel/framework`. Settings › PHP › Frameworks › Laravel holds the artisan path and stub generation. Generated IDE helpers are not required; when present, `_ide_helper.php` / `.rustphp.meta.php` are honoured.
- [ ] **Artisan** (P5): Tools › Run Artisan Command (Ctrl+Shift+X-like popup) with command/option completion from `artisan list --format=json`, history, and a console. `make:*` generators use dialogs. Artisan run configuration. Works through Sail/Docker/remote interpreters.
- [ ] **Routes** (P5): parse `routes/*.php` (closures, controller tuples, `Route::resource`, groups, prefixes, names, middleware) and attribute routes. Completion and navigation for `route('name')`, `to_route()`, `redirect()->route()` and `action([…])`. A route-parameter mismatch inspection. Routes in the Endpoints tool window with "Generate HTTP request".
- [ ] **Eloquent** (P5): model attributes inferred from migrations (and optionally the DB schema), `$casts`, accessors/mutators (`Attribute` and `get*Attribute`), relations (`hasMany` etc. typed with generics), local scopes as builder methods, `where{Column}` magic, query builder/static forwarding (`User::where()` → `Builder<User>`), factories, collections. Completion of column names in `where('…')`, `orderBy`, `select`, `pluck`.
- [ ] **Facades & container** (P5): facade → underlying class resolution (`@see` / `getFacadeAccessor` mapping), `app('…')`/`resolve()`/`make()` bindings, service provider bindings, helper functions typing.
- [ ] **Config/env/view/translation keys** (P5): completion, navigation and unresolved inspections for `config('app.name')`, `env('APP_KEY')` (from `.env`), `view('users.index')` / `View::make` / `@include`, `__('messages.welcome')` / `trans()` / `@lang` (PHP and JSON translations), `asset()`/`mix()`/`vite()` paths, validation rule strings.
- [ ] **Laravel extras** (P5): Livewire components (*opt*), Inertia pages (*opt*), Pest Laravel plugin, Tinker console (§2.12), Laravel Pint (§7), `dd()`/`dump()` live templates, Sail (§6).

### 8.2 Symfony
- [ ] **Symfony detection & settings** (P5): detect `symfony/framework-bundle`; the container XML dump (`var/cache/dev/*Container.xml`) and `bin/console debug:container --format=json` are used as data sources; settings page with paths.
- [ ] **Services & DI** (P5): `services.yaml`/`.xml`/`.php` completion and navigation (class names, service IDs, `@service`, `!tagged_iterator`, `%parameters%`), autowiring resolution, `$container->get('id')` typing, `#[Autowire]`/`#[AsService]`-style attributes, unknown-service inspections.
- [ ] **Routing** (P5): routes from `#[Route]` attributes, annotations, YAML/XML/PHP config. `path()`/`url()`/`generateUrl()`/`redirectToRoute()` completion and navigation. Endpoints tool window integration.
- [ ] **Console** (P5): `bin/console` command popup with completion, run configuration, `#[AsCommand]` navigation.
- [ ] **Twig integration** (P5): controller ↔ template navigation (`render('…')`, `#[Template]`), template variables from `render()` arguments, Twig extensions functions/filters from PHP classes.
- [ ] **Doctrine ORM** (P5): entity mapping attributes/annotations/XML, repository typing (`find()` → entity), DQL/QueryBuilder field completion, `EntityManager` typing, migrations, entity diagram.
- [ ] **Forms, translations, security, events** (P5): form type options completion, translation keys (`trans()`, `|trans`), voter/role completion, event subscriber names, `.env` keys, Symfony Profiler link from HTTP responses (*opt*).

### 8.3 WordPress, Drupal, other CMS/frameworks
- [ ] **WordPress** (P5): "Enable WordPress integration" with an installation path (core added to the include path). Hooks completion and navigation (`add_action`/`add_filter` ↔ `do_action`/`apply_filters`, Ctrl+Click on hook names, Find Usages of hooks). WordPress code style preset, WPCS standard for PHPCS, WP-CLI integration, plugin/theme project templates, `wp-config.php` awareness.
- [ ] **Drupal** (P5): "Enable Drupal integration" (version, installation path). Hook implementations (`hook_*` completion, generate hook implementation, navigation), `.info.yml`/`.routing.yml`/`.services.yml` support, `.module`/`.install`/`.theme`/`.inc` file types as PHP, Drupal code style, Drush console.
- [ ] **Joomla! / Magento 2** (P5, *opt*): Joomla integration (install path, code style); Magento 2 module structure, `di.xml` plugin/preference navigation, code style preset.
- [ ] **Other frameworks** (P5, *opt*): CakePHP, Yii, Laminas, CodeIgniter via `.rustphp.meta.php` + plugins; Phing build files (*opt*).

### 8.4 Template languages
- [ ] **Template data languages** (P5): Settings › Languages & Frameworks › Template Data Languages (per-directory outer language), mixed PHP/HTML editing with completion, formatting and Emmet for both layers.
- [ ] **Blade** (P5): `.blade.php` lexer/parser, directive highlighting and completion (`@if`, `@foreach`, `@section`/`@yield`, `@extends`, `@include`, `@component`, `@props`, `@csrf`, `@vite`, custom directives from Settings › Blade), `{{ }}`/`{!! !!}`/`@php` PHP injection with full PHP intelligence, `<x-component>` tag completion and navigation to class/view, `@include`/`@extends` navigation, section/stack completion, Blade code style and formatter, Blade breakpoints (P5 debugger).
- [ ] **Twig** (P5): `.twig` lexer/parser, tags/filters/functions/tests completion (core + Symfony + custom extensions), `{% extends/include/embed/import %}` navigation, blocks/macros, variables typed with `{# @var user \App\Entity\User #}` and from controllers, Twig code style/formatter, Twig debugging.
- [ ] **Smarty** (P5): `.tpl` highlighting with configurable delimiters, tags/modifiers completion, `{include}` navigation, variables from `assign()`.
- [ ] **Latte / plain PHP templates** (P5, *opt*): Latte via plugin; `.phtml` as PHP with HTML outer language and short echo tags.

---

## 9. Web stack (rustphp bundles WebStorm)

- [x] Web development stack: HTML/XML/CSS/SCSS/Less/Sass, JavaScript/TypeScript highlighting, completion, navigation and inspections (language servers), formatting, Emmet, npm/Node run configurations, JavaScript debugger, ESLint/Prettier, React/Vue/Angular/Svelte basics, `package.json` — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **Package managers** (P5): npm/yarn/pnpm/bun selection per project. `package.json` scripts with gutter run icons and npm tool window. Install/update banners. Version completion from the npm registry. Node interpreter (local/WSL/Docker/remote).
- [ ] **Frontend build tooling** (P5): Vite/webpack/Laravel Mix awareness (`vite()`/`mix()` asset resolution, `resources/js` aliases), SCSS/Less compile via file watchers, Tailwind CSS class completion (with `tailwind.config.*`).
- [ ] **Vue/React/Alpine in PHP projects** (P5): Vue SFC basic support and React JSX/TSX through the language-server stack; Inertia page resolution; Alpine.js `x-` attributes in Blade (*opt*).
- [ ] **ESLint/Prettier/Stylelint on save & in PHP-template contexts** (P5): run on `.js/.ts/.vue/.css` and, where supported, embedded `<script>` blocks in Blade/Twig.

---

## 10. Platform, distribution & quality

- [~] Cross-platform builds and auto-update (Linux tar.gz/AppImage/deb/rpm/Flatpak/Snap, Windows exe/MSI/MSIX/portable, macOS dmg) — inherited from RustPy as partial at 52d68af3 (macOS notarization/real-hardware acceptance outstanding); re-verify in RustPHP
- [~] **RustPHP packaging identity** (P1): new package names, MSI/MSIX/Inno GUIDs (done in 22c6ce1d, verify), `.php`/`.phtml`/`.blade.php`/`.twig`/`composer.json` file associations and "Open with RustPHP", update feed/channel URLs, signing identities, Flatpak/Snap app IDs, AppStream metadata, release notes template. Progress 2026-10-22 at ee632fce: PHP associations + `pstorm` in every installer, GUIDs tested unique vs RustPy, Flatpak/Snap ids, AppStream, release-notes template; distribution fixtures + desktop-file-validate/appstreamcli/xmllint pass. Missing: real signing identities and MSIX Partner Center identity (need the user's accounts — placeholders for now).
- [x] Command-line launcher (`rustphp` open/diff/merge/format/inspect, `--wait`, `--line`) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP CLI subcommands** (P4): `rustphp format` with PHP code styles, `rustphp inspect` with PHP inspection profiles (CI-friendly output, SARIF), `pstorm` shim compatible with rustphp launcher arguments.
- [x] Configuration directories, logs, diagnostics collection — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [~] Performance targets (cold start, typing latency, completion latency, memory, Power Save Mode) — platform inherited from RustPy at 52d68af3; PHP-project targets (Laravel/Magento indexing, completion < 100 ms on Laravel apps) unverified until P4 and the final verification stage
- [x] Internationalization (language packs, IME, RTL) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP strings in language packs** (P2+): translate new PHP UI strings/inspections into the six existing catalogs.
- [~] Accessibility (AccessKit screen reader, high contrast, keyboard-only, reduced motion, palettes) — inherited from RustPy as partial at 52d68af3 (spoken output acceptance on NVDA/VoiceOver outstanding); re-verify in RustPHP
- [x] Security & trust (trusted projects, safe mode, keychain credentials) — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP trust rules** (P2): untrusted projects never run Composer scripts, `php` probes of project-local binaries, quality tools from `vendor/bin` or `.rustphp.meta.php`-driven code until trusted.
- [x] Quality infrastructure: unit tests per crate, UI snapshot harness, fuzzing, benchmarks, CI matrix, `cargo deny` — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP quality corpus** (P4): parser corpus (php-src tests, Laravel, Symfony, WordPress, Drupal, Magento, top Packagist packages), type-inference conformance fixtures (PHPStan/Psalm test cases subset), inspection golden tests, formatter idempotency/PER conformance, refactoring tests, Xdebug protocol fixtures (recorded DBGp sessions), PHPUnit/Pest TeamCity fixtures, a PHP million-line performance project (replacing the Python one under `qa/performance`).
- [x] LSP server exposing the engine to other editors — inherited from RustPy (verified there at 52d68af3); re-verify in RustPHP
- [ ] **PHP LSP server mode** (P4): `rustphp lsp` serves the native PHP engine (completion, diagnostics, rename, formatting) to other editors.

---

## Implementation order (next steps, kept current)

1. **P1**: confirm the rename (build, tests and Xvfb smoke green), gate off the Python subsystems, apply the product identity and packaging identity, and write the crate retargeting note.
2. **P2**: PHP lexer and highlighting (TextMate fallback first), PHP smart keys/templates/file templates, the Intelephense/Phpactor LSP stopgap, CLI interpreters (local then remote), language level, Composer + composer.json editing, PSR-4 roots, run configurations (Script, built-in server, Web Page, Composer scripts), console filters, the PHP settings tree.
3. **P3**: DBGp client, listening/incoming connections/servers/path mappings, CLI and web debugging, zero-config debugging and validation, Zend Debugger, Xdebug profiler, PHPUnit then Pest with coverage, Create Test, HTTP Client debug.
4. **P4**: native parser → semantic model (autoload index, stubs, PHPDoc/generics, metadata) → completion → inspections → quick-fixes → refactorings → formatter/import optimizer → code generation → PHPDoc tools; switch defaults off the LSP stopgap per feature.
5. **P5**: Laravel + Blade, Symfony + Twig + Doctrine, quality tools, WordPress/Drupal, SQL injection in PHP, Endpoints, Codeception/Behat/PHPSpec, web-stack depth, Sail/dev environments, Smarty.
6. **Final verification stage**: re-verify all inherited rows in RustPHP and every new row, then mark `[x]` (see AGENTS.md).

---

## Dropped from RustPy

These RustPy rows have no rustphp equivalent. They are dropped from the roadmap, and their code is feature-gated or removed in P1:

- Jupyter notebooks (`.ipynb` editor, kernels, notebook debugging) and `rustphp-notebook`
- Scientific mode / SciView, DataFrame/array viewers, plots
- Python debugger specifics (debugpy backend, pydevd options, gevent/PyQt modes, "Collect run-time types")
- Concurrency Diagram / thread & asyncio visualization
- Cython support
- Python console backend (IPython, `rustphp_console.py` helper). Partially replaced by the optional PHP console (§2.12).
- Doctests and Sphinx integration
- Python package managers and environments (pip, venv/virtualenv, Conda, Poetry, Pipenv, uv, Hatch, PDM). Replaced by Composer.
- Python test runners (pytest, unittest, nose, Twisted Trial, tox, Behave). Replaced by PHPUnit/Pest/Codeception/Behat/PHPSpec.
- Python frameworks (Django, Flask, FastAPI, Pyramid, web2py, Google App Engine, Buildout) and Python template languages (Django templates, Jinja2, Mako, Chameleon). Replaced by Laravel/Symfony/WordPress/Drupal and Blade/Twig/Smarty.
- Python library support (SQLAlchemy, Pydantic, Pandas/NumPy, PyQt/PySide)
- PEP 8/pycodestyle engine and Black/Ruff/isort/autopep8/yapf integrations. Replaced by the PSR-12/PER formatter and the PHP quality tools.
- typeshed stubs, `.pyi`/`.pyc` handling, PEP 263 encoding cookie, Python language level 3.8–3.14
- Python-specific live templates, postfix templates, file templates, intentions and inspections. Replaced by their PHP equivalents above.

## Status log

- 2026-10-22: Forked from RustPy at 52d68af3 and renamed mechanically (22c6ce1d). The roadmap was rewritten for rustphp parity: language-neutral rows are inherited as `[x]`/`[~]` pending re-verification, and PHP rows are new and tagged P1–P5. RustPy's status log and verification evidence remain in RustPy history (`git show 52d68af3:roadmap.md`).
