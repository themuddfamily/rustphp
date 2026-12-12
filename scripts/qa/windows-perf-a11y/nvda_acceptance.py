#!/usr/bin/env python3
"""NVDA + UI Automation acceptance for RustPHP's AccessKit tree (Windows).

The Windows counterpart of qa/accessibility/orca_acceptance.py, for the
windows-2025 runner (never run it against a developer desktop through WSL
interop). It:

1. starts a portable NVDA with a private configuration (`-c`), the "silence"
   synthesizer (the runner has no audio device) and debug logging: every
   utterance NVDA sends to the synthesizer is an `IO - speech...` /
   `Speaking [...]` record in its log, which is the spoken output asserted;
2. starts RustPHP (release build) on a PHP fixture project and drives it with
   real keyboard input (SendInput), the path a keyboard-only user takes;
3. after each step records what NVDA spoke and what UI Automation reports as
   focused (control type, name, patterns);
4. dumps the UIA tree and checks names/roles of interactive widgets.

Without --nvda (or when NVDA never initialises) the speech expectations are
recorded as unverified and only the UIA part is checked.

  python scripts/qa/windows-perf-a11y/nvda_acceptance.py --binary target\\release\\rustphp.exe \\
      --nvda C:\\nvda\\nvda.exe --output out\\nvda
"""
import argparse
import ctypes
import json
import os
import re
import subprocess
import sys
import time
from ctypes import wintypes
from pathlib import Path

PROCS = []


def log(*a):
    print("[nvda-acceptance]", *a, flush=True)


def wait_for(pred, timeout, step=0.25):
    end = time.time() + timeout
    while time.time() < end:
        try:
            v = pred()
        except Exception:
            v = None
        if v:
            return v
        time.sleep(step)
    return None


# ------------------------------------------------------------- keyboard ---

user32 = ctypes.WinDLL("user32", use_last_error=True) if sys.platform == "win32" else None
ULONG_PTR = ctypes.c_size_t


class KEYBDINPUT(ctypes.Structure):
    _fields_ = [("wVk", wintypes.WORD), ("wScan", wintypes.WORD), ("dwFlags", wintypes.DWORD),
                ("time", wintypes.DWORD), ("dwExtraInfo", ULONG_PTR)]


class MOUSEINPUT(ctypes.Structure):
    _fields_ = [("dx", wintypes.LONG), ("dy", wintypes.LONG), ("mouseData", wintypes.DWORD),
                ("dwFlags", wintypes.DWORD), ("time", wintypes.DWORD), ("dwExtraInfo", ULONG_PTR)]


class _INPUTUNION(ctypes.Union):
    _fields_ = [("ki", KEYBDINPUT), ("mi", MOUSEINPUT)]


class INPUT(ctypes.Structure):
    _fields_ = [("type", wintypes.DWORD), ("u", _INPUTUNION)]


KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE = 1, 2, 8
# name -> (virtual key, extended). xdotool names, as in the Orca harness.
KEYS = {
    "Home": (0x24, True), "End": (0x23, True), "Left": (0x25, True), "Up": (0x26, True),
    "Right": (0x27, True), "Down": (0x28, True), "Prior": (0x21, True), "Next": (0x22, True),
    "Return": (0x0D, False), "BackSpace": (0x08, False), "Escape": (0x1B, False), "Tab": (0x09, False), "space": (0x20, False),
    "F10": (0x79, False), "F6": (0x75, False), "Insert": (0x2D, True),
    # Numeric keypad with NumLock off (NVDA desktop-layout review keys).
    "KP_Up": (0x26, False), "KP_Prior": (0x21, False), "KP_Home": (0x24, False),
    "KP_Down": (0x28, False), "KP_Subtract": (0x6D, False), "KP_Add": (0x6B, False), "KP_Insert": (0x2D, False),
    "nvda": (0x2D, True), "ctrl": (0x11, False), "alt": (0x12, False), "shift": (0x10, False),
}


def vk_of(name):
    if name in KEYS:
        return KEYS[name]
    if len(name) == 1 and name.isalnum():
        return (ord(name.upper()), False)
    raise ValueError(f"unknown key {name!r}")


def send_vk(vk, extended, up):
    scan = user32.MapVirtualKeyW(vk, 0)
    flags = (KEYEVENTF_EXTENDEDKEY if extended else 0) | (KEYEVENTF_KEYUP if up else 0)
    item = INPUT(type=1, u=_INPUTUNION(ki=KEYBDINPUT(vk, scan, flags, 0, 0)))
    if user32.SendInput(1, ctypes.byref(item), ctypes.sizeof(INPUT)) != 1:
        raise ctypes.WinError(ctypes.get_last_error())
    time.sleep(0.03)


