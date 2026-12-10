
use circular_core::{RecordedInstant, Stamp, Tick};
use circular_plan::ActorId;
use circular_runtime::{
    AgentHarnessName, ApprovalRequestOutcome, ApprovalSpec, ApprovalTicket, Effect, EffectFailure,
    EffectId, EffectOutcome, EffectTerm,
};
use std::collections::BTreeMap;
use std::task::{Context, Poll};

pub(crate) struct Pending {
    cause: Stamp<ActorId>,
    observed_at: RecordedInstant,
    term: Option<EffectTerm>,
    effect: Effect,
    state: Waiting,
    retried: Option<u32>,
}

enum Waiting {
    Unsubmitted,
    Submitted {
        force_paused: bool,
        retry_on_wait: bool,
    },
    Answered,
    Approval,
    Failed(EffectFailure),
    Retry(Tick),
    Slot(std::sync::Arc<crate::process_slots::ProcessPermit>),
    Harness(HarnessWait),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HarnessWait {
    Unbound,
    ProgramNotExecutable,
    VersionUnsupported,
    TerminalUnbound,
    TerminalProgramNotExecutable,
}

impl HarnessWait {
    pub(crate) fn reason(self) -> circular_protocol::actor_events::ActorHealthReason {
        use circular_protocol::actor_events::{ActorHealthReason, ActorHealthReasonCode};
        match self {
            Self::Unbound => ActorHealthReason {
                code: ActorHealthReasonCode::HarnessUnbound,
                detail: circular_core::Value::Null,
            },
            Self::ProgramNotExecutable => ActorHealthReason {
                code: ActorHealthReasonCode::HarnessUnusable,
                detail: crate::activation_detail::agent_harness::PROGRAM_NOT_EXECUTABLE.to_value(),
            },
            Self::VersionUnsupported => ActorHealthReason {
                code: ActorHealthReasonCode::HarnessVersionUnsupported,
                detail: circular_core::Value::Null,
            },
            Self::TerminalUnbound => ActorHealthReason {
                code: ActorHealthReasonCode::TerminalUnbound,
                detail: circular_core::Value::Null,
            },
            Self::TerminalProgramNotExecutable => ActorHealthReason {
                code: ActorHealthReasonCode::TerminalUnusable,
                detail: crate::activation_detail::agent_terminal::PROGRAM_NOT_EXECUTABLE.to_value(),
            },
        }
    }
}

struct Request {
    cause: Stamp<ActorId>,
    term: EffectTerm,
    target: EffectId,
}

pub(crate) enum Decided {
    Approved { standing: Option<EffectId> },
    Failed(EffectOutcome<EffectId>),
}

pub(crate) struct EffectPort {
    diagnostics: crate::diagnostics::Diagnostics,
    registry: crate::DirectEffectExecutorRegistry,
    pause: Option<bool>,
    listener: bool,
    worker: Option<super::worker::Mailbox>,
    closing: bool,
    pending: BTreeMap<EffectId, Pending>,
    requests: BTreeMap<EffectId, Request>,
    schedule: crate::effect_retry::RetrySchedule,
    draining: Vec<crate::DirectEffectExecutorRegistry>,
    slots: Option<std::sync::Arc<crate::process_slots::ProcessSlots>>,
    settled: std::collections::VecDeque<EffectOutcome<EffectId>>,
    peer: Option<super::peer::PeerPort>,
    /// This agent's declared harness, shared by both session forms. Only a binding
    /// message for this name can replace the local executor and endpoint bridge.
    harness: Option<AgentHarnessName>,
    terminal: Option<circular_runtime::AgentTerminalName>,
    session_binding: Option<super::harness::Binding>,
    session_tools: circular_core::Value,
    result_schema: Option<circular_core::Value>,
    session_transport: circular_actors::agent_actor::AgentTransport,
    instructions: Option<String>,
    model: Option<String>,
    working_folder: Option<std::path::PathBuf>,
    session_signals: super::harness::SignalControl,
    active_session_open: Option<EffectId>,
}

#[allow(clippy::too_many_arguments)]
fn dispatch(
    diagnostics: &crate::diagnostics::Diagnostics,
    pause: Option<bool>,
    closing: bool,
    active_session_open: Option<&EffectId>,
    harness: Option<&AgentHarnessName>,
    registry: &mut crate::DirectEffectExecutorRegistry,
    slots: Option<&std::sync::Arc<crate::process_slots::ProcessSlots>>,
    settled: &mut std::collections::VecDeque<EffectOutcome<EffectId>>,
    id: &EffectId,
    pending: &mut Pending,
) {
    let is_open = matches!(pending.effect, Effect::HarnessOpen { .. });
    if is_open && let Some(owner_id) = active_session_open {
        if owner_id != id {
            if pause == Some(true) || closing {
                interrupt(settled, id, pending, true);
            } else {
                pending.state = Waiting::Answered;
                settled.push_back(EffectOutcome::new(
                    id.clone(),
                    Err(EffectFailure::InterpreterFault(
                        circular_runtime::InterpreterFault::InvalidInput,
                    )),
                ));
            }
            return;
        }
        if pause.is_some() {
            if closing {
                interrupt(settled, id, pending, true);
            } else {
                pending.state = Waiting::Unsubmitted;
            }
            return;
        }
    }
    let closing_control = closing
        && matches!(
            &pending.effect,
            Effect::HarnessSend { command, .. } if matches!(command.op(), "close" | "interrupt")
        );
    if !closing_control {
        match pause {
            Some(true) => {
                interrupt(settled, id, pending, true);
                return;
            }
            Some(false) => {
                if closing {
                    interrupt(settled, id, pending, true);
                }
                return;
            }
            None => {}
        }
    }
    pending.state = Waiting::Submitted {
        force_paused: false,
        retry_on_wait: false,
    };
    let submitted = match (&pending.effect, slots) {
        (Effect::Spawn { .. }, Some(slots)) => match slots.reserve(id, usize::MAX) {
            None => {
                settled.push_back(EffectOutcome::new(
                    id.clone(),
                    Err(EffectFailure::InterpreterFault(
                        circular_runtime::InterpreterFault::ResourceExhausted,
                    )),
                ));
                return;
            }
            Some(permit) if !permit.ready() => {
                pending.state = Waiting::Slot(permit);
                return;
            }
            Some(permit) => registry.submit_leased(id.clone(), &pending.effect, permit),
        },
        _ => registry.submit(id.clone(), &pending.effect),
    };
    match submitted {
        Ok(()) => {}
        Err(crate::direct_effect::DirectExecutorSubmitError::MissingExecutor(
            crate::DirectExecutorSelector::AgentHarness(missing),
        )) if harness == Some(&missing) => {
            if closing {
                let was_open = matches!(pending.effect, Effect::HarnessOpen { .. });
                interrupt(settled, id, pending, true);
                if was_open {
                    registry.begin_cancel();
                }
            } else {
                pending.state = Waiting::Harness(HarnessWait::Unbound);
            }
        }
        Err(crate::direct_effect::DirectExecutorSubmitError::ExecutorRejected(ref rejected))
            if submit_error_harness_wait(harness, rejected).is_some() =>
        {
            if closing {
                let was_open = matches!(pending.effect, Effect::HarnessOpen { .. });
                interrupt(settled, id, pending, true);
                if was_open {
                    registry.begin_cancel();
                }
            } else {
                pending.state = Waiting::Harness(
                    submit_error_harness_wait(harness, rejected).expect("harness wait"),
                );
            }
        }
        Err(error) => refused(diagnostics, settled, id, &error),
    }
}

fn submit_error_harness_wait(
    harness: Option<&AgentHarnessName>,
    error: &circular_runtime::SubmitError<EffectId>,
) -> Option<HarnessWait> {
    match error {
        circular_runtime::SubmitError::Unbound if harness.is_some() => Some(HarnessWait::Unbound),
        circular_runtime::SubmitError::ProgramNotExecutable if harness.is_some() => {
            Some(HarnessWait::ProgramNotExecutable)
        }
        circular_runtime::SubmitError::HarnessVersionUnsupported if harness.is_some() => {
            Some(HarnessWait::VersionUnsupported)
        }
        circular_runtime::SubmitError::TerminalUnbound => Some(HarnessWait::TerminalUnbound),
        circular_runtime::SubmitError::TerminalProgramNotExecutable => {
            Some(HarnessWait::TerminalProgramNotExecutable)
        }
        _ => None,
    }
}

fn interrupt(
    settled: &mut std::collections::VecDeque<EffectOutcome<EffectId>>,
    id: &EffectId,
    pending: &mut Pending,
    live: bool,
) {
    let failure = EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::Interrupted);
    if live {
        settled.push_back(EffectOutcome::new(id.clone(), Err(failure)));
        pending.state = Waiting::Submitted {
            force_paused: false,
            retry_on_wait: false,
        };
    } else {
        pending.state = Waiting::Failed(failure);
    }
}

