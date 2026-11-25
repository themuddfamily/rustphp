# PHP retargeting plan

RustPHP was forked from RustPy (a PyCharm clone) at 52d68af3, and the fork commit
22c6ce1d only renamed identifiers. This note maps every workspace crate (`crates/*`)
to its role in a reference-ide-equivalent IDE. For each crate it records:

- **Today**: the RustPy-era responsibility, taken from the crate's `lib.rs` and module list.
- **Neutral**: the parts that stay language-neutral.
- **Python-only**: the parts the "Python subsystem gating" item (P1) puts behind a
  non-default `python` cargo feature, or removes.
- **PHP**: the PHP work that lands in the crate, with its roadmap phase.
- **New modules**: the proposed module names.

Phases follow the [roadmap](../roadmap.md) phase plan:

- **P1**: rename, build green, identity, gating.
- **P2**: PHP basics plus the LSP stopgap.
- **P3**: Xdebug/DBGp, PHPUnit and Pest.
- **P4**: native PHP analysis.
- **P5**: frameworks, templates, quality tools and the web stack.

Module names are proposals. The source tree is authoritative once a module exists.

## Principles

1. **Language-neutral seams first.** Crates keep their names and boundaries. PHP code
   arrives as new modules beside the Python ones, never as edits threaded through Python
   logic. Once the gate is in place, Python modules compile only with `--features python`.
2. **One CST per language.** PHP gets its own lexer, `SyntaxKind` set and rowan tree in
   `rustphp-syntax`. Python's AST types are not reused or extended.
