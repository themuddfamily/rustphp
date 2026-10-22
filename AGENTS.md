# Agent instructions

## Parallel feature worktrees

- Before substantial work with independent workstreams, assign two to four bounded tasks to existing agents in separate linked Git worktrees. Keep feature ownership disjoint and give each branch a concrete roadmap item to complete.
- Use GPT-6.1-sol. Aim to maintain five active subagents on independent implementation, verification or review tasks, plus the orchestrator. Reuse existing agents before starting additional ones; do not invent duplicate work just to fill slots.
- Integrate feature branches directly into local `main`, as requested by the user. Keep final verification deferred and preserve the required checks before any agent-initiated push.
- Agents commit explicit owned source and test paths on their feature branches. The orchestrator owns integration, roadmap status, review and pushes, and merges completed branches one at a time.
- Keep worktrees under an existing RustPHP temporary root. Share Git objects and the existing Cargo target; do not copy build directories or dependency caches into worktrees. Coordinate builds centrally to avoid competing Cargo jobs and repeated compilation.
- Resolve merge conflicts and integrate completed feature source first. Mark each roadmap item complete only after the final verification stage described below.

## Roadmap implementation and verification

- The user's latest priority is to finish feature implementation and integrate branches first. Defer test suites, GUI checks, performance workloads and completion verification until the final verification stage; this overrides the earlier per-item verification schedule.
- Work on each `roadmap.md` item as a complete feature. Add meaningful regression fixtures with the implementation, but do not execute them during feature work.
- Use a minimal compile only when needed to unblock integration. Avoid repeated standalone review cycles; fix concrete implementation problems and continue integrating the features.
- Keep an item `[~]` while required verification is outstanding, with an explicit implementation-complete / verification-deferred note. Mark `[x]` only after implementation and verification are complete. Preserve completed verification evidence without rerunning it unnecessarily.
- Keep progress notes and review evidence brief. Report completed features, remaining gaps, and relevant check results instead of producing a separate report for every small change.

## Shared PC resource limits

- Local verification must use at most two CPU cores, two Cargo build jobs, two Rayon workers and two Rust test threads, at reduced process priority. Cargo's job limit alone does not limit test or Rayon concurrency. Apply CPU affinity so child processes inherit the limit.
- Do not run the million-line project benchmark or other performance workloads during feature implementation. The user deferred them to the final verification stage; any eventual run must use the resource caps above. Keep the Performance roadmap item partial until appropriate verification is completed.
- Keep verification serial and retain the single shared build cache. Source-only agents must not start independent builds or benchmarks.

## RustPHP temporary directory limit

- Keep the number of top-level RustPHP-related folders in `/tmp` at 10 or fewer. Other projects and system folders do not count toward this limit. Check the RustPHP-related count before starting work and before creating another RustPHP-related folder there.
- If there are more than 10 RustPHP-related folders, pause other work and assess what each RustPHP-related folder contains, who owns it, and whether it is still in use.
- For folders containing unfinished repository work, finish that work, commit it, and push it before removing the folder. Verify the push succeeded and that no uncommitted or untracked work would be lost.
- Remove RustPHP-related folders that are confirmed safe to delete until their count is 10 or fewer before continuing. When there are already 10 RustPHP-related folders, free a slot before creating another.
- Do not delete folders belonging to other users or active processes. If safe cleanup is blocked, report the blocker before continuing work that would create more temporary folders.
- Put RustPHP test and smoke-run temporary directories inside an existing RustPHP temporary root, using an isolated `TMPDIR`, rather than creating additional top-level folders.