fn refused(
    diagnostics: &crate::diagnostics::Diagnostics,
    settled: &mut std::collections::VecDeque<EffectOutcome<EffectId>>,
    id: &EffectId,
    error: &dyn std::fmt::Display,
) {
    diagnostics.send(format!(
        "circular-kernel: effect {id:?} was not submitted: {error}"
    ));
    settled.push_back(EffectOutcome::new(
        id.clone(),
        Err(EffectFailure::InterpreterFault(
            circular_runtime::InterpreterFault::Other,
        )),
    ));
}

pub(crate) fn judged_session_transport(
    declared: Option<&crate::harness_adapter::DeclaredHarness>,
    folded: &circular_runtime::FoldedConfig,
) -> Result<
    Option<circular_actors::agent_actor::AgentTransport>,
    crate::activation_detail::RegistrationFailure,
> {
    use crate::activation_detail::RegistrationFailure;
    use crate::harness_adapter::{SessionAsk, judge_declaration};
    let ask = SessionAsk::for_declaration(declared, folded, &[]).map_err(|error| {
        let reason = error.to_string();
        RegistrationFailure::new(
            circular_actors::ProductFactoryError::Agent(error).detail(),
            reason,
        )
    })?;
    judge_declaration(declared, &ask).map_err(|refusal| {
        RegistrationFailure::new(
            circular_actors::FailureDetail::new("agent.invalid_config", Some(refusal.slot())),
            refusal.to_string(),
        )
    })
}

