//! Claude stream-json. The kernel owns session lifetime and command futures;
//! these two blocking workers only move stdio and translate its frames.
#[path = "session/wire.rs"]
mod wire;
use crate::harness_session::{
    HarnessCommand, HarnessSession, SessionEvents, SessionFuture, SessionResume,
};
use crate::peer_bridges::copy_command;
pub(super) use crate::peer_bridges::pty::uuid;
use circular_core::Value;
use circular_runtime::{EffectFailure, InterpreterFault};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
};
use tokio::sync::oneshot;
use wire::{ReadResult, State};

pub(super) fn part(name: &str) -> &'static str {
    match name {
        "Bash" => "command",
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "file_change",
        _ => "tool",
    }
}

struct Frame {
    value: serde_json::Value,
    written: Option<u64>,
}
#[derive(Default)]
struct Process {
    closed: bool,
    cancel_gate: Option<crate::harness_session::SessionCancelGate>,
    child: Option<Arc<Mutex<Child>>>,
}
struct Session {
    args: Vec<String>,
    signals: Mutex<crate::harness_adapter::accounts::Signals>,
    state: Mutex<Option<Arc<Mutex<State>>>>,
    process: Mutex<Process>,
    reader: Mutex<Option<std::thread::JoinHandle<()>>>,
}
pub(crate) fn declared_session(
    _: circular_actors::agent_actor::AgentTransport,
    item: &toml_edit::Item,
    _: &dyn toml_edit::TableLike,
) -> Result<crate::harness_session::SessionFactory, String> {
    let table = item.as_table_like().ok_or("session must be a table")?;
    if table
        .iter()
        .any(|(key, _)| !["bridge", "args"].contains(&key))
    {
        return Err("unknown session setting".into());
    }
    let args = table
        .get("args")
        .and_then(toml_edit::Item::as_array)
        .ok_or("session.args must be an array")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "session.args must contain strings".to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Arc::new(move || {
        Arc::new(Session {
            args: args.clone(),
            signals: Mutex::new(Default::default()),
            state: Mutex::new(None),
            process: Mutex::new(Process::default()),
            reader: Mutex::new(None),
        })
    }))
}
fn invalid() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::InvalidInput)
}
fn fault(e: std::io::Error) -> EffectFailure {
    EffectFailure::InterpreterFault(e.kind().into())
}
struct Pipes {
    child: Arc<Mutex<Child>>,
    reader: BufReader<std::process::ChildStdout>,
    writer: std::thread::JoinHandle<()>,
}
impl Session {
    fn connect(
        &self,
        base: &Command,
        state: &Arc<Mutex<State>>,
        resume: bool,
        stderr: &crate::diagnostics::StderrCollector,
    ) -> Result<Pipes, EffectFailure> {
        let mut process = self.process.lock().unwrap();
        if process.closed {
            return Err(EffectFailure::TransportTerminal);
        }
        let mut command = copy_command(base);
        command.args(&self.args);
        command.arg(if resume { "--resume" } else { "--session-id" });
        command.arg(&state.lock().unwrap().session);
        let mut spawn_child = || {
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(fault)
        };
        let mut child = match &process.cancel_gate {
            Some(gate) => gate.spawn_unless_cancelled(
                || EffectFailure::InterpreterFault(InterpreterFault::Interrupted),
                spawn_child,
            )?,
            None => spawn_child()?,
        };
        if let Err(error) = stderr.collect(child.stderr.take().expect("piped stderr")) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(fault(error));
        }
        let reader = BufReader::new(child.stdout.take().expect("piped stdout"));
        let mut stdin = child.stdin.take().expect("piped stdin");
        let child = Arc::new(Mutex::new(child));
        process.child = Some(child.clone());
        let (writes, frames) = mpsc::channel::<Option<Frame>>();
        state.lock().unwrap().writes = Some(writes);
        let shared = state.clone();
        let writer_child = child.clone();
        let writer = std::thread::spawn(move || {
            for frame in frames {
                let Some(frame) = frame else {
                    break;
                };
                let result = (|| {
                    serde_json::to_writer(&mut stdin, &frame.value)
                        .map_err(|_| EffectFailure::TransportTerminal)?;
                    stdin
                        .write_all(b"\n")
                        .and_then(|()| stdin.flush())
                        .map_err(|_| EffectFailure::TransportTerminal)
                })();
                let mut state = shared.lock().unwrap();
                if let Some(id) = frame.written {
                    state.answer(id, result.clone());
                }
                if result.is_err() {
                    let _ = writer_child.lock().unwrap().kill();
                    break;
                }
            }
        });
        let initialized = state.lock().unwrap().initialize();
        if let Err(error) = initialized {
            let _ = child.lock().unwrap().kill();
            let _ = child.lock().unwrap().wait();
            let _ = writer.join();
            return Err(error);
        }
        Ok(Pipes {
            child,
            reader,
            writer,
        })
    }
    fn read(
        self: Arc<Self>,
        base: Command,
        state: Arc<Mutex<State>>,
        mut pipes: Pipes,
        stderr: crate::diagnostics::StderrCollector,
    ) {
        let error = loop {
            let result = loop {
                let mut line = String::new();
                match pipes.reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break Err(EffectFailure::TransportTerminal),
                    Ok(_) => {}
                }
                let frame = match serde_json::from_str(&line) {
                    Ok(frame) => frame,
                    Err(_) => break Err(invalid()),
                };
                let reason = self.signals.lock().unwrap().failure_reason(&frame);
                for event in self.signals.lock().unwrap().observations(&frame) {
                    let _ = state.lock().unwrap().events.send(Ok(event));
                }
                match state.lock().unwrap().read(frame, reason) {
                    Ok(ReadResult::Continue) => {}
                    other => break other,
                }
            };
            if let Some(writes) = state.lock().unwrap().writes.take() {
                let _ = writes.send(None);
            }
            {
                let mut child = pipes.child.lock().unwrap();
                if child.try_wait().ok().flatten().is_none() {
                    let _ = child.kill();
                }
                let _ = child.wait();
            }
            let _ = pipes.writer.join();
            match result {
                Ok(ReadResult::ResumeRefused) => {
                    let new_id = match uuid() {
                        Ok(id) => id,
                        Err(e) => break e,
                    };
                    {
                        let mut state = state.lock().unwrap();
                        state.session = new_id;
                    }
                    match self.connect(&base, &state, false, &stderr) {
                        Ok(next) => pipes = next,
                        Err(e) => break e,
                    }
                }
                Err(e) => break e,
                Ok(ReadResult::Continue) => unreachable!(),
            }
        };
        let mut state = state.lock().unwrap();
        state.responses.end(EffectFailure::TransportTerminal);
        let _ = state.events.send(Err(error));
    }
}
impl HarnessSession for Session {
    fn account_signals(&self, signals: crate::harness_adapter::accounts::Signals) {
        *self.signals.lock().unwrap() = signals;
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
        self.process.lock().unwrap().cancel_gate = Some(cancel_gate.clone());
        Box::pin(async move {
            let opened = tokio::task::spawn_blocking({
                let session = self.clone();
                move || {
                    if let Some(result_schema) = result_schema {
                        command
                            .arg("--json-schema")
                            .arg(crate::harness_session::json(&result_schema).to_string());
                    }
                    let (events, output) = tokio::sync::mpsc::unbounded_channel();
                    let resuming = resume.is_some();
                    let id = match resume {
                        Some(id) => id,
                        None => uuid()?,
                    };
                    let state = Arc::new(Mutex::new(State::new(id, resuming, tools, events)));
                    let pipes = session.connect(&command, &state, resuming, &stderr)?;
                    *session.state.lock().unwrap() = Some(state.clone());
                    let bridge = session.clone();
                    *session.reader.lock().unwrap() = Some(std::thread::spawn(move || {
                        bridge.read(command, state, pipes, stderr)
                    }));
                    Ok(output)
                }
            })
            .await
            .map_err(|_| EffectFailure::TransportTerminal)??;
            if cancel_gate.is_cancelled() {
                let _ = self.close().await;
                return Err(EffectFailure::InterpreterFault(
                    InterpreterFault::Interrupted,
                ));
            }
            Ok(opened)
        })
    }
    fn send(self: Arc<Self>, command: HarnessCommand) -> SessionFuture<()> {
        let result = self
            .state
            .lock()
            .unwrap()
            .as_ref()
            .ok_or(EffectFailure::TransportTerminal)
            .and_then(|state| state.lock().unwrap().command(command));
        Box::pin(async move {
            let answer: oneshot::Receiver<Result<(), EffectFailure>> = result?;
            answer.await.map_err(|_| EffectFailure::TransportTerminal)?
        })
    }
    fn close(self: Arc<Self>) -> SessionFuture<()> {
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let mut result = Ok(());
                {
                    let mut process = self.process.lock().unwrap();
                    process.closed = true;
                    if let Some(child) = &process.child {
                        let mut child = child.lock().unwrap();
                        if child.try_wait().ok().flatten().is_none() {
                            result = child.kill().map_err(fault);
                        }
                    }
                }
                if let Some(state) = self.state.lock().unwrap().as_ref() {
                    if let Some(writes) = state.lock().unwrap().writes.take() {
                        let _ = writes.send(None);
                    }
                }
                if let Some(reader) = self.reader.lock().unwrap().take() {
                    if reader.join().is_err() {
                        result = Err(EffectFailure::TransportTerminal);
                    }
                }
                self.process.lock().unwrap().child.take();
                if let Some(state) = self.state.lock().unwrap().as_ref() {
                    state
                        .lock()
                        .unwrap()
                        .responses
                        .end(EffectFailure::TransportTerminal);
                }
                result
            })
            .await
            .map_err(|_| EffectFailure::TransportTerminal)?
        })
    }
}
