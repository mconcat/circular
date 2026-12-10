//! Native Unix transport for the measured Claude peer protocol.
//!
//! Inbound acknowledgement closes the connection without response bytes.
//! Transport closure is not itself durable Circular admission.
use super::{ClaudeMessage, ClaudeRegistryEntry, VERSION, attribute, invalid};
use serde_json::json;
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub(super) const MAX_SOCKET_PATH_BYTES: usize = 103;

#[derive(Debug)]
pub(super) struct SocketPathTooLong(pub(super) usize);

impl std::fmt::Display for SocketPathTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "native socket path is {} bytes (limit {MAX_SOCKET_PATH_BYTES})",
            self.0
        )
    }
}

impl std::error::Error for SocketPathTooLong {}

/// Declared harness endpoint settings after path expansion.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClaudeSocketConfig {
    pub sessions_dir: PathBuf,
    pub socket_dir: PathBuf,
    pub display_name: String,
    pub from_mode: String,
}

#[derive(Debug)]
struct OwnedPath {
    dir_fd: OwnedFd,
    name: std::ffi::OsString,
    path: PathBuf,
    device: nix::libc::dev_t,
    inode: nix::libc::ino_t,
}
impl OwnedPath {
    fn remove(&self) {
        use nix::errno::Errno;
        use nix::fcntl::AtFlags;
        use nix::sys::stat::fstatat;
        use nix::unistd::{UnlinkatFlags, unlinkat};

        let entry_path = Path::new(&self.name);
        let report_failure = |detail: &str| {
            let diagnostic = json!({
                "operation": "cleanup",
                "code": "claude_cleanup_failed",
                "path": self.path.to_string_lossy(),
                "detail": detail,
            });
            let _ = writeln!(io::stderr(), "{diagnostic}");
        };
        match fstatat(&self.dir_fd, entry_path, AtFlags::AT_SYMLINK_NOFOLLOW) {
            Ok(stat) if stat.st_dev == self.device && stat.st_ino == self.inode => {
                if let Err(err) = unlinkat(&self.dir_fd, entry_path, UnlinkatFlags::NoRemoveDir)
                    && err != Errno::ENOENT
                {
                    report_failure(&err.to_string());
                }
            }
            Ok(_) | Err(Errno::ENOENT) => {}
            Err(err) => report_failure(&err.to_string()),
        }
    }
}

impl Drop for OwnedPath {
    fn drop(&mut self) {
        self.remove();
    }
}

pub(super) fn process_start(pid: u32) -> io::Result<String> {
    let mut command = Command::new("ps");
    crate::direct_effect::explicit_child_environment(&mut command);
    let output = command
        .args(["-p", &pid.to_string(), "-o", "lstart="])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Claude peer process is no longer running",
        ));
    }
    let start =
        String::from_utf8(output.stdout).map_err(|_| invalid("process start is not UTF-8"))?;
    let start = start.trim();
    if start.is_empty() {
        return Err(invalid("process start is missing"));
    }
    Ok(start.to_owned())
}

pub(super) fn verify_peer_uid(stream: &UnixStream) -> io::Result<()> {
    #[cfg(any(target_vendor = "apple", target_os = "freebsd", target_os = "openbsd"))]
    let uid = nix::unistd::getpeereid(stream)?.0.as_raw();
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let uid =
        nix::sys::socket::getsockopt(stream, nix::sys::socket::sockopt::PeerCredentials)?.uid();
    if uid == nix::unistd::geteuid().as_raw() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Claude peer socket owner mismatch",
        ))
    }
}

fn validate_registry_entry(entry: &ClaudeRegistryEntry) -> io::Result<()> {
    let start = process_start(entry.pid())?;
    if !entry.matches_process(Some(&start)) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Claude peer PID was reused",
        ));
    }
    let metadata = fs::symlink_metadata(entry.socket())?;
    if !metadata.file_type().is_socket() || metadata.uid() != nix::unistd::geteuid().as_raw() {
        return Err(invalid("Claude peer endpoint is not a socket"));
    }
    Ok(())
}

