//! A terminal whose session and turn facts arrive through declared hooks and OSC reports.
mod declaration;
mod files;
mod folder_trust;
mod frames;
mod tools;

use super::{acp, mcp, pty, session_event as fact};
use crate::{
    diagnostics::StderrCollector,
    harness_adapter::accounts::Signals,
    harness_session::{HarnessCommand, HarnessSessionEvent, SessionBinding, SessionResume},
};
use circular_actors::agent_actor::AgentTransport;
use circular_core::Value;
use circular_runtime::EffectFailure;
use declaration::{Declaration, Ready, SessionCreator, Trust};
use nix::poll::{PollFd, PollFlags};
use pty::{
    CommandAction, Events, InputState, Program, PtyBridge, Report, WriteOrigin,
    hook::{self, Socket},
    invalid,
    settings_file::Owner,
};
use serde_json::json;
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{runtime::Handle, sync::watch};
const TERMINAL: EffectFailure = EffectFailure::TransportTerminal;

fn event(events: &Events, value: serde_json::Value) -> Result<(), EffectFailure> {
    events.send(Ok(fact(value)?)).map_err(|_| TERMINAL)
}

pub(crate) fn declared_session(
    _: AgentTransport,
    item: &toml_edit::Item,
    session: &dyn toml_edit::TableLike,
) -> Result<crate::harness_session::SessionFactory, String> {
    let decl = Arc::new(Declaration::parse(item, session)?);
    Ok(Arc::new(move || {
        Arc::new(pty::Session::new(
            Vec::new(),
            Bridge {
                decl: decl.clone(),
                prepared: Mutex::default(),
                signals: Mutex::default(),
                cancel: Mutex::default(),
            },
        ))
    }))
}
struct Bridge {
    decl: Arc<Declaration>,
    prepared: Mutex<Option<Prepared>>,
    signals: Mutex<Signals>,
    cancel: Mutex<Option<watch::Sender<bool>>>,
}
struct Prepared {
    folder: Option<(PathBuf, PathBuf, Owner)>,
    trust: Option<(Arc<Trust>, PathBuf, Owner)>,
    placeholders: files::Placeholders,
    home: PathBuf,
    port: Option<u16>,
    model_args: Vec<String>,
    socket: Socket,
    mcp: Option<hook::PrivateSocket>,
    mounted: Vec<files::MountedFile>,
    args: Vec<String>,
    model: Option<String>,
    closing: watch::Receiver<bool>,
}
fn opening<T>(
    closing: &mut watch::Receiver<bool>,
    cancel_gate: &crate::harness_session::SessionCancelGate,
    deadline: Duration,
    handshake: impl Future<Output = Result<T, EffectFailure>>,
) -> Result<T, EffectFailure> {
    let interrupted =
        || EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::Interrupted);
    if cancel_gate.is_cancelled() {
        return Err(interrupted());
    }
    if *closing.borrow() {
        return Err(TERMINAL);
    }
    Handle::current().block_on(async {
        tokio::select! {
            _ = closing.changed() => Err(TERMINAL),
            _ = cancel_gate.cancelled() => Err(interrupted()),
            opened = tokio::time::timeout(deadline, handshake) => opened.unwrap_or(Err(TERMINAL)),
        }
    })
}

