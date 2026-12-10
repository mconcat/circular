//! One ACP child per endpoint binding. Read-stream response IDs delimit replies;
//! session/update names only the session, so it can identify one live prompt there.
use super::{SessionClient, client, turn};
use crate::{
    diagnostics::{Diagnostics, StderrCollector},
    execution_profile::PeerAdapterFactory,
    harness_adapter::HarnessSettings,
    harness_boundary::EgressWindow,
    harness_session::{SessionBinding, port_arguments, prepare_command},
    peer_bridges::jsonrpc::{ReadEvent, Reply, RpcFailure},
};
use circular_actors::agent_actor::AgentTransport;
use circular_runtime::{
    AdmittedPeerEvent, BindRequest, BindResume, BindingLease, BridgePeerAdapter,
    DeliveryDisposition, DurablyCommittedPeerEvent, OpaqueProviderFields, OutcomePayload,
    PeerAcknowledgeError, PeerAcknowledgeFailure, PeerAdapterCapabilities, PeerAdapterName,
    PeerAddress, PeerAdvertisementMode, PeerBinding, PeerBindingCapabilities, PeerBindingId,
    PeerBody, PeerBridgeContractVersion, PeerCursor, PeerDisplayName, PeerEvent, PeerEventEnvelope,
    PeerEventStream, PeerFailure, PeerId, PeerMessage, PeerMessageId, PeerReceiveCursorMode,
    PeerReplyAddressMode, PeerStamp, ProviderPeerBridge, SendRequest, SubmissionReceipt,
    UnbindReceipt, VersionedPeerBridge,
};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    num::NonZeroUsize,
    sync::Arc,
    task::Waker,
};

pub(crate) fn declared_bridge(
    name: PeerAdapterName,
    _: &HarnessSettings,
    session: Option<&SessionBinding>,
) -> Result<PeerAdapterFactory, String> {
    let session = session
        .ok_or("endpoint requires a session binding")?
        .clone();
    let pipe = session
        .declaration
        .transport(AgentTransport::Pipe)
        .ok_or("endpoint requires a pipe session declaration")?;
    let (args, _) = super::arguments(&pipe.settings)?;
    Ok(Arc::new(move |harness_binding, actor, diagnostics| {
        let mut session_binding = harness_binding
            .session
            .clone()
            .unwrap_or_else(|| session.clone());
        if let Some(state) = &harness_binding.state {
            session_binding.set_state(state.clone());
        }
        Box::new(BridgePeerAdapter::new(Endpoint {
            session: session_binding,
            actor: actor.clone(),
            args: args.clone(),
            diagnostics,
            name: name.clone(),
            version: PeerBridgeContractVersion::try_new("acp-1").unwrap(),
            capabilities: PeerAdapterCapabilities::new(
                PeerAdvertisementMode::Unsupported,
                true,
                false,
                PeerReplyAddressMode::Derived,
                [
                    DeliveryDisposition::Accepted,
                    DeliveryDisposition::Delivered,
                    DeliveryDisposition::Refused,
                    DeliveryDisposition::Unreachable,
                ],
                PeerReceiveCursorMode::AdapterOwned,
                false,
                false,
            ),
            bound: None,
            waker: None,
            next_stamp: 1,
        }))
    }))
}

struct Endpoint {
    session: SessionBinding,
    actor: circular_plan::ActorId,
    args: Vec<String>,
    diagnostics: Diagnostics,
    name: PeerAdapterName,
    version: PeerBridgeContractVersion,
    capabilities: PeerAdapterCapabilities,
    bound: Option<Bound>,
    waker: Option<Waker>,
    next_stamp: u64,
}

struct Prompt {
    request_id: u64,
    reply: Reply,
    message: PeerMessageId,
    text: String,
}

#[derive(Default)]
struct LoadedSession {
    prompt: Option<Prompt>,
}

struct Bound {
    binding: PeerBinding,
    client: SessionClient,
    _window: EgressWindow,
    waiter: tokio::runtime::Runtime,
    sessions: BTreeMap<String, LoadedSession>,
    sent: BTreeSet<PeerMessageId>,
    terminal: bool,
    closing: bool,
    unreachable: VecDeque<PeerMessageId>,
    pending: VecDeque<PeerEventEnvelope>,
    capacity: NonZeroUsize,
    next_cursor: u64,
}

