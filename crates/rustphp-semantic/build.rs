//! Embeds the bundled typeshed stubs into the binary as one deflate-compressed blob.
//!
//! The stubs are ~30 MB of text, and every executable that links rustphp-semantic with the
//! `typeshed` feature carried them uncompressed. `src/typeshed.rs` decompresses the blob once,
//! on first use, and serves `&'static str` slices of it through the same tables as before.

use std::fmt::Write;
use std::io::Write as _;
use std::path::Path;

fn main() {
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let out_dir = std::env::var("OUT_DIR").unwrap();
    let stdlib = Path::new(&manifest).join("typeshed").join("stdlib");
    println!("cargo:rerun-if-changed={}", stdlib.display());
    // Without the `typeshed` feature (the PHP-only default `rustphp` build) no
    // stubs are embedded: the tables below stay empty.
    let embed = std::env::var_os("CARGO_FEATURE_TYPESHED").is_some();
    let mut files = Vec::new();
    if embed {
        collect(&stdlib, &stdlib, &mut files);
    }
    files.sort();
    let third_party = Path::new(&manifest).join("typeshed").join("stubs");
    println!("cargo:rerun-if-changed={}", third_party.display());
    let mut third_files = Vec::new();
    if embed {
        collect(&third_party, &third_party, &mut third_files);
    }
    third_files.sort();

    // (table entry path, source file) in the order of the former tables.
    let mut stdlib_entries = Vec::new();
    for rel in &files {
        stdlib_entries.push((rel.replace('\\', "/"), stdlib.join(rel)));
    }
    let mut third_entries = Vec::new();
    for rel in &third_files {
        if !rel.ends_with(".pyi") {
            continue;
        }
        let normalized = rel.replace('\\', "/");
        let Some((_, module_path)) = normalized.split_once('/') else {
            continue;
        };
        third_entries.push((module_path.to_string(), third_party.join(rel)));
    }

    let mut blob = Vec::new();
    let mut out = String::new();
    for (name, entries) in [
        ("STDLIB_INDEX", &stdlib_entries),
        ("THIRD_PARTY_INDEX", &third_entries),
    ] {
        writeln!(
            out,
            "/// `(relative path, offset, length)` in the decompressed blob, sorted by path."
        )
        .unwrap();
        writeln!(out, "static {name}: &[(&str, usize, usize)] = &[").unwrap();
        for (path, file) in entries.iter() {
            let text = std::fs::read_to_string(file).unwrap();
            writeln!(out, "    ({:?}, {}, {}),", path, blob.len(), text.len()).unwrap();
            blob.extend_from_slice(text.as_bytes());
        }
        writeln!(out, "];").unwrap();
    }
    let mut encoder = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(&blob).unwrap();
    let compressed = encoder.finish().unwrap();
    writeln!(out, "/// Length of the decompressed blob.").unwrap();
    writeln!(out, "const BLOB_LEN: usize = {};", blob.len()).unwrap();
    writeln!(
        out,
        "/// The deflate-compressed concatenation of every bundled stub."
    )
    .unwrap();
    writeln!(
        out,
        "static BLOB: &[u8] = include_bytes!(concat!(env!(\"OUT_DIR\"), \"/typeshed.deflate\"));"
    )
    .unwrap();
    std::fs::write(Path::new(&out_dir).join("typeshed.deflate"), compressed).unwrap();
    std::fs::write(Path::new(&out_dir).join("typeshed_data.rs"), out).unwrap();
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if p.file_name().and_then(|n| n.to_str()) != Some("@tests") {
                collect(root, &p, out);
            }
        } else if p.extension().and_then(|e| e.to_str()) == Some("pyi")
            || p.file_name().and_then(|n| n.to_str()) == Some("VERSIONS")
        {
            out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
        }
    }
}
