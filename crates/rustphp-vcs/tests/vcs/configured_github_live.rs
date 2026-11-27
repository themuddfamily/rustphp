//! Live GitHub acceptance through the IDE's forge and Git code paths.
//!
//! Opt-in only, against an account whose owner approved it. The test creates ONE
//! private throwaway repository (`RUSTPHP_GITHUB_REPOSITORY`, which must not
//! exist yet), a branch, a pull request with review comments, an issue and a
//! secret gist, merges the pull request, then deletes the gist and the
//! repository (archiving it when the token may not delete repositories). It
//! touches nothing else. The token comes from the environment only and is never
//! printed.
//!
//! ```text
//! RUSTPHP_GITHUB_ADMITTED=1 RUSTPHP_GITHUB_REPOSITORY=rustphp-acceptance-20261127 \
//! RUSTPHP_GITHUB_TOKEN="$(gh auth token)" \
//! cargo test -p rustphp-vcs --test vcs -- --ignored --nocapture configured_github_live::
//! ```
#![cfg(unix)]

use base64::Engine as _;
use rustphp_core::CancellationToken;
use rustphp_settings::github::Provider;
use rustphp_vcs::github::{
    Client, HttpTransport, InlineComment, NewPull, Operation, Repository, Request, Search, Server,
    User,
};
use rustphp_vcs::GitRepo;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("explicit {name} required"))
}

fn git(root: &Path, args: &[&str]) {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    if let Err(error) = GitRepo::run_git_cancellable(root, &args, &CancellationToken::new()) {
        panic!("git {}: {error}", args[0]);
    }
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Polls `check` until it returns `Some` (search indexes are eventually consistent).
fn eventually<T>(what: &str, seconds: u64, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(Instant::now() < deadline, "{what} never became visible");
        std::thread::sleep(Duration::from_secs(3));
    }
}

