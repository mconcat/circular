//! One effect's listener, in-flight hook frames and pending replies.
use super::input::{Boundary, SubmissionUse};
use super::{Events, InputState, fault, invalid};
use crate::harness_session::HarnessSessionEvent;
use circular_core::Value;
use circular_runtime::EffectFailure;
use nix::poll::{PollFd, PollFlags};
use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::{DirBuilderExt, MetadataExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) fn shell_command(executable: &str, path: &str) -> Result<String, EffectFailure> {
    shlex::try_join([executable, "__harness-hook", path]).map_err(|_| invalid())
}

pub(crate) struct Socket {
    endpoint: PrivateSocket,
    hooks: VecDeque<Hook>,
    frame_timeout: Arc<crate::wake::Wake>,
    alarm: Option<tokio::task::JoinHandle<()>>,
    pub(crate) pending: Pending,
    pub(crate) deadline: std::time::Duration,
}

impl std::ops::Deref for Socket {
    type Target = PrivateSocket;
    fn deref(&self) -> &PrivateSocket {
        &self.endpoint
    }
}

impl Socket {
    pub(crate) fn open(deadline: std::time::Duration) -> io::Result<Self> {
        Ok(Self {
            endpoint: PrivateSocket::open()?,
            hooks: VecDeque::new(),
            frame_timeout: Arc::new(crate::wake::Wake::new()?),
            alarm: None,
            pending: Pending::default(),
            deadline,
        })
    }
}

