//! MCP requests served from one session's declared tools and current turn.
use crate::harness_session::{HarnessCommand, json as wire_value, tool_result_text};
use circular_core::Value as ProductValue;
use circular_runtime::{EffectFailure, InterpreterFault};
use serde_json::{Value, json};

const INVALID: EffectFailure = EffectFailure::InterpreterFault(InterpreterFault::InvalidInput);

pub(super) struct Server {
    tools: Value,
}

pub(super) enum Handled {
    Immediate {
        reply: Option<Value>,
        event: Option<Value>,
    },
    ToolCall {
        call: PendingCall,
        event: Value,
    },
}

/// Held under the actor request key until its owner answers or cancels the call.
pub(super) struct PendingCall {
    id: Value,
}

impl PendingCall {
    pub(super) fn cancelled(&self) -> Value {
        json!({"jsonrpc":"2.0","id":self.id,"result":{"isError":true,"content":[{"type":"text","text":"interrupted"}]}})
    }
    pub(super) fn result(&self, command: &HarnessCommand) -> Result<Value, EffectFailure> {
        let result = command
            .field("result")
            .and_then(ProductValue::as_object)
            .ok_or(INVALID)?;
        let content = tool_result_text(result.get("value").ok_or(INVALID)?);
        Ok(json!({"jsonrpc":"2.0","id":self.id,
            "result":{"content":[{"type":"text","text":content}],"isError":result.get("ok") != Some(&ProductValue::Bool(true))}}))
    }
}

impl Server {
    pub(super) fn new(tools: &ProductValue) -> Self {
        Self {
            tools: tools_list(tools),
        }
    }

    pub(super) fn handle(
        &self,
        message: &Value,
        turn: Option<&str>,
        request: &str,
    ) -> Result<Handled, EffectFailure> {
        let method = message["method"].as_str().ok_or(INVALID)?;
        let id = message.get("id");
        let params = &message["params"];
        let result = match method {
            "initialize" => {
                json!({"protocolVersion":params["protocolVersion"].as_str().ok_or(INVALID)?,
                "capabilities":{"tools":{}},"serverInfo":{"name":"circular","version":env!("CARGO_PKG_VERSION")}})
            }
            "notifications/initialized" | "ping" => json!({}),
            "tools/list" => self.tools.clone(),
            "tools/call" => {
                let turn = turn.ok_or(INVALID)?;
                let tool = params["name"].as_str().ok_or(INVALID)?;
                let id = id.ok_or(INVALID)?.clone();
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}))
                    .to_string();
                return Ok(Handled::ToolCall {
                    call: PendingCall { id },
                    event: json!({"kind":"tool_call","turn":turn,"request":request,"tool":tool,"arguments":arguments}),
                });
            }
            _ => {
                return Ok(Handled::Immediate {
                    reply: Some(
                        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
                    ),
                    event: Some(
                        json!({"kind":"progress","turn":turn.unwrap_or(""),"part":"unsupported","text":method}),
                    ),
                });
            }
        };
        Ok(Handled::Immediate {
            reply: id.map(|id| json!({"jsonrpc":"2.0","id":id,"result":result})),
            event: None,
        })
    }
}

fn tools_list(tools: &ProductValue) -> Value {
    json!({"tools":tools.as_array().into_iter().flatten().filter_map(|tool| {
        let tool = tool.as_object()?;
        Some(json!({"name":tool.get("name")?.as_str()?,
            "description":tool.get("description").and_then(ProductValue::as_str).unwrap_or(""),
            "inputSchema":tool.get("input_schema").map(wire_value).unwrap_or_else(|| json!({"type":"object","properties":{}}))}))
    }).collect::<Vec<_>>()})
}

use super::pty::hook::PrivateSocket;
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::AsFd, unix::net::UnixStream},
    sync::Arc,
};
use tokio::sync::mpsc;

