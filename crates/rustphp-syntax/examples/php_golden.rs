//! Golden test driver: compares the native PHP parser with `nikic/php-parser`.
//!
//! 1. Write the oracle with `support/php/nikic_dump.php` (one JSON line per
//!    file: the normalized nikic AST or its parse error).
//! 2. `php_golden <oracle.jsonl> [--show N] [--skip-invalid FILE]` parses
//!    every file natively, checks the CST round-trip, lowers the CST to the
//!    same normalized form (`support/php_nikic.rs`) and reports how many
//!    files match exactly, with the first differences.
#[path = "support/php_nikic.rs"]
mod php_nikic;

use serde_json::Value;

/// Structural equality with numbers compared by value.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(x), Some(y)) => x == y,
            _ => x.as_f64() == y.as_f64(),
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b))
        }
        _ => a == b,
    }
}

/// The path to the first difference (node types along the way).
fn first_diff(a: &Value, b: &Value, path: &mut Vec<String>) -> Option<String> {
    if same(a, b) {
        return None;
    }
    if let (Value::Array(x), Value::Array(y)) = (a, b) {
        if x.first() == y.first() && x.len() == y.len() {
            path.push(x.first().and_then(Value::as_str).unwrap_or("?").to_string());
            for (i, (p, q)) in x.iter().zip(y).enumerate().skip(1) {
                if !same(p, q) {
                    path.push(format!("#{i}"));
                    return first_diff(p, q, path);
                }
            }
        }
    }
    let short = |v: &Value| {
        let s = v.to_string();
        if s.len() > 300 {
            format!("{}…", &s[..300])
        } else {
            s
        }
    };
    Some(format!(
        "{}\n      ours:  {}\n      nikic: {}",
        path.join(" > "),
        short(a),
        short(b)
    ))
}

fn main() {
    // Deep ASTs: compare on a thread with a large stack.
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(run)
        .unwrap()
        .join()
        .unwrap();
}

fn run() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let oracle = &args[0];
    let mut show = 10usize;
    let mut invalid = std::collections::HashSet::new();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--show" => {
                show = args[i + 1].parse().unwrap();
                i += 1;
            }
            "--skip-invalid" => {
                invalid.extend(
                    std::fs::read_to_string(&args[i + 1])
                        .unwrap()
                        .lines()
                        .map(String::from),
                );
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    let text = std::fs::read_to_string(oracle).unwrap();
    let (mut total, mut matched, mut lossy, mut ours_rejected, mut lower_failed, mut mismatched) =
        (0, 0, 0, 0, 0, 0);
    let (mut both_rejected, mut only_nikic_rejected, mut non_utf8) = (0, 0, 0);
    let mut shown = 0;
    let mut by_kind: std::collections::BTreeMap<String, usize> = Default::default();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let mut de = serde_json::Deserializer::from_str(line);
        de.disable_recursion_limit();
        let rec = <Value as serde::Deserialize>::deserialize(&mut de).unwrap();
        let path = rec["path"].as_str().unwrap();
        let Ok(raw) = std::fs::read(path) else {
            continue;
        };
        // The parser works on decoded text: files that are not UTF-8 are
        // compared after the editor would have decoded them, so skip them.
        let Ok(src) = String::from_utf8(raw) else {
            non_utf8 += 1;
            continue;
        };
        let parse = rustphp_syntax::php::parse(&src);
        let root = parse.syntax_node();
        if root.text() != src.as_str() {
            lossy += 1;
        }
        if rec["ok"] != Value::Bool(true) {
            if parse.errors().is_empty() {
                only_nikic_rejected += 1;
            } else {
                both_rejected += 1;
            }
            continue;
        }
        if invalid.contains(path) {
            continue;
        }
        total += 1;
        if !parse.errors().is_empty() {
            ours_rejected += 1;
            if shown < show {
                shown += 1;
                println!("REJECTED {path}: {}", parse.errors()[0].message);
            }
            continue;
        }
        match php_nikic::file(&root) {
            Err(e) => {
                lower_failed += 1;
                *by_kind.entry(format!("lowering: {e}")).or_default() += 1;
                if shown < show {
                    shown += 1;
                    println!("LOWERING {path}: {e}");
                }
            }
            Ok(ours) => {
                if same(&ours, &rec["ast"]) {
                    matched += 1;
                } else {
                    mismatched += 1;
                    let diff = first_diff(&ours, &rec["ast"], &mut Vec::new()).unwrap_or_default();
                    let key = diff
                        .lines()
                        .next()
                        .unwrap_or("")
                        .rsplit(" > ")
                        .nth(1)
                        .unwrap_or("")
                        .to_string();
                    *by_kind.entry(key).or_default() += 1;
                    if shown < show {
                        shown += 1;
                        println!("MISMATCH {path}\n    {diff}");
                    }
                }
            }
        }
    }
    println!("\ntop mismatch locations:");
    let mut kinds: Vec<_> = by_kind.into_iter().collect();
    kinds.sort_by_key(|k| std::cmp::Reverse(k.1));
    for (k, n) in kinds.iter().take(25) {
        println!("  {n:6} {k}");
    }
    println!(
        "\nvalid files: {total}, identical ASTs: {matched} ({:.2}%), mismatched: {mismatched}, \
         lowering failed: {lower_failed}, rejected by us: {ours_rejected}; lossy CSTs: {lossy}; \
         nikic-rejected: {} (we reject {both_rejected}); skipped non-UTF-8: {non_utf8}",
        100.0 * matched as f64 / total.max(1) as f64,
        both_rejected + only_nikic_rejected
    );
}

/// The fixed in-repo goldens: `support/php/goldens/*.php` and their nikic
/// ASTs (`nikic.jsonl`, regenerate with `nikic_dump.php`).
/// Run with `cargo test -p rustphp-syntax --example php_golden`.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_goldens_match_nikic() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/support/php/goldens");
        let oracle = std::fs::read_to_string(dir.join("nikic.jsonl")).unwrap();
        let mut checked = 0;
        for line in oracle.lines().filter(|l| !l.trim().is_empty()) {
            let rec: Value = serde_json::from_str(line).unwrap();
            let name = rec["path"].as_str().unwrap();
            let src = std::fs::read_to_string(dir.join(name)).unwrap();
            let parse = rustphp_syntax::php::parse(&src);
            assert_eq!(
                parse.syntax_node().text().to_string(),
                src,
                "{name}: round-trip"
            );
            assert!(parse.errors().is_empty(), "{name}: {:?}", parse.errors());
            let ours =
                php_nikic::file(&parse.syntax_node()).unwrap_or_else(|e| panic!("{name}: {e}"));
            if let Some(diff) = first_diff(&ours, &rec["ast"], &mut Vec::new()) {
                panic!("{name}: {diff}");
            }
            checked += 1;
        }
        assert_eq!(checked, 21);
    }
}
