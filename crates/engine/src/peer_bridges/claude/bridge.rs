//! The Claude peer bridge, built only out of measured protocol facts.
//!
//! Every value this module puts on the wire was measured:
//! registry keys, the single JSON line, the reply address `uds:<socket>`, and
//! acknowledgement (reading one line and closing with zero response bytes).
//! Nothing here invents a provider field, and anything the measurements do not
//! answer is refused rather than guessed.
//!
//! Three consequences of those measurements shape this bridge.
//!
//! 1. **The reply address is the peer identity.** An inbound line carries exactly
//!    one identifier for its sender — `from` — and it is the sender's socket. The
//!    registry carries the same socket under `messagingSocketPath`, so the
//!    advertisement and inbound name the same peer without a lookup that can go
//!    stale. Each send reads only the target PID's registry file, derived from
//!    the measured `<pid>.sock` name.
//! 2. **One advertised peer per helper process.** Each binding owns a child with
//!    its own PID, registry entry, socket and stdio hands. No daemon-wide slot
//!    arbitrates advertisements.
//! 3. **Acknowledgement is closing the connection.** The inbound connection is
//!    therefore held open until Circular's durable custody is proven, and closed
//!    exactly once, in `acknowledge`.
use super::ClaudeMessage;
use super::helper::{DEFAULT_DETACH_GRACE, Helper};
use super::socket::ClaudeSocketConfig;
use crate::diagnostics::Diagnostics;
use circular_core::{Ceilings, Value, decode_frame, encode_frame};
use circular_runtime::{
    AdmittedPeerEvent, BindRequest, BindingLease, BridgePeerAdapter, DeliveryDisposition,
    DurablyCommittedPeerEvent, OpaqueProviderFields, PeerAcknowledgeError, PeerAcknowledgeFailure,
    PeerAdapterCapabilities, PeerAdapterName, PeerAddress, PeerAdvertisementMode, PeerBinding,
    PeerBindingCapabilities, PeerBindingId, PeerBody, PeerBridgeContractVersion, PeerCursor,
    PeerDiagnostic, PeerDisplayName, PeerEvent, PeerEventEnvelope, PeerEventStream, PeerFailure,
    PeerFailureKind, PeerId, PeerMessage, PeerMessageId, PeerRealmId, PeerReceiveCursorMode,
    PeerReplyAddressMode, PeerStamp, ProviderMessageId, ProviderPeerBridge, SendRequest,
    SubmissionReceipt, UnbindReceipt, VersionedPeerBridge,
};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The measured reply-address prefix. An inbound `from` and a registry
/// `messagingSocketPath` name the same endpoint through it.
const REPLY_SCHEME: &str = "uds:";

/// An envelope and the helper-local pending item whose connection remains open.
struct PendingEvent {
    envelope: PeerEventEnvelope,
    item: i64,
}

struct BoundPeer {
    binding: PeerBinding,
    realm: PeerRealmId,
    pending: VecDeque<PendingEvent>,
    reattached: bool,
}

/// Parent-side binding and durable custody verification. Native resources are
/// owned by this bridge's helper.
pub struct ClaudePeerBridge {
    config: ClaudeSocketConfig,
    settings: Option<crate::harness_adapter::HarnessSettings>,
    executable: PathBuf,
    detach_grace: Duration,
    diagnostics: Diagnostics,
    /// The helper's stderr goes to this binding's root output, labelled with the adapter.
    stderr: crate::diagnostics::StderrCollector,
    helper: Option<Helper>,
    version: PeerBridgeContractVersion,
    name: PeerAdapterName,
    capabilities: PeerAdapterCapabilities,
    bound: Option<BoundPeer>,
    sender: Option<crate::harness_adapter::PeerSender>,
    next: u64,
    waker: Option<std::task::Waker>,
}

struct ResumeToken {
    sequence: u64,
    pid: u32,
    proc_start: String,
    control_socket: PathBuf,
    socket_path: PathBuf,
    effective_name: String,
    config: ClaudeSocketConfig,
    state_dir: Option<PathBuf>,
}

