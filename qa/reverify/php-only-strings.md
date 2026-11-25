# PHP-only build: user-visible Python strings (branch fix/php-only-strings)

Method: every `rustphp-ui` source literal mentioning Python/PyCharm was checked against the PHP-only
`target/debug/rustphp` (built `--no-default-features` from main). A literal counts as compiled in when its text
occurs in the binary outside `"…"`-quoted i18n catalog keys. That gave 252 candidates. Each was reviewed in context.
Most were already unreachable: `Action::available`, `SettingsPage::available` and the tool `available()` gates,
cfg-gated Python pages, tools and templates, test modules, or Python-file-only paths.

Fixed (shared code, `crate::PYTHON` / `cfg!(feature = "python")` keeps the Python build's wording):
- Shared action fallbacks (Extract, Generate Docstring, Quick Definition, Highlight Usages, Move, conversions, test run):
  "…requires Python support" became "…is not available for this file type" or PHP test guidance.
- Run Tests in Current File: PHP test files now run their PHPUnit/Pest/Codeception configuration
  (was "Open a Python test file first"); non-test PHP files get "No PHP tests in the current file".
- Generate (Alt+Insert) outside PHP files: no Python member list in the PHP-only build.
- Run context, Run/Debug "nothing to run", the debug fallback for commands, Code Cleanup, the Problems scope tooltip,
  find comment/string filters, file watcher file types, Analyze Stack Trace, the breakpoint condition hint,
  structural search/replace, Copy Reference, library unlock, the Search Everywhere settings entry
  (now "PHP interpreters"), the trust dialog, .gitignore templates, the Services test group, the Auto-test tooltip,
  the class-diagram prompt, Locate Duplicates, the wrap-on-typing hint: PHP or neutral wording.
- Breakpoints dialog (shared with Xdebug exception breakpoints): "Line Breakpoints" / "Exception Breakpoints",
  example `InvalidArgumentException`, Python-only SystemExit note hidden.
- Hidden in the PHP-only build: Python editing options (self/cls, docstring stubs, triple quotes), Python Console
  options, the run-configuration "Python interpreter" combo for non-PHP kinds, Docker "Use … interpreter" buttons,
  requirements.txt Install/Upgrade buttons, Markdown "Run Python block", the move-dialog Python import note,
  the Problems "Vulnerable Dependencies" tab (Python package ledger).
- Remote interpreter labels (external tools SSH, deployment SSH options) are neutral.

Left as is (deliberate): IDE Scripting Console (runs external Python scripts in any build), bundled gitignore/template
names, and Python language/file-type names where the user opens `.py` files.
