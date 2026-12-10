//! One stdio JSON-RPC connection for both endpoint and harness sessions.
use crate::harness_session::Responses;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::task::Waker;
use tokio::sync::{mpsc as asynchronous, oneshot};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum RpcFailure {
    Refused(Value),
    Terminal,
}
pub(super) type Reply = oneshot::Receiver<Result<Value, RpcFailure>>;
pub(super) enum Incoming {
    Frame(Value),
    /// Position of a response in the read stream. Its value belongs to the id waiter.
    Response,
}
pub(super) enum ReadEvent {
    Frame(Value),
    Response(u64),
}
impl From<ReadEvent> for Incoming {
    fn from(event: ReadEvent) -> Self {
        match event {
            ReadEvent::Frame(frame) => Self::Frame(frame),
            ReadEvent::Response(_) => Self::Response,
        }
    }
}
pub(super) type IncomingReceiver<T = Incoming> =
    asynchronous::UnboundedReceiver<Result<T, RpcFailure>>;
pub(super) type Written = oneshot::Receiver<Result<(), RpcFailure>>;
#[derive(Clone, Copy)]
pub(super) struct Dialect {
    pub(super) jsonrpc_2_0: bool,
    pub(super) thread_prefix: &'static str,
}

struct WriteFrame {
    frame: Value,
    written: Option<oneshot::Sender<Result<(), RpcFailure>>>,
}
#[derive(Clone)]
pub(super) struct Client {
    writes: mpsc::Sender<Option<WriteFrame>>,
    responses: Arc<Mutex<Responses<Value, RpcFailure>>>,
}
impl Client {
    /// Enqueue now, so polling order of the returned receivers cannot reorder sends.
    pub(super) fn request(&self, method: &str, params: Value) -> Reply {
        self.start_request(method, params, None).1
    }
    pub(super) fn start_request(
        &self,
        method: &str,
        params: Value,
        written: Option<oneshot::Sender<Result<(), RpcFailure>>>,
    ) -> (Option<u64>, Reply) {
        let mut responses = self.responses.lock().unwrap();
        let (id, answer) = responses.register();
        let Some(id) = id else { return (None, answer) };
        if self
            .writes
            .send(Some(WriteFrame {
                frame: json!({"id":id,"method":method,"params":params}),
                written,
            }))
            .is_err()
        {
            responses.end(RpcFailure::Terminal);
            return (None, answer);
        }
        (Some(id), answer)
    }
    pub(super) fn write(&self, frame: Value) -> oneshot::Receiver<Result<(), RpcFailure>> {
        let (written, answer) = oneshot::channel();
        let mut responses = self.responses.lock().unwrap();
        if responses.ended() {
            let _ = written.send(Err(RpcFailure::Terminal));
            return answer;
        }
        if self
            .writes
            .send(Some(WriteFrame {
                frame,
                written: Some(written),
            }))
            .is_err()
        {
            responses.end(RpcFailure::Terminal);
        }
        answer
    }
}

