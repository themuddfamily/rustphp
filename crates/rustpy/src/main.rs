#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! The `rustpy` launcher: `rustpy [path …]` opens the IDE, `rustpy diff` /
//! `merge` open their windows, and `format`, `inspect`, `completions`,
//! `install-launcher`, `help` and `--version` run without a window (see
//! `rustpy_cli` and `rustpy --help`).

use std::process::ExitCode;

use rustpy_cli::{logging, Command};

fn main() -> ExitCode {
    let cli = match rustpy_cli::parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(e) => {
            rustpy_cli::attach_parent_console();
            return exit(rustpy_cli::report_arg_error(&e, &mut std::io::stderr()));
        }
    };
    rustpy_cli::apply_global_options(&cli.global);
    if !rustpy_cli::opens_window(&cli.command) {
        rustpy_cli::attach_parent_console();
        let code = rustpy_cli::run_headless(&cli.command, &cli.global, &mut std::io::stdout(), &mut std::io::stderr()).unwrap_or(0);
        return exit(code);
    }
    logging::init(cli.global.verbose, logging::Mode::Window);
    let result = match cli.command {
        Command::Diff(args) => rustpy_ui::merge_tool::run_diff(args),
        Command::Merge(args) => rustpy_ui::merge_tool::run_merge(args),
        Command::Open(args) => rustpy_ui::launch::run_ide(args, &cli.global),
        _ => Ok(0),
    };
    match result {
        Ok(code) => exit(code),
        Err(e) => {
            log::error!("{e:#}");
            eprintln!("rustpy: {e:#}");
            exit(2)
        }
    }
}

fn exit(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
