//! The owner socket's sole command entry is the existing SessionAdmission.
use super::super::session_policy::{
    DaemonEstablishmentPolicy, DaemonScope, DaemonSessionRegistry, SessionDecodeRejection,
    SessionPolicyError,
};
use super::*;
use circular_actors::FailureDetail;
use circular_protocol::{self as p, declaration_payload as w};
use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug)]
pub(super) enum HelloGateFailure {
    UnexpectedHello,
    ProtocolVersionMismatch,
    IncompleteFeatures,
    OwnerLocalRequired,
    EntropyUnavailable,
    GrantedUnrequestedRole,
    RoleInsufficient,
    Unresolved,
    /// The target site did not open; the number is its failure's.
    Refused(RejectionReason),
}
impl HelloGateFailure {
    const fn reason(self) -> RejectionReason {
        match self {
            Self::UnexpectedHello => RejectionReason::UnexpectedHello,
            Self::ProtocolVersionMismatch => RejectionReason::ProtocolVersionMismatch,
            Self::IncompleteFeatures => RejectionReason::IncompleteFeatures,
            Self::OwnerLocalRequired => RejectionReason::OwnerLocalRequired,
            Self::EntropyUnavailable => RejectionReason::EntropyUnavailable,
            Self::GrantedUnrequestedRole => RejectionReason::GrantedUnrequestedRole,
            Self::RoleInsufficient => RejectionReason::RoleInsufficient,
            Self::Unresolved => RejectionReason::Unresolved,
            Self::Refused(reason) => reason,
        }
    }

    fn rejection(self) -> w::Rejected {
        let reason = self.reason();
        let partition = p::Partition::SessionMechanics;
        match self {
            Self::Unresolved => reason
                .reject(
                    partition,
                    "this state directory has no pipeline with that ProjectId",
                )
                .at(FailureDetail::SESSION_POLICY_UNRESOLVED.to_value()),
            _ => reason.reject(partition, reason.message()),
        }
    }
}
fn answer_rejection(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    rejected: w::Rejected,
) -> Result<(), circular_transport::SessionIoError> {
    answer_with(
        stream,
        header,
        result_verb(header.verb()),
        CommandResult::Rejected(rejected),
    )
}
pub(super) fn answer_hello_rejection(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    failure: HelloGateFailure,
) -> Result<(), circular_transport::SessionIoError> {
    answer_rejection(stream, header, failure.rejection())
}
fn policy_error(error: SessionPolicyError) -> HelloGateFailure {
    match error {
        SessionPolicyError::OwnerLocalRequired => HelloGateFailure::OwnerLocalRequired,
        SessionPolicyError::EntropyUnavailable => HelloGateFailure::EntropyUnavailable,
        SessionPolicyError::RoleInsufficient => HelloGateFailure::RoleInsufficient,
        SessionPolicyError::Unresolved => HelloGateFailure::Unresolved,
        SessionPolicyError::Refused(reason) => HelloGateFailure::Refused(reason),
    }
}
fn handshake_error(error: p::EstablishmentRejection<SessionPolicyError>) -> HelloGateFailure {
    match error {
        p::EstablishmentRejection::ProtocolVersionMismatch => {
            HelloGateFailure::ProtocolVersionMismatch
        }
        p::EstablishmentRejection::IncompleteClientFeatures(_) => {
            HelloGateFailure::IncompleteFeatures
        }
        p::EstablishmentRejection::RolePolicy(e) | p::EstablishmentRejection::TokenIssue(e) => {
            policy_error(e)
        }
        p::EstablishmentRejection::GrantedUnrequestedRole => {
            HelloGateFailure::GrantedUnrequestedRole
        }
    }
}

pub(super) struct Request {
    header: EnvelopeHeader,
    canonical_payload: Vec<u8>,
}

