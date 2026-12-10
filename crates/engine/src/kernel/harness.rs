//! This incarnation's standing harness effect and its command handle.
use super::system::Entrance;
#[path = "harness_accounts.rs"]
mod accounts;
#[path = "harness_edit.rs"]
mod editing;
use crate::harness_session::{HarnessSession, HarnessSessionEvent, SessionEvents, SessionFuture};
use crate::harness_session::{PrepareFailure, SessionBinding, TerminalBinding};
use circular_actors::AGENT_SESSION_INLET;
use circular_core::Value;
use circular_protocol::rejection_code::RejectionReason;
use circular_runtime::{
    Effect, EffectFailure, EffectId, EffectOutcome, HarnessCommand, Interpreter, InterpreterFault,
    OutcomePayload, SubmitError,
};
use std::sync::{Arc, Mutex};
use std::{collections::VecDeque, task::Poll};
use tokio::sync::mpsc;

pub(crate) enum Binding {
    Initial(SessionBindings),
    Attached(mpsc::UnboundedSender<BindingUpdate>),
}
impl Binding {
    pub(crate) fn update(&mut self, update: BindingUpdate) {
        match self {
            Self::Initial(initial) => initial.update(update),
            Self::Attached(sender) => sender
                .send(update)
                .expect("the actor owns its session interpreter"),
        }
    }
}
#[derive(Clone)]
pub(crate) enum TerminalSelection {
    Tty,
    Named(Option<TerminalBinding>),
}
#[derive(Clone)]
pub(crate) struct SessionBindings {
    pub(crate) harness: BindingState,
    pub(crate) terminal: TerminalSelection,
    pub(crate) closing: Option<bool>,
}
pub(crate) enum BindingUpdate {
    Harness(BindingState),
    Terminal(Option<TerminalBinding>),
    Closing { drain: bool },
}
impl SessionBindings {
    fn update(&mut self, update: BindingUpdate) {
        match update {
            BindingUpdate::Harness(harness) => self.harness = harness,
            BindingUpdate::Terminal(binding) => self.terminal = TerminalSelection::Named(binding),
            BindingUpdate::Closing { drain } => {
                self.closing = Some(self.closing.map_or(drain, |prev| prev && drain));
            }
        }
    }
}
#[derive(Clone)]
pub(crate) enum BindingState {
    Standing(Option<SessionBinding>),
    Rebound(Option<SessionBinding>),
}
impl BindingState {
    fn current(&self) -> &Option<SessionBinding> {
        match self {
            Self::Standing(binding) | Self::Rebound(binding) => binding,
        }
    }
    fn opening(&self) -> (Option<SessionBinding>, bool) {
        let binding = self.current().clone();
        let recheck = matches!(self, Self::Rebound(_));
        (binding, recheck)
    }
}
#[derive(Clone, Default)]
pub(crate) struct SignalControl(Arc<Mutex<SignalState>>);
#[derive(Default)]
struct SignalState {
    size: crate::harness_session::TerminalSize,
    opening_size: crate::harness_session::TerminalSize,
    commands: Option<mpsc::UnboundedSender<SessionInput>>,
    live_session: bool,
}
impl SignalControl {
    /// A standing session takes every binding change. A pipe session applies it at its
    /// next turn; a PTY session leaves it for its next opening.
    pub(crate) fn rebound(&self, binding: Option<SessionBinding>) -> bool {
        let state = self.0.lock().unwrap();
        state.live_session
            && state
                .commands
                .as_ref()
                .is_some_and(|commands| commands.send(SessionInput::Rebound(binding)).is_ok())
    }

    pub(crate) fn type_keys(&self, bytes: Vec<u8>, reply: crate::harness_session::KeyReply) {
        let mut state = self.0.lock().unwrap();
        if let Some(commands) = &state.commands {
            match commands.send(SessionInput::TypeKeys(bytes, reply)) {
                Ok(()) => return,
                Err(mpsc::error::SendError(SessionInput::TypeKeys(_, reply))) => {
                    state.commands = None;
                    state.live_session = false;
                    reply.answer(Err(RejectionReason::InputNotAccepted));
                    return;
                }
                Err(_) => unreachable!("sent keys"),
            }
        }
        reply.answer(Err(RejectionReason::InputNotAccepted));
    }
    pub(crate) fn subscribe(&self, subscriber: crate::harness_session::SignalSender) {
        let mut state = self.0.lock().unwrap();
        if let Some(commands) = &state.commands
            && commands.send(SessionInput::Subscriber(subscriber)).is_err()
        {
            state.commands = None;
            state.live_session = false;
        }
    }
    pub(crate) fn resize(
        &self,
        size: crate::harness_session::TerminalSize,
    ) -> Result<(), RejectionReason> {
        let mut state = self.0.lock().unwrap();
        let Some(commands) = &state.commands else {
            return Err(RejectionReason::InputNotAccepted);
        };
        if state.size != size {
            if commands.send(SessionInput::Resize(size)).is_err() {
                state.commands = None;
                state.live_session = false;
                return Err(RejectionReason::InputNotAccepted);
            }
            state.size = size;
            return Ok(());
        }
        if commands.is_closed() {
            state.commands = None;
            state.live_session = false;
            return Err(RejectionReason::InputNotAccepted);
        }
        Ok(())
    }
    fn attach_opening(&self, commands: mpsc::UnboundedSender<SessionInput>) {
        let mut state = self.0.lock().unwrap();
        state.opening_size = state.size;
        state.commands = Some(commands);
        state.live_session = false;
    }
    fn attach_live(
        &self,
        commands: mpsc::UnboundedSender<SessionInput>,
    ) -> crate::harness_session::TerminalSize {
        let mut state = self.0.lock().unwrap();
        state.commands = Some(commands);
        state.live_session = true;
        state.opening_size
    }
    fn retain_for_retry(
        &self,
        old_rx: &mut mpsc::UnboundedReceiver<SessionInput>,
    ) -> (
        mpsc::UnboundedSender<SessionInput>,
        mpsc::UnboundedReceiver<SessionInput>,
    ) {
        let mut state = self.0.lock().unwrap();
        let (new_tx, new_rx) = mpsc::unbounded_channel();
        state.commands = Some(new_tx.clone());
        state.live_session = false;
        while let Ok(input) = old_rx.try_recv() {
            if !matches!(
                input,
                SessionInput::Rebound(_) | SessionInput::Command(None, _) | SessionInput::Cancel
            ) {
                let _ = new_tx.send(input);
            }
        }
        (new_tx, new_rx)
    }
    fn detach_and_drain(
        &self,
        mut rx: Option<mpsc::UnboundedReceiver<SessionInput>>,
        key_rejection: RejectionReason,
    ) -> Vec<EffectId> {
        {
            let mut state = self.0.lock().unwrap();
            state.commands = None;
            state.live_session = false;
        }
        let mut command_ids = Vec::new();
        if let Some(rx) = &mut rx {
            while let Ok(input) = rx.try_recv() {
                match input {
                    SessionInput::TypeKeys(_, reply) => reply.answer(Err(key_rejection)),
                    SessionInput::Command(Some(cid), _) => command_ids.push(cid),
                    _ => {}
                }
            }
        }
        command_ids
    }
}
struct OpeningProbe {
    id: EffectId,
    binding: SessionBinding,
    recheck: bool,
    terminal: Option<TerminalBinding>,
    bridge: Arc<dyn HarnessSession>,
    session: Option<String>,
    accounts: circular_runtime::harness_session::AccountState,
    cancellation: Arc<crate::direct_effect::SubprocessCancellation>,
    rx: std::sync::mpsc::Receiver<
        Result<Result<Option<SubmitError<EffectId>>, InterpreterFault>, String>,
    >,
    completed_ok: bool,
    runtime: tokio::runtime::Handle,
    commands: mpsc::UnboundedSender<SessionInput>,
    incoming: mpsc::UnboundedReceiver<SessionInput>,
}
pub(crate) struct SessionInterpreter {
    cancelled: bool,
    force_paused: bool,
    session_cancelled: crate::harness_session::SessionCancelGate,
    active_open_gate: Option<crate::harness_session::SessionCancelGate>,
    active_prep_cancellation: Option<Arc<crate::direct_effect::SubprocessCancellation>>,
    edit: Option<super::capability::Capability<super::capability::Edit>>,
    edit_cancellation: Arc<crate::direct_effect::SubprocessCancellation>,
    binding: SessionBindings,
    bindings: mpsc::UnboundedReceiver<BindingUpdate>,
    rebound_harness_while_opening: bool,
    rebound_terminal_while_opening: bool,
    tools: Value,
    result_schema: Option<Value>,
    transport: circular_actors::agent_actor::AgentTransport,
    instructions: Option<String>,
    model: Option<String>,
    /// The agent's declared `working_folder`, held from spawn.
    working_folder: Option<std::path::PathBuf>,
    entrance: Entrance,
    commands: Option<mpsc::UnboundedSender<SessionInput>>,
    pending_channel: Option<(
        EffectId,
        mpsc::UnboundedSender<SessionInput>,
        mpsc::UnboundedReceiver<SessionInput>,
    )>,
    opening: Option<OpeningProbe>,
    deferred: VecDeque<(EffectId, SubmitError<EffectId>)>,
    signals: SignalControl,
    outcomes: mpsc::UnboundedReceiver<EffectOutcome<EffectId>>,
    sender: mpsc::UnboundedSender<EffectOutcome<EffectId>>,
    wake: crate::direct_effect::OutcomeWake,
    /// The effect port's root output. Each session's child stderr goes there.
    diagnostics: crate::diagnostics::Diagnostics,
}
impl SessionInterpreter {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        binding: SessionBindings,
        bindings: mpsc::UnboundedReceiver<BindingUpdate>,
        edit: Option<super::capability::Capability<super::capability::Edit>>,
        tools: Value,
        result_schema: Option<Value>,
        transport: circular_actors::agent_actor::AgentTransport,
        instructions: Option<String>,
        model: Option<String>,
        working_folder: Option<std::path::PathBuf>,
        entrance: Entrance,
        signals: SignalControl,
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> Self {
        let (sender, outcomes) = mpsc::unbounded_channel();
        Self {
            cancelled: false,
            force_paused: false,
            session_cancelled: crate::harness_session::SessionCancelGate::default(),
            active_open_gate: None,
            active_prep_cancellation: None,
            edit,
            edit_cancellation: Arc::new(Default::default()),
            binding,
            bindings,
            rebound_harness_while_opening: false,
            rebound_terminal_while_opening: false,
            tools,
            result_schema,
            transport,
            instructions,
            model,
            working_folder,
            entrance,
            commands: None,
            pending_channel: None,
            opening: None,
            deferred: VecDeque::new(),
            signals,
            outcomes,
            sender,
            wake: Default::default(),
            diagnostics,
        }
    }

