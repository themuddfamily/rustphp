//! PHP semantic model (roadmap §2.2): name resolution, the class model,
//! types, PHPDoc, flow-sensitive type inference and the query API that
//! completion, navigation and inspections use. Built on the PHP CST of
//! `rustphp_syntax::php`; declarations are found through a
//! [`db::PhpSource`] (the project index with the runtime stubs in the IDE).

pub mod db;
pub mod infer;
pub mod laravel;
pub mod model;
pub mod names;
pub mod phpdoc;
pub mod query;
pub mod types;

pub use db::{MemberKind, MemberRef, MemorySource, PhpDb, PhpSource};
pub use query::{members_of, resolve_at, type_at, variables_at, Resolved};
pub use types::PhpType;
