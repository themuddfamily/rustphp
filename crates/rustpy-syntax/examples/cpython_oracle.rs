//! Proposed examples/cpython_ast.rs; exporter is independent of Python at runtime.
#[path = "support/cpython_ast.rs"]
mod cpython_ast;
fn main() {
    let path = std::env::args_os().nth(1).expect("source path");
    let bytes = std::fs::read(path).expect("source read");
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text.strip_prefix('\u{feff}').unwrap_or(text),
        Err(_) => {
            eprintln!("Unsupported source encoding: independent cookie decoder required");
            std::process::exit(2);
        }
    };
    if text.lines().take(2).any(|line| line.contains("coding")) {
        eprintln!("Unsupported encoding-cookie handling: independent source decoder required");
        std::process::exit(2);
    }
    match cpython_ast::export(text) {
        Ok(Some(ast)) => println!("{}", serde_json::json!({"accepted":true,"ast":ast})),
        Ok(None) => println!("{}", serde_json::json!({"accepted":false})),
        Err(error) => {
            eprintln!("Unsupported: {}", error.0);
            std::process::exit(2);
        }
    }
}
