//! PHP side of the index (roadmap "Autoload-aware project index", "PHP
//! runtime stubs", "Phar support"): declaration extraction, the
//! origin-aware symbol index, the bundled rustphp-stubs and Phar archives.

pub mod extract;
pub mod index;
pub mod parse_scan;
pub mod phar;
pub mod stubs;

pub use extract::{
    scan, DeclarationScanner, PhpFileSymbols, PhpSymbol, PhpSymbolKind, TokenScanner,
};
pub use index::{
    expected_class_paths, NamespaceRule, PhpFile, PhpHit, PhpIndex, PhpIndexFilter, PhpIndexInput,
    PhpIndexStats, PhpOrigin, PhpRoot,
};
pub use parse_scan::{parse_scan, ParserScanner};
pub use phar::{phar_url, split_phar_url, PharArchive, PharEntry, PharError, PharSignature};