3. **Stopgap, then native.** In P2, PHP intelligence comes from an external language
   server. In P4, native engines replace it feature by feature (see
   [LSP transition](#lsp-stopgap-to-native-analysis)).
4. **Python-flavoured settings migrate, they don't fork.** Pages such as
   `python_style`, `python_console` and `python_testing` get PHP siblings. The Python
   ones are gated, and stored settings keep their keys.

## Layering

The dependency graph below comes from the current `[dependencies]` sections
(dev-dependencies are omitted). Arrows point from a crate to its direct workspace dependencies (some are
abbreviated with `…`). The PHP work keeps this shape: no new upward edges, and no
crate below `ui` learns about the UI.

```text
tier 6  rustphp (binary) ─► ui, lsp, cli, settings, core
tier 5  rustphp-ui ──────► lsp + every tier ≤4 crate below (incl. debug, test, db, http, docker, vcs …)
        rustphp-cli ─────► analysis, format, semantic, search, project, test, run, vcs, updates …
        rustphp-lsp ─────► analysis, refactor, format, semantic, search, highlight, templates, project, vcs …
tier 4  rustphp-analysis ► semantic, refactor, format, search, project, packages, http, spell, grammar, regex
        rustphp-notebook*► console, debug
        rustphp-deploy ──► run, packages, project
tier 3  rustphp-refactor ► semantic, search, syntax, text
        rustphp-format ──► semantic, syntax, highlight, settings, text
        rustphp-test ────► run, syntax, gherkin
        rustphp-debug ───► run, project, settings, text
        rustphp-console ─► debug
        rustphp-search ──► semantic, project, syntax, settings, text
        rustphp-docker ──► run, settings      rustphp-terminal ─► run
tier 2  rustphp-semantic ► index, syntax, text
        rustphp-run ─────► project
        rustphp-project ─► syntax, net, settings
        rustphp-index ───► syntax, text
        rustphp-highlight► syntax             rustphp-textmate ─► highlight
        rustphp-templates, -spell, -grammar, -regex, -gherkin ─► syntax
        rustphp-plugins ─► highlight, templates, net, settings
tier 1  rustphp-syntax ──► core
        rustphp-text ────► core               rustphp-settings ─► core
        rustphp-net ─────► settings           rustphp-secrets ──► settings
        rustphp-vcs ─────► settings, net, secrets
        rustphp-db, -http ► net               rustphp-ai, -updates ─► net
tier 0  rustphp-core, rustphp-emmet, rustphp-i18n (no workspace dependencies)
```

PHP code enters at tier 1 (`syntax` PHP lexer/parser), tier 2 (`index` autoload
roots, `semantic` resolver, `project` interpreters/Composer, `run` PHP launchers)
and tier 3 (`debug` DBGp, `test` PHPUnit/Pest, `format`, `refactor`), with
inspections at tier 4. The language server client sits in `run` (tier 2) and is
driven from `ui`; it does not depend on the analysis stack, which keeps the stopgap
independent of the native engine.

`*` `notebook` is Python-only and gated as a whole.

Where PHP work lands, by layer:

| Layer | P2 | P3 | P4 | P5 |
|---|---|---|---|---|
| platform (`core`, `text`, `settings`, `net`, `secrets`) | PHP settings tree skeleton, encoding warnings | debug/test settings | code style + inspection profile schema | framework/tool settings |
| language (`syntax`, `highlight`, `textmate`, `semantic`, `index`) | PHP lexer, highlighting, TextMate fallback | — | parser, CST, resolver, types, PSR-4 index, stubs | Blade/Twig/Smarty, framework metadata |
| tooling (`analysis`, `refactor`, `format`, `templates`, `search`) | live/file templates | — | inspections, refactorings, formatter, SSR | framework inspections, quality tools |
| execution (`project`, `run`, `debug`, `test`) | interpreters, Composer, run configs | DBGp, PHPUnit/Pest, coverage, profiler | — | Codeception/Behat/PHPSpec, Sail |
| front-ends (`ui`, `lsp`, `cli`) | LSP stopgap client, PHP UI | debugger/test UI | native-engine switch | framework tool windows |

## Platform crates (language-neutral)

These crates need no PHP logic. Their only P1 work is renaming leftovers and removing
Python-flavoured defaults.

| Crate | Today | Python-only to gate | PHP work |
|---|---|---|---|
| `rustphp-core` | IDs, offsets, `cancel`, `events`, `tasks`, `parallel`, `process`, `process_tree`, `orphan_guard`, `memory`, `vfs`, `interpreter_launch` | `interpreter_launch` (Python wrapper `remote-<sha>.cmd` + `adapter.py`) | P2: generalise `interpreter_launch` into a PHP-binary launcher (`php_launch`) using the same Windows `.cmd` hardening |
| `rustphp-text` | rope `document`, `encoding`, `marker`, `position`, `undo` | — | P2: UTF-8 BOM before `<?php` warning, `declare(encoding=…)`, per-directory legacy encodings |
| `rustphp-settings` | ~60 schema modules plus `persist`, `workspace_store` | `python_style`, `python_console`, `python_testing`, `jupyter`, `scientific`, `sphinx` | P2: new `php` module (language level, CLI interpreter, include path, PHP runtime, Composer). P3: `php_debug`, `php_test_frameworks`, `php_servers`. P4: `php_style` (PSR-12/PER schemes), PHP inspection profile defaults. P5: `php_quality_tools`, `php_frameworks` |
| `rustphp-net` | proxy/PAC/SOCKS, certs, `ureq` agents | — (PyPI/OSV are only callers) | none (Packagist and Intelephense download use it) |
| `rustphp-secrets` | OS keyring / KeePass password safe | — | P2: Intelephense licence key; P3: SSH/remote interpreter credentials |
| `rustphp-i18n` | locale catalogs, plurals, fonts | Python strings in catalogs | P2+: PHP UI strings |
| `rustphp-updates` | GitHub release feed, channels, changelog | — | P1: RustPHP feed URL (Product identity item) |

## Language crates

### `rustphp-syntax` → PHP lexer, parser, CST

- **Today** ("Python lexer, parser and lossless syntax tree", 16k lines): `lexer`,
  `parser`, `ast`, `syntax_kind`, `reparse`, `printer`, `string_literal`, `exports`,
  `doctest`. It also covers secondary languages: `ini`, `yaml`, `rst`, `rst_editing`,
  and the Django/Jinja `template*` modules.
- **Neutral**: `ini`, `yaml`, `rst*` (used for `php.ini`, CI YAML and docs), the
  incremental `reparse` strategy, and the rowan conventions.
- **Python-only**: `lexer`, `parser`, `ast`, `syntax_kind`, `printer`,
  `string_literal`, `exports`, `doctest`, `template*` (Jinja/Django; gate together
  with the semantic template modules).
- **PHP**:
  - P2: a **PHP lexer** covering inline HTML, `<?php`/`<?=`/`?>`, heredoc/nowdoc,
    string interpolation, casts and attributes, plus language-level aware keywords.
    It feeds highlighting and smart keys before the parser exists.
  - P4: a **lossless PHP parser**: PHP 5.6–8.5 grammar, error recovery,
    incremental reparse, and a typed AST layer over the CST. Landed as
    `php::{syntax_kind, parser, ast, query, reparse}`. It mirrors the Python
    layer: an event-based recursive-descent parser over the native lexer's
    significant tokens, a sink that attaches trivia (so the tree text is the
    source), and typed `PhpAstNode` wrappers whose node kinds follow
    `nikic/php-parser` names. `examples/php_golden.rs` compares a normalized
    lowering of the CST with nikic's AST (`examples/support/php/`).
  - P5: **Blade**, **Twig** and **Smarty** template lexers/parsers that embed PHP or
    expression sub-trees.
- **New modules**: `php::{lexer, syntax_kind, parser, ast, reparse, interpolation,
  doc_comment}` (PHPDoc tag tree, shared with semantic types),
  `blade`, `twig`, `smarty`.
- **TextMate fallback**: until the native lexer covers a construct, highlighting falls
  back to the bundled PHP grammar in `rustphp-textmate` (see below). It is not a
  parser, so syntax errors come only from the LSP stopgap during P2–P3.

### `rustphp-highlight` → PHP highlighting and color schemes

- **Today**: Python highlighting refined with the syntax tree (`python`,
  `python_defaults`, `python_keys`), token highlighters for JSON, YAML, TOML, INI,
  Markdown, HTML, CSS, JS/JSX, shell, RST, SQL and Dockerfile, plus `jinja`,
  `template_engines` and `scheme`.
- **Neutral**: `scheme`, `common`, every web/data highlighter.
- **Python-only**: `python*`, `requirements`, `jinja`.
- **PHP**:
  - P2: a `php` highlighter on the PHP lexer, with HTML/JS/CSS region delegation
    for inline HTML, and reference-ide default color keys (`PHP_VAR`, `PHP_DOC_TAG`,
    heredoc, etc.) in `php_keys`/`php_defaults`. `highlight_for` dispatches
    `.php`/`.phtml`/`.inc`.
  - P4: semantic refinement from the CST and resolver (parameters, fields, static
    members, constants).
  - P5: `blade`, `twig` and `smarty` highlighters.

### `rustphp-textmate` → TextMate PHP fallback

- **Today**: loads `.tmLanguage(.json)`, plist and bundles, with an Oniguruma-subset
  matcher, tokenizer and scope registry.
- **Neutral**: all of it.
- **PHP**: P2 bundles the PHP, Blade and Twig grammars (the "TextMate PHP grammar
  fallback" roadmap item) and registers them for `.php`/`.blade.php`/`.twig` when the
  native highlighter lacks coverage. No new modules are needed beyond a `bundled`
  grammar list.

### `rustphp-semantic` → PHP resolver and types

- **Today** ("scopes, bindings, name resolution, module index, typeshed stubs and type
  inference", 70k lines, the largest non-UI crate): `scope`, `module`, `imports`,
  `infer`, `types`, `flow`, `narrow`, `classes`, `hierarchy`, `calls`, `call_help`,
  completion (`basic_completion`, `completion2`, `completion_ctx`), `typeshed`,
  `stub_*`, `docstrings`, `doc_blocks`, `deprecation`, `usages`, `endpoints`,
  frameworks (`frameworks`, `framework_*`, `pytest_fixtures`, `template_*`),
  `cython`, `native_*` and `runtime_*`.
- **Neutral**: the shape of the API (completion contexts, call help, usages,
  hierarchy, edit helpers, endpoint model), and `db` (the query/caching layer).
  Re-home `db` as the shared incremental store for both languages.
- **Python-only**: essentially every module's content (typeshed, imports, narrowing
  rules, docstring formats, Django/Flask/FastAPI frameworks, pytest fixtures, Cython,
  native skeletons).
- **PHP**:
  - P4: name resolution (namespaces, `use` imports incl. grouped/function/const,
    fallback-to-global rules), the class model (classes, interfaces, traits with
    conflict resolution, enums, readonly/promoted properties), `self`/`static`/`parent`,
    and type inference from declarations, PHPDoc (`@var`/`@param`/`@return`,
    generics `@template`/`@extends`, array shapes, `class-string`, PHPStan/Psalm
    prefixed tags), flow narrowing (`instanceof`, `is_*`, `assert`, null-safe) and
    `.reference-ide.meta.php` overrides. Bundled **reference-ide-stubs** with per-version
    `@since`/`@removed` and extension enablement ("PHP runtime stubs").
    Native completion and call help.
  - P5: framework metadata: Laravel facades/containers/Eloquent magic, Symfony
    service container/routes, WordPress hooks, and Blade/Twig template contexts.
- **New modules**: `php::{names, resolve, classes, members, types, phpdoc, infer,
  narrow, stubs, meta, completion, call_help, usages, deprecation}`, then
  `php::frameworks::{laravel, symfony, wordpress, drupal}` in P5.

### `rustphp-index` → PSR-4/autoload-aware index

- **Today**: persistent per-file symbol index of Python files under `sys.path` roots
  (`build`, `extract`, `store`, `hash`, `format`, `index`). It backs Go to Symbol and
  shared indexes.
- **Neutral**: `store`, `hash`, `format`, the `build::refresh` stamp/hash
  invalidation, and the shared-index container format.
- **Python-only**: `extract` (module-level Python API, `__all__`).
- **PHP**:
  - P4: `php_extract` records classes, interfaces, traits, enums, functions,
    constants and members with FQNs. Root selection comes from Composer autoload
    (PSR-4, PSR-0, classmap, files) of the project and `vendor/*/*`, plus include
    paths and stubs ("Autoload-aware project index").
  - P4: PHP shared indexes for reference-ide-stubs per PHP version and popular packages
    by `name@version`.
- **New modules**: `php_extract`, `autoload` (maps `composer.json` and
  `vendor/composer/autoload_*.php` to roots and namespace prefixes).

## Tooling crates

### `rustphp-analysis` → PHP inspections, quick-fixes, intentions

- **Today** ("Python inspections, quick fixes and intentions", 38k lines):
  `file_analysis` (the per-file pipeline) and `inspections::{compat, core_names,
  references_names, naming, type_check, deprecation, smells, style, security,
  framework_tools, create_from_usage, structural_search, suppress,
  infrastructure}`, plus `intentions`.
- **Neutral**: the `file_analysis` driver (revision capture, cancellation, severity
  and profile plumbing), `suppress` mechanics, `infrastructure`, and spell/grammar
  and regex hooks.
- **Python-only**: the inspection bodies and intentions. They depend on
  `rustphp-packages` (requirements) and Python frameworks.
- **PHP**:
  - P2: diagnostics come from the LSP stopgap. Analysis only hosts the profile
    mapping of LSP diagnostic codes.
  - P4: native inspections: undefined class/method/field/function/variable,
    type mismatches, language-level compatibility, PHPDoc validity, unused imports
    and variables, unreachable code, code style (PSR naming, `array()` → `[]`),
    probable bugs, plus quick-fixes (import class, create from usage, add PHPDoc,
    change signature) and intentions. Suppression uses
    `/** @noinspection Name */`.
  - P5: framework inspections, and PHPStan/Psalm/PHPCS/PHP CS Fixer/PHPMD/Pint
    results merged as external annotators (process plumbing comes from `rustphp-run`).
- **New modules**: `php::{undefined, types, compat, phpdoc, unused, flow, style,
  probable_bugs, suppress}`, `php_intentions`, `quality_tools::{phpstan, psalm,
  phpcs, php_cs_fixer, phpmd, pint}`.

### `rustphp-refactor` → PHP refactorings

- **Today** ("Python source refactorings", 23k lines): `rename`, `rename_family`,
  `rename_framework`, `extraction`, `inline`, `change_signature`, `movement`,
  `members`, `safe_delete`, `generation`, `conversions`, `refactor`, `refactor2`.
- **Neutral**: the preview/edit-set model in `refactor`/`refactor2`, and conflict
  reporting.
- **Python-only**: every refactoring body.
- **PHP**:
  - P2: rename via LSP `textDocument/rename`, applied through the neutral edit set.
  - P4: native rename (incl. named arguments, PHPDoc, PSR-4 file rename), extract
    variable/constant/field/method/function/interface, inline, change signature,
    move class/namespace (moves files per PSR-4), pull up/push down, safe delete,
    plus code generation (constructor, getters/setters, implement/override,
    PHPDoc).
- **New modules**: `php::{rename, extract, inline, change_signature, move_class,
  members, safe_delete, generate}`.

### `rustphp-format` → PHP formatter (PSR-12/PER)

- **Today** ("Python code formatter"): the `black` engine (Black 26 port),
  `python_style`, `imports` (isort-like), `equiv` (AST equivalence check),
  `fragments`, `logical_range`, `candidate` and `style_policy`.
- **Neutral**: `fragments`, `logical_range`, `candidate`, the `style_policy`
  framework, and the safety model (refuse rather than corrupt, equivalence check).
- **Python-only**: `black`, `python_style`, `imports`.
- **PHP**:
  - P2: format via LSP `textDocument/formatting`.
  - P4: a native **PHP formatter** on the PHP CST: deterministic, idempotent,
    comment-preserving, honouring Code Style › PHP options, with PSR-12 and
    PER-CS presets. Mixed PHP/HTML files delegate HTML regions. `use` statement
    optimizer (sort, group, remove unused). An equivalence check over the PHP
    token stream.
  - P5: external formatters (PHP CS Fixer, Pint, PHPCBF) as alternatives.
- **New modules**: `php::{engine, style, presets, imports, equiv}`.

### `rustphp-templates` → PHP live/file templates and postfix

- **Today**: live templates, surround-with, postfix completion (`expr.if` →
  `if expr:`), and File and Code Templates.
- **Neutral**: the template engine, variables and management.
- **Python-only**: the bundled Python template sets and postfix expansions.
- **PHP**:
  - P2: reference-ide's PHP live templates (`fore`, `forek`, `pubf`, `prof`, `thr`, …),
    postfix (`.var`, `.if`, `.foreach`, `.return`, `.isset`, `.notnull`), and file
    templates (PHP File/Class/Interface/Trait/Enum, PHPUnit Test) using the
    `${NAMESPACE}` variable from PSR-4 roots.
  - P5: Blade/Twig templates.
- **New modules**: `bundled::php`, `postfix::php`.

### `rustphp-search` → Find in Files, SSR, usages

- **Today**: `file_search`, `index` (file index), `words`, `usages`,
  `code_vision`, and `structural` (Python-pattern SSR).
- **Neutral**: file/word search, the scope handling, and usage-scan ownership.
- **Python-only**: the `structural` pattern language.
- **PHP**: P4 brings PHP structural search (patterns are PHP code with `$var$`
  placeholders; reference-ide treats `$` specially), PHP usages and code-vision
  counts.
- **New modules**: `structural_php`.

### `rustphp-spell`, `rustphp-grammar`, `rustphp-regex`

- `rustphp-spell`: the dictionary, splitting and checks are neutral. Python
  vocabulary (`vocab`, typeshed words) is gated. P2 adds PHP vocabulary from
  reference-ide-stubs and `$`-prefix/case handling ("PHP spelling data").
- `rustphp-grammar`: neutral prose rules. It needs only the PHP comment/string
  extraction from the PHP lexer (P2).
- `rustphp-regex`: the `re` tokenizer, `inject` and `check` are Python-specific.
  P4 adds PCRE injection into `preg_*` string arguments (delimiters and modifiers)
  with validation, and "Check RegExp" without an interpreter.
  New modules: `pcre`, `inject_php`.

## Execution crates

### `rustphp-project` → PHP interpreters, Composer, include paths

- **Today**: project model (`project`, `workspace`, `scope`, `files`, `config`),
  Python interpreter discovery (`interpreter`, `interpreter_remote`, `probe`,
  `env`, `environment_manager`, `manager_layouts`, `setup`), run configuration
  persistence (`configuration_types`, `run_workflow`), project templates,
  frameworks (`frameworks`, `framework_catalog`, `manage_py`, `sphinx`), data
  schemas (`schema_store`, `data_formats`, `data_schemas`) and `native_skeleton`.
- **Neutral**: project/workspace/scope/files/config, the remote-target model in
  `interpreter_remote` (Docker, Compose, WSL, SSH, Vagrant), `schema_store` (JSON
  Schema for `composer.json`), `configuration_types`, `run_workflow` and
  `document_tools`.
- **Python-only**: `interpreter` discovery, `probe`, `env`, `environment_manager`
  and `manager_layouts` (venv/conda/poetry/uv), `manage_py`, `sphinx`,
  `native_skeleton`, and Python project templates.
- **PHP**:
  - P2: **PHP CLI interpreters**: local discovery (PATH, Homebrew, `phpenv`,
    Laragon/XAMPP/WAMP on Windows), `php -v`/`-m`/`-i` probing (version, loaded
    extensions, `php.ini`, Xdebug presence) on the existing remote targets.
    **Language level** per project, defaulting from `composer.json`
    `require.php`. **Include paths**. **Composer**: executable resolution
    (`composer.phar`, system, remote), autoload/PSR-4 roots with namespace
    prefixes, and `vendor` exclusion. Run configuration types: PHP Script,
    built-in web server, and web page.
  - P3: Servers (host, port, path mappings) and PHPUnit/Pest configurations.
  - P5: framework detection (Laravel, Symfony, WordPress, Drupal) and Laravel Sail.
- **New modules**: `php_interpreter`, `php_probe`, `language_level`,
  `include_paths`, `composer` (manifest, lock, autoload roots), `php_servers`,
  `php_project_templates`, `php_frameworks`.

### `rustphp-run` → PHP Script, built-in server, web page; process plumbing

- **Today**: owned processes and PTYs (`process`, `process_owner`,
  `process_tree`, `pty_owner`, `windows_pty`, `streamed`), `console_buffer`,
  `ansi`, `output_encoding`, `redirect_input`, `concurrency`, and an outbound LSP
  client transport (`language_server`). Python tools: `coverage` (coverage.py),
  `coverage_suites`, `profile`/`profile_tools` (cProfile), `typecollect` and `docs`.
- **Neutral**: process/PTY ownership, consoles, ANSI, encodings,
  `coverage_suites` (suite model) and `language_server`.
- **Python-only**: `coverage` (coverage.py runner), `profile` (cProfile),
  `typecollect`, `docs`.
- **PHP**:
  - P2: launch PHP Script (interpreter options, `-d` overrides, arguments,
    working dir), the **built-in web server** (`php -S host:port -t docroot
    [router.php]`, opened in the browser), and **web page** configurations (URL on a
    configured server). Output filters link `in /path/file.php on line N` and stack
    frames.
  - P3: coverage from Xdebug/PCOV/phpdbg (Clover/PHP report import into
    `coverage_suites`), and Xdebug profiler (cachegrind) snapshots.
- **New modules**: `php_script`, `builtin_server`, `web_page`, `php_output_links`,
  `coverage_php` (Clover/cobertura), `cachegrind`.

### `rustphp-debug` → DBGp / Xdebug

- **Today**: a DAP client for `debugpy` (`dap` framing over TCP, `protocol`
  feature negotiation, `session`, `model` (breakpoints, exception breakpoints,
  debugpy command line), `backend_tasks`/`backend_workspace`), `bootstrap`
  (debugpy startup channel), `port`, `legacy_pydevd`/`legacy_wire`, and
  `scientific`.
- **Neutral**: the breakpoint/frames/variables/watch model in `model` and
  `session`, the backend task ownership, and `port`. DAP itself stays for other
  languages (JS via the web stack).
- **Python-only**: `bootstrap`, `legacy_pydevd`, `legacy_wire`, `scientific`, and
  the debugpy launch options in `model`.
- **PHP**:
  - P3: **DBGp client**: listen on 9003 (and 9000), multiple connections,
    `init` (`fileuri`/`idekey`), `feature_get/set`, `breakpoint_set` (line,
    conditional, exception, call/return), `step_*`, `stack_get`, `context_*`,
    `property_get/value` with paging, `eval`, `stdout`/`stderr` redirection,
    and `detach`/`stop`. Path mappings (local ↔ server). Zero-configuration
    debugging, "Validate debugger configuration", the DBGp proxy
    (`proxyinit`/`proxystop`) and the Zend Debugger.
  - P3: a debug evaluate console over DBGp `eval` (replaces the Python console's
    debugger link).
- **New modules**: `dbgp::{wire, listener, session, commands, properties, proxy}`,
  `path_mapping`, `php_validate`, `zend`. The session and model layer gains a
  backend enum (`Dap` | `Dbgp`) so the UI stays protocol-agnostic.

### `rustphp-test` → PHPUnit / Pest

- **Today**: static pytest/unittest discovery from the Python syntax tree
  (`discover`), framework detection and the test process (`runner`), `behave`
  (Gherkin), `trial`, `debug_events`, `related` (test ↔ subject navigation) and
  `integration` (read-only framework configuration).
- **Neutral**: the test tree and result model, `related` mechanics, the
  `integration` policy, and `debug_events`.
- **Python-only**: `discover` (pytest/unittest), `trial`, the Python runner
  invocations, and `behave` (Python step definitions).
- **PHP**:
  - P3: **PHPUnit** discovery (classes extending `TestCase`, `test*` methods,
    `#[Test]`/`@test`, data providers, groups, `phpunit.xml(.dist)` test
    suites). The runner uses `--teamcity` or `--log-junit` event parsing,
    with rerun-failed, filter and coverage. **Pest** discovery (`test()`/`it()`,
    `describe`, datasets) and its runner. Go to Test via PSR-4 mirroring and
    the Create Test dialog.
  - P5: Codeception, Behat (reuses `rustphp-gherkin` with PHP step definitions)
    and PHPSpec.
- **New modules**: `phpunit::{discover, config, runner, events}`, `pest`,
  `codeception`, `behat`, `phpspec`.

### `rustphp-console` → PHP console (REPL)

- **Today**: the Python Console backend. An embedded helper script runs an
  interactive Python session over JSON lines (`exec`, `complete`, `vars`,
  `inspect`), plus `history` and a `debugger` link.
- **Neutral**: `history`, and the JSON-lines protocol shape.
- **Python-only**: the helper and the `debugger` link.
- **PHP**: P2 adds a PHP Console (reference-ide's `php -a`-style console) with a small
  embedded PHP helper speaking the same protocol: exec, vars and completion from
  defined symbols. P3 links the debug console to DBGp `eval` instead.
- **New modules**: `php_helper` (embedded PHP script) and `php_session`.

### `rustphp-packages` → Composer / Packagist

- **Today**: Python package management (pip listing and installs,
  `distributions`, `pypi` lookups, `requirements`/`requirements_file`, PEP 440
  `version`, `project`) and `vuln` (OSV checks).
- **Neutral**: background install/uninstall task plumbing, and `vuln` (OSV supports
  the Packagist ecosystem).
- **Python-only**: `pip`, `pypi`, `distributions`, `requirements*`, `version`
  (PEP 440).
- **PHP**:
  - P2: Composer as the package manager: list installed packages (`composer.lock`
    / `vendor/composer/installed.json`), install/require/remove/update/dump-autoload
    tasks with streamed output, Packagist search and version lookups (cached,
    offline fallback) for the Packages tool window and `composer.json` completion,
    Composer semver constraints, and vulnerable dependencies via OSV
    (`Packagist`) or `composer audit`.
- **New modules**: `composer::{lock, installed, commands}`, `packagist`,
  `composer_version` (constraints `^`, `~`, `||`, stability flags).

### `rustphp-docker`, `rustphp-deploy`

- `rustphp-docker`: neutral (containers, images, Compose). P2 uses it for
  Docker/Compose PHP interpreters. P5 adds Laravel Sail.
- `rustphp-deploy`: neutral SFTP/FTP/local/Kubernetes deployment, already
  rustphp-relevant. P3 shares its path mappings with debug servers.

## Front-end crates

### `rustphp-ui`

- **Today**: the egui front-end (~310k lines). Python surfaces live in
  `console_panel`/`console_view`, `scientific_panel`/`scientific_export`,
  `notebook_view`, `packages_panel`, the interpreter widgets in
  `run_config_dialog` and `launch`, and the debugpy workspaces.
- **Python-only**: notebook, scientific and Python Console views, Python
  interpreter widgets, Python file templates, and Python project types on the
  Welcome screen (the P1 gating item requires the binary to start with none of
  them).
- **PHP**:
  - P2: Settings › PHP tree, the PHP interpreter dialog, the Composer tool window
    and banners, PHP run configuration editors, New PHP Class, and the LSP
    stopgap wiring via `app/web_languages.rs` (already connects
    `rustphp_run::language_server` to shared documents for JS/TS).
  - P3: DBGp listening toggle, incoming-connection dialog, servers/path
    mappings, PHPUnit/Pest runner UI.
  - P4: the native-vs-LSP engine selection per feature.
  - P5: framework tool windows and quality-tool pages.

### `rustphp-lsp` (server) and the LSP client

There are two LSP pieces, and the stopgap uses the client one:

- `rustphp-lsp` is the **server** (`rustphp lsp`). It exposes the IDE's own
  analysis to other editors (diagnostics, completion, hover, rename, formatting,
  semantic tokens, code actions, plus a `gateway` for remote development).
  Neutral: `server`, `handlers`, `caps`, `line_index`, `paths`, `watcher`,
  `snapshot`, `gateway`. Python-specific: what it serves. In P4 it serves the
  native PHP engine, so RustPHP's PHP analysis works in other editors too.
- The **client** is `rustphp_run::language_server` (bounded stdio transport,
  owned process tree, trusted-project admission), driven by
  `rustphp-ui/src/app/web_languages.rs`. P2 adds a PHP server profile there for
  **Intelephense** (default, with an optional licence key in the password safe)
  or **Phpactor**, plus server discovery and download into the system dir with
  checksum.

### `rustphp-cli`, `rustphp`

- `rustphp-cli`: neutral argument parsing, IPC, launcher and windows. `format`,
  `inspect` and `test` call the format, analysis and test crates, and switch to
  PHP engines as they land (P4/P3). P1 adds the `pstorm` shim (Product identity).
- `rustphp` binary: P1 only (feature wiring of `python` off by default).

## Integration crates

| Crate | Status | PHP work |
|---|---|---|
| `rustphp-vcs` | Neutral (libgit2, GitHub, local history) | P1: drop Python `.gitignore` default, add PHP/Composer templates |
| `rustphp-terminal` | Neutral | none |
| `rustphp-db` | Neutral (SQLite data sources, SQL helpers, `injection`) | P5: SQL injection into PHP strings (PDO, Doctrine DQL as a stretch) |
| `rustphp-http` | Neutral (`.http` client) | P3: Xdebug trigger (`XDEBUG_SESSION` cookie) on HTTP Client requests |
| `rustphp-emmet` | Neutral | P2: enable in inline HTML of `.php` files, P5 in Blade/Twig |
| `rustphp-gherkin` | Neutral `.feature` parsing; `stepdefs`/`stubs` are Python (behave) | P5: Behat step definitions (`@Given` attributes/annotations in PHP) |
| `rustphp-plugins` | Neutral declarative plugins | none (PHP grammars/templates are contributable) |
| `rustphp-ai` | Neutral (Anthropic Messages API) | P2: PHP-aware prompts in `prompts` |
| `rustphp-notebook` | **Python-only** (Jupyter) | Gated as a whole in P1; no PHP equivalent |

## LSP stopgap to native analysis

The transition runs per feature, never per file, and the two engines' results are
never merged (roadmap §2.4 "Stopgap hand-over").

1. **P2: stopgap on.** The `php` language server profile in
   `rustphp_run::language_server` starts Intelephense or Phpactor for trusted
   projects. It supplies diagnostics, completion, hover, signature help,
   definition/implementation/references, rename, document/workspace symbols and
   formatting. The native PHP lexer still owns highlighting, smart keys, folding
   by brace and templates, so the editor is responsive before the server is ready.
   Settings › PHP › Language Server chooses the server and shows its status.
2. **P3: unchanged engines.** Debug and test use project/run models and do not need
   the analysis engine, except Go to Test (PSR-4 mirroring from `rustphp-project`).
3. **P4: per-feature hand-over.** Each native feature sits behind a
   `PhpEngine::{Native, LanguageServer}` choice in settings with a default of
   `Native` once its conformance fixtures (PHP quality corpus) pass. The order
   follows roadmap §9: parser → semantic model → completion → inspections →
   quick-fixes → refactorings → formatter/import optimizer → code generation.
   When a feature switches, the client stops requesting that capability (it
   filters the server's advertised capabilities), so results stay single-sourced.
4. **P4 exit.** Native is the default for every feature, and the language server is
   off by default. "Use language server for PHP" stays as an option and fills in any
   capability the native engine lacks. `rustphp-lsp` then serves the native engine.
5. **P5.** Frameworks and quality tools build only on the native engine; the stopgap
   gets no framework work.

## P1 gating checklist (input to "Python subsystem gating")

- Cargo feature `python` (off by default) in `syntax`, `highlight`, `semantic`,
  `index`, `analysis`, `refactor`, `format`, `templates`, `search`, `regex`,
  `spell`, `project`, `run`, `debug`, `test`, `console`, `packages`, `gherkin`,
  `settings`, `ui`, `lsp`, `cli` and `rustphp`. `rustphp-notebook` becomes an
  optional dependency of `ui` behind the same feature.
- Language-neutral tests keep running without the feature. Python tests move under
  `#[cfg(feature = "python")]`.
- Until PHP engines exist, gated-off entry points return "not available" (no
  Python fallbacks on `.php` files).

## P1 gating status (default `rustphp` build)

The `rustphp` binary builds without its `python` feature. Each Python crate
below has a `python` feature that is on by default at crate level, so its own
tests run unchanged. The workspace dependency sets `default-features = false`,
and `rustphp-ui/python` turns the feature back on.

| Crate | Gated by `python` | Default build |
|---|---|---|
| `rustphp-notebook` | whole crate (optional dependency of `ui`) | not compiled |
| `rustphp-syntax` | `doctest` discovery (with a disabled API shim); `python` forwards to semantic adapters | no Python doctest scanner; shared Python CST types remain |
| `rustphp-semantic` | `python` enables typeshed, Cython and pytest-fixture adapters | no Cython/pytest modules or embedded typeshed; shared Python `Analysis` types remain |
| `rustphp-project` | `python` enables the Django `manage_py` adapter | no manage.py command parser; shared interpreter/configuration types remain |
| `rustphp-console` | embedded helper / value engine | `""`; `ConsoleSession::start` fails with "not available" |
| `rustphp-debug` | debugpy bootstrap, runtime-type, value and scientific helpers; `launch`, `attach_endpoint`, `listen_pydevd*` | payloads `""`; those entry points fail with `PYTHON_UNAVAILABLE`. The DAP client and `attach_adapter` stay (JS adapters) |
| `rustphp-packages` | pip / uv / conda / Poetry runs (`run_capture`, `PipTask::spawn`, `CommandPlan::start`, `conda_installed`, probes) | fail with `UNAVAILABLE` (probes answer false). `PipTask::spawn_command`, manifest parsing and data types stay |
| `rustphp-ui` | Python UI and optional syntax/semantic/project adapters | Python actions, widgets, project setup and manage.py console hidden; a no-op UI shim preserves the language-neutral shell |
| `rustphp-cli` | Python format and inspection engines, Python file masks | Native PHP `lsp`, `format` and `inspect` remain available; explicit `.py` files are skipped before decoding |
| `rustphp` | forwards `python` to the UI and CLI | PHP-only launcher and native headless PHP commands |

### Feature-unified workspace builds

The workspace sets `default-members = ["crates/rustphp"]`, so ordinary
`cargo build` and `cargo test` from the repository root select the PHP-only
binary package. Explicit `--workspace` is the separate compatibility graph.
Cargo unifies features of each package across a single build graph. `cargo test --workspace`
selects `rustphp-ui` and `rustphp-cli` as workspace members, which turns on their
crate-level default `python` features even though the `rustphp` package's own
`python` feature is off. The resulting test binary can run Python engines;
`cfg!(feature = "python")` in `rustphp` does **not** reveal dependency feature
unification. Disabling default features in `[workspace.dependencies]` cannot
turn off defaults of packages selected as workspace members.

Keep these checks separate and report them honestly. The commands below
are portable Cargo invocations; on the shared RustPHP PC run the same arguments
through `/tmp/rustpy-work/bin/cg` (the locked, priority- and affinity-capped
wrapper), not an independent Cargo build:

- PHP-only binary: plain `cargo build --locked` selects the default member; for
  a regression check use `cargo build --locked -p rustphp --no-default-features` and
  `cargo test --locked -p rustphp --test python_gating --no-default-features -- --test-threads=2`.
  The test checks the effective CLI feature so the hybrid workspace run can
  exercise its other tests without pretending to verify PHP-only gating.
- Python compatibility and language-neutral tests: `cargo test --locked --workspace`;
  this is a **hybrid** graph, not evidence that the shipped PHP-only binary has
  Python gated off.
- Python opt-in: `cargo check --locked -p rustphp --features python` and scoped
  Python tests. The release build uses `-p rustphp` without that feature.

The root Python CST/AST, scope/inference model, interpreter and environment-manager
configuration types, Django/Flask/FastAPI framework scanners and Python inspections
remain compiled in the PHP-only graph because the inherited editor/platform still
refers to their public types. They are unreachable for `.py` files in that build,
but must be retargeted or split into an optional platform layer before P1 gating
can become `[x]`. A green hybrid workspace suite does not close that item.

Reachability guards in `rustphp-ui` (all `crate::PYTHON`):

- `Language::from_path`: `.py`/`.pyi`/`.pyw` become `Other` (plain text, or a
  TextMate bundle's grammar). `.pyx`/`.pxd`/`.pxi` (Cython) and
  `requirements*.txt` are no longer special. HTML under `templates/` stays HTML,
  not a Jinja/Django template. No editor tab gets `Language::Python`, so the
  background analysis (`analyzed_in_background`), Inspect Code / project
  problems, Python completion, smart keys and refactorings are never reached.
- The project symbol index (`symbol_index::project_sources`) collects no files.
  Interpreter discovery is off, so no library index is built either.
- Framework adapters: Flask/FastAPI/Django endpoint scans (the Endpoints tool
  window and Search Everywhere), `models.py` migration hints, template
  `{% url %}` / `url_for` slots and navigation, and framework document
  completion all return early.
- New Project: the default name is `untitled` and the type defaults to Empty
  Project. Only the language-neutral types (Empty, Angular, React, Vue, HTML5)
  are offered. There is no interpreter or environment section, no `main.py`,
  and no interpreter probe. A new Git project's `.gitignore` uses the Composer and
  Node templates (`new_php_project_gitignore`).
- Builtin file templates: Python templates are hidden (first pass). Dockerfile,
  `.dockerignore`, `.gitignore` and `.editorconfig` get PHP/Composer bodies
  (`php:8.4-cli` plus `composer install`, `vendor/`, PSR-12 `[*.php]`).
- Settings › Code Style: the Python formatter section (quote style,
  Black/Ruff/isort/autopep8/yapf) and the import options are hidden.

These stay compiled in the default build but are unreachable:
`rustphp-syntax`, `rustphp-semantic` (except typeshed), `rustphp-analysis`,
`rustphp-refactor`, `rustphp-format`, `rustphp-index` extraction, `rustphp-lsp`
and the Python parts of `rustphp-project` (interpreters, conda/Poetry/uv
environment managers, `frameworks`, `manage_py`) and `rustphp-test` (pytest,
unittest). Compile-gating them now is not reasonable:

- They are not leaf modules. The editor core is typed on the Python CST.
  `EditorState::syntax()` returns a `rustphp_syntax::Parse` for every buffer
  (folding, brace matching, reparse, injections). Non-Python buffers get an
  empty module, so the parser does not run on them. `rustphp-ui` uses `rustphp_syntax` and
  `rustphp_semantic` at about 150 and 220 sites, and `Language::Python` at about
  290. Gating them means cfg attributes across most of `rustphp-ui`, the same
  files the concurrent PHP work (editor `Language`, LSP client, run configs,
  Composer UI) is changing.
- `rustphp-cli` and `rustphp-lsp` depend on `analysis`, `format`, `semantic` and
  `refactor` directly, and `rustphp-project`'s `RunConfig` and `Interpreter`
  types are shared by every run, debug and test path.

They will be gated crate by crate as the native PHP engines replace them (P4),
when their callers move to the PHP seams. Until then, the guards above keep the
default build from reaching them.

### Final gating pass (2026-11-07)

The PHP-only graph (`cargo tree -p rustphp -e features`) contains no `python`
feature and no `rustphp-notebook`. On top of the passes above, the PHP-only build
now compiles out:

- SciView: `scientific_panel`, `scientific_export` and `app/scientific_ui` (data
  viewer, plots, scientific layout, `#%%` "Run Cells Above"/"Debug Cell"), the
  `IdeApp::scientific` state field, the console's SciView plumbing
  (`ConsoleWorkspace::scientific_*`, plot hand-off) and the SciView buttons.
  `BottomTool::SciView` and the SciView actions stay as inert enum values so saved
  layouts and keymaps still load; they are hidden and do nothing.
- Python run configurations: `NewKind` has no Python/pytest/unittest/Doctests
  kinds and the "+ Add" menu lists no Python configuration type. Stored
  configurations are read one by one (`RunConfig::from_stored`): Python ones load
  as inert entries labelled "Python — unavailable", configurations of an unknown
  type load as "unknown type" and are written back verbatim, and neither can be
  edited, copied or launched. Non-PHP files are no longer run as Python scripts.
- CLI: no `test` command (it only drives pytest/unittest/nose/trial/tox/behave/
  lettuce), so no `--framework`, `--interpreter`, `--python-option` or `--junit`
  flags, no help text and no completion entries; `rustphp test` is an ordinary
  path to open.
- Settings: the Python Stubs page and the "Python code style pages" section of
  Code Style.

What stays shared, and why:

- Python CST/AST types (`rustphp-syntax`) and the `rustphp-semantic` analysis
  types: the editor core is typed on `rustphp_syntax::Parse` (folding, brace
  matching, reparse, injections). PHP-only builds return lossless `ERROR` trees
  with an explicit diagnostic, and no tab gets `Language::Python`.
- The DAP client and session model (`rustphp-debug`): the Xdebug DBGp bridge and
  JavaScript adapters drive the same session, breakpoints, frames and variables.
  The debugpy launch/attach entry points fail with `PYTHON_UNAVAILABLE` and the
  embedded Python sources are empty.
- The console session model (`rustphp-console`) and console panel: the shared
  DAP REPL uses it; starting a Python helper fails with "not available".
- Index infrastructure (`rustphp-index`): the native PHP scan and persistence;
  Python extraction and interpreter-library walking are compiled out.
- `RunConfigKind::Python`/`Pytest`/`Unittest` and the Python `ConfigurationType`
  values (`rustphp-project`): they are the serialised form of existing
  configurations, so PHP-only builds keep reading and saving them unchanged.
- Settings schema modules (`python_style`, `python_console`, `scientific`, …) in
  `rustphp-settings`: they keep settings files round-tripping between builds.
