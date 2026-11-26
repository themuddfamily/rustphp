//! Profiler regression fixtures. Execution is deferred to final verification.
use rustphp_run::profile::CallerRef;
use rustphp_run::profile_tools;
use rustphp_run::{FunctionStats, ProfileReport};
fn function(name: &str, line: usize, own: f64, total: f64) -> FunctionStats {
    FunctionStats {
        file: "/project/module.py".into(),
        name: name.into(),
        line,
        tottime: own,
        cumtime: total,
        ncalls: 2,
        primitive_calls: 1,
        ..Default::default()
    }
}
#[test]
fn recursion_is_bounded_and_comparison_matches_source_identity() {
    let mut recursive = function("same", 1, 1.0, 3.0);
    recursive.callers.push(CallerRef {
        file: recursive.file.clone(),
        line: 1,
        name: "same".into(),
        ncalls: 1,
        cumtime: 2.0,
        ..Default::default()
    });
    let report = ProfileReport {
        functions: vec![recursive, function("same", 9, 2.0, 2.0)],
        total_time: 3.0,
        ..Default::default()
    };
    let tree = profile_tools::call_tree(&report, Some(0), 30, 100);
    assert_eq!(tree.len(), 2);
    assert!(tree[1].recursive);
    let baseline = ProfileReport {
        functions: vec![function("same", 1, 0.5, 1.0)],
        ..Default::default()
    };
    let delta = profile_tools::compare(&report, &baseline);
    assert_eq!(delta.len(), 2);
    assert_eq!(
        delta
            .iter()
            .find(|delta| delta.function.line == 1)
            .unwrap()
            .own_delta,
        0.5
    );
    assert_eq!(
        delta
            .iter()
            .find(|delta| delta.function.line == 9)
            .unwrap()
            .calls_delta,
        2
    );
}
#[test]
fn svg_exports_vector_call_graph_with_escaped_labels() {
    let root = tempfile::tempdir().unwrap();
    let report = ProfileReport {
        functions: vec![function("<script>&name", 1, 0.1, 0.1)],
        total_time: 0.1,
        ..Default::default()
    };
    let path = root.path().join("graph.svg");
    profile_tools::export_svg(&report, None, &path).unwrap();
    let svg = std::fs::read_to_string(path).unwrap();
    assert!(svg.contains("&lt;script&gt;&amp;name"));
    assert!(!svg.contains("<script>"));
}
#[test]
#[cfg(feature = "python")]
fn saved_standard_pstats_roundtrip_through_selected_interpreter() {
    let Ok(python) = which::which(if cfg!(windows) { "python" } else { "python3" }) else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let report = ProfileReport {
        functions: vec![function("target", 7, 0.25, 0.5)],
        total_time: 0.25,
        total_calls: 2,
        ..Default::default()
    };
    let path = root.path().join("result.pstat");
    profile_tools::save_report(&report, &path, &python, root.path()).unwrap();
    let imported = profile_tools::import_report(&path, &python, root.path()).unwrap();
    let target = imported
        .functions
        .iter()
        .find(|function| function.name == "target")
        .unwrap();
    assert_eq!(target.ncalls, 2);
    assert_eq!(target.tottime, 0.25);
    assert_eq!(target.cumtime, 0.5);
}
#[test]
fn xhprof_json_import_is_native_and_old_reports_remain_compatible() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("snapshot.tideways.json");
    std::fs::write(&path, include_str!("../fixtures/php-xhprof.json")).unwrap();
    let missing_python = root.path().join("nonexistent-python");
    let report = profile_tools::import_report(&path, &missing_python, root.path()).unwrap();
    assert_eq!(report.engine, "xhprof");
    assert_eq!(report.raw_file.as_deref(), Some(path.as_path()));
    assert_eq!(
        profile_tools::call_tree(&report, None, 8, 100)
            .iter()
            .filter(|node| node.recursive)
            .count(),
        1
    );
    let saved = root.path().join("roundtrip.json");
    profile_tools::save_report(&report, &saved, &missing_python, root.path()).unwrap();
    assert_eq!(
        profile_tools::import_report(&saved, &missing_python, root.path())
            .unwrap()
            .functions[0]
            .peak_memory_bytes,
        report.functions[0].peak_memory_bytes
    );
    let legacy = root.path().join("legacy.json");
    std::fs::write(&legacy, r#"{"functions":[{"file":"~","line":0,"name":"old","ncalls":1,"primitive_calls":1,"tottime":0.0,"cumtime":0.0,"callers":[]}]}"#).unwrap();
    let previous = profile_tools::import_report(&legacy, &missing_python, root.path()).unwrap();
    assert_eq!(previous.functions[0].peak_memory_bytes, None);
    let invalid = root.path().join("unknown.json");
    std::fs::write(&invalid, "{}").unwrap();
    assert!(profile_tools::import_report(&invalid, &missing_python, root.path()).is_err());
}

#[test]
fn xhprof_json_rejects_oversized_input_without_running_python() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("too-big.xhprof.json");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(rustphp_run::php::xhprof::MAX_JSON_BYTES + 1)
        .unwrap();
    assert!(profile_tools::import_report(&path, root.path(), root.path()).is_err());
}