def press(combo):
    """`ctrl+alt+s`, `shift+Tab`, `Down`: modifiers down, key, modifiers up."""
    parts = combo.split("+")
    mods, key = parts[:-1], parts[-1]
    for m in mods:
        send_vk(*vk_of(m), up=False)
    vk, ext = vk_of(key)
    send_vk(vk, ext, up=False)
    send_vk(vk, ext, up=True)
    for m in reversed(mods):
        send_vk(*vk_of(m), up=True)


def type_text(text, delay=0.08):
    for ch in text:
        if ch == " ":
            press("space")
        elif ch.isupper():
            press("shift+" + ch.lower())
        else:
            press(ch)
        time.sleep(delay)


def numlock_off():
    if user32.GetKeyState(0x90) & 1:
        send_vk(0x90, True, up=False)
        send_vk(0x90, True, up=True)


# ------------------------------------------------------------------ UIA ---

def describe(auto, ctrl):
    if ctrl is None:
        return None
    d = {}
    try:
        d["role"] = ctrl.ControlTypeName
        d["name"] = ctrl.Name or ""
        d["localized"] = ctrl.LocalizedControlType
        d["class"] = ctrl.ClassName
        d["pid"] = ctrl.ProcessId
        d["accelerator"] = ctrl.AcceleratorKey
        d["access_key"] = ctrl.AccessKey
        d["states"] = states_of(auto, ctrl)
        try:
            value = ctrl.GetPattern(auto.PatternId.ValuePattern)
            if value is not None:
                d["value"] = value.Value
        except Exception:
            pass
    except Exception as e:
        d["error"] = repr(e)
    return d


def states_of(auto, ctrl):
    states = []
    try:
        if ctrl.HasKeyboardFocus:
            states.append("focused")
    except Exception:
        pass
    try:
        pattern = ctrl.GetPattern(auto.PatternId.ExpandCollapsePattern)
        if pattern is not None:
            state = pattern.ExpandCollapseState
            if state != auto.ExpandCollapseState.LeafNode:
                states.append("expandable")
            if state in (auto.ExpandCollapseState.Expanded, auto.ExpandCollapseState.PartiallyExpanded):
                states.append("expanded")
    except Exception:
        pass
    try:
        pattern = ctrl.GetPattern(auto.PatternId.TogglePattern)
        if pattern is not None and pattern.ToggleState == auto.ToggleState.On:
            states.append("pressed")
    except Exception:
        pass
    try:
        pattern = ctrl.GetPattern(auto.PatternId.SelectionItemPattern)
        if pattern is not None and pattern.IsSelected:
            states.append("selected")
    except Exception:
        pass
    return states


def walk(ctrl, depth=0, limit=4000, out=None):
    if out is None:
        out = []
    if ctrl is None or len(out) >= limit:
        return out
    out.append((depth, ctrl))
    try:
        children = ctrl.GetChildren()
    except Exception:
        children = []
    for child in children:
        walk(child, depth + 1, limit, out)
    return out


def find_role(root, role_re, name_re=None):
    for _, c in walk(root):
        try:
            if re.search(role_re, c.ControlTypeName, re.I) and (
                    name_re is None or re.search(name_re, c.Name or "", re.I)):
                return c
        except Exception:
            continue
    return None


# ----------------------------------------------------------------- NVDA ---

class NvdaLog:
    """New `Speaking [...]` records of NVDA's log since the last read."""

    def __init__(self, path):
        self.path = path
        self.pos = 0

    def read_new(self):
        if self.path is None:
            return []
        try:
            with open(self.path, "r", encoding="utf-8", errors="replace") as f:
                f.seek(self.pos)
                data = f.read()
                self.pos = f.tell()
        except FileNotFoundError:
            return []
        return parse_speech(data)


def parse_speech(data):
    """The text of each utterance: the string items of a speech sequence."""
    speech = []
    for m in re.finditer(r"^Speaking (\[.*?\])\s*$", data, re.M | re.S):
        items = re.findall(r"'((?:[^'\\]|\\.)*)'|\"((?:[^\"\\]|\\.)*)\"", m.group(1))
        # Command reprs such as LangChangeCommand ('en') carry quoted arguments.
        body = re.sub(r"\w+Command ?\([^)]*\)", "", m.group(1))
        items = re.findall(r"'((?:[^'\\]|\\.)*)'|\"((?:[^\"\\]|\\.)*)\"", body)
        text = " ".join((a or b).replace("\\'", "'").replace("\\\\", "\\") for a, b in items)
        text = " ".join(text.split())
        if text:
            speech.append(text)
    return speech