/// Read only the PID registry named by the measured `<pid>.sock` target.
/// Process identity and socket type are checked by `ClaudeSocketPeer::send`
/// before connecting, using `validate_registry_entry`.
pub(super) fn registry_entry_for_socket(
    sessions_dir: &Path,
    socket: &Path,
) -> io::Result<Option<ClaudeRegistryEntry>> {
    let Some(name) = socket.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    let Some(pid) = name
        .strip_suffix(".sock")
        .and_then(|pid| pid.parse::<u32>().ok())
        .filter(|pid| *pid > 0 && *pid <= i32::MAX as u32)
    else {
        return Ok(None);
    };
    if name != format!("{pid}.sock") {
        return Ok(None);
    }
    let path = sessions_dir.join(format!("{pid}.json"));
    let result: io::Result<_> = (|| {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(&path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != nix::unistd::geteuid().as_raw() {
            return Ok(None);
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(ClaudeRegistryEntry::decode(&path, &bytes)
            .ok()
            .filter(|entry| entry.socket() == socket))
    })();
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        result => result,
    }
}

/// A protocol-native UUID, unrelated to Circular effect or record identities.
/// The measured traffic carries one in `sessionId` and one in `msg_id`.
pub fn protocol_uuid() -> io::Result<String> {
    let mut bytes = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

const UNACKNOWLEDGED_REFUSAL: &[u8] = b"{\"error\":\"detached_expired\"}\n";

fn refuse_inbound_stream(mut stream: UnixStream) {
    let _ = stream.write_all(UNACKNOWLEDGED_REFUSAL);
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

struct PendingConnection {
    stream: Option<UnixStream>,
    bytes: Vec<u8>,
    opened: Instant,
}
impl Drop for PendingConnection {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.take() {
            refuse_inbound_stream(stream);
        }
    }
}

/// One complete native message with its still-open acknowledgement connection.
/// Dropping it without `acknowledge` writes a non-empty refusal line so the sender
/// never observes a false zero-byte acknowledgement.
pub struct ClaudeInboundConnection {
    pub message: ClaudeMessage,
    stream: Option<UnixStream>,
}
impl ClaudeInboundConnection {
    /// After the caller has completed durable custody, acknowledge by closing.
    /// Writing either a JSON ack or an echo causes `ECONNRESET`.
    /// This API deliberately accepts no response bytes and performs no write.
    pub fn acknowledge(mut self) {
        drop(self.stream.take());
    }
}
impl Drop for ClaudeInboundConnection {
    fn drop(&mut self) {
        if let Some(stream) = self.stream.take() {
            refuse_inbound_stream(stream);
        }
    }
}

/// Owns only this process's registry and Unix socket. Existing paths are never
/// overwritten or removed. One native peer is advertised for this transport.
#[derive(Clone)]
pub(super) struct NativeSender {
    socket: PathBuf,
    name: String,
    from_mode: String,
}

pub struct ClaudeSocketPeer {
    listener: Option<UnixListener>,
    registry: OwnedPath,
    socket: OwnedPath,
    config: ClaudeSocketConfig,
    name: String,
    pending: VecDeque<PendingConnection>,
}
impl ClaudeSocketPeer {
    pub fn advertise(config: ClaudeSocketConfig, peer_name: Option<&str>) -> io::Result<Self> {
        Self::advertise_in_state(config, peer_name, None)
    }

    pub(crate) fn advertise_in_state(
        config: ClaudeSocketConfig,
        peer_name: Option<&str>,
        state_dir: Option<&Path>,
    ) -> io::Result<Self> {
        if !config.sessions_dir.is_absolute() || !config.socket_dir.is_absolute() {
            return Err(invalid(
                "Claude adapter requires existing absolute directories",
            ));
        }
        let pid = std::process::id();
        let socket_name = std::ffi::OsString::from(format!("{pid}.sock"));
        let socket_path = config.socket_dir.join(&socket_name);
        let bytes = socket_path.as_os_str().as_bytes().len();
        if bytes > MAX_SOCKET_PATH_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                SocketPathTooLong(bytes),
            ));
        }
        use nix::fcntl::{AtFlags, OFlag, openat};
        use nix::sys::stat::{Mode, fstat, fstatat};
        let name = peer_name.unwrap_or(&config.display_name).to_owned();
        attribute(&name)?;
        attribute(&config.from_mode)?;
        let euid = nix::unistd::geteuid().as_raw();
        let state_for = |dir: &Path| {
            state_dir.filter(|state| crate::harness_boundary::roots_in_state(dir, state))
        };
        let map_dir_err = |err: io::Error| {
            if err.kind() == io::ErrorKind::InvalidInput
                || err.kind() == io::ErrorKind::AlreadyExists
            {
                invalid("Claude adapter requires existing absolute directories")
            } else {
                err
            }
        };
        let precheck_dir = |dir: &Path,
                            in_state: Option<&Path>,
                            create_mode: crate::harness_boundary::ExternalCreateMode|
         -> io::Result<()> {
            match in_state {
                Some(state) => crate::harness_boundary::precheck_contained_directory_0700(
                    state,
                    dir,
                    create_mode,
                    euid,
                )
                .map_err(map_dir_err),
                None => {
                    if state_dir.is_some()
                        && dir
                            .to_str()
                            .and_then(crate::harness_boundary::DeclaredPath::parse)
                            .filter(|p| {
                                matches!(p, crate::harness_boundary::DeclaredPath::Absolute(_))
                            })
                            .is_none()
                    {
                        return Err(invalid(
                            "Claude adapter requires existing absolute directories",
                        ));
                    }
                    crate::harness_boundary::precheck_external_directory_0700(
                        state_dir,
                        dir,
                        false,
                        create_mode,
                        euid,
                    )
                    .map_err(map_dir_err)
                }
            }
        };
        let socket_state = state_for(&config.socket_dir);
        let sessions_state = state_for(&config.sessions_dir);
        precheck_dir(
            &config.socket_dir,
            socket_state,
            crate::harness_boundary::ExternalCreateMode::Recursive,
        )?;
        precheck_dir(
            &config.sessions_dir,
            sessions_state,
            crate::harness_boundary::ExternalCreateMode::DirectChildOnly,
        )?;
        struct CreatedDirsRollback {
            created: crate::harness_boundary::CreatedDirectories,
            armed: bool,
        }
        impl Drop for CreatedDirsRollback {
            fn drop(&mut self) {
                if self.armed {
                    self.created.rollback();
                }
            }
        }
        let mut created_rollback = CreatedDirsRollback {
            created: crate::harness_boundary::CreatedDirectories::default(),
            armed: true,
        };
        let sessions_dir_fd = match sessions_state {
            Some(state) => crate::harness_boundary::open_contained_directory_0700_tracking(
                state,
                &config.sessions_dir,
                Some(&mut created_rollback.created),
            )?,
            None => crate::harness_boundary::open_external_directory_0700_tracking(
                state_dir,
                &config.sessions_dir,
                false,
                crate::harness_boundary::ExternalCreateMode::DirectChildOnly,
                Some(&mut created_rollback.created),
            )
            .map_err(map_dir_err)?,
        };
        let sessions_dir_stat = fstat(&sessions_dir_fd)?;
        let socket_dir_fd = match socket_state {
            Some(state) => crate::harness_boundary::open_contained_directory_0700_tracking(
                state,
                &config.socket_dir,
                Some(&mut created_rollback.created),
            )?,
            None => crate::harness_boundary::open_external_directory_0700_tracking(
                state_dir,
                &config.socket_dir,
                false,
                crate::harness_boundary::ExternalCreateMode::Recursive,
                Some(&mut created_rollback.created),
            )
            .map_err(map_dir_err)?,
        };
        let socket_dir_stat = fstat(&socket_dir_fd)?;
        for stat in [&sessions_dir_stat, &socket_dir_stat] {
            if (stat.st_mode & nix::libc::S_IFMT) != nix::libc::S_IFDIR || stat.st_uid != euid {
                return Err(invalid(
                    "Claude adapter requires existing absolute directories",
                ));
            }
        }
        let listener = UnixListener::bind(&socket_path)?;
        let bound_stat = fstatat(
            &socket_dir_fd,
            Path::new(&socket_name),
            AtFlags::AT_SYMLINK_NOFOLLOW,
        )?;
        if (bound_stat.st_mode & nix::libc::S_IFMT) != nix::libc::S_IFSOCK
            || bound_stat.st_uid != euid
        {
            return Err(invalid(
                "Claude socket directory changed during advertisement",
            ));
        }
        let socket = OwnedPath {
            dir_fd: socket_dir_fd,
            name: socket_name,
            path: socket_path,
            device: bound_stat.st_dev,
            inode: bound_stat.st_ino,
        };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
        listener.set_nonblocking(true)?;
        let registry_name = std::ffi::OsString::from(format!("{pid}.json"));
        let registry_path = config.sessions_dir.join(&registry_name);
        let mut file = fs::File::from(openat(
            &sessions_dir_fd,
            Path::new(&registry_name),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )?);
        let reg_stat = fstat(&file)?;
        let registry = OwnedPath {
            dir_fd: sessions_dir_fd,
            name: registry_name,
            path: registry_path,
            device: reg_stat.st_dev,
            inode: reg_stat.st_ino,
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid("system clock precedes Unix epoch"))?
            .as_millis();
        let now = u64::try_from(now).map_err(|_| invalid("registry time exceeds u64"))?;
        let record = json!({
            "cwd": std::env::current_dir()?.to_str().ok_or_else(|| invalid("cwd is not UTF-8"))?,
            "entrypoint": "cli", "kind": "interactive",
            "messagingSocketPath": socket.path.to_str().ok_or_else(|| invalid("socket path is not UTF-8"))?,
            "name": name, "nameSource": "user", "peerProtocol": 1, "pid": pid,
            "procStart": process_start(pid)?, "sessionId": protocol_uuid()?,
            "startedAt": now, "status": "idle", "statusUpdatedAt": now,
            "updatedAt": now, "version": VERSION,
        });
        serde_json::to_writer(&mut file, &record)?;
        file.flush()?;
        file.sync_all()?;
        created_rollback.armed = false;
        Ok(Self {
            listener: Some(listener),
            registry,
            socket,
            config,
            name,
            pending: VecDeque::new(),
        })
    }

    /// End advertisement and new accepts, retaining every already accepted connection.
    pub(super) fn stop_accepting(&mut self) {
        self.registry.remove();
        self.listener.take();
    }

    pub(super) fn pending_connections(&self) -> usize {
        self.pending.len()
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket.path
    }

    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn registry_path(&self) -> &Path {
        &self.registry.path
    }

    /// Write one message to the peer's actual messagingSocketPath and return raw
    /// response bytes. Callers must not turn transport success into a receipt.
    pub fn send(
        &self,
        peer: &ClaudeRegistryEntry,
        provider_id: &str,
        body: &str,
        timeout: Duration,
        max_response_bytes: usize,
    ) -> io::Result<Vec<u8>> {
        self.sender()
            .send_with_parent(peer, provider_id, body, timeout, max_response_bytes, None)
    }

    pub(super) fn sender(&self) -> NativeSender {
        NativeSender {
            socket: self.socket.path.clone(),
            name: self.name.clone(),
            from_mode: self.config.from_mode.clone(),
        }
    }
}

