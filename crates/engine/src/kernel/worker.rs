//! One process interpreter's private, full-duplex mailbox. The reader injects into
//! the owning actor and waits for journal admission before reading the next frame.
use super::system::Entrance;
use crate::direct_effect::{SubprocessCancellation, process_command};
use crate::peer_bridges::pty::hook::PrivateSocket;
use circular_actors::{GroundShape, ProductPayload, Shape};
use circular_core::{ArrivalIndex, PortId, Value};
use circular_runtime::{
    Effect, EffectFailure, EffectId, ExternalOrigin, FsWriteGrant, InterpreterFault,
    NormalizedPath, OutcomePayload,
};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use std::{
    collections::BTreeMap,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::AsFd,
        unix::{
            net::UnixStream,
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, OnceLock},
};

use tokio::{
    runtime::Handle,
    sync::{Notify, mpsc, watch},
};

pub(crate) type InvocationFor<I> = Arc<dyn Fn(&I, watch::Receiver<()>) -> Invocation + Send + Sync>;

#[derive(Clone)]
pub(crate) struct Mailbox(Arc<Endpoint>);
struct Endpoint {
    folder: Option<PathBuf>,
    entrance: OnceLock<Entrance>,
    writer: Mutex<Option<Writer>>,
    available: Arc<Notify>,
    failure_progress: Mutex<BTreeMap<EffectId, Vec<circular_runtime::AgentProgressRecord>>>,
}

struct Writer {
    inputs: mpsc::Sender<Vec<serde_json::Value>>,
    socket: UnixStream,
}
impl Mailbox {
    pub(crate) fn new(folder: Option<PathBuf>) -> Self {
        Self(Arc::new(Endpoint {
            folder,
            entrance: OnceLock::new(),
            writer: Mutex::new(None),
            available: Arc::new(Notify::new()),
            failure_progress: Mutex::new(BTreeMap::new()),
        }))
    }
    pub(crate) fn bind(&self, entrance: Entrance) {
        self.0.entrance.get_or_init(|| entrance);
    }
    pub(crate) fn invocations(self) -> InvocationFor<EffectId> {
        Arc::new(move |id, stopped| Invocation {
            runtime: Handle::current(),
            stopped,
            mailbox: self.clone(),
            id: id.clone(),
            ordinal: 0,
            status: None,
            folder_refusal: None,
        })
    }
    pub(crate) fn backpressure(&self) -> bool {
        self.0
            .writer
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|writer| !writer.inputs.is_closed() && writer.inputs.capacity() == 0)
    }

    pub(crate) fn capacity_wake(&self) -> Arc<Notify> {
        self.0.available.clone()
    }

    pub(crate) fn send(&self, index: ArrivalIndex, inputs: &[(PortId, ProductPayload)]) -> bool {
        let mut writer = self.0.writer.lock().unwrap();
        let Some(active) = writer.as_ref() else {
            return false;
        };
        let frames = inputs
            .iter()
            .map(|(inlet, payload)| {
                serde_json::json!({
                    "type": "arrive", "inlet": inlet.as_str(), "index": index.get(),
                    "value": crate::harness_session::json(payload.value()),
                })
            })
            .collect();
        if active.inputs.try_send(frames).is_err() {
            let _ = active.socket.shutdown(Shutdown::Both);
            writer.take();
            return false;
        }
        true
    }

    pub(crate) fn take_failure_progress(
        &self,
        id: &EffectId,
    ) -> Option<Vec<circular_runtime::AgentProgressRecord>> {
        self.0.failure_progress.lock().unwrap().remove(id)
    }
}

pub(crate) struct Invocation {
    runtime: Handle,
    stopped: watch::Receiver<()>,
    mailbox: Mailbox,
    id: EffectId,
    ordinal: u64,
    status: Option<std::process::ExitStatus>,
    folder_refusal: Option<&'static str>,
}
fn interrupted() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::Interrupted)
}
fn io_failure(e: io::Error) -> EffectFailure {
    EffectFailure::InterpreterFault(e.kind().into())
}

