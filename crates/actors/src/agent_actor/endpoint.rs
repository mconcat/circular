//! The peer owns outcome publication and single-envelope receive rearming.
//! The peer owns its binding — its own lifecycle turns bind (`Opened`) and unbind
//! (`Closing`), and a restart's `Interrupted` results make it bind again. The session half
//! answers a restart by the same predicate (`reconnects` in the parent module).
use crate::actor_support::{answer_err, outcome_subject};
use crate::config::{ConfigRejection, PositiveCount, SlotKind};
use crate::{FieldMap, GroundShape, ProductPayload, Shape};
use circular_core::{Boundary, Ceilings, Fields, ObjectValue, PortId, Value};
use circular_runtime::{
    ActorContext, ActorEffect, ActorEffects, ActorInput, ActorTypes, BindingLease, EffectOutcome,
    InboundPolicy, OpaqueProviderFields, OutcomePayload, PeerActorIncarnation, PeerAdapterName,
    PeerAddress, PeerAuthorityBearer, PeerBinding, PeerBindingCapabilities, PeerBindingId,
    PeerBody, PeerCursor, PeerDisplayName, PeerEffect, PeerEffectTerm, PeerEvent,
    PeerEventEnvelope, PeerFailureKind, PeerId, PeerMessage, PeerMessageId, PeerRealmId, PeerStamp,
    ProcessingCause, SendRequest, SubmissionReceipt, classify_effect_failure,
};
use circular_runtime::{Capability, EffectFailure, InterpreterFault};
use std::{collections::BTreeSet, fmt, num::NonZeroUsize};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EndpointConfigError {
    Config(ConfigRejection),
    InvalidRealm,
    InvalidName,
    InvalidInboundPolicy,
    InvalidInboxCapacity,
}
impl fmt::Display for EndpointConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(rejection) => rejection.fmt(f),
            Self::InvalidRealm => f.write_str("invalid peer realm"),
            Self::InvalidName => f.write_str("invalid peer name"),
            Self::InvalidInboundPolicy => f.write_str("invalid peer inbound policy"),
            Self::InvalidInboxCapacity => f.write_str("invalid peer inbox capacity"),
        }
    }
}
impl std::error::Error for EndpointConfigError {}

