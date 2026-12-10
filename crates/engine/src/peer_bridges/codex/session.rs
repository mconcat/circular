//! Actor-owned Codex app-server session. Only this module translates session wire vocabulary.
use super::super::jsonrpc::{Client, Connection, Incoming, IncomingReceiver, Reply, RpcFailure};
use super::transport::{DIALECT, initialize};
use crate::harness_session::{
    HarnessCommand, HarnessSession, HarnessSessionEvent, SessionEvents, SessionFuture,
    SessionResume, json as wire_value, tool_result_text,
};
use circular_core::Value as ProductValue;
use circular_runtime::{EffectFailure, InterpreterFault};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::{mpsc, oneshot};

type SendCommand = (HarnessCommand, oneshot::Sender<SessionFuture<()>>);
struct PendingStart {
    reference: u64,
    response: Reply,
    reply: oneshot::Sender<Result<(), EffectFailure>>,
    /// Steers and interrupts sent before this reply. They go, in order, to the turn it binds.
    deferred: Vec<SendCommand>,
}
/// The provider request a steer or interrupt makes of the provider turn `turn`.
fn turn_request(client: &Client, thread: &str, turn: &str, command: &HarnessCommand) -> Reply {
    if command.op() == "steer" {
        client.request(
            "turn/steer",
            json!({"threadId":thread,"expectedTurnId":turn,"input":[{"type":"text","text":wire_value(command.field("text").unwrap())}]}),
        )
    } else {
        client.request("turn/interrupt", json!({"threadId":thread,"turnId":turn}))
    }
}
struct Settings {
    args: Vec<String>,
    approval: String,
    reviewer: String,
    sandbox: String,
    sandbox_policy: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_start_replies_bind_turns_and_completed_bodies_are_released() {
        let (events, mut arrivals) = mpsc::unbounded_channel();
        let mut state = State {
            thread: "t".into(),
            current: None,
            turns: BTreeMap::new(),
            references: BTreeMap::new(),
            requests: BTreeMap::new(),
        };
        for (reference, status, error, expected) in [
            (
                0,
                "completed",
                json!({"message":"ignored"}),
                "fallback body",
            ),
            (
                1,
                "failed",
                json!({"message":"invalid_json_schema: required must include answer"}),
                "invalid_json_schema: required must include answer",
            ),
            (2, "failed", json!({"message":false}), "fallback body"),
        ] {
            let id = format!("turn-{reference}");
            state.bind_turn(&id, reference).unwrap();
            state.turns.get_mut(&id).unwrap().last_message = "fallback body".into();
            state
                .notification(
                    &events,
                    json!({"method":"turn/completed","params":{
                "turn":{"id":id,"status":status,"error":error}}}),
                    None,
                )
                .unwrap();
            let event = arrivals.try_recv().unwrap().unwrap();
            assert_eq!(event.text("text"), Some(expected));
            assert_eq!(event.turn_ref(), Some(reference));
            assert!(state.turns.is_empty());
        }
        assert_eq!(
            state.references,
            BTreeMap::from([
                ("turn-0".into(), 0),
                ("turn-1".into(), 1),
                ("turn-2".into(), 2),
            ])
        );
        for (method, turn) in [
            ("turn/started", json!({"id":"turn-0"})),
            ("turn/started", json!({"id":"unknown"})),
            (
                "turn/completed",
                json!({"id":"turn-0","status":"completed"}),
            ),
            (
                "turn/completed",
                json!({"id":"unknown","status":"completed"}),
            ),
            ("turn/completed", json!({"status":"completed"})),
        ] {
            state
                .notification(
                    &events,
                    json!({"method":method,"params":{"turn":turn}}),
                    None,
                )
                .unwrap();
            let event = arrivals.try_recv().unwrap().unwrap();
            assert_eq!(event.kind(), "progress");
            assert_eq!(event.text("part"), Some("unsupported"));
            assert_eq!(event.text("text"), Some(method));
            assert!(state.turns.is_empty());
            assert!(state.current.is_none());
        }
        state.bind_turn("turn-0", 0).unwrap();
        assert!(state.turns.is_empty());
        state.bind_turn("turn-3", 3).unwrap();
        assert_eq!(state.current.as_deref(), Some("turn-3"));
        assert_eq!(state.turns["turn-3"].reference, 3);
        let turn = state.turns.get_mut("turn-3").unwrap();
        turn.last_message = "unfinished body".into();
        turn.message_item = "unfinished-message".into();
        turn.items.insert("unfinished-item".into(), Instant::now());
        state.finish_turn(3);
        assert!(state.turns.is_empty());
        assert!(state.current.is_none());
        assert_eq!(state.references["turn-3"], 3);
        state
            .notification(
                &events,
                json!({"method":"turn/completed","params":{
            "turn":{"id":"turn-3","status":"completed"}}}),
                None,
            )
            .unwrap();
        assert_eq!(
            arrivals.try_recv().unwrap().unwrap().text("part"),
            Some("unsupported")
        );
    }
}
struct Session {
    settings: Arc<Settings>,
    signals: Mutex<crate::harness_adapter::accounts::Signals>,
    connection: Mutex<Option<Connection>>,
    commands: Mutex<Option<mpsc::UnboundedSender<SendCommand>>>,
    worker: Mutex<Option<tokio::task::JoinHandle<()>>>,
}
pub(crate) fn declared_session(
    transport: circular_actors::agent_actor::AgentTransport,
    item: &toml_edit::Item,
    _: &dyn toml_edit::TableLike,
) -> Result<crate::harness_session::SessionFactory, String> {
    match transport {
        circular_actors::agent_actor::AgentTransport::Pipe => {}
        circular_actors::agent_actor::AgentTransport::Pty => {
            return Err("unsupported session transport: pty".into());
        }
    }
    let table = item.as_table_like().ok_or("session must be a table")?;
    for (key, _) in table.iter() {
        if ![
            "bridge",
            "args",
            "approval_policy",
            "approvals_reviewer",
            "sandbox",
            "sandbox_policy",
            "network_access",
        ]
        .contains(&key)
        {
            return Err(format!("unknown session setting {key}"));
        }
    }
    let string = |key| {
        table
            .get(key)
            .and_then(toml_edit::Item::as_str)
            .map(str::to_owned)
            .ok_or_else(|| format!("session.{key} must be a string"))
    };
    let args = declared_args(item)?;
    let settings = Arc::new(Settings {
        args,
        approval: string("approval_policy")?,
        reviewer: string("approvals_reviewer")?,
        sandbox: string("sandbox")?,
        sandbox_policy: declared_sandbox_policy(item)?,
    });
    Ok(Arc::new(move || {
        Arc::new(Session {
            signals: Mutex::new(Default::default()),
            settings: settings.clone(),
            connection: Mutex::new(None),
            commands: Mutex::new(None),
            worker: Mutex::new(None),
        })
    }))
}
pub(super) fn declared_sandbox_policy(item: &toml_edit::Item) -> Result<Value, String> {
    let string = |key| {
        item.get(key)
            .and_then(toml_edit::Item::as_str)
            .ok_or_else(|| format!("session.{key} must be a string"))
    };
    Ok(json!({
        "type": string("sandbox_policy")?,
        "networkAccess": string("network_access")?,
    }))
}