impl ResumeToken {
    fn encode(&self) -> PeerBindingId {
        let state_val = match &self.state_dir {
            Some(dir) => Value::bytes(dir.as_os_str().as_bytes()),
            None => Value::Null,
        };
        let value = Value::array([
            Value::string("claude"),
            Value::UInt(self.sequence),
            Value::UInt(u64::from(self.pid)),
            Value::string(&self.proc_start),
            Value::bytes(self.control_socket.as_os_str().as_bytes()),
            Value::bytes(self.socket_path.as_os_str().as_bytes()),
            Value::string(&self.effective_name),
            Value::bytes(self.config.sessions_dir.as_os_str().as_bytes()),
            Value::bytes(self.config.socket_dir.as_os_str().as_bytes()),
            Value::string(&self.config.display_name),
            Value::string(&self.config.from_mode),
            state_val,
        ]);
        let bytes = encode_frame(&value, Ceilings::UNBOUNDED).expect("resume token encodes");
        PeerBindingId::try_new(bytes).expect("encoded resume token is nonempty")
    }

    fn decode(id: &PeerBindingId) -> Option<Self> {
        let value = decode_frame(id.as_bytes(), Ceilings::UNBOUNDED).ok()?;
        let arr = value.as_array()?;
        let (
            [
                tag,
                Value::UInt(sequence),
                Value::UInt(pid),
                proc_start,
                control_socket,
                socket_path,
                effective_name,
                sessions_dir,
                socket_dir,
                display_name,
                from_mode,
            ],
            state_dir_val,
        ) = (arr.get(..11)?, arr.get(11))
        else {
            return None;
        };
        if arr.len() > 12 || tag.as_str()? != "claude" {
            return None;
        }
        let state_dir = match state_dir_val {
            None | Some(Value::Null) => None,
            Some(other) => Some(PathBuf::from(OsString::from_vec(
                other.as_bytes()?.to_vec(),
            ))),
        };
        Some(Self {
            sequence: *sequence,
            pid: u32::try_from(*pid).ok()?,
            proc_start: proc_start.as_str()?.to_owned(),
            control_socket: PathBuf::from(OsString::from_vec(control_socket.as_bytes()?.to_vec())),
            socket_path: PathBuf::from(OsString::from_vec(socket_path.as_bytes()?.to_vec())),
            effective_name: effective_name.as_str()?.to_owned(),
            config: ClaudeSocketConfig {
                sessions_dir: PathBuf::from(OsString::from_vec(sessions_dir.as_bytes()?.to_vec())),
                socket_dir: PathBuf::from(OsString::from_vec(socket_dir.as_bytes()?.to_vec())),
                display_name: display_name.as_str()?.to_owned(),
                from_mode: from_mode.as_str()?.to_owned(),
            },
            state_dir,
        })
    }
}

impl ClaudePeerBridge {
    /// Register the adapter this daemon clause describes. Directory existence is
    /// checked when the advertisement is taken, not here: a clause for a harness
    /// that is not running must not stop the daemon.
    ///
    /// `name` is the declared adapter name (`harness-adapters/claude.toml`); the bridge
    /// is handed it and never spells it itself.
    pub fn register(
        name: PeerAdapterName,
        config: ClaudeSocketConfig,
        executable: PathBuf,
        diagnostics: Diagnostics,
    ) -> BridgePeerAdapter<Self> {
        Self::register_with_grace(name, config, executable, DEFAULT_DETACH_GRACE, diagnostics)
    }

    pub(crate) fn register_with_settings(
        name: PeerAdapterName,
        config: ClaudeSocketConfig,
        settings: crate::harness_adapter::HarnessSettings,
        executable: PathBuf,
        diagnostics: Diagnostics,
    ) -> BridgePeerAdapter<Self> {
        let mut inner =
            Self::new_with_grace(name, config, executable, DEFAULT_DETACH_GRACE, diagnostics);
        inner.settings = Some(settings);
        BridgePeerAdapter::new(inner)
    }