impl Prepared {
    fn trust_hooks(
        &mut self,
        base: &Command,
        decl: &Declaration,
        session: Option<&str>,
        stderr: &StderrCollector,
        events: &Events,
        cancel_gate: &crate::harness_session::SessionCancelGate,
    ) -> Result<(), EffectFailure> {
        let Some((trust, home, owner)) = &self.trust else {
            return Ok(());
        };
        let mut command = super::copy_command(base);
        command.args(&trust.args);
        for arg in &decl.hook_args {
            command.arg(self.placeholders.fill(arg, session)?);
        }
        let hook_command: String =
            serde_json::from_str(&self.placeholders.fill("{hook}", session)?)
                .map_err(|_| invalid())?;
        let mut query = || {
            let ask = (trust.ask)(
                super::copy_command(&command),
                hook_command.clone(),
                decl.rules.keys().cloned().collect(),
                stderr.clone(),
                cancel_gate.clone(),
            );
            opening(&mut self.closing, cancel_gate, self.socket.deadline, ask)
        };
        let written = (|| {
            let pending = query().map_err(|_| "harness_unanswered")?;
            if pending.is_empty() {
                return Ok(None);
            }
            let changed = trust.write(home, *owner, &pending).map_err(|e| e.cause())?;
            if !query().map_err(|_| "harness_unanswered")?.is_empty() {
                return Err("harness_unanswered");
            }
            Ok(changed)
        })();
        if *self.closing.borrow() {
            return Err(TERMINAL);
        }
        if cancel_gate.is_cancelled() {
            return Err(EffectFailure::InterpreterFault(
                circular_runtime::InterpreterFault::Interrupted,
            ));
        }
        match written {
            Ok(None) => Ok(()),
            Ok(Some(replaced)) => {
                let mut notice = json!({"kind":"notification","reason":"hooks_trusted"});
                if replaced {
                    notice["cause"] = "trust_replaced".into();
                }
                event(events, notice)
            }
            Err(cause) => {
                event(
                    events,
                    json!({"kind":"notification","reason":"hooks_trust_skipped","cause":cause}),
                )?;
                Err(EffectFailure::HarnessRefused)
            }
        }
    }

    fn open_session(
        &mut self,
        command: &Command,
        rules: &[acp::ResumeRefusal],
        signals: &Signals,
        stderr: &StderrCollector,
        resume: Option<String>,
        events: &Events,
        cancel_gate: &crate::harness_session::SessionCancelGate,
    ) -> Result<String, EffectFailure> {
        if *self.closing.borrow() {
            return Err(TERMINAL);
        }
        let interrupted =
            || EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::Interrupted);
        let mut command = super::copy_command(command);
        command.args(&self.args);
        let mut client =
            acp::SessionClient::spawn_gated(command, stderr, json!([]), Some(cancel_gate))
                .map_err(|err| err.map_or_else(interrupted, acp::failure))?;
        let handshake = acp::open_session(
            rules,
            &mut client,
            resume,
            self.model.as_deref(),
            events,
            signals,
        );
        let result = opening(
            &mut self.closing,
            cancel_gate,
            self.socket.deadline,
            handshake,
        );
        let closed = client.close().map_err(acp::failure);
        if cancel_gate.is_cancelled() {
            let _ = closed;
            return Err(interrupted());
        }
        let id = result?;
        closed?;
        if id.is_empty() {
            return Err(invalid());
        }
        Ok(id)
    }
}
struct State {
    program: Program,
    _mounted: Vec<files::MountedFile>,
    placeholders: files::Placeholders,
    port: Option<u16>,
    child_args: Vec<String>,
    model_args: Vec<String>,
    socket: Socket,
    turn: tools::Turn,
    conversation: Conversation,
}
impl Declaration {
    /// The child's arguments for this program: resolved where an unfilled `{session}` can fail.
    fn child_args(
        &self,
        placeholders: &files::Placeholders,
        port: Option<u16>,
        program: &Program,
    ) -> Result<Vec<String>, EffectFailure> {
        let mut args = crate::harness_session::port_arguments(&self.args, port)?
            .iter()
            .chain(&self.hook_args)
            .chain(self.creator.arguments(program.resuming()))
            .map(|arg| placeholders.fill(arg, program.id.as_deref()))
            .collect::<Result<Vec<_>, _>>()?;
        if let Some(spec) = &self.inline {
            let hooks = self
                .rules
                .iter()
                .map(|(name, rule)| {
                    Ok((
                        name.clone(),
                        placeholders.json(rule.entry.as_ref().unwrap_or(&spec.entry))?,
                    ))
                })
                .collect::<Result<serde_json::Map<_, _>, EffectFailure>>()?;
            let mut body = spec.base.clone();
            body.insert(spec.event_key.clone(), hooks.into());
            if placeholders.account {
                for (key, value) in &spec.account {
                    body.insert(key.clone(), placeholders.json(value)?);
                }
            }
            args.extend([
                spec.argument.clone(),
                serde_json::Value::Object(body).to_string(),
            ]);
        }
        Ok(args)
    }
}
struct Conversation {
    home: PathBuf,
    ready_by: Option<Instant>,
    identity_confirmed: bool,
    asking: std::collections::BTreeSet<String>,
    signals: Signals,
    message: Option<String>,
    submitting: bool,
    interrupted_open: bool,
    transcript: Option<files::TranscriptTail>,
    early: Vec<(HarnessSessionEvent, Option<u64>)>,
}