pub(super) fn declared_args(item: &toml_edit::Item) -> Result<Vec<String>, String> {
    item.get("args")
        .and_then(toml_edit::Item::as_array)
        .ok_or("session.args must be an array")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "session.args must contain strings".to_owned())
        })
        .collect()
}
fn failure(error: RpcFailure) -> EffectFailure {
    match error {
        RpcFailure::Refused(_) => EffectFailure::HarnessRefused,
        RpcFailure::Terminal => EffectFailure::TransportTerminal,
    }
}
fn invalid() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::InvalidInput)
}
pub(super) async fn response(reply: Reply) -> Result<Value, EffectFailure> {
    reply
        .await
        .map_err(|_| EffectFailure::TransportTerminal)?
        .map_err(failure)
}
pub(super) async fn written(
    reply: oneshot::Receiver<Result<(), RpcFailure>>,
) -> Result<(), EffectFailure> {
    reply
        .await
        .map_err(|_| EffectFailure::TransportTerminal)?
        .map_err(failure)
}
/// Codex runs the agent's command through the user's shell (`/bin/zsh -lc '<command>'`).
/// The permission summary is the command the agent wrote, as the Claude bridge reports it.
fn agent_command(command: &str) -> String {
    match shlex::split(command).as_deref() {
        Some([shell, flag, script])
            if matches!(flag.as_str(), "-c" | "-lc")
                && matches!(shell.rsplit('/').next(), Some("sh" | "bash" | "zsh")) =>
        {
            script.clone()
        }
        _ => command.to_owned(),
    }
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, EffectFailure> {
    value.get(key).and_then(Value::as_str).ok_or_else(invalid)
}
fn event(
    events: &mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
    value: Value,
) -> Result<(), EffectFailure> {
    events
        .send(Ok(crate::peer_bridges::session_event(value)?))
        .map_err(|_| EffectFailure::TransportTerminal)
}
fn command_response(
    request: Reply,
    events: &mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
) -> SessionFuture<()> {
    let events = events.clone();
    Box::pin(async move {
        let result = response(request).await;
        if let Err(error) = &result
            && *error != EffectFailure::HarnessRefused
        {
            let _ = events.send(Err(error.clone()));
        }
        result.map(|_| ())
    })
}
/// One projection of the actor's tool list. Nameless policy entries expose no named function.
fn dynamic_tools(tools: &ProductValue) -> Value {
    Value::Array(tools.as_array().into_iter().flatten().filter_map(|tool| {
        let tool = tool.as_object()?;
        let name = tool.get("name")?.as_str()?;
        Some(json!({"type":"function","name":name,
            "description":tool.get("description").and_then(ProductValue::as_str).unwrap_or(""),
            "inputSchema":tool.get("input_schema").map(wire_value).unwrap_or_else(|| json!({"type":"object","properties":{}}))}))
    }).collect())
}
impl HarnessSession for Session {
    fn refresh_account(self: Arc<Self>) -> SessionFuture<()> {
        self.send(HarnessCommand::new("account_refresh", []))
    }
    fn account_signals(&self, signals: crate::harness_adapter::accounts::Signals) {
        *self.signals.lock().unwrap() = signals;
    }
    fn open(
        self: Arc<Self>,
        mut command: std::process::Command,
        resume: Option<SessionResume>,
        tools: ProductValue,
        result_schema: Option<ProductValue>,
        output: crate::diagnostics::StderrCollector,
        cancel_gate: crate::harness_session::SessionCancelGate,
    ) -> SessionFuture<SessionEvents> {
        Box::pin(async move {
            let interrupted =
                || EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::Interrupted);
            command.args(&self.settings.args);
            let spawn_gate = cancel_gate.clone();
            let (connection, incoming) = tokio::task::spawn_blocking(move || {
                Connection::spawn_gated(DIALECT, command, &output, Some(&spawn_gate))
                    .map_err(|err| err.map_or_else(interrupted, failure))
            })
            .await
            .map_err(|_| EffectFailure::TransportTerminal)??;
            if cancel_gate.is_cancelled() {
                let _ = tokio::task::spawn_blocking(move || drop(connection)).await;
                return Err(interrupted());
            }
            let client = connection.client.clone();
            *self.connection.lock().unwrap() = Some(connection);
            let (commands, receiver) = mpsc::unbounded_channel();
            *self.commands.lock().unwrap() = Some(commands);
            let (events, output) = mpsc::unbounded_channel();
            let settings = self.settings.clone();
            let signals = self.signals.lock().unwrap().clone();
            *self.worker.lock().unwrap() = Some(tokio::spawn(async move {
                let result = run(
                    client,
                    incoming,
                    receiver,
                    &events,
                    &settings,
                    signals,
                    resume,
                    tools,
                    result_schema,
                )
                .await;
                if let Err(error) = result {
                    let _ = events.send(Err(error));
                }
            }));
            Ok(output)
        })
    }
    fn send(self: Arc<Self>, command: HarnessCommand) -> SessionFuture<()> {
        let (reply, answer) = oneshot::channel();
        let queued = self
            .commands
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|sender| sender.send((command, reply)).is_ok());
        Box::pin(async move {
            if !queued {
                return Err(EffectFailure::TransportTerminal);
            }
            answer
                .await
                .map_err(|_| EffectFailure::TransportTerminal)?
                .await
        })
    }
    fn close(self: Arc<Self>) -> SessionFuture<()> {
        Box::pin(async move {
            self.commands.lock().unwrap().take();
            let worker = self.worker.lock().unwrap().take();
            if let Some(worker) = worker {
                worker.abort();
                let _ = worker.await;
            }
            let connection = self.connection.lock().unwrap().take();
            tokio::task::spawn_blocking(move || match connection {
                Some(mut connection) => connection.close().map_err(failure),
                None => Ok(()),
            })
            .await
            .map_err(|_| EffectFailure::TransportTerminal)?
        })
    }
}
struct Turn {
    reference: u64,
    last_message: String,
    message_item: String,
    items: BTreeMap<String, Instant>,
}
struct Request {
    id: Value,
    method: String,
    params: Value,
}
struct State {
    thread: String,
    current: Option<String>,
    turns: BTreeMap<String, Turn>,
    references: BTreeMap<String, u64>,
    requests: BTreeMap<String, Request>,
}
impl State {
    fn bind_turn(&mut self, id: &str, reference: u64) -> Result<(), EffectFailure> {
        if let Some(previous) = self.references.get(id) {
            return if *previous == reference {
                Ok(())
            } else {
                Err(invalid())
            };
        }
        self.references.insert(id.to_owned(), reference);
        self.turns.insert(
            id.to_owned(),
            Turn {
                reference,
                last_message: String::new(),
                message_item: String::new(),
                items: BTreeMap::new(),
            },
        );
        self.current = Some(id.to_owned());
        Ok(())
    }
    fn finish_turn(&mut self, reference: u64) {
        self.turns.retain(|id, turn| {
            if turn.reference != reference {
                return true;
            }
            if self.current.as_deref() == Some(id) {
                self.current = None;
            }
            false
        });
    }
    fn progress(
        &self,
        events: &mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
        turn: &str,
        part: &str,
        text: impl Into<String>,
    ) -> Result<(), EffectFailure> {
        event(
            events,
            json!({"kind":"progress","turn":turn,"part":part,"text":text.into()}),
        )
    }
    fn server_request(
        &mut self,
        client: &Client,
        events: &mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
        frame: Value,
    ) -> Result<(), EffectFailure> {
        let method = text(&frame, "method")?;
        let params = &frame["params"];
        let id = frame["id"].clone();
        let request = json!([self.thread, id]).to_string();
        let turn = params["turnId"].as_str();
        let known_turn = turn.is_some_and(|id| self.turns.contains_key(id));
        let turn = turn.unwrap_or("");
        let value = match method {
            "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval"
                if known_turn =>
            {
                let (action, summary) = match method {
                    "item/commandExecution/requestApproval" => (
                        "command",
                        agent_command(params["command"].as_str().unwrap_or("")),
                    ),
                    "item/fileChange/requestApproval" => (
                        "file_change",
                        params["reason"].as_str().unwrap_or("").to_owned(),
                    ),
                    _ => (
                        "permissions",
                        params["reason"].as_str().unwrap_or("").to_owned(),
                    ),
                };
                let mut value = json!({"kind":"permission","turn":turn,"request":request,"action":action,"summary":summary,"detail":params});
                if let Some(item) = params["itemId"].as_str() {
                    value["item"] = item.into();
                }
                value
            }
            "item/tool/call" if known_turn => {
                json!({"kind":"tool_call","turn":turn,"request":request,"tool":text(params,"tool")?,"arguments":params["arguments"].to_string()})
            }
            "item/tool/requestUserInput" if known_turn => {
                json!({"kind":"question","turn":turn,"request":request,"questions":params["questions"].to_string()})
            }
            _ => {
                let _ = client
                    .write(json!({"id":id,"error":{"code":-32601,"message":"Method not found"}}));
                return self.progress(events, turn, "unsupported", method);
            }
        };
        self.requests.insert(
            request,
            Request {
                id,
                method: method.to_owned(),
                params: params.clone(),
            },
        );
        event(events, value)
    }
    fn notification(
        &mut self,
        events: &mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
        frame: Value,
        failure_reason: Option<circular_runtime::harness_session::AccountStatus>,
    ) -> Result<(), EffectFailure> {
        let method = text(&frame, "method")?;
        let p = &frame["params"];
        if method == "serverRequest/resolved" {
            self.requests
                .remove(&json!([self.thread, p["requestId"]]).to_string());
            return Ok(());
        }
        if method == "turn/started" || method == "turn/completed" {
            let Some(id) = p["turn"]["id"].as_str() else {
                return self.progress(events, "", "unsupported", method);
            };
            let Some(turn) = self.turns.get_mut(id) else {
                return self.progress(events, id, "unsupported", method);
            };
            let reference = turn.reference;
            if method == "turn/started" {
                return Ok(());
            }
            if let Some(items) = p["turn"]["items"].as_array() {
                for item in items {
                    if item["type"] == "agentMessage" {
                        turn.last_message = text(item, "text")?.to_owned();
                    }
                }
            }
            let status = text(&p["turn"], "status")?;
            if !["completed", "interrupted", "failed"].contains(&status) {
                return Err(invalid());
            }
            let message = if status == "failed" {
                p["turn"]["error"]["message"].as_str().map(str::to_owned)
            } else {
                None
            }
            .unwrap_or_else(|| std::mem::take(&mut turn.last_message));
            self.finish_turn(reference);
            let mut completed = json!({"kind":"turn_completed","turn":id,"ref":reference,"status":status,"text":message});
            if status == "failed"
                && let Some(reason) = failure_reason
            {
                completed["reason"] = reason.as_str().into();
            }
            return event(events, completed);
        }
        let Some(id) = p["turnId"].as_str() else {
            return self.progress(events, "", "unsupported", method);
        };
        if !self.turns.contains_key(id) {
            return self.progress(events, id, "unsupported", method);
        }
        let (part, content) = match method {
            "item/agentMessage/delta" => {
                let turn = self.turns.get_mut(id).ok_or_else(invalid)?;
                let item = text(p, "itemId")?;
                if turn.message_item != item {
                    turn.message_item = item.to_owned();
                    turn.last_message.clear();
                }
                let delta = text(p, "delta")?;
                turn.last_message.push_str(delta);
                ("message", delta.to_owned())
            }
            "item/plan/delta" => ("plan", text(p, "delta")?.to_owned()),
            "item/commandExecution/outputDelta" => ("command", text(p, "delta")?.to_owned()),
            "item/fileChange/outputDelta" => ("file_change", text(p, "delta")?.to_owned()),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                ("reasoning", text(p, "delta")?.to_owned())
            }
            "item/reasoning/summaryPartAdded" => ("reasoning", p.to_string()),
            "turn/plan/updated" => ("plan", p.to_string()),
            "turn/diff/updated" => ("file_change", text(p, "diff")?.to_owned()),
            "item/fileChange/patchUpdated" => ("file_change", p["changes"].to_string()),
            "item/commandExecution/terminalInteraction" => ("command", p.to_string()),
            "item/mcpToolCall/progress" => ("tool", text(p, "message")?.to_owned()),
            "item/started" | "item/completed" => {
                let item = &p["item"];
                let part = match text(item, "type")? {
                    "agentMessage" => {
                        if method == "item/completed" {
                            let turn = self.turns.get_mut(id).ok_or_else(invalid)?;
                            turn.message_item = text(item, "id")?.to_owned();
                            turn.last_message = text(item, "text")?.to_owned();
                        }
                        "message"
                    }
                    "plan" => "plan",
                    "commandExecution" => "command",
                    "fileChange" => "file_change",
                    "reasoning" => "reasoning",
                    "mcpToolCall"
                    | "dynamicToolCall"
                    | "collabAgentToolCall"
                    | "webSearch"
                    | "imageGeneration" => "tool",
                    "userMessage" => return Ok(()),
                    other => return self.progress(events, id, "unsupported", other),
                };
                if matches!(part, "command" | "file_change" | "tool") {
                    let item_id = text(item, "id")?;
                    let turn = self.turns.get_mut(id).ok_or_else(invalid)?;
                    let mut value = json!({"kind":"progress","turn":id,"part":part,
                        "text":item.to_string(),"item":item_id,
                        "phase":if method == "item/started" {"start"} else {"end"}});
                    if method == "item/started" {
                        turn.items.insert(item_id.to_owned(), Instant::now());
                    } else if let Some(start) = turn.items.remove(item_id) {
                        let elapsed: u64 = start
                            .elapsed()
                            .as_millis()
                            .try_into()
                            .map_err(|_| invalid())?;
                        value["elapsed_ms"] = elapsed.into();
                    }
                    return event(events, value);
                }
                (part, item.to_string())
            }
            _ => return self.progress(events, id, "unsupported", method),
        };
        self.progress(events, id, part, content)
    }
    fn reply(&mut self, command: &HarnessCommand) -> Result<Value, EffectFailure> {
        let key = command
            .field("request")
            .and_then(ProductValue::as_str)
            .ok_or_else(invalid)?;
        let request = self.requests.get(key).ok_or_else(invalid)?;
        let result = match (command.op(), request.method.as_str()) {
            (
                "permission",
                "item/commandExecution/requestApproval" | "item/fileChange/requestApproval",
            ) => json!({"decision": if command.permission_allow() {"accept"} else {"decline"}}),
            ("permission", "item/permissions/requestApproval") => {
                json!({"permissions": if command.permission_allow() {request.params["permissions"].clone()} else {json!({})}, "scope":"turn"})
            }
            ("tool_result", "item/tool/call") => {
                let result = command
                    .field("result")
                    .and_then(ProductValue::as_object)
                    .ok_or_else(invalid)?;
                let success = result.get("ok") == Some(&ProductValue::Bool(true));
                let value = result.get("value").ok_or_else(invalid)?;
                let content = tool_result_text(value);
                json!({"contentItems":[{"type":"inputText","text":content}],"success":success})
            }
            ("answer", "item/tool/requestUserInput") => {
                let answers = command
                    .field("answers")
                    .and_then(ProductValue::as_object)
                    .ok_or_else(invalid)?;
                json!({"answers":answers.iter().map(|(k,v)| (k.to_owned(), json!({"answers":wire_value(v)}))).collect::<serde_json::Map<_,_>>()})
            }
            _ => return Err(invalid()),
        };
        let request = self.requests.remove(key).unwrap();
        Ok(json!({"id":request.id,"result":result}))
    }
}

