//! RustPy IDE — debugger: DAP client speaking to `debugpy` (roadmap §3.3).

pub mod dap;
pub mod session;

pub use session::{Breakpoint, DebugSession, DebugState, Scope, StackFrame, Variable};
