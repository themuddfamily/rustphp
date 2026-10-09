"""RustPy Python Console helper.

Speaks a JSON-lines protocol with the IDE:

* requests arrive on stdin, one JSON object per line:
  ``{"id": 1, "op": "exec", "code": "..."}``,
  ``{"id": 2, "op": "complete", "code": "os.pa", "cursor": 5}``,
  ``{"id": 3, "op": "vars", "include_modules": false}``,
  ``{"id": 4, "op": "inspect", "name": "x", "max_items": 100}``,
  ``{"op": "startup", "code": "..."}`` (run silently), ``{"op": "exit"}``.
* protocol messages go to stdout as ``##rustpy-console## {json}`` lines;
  anything the user's code writes straight to the file descriptors is
  forwarded by the IDE as plain output.

Only the standard library is used so the helper works with any interpreter.
"""

import ast
import builtins
import codeop
import io
import json
import keyword
import os
import signal
import sys
import threading
import traceback
import types

PREFIX = "##rustpy-console## "
_OUT = sys.__stdout__
_IN = sys.__stdin__
_LOCK = threading.Lock()
_HELPER_FILE = __file__


def send(msg):
    with _LOCK:
        _OUT.write(PREFIX + json.dumps(msg) + "\n")
        _OUT.flush()


class StreamWriter(io.TextIOBase):
    """Captures user stdout/stderr and streams it as protocol events."""

    def __init__(self, event):
        super().__init__()
        self.event = event
        self.buf = []
        self.request_id = None

    @property
    def encoding(self):
        return "utf-8"

    def writable(self):
        return True

    def isatty(self):
        return False

    def write(self, s):
        if not isinstance(s, str):
            s = str(s)
        self.buf.append(s)
        if "\n" in s:
            self.flush()
        return len(s)

    def flush(self):
        if self.buf:
            text = "".join(self.buf)
            self.buf = []
            send({"id": self.request_id, "event": self.event, "text": text})


class NoInput(io.TextIOBase):
    """``input()`` in the console raises EOFError (stdin carries the protocol)."""

    def readable(self):
        return True

    def read(self, size=-1):
        return ""

    def readline(self, size=-1):
        return ""


STDOUT = StreamWriter("stdout")
STDERR = StreamWriter("stderr")
NAMESPACE = {"__name__": "__main__", "__doc__": None, "__builtins__": builtins}


def safe_repr(value, limit=120):
    try:
        text = repr(value)
    except Exception as exc:  # noqa: BLE001 - user objects may raise anything
        text = "<repr failed: %s>" % (exc,)
    text = text.replace("\n", "\\n")
    if len(text) > limit:
        text = text[: limit - 1] + "…"
    return text


def format_traceback(skip_helper=True):
    etype, value, tb = sys.exc_info()
    if tb is not None and skip_helper:
        # Drop frames that belong to this helper (the exec/eval call sites).
        while tb is not None and tb.tb_frame.f_code.co_filename == _HELPER_FILE:
            tb = tb.tb_next
    if tb is None:
        return "".join(traceback.format_exception_only(etype, value))
    return "".join(traceback.format_exception(etype, value, tb))


def compile_console(code):
    """Returns ``(code_object, more)``; raises SyntaxError for bad input.

    Single-statement input follows the REPL rules (a block stays open until a
    blank line); multi-statement input (pasted blocks) uses exec-mode rules.
    """
    try:
        compiled = codeop.compile_command(code, "<console>", "single")
        return compiled, compiled is None
    except SyntaxError as exc:
        if "multiple statements" not in str(exc):
            raise
    compiled = codeop.compile_command(code, "<console>", "exec")
    return compiled, compiled is None


def run_code(code):
    """Executes ``code`` in the namespace; returns the repr of a trailing expression."""
    tree = ast.parse(code, "<console>", "exec")
    value = None
    if tree.body and isinstance(tree.body[-1], ast.Expr):
        last = tree.body.pop()
        if tree.body:
            exec(compile(tree, "<console>", "exec"), NAMESPACE)
        expr = ast.Expression(last.value)
        ast.copy_location(expr, last)
        ast.fix_missing_locations(expr)
        result = eval(compile(expr, "<console>", "eval"), NAMESPACE)
        if result is not None:
            builtins._ = result
            value = safe_repr(result, 4000)
    else:
        exec(compile(tree, "<console>", "exec"), NAMESPACE)
    return value


def do_exec(req, silent=False):
    rid = req.get("id")
    code = req.get("code") or ""
    STDOUT.request_id = STDERR.request_id = rid
    value = None
    error = None
    more = False
    try:
        try:
            _, more = compile_console(code)
        except SyntaxError:
            error = format_traceback()
            STDERR.write(error)
        else:
            if not more:
                try:
                    value = run_code(code)
                except SystemExit as exc:
                    error = "SystemExit: %s" % (exc.code,)
                    STDERR.write(error + "\n")
                except KeyboardInterrupt:
                    error = "KeyboardInterrupt"
                    STDERR.write("KeyboardInterrupt\n")
                except BaseException:  # noqa: BLE001 - report everything, keep running
                    error = format_traceback()
                    STDERR.write(error)
    finally:
        STDOUT.flush()
        STDERR.flush()
    if not silent:
        send({"id": rid, "event": "result", "value": value, "error": error, "more": more})


def kind_of(obj):
    if isinstance(obj, types.ModuleType):
        return "module"
    if isinstance(obj, type):
        return "class"
    if isinstance(obj, (types.MethodType, types.MethodDescriptorType, types.WrapperDescriptorType, types.ClassMethodDescriptorType)):
        return "method"
    if isinstance(obj, types.FunctionType):
        return "function"
    if isinstance(obj, types.BuiltinFunctionType):
        # builtins such as print have the module as __self__; bound builtin methods have an instance.
        owner = getattr(obj, "__self__", None)
        return "function" if owner is None or isinstance(owner, types.ModuleType) else "method"
    if callable(obj):
        return "function"
    return "variable"