    pub fn register_with_grace(
        name: PeerAdapterName,
        config: ClaudeSocketConfig,
        executable: PathBuf,
        detach_grace: Duration,
        diagnostics: Diagnostics,
    ) -> BridgePeerAdapter<Self> {
        BridgePeerAdapter::new(Self::new_with_grace(
            name,
            config,
            executable,
            detach_grace,
            diagnostics,
        ))
    }

    #[cfg(test)]
    fn new(
        name: PeerAdapterName,
        config: ClaudeSocketConfig,
        executable: PathBuf,
        diagnostics: Diagnostics,
    ) -> Self {
        Self::new_with_grace(name, config, executable, DEFAULT_DETACH_GRACE, diagnostics)
    }

    fn new_with_grace(
        name: PeerAdapterName,
        config: ClaudeSocketConfig,
        executable: PathBuf,
        detach_grace: Duration,
        diagnostics: Diagnostics,
    ) -> Self {
        Self {
            config,
            settings: None,
            executable,
            detach_grace,
            stderr: crate::diagnostics::StderrCollector::new(
                diagnostics.clone(),
                format!("circular-kernel: peer adapter {} stderr", name.as_str()),
            ),
            diagnostics,
            helper: None,
            version: PeerBridgeContractVersion::try_new(format!(
                "claude-{}/peerProtocol-1",
                super::VERSION
            ))
            .expect("the measured Claude version is a nonempty contract version"),
            name,
            capabilities: PeerAdapterCapabilities::new(
                PeerAdvertisementMode::NativePeer,
                false,
                false,
                PeerReplyAddressMode::Native,
                [DeliveryDisposition::Accepted],
                PeerReceiveCursorMode::AdapterOwned,
                false,
                false,
            ),
            bound: None,
            sender: None,
            next: 1,
            waker: None,
        }
    }

    fn bound_mut(&mut self, binding: &PeerBindingId) -> Result<&mut BoundPeer, PeerFailure> {
        match &mut self.bound {
            Some(bound) if bound.binding.id() == binding => Ok(bound),
            _ => Err(PeerFailure::BindingNotFound(binding.clone())),
        }
    }

    fn helper(&mut self) -> Result<&mut Helper, PeerFailure> {
        if self.helper.is_none() {
            let state_dir = self.settings.as_ref().map(|s| s.state());
            self.helper = Some(
                Helper::spawn(
                    &self.executable,
                    &self.config,
                    state_dir,
                    self.detach_grace,
                    self.diagnostics.clone(),
                    &self.stderr,
                    self.waker.clone(),
                )
                .map_err(|_| PeerFailure::AdapterUnavailable)?,
            );
        }
        Ok(self.helper.as_mut().expect("helper installed"))
    }
}

/// `uds:/path/to/<pid>.sock` — the exact bytes the provider uses for a sender.
fn reply_address(socket: &Path) -> Option<String> {
    Some(format!("{REPLY_SCHEME}{}", socket.to_str()?))
}

fn peer_id(socket: &Path) -> Option<PeerId> {
    PeerId::try_new(reply_address(socket)?.into_bytes()).ok()
}

/// The inverse: a peer identity is only addressable if it is a reply address.
fn peer_socket(peer: &PeerId) -> Option<PathBuf> {
    let text = std::str::from_utf8(peer.as_bytes()).ok()?;
    let path = text.strip_prefix(REPLY_SCHEME)?;
    Path::new(path).is_absolute().then(|| PathBuf::from(path))
}

