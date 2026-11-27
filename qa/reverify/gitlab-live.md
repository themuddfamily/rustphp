# Live GitLab verification (roadmap row 640), 2026-11-26

Setup: disposable `gitlab/gitlab-ce:latest` in Docker, bound to `127.0.0.1:8443` only, `--memory 6g`,
cores 12-23, HTTPS with a throw-away local CA (client trust via `SSL_CERT_FILE` / `GIT_SSL_CAINFO`).
User `rustdev` and an `api`/`read_repository`/`write_repository` personal access token created with
`gitlab-rails runner`. Container, volumes, image, CA/token files and the IDE test config were removed
afterwards; the token the UI stored in the session keyring was deleted through Settings › Remove.

## Forge and Git code paths (rustphp-vcs, real network)
New opt-in test `configured_gitlab_live::gitlab_account_share_clone_merge_requests_reviews_pipelines_and_issues`
(`RUSTPHP_GITLAB_ADMITTED=1 RUSTPHP_GITLAB_URL=… RUSTPHP_GITLAB_TOKEN=…`): PASS against the live server.
- Account: `/user` identity as the Add-token flow reads it (`rustdev`, #2).
- Share Project: `CreateRepository` → clone URL stays on the server; initial commit and branch pushed with
  the IDE's session-only `http.<origin>/.extraheader` (`oauth2:<token>` Basic).
- Get from VCS: HTTPS clone with the same header.
- Merge requests: create (labels), list (open, head/base/author), details (diff files, commits).
- Reviews: general comment, positioned inline comment, draft review (draft_notes) shown as PENDING, submitted
  with approval → inline notes, issue comment and APPROVED review read back; no pending draft left.
- CI status: MR pipeline from `.gitlab-ci.yml` reported (`Pipeline N`, `pending` — no runner registered).
- Issues: issue search by text (Tasks & Contexts), `issue_spent_time` → `time_stats.total_time_spent` = 900.
- Links: `file_url` `…/-/blob/main/src/Greeter.php#L2-L4` → HTTP 200.
- Merge: MR merged.

## Bugs found and fixed
- **Merge failed (422 "Branch cannot be merged")** whenever the commit message was left empty: the adapter
  always sent `merge_commit_message: ""`, which GitLab rejects (reproduced with curl on a mergeable MR).
  Now a message is sent only when a title/message was written (title + blank line + body; `squash_commit_message`
  for squash). Fixture test `gitlab_merge_sends_a_commit_message_only_when_one_was_written`. (27dac94a)
- Pull Requests panel linked GitLab MRs as "View PR on GitHub" → "View merge request on GitLab" for GitLab
  accounts; removed a stray "… Space is discontinued." label left by the project rename. (a39c75e2)
- Test-side only: GitLab registers pushed branches asynchronously; the live test waits for the branch before
  creating the MR (creating it instantly returned `source_branch does not exist`).

## UI (Xvfb via scripts/smoke.sh, screenshots inspected)
- Settings › Version Control › GitHub: server `https://localhost:8443`, provider "GitLab adapter", token,
  "Log in with Token" → account `rustdev — https://localhost:8443` saved; token not in settings.json
  (stored in the configured password safe).
- A new IDE process on a project cloned from the server: Pull Requests window picks the account and detects
  `rustdev/rustphp-live-…` from the remote; Load / Refresh lists `#2 Document the project — rustdev`;
  opening it shows `feature/ui → main · open` with Commits, Files / Inline comments, Timeline / Reviews,
  Checks / Actions tabs.
- Remove account → settings list empty and the keyring holds no entry for the server.

Not covered: GitHub live flows (no account); a CI runner (pipeline status verified as `pending` only).
