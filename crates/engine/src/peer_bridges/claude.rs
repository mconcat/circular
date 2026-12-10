//! Measured Claude 2.1.258 / peerProtocol 1 boundary.
//!
//! This module handles
//! registry facts and message lines, not acknowledgement semantics. A successful
//! write is not a SubmissionReceipt or an AdmittedPeerEvent.
#[path = "claude/session.rs"]
mod session;
pub(crate) use session::declared_session;

use serde_json::{Value, json};
use std::{io, path::Path};

const VERSION: &str = "2.1.258";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeRegistryEntry {
    pid: u32,
    process_start: String,
    socket: String,
    session: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeMessage {
    pub provider_id: String,
    pub from: String,
    pub from_name: String,
    pub from_mode: String,
    pub body: String,
}

fn invalid(detail: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, detail)
}
fn string<'a>(value: &'a Value, key: &str) -> io::Result<&'a str> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty() && !text.contains('\0'))
        .ok_or_else(|| invalid("field must be a nonempty string without NUL characters"))
}
fn attribute(value: &str) -> io::Result<()> {
    if value.is_empty()
        || value
            .chars()
            .any(|c| matches!(c, '"' | '<' | '>' | '&' | '\r' | '\n' | '\0'))
    {
        return Err(invalid(
            "Claude tag attribute is empty or contains an unsupported character",
        ));
    }
    Ok(())
}
fn uds(value: &str) -> io::Result<()> {
    let path = value
        .strip_prefix("uds:")
        .ok_or_else(|| invalid("Claude reply address must be uds"))?;
    if !Path::new(path).is_absolute() {
        return Err(invalid("Claude socket path must be absolute"));
    }
    attribute(value)
}

impl ClaudeRegistryEntry {
    /// Decode a registry candidate; validation of the running process and socket
    /// is deliberately separate so an old PID's file cannot become a live peer.
    pub fn decode(path: &Path, bytes: &[u8]) -> io::Result<Self> {
        let value: Value = serde_json::from_slice(bytes)?;
        string(&value, "version")?;
        if value.get("peerProtocol").and_then(Value::as_u64) != Some(1) {
            return Err(invalid(
                "Claude registry protocol version has not been measured",
            ));
        }
        let pid = value
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|pid| u32::try_from(pid).ok())
            .filter(|pid| *pid > 0 && *pid <= i32::MAX as u32)
            .ok_or_else(|| invalid("Claude registry PID is invalid"))?;
        if path.file_name().and_then(|name| name.to_str()) != Some(&format!("{pid}.json")) {
            return Err(invalid("Claude registry filename and PID differ"));
        }
        let socket = string(&value, "messagingSocketPath")?;
        uds(&format!("uds:{socket}"))?;
        let process_start = string(&value, "procStart")?;
        if process_start.trim() != process_start {
            return Err(invalid("Claude registry process start is not normalized"));
        }
        Ok(Self {
            pid,
            process_start: process_start.to_owned(),
            socket: socket.to_owned(),
            session: string(&value, "sessionId")?.to_owned(),
        })
    }

    pub const fn pid(&self) -> u32 {
        self.pid
    }
    pub fn socket(&self) -> &Path {
        Path::new(&self.socket)
    }
    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn matches_process(&self, process_start: Option<&str>) -> bool {
        process_start == Some(self.process_start.as_str())
    }
}

impl ClaudeMessage {
    /// Exactly the observed JSON object plus one newline. The provider ID is
    /// supplied by the caller; no Circular durable identity is minted here.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        uds(&self.from)?;
        attribute(&self.from_name)?;
        attribute(&self.from_mode)?;
        if self.provider_id.is_empty() || self.provider_id.contains('\0') {
            return Err(invalid("Claude message ID is empty or contains NUL"));
        }
        let content = format!(
            "<cross-session-message from=\"{}\" from-name=\"{}\" from-mode=\"{}\">\n{}\n</cross-session-message>",
            self.from, self.from_name, self.from_mode, self.body
        );
        let mut bytes = serde_json::to_vec(&json!({
            "msgV": 1, "msg_id": self.provider_id, "type": "user",
            "message": {"role": "user", "content": content},
            "priority": "next", "from": self.from
        }))?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Empty discovery connections have no message. All other connections must
    /// supply exactly one complete line; unsupported framing remains a diagnostic.
    pub fn decode(line: &[u8]) -> io::Result<Option<Self>> {
        if line.is_empty() {
            return Ok(None);
        }
        let body = line
            .strip_suffix(b"\n")
            .ok_or_else(|| invalid("Claude message line is incomplete"))?;
        if body.contains(&b'\n') {
            return Err(invalid("Claude connection contains more than one line"));
        }
        let value: Value = serde_json::from_slice(body)?;
        if value.get("msgV").and_then(Value::as_u64) != Some(1)
            || value.get("type").and_then(Value::as_str) != Some("user")
            || value.get("priority").and_then(Value::as_str) != Some("next")
            || value.pointer("/message/role").and_then(Value::as_str) != Some("user")
        {
            return Err(invalid("unsupported Claude message format"));
        }
        let from = string(&value, "from")?;
        uds(from)?;
        let content = value
            .pointer("/message/content")
            .and_then(Value::as_str)
            .ok_or_else(|| invalid("Claude message content is missing"))?;
        let content = content
            .strip_prefix("<cross-session-message from=\"")
            .ok_or_else(|| invalid("Claude message wrapper is missing"))?;
        let (inner_from, content) = content
            .split_once("\" from-name=\"")
            .ok_or_else(|| invalid("Claude message from-name is missing"))?;
        let (from_name, content) = content
            .split_once("\" from-mode=\"")
            .ok_or_else(|| invalid("Claude message from-mode is missing"))?;
        let (from_mode, content) = content
            .split_once("\">\n")
            .ok_or_else(|| invalid("Claude message wrapper is incomplete"))?;
        if inner_from != from {
            return Err(invalid("Claude inner and outer reply addresses differ"));
        }
        attribute(from_name)?;
        attribute(from_mode)?;
        let body = content
            .strip_suffix("\n</cross-session-message>")
            .ok_or_else(|| invalid("Claude message closing wrapper is missing"))?;
        Ok(Some(Self {
            provider_id: string(&value, "msg_id")?.to_owned(),
            from: from.to_owned(),
            from_name: from_name.to_owned(),
            from_mode: from_mode.to_owned(),
            body: body.to_owned(),
        }))
    }
}

