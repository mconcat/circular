mod domain;
mod gate;
mod ports;
mod shutdown_guard;
use crate::daemon::declaration::answer_declaration;
use circular_protocol::rejection_code::RejectionReason;

use crate::daemon::query::{OpenQueries, QueryRequestContext, answer_query};
use crate::daemon::replay::{
    FeedReset, Lenses, ReplayLens, answer_replay, replay_end, replay_rewind, replay_start,
};
use crate::daemon::replay_clock::SystemTime;
use crate::daemon::run_control::answer_run_control;
use crate::daemon::subscription::{
    Subscription, Subscriptions, answer_subscription, pump_subscription,
};
use circular_core::{Boundary, Ceilings, Value};
use circular_protocol::declaration_payload::{self, CommandResult};
use circular_protocol::{
    DeclarationVerb, EnvelopeHeader, EventInjectionVerb, LedgerTransitionVerb, LifecycleVerb,
    QueryVerb, ReplayControlVerb, SessionMechanicsVerb, StableVerb, SubscriptionVerb,
};
use circular_transport::{
    OwnerLocalChannelId, OwnerLocalStream, SessionIoError, decode_session_envelope, read_envelope,
    write_envelope,
};
use engine::execution_profile::ProductExecutionProfile;

/// The daemon target has configuration, list and creation hands, no live System input.
#[derive(Clone)]
pub(crate) struct DaemonHands {
    pub(crate) settings: crate::daemon::harness_settings::Settings,
    pub(crate) roots: crate::daemon::pipeline_roots::Roots,
    pub(crate) config_defaults: Vec<(Box<str>, u64)>,
    pub(crate) opener: std::sync::Arc<crate::daemon::platform::Opener>,
}
pub(super) struct RootHands {
    pub edits: Vec<crate::kernel::capability::Capability<crate::kernel::capability::Edit>>,
    pub world: std::sync::Arc<crate::daemon::read_world::SharedWorld>,
    pub execution: std::sync::Arc<ProductExecutionProfile>,
    pub time: std::sync::Arc<SystemTime>,
}
pub(super) enum Hands {
    Daemon(DaemonHands),
    Pipeline(RootHands),
}
pub(super) type Resolver<'a> = Box<
    dyn FnOnce(
            circular_protocol::SessionTarget,
        ) -> Result<Hands, crate::daemon::session_policy::SessionPolicyError>
        + 'a,
>;

/// Hello and the shutdown guard share this once-bound session output hand.
#[derive(Clone, Default)]
pub(crate) struct Output(std::sync::Arc<std::sync::OnceLock<crate::diagnostics::Diagnostics>>);
impl Output {
    fn bind(&self, diagnostics: crate::diagnostics::Diagnostics) {
        self.0.set(diagnostics).expect("session target is fixed");
    }
    pub(crate) fn send(&self, line: String) {
        match self.0.get() {
            Some(output) => output.send(line),
            None => eprintln!("{line}"),
        }
    }
}
pub(super) fn resolver(owners: &crate::daemon::platform::SessionOwners) -> Resolver<'_> {
    use crate::daemon::pipeline_roots::Resolved;
    use crate::daemon::session_policy::SessionPolicyError;
    Box::new(move |target| match target {
        circular_protocol::SessionTarget::Daemon => Ok(Hands::Daemon(owners.daemon.clone())),
        circular_protocol::SessionTarget::Pipeline(project) => {
            let resolved = match owners.roots.resolve(&project) {
                Resolved::Opening(slot) => slot.wait(),
                resolved => resolved,
            };
            match resolved {
                Resolved::Open(root) => Ok(Hands::Pipeline(RootHands {
                    edits: Vec::new(),
                    world: root.world.clone(),
                    execution: root.execution.clone(),
                    time: root.time.clone(),
                })),
                Resolved::Refused(reason) => Err(SessionPolicyError::Refused(reason)),
                Resolved::Unresolved => Err(SessionPolicyError::Unresolved),
                Resolved::Opening(_) => unreachable!("a wait ends settled"),
            }
        }
    })
}