impl EffectPort {
    pub(crate) fn of(
        actor: &circular_plan::ActorId,
        execution: &crate::execution_profile::ProductExecutionProfile,
        folded: &circular_runtime::FoldedConfig,
    ) -> Result<Option<Box<Self>>, crate::activation_detail::RegistrationFailure> {
        use crate::activation_detail::{RegistrationFailure, activation};
        if folded.actor_type() == circular_core::ActorType::Webhook {
            return Ok(None);
        }
        let spec = circular_actors::get(folded.actor_type());
        let Some(stand_ins) = spec.effect().stand_ins() else {
            return Ok(None);
        };
        let filesystem = crate::actor_capability::filesystem(folded);
        let egress =
            circular_actors::capability_config::egress(folded.value()).map_err(|error| {
                RegistrationFailure::new(activation::CAPABILITIES_ADMISSION, error.to_string())
            })?;
        let listener = folded.actor_type() == circular_core::ActorType::File
            && circular_actors::file_actor::is_tail_config(folded);
        let harness = stand_ins
            .get(circular_runtime::EffectCtor::AgentInvoke)
            .map(|_| {
                crate::execution_profile::ProductExecutionProfile::agent_harness_from_config(Ok(
                    folded,
                ))
            })
            .transpose()
            .map_err(|reason| {
                RegistrationFailure::new(
                    circular_actors::ProductFactoryError::Agent(
                        circular_actors::AgentFactoryError::Config(
                            circular_actors::config::ConfigRejection::Missing("harness"),
                        ),
                    )
                    .detail(),
                    reason,
                )
            })?;
        let instructions = stand_ins
            .get(circular_runtime::EffectCtor::AgentInvoke)
            .map(|_| circular_actors::agent_actor::declared_instructions(folded))
            .transpose()
            .map_err(|error| {
                let reason = error.to_string();
                RegistrationFailure::new(
                    circular_actors::ProductFactoryError::Agent(error).detail(),
                    reason,
                )
            })?
            .flatten();
        let model = stand_ins
            .get(circular_runtime::EffectCtor::AgentInvoke)
            .map(|_| circular_actors::agent_actor::declared_model(&folded))
            .transpose()
            .map_err(|error| {
                let reason = error.to_string();
                RegistrationFailure::new(
                    circular_actors::ProductFactoryError::Agent(error).detail(),
                    reason,
                )
            })?
            .flatten();
        let declared = harness
            .as_ref()
            .and_then(|h| execution.authoring_bindings().harness_declaration(h));
        let session_transport = match harness.as_ref() {
            Some(_) => judged_session_transport(declared, folded)?,
            None => None,
        };
        let spawn = harness.as_ref().filter(|_| session_transport.is_some());
        let worker: Option<super::worker::Mailbox> = None;
        let notify_sink = (folded.actor_type() == circular_core::ActorType::Notify)
            .then(|| circular_actors::notify_actor::declared_sink(folded).ok())
            .flatten();
        let registry = execution
            .effect_registry(
                &filesystem,
                &egress,
                harness.as_ref(),
                worker.clone(),
                notify_sink.as_ref(),
                |effect| {
                    stand_ins.get(effect).is_some()
                        && !(listener
                            && matches!(
                                effect,
                                circular_runtime::EffectCtor::FileRead
                                    | circular_runtime::EffectCtor::FileWrite
                            ))
                },
            )
            .map_err(|error| {
                RegistrationFailure::new(
                    activation::EFFECT_EXECUTOR_REGISTRATION,
                    error.to_string(),
                )
            })?;
        let schedule = match circular_actors::retry_config::declared(folded.value())
            .map_err(|reason| RegistrationFailure::new(activation::RETRY_ADMISSION, reason))?
        {
            Some(waits) => crate::effect_retry::RetrySchedule::from_checked_ms(waits),
            None => execution.effect_retry().clone(),
        };
        let terminal = if harness.is_some() {
            circular_actors::agent_actor::declared_terminal(folded)
                .map_err(|error| {
                    RegistrationFailure::new(
                        circular_actors::ProductFactoryError::Agent(error).detail(),
                        "agent terminal config was refused",
                    )
                })?
                .filter(|name| name.as_str() != circular_runtime::AgentTerminalName::TTY)
        } else {
            None
        };
        let working_folder = stand_ins
            .get(circular_runtime::EffectCtor::AgentInvoke)
            .map(|_| circular_actors::agent_actor::declared_working_folder(folded))
            .transpose()
            .map_err(|error| {
                let reason = error.to_string();
                RegistrationFailure::new(
                    circular_actors::ProductFactoryError::Agent(error).detail(),
                    reason,
                )
            })?
            .flatten()
            .map(|path| path.as_path().to_path_buf());
        Ok(Some(Box::new(Self {
            diagnostics: execution.diagnostics(),
            registry,
            pause: None,
            listener,
            worker,
            closing: false,
            pending: BTreeMap::new(),
            requests: BTreeMap::new(),
            schedule,
            draining: Vec::new(),
            slots: stand_ins
                .get(circular_runtime::EffectCtor::Spawn)
                .and_then(|_| execution.process_slots()),
            settled: std::collections::VecDeque::new(),
            peer: execution.peer_port(actor, folded)?,
            session_binding: spawn.filter(|_| session_transport.is_some()).map(|h| {
                super::harness::Binding::Initial(super::harness::SessionBindings {
                    harness: super::harness::BindingState::Standing(execution.session_binding(h)),
                    terminal: match &terminal {
                        None => super::harness::TerminalSelection::Tty,
                        Some(name) => super::harness::TerminalSelection::Named(
                            execution.terminal_binding(name),
                        ),
                    },
                    closing: None,
                })
            }),
            session_tools: folded
                .value()
                .as_object()
                .and_then(|o| o.get("tools"))
                .cloned()
                .unwrap_or_else(|| circular_core::Value::array([])),
            result_schema: folded
                .value()
                .as_object()
                .and_then(|o| o.get("result_schema"))
                .cloned(),
            session_transport: session_transport
                .unwrap_or(circular_actors::agent_actor::AgentTransport::Pipe),
            session_signals: Default::default(),
            active_session_open: None,
            instructions,
            model,
            working_folder,
            harness,
            terminal,
        })))
    }

    pub(crate) fn worker(&self) -> Option<&super::worker::Mailbox> {
        self.worker.as_ref()
    }

    pub(crate) fn session_transport(&self) -> Option<circular_actors::agent_actor::AgentTransport> {
        self.has_session().then_some(self.session_transport)
    }

    pub(crate) fn has_session(&self) -> bool {
        self.session_binding.is_some()
    }

    pub(crate) fn owns_session_inlet(&self, inlet: &circular_core::PortId) -> bool {
        self.has_session() && inlet == &circular_actors::AGENT_SESSION_INLET.id()
    }

