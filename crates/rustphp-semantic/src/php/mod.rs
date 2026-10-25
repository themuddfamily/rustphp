//! PHP semantic model (roadmap §2.2): name resolution, the class model,
//! types, PHPDoc, flow-sensitive type inference and the query API that
//! completion, navigation and inspections use. Built on the PHP CST of
//! `rustphp_syntax::php`; declarations are found through a
//! [`db::PhpSource`] (the project index with the runtime stubs in the IDE).

pub mod completion;
pub mod db;
pub mod docs;
pub mod doctrine;
pub mod infer;
pub mod laravel;
pub mod model;
pub mod names;
pub mod orm_context;
pub mod phpdoc;
pub mod query;
pub mod signature;
pub mod types;

pub use db::{Callee, MemberKind, MemberRef, MemorySource, PhpDb, PhpExtension, PhpSource};
pub use query::{members_of, resolve_at, type_at, variables_at, Resolved};
pub use types::PhpType;