pub(crate) struct ReplayClock<'a> {
    pub(crate) time: &'a SystemTime,
    pub(crate) wake: &'a std::sync::Arc<engine::wake::Wake>,
    pub(crate) correlations: &'a mut circular_protocol::LiveCorrelations,
}

pub(crate) fn serve_session(
    stream: &mut OwnerLocalStream,
    owners: &crate::daemon::platform::SessionOwners,
    shutdown: tokio::sync::watch::Receiver<bool>,
    output: Output,
) {
    let _shutdown = match shutdown_guard::Guard::stand(stream, shutdown.clone(), output.clone()) {
        Ok(guard) => guard,
        Err(error) => {
            output.send(format!(
                "circular-daemon: could not stand the session shutdown receiver: {error}"
            ));
            return;
        }
    };
    let push = match stream.try_clone() {
        Ok(push) => push,
        Err(error) => {
            output.send(format!(
                "circular-daemon: could not split the stream: {error}"
            ));
            return;
        }
    };
    if let Err(error) = stream.set_read_deadline(Some(SILENT_PEER_DEADLINE)) {
        output.send(format!(
            "circular-daemon: could not set the timeout for the first read: {error}"
        ));
        return;
    }
    let session = match gate::State::stand(
        push,
        resolver(owners),
        owners.session_registry.clone(),
        output.clone(),
    ) {
        Ok(session) => session,
        Err(error) => {
            output.send(format!(
                "circular-daemon: could not open the session wake: {error}"
            ));
            return;
        }
    };
    let wake = session.wake.clone();
    let mut first = true;
    let state = std::rc::Rc::new(std::cell::RefCell::new(session));
    let mut admission = gate::new(state.clone());

    use std::os::fd::AsFd;
    loop {
        if *shutdown.borrow() {
            return;
        }
        let read = if first {
            read_envelope(stream)
        } else {
            loop {
                wake.drain();
                if *shutdown.borrow() {
                    return;
                }
                let polled = gate::poll(&state).map(|()| true);
                if !gate::finish(&mut admission, &state, polled) {
                    return;
                }
                let woke = match engine::wake::wait_readable(&[stream.as_fd(), wake.as_fd()]) {
                    Ok(woke) => woke,
                    Err(error) => {
                        output.send(format!("circular-daemon: session wait failed: {error}"));
                        return;
                    }
                };
                if woke.at(0) {
                    break;
                }
            }
            read_envelope(stream)
        };
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(error) => {
                match error {
                    SessionIoError::PeerClosed => {}
                    SessionIoError::ReadDeadlineExpired if first => {
                        output.send(format!("circular-daemon: Hello: {error}"));
                    }
                    _ => output.send(format!(
                        "circular-daemon: could not read an envelope: {error}"
                    )),
                }
                return;
            }
        };

        let decoded = match decode_session_envelope(&bytes) {
            Ok(decoded) => decoded,
            Err(error) => {
                output.send(format!("circular-daemon: refused an envelope: {error}"));
                return;
            }
        };

        if first {
            first = false;
            if let Err(error) = stream.set_read_deadline(None) {
                output.send(format!(
                    "circular-daemon: could not clear the timeout after the first envelope: {error}"
                ));
                return;
            }
        }

        let header = *decoded.header();
        if *shutdown.borrow() {
            return;
        }
        if !gate::receive(&mut admission, &state, header, decoded.payload()) {
            return;
        }
    }
}

enum CommandAnswer {
    Declaration(CommandResult),
    Injection(CommandResult),
    Transition(CommandResult),
    Lifecycle(circular_protocol::LifecycleResult),
    Query(circular_protocol::declaration_payload::QueryResult),
    Subscription(CommandResult),
    Replay(CommandResult),
    Awaiting,
    MissingAdapter,
}

