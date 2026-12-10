//! Native resources live only in the binding's helper process.
use super::super::socket::{
    ClaudeInboundConnection, ClaudeSocketPeer, MAX_SOCKET_PATH_BYTES, SocketPathTooLong,
    process_start, protocol_uuid, registry_entry_for_socket,
};
use super::*;
use crate::wake::{Wake, wait_readable_until};
use std::{
    collections::{BTreeSet, VecDeque},
    ffi::{OsStr, OsString},
    fs,
    num::NonZeroUsize,
    os::{
        fd::AsFd,
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{DirBuilderExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

const MAX_LINE_BYTES: usize = 4_000_000;
pub(super) const LINE_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RESPONSE_BYTES: usize = 64;
const INITIAL_ATTACH_FLOOR: Duration = Duration::from_secs(5);

struct ControlSocket {
    listener: UnixListener,
    submissions: UnixListener,
    path: PathBuf,
    _directory: ControlDirectory,
}

struct ControlDirectory {
    directory: PathBuf,
    identity: (u64, u64),
}

impl ControlSocket {
    fn open() -> io::Result<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let root = Path::new(OsStr::from_bytes(b"/tmp"));
        let directory = root.join(format!("cp-{name}"));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let directory = match fs::canonicalize(&directory) {
            Ok(canonical) => canonical,
            Err(error) => {
                let _ = fs::remove_dir(&directory);
                return Err(error);
            }
        };
        let metadata = match fs::symlink_metadata(&directory) {
            Ok(metadata) => metadata,
            Err(error) => {
                let _ = fs::remove_dir(&directory);
                return Err(error);
            }
        };
        let directory = ControlDirectory {
            directory,
            identity: (metadata.dev(), metadata.ino()),
        };
        let listen = |name: &str| -> io::Result<UnixListener> {
            let path = directory.directory.join(name);
            let listener = UnixListener::bind(&path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
            listener.set_nonblocking(true)?;
            Ok(listener)
        };
        let listener = listen("c")?;
        let submissions = listen("s")?;
        let path = directory.directory.join("c");
        Ok(Self {
            submissions,
            listener,
            path,
            _directory: directory,
        })
    }
}

impl Drop for ControlDirectory {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.directory)
            .is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == self.identity)
        {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

struct PendingItem {
    id: i64,
    event: Value,
    connection: Option<ClaudeInboundConnection>,
    delivered: bool,
}

#[derive(Default)]
struct Submissions {
    accepted: BTreeSet<Vec<u8>>,
    stamp: u64,
}

struct Native {
    submissions: Arc<Mutex<Submissions>>,
    peer: ClaudeSocketPeer,
    capacity: NonZeroUsize,
    pending: VecDeque<PendingItem>,
    next: i64,
    armed: bool,
    stopped: bool,
}

impl Native {
    fn accept_ready(&mut self) -> Result<(), PeerFailureKind> {
        let room = self.capacity.get().saturating_sub(self.pending.len());
        if room == 0 {
            return Ok(());
        }
        for connection in self.peer.poll(room, MAX_LINE_BYTES, LINE_TIMEOUT) {
            let id = self.next;
            self.next = self
                .next
                .checked_add(1)
                .ok_or(PeerFailureKind::AdapterUnavailable)?;
            let (event, connection) = match connection {
                Ok(connection) => {
                    let line = &connection.message;
                    let value = Value::array([
                        Value::string(&line.provider_id),
                        Value::string(&line.from),
                        Value::string(&line.from_name),
                        Value::string(&line.from_mode),
                        Value::string(&line.body),
                    ]);
                    (value, Some(connection))
                }
                Err(error) => (Value::array([Value::string(error.to_string())]), None),
            };
            self.pending.push_back(PendingItem {
                id,
                event,
                connection,
                delivered: false,
            });
        }
        Ok(())
    }

    fn has_undelivered(&self) -> bool {
        self.pending.iter().any(|item| !item.delivered)
    }
}

struct ClientSession {
    output: UnixStream,
    commands: mpsc::Receiver<Value>,
    disconnected: Arc<AtomicBool>,
    cancel_send: Arc<Wake>,
}

impl ClientSession {
    fn accept(listener: &UnixListener, wake: &Arc<Wake>) -> io::Result<Option<Self>> {
        let (stream, _) = match listener.accept() {
            Ok(accepted) => accepted,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
            Err(error) => return Err(error),
        };
        stream.set_nonblocking(false)?;
        configure_control(&stream)?;
        let mut reader_stream = stream.try_clone()?;
        let (send, commands) = mpsc::channel();
        let disconnected = Arc::new(AtomicBool::new(false));
        let reader_disconnected = disconnected.clone();
        let reader_wake = wake.clone();
        let cancel_send = Arc::new(Wake::new()?);
        let cancel_reader = cancel_send.clone();
        std::thread::Builder::new()
            .name("claude-peer-client".into())
            .spawn(move || {
                loop {
                    match read_control(&mut reader_stream) {
                        Ok(Some(command)) => {
                            if send.send(command).is_err() {
                                return;
                            }
                            reader_wake.notify();
                        }
                        end => {
                            reader_disconnected.store(true, Ordering::Release);
                            cancel_reader.notify();
                            reader_wake.notify();
                            if let Err(error) = end {
                                let _ = writeln!(
                                    io::stderr(),
                                    "peer_adapter_unavailable: Claude helper control socket: {error}"
                                );
                            }
                            return;
                        }
                    }
                }
            })?;
        Ok(Some(Self {
            output: stream,
            commands,
            disconnected,
            cancel_send,
        }))
    }
}

impl Drop for ClientSession {
    fn drop(&mut self) {
        let _ = self.output.shutdown(std::net::Shutdown::Both);
    }
}

fn path(value: &Value) -> io::Result<PathBuf> {
    let bytes = value.as_bytes().ok_or_else(|| invalid("helper path"))?;
    Ok(PathBuf::from(OsString::from_vec(bytes.to_vec())))
}

fn min_deadline(first: Option<Instant>, second: Option<Instant>) -> Option<Instant> {
    match (first, second) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

pub(super) fn run(grace: Duration) -> io::Result<()> {
    let control = ControlSocket::open()?;
    let pid = std::process::id();
    let proc_start = process_start(pid)?;
    {
        let mut boot_out = io::stdout().lock();
        write_value(
            &mut boot_out,
            &message(
                "boot",
                [
                    Value::UInt(u64::from(pid)),
                    Value::string(&proc_start),
                    Value::bytes(control.path.as_os_str().as_bytes()),
                ],
            ),
        )?;
    }

    let wake = Arc::new(Wake::new()?);
    let initial_deadline = Instant::now() + grace.max(INITIAL_ATTACH_FLOOR);
    let mut session = loop {
        if let Some(connected) = ClientSession::accept(&control.listener, &wake)? {
            break Some(connected);
        }
        if Instant::now() >= initial_deadline {
            return Ok(());
        }
        let _ = wait_readable_until(&[control.listener.as_fd()], Some(initial_deadline))?;
    };

    let mut config: Option<(ClaudeSocketConfig, Option<PathBuf>)> = None;
    let mut native: Option<Native> = None;
    let mut detach_deadline: Option<Instant> = Some(initial_deadline);

    loop {
        if detach_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(());
        }
        wake.drain();
        if let Some(active) = session.as_mut() {
            let mut drop_session = false;
            while let Ok(command) = active.commands.try_recv() {
                let Some((kind, fields)) = command
                    .as_array()
                    .and_then(|a| a.split_first())
                    .and_then(|(tag, fields)| tag.as_str().map(|kind| (kind, fields)))
                else {
                    drop_session = true;
                    break;
                };
                let awaiting_reattach = detach_deadline.is_some() && native.is_some();
                let result = if awaiting_reattach && !matches!(kind, "reattach" | "terminate") {
                    Err(PeerFailureKind::BindingStale)
                } else {
                    dispatch(kind, fields, &mut config, &mut native)
                };
                let attached = result.is_ok() && matches!(kind, "reattach" | "open");
                if active.disconnected.load(Ordering::Acquire) {
                    drop_session = true;
                    break;
                }
                let closing = matches!(kind, "close" | "terminate") && result.is_ok();
                let response = match result {
                    Ok(value) => message("ok", [value]),
                    Err(code) => message("error", [Value::Int(i64::from(code.tag()))]),
                };
                if write_value(&mut active.output, &response).is_err() {
                    drop_session = true;
                    break;
                }
                if closing {
                    return Ok(());
                }
                if attached {
                    detach_deadline = None;
                } else if awaiting_reattach {
                    drop_session = true;
                    break;
                }
            }
            if drop_session || active.disconnected.load(Ordering::Acquire) {
                session = None;
                let can_preserve = native.as_ref().is_some_and(|n| !n.stopped) && !grace.is_zero();
                if !can_preserve {
                    return Ok(());
                }
                detach_deadline.get_or_insert_with(|| Instant::now() + grace);
                continue;
            }
        }

        let Some(active) = session.as_mut() else {
            let deadline = detach_deadline.expect("detached helper has a grace deadline");
            if Instant::now() >= deadline {
                return Ok(());
            }
            if let Some(reattached) = ClientSession::accept(&control.listener, &wake)? {
                session = Some(reattached);
                continue;
            }
            let (fds, peer_deadline) = if let Some(native) = native.as_mut() {
                let _ = native.accept_ready();
                let room = native.capacity.get().saturating_sub(native.pending.len());
                native.peer.readiness(room, LINE_TIMEOUT)?
            } else {
                (Vec::new(), None)
            };
            let mut waiting = vec![wake.as_fd(), control.listener.as_fd()];
            waiting.extend(fds.iter().map(AsFd::as_fd));
            let _ = wait_readable_until(&waiting, min_deadline(peer_deadline, Some(deadline)))?;
            continue;
        };

        if let Some(native) = native
            .as_mut()
            .filter(|native| detach_deadline.is_none() && native.armed && native.has_undelivered())
        {
            native.armed = false;
            if write_value(&mut active.output, &message("ready", [])).is_err() {
                active.disconnected.store(true, Ordering::Release);
                wake.notify();
            }
            continue;
        }

        let can_send = detach_deadline.is_none() && native.as_ref().is_some_and(|n| !n.stopped);
        if can_send {
            match control.submissions.accept() {
                Ok((mut stream, _)) => {
                    let native = native.as_ref().expect("advertised peer");
                    let sender = native.peer.sender();
                    let submissions = native.submissions.clone();
                    let sessions = config
                        .as_ref()
                        .expect("advertised configuration")
                        .0
                        .sessions_dir
                        .clone();
                    let disconnected = active.disconnected.clone();
                    let cancel_send = active.cancel_send.clone();
                    std::thread::Builder::new()
                        .name("claude-peer-send".into())
                        .spawn(move || {
                            if stream
                                .set_nonblocking(false)
                                .and_then(|_| configure_control(&stream))
                                .is_err()
                            {
                                return;
                            }
                            let Ok(Some(command)) = read_value(&mut stream) else {
                                return;
                            };
                            let response = match send_native(
                                &command,
                                &sender,
                                &submissions,
                                &sessions,
                                &disconnected,
                                &cancel_send,
                            ) {
                                Ok(value) => message("ok", [value]),
                                Err(code) => message("error", [Value::Int(i64::from(code.tag()))]),
                            };
                            let _ = write_value(&mut stream, &response);
                        })?;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }

        let (fds, deadline) = match native
            .as_ref()
            .filter(|native| detach_deadline.is_none() && native.armed)
        {
            Some(native) => native.peer.readiness(
                native.capacity.get().saturating_sub(native.pending.len()),
                LINE_TIMEOUT,
            )?,
            None => (Vec::new(), None),
        };
        let mut waiting = vec![wake.as_fd()];
        waiting.extend(fds.iter().map(AsFd::as_fd));
        let native_fds = waiting.len();
        if can_send {
            waiting.push(control.submissions.as_fd());
        }
        let woke = wait_readable_until(&waiting, min_deadline(deadline, detach_deadline))?;
        if deadline.is_some_and(|at| Instant::now() >= at)
            || (1..native_fds).any(|index| woke.at(index))
        {
            if let Some(native) = native
                .as_mut()
                .filter(|native| detach_deadline.is_none() && native.armed)
            {
                native.armed = false;
                if write_value(&mut active.output, &message("ready", [])).is_err() {
                    active.disconnected.store(true, Ordering::Release);
                    wake.notify();
                }
            }
        }
    }
}

fn send_native(
    command: &Value,
    sender: &super::super::socket::NativeSender,
    submissions: &Mutex<Submissions>,
    sessions: &Path,
    disconnected: &AtomicBool,
    wake: &Wake,
) -> Result<Value, PeerFailureKind> {
    let unavailable = |_| PeerFailureKind::AdapterUnavailable;
    let Some([socket, message, body]) = command.as_array() else {
        return Err(PeerFailureKind::AdapterUnavailable);
    };
    let socket = path(socket).map_err(unavailable)?;
    let entry = registry_entry_for_socket(sessions, &socket)
        .map_err(unavailable)?
        .ok_or(PeerFailureKind::PeerNotFound)?;
    let provider_id = protocol_uuid().map_err(unavailable)?;
    let id = message
        .as_bytes()
        .ok_or(PeerFailureKind::AdapterUnavailable)?;
    let body = text(body).map_err(unavailable)?;
    if !submissions
        .lock()
        .expect("native submissions")
        .accepted
        .insert(id.to_vec())
    {
        return Err(PeerFailureKind::DuplicateMessage);
    }
    let response = sender
        .send_with_parent(
            &entry,
            &provider_id,
            body,
            LINE_TIMEOUT,
            MAX_RESPONSE_BYTES,
            Some((disconnected, wake)),
        )
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                PeerFailureKind::PeerNotFound
            }
            _ => PeerFailureKind::AdapterUnavailable,
        })
        .and_then(|bytes| {
            if bytes.is_empty() {
                Ok(())
            } else {
                Err(PeerFailureKind::SubmissionUnknown)
            }
        });
    let mut state = submissions.lock().expect("native submissions");
    if let Err(error) = response {
        state.accepted.remove(id);
        return Err(error);
    }
    state.stamp = state.stamp.saturating_add(1);
    Ok(Value::array([
        Value::string(provider_id),
        Value::UInt(state.stamp),
    ]))
}

fn dispatch(
    kind: &str,
    fields: &[Value],
    config: &mut Option<(ClaudeSocketConfig, Option<PathBuf>)>,
    native: &mut Option<Native>,
) -> Result<Value, PeerFailureKind> {
    let unavailable = |_| PeerFailureKind::AdapterUnavailable;
    let opt_path = |value: &Value| -> Result<Option<PathBuf>, PeerFailureKind> {
        match value {
            Value::Null => Ok(None),
            other => path(other).map(Some).map_err(unavailable),
        }
    };
    match (kind, fields) {
        ("open", [sessions, sockets, name, mode, state_dir]) => {
            *config = Some((
                ClaudeSocketConfig {
                    sessions_dir: path(sessions).map_err(unavailable)?,
                    socket_dir: path(sockets).map_err(unavailable)?,
                    display_name: text(name).map_err(unavailable)?.to_owned(),
                    from_mode: text(mode).map_err(unavailable)?.to_owned(),
                },
                opt_path(state_dir)?,
            ));
            Ok(Value::Null)
        }
        ("advertise", [name, capacity]) => {
            if native.is_some() {
                return Err(PeerFailureKind::UnsupportedCapability);
            }
            let capacity = integer(capacity).map_err(unavailable)?;
            let capacity = usize::try_from(capacity)
                .ok()
                .and_then(NonZeroUsize::new)
                .ok_or(PeerFailureKind::AdapterUnavailable)?;
            let (cfg, state_dir) = config.as_ref().ok_or(PeerFailureKind::AdapterUnavailable)?;
            let peer = ClaudeSocketPeer::advertise_in_state(
                cfg.clone(),
                Some(text(name).map_err(unavailable)?),
                state_dir.as_deref(),
            )
            .map_err(|error| {
                let diagnostic = match error
                    .get_ref()
                    .and_then(|error| error.downcast_ref::<SocketPathTooLong>())
                {
                    Some(length) => serde_json::json!({
                        "operation": "advertise",
                        "code": "claude_native_socket_path_too_long",
                        "bytes": length.0,
                        "limit": MAX_SOCKET_PATH_BYTES
                    }),
                    None => serde_json::json!({
                        "operation": "advertise",
                        "code": "claude_advertise_failed",
                        "detail": error.to_string()
                    }),
                };
                let _ = writeln!(io::stderr(), "{diagnostic}");
                PeerFailureKind::AdapterUnavailable
            })?;
            let address = peer
                .socket_path()
                .to_str()
                .ok_or(PeerFailureKind::AdapterUnavailable)?
                .to_owned();
            *native = Some(Native {
                submissions: Default::default(),
                peer,
                capacity,
                pending: VecDeque::new(),
                next: 1,
                armed: false,
                stopped: false,
            });
            Ok(Value::string(address))
        }
        (
            "reattach",
            [
                name,
                capacity,
                sessions,
                sockets,
                display_name,
                mode,
                state_dir,
                durable,
            ],
        ) => {
            let name = text(name).map_err(unavailable)?;
            let capacity = integer(capacity).map_err(unavailable)?;
            let capacity = usize::try_from(capacity)
                .ok()
                .and_then(NonZeroUsize::new)
                .ok_or(PeerFailureKind::AdapterUnavailable)?;
            let expected = (
                ClaudeSocketConfig {
                    sessions_dir: path(sessions).map_err(unavailable)?,
                    socket_dir: path(sockets).map_err(unavailable)?,
                    display_name: text(display_name).map_err(unavailable)?.to_owned(),
                    from_mode: text(mode).map_err(unavailable)?.to_owned(),
                },
                opt_path(state_dir)?,
            );
            if config.as_ref() != Some(&expected) {
                return Err(PeerFailureKind::WrongAdapter);
            }
            let native = native.as_mut().ok_or(PeerFailureKind::BindingNotFound)?;
            if native.stopped {
                return Err(PeerFailureKind::BindingStale);
            }
            if native.peer.name() != name {
                return Err(PeerFailureKind::NameConflict);
            }
            let address = native
                .peer
                .socket_path()
                .to_str()
                .ok_or(PeerFailureKind::AdapterUnavailable)?
                .to_owned();
            if let Value::UInt(cursor) = durable {
                let durable = i64::try_from(*cursor).map_err(|_| PeerFailureKind::OutOfOrder)?;
                if durable >= native.next {
                    return Err(PeerFailureKind::OutOfOrder);
                }
                while native
                    .pending
                    .front()
                    .is_some_and(|item| item.id <= durable)
                {
                    let item = native.pending.pop_front().expect("recorded item");
                    if let Some(connection) = item.connection {
                        connection.acknowledge();
                    }
                }
            } else if durable != &Value::Null {
                return Err(PeerFailureKind::EventMismatch);
            }
            native.capacity = capacity;
            native.armed = false;
            for item in &mut native.pending {
                item.delivered = false;
            }
            Ok(Value::string(address))
        }
        ("submissions", [Value::UInt(stamp), ids]) => {
            let native = native.as_mut().ok_or(PeerFailureKind::BindingNotFound)?;
            let mut submissions = native.submissions.lock().expect("native submissions");
            for id in ids.as_array().ok_or(PeerFailureKind::AdapterUnavailable)? {
                submissions.accepted.insert(
                    id.as_bytes()
                        .ok_or(PeerFailureKind::AdapterUnavailable)?
                        .to_vec(),
                );
            }
            submissions.stamp = submissions.stamp.max(*stamp);
            Ok(Value::Null)
        }
        ("receive", []) => {
            let native = native.as_mut().ok_or(PeerFailureKind::AdapterUnavailable)?;
            native.accept_ready()?;
            let mut arrivals = Vec::new();
            for item in &mut native.pending {
                if !item.delivered {
                    item.delivered = true;
                    arrivals.push(Value::array([Value::Int(item.id), item.event.clone()]));
                }
            }
            native.armed = true;
            Ok(Value::array(arrivals))
        }
        ("ack", [id]) => {
            let native = native.as_mut().ok_or(PeerFailureKind::BindingStale)?;
            let id = integer(id).map_err(unavailable)?;
            if id <= 0 || id >= native.next {
                return Err(PeerFailureKind::NoPendingEvent);
            }
            if id < native.pending.front().map_or(native.next, |item| item.id) {
                return Ok(Value::Null);
            }
            let Some(front) = native.pending.front() else {
                return Err(PeerFailureKind::NoPendingEvent);
            };
            if id != front.id {
                return Err(PeerFailureKind::OutOfOrder);
            }
            let item = native.pending.pop_front().expect("inspected pending item");
            if let Some(connection) = item.connection {
                connection.acknowledge();
            }
            Ok(Value::Null)
        }
        ("stop_accepting", []) => {
            let native = native.as_mut().ok_or(PeerFailureKind::BindingStale)?;
            native.stopped = true;
            native.peer.stop_accepting();
            Ok(Value::Int(
                (native.pending.len() + native.peer.pending_connections()) as i64,
            ))
        }
        ("close", []) => {
            if native.as_ref().is_some_and(|native| {
                !native.pending.is_empty() || native.peer.pending_connections() != 0
            }) {
                return Err(PeerFailureKind::BindingHasPendingEvents);
            }
            let closed_at = native.take().map_or(0, |native| {
                native
                    .submissions
                    .lock()
                    .expect("native submissions")
                    .stamp
                    .saturating_add(1)
            });
            Ok(Value::UInt(closed_at))
        }
        ("terminate", []) => {
            if let Some(mut running) = native.take() {
                running.peer.stop_accepting();
            }
            Ok(Value::Null)
        }
        _ => Err(PeerFailureKind::AdapterUnavailable),
    }
}
