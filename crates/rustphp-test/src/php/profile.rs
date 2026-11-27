//! Profiling keeps the ordinary TeamCity runner and its configured test selection.
use super::PhpTestOptions;
use crate::Framework;
use anyhow::{ensure, Context, Result};
use std::path::Path;

pub(super) fn validate(
    framework: Framework,
    options: &PhpTestOptions,
    _args: &[String],
) -> Result<()> {
    if options.profile_dir.is_none() {
        return Ok(());
    }
    ensure!(
        matches!(framework, Framework::PhpUnit | Framework::Pest),
        "Test profiling currently supports PHPUnit and Pest"
    );
    ensure!(
        options.coverage.is_none() && options.debug.is_none(),
        "Profile tests separately from Debug or Coverage"
    );
    Ok(())
}

/// Persistent transports use a private directory for all worker snapshots.
pub fn remote_directory(directory: &Path) -> Result<String> {
    let name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .context("Invalid test profile directory")?;
    ensure!(
        name.len() <= 128 && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'),
        "Invalid test profile session name"
    );
    Ok(format!("/tmp/rustphp-test-profiles-{name}"))
}

pub fn ephemeral_docker(interpreter: &rustphp_project::php::PhpInterpreter) -> bool {
    matches!(
        interpreter.target,
        rustphp_project::php::remote::PhpTarget::Docker(_)
    )
}

pub(super) fn prepare_remote_output(
    interpreter: &rustphp_project::php::PhpInterpreter,
    root: &Path,
    directory: &Path,
) -> Result<()> {
    if !ephemeral_docker(interpreter) {
        let remote = remote_directory(directory)?;
        remote_helper(interpreter, root, "if (!mkdir($argv[1],0700)) {fwrite(STDERR,'Cannot create private profile directory');exit(2);} echo 'ok';", &[remote], 16, &std::sync::atomic::AtomicBool::new(false))?;
    }
    Ok(())
}

pub(super) fn remote_command(
    interpreter: &rustphp_project::php::PhpInterpreter,
    root: &Path,
    cwd: &Path,
    args: &[String],
    env: &[(String, String)],
    options: &crate::TestRunOptions,
) -> Result<rustphp_project::php::remote::CommandLine> {
    use rustphp_project::php::remote::map_to_remote;
    let directory = options
        .php
        .as_ref()
        .and_then(|php| php.profile_dir.as_ref())
        .context("Missing test profile directory")?;
    let mappings = interpreter.mappings(root);
    let (output_dir, output_name) = if ephemeral_docker(interpreter) {
        (
            map_to_remote(&mappings, directory)
                .context("Docker test profile directory must be mapped into the container")?,
            "cachegrind.out.%p.%r".to_string(),
        )
    } else {
        let remote = remote_directory(directory)?;
        (remote, "cachegrind.out.%p.%r".to_string())
    };
    // `env` is part of the remote argv; setting it only on the local SSH/Docker
    // client does not set the PHP process environment on its target.
    let mut environment: std::collections::BTreeMap<String, String> = env.iter().cloned().collect();
    environment.extend(options.env.iter().cloned());
    environment.insert("XDEBUG_MODE".into(), "profile".into());
    let mut argv = vec!["env".into()];
    if !options.inherit_environment {
        argv.push("-i".into());
    }
    for (key, value) in environment {
        ensure!(
            !key.is_empty()
                && key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                && !key.as_bytes()[0].is_ascii_digit(),
            "Invalid remote test environment variable"
        );
        argv.push(format!("{key}={value}"));
    }
    argv.extend(interpreter.php_prefix(false));
    let mut php_args: Vec<String> = args
        .iter()
        .map(|arg| {
            if arg.starts_with("-dxdebug.output_dir=") {
                format!("-dxdebug.output_dir={output_dir}")
            } else if arg.starts_with("-dxdebug.profiler_output_name=") {
                format!("-dxdebug.profiler_output_name={output_name}")
            } else if Path::new(arg).is_absolute() {
                map_to_remote(&mappings, Path::new(arg)).unwrap_or_else(|| arg.clone())
            } else {
                arg.clone()
            }
        })
        .collect();
    let php_options = options.php.as_ref().unwrap();
    if php_options.parallel
        || args
            .iter()
            .any(|a| a == "--parallel" || a.starts_with("--parallel="))
    {
        let flags: Vec<String> = php_args
            .iter()
            .filter(|a| a.starts_with("-dxdebug.") || a.starts_with("-dzend_extension="))
            .cloned()
            .collect();
        worker_arguments(&mut php_args, &flags, false);
    }
    argv.extend(php_args);
    interpreter
        .target
        .command_line_with_mappings(root, argv, cwd, &mappings)
        .map_err(anyhow::Error::msg)
}

