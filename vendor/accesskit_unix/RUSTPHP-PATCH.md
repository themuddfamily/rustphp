# RustPHP accesskit_unix patch

This is the published accesskit_unix 0.21.1 source with its manifest (upstream revision in .cargo_vcs_info.json).
Upstream license: MIT OR Apache-2.0 (AccessKit authors).

Local delta: `ActionInterface::get_key_binding` (src/atspi/interfaces/action.rs) returned "" for every action.
It now returns `PlatformNode::action_key_binding`, i.e. the node's AccessKit keyboard shortcut in AT-SPI form, so Orca
speaks menu item shortcuts ("Save, Ctrl+S"). The conversion lives in the vendored accesskit_atspi_common
(see its RUSTPHP-PATCH.md). Drop this patch when upstream implements GetKeyBinding.

## Graceful AT-SPI connection failures (2026-11-26)

Upstream unwrapped `run_event_loop`, which `?`-propagated every bus error. When the AT-SPI bus socket was stale or replaced
("Handshake: Server GUID mismatch") or the session bus was gone, the adapter thread panicked. Local delta in src/context.rs:
- No session bus, or an event loop that stops, is reported instead of unwrapped.
- Failures reading the screen-reader state, connecting to the AT-SPI bus, or sending a request turn accessibility off
  (`atspi_bus = None`) and the loop continues. A later screen-reader toggle can connect again.
- `report` logs the first problem as a warning ("Accessibility (AT-SPI) unavailable, continuing without it: …") and later
  ones at debug level. Senders already ignore a closed channel, so the UI is unaffected.
- Adds a `log` dependency. The version is now `0.21.1+rustphp.2`.
- Test: `context::rustphp_patch_tests`.
