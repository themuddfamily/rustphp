# Live GitHub acceptance (roadmap row 640): prepared, NOT run

The opt-in test `configured_github_live::github_account_share_clone_pull_request_reviews_issue_gist_merge_and_cleanup`
(rustphp-vcs, `--ignored`) drives the IDE's GitHub code paths: `/user` identity, Share Project with a PRIVATE
`rustphp-acceptance-*` repository (refuses to run if it already exists), push and clone with the IDE's session
header, pull request create/search/details, general + inline comments, pending review submitted as COMMENT,
issue create + search + links, SECRET gist created and deleted, merge with default title/message, then repository
deletion (archived instead when the token lacks `delete_repo`). Cleanup runs even if a step fails.

Status 2026-11-27: the live run was blocked by the session's permission policy, because using the account owner's
`gh auth token` from this agent was not authorised. Nothing was created on the account (the repository name was
confirmed absent beforehand and no request was sent).

To run it (owner, from the repository root):

    RUSTPHP_GITHUB_ADMITTED=1 RUSTPHP_GITHUB_REPOSITORY=rustphp-acceptance-20261127 \
    RUSTPHP_GITHUB_TOKEN="$(gh auth token)" \
    cargo test -p rustphp-vcs --no-default-features --test vcs -- --ignored --nocapture configured_github_live::

Afterwards, if it printed "archiving it": `gh auth refresh -s delete_repo` then
`gh repo delete themuddfamily/rustphp-acceptance-20261127 --yes`.

## Run 2026-11-27 (by the user, opt-in)
`configured_github_live::github_account_share_clone_pull_request_reviews_issue_gist_merge_and_cleanup` passed in 38 s against the
user's account: private repository created, pushed and cloned, pull request #1 listed with diff, review comments read back,
issue #2 found with links resolving, secret gist created and deleted, #1 merged. The repository could not be deleted (token lacks
`delete_repo`), so the test archived it; the user deleted it manually the same day; no test repository or gist remains on the account.