fn remote_helper(
    interpreter: &rustphp_project::php::PhpInterpreter,
    root: &Path,
    source: &str,
    values: &[String],
    limit: usize,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<Vec<u8>> {
    use rustphp_run::php::xdebug_profile::{ProcessSnapshotExecutor, RemoteSnapshotExecutor};
    let mut args = vec!["-r".into(), source.into(), "--".into()];
    args.extend(values.iter().cloned());
    let command = interpreter
        .command_line(root, &args, Some(root))
        .map_err(anyhow::Error::msg)?;
    ProcessSnapshotExecutor.execute(
        command,
        limit,
        std::time::Duration::from_secs(30),
        cancelled,
    )
}

/// ParaTest/Pest's official WrapperRunner explicitly forwards only passthruPhp,
/// not the parent's -d flags. PHPUnit's JobRunner forwards Xdebug INI itself;
/// XDEBUG_MODE=profile also prevents its child optimization from disabling it.
/// Primary sources: phpunit/phpunit `src/Util/PHP/JobRunner.php`,
/// brianium/paratest `src/WrapperRunner/WrapperRunner.php`, and
/// pestphp/pest `src/Plugins/Parallel/Paratest/WrapperRunner.php`.
pub(super) fn worker_arguments(args: &mut Vec<String>, profile_flags: &[String], windows: bool) {
    let mut user = Vec::new();
    let mut kept = Vec::new();
    let mut previous = std::mem::take(args).into_iter();
    while let Some(arg) = previous.next() {
        if arg == "--passthru-php" {
            if let Some(value) = previous.next() {
                user.push(value);
            }
        } else if let Some(value) = arg.strip_prefix("--passthru-php=") {
            user.push(value.to_string());
        } else {
            kept.push(arg);
        }
    }
    *args = kept;
    user.extend(
        profile_flags
            .iter()
            .map(|arg| quote_worker_argument(arg, windows)),
    );
    args.push(format!("--passthru-php={}", user.join(" ")));
}

fn quote_worker_argument(value: &str, windows: bool) -> String {
    if !windows {
        return format!("'{}'", value.replace('\'', "'\"'\"'"));
    }
    // ParaTest parses passthru-php with Symfony Process::fromShellCommandline.
    // Match cmd.exe quoting for metacharacters and terminal backslashes.
    let mut escaped = String::new();
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\"\""),
            '^' => escaped.push_str("\"^^\""),
            '%' => escaped.push_str("\"^%\""),
            '!' => escaped.push_str("\"^!\""),
            '\n' => escaped.push_str("!LF!"),
            '\0' => escaped.push('?'),
            c => escaped.push(c),
        }
    }
    let trailing = value.chars().rev().take_while(|c| *c == '\\').count();
    escaped.extend(std::iter::repeat_n('\\', trailing));
    format!("\"{escaped}\"")
}