#[test]
#[ignore = "requires RUSTPHP_GITHUB_ADMITTED=1, the owner's approval, RUSTPHP_GITHUB_TOKEN and a new RUSTPHP_GITHUB_REPOSITORY name"]
fn github_account_share_clone_pull_request_reviews_issue_gist_merge_and_cleanup() {
    assert_eq!(std::env::var("RUSTPHP_GITHUB_ADMITTED").as_deref(), Ok("1"));
    let name = required("RUSTPHP_GITHUB_REPOSITORY");
    assert!(
        name.starts_with("rustphp-acceptance-") && !name.contains('/'),
        "only a throwaway rustphp-acceptance-* repository may be used"
    );
    let token = required("RUSTPHP_GITHUB_TOKEN");
    let cancel = CancellationToken::new();
    let server = Server::new("https://github.com", Provider::GitHub).unwrap();
    assert_eq!(server.api, "https://api.github.com");
    let client = Client::new(server.clone(), token.clone(), HttpTransport);

    // Account setup: the IDE reads /user and requires an identity.
    let user: User =
        serde_json::from_value(client.send(&Request::read("/user"), &cancel).unwrap().value)
            .unwrap();
    assert!(user.id != 0 && !user.login.is_empty());
    let full = format!("{}/{name}", user.login);
    println!("account: {}", user.login);

    // The repository must not exist: never touch an existing one.
    assert!(
        client
            .send(&Request::read(format!("/repos/{full}")), &cancel)
            .is_err(),
        "{full} already exists; refusing to touch it"
    );

    // Share Project: a PRIVATE repository.
    let created = client
        .execute(
            "",
            &Operation::CreateRepository {
                name: name.clone(),
                description: "RustPHP live acceptance (throwaway)".into(),
                private: true,
                organization: String::new(),
            },
            &cancel,
        )
        .unwrap();
    let repository: Repository = serde_json::from_value(created).unwrap();
    assert_eq!(repository.full_name, full);
    assert!(repository.private, "the repository must be private");
    println!("created private {full}");

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        exercise(&client, &server, &token, &full, &repository, &cancel)
    }));

    // Cleanup runs whatever happened above.
    let removed = client.send(
        &Request::write("DELETE", format!("/repos/{full}"), json!(null)),
        &cancel,
    );
    match removed {
        Ok(_) => println!("deleted {full}"),
        Err(error) => {
            println!("could not delete {full} ({error}); archiving it");
            let archived = client
                .send(
                    &Request::write("PATCH", format!("/repos/{full}"), json!({"archived":true})),
                    &cancel,
                )
                .map(|response| response.value["archived"] == true);
            println!("archived: {archived:?} (delete manually: needs the delete_repo scope)");
        }
    }
    rustphp_vcs::policy::github_authorization_for(&server.web, String::new()).unwrap();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn exercise(
    client: &Client,
    server: &Server,
    token: &str,
    full: &str,
    repository: &Repository,
    cancel: &CancellationToken,
) {
    // Push with the session-only header the IDE installs for the account.
    let encoded =
        base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
    rustphp_vcs::policy::github_authorization_for(
        &server.web,
        format!("Authorization: Basic {encoded}"),
    )
    .unwrap();
    let work = tempfile::tempdir().unwrap();
    let root = work.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let repo = GitRepo::init(&root).unwrap();
    git(&root, &["config", "user.name", "RustPHP Live"]);
    git(&root, &["config", "user.email", "live@example.invalid"]);
    git(&root, &["checkout", "-b", "main"]);
    write(
        &root,
        "src/Greeter.php",
        "<?php\nfunction greet(): string\n{\n    return 'Hello';\n}\n",
    );
    repo.commit(&[root.join("src/Greeter.php")], "Initial commit", false)
        .unwrap();
    repo.add_remote("origin", &repository.clone_url).unwrap();
    git(
        &root,
        &["push", "-u", "origin", "refs/heads/main:refs/heads/main"],
    );
    git(&root, &["checkout", "-b", "feature/greeting"]);
    write(
        &root,
        "src/Greeter.php",
        "<?php\nfunction greet(string $name): string\n{\n    return \"Hello, {$name}!\";\n}\n",
    );
    repo.commit(&[root.join("src/Greeter.php")], "Greet by name", false)
        .unwrap();
    git(
        &root,
        &[
            "push",
            "-u",
            "origin",
            "refs/heads/feature/greeting:refs/heads/feature/greeting",
        ],
    );

    // Get from VCS: clone the private repository back.
    let clone = work.path().join("clone");
    git(
        work.path(),
        &[
            "clone",
            "--branch",
            "main",
            &repository.clone_url,
            clone.to_str().unwrap(),
        ],
    );
    assert!(std::fs::read_to_string(clone.join("src/Greeter.php"))
        .unwrap()
        .contains("return 'Hello';"));
    println!("pushed and cloned");

    // Pull request: create, list (search API), details.
    let created = client
        .execute(
            full,
            &Operation::CreatePull(NewPull {
                title: "Greet by name".into(),
                body: "Adds a name parameter.".into(),
                head: "feature/greeting".into(),
                base: "main".into(),
                ..Default::default()
            }),
            cancel,
        )
        .unwrap();
    let number = created["number"].as_u64().expect("pull request number");
    let listed = eventually("the pull request in search", 180, || {
        client
            .pulls(
                full,
                &Search {
                    state: "open".into(),
                    ..Default::default()
                },
                cancel,
            )
            .ok()?
            .into_iter()
            .find(|pull| pull.number == number)
    });
    assert_eq!(listed.title, "Greet by name");
    let details = eventually("the pull request diff", 90, || {
        let details = client.details(full, number, cancel).ok()?;
        (!details.files.is_empty() && !details.pull.head.sha.is_empty()).then_some(details)
    });
    assert_eq!(details.files[0].filename, "src/Greeter.php");
    assert!(details
        .commits
        .iter()
        .any(|c| c.commit.message.starts_with("Greet by name")));
    let sha = details.pull.head.sha.clone();
    println!("pull request #{number} listed with diff");

    // Reviews: general comment, inline comment, pending review submitted as a comment.
    client
        .execute(
            full,
            &Operation::Comment {
                number,
                body: "Looks good overall.".into(),
            },
            cancel,
        )
        .unwrap();
    client
        .execute(
            full,
            &Operation::InlineComment {
                number,
                comment: InlineComment {
                    path: "src/Greeter.php".into(),
                    line: 4,
                    side: "RIGHT".into(),
                    body: "Interpolation reads well.".into(),
                },
                sha: sha.clone(),
                reply_to: None,
            },
            cancel,
        )
        .unwrap();
    let pending = client
        .execute(
            full,
            &Operation::Review {
                number,
                sha: sha.clone(),
                body: String::new(),
                event: String::new(),
                comments: vec![InlineComment {
                    path: "src/Greeter.php".into(),
                    line: 2,
                    side: "RIGHT".into(),
                    body: "Consider a default name.".into(),
                }],
            },
            cancel,
        )
        .unwrap();
    assert_eq!(pending["state"], "PENDING");
    let review = pending["id"].as_u64().unwrap();
    client
        .execute(
            full,
            &Operation::SubmitReview {
                number,
                review,
                event: "COMMENT".into(),
                body: "Reviewed.".into(),
            },
            cancel,
        )
        .unwrap();
    let reviewed = client.details(full, number, cancel).unwrap();
    let inline: Vec<_> = reviewed.comments.iter().map(|c| c.body.as_str()).collect();
    assert!(
        inline.contains(&"Interpolation reads well.")
            && inline.contains(&"Consider a default name."),
        "{inline:?}"
    );
    assert!(reviewed
        .issue_comments
        .iter()
        .any(|c| c.body == "Looks good overall."));
    assert!(reviewed.reviews.iter().any(|r| r.state == "COMMENTED"));
    println!("review comments read back");

    // Issue: create, find through search, link.
    let issue = client
        .send(
            &Request::write(
                "POST",
                format!("/repos/{full}/issues"),
                json!({"title":"Greeting needs i18n","body":"Translate the greeting."}),
            ),
            cancel,
        )
        .unwrap()
        .value;
    let issue_number = issue["number"].as_u64().unwrap();
    let found = eventually("the issue in search", 180, || {
        client
            .issues(full, "i18n", cancel)
            .ok()?
            .into_iter()
            .find(|found| found.number == issue_number)
    });
    assert_eq!(
        found.html_url,
        format!("https://github.com/{full}/issues/{issue_number}")
    );
    let link = server.file_url(full, "main", "src/Greeter.php", Some(2), Some(4));
    assert_eq!(
        link,
        format!("https://github.com/{full}/blob/main/src/Greeter.php#L2-L4")
    );
    println!("issue #{issue_number} found; links resolve to the repository");

    // A SECRET gist, then deleted.
    let gist = client
        .execute(
            "",
            &Operation::CreateGist {
                description: "RustPHP live acceptance (throwaway)".into(),
                public: false,
                files: BTreeMap::from([(
                    "greeter.php".to_string(),
                    "<?php echo 'hi';\n".to_string(),
                )]),
            },
            cancel,
        )
        .unwrap();
    assert_eq!(gist["public"], false, "the gist must be secret");
    let gist_id = gist["id"].as_str().unwrap().to_owned();
    client
        .send(
            &Request::write("DELETE", format!("/gists/{gist_id}"), json!(null)),
            cancel,
        )
        .unwrap();
    assert!(client
        .send(&Request::read(format!("/gists/{gist_id}")), cancel)
        .is_err());
    println!("secret gist created and deleted");

    // Merge with the IDE's defaults (no custom title or message).
    let merged = client
        .execute(
            full,
            &Operation::Merge {
                number,
                sha,
                method: "merge".into(),
                title: String::new(),
                message: String::new(),
            },
            cancel,
        )
        .unwrap();
    assert_eq!(merged["merged"], true, "{merged}");
    println!("merged #{number}");
}
