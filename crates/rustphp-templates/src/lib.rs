//! RustPHP IDE — live templates, surround-with templates and postfix
//! completion, and File and Code Templates (roadmap §1.7). Pure logic, no UI
//! dependencies.

pub mod file;
pub mod file_live;
pub mod live;
pub mod management;
pub mod php_context;
pub mod php_file;
pub mod php_live;
pub mod postfix;

pub use live::{
    builtin_templates, expand, find, load_user_templates, matching, save_user_templates,
    surround_templates, ExpandContext, Expansion, LiveTemplate, TemplateContext, TemplateVariable,
};
#[cfg(feature = "python")]
pub use postfix::{apply_postfix, expression_before_dot, PostfixResult};
pub use postfix::{
    matching_postfix, php_expression_before_dot, postfix_templates, PostfixTemplate,
};
pub use rustphp_core::{TextRange, TextSize};
