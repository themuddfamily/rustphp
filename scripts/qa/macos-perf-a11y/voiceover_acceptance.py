#!/usr/bin/env python3
"""VoiceOver + macOS accessibility-tree acceptance for RustPHP's AccessKit tree.

The macOS counterpart of qa/accessibility/orca_acceptance.py, for a disposable
macOS CI runner (it opens a visible window and starts VoiceOver):

1. starts RustPHP on the same PHP fixture project;
2. dumps the IDE's accessibility tree through the AX API (AXUIElement; the
   path VoiceOver itself uses) and checks roles and names;
3. starts VoiceOver (AppleScript control must have been enabled beforehand, see
   the workflow) and drives the IDE with real key events (System Events);
4. after each step records what VoiceOver spoke (`content of last phrase`,
   polled) and which element holds the AX focus.

Writes report.json, ax-tree.txt, voiceover-phrases.jsonl and screenshots into
--output; exits non-zero when a required announcement or property is missing.
When VoiceOver cannot be scripted the tree checks still run and the report says
that spoken output was not verified.
"""
import argparse
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import threading
import time

from ApplicationServices import (  # pyobjc-framework-ApplicationServices
    AXIsProcessTrusted,
    AXUIElementCopyAttributeValue,
    AXUIElementCreateApplication,
)

KEY_CODES = {
    "escape": 53, "return": 36, "tab": 48, "space": 49, "down": 125, "up": 126, "left": 123, "right": 124,
    "home": 115, "end": 119, "f10": 109, "f6": 97, "delete": 51,
    "a": 0, "s": 1, "d": 2, "f": 3, "g": 5, "l": 37, "1": 18, "comma": 43,
}
MODIFIERS = {"cmd": "command down", "opt": "option down", "alt": "option down", "shift": "shift down", "ctrl": "control down"}
INTERACTIVE = {"AXButton", "AXCheckBox", "AXRadioButton", "AXTextField", "AXTextArea", "AXComboBox", "AXPopUpButton",
               "AXMenuItem", "AXMenuButton", "AXMenuBarItem", "AXSlider", "AXLink", "AXDisclosureTriangle", "AXIncrementor"}
STARTER = "/System/Library/CoreServices/VoiceOver.app/Contents/MacOS/VoiceOverStarter"


def log(*a):
    print("[voiceover-acceptance]", *a, flush=True)


def osa(script, timeout=20):
    try:
        done = subprocess.run(["osascript", "-e", script], capture_output=True, text=True, timeout=timeout)
        return done.returncode, done.stdout.strip(), done.stderr.strip()
    except subprocess.TimeoutExpired:
        return 124, "", "timeout"


def wait_for(pred, timeout, step=0.5):
    end = time.time() + timeout
    while time.time() < end:
        value = pred()
        if value:
            return value
        time.sleep(step)
    return None


# ---- AX tree ---------------------------------------------------------------

def ax(element, name):
    try:
        error, value = AXUIElementCopyAttributeValue(element, name, None)
    except Exception:  # noqa: BLE001 - a dead element must not end the walk
        return None
    return value if error == 0 else None


def text(value, limit=160):
    if value is None:
        return ""
    if isinstance(value, (str, int, float, bool)):
        return str(value)[:limit]
    try:
        return str(value)[:limit] if isinstance(value, str) else ""
    except Exception:  # noqa: BLE001
        return ""


def describe(element):
    if element is None:
        return None
    return {"role": text(ax(element, "AXRole")), "subrole": text(ax(element, "AXSubrole")),
            "roledesc": text(ax(element, "AXRoleDescription")), "title": text(ax(element, "AXTitle")),
            "description": text(ax(element, "AXDescription")), "value": text(ax(element, "AXValue")),
            "help": text(ax(element, "AXHelp")), "selected": text(ax(element, "AXSelected")),
            "expanded": text(ax(element, "AXExpanded")), "placeholder": text(ax(element, "AXPlaceholderValue"))}


def label_of(node):
    return (node["title"] or node["description"] or node.get("placeholder")
            or (node["value"] if node["role"] in ("AXTextField", "AXTextArea", "AXStaticText", "AXComboBox") else ""))


SYSTEM_SUBROLES = {"AXCloseButton", "AXFullScreenButton", "AXMinimizeButton", "AXZoomButton"}