pub(super) struct State<'a, S> {
    pub push: S,
    pub request: Option<Request>,
    pub hands: Option<Hands>,
    resolve: Option<Resolver<'a>>,
    pub diagnostics: Output,
    output: Result<(), SessionIoError>,
    pub subscriptions: Subscriptions,
    pub queries: OpenQueries,
    pending_keys: ports::PendingKeys,
    pub correlations: p::LiveCorrelations,
    pub lenses: Lenses,
    pub wake: Arc<engine::wake::Wake>,
    pub registry: Arc<Mutex<DaemonSessionRegistry>>,
}
impl<'a, S> State<'a, S> {
    pub(super) fn stand(
        push: S,
        resolve: Resolver<'a>,
        registry: Arc<Mutex<DaemonSessionRegistry>>,
        diagnostics: Output,
    ) -> std::io::Result<Self> {
        let wake = Arc::new(engine::wake::Wake::new()?);

        Ok(Self {
            push,
            request: None,
            hands: None,
            resolve: Some(resolve),
            diagnostics,
            output: Ok(()),
            subscriptions: Subscriptions::default(),
            queries: OpenQueries::default(),
            pending_keys: Default::default(),
            correlations: p::LiveCorrelations::default(),
            lenses: Lenses::default(),
            wake,
            registry,
        })
    }
}
pub(super) struct Registry;
pub(super) struct Handler<'a, S>(Rc<RefCell<State<'a, S>>>);
pub(super) type Gate<'a, S> =
    p::SessionAdmission<domain::Domain, Registry, DaemonEstablishmentPolicy<'a>, Handler<'a, S>>;

impl p::AdmissionRegistry<domain::Domain> for Registry {
    fn registration(
        &self,
        payload: &domain::Payload,
    ) -> Result<p::KindRegistrationOf<domain::Domain>, p::KindRegistrationError> {
        use p::KindRegistration as K;
        use p::SessionPayload as P;
        match payload {
            P::Goodbye => Ok(K::goodbye(0)),
            P::Declaration(edit) => Ok(K::declaration(edit.scope.clone(), 0)),
            P::Query(query) => K::query(QueryVerb::Query, 0).map(|k| {
                k.with_target(
                    crate::daemon::query_catalog::registration(query.name())
                        .map_or(p::TargetRequirement::Either, |r| r.target()),
                )
            }),
            P::QueryClose => K::query(QueryVerb::QueryClose, 0),
            P::Subscribe(s) => K::subscription(SubscriptionVerb::Subscribe, 0).map(|k| {
                k.with_target(
                    crate::daemon::subscription_catalog::resolve(&s.target().target)
                        .map_or(p::TargetRequirement::Either, |r| r.session_target()),
                )
            }),
            P::Credit(_) => K::subscription(SubscriptionVerb::Credit, 0),
            P::Unsubscribe => K::subscription(SubscriptionVerb::Unsubscribe, 0),
            P::Inject(_) => K::event_injection(EventInjectionVerb::Inject, 0),
            P::TypeKeys(_) => K::event_injection(EventInjectionVerb::TypeKeys, 0),
            P::ResizeTerminal(_) => K::event_injection(EventInjectionVerb::ResizeTerminal, 0),
            P::LedgerTransition(p::LedgerTransition::ApprovalDecide { .. }) => {
                Ok(K::approval_decide(0))
            }
            P::LedgerTransition(p::LedgerTransition::SetObservationControl { .. }) => {
                Ok(K::observation_control(0))
            }
            P::LedgerTransition(p::LedgerTransition::SetAgentHarness { .. }) => {
                Ok(K::agent_harness(0))
            }
            P::LedgerTransition(p::LedgerTransition::SetAgentTerminal { .. }) => {
                Ok(K::agent_terminal(0))
            }
            P::LedgerTransition(p::LedgerTransition::CreatePipeline) => Ok(K::create_pipeline(0)),
            P::LedgerTransition(p::LedgerTransition::RenamePipeline { .. }) => Ok(
                K::rename_pipeline(DaemonScope(circular_plan::ScopeId::root()), 0),
            ),
            P::LedgerTransition(p::LedgerTransition::RetirePipeline) => Ok(K::retire_pipeline(
                DaemonScope(circular_plan::ScopeId::root()),
                0,
            )),
            P::Lifecycle(control) => K::lifecycle(control.verb(), 0),
            P::ReplayControl(replay) => K::replay_control(replay.verb, 0),
            _ => Err(p::KindRegistrationError::OutboundOnly),
        }
    }
}
impl<S: circular_transport::LocalByteStream<Error = std::io::Error>>
    p::AdmittedHandler<u32, domain::Domain> for Handler<'_, S>
{
    fn handle(
        &mut self,
        correlation: &p::CorrelationId<u32>,
        payload: domain::Payload,
    ) -> Option<domain::Payload> {
        let mut state = self.0.borrow_mut();
        let State {
            push,
            request,
            hands,
            diagnostics,
            output,
            subscriptions,
            queries,
            pending_keys,
            correlations,
            lenses,
            wake,
            ..
        } = &mut *state;
        let request = request
            .take()
            .expect("the byte boundary supplied this request");
        let header = request.header;
        debug_assert_eq!(header.correlation(), *correlation.value());
        let answer = dispatch_typed(
            push,
            header,
            &request.canonical_payload,
            payload,
            hands.as_ref().expect("admitted target"),
            subscriptions,
            queries,
            pending_keys,
            lenses,
            wake,
            correlations,
        );
        subscriptions.bind_output(header.correlation(), diagnostics);
        let answer = match answer {
            Ok(answer) => answer,
            Err(error) => {
                *output = Err(error);
                return None;
            }
        };
        if matches!(&answer, CommandAnswer::Query(result)
            if result.encode(Ceilings::for_boundary(Boundary::Wire)).is_err()
                || !matches!(result, w::QueryResult::Page(w::QueryPage { terminal: w::Terminal::More(_), .. })))
        {
            queries.finish(header.correlation());
        }
        let awaiting = matches!(answer, CommandAnswer::Awaiting);
        *output = write_answer(push, header, answer);
        if !awaiting
            && !queries.contains(header.correlation())
            && !subscriptions.contains(header.correlation())
            && !lenses.contains(header.correlation())
        {
            correlations.finish(header.correlation());
        }
        None
    }
}