#[cfg(unix)]
pub mod socket;

/// The live adapter over the measured transport.
#[cfg(unix)]
pub mod bridge;
#[cfg(unix)]
pub(crate) use bridge::peer_sender;

#[cfg(not(unix))]
pub(crate) fn peer_sender(
    _: &circular_runtime::PeerBinding,
    _: &circular_runtime::BindResume,
    _: &crate::diagnostics::Diagnostics,
) -> Option<crate::harness_adapter::PeerSender> {
    None
}

#[cfg(unix)]
#[path = "claude/helper.rs"]
pub mod helper;

pub(crate) fn fold_resume(
    resume: &mut circular_runtime::BindResume,
    outcome: &circular_runtime::OutcomePayload,
) {
    use circular_runtime::OutcomePayload;
    if let OutcomePayload::PeerBinding(binding) = outcome
        && resume
            .binding
            .as_ref()
            .is_none_or(|previous| previous.id() != binding.id())
    {
        resume.acknowledged = None;
    }
    if let OutcomePayload::PeerEnvelope(envelope) = outcome
        && resume
            .binding
            .as_ref()
            .is_some_and(|b| b.id() == envelope.binding())
    {
        resume.acknowledged = Some(
            resume
                .acknowledged
                .map_or(envelope.cursor(), |cursor| cursor.max(envelope.cursor())),
        );
    }
    if let OutcomePayload::PeerAcknowledged(envelope) = outcome
        && resume
            .binding
            .as_ref()
            .is_none_or(|b| b.id() != envelope.binding())
    {
        return;
    }
    resume.recorded(outcome);
    if let circular_runtime::OutcomePayload::SubmissionReceipt(receipt) = outcome {
        resume
            .submissions
            .insert(receipt.message().clone(), (receipt.clone(), None));
    }
}

const SESSIONS_DIR: &str = "sessions_dir";
const SOCKET_DIR: &str = "socket_dir";
const DISPLAY_NAME: &str = "display_name";
const FROM_MODE: &str = "from_mode";
pub(crate) const ENDPOINT_SETTINGS: &[crate::harness_adapter::SettingReference<'static>] = {
    use crate::harness_adapter::SettingReference::{Path, Text};
    &[
        Path(SESSIONS_DIR),
        Path(SOCKET_DIR),
        Text(DISPLAY_NAME),
        Text(FROM_MODE),
    ]
};

#[cfg(unix)]
pub(crate) fn declared_bridge(
    name: circular_runtime::PeerAdapterName,
    settings: &crate::harness_adapter::HarnessSettings,
    _session: Option<&crate::harness_session::SessionBinding>,
) -> Result<crate::execution_profile::PeerAdapterFactory, String> {
    settings.try_path(SESSIONS_DIR)?;
    settings.try_path(SOCKET_DIR)?;
    let display_name = settings.text(DISPLAY_NAME)?.to_owned();
    let from_mode = settings.text(FROM_MODE)?.to_owned();
    let base_settings = settings.clone();
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let factory: crate::execution_profile::PeerAdapterFactory =
        std::sync::Arc::new(move |harness_binding, _, diagnostics| {
            let mut settings = base_settings.clone();
            if let Some(state) = &harness_binding.state {
                settings.rebase_state(state);
            }
            let config = socket::ClaudeSocketConfig {
                sessions_dir: settings
                    .try_path(SESSIONS_DIR)
                    .expect("admitted sessions_dir")
                    .to_path_buf(),
                socket_dir: settings
                    .try_path(SOCKET_DIR)
                    .expect("admitted socket_dir")
                    .to_path_buf(),
                display_name: display_name.clone(),
                from_mode: from_mode.clone(),
            };
            Box::new(bridge::ClaudePeerBridge::register_with_settings(
                name.clone(),
                config,
                settings,
                executable.clone(),
                diagnostics,
            ))
        });
    Ok(factory)
}

#[cfg(not(unix))]
pub(crate) fn declared_bridge(
    _name: circular_runtime::PeerAdapterName,
    _settings: &crate::harness_adapter::HarnessSettings,
    _session: Option<&crate::harness_session::SessionBinding>,
) -> Result<crate::execution_profile::PeerAdapterFactory, String> {
    Err("this peer bridge speaks over Unix domain sockets".to_owned())
}
