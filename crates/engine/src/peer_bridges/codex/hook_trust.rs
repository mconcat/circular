//! Ask the bound app-server for the trust keys and hashes of this terminal's hooks.
use super::{
    session::{response, written},
    transport::{DIALECT, initialize},
};
use crate::{
    diagnostics::StderrCollector,
    harness_session::SessionFuture,
    peer_bridges::jsonrpc::{Connection, Incoming},
};
use circular_runtime::EffectFailure;
use serde_json::json;
use std::process::Command;

pub(crate) fn ask(
    command: Command,
    hook_command: String,
    expected: Vec<String>,
    stderr: StderrCollector,
    cancel_gate: crate::harness_session::SessionCancelGate,
) -> SessionFuture<Vec<(String, String)>> {
    Box::pin(async move {
        const REFUSED: EffectFailure = EffectFailure::HarnessRefused;
        let interrupted =
            || EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::Interrupted);
        let cwd = command
            .get_current_dir()
            .and_then(|p| p.to_str())
            .ok_or(REFUSED)?
            .to_owned();
        let params = json!({"cwds": [cwd]});
        let spawn_gate = cancel_gate.clone();
        let (mut connection, _incoming) = tokio::task::spawn_blocking(move || {
            Connection::spawn_gated::<Incoming>(DIALECT, command, &stderr, Some(&spawn_gate))
                .map_err(|err| err.map_or_else(interrupted, |_| REFUSED))
        })
        .await
        .map_err(|_| REFUSED)??;
        let client = connection.client.clone();
        let rpc_result = tokio::select! {
            biased;
            _ = cancel_gate.cancelled() => Err(interrupted()),
            res = async {
                response(initialize(&client)).await?;
                written(client.write(json!({"method":"initialized"}))).await?;
                response(client.request("hooks/list", params)).await
            } => res,
        };
        let close_result = tokio::task::spawn_blocking(move || connection.close())
            .await
            .map_err(|_| REFUSED);
        if cancel_gate.is_cancelled() {
            let _ = close_result;
            return Err(interrupted());
        }
        let list = rpc_result?;
        close_result?.map_err(|_| REFUSED)?;
        let expected: std::collections::BTreeSet<_> = expected
            .iter()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        let mut seen = std::collections::BTreeSet::new();
        let mut pending = Vec::new();
        let [entry] = list["data"].as_array().ok_or(REFUSED)?.as_slice() else {
            return Err(REFUSED);
        };
        if entry["cwd"].as_str() != Some(cwd.as_str()) {
            return Err(REFUSED);
        }
        for hook in entry["hooks"].as_array().ok_or(REFUSED)? {
            if hook["source"].as_str().ok_or(REFUSED)? == "sessionFlags"
                && hook["command"].as_str() == Some(hook_command.as_str())
            {
                let name = hook["eventName"]
                    .as_str()
                    .ok_or(REFUSED)?
                    .to_ascii_lowercase();
                if !expected.contains(&name) {
                    continue;
                }
                seen.insert(name);
                if hook["trustStatus"].as_str().ok_or(REFUSED)? == "trusted" {
                    if hook["enabled"].as_bool() != Some(true) {
                        return Err(REFUSED);
                    }
                    continue;
                }
                pending.push((
                    hook["key"].as_str().ok_or(REFUSED)?.to_owned(),
                    hook["currentHash"].as_str().ok_or(REFUSED)?.to_owned(),
                ));
            }
        }
        if seen.is_empty() || seen != expected {
            return Err(REFUSED);
        }
        Ok(pending)
    })
}