impl NativeSender {
    /// The helper's parent EOF interrupts every native socket wait. The native
    /// line timeout is unchanged; no helper heartbeat or shutdown timeout exists.
    pub(super) fn send_with_parent(
        &self,
        peer: &ClaudeRegistryEntry,
        provider_id: &str,
        body: &str,
        timeout: Duration,
        max_response_bytes: usize,
        parent: Option<(&AtomicBool, &crate::wake::Wake)>,
    ) -> io::Result<Vec<u8>> {
        validate_registry_entry(peer)?;
        let from = format!(
            "uds:{}",
            self.socket
                .to_str()
                .ok_or_else(|| invalid("socket path is not UTF-8"))?
        );
        let line = ClaudeMessage {
            provider_id: provider_id.into(),
            from,
            from_name: self.name.clone(),
            from_mode: self.from_mode.clone(),
            body: body.into(),
        }
        .encode()?;
        use nix::sys::socket::{AddressFamily, SockFlag, SockType, UnixAddr, connect, socket};
        let fd = socket(
            AddressFamily::Unix,
            SockType::Stream,
            SockFlag::empty(),
            None,
        )?;
        nix::fcntl::fcntl(
            &fd,
            nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
        )?;
        let mut stream = UnixStream::from(fd);
        stream.set_nonblocking(true)?;
        match connect(stream.as_raw_fd(), &UnixAddr::new(peer.socket())?) {
            Ok(()) => {}
            Err(nix::errno::Errno::EINPROGRESS) => {
                wait_socket(
                    &stream,
                    nix::poll::PollFlags::POLLOUT,
                    Some(timeout),
                    parent,
                )?;
                if let Some(error) = stream.take_error()? {
                    return Err(error);
                }
            }
            Err(error) => return Err(error.into()),
        }
        verify_peer_uid(&stream)?;
        let mut remaining = line.as_slice();
        while !remaining.is_empty() {
            wait_socket(
                &stream,
                nix::poll::PollFlags::POLLOUT,
                Some(timeout),
                parent,
            )?;
            match stream.write(remaining) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => remaining = &remaining[count..],
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        stream.shutdown(Shutdown::Write)?;
        let mut response = Vec::new();
        let mut byte = [0];
        loop {
            wait_socket(&stream, nix::poll::PollFlags::POLLIN, Some(timeout), parent)?;
            match stream.read(&mut byte) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                Err(error) => return Err(error),
                Ok(0) => return Ok(response),
                Ok(_) if response.len() == max_response_bytes => {
                    return Err(invalid("Claude response exceeds capture capacity"));
                }
                Ok(_) => {
                    response.push(byte[0]);
                    if byte[0] == b'\n' {
                        return Ok(response);
                    }
                }
            }
        }
    }
}

