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