    /// The sends a closing actor waits for when this session ends. Those waiting here for
    /// approval, submission or a binding are interrupted now: a permission held for the old
    /// child cannot be dispatched to its replacement. Those already submitted, to the executor
    /// or to this port's settlement queue, are returned uncut and settle where they are held.
    pub(crate) fn session_ended(&mut self, open: &EffectId, live: bool) -> Vec<EffectId> {
        if self.active_session_open.as_ref() != Some(open)
            || !self
                .pending
                .get(open)
                .is_some_and(|p| matches!(p.effect, Effect::HarnessOpen { .. }))
        {
            return Vec::new();
        }
        self.active_session_open = None;
        let mut ended = Vec::new();
        for (id, pending) in &mut self.pending {
            if !matches!(pending.effect, Effect::HarnessSend { .. }) {
                continue;
            }
            match pending.state {
                Waiting::Approval | Waiting::Unsubmitted | Waiting::Harness(_) => {
                    interrupt(&mut self.settled, id, pending, live);
                    ended.push(id.clone());
                }
                Waiting::Submitted { .. } => ended.push(id.clone()),
                _ => {}
            }
        }
        ended
    }
    pub(crate) fn bind_session(
        &mut self,
        entrance: super::system::Entrance,
        edit: Option<super::capability::Capability<super::capability::Edit>>,
    ) {
        if let Some(worker) = &self.worker {
            worker.bind(entrance.clone());
        }
        if let Some(super::harness::Binding::Initial(initial)) = &self.session_binding {
            let initial = initial.clone();
            let (sender, bindings) = tokio::sync::mpsc::unbounded_channel();
            self.session_binding = Some(super::harness::Binding::Attached(sender));
            self.registry
                .register(
                    [
                        crate::DirectExecutorSelector::Constructor(
                            circular_runtime::EffectCtor::HarnessOpen,
                        ),
                        crate::DirectExecutorSelector::Constructor(
                            circular_runtime::EffectCtor::HarnessSend,
                        ),
                        crate::DirectExecutorSelector::Constructor(
                            circular_runtime::EffectCtor::Edit,
                        ),
                    ],
                    super::harness::SessionInterpreter::new(
                        initial,
                        bindings,
                        edit,
                        self.session_tools.clone(),
                        self.result_schema.clone(),
                        self.session_transport,
                        self.instructions.clone(),
                        self.model.clone(),
                        self.working_folder.clone(),
                        entrance,
                        self.session_signals.clone(),
                        self.diagnostics.clone(),
                    ),
                )
                .expect("session owns these executors");
        }
    }
    pub(crate) fn type_keys(&self, bytes: Vec<u8>, reply: crate::harness_session::KeyReply) {
        if !self.has_session()
            || self.session_transport == circular_actors::agent_actor::AgentTransport::Pipe
        {
            reply.answer(Err(
                circular_protocol::rejection_code::RejectionReason::InputNotAccepted,
            ));
            return;
        }
        self.session_signals.type_keys(bytes, reply);
    }
    pub(crate) fn subscribe_signal(&self, subscriber: crate::harness_session::SignalSender) {
        if !self.has_session()
            || self.session_transport == circular_actors::agent_actor::AgentTransport::Pipe
        {
            return;
        }
        self.session_signals.subscribe(subscriber);
    }
    pub(crate) fn resize_terminal(
        &self,
        cols: u64,
        rows: u64,
    ) -> Result<(), circular_protocol::rejection_code::RejectionReason> {
        use circular_actors::agent_actor::AgentTransport;
        if !self.has_session() {
            return Err(circular_protocol::rejection_code::RejectionReason::InputNotAccepted);
        }
        match self.session_transport {
            AgentTransport::Pipe => {
                Err(circular_protocol::rejection_code::RejectionReason::InputNotAccepted)
            }
            AgentTransport::Pty => self
                .session_signals
                .resize(crate::harness_session::TerminalSize::from_cells(cols, rows)),
        }
    }
    pub(crate) fn bind_listener(
        &mut self,
        plan: super::source::ListenerPlan,
        entrance: super::system::Entrance,
        paused: bool,
        positions: super::source::ListenerPositions,
    ) {
        self.registry
            .register(
                [crate::DirectExecutorSelector::Constructor(
                    circular_runtime::EffectCtor::FileRead,
                )],
                super::source::ListenerInterpreter::new(plan, entrance, paused, positions),
            )
            .expect("the listener reserves its FileRead executor at assembly");
    }

    pub(crate) fn stands(&self, effect: circular_runtime::EffectCtor) -> bool {
        effect == circular_runtime::EffectCtor::HarnessOpen
            || (self.worker.is_some() && effect == circular_runtime::EffectCtor::Spawn)
            || effect.is_external_entry()
            || (self.listener && effect == circular_runtime::EffectCtor::FileRead)
    }

    pub(crate) fn begin(
        &mut self,
        id: EffectId,
        effect: Effect,
        cause: Stamp<ActorId>,
        observed_at: RecordedInstant,
        live: bool,
    ) {
        let term = EffectTerm::from_effect(&effect);
        let retried =
            (crate::effect_retry::may_retry(&effect) && !self.schedule.is_empty()).then_some(0);
        let mut pending = Pending {
            cause,
            observed_at,
            term,
            effect,
            state: Waiting::Unsubmitted,
            retried,
        };
        if self.has_session()
            && matches!(pending.effect, Effect::HarnessOpen { .. })
            && self.active_session_open.is_none()
        {
            self.active_session_open = Some(id.clone());
        }
        let is_session_close = matches!(
            &pending.effect,
            Effect::HarnessSend { command, .. } if command.op() == "close"
        );
        if live {
            dispatch(
                &self.diagnostics,
                self.pause,
                self.closing,
                self.active_session_open.as_ref(),
                self.harness.as_ref(),
                &mut self.registry,
                self.slots.as_ref(),
                &mut self.settled,
                &id,
                &mut pending,
            );
            if is_session_close && matches!(pending.state, Waiting::Submitted { .. }) {
                for existing in self.pending.values_mut() {
                    if matches!(existing.effect, Effect::HarnessOpen { .. })
                        && matches!(existing.state, Waiting::Harness(_))
                    {
                        existing.state = Waiting::Submitted {
                            force_paused: false,
                            retry_on_wait: false,
                        };
                    }
                }
            }
        }
        self.pending.insert(id, pending);
    }

    pub(crate) fn begin_peer(
        &mut self,
        id: EffectId,
        effect: circular_runtime::PeerEffect,
        cause: Stamp<ActorId>,
        observed_at: RecordedInstant,
        live: bool,
    ) -> bool {
        let Some(peer) = self.peer.as_mut() else {
            return false;
        };
        peer.begin(id, effect, cause, observed_at, live);
        true
    }

    pub(crate) fn recorded_peer_receive(&mut self, id: &EffectId) {
        if let Some(peer) = self.peer.as_mut() {
            peer.recorded_receive(id);
        }
    }

    pub(crate) fn knows(&self, id: &EffectId) -> bool {
        self.recorded(id).is_some()
    }

    pub(crate) fn hold(
        &mut self,
        request: EffectId,
        target: EffectId,
        effect: Effect,
        cause: Stamp<ActorId>,
        observed_at: RecordedInstant,
    ) -> Result<(ApprovalSpec, EffectTerm), String> {
        let term =
            EffectTerm::from_effect(&effect).ok_or("approval requires an external effect term")?;
        let spec = ApprovalSpec::new(target.clone());
        self.requests.insert(
            request.clone(),
            Request {
                cause: cause.clone(),
                term: EffectTerm::RequestApproval(spec.clone()),
                target: target.clone(),
            },
        );
        self.pending.insert(
            target,
            Pending {
                cause,
                observed_at,
                term: Some(term.clone()),
                retried: (crate::effect_retry::may_retry(&effect) && !self.schedule.is_empty())
                    .then_some(0),
                effect,
                state: Waiting::Approval,
            },
        );
        Ok((spec, term))
    }

