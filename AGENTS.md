# Agent instructions

## Roadmap implementation and verification

- Work on each `roadmap.md` item as a complete feature. Finish its implementation before running its completion verification.
- Verification must be completed after each roadmap item's implementation is complete. Run the relevant checks once for the completed item; repeat them only after a failure, a corrective change, or a newly identified concern.
- During implementation, avoid repeated test suites, GUI smoke runs, and review cycles after individual helpers or small edits. Use a minimal compile or focused check only when needed to unblock implementation.
- Choose verification appropriate to the item. Reserve full workspace suites and broad GUI sweeps for integration or release, unless the item's scope specifically requires them.
- Keep an item `[~]` while implementation or its required verification is outstanding. Mark it `[x]` only after both are complete; explicitly note when implementation is finished and verification is pending.
- Keep progress notes and review evidence brief. Report completed features, remaining gaps, and relevant check results instead of producing a separate report for every small change.

## RustPy temporary directory limit

- Keep the number of top-level RustPy-related folders in `/tmp` at 10 or fewer. Other projects and system folders do not count toward this limit. Check the RustPy-related count before starting work and before creating another RustPy-related folder there.
- If there are more than 10 RustPy-related folders, pause other work and assess what each RustPy-related folder contains, who owns it, and whether it is still in use.
- For folders containing unfinished repository work, finish that work, commit it, and push it before removing the folder. Verify the push succeeded and that no uncommitted or untracked work would be lost.
- Remove RustPy-related folders that are confirmed safe to delete until their count is 10 or fewer before continuing. When there are already 10 RustPy-related folders, free a slot before creating another.
- Do not delete folders belonging to other users or active processes. If safe cleanup is blocked, report the blocker before continuing work that would create more temporary folders.
- Put RustPy test and smoke-run temporary directories inside an existing RustPy temporary root, using an isolated `TMPDIR`, rather than creating additional top-level folders.
