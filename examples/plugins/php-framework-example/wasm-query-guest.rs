//! Minimal import-free guest using the read-only PHP query continuation ABI.
//! Build explicitly with the command in README.md; no host runtime is linked.
const QUERY: &str = r#"{"api_version":1,"php_queries":[{"id":1,"query":{"kind":"members","class":"Cake\\Controller\\Controller","limit":32}},{"id":2,"query":{"kind":"declarations","limit":32}}]}"#;
const FOUND: &str = r#"{"api_version":1,"completions":[{"label":"loadComponent","insert":"loadComponent('')","detail":"CakePHP: member confirmed by semantic query"}]}"#;
const EMPTY: &str =
    r#"{"api_version":1,"status":"CakePHP query completed without a known loadComponent member"}"#;

#[no_mangle]
pub extern "C" fn rustphp_alloc(length: i32) -> i32 {
    if length < 0 || length > 1024 * 1024 {
        return -1;
    }
    let mut bytes = vec![0u8; length as usize];
    let pointer = bytes.as_mut_ptr() as i32;
    std::mem::forget(bytes);
    pointer
}

#[no_mangle]
pub unsafe extern "C" fn rustphp_invoke(pointer: i32, length: i32) -> i64 {
    let bytes = std::slice::from_raw_parts(pointer as *const u8, length as usize);
    let request = std::str::from_utf8(bytes).unwrap_or("");
    let response = if !request.contains("\"query_results\":[") {
        QUERY
    } else if request.contains("\"name\":\"loadComponent\"") {
        FOUND
    } else {
        EMPTY
    };
    let mut bytes = response.as_bytes().to_vec();
    let packed = ((bytes.as_mut_ptr() as u64) << 32) | bytes.len() as u64;
    std::mem::forget(bytes);
    packed as i64
}
