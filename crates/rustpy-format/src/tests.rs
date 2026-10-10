use pretty_assertions::assert_eq;

use super::*;

fn fmt(src: &str) -> String {
    format_source(src, &FormatOptions::black()).unwrap()
}

fn check(src: &str, expected: &str) {
    let out = fmt(src);
    assert_eq!(out, expected);
    assert_eq!(fmt(&out), expected, "not idempotent");
    assert_eq!(
        significant_tokens(&out),
        significant_tokens(src),
        "token stream changed"
    );
}

#[test]
fn spacing_operators_commas_brackets() {
    check(
        "x=1+2*3\ny = ( x ,2 )\nprint ( y [ 0 ] , sep = '-' )\n",
        "x = 1 + 2 * 3\ny = (x, 2)\nprint(y[0], sep=\"-\")\n",
    );
    check(
        "def f(a,b = 2,*args,c:int=3,**kw)->int: return a\n",
        "def f(a, b=2, *args, c: int = 3, **kw) -> int:\n    return a\n",
    );
    check(
        "d={'a':1,**e}\ns={1,2}\nl=[*a,*b]\nt=x[1:2,::3]\nu=x[a+1 :b]\n",
        "d = {\"a\": 1, **e}\ns = {1, 2}\nl = [*a, *b]\nt = x[1:2, ::3]\nu = x[a + 1 : b]\n",
    );
    check(
        "if not(x)and y or-z: pass\n",
        "if not (x) and y or -z:\n    pass\n",
    );
    check(
        "print(*a,**k)\nlambda x,y:x\nx = y if z else w\nx**2+y**-1\n(a**b).c\nz = f(x) ** 2\n",
        "print(*a, **k)\nlambda x, y: x\nx = y if z else w\nx**2 + y**-1\n(a**b).c\nz = f(x) ** 2\n",
    );
    check(
        "@ dec\ndef f ( ) : ...\nclass A ( B , metaclass = M ) : ...\n",
        "@dec\ndef f(): ...\n\n\nclass A(B, metaclass=M): ...\n",
    );
    check(
        "a.b.c(d)[e]( f )\nimport a.b\nfrom . import x\nfrom .. m import (y)\n",
        "a.b.c(d)[e](f)\nimport a.b\nfrom . import x\nfrom ..m import (y)\n",
    );
    check("x = a if b else c; y = 2\n", "x = a if b else c\ny = 2\n");
    check(
        "async def f():\n    await g()\n    async with a as b: pass\n    return [i async for i in x]\n",
        "async def f():\n    await g()\n    async with a as b:\n        pass\n    return [i async for i in x]\n",
    );
    check(
        "match p:\n    case Point(x=0,y=0)|[1,*rest]: pass\n    case {'k':v,**r}: pass\n    case -1: pass\n    case _: pass\n",
        "match p:\n    case Point(x=0, y=0) | [1, *rest]:\n        pass\n    case {\"k\": v, **r}:\n        pass\n    case -1:\n        pass\n    case _:\n        pass\n",
    );
    check(
        "x = 0XABcd + 1E5 + 10J + 0O17\n",
        "x = 0xABCD + 1e5 + 10j + 0o17\n",
    );
    check(
        "try:\n    pass\nexcept* ValueError as e:\n    pass\nfinally:\n    pass\n",
        "try:\n    pass\nexcept* ValueError as e:\n    pass\nfinally:\n    pass\n",
    );
    check(
        "x = a[1:2]\ny = a[fn(x) :]\nz = a[-1:]\nw = a[: f(x) : g(y)]\n",
        "x = a[1:2]\ny = a[fn(x) :]\nz = a[-1:]\nw = a[: f(x) : g(y)]\n",
    );
    check(
        "if x: a = 1; b = 2\nwhile y: z()\n",
        "if x:\n    a = 1\n    b = 2\nwhile y:\n    z()\n",
    );
    check(
        "def f(a, /, b, *, c): ...\ntype X = list[int]\nprint(1 .real)\n",
        "def f(a, /, b, *, c): ...\n\n\ntype X = list[int]\nprint(1 .real)\n",
    );
    check(
        "x = (yield)\ny = yield z\nif (n := len(a)) > 10: pass\n",
        "x = (yield)\ny = yield z\nif (n := len(a)) > 10:\n    pass\n",
    );
    check(
        "x = 1 + \\\n    2\nwith a as b, \\\n     c as d: pass\n",
        "x = 1 + 2\nwith a as b, c as d:\n    pass\n",
    );
}