    fn allow_opening_launch(&self) -> bool {
        self.binding.closing != Some(false)
    }

    fn drain_bindings(&mut self) {
        while let Ok(binding) = self.bindings.try_recv() {
            if let Some(opening) = &self.opening {
                match &binding {
                    BindingUpdate::Harness(next) => {
                        self.rebound_harness_while_opening = true;
                        let _ = opening
                            .commands
                            .send(SessionInput::Rebound(next.current().clone()));
                    }
                    BindingUpdate::Terminal(_) => self.rebound_terminal_while_opening = true,
                    BindingUpdate::Closing { .. } => {}
                }
            }
            self.binding.update(binding);
        }
    }

    fn fail_command_ids(&self, command_ids: Vec<EffectId>, failure: EffectFailure) {
        let mut notified = false;
        for cid in command_ids {
            let _ = self
                .sender
                .send(EffectOutcome::new(cid, Err(failure.clone())));
            notified = true;
        }
        if notified {
            self.wake.notify();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_session(
        &mut self,
        id: EffectId,
        binding: SessionBinding,
        recheck: bool,
        terminal: Option<TerminalBinding>,
        bridge: Arc<dyn HarnessSession>,
        session: Option<String>,
        accounts: circular_runtime::harness_session::AccountState,
        runtime: &tokio::runtime::Handle,
        commands: mpsc::UnboundedSender<SessionInput>,
        incoming: mpsc::UnboundedReceiver<SessionInput>,
    ) {
        let rebound_while_probing = std::mem::take(&mut self.rebound_harness_while_opening);
        self.rebound_terminal_while_opening = false;
        let stderr = crate::diagnostics::StderrCollector::new(
            self.diagnostics.clone(),
            format!("circular-kernel: actor={:?} harness stderr", id.actor()),
        );
        let size = self.signals.attach_live(commands.clone());
        bridge.resize(size);
        if rebound_while_probing {
            let updated = self.binding.harness.current().clone();
            self.binding.harness = BindingState::Standing(updated);
        } else {
            self.binding.harness = BindingState::Standing(Some(binding.clone()));
        }
        self.commands = Some(commands);
        let open_gate = crate::harness_session::SessionCancelGate::default();
        let prep_cancellation = Arc::new(crate::direct_effect::SubprocessCancellation::default());
        if self.cancelled {
            open_gate.cancel();
            prep_cancellation.cancel();
        } else if self.force_paused {
            open_gate.pause();
            prep_cancellation.interrupt();
        }
        self.active_open_gate = Some(open_gate.clone());
        self.active_prep_cancellation = Some(prep_cancellation.clone());
        let owner = SessionLoop {
            session_cancelled: self.session_cancelled.clone(),
            open_gate,
            prep_cancellation,
            edit: self.edit.clone(),
            edit_cancellation: self.edit_cancellation.clone(),
            working_folder: self.working_folder.clone(),
            current: None,
            current_ready: false,
            turn_unsent: false,
            input_phase: InputPhase::Ready,
            binding: binding.clone(),
            terminal,
            transport: self.transport,
            accounts,
            continuation: Continuation::Same,
            turn: TurnAttempt::Idle,
            resume: session.clone(),
            id,
            bridge,
            size,
            entrance: self.entrance.clone(),
            incoming,
            sender: self.sender.clone(),
            wake: self.wake.clone(),
            pending: Vec::new(),
            records: VecDeque::new(),
            waiting: VecDeque::new(),
            result: None,
            boundary_records: Vec::new(),
        };
        let tools = self.tools.clone();
        let result_schema = self.result_schema.clone();
        let instructions = self.instructions.clone();
        let model = self.model.clone();
        runtime.spawn(owner.run(
            binding,
            recheck,
            session,
            tools,
            result_schema,
            instructions,
            model,
            stderr,
        ));
    }

    fn defer_channel(&mut self, id: EffectId, mut incoming: mpsc::UnboundedReceiver<SessionInput>) {
        let (tx, rx) = self.signals.retain_for_retry(&mut incoming);
        self.pending_channel = Some((id, tx, rx));
    }

    fn begin_open(
        &mut self,
        id: EffectId,
        session: Option<String>,
        accounts: circular_runtime::harness_session::AccountState,
        runtime: tokio::runtime::Handle,
        commands: mpsc::UnboundedSender<SessionInput>,
        incoming: mpsc::UnboundedReceiver<SessionInput>,
    ) -> Result<(), SubmitError<EffectId>> {
        self.commands = None;
        self.active_open_gate = None;
        self.active_prep_cancellation = None;
        self.rebound_harness_while_opening = false;
        self.rebound_terminal_while_opening = false;
        let (binding, recheck) = self.binding.harness.opening();
        let Some(binding) = binding else {
            self.defer_channel(id, incoming);
            return Err(SubmitError::Unbound);
        };
        if !binding.program.is_absolute() {
            self.defer_channel(id, incoming);
            return Err(SubmitError::ProgramNotExecutable);
        };
        if binding.declaration.version.is_some()
            && (!binding.config_directory.is_absolute() || !binding.home().is_absolute())
        {
            self.defer_channel(id, incoming);
            return Err(SubmitError::HarnessVersionUnsupported);
        }
        let terminal = match &self.binding.terminal {
            TerminalSelection::Tty => None,
            TerminalSelection::Named(None) => {
                self.defer_channel(id, incoming);
                return Err(SubmitError::TerminalUnbound);
            }
            TerminalSelection::Named(Some(binding)) => {
                if !binding.program.is_absolute() {
                    self.defer_channel(id, incoming);
                    return Err(SubmitError::TerminalProgramNotExecutable);
                }
                Some(binding.clone())
            }
        };
        let bridge = match binding.declaration.bridge(self.transport) {
            Ok(b) => b,
            Err(_) => {
                let cids = self
                    .signals
                    .detach_and_drain(Some(incoming), RejectionReason::EndedBeforeAnswering);
                self.fail_command_ids(cids, interrupted());
                let _ = self.sender.send(EffectOutcome::new(id, Err(invalid())));
                self.wake.notify();
                return Ok(());
            }
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let cancellation = Arc::new(crate::direct_effect::SubprocessCancellation::default());
        let worker_cancellation = Arc::clone(&cancellation);
        let probe_binding = binding.clone();
        let probe_terminal = terminal.clone();
        let wake = self.wake.clone();
        if std::thread::Builder::new()
            .spawn(move || {
                let result = crate::direct_effect::caught_worker(|| {
                    if worker_cancellation.is_cancelled() {
                        return Ok(None);
                    }
                    if !crate::cli_agent::program_is_executable(&probe_binding.program) {
                        return Ok((!worker_cancellation.is_cancelled())
                            .then_some(SubmitError::ProgramNotExecutable));
                    }
                    if probe_binding.declaration.version.is_some()
                        && !worker_cancellation.is_cancelled()
                    {
                        let unsupported = probe_binding
                            .try_version_is_unsupported_cancellable(&worker_cancellation)?;
                        if unsupported && !worker_cancellation.is_cancelled() {
                            return Ok(Some(SubmitError::HarnessVersionUnsupported));
                        }
                    }
                    if let Some(term) = &probe_terminal
                        && !worker_cancellation.is_cancelled()
                        && !crate::cli_agent::program_is_executable(&term.program)
                    {
                        return Ok((!worker_cancellation.is_cancelled())
                            .then_some(SubmitError::TerminalProgramNotExecutable));
                    }
                    Ok(None)
                });
                let _ = tx.send(result);
                wake.notify();
            })
            .is_err()
        {
            let cids = self
                .signals
                .detach_and_drain(Some(incoming), RejectionReason::EndedBeforeAnswering);
            self.fail_command_ids(cids, interrupted());
            let _ = self.sender.send(EffectOutcome::new(
                id,
                Err(EffectFailure::InterpreterFault(
                    InterpreterFault::ResourceExhausted,
                )),
            ));
            self.wake.notify();
            return Ok(());
        }
        self.opening = Some(OpeningProbe {
            id,
            binding,
            recheck,
            terminal,
            bridge,
            session,
            accounts,
            cancellation,
            rx,
            completed_ok: false,
            runtime,
            commands,
            incoming,
        });
        Ok(())
    }

    fn poll_opening(&mut self, allow_launch: bool) {
        self.drain_bindings();
        if self.opening.as_ref().is_some_and(|o| o.completed_ok) {
            if !allow_launch {
                return;
            }
            let opening = self.opening.take().expect("completed opening probe");
            self.launch_session(
                opening.id,
                opening.binding,
                opening.recheck,
                opening.terminal,
                opening.bridge,
                opening.session,
                opening.accounts,
                &opening.runtime,
                opening.commands,
                opening.incoming,
            );
            return;
        }
        let result = match self.opening.as_ref().map(|opening| opening.rx.try_recv()) {
            None | Some(Err(std::sync::mpsc::TryRecvError::Empty)) => return,
            Some(Ok(result)) => result,
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                Err("opening probe disconnected".to_owned())
            }
        };
        let mut opening = self.opening.take().expect("active opening probe");
        if opening.cancellation.is_cancelled() {
            let cids = self.signals.detach_and_drain(
                Some(opening.incoming),
                RejectionReason::EndedBeforeAnswering,
            );
            self.fail_command_ids(cids, interrupted());
            let _ = self
                .sender
                .send(EffectOutcome::new(opening.id, Err(interrupted())));
            return;
        }
        let deferred_wait = match result {
            Ok(Ok(deferred_wait)) => deferred_wait,
            Ok(Err(fault)) => {
                let cids = self.signals.detach_and_drain(
                    Some(opening.incoming),
                    RejectionReason::EndedBeforeAnswering,
                );
                self.fail_command_ids(cids, interrupted());
                let _ = self.sender.send(EffectOutcome::new(
                    opening.id,
                    Err(EffectFailure::InterpreterFault(fault)),
                ));
                return;
            }
            Err(_) => {
                let cids = self.signals.detach_and_drain(
                    Some(opening.incoming),
                    RejectionReason::EndedBeforeAnswering,
                );
                self.fail_command_ids(cids, interrupted());
                let _ = self
                    .sender
                    .send(EffectOutcome::new(opening.id, Err(faulted())));
                return;
            }
        };
        if let Some(wait_err) = deferred_wait {
            let retry_for_new_binding = match &wait_err {
                SubmitError::TerminalProgramNotExecutable | SubmitError::TerminalUnbound => {
                    self.rebound_terminal_while_opening
                }
                _ => self.rebound_harness_while_opening,
            };
            if retry_for_new_binding {
                let id = opening.id.clone();
                let (commands, incoming) = self.signals.retain_for_retry(&mut opening.incoming);
                if let Err(err) = self.begin_open(
                    opening.id,
                    opening.session,
                    opening.accounts,
                    opening.runtime,
                    commands,
                    incoming,
                ) {
                    self.deferred.push_back((id, err));
                }
                return;
            }
            self.defer_channel(opening.id.clone(), opening.incoming);
            self.deferred.push_back((opening.id, wait_err));
            return;
        }
        let can_launch = allow_launch && self.allow_opening_launch();
        if !can_launch {
            opening.completed_ok = true;
            self.opening = Some(opening);
            return;
        }
        self.launch_session(
            opening.id,
            opening.binding,
            opening.recheck,
            opening.terminal,
            opening.bridge,
            opening.session,
            opening.accounts,
            &opening.runtime,
            opening.commands,
            opening.incoming,
        );
    }

    fn terminate_opening_and_pending(&mut self, cancel: bool) {
        if let Some(opening) = self.opening.take() {
            if cancel {
                opening.cancellation.cancel();
            } else {
                opening.cancellation.interrupt();
            }
            let cids = self.signals.detach_and_drain(
                Some(opening.incoming),
                RejectionReason::EndedBeforeAnswering,
            );
            self.fail_command_ids(cids, interrupted());
            let _ = self
                .sender
                .send(EffectOutcome::new(opening.id, Err(interrupted())));
            self.wake.notify();
        } else if let Some((_, _, pending_rx)) = self.pending_channel.take() {
            let cids = self
                .signals
                .detach_and_drain(Some(pending_rx), RejectionReason::EndedBeforeAnswering);
            self.fail_command_ids(cids, interrupted());
        } else if cancel {
            let _ = self
                .signals
                .detach_and_drain(None, RejectionReason::EndedBeforeAnswering);
        }
        if cancel {
            for (open_id, _) in self.deferred.drain(..) {
                let _ = self
                    .sender
                    .send(EffectOutcome::new(open_id, Err(interrupted())));
                self.wake.notify();
            }
        }
    }
}
fn invalid() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::InvalidInput)
}
fn interrupted() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::Interrupted)
}
fn faulted() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::Other)
}
fn payload(value: Value) -> circular_actors::ProductPayload {
    circular_actors::ProductPayload::new(
        circular_actors::GroundShape::try_new(AGENT_SESSION_INLET.flow().item().clone()).unwrap(),
        value,
    )
}
pub(crate) fn is_session_inlet(inlet: &circular_plan::PortId) -> bool {
    inlet == &AGENT_SESSION_INLET.id()
}
pub(crate) fn session_effect(
    inlet: &circular_plan::PortId,
    origin: &super::turn::InputOrigin,
) -> Option<EffectId> {
    if !is_session_inlet(inlet) {
        return None;
    }
    let circular_runtime::ArrivalOrigin::ExternalInject { origin } = origin else {
        return None;
    };
    let bytes = origin.as_bytes();
    EffectId::decode(bytes.get(..bytes.len().checked_sub(size_of::<u64>())?)?).ok()
}
async fn arrive(
    entrance: &Entrance,
    id: &EffectId,
    ordinal: u64,
    mut value: Value,
    capture_workspace: Option<(std::path::PathBuf, std::path::PathBuf)>,
) -> Result<(), EffectFailure> {
    let capture = if let Some((workspace, state)) = capture_workspace
        && value
            .as_object()
            .and_then(|fields| fields.get("kind"))
            .and_then(Value::as_str)
            .is_some_and(|kind| matches!(kind, "turn_stopped" | "turn_completed"))
    {
        let capture_id = id.clone();
        let captured = tokio::task::spawn_blocking(move || {
            let folder = crate::cli_agent::node_folder(&workspace, &state, capture_id.actor())
                .map_err(|_| "io")?;
            editing::Capture::take(&folder, &capture_id, ordinal)
        })
        .await
        .unwrap_or(Err("io"));
        let (captured, field) = match captured {
            Ok(Some(captured)) => {
                let program = captured.program();
                (Some(captured), Some(("edit_program", program)))
            }
            Ok(None) => (None, None),
            Err(code) => (None, Some(("edit_capture", code.to_owned()))),
        };
        if let Some((name, text)) = field {
            let Value::Object(object) = value else {
                unreachable!("session event object");
            };
            let mut fields = object.into_map();
            fields.insert(name.to_owned(), Value::string(text));
            value = Value::object(fields).expect("distinct session fields");
        }
        captured
    } else {
        None
    };
    let mut key = id.encode().map_err(|_| invalid())?;
    key.extend_from_slice(&ordinal.to_le_bytes());
    let origin = circular_runtime::ExternalOrigin::try_new(key).map_err(|_| invalid())?;
    let result = entrance
        .inject_async(AGENT_SESSION_INLET.id(), payload(value), origin)
        .await
        .map(|_| ())
        .map_err(|refusal| match refusal {
            super::actor::Refusal::NotAccepting(_) | super::actor::Refusal::BackedUp => {
                interrupted()
            }
            super::actor::Refusal::Rejected(_) => faulted(),
        });
    if let Some(captured) = capture {
        captured.finish(result.is_ok());
    }
    result
}
fn prepare(
    mut binding: SessionBinding,
    transport: circular_actors::agent_actor::AgentTransport,
    id: &EffectId,
    instructions: Option<&str>,
    model: Option<String>,
    working_folder: Option<&std::path::Path>,
    bridge: &dyn HarnessSession,
    has_tools: bool,
    edit: bool,
    cancellation: &crate::direct_effect::SubprocessCancellation,
) -> Result<
    (
        std::process::Command,
        crate::harness_boundary::TurnBoundary,
        crate::harness_boundary::EgressWindow,
    ),
    PrepareFailure,
