//! App-server handshake and endpoint request policy.
use super::super::jsonrpc::{
    Client, Connection, Dialect, Incoming, IncomingReceiver, Reply, RpcFailure,
};
use circular_runtime::PeerFailure;
use serde_json::{Value, json};
use std::{future::Future, sync::Arc, task::Waker};
#[cfg(test)]
use std::{
    io::{BufRead, Write},
    process::Child,
};
use tokio::sync::mpsc as asynchronous;

pub(super) const DIALECT: Dialect = Dialect {
    jsonrpc_2_0: false,
    thread_prefix: "codex",
};

pub(super) fn initialize(client: &Client) -> Reply {
    client.request(
        "initialize",
        json!({
            "clientInfo":{"name":"circular","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }),
    )
}
fn peer<T>(result: Result<T, RpcFailure>) -> Result<T, PeerFailure> {
    result.map_err(|_| PeerFailure::AdapterUnavailable)
}

pub(super) trait Transport: Send {
    fn open(&mut self) -> Result<(), PeerFailure>;
    fn set_waker(&mut self, waker: Waker);
    fn request(&mut self, method: &str, params: Value) -> Result<Value, PeerFailure>;
    fn notifications(&mut self) -> Result<Vec<Value>, PeerFailure>;
    fn close(&mut self);
}
pub(super) struct Proxy {
    binding: crate::harness_session::SessionBinding,
    actor: circular_plan::ActorId,
    args: Vec<String>,
    output: crate::diagnostics::StderrCollector,
    connection: Option<EndpointConnection>,
    waker: Option<Waker>,
}
impl Proxy {
    pub(super) fn new(
        binding: crate::harness_session::SessionBinding,
        actor: circular_plan::ActorId,
        args: Vec<String>,
        output: crate::diagnostics::StderrCollector,
    ) -> Self {
        Self {
            binding,
            actor,
            args,
            output,
            connection: None,
            waker: None,
        }
    }
    fn connect(&mut self) -> Result<&mut EndpointConnection, PeerFailure> {
        if self.connection.is_none() {
            let (mut command, _, window) = crate::harness_session::prepare_command(
                &self.binding,
                &self.actor,
                None,
                |_, _| Ok(Vec::new()),
                |_| Ok(None),
            )
            .map_err(|_| PeerFailure::AdapterUnavailable)?;
            command.args(&self.args);
            let (connection, incoming) = peer(Connection::spawn(DIALECT, command, &self.output))?;
            let mut endpoint =
                EndpointConnection::attach(connection, incoming, self.waker.clone(), Some(window));
            let reply = initialize(&endpoint.connection.client);
            endpoint.wait(reply)?;
            peer(
                blocking(
                    endpoint
                        .connection
                        .client
                        .write(json!({"method":"initialized"})),
                )
                .unwrap_or(Err(RpcFailure::Terminal)),
            )?;
            self.connection = Some(endpoint);
        }
        Ok(self.connection.as_mut().unwrap())
    }
}
impl Transport for Proxy {
    fn open(&mut self) -> Result<(), PeerFailure> {
        self.connect().map(|_| ())
    }
    fn set_waker(&mut self, waker: Waker) {
        if let Some(c) = &self.connection {
            c.connection.set_waker(Some(waker.clone()));
        }
        self.waker = Some(waker);
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value, PeerFailure> {
        self.connect()?.request(method, params)
    }
    fn notifications(&mut self) -> Result<Vec<Value>, PeerFailure> {
        self.connection
            .as_mut()
            .map_or(Ok(Vec::new()), EndpointConnection::notifications)
    }
    fn close(&mut self) {
        self.connection = None;
    }
}

struct EndpointConnection {
    connection: Connection,
    incoming: IncomingReceiver,
    pending: Vec<Value>,
    _window: Option<crate::harness_boundary::EgressWindow>,
}
fn blocking<F: Future>(future: F) -> F::Output {
    struct WakeThread(std::thread::Thread);
    impl std::task::Wake for WakeThread {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(WakeThread(std::thread::current())));
    let mut cx = std::task::Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        if let std::task::Poll::Ready(result) = future.as_mut().poll(&mut cx) {
            return result;
        }
        std::thread::park();
    }
}
impl EndpointConnection {
    #[cfg(test)]
    fn new(
        reader: impl BufRead + Send + 'static,
        writer: impl Write + Send + 'static,
        child: Option<Child>,
        waker: Option<Waker>,
    ) -> Result<Self, PeerFailure> {
        let (connection, incoming) = peer(Connection::new(DIALECT, reader, writer, child))?;
        Ok(Self::attach(connection, incoming, waker, None))
    }
    fn attach(
        connection: Connection,
        incoming: IncomingReceiver,
        waker: Option<Waker>,
        window: Option<crate::harness_boundary::EgressWindow>,
    ) -> Self {
        connection.set_waker(waker);
        Self {
            connection,
            incoming,
            pending: Vec::new(),
            _window: window,
        }
    }
    fn accept(&mut self, frame: Value) -> Result<(), PeerFailure> {
        if let Some(id) = frame.get("id") {
            peer(
                blocking(
                    self.connection.client.write(
                        json!({"id":id,"error":{"code":-32601,"message":"Method not found"}}),
                    ),
                )
                .unwrap_or(Err(RpcFailure::Terminal)),
            )?;
        } else {
            self.pending.push(frame);
        }
        Ok(())
    }
    fn wait(&mut self, reply: Reply) -> Result<Value, PeerFailure> {
        loop {
            match peer(blocking(self.incoming.recv()).unwrap_or(Err(RpcFailure::Terminal)))? {
                Incoming::Frame(frame) => self.accept(frame)?,
                Incoming::Response => {
                    return peer(blocking(reply).unwrap_or(Err(RpcFailure::Terminal)));
                }
            }
        }
    }
    fn request(&mut self, method: &str, params: Value) -> Result<Value, PeerFailure> {
        self.wait(self.connection.client.request(method, params))
    }
    fn notifications(&mut self) -> Result<Vec<Value>, PeerFailure> {
        loop {
            match self.incoming.try_recv() {
                Ok(Ok(Incoming::Frame(frame))) => self.accept(frame)?,
                Ok(Ok(Incoming::Response)) | Ok(Err(_)) => {
                    return Err(PeerFailure::AdapterUnavailable);
                }
                Err(asynchronous::error::TryRecvError::Empty) => {
                    return Ok(std::mem::take(&mut self.pending));
                }
                Err(asynchronous::error::TryRecvError::Disconnected) => {
                    return Err(PeerFailure::AdapterUnavailable);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{self, BufReader, Read},
        sync::mpsc,
    };

    struct Input {
        chunks: mpsc::Receiver<Vec<u8>>,
        bytes: std::io::Cursor<Vec<u8>>,
    }
    impl Read for Input {
        fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
            loop {
                let n = self.bytes.read(output)?;
                if n != 0 {
                    return Ok(n);
                }
                match self.chunks.recv() {
                    Ok(bytes) => self.bytes = std::io::Cursor::new(bytes),
                    Err(_) => return Ok(0),
                }
            }
        }
    }
    struct Output(mpsc::Sender<Vec<u8>>);
    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .send(bytes.to_vec())
                .map_err(|_| io::ErrorKind::BrokenPipe)?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn pipe() -> (Output, BufReader<Input>) {
        let (send, chunks) = mpsc::channel();
        (
            Output(send),
            BufReader::new(Input {
                chunks,
                bytes: std::io::Cursor::new(Vec::new()),
            }),
        )
    }
    fn read(reader: &mut impl BufRead) -> Value {
        let mut line = String::new();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0);
        serde_json::from_str(&line).unwrap()
    }
    fn write(writer: &mut impl Write, frame: Value) {
        serde_json::to_writer(&mut *writer, &frame).unwrap();
        writer.write_all(b"\n").unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn app_server_uses_the_bound_program() {
        use std::os::unix::fs::PermissionsExt;
        let directory = circular_testkit::temp::StateDir::new("bound-app-server");
        let state = directory.path().join("state");
        std::fs::create_dir(&state).unwrap();
        let program = directory.path().join("selected-harness");
        std::fs::write(
            &program,
            r#"#!/bin/sh
[ "$1" = app-server ] || exit 42
[ -d "$CODEX_HOME" ] || exit 43
printf '%s' "$CODEX_HOME" > "$CODEX_HOME/observed-home"
read -r request
printf '%s\n' '{"id":1,"result":{}}'
while read -r request; do :; done
"#,
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let declaration = crate::harness_adapter::declaration("codex").unwrap();
        let settings = declaration
            .clause::<String>(|_| Ok(Some("circular".into())))
            .unwrap()
            .resolve(directory.path(), &state)
            .unwrap();
        let binding = crate::harness_session::SessionBinding::new(
            declaration.session.as_ref().unwrap(),
            program,
            state.clone(),
            state.clone(),
            directory.path().to_path_buf(),
            settings,
            std::time::Duration::from_secs(10),
        )
        .unwrap();
        let args = super::super::session::declared_args(
            &binding
                .declaration
                .transport(circular_actors::agent_actor::AgentTransport::Pipe)
                .unwrap()
                .settings,
        )
        .unwrap();
        let actor = circular_plan::NamedActorId::new(
            circular_plan::ScopeId::root(),
            circular_plan::Name::from_normalized("endpoint"),
        );
        let mut proxy = Proxy::new(
            binding,
            actor.as_actor_id(),
            args,
            crate::diagnostics::StderrCollector::new(Default::default(), "test app-server"),
        );
        proxy
            .open()
            .expect("the configured program answers initialize");
        proxy.close();
        assert_eq!(
            std::fs::read_to_string(state.join("harnesses/codex/observed-home")).unwrap(),
            state.join("harnesses/codex").to_str().unwrap(),
        );
        assert_eq!(
            std::fs::metadata(state.join("harnesses/codex"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }

    struct WakeSignal(mpsc::Sender<()>);
    impl std::task::Wake for WakeSignal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }

    #[test]
    fn codex_reader_wakes_on_notification_and_eof_without_polling_timer() {
        let (client_out, _server_in) = pipe();
        let (mut server_out, client_in) = pipe();
        let (wake, woken) = mpsc::channel();
        let mut connection = EndpointConnection::new(
            client_in,
            client_out,
            None,
            Some(Waker::from(Arc::new(WakeSignal(wake)))),
        )
        .unwrap();
        write(
            &mut server_out,
            json!({"method": "turn/completed", "params": {"threadId": "thread-A"}}),
        );
        woken.recv().unwrap();
        assert_eq!(
            connection.notifications().unwrap(),
            [json!({"method": "turn/completed", "params": {"threadId": "thread-A"}})]
        );
        drop(server_out);
        woken.recv().unwrap();
        assert_eq!(
            connection.notifications(),
            Err(PeerFailure::AdapterUnavailable)
        );
    }
}