#[test]
fn blank_lines_and_indentation() {
    let src = "import os\nimport sys\ndef f():\n\n\n    x = 1\n\n\n\n    return x\nclass A:\n    y = 1\n    def m(self):\n        pass\n\n\n\n    def n(self):\n\n        pass\nz = 2\n";
    let expected = "import os\nimport sys\n\n\ndef f():\n    x = 1\n\n    return x\n\n\nclass A:\n    y = 1\n\n    def m(self):\n        pass\n\n    def n(self):\n        pass\n\n\nz = 2\n";
    check(src, expected);
    // Tabs and odd indentation are normalized; decorators stay attached.
    check(
        "if a:\n\tif b:\n\t\tc()\n\n\n@dec\n\n@dec2\ndef f():\n  return 1\n",
        "if a:\n    if b:\n        c()\n\n\n@dec\n@dec2\ndef f():\n    return 1\n",
    );
    // Comments before a def belong to it; the two blank lines go before the comment.
    check(
        "x = 1\n# about f\ndef f():\n    pass\n",
        "x = 1\n\n\n# about f\ndef f():\n    pass\n",
    );
    check(
        "@dec\n# why\ndef f():\n    pass\n",
        "@dec\n# why\ndef f():\n    pass\n",
    );
    // Blank lines at file start are dropped; a module docstring gets a blank line after it.
    check(
        "\n\n\"\"\"Doc.\"\"\"\nimport os\nx = 1\n",
        "\"\"\"Doc.\"\"\"\n\nimport os\n\nx = 1\n",
    );
    // Consecutive stub defs (overloads) stay together with their implementation.
    check(
        "@overload\ndef f(x: int) -> int: ...\n@overload\ndef f(x: str) -> str: ...\ndef f(x):\n    return x\ndef g(): ...\ndef h(): ...\n",
        "@overload\ndef f(x: int) -> int: ...\n@overload\ndef f(x: str) -> str: ...\ndef f(x):\n    return x\n\n\ndef g(): ...\n\n\ndef h(): ...\n",
    );
    // Nested function inside a function: one blank line around it.
    check(
        "def outer():\n    x = 1\n    def inner():\n        pass\n    return inner\n",
        "def outer():\n    x = 1\n\n    def inner():\n        pass\n\n    return inner\n",
    );
    // Leaving a nested def through several levels still separates it.
    check(
        "def f():\n    if x:\n        def g(): return 1\n    y = 1\nelse_ = 2\n",
        "def f():\n    if x:\n\n        def g():\n            return 1\n\n    y = 1\n\n\nelse_ = 2\n",
    );
    check(
        "try:\n    import x\n\n\n\nexcept ImportError:\n    x = None\n",
        "try:\n    import x\n\n\nexcept ImportError:\n    x = None\n",
    );
    check(
        "if x:\n    def f(): ...\nelse:\n    def f(): ...\ny = 1\n",
        "if x:\n\n    def f(): ...\n\nelse:\n\n    def f(): ...\n\n\ny = 1\n",
    );
    check(
        "class A: ...\nclass B: ...\nx = 1\n",
        "class A: ...\n\n\nclass B: ...\n\n\nx = 1\n",
    );
}

#[test]
fn trailing_whitespace_and_final_newline() {
    check("x = 1   \ny = 2\t\n\n\n\n", "x = 1\ny = 2\n");
    check("x = 1", "x = 1\n");
    check("", "");
    check("\n\n", "");
    check("x = 1\r\ny = 2\r\n", "x = 1\ny = 2\n");
}