    pub(crate) fn recorded(&self, id: &EffectId) -> Option<(Stamp<ActorId>, Option<EffectTerm>)> {
        if let Some(pending) = self.pending.get(id) {
            return Some((pending.cause.clone(), pending.term.clone()));
        }
        if let Some(recorded) = self.peer.as_ref().and_then(|peer| peer.recorded(id)) {
            return Some(recorded);
        }
        self.requests
            .get(id)
            .map(|request| (request.cause.clone(), Some(request.term.clone())))
    }

    pub(crate) fn requests(&self) -> impl Iterator<Item = &EffectId> {
        self.requests.keys()
    }

    pub(crate) fn is_request(&self, id: &EffectId) -> bool {
        self.requests.contains_key(id)
    }

    pub(crate) fn decided(
        &mut self,
        request: &EffectId,
        decision: Result<ApprovalRequestOutcome<EffectId>, EffectFailure>,
        live: bool,
    ) -> Option<Decided> {
        let Some(Request { target, .. }) = self.requests.remove(request) else {
            return None;
        };
        let standing = self
            .pending
            .get(&target)
            .is_some_and(|pending| self.stands(pending.effect.constructor()));
        let Some(pending) = self.pending.get_mut(&target) else {
            return None;
        };
        if !matches!(pending.state, Waiting::Approval) {
            return None;
        }
        match decision {
            Ok(ApprovalRequestOutcome::Approved(ticket)) => {
                attach_ticket(&mut pending.effect, ticket);
                pending.term = EffectTerm::from_effect(&pending.effect);
                pending.state = Waiting::Unsubmitted;
                if live {
                    dispatch(
                        &self.diagnostics,
                        self.pause,
                        self.closing,
                        self.active_session_open.as_ref(),
                        self.harness.as_ref(),
                        &mut self.registry,
                        self.slots.as_ref(),
                        &mut self.settled,
                        &target,
                        pending,
                    );
                }
                Some(Decided::Approved {
                    standing: standing.then_some(target),
                })
            }
            Ok(ApprovalRequestOutcome::Denied) => {
                pending.state = Waiting::Failed(EffectFailure::ApprovalDenied);
                Some(Decided::Failed(EffectOutcome::new(
                    target,
                    Err(EffectFailure::ApprovalDenied),
                )))
            }
            Err(failure) => {
                pending.state = Waiting::Failed(failure.clone());
                Some(Decided::Failed(EffectOutcome::new(target, Err(failure))))
            }
        }
    }

    pub(crate) fn recorded_peer_result(&mut self, outcome: &circular_runtime::OutcomePayload) {
        if let Some(peer) = &mut self.peer {
            peer.recorded_result(outcome);
        }
    }

    pub(crate) fn rebind(
        &mut self,
        harness: &AgentHarnessName,
        executor: Option<&crate::execution_profile::HarnessBinding>,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) -> bool {
        if self.harness.as_ref() != Some(harness) {
            return false;
        }
        let adjusted = executor
            .cloned()
            .map(|binding| execution.apply_profile_state(binding));
        let executor = adjusted.as_ref();
        if let Some(binding) = &mut self.session_binding {
            let updated = executor.and_then(|e| e.session.clone());
            let delivered = self.session_signals.rebound(updated.clone());
            let next = if delivered {
                super::harness::BindingState::Standing(updated)
            } else {
                super::harness::BindingState::Rebound(updated)
            };
            binding.update(super::harness::BindingUpdate::Harness(next));
            self.release_harness_waits();
            return true;
        }
        let mut registry = self.registry.empty_on_same_vault();
        if let Some(interpreter) = executor.and_then(|binding| binding.invoke_executor(execution)) {
            registry
                .register_boxed(
                    [crate::DirectExecutorSelector::AgentHarness(harness.clone())],
                    interpreter,
                )
                .expect("an empty registry takes one harness executor");
        }
        if let Some(force) = self.pause {
            registry.pause(force);
        }
        let before = std::mem::replace(&mut self.registry, registry);
        if self.awaiting() {
            self.draining.push(before);
        }
        if let Some(peer) = &mut self.peer {
            peer.rebind(executor);
        }
        self.release_harness_waits();
        true
    }

    pub(crate) fn rebind_terminal(
        &mut self,
        name: &circular_runtime::AgentTerminalName,
        terminal: Option<&crate::harness_session::TerminalBinding>,
    ) {
        if self.terminal.as_ref() != Some(name) {
            return;
        }
        if let Some(binding) = &mut self.session_binding {
            binding.update(super::harness::BindingUpdate::Terminal(terminal.cloned()));
            self.release_harness_waits();
        }
    }

    /// Re-dispatch calls held on `Waiting::Harness(_)` and re-evaluate waiting peer ports
    /// without interrupting any active turn, session, or bound peer socket.
    pub(crate) fn release_waiting_harnesses(
        &mut self,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) -> bool {
        self.release_harness_waits();
        if let Some(peer) = &mut self.peer {
            let binding = self
                .harness
                .as_ref()
                .and_then(|harness| execution.resolved_agent_binding(harness));
            return peer.release_if_waiting(binding.as_ref());
        }
        false
    }

    fn release_harness_waits(&mut self) {
        self.drain_deferred_waits();
        for (id, pending) in &mut self.pending {
            match &mut pending.state {
                Waiting::Harness(_) => {
                    pending.state = Waiting::Unsubmitted;
                    dispatch(
                        &self.diagnostics,
                        self.pause,
                        self.closing,
                        self.active_session_open.as_ref(),
                        self.harness.as_ref(),
                        &mut self.registry,
                        self.slots.as_ref(),
                        &mut self.settled,
                        id,
                        pending,
                    );
                }
                Waiting::Submitted {
                    force_paused: false,
                    retry_on_wait,
                } => {
                    *retry_on_wait = true;
                }
                _ => {}
            }
        }
    }

    pub(crate) fn edit_pending(&self) -> Option<RecordedInstant> {
        self.pending
            .values()
            .filter(|pending| matches!(pending.effect, Effect::Edit { .. }))
            .map(|pending| pending.observed_at)
            .min()
    }

