//! Integration tests of rustphp-syntax, one binary (each former tests/*.rs file is a
//! module of the same name, so test paths keep the old file stem).

mod corpus;
#[cfg(feature = "python")]
mod exports;
#[cfg(feature = "python")]
mod exports_authority;
#[cfg(feature = "python")]
mod exports_inert_classes;
#[cfg(feature = "python")]
mod exports_literal_values;
#[cfg(feature = "python")]
mod exports_resolver;
mod ini;
mod parser_feature_modes;
mod php_lexer;
mod rst;
#[cfg(feature = "python")]
mod structural_compat_tests;
#[cfg(feature = "python")]
mod template_builtin_tests;
#[cfg(feature = "python")]
mod template_expression_tests;
mod template_feature_modes;
#[cfg(feature = "python")]
mod template_final_tags_tests;
#[cfg(feature = "python")]
mod template_parser_tests;
#[cfg(feature = "python")]
mod template_statement_tests;
