use super::{
    Client, Events, HarnessCommand, INVALID, ProductValue, Signals, TERMINAL, cancelled, event,
    mcp, unknown_method, unsupported, write,
};
use crate::peer_bridges::jsonrpc::{Reply, RpcFailure};
use circular_runtime::EffectFailure;
use serde_json::{Value, json};
use std::collections::BTreeMap;

struct Permission {
    id: Value,
    options: Vec<Value>,
}
struct Turn {
    id: String,
    reference: u64,
    prompt: Reply,
    text: String,
    tools: BTreeMap<String, &'static str>,
    permissions: BTreeMap<String, Permission>,
    calls: BTreeMap<String, (mcp::PendingCall, mcp::Peer)>,
    cancelling: bool,
}
pub(super) struct State {
    pub(super) events: Events,
    pub(super) signals: Signals,
    rpc: Client,
    mcp: mcp::Server,
    turn: Option<Turn>,
    next_request: u64,
}

fn action(kind: &Value) -> &'static str {
    match kind.as_str() {
        Some("execute") => "command",
        Some("edit" | "delete" | "move") => "file_change",
        _ => "tool",
    }
}
fn text<'a>(value: &'a Value, key: &str) -> Result<&'a str, EffectFailure> {
    value[key].as_str().ok_or(INVALID)
}
pub(super) fn agent_text(update: &Value) -> Result<Option<&str>, EffectFailure> {
    if update["sessionUpdate"] == "agent_message_chunk" && update["content"]["type"] == "text" {
        text(&update["content"], "text").map(Some)
    } else {
        Ok(None)
    }
}

impl State {
    pub(super) fn new(events: Events, rpc: Client, signals: Signals, tools: &ProductValue) -> Self {
        Self {
            events,
            signals,
            rpc,
            mcp: mcp::Server::new(tools),
            turn: None,
            next_request: 0,
        }
    }
    fn turn_id(&self) -> &str {
        self.turn.as_ref().map_or("", |turn| &turn.id)
    }
    fn request_key(&mut self) -> String {
        self.next_request += 1;
        json!([self.turn_id(), self.next_request]).to_string()
    }
    pub(super) async fn frame(&mut self, session: &str, frame: Value) -> Result<(), EffectFailure> {
        let method = text(&frame, "method")?;
        let params = &frame["params"];
        if let Some(id) = frame.get("id") {
            if method == "session/request_permission" {
                if self.turn.as_ref().is_some_and(|turn| !turn.cancelling)
                    && params["sessionId"] == session
                {
                    return self.permission(&frame);
                }
                write(&self.rpc, cancelled(id)).await?;
            } else {
                write(&self.rpc, unknown_method(id)).await?;
            }
        } else if method == "session/update" {
            let update = &params["update"];
            if params["sessionId"] == session && self.turn.is_some() {
                return self.update(update);
            }
            return unsupported(&self.events, "", text(update, "sessionUpdate")?);
        }
        unsupported(&self.events, self.turn_id(), method)
    }

    fn permission(&mut self, frame: &Value) -> Result<(), EffectFailure> {
        let id = &frame["id"];
        let params = &frame["params"];
        let request = self.request_key();
        let turn = self.turn.as_mut().ok_or(INVALID)?;
        let tool = &params["toolCall"];
        let summary = tool["rawInput"]["command"]
            .as_str()
            .or_else(|| tool["title"].as_str())
            .ok_or(INVALID)?;
        let options = params["options"].as_array().ok_or(INVALID)?.clone();
        event(
            &self.events,
            json!({"kind":"permission","turn":turn.id,"item":text(tool,"toolCallId")?,
            "request":request,"action":action(&tool["kind"]),"summary":summary,"detail":frame.to_string()}),
        )?;
        turn.permissions.insert(
            request,
            Permission {
                id: id.clone(),
                options,
            },
        );
        Ok(())
    }

    fn update(&mut self, update: &Value) -> Result<(), EffectFailure> {
        let turn = self.turn.as_mut().ok_or(INVALID)?;
        let kind = text(update, "sessionUpdate")?;
        let (part, content) = match kind {
            _ if let Some(delta) = agent_text(update)? => {
                turn.text.push_str(delta);
                ("message", delta.to_owned())
            }
            "agent_thought_chunk" if update["content"]["type"] == "text" => {
                ("reasoning", text(&update["content"], "text")?.to_owned())
            }
            "plan" => ("plan", update.to_string()),
            "tool_call" | "tool_call_update" => {
                let item = text(update, "toolCallId")?;
                let previous = turn.tools.get(item).copied();
                let part = update
                    .get("kind")
                    .map(action)
                    .or(previous)
                    .unwrap_or("tool");
                turn.tools.insert(item.to_owned(), part);
                let mut progress = json!({"kind":"progress","part":part,"turn":turn.id,"item":item,"text":update.to_string()});
                let ended = matches!(update["status"].as_str(), Some("completed" | "failed"));
                if previous.is_none() {
                    progress["phase"] = "start".into();
                    if ended {
                        event(&self.events, progress.clone())?;
                    }
                }
                if ended {
                    progress["phase"] = "end".into();
                }
                return event(&self.events, progress);
            }
            _ => return unsupported(&self.events, &turn.id, kind),
        };
        event(
            &self.events,
            json!({"kind":"progress","turn":turn.id,"part":part,"text":content}),
        )
    }

