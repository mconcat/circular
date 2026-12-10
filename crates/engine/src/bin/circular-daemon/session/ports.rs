//! Product handlers behind the six existing semantic ports.
use super::domain::Domain;
use super::*;
use crate::daemon::subscription::FrameCredits;
use crate::kernel::capability::EditAnswer;
use crate::kernel::edit::Action;
use circular_protocol::rejection_code::RejectionReason;
use circular_protocol::{self as p, declaration_payload as w};
pub(super) struct DeclarationPort<'a> {
    pub payload: &'a [u8],
    pub world: &'a crate::daemon::read_world::SharedWorld,
    pub hands: &'a [crate::kernel::capability::Capability<crate::kernel::capability::Edit>],
}
pub(super) type PendingKeys = std::collections::BTreeMap<
    u32,
    (
        EnvelopeHeader,
        tokio::sync::oneshot::Receiver<Result<(), RejectionReason>>,
    ),
>;
pub(super) struct InjectionPort<'a> {
    pub header: EnvelopeHeader,
    pub pending: &'a mut PendingKeys,
    pub wake: &'a std::sync::Arc<engine::wake::Wake>,
    pub world: &'a crate::daemon::read_world::SharedWorld,
}
pub(super) struct TransitionPort<'a> {
    pub world: &'a crate::daemon::read_world::SharedWorld,
    pub payload: &'a [u8],
    pub hands: &'a [crate::kernel::capability::Capability<crate::kernel::capability::Edit>],
}
pub(super) struct LifecyclePort<'a> {
    pub world: &'a crate::daemon::read_world::SharedWorld,
}
pub(super) struct QueryPort<'a> {
    pub header: EnvelopeHeader,
    pub world: &'a crate::daemon::read_world::SharedWorld,
    pub execution: &'a ProductExecutionProfile,
    pub queries: &'a mut OpenQueries,
    pub lenses: &'a Lenses,
    pub wake: &'a std::sync::Arc<engine::wake::Wake>,
}
pub(super) struct SubscriptionPort<'a, S> {
    pub stream: &'a mut S,
    pub transport_failure: &'a mut Option<SessionIoError>,
    pub world: &'a crate::daemon::read_world::SharedWorld,
    pub subscriptions: &'a mut Subscriptions,
    pub lenses: &'a Lenses,
    pub wake: &'a std::sync::Arc<engine::wake::Wake>,
}
fn semantic(result: w::CommandResult) -> p::CommandResult<w::Accepted, w::Rejected> {
    match result {
        w::CommandResult::Accepted(a) => p::CommandResult::Accepted(a),
        w::CommandResult::Rejected(r) => p::CommandResult::Rejected(r),
    }
}
impl p::DeclarationPort<u32> for DeclarationPort<'_> {
    type Domain = Domain;
    type Accepted = w::Accepted;
    type Rejection = w::Rejected;
    fn dispatch_declaration(
        &mut self,
        _: &p::CorrelationId<u32>,
        edit: p::EditRequest<Domain>,
    ) -> p::CommandResult<Self::Accepted, Self::Rejection> {
        let target = edit.scope.0;
        let scope = circular_runtime::product_identity::wire_scope(&target);
        let result = send_edit(
            self.world,
            self.hands,
            target,
            self.payload,
            Action::Edit(w::Edit {
                scope,
                commit_id: edit.commit_id,
                expected_revision: edit.expected_revision,
                expected_environment: edit.expected_environment,
                commands: edit.commands,
            }),
        );
        semantic(result)
    }
}
fn send_edit(
    world: &crate::daemon::read_world::SharedWorld,
    hands: &[crate::kernel::capability::Capability<crate::kernel::capability::Edit>],
    target: circular_plan::ScopeId,
    payload: &[u8],
    action: Action,
) -> w::CommandResult {
    let partition = action.partition();
    let project = match world.execution().serving() {
        Ok(system) => system.run.project(),
        Err(failure) => return w::CommandResult::Rejected(failure.reject(partition)),
    };
    let selected = hands
        .iter()
        .filter(|hand| hand.scope().is_ancestor_of(&target))
        .max_by_key(|hand| hand.scope().depth())
        .or_else(|| hands.iter().min_by_key(|hand| hand.scope().depth()));
    let Some(hand) = selected else {
        return w::CommandResult::Rejected(RejectionReason::RoleInsufficient.reject(
            partition,
            "this session has no Writer access for this request",
        ));
    };
    let answer = hand.transition(payload.to_vec(), action);
    match answer {
        Err(rejected) => w::CommandResult::Rejected(rejected),
        Ok(answer) => match answer.blocking_recv() {
            Ok(EditAnswer::Command(result)) => result,
            Ok(EditAnswer::AcceptedEdit { metadata, header }) => {
                let Value::Object(metadata) = metadata else {
                    unreachable!("accepted edit metadata is an object")
                };
                match crate::daemon::subscription::records::accepted_edit_cursor(&project, &header)
                {
                    Ok(cursor) => {
                        let mut fields = metadata.into_map();
                        fields.insert("records_cursor".into(), cursor);
                        w::CommandResult::Accepted(w::Accepted::Transition(Value::Object(
                            fields.into(),
                        )))
                    }
                    Err(detail) => w::CommandResult::Rejected(
                        RejectionReason::QueryResultEncodingFailed.reject(partition, detail),
                    ),
                }
            }
            Err(_) => {
                if let Some(end) = world.edit_end() {
                    if end.outcome().is_none() {
                        let _ = engine::wake::wait_readable(&[end.as_fd()]);
                    }
                }
                let mut rejected = match world.execution().serving() {
                    Err(failure) => failure.reject(partition),
                    Ok(_) => RejectionReason::InputStopping
                        .reject(partition, "the edit inlet is stopping"),
                };
                rejected.hint = Some(
                    match partition {
                        p::Partition::Declaration => {
                            "resend the same body with the same commit_id to read the recorded decision"
                        }
                        _ => "read `pipeline.roots` before sending again",
                    }
                    .to_owned(),
                );
                w::CommandResult::Rejected(rejected)
            }
        },
    }
}
impl p::EventInjectionPort<u32> for InjectionPort<'_> {
    type Mount = w::PlanExportKey;
    type Actor = circular_plan::NamedActorId;
    type Payload = Value;
    type IdempotencyKey = Vec<u8>;
    type Accepted = w::Accepted;
    type Rejection = w::Rejected;
    fn dispatch_injection(
        &mut self,
        _: &p::CorrelationId<u32>,
        i: p::Injection<w::PlanExportKey, Value, Vec<u8>>,
    ) -> p::CommandResult<Self::Accepted, Self::Rejection> {
        semantic(
            self.world
                .inject_decoded(w::Inject {
                    mount: i.mount().clone(),
                    payload: i.payload().clone(),
                    idempotency: i.idempotency().clone(),
                })
                .into_command_result(),
        )
    }

    fn dispatch_type_keys(
        &mut self,
        _: &p::CorrelationId<u32>,
        keys: p::TypeKeys<Self::Mount, Self::Payload>,
    ) -> Option<p::CommandResult<Self::Accepted, Self::Rejection>> {
        let world = self.world;
        self.session_request(|reply| {
            world
                .type_keys(keys, reply)
                .map_err(|refused| refused.into_command_result())
        })
    }

    fn dispatch_resize_terminal(
        &mut self,
        _: &p::CorrelationId<u32>,
        request: p::ResizeTerminal<Self::Actor>,
    ) -> Option<p::CommandResult<Self::Accepted, Self::Rejection>> {
        let execution = self.world.execution();
        self.session_request(|reply| {
            execution
                .standing()
                .ok_or(RejectionReason::Unresolved)
                .and_then(|system| {
                    system.pipeline.resize_terminal(
                        &request.actor,
                        request.cols,
                        request.rows,
                        reply,
                    )
                })
                .map_err(|reason| {
                    w::CommandResult::Rejected(
                        reason.reject(p::Partition::EventInjection, reason.message()),
                    )
                })
        })
    }
}