#[test]
fn quote_normalization() {
    check(
        "a = 'x'\nb = 'it\\'s'\nc = 'say \"hi\"'\nd = r'\\d'\ne = B'bytes'\nf = '''doc'''\ng = u'x'\nh = ''\n",
        "a = \"x\"\nb = \"it's\"\nc = 'say \"hi\"'\nd = r\"\\d\"\ne = b\"bytes\"\nf = \"\"\"doc\"\"\"\ng = \"x\"\nh = \"\"\n",
    );
    // f-strings are left untouched (including nested quotes).
    check(
        "x = f'{a!r:>{w}} {b[\"k\"]}'\n",
        "x = f'{a!r:>{w}} {b[\"k\"]}'\n",
    );
    let single = FormatOptions {
        quote: QuoteStyle::Single,
        ..FormatOptions::black()
    };
    assert_eq!(
        format_source("a = \"x\"\nb = \"it's\"\n", &single).unwrap(),
        "a = 'x'\nb = \"it's\"\n"
    );
    assert_eq!(
        format_source("a = 'x'\n", &FormatOptions::pep8()).unwrap(),
        "a = 'x'\n"
    );
}

#[test]
fn long_lines_split_with_trailing_comma() {
    let src = "result = some_function_name(argument_number_one, argument_number_two, argument_number_three, argument_number_four)\n";
    let expected = "result = some_function_name(\n    argument_number_one,\n    argument_number_two,\n    argument_number_three,\n    argument_number_four,\n)\n";
    check(src, expected);
    // Body fits on one line: no trailing comma (Black style).
    let src2 = "value = compute_something_rather_long(alpha_parameter, beta_parameter, gamma_parameter, delta)\n";
    let expected2 = "value = compute_something_rather_long(\n    alpha_parameter, beta_parameter, gamma_parameter, delta\n)\n";
    check(src2, expected2);
    // Magic trailing comma forces explosion even when short.
    check("x = [1, 2, 3,]\n", "x = [\n    1,\n    2,\n    3,\n]\n");
    check(
        "f(a, [1, 2,])\n",
        "f(\n    a,\n    [\n        1,\n        2,\n    ],\n)\n",
    );
    // A one-tuple's comma is not magic; subscripts never gain commas.
    check("t = (1,)\nv = d[1,]\n", "t = (1,)\nv = d[1,]\n");
    // def parameters.
    let src3 = "def function_with_many_parameters(self, first_parameter, second_parameter, third_parameter=None):\n    pass\n";
    let expected3 = "def function_with_many_parameters(\n    self, first_parameter, second_parameter, third_parameter=None\n):\n    pass\n";
    check(src3, expected3);
    let src4 = "def function_with_many_parameters(self, first_parameter, second_parameter, third_parameter=None, fourth_parameter=1, fifth=2) -> int:\n    pass\n";
    let expected4 = "def function_with_many_parameters(\n    self,\n    first_parameter,\n    second_parameter,\n    third_parameter=None,\n    fourth_parameter=1,\n    fifth=2,\n) -> int:\n    pass\n";
    check(src4, expected4);
    // Nested structures explode recursively.
    let src5 = "config = {\"servers\": [{\"host\": \"example.com\", \"port\": 8080}, {\"host\": \"example.org\", \"port\": 9090}], \"timeout\": 30}\n";
    let out = fmt(src5);
    assert!(out.lines().count() > 3, "{out}");
    assert!(out.lines().all(|l| l.chars().count() <= 88), "{out}");
    assert_eq!(fmt(&out), out);
    assert_eq!(significant_tokens(&out), significant_tokens(src5));
    // Lines with no brackets are left alone even when too long.
    let long = format!("x = {}\n", "a + ".repeat(40).trim_end_matches(" + "));
    assert_eq!(fmt(&long), long);
    // Multi-line strings don't count towards the width of their first line.
    let s = "x = call(\"\"\"\nvery long text inside a multi line string literal that goes beyond the limit for sure ok\n\"\"\")\n";
    assert_eq!(fmt(s), s);
    // Generator argument: no trailing comma.
    let g = "total = sum_of_everything(element_value_computation(item) for item in some_long_iterable_name)\n";
    check(g, "total = sum_of_everything(\n    element_value_computation(item) for item in some_long_iterable_name\n)\n");
    // Parenthesized imports explode like any other bracket; an over-long
    // import without parentheses is left alone (no parentheses are invented).
    check(
        "from package.module import (first_name, second_name, third_name, fourth_name, fifth_name, sixth_name, seventh_name, eighth)\n",
        "from package.module import (\n    first_name,\n    second_name,\n    third_name,\n    fourth_name,\n    fifth_name,\n    sixth_name,\n    seventh_name,\n    eighth,\n)\n",
    );
    let bare = "from package.module import first_name, second_name, third_name, fourth_name, fifth_name, sixth, seventh\n";
    assert_eq!(fmt(bare), bare);
    // Bodies without commas split at delimiters: comprehension clauses,
    // then boolean operators, then arithmetic.
    check(
        "result = [item.name for item in self.items if item.enabled and item.visible and not item.deleted]\n",
        "result = [\n    item.name\n    for item in self.items\n    if item.enabled and item.visible and not item.deleted\n]\n",
    );
    check(
        "ok = check(first_condition_value and second_condition_value and third_condition_value or fallback)\n",
        "ok = check(\n    first_condition_value\n    and second_condition_value\n    and third_condition_value\n    or fallback\n)\n",
    );
    check(
        "total = compute(first_operand_value * second_operand_value + third_operand_value * fourth_operand_value)\n",
        "total = compute(\n    first_operand_value * second_operand_value\n    + third_operand_value * fourth_operand_value\n)\n",
    );
    check(
        "label = translate(\"a very long first part of the message text \" \"and the second part of the message text\")\n",
        "label = translate(\n    \"a very long first part of the message text \"\n    \"and the second part of the message text\"\n)\n",
    );
    check(
        "value = pick(first_alternative_value_here if some_condition_holds_here else second_alternative_value)\n",
        "value = pick(\n    first_alternative_value_here\n    if some_condition_holds_here\n    else second_alternative_value\n)\n",
    );
    // Keyword arguments split at their own brackets, not at `=`.
    check(
        "obj = build(name=\"value\", callback=make_callback(first_argument_value, second_argument_value, 33333))\n",
        "obj = build(\n    name=\"value\",\n    callback=make_callback(first_argument_value, second_argument_value, 33333),\n)\n",
    );
}

