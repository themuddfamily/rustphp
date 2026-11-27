//! Source fixtures only: no PHP/application/server execution.
use super::*;
use crate::plain_path::CanonicalizePlain as _;
fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}
fn fixture() -> (tempfile::TempDir, Request) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize_plain().unwrap();
    let source = r"<?php namespace App;function index(){return \view('home');}";
    write(
        &root,
        "composer.json",
        r#"{"require":{"laravel/framework":"*"}}"#,
    );
    write(&root, "Controller.php", source);
    write(&root, "resources/views/home.blade.php", "home");
    let mut index = crate::php_index::PhpIndexService::default();
    index.sync(Some(&root), std::iter::empty());
    let deadline = Instant::now() + Duration::from_secs(20);
    while index.current().is_none() {
        index.maintain(&root.join(".rustphp/cache"));
        assert!(Instant::now() < deadline, "bounded fixture PHP index");
        std::thread::yield_now();
    }
    let doc = rustphp_text::Document::new(source);
    let path = root.join("Controller.php");
    let stamp = Stamp {
        root: root.clone(),
        session: 1,
        document: doc.identity(),
        version: doc.version(),
        path: path.clone(),
        offset: TextSize::new(source.find("index()").unwrap() as u32),
        index: index.generation(),
        files: 1,
        fs: 0,
        model_helpers: None,
        documents: vec![(doc.identity(), doc.version(), Some(path.clone()))],
    };
    (
        dir,
        Request {
            stamp,
            index: index.current().unwrap(),
            overlays: Arc::new(BTreeMap::from([(path, Arc::from(source))])),
        },
    )
}
#[test]
fn worker_captures_view_targets_and_rejects_new_deleted_or_unsaved_evidence_for_selection() {
    let (_dir, request) = fixture();
    let progress = ProgressReporter::new();
    let baseline = capture(&request, &progress).unwrap();
    assert_eq!(baseline.hits.len(), 1);
    assert!(baseline.hits[0].location.path.ends_with("home.blade.php"));
    write(
        &request.stamp.root,
        "resources/views/added.blade.php",
        "new file",
    );
    let added = capture(&request, &progress).unwrap();
    assert_eq!(added.hits, baseline.hits);
    assert!(
        !added.same_evidence(&baseline),
        "selection must validate discovery beyond known files"
    );
    std::fs::remove_file(request.stamp.root.join("resources/views/home.blade.php")).unwrap();
    let deleted = capture(&request, &progress).unwrap();
    assert!(deleted.hits.is_empty());
    assert!(!deleted.same_evidence(&baseline));
    let mut edited = request.clone();
    let mut overlays = edited.overlays.as_ref().clone();
    overlays.insert(
        request.stamp.path.clone(),
        Arc::from(r"<?php namespace App;function index(){return \view('added');}"),
    );
    edited.overlays = Arc::new(overlays);
    edited.stamp.version += 1;
    let unsaved = capture(&edited, &progress).unwrap();
    assert_eq!(unsaved.hits.len(), 1);
    assert!(unsaved.hits[0].location.path.ends_with("added.blade.php"));
    assert!(!unsaved.same_evidence(&baseline));
    assert!(!edited.same(&request));
}
#[test]
fn malformed_settings_cancellation_and_owner_replacement_do_not_publish_fallback_guesses() {
    let (_dir, request) = fixture();
    write(&request.stamp.root, ".rustphp/twig.json", "{");
    assert!(capture(&request, &ProgressReporter::new()).is_err());
    let progress = ProgressReporter::new();
    progress.token().cancel();
    assert!(matches!(
        capture(&request, &progress),
        Err(TaskError::Cancelled)
    ));
    let mut changed = request.clone();
    changed.stamp.session += 1;
    assert!(!request.same(&changed));
    changed = request.clone();
    changed.stamp.fs += 1;
    assert!(!request.same(&changed));
    changed = request.clone();
    changed.stamp.documents.clear();
    assert!(!request.same(&changed));
}
#[test]
fn explicit_external_template_root_discovery_is_contained_and_source_capture_is_bounded() {
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "external/page.twig", "page");
    let files = walk(
        &root.path().join("external"),
        &[".twig"],
        &CancellationToken::new(),
    )
    .unwrap();
    assert_eq!(files, [root.path().join("external/page.twig")]);
    let memory = MemorySource::new();
    let source = Captured {
        base: Arc::new(MemorySource::new()),
        overlays: Arc::new(BTreeMap::new()),
        memory,
        reads: Mutex::new(BTreeMap::new()),
        cancel: CancellationToken::new(),
        deadline: Instant::now() + Duration::from_secs(1),
        failed: AtomicBool::new(false),
    };
    assert_eq!(source.checked(&files[0]).unwrap().as_ref(), "page");
    assert!(source.reads.lock().unwrap().contains_key(&files[0]));
}