impl InjectionPort<'_> {
    fn session_request(
        &mut self,
        send: impl FnOnce(crate::harness_session::KeyReply) -> Result<(), w::CommandResult>,
    ) -> Option<p::CommandResult<w::Accepted, w::Rejected>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        let reply = crate::wake::WakeReply::new(reply, self.wake.clone());
        match send(reply) {
            Ok(()) => {
                self.pending
                    .insert(self.header.correlation(), (self.header, answer));
                None
            }
            Err(refused) => Some(semantic(refused)),
        }
    }
}
impl p::LedgerTransitionPort<u32> for TransitionPort<'_> {
    type Domain = Domain;
    type Accepted = w::Accepted;
    type Rejection = w::Rejected;
    fn dispatch_ledger_transition(
        &mut self,
        _: &p::CorrelationId<u32>,
        transition: p::LedgerTransition<Domain>,
    ) -> p::CommandResult<Self::Accepted, Self::Rejection> {
        if let Some(failure) = self.world.read().system.failure() {
            return p::CommandResult::Rejected(failure.reject(p::Partition::LedgerTransition));
        }
        match transition {
            p::LedgerTransition::ApprovalDecide { item, decision } => {
                if item.project != self.world.read().authoring.creation().project {
                    let reason = RejectionReason::ForeignPipeline;
                    return p::CommandResult::Rejected(
                        reason.reject(p::Partition::LedgerTransition, reason.message()),
                    );
                }
                let prefix = self.world.read();
                let owner = prefix.run().read().and_then(|run| run.approval_owner());
                let answer =
                    crate::daemon::run_control::decide_decoded_approval(item.item, decision, owner);
                semantic(answer)
            }
            p::LedgerTransition::SetObservationControl { .. } => {
                p::CommandResult::Rejected(RejectionReason::Unresolved.reject(
                    p::Partition::LedgerTransition,
                    "observation control is unavailable",
                ))
            }
            p::LedgerTransition::SetAgentHarness { .. }
            | p::LedgerTransition::SetAgentTerminal { .. }
            | p::LedgerTransition::CreatePipeline => {
                let reason = RejectionReason::TargetMismatch;
                p::CommandResult::Rejected(
                    reason.reject(p::Partition::LedgerTransition, reason.message()),
                )
            }
            p::LedgerTransition::RenamePipeline { name } => semantic(send_edit(
                self.world,
                self.hands,
                circular_plan::ScopeId::root(),
                self.payload,
                Action::Rename(name),
            )),
            p::LedgerTransition::RetirePipeline => semantic(send_edit(
                self.world,
                self.hands,
                circular_plan::ScopeId::root(),
                self.payload,
                Action::Retire,
            )),
        }
    }
}
impl p::LifecyclePort<u32> for LifecyclePort<'_> {
    type Rejection = w::Rejected;
    fn dispatch_lifecycle(
        &mut self,
        _: &p::CorrelationId<u32>,
        control: p::Lifecycle,
    ) -> p::CommandResult<p::LifecycleAccepted, w::Rejected> {
        let result = match control {
            p::Lifecycle::Resume => crate::daemon::run_control::start(self.world),
            p::Lifecycle::Pause { mode } => crate::daemon::run_control::stop(self.world, mode),
        };
        match result {
            p::LifecycleResult::Accepted(a) => p::CommandResult::Accepted(a),
            p::LifecycleResult::Rejected(r) => p::CommandResult::Rejected(r),
        }
    }
}
impl p::QueryPort<u32> for QueryPort<'_> {
    type Name = String;
    type Arguments = Value;
    type Limit = Option<std::num::NonZeroU64>;
    type Cursor = Value;
    type Since = p::replay_payload::LogCut;
    type Page = p::QueryPageOf<Domain>;
    type Rejection = w::Rejected;
    fn dispatch_query(
        &mut self,
        _: &p::CorrelationId<u32>,
        q: p::QueryRequestOf<Domain>,
    ) -> Option<p::QueryResult<Self::Page, Self::Rejection>> {
        let page = match q.page() {
            p::PageStep::First { limit } => limit.map(|limit| w::PageRequest {
                limit,
                cursor: None,
            }),
            p::PageStep::Continue { limit, cursor } => limit.map(|limit| w::PageRequest {
                limit,
                cursor: Some(cursor.clone()),
            }),
        };
        let request = w::Query {
            since: q.since().cloned(),
            upto: q.upto().cloned(),
            name: q.name().clone(),
            args: q.arguments().clone(),
            page,
            lens: q.lens(),
        };
        let project = self.world.read().authoring.creation().project;
        if [request.since.as_ref(), request.upto.as_ref()]
            .into_iter()
            .flatten()
            .any(|cut| cut.project != project)
        {
            let reason = RejectionReason::ForeignPipeline;
            return Some(semantic_query(w::QueryResult::Rejected(
                reason.reject(p::Partition::Query, reason.message()),
            )));
        }
        let Self {
            header,
            world,
            execution,
            queries,
            lenses,
            wake,
        } = self;
        if request.upto.is_some() && request.lens.is_some() {
            return Some(semantic_query(w::QueryResult::Rejected(
                RejectionReason::Malformed.reject(
                    p::Partition::Query,
                    "specify at most one read bound, either upto or lens".to_owned(),
                ),
            )));
        }
        let replay = match lenses.named(request.lens) {
            Ok(lens) => lens,
            Err(message) => {
                return Some(semantic_query(w::QueryResult::Rejected(
                    RejectionReason::Unresolved.reject(p::Partition::Query, message),
                )));
            }
        };
        let registration = crate::daemon::query_catalog::registration(&request.name);
        let prefix = world.read();
        let crate::daemon::read_world::WorldRead {
            authoring,
            system,
            state_directory,
            ..
        } = &*prefix;
        let result = crate::daemon::query::prepare_registered_query(
            *header,
            request,
            registration,
            QueryRequestContext {
                settings: &prefix.settings,
                run: prefix.run(),
                replay_lens: replay,
                authoring,
                system,
                execution,
                state_directory,
                authoring_queries: queries,
                wake,
            },
        );
        result.map(semantic_query)
    }

    fn close_query(
        &mut self,
        _: &p::CorrelationId<u32>,
    ) -> p::QueryResult<Self::Page, Self::Rejection> {
        semantic_query(self.queries.close(self.header.correlation()))
    }
}
fn semantic_query(result: w::QueryResult) -> p::QueryResult<p::QueryPageOf<Domain>, w::Rejected> {
    match result {
        w::QueryResult::Rejected(r) => p::QueryResult::Rejected(r),
        w::QueryResult::Page(page) => {
            let end = match page.terminal {
                w::Terminal::Complete => p::PageEnd::Complete,
                w::Terminal::More(next) => p::PageEnd::More { next },
                w::Terminal::Diagnostic(code) => p::PageEnd::Diagnostic { code },
            };
            p::QueryResult::Accepted(p::QueryPage::new(
                page.anchor,
                page.items,
                end,
                page.cut,
                page.folded_from,
                page.reached,
            ))
        }
    }
}
impl<S: circular_transport::LocalByteStream<Error = std::io::Error>> p::SubscriptionPort<u32>
    for SubscriptionPort<'_, S>
{
    type Target = p::subscription_payload::Subscribe;
    type Credit = FrameCredits;
    type Opened = w::Accepted;
    type Credited = w::Accepted;
    type Closed = w::Accepted;
    type Rejection = w::Rejected;
    fn dispatch_subscribe(
        &mut self,
        correlation: &p::CorrelationId<u32>,
        s: p::Subscribe<Self::Target>,
    ) -> p::CommandResult<Self::Opened, Self::Rejection> {
        let s = s.target();
        let correlation = *correlation.value();
        let Self {
            world,
            subscriptions,
            lenses,
            wake,
            ..
        } = self;
        if crate::daemon::subscription_catalog::resolve(&s.target).is_some_and(|target| {
            target.answered_by() == crate::daemon::subscription_catalog::AnsweredBy::Actors
        }) {
            let system = world.read().system.clone();
            return semantic(subscriptions.slot(correlation, |live| {
                if crate::daemon::subscription_catalog::resolve(&s.target)
                    == Some(crate::daemon::subscription_catalog::SubscriptionTarget::SessionSignal)
                {
                    return crate::daemon::subscription::session_signal::open(
                        s,
                        correlation,
                        &system,
                        wake,
                        live,
                    );
                }
                crate::daemon::subscription::edge_depths::open(s, correlation, &system, wake, live)
            }));
        }
        let replay = match lenses.named(s.lens) {
            Ok(lens) => lens,
            Err(message) => {
                return p::CommandResult::Rejected(
                    RejectionReason::Unresolved.reject(p::Partition::Subscription, message),
                );
            }
        };
        if crate::daemon::subscription_catalog::resolve(&s.target).is_some_and(|target| {
            target.answered_by() == crate::daemon::subscription_catalog::AnsweredBy::StateJournal
        }) {
            let sources =
                match crate::daemon::subscription::records::Sources::of_read(&world.read(), replay)
                {
                    Ok(sources) => sources,
                    Err(message) => {
                        return p::CommandResult::Rejected(
                            RejectionReason::Unresolved.reject(p::Partition::Subscription, message),
                        );
                    }
                };
            return semantic(subscriptions.slot(correlation, |live| {
                crate::daemon::subscription::records::open(
                    s.args.clone(),
                    &sources,
                    correlation,
                    s.lens,
                    live,
                )
            }));
        }
        let world = world.read();
        let retained = world.history();
        semantic(subscriptions.slot(correlation, |live| {
            crate::daemon::subscription::subscribe_decoded(
                s.clone(),
                correlation,
                world.run().read(),
                &world.authoring,
                &retained,
                live,
                replay,
                world.authoring.creation().project,
            )
        }))
    }
    fn dispatch_credit(
        &mut self,
        correlation: &p::CorrelationId<u32>,
        n: p::PositiveCredit<FrameCredits>,
    ) -> p::CommandResult<Self::Credited, Self::Rejection> {
        let Self {
            stream,
            transport_failure,
            world,
            subscriptions,
            lenses,
            ..
        } = self;
        subscriptions.slot(*correlation.value(), |live| {
            let lens = match live.as_ref().and_then(Subscription::lens) {
                None => None,
                Some(key) => lenses.get(key),
            };
            credit_one(*stream, world, n, live, lens)
                .unwrap_or_else(|error| subscription_io_failure(transport_failure, error))
        })
    }
    fn dispatch_unsubscribe(
        &mut self,
        correlation: &p::CorrelationId<u32>,
    ) -> p::CommandResult<Self::Closed, Self::Rejection> {
        self.subscriptions.slot(*correlation.value(), |live| {
            crate::daemon::subscription::unsubscribe_live(self.stream, live)
                .map(semantic)
                .unwrap_or_else(|error| subscription_io_failure(self.transport_failure, error))
        })
    }
}