impl From<ConfigRejection> for EndpointConfigError {
    fn from(rejection: ConfigRejection) -> Self {
        Self::Config(rejection)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct EndpointConfig {
    pub adapter: PeerAdapterName,
    pub realm: PeerRealmId,
    pub name: PeerDisplayName,
    pub inbound_policy: InboundPolicy,
    pub inbox_capacity: NonZeroUsize,
}
impl EndpointConfig {
    pub fn from_value(
        adapter: PeerAdapterName,
        value: &Value,
    ) -> Result<Self, EndpointConfigError> {
        use EndpointConfigError as E;
        let mut fields = Fields::open(value).map_err(ConfigRejection::NotObject)?;
        let keys = ["realm", "name", "inbound_policy", "inbox_capacity"];
        for key in keys {
            fields.skip(key);
        }
        if let Some(unknown) = fields.unknown() {
            return Err(ConfigRejection::Unknown {
                key: unknown.key,
                registered: keys.map(str::to_owned).into(),
            }
            .into());
        }
        let raw = |name: &'static str| {
            value
                .as_object()
                .and_then(|o| o.get(name))
                .ok_or(ConfigRejection::Missing(name))
        };
        let realm = raw("realm")?.as_str().ok_or(E::InvalidRealm)?;
        PeerDisplayName::try_new(realm).map_err(|_| E::InvalidRealm)?;
        let realm = PeerRealmId::try_new(realm.as_bytes()).map_err(|_| E::InvalidRealm)?;
        let name = raw("name")?.as_str().ok_or(E::InvalidName)?;
        let name = PeerDisplayName::try_new(name).map_err(|_| E::InvalidName)?;
        let inbound_policy =
            parse_inbound_policy(raw("inbound_policy")?).ok_or(E::InvalidInboundPolicy)?;
        let inbox_capacity = usize::try_from(
            PositiveCount
                .decode(raw("inbox_capacity")?)
                .map_err(|error| ConfigRejection::Slot {
                    slot: "inbox_capacity",
                    error,
                })?
                .get(),
        )
        .ok()
        .and_then(NonZeroUsize::new)
        .ok_or(E::InvalidInboxCapacity)?;
        Ok(Self {
            adapter,
            realm,
            name,
            inbound_policy,
            inbox_capacity,
        })
    }
}

fn parse_inbound_policy(value: &Value) -> Option<InboundPolicy> {
    let mut policy = Fields::open(value).ok()?;
    let any_known_peer = policy.take("any_known_peer");
    let exact = policy.take("exact");
    policy.finish().ok()?;
    match (any_known_peer, exact) {
        (Some(Value::Bool(true)), None) => Some(InboundPolicy::AnyKnownPeer),
        (None, Some(Value::Array(entries))) => {
            let mut addresses = BTreeSet::new();
            for entry in entries {
                if !addresses.insert(parse_address(entry)?) {
                    return None;
                }
            }
            Some(InboundPolicy::Exact(addresses))
        }
        _ => None,
    }
}

fn parse_address(value: &Value) -> Option<PeerAddress> {
    let mut address = Fields::open(value).ok()?;
    let adapter: String = address.required("adapter").ok()?;
    let realm: String = address.required("realm").ok()?;
    let peer: String = address.required("peer").ok()?;
    address.finish().ok()?;
    Some(PeerAddress::new(
        PeerAdapterName::try_new(adapter).ok()?,
        PeerRealmId::try_new(realm.as_bytes()).ok()?,
        PeerId::try_new(peer.as_bytes()).ok()?,
    ))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BindingPhase {
    Binding,
    Bound { binding: PeerBinding },
    Unbinding { binding: PeerBinding },
    Unbound,
}

pub(super) struct BindingState {
    config: EndpointConfig,
    state: BindingPhase,
    next_message: u64,
    cursor: Option<PeerCursor>,
    failed_at: Option<circular_core::RecordedInstant>,
    waiting: u32,
    closing: bool,
    bind_pending: bool,
    receive_pending: bool,
    unbind_pending: bool,
    close_failure: Option<circular_runtime::EffectFailure>,
    interrupted_ack: Option<(Option<PeerCursor>, PeerEventEnvelope)>,
}

impl BindingState {
    fn rearm(
        &mut self,
        grants: &(impl PeerAuthorityBearer + ?Sized),
    ) -> ActorEffects<ProductPayload> {
        self.rearm_after(grants, self.cursor)
    }

    fn rearm_after(
        &mut self,
        grants: &(impl PeerAuthorityBearer + ?Sized),
        after: Option<PeerCursor>,
    ) -> ActorEffects<ProductPayload> {
        if self.receive_pending
            || (self.closing && matches!(self.state, BindingPhase::Bound { .. }))
        {
            return ActorEffects::empty();
        }
        let (BindingPhase::Bound { binding, .. } | BindingPhase::Unbinding { binding }) =
            &self.state
        else {
            return ActorEffects::empty();
        };
        let Some(grant) = grants.peer_receive_authority() else {
            return denied(Capability::PeerReceive);
        };
        let effect = ActorEffect::Peer(PeerEffect::Receive {
            grant,
            binding: binding.id().clone(),
            after,
        });
        self.waiting += 1;
        self.receive_pending = true;
        ActorEffects::singleton(effect)
    }

    fn bind<R: circular_core::StreamIdentity, G: PeerAuthorityBearer + ?Sized>(
        &mut self,
        context: &ActorContext<'_, R, G>,
    ) -> ActorEffects<ProductPayload> {
        self.state = BindingPhase::Binding;
        self.cursor = None;
        self.failed_at = None;
        self.receive_pending = false;
        let grants = context.grants();
        let Some(advertise) = grants.peer_advertise_authority() else {
            return denied(Capability::PeerAdvertise);
        };
        let Some(receive) = grants.peer_receive_authority() else {
            return denied(Capability::PeerReceive);
        };
        self.bind_pending = true;
        let actor = peer_incarnation(context);
        let request = circular_runtime::BindRequest::new(
            self.config.adapter.clone(),
            actor,
            self.config.realm.clone(),
            Some(self.config.name.clone()),
            self.config.inbound_policy.clone(),
            self.config.inbox_capacity,
        );
        ActorEffects::singleton(ActorEffect::Peer(PeerEffect::Bind {
            advertise,
            receive,
            request,
        }))
    }

    fn unbind(
        &mut self,
        binding: PeerBinding,
        grants: &(impl PeerAuthorityBearer + ?Sized),
    ) -> ActorEffects<ProductPayload> {
        if self.unbind_pending {
            return ActorEffects::empty();
        }
        let Some(grant) = grants.peer_advertise_authority() else {
            return denied(Capability::PeerAdvertise);
        };
        self.unbind_pending = true;
        let effect = ActorEffect::Peer(PeerEffect::Unbind {
            grant,
            binding: binding.id().clone(),
        });
        self.state = BindingPhase::Unbinding { binding };
        self.waiting += 1;
        ActorEffects::singleton(effect)
    }

    fn receive(
        &mut self,
        envelope: &PeerEventEnvelope,
        grants: &(impl PeerAuthorityBearer + ?Sized),
    ) -> ActorEffects<ProductPayload> {
        let (binding, bound) = match &self.state {
            BindingPhase::Bound { binding, .. } => (binding.clone(), true),
            BindingPhase::Unbinding { binding } => (binding.clone(), false),
            BindingPhase::Binding | BindingPhase::Unbound => {
                return stale();
            }
        };
        if envelope.binding() != binding.id()
            || self
                .cursor
                .is_some_and(|cursor| envelope.cursor() <= cursor)
        {
            return stale();
        }
        let effects = match envelope.event() {
            PeerEvent::Inbound(message) => {
                if message.to() != binding.address() {
                    return stale();
                }
                emit("message", message_value(message))
            }
            PeerEvent::DeliveryChanged { message, state } => emit(
                "delivery",
                obj([
                    ("message", Value::Bytes(message.as_bytes().to_vec())),
                    ("state", Value::string(state.as_str())),
                ]),
            ),
            PeerEvent::BindingStateChanged {
                binding: changed, ..
            } => {
                if changed != binding.id() {
                    return stale();
                }
                ActorEffects::empty()
            }
            PeerEvent::AdapterDiagnostic(_) => ActorEffects::empty(),
        };
        self.cursor = Some(envelope.cursor());
        if bound && !self.closing {
            effects.concat(self.rearm(grants))
        } else {
            effects.concat(self.unbind(binding, grants))
        }
    }
}

fn message_value(message: &PeerMessage) -> Value {
    obj([
        ("id", Value::Bytes(message.id().as_bytes().to_vec())),
        (
            "provider_id",
            message
                .provider_id()
                .map_or(Value::Null, |id| Value::Bytes(id.as_bytes().to_vec())),
        ),
        ("from", address_value(message.from())),
        ("to", address_value(message.to())),
        (
            "reply_to",
            message.reply_to().map_or(Value::Null, address_value),
        ),
        (
            "correlation",
            message
                .correlation()
                .map_or(Value::Null, |id| Value::Bytes(id.as_bytes().to_vec())),
        ),
        ("body", Value::string(message.body().as_str())),
        ("provenance", Value::string(message.provenance().as_str())),
        (
            "provider_fields",
            Value::object(
                message
                    .provider_fields()
                    .iter()
                    .map(|(key, value)| (key, Value::Bytes(value.to_vec()))),
            )
            .expect("provider fields are unique"),
        ),
    ])
}

fn port(name: &str) -> PortId {
    PortId::try_new(name).expect("peer fixed port")
}
fn refused(cause: ProcessingCause) -> ActorEffects<ProductPayload> {
    ActorEffects::reject(outcome_subject(), cause)
}
fn denied(capability: Capability) -> ActorEffects<ProductPayload> {
    refused(classify_effect_failure(EffectFailure::ParameterDenied {
        capability,
    }))
}
fn stale() -> ActorEffects<ProductPayload> {
    refused(ProcessingCause::EffectFailed(EffectFailure::Peer(
        PeerFailureKind::BindingStale,
    )))
}
fn payload(value: Value) -> ProductPayload {
    ProductPayload::new(
        GroundShape::try_new(Shape::Object {
            fields: FieldMap::try_new(vec![]).expect("empty field map"),
            open: true,
        })
        .expect("peer OpenObject"),
        value,
    )
}
fn emit(name: &str, value: Value) -> ActorEffects<ProductPayload> {
    ActorEffects::emit(port(name), payload(value))
}
fn obj<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::object(fields).expect("peer runtime field names are distinct")
}
fn object(value: &Value) -> Option<&ObjectValue> {
    match value {
        Value::Object(o) => Some(o),
        _ => None,
    }
}
fn string_field<'a>(o: &'a ObjectValue, key: &str) -> Option<&'a str> {
    o.get(key)?.as_str()
}
fn bytes(value: &Value) -> Option<&[u8]> {
    match value {
        Value::Bytes(b) => Some(b),
        _ => None,
    }
}
fn uint(value: &Value) -> Option<u64> {
    match value {
        Value::UInt(n) => Some(*n),
        _ => None,
    }
}
fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(b) => Some(*b),
        _ => None,
    }
}
fn address_value(a: &PeerAddress) -> Value {
    obj([
        ("adapter", Value::string(a.adapter().as_str())),
        ("realm", Value::Bytes(a.realm().as_bytes().to_vec())),
        ("peer", Value::Bytes(a.peer().as_bytes().to_vec())),
    ])
}
fn read_address(value: &Value) -> Option<PeerAddress> {
    let o = object(value)?;
    Some(PeerAddress::new(
        PeerAdapterName::try_new(string_field(o, "adapter")?).ok()?,
        PeerRealmId::try_new(bytes(o.get("realm")?)?).ok()?,
        PeerId::try_new(bytes(o.get("peer")?)?).ok()?,
    ))
}