#[test]
fn comments_are_preserved() {
    check(
        "x = 1 # one\ny=2  #two\n#standalone\n  # indented comment\nz = 3\n",
        "x = 1  # one\ny = 2  # two\n# standalone\n# indented comment\nz = 3\n",
    );
    // Comments inside brackets keep the physical line structure.
    check(
        "x = [\n    1,  # first\n    2,\n    # about three\n    3,\n]\n",
        "x = [\n    1,  # first\n    2,\n    # about three\n    3,\n]\n",
    );
    check("call(a,   # c1\n  b)\n", "call(a,  # c1\n    b)\n");
    // Comment after a block keeps block-relative indentation.
    check(
        "def f():\n    x = 1\n    # trailing in block\n# top level\ny = 2\n",
        "def f():\n    x = 1\n    # trailing in block\n\n\n# top level\ny = 2\n",
    );
    check(
        "#!/usr/bin/env python\n#: special\nx = 1\n",
        "#!/usr/bin/env python\n#: special\nx = 1\n",
    );
    check("if x:  # why\n    pass\n", "if x:  # why\n    pass\n");
    // Comments take the indentation of the following line.
    check(
        "def f():\n# before body\n    x = 1\n        # mis-indented\n    y = 2\n",
        "def f():\n    # before body\n    x = 1\n    # mis-indented\n    y = 2\n",
    );
    check(
        "class A:\n    '''Doc.'''\n    x = 1\n\n\n\n    def m(self): pass\n",
        "class A:\n    \"\"\"Doc.\"\"\"\n\n    x = 1\n\n    def m(self):\n        pass\n",
    );
    check("class A:\n    def m(self): pass\n    # about n\n    def n(self): pass\n", "class A:\n    def m(self):\n        pass\n\n    # about n\n    def n(self):\n        pass\n");
}

#[test]
fn fmt_off_and_skip() {
    let src = "x=1\n# fmt: off\ncustom = [\n  1,2,\n     3 ]\n# fmt: on\ny=2\nz  =  3  # fmt: skip\nw=4\n";
    let expected = "x = 1\n# fmt: off\ncustom = [\n  1,2,\n     3 ]\n# fmt: on\ny = 2\nz  =  3  # fmt: skip\nw = 4\n";
    check(src, expected);
    check(
        "def f():\n  a  =  1  # fmt: skip\n  b=2\n",
        "def f():\n    a  =  1  # fmt: skip\n    b = 2\n",
    );
    check(
        "def main():\n    # fmt: off\n    m = [\n      1,2,\n    ]\n    # fmt: on\n    return m\nx = 1\n",
        "def main():\n    # fmt: off\n    m = [\n      1,2,\n    ]\n    # fmt: on\n    return m\n\n\nx = 1\n",
    );
}

