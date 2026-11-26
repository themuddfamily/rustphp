//! Live GitLab acceptance through the IDE's forge and Git code paths.
//!
//! Opt-in only: a disposable self-hosted GitLab (HTTPS, trusted through
//! `SSL_CERT_FILE` / `GIT_SSL_CAINFO`) and a personal access token with `api`
//! scope. Never point it at an account that matters: it creates a project,
//! merge request, notes, an issue and merges.
//!
//! ```text
//! RUSTPHP_GITLAB_ADMITTED=1 RUSTPHP_GITLAB_URL=https://localhost:8443 \
//! RUSTPHP_GITLAB_TOKEN=glpat-… SSL_CERT_FILE=ca.crt GIT_SSL_CAINFO=ca.crt \
//! cargo test -p rustphp-vcs --test vcs -- --ignored --nocapture configured_gitlab_live::
//! ```
#![cfg(unix)]

use rustphp_core::CancellationToken;
use rustphp_settings::github::Provider;
use rustphp_vcs::github::{
    Client, HttpTransport, InlineComment, NewPull, Operation, Repository, Request, Search, Server,
    User,
};
use rustphp_vcs::GitRepo;
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

fn required(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("explicit {name} required"))
}

fn git(root: &Path, args: &[&str]) -> String {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    GitRepo::run_git_cancellable(root, &args, &CancellationToken::new())
        .unwrap_or_else(|error| panic!("git {args:?}: {error}"))
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
#[ignore = "requires RUSTPHP_GITLAB_ADMITTED=1, a disposable GitLab (RUSTPHP_GITLAB_URL) and an api-scoped RUSTPHP_GITLAB_TOKEN"]
fn gitlab_account_share_clone_merge_requests_reviews_pipelines_and_issues() {
    assert_eq!(std::env::var("RUSTPHP_GITLAB_ADMITTED").as_deref(), Ok("1"));
    let url = required("RUSTPHP_GITLAB_URL");
    let token = required("RUSTPHP_GITLAB_TOKEN");
    let cancel = CancellationToken::new();
    let server = Server::new(&url, Provider::GitLab).unwrap();
    assert_eq!(server.api, format!("{}/api/v4", server.web));
    let client = Client::new(server.clone(), token.clone(), HttpTransport);

    // Account setup (Settings › Version Control › GitHub/GitLab › Add token):
    // the IDE reads /user and requires an identity.
    let user: User =
        serde_json::from_value(client.send(&Request::read("/user"), &cancel).unwrap().value)
            .unwrap();
    assert!(user.id != 0 && !user.login.is_empty(), "{user:?}");
    println!("account: {} (#{})", user.login, user.id);

    // Share Project: create the repository, then publish a local project to it.
    let name = format!("rustphp-live-{}", std::process::id());
    let created = client
        .execute(
            "",
            &Operation::CreateRepository {
                name: name.clone(),
                description: "RustPHP live acceptance".into(),
                private: false,
                organization: String::new(),
            },
            &cancel,
        )
        .unwrap();
    let repository: Repository = serde_json::from_value(created).unwrap();
    let full = repository.full_name.clone();
    assert_eq!(full, format!("{}/{name}", user.login));
    assert_eq!(
        server.remote_repository(&repository.clone_url).as_deref(),
        Some(full.as_str()),
        "clone URL stays on the selected server: {}",
        repository.clone_url
    );
    println!("shared: {} -> {}", full, repository.html_url);

    // Git over HTTPS with the session-only header the IDE installs for the account.
    let header = format!(
        "Authorization: Basic {}",
        base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            format!("oauth2:{token}"),
        )
    );
    rustphp_vcs::policy::github_authorization_for(&server.web, header).unwrap();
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
    write(
        &root,
        ".gitlab-ci.yml",
        "test:\n  script:\n    - php -l src/Greeter.php\n",
    );
    repo.commit(
        &[root.join("src/Greeter.php"), root.join(".gitlab-ci.yml")],
        "Initial commit",
        false,
    )
    .unwrap();
    repo.add_remote("origin", &repository.clone_url).unwrap();
    git(
        &root,
        &["push", "-u", "origin", "refs/heads/main:refs/heads/main"],
    );

    // A feature branch for the merge request.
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

    // Get from VCS: clone the shared project back with the same session header.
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

    // GitLab registers pushed branches asynchronously: wait until the API lists
    // the feature branch, as a user creating the MR after pushing would.
    let branches = format!(
        "/projects/{}/repository/branches/{}",
        rustphp_vcs::github::encode(&full),
        rustphp_vcs::github::encode("feature/greeting")
    );
    let deadline = Instant::now() + Duration::from_secs(60);
    while client.send(&Request::read(&branches), &cancel).is_err() {
        assert!(
            Instant::now() < deadline,
            "the pushed branch never appeared"
        );
        std::thread::sleep(Duration::from_secs(1));
    }

    // Merge requests: create, list, details.
    let created = client
        .execute(
            &full,
            &Operation::CreatePull(NewPull {
                title: "Greet by name".into(),
                body: "Adds a name parameter.".into(),
                head: "feature/greeting".into(),
                base: "main".into(),
                labels: vec!["enhancement".into()],
                ..Default::default()
            }),
            &cancel,
        )
        .unwrap();
    let number = created["number"]
        .as_u64()
        .or_else(|| created["iid"].as_u64())
        .unwrap_or_else(|| panic!("no MR number in {created}"));
    let open = client
        .pulls(
            &full,
            &Search {
                state: "open".into(),
                ..Default::default()
            },
            &cancel,
        )
        .unwrap();
    let listed = open
        .iter()
        .find(|pull| pull.number == number)
        .expect("the new MR is listed as open");
    assert_eq!(
        (listed.head.name.as_str(), listed.base.name.as_str()),
        ("feature/greeting", "main")
    );
    assert_eq!(listed.user.login, user.login);

    // Wait until GitLab has computed the diff (diff_refs) for positioned notes.
    let deadline = Instant::now() + Duration::from_secs(90);
    let details = loop {
        let details = client.details(&full, number, &cancel).unwrap();
        if !details.files.is_empty() && !details.pull.head.sha.is_empty() {
            break details;
        }
        assert!(Instant::now() < deadline, "MR diff never became available");
        std::thread::sleep(Duration::from_secs(2));
    };
    assert_eq!(details.files[0].filename, "src/Greeter.php");
    assert!(details
        .commits
        .iter()
        .any(|c| c.commit.message.starts_with("Greet by name")));
    let sha = details.pull.head.sha.clone();

    // Review: a general comment, an inline comment and a draft review published with approval.
    client
        .execute(
            &full,
            &Operation::Comment {
                number,
                body: "Looks good overall.".into(),
            },
            &cancel,
        )
        .unwrap();
    client
        .execute(
            &full,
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
            &cancel,
        )
        .unwrap();
    client
        .execute(
            &full,
            &Operation::Review {
                number,
                sha: sha.clone(),
                body: String::new(),
                event: String::new(),
                comments: vec![InlineComment {
                    path: "src/Greeter.php".into(),
                    line: 2,
                    side: "RIGHT".into(),
                    body: "Draft: consider a default name.".into(),
                }],
            },
            &cancel,
        )
        .unwrap();
    let pending = client.details(&full, number, &cancel).unwrap();
    let draft = pending
        .reviews
        .iter()
        .find(|review| review.state == "PENDING")
        .expect("the draft review is pending");
    client
        .execute(
            &full,
            &Operation::SubmitReview {
                number,
                review: draft.id,
                event: "APPROVE".into(),
                body: "Approved after review.".into(),
            },
            &cancel,
        )
        .unwrap();
    let reviewed = client.details(&full, number, &cancel).unwrap();
    let inline: Vec<_> = reviewed
        .comments
        .iter()
        .map(|c| (c.path.as_deref().unwrap_or_default(), c.body.as_str()))
        .collect();
    assert!(
        inline.contains(&("src/Greeter.php", "Interpolation reads well."))
            && inline.contains(&("src/Greeter.php", "Draft: consider a default name.")),
        "{inline:?}"
    );
    assert!(reviewed
        .issue_comments
        .iter()
        .any(|c| c.body == "Looks good overall."));
    assert!(
        reviewed
            .reviews
            .iter()
            .any(|r| r.state == "APPROVED" && r.user.login == user.login),
        "{:?}",
        reviewed.reviews
    );
    assert!(!reviewed.reviews.iter().any(|r| r.state == "PENDING"));

    // CI status: the MR pipeline from .gitlab-ci.yml (no runner: it stays pending).
    let deadline = Instant::now() + Duration::from_secs(90);
    let checks = loop {
        let details = client.details(&full, number, &cancel).unwrap();
        if !details.checks.is_empty() {
            break details.checks;
        }
        if Instant::now() > deadline {
            break Vec::new();
        }
        std::thread::sleep(Duration::from_secs(3));
    };
    println!(
        "pipelines: {:?}",
        checks
            .iter()
            .map(|c| (&c.name, &c.status))
            .collect::<Vec<_>>()
    );
    assert!(!checks.is_empty(), "the MR pipeline is reported");
    assert!(checks
        .iter()
        .all(|c| !c.status.is_empty() && c.html_url.starts_with(&server.web)));

    // Issues (Tasks and Contexts): create one, find it, log time on it.
    let issue = client
        .send(
            &Request::write(
                "POST",
                format!("/projects/{}/issues", rustphp_vcs::github::encode(&full)),
                json!({"title":"Greeting needs i18n","description":"Translate the greeting."}),
            ),
            &cancel,
        )
        .unwrap()
        .value;
    let iid = issue["iid"].as_u64().unwrap();
    let found = client.issues(&full, "i18n", &cancel).unwrap();
    let found = found
        .iter()
        .find(|issue| issue.number == iid)
        .expect("issue search finds the new issue");
    assert!(
        found.html_url.starts_with(&server.web),
        "{}",
        found.html_url
    );
    client
        .issue_spent_time(&full, iid, 900, "Investigated", &cancel)
        .unwrap();
    let timed = client
        .send(
            &Request::read(format!(
                "/projects/{}/issues/{iid}/time_stats",
                rustphp_vcs::github::encode(&full)
            )),
            &cancel,
        )
        .unwrap()
        .value;
    assert_eq!(timed["total_time_spent"], 900);

    // Links: Open on GitLab / Copy link for a file line resolves on the server.
    let link = server.file_url(&full, "main", "src/Greeter.php", Some(2), Some(4));
    assert_eq!(
        link,
        format!("{}/{full}/-/blob/main/src/Greeter.php#L2-L4", server.web)
    );
    let status = rustphp_net::agent_builder(&link)
        .build()
        .get(link.split('#').next().unwrap())
        .call()
        .map(|response| response.status())
        .unwrap_or_else(|error| match error {
            ureq::Error::Status(code, _) => code,
            other => panic!("{link}: {other}"),
        });
    assert_eq!(status, 200, "{link}");

    // Merge the reviewed request.
    client
        .execute(
            &full,
            &Operation::Merge {
                number,
                sha,
                method: "merge".into(),
                title: String::new(),
                message: String::new(),
            },
            &cancel,
        )
        .unwrap();
    let merged = client.details(&full, number, &cancel).unwrap();
    assert!(merged.pull.merged, "{:?}", merged.pull.state);
    rustphp_vcs::policy::github_authorization_for(&server.web, String::new()).unwrap();
    println!("merged !{number} in {full}");
}
