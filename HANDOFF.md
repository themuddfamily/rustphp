# RustPHP handoff

RustPHP is a reference-ide-equivalent IDE in Rust, forked from RustPy (a PyCharm-like Python IDE)
at RustPy commit 52d68af3 on 2026-10-22.

## Fork state

- 22c6ce1d renamed crates (`rustphp-*`), the `rustphp` binary, configuration and project
  directories (`rustphp`, `.rustphp`), `RUSTPHP_*` environment variables, product strings
  and installer GUIDs. Follow-up commits fixed fixtures broken by the rename and re-ran
  `cargo fmt`.
- Most code is still Python-flavoured: the parser, semantic model, inspections, debugger,
  test runners and package tools target Python. Gating that code and adding PHP support are
  open roadmap items.
- RustPHP never reads RustPy's configuration directory. RustPy settings come over only
  through an explicit Import Settings of a RustPy export
  (see [docs/configuration-directories.md](docs/configuration-directories.md)).
- RustPy's own handoff, verification evidence and history stay in RustPy
  (`git show 52d68af3:HANDOFF.md`, `git show 52d68af3:roadmap.md`). Items marked "inherited
  from RustPy" in the roadmap were verified there and still need re-verification here.

## Where to look

- [roadmap.md](roadmap.md) is the source of truth for scope, priorities and status.
- [AGENTS.md](AGENTS.md) holds the working rules (worktrees, resource limits, verification
  stages, temporary directories).
- [docs/architecture.md](docs/architecture.md) and [docs/contributing.md](docs/contributing.md)
  describe the workspace and how to change it.