    pub(super) async fn mcp(
        &mut self,
        message: mcp::Message,
    ) -> Result<Option<Value>, EffectFailure> {
        let key = self.request_key();
        match self.mcp.handle(
            &message.frame,
            self.turn.as_ref().map(|turn| turn.id.as_str()),
            &key,
        )? {
            mcp::Handled::Immediate {
                reply,
                event: diagnostic,
            } => {
                if let Some(reply) = reply {
                    message.peer.write(reply).await?;
                }
                Ok(diagnostic)
            }
            mcp::Handled::ToolCall { call, event: tool } => {
                let turn = self.turn.as_mut().ok_or(INVALID)?;
                if turn.cancelling {
                    message.peer.write(call.cancelled()).await?;
                    return Ok(None);
                }
                turn.calls.insert(key, (call, message.peer));
                Ok(Some(tool))
            }
        }
    }

    pub(super) async fn command(
        &mut self,
        session: &str,
        command: &HarnessCommand,
    ) -> Result<(), EffectFailure> {
        let request = || {
            command
                .field("request")
                .and_then(ProductValue::as_str)
                .ok_or(INVALID)
        };
        match command.op() {
            "turn" if self.turn.is_none() => {
                let reference = command.turn_ref().ok_or(INVALID)?;
                let prompt_text = command
                    .field("text")
                    .and_then(ProductValue::as_str)
                    .ok_or(INVALID)?;
                let (_, _, prompt) = super::client::prompt(&self.rpc, session, prompt_text);
                let id = json!([session, reference]).to_string();
                event(
                    &self.events,
                    json!({"kind":"turn_started","turn":id,"ref":reference}),
                )?;
                self.turn = Some(Turn {
                    id,
                    reference,
                    prompt,
                    text: String::new(),
                    tools: BTreeMap::new(),
                    permissions: BTreeMap::new(),
                    calls: BTreeMap::new(),
                    cancelling: false,
                });
            }
            "interrupt" => {
                if let Some(turn) = &mut self.turn {
                    turn.cancelling = true;
                    write(
                        &self.rpc,
                        json!({"method":"session/cancel","params":{"sessionId":session}}),
                    )
                    .await?;
                    self.cancel_pending().await?;
                }
            }
            "permission" => {
                let key = request()?;
                let turn = self.turn.as_mut().ok_or(EffectFailure::HarnessRefused)?;
                let pending = turn
                    .permissions
                    .remove(key)
                    .ok_or(EffectFailure::HarnessRefused)?;
                let kind = if command.permission_allow() {
                    "allow_once"
                } else {
                    "reject_once"
                };
                let Some(selected) = pending
                    .options
                    .iter()
                    .find(|option| option["kind"] == kind)
                    .and_then(|option| option["optionId"].as_str())
                else {
                    write(&self.rpc, cancelled(&pending.id)).await?;
                    return Err(EffectFailure::HarnessRefused);
                };
                let frame = json!({"id":pending.id,"result":{"outcome":{"outcome":"selected","optionId":selected}}});
                write(&self.rpc, frame).await?;
            }
            "tool_result" => {
                let key = request()?;
                let turn = self.turn.as_mut().ok_or(EffectFailure::HarnessRefused)?;
                let (call, peer) = turn
                    .calls
                    .remove(key)
                    .ok_or(EffectFailure::HarnessRefused)?;
                peer.write(call.result(command)?).await?;
            }
            _ => return Err(EffectFailure::HarnessRefused),
        }
        Ok(())
    }

    pub(super) async fn cancel_permissions(&mut self) -> Result<(), EffectFailure> {
        if let Some(turn) = &mut self.turn {
            while let Some((_, pending)) = turn.permissions.pop_first() {
                write(&self.rpc, cancelled(&pending.id)).await?;
            }
        }
        Ok(())
    }

    async fn cancel_pending(&mut self) -> Result<(), EffectFailure> {
        self.cancel_permissions().await?;
        if let Some(turn) = &mut self.turn {
            while let Some((_, (call, peer))) = turn.calls.pop_first() {
                if let Err(failure) = peer.write(call.cancelled()).await {
                    event(
                        &self.events,
                        json!({"kind":"notification","reason":failure.kind_tag()}),
                    )?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn complete(&mut self) -> Result<(), EffectFailure> {
        self.cancel_pending().await?;
        let turn = self.turn.take().ok_or(INVALID)?;
        let mut reason = None;
        let status = match turn.prompt.await.map_err(|_| TERMINAL)? {
            Ok(reply) => match text(&reply, "stopReason")? {
                "end_turn" => "completed",
                "cancelled" => "interrupted",
                other => {
                    unsupported(&self.events, &turn.id, other)?;
                    reason = self.signals.failure_reason(&reply);
                    "failed"
                }
            },
            Err(RpcFailure::Refused(error)) => {
                reason = super::account_error(&self.events, &self.signals, error)?;
                "failed"
            }
            Err(RpcFailure::Terminal) => return Err(TERMINAL),
        };
        let mut completed = json!({"kind":"turn_completed","ref":turn.reference,"turn":turn.id,"status":status,"text":turn.text});
        if let Some(reason) = reason {
            completed["reason"] = reason.as_str().into();
        }
        event(&self.events, completed)
    }
}
