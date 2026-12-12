# RustPHP accesskit_windows patch

This is the published accesskit_windows 0.32.1 source with its manifest (upstream revision in .cargo_vcs_info.json).
Upstream license: MIT OR Apache-2.0 (AccessKit authors). The version is `0.32.1+rustphp.1`.

Local delta (src/node.rs, src/util.rs), found by the NVDA acceptance run on Windows (qa/reverify/windows-perf-a11y.md):

- `UIA_AcceleratorKeyPropertyId` and `UIA_AccessKeyPropertyId` return the node's AccessKit `keyboard_shortcut` and
  `access_key`. Upstream exposed neither, so NVDA could not speak menu item shortcuts ("Save Ctrl+S"). The
  accelerator is limited to command roles (menu items, buttons, check boxes, radio buttons, switches, tabs, links):
  the IDE also records the key that opens a row's or the editor's context menu as a shortcut, and NVDA would repeat
  it on every focus move ("main.php Ctrl+Alt+F10").
- Nodes with an AccessKit `expanded` state implement the UIA ExpandCollapse pattern (`IExpandCollapseProvider`): the
  state is Collapsed/Expanded, with property-change events, and Expand/Collapse send the default Click action when the
  state has to change. Upstream exposed no expand/collapse state, so menu openers and submenus were announced
  without "collapsed"/"expanded".

Drop this patch when upstream exposes both.