fn report_unsupported(client: &mut SessionClient, diagnostics: &Diagnostics) {
    for method in client.unsupported.drain(..) {
        diagnostics.send(format!(
            "circular-kernel: ACP handshake unsupported {method}"
        ));
    }
}

impl Bound {
    fn load(&mut self, session: &str, diagnostics: &Diagnostics) -> Result<(), RpcFailure> {
        if self.terminal {
            return Err(RpcFailure::Terminal);
        }
        if !self.sessions.contains_key(session) {
            let result = self.waiter.block_on(self.client.load_session(session));
            report_unsupported(&mut self.client, diagnostics);
            result?;
            self.sessions
                .insert(session.to_owned(), LoadedSession::default());
        }
        Ok(())
    }

    fn disconnected(&mut self) {
        self.terminal = true;
        self.unreachable.extend(
            std::mem::take(&mut self.sessions)
                .into_values()
                .filter_map(|session| session.prompt.map(|p| p.message)),
        );
    }

    fn complete(&mut self, id: u64) -> Result<PeerEvent, RpcFailure> {
        let (session, loaded) = self
            .sessions
            .iter_mut()
            .find(|(_, loaded)| loaded.prompt.as_ref().is_some_and(|p| p.request_id == id))
            .ok_or(RpcFailure::Terminal)?;
        let mut prompt = loaded.prompt.take().expect("matching request");
        let state = match prompt.reply.try_recv() {
            Ok(Ok(reply)) if reply["stopReason"] == "end_turn" => {
                if prompt.text.is_empty() {
                    DeliveryDisposition::Delivered
                } else if let Ok(body) = PeerBody::try_new(prompt.text) {
                    let address = self.binding.address();
                    let from = PeerAddress::new(
                        address.adapter().clone(),
                        address.realm().clone(),
                        PeerId::try_new(session.as_bytes()).expect("nonempty session address"),
                    );
                    let mut message_id = self.binding.id().as_bytes().to_vec();
                    message_id.extend(id.to_be_bytes());
                    return Ok(PeerEvent::Inbound(PeerMessage::external(
                        PeerMessageId::try_new(message_id).expect("nonempty reply id"),
                        None,
                        from.clone(),
                        address.clone(),
                        Some(from),
                        Some(prompt.message),
                        body,
                        OpaqueProviderFields::empty(),
                    )));
                } else {
                    DeliveryDisposition::Refused
                }
            }
            Ok(Ok(_) | Err(RpcFailure::Refused(_))) => DeliveryDisposition::Refused,
            _ => DeliveryDisposition::Unreachable,
        };
        Ok(PeerEvent::DeliveryChanged {
            message: prompt.message,
            state,
        })
    }

    fn read(&mut self) -> Result<Option<PeerEvent>, RpcFailure> {
        loop {
            match self.client.try_event()? {
                None => return Ok(None),
                Some(ReadEvent::Response(id)) => return self.complete(id).map(Some),
                Some(ReadEvent::Frame(frame)) => {
                    if !self.closing
                        && let Some(written) = client::answer_unattended(self.client.rpc(), &frame)
                    {
                        written
                            .blocking_recv()
                            .map_err(|_| RpcFailure::Terminal)??;
                    } else if frame["method"] == "session/update"
                        && let Some(session) = frame["params"]["sessionId"].as_str()
                        && let Some(prompt) = self
                            .sessions
                            .get_mut(session)
                            .and_then(|s| s.prompt.as_mut())
                        && let Some(delta) = turn::agent_text(&frame["params"]["update"])
                            .map_err(|_| RpcFailure::Terminal)?
                    {
                        prompt.text.push_str(delta);
                    }
                }
            }
        }
    }

    fn receive_ready(&mut self) {
        while self.pending.len() < self.capacity.get() {
            let event = if let Some(message) = self.unreachable.pop_front() {
                PeerEvent::DeliveryChanged {
                    message,
                    state: DeliveryDisposition::Unreachable,
                }
            } else if self.terminal {
                break;
            } else {
                match self.read() {
                    Ok(Some(event)) => event,
                    Ok(None) => break,
                    Err(_) => {
                        self.disconnected();
                        continue;
                    }
                }
            };
            self.pending.push_back(PeerEventEnvelope::new(
                self.binding.id().clone(),
                PeerCursor::new(self.next_cursor),
                event,
            ));
            self.next_cursor += 1;
        }
    }
}

