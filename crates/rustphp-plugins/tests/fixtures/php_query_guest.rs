//! Actual import-free WASM fixture, assembled only by deferred tests.
//! The guest scans its request memory, asks a typed query batch on its first
//! call, then checks the host's returned JSON type before choosing a response.
fn unsigned(mut value: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 127) as u8;
        value >>= 7;
        out.push(byte | if value != 0 { 128 } else { 0 });
        if value == 0 {
            return out;
        }
    }
}
fn signed(mut value: i64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (value & 127) as u8;
        value >>= 7;
        let done = (value == 0 && byte & 64 == 0) || (value == -1 && byte & 64 != 0);
        out.push(byte | if done { 0 } else { 128 });
        if done {
            return out;
        }
    }
}
fn section(module: &mut Vec<u8>, id: u8, bytes: &[u8]) {
    module.push(id);
    module.extend(unsigned(bytes.len() as u64));
    module.extend(bytes);
}
fn constant(code: &mut Vec<u8>, value: i64) {
    code.push(0x41);
    code.extend(signed(value));
}
fn packed(code: &mut Vec<u8>, offset: i64, length: usize) {
    code.push(0x42);
    code.extend(signed((offset << 32) | length as i64));
}

#[allow(dead_code)] // The native UI fixture uses the precise-type entry point below.
pub fn guest(
    batch: &serde_json::Value,
    success: &serde_json::Value,
    failure: &serde_json::Value,
) -> Vec<u8> {
    guest_expecting_type(batch, success, failure, "int")
}

/// The WASM guest itself checks the exact serialized native type, including literals.
pub fn guest_expecting_type(
    batch: &serde_json::Value,
    success: &serde_json::Value,
    failure: &serde_json::Value,
    expected_type: &str,
) -> Vec<u8> {
    let needle = format!("\"ty\":{}", serde_json::to_string(expected_type).unwrap()).into_bytes();
    assert!(needle.len() < 3000);
    let batch = serde_json::to_vec(batch).unwrap();
    let success = serde_json::to_vec(success).unwrap();
    let failure = serde_json::to_vec(failure).unwrap();
    assert!(batch.len() < 3000 && success.len() < 3000 && failure.len() < 3000);
    let mut module = b"\0asm\x01\0\0\0".to_vec();
    section(
        &mut module,
        1,
        &[
            3, 0x60, 1, 0x7f, 1, 0x7f, 0x60, 2, 0x7f, 0x7f, 1, 0x7e, 0x60, 4, 0x7f, 0x7f, 0x7f,
            0x7f, 1, 0x7f,
        ],
    );
    section(&mut module, 3, &[3, 0, 1, 2]);
    section(&mut module, 5, &[1, 0, 32]);
    let mut exports = vec![3];
    for (name, kind, index) in [
        ("memory", 2, 0),
        ("rustphp_alloc", 0, 0),
        ("rustphp_invoke", 0, 1),
    ] {
        exports.extend(unsigned(name.len() as u64));
        exports.extend(name.as_bytes());
        exports.extend([kind, index]);
    }
    section(&mut module, 7, &exports);
    let mut allocator = vec![0];
    constant(&mut allocator, 32768);
    allocator.push(0x0b);
    let mut invoke = vec![0, 0x20, 0, 0x20, 1];
    constant(&mut invoke, 12288);
    constant(&mut invoke, 17);
    invoke.extend([0x10, 2, 0x04, 0x7e, 0x20, 0, 0x20, 1]);
    constant(&mut invoke, 12352);
    constant(&mut invoke, needle.len() as i64);
    invoke.extend([0x10, 2, 0x04, 0x7e]);
    packed(&mut invoke, 4096, success.len());
    invoke.push(0x05);
    packed(&mut invoke, 8192, failure.len());
    invoke.extend([0x0b, 0x05]);
    packed(&mut invoke, 1024, batch.len());
    invoke.extend([0x0b, 0x0b]);
    // contains(ptr,len,needle,nlen), locals i,j. No host imports or fixture-side
    // Rust dispatch can decide what the guest returns.
    let contains = vec![
        1, 2, 0x7f, 0x02, 0x40, 0x03, 0x40, 0x20, 4, 0x20, 3, 0x6a, 0x20, 1, 0x4b, 0x0d, 1, 0x41,
        0, 0x21, 5, 0x02, 0x40, 0x03, 0x40, 0x20, 5, 0x20, 3, 0x4f, 0x04, 0x40, 0x41, 1, 0x0f,
        0x0b, 0x20, 0, 0x20, 4, 0x6a, 0x20, 5, 0x6a, 0x2d, 0, 0, 0x20, 2, 0x20, 5, 0x6a, 0x2d, 0,
        0, 0x47, 0x0d, 1, 0x20, 5, 0x41, 1, 0x6a, 0x21, 5, 0x0c, 0, 0x0b, 0x0b, 0x20, 4, 0x41, 1,
        0x6a, 0x21, 4, 0x0c, 0, 0x0b, 0x0b, 0x41, 0, 0x0b,
    ];
    let mut code = vec![3];
    for body in [allocator, invoke, contains] {
        code.extend(unsigned(body.len() as u64));
        code.extend(body);
    }
    section(&mut module, 10, &code);
    let mut data = vec![5];
    for (offset, bytes) in [
        (1024, batch),
        (4096, success),
        (8192, failure),
        (12288, b"\"query_results\":[".to_vec()),
        (12352, needle),
    ] {
        data.extend([0, 0x41]);
        data.extend(signed(offset));
        data.push(0x0b);
        data.extend(unsigned(bytes.len() as u64));
        data.extend(bytes);
    }
    section(&mut module, 11, &data);
    module
}
