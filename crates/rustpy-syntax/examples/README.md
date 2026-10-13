# CPython semantic oracle

`cpython_oracle` independently maps the Rust CST to normalized CPython 3.12 AST
fields. It does not invoke Python. Run its eighteen fixed oracle fixtures with:

```sh
cargo test --locked -p rustpy-syntax --example cpython_oracle
```

For a supported source file:

```sh
cargo run --locked -p rustpy-syntax --example cpython_oracle -- source.py
```

Output is JSON containing `accepted` and, when accepted, `ast`. Syntax rejection
returns `accepted: false`; unsupported semantic mapping exits with status 2 and
a diagnostic. Unsupported nodes are never replaced with fabricated fields.

This exporter covers assignment contexts, basic control flow, calls, operators,
slices, unescaped string constants, functions and parameter boundaries, classes,
imports and with-statements. Exception handling, patterns, comprehensions, full
literal decoding, identifier
normalization and non-UTF-8 source decoding still need implementation. It is not
whole-stdlib coverage. Encoding-cookie sources are conservatively unsupported.

Fixtures are generated from CPython's actual `ast.parse` fields with locations
excluded, including lowercase/uppercase Unicode string prefixes and physical
CRLF/CR normalization in normal and raw triple-quoted strings.