def walk(element, depth=0, out=None, limit=6000, system=False):
    """Depth-first dump. `system` marks AppKit's own elements (the native
    menu bar and the title-bar buttons), which are not RustPHP's to name."""
    out = [] if out is None else out
    if element is None or len(out) >= limit or depth > 60:
        return out
    node = describe(element)
    node["depth"] = depth
    system = system or (depth == 1 and node["role"] == "AXMenuBar") or node["subrole"] in SYSTEM_SUBROLES
    node["system"] = system
    out.append(node)
    for child in ax(element, "AXChildren") or []:
        walk(child, depth + 1, out, limit, system)
    return out


def focused(app):
    element = ax(app, "AXFocusedUIElement")
    node = describe(element)
    if node is not None:
        # Names of the enclosing elements (dialog, menu, group), nearest first.
        parents = []
        for _ in range(5):
            element = ax(element, "AXParent")
            if element is None:
                break
            name = text(ax(element, "AXTitle")) or text(ax(element, "AXDescription"))
            parents.append(f"{text(ax(element, 'AXRole'))}:{name}")
        node["parents"] = " < ".join(parents)
    return node


def focus_text(node):
    return " | ".join(v for v in (node or {}).values() if isinstance(v, str) and v)


# ---- VoiceOver ---------------------------------------------------------------

