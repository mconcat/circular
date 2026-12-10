//! PTY transport: one child, its master, the screen, the write queue, subscribers, size and close.
//! A bridge owns its protocol facts and extra descriptors on top of it.
pub(crate) mod hook;
mod input;
mod osc;
pub(crate) mod settings_file;
mod startup;

use crate::harness_session::{
    HarnessCommand, HarnessSession, HarnessSessionEvent, SessionEvents, SessionFuture,
    SessionResume, SignalSender, TerminalSize,
};
use circular_core::Value;
use circular_runtime::EffectFailure;
pub(crate) use input::{InputState, SubmissionUse, WriteFact, WriteOrigin};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
pub(crate) use osc::Report;
pub(crate) use startup::{Program, uuid};
use std::{
    collections::VecDeque,
    fs,
    io::{self, Read, Write},
    os::fd::AsFd,
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex, mpsc},
};
use tokio::sync::oneshot;

pub(crate) type Events =
    tokio::sync::mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>;

pub(crate) fn fault(e: io::Error) -> EffectFailure {
    EffectFailure::InterpreterFault(e.kind().into())
}

pub(crate) fn invalid() -> EffectFailure {
    EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::InvalidInput)
}

pub(crate) enum CommandAction {
    Write { bytes: Vec<u8>, origin: WriteOrigin },
    Complete(Result<(), EffectFailure>),
}

pub(crate) fn terminal_input(
    command: &HarnessCommand,
    prefix: &str,
    suffix: &str,
    submit: &str,
    interrupt: &[u8],
) -> CommandAction {
    let bytes = match command.op() {
        "keys" => match command.field("bytes").unwrap() {
            Value::Bytes(bytes) => bytes.clone(),
            _ => unreachable!(),
        },
        "turn" => format!(
            "{}{}{}{}",
            prefix,
            command.field("text").unwrap().as_str().unwrap(),
            suffix,
            submit
        )
        .into_bytes(),
        "interrupt" => interrupt.to_vec(),
        _ => {
            return CommandAction::Complete(Err(EffectFailure::HarnessRefused));
        }
    };
    CommandAction::Write {
        origin: match command.op() {
            "keys" if !bytes.is_empty() => WriteOrigin::Keys(command.turn_ref().unwrap()),
            "turn" => WriteOrigin::Turn(command.turn_ref().unwrap()),
            "interrupt" => WriteOrigin::Interrupt,
            _ => WriteOrigin::Untracked,
        },
        bytes,
    }
}

/// The protocol owns its facts and extra descriptors; the transport owns PTY IO and lifetime.
pub(crate) trait PtyBridge: Send + Sync + 'static {
    type State: Send;
    /// A protocol with a pre-TUI handshake publishes its receiver before waiting for its peer.
    fn has_opening_handshake(&self) -> bool;
    fn per_child_model_arguments(&self) -> bool {
        false
    }
    fn mounted_paths(&self) -> Vec<PathBuf> {
        Vec::new()
    }
    fn template_tools(&self) -> bool {
        false
    }
    fn takes_approval(&self) -> bool {
        true
    }

    fn account_signals(&self, _signals: crate::harness_adapter::accounts::Signals) {}
    fn prepare_socket(
        &self,
        _binding: &crate::harness_session::SessionBinding,
        _folder: &Path,
        _node_folder: &Path,
        _port: Option<u16>,
    ) -> Result<Option<PathBuf>, EffectFailure> {
        Ok(None)
    }
    fn close(&self) {}
    fn open(
        &self,
        resume: Option<SessionResume>,
        events: &Events,
        command: &Command,
        tools: &Value,
        stderr: &crate::diagnostics::StderrCollector,
        cancel_gate: &crate::harness_session::SessionCancelGate,
    ) -> Result<Self::State, EffectFailure>;
    fn child_args(&self, _state: &Self::State, _command: &mut Command) {}
    fn opening_deadline(&self, _state: &Self::State) -> Option<std::time::Instant> {
        None
    }
    fn descriptors<'a>(&self, _state: &'a Self::State) -> Vec<PollFd<'a>> {
        Vec::new()
    }
    /// Process descriptors that can withdraw requests before queued commands are handled.
    fn before_io(
        &self,
        _state: &mut Self::State,
        _ready: &[PollFlags],
        _input: &mut InputState,
        _events: &Events,
    ) -> Result<(), EffectFailure> {
        Ok(())
    }
    fn submit(&self) -> &[u8];
    fn command(&self, state: &mut Self::State, command: HarnessCommand) -> CommandAction;
    /// A completed interrupt may change the protocol's open turn.
    fn write_fact(
        &self,
        _state: &mut Self::State,
        _fact: WriteFact,
        _input: &mut InputState,
        _events: &Events,
    ) -> Result<(), EffectFailure> {
        Ok(())
    }
    /// The child wrote `bytes`. The protocol may record what they report and return its reply to
    /// a query among them, written after the writes already queued; nothing waits for it.
    fn output(
        &self,
        _state: &mut Self::State,
        _bytes: &[u8],
        _input: &mut InputState,
        _events: &Events,
    ) -> Result<Option<(Vec<u8>, WriteOrigin)>, EffectFailure> {
        Ok(None)
    }
    fn eof(&self, _state: &mut Self::State, _events: &Events) -> Result<bool, EffectFailure> {
        Ok(false)
    }
}