impl Conversation {
    fn end_reported_turn(
        &mut self,
        decl: &Declaration,
        turn: &tools::Turn,
        input: &mut InputState,
        events: &Events,
        id: Option<&str>,
        failure: Option<EffectFailure>,
    ) -> Result<(), EffectFailure> {
        let record_end = |session: &str| match &failure {
            Some(error) => frames::failed_turn(events, session, error.clone()),
            None => event(
                events,
                json!({"kind":"turn_stopped","session":session,"status":"interrupted","text":""}),
            ),
        };
        if let Some(session) = turn.end()? {
            self.interrupted_open = true;
            input.clear_ended_unstarted();
            record_end(&session)?;
            self.transcript = decl.follow_transcript(&self.home, &session)?;
        } else if let Some(reference) = input.end_unstarted() {
            self.interrupted_open = false;
            let session = id.ok_or(EffectFailure::HarnessRefused)?;
            if let Some(error) = &failure {
                event(
                    events,
                    json!({"kind":"progress","turn":session,"part":"unsupported","text":error.kind_tag()}),
                )?;
            }
            event(
                events,
                json!({"kind":"turn_completed","ref":reference,"turn":session,
                "status":if failure.is_some() { "failed" } else { "interrupted" },"text":""}),
            )?;
            self.submitting = false;
        }
        Ok(())
    }
}