class VoiceOver:
    """Polls `content of last phrase`; every change is one spoken phrase."""

    def __init__(self, path):
        self.path = path
        self.phrases = []
        self.lock = threading.Lock()
        self.running = False
        self.error = None
        self.last = None

    def start(self):
        subprocess.Popen([STARTER], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if not wait_for(lambda: osa('tell application "System Events" to (name of processes) contains "VoiceOver"')[1] == "true", 40):
            self.error = "VoiceOver process never appeared"
            return False
        def scripted():
            code, out, err = osa('tell application "VoiceOver" to return content of last phrase')
            self.error = None if code == 0 else err
            return code == 0
        if not wait_for(scripted, 40, 1):
            return False
        self.running = True
        threading.Thread(target=self.poll, daemon=True).start()
        threading.Thread(target=self.stream, daemon=True).start()
        return True

    def record(self, phrase, sink):
        if not phrase:
            return
        with self.lock:
            row = {"t": time.time(), "phrase": phrase}
            self.phrases.append(row)
            sink.write(json.dumps(row) + "\n")
            sink.flush()

    def stream(self):
        """One long-lived AppleScript polls every 30 ms (a new osascript per
        query takes ~150 ms and misses phrases that are replaced quickly)."""
        script = ('set lastPhrase to ""\nrepeat\ntry\ntell application "VoiceOver" to set p to content of last phrase\n'
                  'if p is not lastPhrase then\nset lastPhrase to p\nlog p\nend if\nend try\ndelay 0.03\nend repeat')
        self.streamer = subprocess.Popen(["osascript", "-e", script], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        with self.path.open("a") as sink:
            for line in self.streamer.stderr:
                if not self.running:
                    break
                self.record(line.rstrip("\n"), sink)

    def poll(self):
        with self.path.open("a") as sink:
            while self.running:
                code, out, _ = osa('tell application "VoiceOver" to return content of last phrase', 10)
                # Fallback reader: only while the long-lived script is not running.
                streamer = getattr(self, "streamer", None)
                if code == 0 and out and out != self.last:
                    self.last = out
                    if streamer is None or streamer.poll() is not None:
                        self.record(out, sink)
                time.sleep(0.5)

    def since(self, index):
        with self.lock:
            return [p["phrase"] for p in self.phrases[index:]]

    def count(self):
        with self.lock:
            return len(self.phrases)

    def stop(self):
        self.running = False
        streamer = getattr(self, "streamer", None)
        if streamer is not None and streamer.poll() is None:
            streamer.kill()
        osa('tell application "VoiceOver" to quit', 10)
        subprocess.run(["pkill", "-x", "VoiceOver"], capture_output=True)


ALLOW_PROMPT = """
tell application "System Events"
    set clicked to 0
    repeat with host in {"UserNotificationCenter", "CoreServicesUIAgent"}
        if exists process host then
            tell process host
                repeat with w in windows
                    if exists button "Allow" of w then
                        click button "Allow" of w
                        set clicked to clicked + 1
                    else if exists button "OK" of w then
                        click button "OK" of w
                        set clicked to clicked + 1
                    end if
                end repeat
            end tell
        end if
    end repeat
    return clicked
end tell
"""


def allow_prompts(stop, clicks):
    """Automation-consent prompts ("… wants access to control VoiceOver") take
    the keyboard focus on a fresh runner: answer them."""
    while not stop.is_set():
        code, out, _ = osa(ALLOW_PROMPT, 15)
        if code == 0 and out.isdigit() and int(out):
            clicks.append({"t": time.time(), "clicked": int(out)})
            log("answered a consent prompt")
        stop.wait(1.5)


def require_ide_focus(app):
    # Dictation setup can take focus mid-probe. Never continue the sequence
    # into a system dialog or interpret its speech as editor output.
    if not ax(app, "AXFrontmost"):
        raise RuntimeError("RustPHP lost foreground focus before keyboard input")


def send_key(app, combo):
    """`cmd+opt+s`, `down`, … as a real key event through System Events."""
    require_ide_focus(app)
    parts = combo.lower().split("+")
    key, mods = parts[-1], [MODIFIERS[m] for m in parts[:-1]]
    using = f" using {{{', '.join(mods)}}}" if mods else ""
    return osa(f'tell application "System Events" to key code {KEY_CODES[key]}{using}')


def send_text(app, value):
    for char in value:
        require_ide_focus(app)
        osa(f'tell application "System Events" to keystroke "{char}"')
        time.sleep(0.06)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--no-voiceover", action="store_true", help="accessibility tree and keyboard focus only")
    parser.add_argument("--native-editor-text-control", action="store_true",
                        help="opt in to the native editor and require VoiceOver typed echo/caret probes")
    args = parser.parse_args()
    if args.native_editor_text_control and args.no_voiceover:
        parser.error("--native-editor-text-control requires scripted VoiceOver")
    run = args.output.resolve()
    run.mkdir(parents=True, exist_ok=True)
    (run / "config").mkdir()
    (run / "shots").mkdir()
    # Option+letter opens the main menus (mnemonics are off by default).
    (run / "config" / "settings.json").write_text(json.dumps({"menus": {"appearance": {"menu_mnemonics": True}}}))
    proj = run / "project"
    (proj / "pkg").mkdir(parents=True)
    (proj / "main.php").write_text(
        "<?php\nfunction greet(string $name): string\n{\n    return 'Hello ' . $name;\n}\n\necho greet('VoiceOver');\n")
    (proj / "util.php").write_text("<?php\nconst VALUE = 42;\n")
    (proj / "pkg" / "Helper.php").write_text("<?php\nnamespace Pkg;\n\nfinal class Helper {}\n")
    env = os.environ.copy()
    env.update(RUSTPHP_CONFIG_DIR=str(run / "config"), RUSTPHP_SYSTEM_DIR=str(run / "system"), RUSTPHP_LOG_DIR=str(run / "logs"),
               RUSTPHP_TRUST_ALL="1")
    # Make the default acceptance deterministic even if the parent opted in.
    env["RUSTPHP_MACOS_NATIVE_EDITOR_TEXT"] = "1" if args.native_editor_text_control else "0"
    report = {"native_editor_text_control": args.native_editor_text_control, "schema": 1, "ax_trusted": bool(AXIsProcessTrusted()), "os": subprocess.run(["sw_vers", "-productVersion"], capture_output=True, text=True).stdout.strip(),
              "steps": [], "checks": []}
    log("AX trusted:", report["ax_trusted"])
    ide = subprocess.Popen([str(args.binary.resolve()), str(proj), "--open-file", str(proj / "main.php")], env=env, cwd=str(proj),
                           stdout=open(run / "rustphp.log", "w"), stderr=subprocess.STDOUT, start_new_session=True)
    app = AXUIElementCreateApplication(ide.pid)
    vo = VoiceOver(run / "voiceover-phrases.jsonl")
    steps = report["steps"]
    stop_prompts = threading.Event()
    report["consent_prompts"] = []
    threading.Thread(target=allow_prompts, args=(stop_prompts, report["consent_prompts"]), daemon=True).start()

    def check(label, ok, **info):
        report["checks"].append({"check": label, "pass": bool(ok), **info})
        log("PASS" if ok else "FAIL", label, info if not ok else "")

    def activate():
        return osa(f'tell application "System Events" to set frontmost of (first process whose unix id is {ide.pid}) to true')

    def shot(label):
        png = run / "shots" / f"{len(steps):03d}-{re.sub(r'[^A-Za-z0-9]+', '-', label)[:40]}.png"
        subprocess.run(["screencapture", "-x", str(png)], capture_output=True)

    def step(label, keys=(), text=None, settle=1.5, expect=(), expect_focus=(), timeout=10.0, speech_required=True):
        """Sends keys, then polls speech and AX focus until the expectations
        hold (at least `settle`, at most `timeout` seconds).

        `expect` are spoken-output patterns (skipped, and reported as not
        verified, when VoiceOver is not scripted); `expect_focus` are patterns
        over the AX-focused element's role/title/description/value.
        """
        if ide.poll() is not None:
            raise RuntimeError(f"IDE exited before '{label}'")
        mark = vo.count()
        for key in keys:
            if key.startswith("sleep:"):
                time.sleep(float(key[6:]))
            else:
                code, _, err = send_key(app, key)
                if code != 0:
                    log("key failed", key, err)
                time.sleep(0.3)
        if text:
            send_text(app, text)
        start = time.time()
        while True:
            time.sleep(0.4)
            speech = vo.since(mark)
            focus = focused(app)
            ok_speech = all(any(re.search(e, s, re.I) for s in speech) for e in expect) if vo.running else None
            ok_focus = all(re.search(e, focus_text(focus), re.I) for e in expect_focus)
            elapsed = time.time() - start
            if ((ok_speech is not False) and ok_focus and elapsed >= settle) or elapsed >= timeout:
                break
        shot(label)
        passed = ok_focus and (ok_speech is not False or not speech_required)
        rec = {"step": label, "keys": list(keys), "text": text, "speech": speech, "focus": focus, "expect": list(expect),
               "expect_focus": list(expect_focus), "speech_verified": ok_speech, "focus_verified": ok_focus, "pass": bool(passed)}
        steps.append(rec)
        log("PASS" if passed else "FAIL", label, "| focus:", focus_text(focus)[:100], "| speech:", speech[:6])
        return rec

    try:
        # -- accessibility tree (activates AccessKit's macOS adapter lazily) --
        wait_for(lambda: ax(app, "AXWindows"), 90, 1)
        code, _, err = activate()
        log("activate:", code, err)
        def content():
            nodes = walk(app)
            return nodes if any(re.search(r"source editor", label_of(n), re.I) for n in nodes) else None
        tree = wait_for(content, 90, 2) or walk(app)
        time.sleep(3)
        tree = walk(app)
        (run / "ax-tree.txt").write_text("\n".join(
            f"{'  ' * n['depth']}{n['role']}{'/' + n['subrole'] if n['subrole'] else ''} title={n['title']!r} desc={n['description']!r} value={n['value'][:60]!r}"
            + (f" placeholder={n['placeholder']!r}" if n['placeholder'] else "") + (" [system]" if n['system'] else "")
            for n in tree) + "\n")
        roles = {}
        for node in tree:
            roles[node["role"]] = roles.get(node["role"], 0) + 1
        unnamed = [n for n in tree if n["role"] in INTERACTIVE and not n["system"] and not label_of(n)]
        report["tree"] = {"nodes": len(tree), "app_nodes": sum(1 for n in tree if not n["system"]), "roles": roles,
                          "unnamed_interactive": unnamed[:40]}
        names = [label_of(n) for n in tree]
        check("accessibility tree is exposed through the AX API", report["tree"]["app_nodes"] > 40, nodes=len(tree), roles=roles)
        check("no unnamed interactive nodes", not unnamed, unnamed=unnamed[:10])
        for wanted in ("File", "Edit", "View", "Help"):
            check(f"main menu {wanted} is named", any(n == wanted for n in names))
        check("toolbar Run/Debug/Settings are named", all(any(re.search(p, n, re.I) for n in names) for p in (r"^run", r"^debug", r"settings")))
        check("project tree rows are exposed", any(re.search(r"main\.php", n) for n in names) and any(re.search(r"util\.php", n) for n in names))
        check("editor is exposed", any(re.search(r"source editor: main\.php", n, re.I) for n in names))
        shot("startup")

        # -- VoiceOver ---------------------------------------------------------
        if not args.no_voiceover:
            started = vo.start()
            report["voiceover"] = {"scripted": bool(started), "error": vo.error}
            log("VoiceOver scripted:", started, vo.error or "")
            if started:
                # The first scripted queries raise the consent prompt (answered
                # by allow_prompts); give it time before the keyboard is used.
                time.sleep(10)
                activate()
                time.sleep(3)
        else:
            report["voiceover"] = {"scripted": False, "error": "not requested"}

        step("startup: window announced", settle=3, expect=[r"rustphp"], speech_required=False)
        step("focus editor", ["escape"], expect=[], expect_focus=[r"source editor: main\.php"])
        if args.native_editor_text_control:
            from ApplicationServices import AXValueGetValue, kAXValueCFRangeType
            check("native probes have scripted VoiceOver", vo.running)
            native = focused(app)
            check("native editor is an AXTextArea", native and native["role"] == "AXTextArea", focus=native)
            # VoiceOver must interact with the text area; focusing it alone on
            # hosted runners did not enable native character/caret speech.
            step("VoiceOver interacts with native editor", ["ctrl+opt+shift+down"],
                 expect=[r"text|edit"], expect_focus=[r"source editor"])
            step("native caret: next line read", ["cmd+home", "down"], expect=[r"function greet"])

            def selected_range():
                value = ax(ax(app, "AXFocusedUIElement"), "AXSelectedTextRange")
                if value is None:
                    return None
                try:
                    ok, span = AXValueGetValue(value, kAXValueCFRangeType, None)
                    return [int(span.location), int(span.length)] if ok else None
                except Exception:
                    return None

            before = selected_range()
            step("native caret: Right reads a character", ["right"], expect=[r"\b[fu]\b"])
            after = selected_range()
            check("native AX caret advances one character", before is not None and after is not None
                  and before[1] == after[1] == 0 and after[0] == before[0] + 1,
                  before=before, after=after)
            step("native caret: Left reads a character", ["left"], expect=[r"\b[fu]\b"])
            restored = selected_range()
            check("native AX caret returns to its original offset", before is not None and restored == before,
                  before=before, restored=restored)
            step("native typing: prepare empty line", ["cmd+end", "return"], expect=[])
            before = selected_range()
            step("native typing: VoiceOver echoes z", text="z", expect=[r"\b(z|zed|zee)\b"])
            after = selected_range()
            check("native typed echo updates the AX caret", before is not None and after is not None
                  and before[1] == after[1] == 0 and after[0] == before[0] + 1,
                  before=before, after=after)
            step("native typing: remove probe", ["delete"], expect=[])
            step("VoiceOver stops interacting with native editor", ["ctrl+opt+shift+up"], expect=[])
        else:
            step("caret: next line read", ["cmd+home", "down"], expect=[r"line 2.*function greet"])
            step("caret: previous line read", ["up"], expect=[r"line 1.*php"])
            step("caret: character moves", ["end", "left"], expect=[r"column 5"])
            step("type into editor", ["cmd+end", "return"], text="echo 1", settle=3, expect=[r"line context: e"])
            # The pause lets VoiceOver finish the line above: the phrase log only
            # records changes, and the typed line was the last phrase already.
            step("line read after typing", ["up", "sleep:1.5", "down"], expect=[r"line 8", r"line context: echo 1"])
        step("Option+1 focuses Project tree", ["opt+1"], expect=[r"main\.php|project"], expect_focus=[r"main\.php|project"])
        step("tree: Down announces next row", ["down"], expect=[r"\.php|pkg"], expect_focus=[r"\.php|pkg"])
        step("tree: Up announces previous row", ["up"], expect=[r"\.php|pkg"], expect_focus=[r"\.php|pkg"])
        for _ in range(6):
            if re.search(r"util\.php", focus_text(focused(app))):
                break
            step("tree: seek util.php", ["down"], expect=[r"\.php|pkg"])
        step("tree: Return opens util.php in the editor", ["return"], expect=[r"source editor: util\.php"],
             expect_focus=[r"source editor: util\.php"])
        step("tabs: previous tab", ["opt+left"], expect=[r"source editor: main\.php"], expect_focus=[r"source editor: main\.php"])
        step("tabs: next tab", ["opt+right"], expect=[r"source editor: util\.php"], expect_focus=[r"source editor: util\.php"])
        step("open Settings", ["cmd+opt+s"], settle=2.5, expect=[r"settings|text field"], expect_focus=[r"settings"])
        step("filter pages: Accessibility", [], text="Accessibility", settle=2.5, expect=[])
        found = False
        for i in range(30):
            rec = step(f"Settings: Tab #{i + 1}", ["tab"], settle=0.6, expect=[], timeout=3)
            if re.search(r"accessibility", focus_text(rec["focus"]), re.I) and rec["focus"]["role"] != "AXTextField":
                found = True
                break
        check("Tab reaches the Accessibility settings page entry", found)
        if found:
            rec = step("select Accessibility page (Space)", ["space"], settle=2,
                       expect=[r"accessibility"], expect_focus=[r"accessibility"])
            # Speech must name the page, and Space must really select it rather
            # than merely leave focus on an unselected navigation toggle.
            selected = rec["focus"] or {}
            check("Accessibility page entry is selected after Space",
                  bool(selected) and label_of(selected).strip().lower() == "accessibility"
                  and (selected.get("value") in ("1", "True", "true")
                       or selected.get("selected") in ("1", "True", "true")),
                  focus=selected)
            reached = False
            for i in range(60):
                rec = step(f"Accessibility page: Tab #{i + 1}", ["tab"], settle=0.6, expect=[], timeout=3)
                if re.search(r"test notification announcement", focus_text(rec["focus"]), re.I):
                    reached = True
                    break
            check("Tab reaches Test notification announcement", reached)
            if reached:
                step("activate test notification (Space)", ["space"], settle=3, expect=[r"accessibility notification test"])
        step("close Settings (Escape)", ["escape"], expect=[r"source editor"], expect_focus=[r"source editor"])
        step("open Go to Line", ["cmd+g"], settle=2, expect=[r"go to line|line|edit text"], expect_focus=[r"line"])
        dialog_focus = []
        for i in range(4):
            dialog_focus.append(step(f"Go to Line: Tab #{i + 1}", ["tab"], settle=0.6, expect=[], timeout=3)["focus"])
        check("Tab stays inside the Go to Line dialog",
              all(f and not re.search(r"source editor", focus_text(f), re.I) for f in dialog_focus),
              focus=[focus_text(f)[:80] for f in dialog_focus])
        step("close Go to Line (Escape)", ["escape"], expect=[r"source editor"], expect_focus=[r"source editor"])
        step("F10 opens the File menu", ["f10"], settle=2, expect=[r"file|new"], expect_focus=[r"AXMenu"])
        step("menu: Down moves to the next entry", ["down"], expect=[r"\w"], expect_focus=[r"AXMenu"])
        step("menu: Right moves to the Edit menu", ["right"], settle=2, expect=[r"\w"], expect_focus=[r"AXMenuItem", r"edit"])
        step("menu: Escape closes the menu", ["escape"], expect=[])
        step("menu: second Escape returns to the editor", ["escape"], expect=[r"source editor"], expect_focus=[r"source editor"])
    except Exception as error:  # noqa: BLE001 - keep the evidence
        tail = (run / "rustphp.log").read_text(errors="replace")[-3000:] if (run / "rustphp.log").exists() else ""
        steps.append({"step": f"aborted: {error!r}", "pass": False, "log_tail": tail})
        log("ABORT", repr(error), tail)
    finally:
        stop_prompts.set()
        vo.stop()
        if ide.poll() is None:
            try:
                os.killpg(ide.pid, signal.SIGTERM)
                ide.wait(timeout=10)
            except (ProcessLookupError, subprocess.TimeoutExpired):
                try: os.killpg(ide.pid, signal.SIGKILL)
                except ProcessLookupError: pass
    scripted = report.get("voiceover", {}).get("scripted", False)
    report["summary"] = {
        "steps": len(steps), "steps_passed": sum(1 for s in steps if s.get("pass")),
        "steps_failed": [s["step"] for s in steps if not s.get("pass")],
        "checks": len(report["checks"]), "checks_failed": [c["check"] for c in report["checks"] if not c["pass"]],
        "spoken_output": "verified against VoiceOver's last-phrase log" if scripted else "NOT verified (VoiceOver could not be scripted)",
        "phrases": vo.count(),
    }
    (run / "report.json").write_text(json.dumps(report, indent=2, default=str))
    log(json.dumps(report["summary"], indent=2))
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a") as out:
            out.write("### macOS accessibility acceptance\n\n```json\n" + json.dumps(report["summary"], indent=2) + "\n```\n")
    return 0 if scripted and not report["summary"]["steps_failed"] and not report["summary"]["checks_failed"] else 1


if __name__ == "__main__":
    sys.exit(main())
