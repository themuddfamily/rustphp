# Zend Debugger: real-engine acceptance (roadmap row 585), branch verify/zend-real

## Engine
Docker image `rustphp-zend-debugger:7.2`: `php:7.2-cli`, Ubuntu xenial `libssl1.0.0`, and Zend's official `ZendDebugger.so`
(2018_10_02 build for PHP 7.1/7.2, from downloads.zend.com). `php -v` reports "with Zend Debugger v9.2.0". This is the last
public standalone Zend Debugger build, so it covers PHP 7.1/7.2 only; nothing newer is publicly downloadable. The image was
built locally for this run and removed afterwards.

## Test
`RUSTPHP_ZEND_TESTS=1 cargo test -p rustphp-debug --test debug -- php_zend_real` (image override: `RUSTPHP_ZEND_IMAGE`).
The test copies a project into the container (`/srv/app`, via `docker cp`: Docker here cannot bind-mount /tmp) and maps it to
the local copy. RustPHP's `ZendListener` listens on the host; the engine connects back through
`--add-host=host.docker.internal:host-gateway`. Result: 2/2 pass on three consecutive runs. rustphp-debug lib 144 pass (1 ignored); strict Clippy (rustphp-debug, rustphp-run) clean.

| Item | Result | Evidence |
|---|---|---|
| Listener (port 10137 protocol), engine → host connection | PASS (after fix 1) | Session started from the container through `host.docker.internal` |
| CLI trigger (`QUERY_STRING` `start_debug=1&debug_host=…&debug_port=…&debug_stop=1` plus `allow_hosts`/`expose_remotely` from `debug_environment`) | PASS (after fixes 1, 2) | `zend_cli_session_breakpoints_stack_variables_stepping` |
| Handshake (protocol `2012121702` accepted) | PASS (after fix 3) | protocol response 11000, accepted |
| Line breakpoint (local path mapped to `/srv/app`) | PASS | verified; stop at `calc.php:4` |
| Stack frames, path mapping container → host | PASS (after fix 6) | `add` @4 → local `calc.php`; `{main}` @8 |
| Variables (top frame) | PASS | `$a`=2, `$b`=3; after step `$sum`=5 |
| Evaluation | PASS (after fix 7) | `$a * 10 + $b` = 23; `$GLOBALS['items']['y'][1]` = 3; `strtoupper($greeting)` = "HELLO ZEND" |
| Step over / step out / continue | PASS | line 5 after step over, caller after step out, script ends |
| Output and termination | PASS | `total=5`, Terminated |
| Web: `php -S` with the IDE's "Start Debugger" URL (`start_debug` query, `debug_session_id`, `original_url`) | PASS (after fixes 3, 5) | session id `4711` and `original_url` routed; breakpoint `index.php:4`; `$name`="zend"; page body served |
| Web: toolbar cookie trigger | PASS for individual cookies (after fix 4) | session `4712` from `start_debug=1; debug_host=…; debug_port=…; …` |
| Caller ({main}) frame variables | FAIL / open | The engine sends no global variables in stack layers, so the captured scope is empty. Needs a read-only `$GLOBALS`-based scope for the outermost frame. Globals are reachable through evaluation. |
| UI "Generate toolbar cookie" helper | Open | Still one `ZendDebuggerCookie=<query>` cookie, which this engine ignores. The helper must set the individual cookies (`ZendTrigger::cookies`). |
| Headless UI smoke | Not run | Protocol-level acceptance only |

## Protocol bugs found and fixed
1. `zend_debugger.allow_hosts` was set to the client host as given. The engine accepts only IP/CIDR lists: a name
   (`host.docker.internal`) is rejected ("Host … is not allowed to open debug sessions"). It is now `<ip>/32`, or loopback
   plus the private ranges for a name (`rustphp_run::php::debug_connection::zend_allow_hosts`). The same applies in the
   preview router.
2. The engine sends `START_PROCESS_FILE` (2009) for the script and every include, and waits for `CONTINUE_PROCESS_FILE`
   (2010). It was ignored, so every session stalled after start. It is now answered, also while a request is waiting.
3. Session-started starts with an integer (2004102501) before file, URI, query and options. The parser read every field one
   place off: the query came from the URI, so the session id was never seen.
4. The engine ignores a single `ZendDebuggerCookie` holding the query. It reads the trigger parameters as individual cookies,
   and `ZendTrigger::cookie()`/`cookies()` now produce those.
5. The session script came from the URI (`/index.php?…` for web). It now comes from the engine's file path.
6. Caller lines were treated as zero-based (PDT comment). The real engine sends them one-based, so caller frames were one line
   off.
7. Evaluation unwrapped every string result once too often. `serialize()` output arrives as is, so string results failed to
   decode.

## Follow-ups (2026-11-27, branch fix/zend-followups)
- Globals scope: the outermost (`{main}`) frame exposes a read-only Globals scope (superglobals and `$GLOBALS` excluded); child values expand.
- Browser helper / toolbar: sets the individual Zend trigger cookies (`start_debug`, `debug_host`, `debug_port`, `debug_stop`) in the UI, bookmarklets and catalogues, instead of one combined cookie.
- Real engine (ZendDebugger 2018_10_02 build, `php:7.2-cli`, Ubuntu `libssl1.0.0_1.0.2g-1ubuntu4.20`, files added with COPY): `php_zend_real` acceptance 2/2 passed at 616b899c (CLI session with breakpoints/stack/Globals/stepping; web sessions from the query string and from the helper cookies). Unit: rustphp-debug lib 144, rustphp-run toolbar 2, rustphp-ui browser helper 2, rustphp-i18n 26/41/4.
- The image, its base and the build directory were removed afterwards.