fn subscription_io_failure(
    transport_failure: &mut Option<SessionIoError>,
    error: SessionIoError,
) -> p::CommandResult<w::Accepted, w::Rejected> {
    *transport_failure = Some(error);
    p::CommandResult::Rejected(RejectionReason::SessionClosed.reject(
        p::Partition::Subscription,
        RejectionReason::SessionClosed.message(),
    ))
}

fn credit_one<S: circular_transport::LocalByteStream<Error = std::io::Error>>(
    stream: &mut S,
    world: &crate::daemon::read_world::SharedWorld,
    credit: p::PositiveCredit<FrameCredits>,
    live: &mut Option<Subscription>,
    lens: Option<&ReplayLens>,
) -> Result<p::CommandResult<w::Accepted, w::Rejected>, SessionIoError> {
    let result = crate::daemon::subscription::grant_credit(credit, live);
    Ok(semantic(match result {
        w::CommandResult::Accepted(_) => {
            if let Some(pending_after) = crate::daemon::subscription::pump_unrecorded(stream, live)?
            {
                return Ok(semantic(w::CommandResult::Accepted(
                    w::Accepted::Transition(
                        Value::object([("pending_after", Value::UInt(pending_after))]).unwrap(),
                    ),
                )));
            }
            let prefix = world.read();
            let retained = prefix.history();
            let bounded_records =
                crate::daemon::subscription::records::Sources::of_read(&prefix, lens);
            if bounded_records.is_err()
                && matches!(
                    live,
                    Some(Subscription {
                        source: crate::daemon::subscription::SubscriptionSource::Records { .. },
                        ..
                    })
                )
            {
                return Ok(semantic(w::CommandResult::Accepted(
                    w::Accepted::Transition(
                        Value::object([("pending_after", Value::UInt(0))]).unwrap(),
                    ),
                )));
            }
            let records = bounded_records.unwrap_or_else(|_| {
                crate::daemon::subscription::records::Sources::from_parts(
                    prefix.run().read(),
                    Some(&prefix.system),
                    prefix.authoring.creation(),
                )
            });
            let pending_after = pump_subscription(
                stream,
                live,
                prefix.run().read(),
                &prefix.authoring,
                &retained,
                &records,
                lens,
            )?;
            w::CommandResult::Accepted(w::Accepted::Transition(
                Value::object([("pending_after", Value::UInt(pending_after))]).unwrap(),
            ))
        }
        rejected => rejected,
    }))
}