#[test]
fn syntax_errors_are_rejected() {
    assert!(matches!(
        format_source("def f(:\n", &FormatOptions::black()),
        Err(FormatError::SyntaxError(_))
    ));
    assert!(format_source("x = (1,\ny = 2\n", &FormatOptions::black()).is_err());
}

#[test]
fn format_range_returns_minimal_edit() {
    let src = "x=1\ny = 2\nz=3\n";
    // The whole file: one edit from the first to the last change.
    let edits = format_range(
        src,
        TextRange::new(TextSize::new(0), TextSize::new(src.len() as u32)),
        &FormatOptions::black(),
    )
    .unwrap();
    assert_eq!(edits.len(), 1);
    let (r, text) = &edits[0];
    let mut out = src.to_string();
    out.replace_range(usize::from(r.start())..usize::from(r.end()), text);
    assert_eq!(out, "x = 1\ny = 2\nz = 3\n");
    assert!(format_range(
        "x = 1\n",
        TextRange::new(TextSize::new(0), TextSize::new(1)),
        &FormatOptions::black()
    )
    .unwrap()
    .is_empty());
}

#[test]
fn idempotent_on_samples() {
    let samples = [
        "import os\n\n\ndef f(a, b=1, *args, **kwargs):\n    \"\"\"Doc.\"\"\"\n    if a and not b:\n        return [x for x in args if x]\n    try:\n        pass\n    except (ValueError, TypeError) as e:\n        raise RuntimeError(\"bad\") from e\n    return {k: v for k, v in kwargs.items()}\n",
        "class A(Base):\n    x: int = 1\n\n    @property\n    def y(self) -> int:\n        return self.x**2\n\n    async def z(self):\n        async for i in self.items():\n            yield i\n",
        "with open(\"f\") as fh, open(\"g\") as gh:\n    data = fh.read()[::2]\nprint(f\"{data!r}\", end=\"\")\nlambda: None\nglobal_var = (yield)\n",
    ];
    for s in samples {
        let once = fmt(s);
        assert_eq!(fmt(&once), once, "not idempotent for {s:?}");
        assert_eq!(significant_tokens(&once), significant_tokens(s));
    }
}

/// Formats the CPython standard library (when present): must not panic, must
/// preserve the token stream, must produce parseable output and be idempotent.
#[test]
fn stdlib_roundtrip() {
    let dir = std::path::Path::new("/usr/lib/python3.12");
    if !dir.is_dir() {
        return;
    }
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("py"))
        .collect();
    files.sort();
    let opts = FormatOptions::black();
    let mut formatted = 0;
    let mut failures = Vec::new();
    for path in &files {
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        let out = match format_source(&src, &opts) {
            Ok(o) => o,
            Err(FormatError::SyntaxError(_)) => continue,
        };
        formatted += 1;
        if significant_tokens(&out) != significant_tokens(&src) {
            let a = significant_tokens(&out);
            let b = significant_tokens(&src);
            let first = a
                .iter()
                .zip(b.iter())
                .position(|(x, y)| x != y)
                .unwrap_or(a.len().min(b.len()));
            failures.push(format!(
                "{}: token stream changed at #{first}: {:?} vs {:?}",
                path.display(),
                a.get(first),
                b.get(first)
            ));
            continue;
        }
        let reparse = rustpy_syntax::parse(&out);
        if let Some(e) = reparse.errors().first() {
            let line = out[..usize::from(e.range.start())].matches('\n').count() + 1;
            failures.push(format!(
                "{}: output does not parse (line {line}: {})",
                path.display(),
                e.message
            ));
            continue;
        }
        let again = format_source(&out, &opts).unwrap_or_default();
        if again != out {
            let first_diff = out
                .lines()
                .zip(again.lines())
                .enumerate()
                .find(|(_, (a, b))| a != b)
                .map(|(i, (a, b))| format!("line {}: {a:?} vs {b:?}", i + 1))
                .unwrap_or_default();
            failures.push(format!("{}: not idempotent ({first_diff})", path.display()));
        }
    }
    assert!(
        formatted > 100,
        "expected to format the stdlib, got {formatted}"
    );
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures
            .iter()
            .take(30)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}