#[allow(clippy::too_many_arguments)]
fn dispatch_typed(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    canonical_payload: &[u8],
    payload: domain::Payload,
    hands: &Hands,
    subscriptions: &mut Subscriptions,
    authoring_queries: &mut OpenQueries,
    pending_keys: &mut ports::PendingKeys,
    lenses: &mut Lenses,
    wake: &std::sync::Arc<engine::wake::Wake>,
    correlations: &mut circular_protocol::LiveCorrelations,
) -> Result<CommandAnswer, SessionIoError> {
    let Hands::Pipeline(root) = hands else {
        let Hands::Daemon(daemon) = hands else {
            unreachable!()
        };
        return dispatch_daemon(
            stream,
            header,
            payload,
            daemon,
            subscriptions,
            authoring_queries,
            wake,
        );
    };
    let RootHands {
        edits,
        world,
        execution,
        time,
    } = root;
    let clock = ReplayClock {
        time,
        wake,
        correlations,
    };
    use circular_protocol::{AdmittedHandler, SessionPayload as P};
    if let P::ReplayControl(replay) = payload {
        let payload = &replay.bytes;
        let prefix = world.read();
        let server = prefix.run().read();
        let key = header.correlation();
        let mut end_feeds = |subscriptions: &mut Subscriptions, moved| {
            for correlation in
                crate::daemon::subscription::end_lens_feeds(stream, subscriptions, key, moved)?
            {
                clock.correlations.finish(correlation);
            }
            Ok::<(), SessionIoError>(())
        };
        return Ok(match StableVerb::ReplayControl(replay.verb) {
            StableVerb::ReplayControl(ReplayControlVerb::ReplayStart) => {
                match replay_start(
                    payload,
                    world.read().authoring.creation().project,
                    server,
                    clock.time,
                    clock.wake,
                ) {
                    Ok(lens) => {
                        lenses.open(key, lens);
                        CommandAnswer::Replay(crate::daemon::replay::accepted())
                    }
                    Err(rejected) => CommandAnswer::Replay(rejected),
                }
            }
            StableVerb::ReplayControl(ReplayControlVerb::ReplayRewind) => {
                match replay_rewind(
                    payload,
                    world.read().authoring.creation().project,
                    server,
                    lenses.get_mut(key),
                    clock.time,
                    clock.wake,
                ) {
                    Ok(feeds) => {
                        if feeds == FeedReset::Reset
                            && let Some(lens) = lenses.get(key)
                        {
                            end_feeds(
                                subscriptions,
                                crate::daemon::subscription::LensMove::Rewound {
                                    floor: lens.position().end() as u64,
                                },
                            )?;
                        }
                        CommandAnswer::Replay(crate::daemon::replay::accepted())
                    }
                    Err(rejected) => CommandAnswer::Replay(rejected),
                }
            }
            StableVerb::ReplayControl(ReplayControlVerb::ReplayEnd) => {
                let result = replay_end(payload, lenses.contains(key));
                if matches!(result, CommandResult::Accepted(_)) {
                    lenses.close(key);
                    end_feeds(subscriptions, crate::daemon::subscription::LensMove::Closed)?;
                }
                CommandAnswer::Replay(result)
            }
            _ => CommandAnswer::MissingAdapter,
        });
    }
    let mut transport_failure = None;
    let mut handler =
        circular_protocol::DispatchHandler::new(circular_protocol::SemanticDispatcher::new(
            ports::DeclarationPort {
                payload: canonical_payload,
                world,
                hands: edits,
            },
            ports::InjectionPort {
                world,
                header,
                pending: pending_keys,
                wake,
            },
            ports::TransitionPort {
                world,
                payload: canonical_payload,
                hands: edits,
            },
            ports::LifecyclePort { world },
            ports::QueryPort {
                header,
                world,
                execution,
                queries: authoring_queries,
                lenses,
                wake: clock.wake,
            },
            ports::SubscriptionPort {
                stream,
                transport_failure: &mut transport_failure,
                world,
                subscriptions,
                lenses,
                wake: clock.wake,
            },
        ));
    let may_answer_later = matches!(payload, P::Query(_) | P::TypeKeys(_) | P::ResizeTerminal(_));
    let response = handler.handle(
        &circular_protocol::CorrelationId::from_value(header.correlation()),
        payload,
    );
    if let Some(error) = transport_failure {
        return Err(error);
    }
    fn result(
        r: circular_protocol::CommandResult<
            declaration_payload::Accepted,
            declaration_payload::Rejected,
        >,
    ) -> CommandResult {
        match r {
            circular_protocol::CommandResult::Accepted(a) => CommandResult::Accepted(a),
            circular_protocol::CommandResult::Rejected(r) => CommandResult::Rejected(r),
        }
    }
    Ok(match response {
        Some(P::CommandResult(r)) => CommandAnswer::Declaration(result(r)),
        Some(P::InjectAck(r) | P::TypeKeysAck(r) | P::ResizeTerminalAck(r)) => {
            CommandAnswer::Injection(result(r))
        }
        Some(P::TransitionResult(r)) => CommandAnswer::Transition(result(r)),
        Some(P::SubscribeAck(r)) => CommandAnswer::Subscription(result(r)),
        Some(P::LifecycleResult(r)) => CommandAnswer::Lifecycle(match r {
            circular_protocol::CommandResult::Accepted(a) => {
                circular_protocol::LifecycleResult::Accepted(a)
            }
            circular_protocol::CommandResult::Rejected(r) => {
                circular_protocol::LifecycleResult::Rejected(r)
            }
        }),
        Some(P::QueryResult(r)) => CommandAnswer::Query(match r {
            circular_protocol::QueryResult::Rejected(r) => {
                declaration_payload::QueryResult::Rejected(r)
            }
            circular_protocol::QueryResult::Accepted(page) => {
                declaration_payload::QueryResult::Page(declaration_payload::QueryPage {
                    cut: page.cut().cloned(),
                    folded_from: page.folded_from().cloned(),
                    reached: page.reached().cloned(),
                    anchor: page.anchor().clone(),
                    items: page.items().to_vec(),
                    terminal: match page.end() {
                        circular_protocol::PageEnd::Complete => {
                            declaration_payload::Terminal::Complete
                        }
                        circular_protocol::PageEnd::More { next } => {
                            declaration_payload::Terminal::More(next.clone())
                        }
                        circular_protocol::PageEnd::Diagnostic { code } => {
                            declaration_payload::Terminal::Diagnostic(*code)
                        }
                    },
                })
            }
        }),
        None if may_answer_later => CommandAnswer::Awaiting,
        _ => CommandAnswer::MissingAdapter,
    })
}

