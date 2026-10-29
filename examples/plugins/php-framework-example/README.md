# PHP framework plugin example

The existing manifest contributes declarative inspections and completions. An
optional WASM guest can now ask typed PHP queries beyond the caret context.
`wasm-query-guest.rs` demonstrates querying a named framework class and the
captured document's declarations before producing a completion.

Build the guest explicitly when verification is authorized (this repository
change does not compile or execute it):

```sh
rustc --edition 2021 --target wasm32-unknown-unknown --crate-type cdylib -O \
  wasm-query-guest.rs -o php-query.wasm
```

Add this block to the plugin manifest only after creating that module:

```json
"runtime": {
  "api_version": 1,
  "module": "php-query.wasm",
  "capabilities": ["php_semantic", "completion"]
}
```

The IDE still requires a trusted project and an explicit grant covering the
exact manifest/module bytes. The WASM module imports nothing; it has no WASI,
filesystem, network, environment or subprocess API. The sample source uses
literal JSON for brevity; general plugins should parse JSON rather than rely
on substring matching.

## Query protocol (additive ABI version 1 extension)

A PHP request advertises `php.query_api_version: 1`. Rather than returning
contributions immediately, a guest can return a query-only response:

```json
{
  "api_version": 1,
  "php_queries": [
    {"id": 1, "query": {"kind": "type_at", "offset": 120}},
    {"id": 2, "query": {"kind": "members", "class": "App\\User", "limit": 32}},
    {"id": 3, "query": {"kind": "references", "offset": 120, "limit": 32}}
  ]
}
```

The host answers the queries and invokes a **fresh** guest instance with the
original event, action, caret context and permitted document data, plus
`php.query_results`. No WASM memory/global state survives a round. Each result
preserves its query ID and contains exactly one of `value` or `error`:

```json
{
  "id": 1,
  "value": {"kind": "type", "ty": "int"},
  "error": null
}
```

The guest can issue another bounded query batch using those results, or return
its ordinary final inspections/completions/actions/edits. Intermediate query
responses cannot contain contributions. Query responses never modify a source
file; ordinary final edits still require `document_write`, an explicit action,
validated ranges, and the existing captured-document/workspace authority.

Supported operations:

| Query kind | Inputs | Returned value |
| --- | --- | --- |
| `syntax_at` | `offset` | Ancestor CST node kinds/ranges and significant token kind/range |
| `syntax_nodes` | `start`, `end`, `limit` | CST nodes contained in a byte range |
| `type_at` | `offset` | Inferred expression type, or `null` when unknown |
| `symbol_at` | `offset` | Resolved kind/FQN and optional declaration location |
| `variables_at` | `offset`, `limit` | Variables in scope and inferred types |
| `members_at` | `offset`, `limit` | Members of the inferred expression type |
| `members` | `class`, `limit` | Members of a named indexed class, including inherited members |
| `declarations` | `limit` | Captured-file class/function/method FQNs and declaration ranges |
| `references` | `offset`, `limit` | Semantic occurrences of that symbol in the captured file |

All offsets/ranges are **UTF-8 bytes in the captured PHP document**, independent
of the caret position. Offsets splitting a character or outside the document
produce query errors. Guests cannot supply host paths or request arbitrary file
contents. Symbol declaration locations can identify indexed project, library or
runtime-stub files. References are explicitly **same-document** and scope-aware;
they include declaration/import/name occurrences, and exclude PHPDoc/string
searches. This is not a workspace-wide Find Usages API.

List values carry `truncated`; limits must be 1–128. Each batch has at most eight
unique IDs, and an invocation permits four query rounds (32 queries total), then
one final response. Every fresh WASM instance retains the normal two-million
fuel, 16 MiB memory and 1 MiB message limits; query results are also capped at
256 KiB. Each turn rechecks the executable grant and cancellation.

The native query host uses a private captured-document database, with a 128 KiB
active-document limit, 512 KiB per supporting source, at most 64 supporting reads
and 8 MiB of supporting source text. It checks cancellation and a two-second
cooperative semantic budget between queries, CST iterations and supporting
source reads. Native inference is not forcibly preempted inside a single engine
operation; a budget violation refuses publication after it returns. Framework
extensions reuse the native engine's behavior. No query writes into the shared
editor database. Existing publication guards discard results after a document,
workspace, trust or plugin-authority change.

Deferred regression fixtures assemble and run an actual import-free guest that
requests a non-caret type and consumes the native host's typed result. Separate
fixtures cover capability denial, repeated-query exhaustion, cancellation,
UTF-8 boundaries, scoped references, CST truncation and read-only snapshots.
