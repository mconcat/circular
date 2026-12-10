//! ACP sessions over the bounded child's stdio.
mod client;
mod endpoint;
pub(crate) use endpoint::{declared_bridge, fold_resume};
mod turn;
pub(super) use client::SessionClient;

use super::{
    jsonrpc::{Client, ReadEvent, RpcFailure},
    mcp,
    pty::hook::PrivateSocket,
};
use crate::{
    harness_adapter::{Section, accounts::Signals},
    harness_session::{
        HarnessCommand, HarnessSession, HarnessSessionEvent, SessionBinding, SessionEvents,
        SessionFuture, SessionResume,
    },
};
use circular_actors::agent_actor::AgentTransport;
use circular_core::Value as ProductValue;
use circular_runtime::{EffectFailure, InterpreterFault};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};

const TERMINAL: EffectFailure = EffectFailure::TransportTerminal;
const INVALID: EffectFailure = EffectFailure::InterpreterFault(InterpreterFault::InvalidInput);
type Events = mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>;
type CommandReply = (HarnessCommand, oneshot::Sender<Result<(), EffectFailure>>);

fn event(events: &Events, json: Value) -> Result<(), EffectFailure> {
    events
        .send(Ok(super::session_event(json)?))
        .map_err(|_| TERMINAL)
}

fn unsupported(events: &Events, turn: &str, name: &str) -> Result<(), EffectFailure> {
    event(
        events,
        json!({"kind":"progress","turn":turn,"part":"unsupported","text":name}),
    )
}
fn cancelled(id: &Value) -> Value {
    json!({"id":id,"result":{"outcome":{"outcome":"cancelled"}}})
}
fn unknown_method(id: &Value) -> Value {
    json!({"id":id,"error":{"code":-32601,"message":"Method not found"}})
}
pub(super) fn failure(error: RpcFailure) -> EffectFailure {
    match error {
        RpcFailure::Terminal => TERMINAL,
        RpcFailure::Refused(_) => EffectFailure::HarnessRefused,
    }
}
async fn write(client: &Client, frame: Value) -> Result<(), EffectFailure> {
    client
        .write(frame)
        .await
        .map_err(|_| TERMINAL)?
        .map_err(failure)
}

fn account_error(
    events: &Events,
    signals: &Signals,
    error: Value,
) -> Result<Option<circular_runtime::harness_session::AccountStatus>, EffectFailure> {
    let frame = json!({"error":error});
    for observation in signals.observations(&frame) {
        events.send(Ok(observation)).map_err(|_| TERMINAL)?;
    }
    Ok(signals.failure_reason(&frame))
}

pub(super) struct ResumeRefusal {
    code: i64,
    data: Vec<(String, String)>,
}
impl ResumeRefusal {
    fn matches(&self, error: &Value) -> bool {
        error["code"].as_i64() == Some(self.code)
            && self
                .data
                .iter()
                .all(|(key, value)| error["data"].get(key).and_then(Value::as_str) == Some(value))
    }
}

struct Session {
    args: Vec<String>,
    resume_refused: Arc<[ResumeRefusal]>,
    signals: Mutex<Signals>,
    prepared: Mutex<Option<(Option<PrivateSocket>, Duration, Option<String>)>>,
    commands: Mutex<Option<mpsc::UnboundedSender<CommandReply>>>,
    worker: Mutex<
        Option<(
            oneshot::Sender<()>,
            tokio::task::JoinHandle<Result<(), EffectFailure>>,
        )>,
    >,
}

pub(crate) fn declared_session(
    _: AgentTransport,
    item: &toml_edit::Item,
    _: &dyn toml_edit::TableLike,
) -> Result<crate::harness_session::SessionFactory, String> {
    let (args, resume_refused) = arguments(item)?;
    let resume_refused = Arc::<[_]>::from(resume_refused);
    Ok(Arc::new(move || {
        Arc::new(Session {
            args: args.clone(),
            resume_refused: resume_refused.clone(),
            signals: Mutex::default(),
            prepared: Mutex::default(),
            commands: Mutex::default(),
            worker: Mutex::default(),
        })
    }))
}

