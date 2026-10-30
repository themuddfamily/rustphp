//! Native byte fixtures: never invoke PHP, archive tools, or archive stubs.
use super::*;
use std::io::Write;
const STUB: &[u8] = b"<?php throw new Exception('must not execute'); __HALT_COMPILER();";
fn crc(bytes: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(bytes);
    c.sum()
}
fn compressed(bytes: &[u8], method: u16) -> Vec<u8> {
    match method {
        8 => {
            let mut w =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
            w.write_all(bytes).unwrap();
            w.finish().unwrap()
        }
        12 => {
            let mut w = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
            w.write_all(bytes).unwrap();
            w.finish().unwrap()
        }
        _ => bytes.to_vec(),
    }
}
fn tar_append(out: &mut Vec<u8>, name: &str, bytes: &[u8], ty: u8, link: &str) {
    let mut h = [0u8; 512];
    assert!(name.len() <= 100);
    h[..name.len()].copy_from_slice(name.as_bytes());
    h[100..108].copy_from_slice(b"0000640\0");
    h[124..136].copy_from_slice(format!("{:011o}\0", bytes.len()).as_bytes());
    h[136..148].copy_from_slice(b"14524770400\0");
    h[148..156].fill(b' ');
    h[156] = ty;
    h[157..157 + link.len()].copy_from_slice(link.as_bytes());
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    let checksum = h.iter().map(|b| u32::from(*b)).sum::<u32>();
    h[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
    out.extend(h);
    out.extend(bytes);
    out.resize(out.len().next_multiple_of(512), 0);
}
fn tar_files(files: &[(&str, &[u8])], sign: bool) -> Vec<u8> {
    let mut out = Vec::new();
    tar_append(&mut out, ".phar/stub.php", STUB, b'0', "");
    for (name, bytes) in files {
        tar_append(&mut out, name, bytes, b'0', "")
    }
    if sign {
        let mut record = 3u32.to_le_bytes().to_vec();
        record.extend(32u32.to_le_bytes());
        record.extend(sha2::Sha256::digest(&out));
        tar_append(&mut out, ".phar/signature.bin", &record, b'0', "")
    }
    out.extend([0; 1024]);
    out
}
fn zip_entry(
    local: &mut Vec<u8>,
    central: &mut Vec<u8>,
    name: &str,
    data: &[u8],
    method: u16,
    stream: bool,
) {
    let raw = compressed(data, method);
    let offset = local.len() as u32;
    let flags = if stream { 8u16 } else { 0 };
    let checksum = crc(data);
    let mut lh = b"PK\x03\x04".to_vec();
    lh.extend(20u16.to_le_bytes());
    lh.extend(flags.to_le_bytes());
    lh.extend(method.to_le_bytes());
    lh.extend(0u16.to_le_bytes());
    lh.extend(0x5821u16.to_le_bytes());
    for value in [checksum, raw.len() as u32, data.len() as u32] {
        lh.extend(if stream { 0 } else { value }.to_le_bytes())
    }
    lh.extend((name.len() as u16).to_le_bytes());
    lh.extend(0u16.to_le_bytes());
    lh.extend(name.as_bytes());
    local.extend(lh);
    local.extend(&raw);
    if stream {
        local.extend(b"PK\x07\x08");
        for value in [checksum, raw.len() as u32, data.len() as u32] {
            local.extend(value.to_le_bytes())
        }
    }
    central.extend(b"PK\x01\x02");
    central.extend(0x0314u16.to_le_bytes());
    central.extend(20u16.to_le_bytes());
    central.extend(flags.to_le_bytes());
    central.extend(method.to_le_bytes());
    central.extend(0u16.to_le_bytes());
    central.extend(0x5821u16.to_le_bytes());
    for value in [checksum, raw.len() as u32, data.len() as u32] {
        central.extend(value.to_le_bytes())
    }
    central.extend((name.len() as u16).to_le_bytes());
    for _ in 0..4 {
        central.extend(0u16.to_le_bytes())
    }
    central.extend((0o100640u32 << 16).to_le_bytes());
    central.extend(offset.to_le_bytes());
    central.extend(name.as_bytes());
}
fn zip_files(files: &[(&str, &[u8], u16, bool)], sign: bool, comment: &[u8]) -> Vec<u8> {
    let (mut local, mut central) = (Vec::new(), Vec::new());
    zip_entry(&mut local, &mut central, ".phar/stub.php", STUB, 0, false);
    for (name, bytes, method, stream) in files {
        zip_entry(&mut local, &mut central, name, bytes, *method, *stream)
    }
    let mut count = files.len() + 1;
    if sign {
        let mut h = sha2::Sha256::new();
        h.update(&local);
        h.update(&central);
        h.update(comment);
        let mut record = 3u32.to_le_bytes().to_vec();
        record.extend(32u32.to_le_bytes());
        record.extend(h.finalize());
        zip_entry(
            &mut local,
            &mut central,
            ".phar/signature.bin",
            &record,
            0,
            false,
        );
        count += 1;
    }
    let start = local.len() as u32;
    let size = central.len() as u32;
    local.extend(central);
    local.extend(b"PK\x05\x06");
    for n in [0, 0, count as u16, count as u16] {
        local.extend(n.to_le_bytes())
    }
    local.extend(size.to_le_bytes());
    local.extend(start.to_le_bytes());
    local.extend((comment.len() as u16).to_le_bytes());
    local.extend(comment);
    local
}
fn native_bzip(name: &str, data: &[u8]) -> Vec<u8> {
    let raw = compressed(data, 12);
    let mut manifest = 1u32.to_le_bytes().to_vec();
    manifest.extend(0x1110u16.to_be_bytes());
    manifest.extend(0x10000u32.to_le_bytes());
    manifest.extend(0u32.to_le_bytes());
    manifest.extend(0u32.to_le_bytes());
    manifest.extend((name.len() as u32).to_le_bytes());
    manifest.extend(name.as_bytes());
    for v in [
        data.len() as u32,
        0,
        raw.len() as u32,
        crc(data),
        BZIP2 | 0o644,
        0,
    ] {
        manifest.extend(v.to_le_bytes())
    }
    let mut out = b"<?php __HALT_COMPILER();\n".to_vec();
    out.extend((manifest.len() as u32).to_le_bytes());
    out.extend(manifest);
    out.extend(raw);
    out.extend(sha2::Sha256::digest(&out));
    out.extend(3u32.to_le_bytes());
    out.extend(b"GBMB");
    out
}
fn parse(bytes: Vec<u8>) -> PharArchive {
    PharArchive::parse(Path::new("/project/tool.phar"), bytes).unwrap()
}
#[test]
fn actual_tar_helper_supports_common_api_and_verified_signature() {
    let archive = parse(tests_support::build_tar_phar(&[
        ("src/A.php", "<?php class A {}"),
        ("src/sub/B.php", "<?php class B {}"),
    ]));
    assert_eq!(archive.entries().len(), 3);
    assert_eq!(archive.signature(), &PharSignature::Verified("SHA-256"));
    assert_eq!(
        archive.read(archive.entry("src/A.php").unwrap()).unwrap(),
        b"<?php class A {}"
    );
    assert!(archive.list("src").contains(&("sub".into(), true)));
    assert!(archive.stub().contains("__HALT_COMPILER"));
    assert!(archive.api_version().contains("TAR"));
}
#[test]
fn tar_reserved_metadata_is_opaque_and_never_unserialized() {
    let metadata = b"O:7:\"Exploit\":0:{}";
    let archive = parse(tar_files(
        &[
            (".phar/alias.txt", b"application"),
            (".phar/.metadata.bin", metadata),
            ("src/A.php", b"<?php class A {}"),
        ],
        false,
    ));
    assert_eq!(archive.alias(), "application");
    assert_eq!(archive.metadata().as_bytes(), metadata);
    assert_eq!(archive.stub().as_bytes(), STUB);
    assert_eq!(archive.signature(), &PharSignature::None);
}
#[test]
fn zip_stored_deflate_bzip_and_streaming_descriptors_share_read_api() {
    let archive = parse(zip_files(
        &[
            ("a.php", b"<?php class A {}", 0, false),
            ("b.php", b"<?php class B {}", 8, true),
            ("c.php", b"<?php class C {}", 12, false),
        ],
        true,
        b"a:0:{}",
    ));
    assert_eq!(archive.signature(), &PharSignature::Verified("SHA-256"));
    assert_eq!(archive.metadata(), "a:0:{}");
    for (name, kind) in [("a.php", "none"), ("b.php", "gzip"), ("c.php", "bzip2")] {
        let entry = archive.entry(name).unwrap();
        assert_eq!(entry.compression(), kind);
        assert!(archive.read(entry).unwrap().starts_with(b"<?php"));
        assert_eq!(entry.permissions(), 0o640);
    }
}
#[test]
fn native_bzip_entry_uses_crc_size_and_signature() {
    let archive = parse(native_bzip("src/A.php", b"<?php class A {}"));
    let entry = archive.entry("src/A.php").unwrap();
    assert_eq!(entry.compression(), "bzip2");
    assert_eq!(archive.read(entry).unwrap(), b"<?php class A {}");
    assert_eq!(archive.signature(), &PharSignature::Verified("SHA-256"));
}
#[test]
fn complete_gzip_and_bzip_wrappers_are_detected_by_bytes() {
    let tar = tar_files(&[("a.php", b"<?php")], true);
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar).unwrap();
    let gzip = gz.finish().unwrap();
    let bzip = compressed(&tar, 12);
    for bytes in [gzip, bzip] {
        let archive = parse(bytes);
        assert_eq!(archive.signature(), &PharSignature::Verified("SHA-256"));
        assert_eq!(
            archive.read(archive.entry("a.php").unwrap()).unwrap(),
            b"<?php"
        );
    }
}
#[test]
fn tar_checksum_truncation_signature_damage_and_post_signature_entries_are_detected() {
    let mut bad = tar_files(&[("a.php", b"<?php")], true);
    bad[0] ^= 1;
    assert!(PharArchive::parse(Path::new("x"), bad).is_err());
    let mut bad = tar_files(&[("a.php", b"<?php")], true);
    bad.truncate(bad.len() - 1025);
    assert!(PharArchive::parse(Path::new("x"), bad).is_err());
    let mut bad = tar_files(&[("a.php", b"<?php")], true);
    let archive = parse(bad.clone());
    let at = archive.entry("a.php").unwrap().offset as usize;
    bad[at] ^= 1;
    assert_eq!(parse(bad).signature(), &PharSignature::Invalid("SHA-256"));
    let mut bad = tar_files(&[], true);
    bad.truncate(bad.len() - 1024);
    tar_append(&mut bad, "late.php", b"<?php", b'0', "");
    bad.extend([0; 1024]);
    assert!(PharArchive::parse(Path::new("x"), bad).is_err());
}
#[test]
fn zip_payload_crc_and_signature_are_independent_honest_checks() {
    let bytes = zip_files(
        &[("a.php", b"<?php class A {}", 0, false)],
        true,
        b"metadata",
    );
    let original = parse(bytes.clone());
    let at = original.entry("a.php").unwrap().offset as usize;
    let mut bad = bytes;
    bad[at] ^= 1;
    let archive = parse(bad);
    assert_eq!(archive.signature(), &PharSignature::Invalid("SHA-256"));
    assert!(archive.read(archive.entry("a.php").unwrap()).is_err());
}
#[test]
fn unsafe_and_duplicate_paths_are_rejected_in_all_containers() {
    for path in [
        "../escape.php",
        "/absolute.php",
        "a/../b.php",
        "a\\b.php",
        "C:drive.php",
    ] {
        for bytes in [
            tar_files(&[(path, b"<?php")], false),
            zip_files(&[(path, b"<?php", 0, false)], false, b""),
            native_bzip(path, b"<?php"),
        ] {
            assert!(PharArchive::parse(Path::new("x"), bytes).is_err(), "{path}");
        }
    }
    for bytes in [
        tar_files(&[("a.php", b"1"), ("a.php", b"2")], false),
        zip_files(
            &[("a.php", b"1", 0, false), ("a.php", b"2", 0, false)],
            false,
            b"",
        ),
    ] {
        assert!(PharArchive::parse(Path::new("x"), bytes).is_err());
    }
}
#[test]
fn gnu_names_pax_ignored_paths_empty_directories_and_internal_links_are_supported() {
    let mut out = Vec::new();
    tar_append(&mut out, ".phar/stub.php", STUB, b'0', "");
    tar_append(
        &mut out,
        "pax",
        b"30 path=../../must-not-apply.php\n",
        b'x',
        "",
    );
    tar_append(&mut out, "empty", b"", b'5', "");
    let long = format!("src/{}/A.php", "nested/".repeat(20));
    tar_append(
        &mut out,
        "././@LongLink",
        format!("{long}\0").as_bytes(),
        b'L',
        "",
    );
    tar_append(&mut out, "placeholder", b"<?php class A {}", b'0', "");
    tar_append(&mut out, "src/target.php", b"<?php class A {}", b'0', "");
    tar_append(&mut out, "src/link.php", b"", b'2', "target.php");
    out.extend([0; 1024]);
    let archive = parse(out);
    assert!(archive.list("").contains(&("empty".into(), true)));
    assert!(archive.entry(&long).is_some());
    assert_eq!(
        archive
            .read(archive.entry("src/link.php").unwrap())
            .unwrap(),
        b"<?php class A {}"
    );
}
#[test]
fn escaping_dangling_and_cyclic_tar_links_are_not_followed() {
    for links in [
        vec![("a", "../outside")],
        vec![("a", "absent")],
        vec![("a", "b"), ("b", "a")],
    ] {
        let mut out = Vec::new();
        tar_append(&mut out, ".phar/stub.php", STUB, b'0', "");
        for (name, target) in links {
            tar_append(&mut out, name, b"", b'2', target)
        }
        out.extend([0; 1024]);
        assert!(PharArchive::parse(Path::new("x"), out).is_err());
    }
}
#[test]
fn truncated_or_trailing_compression_streams_and_false_decoded_lengths_are_rejected() {
    let encoded = compressed(b"hello", 12);
    let mut truncated = encoded.clone();
    truncated.pop();
    assert!(containers::decode(&truncated, 5, BZIP2).is_err());
    let mut trailing = encoded;
    trailing.extend(b"junk");
    assert!(containers::decode(&trailing, 5, BZIP2).is_err());
    assert!(containers::decode(&compressed(b"longer", 8), 2, ZLIB).is_err());
    assert!(containers::decode(&[3], 0, ZLIB).is_err());
    assert!(containers::decode(b"", MAX_ENTRY_BYTES + 1, BZIP2).is_err());
}
#[test]
fn malformed_zip_local_headers_and_directory_bounds_are_rejected() {
    let bytes = zip_files(&[("a.php", b"<?php", 8, true)], false, b"");
    let mut bad = bytes.clone();
    bad[8] = 12;
    assert!(PharArchive::parse(Path::new("x"), bad).is_err());
    let mut bad = bytes.clone();
    let end = bad.len();
    bad[end - 6..end - 2].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(PharArchive::parse(Path::new("x"), bad).is_err());
    let mut bad = bytes;
    bad.truncate(bad.len() - 1);
    assert!(PharArchive::parse(Path::new("x"), bad).is_err());
}
#[test]
fn declaration_budgets_apply_before_reading_or_allocating_entry_payloads() {
    let mut total = MAX_TOTAL_BYTES;
    assert!(containers::budget(1, &mut total).is_err());
    assert!(containers::budget(MAX_ENTRY_BYTES as u64 + 1, &mut 0).is_err());
    let mut bytes = native_bzip("a.php", b"x");
    let name_at = bytes.windows(5).position(|w| w == b"a.php").unwrap();
    bytes[name_at + 5..name_at + 9].copy_from_slice(&((MAX_ENTRY_BYTES + 1) as u32).to_le_bytes());
    assert!(PharArchive::parse(Path::new("x"), bytes).is_err());
}
#[test]
fn a_foreign_entry_cannot_select_data_in_another_archive() {
    let a = parse(native_bzip("a", b"a"));
    let b = parse(native_bzip("b", b"bb"));
    assert!(a.read(b.entry("b").unwrap()).is_err());
}
#[test]
fn discovery_and_urls_share_all_physical_compound_suffixes() {
    for suffix in EXTENSIONS {
        let path = PathBuf::from(format!("/project/tool{suffix}"));
        assert!(is_phar_path(&path));
        let url = phar_url(&path, "src/A.php");
        assert_eq!(split_phar_url(&url), Some((path, "src/A.php".into())));
        assert!(!is_phar_path(Path::new(&url)));
    }
    assert!(!is_phar_path(Path::new("thing.phar.zip.bak")));
    assert!(is_phar_path(Path::new("TOOL.PHAR.TAR.GZ")));
}
#[test]
fn ordinary_tar_and_zip_data_archives_do_not_impersonate_executable_phars() {
    let mut tar = Vec::new();
    tar_append(&mut tar, "a.php", b"<?php", b'0', "");
    tar.extend([0; 1024]);
    assert!(PharArchive::parse(Path::new("x"), tar).is_err());
    let (mut local, mut central) = (Vec::new(), Vec::new());
    zip_entry(&mut local, &mut central, "data", b"x", 0, false);
    assert!(PharArchive::parse(Path::new("x"), local).is_err());
}
#[test]
fn sha512_verifies_but_present_unsupported_crypto_is_never_reported_verified() {
    for kind in [4u32, 1u32, 0x10u32] {
        let mut bytes = Vec::new();
        tar_append(&mut bytes, ".phar/stub.php", STUB, b'0', "");
        let digest = if kind == 4 {
            sha2::Sha512::digest(&bytes).to_vec()
        } else {
            vec![0x45; 16]
        };
        let mut record = kind.to_le_bytes().to_vec();
        record.extend((digest.len() as u32).to_le_bytes());
        record.extend(digest);
        tar_append(&mut bytes, ".phar/signature.bin", &record, b'0', "");
        bytes.extend([0; 1024]);
        let archive = parse(bytes);
        assert_eq!(
            archive.signature(),
            &match kind {
                4 => PharSignature::Verified("SHA-512"),
                1 => PharSignature::Unchecked("MD5"),
                _ => PharSignature::Unchecked("OpenSSL"),
            }
        );
    }
}
#[test]
fn native_bzip_crc_and_advertised_missing_signature_remain_honest() {
    let mut bytes = native_bzip("a.php", b"hello");
    let name = bytes.windows(5).position(|s| s == b"a.php").unwrap();
    bytes[name + 5 + 12] ^= 1;
    let archive = parse(bytes);
    assert!(archive.read(archive.entry("a.php").unwrap()).is_err());
    let mut bytes = tests_support::build_phar(&[("a.php", "<?php", false)]);
    bytes.truncate(bytes.len() - 40);
    let archive = parse(bytes);
    assert_eq!(archive.signature(), &PharSignature::Invalid("missing"));
}
#[test]
fn encrypted_zip_and_mismatched_data_descriptors_are_explicit_errors() {
    let mut encrypted = zip_files(&[("a.php", b"<?php", 0, false)], false, b"");
    let central = encrypted
        .windows(4)
        .position(|b| b == b"PK\x01\x02")
        .unwrap();
    encrypted[central + 8] |= 1;
    assert!(PharArchive::parse(Path::new("x"), encrypted).is_err());
    let mut descriptor = zip_files(&[("a.php", b"<?php", 8, true)], false, b"");
    let start = descriptor
        .windows(4)
        .position(|b| b == b"PK\x07\x08")
        .unwrap();
    descriptor[start + 4] ^= 1;
    assert!(PharArchive::parse(Path::new("x"), descriptor).is_err());
}