/// The stdio child's only job is to carry bytes. EOF on stdin also ends a blocked socket read.
pub(crate) fn relay(path: &std::ffi::OsStr) -> io::Result<()> {
    let mut socket = UnixStream::connect(path)?;
    let mut input = socket.try_clone()?;
    let (done, input_result) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("mcp-stdin".into())
        .spawn(move || {
            let result = io::copy(&mut io::stdin().lock(), &mut input).map(drop);
            let _ = done.send(result);
            let _ = input.shutdown(Shutdown::Both);
        })?;
    io::copy(&mut socket, &mut io::stdout().lock())?;
    input_result.try_recv().unwrap_or(Ok(()))
}

pub(super) struct Message {
    pub(super) frame: Value,
    pub(super) peer: Peer,
}

#[derive(Clone)]
pub(super) struct Peer(Arc<UnixStream>);
impl Peer {
    pub(super) async fn write(&self, frame: Value) -> Result<(), EffectFailure> {
        let peer = self.clone();
        tokio::task::spawn_blocking(move || {
            let mut bytes = serde_json::to_vec(&frame).map_err(|_| INVALID)?;
            bytes.push(b'\n');
            (&*peer.0)
                .write_all(&bytes)
                .map_err(|_| EffectFailure::TransportTerminal)
        })
        .await
        .map_err(|_| EffectFailure::TransportTerminal)?
    }
}

pub(super) struct Listener {
    stop: Arc<crate::wake::Wake>,
    worker: Option<std::thread::JoinHandle<()>>,
    pub(super) messages: tokio::sync::mpsc::UnboundedReceiver<Result<Message, EffectFailure>>,
}

impl Listener {
    pub(super) fn start(socket: PrivateSocket, deadline: std::time::Duration) -> io::Result<Self> {
        let (sender, messages) = mpsc::unbounded_channel();
        let stop = Arc::new(crate::wake::Wake::new()?);
        let shutdown = stop.clone();
        let worker = std::thread::Builder::new()
            .name("mcp-listener".into())
            .spawn(move || {
                if let Err(error) = receive(socket, &shutdown, deadline, &sender) {
                    let _ = sender.send(Err(EffectFailure::InterpreterFault(error.kind().into())));
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
            messages,
        })
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.notify();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn receive(
    socket: PrivateSocket,
    stop: &crate::wake::Wake,
    deadline: std::time::Duration,
    sender: &mpsc::UnboundedSender<Result<Message, EffectFailure>>,
) -> io::Result<()> {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    struct Reader {
        peer: Peer,
        partial: Vec<u8>,
    }
    let mut readers: Vec<Reader> = Vec::new();
    let mut bytes = [0; 8192];
    loop {
        let input = |fd| PollFd::new(fd, PollFlags::POLLIN);
        let mut fds = vec![input(stop.as_fd()), input(socket.listener.as_fd())];
        fds.extend(readers.iter().map(|reader| input(reader.peer.0.as_fd())));
        match poll(&mut fds[..], PollTimeout::NONE) {
            Err(nix::errno::Errno::EINTR) => continue,
            result => {
                result?;
            }
        }
        if fds[0].any() == Some(true) {
            return Ok(());
        }
        let accept = fds[1].any() == Some(true);
        let ready: Vec<_> = (0..readers.len())
            .filter(|i| fds[2 + i].any() == Some(true))
            .collect();
        for index in ready.into_iter().rev() {
            let reader = &mut readers[index];
            let length = (&*reader.peer.0).read(&mut bytes)?;
            if length == 0 {
                if !reader.partial.is_empty() {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                readers.swap_remove(index);
                continue;
            }
            for chunk in bytes[..length].split_inclusive(|b| *b == b'\n') {
                reader.partial.extend_from_slice(chunk);
                if chunk.last() == Some(&b'\n') {
                    let frame = serde_json::from_slice(&reader.partial)?;
                    reader.partial.clear();
                    if sender
                        .send(Ok(Message {
                            frame,
                            peer: reader.peer.clone(),
                        }))
                        .is_err()
                    {
                        return Ok(());
                    }
                }
            }
        }
        if accept {
            let (stream, _) = socket.listener.accept()?;
            stream.set_nonblocking(false)?;
            stream.set_write_timeout(Some(deadline))?;
            readers.push(Reader {
                peer: Peer(Arc::new(stream)),
                partial: Vec::new(),
            });
        }
    }
}
