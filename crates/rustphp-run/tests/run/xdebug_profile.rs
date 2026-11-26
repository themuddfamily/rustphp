//! Xdebug profiler snapshots: a recorded `cachegrind.out` (gzip) and, when
//! the local PHP can load Xdebug, a real "Run with Profile" of a script.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustphp_run::php::xdebug_profile;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/xdebug")
}

#[test]
fn reads_a_recorded_gzip_snapshot() {
    let report =
        xdebug_profile::load_snapshot(&fixtures().join("cachegrind.out.sample.gz")).unwrap();
    let f = |n: &str| {
        report
            .functions
            .iter()
            .find(|f| f.name == n)
            .unwrap_or_else(|| panic!("{n}"))
    };
    let fib = f("fib");
    // fib(15) makes 1973 calls.
    assert_eq!(fib.ncalls, 1973);
    assert_eq!(fib.primitive_calls, 1);
    assert_eq!(fib.line, 2);
    assert_eq!(f("Greeter->greet").ncalls, 3);
    assert_eq!(f("php::str_repeat").file, "~");
    let main = f("{main}");
    assert!(main.cumtime >= fib.cumtime);
    // `summary:` (the elapsed time) also covers Xdebug's own start-up work.
    assert!(
        main.cumtime <= report.elapsed && main.cumtime > report.elapsed * 0.5,
        "{} vs {}",
        main.cumtime,
        report.elapsed
    );
    let tree = rustphp_run::profile_tools::call_tree(
        &report,
        Some(report.find(&main.file, main.line, "{main}").unwrap()),
        4,
        100,
    );
    assert!(!tree.is_empty());
}

#[test]
fn profiles_a_real_php_script() {
    let php = PathBuf::from("php");
    if which::which("php").is_err() || !xdebug_profile::xdebug_loadable(&php) {
        eprintln!("skipped: php with a loadable Xdebug is not installed");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let script = fixtures().join("profile_me.php");
    let load = !xdebug_profile::xdebug_loaded(&php);
    let args = xdebug_profile::with_profile_options(
        &php,
        &[script.display().to_string()],
        tmp.path(),
        load,
    )
    .unwrap();
    let mut run = rustphp_run::profile::run_with_xdebug_profiler(
        1,
        "profile_me.php",
        &php,
        &args,
        &fixtures(),
        &Default::default(),
        tmp.path(),
        true,
    )
    .unwrap();
    let start = Instant::now();
    let mut output = Vec::new();
    while run.is_running() {
        output.extend(run.poll());
        assert!(start.elapsed() < Duration::from_secs(60));
        std::thread::sleep(Duration::from_millis(20));
    }
    output.extend(run.poll());
    assert!(output.iter().any(|(l, _)| l == "610"), "{output:?}");
    let report = run
        .report()
        .unwrap_or_else(|| panic!("{:?} {output:?}", run.error()));
    let fib = report.functions.iter().find(|f| f.name == "fib").unwrap();
    assert_eq!(fib.ncalls, 1973);
    assert!(report.raw_file.as_ref().unwrap().starts_with(tmp.path()));
    assert!(report.total_time > 0.0);
}