    pub(crate) fn harness_wait(&self) -> Option<(HarnessWait, RecordedInstant)> {
        self.peer
            .as_ref()
            .and_then(super::peer::PeerPort::harness_wait)
            .or_else(|| {
                self.pending
                    .values()
                    .find_map(|pending| match pending.state {
                        Waiting::Harness(wait) => Some((wait, pending.observed_at)),
                        _ => None,
                    })
            })
    }

    pub(crate) fn harness(&self) -> Option<&AgentHarnessName> {
        self.harness.as_ref()
    }

    pub(crate) fn answered(&mut self, outcome: &EffectOutcome<EffectId>) {
        let id = outcome.correlation();
        if self.active_session_open.as_ref() == Some(id) {
            self.active_session_open = None;
        }
        if let Some(pending) = self.pending.get_mut(id) {
            pending.state = Waiting::Answered;
        }
        if let Some(peer) = self.peer.as_mut() {
            peer.answered(outcome);
        }
    }

    pub(crate) fn settle(&mut self, outcome: &EffectOutcome<EffectId>) {
        let id = outcome.correlation();
        if self.active_session_open.as_ref() == Some(id) {
            self.active_session_open = None;
        }
        self.pending.remove(id);
        self.requests.remove(id);
        if let Some(peer) = self.peer.as_mut() {
            peer.settle(outcome, self.closing);
        }
        if !self.awaiting() {
            self.draining.clear();
        }
    }

    pub(crate) fn settle_or_retry(
        &mut self,
        outcome: EffectOutcome<EffectId>,
        now: Tick,
        ticks_per_second: u32,
    ) -> Option<EffectOutcome<EffectId>> {
        let id = outcome.correlation().clone();
        if let Some(request) = self.requests.get(&id)
            && !self
                .pending
                .get(&request.target)
                .is_some_and(|pending| matches!(pending.state, Waiting::Approval))
        {
            return Some(EffectOutcome::new(id, Err(EffectFailure::EndpointGone)));
        }
        let Some(pending) = self.pending.get_mut(&id) else {
            return Some(outcome);
        };
        let Some(retried) = pending.retried else {
            return Some(outcome);
        };
        let Some(server_after) = crate::effect_retry::transient(&pending.effect, outcome.result())
        else {
            return Some(outcome);
        };
        let attempts = retried.saturating_add(1);
        let Some(wait) = self.schedule.wait_before(attempts) else {
            return Some(EffectOutcome::new(
                id,
                Err(EffectFailure::RetryExhausted { attempts }),
            ));
        };
        let after = wait.max(server_after.unwrap_or(0).saturating_mul(1000));
        self.diagnostics.send(format!(
            "circular: effect {id} attempt {attempts} failed with a transient error ({}). Retry {attempts} of {} is scheduled after {after} ms",
            match outcome.result() {
                Ok(circular_runtime::OutcomePayload::HttpResponse(response)) =>
                    format!("status {}", response.status()),
                Ok(payload) => payload.kind_tag().to_owned(),
                Err(failure) => failure.kind_tag().to_owned(),
            },
            self.schedule.ms().len(),
        ));
        pending.retried = Some(attempts);
        pending.state = Waiting::Retry(Tick::new(
            now.get().saturating_add(
                after
                    .saturating_mul(u64::from(ticks_per_second))
                    .div_ceil(1000),
            ),
        ));
        None
    }

    pub(crate) fn next_retry(&self) -> Option<Tick> {
        if self.pause.is_some() {
            return None;
        }
        self.pending
            .values()
            .filter_map(|pending| match pending.state {
                Waiting::Retry(at) => Some(at),
                _ => None,
            })
            .min()
    }

    pub(crate) fn release_retries(&mut self, now: Tick) {
        for (id, pending) in &mut self.pending {
            if matches!(pending.state, Waiting::Retry(at) if at <= now) {
                dispatch(
                    &self.diagnostics,
                    self.pause,
                    self.closing,
                    self.active_session_open.as_ref(),
                    self.harness.as_ref(),
                    &mut self.registry,
                    self.slots.as_ref(),
                    &mut self.settled,
                    id,
                    pending,
                );
            }
        }
    }

    pub(crate) fn pause(&mut self, force: bool, live: bool) {
        self.pause = Some(force);
        self.registry.pause(force);
        if let Some(peer) = self.peer.as_mut() {
            peer.pause(force);
        }
        for registry in &mut self.draining {
            registry.pause(force);
        }
        for (id, pending) in &mut self.pending {
            let cancelled = match &mut pending.state {
                Waiting::Submitted { force_paused, .. } => {
                    *force_paused |= force;
                    false
                }
                Waiting::Unsubmitted
                    if matches!(pending.effect, Effect::HarnessOpen { .. })
                        && self.active_session_open.as_ref() == Some(id) =>
                {
                    false
                }
                Waiting::Retry(_) => true,
                Waiting::Unsubmitted if self.listener => false,
                Waiting::Unsubmitted
                | Waiting::Slot(_)
                | Waiting::Approval
                | Waiting::Harness(_) => force,
                _ => false,
            };
            if cancelled {
                interrupt(&mut self.settled, id, pending, live);
            }
        }
    }

    pub(crate) fn replay_force_pause(&mut self, consumed: circular_core::ArrivalIndex) {
        for pending in self.pending.values_mut() {
            if pending.cause.sequence().get() >= consumed.get() {
                continue;
            }
            match pending.state {
                Waiting::Unsubmitted if self.listener => {}
                Waiting::Answered | Waiting::Failed(_) => {}
                _ => {
                    pending.state = Waiting::Failed(EffectFailure::InterpreterFault(
                        circular_runtime::InterpreterFault::Interrupted,
                    ));
                }
            }
        }
    }

    pub(crate) fn resume(&mut self) {
        if self.listener && self.closing {
            return;
        }
        let held = self.pause.take().is_some();
        self.registry.resume();
        if let Some(peer) = self.peer.as_mut() {
            peer.resume();
        }
        for registry in &mut self.draining {
            registry.resume();
        }
        if held {
            for (id, pending) in &mut self.pending {
                if matches!(pending.state, Waiting::Unsubmitted | Waiting::Harness(_)) {
                    dispatch(
                        &self.diagnostics,
                        self.pause,
                        self.closing,
                        self.active_session_open.as_ref(),
                        self.harness.as_ref(),
                        &mut self.registry,
                        self.slots.as_ref(),
                        &mut self.settled,
                        id,
                        pending,
                    );
                }
            }
        }
    }