pub(super) fn arguments(
    item: &toml_edit::Item,
) -> Result<(Vec<String>, Vec<ResumeRefusal>), String> {
    let section = Section::of(item, "session.pipe", &["bridge", "args", "resume_refused"])
        .map_err(|e| e.to_string())?;
    section.get("args").ok_or("session.pipe.args is required")?;
    let args = section.strings("args").map_err(|e| e.to_string())?;
    let mut resume_refused = Vec::new();
    if let Some(rules) = section.get("resume_refused") {
        for rule in rules.as_array().ok_or("resume_refused must be an array")? {
            let rule = rule
                .as_inline_table()
                .ok_or("resume_refused requires tables")?;
            if rule.iter().any(|(key, _)| !matches!(key, "code" | "data")) {
                return Err("unknown resume_refused key".into());
            }
            let code = rule
                .get("code")
                .and_then(toml_edit::Value::as_integer)
                .ok_or("resume_refused.code must be an integer")?;
            let mut data = Vec::new();
            if let Some(fields) = rule.get("data") {
                for (key, value) in fields
                    .as_inline_table()
                    .ok_or("resume_refused.data must be a table")?
                    .iter()
                {
                    data.push((
                        key.to_owned(),
                        value
                            .as_str()
                            .ok_or("resume_refused.data requires strings")?
                            .to_owned(),
                    ));
                }
            }
            resume_refused.push(ResumeRefusal { code, data });
        }
    }
    Ok((args, resume_refused))
}

impl HarnessSession for Session {
    fn account_signals(&self, signals: Signals) {
        *self.signals.lock().unwrap() = signals;
    }
    fn launch_arguments(&self) -> &[String] {
        &self.args
    }
    fn prepare_socket(
        &self,
        binding: &SessionBinding,
        _: &Path,
        _: &Path,
        has_tools: bool,
        _: Option<u16>,
    ) -> Result<Option<PathBuf>, EffectFailure> {
        let socket = has_tools
            .then(PrivateSocket::open)
            .transpose()
            .map_err(super::pty::fault)?;
        let path = socket.as_ref().map(|socket| socket.path.clone());
        *self.prepared.lock().unwrap() = Some((socket, binding.deadline, binding.model.clone()));
        Ok(path)
    }

    fn open(
        self: Arc<Self>,
        command: Command,
        resume: Option<SessionResume>,
        tools: ProductValue,
        result_schema: Option<ProductValue>,
        output: crate::diagnostics::StderrCollector,
        cancel_gate: crate::harness_session::SessionCancelGate,
    ) -> SessionFuture<SessionEvents> {
        Box::pin(async move {
            let interrupted = || EffectFailure::InterpreterFault(InterpreterFault::Interrupted);
            if result_schema.is_some() {
                return Err(EffectFailure::HarnessRefused);
            }
            let (socket, deadline, model) = self.prepared.lock().unwrap().take().ok_or(INVALID)?;
            let spawn_gate = cancel_gate.clone();
            let (mut client, mut listener) = tokio::task::spawn_blocking(move || {
                if spawn_gate.is_cancelled() {
                    return Err(interrupted());
                }
                let (servers, listener) = match socket {
                    None => (json!([]), None),
                    Some(socket) => {
                        let exe = std::env::current_exe().map_err(super::pty::fault)?;
                        let servers = json!([{"name":"circular","command":exe.to_str().ok_or(INVALID)?,
                            "args":["__harness-mcp",socket.path.to_str().ok_or(INVALID)?],"env":[]}]);
                        (servers, Some(mcp::Listener::start(socket, deadline).map_err(super::pty::fault)?))
                    }
                };
                let client =
                    SessionClient::spawn_gated(command, &output, servers, Some(&spawn_gate))
                        .map_err(|err| err.map_or_else(interrupted, failure))?;
                Ok::<_, EffectFailure>((client, listener))
            }).await.map_err(|_| TERMINAL)??;
            if cancel_gate.is_cancelled() {
                let _ = tokio::task::spawn_blocking(move || {
                    drop(client);
                    drop(listener);
                })
                .await;
                return Err(interrupted());
            }
            let (commands, mut receiver) = mpsc::unbounded_channel();
            *self.commands.lock().unwrap() = Some(commands);
            let (stop, mut closing) = oneshot::channel();
            let (events, stream) = mpsc::unbounded_channel();
            let signals = self.signals.lock().unwrap().clone();
            let rpc = client.rpc().clone();
            let mut state = turn::State::new(events.clone(), rpc, signals, &tools);
            let rules = self.resume_refused.clone();
            let worker = tokio::spawn(async move {
                let result = tokio::select! {
                    _ = &mut closing => Ok(()),
                    result = Self::run(&rules, &mut client, &mut state, resume, model.as_deref(), &mut listener, &mut receiver) => result,
                };
                if let Err(error) = result {
                    let _ = events.send(Err(error));
                }
                let cleanup = tokio::time::timeout(deadline, state.cancel_permissions())
                    .await
                    .unwrap_or(Err(TERMINAL));
                drop(state);
                drop(listener);
                let closed = tokio::task::spawn_blocking(move || client.close().map_err(failure))
                    .await
                    .map_err(|_| TERMINAL)?;
                cleanup.and(closed)
            });
            *self.worker.lock().unwrap() = Some((stop, worker));
            Ok(stream)
        })
    }