impl ClaudeSocketPeer {
    pub fn readiness(
        &self,
        capacity: usize,
        timeout: Duration,
    ) -> io::Result<(Vec<OwnedFd>, Option<Instant>)> {
        if capacity == 0 {
            return Ok((Vec::new(), None));
        }
        let mut fds = Vec::with_capacity(self.pending.len() + 1);
        if self.pending.len() < capacity
            && let Some(listener) = &self.listener
        {
            fds.push(OwnedFd::from(listener.try_clone()?));
        }
        for connection in &self.pending {
            if let Some(stream) = &connection.stream {
                fds.push(OwnedFd::from(stream.try_clone()?));
            }
        }
        let deadline = self
            .pending
            .iter()
            .map(|connection| connection.opened + timeout)
            .min();
        Ok((fds, deadline))
    }

    /// Bounded nonblocking intake. Partial lines stay owned here across polls;
    /// empty discovery probes produce no message and slow peers cannot monopolize
    /// a poll. Capacity and byte/time ceilings are supplied by the adapter.
    pub fn poll(
        &mut self,
        capacity: usize,
        max_line_bytes: usize,
        timeout: Duration,
    ) -> Vec<io::Result<ClaudeInboundConnection>> {
        let mut ready = Vec::new();
        for _ in self.pending.len()..capacity {
            let Some(listener) = &self.listener else {
                break;
            };
            match listener.accept() {
                Ok((stream, _)) => {
                    match verify_peer_uid(&stream).and_then(|_| stream.set_nonblocking(true)) {
                        Ok(()) => self.pending.push_back(PendingConnection {
                            stream: Some(stream),
                            bytes: Vec::new(),
                            opened: Instant::now(),
                        }),
                        Err(error) => {
                            refuse_inbound_stream(stream);
                            ready.push(Err(error));
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) => {
                    ready.push(Err(error));
                    break;
                }
            }
        }
        for _ in 0..self.pending.len() {
            let mut connection = self.pending.pop_front().expect("initial pending count");
            let mut buffer = [0; 4096];
            let mut complete = false;
            let mut failed = None;
            let mut closed = false;
            if connection.opened.elapsed() >= timeout {
                failed = Some(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Claude peer line timed out",
                ));
            } else {
                match connection
                    .stream
                    .as_mut()
                    .expect("pending connection stream")
                    .read(&mut buffer)
                {
                    Ok(0) => closed = true,
                    Ok(count) => {
                        if connection.bytes.len().saturating_add(count) > max_line_bytes {
                            failed = Some(invalid("Claude peer line exceeds inbox frame capacity"));
                        } else {
                            connection.bytes.extend_from_slice(&buffer[..count]);
                            complete = connection.bytes.contains(&b'\n');
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => failed = Some(error),
                }
            }
            if let Some(error) = failed {
                ready.push(Err(error));
            } else if complete || closed {
                match ClaudeMessage::decode(&connection.bytes) {
                    Ok(Some(message)) => ready.push(Ok(ClaudeInboundConnection {
                        message,
                        stream: connection.stream.take(),
                    })),
                    Ok(None) => {
                        drop(connection.stream.take());
                    }
                    Err(error) => ready.push(Err(error)),
                }
            } else {
                self.pending.push_back(connection);
            }
        }
        ready
    }
}

impl Drop for ClaudeSocketPeer {
    fn drop(&mut self) {
        self.registry.remove();
        if let Some(listener) = self.listener.take() {
            while let Ok((stream, _)) = listener.accept() {
                let _ = stream.set_nonblocking(true);
                refuse_inbound_stream(stream);
            }
        }
        self.socket.remove();
        self.pending.clear();
    }
}

/// Socket readiness and parent lifetime are independent inputs to the same wait.
fn wait_socket(
    stream: &UnixStream,
    interest: nix::poll::PollFlags,
    timeout: Option<Duration>,
    parent: Option<(&AtomicBool, &crate::wake::Wake)>,
) -> io::Result<()> {
    use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
    let deadline = timeout.map(|timeout| Instant::now() + timeout);
    loop {
        if parent.is_some_and(|(closed, _)| closed.load(Ordering::Acquire)) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let mut fds = vec![PollFd::new(stream.as_fd(), interest)];
        if let Some((_, wake)) = parent {
            fds.push(PollFd::new(wake.as_fd(), PollFlags::POLLIN));
        }
        let timeout = deadline.map_or(PollTimeout::NONE, |deadline| {
            PollTimeout::try_from(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_nanos()
                    .div_ceil(1_000_000),
            )
            .unwrap_or(PollTimeout::MAX)
        });
        match poll(&mut fds, timeout) {
            Ok(0) => return Err(io::ErrorKind::TimedOut.into()),
            Ok(_) => {}
            Err(nix::errno::Errno::EINTR) => continue,
            Err(error) => return Err(error.into()),
        }
        if let Some((closed, wake)) = parent {
            if closed.load(Ordering::Acquire) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            if fds[1].any().unwrap_or(false) {
                wake.drain();
            }
        }
        if fds[0].any().unwrap_or(false) {
            return Ok(());
        }
    }
}
