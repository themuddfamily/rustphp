//! Unexecuted native worker/action evidence fixtures. No Magento/PHP processes.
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
    let source="<?php namespace App; class ParentType {} class Target extends ParentType {} class Audit {}";
    write(&root, "Target.php", source);
    write(&root, "composer.json", "{}");
    write(
        &root,
        "etc/module.xml",
        "<config><module name='App_Module'/></config>",
    );
    write(
        &root,
        "app/etc/config.php",
        "<?php return ['modules'=>['App_Module'=>1]];",
    );
    write(&root,"etc/di.xml","<config><type name='App\\ParentType'><plugin name='audit' type='App\\Audit'/></type></config>");
    write(&root,"etc/frontend/di.xml","<config><type name='App\\ParentType'><plugin name='audit' disabled='true'/></type></config>");
    let mut settings = CmsSettings::default();
    settings.magento.enabled = Some(true);
    settings.save(&root).unwrap();
    let mut service = crate::php_index::PhpIndexService::default();
    service.sync(Some(&root), std::iter::empty());
    let deadline = Instant::now() + Duration::from_secs(20);
    while service.current().is_none() {
        service.maintain(&root.join(".rustphp/index-cache"));
        assert!(Instant::now() < deadline, "fixture PHP source index");
        std::thread::yield_now();
    }
    let document = rustphp_text::Document::new(source);
    let path = root.join("Target.php");
    let request = Request {
        key: Key {
            root,
            session: 1,
            path: path.clone(),
            document: document.identity(),
            version: document.version(),
            index: service.generation(),
            files: 1,
            content: 1,
            settings,
            buffers: vec![],
        },
        index: service.current().unwrap(),
        source: Arc::from(source),
        overlays: Arc::from(vec![(path, source.into())]),
    };
    (dir, request)
}
#[test]
fn fresh_action_capture_detects_additions_deletions_overlay_changes_and_disabled_areas() {
    let (_dir, request) = fixture();
    let progress = ProgressReporter::new();
    let original = compute(&request, &progress).unwrap();
    let target = TextSize::new(request.source.find("Target").unwrap() as u32);
    let links = original.links(target).unwrap();
    assert!(
        links
            .iter()
            .any(|l| l.area == "frontend"
                && matches!(l.kind, di::Kind::Plugin { disabled: true, .. }))
    );
    assert!(links
        .iter()
        .all(|l| l.certain && l.module.as_deref() == Some("App_Module")));
    for link in links {
        assert!(link
            .baseline
            .get(usize::from(link.location.range.start())..usize::from(link.location.range.end()))
            .is_some());
    }
    // Existing Snapshot::is_current sees no change to known files. Full discovery
    // still sees the newly added area declaration, so neither popup nor selection
    // can navigate under the old evidence.
    write(
        &request.key.root,
        "etc/adminhtml/di.xml",
        "<config><preference for='App\\Target' type='App\\Audit'/></config>",
    );
    assert!(original
        .snapshot
        .is_current(|p| captured_source(&request, p).ok().map(|s| s.to_string())));
    let added = compute(&request, &progress).unwrap();
    assert!(!original.same_evidence(&added));
    assert!(added
        .links(target)
        .unwrap()
        .iter()
        .any(|l| l.area == "adminhtml" && matches!(l.kind, di::Kind::Preference)));
    std::fs::remove_file(request.key.root.join("etc/frontend/di.xml")).unwrap();
    let deleted = compute(&request, &progress).unwrap();
    assert!(!added.same_evidence(&deleted));
    assert!(deleted
        .links(target)
        .unwrap()
        .iter()
        .all(|l| l.area != "frontend"));
    let mut edited = request.clone();
    let mut overlays = edited.overlays.to_vec();
    overlays.push((request.key.root.join("etc/di.xml"),"<config><type name='App\\ParentType'><plugin name='audit' type='App\\Audit' disabled='true'/></type></config>".into()));
    edited.overlays = Arc::from(overlays);
    let unsaved = compute(&edited, &progress).unwrap();
    assert!(!deleted.same_evidence(&unsaved));
    assert!(unsaved.links(target).unwrap().iter().all(|l| matches!(
        l.kind,
        di::Kind::Plugin { disabled: true, .. }
    ) || matches!(
        l.kind,
        di::Kind::Preference
    )));
    // Saved Settings admission changes are also evidence, even if UI cached its
    // previous enable flag. No plugin execution or source parsing can re-enable it.
    let mut settings = request.key.settings.clone();
    settings.magento.enabled = Some(false);
    settings.save(&request.key.root).unwrap();
    let disabled = compute(&request, &progress).unwrap();
    assert!(disabled.markers.is_empty());
    assert!(!original.same_evidence(&disabled));
}
#[test]
fn canceled_worker_and_superseded_owner_never_keep_popup_or_spawn_second_worker() {
    let (_dir, request) = fixture();
    let progress = ProgressReporter::new();
    progress.token().cancel();
    assert!(matches!(
        compute(&request, &progress),
        Err(TaskError::Cancelled)
    ));
    let result = Arc::new(compute(&request, &ProgressReporter::new()).unwrap());
    let offset = TextSize::new(request.source.find("Target").unwrap() as u32);
    let mut state = State::default();
    state.published = Some((request.clone(), result.clone()));
    state.popup = Some(Popup {
        request: request.clone(),
        result: result.clone(),
        offset,
    });
    let mut different = request.clone();
    different.key.session += 1;
    assert!(!request.matches(&different));
    different = request.clone();
    different.key.content += 1;
    assert!(!request.matches(&different));
    different = request.clone();
    different.key.version += 1;
    assert!(!request.matches(&different));
    state.schedule(
        request.clone(),
        Purpose::Popup {
            offset,
            baseline: result,
        },
    );
    let first = state.job.as_ref().unwrap().handle.is_cancelled();
    assert!(!first);
    state.schedule(different.clone(), Purpose::Publish);
    assert!(state.job.as_ref().unwrap().handle.is_cancelled());
    assert!(state.queued.as_ref().unwrap().0.matches(&different));
    assert!(state.job.as_ref().unwrap().request.matches(&request));
    state.sync(None);
    assert!(state.published.is_none());
    assert!(state.popup.is_none());
    assert!(state.queued.is_none());
    assert!(state.job.as_ref().unwrap().handle.is_cancelled());
}
#[test]
fn watcher_access_does_not_invalidate_but_add_delete_and_manual_rescan_do() {
    let mut state = State::default();
    let before = state.content;
    state.note_fs_event(&notify::Event::new(notify::EventKind::Access(
        notify::event::AccessKind::Any,
    )));
    assert_eq!(state.content, before);
    state.note_fs_event(&notify::Event::new(notify::EventKind::Create(
        notify::event::CreateKind::Folder,
    )));
    assert_ne!(state.content, before);
    let before = state.content;
    state.note_rescan();
    assert_ne!(state.content, before);
}