    pub(crate) fn serial_close(&self) -> bool {
        self.peer.is_some() || self.worker.is_some()
    }

    pub(crate) fn closing(&mut self, live: bool, drain: bool) {
        self.closing = true;
        if self.listener || self.worker.is_some() {
            self.pause(true, live);
            self.registry.begin_cancel();
        }
        if self.has_session() {
            if let Some(binding) = &mut self.session_binding {
                binding.update(super::harness::BindingUpdate::Closing { drain });
            }
            self.drain_deferred_waits();
            let mut closed_unstarted_open = false;
            for (id, pending) in &mut self.pending {
                if matches!(
                    pending.effect,
                    Effect::HarnessOpen { .. } | Effect::HarnessSend { .. }
                ) && matches!(pending.state, Waiting::Unsubmitted | Waiting::Harness(_))
                {
                    closed_unstarted_open |= matches!(pending.effect, Effect::HarnessOpen { .. });
                    interrupt(&mut self.settled, id, pending, live);
                }
            }
            if closed_unstarted_open {
                self.registry.begin_cancel();
            }
        }
        if let Some(peer) = &mut self.peer {
            peer.closing();
        }
    }

    pub(crate) fn idle(&self) -> bool {
        self.pending.is_empty()
            && self.requests.is_empty()
            && self.settled.is_empty()
            && self.peer.as_ref().is_none_or(super::peer::PeerPort::idle)
    }

    pub(crate) fn awaiting(&self) -> bool {
        !self.settled.is_empty()
            || self
                .peer
                .as_ref()
                .is_some_and(super::peer::PeerPort::awaiting)
            || self.pending.values().any(|pending| {
                matches!(pending.state, Waiting::Submitted { .. } | Waiting::Slot(_))
            })
    }

    pub(crate) fn interrupt_replayed(&mut self) -> bool {
        let mut worker_interrupted = false;
        if let Some(peer) = self.peer.as_mut() {
            self.settled.extend(peer.interrupted());
        }
        for (id, pending) in &mut self.pending {
            let lost_child = self.worker.is_some()
                && matches!(pending.effect, Effect::Spawn { .. })
                && !matches!(pending.state, Waiting::Approval);
            worker_interrupted |= lost_child;
            if (lost_child
                || matches!(
                    pending.effect,
                    Effect::HarnessOpen { .. } | Effect::HarnessSend { .. }
                ))
                && !matches!(pending.state, Waiting::Answered)
            {
                interrupt(&mut self.settled, id, pending, true);
            }
        }
        worker_interrupted
    }

    pub(crate) fn resubmit(&mut self) -> Vec<EffectOutcome<EffectId>> {
        let mut denied: Vec<_> = self.settled.drain(..).collect();
        for (id, pending) in &mut self.pending {
            match &pending.state {
                Waiting::Unsubmitted if self.listener && self.closing => {
                    denied.push(EffectOutcome::new(
                        id.clone(),
                        Err(EffectFailure::InterpreterFault(
                            circular_runtime::InterpreterFault::Interrupted,
                        )),
                    ));
                }
                Waiting::Unsubmitted if self.listener && self.pause.is_some() => {}
                Waiting::Unsubmitted | Waiting::Retry(_) | Waiting::Harness(_) => {
                    dispatch(
                        &self.diagnostics,
                        self.pause,
                        self.closing,
                        self.active_session_open.as_ref(),
                        self.harness.as_ref(),
                        &mut self.registry,
                        self.slots.as_ref(),
                        &mut self.settled,
                        id,
                        pending,
                    );
                }
                Waiting::Failed(failure) => {
                    denied.push(EffectOutcome::new(id.clone(), Err(failure.clone())));
                }
                Waiting::Submitted { .. }
                | Waiting::Answered
                | Waiting::Approval
                | Waiting::Slot(_) => {}
            }
        }
        let (mut standing, short): (Vec<_>, Vec<_>) = denied.into_iter().partition(|outcome| {
            self.recorded(outcome.correlation())
                .and_then(|(_, term)| term)
                .is_some_and(|term| self.stands(term.constructor()))
        });
        standing.extend(short);
        standing
    }

    pub(crate) fn drain_deferred_waits(&mut self) -> bool {
        let mut changed = self
            .peer
            .as_mut()
            .is_some_and(super::peer::PeerPort::drain_version_wait);
        let current = self.draining.len();
        for index in 0..=current {
            while let Some((id, error)) = self
                .draining
                .get_mut(index)
                .unwrap_or(&mut self.registry)
                .take_deferred_wait()
            {
                let Some(pending) = self.pending.get_mut(&id) else {
                    continue;
                };
                let Waiting::Submitted {
                    force_paused,
                    retry_on_wait,
                } = pending.state
                else {
                    continue;
                };
                changed = true;
                if force_paused {
                    pending.state = Waiting::Answered;
                    self.settled.push_back(EffectOutcome::new(
                        id,
                        Err(EffectFailure::InterpreterFault(
                            circular_runtime::InterpreterFault::Interrupted,
                        )),
                    ));
                    continue;
                }
                match submit_error_harness_wait(self.harness.as_ref(), &error) {
                    Some(wait) => {
                        if self.closing {
                            let was_open = matches!(pending.effect, Effect::HarnessOpen { .. });
                            interrupt(&mut self.settled, &id, pending, true);
                            if was_open {
                                self.registry.begin_cancel();
                            }
                            continue;
                        }
                        pending.state = Waiting::Harness(wait);
                        if (index != current || retry_on_wait) && self.pause.is_none() {
                            dispatch(
                                &self.diagnostics,
                                self.pause,
                                self.closing,
                                self.active_session_open.as_ref(),
                                self.harness.as_ref(),
                                &mut self.registry,
                                self.slots.as_ref(),
                                &mut self.settled,
                                &id,
                                pending,
                            );
                        }
                    }
                    None => {
                        pending.state = Waiting::Answered;
                        let rejected =
                            crate::direct_effect::DirectExecutorSubmitError::ExecutorRejected(
                                error,
                            );
                        refused(&self.diagnostics, &mut self.settled, &id, &rejected);
                    }
                }
            }
        }
        changed
    }

