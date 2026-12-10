//! Codex 0.157 app-server boundary.
//!
//! A submission receipt is the response to turn/start or turn/steer. Agent
//! messages are separate inbound events. No reply tool, provider policy, timer,
//! retry, or turn-completion wait lives here. Registration truthfully reports
//! Unsupported advertisement until the common registration restriction is removed.
pub(crate) mod hook_trust;
mod session;
mod transport;
pub(crate) use session::declared_session;

use circular_runtime::{
    AdmittedPeerEvent, BindRequest, BindResume, BindingLease, BridgePeerAdapter,
    DeliveryDisposition, DurablyCommittedPeerEvent, OpaqueProviderFields, OutcomePayload,
    PeerAcknowledgeError, PeerAcknowledgeFailure, PeerAdapterCapabilities, PeerAdapterName,
    PeerAddress, PeerAdvertisementMode, PeerBinding, PeerBindingCapabilities, PeerBindingId,
    PeerBody, PeerBridgeContractVersion, PeerCursor, PeerDisplayName, PeerEvent, PeerEventEnvelope,
    PeerEventStream, PeerFailure, PeerId, PeerMessage, PeerMessageId, PeerReceiveCursorMode,
    PeerReplyAddressMode, PeerStamp, ProviderMessageId, ProviderPeerBridge, SendRequest,
    SubmissionReceipt, UnbindReceipt, VersionedPeerBridge,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroUsize;
use std::task::Waker;
use transport::{Proxy, Transport};

/// A provider turn-page cursor and consumed item IDs within that page.
/// `nextCursor: null` means end-of-history, not an opaque cursor for that end.
#[derive(Default)]
struct Position {
    page: Option<String>,
    consumed: BTreeSet<String>,
}

#[derive(Default)]
struct ThreadInbox {
    submitted_turns: BTreeMap<String, PeerMessageId>,
    completed: BTreeSet<String>,
    scanned: Position,
    dirty: bool,
}

struct Bound {
    binding: PeerBinding,
    capacity: NonZeroUsize,
    threads: BTreeMap<String, ThreadInbox>,
    pending: VecDeque<PeerEventEnvelope>,
    next_cursor: u64,
    sent: BTreeSet<PeerMessageId>,
}

pub struct CodexPeerBridge {
    transport: Box<dyn Transport>,
    sandbox_policy: Value,
    version: PeerBridgeContractVersion,
    name: PeerAdapterName,
    capabilities: PeerAdapterCapabilities,
    bound: Option<Bound>,
    next_stamp: u64,
}

pub(crate) fn declared_bridge(
    name: PeerAdapterName,
    _settings: &crate::harness_adapter::HarnessSettings,
    session: Option<&crate::harness_session::SessionBinding>,
) -> Result<crate::execution_profile::PeerAdapterFactory, String> {
    let binding = session
        .ok_or("endpoint requires a session binding")?
        .clone();
    let pipe = binding
        .declaration
        .transport(circular_actors::agent_actor::AgentTransport::Pipe)
        .ok_or("endpoint requires a pipe session declaration")?;
    let args = session::declared_args(&pipe.settings)?;
    let sandbox_policy = session::declared_sandbox_policy(&pipe.settings)?;
    let factory: crate::execution_profile::PeerAdapterFactory =
        std::sync::Arc::new(move |harness_binding, actor, diagnostics| {
            let mut session_binding = harness_binding
                .session
                .clone()
                .unwrap_or_else(|| binding.clone());
            if let Some(state) = &harness_binding.state {
                session_binding.set_state(state.clone());
            }
            Box::new(CodexPeerBridge::register(
                name.clone(),
                session_binding,
                actor.clone(),
                args.clone(),
                sandbox_policy.clone(),
                diagnostics,
            ))
        });
    Ok(factory)
}

impl CodexPeerBridge {
    pub fn register(
        name: PeerAdapterName,
        binding: crate::harness_session::SessionBinding,
        actor: circular_plan::ActorId,
        args: Vec<String>,
        sandbox_policy: Value,
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> BridgePeerAdapter<Self> {
        let output = crate::diagnostics::StderrCollector::new(
            diagnostics,
            format!("circular-kernel: peer adapter {} stderr", name.as_str()),
        );
        BridgePeerAdapter::new(Self::with_transport(
            name,
            Box::new(Proxy::new(binding, actor, args, output)),
            sandbox_policy,
        ))
    }

    fn with_transport(
        name: PeerAdapterName,
        transport: Box<dyn Transport>,
        sandbox_policy: Value,
    ) -> Self {
        Self {
            transport,
            sandbox_policy,
            version: PeerBridgeContractVersion::try_new("codex-0.157/app-server").unwrap(),
            name,
            capabilities: PeerAdapterCapabilities::new(
                PeerAdvertisementMode::Unsupported,
                true,
                true,
                PeerReplyAddressMode::Derived,
                [
                    DeliveryDisposition::Accepted,
                    DeliveryDisposition::Delivered,
                ],
                PeerReceiveCursorMode::AdapterOwned,
                false,
                false,
            ),
            bound: None,
            next_stamp: 1,
        }
    }

    fn stamp(&mut self) -> PeerStamp {
        let value = self.next_stamp;
        self.next_stamp += 1;
        PeerStamp::new(value)
    }

    fn check_adapter(&self, adapter: &PeerAdapterName) -> Result<(), PeerFailure> {
        if adapter == &self.name {
            Ok(())
        } else {
            Err(PeerFailure::WrongAdapter {
                expected: self.name.clone(),
                actual: adapter.clone(),
            })
        }
    }

    fn bound(&mut self, binding: &PeerBindingId) -> Result<&mut Bound, PeerFailure> {
        self.bound
            .as_mut()
            .filter(|bound| bound.binding.id() == binding)
            .ok_or_else(|| PeerFailure::BindingNotFound(binding.clone()))
    }

    fn notifications(&mut self) -> Result<(), PeerFailure> {
        for notification in self.transport.notifications()? {
            if !matches!(
                notification["method"].as_str(),
                Some("item/completed" | "turn/completed")
            ) {
                continue;
            }
            let params = &notification["params"];
            let Some(thread) = params["threadId"].as_str() else {
                continue;
            };
            let Some(inbox) = self
                .bound
                .as_mut()
                .and_then(|bound| bound.threads.get_mut(thread))
            else {
                continue;
            };
            inbox.dirty = true;
        }
        Ok(())
    }

    fn read_thread(&mut self, binding: &PeerBindingId, thread: &str) -> Result<(), PeerFailure> {
        loop {
            let bound = self.bound(binding)?;
            if bound.pending.len() >= bound.capacity.get() {
                return Ok(());
            }
            let inbox = bound.threads.get(thread).expect("owned thread");
            if !inbox.dirty {
                return Ok(());
            }
            let page = inbox.scanned.page.clone();
            let result = self.transport.request(
                "thread/turns/list",
                json!({
                    "threadId": thread, "cursor": page, "sortDirection": "asc", "itemsView": "full"
                }),
            )?;
            let turns = array(&result, "data")?;
            let next = optional_string(&result, "nextCursor")?;
            let bound = self.bound(binding)?;
            let inbox = bound.threads.get_mut(thread).expect("owned thread");
            for turn in turns {
                let turn_id = string(turn, "id")?;
                let Some(submission) = inbox.submitted_turns.get(turn_id).cloned() else {
                    continue;
                };
                if inbox.completed.contains(turn_id) {
                    continue;
                }
                if string(turn, "status")? == "inProgress" {
                    inbox.dirty = false;
                    return Ok(());
                }
                let messages: Vec<_> = array(turn, "items")?
                    .iter()
                    .filter(|item| item["type"] == "agentMessage")
                    .collect();
                if messages.is_empty() {
                    inbox.completed.insert(turn_id.to_owned());
                    let cursor = PeerCursor::new(bound.next_cursor);
                    bound.next_cursor += 1;
                    bound.pending.push_back(PeerEventEnvelope::new(
                        binding.clone(),
                        cursor,
                        PeerEvent::DeliveryChanged {
                            message: submission.clone(),
                            state: DeliveryDisposition::Delivered,
                        },
                    ));
                    if bound.pending.len() >= bound.capacity.get() {
                        return Ok(());
                    }
                }
                for (index, item) in messages.iter().enumerate() {
                    let id = string(item, "id")?;
                    if inbox.scanned.consumed.contains(id) {
                        continue;
                    }
                    inbox.scanned.consumed.insert(id.to_owned());
                    let complete = index + 1 == messages.len();
                    let provider = OpaqueProviderFields::try_new([
                        ("turn", turn_id.as_bytes().to_vec()),
                        ("complete", vec![u8::from(complete)]),
                        ("position", serde_json::to_vec(&json!({"page": inbox.scanned.page, "consumed": inbox.scanned.consumed})).expect("position JSON")),
                    ]).expect("distinct provider keys");
                    let message = inbound_message(
                        item,
                        thread,
                        &bound.binding,
                        submission.clone(),
                        provider,
                    )?;
                    if complete {
                        inbox.completed.insert(turn_id.to_owned());
                    }
                    let cursor = PeerCursor::new(bound.next_cursor);
                    bound.next_cursor += 1;
                    bound.pending.push_back(PeerEventEnvelope::new(
                        binding.clone(),
                        cursor,
                        PeerEvent::Inbound(message),
                    ));
                    if bound.pending.len() >= bound.capacity.get() {
                        return Ok(());
                    }
                }
            }
            if let Some(next) = next {
                inbox.scanned = Position {
                    page: Some(next),
                    consumed: BTreeSet::new(),
                };
            } else {
                inbox.dirty = false;
                return Ok(());
            }
        }
    }
}

impl VersionedPeerBridge for CodexPeerBridge {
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

impl ProviderPeerBridge for CodexPeerBridge {
    fn set_receive_waker(&mut self, waker: Waker) {
        self.transport.set_waker(waker);
    }

    fn bind(
        &mut self,
        request: BindRequest,
        resume: &circular_runtime::BindResume,
    ) -> Result<PeerBinding, PeerFailure> {
        self.check_adapter(request.adapter())?;
        if self.bound.is_some() {
            return Err(PeerFailure::UnsupportedCapability);
        }
        self.transport.open()?;
        let mut identity = [0_u8; 16];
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
        let mut threads: BTreeMap<String, ThreadInbox> = BTreeMap::new();
        let mut positions: BTreeMap<String, (PeerCursor, Position)> = BTreeMap::new();
        for (receipt, acknowledged) in resume.submissions.values() {
            let thread = field(receipt.provider(), "thread")
                .and_then(|value| std::str::from_utf8(value).ok())
                .ok_or(PeerFailure::AdapterUnavailable)?;
            let turn = receipt
                .provider_id()
                .and_then(|id| std::str::from_utf8(id.as_bytes()).ok())
                .ok_or(PeerFailure::AdapterUnavailable)?;
            let inbox = threads.entry(thread.to_owned()).or_default();
            inbox
                .submitted_turns
                .insert(turn.to_owned(), receipt.message().clone());
            inbox.dirty = true;
            if let Some(envelope) = acknowledged
                && let PeerEvent::Inbound(message) = envelope.event()
                && let Some(bytes) = field(message.provider_fields(), "position")
            {
                let position: Value =
                    serde_json::from_slice(bytes).map_err(|_| PeerFailure::AdapterUnavailable)?;
                let consumed = array(&position, "consumed")?
                    .iter()
                    .map(|id| {
                        id.as_str()
                            .map(str::to_owned)
                            .ok_or(PeerFailure::AdapterUnavailable)
                    })
                    .collect::<Result<_, _>>()?;
                if positions
                    .get(thread)
                    .is_none_or(|(cursor, _)| *cursor < envelope.cursor())
                {
                    positions.insert(
                        thread.to_owned(),
                        (
                            envelope.cursor(),
                            Position {
                                page: optional_string(&position, "page")?,
                                consumed,
                            },
                        ),
                    );
                }
            }
        }
        for (thread, (_, position)) in positions {
            threads.get_mut(&thread).expect("owned thread").scanned = position;
        }
        for thread in threads.keys() {
            self.transport
                .request("thread/resume", json!({"threadId": thread}))?;
        }
        self.bound = Some(Bound {
            binding: binding.clone(),
            capacity: request.inbox_capacity(),
            threads,
            pending: VecDeque::new(),
            next_cursor: resume.acknowledged.map_or(1, |cursor| cursor.get() + 1),
            sent: BTreeSet::new(),
        });
        Ok(binding)
    }

    fn send(&mut self, request: SendRequest) -> Result<SubmissionReceipt, PeerFailure> {
        self.check_adapter(request.target().adapter())?;
        let bound = self.bound(request.binding())?;
        if bound.binding.address().realm() != request.target().realm() {
            return Err(PeerFailure::WrongRealm {
                expected: bound.binding.address().realm().clone(),
                actual: request.target().realm().clone(),
            });
        }
        if bound.sent.contains(request.message()) {
            return Err(PeerFailure::DuplicateMessage(request.message().clone()));
        }
        let thread = std::str::from_utf8(request.target().peer().as_bytes())
            .map_err(|_| PeerFailure::PeerNotFound(request.target().clone()))?;
        let resumed = self
            .transport
            .request("thread/resume", json!({"threadId": thread}))?;
        let turns = array(&resumed["thread"], "turns")?;
        let active = turns.iter().find(|turn| turn["status"] == "inProgress");
        let input = json!([{"type": "text", "text": request.body().as_str(), "text_elements": []}]);
        let (method, params) = match active {
            Some(turn) => (
                "turn/steer",
                json!({"threadId": thread, "input": input, "expectedTurnId": string(turn, "id")?}),
            ),
            None => (
                "turn/start",
                json!({"threadId": thread, "input": input, "sandboxPolicy": self.sandbox_policy}),
            ),
        };
        let mut provider = vec![
            ("started", vec![u8::from(active.is_none())]),
            ("thread", thread.as_bytes().to_vec()),
        ];
        if active.is_none() {
            let thread_settings = Value::Object(
                [
                    "sandbox",
                    "approvalPolicy",
                    "approvalsReviewer",
                    "activePermissionProfile",
                ]
                .into_iter()
                .filter_map(|key| {
                    resumed
                        .get(key)
                        .map(|value| (key.to_owned(), value.clone()))
                })
                .collect(),
            );
            let mut traces = vec!["settings_record", "model_notice"];
            if thread_settings
                .get("activePermissionProfile")
                .is_some_and(|profile| !profile.is_null())
            {
                traces.push("permission_profile_cleared");
            }
            provider.extend([
                (
                    "thread_settings",
                    serde_json::to_vec(&thread_settings).expect("thread settings JSON"),
                ),
                (
                    "sandbox_override",
                    serde_json::to_vec(&params["sandboxPolicy"]).expect("sandbox policy JSON"),
                ),
                (
                    "expected_traces",
                    serde_json::to_vec(&json!({"basis": self.version.as_str(), "traces": traces}))
                        .expect("expected traces JSON"),
                ),
            ]);
        }
        self.bound(request.binding())?
            .threads
            .entry(thread.to_owned())
            .or_default();
        let accepted = self.transport.request(method, params)?;
        let turn = if active.is_some() {
            string(&accepted, "turnId")?
        } else {
            string(&accepted["turn"], "id")?
        };
        let bound = self.bound(request.binding())?;
        let inbox = bound.threads.get_mut(thread).expect("subscribed above");
        if active.is_none() {
            inbox
                .submitted_turns
                .insert(turn.to_owned(), request.message().clone());
        }
        inbox.dirty = true;
        bound.sent.insert(request.message().clone());
        SubmissionReceipt::try_new(
            request.message().clone(),
            Some(
                ProviderMessageId::try_new(turn.as_bytes())
                    .map_err(|_| PeerFailure::AdapterUnavailable)?,
            ),
            DeliveryDisposition::Accepted,
            self.stamp(),
            OpaqueProviderFields::try_new(provider).expect("distinct provider keys"),
        )
        .map_err(|_| PeerFailure::AdapterUnavailable)
    }

    fn receive(
        &mut self,
        binding: &PeerBindingId,
        after: Option<PeerCursor>,
    ) -> Result<PeerEventStream, PeerFailure> {
        self.bound(binding)?;
        self.notifications()?;
        let threads = self
            .bound(binding)?
            .threads
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for thread in threads {
            self.read_thread(binding, &thread)?;
        }
        Ok(PeerEventStream::new(
            self.bound(binding)?
                .pending
                .iter()
                .filter(|pending| after.is_none_or(|cursor| pending.cursor() > cursor))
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
        let Some(front) = bound.pending.front() else {
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::NoPendingEvent,
            ));
        };
        if front.cursor() != committed.cursor() {
            let reason = PeerAcknowledgeFailure::OutOfOrder {
                expected: front.cursor(),
                actual: committed.cursor(),
            };
            return Err(PeerAcknowledgeError::refused(committed, reason));
        }
        if front != committed.envelope() {
            return Err(PeerAcknowledgeError::refused(
                committed,
                PeerAcknowledgeFailure::EventMismatch,
            ));
        }
        match committed.envelope().event() {
            PeerEvent::Inbound(message)
                if field(message.provider_fields(), "complete") == Some(&[1][..]) =>
            {
                if let (Ok(thread), Some(turn)) = (
                    std::str::from_utf8(message.from().peer().as_bytes()),
                    field(message.provider_fields(), "turn")
                        .and_then(|bytes| std::str::from_utf8(bytes).ok()),
                ) && let Some(inbox) = bound.threads.get_mut(thread)
                {
                    inbox.submitted_turns.remove(turn);
                    inbox.completed.remove(turn);
                }
            }
            PeerEvent::DeliveryChanged { message, .. } => {
                for inbox in bound.threads.values_mut() {
                    inbox.submitted_turns.retain(|turn, submission| {
                        if submission == message {
                            inbox.completed.remove(turn);
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            _ => {}
        }
        bound.pending.pop_front().expect("front inspected");
        Ok(AdmittedPeerEvent::admit(committed))
    }

    fn unbind(&mut self, binding: &PeerBindingId) -> Result<UnbindReceipt, PeerFailure> {
        self.receive(binding, None)?;
        let bound = self.bound(binding)?;
        if !bound.pending.is_empty() {
            return Err(PeerFailure::BindingHasPendingEvents {
                binding: binding.clone(),
                count: bound.pending.len(),
            });
        }
        let address = bound.binding.address().clone();
        let threads = bound.threads.keys().cloned().collect::<Vec<_>>();
        for thread in threads {
            self.transport
                .request("thread/unsubscribe", json!({"threadId": thread}))?;
        }
        self.transport.close();
        self.bound = None;
        Ok(UnbindReceipt::new(binding.clone(), address, self.stamp()))
    }
}

fn inbound_message(
    item: &Value,
    thread: &str,
    binding: &PeerBinding,
    submission: PeerMessageId,
    provider: OpaqueProviderFields,
) -> Result<PeerMessage, PeerFailure> {
    let id = string(item, "id")?;
    let from = PeerAddress::new(
        binding.address().adapter().clone(),
        binding.address().realm().clone(),
        peer_id(thread)?,
    );
    Ok(PeerMessage::external(
        PeerMessageId::try_new(id.as_bytes()).map_err(|_| PeerFailure::AdapterUnavailable)?,
        Some(
            ProviderMessageId::try_new(id.as_bytes())
                .map_err(|_| PeerFailure::AdapterUnavailable)?,
        ),
        from.clone(),
        binding.address().clone(),
        Some(from),
        Some(submission),
        PeerBody::try_new(string(item, "text")?).map_err(|_| PeerFailure::AdapterUnavailable)?,
        provider,
    ))
}

pub(crate) fn fold_resume(resume: &mut BindResume, outcome: &OutcomePayload) {
    resume.recorded(outcome);
    match outcome {
        OutcomePayload::SubmissionReceipt(receipt)
            if field(receipt.provider(), "started") == Some(&[1][..]) =>
        {
            resume
                .submissions
                .entry(receipt.message().clone())
                .or_insert_with(|| (receipt.clone(), None));
        }
        OutcomePayload::PeerAcknowledged(envelope) => match envelope.event() {
            PeerEvent::Inbound(message) => {
                if let Some(submission) = message.correlation() {
                    if field(message.provider_fields(), "complete") == Some(&[1][..]) {
                        resume.submissions.remove(submission);
                    } else if let Some((_, acknowledged)) = resume.submissions.get_mut(submission)
                        && acknowledged
                            .as_ref()
                            .is_none_or(|previous| previous.cursor() < envelope.cursor())
                    {
                        *acknowledged = Some(envelope.clone());
                    }
                }
            }
            PeerEvent::DeliveryChanged { message, .. } => {
                resume.submissions.remove(message);
            }
            _ => {}
        },
        _ => {}
    }
}

fn field<'a>(fields: &'a OpaqueProviderFields, name: &str) -> Option<&'a [u8]> {
    fields
        .iter()
        .find_map(|(key, value)| (key == name).then_some(value))
}

fn peer_id(value: &str) -> Result<PeerId, PeerFailure> {
    PeerId::try_new(value.as_bytes()).map_err(|_| PeerFailure::AdapterUnavailable)
}
fn string<'a>(value: &'a Value, key: &str) -> Result<&'a str, PeerFailure> {
    value[key].as_str().ok_or(PeerFailure::AdapterUnavailable)
}
fn array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], PeerFailure> {
    value[key]
        .as_array()
        .map(Vec::as_slice)
        .ok_or(PeerFailure::AdapterUnavailable)
}
fn optional_string(value: &Value, key: &str) -> Result<Option<String>, PeerFailure> {
    if value[key].is_null() {
        Ok(None)
    } else {
        string(value, key).map(|value| Some(value.to_owned()))
    }
}