fn incarnation_bytes(binding: &PeerBinding) -> &[u8] {
    binding.actor().incarnation()
}
fn peer_incarnation<R: circular_core::StreamIdentity, G: ?Sized>(
    context: &ActorContext<'_, R, G>,
) -> PeerActorIncarnation {
    let ceilings = Ceilings::for_boundary(Boundary::Identity);
    let actor = circular_core::encode(
        &circular_runtime::product_identity::actor_value(context.id())
            .expect("a standing actor's key is a product identity"),
        ceilings,
    )
    .expect("an actor identity fits the identity ceilings");
    let generations = Value::Array(
        context
            .incarnation()
            .generations()
            .iter()
            .map(|generation| Value::UInt(generation.get()))
            .collect(),
    );
    let incarnation = circular_core::encode(&generations, ceilings)
        .expect("incarnation generations fit the identity ceilings");
    PeerActorIncarnation::try_new(actor, incarnation)
        .expect("an encoded actor identity is a peer incarnation")
}
fn send_request(value: &Value, binding: &PeerBinding, counter: u64) -> Option<SendRequest> {
    let o = object(value)?;
    let target = read_address(o.get("target")?)?;
    let body = PeerBody::try_new(string_field(o, "body")?).ok()?;
    let correlation = match o.get("correlation") {
        None => None,
        Some(v) => Some(PeerMessageId::try_new(bytes(v)?).ok()?),
    };
    let provider_fields = match o.get("provider_fields") {
        None => OpaqueProviderFields::empty(),
        Some(v) => OpaqueProviderFields::try_new(
            object(v)?
                .iter()
                .map(|(key, value)| Some((key, bytes(value)?)))
                .collect::<Option<Vec<_>>>()?,
        )
        .ok()?,
    };
    let message = circular_core::encode(
        &Value::Array(vec![
            Value::Bytes(incarnation_bytes(binding).to_vec()),
            Value::UInt(counter),
        ]),
        Ceilings::for_boundary(Boundary::Identity),
    )
    .ok()?;
    Some(SendRequest::new(
        binding.id().clone(),
        PeerMessageId::try_new(message).ok()?,
        target,
        body,
        correlation,
        provider_fields,
    ))
}