impl Invocation {
    fn arrive(&mut self, value: Value) -> Result<(), EffectFailure> {
        let mut key = self.id.encode().map_err(|_| EffectFailure::EndpointGone)?;
        key.extend_from_slice(&self.ordinal.to_le_bytes());
        self.ordinal = self
            .ordinal
            .checked_add(1)
            .ok_or(EffectFailure::EndpointGone)?;
        let inlet = PortId::try_new("_worker").expect("reserved worker inlet");
        let entrance = self
            .mailbox
            .0
            .entrance
            .get()
            .ok_or(EffectFailure::EndpointGone)?;
        let origin = ExternalOrigin::try_new(key).map_err(|_| EffectFailure::EndpointGone)?;
        let wait = super::actor::InjectionWait::UntilCancelled(self.stopped.clone());
        let payload = ProductPayload::new(GroundShape::try_new(Shape::Any).unwrap(), value);
        self.runtime.block_on(async {
            tokio::select! {
                biased;
                _ = self.stopped.changed() => Err(interrupted()),
                result = entrance.inject_waiting(inlet, payload, origin, wait) =>
                    result.map(drop).map_err(|_| EffectFailure::EndpointGone),
            }
        })
    }
    pub(crate) fn serve(
        mut self,
        effect: &Effect,
        workspace: &NormalizedPath,
        state: &Path,
        write: &FsWriteGrant,
        egress: &[circular_runtime::EgressEntry],
        cancel: &SubprocessCancellation,
        lease: Option<Arc<crate::process_slots::ProcessPermit>>,
    ) -> Result<OutcomePayload, EffectFailure> {
        let result = self.open(effect, workspace, state, write, egress, cancel);
        drop(lease);
        if result != Err(interrupted()) {
            let reason = self.folder_refusal.unwrap_or_else(|| match &result {
                Err(EffectFailure::InterpreterFault(InterpreterFault::InvalidInput)) => {
                    "worker.invalid_frame"
                }
                Err(EffectFailure::EndpointGone) => "worker.disconnected",
                _ => "worker.spawn_failed",
            });
            let mut fields = vec![
                ("type", Value::string("ended")),
                ("reason", Value::string(reason)),
            ];
            if let Some(status) = self.status {
                if let Some(code) = status.code() {
                    fields.push(("exit", Value::Int(code.into())));
                }
                if let Some(signal) = status.signal() {
                    fields.push(("signal", Value::Int(signal.into())));
                }
            }
            self.arrive(Value::object(fields).unwrap())?;
        }
        result
    }
    fn open(
        &mut self,
        effect: &Effect,
        workspace: &NormalizedPath,
        state: &Path,
        write: &FsWriteGrant,
        egress: &[circular_runtime::EgressEntry],
        cancel: &SubprocessCancellation,
    ) -> Result<OutcomePayload, EffectFailure> {
        let Effect::Spawn { spec, .. } = effect else {
            return Err(EffectFailure::EndpointGone);
        };
        let socket = PrivateSocket::open().map_err(io_failure)?;
        let (mut command, mut window) = process_command(
            workspace,
            state,
            write,
            egress,
            spec,
            |boundary, profile| {
                crate::harness_boundary::allow_socket_connect(profile, &socket.path);
                let Some(folder) = &self.mailbox.0.folder else {
                    return Ok(None);
                };
                let mut refused = |reason| {
                    self.folder_refusal = Some(reason);
                    EffectFailure::ParameterDenied {
                        capability: circular_runtime::Capability::ProcessSpawn,
                    }
                };
                let folder =
                    crate::harness_session::resolve_working_folder(folder).map_err(&mut refused)?;
                if !boundary
                    .allows_working_folder(&folder, workspace.as_path())
                    .map_err(io_failure)?
                {
                    return Err(refused(crate::harness_session::WORKING_FOLDER_PROTECTED));
                }
                Ok(Some(folder))
            },
        )?;
        command
            .env("CIRCULAR_WORKER_SOCKET", &socket.path)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let result = self.run_child(&socket, &mut command, cancel);
        if let Some(window) = window.as_mut() {
            let denied = window.close();
            if !denied.is_empty() {
                let progress = denied
                    .into_iter()
                    .map(|denial| {
                        crate::harness_event::boundary_denied(
                            crate::harness_event::HarnessBoundaryKind::Egress,
                            &denial.at,
                            denial.count,
                        )
                    })
                    .collect();
                self.mailbox
                    .0
                    .failure_progress
                    .lock()
                    .unwrap()
                    .insert(self.id.clone(), progress);
            }
        }
        result
    }

    fn run_child(
        &mut self,
        socket: &PrivateSocket,
        command: &mut std::process::Command,
        cancel: &SubprocessCancellation,
    ) -> Result<OutcomePayload, EffectFailure> {
        let (exited, witness) = UnixStream::pair().map_err(io_failure)?;
        let (mut child, registration) = cancel
            .spawn_unless(command, &mut false, || {
                self.stopped.has_changed().unwrap_or(true)
            })?
            .ok_or_else(interrupted)?;
        let pid = child.id();
        std::thread::scope(|scope| {
            let wait = scope.spawn(move || {
                let status = crate::child_exit::observe_exit(pid);
                drop(witness);
                status
            });
            let result = self.exchange(socket, &exited);
            let stopped = registration.interrupted();
            let termination = registration.terminate();
            let observed = wait.join().map_err(|_| EffectFailure::EndpointGone);
            drop(registration);
            self.status = Some(child.wait().map_err(io_failure)?);
            observed?.map_err(io_failure)?;
            if stopped {
                return Err(interrupted());
            }
            result?;
            if let Err(error) = termination
                && error.kind() != io::ErrorKind::PermissionDenied
            {
                return Err(io_failure(error));
            }
            Err(EffectFailure::EndpointGone)
        })
    }

