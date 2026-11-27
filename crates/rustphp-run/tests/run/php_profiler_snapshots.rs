//! Recorded php-spx, XHProf and Tideways-XHProf snapshots (see
//! `tests/fixtures/php-profilers/PROVENANCE.txt`) imported through the one
//! entry point the Profiler tool window and Tools › Analyze use, including a
//! project PHP server's path mappings.

use std::path::{Path, PathBuf};

use rustphp_run::php::snapshots;
use rustphp_run::profile::{ProfileReport, TimeMetric};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/php-profilers")
}

const SPX_KEY: &str = "spx-full-20261031_190852-2ec06ba967af-1-1804289383";

fn function<'a>(report: &'a ProfileReport, name: &str) -> &'a rustphp_run::profile::FunctionStats {
    report
        .functions
        .iter()
        .find(|f| f.name == name)
        .unwrap_or_else(|| panic!("{name} missing from {:?}", names(report)))
}

fn names(report: &ProfileReport) -> Vec<&str> {
    report.functions.iter().map(|f| f.name.as_str()).collect()
}

/// A project whose PHP server maps the container's `/work` onto the project.
fn project_with_servers(servers: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = rustphp_project::php::PhpProjectSettings::default();
    for (name, remote) in servers {
        settings.servers.push(rustphp_project::php::PhpServer {
            name: (*name).into(),
            host: "localhost".into(),
            port: 80,
            use_path_mappings: true,
            mappings: vec![("$PROJECT_DIR$".into(), (*remote).into())],
            ..Default::default()
        });
    }
    settings.save(dir.path()).unwrap();
    std::fs::copy(
        fixtures().join("profile_me.php"),
        dir.path().join("profile_me.php"),
    )
    .unwrap();
    dir
}

#[test]
fn spx_full_report_pair_opens_from_either_member_with_callgraph_and_memory() {
    let json = fixtures().join(format!("{SPX_KEY}.json"));
    let report = snapshots::import(&json).unwrap().unwrap();
    assert_eq!(report.engine, "spx");
    assert_eq!(report.time_metric, TimeMetric::Wall);
    assert!(report.has_timing() && report.has_callgraph());
    // The metadata's recorded_call_count must equal the replayed events.
    assert_eq!(report.total_calls, 1979);
    assert_eq!(report.elapsed, 3.133);
    let fib = function(&report, "App\\fib");
    assert_eq!(fib.ncalls, 1973);
    assert_eq!(fib.primitive_calls, 1);
    assert!(fib.callers.iter().any(|c| c.name == "App\\work"));
    assert!(fib.callers.iter().any(|c| c.name == "App\\fib"));
    assert!(fib.is_builtin(), "SPX symbols carry no source location");
    let greet = function(&report, "App\\Greeter::greet");
    assert_eq!(greet.ncalls, 3);
    // Only user functions are recorded, so greet's own and total deltas agree.
    assert_eq!(greet.total_memory_bytes, Some(384));
    assert_eq!(greet.own_memory_bytes, Some(384));
    let main = function(&report, "/work/profile_me.php");
    assert_eq!((main.file.as_str(), main.line), ("/work/profile_me.php", 1));
    assert!(main.cumtime >= function(&report, "App\\work").cumtime);
    let work = function(&report, "App\\work");
    assert_eq!(work.callers.len(), 1);
    assert_eq!(work.callers[0].file, "/work/profile_me.php");
    assert_eq!(
        report
            .metrics
            .iter()
            .map(|m| m.key.as_str())
            .collect::<Vec<_>>(),
        ["wt", "zm"]
    );
    let from_events = snapshots::import(&fixtures().join(format!("{SPX_KEY}.txt.gz")))
        .unwrap()
        .unwrap();
    assert_eq!(from_events.total_calls, report.total_calls);
    assert_eq!(from_events.functions.len(), report.functions.len());
    let tree = rustphp_run::profile_tools::call_tree(
        &report,
        report.find("/work/profile_me.php", 1, "/work/profile_me.php"),
        4,
        100,
    );
    assert!(!tree.is_empty());
}