pub(crate) fn peer_sender(
    binding: &PeerBinding,
    _resume: &circular_runtime::BindResume,
    diagnostics: &Diagnostics,
) -> Option<crate::harness_adapter::PeerSender> {
    let lease = ResumeToken::decode(binding.id())?;
    if peer_id(&lease.socket_path).as_ref() != Some(binding.address().peer()) {
        return None;
    }
    let binding = binding.clone();
    let diagnostics = diagnostics.clone();
    Some(Box::new(move |request| {
        if request.binding() != binding.id() {
            return Err(PeerFailure::BindingNotFound(request.binding().clone()));
        }
        if request.target().adapter() != binding.address().adapter() {
            return Err(PeerFailure::WrongAdapter {
                expected: binding.address().adapter().clone(),
                actual: request.target().adapter().clone(),
            });
        }
        if request.target().realm() != binding.address().realm() {
            return Err(PeerFailure::WrongRealm {
                expected: binding.address().realm().clone(),
                actual: request.target().realm().clone(),
            });
        }
        let socket = peer_socket(request.target().peer())
            .ok_or_else(|| PeerFailure::PeerNotFound(request.target().clone()))?;
        let control = lease.control_socket.clone();
        let diagnostics = diagnostics.clone();
        Ok(Box::new(move || {
            Helper::send(&control, &socket, &request, &diagnostics)
                .map_err(|reason| match reason {
                    PeerFailureKind::PeerNotFound => {
                        PeerFailure::PeerNotFound(request.target().clone())
                    }
                    PeerFailureKind::DuplicateMessage => {
                        PeerFailure::DuplicateMessage(request.message().clone())
                    }
                    PeerFailureKind::SubmissionUnknown => PeerFailure::SubmissionUnknown,
                    _ => PeerFailure::AdapterUnavailable,
                })
                .and_then(|(id, stamp)| {
                    SubmissionReceipt::try_new(
                        request.message().clone(),
                        Some(
                            ProviderMessageId::try_new(id.into_bytes())
                                .map_err(|_| PeerFailure::AdapterUnavailable)?,
                        ),
                        DeliveryDisposition::Accepted,
                        PeerStamp::new(stamp),
                        OpaqueProviderFields::empty(),
                    )
                    .map_err(|_| PeerFailure::AdapterUnavailable)
                })
        }))
    }))
}

fn diagnostic(code: &str, detail: impl AsRef<str>) -> PeerEvent {
    PeerEvent::AdapterDiagnostic(PeerDiagnostic::new(code, detail.as_ref()))
}

impl VersionedPeerBridge for ClaudePeerBridge {
    fn contract_version(&self) -> &PeerBridgeContractVersion {
        &self.version
    }

    fn adapter_name(&self) -> &PeerAdapterName {
        &self.name
    }

    fn capabilities(&self) -> &PeerAdapterCapabilities {
        &self.capabilities
    }
}

impl ProviderPeerBridge for ClaudePeerBridge {
    fn set_receive_waker(&mut self, waker: std::task::Waker) {
        if let Some(helper) = &self.helper {
            helper.set_waker(waker.clone());
        }
        self.waker = Some(waker);
    }

