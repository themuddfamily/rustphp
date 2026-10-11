//! RustPy IDE — rope-backed text documents with undo/redo, line/column mapping,
//! line-ending and encoding handling. (Roadmap §0.2)

mod document;
mod encoding;
mod undo;
pub mod util;

pub use document::{ContentCheckpoint, Document, Edit, EditError, EditGroup, Selection};
pub use encoding::{Encoding, EncodingError, LineEnding};
pub use rustpy_core::{Position, TextRange, TextSize};
pub use undo::Transaction;