#[test]
fn spx_flat_report_keeps_top_n_rows_and_recursion_markers_without_callgraph() {
    let report = snapshots::import(&fixtures().join("spx-flat.txt"))
        .unwrap()
        .unwrap();
    assert!(report.flat && !report.has_callgraph());
    assert_eq!(report.time_metric, TimeMetric::Wall);
    assert_eq!(report.functions.len(), 5);
    assert_eq!(
        report.total_calls, 2000,
        "Called functions : 2.0K is rounded"
    );
    assert!((report.elapsed - 0.0162).abs() < 1e-9);
    let fib = function(&report, "14@App\\fib");
    assert_eq!(fib.ncalls, 2000);
    assert!(fib.callers.is_empty());
    let work = function(&report, "App\\work");
    assert_eq!(work.ncalls, 1);
    assert_eq!(work.own_memory_bytes, Some(-384));
    assert!((work.cumtime - 0.0024).abs() < 1e-9);
    let main = function(&report, "/work/profile_me.php");
    assert_eq!(main.file, "/work/profile_me.php");
    assert_eq!(main.total_memory_bytes, Some(32));
}

#[test]
fn xhprof_and_tideways_runs_import_as_json_and_php_serialized_files() {
    for name in [
        "profile_me.xhprof.json",
        "profile_me.xhprof",
        "profile_me.tideways.json",
        "profile_me.tideways",
    ] {
        let path = fixtures().join(name);
        assert!(snapshots::is_snapshot_name(&path), "{name}");
        let report = snapshots::import(&path)
            .unwrap_or_else(|e| panic!("{name}: {e:#}"))
            .unwrap_or_else(|| panic!("{name} not recognised"));
        assert_eq!(report.engine, "xhprof", "{name}");
        assert_eq!(report.raw_file.as_deref(), Some(path.as_path()));
        assert_eq!(function(&report, "main()").ncalls, 1);
        assert!(
            report
                .functions
                .iter()
                .any(|f| f.peak_memory_bytes.is_some()),
            "{name}"
        );
        // XHProf frames the included script (`load::…`) under main(); Tideways
        // records the include's top-level calls as parentless entries.
        let work = function(&report, "App\\work");
        assert!(
            work.cumtime > 0.002,
            "{name}: usleep(2000) is inside work()"
        );
        assert_eq!(work.callers.is_empty(), name.contains("tideways"), "{name}");
        let greet = function(&report, "App\\Greeter::greet");
        assert_eq!(greet.ncalls, 3, "{name}");
        assert_eq!(greet.callers.len(), 1);
        assert_eq!(greet.callers[0].name, "App\\work");
        let str_repeat = function(&report, "str_repeat");
        assert_eq!(str_repeat.ncalls, 3);
        assert!(str_repeat.is_builtin());
        // Both extensions mark recursion depth (`App\fib@1`); the direct
        // recursion counts are preserved as distinct callers.
        assert!(function(&report, "App\\fib@1")
            .callers
            .iter()
            .any(|c| c.name == "App\\fib"));
        let total: u64 = report.functions.iter().map(|f| f.ncalls).sum();
        assert_eq!(total, report.total_calls);
        assert!(report.total_time > 0.0 && report.has_callgraph());
    }
    let json = snapshots::import(&fixtures().join("profile_me.xhprof.json"))
        .unwrap()
        .unwrap();
    let serialized = snapshots::import(&fixtures().join("profile_me.xhprof"))
        .unwrap()
        .unwrap();
    assert_eq!(
        json.functions
            .iter()
            .map(|f| (&f.name, f.ncalls, f.total_memory_bytes))
            .collect::<Vec<_>>(),
        serialized
            .functions
            .iter()
            .map(|f| (&f.name, f.ncalls, f.total_memory_bytes))
            .collect::<Vec<_>>()
    );
}