def start_nvda(nvda, run):
    config = run / "nvda-config"
    config.mkdir()
    (config / "nvda.ini").write_text(
        "[general]\n\tshowWelcomeDialogAtStartup = False\n\tlanguage = en\n"
        "[update]\n\tautoCheck = False\n\taskedAllowUsageStats = True\n\tallowUsageStats = False\n"
        "[speech]\n\tsynth = silence\n", encoding="utf-8")
    logfile = run / "nvda.log"
    p = subprocess.Popen([str(nvda), "-m", "--debug-logging", "-f", str(logfile), "-c", str(config)])
    PROCS.append(p)

    def ready():
        try:
            return "NVDA initialized" in logfile.read_text(encoding="utf-8", errors="replace")
        except OSError:
            return False
    if not wait_for(ready, 120, 1):
        return None
    return logfile


# ----------------------------------------------------------------- main ---

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--binary", type=Path, required=True)
    ap.add_argument("--nvda", type=Path)
    ap.add_argument("--output", type=Path, required=True)
    args = ap.parse_args()
    if sys.platform != "win32":
        ap.error("Windows only; Linux uses qa/accessibility/orca_acceptance.sh")
    import uiautomation as auto
    auto.SetGlobalSearchTimeout(5)
    run = args.output.resolve()
    run.mkdir(parents=True, exist_ok=True)
    for d in ("config", "shots"):
        (run / d).mkdir(exist_ok=True)
    (run / "config" / "settings.json").write_text(
        json.dumps({"menus": {"appearance": {"menu_mnemonics": True}},
                    "updates": {"check_automatically": False, "download_automatically": False}}))
    numlock_off()
    logfile = None
    if args.nvda and args.nvda.is_file():
        logfile = start_nvda(args.nvda, run)
        log("NVDA initialised" if logfile else "NVDA did not initialise; speech unverified")
    else:
        log("no NVDA executable; speech unverified")
    nvda = NvdaLog(logfile)
    speech_on = logfile is not None
    time.sleep(3)
    nvda.read_new()

    proj = run / "project"
    (proj / "pkg").mkdir(parents=True)
    (proj / "main.php").write_text(
        "<?php\nfunction greet(string $name): string\n{\n    return 'Hello ' . $name;\n}\n\necho greet('NVDA');\n", newline="\n")
    (proj / "util.php").write_text("<?php\nconst VALUE = 42;\n", newline="\n")
    (proj / "pkg" / "Helper.php").write_text("<?php\nnamespace Pkg;\n\nfinal class Helper {}\n", newline="\n")
    env = os.environ.copy()
    env.update(RUSTPHP_CONFIG_DIR=str(run / "config"), RUSTPHP_SYSTEM_DIR=str(run / "system"),
               RUSTPHP_LOG_DIR=str(run / "logs"), RUSTPHP_TRUST_ALL="1")
    for d in ("system", "logs"):
        (run / d).mkdir(exist_ok=True)
    ide = subprocess.Popen([str(args.binary.resolve()), str(proj), "--open-file", str(proj / "main.php")],
                           env=env, cwd=str(proj), stdout=open(run / "rustphp.out", "w"), stderr=subprocess.STDOUT)
    PROCS.append(ide)

    def window():
        for w in auto.GetRootControl().GetChildren():
            try:
                if w.ProcessId == ide.pid and w.ControlTypeName == "WindowControl":
                    return w
            except Exception:
                continue
        return None
    app = wait_for(window, 120, 0.5)
    if app is None:
        log("FAIL: the RustPHP window never appeared in the UIA tree")
        return finish(auto, run, None, [{"step": "RustPHP window in the UIA tree", "pass": False}], speech_on, args)
    log("window:", app.Name)
    try:
        app.SetActive()
        app.SetFocus()
    except Exception as e:
        log("activate:", e)
    wait_for(lambda: len(walk(app, limit=60)) > 40, 60, 1)
    time.sleep(3)

    steps = []

    class IdeExited(Exception):
        pass

    def focus():
        try:
            return describe(auto, auto.GetFocusedControl())
        except Exception as e:
            return {"error": repr(e)}

    def shot(label):
        try:
            from PIL import ImageGrab
            png = run / "shots" / f"{len(steps):03d}-{re.sub(r'[^A-Za-z0-9]+', '-', label)[:40]}.png"
            ImageGrab.grab().save(png)
        except Exception:
            pass

    def step(label, keys=(), text=None, settle=1.2, expect=(), expect_focus=None,
             quiet=False, timeout=12.0):
        """Sends keys, then polls NVDA's log and the UIA focus until the
        expectations hold (at least `settle`, at most `timeout` seconds)."""
        if ide.poll() is not None:
            raise IdeExited(label)
        for k in keys:
            if k.startswith("sleep:"):
                time.sleep(float(k[6:]))
            else:
                press(k)
                time.sleep(0.25)
        if text:
            type_text(text)
        start = time.time()
        speech = []
        while True:
            time.sleep(0.3)
            speech += nvda.read_new()
            f = focus()
            ok_speech = all(any(re.search(e, s, re.I) for s in speech) for e in expect)
            ok_focus = True
            if expect_focus:
                ok_focus = f is not None and all(
                    re.search(v, str(f.get(k, "")), re.I) for k, v in expect_focus.items())
            elapsed = time.time() - start
            if ((ok_speech or not speech_on) and ok_focus and elapsed >= settle) or elapsed >= timeout:
                break
        rec = {"step": label, "keys": list(keys), "text": text, "speech": speech, "focus": f,
               "expect": list(expect), "expect_focus": expect_focus,
               "speech_verified": speech_on,
               "pass": (ok_speech or not speech_on) and ok_focus}
        if not quiet:
            shot(label)
        steps.append(rec)
        if not quiet:
            log(("PASS" if rec["pass"] else "FAIL"), label, "| focus:",
                f and (f.get("role"), (f.get("name") or "")[:60], f.get("states")), "| speech:", speech[:8])
        return rec

    try:
        drive(step, steps)
        menus_and_text(auto, step, app, steps)
    except IdeExited as e:
        tail = (run / "rustphp.out").read_text(errors="replace")[-2000:]
        steps.append({"step": f"IDE exited before '{e}'", "pass": False, "log_tail": tail})
        log("FAIL: IDE exited:", tail)
        app = None
    return finish(auto, run, app, steps, speech_on, args)


