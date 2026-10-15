//! RustPy IDE — debugger: DAP client speaking to `debugpy` (roadmap §3.3).

mod bootstrap;
pub mod backend_tasks;
pub mod backend_workspace;
pub mod dap;
pub mod model;
pub mod protocol;
mod port;
pub mod session;

pub use model::{
    Breakpoint, ColumnEncoding, CompletionItem, Completions, DebugOptions, ExceptionBreakpoints,
    ExceptionClassBreakpoint, StepInTarget,
};
pub use session::{
    DebugSession, DebugState, EvalResult, LaunchSetup, ReplEntry, ReplItem, Scope, StackFrame,
    Variable, Watch,
};

mod legacy_wire;
mod legacy_pydevd;

pub mod scientific;