#[test]
fn profiler_open_field_dispatch_recognises_php_formats_before_pstat() {
    let python = PathBuf::from("python3");
    let root = tempfile::tempdir().unwrap();
    for name in [
        format!("{SPX_KEY}.json"),
        "spx-flat.txt".into(),
        "profile_me.xhprof.json".into(),
        "profile_me.tideways".into(),
    ] {
        let report = rustphp_run::profile_tools::import_report(
            &fixtures().join(&name),
            &python,
            root.path(),
        )
        .unwrap_or_else(|e| panic!("{name}: {e:#}"));
        assert!(matches!(report.engine.as_str(), "spx" | "xhprof"), "{name}");
    }
    // An SPX flat capture under an arbitrary name is found by content.
    let copy = root.path().join("console-output.log");
    std::fs::copy(fixtures().join("spx-flat.txt"), &copy).unwrap();
    assert!(snapshots::import(&copy).unwrap().unwrap().flat);
}

#[test]
fn opening_for_a_project_maps_spx_script_paths_through_the_selected_server() {
    let json = fixtures().join(format!("{SPX_KEY}.json"));
    let single = project_with_servers(&[("docker", "/work")]);
    let report = snapshots::load_for_project_server(&json, single.path(), None).unwrap();
    let local = single.path().join("profile_me.php").display().to_string();
    let main = function(&report, "/work/profile_me.php");
    assert_eq!(main.file, local);
    assert_eq!(function(&report, "App\\work").callers[0].file, local);
    assert_eq!(report.project_functions(single.path()).len(), 1);
    assert!(function(&report, "App\\fib").is_builtin());

    let several = project_with_servers(&[("staging", "/var/www/html"), ("docker", "/work")]);
    let unmapped = snapshots::load_for_project_server(&json, several.path(), None).unwrap();
    assert_eq!(
        function(&unmapped, "/work/profile_me.php").file,
        "/work/profile_me.php"
    );
    let chosen = snapshots::load_for_project_server(&json, several.path(), Some("docker")).unwrap();
    assert_eq!(
        function(&chosen, "/work/profile_me.php").file,
        several.path().join("profile_me.php").display().to_string()
    );
    let other = snapshots::load_for_project_server(&json, several.path(), Some("staging")).unwrap();
    assert_eq!(
        function(&other, "/work/profile_me.php").file,
        "/work/profile_me.php"
    );
    assert!(snapshots::load_for_project_server(&json, several.path(), Some("missing")).is_err());

    // Symbol-only formats are unaffected by mappings.
    let xhprof = snapshots::load_for_project_server(
        &fixtures().join("profile_me.xhprof.json"),
        single.path(),
        Some("docker"),
    )
    .unwrap();
    assert!(xhprof.functions.iter().all(|f| f.is_builtin()));
}

#[test]
fn newest_snapshot_spans_formats_and_counts_spx_pairs_once() {
    let dir = tempfile::tempdir().unwrap();
    let older = dir.path().join("cachegrind.out.1");
    std::fs::write(&older, "events: Time_(10ns)\nfl=/a.php\nfn={main}\n1 10\n").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    filetime_set(&older, old);
    for name in [format!("{SPX_KEY}.json"), format!("{SPX_KEY}.txt.gz")] {
        std::fs::copy(fixtures().join(&name), dir.path().join(&name)).unwrap();
        // Windows' copy keeps the checked-out fixture's modification time.
        filetime_set(&dir.path().join(&name), std::time::SystemTime::now());
    }
    assert_eq!(
        snapshots::newest_snapshot(dir.path(), std::time::UNIX_EPOCH),
        Some(dir.path().join(format!("{SPX_KEY}.json")))
    );
    assert_eq!(
        rustphp_run::php::xdebug_profile::newest_snapshot(dir.path(), std::time::UNIX_EPOCH),
        Some(older)
    );
    assert!(snapshots::newest_snapshot(
        dir.path(),
        std::time::SystemTime::now() + std::time::Duration::from_secs(60)
    )
    .is_none());
}

fn filetime_set(path: &Path, time: std::time::SystemTime) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}