/// Receives only commands whose environment `bounded_child` cleared. The shape is
/// `<terminal command> -- /usr/bin/env -i -C <cwd> K=V … <program> <args…>`.
/// Explicit environment entries are the whole environment; removed entries are omitted.
/// `env -C` was measured on macOS 26.3.1; older systems are unmeasured. An unsupported
/// option ends the forwarded command; a terminal honoring its command-lifetime contract
/// then exits, and the transport reports its EOF as TransportTerminal.
fn hosted(terminal: &Command, harness: &Command) -> Command {
    let mut command = super::copy_command(terminal);
    command.arg("--").arg("/usr/bin/env").arg("-i");
    if let Some(folder) = harness.get_current_dir() {
        command.arg("-C").arg(folder);
    }
    for (key, value) in harness.get_envs() {
        if let Some(value) = value {
            let mut entry = key.to_os_string();
            entry.push("=");
            entry.push(value);
            command.arg(entry);
        }
    }
    command.arg(harness.get_program()).args(harness.get_args());
    command
}

enum WriteInput {
    Command(HarnessCommand),
    Window(Vec<u8>),
}
enum Input {
    Write(WriteInput, oneshot::Sender<Result<(), EffectFailure>>),
    Subscriber(SignalSender),
    Resize(TerminalSize),
    Close,
}
struct Sender {
    queue: mpsc::Sender<Input>,
    wake: Arc<crate::wake::Wake>,
}
impl Sender {
    fn send(&self, input: Input) -> Result<(), EffectFailure> {
        self.queue
            .send(input)
            .map_err(|_| EffectFailure::TransportTerminal)?;
        self.wake.notify();
        Ok(())
    }
}
struct WriteRequest {
    bytes: Vec<u8>,
    written: usize,
    reply: oneshot::Sender<Result<(), EffectFailure>>,
    origin: WriteOrigin,
}
pub(crate) struct Session<B: PtyBridge> {
    args: Vec<String>,
    bridge: B,
    size: Mutex<TerminalSize>,
    /// The bound terminal program that hosts every child of this effect; none is the tty.
    host: Mutex<Option<Command>>,
    cancel_gate: Mutex<Option<crate::harness_session::SessionCancelGate>>,
    sender: Mutex<Option<Sender>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}
