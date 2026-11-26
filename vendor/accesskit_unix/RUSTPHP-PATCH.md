# RustPHP accesskit_unix patch

This is the published accesskit_unix 0.21.1 source with its manifest (upstream revision in .cargo_vcs_info.json).
Upstream license: MIT OR Apache-2.0 (AccessKit authors).

Local delta: `ActionInterface::get_key_binding` (src/atspi/interfaces/action.rs) returned "" for every action.
It now returns `PlatformNode::action_key_binding`, i.e. the node's AccessKit keyboard shortcut in AT-SPI form, so Orca
speaks menu item shortcuts ("Save, Ctrl+S"). The conversion lives in the vendored accesskit_atspi_common
(see its RUSTPHP-PATCH.md). Drop this patch when upstream implements GetKeyBinding.