fn binding_value(b: &PeerBinding) -> Value {
    obj([
        ("id", Value::Bytes(b.id().as_bytes().to_vec())),
        (
            "actor",
            obj([
                ("actor", Value::Bytes(b.actor().actor().to_vec())),
                (
                    "incarnation",
                    Value::Bytes(b.actor().incarnation().to_vec()),
                ),
            ]),
        ),
        ("address", address_value(b.address())),
        ("effective_name", Value::string(b.effective_name().as_str())),
        (
            "lease",
            match b.lease() {
                BindingLease::Process => Value::string("process"),
                BindingLease::Until(until) => obj([("until", Value::UInt(until.get()))]),
            },
        ),
        (
            "capabilities",
            obj([
                ("receive_text", Value::Bool(b.capabilities().receive_text())),
                ("provider_ack", Value::Bool(b.capabilities().provider_ack())),
            ]),
        ),
    ])
}
fn read_binding(value: &Value) -> Option<PeerBinding> {
    let o = object(value)?;
    let actor = object(o.get("actor")?)?;
    let caps = object(o.get("capabilities")?)?;
    let lease = match o.get("lease")? {
        Value::String(s) if s == "process" => BindingLease::Process,
        v => BindingLease::Until(PeerStamp::new(uint(object(v)?.get("until")?)?)),
    };
    Some(PeerBinding::new(
        PeerBindingId::try_new(bytes(o.get("id")?)?).ok()?,
        PeerActorIncarnation::try_new(
            bytes(actor.get("actor")?)?,
            bytes(actor.get("incarnation")?)?,
        )
        .ok()?,
        read_address(o.get("address")?)?,
        PeerDisplayName::try_new(string_field(o, "effective_name")?).ok()?,
        lease,
        PeerBindingCapabilities::new(
            boolean(caps.get("receive_text")?)?,
            boolean(caps.get("provider_ack")?)?,
        ),
    ))
}
fn receipt_value(r: &SubmissionReceipt) -> Value {
    obj([
        ("message", Value::Bytes(r.message().as_bytes().to_vec())),
        (
            "provider_id",
            r.provider_id()
                .map_or(Value::Null, |id| Value::Bytes(id.as_bytes().to_vec())),
        ),
        ("disposition", Value::string(r.disposition().as_str())),
        ("accepted_at", Value::UInt(r.accepted_at().get())),
    ])
}