impl<B: PtyBridge> Session<B> {
    pub(crate) fn new(args: Vec<String>, bridge: B) -> Self {
        Self {
            args,
            bridge,
            size: Mutex::new(TerminalSize::default()),
            host: Mutex::new(None),
            cancel_gate: Mutex::new(None),
            sender: Mutex::new(None),
            worker: Mutex::new(None),
        }
    }
    /// The one place a child of this effect starts, the replacement after a refused resume
    /// included. The harness command is complete here; a bound terminal program receives it.
    fn start(
        &self,
        command: &Command,
        state: &B::State,
        size: TerminalSize,
    ) -> Result<(crate::pty_process::PtyChild, fs::File), EffectFailure> {
        let mut command = super::copy_command(command);
        self.bridge.child_args(state, &mut command);
        if let Some(terminal) = self.host.lock().unwrap().as_ref() {
            command = hosted(terminal, &command);
        }
        let gate = self.cancel_gate.lock().unwrap().clone();
        crate::pty_process::spawn_gated(command, size, gate.as_ref()).map_err(|err| {
            err.map_or_else(
                || EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::Interrupted),
                fault,
            )
        })
    }
    fn write(&self, input: WriteInput) -> SessionFuture<()> {
        let (reply, answer) = oneshot::channel();
        let sent = self
            .sender
            .lock()
            .unwrap()
            .as_ref()
            .ok_or(EffectFailure::TransportTerminal)
            .and_then(|sender| sender.send(Input::Write(input, reply)));
        Box::pin(async move {
            sent?;
            answer.await.map_err(|_| EffectFailure::TransportTerminal)?
        })
    }
    fn work(
        &self,
        child: crate::pty_process::PtyChild,
        master: fs::File,
        mut state: B::State,
        incoming: mpsc::Receiver<Input>,
        wake: Arc<crate::wake::Wake>,
        events: Events,
        mut size: TerminalSize,
        command: Command,
    ) -> Result<(), EffectFailure> {
        let mut process = Some((child, master));
        let mut screen = crate::terminal_screen::TerminalScreen::new(size);
        let mut writes = VecDeque::<WriteRequest>::new();
        let mut input_state = InputState::default();
        let outcome = (|| -> Result<(), EffectFailure> {
            loop {
                let (_, master) = process.as_mut().expect("running PTY");
                let mut descriptors = vec![
                    PollFd::new(wake.as_fd(), PollFlags::POLLIN),
                    PollFd::new(
                        master.as_fd(),
                        PollFlags::POLLIN
                            | if writes.is_empty() {
                                PollFlags::empty()
                            } else {
                                PollFlags::POLLOUT
                            },
                    ),
                ];
                descriptors.extend(self.bridge.descriptors(&state));
                let timeout = if let Some(by) = self.bridge.opening_deadline(&state) {
                    let left = by.saturating_duration_since(std::time::Instant::now());
                    if left.is_zero() {
                        return Err(fault(io::ErrorKind::TimedOut.into()));
                    }
                    PollTimeout::try_from(left.as_nanos().div_ceil(1_000_000))
                        .unwrap_or(PollTimeout::MAX)
                } else {
                    PollTimeout::NONE
                };
                match poll(&mut descriptors, timeout) {
                    Ok(0) => continue,
                    Ok(_) => {}
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(error) => return Err(fault(error.into())),
                }
                let ready: Vec<_> = descriptors
                    .iter()
                    .map(|fd| fd.revents().unwrap_or(PollFlags::empty()))
                    .collect();
                drop(descriptors);
                self.bridge
                    .before_io(&mut state, &ready[2..], &mut input_state, &events)?;
                if !ready[0].is_empty() {
                    wake.drain();
                    screen.remove_closed();
                    while let Ok(input) = incoming.try_recv() {
                        match input {
                            Input::Close => return Ok(()),
                            Input::Subscriber(subscriber) => {
                                screen.subscribe(subscriber, wake.clone());
                            }
                            Input::Resize(next) => {
                                size = next;
                                crate::pty_process::resize(&master, size).map_err(fault)?;
                                screen.resize(size);
                            }
                            Input::Write(input, reply) => {
                                let action = match input {
                                    WriteInput::Command(command) => {
                                        self.bridge.command(&mut state, command)
                                    }
                                    WriteInput::Window(bytes) => CommandAction::Write {
                                        bytes,
                                        origin: WriteOrigin::Window,
                                    },
                                };
                                match action {
                                    CommandAction::Write { bytes, origin } => {
                                        writes.push_back(WriteRequest {
                                            bytes,
                                            origin,
                                            written: 0,
                                            reply,
                                        })
                                    }
                                    CommandAction::Complete(result) => {
                                        let _ = reply.send(result);
                                    }
                                }
                            }
                        }
                    }
                }
                if ready[1].contains(PollFlags::POLLOUT) {
                    while let Some(write) = writes.front_mut() {
                        let previous = write.written;
                        match master.write(&write.bytes[write.written..]) {
                            Ok(0) if write.written != write.bytes.len() => {
                                return Err(EffectFailure::TransportTerminal);
                            }
                            Ok(length) => write.written += length,
                            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                            Err(error) => return Err(fault(error)),
                        }
                        if let Some(fact) = input_state.written(
                            &write.bytes,
                            previous,
                            write.written,
                            write.origin,
                            self.bridge.submit(),
                            &events,
                        )? {
                            self.bridge
                                .write_fact(&mut state, fact, &mut input_state, &events)?;
                        }
                        if write.written == write.bytes.len() {
                            let write = writes.pop_front().unwrap();
                            let _ = write.reply.send(Ok(()));
                        }
                    }
                }
                if !ready[1]
                    .intersection(PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR)
                    .is_empty()
                {
                    let mut bytes = [0; 8192];
                    match master.read(&mut bytes) {
                        Ok(0) => {
                            crate::pty_process::close(process.take().expect("ended PTY"))
                                .map_err(fault)?;
                            if !self.bridge.eof(&mut state, &events)? {
                                return Err(EffectFailure::TransportTerminal);
                            }
                            process = Some(self.start(&command, &state, size)?);
                            screen.process(b"\x1bc");

                            continue;
                        }
                        Ok(length) => {
                            if let Some((reply, origin)) = self.bridge.output(
                                &mut state,
                                &bytes[..length],
                                &mut input_state,
                                &events,
                            )? {
                                writes.push_back(WriteRequest {
                                    bytes: reply,
                                    origin,
                                    written: 0,
                                    reply: oneshot::channel().0,
                                });
                            }
                            screen.process(&bytes[..length]);
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => return Err(fault(error)),
                    }
                }
            }
        })();
        for write in writes {
            let _ = write.reply.send(Err(EffectFailure::TransportTerminal));
        }
        let closed = process
            .map(crate::pty_process::close)
            .transpose()
            .map_err(fault);
        outcome.and(closed.map(|_| ()))
    }
}
impl<B: PtyBridge> HarnessSession for Session<B> {
    fn account_signals(&self, signals: crate::harness_adapter::accounts::Signals) {
        self.bridge.account_signals(signals);
    }
    fn template_tools(&self) -> bool {
        self.bridge.template_tools()
    }
    fn takes_approval(&self) -> bool {
        self.bridge.takes_approval()
    }
    fn per_child_model_arguments(&self) -> bool {
        self.bridge.per_child_model_arguments()
    }
    fn mounted_paths(&self) -> Vec<PathBuf> {
        self.bridge.mounted_paths()
    }
    fn prepare_socket(
        &self,
        binding: &crate::harness_session::SessionBinding,
        folder: &Path,
        node_folder: &Path,
        _has_tools: bool,
        port: Option<u16>,
    ) -> Result<Option<PathBuf>, EffectFailure> {
        self.bridge
            .prepare_socket(binding, folder, node_folder, port)
    }
    fn host_on(&self, terminal: Command) -> Result<(), EffectFailure> {
        *self.host.lock().unwrap() = Some(terminal);
        Ok(())
    }
    fn subscribe(&self, subscriber: SignalSender) {
        if let Some(sender) = self.sender.lock().unwrap().as_ref() {
            let _ = sender.send(Input::Subscriber(subscriber));
        }
    }
    fn resize(&self, size: TerminalSize) {
        *self.size.lock().unwrap() = size;
        if let Some(sender) = self.sender.lock().unwrap().as_ref() {
            let _ = sender.send(Input::Resize(size));
        }
    }
    fn open(
        self: Arc<Self>,
        mut command: Command,
        resume: Option<SessionResume>,
        tools: Value,
        result_schema: Option<Value>,
        stderr: crate::diagnostics::StderrCollector,
        cancel_gate: crate::harness_session::SessionCancelGate,
    ) -> SessionFuture<SessionEvents> {
        *self.cancel_gate.lock().unwrap() = Some(cancel_gate.clone());
        Box::pin(async move {
            let receiver = tokio::task::spawn_blocking({
                let session = self.clone();
                let worker_gate = cancel_gate.clone();
                move || {
                    if worker_gate.is_cancelled() {
                        return Err(EffectFailure::InterpreterFault(
                            circular_runtime::InterpreterFault::Interrupted,
                        ));
                    }
                    let (events, receiver) = tokio::sync::mpsc::unbounded_channel();
                    if result_schema.is_some() {
                        return Err(EffectFailure::HarnessRefused);
                    }
                    command.env("TERM", "xterm-256color").args(&session.args);
                    let size = *session.size.lock().unwrap();
                    let open_child = move |owner: &Self,
                                           resume,
                                           command: &Command,
                                           events: &Events,
                                           gate: &crate::harness_session::SessionCancelGate| {
                        let state =
                            owner
                                .bridge
                                .open(resume, events, command, &tools, &stderr, gate)?;
                        let process = owner.start(command, &state, size)?;
                        Ok::<_, EffectFailure>((state, process))
                    };
                    let mut resume = resume;
                    let opened = if session.bridge.has_opening_handshake() {
                        None
                    } else {
                        Some(open_child(
                            &session,
                            resume.take(),
                            &command,
                            &events,
                            &worker_gate,
                        )?)
                    };
                    let wake = Arc::new(crate::wake::Wake::new().map_err(fault)?);
                    let (queue, incoming) = mpsc::channel();
                    *session.sender.lock().unwrap() = Some(Sender {
                        queue,
                        wake: wake.clone(),
                    });
                    let owner = session.clone();
                    let runtime = tokio::runtime::Handle::current();
                    *session.worker.lock().unwrap() = Some(std::thread::spawn(move || {
                        let _entered = runtime.enter();
                        let opened = match opened {
                            Some(child) => Ok(child),
                            None => open_child(&owner, resume, &command, &events, &worker_gate),
                        };
                        let result = opened.and_then(|(state, (child, master))| {
                            owner.work(
                                child,
                                master,
                                state,
                                incoming,
                                wake,
                                events.clone(),
                                size,
                                command,
                            )
                        });
                        if let Err(error) = result {
                            let _ = events.send(Err(error));
                        }
                    }));
                    Ok(receiver)
                }
            })
            .await
            .map_err(|_| EffectFailure::TransportTerminal)??;
            if cancel_gate.is_cancelled() {
                let _ = self.close().await;
                return Err(EffectFailure::InterpreterFault(
                    circular_runtime::InterpreterFault::Interrupted,
                ));
            }
            Ok(receiver)
        })
    }
    fn send(self: Arc<Self>, command: HarnessCommand) -> SessionFuture<()> {
        self.write(WriteInput::Command(command))
    }
    fn type_keys(self: Arc<Self>, bytes: Vec<u8>) -> Option<SessionFuture<()>> {
        Some(self.write(WriteInput::Window(bytes)))
    }
    fn close(self: Arc<Self>) -> SessionFuture<()> {
        if let Some(sender) = self.sender.lock().unwrap().take() {
            let _ = sender.send(Input::Close);
        }
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                self.bridge.close();
                if let Some(worker) = self.worker.lock().unwrap().take() {
                    worker
                        .join()
                        .map_err(|_| EffectFailure::TransportTerminal)?;
                }
                Ok(())
            })
            .await
            .map_err(|_| EffectFailure::TransportTerminal)?
        })
    }
}
