# Run, debug and tools

A run configuration captures target, working directory, interpreter, environment,
parameters and workflow options. Module SDK selection applies unless an explicit
run interpreter overrides it. Shared project configurations and workspace-local
configurations have different persistence. Before-launch tasks run in order and
must finish successfully; a cancelled prerequisite must not launch its target.
Environment inheritance can be disabled. Inspect explicit environment variables
when reproducing CI behavior.

The Run tool window retains output and process ownership. Console settings include
encoding, bounded retention, stdout/stderr display, ANSI colors, wrapping, folding,
search and export. Emulate Terminal uses a PTY where supported. Input, interrupt
and stop have different meanings; Stop owns termination and retirement, while
clearing the screen only changes retained display. Services links to owned work
rather than inventing another process. Pinned output can outlive a finished run.

## Debug and test PHP

Configure Xdebug or Zend Debugger for the PHP interpreter that runs your code.
Set a breakpoint in the gutter and press Shift+F9 to debug a script. For a web
request, enable listening with the phone icon and start a debug session from
the browser. If server paths differ from local paths, map them under
Settings › PHP › Servers so the IDE can locate the source file.

Install the project's test dependencies and configure the runner for the selected
interpreter under Settings › PHP › Test Frameworks. Run PHPUnit, Pest, Codeception,
Behat or PHPSpec from the gutter or a run configuration. In the Test Runner,
select a failed assertion to open its source or rerun failed tests. See
[PHP development](php.md) for Composer and framework setup.

Use PHP Console for interactive PHP and Terminal for shell commands. Builds with
the optional `python` feature also support Python Console, debugpy and Python
test runners such as pytest and unittest.

## External tools and services

External Tools and File Watchers capture program, argv, macros, working directory,
scope and environment before dispatch. Project/global watcher definitions merge
under their configured rules. Save/debounce/external-change triggers are serialized
and coalesced to limit recursive execution. Generated outputs are refreshed only
for the captured project/path. Watcher templates still require installed tools.
SSH external tools require SSH configuration and remote mappings; secrets belong
in the password safe, not argument strings or shared settings.

HTTP requests can contact real services. Database consoles can mutate real data.
Deployment can overwrite remote files. Review target, environment and permissions
before executing these tools. Docker, SSH, remote gateways, Jupyter, package
managers and provider-specific database/VCS drivers require their configured
binaries, credentials or server components. Trust and cancellation checks remain
in force for delayed/background actions.

## Reporting an IDE crash

Choose **Report a RustPHP Issue** and select **Report a RustPHP crash** for
a crash in the IDE itself. Describe the steps that triggered it and remove
private information. You can preview and include build and OS details.
Opening the browser draft sends the entered text to GitHub in the URL.
Review it there before submitting. RustPHP attaches no logs or crash files.
