//! The PCRE2 (8-bit) compile API, provided by the PCRE2 10.47 that `libgit2-sys`
//! builds into libgit2 (`libgit2/deps/pcre2`, `GIT_REGEX_BUILTIN`).
//!
//! RustPHP used to build a second, older PCRE2 through `pcre2-sys`. Both copies
//! export the same symbols (`pcre2_compile_8`, `_pcre2_utt_8` …), so a binary
//! that also links git2 got one implementation chosen per symbol by the linker
//! (silently mixing versions) or failed to link with duplicate symbols (the
//! `native-web-preview` build). One PCRE2 now serves both libgit2 and this
//! compile-only pattern validation. Values follow `libgit2/deps/pcre2/pcre2.h`.
#![allow(non_camel_case_types)]

// Keeps libgit2-sys (and so its PCRE2 objects) on every link line that
// includes this crate; `vendored` in Cargo.toml guarantees the bundled build.
use libgit2_sys as _;

#[repr(C)]
pub struct pcre2_code_8 {
    _private: [u8; 0],
}
#[repr(C)]
pub struct pcre2_compile_context_8 {
    _private: [u8; 0],
}
#[repr(C)]
pub struct pcre2_general_context_8 {
    _private: [u8; 0],
}

pub const PCRE2_ANCHORED: u32 = 0x8000_0000;
pub const PCRE2_CASELESS: u32 = 0x0000_0008;
pub const PCRE2_DOLLAR_ENDONLY: u32 = 0x0000_0010;
pub const PCRE2_DOTALL: u32 = 0x0000_0020;
pub const PCRE2_DUPNAMES: u32 = 0x0000_0040;
pub const PCRE2_EXTENDED: u32 = 0x0000_0080;
pub const PCRE2_MULTILINE: u32 = 0x0000_0400;
pub const PCRE2_NO_AUTO_CAPTURE: u32 = 0x0000_2000;
pub const PCRE2_UCP: u32 = 0x0002_0000;
pub const PCRE2_UNGREEDY: u32 = 0x0004_0000;
pub const PCRE2_UTF: u32 = 0x0008_0000;

pub const PCRE2_EXTRA_BAD_ESCAPE_IS_LITERAL: u32 = 0x0000_0002;
pub const PCRE2_EXTRA_ALLOW_LOOKAROUND_BSK: u32 = 0x0000_0040;
pub const PCRE2_EXTRA_CASELESS_RESTRICT: u32 = 0x0000_0080;

pub const PCRE2_CONFIG_VERSION: u32 = 11;

pub const PCRE2_ERROR_UNKNOWN_ESCAPE: u32 = 103;
pub const PCRE2_ERROR_BAD_OPTIONS: u32 = 117;
pub const PCRE2_ERROR_PARENTHESES_NEST_TOO_DEEP: u32 = 119;
pub const PCRE2_ERROR_PATTERN_TOO_LARGE: u32 = 120;
pub const PCRE2_ERROR_HEAP_FAILED: u32 = 121;
pub const PCRE2_ERROR_INTERNAL_CODE_OVERFLOW: u32 = 123;
pub const PCRE2_ERROR_PATTERN_TOO_COMPLICATED: u32 = 186;

extern "C" {
    pub fn pcre2_config_8(what: u32, where_: *mut std::ffi::c_void) -> i32;
    pub fn pcre2_compile_context_create_8(
        general: *mut pcre2_general_context_8,
    ) -> *mut pcre2_compile_context_8;
    pub fn pcre2_compile_context_free_8(context: *mut pcre2_compile_context_8);
    pub fn pcre2_set_max_pattern_length_8(
        context: *mut pcre2_compile_context_8,
        length: usize,
    ) -> i32;
    pub fn pcre2_set_parens_nest_limit_8(context: *mut pcre2_compile_context_8, limit: u32) -> i32;
    pub fn pcre2_set_compile_extra_options_8(
        context: *mut pcre2_compile_context_8,
        options: u32,
    ) -> i32;
    pub fn pcre2_compile_8(
        pattern: *const u8,
        length: usize,
        options: u32,
        error_code: *mut i32,
        error_offset: *mut usize,
        context: *mut pcre2_compile_context_8,
    ) -> *mut pcre2_code_8;
    pub fn pcre2_code_free_8(code: *mut pcre2_code_8);
    pub fn pcre2_get_error_message_8(error_code: i32, buffer: *mut u8, length: usize) -> i32;
}
