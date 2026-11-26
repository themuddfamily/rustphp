//! PHP lexer golden tests: token boundaries in `tests/php_lexer/*` agree with
//! PHP 8.4's `token_get_all()` (the `.tokens` files were generated with
//! `token_get_all` as `NAME<TAB>offset<TAB>length` lines), and every fixture
//! round-trips losslessly.

use std::path::Path;

use rustphp_syntax::php::{self, LexOptions};

fn fixtures() -> Vec<std::path::PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/php_lexer");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e != "tokens"))
        .collect();
    files.sort();
    assert!(files.len() >= 5, "fixtures missing in {}", dir.display());
    files
}

fn dump(src: &str) -> String {
    let (tokens, _) = php::tokenize(src);
    let mut out = String::new();
    for t in tokens {
        out.push_str(&format!(
            "{}\t{}\t{}\n",
            t.kind.php_name(),
            u32::from(t.range.start()),
            u32::from(t.range.len())
        ));
    }
    out
}

#[test]
fn token_boundaries_match_token_get_all() {
    for path in fixtures() {
        let golden = path.with_file_name(format!(
            "{}.tokens",
            path.file_name().unwrap().to_str().unwrap()
        ));
        let Ok(expected) = std::fs::read_to_string(&golden) else {
            continue;
        };
        let src = std::fs::read_to_string(&path).unwrap();
        let actual = dump(&src);
        if actual != expected {
            // Report the first differing token with its text for context.
            for (n, (a, e)) in actual.lines().zip(expected.lines()).enumerate() {
                if a != e {
                    let field = |l: &str, i: usize| -> usize {
                        l.split('\t').nth(i).unwrap().parse().unwrap()
                    };
                    let at = field(e, 1);
                    let ctx = &src[at..(at + 40).min(src.len())];
                    panic!(
                        "{}: token #{n} differs: got `{a}`, PHP says `{e}` at {ctx:?}",
                        path.display()
                    );
                }
            }
            panic!(
                "{}: token count differs: {} vs {}",
                path.display(),
                actual.lines().count(),
                expected.lines().count()
            );
        }
    }
}

#[test]
fn fixtures_round_trip_without_errors() {
    for path in fixtures() {
        let src = std::fs::read_to_string(&path).unwrap();
        let (tokens, errors) = php::tokenize(&src);
        let text: String = tokens.iter().map(|t| t.text(&src)).collect();
        assert_eq!(text, src, "{}", path.display());
        assert!(errors.is_empty(), "{}: {errors:?}", path.display());
        // Short open tags only change inline HTML handling; still lossless.
        let short = php::lex(
            &src,
            LexOptions {
                short_open_tag: true,
            },
        );
        let text: String = short.tokens().iter().map(|t| t.text(&src)).collect();
        assert_eq!(text, src);
    }
}

/// Opt-in: `PHP_LEXER_CORPUS=<dir> cargo test -p rustphp-syntax --test
/// php_lexer -- --ignored` compares every `*.php` under `<dir>` with the
/// `token_get_all()` of the `php` binary on `PATH`.
#[test]
#[ignore]
fn corpus_matches_local_php() {
    let Ok(dir) = std::env::var("PHP_LEXER_CORPUS") else {
        return;
    };
    const DUMP: &str = r#"foreach (array_slice($argv, 1) as $f) { $off = 0; echo "== $f\n";
        foreach (token_get_all(file_get_contents($f)) as $t) {
            if (is_array($t)) { $n = token_name($t[0]); $x = $t[1]; } else { $n = $t === 'b"' ? '"' : $t; $x = $t; }
            echo $n, "\t", $off, "\t", strlen($x), "\n"; $off += strlen($x); } }"#;
    let mut files = Vec::new();
    let mut stack = vec![std::path::PathBuf::from(dir)];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "php") {
                files.push(p);
            }
        }
    }
    files.sort();
    let mut failures = Vec::new();
    let mut compared = 0;
    for chunk in files.chunks(200) {
        let out = std::process::Command::new("php")
            .arg("-r")
            .arg(DUMP)
            .arg("--")
            .args(chunk)
            .output()
            .expect("php on PATH");
        let out = String::from_utf8(out.stdout).unwrap();
        for section in out.split("== ").skip(1) {
            let (name, expected) = section.split_once('\n').unwrap();
            let Ok(src) = std::fs::read_to_string(name) else {
                continue; // not UTF-8
            };
            compared += 1;
            if dump(&src) != expected {
                failures.push(name.to_string());
            }
        }
    }
    eprintln!("compared {compared} of {} files", files.len());
    assert!(compared > 0);
    assert!(
        failures.is_empty(),
        "{} of {compared} files differ: {failures:#?}",
        failures.len()
    );
}