def check(steps, label, ok, **info):
    steps.append({"step": label, "pass": bool(ok), **info})
    log("PASS" if ok else "FAIL", label, "" if ok else info)


def tab_until(step, pattern, label, limit=80, keys=("Tab",), field="name"):
    for i in range(limit):
        rec = step(f"{label}: Tab #{i + 1}", list(keys), settle=0.5, expect=[], quiet=True,
                   expect_focus={field: pattern}, timeout=1.5)
        rec["pass"] = True  # a stop on the way; the caller checks the target
        f = rec["focus"] or {}
        if re.search(pattern, str(f.get(field, "")), re.I):
            # NVDA speaks a moment after the focus event: collect it.
            late = step(f"{label}: speech after arrival", [], settle=2.5, expect=[], quiet=True, timeout=3.0)
            rec["speech"] = rec["speech"] + late["speech"]
            return rec
    return None


def drive(step, steps):
    step("startup: window and initial focus", settle=3, timeout=30,
         expect=[r"rustphp|main\.php|source editor"])
    step("focus editor", ["Escape"], expect=[],
         expect_focus={"role": r"Edit|Document", "name": r"source editor: main\.php"})
    # The editor is an edit control with the UIA Text pattern: NVDA reads the
    # line, character or word the caret moved to itself.
    step("caret: next line read", ["ctrl+Home", "Down"], expect=[r"function greet"])
    step("caret: previous line read", ["Up"], expect=[r"php"])
    step("caret: character moves", ["End", "Left"], expect=[r"^p$"])
    step("caret: word moves", ["Down", "Home", "ctrl+Right", "ctrl+Right"],
         expect=[r"^\s*(function|greet|string)\W{0,2}$"])
    step("caret: jump announces the position", ["ctrl+End"], expect=[r"line \d+, column \d+"])
    # NVDA's default typing echo is "only in edit controls".
    step("type into editor (typed characters echoed)", ["Return"], text="echo 1",
                 settle=3, expect=[r"^e$", r"^c$", r"^h$", r"^o$", r"^1$"])
    step("deleted character read (BackSpace)", ["BackSpace"], expect=[r"^1$"])
    step("retype", [], text="1", expect=[r"^1$"])
    step("line read after typing", ["Up", "Down"], expect=[r"echo 1"])
    step("Alt+1 focuses Project tree (selected row spoken)", ["alt+1"],
         expect=[r"main\.php"], expect_focus={"role": r"TreeItem", "name": r"main\.php"})
    step("tree: Down announces next row", ["Down"], expect=[r"util\.php"],
         expect_focus={"role": r"TreeItem", "name": r"util\.php"})
    step("tree: Up announces previous row", ["Up"], expect=[r"main\.php"],
         expect_focus={"role": r"TreeItem", "name": r"main\.php"})
    for _ in range(8):
        f = steps[-1]["focus"] or {}
        if re.search(r"util\.php", f.get("name", "")):
            break
        step("tree: seek util.php", ["Down"], expect=[r"\.php|pkg"])
    step("tree: Enter opens util.php in the editor", ["Return"],
         expect=[r"source editor: util\.php"],
         expect_focus={"name": r"source editor: util\.php"})
    step("tabs: Alt+Left previous tab", ["alt+Left"], expect=[r"source editor: main\.php"],
         expect_focus={"name": r"source editor: main\.php"})
    step("tabs: Alt+Right next tab", ["alt+Right"], expect=[r"source editor: util\.php"],
         expect_focus={"name": r"source editor: util\.php"})
    step("open Settings (Ctrl+Alt+S)", ["ctrl+alt+s"], expect=[r"settings", r"search settings"],
         expect_focus={"role": r"Edit"})
    step("filter pages: Accessibility", [], text="Accessibility", settle=2.5, expect=[])
    page = tab_until(step, r"^accessibility", "seek Accessibility page", 20)
    steps.append({"step": "Tab reaches the Accessibility page entry",
                  "pass": page is not None, "speech": page and page["speech"]})
    if page:
        step("select Accessibility page (Space)", ["space"], expect=[r"pressed|selected|checked"])
    reached = tab_until(step, r"test notification announcement",
                        "seek test-notification button", 80)
    steps.append({"step": "Tab reaches 'Test notification announcement'",
                  "pass": reached is not None, "speech": reached and reached["speech"]})
    log("PASS" if reached else "FAIL", "Tab reaches 'Test notification announcement'")
    if reached:
        step("activate test notification (Space)", ["space"],
             expect=[r"information: accessibility notification test"])
    start = len(steps)
    search = tab_until(step, r"Edit", "Shift+Tab back to search", 120,
                       keys=("shift+Tab",), field="role")
    left = [s["focus"]["name"] for s in steps[start:]
            if re.search(r"source editor", (s.get("focus") or {}).get("name", ""), re.I)]
    steps.append({"step": "Shift+Tab stays in Settings and reaches its search field",
                  "pass": search is not None and not left,
                  "speech": search and search["speech"], "left_dialog_for": left})
    if search:
        step("filter pages: Appearance", ["ctrl+a"], text="Appearance", settle=2.5, expect=[])
        page = tab_until(step, r"^appearance", "seek Appearance page", 20)
        if page:
            step("select Appearance page (Space)", ["space"], expect=[],
                 expect_focus={"name": r"^appearance"})
        combo = tab_until(step, r"^language", "seek Language combo box", 40)
        spoken = " ".join(combo["speech"]) if combo else ""
        speech_ok = not (combo or {}).get("speech_verified") or re.search(r"language.*combo box", spoken, re.I)
        named = combo is not None and (combo["focus"] or {}).get("role") == "ComboBoxControl" and speech_ok
        steps.append({"step": "Appearance combo box announced with its name ('Language')",
                      "pass": bool(named), "speech": combo and combo["speech"],
                      "focus": combo and combo["focus"]})
        log("PASS" if named else "FAIL", "Appearance combo box announced with its name")
        value = str(((combo or {}).get("focus") or {}).get("value", ""))
        speech_ok = not (combo or {}).get("speech_verified") or re.search(r"language.*combo box.*english", spoken, re.I)
        valued = combo is not None and re.search(r"english", value, re.I) is not None and speech_ok
        steps.append({"step": "Appearance combo box announced with its current value",
                      "pass": bool(valued), "speech": combo and combo["speech"], "uia_value": value})
        log("PASS" if valued else "FAIL", "Appearance combo box announced with its value")
    step("close Settings (Escape)", ["Escape"], expect=[r"source editor"],
         expect_focus={"name": r"source editor"})
    step("open Go to Line (Ctrl+G)", ["ctrl+g"], expect=[],
         expect_focus={"role": r"Edit"})
    start = len(steps)
    for i in range(6):
        step(f"Go to Line: Tab #{i + 1}", ["Tab"], settle=0.5, expect=[], quiet=True, timeout=1.5)
    for i in range(6):
        step(f"Go to Line: Shift+Tab #{i + 1}", ["shift+Tab"], settle=0.5, expect=[], quiet=True, timeout=1.5)
    left = [s["step"] for s in steps[start:]
            if re.search(r"source editor", (s.get("focus") or {}).get("name", ""), re.I)]
    steps.append({"step": "Tab / Shift+Tab stay inside the modal Go to Line dialog",
                  "pass": not left, "left_dialog_at": left})
    log("FAIL" if left else "PASS", "Tab / Shift+Tab stay inside Go to Line")
    step("close Go to Line (Escape)", ["Escape"], expect=[r"source editor"],
         expect_focus={"name": r"source editor"})