    fn bind(
        &mut self,
        request: BindRequest,
        resume: &circular_runtime::BindResume,
    ) -> Result<PeerBinding, PeerFailure> {
        if let Some(settings) = &self.settings
            && let Err(reason) = settings.validate_state_paths()
        {
            self.diagnostics.send(format!(
                "circular-kernel: peer adapter {} settings refused: {reason}",
                self.name.as_str()
            ));
            return Err(PeerFailure::AdapterUnavailable);
        }
        let effective_name = match request.requested_name().cloned() {
            Some(name) => name,
            None => PeerDisplayName::try_new(self.config.display_name.clone())
                .map_err(|_| PeerFailure::AdapterUnavailable)?,
        };
        if self.bound.is_some() {
            return Err(PeerFailure::UnsupportedCapability);
        }

        if let Some(cursor) = resume.acknowledged {
            self.next = self.next.max(cursor.get().saturating_add(1));
        }
        for (receipt, _) in resume.submissions.values() {
            self.next = self.next.max(receipt.accepted_at().get().saturating_add(1));
        }
        let recorded = match resume.binding.as_ref() {
            Some(binding) => match ResumeToken::decode(binding.id()) {
                Some(token) => Some(token),
                None => {
                    self.diagnostics.send(
                        "claude_reattach_token_rejected: recorded binding token could not be decoded"
                            .into(),
                    );
                    None
                }
            },
            None => None,
        };
        if let Some(previous) = &recorded {
            self.next = self.next.max(previous.sequence.saturating_add(1));
        }
        let state_dir = self.settings.as_ref().map(|s| s.state().to_path_buf());
        let mut resumed_id = None;
        let socket = match recorded {
            Some(previous)
                if previous.effective_name == effective_name.as_str()
                    && previous.config == self.config
                    && previous.state_dir == state_dir =>
            {
                match Helper::reattach(
                    previous.pid,
                    &previous.proc_start,
                    &previous.control_socket,
                    &self.config,
                    state_dir.as_deref(),
                    effective_name.as_str(),
                    request.inbox_capacity().get(),
                    resume.acknowledged,
                    self.diagnostics.clone(),
                    self.waker.clone(),
                ) {
                    Ok((helper, socket)) => {
                        resumed_id = resume.binding.as_ref().map(|b| b.id().clone());
                        self.helper = Some(helper);
                        Some(socket)
                    }
                    Err(_) => None,
                }
            }
            Some(previous) => {
                self.diagnostics.send("claude_reattach_config_mismatch: recorded name or socket configuration changed".into());
                Helper::close_detached(
                    previous.pid,
                    &previous.proc_start,
                    &previous.control_socket,
                    self.diagnostics.clone(),
                );
                None
            }
            None => None,
        };
        let socket = match socket {
            Some(socket) => socket,
            None => {
                let socket = self
                    .helper()?
                    .advertise(effective_name.as_str(), request.inbox_capacity().get())
                    .map_err(|reason| {
                        self.diagnostics.send(format!(
                            "claude_fresh_advertise_failed: {}",
                            reason.as_str()
                        ));
                        PeerFailure::AdapterUnavailable
                    })?;
                self.diagnostics
                    .send("claude_fresh_advertise: registered a new native socket".into());
                socket
            }
        };
        let address = peer_id(&socket).ok_or(PeerFailure::AdapterUnavailable)?;
        let sequence = self.next;
        self.next = self.next.saturating_add(1);
        let helper = self.helper.as_mut().expect("bound helper");
        helper
            .resume_submissions(resume, sequence)
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        let reattached = resumed_id.is_some();
        let id = resumed_id.unwrap_or_else(|| {
            ResumeToken {
                sequence,
                pid: helper.pid(),
                proc_start: helper.proc_start().to_owned(),
                control_socket: helper.control_path().to_path_buf(),
                socket_path: socket,
                effective_name: effective_name.as_str().to_owned(),
                config: self.config.clone(),
                state_dir,
            }
            .encode()
        });
        let binding = PeerBinding::new(
            id,
            request.actor().clone(),
            PeerAddress::new(self.name.clone(), request.realm().clone(), address),
            effective_name,
            BindingLease::Process,
            PeerBindingCapabilities::new(true, true),
        );
        self.sender = peer_sender(&binding, resume, &self.diagnostics);
        self.bound = Some(BoundPeer {
            binding: binding.clone(),
            realm: request.realm().clone(),
            pending: VecDeque::new(),
            reattached,
        });
        Ok(binding)
    }

    fn send(&mut self, request: SendRequest) -> Result<SubmissionReceipt, PeerFailure> {
        let sender = self
            .sender
            .as_mut()
            .ok_or_else(|| PeerFailure::BindingNotFound(request.binding().clone()))?;
        sender(request)?()
    }

    fn receive(
        &mut self,
        binding: &PeerBindingId,
        after: Option<PeerCursor>,
    ) -> Result<PeerEventStream, PeerFailure> {
        let bound = self.bound_mut(binding)?;
        let address = bound.binding.address().clone();
        let realm = bound.realm.clone();
        let ready = self
            .helper()?
            .receive()
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        for (item, line) in ready {
            let event = match line {
                Ok(line) => inbound_message(&line, &address, &realm)
                    .map(PeerEvent::Inbound)
                    .unwrap_or_else(|| {
                        diagnostic(
                            "claude_inbound_address",
                            "could not read the inbound Claude message as a peer message",
                        )
                    }),
                Err(error) => diagnostic("claude_inbound_line", error),
            };
            let cursor =
                PeerCursor::new(u64::try_from(item).map_err(|_| PeerFailure::AdapterUnavailable)?);
            self.bound_mut(binding)?.pending.push_back(PendingEvent {
                envelope: PeerEventEnvelope::new(binding.clone(), cursor, event),
                item,
            });
        }
        let bound = self.bound_mut(binding)?;
        let events = bound
            .pending
            .iter()
            .filter(|item| after.is_none_or(|cursor| item.envelope.cursor() > cursor))
            .map(|pending| pending.envelope.clone())
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Ok(PeerEventStream::new(events))
    }

