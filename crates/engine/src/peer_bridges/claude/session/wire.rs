//! The vendor vocabulary and the per-session correspondence live together here.
use super::{Frame, invalid, part, uuid};
use crate::harness_session::{HarnessCommand, HarnessSessionEvent, Responses, json as wire_value};
use crate::peer_bridges::mcp;
use circular_core::Value as ProductValue;
use circular_runtime::EffectFailure;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::mpsc,
    time::Instant,
};
use tokio::sync::{mpsc as asynchronous, oneshot};

pub(super) enum ReadResult {
    Continue,
    ResumeRefused,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_bodies_are_released_but_signal_identities_live_for_the_session() {
        let (events, mut arrivals) = asynchronous::unbounded_channel();
        let mut state = State::new("s".into(), false, ProductValue::array([]), events);
        state.opened = true;
        for reference in 0..3 {
            let turn = format!("input-{reference}");
            state.current = Some(turn.clone());
            state.turns.insert(
                turn.clone(),
                Turn {
                    reference,
                    started: true,
                    interrupted: false,
                    last_message: "fallback body".into(),
                    failure_reason: None,
                    items: BTreeMap::new(),
                },
            );
            state.users.insert(
                turn.clone(),
                User {
                    response: None,
                    turn: turn.clone(),
                },
            );
            state
                .read(
                    json!({"type":"result","uuid":format!("result-{reference}"),
                "is_error":false}),
                    None,
                )
                .unwrap();
            let event = arrivals.try_recv().unwrap().unwrap();
            assert_eq!(event.text("text"), Some("fallback body"));
            assert_eq!(event.turn_ref(), Some(reference));
            assert!(state.turns.is_empty());
        }
        assert_eq!(state.users.len(), 3);
        assert_eq!(
            state.results,
            BTreeSet::from(["result-0".into(), "result-1".into(), "result-2".into(),])
        );
        state.turns.insert(
            "next-input".into(),
            Turn {
                reference: 3,
                started: true,
                interrupted: false,
                last_message: "still running".into(),
                failure_reason: None,
                items: BTreeMap::new(),
            },
        );
        state.current = Some("next-input".into());
        for frame in [
            json!({"type":"result","uuid":"result-0","is_error":false}),
            json!({"type":"result","uuid":"another-result-0","user_message_uuid":"input-0"}),
            json!({"type":"result","uuid":"unknown","user_message_uuid":"unknown-input"}),
            json!({"type":"result"}),
            json!({"type":"user","uuid":"unknown-echo"}),
        ] {
            let kind = frame["type"].as_str().unwrap().to_owned();
            state.read(frame, None).unwrap();
            let event = arrivals.try_recv().unwrap().unwrap();
            assert_eq!(event.kind(), "progress");
            assert_eq!(event.text("part"), Some("unsupported"));
            assert_eq!(event.text("text"), Some(kind.as_str()));
            assert_eq!(event.text("turn"), Some(""));
            assert_eq!(state.current.as_deref(), Some("next-input"));
            assert_eq!(state.turns["next-input"].last_message, "still running");
        }
        state
            .read(json!({"type":"result","uuid":"result-3"}), None)
            .unwrap();
        assert_eq!(arrivals.try_recv().unwrap().unwrap().turn_ref(), Some(3));
        assert!(state.turns.is_empty());
        state
            .read(json!({"type":"result","uuid":"no-unfinished-input"}), None)
            .unwrap();
        assert_eq!(
            arrivals.try_recv().unwrap().unwrap().text("part"),
            Some("unsupported")
        );
        state.turns.insert(
            "input-4".into(),
            Turn {
                reference: 4,
                started: true,
                interrupted: false,
                last_message: "own body".into(),
                failure_reason: None,
                items: BTreeMap::new(),
            },
        );
        state.users.insert(
            "input-4".into(),
            User {
                response: None,
                turn: "input-4".into(),
            },
        );
        state.current = Some("input-4".into());
        for id in ["no-unfinished-input", "unknown", "another-result-0"] {
            assert!(state.results.contains(id));
            state
                .read(json!({"type":"result","uuid":id}), None)
                .unwrap();
            let event = arrivals.try_recv().unwrap().unwrap();
            assert_eq!(event.text("part"), Some("unsupported"));
            assert_eq!(event.text("text"), Some("result"));
            assert_eq!(event.turn_ref(), None);
            assert_eq!(state.current.as_deref(), Some("input-4"));
            assert_eq!(state.turns["input-4"].last_message, "own body");
        }
        state
            .read(
                json!({"type":"result","uuid":"result-4","user_message_uuid":"input-4"}),
                None,
            )
            .unwrap();
        let event = arrivals.try_recv().unwrap().unwrap();
        assert_eq!(event.turn_ref(), Some(4));
        assert_eq!(event.text("text"), Some("own body"));
        assert!(state.turns.is_empty());
    }
}
struct Turn {
    reference: u64,
    started: bool,
    interrupted: bool,
    last_message: String,
    failure_reason: Option<circular_runtime::harness_session::AccountStatus>,
    items: BTreeMap<String, Item>,
}
struct User {
    response: Option<u64>,
    turn: String,
}
struct Item {
    part: &'static str,
    start: Instant,
}
struct Request {
    id: String,
    body: RequestBody,
}
enum RequestBody {
    Permission(Value),
    ToolCall(mcp::PendingCall),
}
pub(super) struct State {
    pub session: String,
    pub resuming: bool,
    pub writes: Option<mpsc::Sender<Option<Frame>>>,
    pub responses: Responses<(), EffectFailure>,
    pub events: asynchronous::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
    opened: bool,
    early: Vec<Value>,
    mcp: mcp::Server,
    current: Option<String>,
    turns: BTreeMap<String, Turn>,
    results: BTreeSet<String>,
    users: BTreeMap<String, User>,
    interrupts: BTreeMap<u64, String>,
    requests: BTreeMap<String, Request>,
}
fn text<'a>(v: &'a Value, key: &str) -> Result<&'a str, EffectFailure> {
    v.get(key).and_then(Value::as_str).ok_or_else(invalid)
}
impl State {
    pub fn new(
        session: String,
        resuming: bool,
        tools: ProductValue,
        events: asynchronous::UnboundedSender<Result<HarnessSessionEvent, EffectFailure>>,
    ) -> Self {
        Self {
            session,
            resuming,
            writes: None,
            responses: Responses::new(0),
            events,
            opened: false,
            early: Vec::new(),
            mcp: mcp::Server::new(&tools),
            current: None,
            turns: BTreeMap::new(),
            results: BTreeSet::new(),
            users: BTreeMap::new(),
            interrupts: BTreeMap::new(),
            requests: BTreeMap::new(),
        }
    }
    fn emit(&mut self, value: Value) -> Result<(), EffectFailure> {
        if !self.opened && value["kind"] != "resume_refused" {
            self.early.push(value);
            return Ok(());
        }
        self.events
            .send(Ok(crate::peer_bridges::session_event(value)?))
            .map_err(|_| EffectFailure::TransportTerminal)
    }
    fn write(&self, value: Value, written: Option<u64>) -> Result<(), EffectFailure> {
        self.writes
            .as_ref()
            .ok_or(EffectFailure::TransportTerminal)?
            .send(Some(Frame { value, written }))
            .map_err(|_| EffectFailure::TransportTerminal)
    }
    pub fn answer(&mut self, id: u64, result: Result<(), EffectFailure>) {
        if let Some(reply) = self.responses.take(id) {
            let _ = reply.send(result);
        }
    }
    pub fn initialize(&self) -> Result<(), EffectFailure> {
        self.write(
            json!({"type":"control_request","request_id":"initialize",
            "request":{"subtype":"initialize","sdkMcpServers":["circular"]}}),
            None,
        )
    }
    fn success(id: &str, response: Value) -> Value {
        json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":response}})
    }
    fn error(id: &str, reason: &str) -> Value {
        json!({"type":"control_response","response":{"subtype":"error","request_id":id,"error":reason}})
    }
    fn progress(&mut self, part: &str, content: impl Into<String>) -> Result<(), EffectFailure> {
        self.emit(json!({"kind":"progress","turn":self.current.as_deref().unwrap_or(""),"part":part,"text":content.into()}))
    }
    fn unsupported(&mut self, signal: &str) -> Result<(), EffectFailure> {
        self.emit(json!({"kind":"progress","turn":"","part":"unsupported","text":signal}))
    }
    fn started(&mut self, turn: &str) -> Result<(), EffectFailure> {
        let t = self.turns.get_mut(turn).ok_or_else(invalid)?;
        if t.started {
            return Ok(());
        }
        t.started = true;
        let reference = t.reference;
        self.emit(json!({"kind":"turn_started","turn":turn,"ref":reference}))
    }
    fn item_start(&mut self, item: &Value) -> Result<(), EffectFailure> {
        let turn = self.current.clone().ok_or_else(invalid)?;
        let id = text(item, "id")?;
        let part = part(text(item, "name")?);
        let items = &mut self.turns.get_mut(&turn).ok_or_else(invalid)?.items;
        if items.contains_key(id) {
            return Ok(());
        }
        items.insert(
            id.to_owned(),
            Item {
                part,
                start: Instant::now(),
            },
        );
        self.emit(json!({"kind":"progress","turn":turn,"part":part,"text":item.to_string(),"item":id,"phase":"start"}))
    }
    fn item_end(&mut self, item: &Value) -> Result<(), EffectFailure> {
        let turn = self.current.clone().ok_or_else(invalid)?;
        let id = text(item, "tool_use_id")?;
        let t = self.turns.get_mut(&turn).ok_or_else(invalid)?;
        let start = t.items.remove(id);
        let mut value = json!({"kind":"progress","turn":turn,"part":start.as_ref().map_or("tool", |i| i.part),
            "text":item.to_string(),"item":id,"phase":"end"});
        if let Some(start) = start {
            let elapsed: u64 = start
                .start
                .elapsed()
                .as_millis()
                .try_into()
                .map_err(|_| invalid())?;
            value["elapsed_ms"] = elapsed.into();
        }
        self.emit(value)
    }
    fn unknown_request(&mut self, id: &str, kind: &str) -> Result<(), EffectFailure> {
        self.write(Self::error(id, "unsupported"), None)?;
        self.progress("unsupported", kind)
    }
    fn control_request(&mut self, frame: Value) -> Result<(), EffectFailure> {
        let id = text(&frame, "request_id")?.to_owned();
        let key = json!([self.session, id]).to_string();
        let r = &frame["request"];
        let subtype = text(r, "subtype")?;
        match subtype {
            "can_use_tool" => {
                let tool = text(r, "tool_name")?;
                let turn = self.current.clone().ok_or_else(invalid)?;
                let item = text(r, "tool_use_id")?;
                let value = if tool == "AskUserQuestion" {
                    json!({"kind":"question","turn":turn,"request":key,"questions":r["input"]["questions"].to_string()})
                } else {
                    let action = part(tool);
                    let summary = if action == "command" {
                        r["input"]["command"].as_str().unwrap_or(tool)
                    } else {
                        r["input"]["file_path"].as_str().unwrap_or(tool)
                    };
                    json!({"kind":"permission","turn":turn,"request":key,"action":action,"summary":summary,"detail":r,"item":item})
                };
                self.requests.insert(
                    key,
                    Request {
                        id,
                        body: RequestBody::Permission(r.clone()),
                    },
                );
                self.emit(value)
            }
            "mcp_message" => {
                if r["server_name"] != "circular" {
                    return self.unknown_request(&id, subtype);
                }
                match self
                    .mcp
                    .handle(&r["message"], self.current.as_deref(), &key)?
                {
                    mcp::Handled::ToolCall { call, event } => {
                        self.requests.insert(
                            key,
                            Request {
                                id,
                                body: RequestBody::ToolCall(call),
                            },
                        );
                        self.emit(event)
                    }
                    mcp::Handled::Immediate { reply, event } => {
                        let response =
                            reply.unwrap_or_else(|| json!({"jsonrpc":"2.0","result":{}}));
                        self.write(Self::success(&id, json!({"mcp_response":response})), None)?;
                        if let Some(event) = event {
                            self.emit(event)?;
                        }
                        Ok(())
                    }
                }
            }
            _ => self.unknown_request(&id, subtype),
        }
    }
    fn missing_resume(&self, message: &str) -> bool {
        self.resuming
            && !self.opened
            && message == format!("No conversation found with session ID: {}", self.session)
    }
    fn refuse_resume(&mut self) -> Result<ReadResult, EffectFailure> {
        self.emit(json!({"kind":"resume_refused","session":self.session}))?;
        self.resuming = false;
        Ok(ReadResult::ResumeRefused)
    }
    pub fn read(
        &mut self,
        frame: Value,
        failure_reason: Option<circular_runtime::harness_session::AccountStatus>,
    ) -> Result<ReadResult, EffectFailure> {
        match text(&frame, "type")? {
            "control_response" => {
                let r = &frame["response"];
                let id = text(r, "request_id")?;
                let ok = match text(r, "subtype")? {
                    "success" => true,
                    "error" => false,
                    _ => return Err(invalid()),
                };
                if id == "initialize" {
                    if !ok {
                        if r["error"].as_str().is_some_and(|m| self.missing_resume(m)) {
                            return self.refuse_resume();
                        }
                        return Err(EffectFailure::HarnessRefused);
                    }
                    if self.opened {
                        return Err(invalid());
                    }
                    self.opened = true;
                    self.emit(json!({"kind":"session_opened","session":self.session}))?;
                    for event in std::mem::take(&mut self.early) {
                        self.emit(event)?;
                    }
                } else if let Some(id) = id
                    .strip_prefix("circular-")
                    .and_then(|id| id.parse::<u64>().ok())
                {
                    if let Some(turn) = self.interrupts.remove(&id) {
                        if ok && let Some(turn) = self.turns.get_mut(&turn) {
                            turn.interrupted = true;
                        }
                    }
                    self.answer(
                        id,
                        if ok {
                            Ok(())
                        } else {
                            Err(EffectFailure::HarnessRefused)
                        },
                    );
                }
            }
            "control_request" => self.control_request(frame)?,
            "control_cancel_request" => {
                self.requests
                    .remove(&json!([self.session, text(&frame, "request_id")?]).to_string());
                self.progress("unsupported", "control_cancel_request")?;
            }
            "system" => match text(&frame, "subtype")? {
                "init" => {
                    if text(&frame, "session_id")? != self.session {
                        return Err(invalid());
                    }
                }
                other => self.unsupported(other)?,
            },
            "user" => {
                let echo = frame["uuid"].as_str().and_then(|user| {
                    self.users
                        .get_mut(user)
                        .map(|user| (user.response.take(), user.turn.clone()))
                });
                let results = frame["message"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|item| item["type"] == "tool_result")
                    .cloned()
                    .collect::<Vec<_>>();
                match echo {
                    Some((id, turn)) => {
                        if let Some(id) = id {
                            self.answer(id, Ok(()));
                        }
                        if self.turns.contains_key(&turn) {
                            self.started(&turn)?;
                        }
                    }
                    None if results.is_empty() => {
                        return self.unsupported("user").map(|()| ReadResult::Continue);
                    }
                    None => {}
                }
                for item in &results {
                    self.item_end(item)?;
                }
            }
            "stream_event" => {
                let turn = self.current.clone().ok_or_else(invalid)?;
                self.started(&turn)?;
                let e = &frame["event"];
                match text(e, "type")? {
                    "content_block_start" => match text(&e["content_block"], "type")? {
                        "tool_use" => self.item_start(&e["content_block"])?,
                        "text" | "thinking" => {}
                        other => self.progress("unsupported", other)?,
                    },
                    "content_block_delta" => {
                        let delta = &e["delta"];
                        match text(delta, "type")? {
                            "text_delta" => {
                                let content = text(delta, "text")?;
                                self.turns
                                    .get_mut(&turn)
                                    .unwrap()
                                    .last_message
                                    .push_str(content);
                                self.progress("message", content)?;
                            }
                            "thinking_delta" => {
                                self.progress("reasoning", text(delta, "thinking")?)?
                            }
                            "input_json_delta" => {
                                self.progress("tool", text(delta, "partial_json")?)?
                            }
                            "signature_delta" => {}
                            other => self.progress("unsupported", other)?,
                        }
                    }
                    "message_start" => self.turns.get_mut(&turn).unwrap().last_message.clear(),
                    "content_block_stop" | "message_stop" | "ping" => {}
                    other => self.progress("unsupported", other)?,
                }
            }
            "assistant" => {
                let turn = self.current.clone().ok_or_else(invalid)?;
                self.started(&turn)?;
                if failure_reason.is_some() {
                    self.turns.get_mut(&turn).unwrap().failure_reason = failure_reason;
                }
                let content = frame["message"]["content"].as_array().ok_or_else(invalid)?;
                let mut final_text = String::new();
                for item in content {
                    match text(item, "type")? {
                        "tool_use" => self.item_start(item)?,
                        "text" => {
                            let text = text(item, "text")?;
                            final_text.push_str(text);
                            self.progress("message", text)?;
                        }
                        "thinking" => self.progress("reasoning", text(item, "thinking")?)?,
                        other => self.progress("unsupported", other)?,
                    }
                }
                if !final_text.is_empty() {
                    self.turns.get_mut(&turn).unwrap().last_message = final_text;
                }
            }
            "tool_progress" => self.progress("tool", frame.to_string())?,
            "result" => {
                let id = frame["uuid"].as_str();
                if let Some(id) = id
                    && !self.results.insert(id.to_owned())
                {
                    return self.unsupported("result").map(|()| ReadResult::Continue);
                }
                if !self.opened {
                    if frame["errors"].as_array().is_some_and(|errors| {
                        errors
                            .iter()
                            .any(|e| e.as_str().is_some_and(|m| self.missing_resume(m)))
                    }) {
                        return self.refuse_resume();
                    }
                    return Err(EffectFailure::HarnessRefused);
                }
                if id.is_none() {
                    return self.unsupported("result").map(|()| ReadResult::Continue);
                }
                let user = frame["user_message_uuid"].as_str();
                let turn = match user {
                    Some(id) => self.users.get(id).map(|user| user.turn.clone()),
                    None => self
                        .turns
                        .iter()
                        .min_by_key(|(_, t)| t.reference)
                        .map(|(id, _)| id.clone()),
                };
                let Some(turn) = turn.filter(|turn| self.turns.contains_key(turn)) else {
                    return self.unsupported("result").map(|()| ReadResult::Continue);
                };
                self.started(&turn)?;
                let t = self.turns.get_mut(&turn).ok_or_else(invalid)?;
                let status = if t.interrupted {
                    "interrupted"
                } else if frame["is_error"] == true {
                    "failed"
                } else {
                    "completed"
                };
                let content = frame["result"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| {
                        frame["errors"].as_array().map(|errors| {
                            errors
                                .iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join("\n")
                        })
                    })
                    .unwrap_or_else(|| std::mem::take(&mut t.last_message));
                let reference = t.reference;
                let failure_reason = failure_reason.or(t.failure_reason);
                self.turns.remove(&turn);
                if self.current.as_deref() == Some(&turn) {
                    self.current = None;
                }
                let mut completed = json!({"kind":"turn_completed","turn":turn,"ref":reference,"status":status,"text":content});
                if status == "failed"
                    && let Some(reason) = failure_reason
                {
                    completed["reason"] = reason.as_str().into();
                }
                self.emit(completed)?;
            }
            other => self.unsupported(other)?,
        }
        Ok(ReadResult::Continue)
    }
    pub fn command(
        &mut self,
        command: HarnessCommand,
    ) -> Result<oneshot::Receiver<Result<(), EffectFailure>>, EffectFailure> {
        let (id, answer) = self.responses.register();
        let Some(id) = id else {
            return Ok(answer);
        };
        if command.op() == "interrupt" && self.current.is_none() {
            self.answer(id, Ok(()));
            return Ok(answer);
        }
        let frame = self.command_frame(&command, id);
        match frame.and_then(|(frame, written)| self.write(frame, written)) {
            Ok(()) => {}
            Err(error) => self.answer(id, Err(error)),
        }
        Ok(answer)
    }
    fn command_frame(
        &mut self,
        command: &HarnessCommand,
        id: u64,
    ) -> Result<(Value, Option<u64>), EffectFailure> {
        if !self.opened {
            return Err(EffectFailure::TransportTerminal);
        }
        match command.op() {
            "turn" | "steer" => {
                let input = uuid()?;
                let turn = if command.op() == "turn" {
                    self.turns.insert(
                        input.clone(),
                        Turn {
                            reference: command.turn_ref().unwrap(),
                            started: false,
                            interrupted: false,
                            last_message: String::new(),
                            failure_reason: None,
                            items: BTreeMap::new(),
                        },
                    );
                    self.current = Some(input.clone());
                    input.clone()
                } else {
                    self.current.clone().ok_or_else(invalid)?
                };
                self.users.insert(
                    input.clone(),
                    User {
                        response: Some(id),
                        turn,
                    },
                );
                Ok((
                    json!({"type":"user","uuid":input,"session_id":self.session,"parent_tool_use_id":null,
                    "message":{"role":"user","content":wire_value(command.field("text").unwrap())}}),
                    None,
                ))
            }
            "interrupt" => {
                let turn = self.current.clone().ok_or_else(invalid)?;
                self.interrupts.insert(id, turn);
                Ok((
                    json!({"type":"control_request","request_id":format!("circular-{id}"),
                    "request":{"subtype":"interrupt"}}),
                    None,
                ))
            }
            "permission" | "answer" | "tool_result" => {
                let key = command
                    .field("request")
                    .and_then(ProductValue::as_str)
                    .ok_or_else(invalid)?;
                let request = self.requests.get(key).ok_or_else(invalid)?;
                let response = match (command.op(), &request.body) {
                    ("permission", RequestBody::Permission(value)) => {
                        if command.permission_allow() {
                            let mut input = value["input"].clone();
                            if value["tool_name"] == "Bash" {
                                if let Some(budget) = command.field("budget_ms") {
                                    input["timeout"] = wire_value(budget);
                                }
                            }
                            json!({"behavior":"allow","updatedInput":input,"toolUseID":value["tool_use_id"]})
                        } else {
                            json!({"behavior":"deny","message":crate::peer_bridges::denial_text(command),
                                "toolUseID":value["tool_use_id"]})
                        }
                    }
                    ("answer", RequestBody::Permission(value))
                        if value["tool_name"] == "AskUserQuestion" =>
                    {
                        let mut input = value["input"].clone();
                        input["answers"] = wire_value(command.field("answers").unwrap());
                        json!({"behavior":"allow","updatedInput":input,"toolUseID":value["tool_use_id"]})
                    }
                    ("tool_result", RequestBody::ToolCall(call)) => {
                        json!({"mcp_response":call.result(command)?})
                    }
                    _ => return Err(invalid()),
                };
                let request = self.requests.remove(key).unwrap();
                Ok((Self::success(&request.id, response), Some(id)))
            }
            _ => Err(invalid()),
        }
    }
}