impl Endpoint {
    fn stamp(&mut self) -> PeerStamp {
        let stamp = PeerStamp::new(self.next_stamp);
        self.next_stamp += 1;
        stamp
    }
    fn bound(&mut self, binding: &PeerBindingId) -> Result<&mut Bound, PeerFailure> {
        self.bound
            .as_mut()
            .filter(|b| b.binding.id() == binding)
            .ok_or_else(|| PeerFailure::BindingNotFound(binding.clone()))
    }
    fn check_adapter(&self, adapter: &PeerAdapterName) -> Result<(), PeerFailure> {
        if adapter != &self.name {
            return Err(PeerFailure::WrongAdapter {
                expected: self.name.clone(),
                actual: adapter.clone(),
            });
        }
        Ok(())
    }
}

impl VersionedPeerBridge for Endpoint {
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

impl ProviderPeerBridge for Endpoint {
    fn set_receive_waker(&mut self, waker: Waker) {
        if let Some(bound) = &self.bound {
            bound.client.set_waker(Some(waker.clone()));
        }
        self.waker = Some(waker);
    }

    fn bind(
        &mut self,
        request: BindRequest,
        resume: &BindResume,
    ) -> Result<PeerBinding, PeerFailure> {
        self.check_adapter(request.adapter())?;
        if self.bound.is_some() {
            return Err(PeerFailure::UnsupportedCapability);
        }
        let (command, _, window) = prepare_command(
            &self.session,
            &self.actor,
            None,
            |_, boundary| port_arguments(&self.args, boundary.own_port()),
            |_| Ok(None),
        )
        .map_err(|_| PeerFailure::AdapterUnavailable)?;
        let output = StderrCollector::new(
            self.diagnostics.clone(),
            format!(
                "circular-kernel: peer adapter {} stderr",
                self.name.as_str()
            ),
        );
        let mut client = SessionClient::spawn(command, &output, json!([]))
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        let waiter = tokio::runtime::Builder::new_current_thread()
            .build()
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        waiter
            .block_on(client.initialize())
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        report_unsupported(&mut client, &self.diagnostics);
        client.set_waker(self.waker.clone());
        let mut identity = [0; 16];
        getrandom::fill(&mut identity).map_err(|_| PeerFailure::AdapterUnavailable)?;
        let binding = PeerBinding::new(
            PeerBindingId::try_new(identity.as_slice()).unwrap(),
            request.actor().clone(),
            PeerAddress::new(
                self.name.clone(),
                request.realm().clone(),
                PeerId::try_new(identity.as_slice()).unwrap(),
            ),
            request
                .requested_name()
                .cloned()
                .unwrap_or_else(|| PeerDisplayName::try_new("circular").unwrap()),
            BindingLease::Process,
            PeerBindingCapabilities::new(true, false),
        );
        let mut bound = Bound {
            binding: binding.clone(),
            client,
            waiter,
            _window: window,
            sessions: BTreeMap::new(),
            terminal: false,
            closing: false,
            sent: resume.submissions.keys().cloned().collect(),
            unreachable: resume.submissions.keys().cloned().collect(),
            pending: VecDeque::new(),
            capacity: request.inbox_capacity(),
            next_cursor: resume.acknowledged.map_or(1, |c| c.get() + 1),
        };
        let sessions = resume
            .submissions
            .values()
            .map(|(receipt, _)| {
                receipt
                    .provider()
                    .iter()
                    .find(|(key, _)| *key == "session")
                    .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
                    .ok_or(PeerFailure::AdapterUnavailable)
            })
            .collect::<Result<BTreeSet<_>, _>>()?;
        for session in sessions {
            if let Err(RpcFailure::Terminal) = bound.load(session, &self.diagnostics) {
                bound.disconnected();
                break;
            }
        }
        self.bound = Some(bound);
        Ok(binding)
    }