#[allow(clippy::too_many_arguments)]
fn dispatch_daemon(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    payload: domain::Payload,
    daemon: &DaemonHands,
    subscriptions: &mut Subscriptions,
    queries: &mut OpenQueries,
    wake: &std::sync::Arc<engine::wake::Wake>,
) -> Result<CommandAnswer, SessionIoError> {
    use circular_protocol::{SessionPayload as P, declaration_payload as w};
    let correlation = header.correlation();
    Ok(match payload {
        P::LedgerTransition(circular_protocol::LedgerTransition::SetAgentHarness { harness }) => {
            CommandAnswer::Transition(daemon.settings.write(harness, correlation))
        }
        P::LedgerTransition(circular_protocol::LedgerTransition::SetAgentTerminal { terminal }) => {
            CommandAnswer::Transition(daemon.settings.write_terminal(terminal))
        }
        P::LedgerTransition(circular_protocol::LedgerTransition::CreatePipeline) => {
            CommandAnswer::Transition(daemon.opener.create_pipeline())
        }
        P::Query(q) => {
            let request = w::Query {
                name: q.name().clone(),
                args: q.arguments().clone(),
                since: q.since().cloned(),
                upto: q.upto().cloned(),
                lens: q.lens(),
                page: match q.page() {
                    circular_protocol::PageStep::First { limit } => {
                        limit.map(|limit| w::PageRequest {
                            limit,
                            cursor: None,
                        })
                    }
                    circular_protocol::PageStep::Continue { limit, cursor } => {
                        limit.map(|limit| w::PageRequest {
                            limit,
                            cursor: Some(cursor.clone()),
                        })
                    }
                },
            };
            let rejected = |reason: RejectionReason, message: &str| {
                w::QueryResult::Rejected(
                    reason.reject(circular_protocol::Partition::Query, message),
                )
            };
            let result = if request.since.is_some()
                || request.upto.is_some()
                || request.lens.is_some()
            {
                rejected(
                    RejectionReason::Malformed,
                    "daemon queries do not take root record bounds",
                )
            } else {
                match crate::daemon::query_catalog::registration(&request.name).map(|r| r.handler())
                {
                    Some(crate::daemon::query::QueryHandler::Daemon(handler)) => {
                        handler(request, daemon)
                            .map_or_else(w::QueryResult::Rejected, w::QueryResult::Page)
                    }
                    Some(crate::daemon::query::QueryHandler::DaemonCheck(handler)) => {
                        match queries.apply_prepared(header, handler(request, daemon), None, wake) {
                            Some(result) => result,
                            None => return Ok(CommandAnswer::Awaiting),
                        }
                    }
                    Some(crate::daemon::query::QueryHandler::Catalog) => {
                        if request.args != Value::Null || request.page.is_some() {
                            rejected(
                                RejectionReason::Malformed,
                                "query.catalog takes Null args and no page",
                            )
                        } else {
                            crate::daemon::query_catalog::catalog_page(
                                crate::daemon::query_catalog::QueryCatalogState {
                                    target: circular_protocol::SessionTarget::Daemon,
                                    pipeline_available: false,
                                },
                                &daemon.settings.harnesses,
                            )
                            .map_or_else(
                                |e| rejected(RejectionReason::Unresolved, &e),
                                w::QueryResult::Page,
                            )
                        }
                    }
                    Some(_) => rejected(
                        RejectionReason::TargetMismatch,
                        "query requires a pipeline session",
                    ),
                    None => rejected(RejectionReason::Unresolved, "query is not registered"),
                }
            };
            CommandAnswer::Query(result)
        }
        P::QueryClose => CommandAnswer::Query(queries.close(correlation)),
        P::Subscribe(open) => {
            CommandAnswer::Subscription(subscriptions.slot(correlation, |live| {
                match crate::daemon::subscription_catalog::resolve(&open.target().target)
                    .map(|target| target.answered_by())
                {
                    Some(crate::daemon::subscription_catalog::AnsweredBy::RootPublications) => {
                        crate::daemon::subscription::pipeline_roots::open(
                            open.target(),
                            correlation,
                            &daemon.roots,
                            live,
                        )
                    }
                    Some(_) => w::CommandResult::Rejected(RejectionReason::TargetMismatch.reject(
                        circular_protocol::Partition::Subscription,
                        "subscription requires a pipeline session",
                    )),
                    None => w::CommandResult::Rejected(RejectionReason::Unresolved.reject(
                        circular_protocol::Partition::Subscription,
                        "subscription is not registered",
                    )),
                }
            }))
        }
        P::Credit(credit) => {
            CommandAnswer::Subscription(subscriptions.slot(correlation, |live| {
                let result = crate::daemon::subscription::grant_credit(credit, live);
                if matches!(result, w::CommandResult::Accepted(_)) {
                    let pending =
                        crate::daemon::subscription::pump_unrecorded(stream, live)?.unwrap_or(0);
                    Ok(w::CommandResult::Accepted(w::Accepted::Transition(
                        Value::object([("pending_after", Value::UInt(pending))]).unwrap(),
                    )))
                } else {
                    Ok(result)
                }
            })?)
        }
        P::Unsubscribe => CommandAnswer::Subscription(subscriptions.slot(correlation, |live| {
            crate::daemon::subscription::unsubscribe_live(stream, live)
        })?),
        _ => CommandAnswer::MissingAdapter,
    })
}

