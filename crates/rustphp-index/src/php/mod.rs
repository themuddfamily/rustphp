//! PHP side of the index (roadmap "Autoload-aware project index", "PHP
//! runtime stubs", "Phar support"): declaration extraction, the
//! origin-aware symbol index, the bundled PHP runtime stubs and Phar archives.

pub mod extract;
pub mod hierarchy;
pub mod index;
pub mod parse_scan;
pub mod phar;
pub mod shared;
pub mod stubs;

pub use extract::{
    scan, DeclarationScanner, PhpDocTypeRef, PhpFileSymbols, PhpSymbol, PhpSymbolKind, TokenScanner,
};
pub use hierarchy::{HierarchyItem, Relation, TypeGraph};
pub use index::{
    expected_class_paths, NamespaceRule, PhpChangedPath, PhpFile, PhpFiles, PhpHit, PhpIndex,
    PhpIndexFilter, PhpIndexInput, PhpIndexStats, PhpIndexUpdate, PhpOrigin, PhpRoot,
};
pub use parse_scan::{parse_scan, ParserScanner};
pub use phar::{phar_url, split_phar_url, PharArchive, PharEntry, PharError, PharSignature};
pub use shared::{PhpSharedIndex, PhpSharedSet};
