//! Finite engine comparisons reserved for explicit final acceptance.
use super::*;
use rustphp_semantic::php::MemorySource;
use std::sync::Arc;

#[test]
fn switch_conversion_preserves_runtime_trace_and_temporary_lifetimes() {
    let Some(php) = std::env::var_os("RUSTPHP_PHP_REFACTOR_ACCEPTANCE") else {
        return;
    };
    let cases = [
        r#"<?php
$GLOBALS['trace'] = [];
class Probe {
    public function __construct() { $GLOBALS['trace'][] = 'create'; }
    public function __destruct() { $GLOBALS['trace'][] = 'destroy'; }
}
function record($value) { $GLOBALS['trace'][] = $value; return $value; }
function target() {
    try {
        switch (new Probe()) {
            case new Probe(): return record('arm');
            default: return record('default');
        }
    } finally { record('outer finally'); }
}
$result = target();
echo json_encode([$result, $GLOBALS['trace']]);
"#,
        r#"<?php
function record($value) { $GLOBALS['trace'][] = $value; return $value; }
function target($value) {
    switch (record($value)) {
        case false: return record('false');
        case record('0'): return record('zero');
        default: return record('other');
    }
}
$results = [];
foreach ([0, '0', false, [], 1, null] as $input) {
    $GLOBALS['trace'] = [];
    $result = target($input);
    $results[] = [$result, $GLOBALS['trace']];
}
echo json_encode($results);
"#,
    ];
    let directory = tempfile::tempdir().unwrap();
    for (index, source) in cases.iter().enumerate() {
        let path = Path::new("/project/fixture.php");
        let files = MemorySource::new();
        files.insert(path, source);
        let db = PhpDb::new(Arc::new(files));
        let proposal = intentions_at(
            &db,
            path,
            TextSize::new(source.find("switch").unwrap() as u32),
            &Options::default(),
            &|_| Vec::new(),
        )
        .into_iter()
        .find(|proposal| proposal.title == "Convert 'switch' to 'match'")
        .unwrap();
        let mut converted = source.to_string();
        for (range, replacement) in proposal.edits.into_iter().rev() {
            converted.replace_range(
                usize::from(range.start())..usize::from(range.end()),
                &replacement,
            );
        }
        let mut output = Vec::new();
        for (suffix, code) in [("before", source.to_string()), ("after", converted)] {
            let file = directory.path().join(format!("{index}-{suffix}.php"));
            std::fs::write(&file, code).unwrap();
            let result = std::process::Command::new(&php)
                .arg(&file)
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            output.push(result.stdout);
        }
        assert_eq!(output[0], output[1], "fixture {index}");
    }
}