impl BindingState {
    pub(super) fn accepts(&self, inlet: &PortId) -> bool {
        inlet != &port("send") || matches!(self.state, BindingPhase::Bound { .. })
    }

    pub(super) fn on_event<T>(
        &mut self,
        input: &ActorInput<T::Event>,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload>
    where
        T: ActorTypes<Payload = ProductPayload>,
        T::Grants: PeerAuthorityBearer,
    {
        let inlet = input.inlet();
        if inlet != &port("send") {
            return ActorEffects::reject(
                input.payload::<T>().clone(),
                ProcessingCause::InputOutOfDomain,
            );
        }
        let BindingPhase::Bound { binding, .. } = &self.state else {
            unreachable!("accepts holds send until the binding stands");
        };
        let received = input.payload::<T>();
        let Some(grant) = context.grants().peer_send_authority() else {
            return answer_err(
                "delivery",
                received.clone(),
                classify_effect_failure(EffectFailure::ParameterDenied {
                    capability: Capability::PeerSend,
                }),
            );
        };
        let next = self
            .next_message
            .checked_add(1)
            .expect("the message counter of one incarnation does not reach u64::MAX");
        let Some(request) = send_request(received.value(), binding, self.next_message) else {
            return answer_err(
                "delivery",
                received.clone(),
                ProcessingCause::InputOutOfDomain,
            );
        };
        if request.target().adapter() != &self.config.adapter
            || request.target().realm() != &self.config.realm
        {
            return answer_err(
                "delivery",
                received.clone(),
                ProcessingCause::InputOutOfDomain,
            );
        }
        self.next_message = next;
        self.waiting += 1;
        ActorEffects::singleton(ActorEffect::Peer(PeerEffect::Send { grant, request }))
    }

    pub(super) fn on_outcome<T>(
        &mut self,
        outcome: &EffectOutcome<T::EffectId>,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload>
    where
        T: ActorTypes<Payload = ProductPayload>,
        T::Grants: PeerAuthorityBearer,
    {
        let Some(circular_runtime::EffectTerm::Peer(term)) = context.effect() else {
            return refused(ProcessingCause::OutcomeUnclaimed);
        };
        if !matches!(term, PeerEffectTerm::Bind(_)) {
            self.waiting = self.waiting.saturating_sub(1);
        }
        let result = outcome.result();
        let answered = matches!(term, PeerEffectTerm::Send(_));
        let effects = answer(term, result).concat(self.settle(term, result, answered, context));
        if self.closing
            && self.waiting <= u32::from(self.receive_pending)
            && let BindingPhase::Bound { binding, .. } = &self.state
        {
            effects.concat(self.unbind(binding.clone(), context.grants()))
        } else {
            effects
        }
    }

    fn settle<R: circular_core::StreamIdentity, G: PeerAuthorityBearer + ?Sized>(
        &mut self,
        term: &PeerEffectTerm,
        result: &Result<OutcomePayload, EffectFailure>,
        answered: bool,
        context: &ActorContext<'_, R, G>,
    ) -> ActorEffects<ProductPayload> {
        let bind = matches!(term, PeerEffectTerm::Bind(_));
        if bind {
            self.bind_pending = false;
        }
        match (term, result) {
            (PeerEffectTerm::Bind(_), Ok(OutcomePayload::PeerBinding(b))) => {
                let interrupted = self.interrupted_ack.take();
                if b.effective_name() != &self.config.name {
                    return refused(ProcessingCause::EffectFailed(EffectFailure::Peer(
                        PeerFailureKind::NameConflict,
                    )))
                    .concat(self.unbind(b.clone(), context.grants()));
                }
                if !matches!(self.state, BindingPhase::Binding) {
                    return self.unbind(b.clone(), context.grants());
                }
                self.state = BindingPhase::Bound { binding: b.clone() };
                self.failed_at = None;
                if let Some((prior_cursor, envelope)) = interrupted
                    && b.id() == envelope.binding()
                {
                    self.cursor = prior_cursor;
                    let Some(grant) = context.grants().peer_receive_authority() else {
                        return denied(Capability::PeerReceive);
                    };
                    self.waiting += 1;
                    return ActorEffects::singleton(ActorEffect::Peer(PeerEffect::Acknowledge {
                        grant,
                        envelope,
                    }));
                }
                if self.closing {
                    return self.unbind(b.clone(), context.grants());
                }
                self.cursor = None;
                self.rearm(context.grants())
            }
            (PeerEffectTerm::Receive { .. }, Ok(OutcomePayload::PeerEnvelope(envelope))) => {
                self.receive_pending = false;
                let Some(grant) = context.grants().peer_receive_authority() else {
                    return denied(Capability::PeerReceive);
                };
                self.waiting += 1;
                ActorEffects::singleton(ActorEffect::Peer(PeerEffect::Acknowledge {
                    grant,
                    envelope: envelope.clone(),
                }))
            }
            (PeerEffectTerm::Acknowledge(_), Ok(OutcomePayload::PeerAcknowledged(envelope))) => {
                self.receive(envelope, context.grants())
            }
            (PeerEffectTerm::Unbind(_), Ok(OutcomePayload::UnbindReceipt(_))) => {
                self.unbind_pending = false;
                if self.interrupted_ack.is_none()
                    && matches!(self.state, BindingPhase::Unbinding { .. })
                {
                    self.state = BindingPhase::Unbound;
                    self.cursor = None;
                    if !self.closing {
                        self.failed_at = Some(
                            context
                                .recorded_instant()
                                .unwrap_or(circular_core::RecordedInstant::from_millis(0)),
                        );
                    }
                }
                ActorEffects::empty()
            }
            (PeerEffectTerm::Send(_), Ok(OutcomePayload::SubmissionReceipt(_))) => {
                ActorEffects::empty()
            }
            (_, Ok(_)) if answered => ActorEffects::empty(),
            (_, Ok(_)) => refused(ProcessingCause::InputOutOfDomain),
            (_, Err(EffectFailure::Peer(PeerFailureKind::BindingHasPendingEvents)))
                if self.closing =>
            {
                self.unbind_pending = false;
                if self.waiting == 0 {
                    self.rearm(context.grants())
                } else {
                    ActorEffects::empty()
                }
            }
            (PeerEffectTerm::Acknowledge(envelope), result)
                if (super::reconnects(result, false)
                    || matches!(
                        result,
                        Err(EffectFailure::PeerAcknowledgement(
                            PeerFailureKind::BindingNotFound | PeerFailureKind::BindingStale
                        ))
                    ))
                    && (matches!(&self.state, BindingPhase::Bound { binding } | BindingPhase::Unbinding { binding } if binding.id() == envelope.binding())
                        || self.bind_pending) =>
            {
                self.interrupted_ack = Some((self.cursor, envelope.clone()));
                if self.bind_pending {
                    ActorEffects::empty()
                } else {
                    self.bind(context)
                }
            }
            (PeerEffectTerm::Bind(_), result)
                if self.interrupted_ack.is_some() && super::reconnects(result, false) =>
            {
                self.bind(context)
            }
            (_, Err(EffectFailure::InterpreterFault(InterpreterFault::Interrupted)))
                if self.closing =>
            {
                if matches!(term, PeerEffectTerm::Unbind(_)) {
                    self.unbind_pending = false;
                }
                if matches!(term, PeerEffectTerm::Receive { .. }) {
                    self.receive_pending = false;
                }
                if self.waiting == 0
                    && self.interrupted_ack.is_none()
                    && !self.bind_pending
                    && !matches!(self.state, BindingPhase::Bound { .. })
                {
                    self.state = BindingPhase::Unbound;
                    self.cursor = None;
                }
                ActorEffects::empty()
            }
            (PeerEffectTerm::Bind(_), Err(EffectFailure::TransportUnreached))
                if self.closing
                    && matches!(self.state, BindingPhase::Binding)
                    && self.interrupted_ack.is_none() =>
            {
                self.state = BindingPhase::Unbound;
                self.cursor = None;
                ActorEffects::empty()
            }
            (
                PeerEffectTerm::Unbind(_),
                Err(
                    EffectFailure::TransportUnreached
                    | EffectFailure::Peer(
                        PeerFailureKind::BindingNotFound | PeerFailureKind::BindingStale,
                    ),
                ),
            ) if self.closing && self.interrupted_ack.is_none() => {
                self.unbind_pending = false;
                if self.waiting == 0 && !self.bind_pending {
                    self.state = BindingPhase::Unbound;
                    self.cursor = None;
                }
                ActorEffects::empty()
            }
            (_, Err(failure)) if self.closing => {
                self.close_failure = Some(failure.clone());
                ActorEffects::empty()
            }
            (_, result) if super::reconnects(result, self.closing) => match &self.state {
                BindingPhase::Bound { .. } => self.bind(context),
                BindingPhase::Binding if bind => self.bind(context),
                BindingPhase::Unbinding { .. } => {
                    self.state = BindingPhase::Unbound;
                    self.cursor = None;
                    ActorEffects::empty()
                }
                BindingPhase::Binding | BindingPhase::Unbound => ActorEffects::empty(),
            },
            (PeerEffectTerm::Acknowledge(envelope), Err(EffectFailure::PeerAcknowledgement(_))) => {
                if matches!(&self.state, BindingPhase::Bound { binding } if binding.id() == envelope.binding())
                {
                    self.rearm(context.grants())
                } else {
                    ActorEffects::empty()
                }
            }
            (
                _,
                Err(EffectFailure::Peer(
                    PeerFailureKind::BindingNotFound | PeerFailureKind::BindingStale,
                )),
            ) if matches!(self.state, BindingPhase::Bound { .. }) => self.bind(context),
            (
                PeerEffectTerm::Receive { binding, .. },
                Err(EffectFailure::Peer(PeerFailureKind::AdapterUnavailable)),
            ) if matches!(&self.state, BindingPhase::Bound { binding: current } if current.id() == binding) =>
            {
                self.receive_pending = false;
                self.state = BindingPhase::Unbound;
                self.failed_at = Some(
                    context
                        .recorded_instant()
                        .unwrap_or(circular_core::RecordedInstant::from_millis(0)),
                );
                ActorEffects::empty()
            }
            (_, Err(_)) => {
                if bind && matches!(self.state, BindingPhase::Binding) {
                    self.state = BindingPhase::Unbound;
                    self.cursor = None;
                    self.failed_at = Some(
                        context
                            .recorded_instant()
                            .unwrap_or(circular_core::RecordedInstant::from_millis(0)),
                    );
                }
                ActorEffects::empty()
            }
        }
    }

    pub(super) fn on_lifecycle<T>(
        &mut self,
        life: circular_runtime::ActorLifecycle,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload>
    where
        T: ActorTypes<Payload = ProductPayload>,
        T::Grants: PeerAuthorityBearer,
    {
        match life {
            circular_runtime::ActorLifecycle::Opened => {
                self.closing = false;
                self.close_failure = None;
                if matches!(self.state, BindingPhase::Unbound)
                    || (matches!(self.state, BindingPhase::Binding) && !self.bind_pending)
                {
                    self.bind(context)
                } else {
                    ActorEffects::empty()
                }
            }
            circular_runtime::ActorLifecycle::Closing
            | circular_runtime::ActorLifecycle::Replacing => {
                self.closing = true;
                match &self.state {
                    BindingPhase::Bound { binding, .. } => {
                        if self.waiting > u32::from(self.receive_pending) {
                            return ActorEffects::empty();
                        }
                        let binding = binding.clone();
                        self.unbind(binding, context.grants())
                    }
                    BindingPhase::Unbound if self.interrupted_ack.is_some() => self.bind(context),
                    BindingPhase::Binding
                    | BindingPhase::Unbinding { .. }
                    | BindingPhase::Unbound => ActorEffects::empty(),
                }
            }
        }
    }
}
fn answer(
    term: &PeerEffectTerm,
    result: &Result<OutcomePayload, EffectFailure>,
) -> ActorEffects<ProductPayload> {
    let outlet = match term {
        PeerEffectTerm::Send(_) => "delivery",
        _ => return ActorEffects::empty(),
    };
    match (term, result) {
        (PeerEffectTerm::Send(_), Ok(OutcomePayload::SubmissionReceipt(r))) => {
            emit(outlet, receipt_value(r))
        }
        (_, Ok(_)) => answer_err(outlet, outcome_subject(), ProcessingCause::InputOutOfDomain),
        (_, Err(failure)) => answer_err(
            outlet,
            outcome_subject(),
            classify_effect_failure(failure.clone()),
        ),
    }
}

fn state_value(
    state: &BindingPhase,
    next_message: u64,
    cursor: Option<PeerCursor>,
    failed_at: Option<circular_core::RecordedInstant>,
    bind_pending: bool,
) -> Value {
    let (tag, binding) = match state {
        BindingPhase::Binding => ("binding", Value::Null),
        BindingPhase::Bound { binding } => ("bound", binding_value(binding)),
        BindingPhase::Unbinding { binding } => ("unbinding", binding_value(binding)),
        BindingPhase::Unbound => ("unbound", Value::Null),
    };
    Value::Array(vec![
        Value::string(tag),
        binding,
        Value::UInt(next_message),
        cursor.map_or(Value::Null, |cursor| Value::UInt(cursor.get())),
        failed_at.map_or(Value::Null, |at| Value::UInt(at.millis())),
        Value::Bool(bind_pending),
    ])
}
fn read_state(
    value: &Value,
) -> Option<(
    BindingPhase,
    u64,
    Option<PeerCursor>,
    Option<circular_core::RecordedInstant>,
    bool,
)> {
    let Value::Array(fields) = value else {
        return None;
    };
    let [
        Value::String(tag),
        binding,
        Value::UInt(next_message),
        cursor,
        failed_at,
        Value::Bool(bind_pending),
    ] = fields.as_slice()
    else {
        return None;
    };
    let cursor = match cursor {
        Value::Null => None,
        Value::UInt(value) => Some(PeerCursor::new(*value)),
        _ => return None,
    };
    let failed_at = match failed_at {
        Value::Null => None,
        Value::UInt(millis) => Some(circular_core::RecordedInstant::from_millis(*millis)),
        _ => return None,
    };
    let state = match tag.as_str() {
        "binding" => BindingPhase::Binding,
        "unbound" => BindingPhase::Unbound,
        "unbinding" => BindingPhase::Unbinding {
            binding: read_binding(binding)?,
        },
        "bound" => BindingPhase::Bound {
            binding: read_binding(binding)?,
        },
        _ => return None,
    };
    if !matches!(state, BindingPhase::Unbound) && failed_at.is_some() {
        return None;
    }
    if !matches!(state, BindingPhase::Binding) && *bind_pending {
        return None;
    }
    (state_value(&state, *next_message, cursor, failed_at, *bind_pending) == *value).then_some((
        state,
        *next_message,
        cursor,
        failed_at,
        *bind_pending,
    ))
}

impl BindingState {
    pub(super) fn new(config: EndpointConfig) -> Self {
        Self {
            config,
            state: BindingPhase::Binding,
            next_message: 0,
            cursor: None,
            failed_at: None,
            waiting: 0,
            closing: false,
            bind_pending: false,
            receive_pending: false,
            unbind_pending: false,
            close_failure: None,
            interrupted_ack: None,
        }
    }
    pub(super) fn waiting(
        &self,
    ) -> Option<(
        circular_protocol::actor_events::ActorHealthReason,
        circular_core::RecordedInstant,
    )> {
        if self.closing || !matches!(self.state, BindingPhase::Unbound) {
            return None;
        }
        self.failed_at.map(|since| {
            (
                circular_protocol::actor_events::ActorHealthReason {
                    code: circular_protocol::actor_events::ActorHealthReasonCode::EndpointUnbound,
                    detail: Value::Null,
                },
                since,
            )
        })
    }
    pub(super) fn close_status(&self) -> Result<bool, circular_runtime::EffectFailure> {
        if let Some(failure) = &self.close_failure {
            return Err(failure.clone());
        }
        Ok(!self.closing || matches!(self.state, BindingPhase::Unbound))
    }
    pub(super) fn state_value(&self) -> Value {
        state_value(
            &self.state,
            self.next_message,
            self.cursor,
            self.failed_at,
            self.bind_pending,
        )
    }
    pub(super) fn restore_value(&mut self, value: &Value) -> Option<()> {
        let (state, next_message, cursor, failed_at, bind_pending) = read_state(value)?;
        self.state = state;
        self.next_message = next_message;
        self.cursor = cursor;
        self.failed_at = failed_at;
        self.waiting = 0;
        self.closing = false;
        self.bind_pending = bind_pending;
        self.receive_pending = false;
        self.unbind_pending = false;
        self.close_failure = None;
        self.interrupted_ack = None;
        Some(())
    }
}

