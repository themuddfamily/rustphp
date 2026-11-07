//! PHP semantic model (roadmap §2.2): name resolution, the class model,
//! types, PHPDoc, flow-sensitive type inference and the query API that
//! completion, navigation and inspections use. Built on the PHP CST of
//! `rustphp_syntax::php`; declarations are found through a
//! [`db::PhpSource`] (the project index with the runtime stubs in the IDE).

pub mod anonymous;
pub mod blade;
pub mod blade_symbols;
pub mod call_hierarchy;
pub mod cms;
pub mod completion;
pub mod create_guard;
pub mod db;
pub mod deprecation;
pub mod docs;
pub mod doctrine;
pub mod doctrine_diagram;
pub mod editing;
pub mod eloquent_diagram;
pub mod exceptions;
pub mod frontend;
pub mod generate;
pub mod hints;
pub mod infer;
pub mod laravel;
#[cfg(test)]
mod level_stub_tests;
pub(crate) mod lru;
pub mod meta;
pub mod model;
pub mod names;
pub mod orm_context;
pub mod pest;
pub mod phpdoc;
pub mod phpdoc_gen;
pub mod postfix;
pub mod query;
pub mod signature;
pub mod structural;
pub mod symfony_di;
pub mod symfony_forms;
#[cfg(test)]
#[path = "symfony_skeleton_tests.rs"]
mod symfony_skeleton_tests;
pub mod twig;
pub mod types;
pub mod usages;

pub use db::{
    Callee, FunctionContext, FunctionScope, MemberKind, MemberRef, MemorySource, PhpDb,
    PhpExtension, PhpSource, WithoutMeta,
};
pub use query::{members_of, resolve_at, type_at, variables_at, Resolved};
pub use types::PhpType;

#[path = "call_coercion.rs"]
mod call_coercion;
#[cfg(test)]
#[path = "call_coercion_tests.rs"]
mod call_coercion_tests;

#[cfg(test)]
#[path = "enum_case_tests.rs"]
mod enum_case_tests;
#[path = "enum_types.rs"]
mod enum_types;

/// Proven framework Related Symbol relationships.
pub mod related;

/// Proven native ArrayAccess method contracts, retaining receiver generics.
pub mod generic_offsets;