    fn send(&mut self, request: SendRequest) -> Result<SubmissionReceipt, PeerFailure> {
        self.check_adapter(request.target().adapter())?;
        let diagnostics = self.diagnostics.clone();
        let bound = self.bound(request.binding())?;
        if bound.closing {
            return Err(PeerFailure::BindingStale(request.binding().clone()));
        }
        if bound.binding.address().realm() != request.target().realm() {
            return Err(PeerFailure::WrongRealm {
                expected: bound.binding.address().realm().clone(),
                actual: request.target().realm().clone(),
            });
        }
        if bound.sent.contains(request.message()) {
            return Err(PeerFailure::DuplicateMessage(request.message().clone()));
        }
        let session = std::str::from_utf8(request.target().peer().as_bytes())
            .map_err(|_| PeerFailure::PeerNotFound(request.target().clone()))?;
        bound.receive_ready();
        bound
            .load(session, &diagnostics)
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        let loaded = bound.sessions.get_mut(session).expect("loaded session");
        if loaded.prompt.is_some() {
            return Err(PeerFailure::UnsupportedCapability);
        }
        let (id, written, reply) =
            client::prompt(bound.client.rpc(), session, request.body().as_str());
        let request_id = id.ok_or(PeerFailure::AdapterUnavailable)?;
        written
            .blocking_recv()
            .map_err(|_| PeerFailure::AdapterUnavailable)?
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
        loaded.prompt = Some(Prompt {
            request_id,
            reply,
            message: request.message().clone(),
            text: String::new(),
        });
        bound.sent.insert(request.message().clone());
        SubmissionReceipt::try_new(
            request.message().clone(),
            None,
            DeliveryDisposition::Accepted,
            self.stamp(),
            OpaqueProviderFields::try_new([("session", session.as_bytes())])
                .expect("session field"),
        )
        .map_err(|_| PeerFailure::AdapterUnavailable)
    }

    fn receive(
        &mut self,
        binding: &PeerBindingId,
        after: Option<PeerCursor>,
    ) -> Result<PeerEventStream, PeerFailure> {
        let bound = self.bound(binding)?;
        bound.receive_ready();
        if bound.terminal && bound.pending.is_empty() {
            return Err(PeerFailure::AdapterUnavailable);
        }
        Ok(PeerEventStream::new(
            bound
                .pending
                .iter()
                .filter(|e| after.is_none_or(|c| e.cursor() > c))
                .cloned()
                .collect::<Vec<_>>(),
        ))
    }

    fn acknowledge(
        &mut self,
        committed: DurablyCommittedPeerEvent,
    ) -> Result<AdmittedPeerEvent, PeerAcknowledgeError> {
        let binding = committed.binding().clone();
        let Ok(bound) = self.bound(&binding) else {
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::BindingNotFound(binding),
            ));
        };
        let refusal = match bound.pending.front() {
            None => Some(PeerAcknowledgeFailure::NoPendingEvent),
            Some(front) if front.cursor() != committed.cursor() => {
                Some(PeerAcknowledgeFailure::OutOfOrder {
                    expected: front.cursor(),
                    actual: committed.cursor(),
                })
            }
            Some(front) if front != committed.envelope() => {
                Some(PeerAcknowledgeFailure::EventMismatch)
            }
            _ => None,
        };
        if let Some(reason) = refusal {
            return Err(PeerAcknowledgeError::refused(committed, reason));
        }
        bound.pending.pop_front();
        Ok(AdmittedPeerEvent::admit(committed))
    }

    fn unbind(&mut self, binding: &PeerBindingId) -> Result<UnbindReceipt, PeerFailure> {
        let bound = self.bound(binding)?;
        bound.receive_ready();
        if !bound.closing {
            bound
                .client
                .close()
                .map_err(|_| PeerFailure::AdapterUnavailable)?;
            bound.closing = true;
            bound.receive_ready();
        }
        let prompts = bound
            .sessions
            .values()
            .filter(|s| s.prompt.is_some())
            .count();
        let count = bound.pending.len() + bound.unreachable.len() + prompts;
        if count > 0 {
            return Err(PeerFailure::BindingHasPendingEvents {
                binding: binding.clone(),
                count,
            });
        }
        let address = bound.binding.address().clone();
        self.bound = None;
        Ok(UnbindReceipt::new(binding.clone(), address, self.stamp()))
    }
}

pub(crate) fn fold_resume(resume: &mut BindResume, outcome: &OutcomePayload) {
    resume.recorded(outcome);
    match outcome {
        OutcomePayload::SubmissionReceipt(receipt) => {
            resume
                .submissions
                .insert(receipt.message().clone(), (receipt.clone(), None));
        }
        OutcomePayload::PeerAcknowledged(envelope) => {
            let message = match envelope.event() {
                PeerEvent::Inbound(reply) => reply.correlation(),
                PeerEvent::DeliveryChanged { message, .. } => Some(message),
                _ => None,
            };
            if let Some(message) = message {
                resume.submissions.remove(message);
            }
        }
        _ => {}
    }
}
