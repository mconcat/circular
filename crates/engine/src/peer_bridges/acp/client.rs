use super::super::jsonrpc::{
    Client, Connection, Dialect, IncomingReceiver, ReadEvent, Reply, RpcFailure, Written,
};
use crate::diagnostics::StderrCollector;
use serde_json::{Value, json};
use std::{collections::VecDeque, process::Command};

pub(in super::super) struct SessionClient {
    connection: Connection,
    incoming: IncomingReceiver<ReadEvent>,
    deferred: VecDeque<Result<ReadEvent, RpcFailure>>,
    cwd: String,
    servers: Value,
    pub(super) unsupported: Vec<String>,
}

impl SessionClient {
    pub(in super::super) fn spawn(
        command: Command,
        output: &StderrCollector,
        servers: Value,
    ) -> Result<Self, RpcFailure> {
        Self::spawn_gated(command, output, servers, None)
            .map_err(|err| err.unwrap_or(RpcFailure::Terminal))
    }

    pub(in super::super) fn spawn_gated(
        command: Command,
        output: &StderrCollector,
        servers: Value,
        cancel_gate: Option<&crate::harness_session::SessionCancelGate>,
    ) -> Result<Self, Option<RpcFailure>> {
        let cwd = command
            .get_current_dir()
            .and_then(|path| path.to_str())
            .ok_or(Some(RpcFailure::Terminal))?
            .to_owned();
        let (connection, incoming) = Connection::spawn_gated(
            Dialect {
                jsonrpc_2_0: true,
                thread_prefix: "acp",
            },
            command,
            output,
            cancel_gate,
        )?;
        Ok(Self {
            connection,
            incoming,
            deferred: VecDeque::new(),
            cwd,
            servers,
            unsupported: Vec::new(),
        })
    }

    pub(super) fn rpc(&self) -> &Client {
        &self.connection.client
    }

    pub(super) fn set_waker(&self, waker: Option<std::task::Waker>) {
        self.connection.set_waker(waker);
    }

    pub(in super::super) async fn initialize(&mut self) -> Result<(), RpcFailure> {
        self.call(
            "initialize",
            json!({"protocolVersion":1, "clientCapabilities":{
            "fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}),
        )
        .await
        .map(drop)
    }

    pub(in super::super) async fn new_session(&mut self) -> Result<String, RpcFailure> {
        let result = self
            .call(
                "session/new",
                json!({"cwd":self.cwd,"mcpServers":self.servers}),
            )
            .await?;
        result["sessionId"]
            .as_str()
            .map(str::to_owned)
            .ok_or(RpcFailure::Terminal)
    }

    pub(super) async fn load_session(&mut self, session: &str) -> Result<(), RpcFailure> {
        self.call(
            "session/load",
            json!({"sessionId":session,"cwd":self.cwd,"mcpServers":self.servers}),
        )
        .await
        .map(drop)
    }

    pub(super) async fn set_model(&mut self, session: &str, model: &str) -> Result<(), RpcFailure> {
        self.call(
            "session/set_model",
            json!({"sessionId":session, "modelId":model}),
        )
        .await
        .map(drop)
    }

    /// Only this request's response ends the handshake. A load replays the target
    /// session's past updates while prompts on other sessions may still be streaming.
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, RpcFailure> {
        let loading = params.get("sessionId").cloned();
        let (id, reply) = self.rpc().start_request(method, params, None);
        let id = id.ok_or(RpcFailure::Terminal)?;
        loop {
            let Some(Ok(event)) = self.incoming.recv().await else {
                self.deferred.push_back(Err(RpcFailure::Terminal));
                return Err(RpcFailure::Terminal);
            };
            let frame = match event {
                ReadEvent::Response(answer) if answer == id => break,
                ReadEvent::Response(_) => {
                    self.deferred.push_back(Ok(event));
                    continue;
                }
                ReadEvent::Frame(frame) => frame,
            };
            let name = frame["method"].as_str().ok_or(RpcFailure::Terminal)?;
            if let Some(written) = answer_unattended(self.rpc(), &frame) {
                written.await.map_err(|_| RpcFailure::Terminal)??;
            } else if name == "session/update"
                && let Some(loading) = &loading
            {
                if &frame["params"]["sessionId"] != loading {
                    self.deferred.push_back(Ok(ReadEvent::Frame(frame)));
                }
                continue;
            }
            self.unsupported.push(
                if name == "session/update" {
                    frame["params"]["update"]["sessionUpdate"]
                        .as_str()
                        .unwrap_or(name)
                } else {
                    name
                }
                .to_owned(),
            );
        }
        reply.await.map_err(|_| RpcFailure::Terminal)?
    }

    pub(super) async fn next_event(&mut self) -> Option<Result<ReadEvent, RpcFailure>> {
        match self.deferred.pop_front() {
            Some(event) => Some(event),
            None => self.incoming.recv().await,
        }
    }

    pub(super) fn try_event(&mut self) -> Result<Option<ReadEvent>, RpcFailure> {
        if let Some(event) = self.deferred.pop_front() {
            return event.map(Some);
        }
        match self.incoming.try_recv() {
            Ok(event) => event.map(Some),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => Err(RpcFailure::Terminal),
        }
    }

    pub(in super::super) fn close(&mut self) -> Result<(), RpcFailure> {
        self.connection.close()
    }
}

/// The response completes the turn. The independent write receipt proves only
/// that the complete prompt reached the child's stdin.
pub(super) fn prompt(client: &Client, session: &str, text: &str) -> (Option<u64>, Written, Reply) {
    let (written, receipt) = tokio::sync::oneshot::channel();
    let (id, reply) = client.start_request(
        "session/prompt",
        json!({"sessionId":session,"prompt":[{"type":"text","text":text}]}),
        Some(written),
    );
    (id, receipt, reply)
}

pub(super) fn answer_unattended(client: &Client, frame: &Value) -> Option<Written> {
    let id = frame.get("id")?;
    Some(
        client.write(if frame["method"] == "session/request_permission" {
            super::cancelled(id)
        } else {
            super::unknown_method(id)
        }),
    )
}