def completion_target(code, cursor):
    """The dotted-name prefix ending at ``cursor``."""
    head = code[:cursor]
    i = len(head)
    while i > 0 and (head[i - 1].isalnum() or head[i - 1] in "._"):
        i -= 1
    return head[i:]


def do_complete(req):
    rid = req.get("id")
    code = req.get("code") or ""
    cursor = req.get("cursor")
    if cursor is None or cursor > len(code):
        cursor = len(code)
    text = completion_target(code, cursor)
    items = []
    seen = set()
    try:
        import rlcompleter

        completer = rlcompleter.Completer(NAMESPACE)
        state = 0
        while text:
            match = completer.complete(text, state)
            if match is None or state > 500:
                break
            state += 1
            name = match.rstrip("(")
            kind = "variable"
            if "." in text:
                parent_expr, _, attr = name.rpartition(".")
                try:
                    parent = eval(parent_expr, NAMESPACE)
                    kind = kind_of(getattr(parent, attr))
                except Exception:  # noqa: BLE001
                    kind = "attribute"
                name = attr
            elif keyword.iskeyword(name):
                kind = "keyword"
            else:
                try:
                    obj = NAMESPACE[name] if name in NAMESPACE else getattr(builtins, name)
                    kind = kind_of(obj)
                except Exception:  # noqa: BLE001
                    kind = "variable"
            if name and name not in seen:
                seen.add(name)
                items.append({"name": name, "kind": kind})
    except Exception:  # noqa: BLE001
        pass
    items.sort(key=lambda it: (it["name"].startswith("_"), it["name"].lower()))
    send({"id": rid, "event": "completions", "items": items, "prefix": text.rpartition(".")[2]})


def var_info(name, value, expr):
    has_children = False
    try:
        if isinstance(value, (dict, list, tuple, set, frozenset)):
            has_children = len(value) > 0
        elif not callable(value) and not isinstance(value, (str, bytes, int, float, complex, bool, type(None))):
            has_children = any(not a.startswith("_") for a in dir(value))
    except Exception:  # noqa: BLE001
        has_children = False
    return {
        "name": name,
        "expr": expr,
        "type_name": type(value).__name__,
        "value": safe_repr(value),
        "is_callable": callable(value),
        "is_module": isinstance(value, types.ModuleType),
        "has_children": has_children,
    }


def do_vars(req):
    rid = req.get("id")
    include_modules = bool(req.get("include_modules", False))
    items = []
    for name in sorted(NAMESPACE):
        if name.startswith("__"):
            continue
        value = NAMESPACE[name]
        if isinstance(value, types.ModuleType) and not include_modules:
            continue
        items.append(var_info(name, value, name))
    send({"id": rid, "event": "vars", "items": items})


def do_inspect(req):
    rid = req.get("id")
    name = req.get("name") or ""
    max_items = int(req.get("max_items") or 100)
    items = []
    error = None
    try:
        obj = eval(name, NAMESPACE)
        if isinstance(obj, dict):
            for i, (key, value) in enumerate(obj.items()):
                if i >= max_items:
                    break
                items.append(var_info(safe_repr(key, 40), value, "%s[%r]" % (name, key)))
        elif isinstance(obj, (list, tuple)):
            for i, value in enumerate(obj):
                if i >= max_items:
                    break
                items.append(var_info(str(i), value, "%s[%d]" % (name, i)))
        elif isinstance(obj, (set, frozenset)):
            for i, value in enumerate(obj):
                if i >= max_items:
                    break
                items.append(var_info(str(i), value, "list(%s)[%d]" % (name, i)))
        else:
            count = 0
            for attr in dir(obj):
                if attr.startswith("_"):
                    continue
                try:
                    value = getattr(obj, attr)
                except Exception:  # noqa: BLE001
                    continue
                if callable(value) and not isinstance(value, type):
                    continue
                items.append(var_info(attr, value, "%s.%s" % (name, attr)))
                count += 1
                if count >= max_items:
                    break
    except Exception as exc:  # noqa: BLE001
        error = "%s: %s" % (type(exc).__name__, exc)
    send({"id": rid, "event": "children", "name": name, "items": items, "error": error})


def main():
    sys.argv = ["<console>"]
    cwd = os.getcwd()
    if sys.path and sys.path[0] != cwd:
        sys.path[0] = cwd
    sys.stdout = STDOUT
    sys.stderr = STDERR
    sys.stdin = NoInput()
    signal.signal(signal.SIGINT, signal.default_int_handler)
    send({"event": "ready", "version": sys.version.split()[0], "executable": sys.executable})
    while True:
        try:
            line = _IN.readline()
        except KeyboardInterrupt:
            continue
        if not line:
            break
        line = line.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except ValueError:
            send({"event": "stderr", "id": None, "text": "console: bad request %r\n" % (line[:80],)})
            continue
        op = req.get("op")
        try:
            if op == "exec":
                do_exec(req)
            elif op == "startup":
                do_exec(req, silent=True)
            elif op == "complete":
                do_complete(req)
            elif op == "vars":
                do_vars(req)
            elif op == "inspect":
                do_inspect(req)
            elif op == "exit":
                break
            else:
                send({"id": req.get("id"), "event": "stderr", "text": "console: unknown op %r\n" % (op,)})
        except KeyboardInterrupt:
            send({"id": req.get("id"), "event": "result", "value": None, "error": "KeyboardInterrupt", "more": False})
    STDOUT.flush()
    STDERR.flush()


if __name__ == "__main__":
    main()
