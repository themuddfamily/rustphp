//! Dev tool: format PHP files in place with a code-style preset (for
//! comparisons against external formatters on copies of corpus files).
//! Usage: cargo run -p rustphp-format --features dev-examples --example php_format_files -- \
//!          [--preset NAME] [--set KEY=VALUE]... [--check] <files...>
//!
//! Prints one `unsafe|refused|unstable <path>: <reason>` line per file that
//! could not be formatted idempotently; `--check` writes nothing.
fn main() {
    let mut args = std::env::args().skip(1).peekable();
    let mut preset = "PSR-12".to_string();
    let mut check = false;
    let mut files = Vec::new();
    let mut overrides = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--preset" => preset = args.next().expect("--preset NAME"),
            "--check" => check = true,
            "--set" => overrides.push(args.next().expect("--set KEY=VALUE")),
            _ => files.push(arg),
        }
    }
    let mut style = rustphp_settings::php_style::PhpStyle::preset(&preset).expect("unknown preset");
    for pair in &overrides {
        let (key, value) = pair.split_once('=').expect("--set KEY=VALUE");
        assert!(style.set(key, value), "unknown option {key}");
    }
    let (mut changed, mut failed) = (0, 0);
    for path in &files {
        let Ok(source) = std::fs::read_to_string(path) else {
            eprintln!("unreadable {path}");
            continue;
        };
        match rustphp_format::php::format_php(&source, &style) {
            Ok(out) => {
                match rustphp_format::php::format_php(&out, &style) {
                    Ok(again) if again == out => {}
                    _ => {
                        println!("unstable {path}");
                        failed += 1;
                    }
                }
                if out != source {
                    changed += 1;
                    if !check {
                        std::fs::write(path, out).expect("write");
                    }
                }
            }
            Err(rustphp_format::php::PhpFormatError::Syntax { .. }) => println!("refused {path}"),
            Err(error) => {
                println!("unsafe {path}: {error}");
                failed += 1;
            }
        }
    }
    eprintln!(
        "{} files, {changed} changed, {failed} unsafe/unstable",
        files.len()
    );
}