async fn run(
    client: Client,
    mut incoming: IncomingReceiver,
    mut commands: mpsc::UnboundedReceiver<SendCommand>,
    events: &mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
    settings: &Settings,
    signals: crate::harness_adapter::accounts::Signals,
    resume: Option<String>,
    tools: ProductValue,
    result_schema: Option<ProductValue>,
) -> Result<(), EffectFailure> {
    let mut state = State {
        thread: String::new(),
        current: None,
        turns: BTreeMap::new(),
        references: BTreeMap::new(),
        requests: BTreeMap::new(),
    };
    let (early, mut buffered) = mpsc::unbounded_channel();
    handshake(
        initialize(&client),
        &client,
        &mut incoming,
        &mut state,
        &early,
    )
    .await
    .map_err(failure)?;
    written(client.write(json!({"method":"initialized"}))).await?;
    let mut params = json!({"approvalPolicy":settings.approval,"approvalsReviewer":settings.reviewer,"sandbox":settings.sandbox});
    let method = if let Some(resume) = &resume {
        params["threadId"] = resume.clone().into();
        "thread/resume"
    } else {
        params["dynamicTools"] = dynamic_tools(&tools);
        "thread/start"
    };
    let opened = handshake(
        client.request(method, params),
        &client,
        &mut incoming,
        &mut state,
        &early,
    )
    .await;
    let opened = match opened {
        Err(RpcFailure::Refused(error))
            if resume.is_some()
                && error["code"].as_i64() == Some(-32600)
                && error["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("no rollout found")) =>
        {
            event(events, json!({"kind":"resume_refused","session":resume}))?;
            let params = json!({"approvalPolicy":settings.approval,
                "approvalsReviewer":settings.reviewer,"sandbox":settings.sandbox,
                "dynamicTools":dynamic_tools(&tools)});
            handshake(
                client.request("thread/start", params),
                &client,
                &mut incoming,
                &mut state,
                &early,
            )
            .await
            .map_err(failure)?
        }
        result => result.map_err(failure)?,
    };
    let thread = text(&opened["thread"], "id")?.to_owned();
    state.thread = thread.clone();
    if let Some(method) = signals.query_method() {
        let observed = handshake(
            client.request(method, json!({})),
            &client,
            &mut incoming,
            &mut state,
            events,
        )
        .await;
        for observation in signals.query_observations(observed.ok()) {
            let _ = events.send(Ok(observation));
        }
    }
    event(events, json!({"kind":"session_opened","session":thread}))?;
    drop(early);
    while let Some(event) = buffered.recv().await {
        events
            .send(event)
            .map_err(|_| EffectFailure::TransportTerminal)?;
    }
    let result_schema = result_schema.as_ref().map(wire_value);
    let mut starts: Vec<PendingStart> = Vec::new();
    let mut starting = None;
    loop {
        tokio::select! {
            frame = incoming.recv() => {
                let frame = frame.ok_or(EffectFailure::TransportTerminal)?.map_err(failure)?;
                let Incoming::Frame(frame) = frame else {
                    let mut index = 0;
                    while index < starts.len() {
                        let result = match starts[index].response.try_recv() {
                            Ok(result) => result.map_err(failure),
                            Err(oneshot::error::TryRecvError::Empty) => { index += 1; continue; }
                            Err(oneshot::error::TryRecvError::Closed) => Err(EffectFailure::TransportTerminal),
                        };
                        let PendingStart { reference, reply, deferred, .. } = starts.swap_remove(index);
                        if starting == Some(reference) { starting = None; }
                        let result = result.and_then(|value| {
                            let id = text(&value["turn"], "id")?;
                            state.bind_turn(id, reference)?;
                            event(events, json!({"kind":"turn_started","turn":id,"ref":reference}))?;
                            Ok(id.to_owned())
                        });
                        for (command, deferred) in deferred {
                            let pending: SessionFuture<()> = match &result {
                                Ok(id) => command_response(turn_request(&client, &state.thread, id, &command), events),
                                Err(EffectFailure::HarnessRefused) => {
                                    let result = if command.op() == "interrupt" { Ok(()) } else { Err(EffectFailure::HarnessRefused) };
                                    Box::pin(async move { result })
                                }
                                Err(error) => { let error = error.clone(); Box::pin(async move { Err(error) }) },
                            };
                            let _ = deferred.send(pending);
                        }
                        if let Err(error) = &result
                            && *error != EffectFailure::HarnessRefused
                        {
                            let _ = events.send(Err(error.clone()));
                        }
                        let _ = reply.send(result.map(|_| ()));
                    }
                    continue;
                };
                if frame.get("id").is_some() { state.server_request(&client,events,frame)?; }
                else {
                    for observation in signals.observations(&frame) { let _ = events.send(Ok(observation)); }
                    let reason = signals.failure_reason(&frame);
                    state.notification(events,frame,reason)?;
                }
            }
            command = commands.recv() => {
                let Some((command, reply)) = command else { return Ok(()); };
                if command.op() == "account_refresh" {
                    let signals = signals.clone();
                    let events = events.clone();
                    let request = signals.query_method().map(|method| client.request(method, json!({})));
                    let _ = reply.send(Box::pin(async move {
                        let result = if let Some(request) = request { request.await.ok().and_then(Result::ok) } else { None };
                        for observation in signals.query_observations(result) { let _ = events.send(Ok(observation)); }
                        Ok(())
                    }));
                    continue;
                }
                let reference = command.turn_ref();
                let request = match command.op() {
                    "turn" => {
                        let mut params = json!({"threadId":state.thread,"input":[{"type":"text","text":wire_value(command.field("text").unwrap())}],"approvalPolicy":settings.approval,"approvalsReviewer":settings.reviewer,"sandboxPolicy":settings.sandbox_policy});
                        if let Some(result_schema) = &result_schema {
                            params["outputSchema"] = result_schema.clone();
                        }
                        let request = client.request("turn/start", params);
                        let (answer, result) = oneshot::channel();
                        let reference = reference.unwrap();
                        starting = Some(reference);
                        starts.push(PendingStart { reference, response: request, reply: answer, deferred: Vec::new() });
                        let _ = reply.send(Box::pin(async move {
                            result.await.map_err(|_| EffectFailure::TransportTerminal)?
                        }));
                        continue;
                    }
                    "steer" | "interrupt" => {
                        if let Some(reference) = starting {
                            let start = starts.iter_mut().find(|start| start.reference == reference)
                                .expect("the submitted start owns its response waiter");
                            start.deferred.push((command, reply));
                            continue;
                        }
                        let Some(turn) = state.current.as_ref() else {
                            let result = if command.op() == "interrupt" { Ok(()) } else { Err(invalid()) };
                            let _ = reply.send(Box::pin(async move { result }));
                            continue;
                        };
                        Some(turn_request(&client, &state.thread, turn, &command))
                    }
                    _ => None,
                };
                let pending: SessionFuture<()> = if let Some(request) = request {
                    command_response(request, events)
                } else {
                    let reason = if command.op() == "permission" && !command.permission_allow() {
                        crate::peer_bridges::decision_reason(&command).map(|reason| {
                            let key = command.field("request").and_then(ProductValue::as_str).unwrap();
                            let request = state.requests.get(key).ok_or_else(invalid)?;
                            let turn = text(&request.params, "turnId")?;
                            Ok::<_, EffectFailure>(json!({"threadId":state.thread,"expectedTurnId":turn,
                                "input":[{"type":"text","text":reason}]}))
                        }).transpose()
                    } else { Ok(None) };
                    let reason = match reason {
                        Ok(reason) => reason,
                        Err(error) => { let _ = reply.send(Box::pin(async move { Err(error) })); continue; }
                    };
                    match state.reply(&command) {
                        Ok(frame) => {
                            let write = client.write(frame);
                            let reason = reason.map(|params| client.request("turn/steer", params));
                            Box::pin(async move {
                                written(write).await?;
                                if let Some(reason) = reason { response(reason).await?; }
                                Ok(())
                            })
                        }
                        Err(error) => Box::pin(async move { Err(error) }),
                    }
                };
                let _ = reply.send(pending);
            }
        }
    }
}

async fn handshake(
    reply: Reply,
    client: &Client,
    incoming: &mut IncomingReceiver,
    state: &mut State,
    events: &mpsc::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
) -> Result<Value, RpcFailure> {
    loop {
        let frame = match incoming.recv().await {
            Some(Ok(frame)) => frame,
            _ => return reply.await.map_err(|_| RpcFailure::Terminal)?,
        };
        match frame {
            Incoming::Response => return reply.await.map_err(|_| RpcFailure::Terminal)?,
            Incoming::Frame(frame) => {
                let result = if frame.get("id").is_some() {
                    state.server_request(client, events, frame)
                } else {
                    state.notification(events, frame, None)
                };
                result.map_err(|_| RpcFailure::Terminal)?;
            }
        }
    }
}
