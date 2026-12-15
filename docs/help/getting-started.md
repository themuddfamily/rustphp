# Getting started

Open a directory from the welcome screen or pass it to the launcher. RustPHP
tracks the project root separately from interpreter libraries, VCS roots and
module content roots. Project Structure defines module SDK/language overrides;
a run configuration can explicitly override the interpreter again.

A newly opened, untrusted project starts in Safe Mode. Reading and editing are
available; project execution, probes, startup tasks and integration actions need
trust. Trust only directories whose contents and configuration you control.
Trust is checked again when project identity changes. Command-line execution is
also subject to its documented trust boundary; see [the launcher](../command-line.md).

Open the directory containing `composer.json` if the project uses Composer.
In Settings › PHP, choose a PHP CLI interpreter and check the language level.
You can synchronize it with the project's PHP requirement in `composer.json`.
Configure Composer under Settings › PHP › Composer. For a trusted checkout,
use **Install** in the Composer tool window to install project dependencies.

Create or open a `.php` file, edit it, then save. Actions on Save and File Watchers
are separately configured policies: a successful changed write can trigger selected
format/import/watcher/upload actions. Automatic execution is gated by trust.
External tools and watchers execute programs; inspect arguments, scope and output
paths before enabling them. Directory encoding rules affect decoding, while the
explicit status-bar Reload/Convert operation controls an already opened file.

For a standalone script, click ▶ beside `<?php` to run it. For a web app,
choose a PHP Built-in Web Server or PHP Web Page configuration. See
[PHP development](php.md) for remote interpreters, debugging and tests.
Use Stop in the Run window to end a process.

For native embedded HTML preview, build with `native-web-preview` and provision
platform browser-engine dependencies (WebKitGTK on Linux, WebView2 on Windows,
WKWebView on macOS). The ordinary system-browser action remains available without
that optional host. Browser profiles can select programs and arguments.