/// Only demultiplexes responses by id. Server requests and notifications go to the owner.
/// Neither this connection nor its reader decides how a server request is answered.
pub(super) struct Connection {
    pub(super) client: Client,
    child: Option<Child>,
    reader: Option<std::thread::JoinHandle<()>>,
    writer: Option<std::thread::JoinHandle<()>>,
    waker: Arc<Mutex<Option<Waker>>>,
}
impl Connection {
    /// The session and the endpoint both open their child here; its stderr goes to
    /// `output`, never to the daemon's stderr. The collector ends at EOF and is not joined.
    pub(super) fn spawn<T: From<ReadEvent> + Send + 'static>(
        dialect: Dialect,
        command: Command,
        output: &crate::diagnostics::StderrCollector,
    ) -> Result<(Self, IncomingReceiver<T>), RpcFailure> {
        Self::spawn_gated(dialect, command, output, None)
            .map_err(|err| err.unwrap_or(RpcFailure::Terminal))
    }

    pub(super) fn spawn_gated<T: From<ReadEvent> + Send + 'static>(
        dialect: Dialect,
        mut command: Command,
        output: &crate::diagnostics::StderrCollector,
        cancel_gate: Option<&crate::harness_session::SessionCancelGate>,
    ) -> Result<(Self, IncomingReceiver<T>), Option<RpcFailure>> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut spawn_child = || command.spawn().map_err(|_| Some(RpcFailure::Terminal));
        let mut child = match cancel_gate {
            Some(gate) => gate.spawn_unless_cancelled(|| None, spawn_child)?,
            None => spawn_child()?,
        };
        if output
            .collect(child.stderr.take().expect("piped stderr"))
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Some(RpcFailure::Terminal));
        }
        let reader = BufReader::new(child.stdout.take().expect("piped stdout"));
        let writer = child.stdin.take().expect("piped stdin");
        Self::new(dialect, reader, writer, Some(child)).map_err(Some)
    }
    pub(super) fn new<T: From<ReadEvent> + Send + 'static>(
        dialect: Dialect,
        mut reader: impl BufRead + Send + 'static,
        mut writer: impl Write + Send + 'static,
        child: Option<Child>,
    ) -> Result<(Self, IncomingReceiver<T>), RpcFailure> {
        let (events, incoming) = asynchronous::unbounded_channel();
        let (writes, frames) = mpsc::channel::<Option<WriteFrame>>();
        let responses = Arc::new(Mutex::new(Responses::new(1)));
        let waker: Arc<Mutex<Option<Waker>>> = Arc::default();
        let wake = waker.clone();
        let mut connection = Self {
            client: Client {
                writes,
                responses: responses.clone(),
            },
            child,
            reader: None,
            writer: None,
            waker,
        };
        let failures = events.clone();
        let pending = responses.clone();
        let write_wake = wake.clone();
        connection.writer = Some(
            std::thread::Builder::new()
                .name(format!("{}-write", dialect.thread_prefix))
                .spawn(move || {
                    for frame in frames {
                        let Some(mut frame) = frame else { break };
                        if dialect.jsonrpc_2_0 {
                            frame.frame["jsonrpc"] = "2.0".into();
                        }
                        let result = (|| {
                            serde_json::to_writer(&mut writer, &frame.frame)
                                .map_err(|_| RpcFailure::Terminal)?;
                            writer
                                .write_all(b"\n")
                                .and_then(|()| writer.flush())
                                .map_err(|_| RpcFailure::Terminal)
                        })();
                        if let Some(written) = frame.written {
                            let _ = written.send(result.clone());
                        }
                        if result.is_err() {
                            pending.lock().unwrap().end(RpcFailure::Terminal);
                            let _ = failures.send(Err(RpcFailure::Terminal));
                            if let Some(waker) = write_wake.lock().unwrap().clone() {
                                waker.wake();
                            }
                            break;
                        }
                    }
                })
                .map_err(|_| RpcFailure::Terminal)?,
        );
        connection.reader = Some(
            std::thread::Builder::new()
                .name(format!("{}-read", dialect.thread_prefix))
                .spawn(move || {
                    loop {
                        let mut line = String::new();
                        let frame = match reader.read_line(&mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => match serde_json::from_str::<Value>(&line) {
                                Ok(v) => v,
                                Err(_) => break,
                            },
                        };
                        if frame.get("method").is_some() {
                            if events.send(Ok(ReadEvent::Frame(frame).into())).is_err() {
                                break;
                            }
                        } else {
                            let Some(id) = frame["id"].as_u64() else {
                                break;
                            };
                            let Some(reply) = responses.lock().unwrap().take(id) else {
                                break;
                            };
                            let result = if frame.get("error").is_some() {
                                Err(RpcFailure::Refused(frame["error"].clone()))
                            } else if let Some(result) = frame.get("result") {
                                Ok(result.clone())
                            } else {
                                let _ = reply.send(Err(RpcFailure::Terminal));
                                break;
                            };
                            let _ = reply.send(result);
                            if events.send(Ok(ReadEvent::Response(id).into())).is_err() {
                                break;
                            }
                        }
                        if let Some(waker) = wake.lock().unwrap().clone() {
                            waker.wake();
                        }
                    }
                    responses.lock().unwrap().end(RpcFailure::Terminal);
                    let _ = events.send(Err(RpcFailure::Terminal));
                    if let Some(waker) = wake.lock().unwrap().clone() {
                        waker.wake();
                    }
                })
                .map_err(|_| RpcFailure::Terminal)?,
        );
        Ok((connection, incoming))
    }
    pub(super) fn set_waker(&self, waker: Option<Waker>) {
        *self.waker.lock().unwrap() = waker;
    }
    pub(super) fn close(&mut self) -> Result<(), RpcFailure> {
        let mut result = Ok(());
        if let Some(mut child) = self.child.take() {
            if child.try_wait().ok().flatten().is_none() {
                result = child.kill().map_err(|_| RpcFailure::Terminal);
            }
            if child.wait().is_err() {
                result = Err(RpcFailure::Terminal);
            }
        }
        self.client
            .responses
            .lock()
            .unwrap()
            .end(RpcFailure::Terminal);
        let _ = self.client.writes.send(None);
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        result
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.close();
    }
}