fn write_answer(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    answer: CommandAnswer,
) -> Result<(), circular_transport::SessionIoError> {
    match answer {
        CommandAnswer::Declaration(result) => answer_declaration(stream, header, result),
        CommandAnswer::Injection(result) => {
            answer_with(stream, header, result_verb(header.verb()), result)
        }
        CommandAnswer::Transition(result) => answer_with(stream, header, TRANSITION_RESULT, result),
        CommandAnswer::Lifecycle(result) => answer_run_control(stream, header, result),
        CommandAnswer::Query(result) => answer_query(stream, header, result),
        CommandAnswer::Subscription(result) => answer_subscription(stream, header, result),
        CommandAnswer::Replay(result) => answer_replay(stream, header, result),
        CommandAnswer::Awaiting => Ok(()),
        CommandAnswer::MissingAdapter => answer_missing_adapter(stream, header),
    }
}

pub(crate) fn poll_subscriptions(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    subscriptions: &mut Subscriptions,
    world: &crate::daemon::read_world::SharedWorld,
    lenses: &Lenses,
) -> Result<Vec<u32>, SessionIoError> {
    let mut recorded = None;
    subscriptions.each(|live| {
        let lens = match live.as_ref().and_then(Subscription::lens) {
            None => None,
            Some(key) => match lenses.get(key) {
                Some(lens) => Some(lens),
                None => return Ok(()),
            },
        };
        if crate::daemon::subscription::pump_unrecorded(stream, live)?.is_some() {
            return Ok(());
        }
        let (prefix, retained, live_records) = recorded.get_or_insert_with(|| {
            let prefix = world.read();
            let retained = prefix.history();
            let records = crate::daemon::subscription::records::Sources::of(&prefix);
            (prefix, retained, records)
        });
        let bounded;
        let records = match lens {
            None => &*live_records,
            Some(lens) => {
                if !matches!(
                    live,
                    Some(Subscription {
                        source: crate::daemon::subscription::SubscriptionSource::Records { .. },
                        ..
                    })
                ) {
                    &*live_records
                } else {
                    match crate::daemon::subscription::records::Sources::of_read(
                        &prefix,
                        Some(lens),
                    ) {
                        Ok(sources) => {
                            bounded = sources;
                            &bounded
                        }
                        Err(_) => return Ok(()),
                    }
                }
            }
        };
        pump_subscription(
            stream,
            live,
            prefix.run().read(),
            &prefix.authoring,
            &retained,
            records,
            lens,
        )?;
        Ok(())
    })
}

