//! One bridge's child and its control-socket hands. No process-wide advertisement owner.
//!
//! Both ends run the same executable. Messages reuse the canonical Value frame
//! (`u16be` version, `u32be` length, Value); they are not a public wire or journal.
use super::{
    ClaudeMessage, invalid,
    socket::{ClaudeSocketConfig, process_start, verify_peer_uid},
};
use crate::diagnostics::Diagnostics;
use circular_core::{Ceilings, Value, decode_frame, encode_frame};
use circular_runtime::PeerFailureKind;
use std::{
    ffi::OsString,
    io::{self, Read, Write},
    os::fd::AsFd,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{FileTypeExt, MetadataExt},
        net::UnixStream,
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, mpsc},
    task::Waker,
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[path = "helper_server.rs"]
mod server;

pub(crate) const DEFAULT_DETACH_GRACE: Duration = Duration::from_secs(30);

const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);

fn configure_control(stream: &UnixStream) -> io::Result<()> {
    verify_peer_uid(stream)?;
    stream.set_read_timeout(Some(CONTROL_TIMEOUT))?;
    stream.set_write_timeout(Some(CONTROL_TIMEOUT))
}

fn read_control(stream: &mut UnixStream) -> io::Result<Option<Value>> {
    crate::wake::wait_readable_until(&[stream.as_fd()], None)?;
    read_value(stream)
}

fn connect_control(path: &Path) -> io::Result<UnixStream> {
    let uid = nix::unistd::geteuid().as_raw();
    let parent = path
        .parent()
        .ok_or_else(|| invalid("helper control directory"))?;
    let directory = std::fs::symlink_metadata(parent)?;
    let socket = std::fs::symlink_metadata(path)?;
    if !directory.is_dir()
        || directory.uid() != uid
        || directory.mode() & 0o077 != 0
        || !socket.file_type().is_socket()
        || socket.uid() != uid
        || std::fs::canonicalize(parent)? != parent
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "invalid helper control socket ownership or type",
        ));
    }
    let stream = UnixStream::connect(path)?;
    configure_control(&stream)?;
    Ok(stream)
}

const CEILINGS: Ceilings = Ceilings::UNBOUNDED;

fn write_value(output: &mut impl Write, value: &Value) -> io::Result<()> {
    let frame = encode_frame(value, CEILINGS).map_err(io::Error::other)?;
    output.write_all(&frame)?;
    output.flush()
}

fn read_value(input: &mut impl Read) -> io::Result<Option<Value>> {
    let mut header = [0; 6];
    if input.read(&mut header[..1])? == 0 {
        return Ok(None);
    }
    input.read_exact(&mut header[1..])?;
    let length = u32::from_be_bytes(header[2..].try_into().expect("frame length")) as usize;
    let mut frame = Vec::from(header);
    frame.resize(header.len() + length, 0);
    input.read_exact(&mut frame[header.len()..])?;
    decode_frame(&frame, CEILINGS)
        .map(Some)
        .map_err(io::Error::other)
}

fn array(value: &Value) -> io::Result<&[Value]> {
    value
        .as_array()
        .ok_or_else(|| invalid("expected an array from the Claude helper"))
}
fn text(value: &Value) -> io::Result<&str> {
    value
        .as_str()
        .ok_or_else(|| invalid("expected text from the Claude helper"))
}
fn integer(value: &Value) -> io::Result<i64> {
    value
        .as_int()
        .ok_or_else(|| invalid("expected an integer from the Claude helper"))
}
fn unsigned(value: &Value) -> io::Result<u64> {
    match value {
        Value::UInt(n) => Ok(*n),
        _ => Err(invalid(
            "expected an unsigned integer from the Claude helper",
        )),
    }
}
fn message(kind: &str, fields: impl IntoIterator<Item = Value>) -> Value {
    Value::array(std::iter::once(Value::string(kind)).chain(fields))
}

#[derive(Default)]
struct Notification {
    waker: Option<Waker>,
    ready: bool,
    failed: bool,
    closing: bool,
}
impl Notification {
    fn wake(&mut self) {
        self.ready = true;
        if let Some(waker) = &self.waker {
            waker.wake_by_ref();
        }
    }
}