    fn send(self: Arc<Self>, command: HarnessCommand) -> SessionFuture<()> {
        let commands = self.commands.lock().unwrap();
        let Some(commands) = commands.as_ref() else {
            let result = if command.op() == "interrupt" {
                Ok(())
            } else {
                Err(TERMINAL)
            };
            return Box::pin(async move { result });
        };
        let (reply, result) = oneshot::channel();
        let sent = commands.send((command, reply)).is_ok();
        Box::pin(async move {
            if !sent {
                return Err(TERMINAL);
            }
            result.await.map_err(|_| TERMINAL)?
        })
    }
    fn close(self: Arc<Self>) -> SessionFuture<()> {
        Box::pin(async move {
            let worker = self.worker.lock().unwrap().take();
            if let Some((stop, worker)) = worker {
                let _ = stop.send(());
                worker.await.map_err(|_| TERMINAL)??;
            }
            self.commands.lock().unwrap().take();
            self.prepared.lock().unwrap().take();
            Ok(())
        })
    }
}

pub(super) async fn open_session(
    rules: &[ResumeRefusal],
    client: &mut SessionClient,
    resume: Option<String>,
    model: Option<&str>,
    events: &Events,
    signals: &Signals,
) -> Result<String, EffectFailure> {
    client.initialize().await.map_err(failure)?;
    let classify = |error: RpcFailure| {
        let RpcFailure::Refused(raw) = error else {
            return TERMINAL;
        };
        match account_error(events, signals, raw) {
            Ok(status) => status
                .and_then(|status| status.refusal())
                .unwrap_or(EffectFailure::HarnessRefused),
            Err(error) => error,
        }
    };
    let mut loaded = resume;
    if let Some(session) = &loaded
        && let Err(error) = client.load_session(session).await
    {
        let missing = matches!(&error, RpcFailure::Refused(raw) if rules.iter().any(|rule| rule.matches(raw)));
        let reason = classify(error);
        if !missing || reason != EffectFailure::HarnessRefused {
            return Err(reason);
        }
        event(events, json!({"kind":"resume_refused","session":session}))?;
        loaded = None;
    }
    let session = match loaded {
        Some(session) => session,
        None => client.new_session().await.map_err(classify)?,
    };
    if let Some(model) = model {
        client.set_model(&session, model).await.map_err(classify)?;
    }
    Ok(session)
}

impl Session {
    async fn run(
        rules: &[ResumeRefusal],
        client: &mut SessionClient,
        state: &mut turn::State,
        resume: Option<String>,
        model: Option<&str>,
        listener: &mut Option<mcp::Listener>,
        commands: &mut mpsc::UnboundedReceiver<CommandReply>,
    ) -> Result<(), EffectFailure> {
        async fn message(
            listener: &mut Option<mcp::Listener>,
        ) -> Result<mcp::Message, EffectFailure> {
            match listener {
                Some(listener) => listener.messages.recv().await.ok_or(TERMINAL)?,
                None => std::future::pending().await,
            }
        }
        let mut early = Vec::new();
        let session = {
            let signals = state.signals.clone();
            let events = state.events.clone();
            let open = open_session(rules, client, resume, model, &events, &signals);
            tokio::pin!(open);
            loop {
                tokio::select! {
                    session = &mut open => break session?,
                    incoming = message(listener) => early.extend(state.mcp(incoming?).await?),
                    command = commands.recv() => {
                        let Some((command, reply)) = command else { return Ok(()); };
                        let _ = reply.send(if command.op() == "interrupt" { Ok(()) } else { Err(EffectFailure::HarnessRefused) });
                    }
                }
            }
        };
        event(
            &state.events,
            json!({"kind":"session_opened","session":session}),
        )?;
        for diagnostic in early {
            event(&state.events, diagnostic)?;
        }
        for name in client.unsupported.drain(..) {
            unsupported(&state.events, "", &name)?;
        }
        loop {
            tokio::select! {
                frame = client.next_event() => match frame.ok_or(TERMINAL)?.map_err(failure)? {
                    ReadEvent::Response(_) => state.complete().await?,
                    ReadEvent::Frame(frame) => state.frame(&session,frame).await?,
                },
                incoming = message(listener) => {
                    if let Some(value) = state.mcp(incoming?).await? { event(&state.events, value)?; }
                }
                command = commands.recv() => {
                    let Some((command, reply)) = command else { return Ok(()); };
                    let result = state.command(&session,&command).await;
                    let _ = reply.send(result);
                }
            }
        }
    }
}
