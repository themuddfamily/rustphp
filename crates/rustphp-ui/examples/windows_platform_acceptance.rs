//! Windows platform acceptance helper (run by `Run-Acceptance.ps1`): drives
//! RustPHP's real code for checks that need a Windows host. Every subcommand
//! prints one JSON object and never opens a window.
//!
//! ```text
//! windows_platform_acceptance scheme <file.icls|file.jar>...
//! windows_platform_acceptance wsl --work <dir> [--distro <name>] [--php <path>]
//! windows_platform_acceptance wsl-debug --work <dir> [--distro <name>] [--php <path>]
//! windows_platform_acceptance vagrant --work <dir> --vagrantfile-dir <dir>
//! windows_platform_acceptance zend --work <dir> --php <php.exe>
//! ```
//!
//! `wsl` lists the registered distributions, probes `php` in the selected
//! (or default) distribution through the WSL interpreter target, maps the
//! work folder to `/mnt/<drive>/…` and runs `node`/`npm --version` through
//! the same target (Node interpreter in WSL). `wsl-debug` starts a DBGp
//! listener on the host the WSL target uses for Xdebug, runs a script under
//! Xdebug in WSL and checks the engine's file URI maps back to the Windows
//! path. `zend` does the same for a local PHP with the Zend Debugger
//! extension over the Zend protocol. `vagrant` probes `php` in a Vagrant
//! machine. Only the interpreters the operator names are executed.

use rustphp_debug::php::{
    connection::DbgpConnection,
    dbgp::Command as DbgpCommand,
    launch::{client_host_for, debug_environment},
    mapping::PathMapper,
    zend::ZendBackend,
};
use rustphp_project::php::{
    model::DebuggerKind,
    probe,
    remote::{VagrantTarget, WslTarget},
    PhpInterpreter, PhpTarget,
};
use serde_json::{json, Value};
use std::{
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.split_first() {
        Some((command, rest)) => run(command, rest),
        None => {
            Err("usage: windows_platform_acceptance <scheme|wsl|wsl-debug|vagrant|zend> …".into())
        }
    };
    match result {
        Ok(value) => println!("{value}"),
        Err(error) => {
            println!("{}", json!({ "error": error }));
            std::process::exit(2);
        }
    }
}

#[derive(Default)]
struct Options {
    work: Option<PathBuf>,
    distro: String,
    php: Option<String>,
    vagrantfile_dir: Option<PathBuf>,
}

fn options(args: &[String]) -> Result<Options, String> {
    let mut parsed = Options::default();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it
            .next()
            .ok_or_else(|| format!("{flag} requires a value"))?
            .clone();
        match flag.as_str() {
            "--work" => parsed.work = Some(PathBuf::from(value)),
            "--distro" => parsed.distro = value,
            "--php" => parsed.php = Some(value),
            "--vagrantfile-dir" => parsed.vagrantfile_dir = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown option {flag}")),
        }
    }
    if let Some(work) = &parsed.work {
        if !work.is_dir() {
            return Err("--work must be an existing directory".into());
        }
    }
    Ok(parsed)
}

fn run(command: &str, rest: &[String]) -> Result<Value, String> {
    match command {
        "scheme" => Ok(schemes(rest)),
        "wsl" => {
            windows_only()?;
            wsl(&options(rest)?)
        }
        "wsl-debug" => {
            windows_only()?;
            wsl_debug(&options(rest)?)
        }
        "vagrant" => vagrant(&options(rest)?),
        "zend" => zend(&options(rest)?),
        _ => Err(format!("Unknown command {command}")),
    }
}

fn windows_only() -> Result<(), String> {
    if cfg!(windows) {
        Ok(())
    } else {
        Err("Run this check on native Windows, never through WSL interop".into())
    }
}

fn schemes(paths: &[String]) -> Value {
    let reports: Vec<Value> = paths
        .iter()
        .map(
            |path| match rustphp_ui::app::color_scheme_import_report(Path::new(path)) {
                Ok(report) => json!({ "path": path, "report": report }),
                Err(error) => json!({ "path": path, "error": error }),
            },
        )
        .collect();
    json!({ "schemes": reports })
}

fn work(options: &Options) -> Result<PathBuf, String> {
    options
        .work
        .clone()
        .ok_or_else(|| "--work is required".into())
}

fn wsl_interpreter(options: &Options) -> PhpInterpreter {
    PhpInterpreter::remote(
        "WSL acceptance",
        PhpTarget::Wsl(WslTarget {
            distribution: options.distro.clone(),
            user: None,
        }),
        options.php.clone().unwrap_or_else(|| "php".into()),
    )
}

/// Runs `command` with a deadline, killing it when it overruns.
fn output_within(mut command: Command, limit: Duration) -> Result<Output, String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + limit;
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return child.wait_with_output().map_err(|e| e.to_string());
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out after {} s", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn info_json(result: Result<probe::PhpInfo, String>) -> Value {
    match result {
        Ok(info) => json!({
            "version": info.version,
            "debugger": info.debugger_label(),
            "xdebug": info.xdebug.is_some(),
            "zend_debugger": info.zend_debugger.is_some(),
            "language_level": info.language_level().map(|level| format!("{level:?}")),
        }),
        Err(error) => json!({ "error": error }),
    }
}