> {
    binding.model = model;
    crate::harness_session::prepare_command(
        &binding,
        id.actor(),
        working_folder,
        |folder, boundary| {
            let skills = binding.declaration.skills.as_ref();
            let skills_root = skills.map(|declaration| folder.join(&declaration.root));
            if edit || skills.is_some() {
                editing::reference(
                    &binding,
                    folder,
                    boundary,
                    edit,
                    skills_root.as_deref(),
                    cancellation,
                )?;
            }
            let mut args = crate::harness_adapter::mount_instructions(
                binding.declaration.instructions.as_ref(),
                instructions,
                folder,
            )?;
            if !bridge.per_child_model_arguments() {
                args.extend(binding.model_arguments(transport));
            }
            if let (Some(declaration), Some(root)) = (skills, skills_root.as_ref()) {
                let root = root.to_str().ok_or(EffectFailure::HarnessRefused)?;
                args.extend(
                    declaration
                        .args
                        .iter()
                        .map(|arg| arg.replace("{skills}", root)),
                );
            }
            boundary.protect_node_files(bridge.mounted_paths());
            args.extend(crate::harness_session::port_arguments(
                bridge.launch_arguments(),
                boundary.own_port(),
            )?);
            Ok(args)
        },
        |(start, node, port)| bridge.prepare_socket(&binding, start, node, has_tools, port),
    )
}
impl Interpreter<EffectId> for SessionInterpreter {
    fn submit(&mut self, id: EffectId, effect: &Effect) -> Result<(), SubmitError<EffectId>> {
        self.drain_bindings();
        let is_close_effect =
            matches!(effect, Effect::HarnessSend { command, .. } if command.op() == "close");
        let allow_launch = !is_close_effect && self.allow_opening_launch();
        self.poll_opening(allow_launch);
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        if self.cancelled {
            let _ = sender.send(EffectOutcome::new(id, Err(interrupted())));
            wake.notify();
            return Ok(());
        }
        match effect {
            Effect::Edit { program } => {
                let binding = self.binding.harness.current().clone();
                let edit = self.edit.clone();
                let program = program.clone();
                let working_folder = self.working_folder.clone();
                let cancellation = self.edit_cancellation.clone();
                tokio::task::spawn_blocking(move || {
                    let result = crate::direct_effect::caught_worker(|| match (binding, edit) {
                        (Some(binding), Some(edit)) => editing::evaluate(
                            &binding,
                            &id,
                            &program,
                            working_folder.as_deref(),
                            &edit,
                            &cancellation,
                        ),
                        (_, None) => Err(EffectFailure::ParameterDenied {
                            capability: circular_runtime::Capability::Edit,
                        }),
                        (None, _) => Err(EffectFailure::EndpointGone),
                    })
                    .unwrap_or(Err(faulted()));
                    let _ = sender.send(EffectOutcome::new(id, result));
                    wake.notify();
                });
            }
            Effect::HarnessOpen {
                session, accounts, ..
            } => {
                if self.opening.is_some()
                    || !self.deferred.is_empty()
                    || self
                        .commands
                        .as_ref()
                        .is_some_and(|commands| !commands.is_closed())
                    || self
                        .pending_channel
                        .as_ref()
                        .is_some_and(|(owner_id, _, _)| owner_id != &id)
                {
                    let _ = sender.send(EffectOutcome::new(id, Err(invalid())));
                    wake.notify();
                    return Ok(());
                }
                if self.binding.closing.is_some() {
                    if let Some((_, _, pending_rx)) = self.pending_channel.take() {
                        let cids = self.signals.detach_and_drain(
                            Some(pending_rx),
                            RejectionReason::EndedBeforeAnswering,
                        );
                        self.fail_command_ids(cids, interrupted());
                    }
                    let _ = sender.send(EffectOutcome::new(id, Err(interrupted())));
                    wake.notify();
                    return Ok(());
                }
                let (commands, incoming) = match self.pending_channel.take() {
                    Some((_, tx, rx)) => (tx, rx),
                    None => {
                        let (tx, rx) = mpsc::unbounded_channel();
                        self.signals.attach_opening(tx.clone());
                        (tx, rx)
                    }
                };
                let runtime = tokio::runtime::Handle::current();
                return self.begin_open(
                    id,
                    session.clone(),
                    accounts.clone(),
                    runtime,
                    commands,
                    incoming,
                );
            }
            Effect::HarnessSend { command, .. } => {
                if matches!(command.op(), "turn" | "keys")
                    && self.binding.harness.current().is_none()
                {
                    return Err(SubmitError::Unbound);
                }
                if self.opening.is_some() {
                    if command.op() == "close" {
                        let opening = self.opening.take().expect("active opening probe");
                        opening.cancellation.cancel();
                        let cids = self.signals.detach_and_drain(
                            Some(opening.incoming),
                            RejectionReason::EndedBeforeAnswering,
                        );
                        self.fail_command_ids(cids, interrupted());
                        let _ =
                            sender.send(EffectOutcome::new(id, Ok(OutcomePayload::HarnessSend)));
                        let _ = sender.send(EffectOutcome::new(
                            opening.id,
                            Ok(OutcomePayload::HarnessOpen {
                                progress: Vec::new(),
                            }),
                        ));
                        wake.notify();
                        return Ok(());
                    }
                    let _ = self
                        .opening
                        .as_ref()
                        .expect("active opening probe")
                        .commands
                        .send(SessionInput::Command(Some(id), command.clone()));
                    return Ok(());
                }
                if self.pending_channel.is_some() {
                    if command.op() == "close" {
                        let (open_id, _, pending_rx) =
                            self.pending_channel.take().expect("pending channel");
                        self.deferred
                            .retain(|(deferred_id, _)| deferred_id != &open_id);
                        let cids = self.signals.detach_and_drain(
                            Some(pending_rx),
                            RejectionReason::EndedBeforeAnswering,
                        );
                        self.fail_command_ids(cids, interrupted());
                        let _ =
                            sender.send(EffectOutcome::new(id, Ok(OutcomePayload::HarnessSend)));
                        let _ = sender.send(EffectOutcome::new(
                            open_id,
                            Ok(OutcomePayload::HarnessOpen {
                                progress: Vec::new(),
                            }),
                        ));
                        wake.notify();
                        return Ok(());
                    }
                    let _ = self
                        .pending_channel
                        .as_ref()
                        .expect("pending channel")
                        .1
                        .send(SessionInput::Command(Some(id), command.clone()));
                    return Ok(());
                }
                let is_close = command.op() == "close";
                let command = SessionInput::Command(Some(id), command.clone());
                let rejected = match &self.commands {
                    Some(commands) => commands.send(command).err().map(|error| error.0),
                    None => Some(command),
                };
                if rejected.is_none() && is_close {
                    if let Some(gate) = &self.active_open_gate {
                        gate.cancel();
                    }
                    if let Some(prep) = &self.active_prep_cancellation {
                        prep.cancel();
                    }
                }
                if let Some(SessionInput::Command(Some(id), _)) = rejected {
                    let _ = sender.send(EffectOutcome::new(id, Err(EffectFailure::EndpointGone)));
                    wake.notify();
                }
            }
            _ => {
                let _ = sender.send(EffectOutcome::new(id, Err(EffectFailure::EndpointGone)));
                wake.notify();
            }
        }
        Ok(())
    }
    fn submit_peer(
        &mut self,
        id: EffectId,
        _: &circular_runtime::PeerEffect,
    ) -> Result<(), SubmitError<EffectId>> {
        let _ = self
            .sender
            .send(EffectOutcome::new(id, Err(EffectFailure::EndpointGone)));
        self.wake.notify();
        Ok(())
    }
    fn next_outcome_with_detail(&mut self) -> Option<(EffectOutcome<EffectId>, Option<String>)> {
        self.drain_bindings();
        let allow_launch = self.allow_opening_launch();
        self.poll_opening(allow_launch);
        self.outcomes.try_recv().ok().map(|outcome| (outcome, None))
    }
    fn take_deferred_wait(&mut self) -> Option<(EffectId, SubmitError<EffectId>)> {
        self.poll_opening(false);
        self.deferred.pop_front()
    }
    fn pending_process_outcomes(&self) -> usize {
        usize::from(self.opening.is_some())
    }
    fn set_outcome_waker(&mut self, waker: std::task::Waker) {
        self.wake.bind(waker);
    }
    fn begin_cancel(&mut self) {
        self.cancelled = true;
        self.session_cancelled.cancel();
        if let Some(gate) = &self.active_open_gate {
            gate.cancel();
        }
        if let Some(prep) = &self.active_prep_cancellation {
            prep.cancel();
        }
        self.edit_cancellation.cancel();
        self.terminate_opening_and_pending(true);
        if let Some(commands) = &self.commands {
            let _ = commands.send(SessionInput::Cancel);
        }
    }
    fn pause(&mut self, force: bool) {
        if force {
            self.force_paused = true;
            if let Some(gate) = &self.active_open_gate {
                gate.pause();
            }
            if let Some(prep) = &self.active_prep_cancellation {
                prep.interrupt();
            }
            self.edit_cancellation.interrupt();
            self.terminate_opening_and_pending(false);
        }
        if force && let Some(commands) = &self.commands {
            let _ = commands.send(SessionInput::Command(
                None,
                HarnessCommand::new("interrupt", []),
            ));
        }
    }
    fn resume(&mut self) {
        self.force_paused = false;
        if let Some(gate) = &self.active_open_gate {
            gate.resume();
        }
        if let Some(prep) = &self.active_prep_cancellation {
            prep.resume();
        }
        self.edit_cancellation.resume();
    }
}
impl Drop for SessionInterpreter {
    fn drop(&mut self) {
        self.begin_cancel();
    }
}