    /// A deferred submission changes health without producing an effect outcome.
    pub(crate) fn poll_activity(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<Option<EffectOutcome<EffectId>>> {
        self.registry.set_outcome_waker(context.waker().clone());
        for registry in &mut self.draining {
            registry.set_outcome_waker(context.waker().clone());
        }
        if let Some(peer) = &self.peer {
            peer.set_outcome_waker(context.waker().clone());
        }
        if self.drain_deferred_waits() {
            return Poll::Ready(None);
        }
        self.next_outcome(context).map(Some)
    }

    #[cfg(test)]
    pub(crate) fn poll_outcome(
        &mut self,
        context: &mut Context<'_>,
    ) -> Poll<EffectOutcome<EffectId>> {
        match self.poll_activity(context) {
            Poll::Ready(None) => self.next_outcome(context),
            Poll::Ready(Some(outcome)) => Poll::Ready(outcome),
            Poll::Pending => Poll::Pending,
        }
    }

    fn next_outcome(&mut self, context: &mut Context<'_>) -> Poll<EffectOutcome<EffectId>> {
        for (id, pending) in &mut self.pending {
            if self.pause.is_some() {
                break;
            }
            let Waiting::Slot(permit) = &pending.state else {
                continue;
            };
            if !permit.ready() {
                permit.set_waker(context.waker().clone());
                continue;
            }
            let permit = permit.clone();
            pending.state = Waiting::Submitted {
                force_paused: false,
                retry_on_wait: false,
            };
            match self
                .registry
                .submit_leased(id.clone(), &pending.effect, permit)
            {
                Ok(()) => {}
                Err(crate::direct_effect::DirectExecutorSubmitError::MissingExecutor(
                    crate::DirectExecutorSelector::AgentHarness(missing),
                )) if self.harness.as_ref() == Some(&missing) => {
                    pending.state = Waiting::Harness(HarnessWait::Unbound);
                }
                Err(crate::direct_effect::DirectExecutorSubmitError::ExecutorRejected(
                    ref rejected,
                )) if submit_error_harness_wait(self.harness.as_ref(), rejected).is_some() => {
                    pending.state = Waiting::Harness(
                        submit_error_harness_wait(self.harness.as_ref(), rejected)
                            .expect("harness wait"),
                    );
                }
                Err(error) => refused(&self.diagnostics, &mut self.settled, id, &error),
            }
        }
        if let Some(outcome) = self.settled.pop_front() {
            return Poll::Ready(outcome);
        }
        if let Some(outcome) = self.registry.next_outcome(&self.diagnostics) {
            return Poll::Ready(outcome);
        }
        for registry in &mut self.draining {
            if let Some(outcome) = registry.next_outcome(&self.diagnostics) {
                return Poll::Ready(outcome);
            }
        }
        if let Some(peer) = self.peer.as_mut()
            && let Poll::Ready(outcome) = peer.poll()
        {
            return Poll::Ready(outcome);
        }
        Poll::Pending
    }
}

fn attach_ticket(effect: &mut Effect, approved: ApprovalTicket<EffectId>) {
    match effect {
        Effect::Http { ticket, .. }
        | Effect::FileRead { ticket, .. }
        | Effect::FileWrite { ticket, .. }
        | Effect::Spawn { ticket, .. }
        | Effect::Notify { ticket, .. }
        | Effect::AgentInvoke { ticket, .. }
        | Effect::HarnessSend { ticket, .. } => *ticket = Some(approved),
        Effect::HarnessOpen { .. }
        | Effect::Edit { .. }
        | Effect::RequestApproval { .. }
        | Effect::MutateInstance { .. }
        | Effect::Schedule { .. } => {
            unreachable!("only ticket-capable effects are held for approval")
        }
    }
}

#[derive(Default)]
pub(crate) struct Timers {
    armed: BTreeMap<EffectId, Armed>,
    dispatched: std::collections::BTreeSet<EffectId>,
}

pub(crate) struct Armed {
    pub(crate) deadline: Tick,
    pub(crate) correlation: u64,
}

impl Timers {
    pub(crate) fn arm(&mut self, id: EffectId, armed: Armed) {
        self.armed.insert(id, armed);
    }

    pub(crate) fn fired(&mut self, id: &EffectId) {
        self.armed.remove(id);
        self.dispatched.remove(id);
    }

    pub(crate) fn recorded(&mut self, id: &EffectId) {
        self.armed.remove(id);
        self.dispatched.insert(id.clone());
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.armed.is_empty() && self.dispatched.is_empty()
    }

    pub(crate) fn has_dispatched(&self) -> bool {
        !self.dispatched.is_empty()
    }

    pub(crate) fn to_value(&self) -> Option<circular_core::Value> {
        use circular_core::Value;
        let rows = self
            .armed
            .iter()
            .map(|(id, armed)| {
                Some(Value::array([
                    Value::bytes(id.encode().ok()?),
                    Value::UInt(armed.deadline.get()),
                    Value::UInt(armed.correlation),
                ]))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Value::Array(rows))
    }

    pub(crate) fn from_value(value: &circular_core::Value) -> Option<Self> {
        use circular_core::Value;
        let Value::Array(rows) = value else {
            return None;
        };
        let mut armed = BTreeMap::new();
        for row in rows {
            let [
                Value::Bytes(id),
                Value::UInt(deadline),
                Value::UInt(correlation),
            ] = row.as_array()?
            else {
                return None;
            };
            armed.insert(
                EffectId::decode(id).ok()?,
                Armed {
                    deadline: Tick::new(*deadline),
                    correlation: *correlation,
                },
            );
        }
        Some(Self {
            armed,
            dispatched: std::collections::BTreeSet::new(),
        })
    }

    pub(crate) fn next_deadline(&self) -> Option<Tick> {
        self.armed.values().map(|armed| armed.deadline).min()
    }

    pub(crate) fn due(&mut self, now: Tick) -> Vec<(EffectId, Armed)> {
        let due: Vec<EffectId> = self
            .armed
            .iter()
            .filter(|(_, armed)| armed.deadline <= now)
            .map(|(id, _)| id.clone())
            .collect();
        let mut fired: Vec<(EffectId, Armed)> = due
            .into_iter()
            .filter_map(|id| self.armed.remove(&id).map(|armed| (id, armed)))
            .collect();
        self.dispatched
            .extend(fired.iter().map(|(id, _)| id.clone()));
        fired.sort_by_key(|(_, armed)| armed.deadline);
        fired
    }
}
