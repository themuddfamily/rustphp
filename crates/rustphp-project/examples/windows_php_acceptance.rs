//! Native PHP discovery/probe acceptance helper; never starts the IDE.
//! The Windows runner compares these results with Windows/PHP itself.
use rustphp_project::php::{discovery, model::PhpInterpreter, probe};
use serde_json::json;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if !cfg!(windows) {
        return Err("Run this helper on native Windows, never through WSL interop".into());
    }
    let mut args = std::env::args().skip(1);
    let mut work = None;
    let mut php = None;
    while let Some(arg) = args.next() {
        let value = args.next().ok_or("Every option requires a value")?;
        match arg.as_str() {
            "--work" => work = Some(PathBuf::from(value)),
            "--php" => php = Some(PathBuf::from(value)),
            _ => return Err(format!("Unknown option: {arg}").into()),
        }
    }
    let work = work.ok_or("--work is required")?;
    if !work.is_dir() {
        return Err("--work must be an existing isolated directory".into());
    }
    let candidates: Vec<_> = discovery::discover_local()
        .into_iter()
        .map(|candidate| json!({"path": candidate.path, "origin": candidate.origin}))
        .collect();
    // Only the interpreter explicitly selected by the operator is executed.
    // Discovery itself remains a read-only filesystem operation.
    let info = php.map(|path| {
        probe::probe(&PhpInterpreter::local("Windows acceptance", path), &work).map_or_else(
            |error| json!({"error": error}),
            |info| json!({"info": info}),
        )
    });
    println!(
        "{}",
        serde_json::to_string(&json!({
            "os": std::env::consts::OS,
            "python_enabled": cfg!(feature = "python"),
            "discovered": candidates,
            "probe": info,
        }))?
    );
    Ok(())
}