impl PtyBridge for Bridge {
    type State = State;
    fn has_opening_handshake(&self) -> bool {
        self.decl.trust.is_some() || matches!(self.decl.creator, SessionCreator::Acp { .. })
    }
    fn per_child_model_arguments(&self) -> bool {
        true
    }
    fn mounted_paths(&self) -> Vec<PathBuf> {
        self.decl
            .files
            .keys()
            .chain(&self.decl.hook_socket)
            .cloned()
            .collect()
    }
    fn template_tools(&self) -> bool {
        self.decl.mcp()
    }
    fn takes_approval(&self) -> bool {
        self.decl.approval
    }
    fn account_signals(&self, signals: Signals) {
        *self.signals.lock().unwrap() = signals
    }
    fn prepare_socket(
        &self,
        binding: &SessionBinding,
        start: &Path,
        node: &Path,
        port: Option<u16>,
    ) -> Result<Option<PathBuf>, EffectFailure> {
        let mut pipe_args = Vec::new();
        if let SessionCreator::Acp {
            pipe_args: args, ..
        } = &self.decl.creator
        {
            pipe_args = binding.model_arguments(AgentTransport::Pipe);
            pipe_args.extend(crate::harness_session::port_arguments(args, port)?);
        }
        let trust = self
            .decl
            .trust
            .as_ref()
            .map(|trust| {
                let (_, home, env) = binding
                    .settings
                    .account_path(&trust.setting)
                    .ok_or_else(invalid)?;
                let owner = if env.is_some() {
                    Owner::Circular
                } else {
                    Owner::User
                };
                Ok::<_, EffectFailure>((trust.clone(), home.to_owned(), owner))
            })
            .transpose()?;
        let socket = Socket::open(binding.deadline).map_err(pty::fault)?;
        let path = socket.path.clone();
        let mcp = self
            .template_tools()
            .then(|| socket.sibling("m"))
            .transpose()
            .map_err(pty::fault)?;
        let hook_socket = self
            .decl
            .hook_socket
            .as_deref()
            .map_or_else(|| socket.path.clone(), |rel| node.join(rel));
        let placeholders = files::Placeholders::new(
            node,
            &hook_socket,
            mcp.as_ref().map(|s| s.path.as_path()),
            socket.deadline,
            self.signals.lock().unwrap().enabled(),
        )?;
        let mounted = files::mount(&self.decl, &socket, &placeholders)?;
        let (cancel, closing) = watch::channel(false);
        *self.cancel.lock().unwrap() = Some(cancel);
        *self.prepared.lock().unwrap() = Some(Prepared {
            folder: self
                .decl
                .folder_trust
                .as_ref()
                .map(|trust| trust.target(binding, start, node))
                .transpose()?
                .flatten(),
            trust,
            placeholders,
            port,
            model_args: binding.model_arguments(AgentTransport::Pty),
            model: binding.model.clone(),
            home: binding.home().into(),
            socket,
            mcp,
            mounted,
            args: pipe_args,
            closing,
        });
        Ok(Some(path))
    }
    fn close(&self) {
        if let Some(cancel) = self.cancel.lock().unwrap().take() {
            cancel.send_replace(true);
        }
        self.prepared.lock().unwrap().take();
    }
    fn open(
        &self,
        resume: Option<SessionResume>,
        events: &Events,
        command: &Command,
        tools: &Value,
        stderr: &StderrCollector,
        cancel_gate: &crate::harness_session::SessionCancelGate,
    ) -> Result<State, EffectFailure> {
        let mut p = self.prepared.lock().unwrap().take().ok_or_else(invalid)?;
        if let Some(folder) = p.folder.take() {
            self.decl
                .folder_trust
                .as_ref()
                .ok_or_else(invalid)?
                .prepare(folder, events)?;
        }
        let turn = tools::Turn::start(p.mcp.take(), p.socket.deadline, tools, events)?;
        let program = match &self.decl.creator {
            SessionCreator::Acp { resume_refused, .. } => {
                let signals = self.signals.lock().unwrap().clone();
                let id = p.open_session(
                    command,
                    resume_refused,
                    &signals,
                    stderr,
                    resume,
                    events,
                    cancel_gate,
                )?;
                Program::identified(id)
            }
            SessionCreator::Mint { .. } => Program::new(resume)?,
            SessionCreator::Start { .. } => Program::announced(resume),
        };
        p.trust_hooks(
            command,
            &self.decl,
            program.id.as_deref(),
            stderr,
            events,
            cancel_gate,
        )?;
        let transcript = match &program.id {
            Some(id) => self.decl.follow_transcript(&p.home, id)?,
            None => None,
        };
        let ready_by = Instant::now() + p.socket.deadline;
        let child_args = self.decl.child_args(&p.placeholders, p.port, &program)?;
        Ok(State {
            program,
            _mounted: p.mounted,
            placeholders: p.placeholders,
            port: p.port,
            child_args,
            model_args: p.model_args,
            socket: p.socket,
            turn,
            conversation: Conversation {
                home: p.home,
                ready_by: Some(ready_by),
                identity_confirmed: false,
                asking: Default::default(),
                signals: self.signals.lock().unwrap().clone(),
                message: None,
                submitting: false,
                interrupted_open: false,
                transcript,
                early: Vec::new(),
            },
        })
    }
    fn child_args(&self, state: &State, command: &mut Command) {
        command.args(&state.model_args).args(&state.child_args);
    }
    fn opening_deadline(&self, state: &State) -> Option<Instant> {
        if matches!(self.decl.ready, Ready::SessionStart) {
            None
        } else {
            state.conversation.ready_by
        }
    }
    fn eof(&self, state: &mut State, events: &Events) -> Result<bool, EffectFailure> {
        let respawn = match &self.decl.creator {
            SessionCreator::Mint { refused, .. } | SessionCreator::Start { refused, .. } => {
                state.program.eof(events, |id| {
                    refused
                        .iter()
                        .map(|text| text.replace("{session}", id))
                        .collect()
                })
            }
            SessionCreator::Acp { .. } => Ok(false),
        }?;
        if respawn {
            state.child_args =
                self.decl
                    .child_args(&state.placeholders, state.port, &state.program)?;
        }
        Ok(respawn)
    }
    fn descriptors<'a>(&self, state: &'a State) -> Vec<PollFd<'a>> {
        state.socket.descriptors()
    }
    fn before_io(
        &self,
        state: &mut State,
        ready: &[PollFlags],
        input: &mut InputState,
        events: &Events,
    ) -> Result<(), EffectFailure> {
        state.socket.before_io(ready, |turn, clear| {
            hook::withdrawal(input, events, turn, clear)
        })?;
        state
            .socket
            .receive(ready, input, events, |frame, pending, input| {
                state.conversation.receive(
                    &self.decl,
                    &mut state.program,
                    &state.turn,
                    frame,
                    pending,
                    input,
                    events,
                )
            })
    }
    fn submit(&self) -> &[u8] {
        self.decl.submit.as_bytes()
    }
    fn command(&self, state: &mut State, command: HarnessCommand) -> CommandAction {
        match command.op() {
            "turn" if state.conversation.ready_by.is_some() => {
                CommandAction::Complete(Err(EffectFailure::HarnessRefused))
            }
            "interrupt" if !state.conversation.submitting && state.turn.id().is_none() => {
                CommandAction::Complete(Ok(()))
            }
            "permission" => CommandAction::Complete((|| {
                let mut relay = state
                    .socket
                    .pending
                    .take_permission(command.field("request").unwrap().as_str().unwrap())?;
                let reason = json!(crate::peer_bridges::denial_text(&command)).to_string();
                let decision = if command.permission_allow() {
                    &self.decl.allow
                } else {
                    &self.decl.deny
                };
                hook::reply(&mut relay, &decision.replace("{reason}", &reason), 0)
            })()),
            "prompt_ready" => {
                CommandAction::Complete(state.socket.pending.release_prompts(&self.decl.pass))
            }
            "tool_result" => CommandAction::Complete(state.turn.answer(&command)),
            _ => {
                if command.op() == "turn" {
                    state.conversation.submitting = true;
                }
                pty::terminal_input(
                    &command,
                    &self.decl.prefix,
                    &self.decl.suffix,
                    &self.decl.submit,
                    self.decl.interrupt.as_bytes(),
                )
            }
        }
    }
    fn write_fact(
        &self,
        state: &mut State,
        _: pty::WriteFact,
        input: &mut InputState,
        events: &Events,
    ) -> Result<(), EffectFailure> {
        if self.decl.interrupt_ends_turn {
            state.conversation.end_reported_turn(
                &self.decl,
                &state.turn,
                input,
                events,
                state.program.id.as_deref(),
                None,
            )?;
        }
        Ok(())
    }

    fn output(
        &self,
        state: &mut State,
        bytes: &[u8],
        input: &mut InputState,
        events: &Events,
    ) -> Result<Option<(Vec<u8>, WriteOrigin)>, EffectFailure> {
        let conversation = &mut state.conversation;
        state.program.observe(bytes, |id, report| {
            if conversation.ready_by.is_some() {
                let ready = matches!(
                    (&self.decl.ready, report),
                    (Ready::Title, Report::Title)
                        | (
                            Ready::AuthIdle,
                            Report::Idle {
                                after_auth: true,
                                ..
                            }
                        )
                );
                if ready {
                    event(events, json!({"kind":"session_opened", "session":id}))?;
                    for (early, through) in conversation.early.drain(..) {
                        input.send(Ok(early), through, events)?;
                    }
                    conversation.ready_by = None;
                }
            } else if self.decl.idle && matches!(report, Report::Idle { was_busy: true, .. }) {
                conversation.end_reported_turn(
                    &self.decl,
                    &state.turn,
                    input,
                    events,
                    id.as_deref(),
                    None,
                )?;
            } else if self.decl.error && matches!(report, Report::Error) {
                conversation.end_reported_turn(
                    &self.decl,
                    &state.turn,
                    input,
                    events,
                    id.as_deref(),
                    Some(EffectFailure::HarnessRefused),
                )?;
            }
            Ok(())
        })
    }
}