pub(super) fn poll<S: circular_transport::LocalByteStream<Error = std::io::Error>>(
    state: &Rc<RefCell<State<'_, S>>>,
) -> Result<(), SessionIoError> {
    let mut s = state.borrow_mut();
    let State {
        push,
        subscriptions,
        queries,
        pending_keys,
        hands,
        correlations,
        lenses,
        wake,
        diagnostics,
        ..
    } = &mut *s;
    let mut answered = Vec::new();
    for (header, answer) in pending_keys.values_mut() {
        use tokio::sync::oneshot::error::TryRecvError;
        let result = match answer.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => continue,
            Err(TryRecvError::Closed) => Err(RejectionReason::EndedBeforeAnswering),
        };
        let result = match result {
            Ok(()) => w::CommandResult::Accepted(w::Accepted::Nothing),
            Err(reason) => w::CommandResult::Rejected(
                reason.reject(p::Partition::EventInjection, reason.message()),
            ),
        };
        write_answer(push, *header, CommandAnswer::Injection(result))?;
        answered.push(header.correlation());
    }
    for key in &answered {
        pending_keys.remove(key);
    }
    for (header, prepared) in queries.answered() {
        let system = match hands {
            Some(Hands::Pipeline(root)) => Some(root.world.execution()),
            Some(Hands::Daemon(_)) | None => None,
        };
        let Some(result) = queries.apply_prepared(header, prepared, system.as_ref(), wake) else {
            continue;
        };
        crate::daemon::query::answer_query(push, header, result)?;
        answered.push(header.correlation());
    }
    let mut ended = match hands {
        Some(Hands::Pipeline(root)) => {
            lenses.drain(
                root.world.read().run().read(),
                &root.time,
                wake,
                diagnostics,
            );
            poll_subscriptions(push, subscriptions, &root.world, lenses)?
        }
        Some(Hands::Daemon(_)) => subscriptions.each(|live| {
            crate::daemon::subscription::pump_unrecorded(push, live)?;
            Ok(())
        })?,
        None => Vec::new(),
    };
    ended.extend(answered);
    for correlation in ended {
        correlations.finish(correlation);
    }
    Ok(())
}