    fn exchange(
        &mut self,
        socket: &PrivateSocket,
        exited: &UnixStream,
    ) -> Result<(), EffectFailure> {
        if !readable(&socket.listener, exited).map_err(io_failure)? {
            return Err(EffectFailure::EndpointGone);
        }
        let (mut stream, _) = socket.listener.accept().map_err(io_failure)?;
        stream.set_nonblocking(false).map_err(io_failure)?;
        let mut output = stream.try_clone().map_err(io_failure)?;
        let (sender, mut inputs) = mpsc::channel::<Vec<serde_json::Value>>(1);
        let available = self.mailbox.capacity_wake();
        *self.mailbox.0.writer.lock().unwrap() = Some(Writer {
            inputs: sender,
            socket: stream.try_clone().map_err(io_failure)?,
        });
        std::thread::scope(|scope| {
            let writer = scope.spawn(move || {
                while let Some(frames) = inputs.blocking_recv() {
                    available.notify_one();
                    for frame in frames {
                        if serde_json::to_writer(&mut output, &frame).is_err()
                            || output.write_all(b"\n").is_err()
                        {
                            drop(inputs);
                            available.notify_one();
                            let _ = output.shutdown(Shutdown::Both);
                            return Err(EffectFailure::EndpointGone);
                        }
                    }
                }
                Ok(())
            });
            let result = self
                .arrive(Value::object([("type", Value::string("ready"))]).unwrap())
                .and_then(|_| self.read_frames(&mut stream, exited));
            self.mailbox.0.writer.lock().unwrap().take();
            let _ = stream.shutdown(Shutdown::Both);
            writer.join().map_err(|_| EffectFailure::EndpointGone)??;
            result
        })
    }
    fn read_frames(
        &mut self,
        stream: &mut UnixStream,
        exited: &UnixStream,
    ) -> Result<(), EffectFailure> {
        let mut partial = Vec::new();
        let mut bytes = [0; 8192];
        loop {
            if !readable(stream, exited).map_err(io_failure)? {
                return Err(EffectFailure::EndpointGone);
            }
            let n = stream.read(&mut bytes).map_err(io_failure)?;
            if n == 0 {
                return if partial.is_empty() {
                    Ok(())
                } else {
                    Err(invalid())
                };
            }
            for chunk in bytes[..n].split_inclusive(|&b| b == b'\n') {
                if partial.len().saturating_add(chunk.len())
                    > circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal)
                        .max_bytes()
                {
                    return Err(invalid());
                }
                partial.extend_from_slice(chunk);
                if chunk.ends_with(b"\n") {
                    let frame = emission(&partial)?;
                    self.arrive(frame)?;
                    partial.clear();
                }
            }
        }
    }
}
fn invalid() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::InvalidInput)
}
fn emission(line: &[u8]) -> Result<Value, EffectFailure> {
    let json: serde_json::Value = serde_json::from_slice(line).map_err(|_| invalid())?;
    let o = json.as_object().ok_or_else(invalid)?;
    if o.len() != 4 || o.get("type").and_then(|v| v.as_str()) != Some("emit") {
        return Err(invalid());
    }
    let outlet = o
        .get("outlet")
        .and_then(|v| v.as_str())
        .ok_or_else(invalid)?;
    let cause = o
        .get("cause")
        .and_then(|v| v.as_u64())
        .ok_or_else(invalid)?;
    let value =
        circular_actors::parse_config::json_message(o.get("value").ok_or_else(invalid)?.clone())
            .map_err(|_| invalid())?;
    Ok(Value::object([
        ("type", Value::string("emit")),
        ("outlet", Value::string(outlet)),
        ("cause", Value::UInt(cause)),
        ("value", value),
    ])
    .unwrap())
}
fn readable(data: &impl AsFd, exited: &UnixStream) -> io::Result<bool> {
    let mut fds = [
        PollFd::new(data.as_fd(), PollFlags::POLLIN),
        PollFd::new(exited.as_fd(), PollFlags::POLLIN),
    ];
    loop {
        match poll(&mut fds, PollTimeout::NONE) {
            Ok(_) => return Ok(fds[0].revents().is_some_and(|r| !r.is_empty())),
            Err(nix::errno::Errno::EINTR) => continue,
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_frame_preserves_an_unsigned_cause_and_nested_json_integer() {
        let frame = emission(br#"{"type":"emit","outlet":"result","cause":18446744073709551615,"value":[18446744073709551615]}"#).unwrap();
        let fields = frame.as_object().unwrap();
        assert_eq!(fields.get("cause"), Some(&Value::UInt(u64::MAX)));
        assert_eq!(
            fields.get("value"),
            Some(&Value::array([Value::UInt(u64::MAX)]))
        );
    }
}
