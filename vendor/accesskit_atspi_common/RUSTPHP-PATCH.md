# RustPHP AT-SPI re-added node patch

This is the published accesskit_atspi_common 0.18.1 source with its manifest
(upstream revision in .cargo_vcs_info.json). No build products or dependency
cache are copied. Upstream license: MIT OR Apache-2.0 (AccessKit authors).

`remove_node` emits `object:state-changed:defunct` (true). libatspi records that
state in each client's cached state set for the object path, and nothing clears
it when egui shows a widget with the same id again (a previously open editor
tab, the editor regaining focus after Settings closes, a re-opened tool window).
Orca then dropped every event of the re-added node as "defunct", so tab switches
and focus returning from a dialog were silent.

Local delta: `add_node` in src/adapter.rs also emits defunct = false. Retain it
when updating upstream unless AccessKit itself clears the state. Found with
qa/accessibility/orca_acceptance.sh.

## Menu states and shortcuts (2026-11-26)

Upstream maps neither AccessKit `expanded` nor `has_popup` to AT-SPI, and hardcodes empty action key bindings. Orca then
never heard that a menu was open, or a menu item's shortcut. Local delta:
- `NodeWrapper::state` (src/node.rs) adds EXPANDABLE for nodes with `expanded` or `has_popup`, and EXPANDED while
  `expanded` is true. `notify_changes` already turns state-set differences into `object:state-changed:expanded`.
- `NodeWrapper::get_key_binding` / `PlatformNode::action_key_binding` (src/node.rs), used by `actions()`, convert the
  node's `keyboard_shortcut` into the AT-SPI `<mnemonic>;<sequence>;<accelerator>` form with GTK accelerator names. The new
  module src/key_binding.rs does the conversion: "Ctrl+S" becomes ";;<Control>s".
- Tests: `key_binding::tests`, `node::rustphp_patch_tests`.
The D-Bus `Action.GetKeyBinding` method lives in accesskit_unix, which is vendored with a matching patch
(vendor/accesskit_unix/RUSTPHP-PATCH.md).
- The version carries `+rustphp.2` build metadata, and vendor/accesskit_unix carries `+rustphp.1`. Worktrees share one Cargo
  target directory, and cargo derives a path dependency's artifact name from its path relative to the workspace. Without a
  distinct version, a worktree with the older vendored source could overwrite the patched build.