/// Retrieve and persist the exact snapshot, using the same bounded cancellable
/// native reader and remote-to-local source mapping as script profiles.
pub fn load_remote_report(
    interpreter: &rustphp_project::php::PhpInterpreter,
    root: &Path,
    directory: &Path,
    cancelled: &std::sync::atomic::AtomicBool,
) -> Result<rustphp_run::profile::ProfileReport> {
    let remote = remote_directory(directory)?;
    let manifest = remote_helper(interpreter, root,
        "$d=$argv[1];$r=[];$n=0;$total=0;foreach(new DirectoryIterator($d) as $f){if(++$n>1024){exit(3);}if($f->isDot()){continue;} $name=$f->getFilename();if(!str_starts_with($name,'cachegrind.out.')){continue;}if($f->isLink()||!$f->isFile()||strlen($name)>200||!preg_match('/^cachegrind\\.out\\.[A-Za-z0-9.%-]+$/D',$name)){exit(4);} $total+=$f->getSize();if(count($r)>=64||$total>67108864){exit(5);}$r[]=$name;}sort($r);echo json_encode($r,JSON_THROW_ON_ERROR);",
        std::slice::from_ref(&remote), 16 * 1024, cancelled)?;
    let names: Vec<String> = serde_json::from_slice(&manifest)?;
    ensure!(
        !names.is_empty() && names.len() <= 64,
        "Remote Xdebug produced no test profile or too many snapshots"
    );
    let mut total = 0usize;
    let mut seen = std::collections::HashSet::new();
    for (index, name) in names.iter().enumerate() {
        ensure!(seen.insert(name), "Duplicate remote profile manifest entry");
        ensure!(
            name.starts_with("cachegrind.out.")
                && name.len() <= 200
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".%-".contains(&c)),
            "Invalid remote profile manifest entry"
        );
        let path = format!("{remote}/{name}");
        let bytes = if matches!(
            interpreter.target,
            rustphp_project::php::remote::PhpTarget::Vagrant(_)
        ) {
            remote_helper(interpreter, root, "if(!is_file($argv[1])||is_link($argv[1])){exit(2);}if(readfile($argv[1])===false){exit(3);}", &[path], 8 * 1024 * 1024, cancelled)?
        } else {
            rustphp_run::php::xdebug_profile::read_remote_snapshot(
                interpreter,
                root,
                &path,
                cancelled,
            )?
        };
        total = total
            .checked_add(bytes.len())
            .context("Remote profile size overflow")?;
        ensure!(
            total <= 64 * 1024 * 1024,
            "Remote test profiles exceed import limit"
        );
        ensure!(
            !cancelled.load(std::sync::atomic::Ordering::Relaxed),
            "Test profile import cancelled"
        );
        let filename = format!(
            "cachegrind.out.remote.{index}{}",
            if bytes.starts_with(&[0x1f, 0x8b]) {
                ".gz"
            } else {
                ""
            }
        );
        std::fs::write(directory.join(filename), bytes)?;
    }
    let mut report = load_report(directory)?;
    rustphp_run::php::xdebug_profile::map_report_paths(&mut report, &interpreter.mappings(root));
    Ok(report)
}

/// Import every snapshot in the fresh per-run directory. Independent PHP
/// processes contribute summed times/calls; peaks remain maxima, not sums.
pub fn load_report(directory: &Path) -> Result<rustphp_run::profile::ProfileReport> {
    let mut snapshots = Vec::new();
    for (count, entry) in std::fs::read_dir(directory)?.enumerate() {
        ensure!(count < 1024, "Too many files in the test profile directory");
        let path = entry?.path();
        if path.is_file() && rustphp_run::php::xdebug_profile::is_snapshot_name(&path) {
            snapshots.push(path);
        }
    }
    snapshots.sort();
    ensure!(
        snapshots.len() <= 64,
        "Too many PHP process snapshots in one test profile"
    );
    ensure!(
        !snapshots.is_empty(),
        "Xdebug wrote no test profile; check that Xdebug is installed and profiling is enabled"
    );
    let mut bytes = 0u64;
    let mut reports = Vec::new();
    let mut expanded = 0usize;
    let mut function_count = 0usize;
    let mut edge_count = 0usize;
    for path in snapshots {
        bytes = bytes
            .checked_add(std::fs::metadata(&path)?.len())
            .context("Test profile size overflow")?;
        ensure!(
            bytes <= 64 * 1024 * 1024,
            "Test profiles exceed 64 MiB import limit"
        );
        let text = rustphp_run::php::xdebug_profile::read_snapshot(&path)?;
        expanded = expanded
            .checked_add(text.len())
            .context("Test profile size overflow")?;
        ensure!(
            expanded <= 64 * 1024 * 1024,
            "Expanded test profiles exceed 64 MiB import limit"
        );
        let mut report = rustphp_run::php::xdebug_profile::parse_cachegrind(&text)?;
        function_count += report.functions.len();
        edge_count += report
            .functions
            .iter()
            .map(|f| f.callers.len())
            .sum::<usize>();
        ensure!(
            function_count <= 100_000 && edge_count <= 1_000_000,
            "Test profile function/callgraph limit exceeded"
        );
        report.raw_file = Some(path);
        reports.push(report);
    }
    aggregate(reports)
}

