# Command-line launcher

Run `rustphp install-launcher` or **Tools → Create Command-line Launcher…** to
install a script for the current RustPHP executable. An explicit filename chooses
another shim name, for example `rustphp install-launcher ~/.local/bin/pstorm`
(`pstorm.cmd` on Windows). Both names accept the same arguments. Existing unrelated
files require `--force`. Ensure the reported launcher directory is on `PATH`.

```sh
rustphp project/
rustphp --line 42 --column 7 project/main.php
rustphp --wait project/main.php
rustphp diff before.php after.php
rustphp merge theirs.php ours.php base.php resolved.php
```

File requests go to the existing instance for the configuration directory.
`--new-window` creates a separate window. `--wait` returns when the opened tabs
or project close. Paths named like commands use `./test`, `./format`, etc.
The merge command returns 0 after Apply, 1 after Cancel, or 2 for invalid input.

## CI and headless execution

`--headless` is a global guard: it rejects IDE, diff and merge commands with
status 2, including unrecognized command names that would otherwise open paths.
It creates no window and forwards no GUI request. `format`, `inspect`,
`http`, `lsp`, help, version, diagnostics, completions and launcher installation
already run without a window; the guard is optional for these commands.

```sh
rustphp --headless format -r -s style.xml src tests
rustphp --headless format -r -dry src
rustphp --headless inspect . 'Project Default' reports -d src -v2 -format sarif
rustphp --headless http requests.http --env staging --json
```

Formatting accepts `-s`/`-settings`, `-r`/`-R`, `-m`/`-mask`, `-charset`,
`-d`/`-dry` and `-allowDefaults`. Dry format exits 1 when changes are needed.
Inspections accept XML, JSON, plain text and SARIF output, a profile name or file,
`-changes`, `-d` directory and `-v0`/`-v1`/`-v2`. See each command's `--help`
for its report and exit-status policy.

### Tests

For PHP projects, run the project's own test command in CI, such as
`vendor/bin/phpunit` or `vendor/bin/pest`. For IDE integration, see
[PHP testing](help/php.md#testing).

### Python tests (optional build)

The `rustphp test` subcommand requires the `python` Cargo feature.

```sh
rustphp --headless test --project . --framework pytest --json --junit results.xml -- -q
rustphp --headless test --project . --framework unittest tests
```

`test` runs the same `rustphp-test` reporter and result protocol as the IDE.
Targets use paths or node IDs such as `tests/test_math.py::TestMath::test_add`.
No targets means the project suite. `--project DIR` defaults to the current
directory. Arguments following `--` are exact framework argv, including embedded
spaces and `--option=value`; they are never interpreted by a shell.

`--framework` accepts `auto`, `pytest`, `unittest`, `doctest`, `nose`, `nose2`,
`trial`, `behave`, `tox` and `lettuce`. Auto respects the configured test runner,
project configuration and target detection. Automatic imports run in an owned
helper process, within the same cancellation/deadline boundary as tests.

Interpreter priority is `--interpreter`, the target module SDK, the project SDK
or saved workspace interpreter, local `.venv`/`venv`, then `python3`/`python` on
`PATH`. Mixed module SDKs require separate runs or an explicit interpreter.
Relative interpreter paths resolve against the project. A missing configured SDK
is an error rather than a silent switch to a different environment.

Project/settings preferences supply pytest arguments, custom pytest path,
capture policy and unittest discovery pattern/top-level directory. Project source
and test roots feed `PYTHONPATH`. `--env NAME=value` can be repeated and overrides
defaults; `--no-inherit-env` clears inherited variables. `--python-option ARG`
can be repeated for interpreter argv. `--cwd DIR` follows the test engine's
working-directory support (behave and Trial run at project root).

`--json` produces one result object on stdout containing framework, interpreter,
project, per-test results, summary, launcher exit code and cancellation/timeout
flags. Console output goes to stderr. Setup failures produce an error object.
`--junit FILE` additionally writes checked, atomic JUnit XML, including captured
output and synthetic runner failures for cancelled, empty or invalid runs.
The report path is relative to the launcher's working directory.

`--timeout SECONDS` is a positive total deadline including framework detection.
Ctrl-C/Break on Windows and SIGINT/SIGTERM/SIGHUP on Unix request cancellation.
Owned process groups/Windows jobs stop descendants before the leader is reaped;
buffered reporter events are drained with a bounded post-stop wait.

| Status | Meaning |
| --- | --- |
| 0 | At least one test ran, no failures/errors, clean runner exit |
| 1 | Tests failed or runner exited unsuccessfully after reporting tests |
| 2 | Invalid arguments, setup, reporter/protocol or report-writing failure |
| 5 | No tests ran |
| 124 | Deadline expired |
| 130 | Cancelled by a termination signal |

## Editor integration and directories

`rustphp lsp` speaks LSP over stdin/stdout; logs go to stderr or the log file.
`--disable-plugins` disables user-installed extensions. `--config-dir`,
`--system-dir` and `--log-dir` override their respective directories before
settings or services load. Their environment equivalents are
`RUSTPHP_CONFIG_DIR`, `RUSTPHP_SYSTEM_DIR` and `RUSTPHP_LOG_DIR`.

## Shell completions

```sh
rustphp completions bash > ~/.local/share/bash-completion/completions/rustphp
rustphp completions zsh > "${fpath[1]}/_rustphp"
rustphp completions fish > ~/.config/fish/completions/rustphp.fish
rustphp completions powershell >> "$PROFILE"
```

All four scripts include HTTP and CI test commands and `--headless`. After
installing a custom `pstorm` shim, register or rename its shell completion as
appropriate for that shell. `rustphp help COMMAND` prints the full command help.

Implementation fixtures for headless refusal, exact argv, JUnit escaping,
settings, actual unittest protocol and timeout ownership are authored in the
CLI/test crates. Execution and platform verification are deferred to the final
verification stage.
The optional launcher-process fixture uses `RUSTPHP_CLI_EXE` to locate the built
binary and verifies SIGTERM cancellation without display-server variables.