#[test]
fn serialized_xhprof_import_is_native_and_preserves_json_roundtrip() {
    let root = tempfile::tempdir().unwrap();
    let input = include_bytes!("../fixtures/php-xhprof-serialized.txt");
    let missing_python = root.path().join("nonexistent-python");
    for suffix in ["xhprof", "tideways.ser"] {
        let path = root.path().join(format!("snapshot.{suffix}"));
        std::fs::write(&path, input).unwrap();
        let report = profile_tools::import_report(&path, &missing_python, root.path()).unwrap();
        assert_eq!(report.engine, "xhprof");
        assert_eq!(report.raw_file.as_deref(), Some(path.as_path()));
        assert_eq!(report.elapsed, 0.01);
        let child = report
            .functions
            .iter()
            .find(|function| function.name == "App\\Café::go")
            .unwrap();
        assert_eq!(child.ncalls, 2);
        assert_eq!(child.peak_memory_bytes, Some(4096));
        let json = root.path().join("snapshot.json");
        profile_tools::save_report(&report, &json, &missing_python, root.path()).unwrap();
        assert_eq!(
            profile_tools::import_report(&json, &missing_python, root.path())
                .unwrap()
                .engine,
            "xhprof"
        );
    }
}

#[test]
fn real_php_serialize_output_imports_without_running_an_interpreter() {
    let Ok(php) = which::which("php") else {
        return;
    };
    let snapshot = std::process::Command::new(php)
        .args([
            "-r",
            "echo serialize(['main()' => ['ct' => 1, 'wt' => 10000, 'pmu' => 2048], 'main()==>Café::go' => ['ct' => 2, 'wt' => 3000, 'mu' => 100, 'pmu' => 4096]]);",
        ])
        .output()
        .unwrap();
    assert!(snapshot.status.success());
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("recorded.xhprof");
    std::fs::write(&path, snapshot.stdout).unwrap();
    let missing_python = root.path().join("nonexistent-python");
    let report = profile_tools::import_report(&path, &missing_python, root.path()).unwrap();
    assert_eq!(report.elapsed, 0.01);
    let child = report
        .functions
        .iter()
        .find(|function| function.name == "Café::go")
        .unwrap();
    assert_eq!(child.ncalls, 2);
    assert_eq!(child.total_memory_bytes, Some(100));
    assert_eq!(child.peak_memory_bytes, Some(4096));
}

#[test]
fn serialized_xhprof_import_rejects_oversize_without_executing_php_or_python() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("oversize.xhprof");
    std::fs::File::create(&path)
        .unwrap()
        .set_len(rustphp_run::php::xhprof_serialized::MAX_SERIALIZED_BYTES + 1)
        .unwrap();
    assert!(profile_tools::import_report(&path, root.path(), root.path()).is_err());
}

#[test]
fn sampling_and_thread_metadata_remain_distinct_from_call_counts() {
    let source=concat!("##rustphp-profile## {\"file\":\"/p/main.py\",\"line\":1,\"name\":\"run\",\"ncalls\":3}\n","##rustphp-profile## {\"event\":\"summary\",\"engine\":\"vmprof\",\"sampling\":true,\"total_calls\":3,\"threads\":[{\"id\":2,\"name\":\"worker\",\"total_time\":0.2,\"schedules\":4}]}\n");
    let report = rustphp_run::profile::load_json_lines(source).unwrap();
    assert!(report.sampling);
    assert_eq!(report.engine, "vmprof");
    assert_eq!(report.threads[0].name, "worker");
}

#[cfg(not(feature = "python"))]
#[test]
fn disabled_python_profile_operations_leave_native_reports_available() {
    let root = tempfile::tempdir().unwrap();
    let python = root.path().join("must-not-launch");
    let cfg = rustphp_project::config::RunConfig::for_script(&root.path().join("app.py"));
    let error = match rustphp_run::profile::run_with_profiler(1, &cfg, None, root.path()) {
        Ok(_) => panic!("disabled profiler started"),
        Err(error) => error,
    };
    assert_eq!(
        error.to_string(),
        "Python profiling requires the python feature"
    );
    let raw = root.path().join("snapshot.pstat");
    assert!(profile_tools::import_report(&raw, &python, root.path())
        .unwrap_err()
        .to_string()
        .contains("requires the python feature"));
    let report = ProfileReport {
        engine: "xdebug".into(),
        ..Default::default()
    };
    assert!(
        profile_tools::save_report(&report, &raw, &python, root.path())
            .unwrap_err()
            .to_string()
            .contains("requires the python feature")
    );
    assert!(!raw.exists());
    assert!(!root.path().join(".rustphp").exists());
    let json = root.path().join("native.json");
    profile_tools::save_report(&report, &json, &python, root.path()).unwrap();
    assert_eq!(
        profile_tools::import_report(&json, &python, root.path())
            .unwrap()
            .engine,
        "xdebug"
    );
}
