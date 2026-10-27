//! Opt-in Python interpreter introspection; PHP probes live in `php::probe`.

use std::path::Path;
use std::time::Duration;

use crate::interpreter::{decode_metadata, InterpreterMetadata, PROBE};

pub(crate) fn run(
    path: &Path,
    kind: &str,
    timeout: Duration,
) -> Result<InterpreterMetadata, String> {
    let mut command =
        crate::interpreter::try_interpreter_command(path).map_err(|error| error.to_string())?;
    command.args(["-I", "-c", PROBE]);
    let output =
        crate::probe::command_output(command, timeout).map_err(|error| format!("{error:?}"))?;
    decode_metadata(path, kind, &output)
}