pub(super) fn new<'a, S: 'a>(state: Rc<RefCell<State<'a, S>>>) -> Gate<'a, S> {
    let binding = state.clone();
    let policy = DaemonEstablishmentPolicy::new(
        state.borrow().registry.clone(),
        Box::new(move |target| {
            let resolve = binding
                .borrow_mut()
                .resolve
                .take()
                .expect("one Hello target resolution");
            let hands = resolve(target)?;
            let mut state = binding.borrow_mut();
            let mut authority = crate::daemon::session_policy::TargetAuthority::Requested;
            match &hands {
                Hands::Pipeline(root) => {
                    root.world.register_publication_wake(&state.wake);
                    state.diagnostics.bind(root.execution.diagnostics().clone());
                    if root.world.execution().retired() {
                        authority = crate::daemon::session_policy::TargetAuthority::ReaderOnly;
                    }
                }
                Hands::Daemon(daemon) => daemon.roots.register(&state.wake),
            }
            state.hands = Some(hands);
            Ok(authority)
        }),
    );
    let features = p::FeatureSet::try_new(
        p::Partition::ALL
            .into_iter()
            .map(|partition| (partition, 0_u8)),
    )
    .unwrap();
    p::SessionAdmission::new(
        p::ServerSession::try_new(p::INITIAL_PROTOCOL_VERSION, features).unwrap(),
        p::TransportTrust::LocalOwner,
        Registry,
        policy,
        Handler(state),
    )
}
pub(super) fn receive<S: circular_transport::LocalByteStream<Error = std::io::Error>>(
    gate: &mut Gate<'_, S>,
    state: &Rc<RefCell<State<'_, S>>>,
    header: EnvelopeHeader,
    bytes: &[u8],
) -> bool {
    let result = receive_open(gate, state, header, bytes);
    finish(gate, state, result)
}

/// A broken envelope stream ends the entire session, including every subscription.
pub(super) fn finish<S>(
    gate: &mut Gate<'_, S>,
    state: &Rc<RefCell<State<'_, S>>>,
    result: Result<bool, SessionIoError>,
) -> bool
where
    S: circular_transport::LocalByteStream<Error = std::io::Error>,
{
    let keep = match result {
        Ok(keep) => keep,
        Err(error) => {
            state.borrow().diagnostics.send(format!(
                "circular-daemon: session envelope write failed: {error}"
            ));
            false
        }
    };
    if !keep {
        gate.transport_closed();
        let mut state = state.borrow_mut();
        state.subscriptions = Subscriptions::default();
        for key in std::mem::take(&mut state.pending_keys).into_keys() {
            state.correlations.finish(key);
        }
    }
    keep
}

fn receive_open<S: circular_transport::LocalByteStream<Error = std::io::Error>>(
    gate: &mut Gate<'_, S>,
    state: &Rc<RefCell<State<'_, S>>>,
    header: EnvelopeHeader,
    bytes: &[u8],
) -> Result<bool, SessionIoError> {
    use p::SessionPayload as P;
    let payload = match domain::decode(header, bytes) {
        Ok(payload) => payload,
        Err(error) => {
            let partition = header.verb().partition();
            let rejected = match error {
                SessionDecodeRejection::Malformed(detail) => {
                    let reason = RejectionReason::MalformedPayload;
                    reason
                        .reject(partition, reason.message())
                        .at(detail.to_value())
                }
                SessionDecodeRejection::MissingReader => RejectionReason::RoleInsufficient
                    .reject(partition, "Hello requested_roles must include Reader")
                    .at(FailureDetail::SESSION_POLICY_MISSING_READER.to_value()),
            };
            let mut s = state.borrow_mut();
            answer_rejection(&mut s.push, header, rejected)?;
            s.queries.finish(header.correlation());
            if !s.pending_keys.contains_key(&header.correlation())
                && !s.subscriptions.contains(header.correlation())
                && !s.lenses.contains(header.correlation())
            {
                s.correlations.finish(header.correlation());
            }
            if header.verb() == StableVerb::SessionMechanics(SessionMechanicsVerb::Hello) {
                return Ok(false);
            }
            return Ok(gate.phase() == p::SessionPhase::Established);
        }
    };
    {
        let mut s = state.borrow_mut();
        let correlation = header.correlation();
        let continuation = match &payload {
            P::Query(query) => {
                matches!(query.page(), p::PageStep::Continue { .. })
                    && s.queries.contains(correlation)
            }
            P::QueryClose => s.queries.contains(correlation),
            P::Credit(_) | P::Unsubscribe => s.subscriptions.contains(correlation),
            P::ReplayControl(replay) => {
                matches!(
                    replay.verb,
                    p::ReplayControlVerb::ReplayRewind | p::ReplayControlVerb::ReplayEnd
                ) && s.lenses.contains(correlation)
            }
            _ => false,
        };
        if !continuation && !s.correlations.try_open(correlation) {
            let reason = RejectionReason::LiveCorrelationUnavailable;
            answer_rejection(
                &mut s.push,
                header,
                reason.reject(header.verb().partition(), reason.message()),
            )?;
            return Ok(gate.phase() == p::SessionPhase::Established);
        }
    }
    state.borrow_mut().request = Some(Request {
        header,
        canonical_payload: if matches!(
            &payload,
            P::Declaration(_)
                | P::LedgerTransition(
                    p::LedgerTransition::RenamePipeline { .. }
                        | p::LedgerTransition::RetirePipeline
                )
        ) {
            bytes.to_vec()
        } else {
            Vec::new()
        },
    });
    let outcome =
        gate.receive(payload.into_envelope(p::CorrelationId::from_value(header.correlation())));
    state.borrow_mut().request = None;
    std::mem::replace(&mut state.borrow_mut().output, Ok(()))?;
    let keep = match outcome {
        p::Outcome::Handshake(envelope) => {
            let (_, _, payload) = envelope.into_parts();
            let mut s = state.borrow_mut();
            match payload {
                P::HelloAck(p::HelloAck::Established(established)) => {
                    if let Some(Hands::Pipeline(root)) = s.hands.as_mut() {
                        if let Some(owner) = root.world.execution().standing() {
                            root.edits = established
                                .roles()
                                .iter()
                                .filter_map(|role| match role {
                                    p::SessionRole::Writer { scope } => {
                                        owner.edit.session(scope.0.clone())
                                    }
                                    _ => None,
                                })
                                .collect();
                        }
                    }
                    let roles = wire_roles(established.roles());
                    let body = p::session_payload::established(
                        established.target(),
                        *established.protocol_version(),
                        established.features(),
                        &roles,
                        p::session_payload::TransportTrust::LocalOwner,
                        established.token(),
                        Ceilings::for_boundary(Boundary::Wire),
                    )
                    .expect("established values fit the decoded Hello ceilings");
                    write_envelope(
                        &mut s.push,
                        OwnerLocalChannelId::new(1),
                        header.protocol_version(),
                        HELLO_ACK,
                        header.correlation(),
                        &body,
                    )?;
                    true
                }
                P::HelloAck(p::HelloAck::Rejected(error)) => {
                    answer_hello_rejection(&mut s.push, header, handshake_error(error))?;
                    false
                }
                _ => unreachable!("the gate emits only HelloAck for a handshake"),
            }
        }
        p::Outcome::Handled(_) => return Ok(true),
        p::Outcome::Closed => false,
        p::Outcome::Rejected { rejection, .. } => {
            let failure = match rejection {
                p::AdmissionRejection::Transition(p::SessionTransitionError::UnexpectedHello {
                    ..
                }) => Err(HelloGateFailure::UnexpectedHello),
                p::AdmissionRejection::Transition(p::SessionTransitionError::NotEstablished {
                    phase: p::SessionPhase::AwaitingHello,
                }) => Ok(RejectionReason::HelloRequired),
                p::AdmissionRejection::Transition(_) => Ok(RejectionReason::SessionClosed),
                p::AdmissionRejection::OutboundOnly => Ok(RejectionReason::OutboundOnly),
                p::AdmissionRejection::TargetMismatch => Ok(RejectionReason::TargetMismatch),
                p::AdmissionRejection::Unauthorized => Ok(RejectionReason::RoleInsufficient),
                p::AdmissionRejection::KindMismatch => Ok(RejectionReason::MalformedPayload),
            };
            let mut s = state.borrow_mut();
            match failure {
                Ok(reason) => answer_rejection(
                    &mut s.push,
                    header,
                    reason.reject(header.verb().partition(), reason.message()),
                ),
                Err(failure) => answer_hello_rejection(&mut s.push, header, failure),
            }?;
            s.queries.finish(header.correlation());
            gate.phase() == p::SessionPhase::Established
        }
    };
    let mut s = state.borrow_mut();
    if !s.pending_keys.contains_key(&header.correlation())
        && !s.queries.contains(header.correlation())
        && !s.subscriptions.contains(header.correlation())
        && !s.lenses.contains(header.correlation())
    {
        s.correlations.finish(header.correlation());
    }
    Ok(keep)
}
fn wire_roles(roles: &p::SessionRoles<DaemonScope>) -> Vec<p::session_payload::SessionRole> {
    use p::session_payload::SessionRole as W;
    roles
        .iter()
        .map(|role| match role {
            p::SessionRole::Reader => W::Reader,
            p::SessionRole::Writer { scope } => W::Writer {
                scope: circular_runtime::product_identity::wire_scope(&scope.0),
            },
            p::SessionRole::Operator => W::Operator,
        })
        .collect()
}