fn aggregate(
    mut reports: Vec<rustphp_run::profile::ProfileReport>,
) -> Result<rustphp_run::profile::ProfileReport> {
    use rustphp_run::profile::{FunctionStats, ProfileReport};
    use std::collections::BTreeMap;
    ensure!(!reports.is_empty(), "No test profiles to aggregate");
    if reports.len() == 1 {
        return Ok(reports.remove(0));
    }
    let mut output = ProfileReport {
        engine: "xdebug (aggregate processes)".into(),
        ..Default::default()
    };
    let mut functions: BTreeMap<(String, usize, String), FunctionStats> = BTreeMap::new();
    for report in reports {
        output.total_calls = output
            .total_calls
            .checked_add(report.total_calls)
            .context("Test call count overflow")?;
        output.total_time += report.total_time;
        // Elapsed is the sum of measured process durations, not a suite wall clock.
        output.elapsed += report.elapsed;
        for function in report.functions {
            ensure!(
                functions.len() < 100_000,
                "Too many functions in test profile"
            );
            let key = (function.file.clone(), function.line, function.name.clone());
            match functions.entry(key) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(function);
                }
                std::collections::btree_map::Entry::Occupied(mut entry) => {
                    let target = entry.get_mut();
                    target.ncalls = target
                        .ncalls
                        .checked_add(function.ncalls)
                        .context("Test call count overflow")?;
                    target.primitive_calls = target
                        .primitive_calls
                        .checked_add(function.primitive_calls)
                        .context("Test call count overflow")?;
                    target.tottime += function.tottime;
                    target.cumtime += function.cumtime;
                    target.own_memory_bytes =
                        sum_memory(target.own_memory_bytes, function.own_memory_bytes)?;
                    target.total_memory_bytes =
                        sum_memory(target.total_memory_bytes, function.total_memory_bytes)?;
                    target.peak_memory_bytes =
                        match (target.peak_memory_bytes, function.peak_memory_bytes) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            _ => None,
                        };
                    for caller in function.callers {
                        if let Some(existing) = target.callers.iter_mut().find(|c| {
                            c.file == caller.file && c.line == caller.line && c.name == caller.name
                        }) {
                            existing.ncalls = existing
                                .ncalls
                                .checked_add(caller.ncalls)
                                .context("Test edge count overflow")?;
                            existing.primitive_calls = existing
                                .primitive_calls
                                .checked_add(caller.primitive_calls)
                                .context("Test edge count overflow")?;
                            existing.tottime += caller.tottime;
                            existing.cumtime += caller.cumtime;
                        } else {
                            target.callers.push(caller);
                        }
                    }
                }
            }
        }
    }
    output.functions = functions.into_values().collect();
    Ok(output)
}
fn sum_memory(a: Option<i64>, b: Option<i64>) -> Result<Option<i64>> {
    match (a, b) {
        (Some(a), Some(b)) => Ok(Some(
            a.checked_add(b).context("Test profile memory overflow")?,
        )),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_command_preserves_test_selection_and_forces_profile_mode() {
        let root = Path::new("/project");
        let options = PhpTestOptions {
            runner: Some("vendor/bin/pest".into()),
            profile_dir: Some("/profiles/run-1".into()),
            test_suite: "unit".into(),
            groups: vec!["fast".into()],
            ..Default::default()
        };
        let (_, args, env) = super::super::command_args(
            Framework::Pest,
            Path::new("php"),
            root,
            &["tests/CartTest.php::it adds".into()],
            &["--stop-on-failure".into()],
            &options,
            true,
            false,
        )
        .unwrap();
        assert!(args.contains(&"-dxdebug.mode=profile".into()));
        assert!(args.contains(&"-dxdebug.output_dir=/profiles/run-1".into()));
        assert!(args.contains(&"--teamcity".into()));
        assert!(args.contains(&"--filter".into()));
        assert!(args.contains(&"--stop-on-failure".into()));
        assert!(env.contains(&("XDEBUG_MODE".into(), "profile".into())));
        let parallel = PhpTestOptions {
            parallel: true,
            ..options.clone()
        };
        assert!(validate(Framework::Pest, &parallel, &[]).is_ok());
        assert!(validate(
            Framework::PhpUnit,
            &options,
            &["--process-isolation".into()]
        )
        .is_ok());
        assert!(validate(Framework::Behat, &options, &[]).is_err());
    }
    #[test]
    fn worker_profile_options_merge_existing_passthrough_and_keep_targets() {
        let mut args = vec![
            "tests/ExampleTest.php".into(),
            "--passthru-php".into(),
            "-dmemory_limit=512M".into(),
            "--passthru-php=-dmax_execution_time=0".into(),
        ];
        worker_arguments(
            &mut args,
            &[
                "-dxdebug.mode=profile".into(),
                "-dxdebug.output_dir=/profile path/session".into(),
            ],
            false,
        );
        assert_eq!(args[0], "tests/ExampleTest.php");
        let values: Vec<_> = args
            .iter()
            .filter(|a| a.starts_with("--passthru-php="))
            .collect();
        assert_eq!(values.len(), 1);
        assert!(values[0].contains("memory_limit=512M"));
        assert!(values[0].contains("max_execution_time=0"));
        assert!(values[0].contains("'-dxdebug.output_dir=/profile path/session'"));
    }

    #[test]
    fn loads_every_independent_process_snapshot_from_one_run() {
        let directory = tempfile::tempdir().unwrap();
        let snapshot = "events: Time_(10ns)\nfl=/project/test.php\nfn=test\n1 100\n";
        std::fs::write(directory.path().join("cachegrind.out.1"), snapshot).unwrap();
        std::fs::write(directory.path().join("cachegrind.out.2"), snapshot).unwrap();
        let report = load_report(directory.path()).unwrap();
        assert_eq!(report.functions.len(), 1);
        assert!((report.total_time - 0.000002).abs() < 1e-12);
        assert_eq!(report.engine, "xdebug (aggregate processes)");
    }

    #[test]
    fn aggregates_all_processes_and_caller_edges() {
        use rustphp_run::profile::{CallerRef, FunctionStats, ProfileReport};
        let report = ProfileReport {
            total_calls: 2,
            total_time: 0.5,
            elapsed: 0.5,
            functions: vec![
                FunctionStats {
                    file: "/project/test.php".into(),
                    line: 1,
                    name: "main".into(),
                    ncalls: 1,
                    primitive_calls: 1,
                    tottime: 0.2,
                    cumtime: 0.5,
                    ..Default::default()
                },
                FunctionStats {
                    file: "/project/src.php".into(),
                    line: 2,
                    name: "work".into(),
                    ncalls: 1,
                    primitive_calls: 1,
                    tottime: 0.3,
                    cumtime: 0.3,
                    callers: vec![CallerRef {
                        file: "/project/test.php".into(),
                        line: 1,
                        name: "main".into(),
                        ncalls: 1,
                        primitive_calls: 1,
                        tottime: 0.3,
                        cumtime: 0.3,
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let aggregate = aggregate(vec![report.clone(), report]).unwrap();
        assert_eq!(aggregate.total_calls, 4);
        assert_eq!(aggregate.total_time, 1.0);
        let work = aggregate.find("/project/src.php", 2, "work").unwrap();
        let main = aggregate.find("/project/test.php", 1, "main").unwrap();
        assert_eq!(aggregate.functions[work].ncalls, 2);
        assert_eq!(aggregate.callers_of(work), vec![(main, 2)]);
        assert!(aggregate.raw_file.is_none());
    }

    #[test]
    fn remote_command_keeps_environment_in_target_argv_and_maps_runner() {
        use rustphp_project::php::{
            remote::{PathMapping, PhpTarget, WslTarget},
            PhpInterpreter,
        };
        // Arguments are mapped only when they are absolute host paths (`C:\project` on Windows).
        let root = Path::new(if cfg!(windows) {
            r"C:\project"
        } else {
            "/project"
        });
        let mut interpreter =
            PhpInterpreter::remote("wsl", PhpTarget::Wsl(WslTarget::default()), "php8.4");
        interpreter.path_mappings = vec![PathMapping {
            local: root.into(),
            remote: "/srv/app".into(),
        }];
        let php = PhpTestOptions {
            profile_dir: Some(root.join(".rustphp/php-test-profiles/session-abc")),
            ..Default::default()
        };
        let options = crate::TestRunOptions {
            env: vec![
                ("EXAMPLE".into(), "value with spaces".into()),
                ("XDEBUG_MODE".into(), "off".into()),
            ],
            php: Some(php),
            ..Default::default()
        };
        let command = remote_command(
            &interpreter,
            root,
            root,
            &[
                "-dxdebug.output_dir=unused".into(),
                "-dxdebug.profiler_output_name=unused".into(),
                root.join("vendor")
                    .join("bin")
                    .join("phpunit")
                    .to_string_lossy()
                    .into_owned(),
                "--teamcity".into(),
            ],
            &[],
            &options,
        )
        .unwrap();
        let display = command.display();
        assert!(display.contains("XDEBUG_MODE=profile"));
        assert!(display.contains("EXAMPLE=value with spaces"));
        assert!(display.contains("/srv/app/vendor/bin/phpunit"));
        assert!(display.contains("rustphp-test-profiles-session-abc"));
        assert!(!display.contains("XDEBUG_MODE=off"));
    }

    #[test]
    fn missing_and_malformed_snapshots_are_explicit_errors() {
        let directory = tempfile::tempdir().unwrap();
        assert!(load_report(directory.path())
            .unwrap_err()
            .to_string()
            .contains("no test profile"));
        for name in ["cachegrind.out.1", "cachegrind.out.2"] {
            std::fs::write(directory.path().join(name), "").unwrap();
        }
        assert!(load_report(directory.path()).is_err());
    }
}