fn answer_missing_adapter(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
) -> Result<(), circular_transport::SessionIoError> {
    let reason = RejectionReason::Unresolved;
    answer_with(
        stream,
        header,
        result_verb(header.verb()),
        CommandResult::Rejected(reason.reject(
            header.verb().partition(),
            "no adapter is registered for this verb",
        )),
    )
}

pub(super) fn result_verb(verb: StableVerb) -> StableVerb {
    match verb {
        StableVerb::SessionMechanics(_) => HELLO_ACK,
        StableVerb::Declaration(_) => COMMAND_RESULT,
        StableVerb::EventInjection(EventInjectionVerb::Inject | EventInjectionVerb::InjectAck) => {
            INJECT_ACK
        }
        StableVerb::EventInjection(
            EventInjectionVerb::TypeKeys | EventInjectionVerb::TypeKeysAck,
        ) => TYPE_KEYS_ACK,
        StableVerb::EventInjection(
            EventInjectionVerb::ResizeTerminal | EventInjectionVerb::ResizeTerminalAck,
        ) => RESIZE_TERMINAL_ACK,
        StableVerb::LedgerTransition(_) => TRANSITION_RESULT,
        StableVerb::Lifecycle(_) => LIFECYCLE_RESULT,
        StableVerb::Query(_) => QUERY_RESULT,
        StableVerb::Subscription(_) => SUBSCRIBE_ACK,
        StableVerb::ReplayControl(_) => REPLAY_RESULT,
    }
}

