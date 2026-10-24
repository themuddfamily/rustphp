#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! The `rustphp` launcher: `rustphp [path …]` opens the IDE, `rustphp diff` /
//! `merge` open their windows, and `format`, `inspect`, `completions`,
//! `lsp`, `install-launcher`, `help` and `--version` run without a window (see
//! `rustphp_cli` and `rustphp --help`).

use std::process::ExitCode;

use rustphp_cli::{logging, Command};

fn main() -> ExitCode {
    // Covers every mode, including askpass and failures before CLI dispatch.
    // Reports are local and the hook never writes to protocol stdout.
    rustphp_cli::diagnostics::install_panic_hook();
    if let Some(code) = rustphp_ui::redirected_input_helper_main() {
        return exit(code);
    }
    if let Ok(executable) = std::env::current_exe() {
        rustphp_ui::register_run_host(executable);
    }
    // Started by git or ssh as the ask-pass program: answer the prompt through
    // the running IDE and exit, without logging or opening a window.
    if let Some(code) = rustphp_ui::askpass_helper_main() {
        return exit(code);
    }
    let cli = match rustphp_cli::parse(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(e) => {
            rustphp_cli::attach_parent_console();
            return exit(rustphp_cli::report_arg_error(&e, &mut std::io::stderr()));
        }
    };
    rustphp_cli::apply_global_options(&cli.global);
    if cli.global.headless && rustphp_cli::opens_window(&cli.command) {
        rustphp_cli::attach_parent_console();
        eprintln!("rustphp: --headless forbids window-opening commands");
        return exit(2);
    }
    if let Some(name) = python_only_command(&cli.command) {
        // `lsp`, `format` and `inspect` run the inherited Python engines; the
        // PHP-only build has no engine to serve them yet (PHP arrives in P4).
        rustphp_cli::attach_parent_console();
        eprintln!("rustphp {name}: not available in this build (Python support is not included)");
        return exit(2);
    }
    // Stdio belongs to the protocol; initialize logging only after global options.
    if let Command::RemoteServer { root, admit_client } = &cli.command {
        rustphp_cli::attach_parent_console();
        logging::init(cli.global.verbose, logging::Mode::Protocol);
        return match rustphp_lsp::gateway::run_stdio(root.clone(), *admit_client) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("rustphp remote-server: {error}");
                ExitCode::from(1)
            }
        };
    }
    if cli.command == Command::Lsp {
        rustphp_cli::attach_parent_console();
        logging::init(cli.global.verbose, logging::Mode::Protocol);
        return match rustphp_lsp::run_stdio() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                log::error!("{e:#}");
                eprintln!("rustphp lsp: {e:#}");
                ExitCode::from(1)
            }
        };
    }
    if let (Command::Help(topic), false) = (&cli.command, cfg!(feature = "python")) {
        rustphp_cli::attach_parent_console();
        let text = rustphp_cli::help::usage_hiding(topic.as_deref(), PYTHON_ONLY_COMMANDS);
        use std::io::Write as _;
        let _ = std::io::stdout().write_all(text.as_bytes());
        return exit(0);
    }
    if !rustphp_cli::opens_window(&cli.command) {
        rustphp_cli::attach_parent_console();
        logging::init(cli.global.verbose, logging::Mode::Headless);
        let code = rustphp_cli::run_headless(
            &cli.command,
            &cli.global,
            &mut std::io::stdout(),
            &mut std::io::stderr(),
        )
        .unwrap_or(2);
        return exit(code);
    }
    logging::init(cli.global.verbose, logging::Mode::Window);
    let result = match cli.command {
        Command::Diff(args) => rustphp_ui::merge_tool::run_diff(args),
        Command::Merge(args) => rustphp_ui::merge_tool::run_merge(args),
        Command::Open(args) => rustphp_ui::launch::run_ide(args, &cli.global),
        _ => Ok(0),
    };
    match result {
        Ok(code) => exit(code),
        Err(e) => {
            log::error!("{e:#}");
            eprintln!("rustphp: {e:#}");
            exit(2)
        }
    }
}

/// Left out of `rustphp --help` when the `python` feature is off.
const PYTHON_ONLY_COMMANDS: &[&str] = &["lsp", "format", "inspect"];

/// The headless commands that only serve Python, when the `python` feature is off.
fn python_only_command(command: &Command) -> Option<&'static str> {
    if cfg!(feature = "python") {
        return None;
    }
    match command {
        Command::Lsp => Some("lsp"),
        Command::Format(_) => Some("format"),
        Command::Inspect(_) => Some("inspect"),
        _ => None,
    }
}

fn exit(code: i32) -> ExitCode {
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
