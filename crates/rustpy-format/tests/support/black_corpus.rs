//! Offline upstream-oracle assessment. This never invokes Python or Black.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
pub struct Manifest {
    pub revision: String,
    pub tag: String,
    pub files: Vec<Entry>,
}
#[derive(Deserialize)]
pub struct Entry {
    pub file: String,
    pub sha256: String,
    pub bytes: usize,
}
#[derive(Serialize)]
pub struct Assessment {
    pub revision: String,
    pub tag: String,
    pub total: usize,
    pub exact: usize,
    pub different: usize,
    pub refused: usize,
    pub unsupported: usize,
    pub unstable: usize,
    pub comments_changed: usize,
    pub cases: Vec<CaseResult>,
}
#[derive(Serialize)]
pub struct CaseResult {
    pub file: String,
    pub status: String,
    pub detail: String,
}
pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/black_corpus")
}
pub fn verified_manifest() -> Result<Manifest, String> {
    let root = root();
    let manifest: Manifest = serde_json::from_slice(
        &std::fs::read(root.join("manifest.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    if manifest.revision != "6305bf1ae645ab7541be4f5028a86239316178eb"
        || manifest.files.len() != 197
    {
        return Err("unexpected upstream revision or incomplete inventory".into());
    }
    let mut names = std::collections::BTreeSet::new();
    for entry in &manifest.files {
        if Path::new(&entry.file).components().count() != 1 || !names.insert(&entry.file) {
            return Err("invalid or duplicate corpus path".into());
        }
        let bytes =
            std::fs::read(root.join("cases").join(&entry.file)).map_err(|e| e.to_string())?;
        if bytes.len() != entry.bytes || format!("{:x}", Sha256::digest(&bytes)) != entry.sha256 {
            return Err(format!(
                "upstream fixture integrity mismatch: {}",
                entry.file
            ));
        }
    }
    let actual = std::fs::read_dir(root.join("cases"))
        .map_err(|e| e.to_string())?
        .count();
    if actual != names.len() {
        return Err("unmanifested corpus entries".into());
    }
    Ok(manifest)
}

/// Implements Black's tests/util.py input/output protocol, including whitespace
/// placeholder removal. Unsupported flags remain visible in the assessment.
pub fn fixture(text: &str) -> (Vec<String>, String, String) {
    let mut flags = Vec::new();
    let mut input = String::new();
    let mut output = String::new();
    let mut after = false;
    for line in text.split_inclusive('\n') {
        if input.is_empty() && !after {
            if let Some(raw) = line.strip_prefix("# flags: ") {
                flags.extend(raw.split_whitespace().map(str::to_owned));
                if !raw.contains("--line-ranges") {
                    continue;
                }
            }
        }
        if line.trim_end() == "# output" {
            after = true;
            continue;
        }
        let line = line.replace(
            "# EMPTY LINE WITH WHITESPACE (this comment will be removed)",
            "",
        );
        if after {
            output.push_str(&line);
        } else {
            input.push_str(&line);
        }
    }
    if output.is_empty() {
        output.clone_from(&input);
    }
    fn trim(s: &str) -> String {
        format!(
            "{}\n",
            s.trim_matches(|c: char| c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c))
        )
    }
    (flags, trim(&input), trim(&output))
}
fn options(flags: &[String]) -> Result<rustpy_format::FormatOptions, String> {
    let mut options = rustpy_format::FormatOptions::black();
    for flag in flags {
        if let Some(value) = flag.strip_prefix("--line-length=") {
            options.max_line_length = value.parse().map_err(|_| format!("invalid {flag}"))?;
        } else if flag == "--skip-string-normalization" {
            options.quote = rustpy_format::QuoteStyle::Preserve;
        } else if flag == "--skip-magic-trailing-comma" {
            options.magic_trailing_comma = false;
        } else if flag == "--fast" || flag.starts_with("--minimum-version=") {
            // Runner metadata, not formatting options. RustPy retains safety checks.
        } else {
            return Err(format!("unsupported upstream fixture mode: {flag}"));
        }
    }
    Ok(options)
}
pub fn assess() -> Result<Assessment, String> {
    let manifest = verified_manifest()?;
    let mut report = Assessment {
        revision: manifest.revision,
        tag: manifest.tag,
        total: manifest.files.len(),
        exact: 0,
        different: 0,
        refused: 0,
        unsupported: 0,
        unstable: 0,
        comments_changed: 0,
        cases: Vec::new(),
    };
    for entry in manifest.files {
        let raw = std::fs::read_to_string(root().join("cases").join(&entry.file))
            .map_err(|e| e.to_string())?;
        let (flags, source, expected) = fixture(&raw);
        let (status, detail) = match options(&flags) {
            Err(reason) => {
                report.unsupported += 1;
                ("unsupported", reason)
            }
            Ok(options) => match rustpy_format::format_source(&source, &options) {
                Err(error) => {
                    report.refused += 1;
                    ("refused", error.to_string())
                }
                Ok(actual) => {
                    if !rustpy_format::comments_preserved(&source, &actual) {
                        report.comments_changed += 1;
                        (
                            "comments_changed",
                            "comment payload/multiplicity changed".into(),
                        )
                    } else if rustpy_format::format_source(&actual, &options)
                        .as_ref()
                        .ok()
                        != Some(&actual)
                    {
                        report.unstable += 1;
                        (
                            "unstable",
                            "second formatting pass differs or refuses".into(),
                        )
                    } else if actual == expected {
                        report.exact += 1;
                        ("exact", String::new())
                    } else {
                        report.different += 1;
                        let line = actual
                            .lines()
                            .zip(expected.lines())
                            .position(|(a, b)| a != b)
                            .unwrap_or_else(|| {
                                actual.lines().count().min(expected.lines().count())
                            })
                            + 1;
                        (
                            "different",
                            format!(
                                "first difference at line {line}; actual {} bytes, expected {} bytes",
                                actual.len(),
                                expected.len()
                            ),
                        )
                    }
                }
            },
        };
        report.cases.push(CaseResult {
            file: entry.file,
            status: status.into(),
            detail,
        });
    }
    Ok(report)
}
