# PHP development

This topic covers PHP support: the interpreter, Composer, running,
debugging and testing PHP code, quality tools, frameworks and the front end of
PHP projects.

## Interpreter and language level

Settings › PHP chooses the CLI interpreter (local, Docker, Docker Compose, SSH
or WSL), the PHP language level and the include path. The language level
decides which syntax and functions the editor accepts; it follows
`composer.json` (`require.php`) when "Synchronize with composer.json" is on.

## Bundled runtime declarations

RustPHP bundles declarations for PHP core and extensions from pinned PHP
sources, official extension documentation, and first-party extension stubs.
Settings › PHP › PHP Runtime controls which extension declarations are indexed.
For an API missing from the bundle, add a declaration directory under **Custom
stub directories**. See the [bundle provenance](../../crates/rustphp-index/php-stubs/REVISION)
for the source pins and licenses.

The replacement bundle has 172 extension and runtime groups, down from 199.
The old labels `interbase`, `libsodium`, and `zend opcache` correspond to
`ibase`, `sodium`, and `opcache` in the new bundle. The following other
groups from the old bundle have no dedicated group in the replacement.

`aerospike`, `blackfire`, `brotli`, `cassandra`, `couchbase`, `couchbase_v2`,
`crypto`, `ddtrace`, `decimal`, `ds_v2`, `elastic_apm`, `excimer`, `ffmpeg`,
`frankenphp`, `geos`, `grpc`, `http`, `io`, `jsonpath`, `judy`, `leveldb`,
`libevent`, `libvirt-php`, `mapscript`, `maxminddb`, `meminfo`, `ming`, `mongo`,
`mosquitto-php`, `mssql`, `ncurses`, `newrelic`, `opentelemetry`, `pam`, `pcov`,
`pdflib`, `pq`, `proctitle`, `regex`, `relay`, `saxonc`, `simple_kafka_client`,
`snappy`, `spltype`, `sqlite`, `suhosin`, `sybase`, `uploadprogress`, `uuid`,
`uv`, `winbinder`, `xcache`, `xxtea`, `zend`, `zendcache`, `zenddebugger`,
`zendutils`, and `zstd`.

Declarations generated from manual synopses use the first documented overload
and include short descriptions and class relationships where documented.
Global constants from extension constant lists have placeholder values.
Class constants, unresolved references and additional overloads can still be
missing. Use custom stubs when a project requires more precise declarations.

## Composer

`composer.json` has package and version completion from Packagist, Ctrl+Click
to the installed package, and a ▶ on each script. The Composer tool window runs
install, update, require and remove; the banner above PHP files offers
`composer install` when `vendor/` is missing or outdated. Autoload rules decide
which directories are sources, tests and libraries.

## Run, debug and profile

The ▶ next to `<?php` runs the file as a PHP Script configuration. PHP Built-in
Web Server, PHP Web Page and PHP Console Command (Artisan, `bin/console`,
WP-CLI, Drush, Magento CLI) are other configuration types. Debugging uses
Xdebug (or Zend Debugger): set breakpoints in the gutter, debug a script with
Shift+F9, or listen for web sessions with the phone icon and a browser
extension or the `XDEBUG_SESSION` cookie. Settings › PHP › Servers maps
server paths to project files.

## Testing

PHPUnit, Pest, Codeception, Behat and PHPSpec tests run from the gutter, the
Project view or a configuration; results appear in the Test Runner with
navigation to failed assertions, rerun of failed tests and coverage. Settings ›
PHP › Test Frameworks holds the runner per interpreter.

## Quality tools

PHP_CodeSniffer, PHP CS Fixer, PHPStan, Psalm, PHP Mess Detector and Laravel
Pint run on the fly and on demand (Settings › PHP › Quality Tools). The native
inspections cover undefined symbols, types, dead code and PHPDoc; Alt+Enter
lists the quick fixes.

## Frameworks

Settings › PHP › Frameworks enables Laravel, Symfony, WordPress, Drupal,
Joomla! and Magento support: route, config, view, service, hook and template
completion and navigation, framework consoles and code style presets. Blade,
Twig, Smarty and Latte templates get their own highlighting, completion and
navigation. `.rustphp.meta.php` files teach the editor the return types of
container and factory calls of any framework.

## Front end

`package.json` scripts run with npm, Yarn, pnpm or Bun (the npm tool window and
the gutter); dependency versions complete from the npm registry. Asset paths in
`@vite()`, `Vite::asset()`, `mix()` and `asset()`, and Inertia page names,
complete and navigate; Tailwind CSS classes and Alpine.js attributes complete in
templates. Actions on Save can run Prettier, ESLint and Stylelint, also on the
`<script>` blocks of templates. Settings › Languages & Frameworks › Template
Data Languages sets the language of the text outside `<?php … ?>`.

## Learning

Help › Learn IDE Features has interactive PHP lessons (editing, completion,
refactorings, navigation, running, Xdebug and PHPUnit), and the Tip of the Day
shows PHP tips at startup.
