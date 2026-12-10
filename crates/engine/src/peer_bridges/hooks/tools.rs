//! MCP uses the same session-local turn that the hooks open and close.
use super::{event, mcp, pty};
use crate::harness_session::HarnessCommand;
use circular_runtime::EffectFailure;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::runtime::Handle;

#[derive(Default)]
struct Active {
    turn: Option<String>,
    calls: BTreeMap<String, (mcp::PendingCall, mcp::Peer)>,
}
#[derive(Default)]
pub(super) struct Turn {
    active: Arc<Mutex<Active>>,
    listener: Option<tokio::task::JoinHandle<()>>,
}
impl Turn {
    pub fn start(
        socket: Option<pty::hook::PrivateSocket>,
        deadline: Duration,
        tools: &circular_core::Value,
        events: &pty::Events,
    ) -> Result<Self, EffectFailure> {
        let mut turn = Self::default();
        if let Some(socket) = socket {
            let mut listener = mcp::Listener::start(socket, deadline).map_err(pty::fault)?;
            let server = mcp::Server::new(tools);
            let active = turn.active.clone();
            let events = events.clone();
            turn.listener = Some(Handle::current().spawn(async move {
                let result = async {
                    while let Some(message) = listener.messages.recv().await {
                        let message = message?;
                        let request = pty::uuid()?;
                        let reply = {
                            let mut active = active.lock().unwrap();
                            match server.handle(&message.frame, active.turn.as_deref(), &request)? {
                                mcp::Handled::Immediate { reply, event: fact } => {
                                    if let Some(fact) = fact {
                                        event(&events, fact)?;
                                    }
                                    reply
                                }
                                mcp::Handled::ToolCall { call, event: fact } => {
                                    active.calls.insert(request, (call, message.peer.clone()));
                                    event(&events, fact)?;
                                    None
                                }
                            }
                        };
                        if let Some(reply) = reply {
                            message.peer.write(reply).await?;
                        }
                    }
                    Err::<(), _>(EffectFailure::TransportTerminal)
                }
                .await;
                if let Err(error) = result {
                    let _ = events.send(Err(error));
                }
            }));
        }
        Ok(turn)
    }
    pub fn open(&self, id: &str) {
        self.active.lock().unwrap().turn = Some(id.to_owned());
    }
    pub fn id(&self) -> Option<String> {
        self.active.lock().unwrap().turn.clone()
    }
    pub fn end(&self) -> Result<Option<String>, EffectFailure> {
        let (id, calls) = {
            let mut active = self.active.lock().unwrap();
            (active.turn.take(), std::mem::take(&mut active.calls))
        };
        for (_, (call, peer)) in calls {
            Handle::current().block_on(peer.write(call.cancelled()))?;
        }
        Ok(id)
    }
    pub fn answer(&self, command: &HarnessCommand) -> Result<(), EffectFailure> {
        let key = command
            .field("request")
            .and_then(circular_core::Value::as_str)
            .ok_or_else(pty::invalid)?;
        let (call, peer) = self
            .active
            .lock()
            .unwrap()
            .calls
            .remove(key)
            .ok_or(EffectFailure::HarnessRefused)?;
        Handle::current().block_on(peer.write(call.result(command)?))
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        if let Some(listener) = self.listener.take() {
            listener.abort()
        }
    }
}