pub(super) struct Helper {
    pid: u32,
    proc_start: String,
    control_path: PathBuf,
    child: Option<Child>,
    stream: Option<UnixStream>,
    replies: mpsc::Receiver<Value>,
    notification: Arc<Mutex<Notification>>,
    reader: Option<JoinHandle<()>>,
    stderr: Option<JoinHandle<()>>,
    diagnostics: Diagnostics,
    closed: bool,
}

impl Helper {
    fn connect_client(
        pid: u32,
        proc_start: String,
        control_path: PathBuf,
        mut child: Option<Child>,
        stderr: Option<JoinHandle<()>>,
        diagnostics: Diagnostics,
        waker: Option<Waker>,
    ) -> io::Result<Self> {
        let abort_child = |child: &mut Option<Child>| {
            if let Some(mut running) = child.take() {
                let _ = running.kill();
                let _ = running.wait();
            }
        };
        let stream = match connect_control(&control_path) {
            Ok(stream) => stream,
            Err(error) => {
                abort_child(&mut child);
                return Err(error);
            }
        };
        let reader_stream = match stream.try_clone() {
            Ok(cloned) => cloned,
            Err(error) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
                abort_child(&mut child);
                return Err(error);
            }
        };
        let (reply, replies) = mpsc::channel();
        let notification = Arc::new(Mutex::new(Notification {
            waker,
            ..Default::default()
        }));
        let reader_notification = notification.clone();
        let output = diagnostics.clone();
        let reader = match std::thread::Builder::new()
            .name("claude-peer-replies".into())
            .spawn(move || {
                let mut input = reader_stream;
                let failure = loop {
                    match read_control(&mut input) {
                        Ok(Some(value)) if value == message("ready", []) => {
                            reader_notification
                                .lock()
                                .expect("helper notification")
                                .wake();
                        }
                        Ok(Some(value)) => {
                            if reply.send(value).is_err() {
                                break "reply receiver closed".to_owned();
                            }
                        }
                        Ok(None) => break "control socket EOF".to_owned(),
                        Err(error) => break error.to_string(),
                    }
                };
                let mut state = reader_notification.lock().expect("helper notification");
                if !state.closing {
                    state.failed = true;
                    state.wake();
                    output.send(format!(
                        "peer_adapter_unavailable: Claude helper: {failure}"
                    ));
                }
            }) {
            Ok(reader) => reader,
            Err(error) => {
                let _ = stream.shutdown(std::net::Shutdown::Both);
                abort_child(&mut child);
                return Err(error);
            }
        };
        Ok(Self {
            pid,
            proc_start,
            control_path,
            child,
            stream: Some(stream),
            replies,
            notification,
            reader: Some(reader),
            stderr,
            diagnostics,
            closed: false,
        })
    }

    /// `stderr` collects the helper's stderr into the binding's root output, apart from
    /// the reply reader below.
    pub(super) fn spawn(
        executable: &Path,
        config: &ClaudeSocketConfig,
        state_dir: Option<&Path>,
        grace: Duration,
        diagnostics: Diagnostics,
        stderr: &crate::diagnostics::StderrCollector,
        waker: Option<Waker>,
    ) -> Result<Self, PeerFailureKind> {
        let start = || -> io::Result<Self> {
            let mut command = Command::new(executable);
            crate::direct_effect::explicit_child_environment(&mut command);
            command.process_group(0);
            let grace_ms = u64::try_from(grace.as_millis()).unwrap_or(u64::MAX);
            let mut child = command
                .arg("__claude-peer")
                .arg(grace_ms.to_string())
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            let mut stdout = child.stdout.take().expect("piped helper stdout");
            let helper_stderr = child.stderr.take().expect("piped helper stderr");
            let stderr_handle = match stderr.collect(helper_stderr) {
                Ok(handle) => Some(handle),
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            };
            let boot = match read_value(&mut stdout) {
                Ok(Some(value)) => value,
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(invalid("Claude helper exited before boot"));
                }
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            };
            drop(stdout);
            let parsed = (|| -> io::Result<(u32, String, PathBuf)> {
                let [tag, pid, proc_start, control] = array(&boot)? else {
                    return Err(invalid("invalid Claude helper boot frame"));
                };
                if text(tag)? != "boot" {
                    return Err(invalid("unexpected Claude helper boot tag"));
                }
                let pid = u32::try_from(unsigned(pid)?).map_err(|_| invalid("helper PID"))?;
                let proc_start = text(proc_start)?.to_owned();
                let control = control
                    .as_bytes()
                    .ok_or_else(|| invalid("helper control socket path"))?;
                Ok((
                    pid,
                    proc_start,
                    PathBuf::from(OsString::from_vec(control.to_vec())),
                ))
            })();
            let (pid, proc_start, control_path) = match parsed {
                Ok(parsed) => parsed,
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error);
                }
            };
            match Self::connect_client(
                pid,
                proc_start,
                control_path,
                Some(child),
                stderr_handle,
                diagnostics.clone(),
                waker,
            ) {
                Ok(helper) => Ok(helper),
                Err(error) => Err(error),
            }
        };
        let mut helper = start().map_err(|error| {
            diagnostics.send(format!(
                "peer_adapter_unavailable: start Claude helper: {error}"
            ));
            PeerFailureKind::AdapterUnavailable
        })?;
        let state_val = match state_dir {
            Some(dir) => Value::bytes(dir.as_os_str().as_bytes()),
            None => Value::Null,
        };
        if let Err(failure) = helper.request(
            "open",
            [
                Value::bytes(config.sessions_dir.as_os_str().as_bytes()),
                Value::bytes(config.socket_dir.as_os_str().as_bytes()),
                Value::string(&config.display_name),
                Value::string(&config.from_mode),
                state_val,
            ],
        ) {
            let _ = helper.close();
            return Err(failure);
        }
        Ok(helper)
    }

    /// Reattach to a detached helper whose PID, process start, and config still match its recorded lease.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn reattach(
        pid: u32,
        proc_start: &str,
        control_path: &Path,
        config: &ClaudeSocketConfig,
        state_dir: Option<&Path>,
        name: &str,
        capacity: usize,
        durable: Option<circular_runtime::PeerCursor>,
        diagnostics: Diagnostics,
        waker: Option<Waker>,
    ) -> Result<(Self, PathBuf), PeerFailureKind> {
        if process_start(pid).ok().as_deref() != Some(proc_start) {
            diagnostics.send(
                "claude_reattach_pid_mismatch: recorded helper process is gone or was replaced"
                    .into(),
            );
            return Err(PeerFailureKind::AdapterUnavailable);
        }
        let capacity = i64::try_from(capacity).map_err(|_| PeerFailureKind::AdapterUnavailable)?;
        let mut helper = Self::connect_client(
            pid,
            proc_start.to_owned(),
            control_path.to_path_buf(),
            None,
            None,
            diagnostics.clone(),
            waker,
        )
        .map_err(|error| {
            diagnostics.send(format!("claude_reattach_connect_failed: {error}"));
            PeerFailureKind::AdapterUnavailable
        })?;
        let state_val = match state_dir {
            Some(dir) => Value::bytes(dir.as_os_str().as_bytes()),
            None => Value::Null,
        };
        let value = match helper.request(
            "reattach",
            [
                Value::string(name),
                Value::Int(capacity),
                Value::bytes(config.sessions_dir.as_os_str().as_bytes()),
                Value::bytes(config.socket_dir.as_os_str().as_bytes()),
                Value::string(&config.display_name),
                Value::string(&config.from_mode),
                state_val,
                durable.map_or(Value::Null, |cursor| Value::UInt(cursor.get())),
            ],
        ) {
            Ok(value) => value,
            Err(failure) => {
                diagnostics.send(format!("claude_reattach_rejected: {}", failure.as_str()));
                return Err(failure);
            }
        };
        let socket = PathBuf::from(text(&value).map_err(|error| helper.fail(error))?);
        Ok((helper, socket))
    }

    /// Best-effort shutdown when a recorded helper will not be resumed (for example on name or config change).
    pub(super) fn close_detached(
        pid: u32,
        proc_start: &str,
        control_path: &Path,
        diagnostics: Diagnostics,
    ) {
        if process_start(pid).ok().as_deref() != Some(proc_start) {
            return;
        }
        if let Ok(mut helper) = Self::connect_client(
            pid,
            proc_start.to_owned(),
            control_path.to_path_buf(),
            None,
            None,
            diagnostics,
            None,
        ) {
            let _ = helper.terminate();
        }
    }

    pub(super) fn pid(&self) -> u32 {
        self.pid
    }

    pub(super) fn proc_start(&self) -> &str {
        &self.proc_start
    }

    pub(super) fn control_path(&self) -> &Path {
        &self.control_path
    }

    pub(super) fn set_waker(&self, waker: Waker) {
        let mut state = self.notification.lock().expect("helper notification");
        state.waker = Some(waker);
        if state.ready || state.failed {
            state.wake();
        }
    }

    fn fail(&self, detail: impl std::fmt::Display) -> PeerFailureKind {
        let mut state = self.notification.lock().expect("helper notification");
        state.failed = true;
        state.wake();
        self.diagnostics
            .send(format!("peer_adapter_unavailable: Claude helper: {detail}"));
        PeerFailureKind::AdapterUnavailable
    }

    fn request(
        &mut self,
        kind: &str,
        fields: impl IntoIterator<Item = Value>,
    ) -> Result<Value, PeerFailureKind> {
        if self
            .notification
            .lock()
            .expect("helper notification")
            .failed
        {
            return Err(PeerFailureKind::AdapterUnavailable);
        }
        let stream = self
            .stream
            .as_mut()
            .ok_or(PeerFailureKind::AdapterUnavailable)?;
        write_value(stream, &message(kind, fields)).map_err(|error| self.fail(error))?;
        let reply = self
            .replies
            .recv_timeout(CONTROL_TIMEOUT)
            .map_err(|error| self.fail(error))?;
        match reply.as_array() {
            Some([tag, value]) if tag.as_str() == Some("ok") => Ok(value.clone()),
            Some([tag, code]) if tag.as_str() == Some("error") => {
                let code = code
                    .as_int()
                    .and_then(|code| u8::try_from(code).ok())
                    .and_then(PeerFailureKind::from_tag)
                    .ok_or_else(|| self.fail("invalid error reply"))?;
                Err(code)
            }
            _ => Err(self.fail("invalid reply")),
        }
    }

    pub(super) fn advertise(
        &mut self,
        name: &str,
        capacity: usize,
    ) -> Result<PathBuf, PeerFailureKind> {
        let capacity = i64::try_from(capacity).map_err(|error| self.fail(error))?;
        let value = self.request("advertise", [Value::string(name), Value::Int(capacity)])?;
        Ok(PathBuf::from(
            text(&value).map_err(|error| self.fail(error))?,
        ))
    }

    pub(super) fn resume_submissions(
        &mut self,
        resume: &circular_runtime::BindResume,
        stamp: u64,
    ) -> Result<(), PeerFailureKind> {
        self.request(
            "submissions",
            [
                Value::UInt(stamp),
                Value::array(
                    resume
                        .submissions
                        .keys()
                        .map(|id| Value::bytes(id.as_bytes())),
                ),
            ],
        )
        .map(|_| ())
    }

    pub(super) fn send(
        control: &Path,
        socket: &Path,
        request: &circular_runtime::SendRequest,
        diagnostics: &Diagnostics,
    ) -> Result<(String, u64), PeerFailureKind> {
        let communicate = || -> io::Result<Value> {
            let mut stream = connect_control(&control.with_file_name("s"))?;
            stream.set_read_timeout(Some(server::LINE_TIMEOUT + CONTROL_TIMEOUT))?;
            write_value(
                &mut stream,
                &Value::array([
                    Value::bytes(socket.as_os_str().as_bytes()),
                    Value::bytes(request.message().as_bytes()),
                    Value::string(request.body().as_str()),
                ]),
            )?;
            read_value(&mut stream)?.ok_or_else(|| invalid("send connection closed before receipt"))
        };
        let reply = communicate().map_err(|error| {
            diagnostics.send(format!("claude_send_failed: {error}"));
            PeerFailureKind::AdapterUnavailable
        })?;
        match reply.as_array() {
            Some([tag, value]) if tag.as_str() == Some("ok") => {
                let Some([id, Value::UInt(stamp)]) = value.as_array() else {
                    return Err(PeerFailureKind::SubmissionUnknown);
                };
                text(id)
                    .map(|id| (id.to_owned(), *stamp))
                    .map_err(|_| PeerFailureKind::SubmissionUnknown)
            }
            Some([tag, code]) if tag.as_str() == Some("error") => Err(code
                .as_int()
                .and_then(|code| u8::try_from(code).ok())
                .and_then(PeerFailureKind::from_tag)
                .unwrap_or(PeerFailureKind::SubmissionUnknown)),
            _ => Err(PeerFailureKind::SubmissionUnknown),
        }
    }

    pub(super) fn receive(
        &mut self,
    ) -> Result<Vec<(i64, Result<ClaudeMessage, String>)>, PeerFailureKind> {
        self.notification.lock().expect("helper notification").ready = false;
        let value = self.request("receive", [])?;
        let decode = || -> io::Result<Vec<_>> {
            array(&value)?
                .iter()
                .map(|event| {
                    let [id, line] = array(event)? else {
                        return Err(invalid("invalid inbound data from the helper"));
                    };
                    let line = match array(line)? {
                        [id, from, name, mode, body] => Ok(ClaudeMessage {
                            provider_id: text(id)?.to_owned(),
                            from: text(from)?.to_owned(),
                            from_name: text(name)?.to_owned(),
                            from_mode: text(mode)?.to_owned(),
                            body: text(body)?.to_owned(),
                        }),
                        [error] => Err(text(error)?.to_owned()),
                        _ => return Err(invalid("invalid inbound line from the helper")),
                    };
                    Ok((integer(id)?, line))
                })
                .collect()
        };
        decode().map_err(|error| self.fail(error))
    }

    pub(super) fn acknowledge(&mut self, id: i64) -> Result<(), PeerFailureKind> {
        self.request("ack", [Value::Int(id)]).map(|_| ())
    }

    pub(super) fn stop_accepting(&mut self) -> Result<usize, PeerFailureKind> {
        let value = self.request("stop_accepting", [])?;
        integer(&value)
            .and_then(|count| usize::try_from(count).map_err(io::Error::other))
            .map_err(|error| self.fail(error))
    }

    pub(super) fn close(&mut self) -> Result<u64, PeerFailureKind> {
        let value = self.shutdown_with("close")?;
        unsigned(&value).map_err(|error| self.fail(error))
    }

    pub(super) fn terminate(&mut self) -> Result<(), PeerFailureKind> {
        self.shutdown_with("terminate").map(|_| ())
    }

    fn shutdown_with(&mut self, command: &str) -> Result<Value, PeerFailureKind> {
        self.notification
            .lock()
            .expect("helper notification")
            .closing = true;
        let response = self.request(command, []);
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        let value = response?;
        self.reap_closed().map_err(|error| self.fail(error))?;
        Ok(value)
    }

    fn reap_closed(&mut self) -> io::Result<()> {
        if self.closed {
            return Ok(());
        }
        self.closed = true;
        let mut result = Ok(());
        if let Some(mut child) = self.child.take() {
            let status = child.wait()?;
            if !status.success() {
                result = Err(io::Error::other(format!("helper exited with {status}")));
            }
        }
        for worker in [&mut self.reader, &mut self.stderr] {
            if let Some(worker) = worker.take() {
                let joined = worker
                    .join()
                    .map_err(|_| io::Error::other("helper collector panicked"));
                result = result.and(joined);
            }
        }
        if self.child.is_none() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while process_start(self.pid).ok().as_deref() == Some(self.proc_start.as_str())
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        result
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.notification
            .lock()
            .expect("helper notification")
            .closing = true;
        if let Some(stream) = self.stream.take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if !self.closed
            && let Some(mut child) = self.child.take()
        {
            let _ = std::thread::Builder::new()
                .name("claude-peer-reap".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

/// Return before daemon state acquisition; this branch opens no System.
pub fn dispatch(arguments: &[std::ffi::OsString]) -> Option<std::process::ExitCode> {
    if arguments
        .first()
        .is_none_or(|argument| argument != "__claude-peer")
    {
        return None;
    }
    let grace = match arguments {
        [_] => Some(DEFAULT_DETACH_GRACE),
        [_, millis] => millis
            .to_str()
            .and_then(|value| value.parse::<u64>().ok())
            .map(Duration::from_millis),
        _ => None,
    };
    let Some(grace) = grace else {
        return Some(std::process::ExitCode::FAILURE);
    };
    Some(match server::run(grace) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(
                io::stderr(),
                "peer_adapter_unavailable: Claude helper: {error}"
            );
            std::process::ExitCode::FAILURE
        }
    })
}