def menus_and_text(auto, step, app, steps):
    def states(ctrl):
        return states_of(auto, ctrl) if ctrl is not None else []
    step("focus editor before menus", ["Escape"], expect=[],
         expect_focus={"name": r"source editor"})
    # The window's own system menu bar (title bar) comes first: take the
    # menu bar that holds File.
    bar = None
    for _, c in walk(app):
        try:
            if c.ControlTypeName == "MenuBarControl" and find_role(c, r"^MenuItemControl$", r"^File$"):
                bar = c
                break
        except Exception:
            continue
    items = []
    if bar:
        for _, c in walk(bar)[1:16]:
            items.append((c.ControlTypeName, c.Name))
    names = [n for r, n in items if r == "MenuItemControl"]
    check(steps, "main menu is a UIA menu bar of menu items",
          bar is not None and "File" in names and "Help" in names, items=items)
    file = find_role(bar, r"^MenuItemControl$", r"^File$") if bar else None
    edit = find_role(bar, r"^MenuItemControl$", r"^Edit$") if bar else None
    before = states(file)
    check(steps, "closed File menu item is expandable, not expanded",
          "expandable" in before and "expanded" not in before, states=before)
    f10 = step("F10 opens File with focus on its first entry", ["F10"], settle=2,
               expect=[r"file|new project"], expect_focus={"role": r"MenuItem"}, timeout=8)
    after = states(file)
    check(steps, "open File menu item reports Expanded (UIA ExpandCollapse)",
          "expanded" in after, states=after, speech=f10["speech"])
    menu = find_role(app, r"^MenuControl$", r"^File$")
    entries = []
    if menu:
        for _, c in walk(menu)[1:60]:
            try:
                entries.append((c.ControlTypeName, c.Name, c.AcceleratorKey))
            except Exception:
                continue
    save = [e for e in entries if e[1] == "Save"]
    check(steps, "menu items expose keyboard shortcuts as UIA accelerator keys",
          any(re.search(r"ctrl\+s", e[2] or "", re.I) for e in save),
          save=save, sample=[e for e in entries if e[2]][:6])
    first = ((f10["focus"] or {}).get("name") or "")
    down = step("Down moves to the next File entry", ["Down"], settle=1.0, expect=[],
                expect_focus={"role": r"MenuItem"}, timeout=5)
    check(steps, "Down moved the focus within the File menu",
          (down["focus"] or {}).get("name") not in ("", first),
          first=first, now=down["focus"], speech=down["speech"])
    step("Up moves back", ["Up"], settle=1.0, expect=[],
         expect_focus={"name": "^" + re.escape(first) + "$"} if first else None, timeout=5)
    heard = []
    for i in range(60):
        if re.match(r"^Save$", (steps[-1].get("focus") or {}).get("name", "")):
            break
        r = step(f"seek Save #{i + 1}", ["Down"], settle=0.5, expect=[], quiet=True, timeout=1.5)
        heard += r["speech"]
    on_save = re.match(r"^Save$", (steps[-1].get("focus") or {}).get("name", "")) is not None
    late = step("speech after reaching Save", [], settle=2.5, expect=[], quiet=True, timeout=4)
    spoken = (heard + late["speech"])[-6:]
    verified = late.get("speech_verified", False)
    check(steps, "NVDA speaks Save with its shortcut",
          on_save and (not verified or any(re.search(r"save", s, re.I) and re.search(r"ctrl|control", s, re.I)
                                           for s in spoken)), spoken=spoken, speech_verified=verified)
    right = step("Right on an item moves to the Edit menu", ["Right"], settle=2.5,
                 expect=[], expect_focus={"role": r"MenuItem"}, timeout=6)
    check(steps, "Right opened Edit (expanded) and closed File",
          edit is not None and "expanded" in states(edit) and "expanded" not in states(file),
          edit=states(edit), file=states(file), focus=right["focus"], speech=right["speech"])
    left = step("Left moves back to the File menu", ["Left"], settle=2.5, expect=[],
                expect_focus={"role": r"MenuItem"}, timeout=6)
    check(steps, "Left reopened File", "expanded" in states(file),
          focus=left["focus"], speech=left["speech"])
    sub = None
    for i in range(60):
        f = steps[-1].get("focus") or {}
        if "expandable" in f.get("states", []) and f.get("name") not in ("File", "Edit"):
            sub = f.get("name")
            break
        step(f"seek a submenu #{i + 1}", ["Down"], settle=0.5, expect=[], quiet=True, timeout=1.5)
    if sub:
        opener = step("speech on the submenu opener", [], settle=2.5, expect=[], quiet=True, timeout=3)
        check(steps, "NVDA announces the submenu opener as collapsed",
              not opener.get("speech_verified") or any(re.search(r"collapsed|submenu", s, re.I) for s in opener["speech"] + steps[-2].get("speech", [])),
              speech=opener["speech"], speech_verified=opener.get("speech_verified"))
        into = step("Right opens the submenu", ["Right"], settle=1.5, expect=[],
                    expect_focus={"role": r"MenuItem"}, timeout=6)
        inner = find_role(app, r"^MenuControl$", "^" + re.escape(sub) + "$")
        check(steps, f"Right entered submenu '{sub}'",
              inner is not None and (into["focus"] or {}).get("name") != sub,
              focus=into["focus"], speech=into["speech"])
        back = step("Left closes the submenu", ["Left"], settle=1.5, expect=[],
                    expect_focus={"name": "^" + re.escape(sub) + "$"}, timeout=6)
        check(steps, "Left returned to the submenu opener", back["pass"],
              focus=back["focus"], speech=back["speech"])
        step("Right re-enters the submenu", ["Right"], settle=1.5, expect=[], timeout=4)
        esc_sub = step("Escape closes only the submenu", ["Escape"], settle=1.5, expect=[],
                       expect_focus={"name": "^" + re.escape(sub) + "$"}, timeout=6)
        check(steps, "Escape in a submenu returns to its opener with File still open",
              esc_sub["pass"] and "expanded" in states(file), focus=esc_sub["focus"])
    else:
        check(steps, "File menu has a submenu to test", False)
    esc = step("Escape closes File and focuses its opener", ["Escape"], settle=1.5,
               expect=[], expect_focus={"role": r"MenuItem", "name": r"^File$"}, timeout=6)
    check(steps, "Escape closed File (not expanded) with the focus on File",
          esc["pass"] and "expanded" not in states(file), focus=esc["focus"], speech=esc["speech"])
    back = step("second Escape returns to the editor (focus before the menu)", ["Escape"],
                expect=[], expect_focus={"name": r"source editor"}, timeout=5)
    if not back["pass"]:
        step("refocus the editor (Alt+1, Escape)", ["alt+1", "sleep:0.8", "Escape"],
             expect=[], expect_focus={"name": r"source editor"}, timeout=6)
    altf = step("Alt+F opens File with focus inside", ["alt+f"], settle=2, expect=[],
                expect_focus={"role": r"MenuItem"}, timeout=8)
    check(steps, "Alt+F opened File with the focus on an entry",
          altf["pass"] and "expanded" in states(file) and
          (altf["focus"] or {}).get("name") != "File", focus=altf["focus"], speech=altf["speech"])
    step("close File again (Escape)", ["Escape"], expect=[], timeout=4)
    step("refocus the editor (Alt+1, Escape)", ["alt+1", "sleep:0.8", "Escape"],
         expect=[], expect_focus={"name": r"source editor"}, timeout=6)
    # Editor document text through the UIA Text pattern (what NVDA's review
    # cursor and say-all read).
    doc = find_role(app, r"Document|Edit", r"^Source editor: ")
    info = {"doc": doc and doc.Name, "role": doc and doc.ControlTypeName}
    lines, words, full = [], [], ""
    if doc is not None:
        try:
            pattern = doc.GetPattern(auto.PatternId.TextPattern)
            whole = pattern.DocumentRange
            full = whole.GetText(-1)
            for unit, out in ((auto.TextUnit.Line, lines), (auto.TextUnit.Word, words)):
                cursor = whole.Clone()
                cursor.MoveEndpointByRange(auto.TextPatternRangeEndpoint.End, cursor, auto.TextPatternRangeEndpoint.Start)
                for _ in range(24):
                    cursor.ExpandToEnclosingUnit(unit)
                    piece = cursor.GetText(-1)
                    out.append(piece if unit == auto.TextUnit.Line else piece.strip())
                    if cursor.Move(unit, 1) != 1:
                        break
            words[:] = [w for w in words if w]
        except Exception as e:
            info["error"] = repr(e)
    info.update(text=full[:300], lines=lines[:12], words=words[:16])
    check(steps, "editor text control exposes PHP text by line and word over the UIA Text pattern",
          "<?php" in full and any("const VALUE = 42;" in l for l in lines)
          and "const" in words and "VALUE" in words and "=" in words, **info)
    # NVDA review cursor (desktop layout, NumLock off): numpad 8 reads the
    # current line, numpad 9 the next, numpad 7 the previous. The editor is
    # the focused edit control, so the review cursor is already in its text.
    fr = [step(f"NVDA review {k}", [k], settle=2.0, expect=[], timeout=4, quiet=True)
          for k in ("KP_Up", "KP_Prior", "KP_Prior", "KP_Home", "KP_Home", "KP_Home")]
    spoken = [s for r in fr for s in r["speech"]]
    verified = fr[-1].get("speech_verified", False)
    check(steps, "NVDA review cursor reads the source lines",
          not verified or (any(re.search(r"const\s+VALUE\s*=\s*42", s) for s in spoken)
                           and any(re.search(r"<\?php|less.*php", s, re.I) for s in spoken)),
          speech=spoken[:16], speech_verified=verified)
    step("back to the editor (Escape)", ["Escape"], expect=[],
         expect_focus={"name": r"source editor"}, timeout=5)