/// A listener and the directory this effect owns until its last use.
pub(crate) struct PrivateSocket {
    pub(crate) listener: UnixListener,
    pub(crate) path: PathBuf,
    folder: std::sync::Arc<SocketDirectory>,
}
impl PrivateSocket {
    pub(crate) fn open() -> io::Result<Self> {
        let mut random = [0u8; 16];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let name: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let directory = PathBuf::from("/tmp").join(format!("cp-{name}"));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let directory = fs::canonicalize(directory)?;
        let metadata = fs::symlink_metadata(&directory)?;
        let path = directory.join("h");
        let listener = match UnixListener::bind(&path) {
            Ok(listener) => listener,
            Err(error) => {
                let _ = fs::remove_dir(directory);
                return Err(error);
            }
        };
        let socket = Self {
            listener,
            path,
            folder: std::sync::Arc::new(SocketDirectory {
                path: directory,
                identity: (metadata.dev(), metadata.ino()),
            }),
        };
        socket.listener.set_nonblocking(true)?;
        Ok(socket)
    }
}
impl PrivateSocket {
    pub(crate) fn sibling(&self, name: &str) -> io::Result<Self> {
        let path = self.folder.path.join(name);
        let listener = UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            path,
            folder: self.folder.clone(),
        })
    }
}
struct SocketDirectory {
    path: PathBuf,
    identity: (u64, u64),
}
impl Drop for SocketDirectory {
    fn drop(&mut self) {
        let folder = &self.path;
        if fs::symlink_metadata(folder)
            .is_ok_and(|m| m.is_dir() && (m.dev(), m.ino()) == self.identity)
        {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// Internal daemon subcommand: the hook's JSON travels only to its own effect.
pub(crate) fn relay(path: &std::ffi::OsStr, connect_after_input: bool) -> io::Result<i32> {
    let (mut socket, request) = if connect_after_input {
        let mut input = Vec::new();
        io::stdin().lock().read_to_end(&mut input)?;
        if input.is_empty() {
            return Ok(0);
        }
        let socket = UnixStream::connect(path)?;
        let request: serde_json::Value = serde_json::from_slice(&input)?;
        (socket, request)
    } else {
        let socket = UnixStream::connect(path)?;
        (socket, serde_json::from_reader(io::stdin().lock())?)
    };
    serde_json::to_writer(&mut socket, &request)?;
    socket.write_all(b"\n")?;
    let reply: serde_json::Value = serde_json::from_reader(socket)?;
    let output = reply
        .get("stdout")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| io::Error::other("invalid hook reply"))?;
    io::stdout().lock().write_all(output.as_bytes())?;
    reply
        .get("exit")
        .and_then(serde_json::Value::as_i64)
        .and_then(|code| i32::try_from(code).ok())
        .ok_or_else(|| io::Error::other("invalid hook exit"))
}

const FRAME_TIMEOUT: Duration = Duration::from_secs(2);

struct Hook {
    read_by: Instant,
    frame: Option<Result<(), EffectFailure>>,
    stream: UnixStream,
    input: Vec<u8>,
    boundary: Boundary,
}

pub(crate) struct Frame {
    pub(crate) stream: UnixStream,
    pub(crate) boundary: Boundary,
    pub(crate) value: Result<serde_json::Value, EffectFailure>,
}

pub(crate) fn reply(stream: &mut UnixStream, stdout: &str, exit: i32) -> Result<(), EffectFailure> {
    stream.set_nonblocking(false).map_err(fault)?;
    serde_json::to_writer(stream, &serde_json::json!({"stdout": stdout, "exit": exit}))
        .map_err(|_| EffectFailure::TransportTerminal)
}
pub(crate) fn notice(events: &Events, failure: EffectFailure) -> Result<(), EffectFailure> {
    events
        .send(Ok(HarnessSessionEvent::from_value(
            Value::object([
                ("kind", Value::string("notification")),
                ("reason", Value::string(failure.kind_tag())),
            ])
            .unwrap(),
        )
        .unwrap()))
        .map_err(|_| EffectFailure::TransportTerminal)
}

pub(crate) fn withdrawal(
    input: &mut InputState,
    events: &Events,
    turn: &str,
    clear: bool,
) -> Result<(), EffectFailure> {
    let boundary = input.boundary();
    if clear {
        input.claim_submission(boundary, SubmissionUse::Answer);
    }
    let withdrawal = HarnessSessionEvent::from_value(
        Value::object(
            [
                ("kind", Value::string("progress")),
                ("turn", Value::string(turn)),
                ("part", Value::string("unsupported")),
                ("text", Value::string("control_cancel_request")),
            ]
            .into_iter()
            .chain(
                boundary
                    .written_keys
                    .filter(|_| clear)
                    .map(|keys| ("keys_through", Value::UInt(keys))),
            ),
        )
        .unwrap(),
    )
    .unwrap();
    input.send(
        Ok(withdrawal),
        clear.then_some(boundary.window_through),
        events,
    )
}

#[derive(Default)]
pub(crate) struct Pending {
    permissions: BTreeMap<String, (UnixStream, String, bool)>,
    prompts: Vec<UnixStream>,
}
impl Pending {
    pub(crate) fn hold_permission(
        &mut self,
        request: String,
        stream: UnixStream,
        turn: String,
        clear: bool,
    ) {
        self.permissions.insert(request, (stream, turn, clear));
    }
    pub(crate) fn withdraw(&mut self, request: &str) -> Option<(UnixStream, String, bool)> {
        self.permissions.remove(request)
    }
    pub(crate) fn take_permission(&mut self, request: &str) -> Result<UnixStream, EffectFailure> {
        self.withdraw(request)
            .map(|(stream, _, _)| stream)
            .ok_or(EffectFailure::HarnessRefused)
    }
    pub(crate) fn hold_prompt(&mut self, stream: UnixStream) {
        self.prompts.push(stream);
    }
    pub(crate) fn release_prompts(&mut self, output: &str) -> Result<(), EffectFailure> {
        let mut released = Ok(());
        for mut stream in std::mem::take(&mut self.prompts) {
            released = released.and(reply(&mut stream, output, 0));
        }
        released
    }
}

fn withdrawn(stream: &mut UnixStream, flags: PollFlags) -> Result<bool, EffectFailure> {
    if flags.is_empty() {
        return Ok(false);
    }
    match stream.read(&mut [0; 1]) {
        Ok(0) => Ok(true),
        Ok(_) => Err(EffectFailure::TransportTerminal),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(fault(error)),
    }
}

impl Socket {
    pub(crate) fn descriptors(&self) -> Vec<PollFd<'_>> {
        let mut descriptors = vec![PollFd::new(
            self.endpoint.listener.as_fd(),
            PollFlags::POLLIN,
        )];
        descriptors.push(PollFd::new(self.frame_timeout.as_fd(), PollFlags::POLLIN));
        descriptors.extend(
            self.hooks
                .iter()
                .filter(|hook| hook.frame.is_none())
                .map(|hook| PollFd::new(hook.stream.as_fd(), PollFlags::POLLIN)),
        );
        descriptors.extend(
            self.pending
                .permissions
                .values()
                .map(|(stream, _, _)| PollFd::new(stream.as_fd(), PollFlags::POLLIN)),
        );
        descriptors.extend(
            self.pending
                .prompts
                .iter()
                .map(|stream| PollFd::new(stream.as_fd(), PollFlags::POLLIN)),
        );
        descriptors
    }

    pub(crate) fn before_io(
        &mut self,
        ready: &[PollFlags],
        mut permission_withdrawn: impl FnMut(&str, bool) -> Result<(), EffectFailure>,
    ) -> Result<(), EffectFailure> {
        let Pending {
            prompts,
            permissions,
        } = &mut self.pending;
        let reading = self
            .hooks
            .iter()
            .filter(|hook| hook.frame.is_none())
            .count();
        let pending = &ready[2 + reading..];
        let held = &pending[permissions.len()..];
        for index in (0..prompts.len()).rev() {
            if withdrawn(&mut prompts[index], held[index])? {
                prompts.swap_remove(index);
            }
        }
        let mut closed = Vec::new();
        for ((request, (stream, turn, clear)), flags) in permissions.iter_mut().zip(pending) {
            if withdrawn(stream, *flags)? {
                closed.push(request.clone());
                permission_withdrawn(turn, *clear)?;
            }
        }
        for request in closed {
            permissions.remove(&request);
        }
        Ok(())
    }

    pub(crate) fn receive(
        &mut self,
        ready: &[PollFlags],
        input: &mut InputState,
        events: &Events,
        mut receive: impl FnMut(Frame, &mut Pending, &mut InputState) -> Result<(), EffectFailure>,
    ) -> Result<(), EffectFailure> {
        if !ready[1].is_empty() {
            self.frame_timeout.drain();
        }
        let now = Instant::now();
        let reading = self.hooks.iter_mut().filter(|hook| hook.frame.is_none());
        for (hook, flags) in reading.zip(&ready[2..]) {
            if !flags.is_empty() {
                let mut bytes = [0; 8192];
                hook.frame = match hook.stream.read(&mut bytes) {
                    Ok(0) => Some(Err(EffectFailure::TransportTerminal)),
                    Ok(length) => {
                        hook.input.extend_from_slice(&bytes[..length]);
                        hook.input.ends_with(b"\n").then_some(Ok(()))
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => None,
                    Err(error) => Some(Err(fault(error))),
                };
            }
            if hook.frame.is_none() && now >= hook.read_by {
                hook.frame = Some(Err(fault(io::ErrorKind::TimedOut.into())));
            }
        }
        while self.hooks.front().is_some_and(|hook| hook.frame.is_some()) {
            let hook = self.hooks.pop_front().expect("completed hook");
            match hook.frame.expect("completed frame") {
                Ok(()) => {
                    let value = serde_json::from_slice(&hook.input).map_err(|_| invalid());
                    receive(
                        Frame {
                            stream: hook.stream,
                            boundary: hook.boundary,
                            value,
                        },
                        &mut self.pending,
                        input,
                    )?;
                }
                Err(failure) => notice(events, failure)?,
            }
            if let Some(alarm) = self.alarm.take() {
                alarm.abort();
            }
        }
        if ready[0].contains(PollFlags::POLLIN) {
            loop {
                match self.endpoint.listener.accept() {
                    Ok((stream, _)) => {
                        stream.set_nonblocking(true).map_err(fault)?;
                        self.hooks.push_back(Hook {
                            read_by: Instant::now() + FRAME_TIMEOUT,
                            frame: None,
                            stream,
                            input: Vec::new(),
                            boundary: input.boundary(),
                        });
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(fault(error)),
                }
            }
        }
        if self.alarm.is_none()
            && let Some(first) = self.hooks.front()
        {
            let wake = self.frame_timeout.clone();
            let at = first.read_by;
            self.alarm = Some(tokio::spawn(async move {
                tokio::time::sleep_until(at.into()).await;
                wake.notify();
            }));
        }
        Ok(())
    }
}