fn wsl(options: &Options) -> Result<Value, String> {
    let work = work(options)?;
    let distributions = rustphp_project::interpreter_remote::registered_wsl_distributions();
    let interpreter = wsl_interpreter(options);
    let mapped = interpreter.map_to_remote(&work, &work);
    let probe = info_json(probe::probe(&interpreter, &work));
    let mut node = serde_json::Map::new();
    for tool in ["node", "npm"] {
        let line = interpreter.target.command_line(
            &work,
            vec![tool.to_string(), "--version".into()],
            &work,
        );
        let value = match line {
            Ok(line) => match output_within(line.to_command(), Duration::from_secs(60)) {
                Ok(output) if output.status.success() => {
                    json!({ "version": String::from_utf8_lossy(&output.stdout).trim() })
                }
                Ok(output) => json!({
                    "error": format!("exit {:?}: {}", output.status.code(),
                        String::from_utf8_lossy(&output.stderr).trim())
                }),
                Err(error) => json!({ "error": error }),
            },
            Err(error) => json!({ "error": error }),
        };
        node.insert(tool.into(), value);
    }
    Ok(json!({
        "distributions": distributions.map_or_else(|e| json!({ "error": e }), |d| json!(d)),
        "work_mapped": mapped,
        "php": probe,
        "node": node,
    }))
}

/// Accepts one connection within `limit`.
fn accept_within(listener: &TcpListener, limit: Duration) -> Result<TcpStream, String> {
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + limit;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).map_err(|e| e.to_string())?;
                return Ok(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > deadline {
                    return Err(format!(
                        "no debugger connection within {} s",
                        limit.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

fn write_script(work: &Path) -> Result<PathBuf, String> {
    let script = work.join("debug target.php");
    std::fs::write(
        &script,
        "<?php\n$answer = 6 * 7;\necho \"answer=$answer\\n\";\n",
    )
    .map_err(|e| e.to_string())?;
    Ok(script)
}

fn wsl_debug(options: &Options) -> Result<Value, String> {
    let work = work(options)?;
    let interpreter = wsl_interpreter(options);
    let host = client_host_for(&interpreter.target);
    let listener = TcpListener::bind((host, 0)).map_err(|e| format!("listen on {host}: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let script = write_script(&work)?;
    let environment = debug_environment(DebuggerKind::Xdebug3, host, port, "RUSTPHP", None);
    let mut args = environment.php_args.clone();
    args.push(script.to_string_lossy().into_owned());
    let line = interpreter.command_line_with(&work, &args, Some(&work), true)?;
    let mut command = line.to_command();
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let accepted = accept_within(&listener, Duration::from_secs(30));
    let mut report = json!({
        "client_host": host,
        "port": port,
        "command": line.display(),
    });
    match accepted.and_then(|stream| {
        DbgpConnection::handshake(stream, Duration::from_secs(10)).map_err(|e| e.to_string())
    }) {
        Ok(mut connection) => {
            let mapper = PathMapper::new(interpreter.mappings(&work));
            let local = mapper.to_local(&connection.init.fileuri);
            report["engine"] = json!(format!(
                "{} {}",
                connection.init.engine, connection.init.engine_version
            ));
            report["fileuri"] = json!(connection.init.fileuri);
            report["mapped_back"] = json!(local);
            report["maps_to_script"] = json!(local.as_deref() == Some(script.as_path()));
            let _ = connection.call(&DbgpCommand::new("run"), Duration::from_secs(10));
            connection.close();
        }
        Err(error) => report["error"] = json!(error),
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    if let Ok(output) = child.wait_with_output() {
        report["stdout"] = json!(String::from_utf8_lossy(&output.stdout).trim());
        report["stderr"] = json!(String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(report)
}

fn vagrant(options: &Options) -> Result<Value, String> {
    let work = work(options)?;
    let dir = options
        .vagrantfile_dir
        .clone()
        .ok_or("--vagrantfile-dir is required")?;
    let interpreter = PhpInterpreter::remote(
        "Vagrant acceptance",
        PhpTarget::Vagrant(VagrantTarget {
            vagrantfile_dir: dir.clone(),
            machine: None,
            provider: None,
        }),
        options.php.clone().unwrap_or_else(|| "php".into()),
    );
    Ok(json!({
        "vagrantfile_dir": dir,
        "mapped": interpreter.map_to_remote(&dir, &dir),
        "php": info_json(probe::probe(&interpreter, &work)),
    }))
}

fn zend(options: &Options) -> Result<Value, String> {
    let work = work(options)?;
    let php = options.php.clone().ok_or("--php is required")?;
    let interpreter = PhpInterpreter::local("Zend acceptance", &php);
    let info = probe::probe(&interpreter, &work);
    let has_zend = info.as_ref().is_ok_and(|info| info.zend_debugger.is_some());
    let mut report = json!({ "php": info_json(info) });
    if !has_zend {
        report["skipped"] = json!("the selected PHP has no Zend Debugger extension loaded");
        return Ok(report);
    }
    let host = client_host_for(&interpreter.target);
    let listener = TcpListener::bind((host, 0)).map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let script = write_script(&work)?;
    let environment = debug_environment(DebuggerKind::ZendDebugger, host, port, "RUSTPHP", None);
    let mut args = environment.php_args.clone();
    args.push(script.to_string_lossy().into_owned());
    let line = interpreter.command_line_with(&work, &args, Some(&work), true)?;
    let mut command = line.to_command();
    command.envs(environment.env.iter().map(|(k, v)| (k, v)));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    match accept_within(&listener, Duration::from_secs(30)).and_then(|stream| {
        ZendBackend::handshake(stream, PathMapper::new(Vec::new())).map_err(|e| e.to_string())
    }) {
        Ok(backend) => {
            report["script"] = json!(backend.script);
            report["query"] = json!(backend.query);
            report["handshake"] = json!(true);
            drop(backend);
        }
        Err(error) => report["error"] = json!(error),
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    Ok(report)
}