INTERACTIVE = ("ButtonControl", "CheckBoxControl", "RadioButtonControl", "TabItemControl",
               "TreeItemControl", "MenuItemControl", "ComboBoxControl", "SliderControl", "SplitButtonControl")


def finish(auto, run, app, steps, speech_on, args):
    nodes = walk(app) if app is not None else []
    roles, unnamed, lines = {}, [], []
    for depth, c in nodes:
        try:
            r, n = c.ControlTypeName, c.Name or ""
        except Exception:
            continue
        roles[r] = roles.get(r, 0) + 1
        lines.append("  " * depth + f"[{r}] {n!r}")
        if r in INTERACTIVE and not n.strip():
            try:
                parent = c.GetParentControl()
                unnamed.append({"role": r, "parent": parent.Name if parent else ""})
            except Exception:
                unnamed.append({"role": r})
    (run / "uia-tree.txt").write_text("\n".join(lines), encoding="utf-8")
    version = None
    all_speech = []
    if speech_on:
        text = (run / "nvda.log").read_text(encoding="utf-8", errors="replace")
        m = re.search(r"NVDA version (\S+)", text)
        version = m.group(1) if m else None
        all_speech = parse_speech(text)
        (run / "speech.txt").write_text("\n".join(all_speech), encoding="utf-8")
    fails = [s["step"] for s in steps if not s.get("pass")]
    report = {"nvda_version": version, "speech_verified": speech_on,
              "speech_source": "NVDA log 'Speaking [...]' records (speech sequences sent to the synthesizer; silence synthesizer, no audio device)",
              "utterances": len(all_speech), "nodes": len(nodes), "roles": roles,
              "unnamed_interactive": unnamed, "failed": fails, "steps": steps}
    (run / "report.json").write_text(json.dumps(report, indent=2, default=str), encoding="utf-8")
    named = [s for s in steps if "Tab #" not in s["step"] and not s["step"].startswith(("seek ", "NVDA review KP"))]
    md = ["## NVDA acceptance", "",
          f"NVDA {version or 'not running'} · speech verified: {speech_on} · {len(all_speech)} utterances · "
          f"UIA nodes {len(nodes)} · unnamed interactive {len(unnamed)} · "
          f"{sum(1 for s in named if s.get('pass'))}/{len(named)} steps pass", "",
          "| Step | Result | Focus | Speech |", "|---|---|---|---|"]
    for s in named:
        f = s.get("focus") or {}
        focus_text = f"{f.get('role', '')} {str(f.get('name', ''))[:50]!r}" if isinstance(f, dict) and f else ""
        speech = "; ".join((s.get("speech") or s.get("spoken") or [])[:4])[:160].replace("|", "/")
        md.append(f"| {s['step']} | {'PASS' if s.get('pass') else 'FAIL'} | {focus_text} | {speech} |")
    (run / "summary.md").write_text("\n".join(md) + "\n", encoding="utf-8")
    log(f"nodes={len(nodes)} roles={roles}")
    log(f"unnamed interactive nodes: {len(unnamed)}")
    if fails:
        log("FAILED steps:", fails)
    return 1 if fails or unnamed or not speech_on else 0


def stop_all(nvda):
    for p in reversed(PROCS):
        if p.poll() is None:
            try:
                subprocess.run(["taskkill", "/PID", str(p.pid), "/T", "/F"], capture_output=True)
            except OSError:
                pass
    if nvda and nvda.is_file():
        try:
            subprocess.run([str(nvda), "-q"], timeout=30, capture_output=True)
        except (OSError, subprocess.TimeoutExpired):
            pass
    subprocess.run(["taskkill", "/IM", "nvda.exe", "/T", "/F"], capture_output=True)


if __name__ == "__main__":
    code = 2
    try:
        code = main()
    finally:
        nvda_arg = None
        for i, a in enumerate(sys.argv):
            if a == "--nvda" and i + 1 < len(sys.argv):
                nvda_arg = Path(sys.argv[i + 1])
        if sys.platform == "win32":
            stop_all(nvda_arg)
    sys.exit(code)