    fn acknowledge(
        &mut self,
        committed: DurablyCommittedPeerEvent,
    ) -> Result<AdmittedPeerEvent, PeerAcknowledgeError> {
        let binding = committed.binding().clone();
        let Ok(bound) = self.bound_mut(&binding) else {
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::BindingNotFound(binding),
            ));
        };
        if bound.pending.is_empty() && bound.reattached {
            bound.reattached = false;
            let Ok(item) = i64::try_from(committed.cursor().get()) else {
                return Err(PeerAcknowledgeError::refused(
                    committed,
                    PeerAcknowledgeFailure::NoPendingEvent,
                ));
            };
            if self
                .helper
                .as_mut()
                .expect("bound helper")
                .acknowledge(item)
                .is_err()
            {
                return Err(PeerAcknowledgeError::refused(
                    committed,
                    PeerAcknowledgeFailure::BindingStale(binding),
                ));
            }
            return Ok(AdmittedPeerEvent::admit(committed));
        }
        bound.reattached = false;
        let Some(front) = bound.pending.front() else {
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::NoPendingEvent,
            ));
        };
        if front.envelope.cursor() != committed.cursor() {
            let expected = front.envelope.cursor();
            let actual = committed.cursor();
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::OutOfOrder { expected, actual },
            ));
        }
        if &front.envelope != committed.envelope() {
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::EventMismatch,
            ));
        }
        let item = front.item;
        if self
            .helper
            .as_mut()
            .expect("bound helper")
            .acknowledge(item)
            .is_err()
        {
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::BindingStale(binding),
            ));
        }
        self.bound_mut(&binding)
            .expect("verified binding")
            .pending
            .pop_front();
        Ok(AdmittedPeerEvent::admit(committed))
    }

    fn unbind(&mut self, binding: &PeerBindingId) -> Result<UnbindReceipt, PeerFailure> {
        let address = self.bound_mut(binding)?.binding.address().clone();
        let helper = self.helper.as_mut().expect("bound helper");
        let pending = helper
            .stop_accepting()
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        if pending != 0 {
            return Err(PeerFailure::BindingHasPendingEvents {
                binding: binding.clone(),
                count: pending,
            });
        }
        let closed_at = helper
            .close()
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        self.helper = None;
        self.bound = None;
        self.sender = None;
        self.next = self.next.max(closed_at.saturating_add(1));
        Ok(UnbindReceipt::new(
            binding.clone(),
            address,
            PeerStamp::new(closed_at),
        ))
    }

    fn deactivate(&mut self, close_now: bool) {
        if let Some(helper) = self.helper.as_mut() {
            let _ = helper.stop_accepting();
            if close_now {
                let _ = helper.terminate();
                self.helper = None;
                self.bound = None;
                self.sender = None;
            }
        }
    }
}

/// Build the graph-visible message from one measured line. The sender is its own
/// reply address, which is also where a reply goes.
fn inbound_message(
    line: &ClaudeMessage,
    to: &PeerAddress,
    realm: &PeerRealmId,
) -> Option<PeerMessage> {
    let socket = Path::new(line.from.strip_prefix(REPLY_SCHEME)?);
    let from = PeerAddress::new(to.adapter().clone(), realm.clone(), peer_id(socket)?);
    let provider_id = ProviderMessageId::try_new(line.provider_id.clone().into_bytes()).ok()?;
    let id = PeerMessageId::try_new(line.provider_id.clone().into_bytes()).ok()?;
    let body = PeerBody::try_new(line.body.clone()).ok()?;
    Some(PeerMessage::external(
        id,
        Some(provider_id),
        from.clone(),
        to.clone(),
        Some(from),
        None,
        body,
        OpaqueProviderFields::try_new([
            ("from_name", line.from_name.as_bytes()),
            ("from_mode", line.from_mode.as_bytes()),
        ])
        .ok()?,
    ))
}