/// All inputs, replies and lifetime transitions belong to this session's one task.
/// Command futures are polled here, never spawned into independently owned tasks.
enum SessionInput {
    Rebound(Option<SessionBinding>),
    Subscriber(crate::harness_session::SignalSender),
    TypeKeys(Vec<u8>, crate::harness_session::KeyReply),
    Resize(crate::harness_session::TerminalSize),
    Command(Option<EffectId>, HarnessCommand),
    Cancel,
}
enum InputPhase {
    Opening,
    Ready,
}
enum Continuation {
    Same,
    Switched,
}
enum TurnAttempt {
    Idle,
    Unexposed(HarnessCommand),
    Exposed,
    Resuming { failure: Value },
}
#[derive(Clone, Copy)]
enum Typed {
    No,
    /// Release the held prompts when this write ends.
    Release,
    /// This write started before the prompt: write once more, then release.
    Again,
}
struct SessionLoop {
    session_cancelled: crate::harness_session::SessionCancelGate,
    open_gate: crate::harness_session::SessionCancelGate,
    prep_cancellation: Arc<crate::direct_effect::SubprocessCancellation>,
    /// This session's Edit hand. It gates the node folder's EDITING.md and current.ts.
    edit: Option<super::capability::Capability<super::capability::Edit>>,
    edit_cancellation: Arc<crate::direct_effect::SubprocessCancellation>,
    /// The agent's declared `working_folder`, held from spawn.
    working_folder: Option<std::path::PathBuf>,
    /// The node folder's current.ts being written, whether a held turn waits for it, and what it
    /// owes a prompt typed in the harness's own terminal.
    current: Option<(SessionFuture<()>, bool, Typed)>,
    /// current.ts was written for the turn at the front of `waiting`.
    current_ready: bool,
    /// The latest turn this session took has not reached the harness. A steer adds to that turn
    /// and waits behind it, so a steer taken while this holds belongs to a turn that left without
    /// reaching the harness, and settles as interrupted.
    turn_unsent: bool,
    input_phase: InputPhase,
    binding: SessionBinding,
    terminal: Option<TerminalBinding>,
    transport: circular_actors::agent_actor::AgentTransport,
    accounts: circular_runtime::harness_session::AccountState,
    continuation: Continuation,
    turn: TurnAttempt,
    resume: Option<String>,
    id: EffectId,
    bridge: Arc<dyn HarnessSession>,
    size: crate::harness_session::TerminalSize,
    entrance: Entrance,
    incoming: mpsc::UnboundedReceiver<SessionInput>,
    sender: mpsc::UnboundedSender<EffectOutcome<EffectId>>,
    wake: crate::direct_effect::OutcomeWake,
    pending: Vec<(Option<EffectId>, SessionFuture<()>)>,
    records: VecDeque<Value>,
    waiting: VecDeque<SessionInput>,
    result: Option<Result<(), EffectFailure>>,
    boundary_records: Vec<circular_runtime::AgentProgressRecord>,
}
impl SessionLoop {
    fn outcome(&self, outcome: EffectOutcome<EffectId>) {
        let _ = self.sender.send(outcome);
        self.wake.notify();
    }
    fn drain_unopened(&mut self, input: SessionInput) {
        match input {
            SessionInput::Command(id, cmd) if cmd.op() == "close" => {
                self.open_gate.cancel();
                self.prep_cancellation.cancel();
                self.result.get_or_insert(Ok(()));
                if let Some(id) = id {
                    self.outcome(EffectOutcome::new(id, Ok(OutcomePayload::HarnessSend)));
                }
            }
            SessionInput::Cancel => {
                self.open_gate.cancel();
                self.prep_cancellation.cancel();
                self.result.get_or_insert(Err(interrupted()));
            }
            other => self.waiting.push_back(other),
        }
    }
    fn poll_pre_open_inputs(&mut self, pre_open: &mut VecDeque<SessionInput>) {
        while let Ok(input) = self.incoming.try_recv() {
            match &input {
                SessionInput::Cancel => {
                    self.open_gate.cancel();
                    self.prep_cancellation.cancel();
                    self.result.get_or_insert(Err(interrupted()));
                }
                SessionInput::Command(_, cmd) if cmd.op() == "close" => {
                    self.open_gate.cancel();
                    self.prep_cancellation.cancel();
                    self.result.get_or_insert(Ok(()));
                }
                _ => {}
            }
            pre_open.push_back(input);
        }
    }
    fn accept(&mut self, input: SessionInput) {
        match input {
            SessionInput::Rebound(binding) => self.rebound(binding),
            SessionInput::TypeKeys(bytes, reply) => {
                if self.result.is_some() {
                    reply.answer(Err(RejectionReason::EndedBeforeAnswering));
                } else if let Some(write) = self.bridge.clone().type_keys(bytes) {
                    self.pending.push((
                        None,
                        Box::pin(async move {
                            reply.answer(
                                write
                                    .await
                                    .map_err(|_| RejectionReason::EndedBeforeAnswering),
                            );
                            Ok(())
                        }),
                    ));
                } else {
                    reply.answer(Err(RejectionReason::InputNotAccepted));
                }
            }
            SessionInput::Subscriber(subscriber) => self.bridge.subscribe(subscriber),
            SessionInput::Resize(size) => {
                self.size = size;
                self.bridge.resize(size);
            }
            SessionInput::Cancel => {
                self.open_gate.cancel();
                self.prep_cancellation.cancel();
                self.result.get_or_insert(Err(interrupted()));
            }
            SessionInput::Command(id, command) if command.op() == "close" => {
                self.open_gate.cancel();
                self.prep_cancellation.cancel();
                self.result.get_or_insert(Ok(()));
                if let Some(id) = id {
                    self.outcome(EffectOutcome::new(id, Ok(OutcomePayload::HarnessSend)));
                }
            }
            SessionInput::Command(id, command) if command.op() == "steer" && self.turn_unsent => {
                if let Some(id) = id {
                    self.outcome(EffectOutcome::new(id, Err(interrupted())));
                }
            }
            SessionInput::Command(id, command) => {
                self.turn_unsent &= command.op() != "turn";
                if command.op() == "turn"
                    && self.binding.pool().is_some()
                    && self.transport == circular_actors::agent_actor::AgentTransport::Pipe
                {
                    self.turn = TurnAttempt::Unexposed(command.clone());
                }
                self.pending.push((id, self.bridge.clone().send(command)));
            }
        }
    }
    /// `waiting` holds a turn that has not reached the harness.
    fn holds_turn(&self) -> bool {
        self.waiting
            .iter()
            .any(|held| matches!(held, SessionInput::Command(_, command) if command.op() == "turn"))
    }
    /// Writes the node folder's current.ts from the program standing now, through this session's
    /// Edit hand. A turn the session delivers waits in `waiting` until it is written (`for_turn`),
    /// and keys and steers arriving after it wait behind it. A prompt typed in the harness's own
    /// terminal waits at its hook until a write that started after it ends (`typed_prompt`). The
    /// opening session does not wait for it. One write runs at a time.
    fn write_current(&mut self, for_turn: bool) {
        let Some(edit) = self.edit.clone() else {
            return;
        };
        if self.current.is_some() {
            return;
        }
        let binding = self.binding.clone();
        let actor = self.id.actor().clone();
        let work = self.working_folder.clone();
        let cancellation = self.edit_cancellation.clone();
        let written: SessionFuture<()> = Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                crate::direct_effect::caught_worker(|| {
                    editing::current(&binding, &actor, work.as_deref(), &edit, &cancellation)
                })
                .unwrap_or(Err(faulted()))
            })
            .await
            .unwrap_or(Err(faulted()))
        });
        self.current = Some((written, for_turn, Typed::No));
    }
    /// A prompt typed in the harness's own terminal reached the harness, which holds it at its
    /// hook. Its turn starts once current.ts is written from the program standing after it: a
    /// write running now started before it, so one more write follows that. With no Edit hand
    /// there is nothing to write and the prompt is released at once. No timer or retry: the hook
    /// deadline the harness declaration sets is the one bound.
    fn typed_prompt(&mut self) {
        if let Some((_, _, typed)) = &mut self.current {
            *typed = Typed::Again;
            return;
        }
        self.write_current(false);
        match &mut self.current {
            Some((_, _, typed)) => *typed = Typed::Release,
            None => self.prompt_ready(),
        }
    }
    /// A withdrawn hook has already left the bridge's pending set. Any failure releasing
    /// the remaining hooks belongs to this session.
    fn prompt_ready(&mut self) {
        let sent = self
            .bridge
            .clone()
            .send(HarnessCommand::new("prompt_ready", []));
        self.pending.push((None, sent));
    }
    fn notice(&mut self, reason: &str) {
        self.records.push_back(
            Value::object([
                ("kind", Value::string("notification")),
                ("reason", Value::string(reason)),
            ])
            .unwrap(),
        );
    }
    fn selected(
        &mut self,
        binding: &SessionBinding,
        opening: bool,
    ) -> Result<SessionBinding, String> {
        let Some(pool) = binding.pool() else {
            return Ok(binding.clone());
        };
        let account = accounts::choose(&self.accounts, pool, opening).or_else(|reason| {
            if opening && self.transport == circular_actors::agent_actor::AgentTransport::Pty {
                self.records.push_back(
                    Value::object([
                        ("kind", Value::string("notification")),
                        ("reason", Value::string(reason)),
                        ("observations", self.accounts.reset_observations()),
                    ])
                    .unwrap(),
                );
                pool.accounts
                    .iter()
                    .find(|a| Some(&a.id) == self.accounts.current.as_ref())
                    .or_else(|| pool.accounts.first())
                    .map(|a| a.id.clone())
                    .ok_or(reason)
            } else {
                Err(reason)
            }
        })?;
        let selected = binding.for_account(&account)?;
        if self.accounts.current.as_ref() != Some(&account) {
            let reason = match self.accounts.current.as_deref() {
                None => "initial",
                Some(current) => self
                    .accounts
                    .reason(current)
                    .map(|status| status.as_str())
                    .unwrap_or_else(|| {
                        if pool.accounts.iter().any(|a| a.id == current) {
                            "policy"
                        } else {
                            "account_removed"
                        }
                    }),
            };
            let event = circular_runtime::HarnessSessionEvent::from_value(
                Value::object([
                    ("kind", Value::string("account_selected")),
                    ("account", Value::string(&account)),
                    ("reason", Value::string(reason)),
                ])
                .unwrap(),
            )
            .unwrap();
            if self.resume.is_some() {
                self.continuation = Continuation::Switched;
            }
            self.accounts.observe(&event);
            self.records.push_back(event.value().clone());
        }
        Ok(selected)
    }
    /// The daemon's binding becomes this session's binding. A pipe session's next turn
    /// restarts its harness on it when it differs from the running one; a cleared binding
    /// leaves the session as it stands.
    fn rebound(&mut self, binding: Option<SessionBinding>) {
        let Some(updated) = binding else {
            return;
        };
        let pooled = self.binding.pool().is_some();
        self.recheck(&updated);
        self.binding = updated;
        if pooled
            && self.binding.pool().is_some()
            && self.result.is_none()
            && self
                .binding
                .declaration
                .signals
                .for_account(self.accounts.current.as_deref())
                .query_method()
                .is_some()
        {
            self.pending
                .push((None, self.bridge.clone().refresh_account()));
        }
    }
    fn recheck(&mut self, binding: &SessionBinding) {
        if let Some(pool) = binding.pool() {
            for account in &pool.accounts {
                let event = circular_runtime::HarnessSessionEvent::from_value(
                    Value::object([
                        ("kind", Value::string("account_recheck")),
                        ("account", Value::string(&account.id)),
                        ("reason", Value::string("rebound")),
                    ])
                    .unwrap(),
                )
                .unwrap();
                self.accounts.observe(&event);
                self.records.push_back(event.value().clone());
            }
        }
    }
    fn observation(&mut self, event: &circular_runtime::HarnessSessionEvent) {
        if self.accounts.observe(event) {
            self.records.push_back(event.value().clone());
        }
    }
    fn unavailable(&mut self, input: SessionInput, reason: &str) {
        let SessionInput::Command(id, command) = input else {
            return;
        };
        if let TurnAttempt::Resuming { failure } =
            std::mem::replace(&mut self.turn, TurnAttempt::Idle)
        {
            self.records.push_back(failure);
            return;
        }
        let fields = [
            ("reason", Value::string(reason)),
            ("observations", self.accounts.reset_observations()),
        ];
        self.records.push_back(
            Value::object(std::iter::once(("kind", Value::string("notification"))).chain(fields))
                .unwrap(),
        );
        if command.op() == "turn" {
            self.records.push_back(
                Value::object([
                    ("kind", Value::string("turn_completed")),
                    ("ref", Value::UInt(command.turn_ref().unwrap())),
                    ("turn", Value::string("")),
                    ("status", Value::string("failed")),
                    ("reason", Value::string(reason)),
                    ("text", Value::string("")),
                ])
                .unwrap(),
            );
        }
        if let Some(id) = id {
            self.outcome(EffectOutcome::new(id, Ok(OutcomePayload::HarnessSend)));
        }
    }
    fn event(&mut self, event: HarnessSessionEvent, closing: bool) {
        let pooled = self.binding.pool().is_some();
        if event.kind() == "prompt_submitted" && event.turn_ref().is_none() {
            if closing {
                self.prompt_ready();
            } else {
                self.turn_unsent &= self.holds_turn();
                self.typed_prompt();
            }
        }
        if event.kind() == "session_ended" {
            if closing {
                return;
            }
            self.result = Some(Ok(()));
        }
        if matches!(
            event.kind(),
            "session_opened" | "session_started" | "prompt_submitted"
        ) {
            self.resume = event.text("session").map(str::to_owned);
        }
        if event.kind() == "session_opened" {
            self.continuation = Continuation::Same;
            self.input_phase = InputPhase::Ready;

            if pooled && let Some(account) = &self.accounts.current {
                self.records.push_back(
                    Value::object([
                        ("kind", Value::string("account_in_use")),
                        ("account", Value::string(account)),
                        ("reason", Value::string("session_opened")),
                    ])
                    .unwrap(),
                );
            }
        }
        if event.kind() == "resume_refused" {
            self.resume = None;
            if let TurnAttempt::Resuming { failure, .. } =
                std::mem::replace(&mut self.turn, TurnAttempt::Idle)
            {
                self.waiting.retain(
                    |input| !matches!(input, SessionInput::Command(None, c) if c.op() == "turn"),
                );
                self.records.push_back(failure);
            }
            if matches!(self.continuation, Continuation::Switched) {
                self.records.push_back(
                    Value::object([
                        ("kind", Value::string("notification")),
                        ("reason", Value::string("continuation_unavailable")),
                        ("cause", Value::string("resume_refused")),
                        ("session", Value::string(event.text("session").unwrap())),
                    ])
                    .unwrap(),
                );
            }
        }
        if matches!(event.kind(), "tool_call" | "permission" | "question")
            || (event.kind() == "progress" && event.text("part") != Some("unsupported"))
        {
            if let TurnAttempt::Resuming { failure } =
                std::mem::replace(&mut self.turn, TurnAttempt::Exposed)
            {
                self.records.push_back(failure);
                self.waiting.retain(|input| !matches!(input, SessionInput::Command(None, command) if command.op() == "turn"));
            }
        }
        if event.kind() == "turn_completed" {
            let reason = event.turn_refusal();
            let attempt = std::mem::replace(&mut self.turn, TurnAttempt::Idle);
            if pooled
                && self.transport == circular_actors::agent_actor::AgentTransport::Pipe
                && event.text("status") == Some("failed")
                && let Some(reason) = reason
            {
                let failure = event.value().clone();
                let next = self
                    .binding
                    .pool()
                    .and_then(|pool| accounts::choose(&self.accounts, pool, false).ok());
                if reason == circular_runtime::harness_session::AccountStatus::QuotaExhausted
                    && self.resume.is_some()
                    && next
                        .as_ref()
                        .is_some_and(|next| Some(next) != self.accounts.current.as_ref())
                    && let TurnAttempt::Unexposed(command) = attempt
                {
                    self.turn = TurnAttempt::Resuming { failure };
                    self.turn_unsent = true;
                    self.waiting.push_back(SessionInput::Command(None, command));

                    return;
                }
                self.records.push_back(failure);
                return;
            }
        }
        if event.kind() == "account_observation" {
            self.observation(&event);
        } else {
            self.records.push_back(event.value().clone());
        }
    }
    fn drain(
        &mut self,
        events: &mut Option<SessionEvents>,
        closing: bool,
    ) -> Result<(), EffectFailure> {
        if let Some(previous) = events {
            while let Ok(event) = previous.try_recv() {
                match event {
                    Err(EffectFailure::TransportTerminal) if closing => {
                        self.records.push_back(
                            Value::object([
                                ("kind", Value::string("notification")),
                                (
                                    "reason",
                                    Value::string(EffectFailure::TransportTerminal.kind_tag()),
                                ),
                                ("cause", Value::string("close")),
                            ])
                            .unwrap(),
                        );
                    }
                    Err(failure) => return Err(failure),
                    Ok(event) => self.event(event, closing),
                }
            }
        }
        Ok(())
    }
    fn failed(&mut self, failure: EffectFailure) {
        let reason = failure.kind_tag();
        self.failed_reason(failure, reason);
    }
    fn failed_reason(&mut self, failure: EffectFailure, reason: &str) {
        if let TurnAttempt::Resuming { failure } =
            std::mem::replace(&mut self.turn, TurnAttempt::Idle)
        {
            self.records.push_back(failure);
        }
        self.records.push_back(
            Value::object([
                ("kind", Value::string("session_ended")),
                ("reason", Value::string(reason)),
            ])
            .unwrap(),
        );
        self.result = Some(Err(failure));
    }
    async fn run(
        mut self,
        binding: SessionBinding,
        recheck: bool,
        resume: Option<circular_runtime::SessionResume>,
        tools: Value,
        result_schema: Option<Value>,
        instructions: Option<String>,
        model: Option<String>,
        stderr: crate::diagnostics::StderrCollector,
    ) {
        let transport = self.transport;
        let has_tools = tools.as_array().is_some_and(|tools| !tools.is_empty());
        let working_folder = self.working_folder.clone();
        if recheck {
            self.recheck(&binding);
        }
        let binding = match self.selected(&binding, true) {
            Ok(binding) => binding,
            Err(reason) => {
                self.records.push_back(
                    Value::object([
                        ("kind", Value::string("notification")),
                        ("reason", Value::string(&reason)),
                        ("observations", self.accounts.reset_observations()),
                    ])
                    .unwrap(),
                );
                self.failed_reason(EffectFailure::HarnessRefused, &reason);
                binding
            }
        };
        if binding.pool().is_some() {
            self.input_phase = InputPhase::Opening;
        }
        self.bridge.account_signals(
            binding
                .declaration
                .signals
                .for_account(binding.pool().and(self.accounts.current.as_deref())),
        );
        let mut running = binding;
        if self.result.is_none() && self.session_cancelled.is_cancelled() {
            self.result = Some(Err(interrupted()));
        }
        let mut pre_open = VecDeque::new();
        if self.result.is_none() {
            self.poll_pre_open_inputs(&mut pre_open);
            if self.session_cancelled.is_cancelled() {
                self.result = Some(Err(interrupted()));
            } else if self.open_gate.is_closed() {
                self.poll_pre_open_inputs(&mut pre_open);
                self.result.get_or_insert(Ok(()));
            } else if self.open_gate.is_cancelled() || self.prep_cancellation.is_cancelled() {
                self.result = Some(Err(interrupted()));
            }
        }
        let prepared = if self.result.is_none() {
            Some(
                tokio::task::spawn_blocking({
                    let binding = running.clone();
                    let terminal = self.terminal.clone();
                    let instructions = instructions.clone();
                    let model = model.clone();
                    let working_folder = working_folder.clone();
                    let id = self.id.clone();
                    let edit = self.edit.is_some();
                    let cancellation = self.prep_cancellation.clone();
                    let open_gate = self.open_gate.clone();
                    let bridge = self.bridge.clone();
                    move || -> Result<_, PrepareFailure> {
                        if open_gate.is_cancelled() || cancellation.is_cancelled() {
                            return Err((interrupted(), None));
                        }
                        let harness = prepare(
                            binding,
                            transport,
                            &id,
                            instructions.as_deref(),
                            model,
                            working_folder.as_deref(),
                            bridge.as_ref(),
                            has_tools,
                            edit,
                            &cancellation,
                        )?;
                        let terminal = terminal
                            .as_ref()
                            .map(TerminalBinding::bounded_child)
                            .transpose()
                            .map_err(|failure| (failure, None))?;
                        if open_gate.is_cancelled() || cancellation.is_cancelled() {
                            return Err((interrupted(), None));
                        }
                        Ok((harness, terminal))
                    }
                })
                .await,
            )
        } else {
            None
        };
        let mut window = None;
        let mut terminal_window = None;
        let mut events: Option<SessionEvents> = None;
        let mut bridge_opened = false;
        match prepared {
            Some(Ok(Ok(((command, _boundary, opened_window), terminal)))) => {
                window = Some(opened_window);
                self.poll_pre_open_inputs(&mut pre_open);
                if self.session_cancelled.is_cancelled() {
                    self.result = Some(Err(interrupted()));
                } else if self.open_gate.is_closed() || self.result.is_some() {
                    self.poll_pre_open_inputs(&mut pre_open);
                    self.result.get_or_insert(Ok(()));
                } else if self.open_gate.is_cancelled() || self.prep_cancellation.is_cancelled() {
                    self.result = Some(Err(interrupted()));
                } else {
                    let hosted = if let Some((command, opened_window)) = terminal {
                        terminal_window = Some(opened_window);
                        self.bridge.host_on(command)
                    } else {
                        Ok(())
                    };
                    if let Err(failure) = hosted {
                        self.failed(failure);
                    } else {
                        match self
                            .bridge
                            .clone()
                            .open(
                                command,
                                resume,
                                tools.clone(),
                                result_schema.clone(),
                                stderr.clone(),
                                self.open_gate.clone(),
                            )
                            .await
                        {
                            Ok(_) if self.session_cancelled.is_cancelled() => {
                                bridge_opened = true;
                                self.result = Some(Err(interrupted()));
                            }
                            Ok(_) if self.open_gate.is_closed() => {
                                bridge_opened = true;
                                self.result.get_or_insert(Ok(()));
                            }
                            Ok(_)
                                if self.open_gate.is_cancelled()
                                    || self.prep_cancellation.is_cancelled() =>
                            {
                                bridge_opened = true;
                                self.result = Some(Err(interrupted()));
                            }
                            Ok(opened) => {
                                bridge_opened = true;
                                events = Some(opened);
                            }
                            Err(failure) => {
                                self.poll_pre_open_inputs(&mut pre_open);
                                if self.session_cancelled.is_cancelled() {
                                    self.result = Some(Err(interrupted()));
                                } else if self.open_gate.is_closed() || self.result.is_some() {
                                    self.result.get_or_insert(Ok(()));
                                } else if self.open_gate.is_cancelled()
                                    || self.prep_cancellation.is_cancelled()
                                {
                                    self.result = Some(Err(interrupted()));
                                } else {
                                    self.failed(failure);
                                }
                            }
                        }
                    }
                }
            }
            Some(Ok(Err((failure, reason)))) => {
                self.poll_pre_open_inputs(&mut pre_open);
                if self.session_cancelled.is_cancelled() {
                    self.result = Some(Err(interrupted()));
                } else if self.open_gate.is_closed() || self.result.is_some() {
                    self.result.get_or_insert(Ok(()));
                } else if self.open_gate.is_cancelled() || self.prep_cancellation.is_cancelled() {
                    self.result = Some(Err(interrupted()));
                } else if let Some(reason) = reason {
                    self.notice(&reason);
                    self.failed_reason(failure, &reason);
                } else {
                    self.result = Some(Err(failure));
                }
            }
            Some(Err(_)) => self.result = Some(Err(faulted())),
            None => {}
        }
        if events.is_some() {
            self.write_current(false);
        }
        let mut closing = None;
        let mut closed = false;
        let mut accepting = true;
        let mut ordinal = 0;
        let mut arrival: Option<SessionFuture<()>> = None;
        loop {
            if self.result.is_some() && accepting {
                accepting = false;
                self.incoming.close();
                if bridge_opened {
                    for input in pre_open.drain(..) {
                        self.accept(input);
                    }
                    while let Some(input) = self.incoming.recv().await {
                        self.accept(input);
                    }
                    events = None;
                    closing = Some(self.bridge.clone().close());
                } else {
                    for input in pre_open.drain(..) {
                        self.drain_unopened(input);
                    }
                    while let Some(input) = self.incoming.recv().await {
                        self.drain_unopened(input);
                    }
                    events = None;
                    closed = true;
                }
            }
            if arrival.is_none()
                && let Some(value) = self.records.pop_front()
            {
                let entrance = self.entrance.clone();
                let id = self.id.clone();
                let index = ordinal;
                let capture_workspace = self.edit.is_some().then(|| {
                    (
                        self.binding.workspace.clone(),
                        self.binding.config_directory.clone(),
                    )
                });
                ordinal += 1;
                arrival = Some(Box::pin(async move {
                    arrive(&entrance, &id, index, value, capture_workspace).await
                }));
            }
            if closed && self.pending.is_empty() && arrival.is_none() && self.current.is_none() {
                break;
            }
            let can_defer = match self.waiting.front() {
                Some(SessionInput::Command(_, command)) if command.op() == "turn" => {
                    self.pending.is_empty() && self.current.is_none()
                }
                _ => true,
            };
            let writing = self.current.is_some();
            tokio::select! {
                input = async {
                    if !self.waiting.is_empty() && can_defer && !matches!(self.input_phase, InputPhase::Opening) { (self.waiting.pop_front(), true) } else if let Some(input) = pre_open.pop_front() { (Some(input), false) } else { (self.incoming.recv().await, false) }
                }, if accepting => match input {
                    (Some(SessionInput::Rebound(binding)), _) => self.rebound(binding),
                    (Some(input), deferred) => {
                        self.turn_unsent |= !deferred && matches!(&input, SessionInput::Command(_, c) if c.op() == "turn");
                        let interrupt = matches!(&input, SessionInput::Cancel) || matches!(&input, SessionInput::Command(_, command) if command.op() == "interrupt" || command.op() == "close");
                        if interrupt && self.holds_turn() {
                            self.turn = TurnAttempt::Idle;
                            self.current_ready = false;
                            if let Some((_, for_turn, _)) = &mut self.current {
                                *for_turn = false;
                            }
                            for held in std::mem::take(&mut self.waiting) {
                                match held {
                                    SessionInput::Command(id, command) if command.op() == "turn" => {
                                        if let Some(reference) = command.turn_ref() {
                                            self.records.push_back(Value::object([("kind",Value::string("turn_completed")),("ref",Value::UInt(reference)),("turn",Value::string("")),("status",Value::string("interrupted")),("text",Value::string(""))]).unwrap());
                                        }
                                        if let Some(id) = id { self.outcome(EffectOutcome::new(id, Ok(OutcomePayload::HarnessSend))); }
                                    }
                                    held => self.waiting.push_back(held),
                                }
                            }
                            if let SessionInput::Command(id, command) = &input && command.op() == "interrupt" {
                                if let Some(id) = id { self.outcome(EffectOutcome::new(id.clone(), Ok(OutcomePayload::HarnessSend))); }
                                continue;
                            }
                        }
                        if !interrupt && matches!(&input, SessionInput::Command(_, c) if c.op() == "turn") && (matches!(self.input_phase, InputPhase::Opening) || writing || (!deferred && !self.waiting.is_empty())) {
                            self.waiting.push_back(input); continue;
                        }
                        let keys = matches!(&input, SessionInput::TypeKeys(..)) || matches!(&input, SessionInput::Command(_, c) if c.op() == "keys");
                        let steer = matches!(&input, SessionInput::Command(_, c) if c.op() == "steer");
                        if !deferred && !self.waiting.is_empty() && (steer || (keys && !matches!(self.input_phase, InputPhase::Opening))) {
                            self.waiting.push_back(input); continue;
                        }
                        if !interrupt && self.edit.is_some() && self.result.is_none() && matches!(&input, SessionInput::Command(_, c) if c.op() == "turn") && !std::mem::take(&mut self.current_ready) {
                            self.waiting.push_front(input);
                            self.write_current(true);
                            continue;
                        }
                        let starts = self.transport == circular_actors::agent_actor::AgentTransport::Pipe && matches!(&input, SessionInput::Command(_, command) if command.op() == "turn");
                        if starts {
                            let binding = self.binding.clone();
                            if binding.pool().is_some() {
                                let resuming = matches!(self.turn, TurnAttempt::Resuming { .. });
                                if let Err(failure) = self.drain(&mut events, false) { self.failed(failure); }
                                if self.result.is_some() {
                                    if let SessionInput::Command(Some(id), _) = input { self.outcome(EffectOutcome::new(id, Err(EffectFailure::HarnessRefused))); }
                                    continue;
                                }
                                if resuming && !matches!(self.turn, TurnAttempt::Resuming { .. }) { continue; }
                            }
                            let previous_account = self.accounts.current.clone();
                            let selected = self.selected(&binding, false);
                            match selected {
                                Ok(binding) if binding.program != running.program || binding.settings != running.settings => {
                                    if self.accounts.current == previous_account {
                                        self.notice("rebound");
                                    }
                                    let switch = async {
                                        let fault = |failure| (failure, None);
                                        self.bridge.clone().close().await.map_err(fault)?;
                                        self.drain(&mut events, true).map_err(fault)?;
                                        self.bridge = binding.declaration.bridge(self.transport).map_err(|_| fault(invalid()))?;
                                        self.bridge.resize(self.size);
                                        self.bridge.account_signals(binding.declaration.signals.for_account(binding.pool().and(self.accounts.current.as_deref())));
                                        let prepared = tokio::task::spawn_blocking({
                                            let binding = binding.clone();
                                            let instructions = instructions.clone();
                                            let model = model.clone();
                                            let working_folder = working_folder.clone();
                                            let bridge = self.bridge.clone();
                                            let id = self.id.clone();
                                            let edit = self.edit.is_some();
                                            let cancellation = self.prep_cancellation.clone();
                                            let open_gate = self.open_gate.clone();
                                            move || {
                                                if open_gate.is_cancelled()
                                                    || cancellation.is_cancelled()
                                                {
                                                    return Err((interrupted(), None));
                                                }
                                                if !binding.program.is_absolute()
                                                    || !crate::cli_agent::program_is_executable(
                                                        &binding.program,
                                                    )
                                                {
                                                    if open_gate.is_cancelled()
                                                        || cancellation.is_cancelled()
                                                    {
                                                        return Err((interrupted(), None));
                                                    }
                                                    return Err((
                                                        EffectFailure::HarnessRefused,
                                                        Some("program_not_executable".to_owned()),
                                                    ));
                                                }
                                                if binding.declaration.version.is_some() {
                                                    if !binding.config_directory.is_absolute()
                                                        || !binding.home().is_absolute()
                                                    {
                                                        return Err((
                                                            EffectFailure::HarnessRefused,
                                                            Some(
                                                                "harness_version_unsupported"
                                                                    .to_owned(),
                                                            ),
                                                        ));
                                                    }
                                                    let unsupported = binding
                                                        .try_version_is_unsupported_cancellable(
                                                            &cancellation,
                                                        )
                                                        .map_err(|fault| {
                                                            (
                                                                EffectFailure::InterpreterFault(
                                                                    fault,
                                                                ),
                                                                None,
                                                            )
                                                        })?;
                                                    if open_gate.is_cancelled()
                                                        || cancellation.is_cancelled()
                                                    {
                                                        return Err((interrupted(), None));
                                                    }
                                                    if unsupported {
                                                        return Err((
                                                            EffectFailure::HarnessRefused,
                                                            Some(
                                                                "harness_version_unsupported"
                                                                    .to_owned(),
                                                            ),
                                                        ));
                                                    }
                                                }
                                                let prepared = prepare(
                                                    binding,
                                                    transport,
                                                    &id,
                                                    instructions.as_deref(),
                                                    model,
                                                    working_folder.as_deref(),
                                                    bridge.as_ref(),
                                                    has_tools,
                                                    edit,
                                                    &cancellation,
                                                )?;
                                                if open_gate.is_cancelled()
                                                    || cancellation.is_cancelled()
                                                {
                                                    return Err((interrupted(), None));
                                                }
                                                Ok(prepared)
                                            }
                                        }).await.map_err(|_| fault(faulted()))??;
                                        let (command, _, next_window) = prepared;
                                        if self.open_gate.is_cancelled()
                                            || self.prep_cancellation.is_cancelled()
                                        {
                                            return Err((interrupted(), None));
                                        }
                                        let opened = self.bridge.clone().open(command, self.resume.clone(), tools.clone(), result_schema.clone(), stderr.clone(), self.open_gate.clone()).await.map_err(fault)?;
                                        if self.open_gate.is_cancelled()
                                            || self.prep_cancellation.is_cancelled()
                                        {
                                            let _ = self.bridge.clone().close().await;
                                            return Err((interrupted(), None));
                                        }
                                        events = Some(opened);
                                        if let Some(mut previous) = window.replace(next_window) {
                                            let denials = tokio::task::spawn_blocking(move || previous.close()).await.map_err(|_| fault(faulted()))?;
                                            for denial in denials { self.boundary_records.push(crate::harness_event::boundary_denied(crate::harness_event::HarnessBoundaryKind::Egress, &denial.at, denial.count)); }
                                        }
                                        running = binding;
                                        Ok::<_, PrepareFailure>(())
                                    }.await;
                                    match switch {
                                        Ok(()) => {
                                            self.input_phase = InputPhase::Opening;
                                            self.waiting.push_front(input);
                                            continue;
                                        }
                                        Err((failure, Some(reason))) => {
                                            if !self.session_cancelled.is_cancelled()
                                                && self.open_gate.is_closed()
                                            {
                                                self.waiting.push_front(input);
                                                self.result.get_or_insert(Ok(()));
                                                continue;
                                            }
                                            if self.open_gate.is_cancelled()
                                                || self.prep_cancellation.is_cancelled()
                                                || self.session_cancelled.is_cancelled()
                                            {
                                                self.waiting.push_front(input);
                                                self.failed(interrupted());
                                                continue;
                                            }
                                            self.unavailable(input, &reason);
                                            self.failed_reason(failure, &reason);
                                            continue;
                                        }
                                        Err((failure, None)) => {
                                            if !self.session_cancelled.is_cancelled()
                                                && self.open_gate.is_closed()
                                            {
                                                self.waiting.push_front(input);
                                                self.result.get_or_insert(Ok(()));
                                                continue;
                                            }
                                            if matches!(
                                                failure,
                                                EffectFailure::InterpreterFault(
                                                    InterpreterFault::Interrupted
                                                )
                                            ) {
                                                self.waiting.push_front(input);
                                                self.failed(failure);
                                                continue;
                                            }
                                            self.failed(failure);
                                        }
                                    }
                                }
                                Ok(_) => {},
                                Err(reason) if reason == "no_available_account" => {
                                    self.unavailable(input, "no_available_account"); continue;
                                }
                                Err(reason) => { self.notice(&reason); self.failed_reason(EffectFailure::HarnessRefused, &reason); }
                            }
                        }
                        if self.result.is_some() {
                            if let SessionInput::Command(Some(id), _) = input { self.outcome(EffectOutcome::new(id, Err(EffectFailure::HarnessRefused))); }
                        } else { self.accept(input); }
                    },
                    (None, _) => { self.result.get_or_insert(Err(interrupted())); }
                },
                event = async { events.as_mut().unwrap().recv().await }, if events.is_some() && arrival.is_none() => {
                    match event.unwrap_or(Err(EffectFailure::TransportTerminal)) {
                        Ok(event) => self.event(event, false),
                        Err(failure) => {
                            if !self.session_cancelled.is_cancelled() && self.open_gate.is_closed() {
                                self.result.get_or_insert(Ok(()));
                            } else {
                                self.failed(failure);
                            }
                        }
                    }
                }
                (index, result) = std::future::poll_fn(|cx| {
                    for (index, (_, pending)) in self.pending.iter_mut().enumerate() {
                        if let Poll::Ready(result) = pending.as_mut().poll(cx) {
                            return Poll::Ready((index, result));
                        }
                    }
                    Poll::Pending
                }), if !self.pending.is_empty() => {
                    let (id, _) = self.pending.remove(index);

                    if let Some(id) = id {
                        self.outcome(EffectOutcome::new(id, result.map(|_| OutcomePayload::HarnessSend)));
                    } else if let Err(failure) = result {
                        self.failed(failure);
                    }
                }
                result = async { self.current.as_mut().unwrap().0.as_mut().await }, if writing => {
                    let (_, for_turn, typed) = self.current.take().unwrap();
                    if let Err(failure) = result {
                        self.records.push_back(
                            Value::object([
                                ("kind", Value::string("notification")),
                                ("reason", Value::string(failure.kind_tag())),
                                ("cause", Value::string("current")),
                            ])
                            .unwrap(),
                        );
                    }
                    self.current_ready |= for_turn
                        && matches!(self.waiting.front(), Some(SessionInput::Command(_, command)) if command.op() == "turn");
                    match typed {
                        Typed::No => {}
                        Typed::Release => self.prompt_ready(),
                        Typed::Again => self.typed_prompt(),
                    }
                }
                result = async { closing.as_mut().unwrap().await }, if closing.is_some() => {
                    closing = None;
                    closed = true;
                    if let Err(failure) = result { self.failed(failure); }
                }
                result = async { arrival.as_mut().unwrap().await }, if arrival.is_some() => {
                    arrival = None;
                    if let Err(failure) = result {
                        if self.result.as_ref().is_none_or(Result::is_ok) { self.result = Some(Err(failure)); }
                    }
                }
            }
        }
        let records = tokio::task::spawn_blocking(move || {
            window
                .into_iter()
                .chain(terminal_window)
                .flat_map(|mut window| window.close())
                .map(|d| {
                    crate::harness_event::boundary_denied(
                        crate::harness_event::HarnessBoundaryKind::Egress,
                        &d.at,
                        d.count,
                    )
                })
                .collect::<Vec<_>>()
        })
        .await;
        let mut records = records.unwrap_or_else(|_| {
            self.result = Some(Err(faulted()));
            Vec::new()
        });
        self.boundary_records.append(&mut records);
        let records = std::mem::take(&mut self.boundary_records);
        let outcome = match self.result.take().expect("closed session has a result") {
            Ok(()) => EffectOutcome::new(
                self.id.clone(),
                Ok(OutcomePayload::HarnessOpen { progress: records }),
            ),
            Err(failure) => {
                EffectOutcome::new(self.id.clone(), Err(failure)).with_failure_progress(records)
            }
        };
        self.outcome(outcome);
        for input in std::mem::take(&mut self.waiting) {
            if let SessionInput::TypeKeys(_, reply) = input {
                reply.answer(Err(RejectionReason::EndedBeforeAnswering));
            } else if let SessionInput::Command(Some(id), _) = input {
                self.outcome(EffectOutcome::new(id, Err(interrupted())));
            }
        }
    }
}
