//! Provider-native protocol implementations. Registration still requires complete custody.
pub(crate) mod acp;
pub mod claude;
pub mod codex;
pub(crate) mod hooks;
mod jsonrpc;
pub(crate) mod mcp;
pub mod pty;
pub mod scrubber;
pub mod transcript;

use crate::harness_session::{HarnessCommand, HarnessSessionEvent};
use circular_core::Value;
use circular_runtime::{EffectFailure, InterpreterFault};
use std::process::Command;

fn session_event(json: serde_json::Value) -> Result<HarnessSessionEvent, EffectFailure> {
    let invalid = || EffectFailure::InterpreterFault(InterpreterFault::InvalidInput);
    let value = circular_actors::parse_config::json_value(json).map_err(|_| invalid())?;
    HarnessSessionEvent::from_value(value).ok_or_else(invalid)
}

/// The reason a harness receives when a denial carries none. Codex 0.171.0 treats a `PreToolUse`
/// denial with an empty reason as a failed hook and runs the tool.
const DENIED: &str = "denied";

/// The reason a permission decision carries. Every bridge reads it here; an empty text is no reason.
pub(crate) fn decision_reason(command: &HarnessCommand) -> Option<&str> {
    command
        .field("reason")
        .and_then(Value::as_str)
        .filter(|reason| !reason.is_empty())
}

/// The text a harness's denial carries: the decision's reason, or `DENIED` without one.
pub(crate) fn denial_text(command: &HarnessCommand) -> &str {
    decision_reason(command).unwrap_or(DENIED)
}

pub(crate) fn copy_command(base: &Command) -> Command {
    let mut command = Command::new(base.get_program());
    command.args(base.get_args()).env_clear();
    for (key, value) in base.get_envs() {
        if let Some(value) = value {
            command.env(key, value);
        } else {
            command.env_remove(key);
        }
    }
    if let Some(cwd) = base.get_current_dir() {
        command.current_dir(cwd);
    }
    command
}