pub(crate) fn encoding_rejection(
    partition: circular_protocol::Partition,
    error: &circular_core::CodecError,
) -> declaration_payload::Rejected {
    use circular_core::{Ceiling, CodecError as E};
    let kind = match error {
        E::Truncated => "Truncated",
        E::TrailingBytes => "TrailingBytes",
        E::UnknownTag(_) => "UnknownTag",
        E::InvalidBooleanBody(_) => "InvalidBooleanBody",
        E::NonDesignatedNan(_) => "NonDesignatedNan",
        E::InvalidUtf8 => "InvalidUtf8",
        E::ObjectKeyOrder => "ObjectKeyOrder",
        E::UnsupportedFormatVersion(_) => "UnsupportedFormatVersion",
        E::FrameLengthMismatch => "FrameLengthMismatch",
        E::CeilingExceeded(Ceiling::Bytes) => "CeilingExceeded(Bytes)",
        E::CeilingExceeded(Ceiling::Depth) => "CeilingExceeded(Depth)",
        E::CeilingExceeded(Ceiling::ContainerEntries) => "CeilingExceeded(ContainerEntries)",
        E::CeilingExceeded(Ceiling::StringBytes) => "CeilingExceeded(StringBytes)",
    };
    let reason = RejectionReason::QueryResultEncodingFailed;
    let mut rejected = reason.reject(partition, reason.message());
    rejected.hint = Some(kind.chars().take(64).collect());
    rejected
}

pub(crate) fn answer_with(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    verb: StableVerb,
    result: CommandResult,
) -> Result<(), circular_transport::SessionIoError> {
    answer_encoded(
        stream,
        header,
        verb,
        result.encode(Ceilings::for_boundary(Boundary::Wire)),
    )
}

/// All result shapes share the same rejection arm and terminal envelope writer.
pub(crate) fn answer_encoded(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    verb: StableVerb,
    encoded: Result<Vec<u8>, circular_core::CodecError>,
) -> Result<(), circular_transport::SessionIoError> {
    let body = match encoded {
        Ok(body) => body,
        Err(error) => CommandResult::Rejected(encoding_rejection(verb.partition(), &error))
            .encode(Ceilings::for_boundary(Boundary::Wire))
            .expect("the fixed rejection with a bounded error kind fits the wire ceilings"),
    };
    write_envelope(
        stream,
        OwnerLocalChannelId::new(1),
        header.protocol_version(),
        verb,
        header.correlation(),
        &body,
    )
}

pub(crate) const COMMAND_RESULT: StableVerb =
    StableVerb::Declaration(DeclarationVerb::CommandResult);
pub(crate) const INJECT_ACK: StableVerb = StableVerb::EventInjection(EventInjectionVerb::InjectAck);
pub(crate) const TYPE_KEYS_ACK: StableVerb =
    StableVerb::EventInjection(EventInjectionVerb::TypeKeysAck);
pub(crate) const RESIZE_TERMINAL_ACK: StableVerb =
    StableVerb::EventInjection(EventInjectionVerb::ResizeTerminalAck);
pub(crate) const SUBSCRIBE_ACK: StableVerb =
    StableVerb::Subscription(SubscriptionVerb::SubscribeAck);
pub(crate) const SUBSCRIPTION_FRAME: StableVerb = StableVerb::Subscription(SubscriptionVerb::Frame);
pub(crate) const SUBSCRIPTION_ENDED: StableVerb =
    StableVerb::Subscription(SubscriptionVerb::SubscriptionEnded);
pub(crate) const REPLAY_RESULT: StableVerb =
    StableVerb::ReplayControl(ReplayControlVerb::ReplayResult);
pub(crate) const LIFECYCLE_RESULT: StableVerb =
    StableVerb::Lifecycle(LifecycleVerb::LifecycleResult);
const TRANSITION_RESULT: StableVerb =
    StableVerb::LedgerTransition(LedgerTransitionVerb::TransitionResult);
pub(crate) const QUERY_RESULT: StableVerb = StableVerb::Query(QueryVerb::QueryResult);
const HELLO_ACK: StableVerb = StableVerb::SessionMechanics(SessionMechanicsVerb::HelloAck);

const SILENT_PEER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(test)]
use crate::daemon::platform::World;

