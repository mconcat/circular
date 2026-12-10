//! Per-actor loopback HTTP webhook receiver owned by a `webhook` source actor.
//!
//! Request bodies are carried as raw UTF-8 strings on `{ body: String }` without
//! pre-parsing JSON so downstream `parse` combinators own decoding inside the graph.

use crate::activation_detail::{RegistrationFailure, source};
use circular_actors::webhook::WebhookConfig;
#[cfg(test)]
use circular_core::Value;
use circular_runtime::ExternalOrigin;
use std::collections::{BTreeMap, btree_map::Entry};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use subtle::{Choice, ConstantTimeEq};

const MAX_HEADER_BYTES: usize = 16 * 1024;
const MAX_BODY_BYTES: usize = circular_core::MAX_TEXT_BODY_BYTES;
const MAX_IN_FLIGHT_CONNECTIONS: usize = 32;
const IO_DEADLINE: Duration = Duration::from_secs(5);
const REQUEST_DEADLINE: Duration = Duration::from_secs(30);

/// Source of secret material consulted at execution or ingress time without
/// requiring a static `[secrets]` section or daemon restart when files are added.
#[derive(Clone, Default)]
pub enum SecretSource {
    #[default]
    None,
    SecretsRoot(PathBuf),
    Preloaded(Arc<crate::SecretVault>),
}

impl PartialEq for SecretSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::None, Self::None) => true,
            (Self::SecretsRoot(a), Self::SecretsRoot(b)) => a == b,
            (Self::Preloaded(a), Self::Preloaded(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for SecretSource {}

impl std::fmt::Debug for SecretSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => f.write_str("SecretSource::None"),
            Self::SecretsRoot(root) => f
                .debug_tuple("SecretSource::SecretsRoot")
                .field(root)
                .finish(),
            Self::Preloaded(vault) => f
                .debug_struct("SecretSource::Preloaded")
                .field("entries", &vault.len())
                .finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BearerCheck {
    Authorized,
    Unauthorized,
    SecretUnavailable,
}

impl SecretSource {
    pub fn load_vault(
        &self,
    ) -> Result<Option<Arc<crate::SecretVault>>, engine_secrets::SecretVaultError> {
        match self {
            Self::None => Ok(None),
            Self::SecretsRoot(root) => {
                crate::SecretVault::load_optional(root).map(|vault| vault.map(Arc::new))
            }
            Self::Preloaded(vault) => Ok(Some(Arc::clone(vault))),
        }
    }

    pub(crate) fn read_secret(&self, name: &str) -> Option<Arc<crate::SecretVault>> {
        match self {
            Self::None => None,
            Self::SecretsRoot(root) => crate::SecretVault::read_secret(root, name)
                .ok()
                .map(Arc::new),
            Self::Preloaded(vault) => Some(Arc::clone(vault)),
        }
    }

    #[must_use]
    pub fn check_bearer(&self, resource: &str, presented: Option<&str>) -> BearerCheck {
        let Some(vault) = self.read_secret(resource) else {
            return BearerCheck::SecretUnavailable;
        };
        let Some(expected) =
            engine_secrets::engine_integration::vault_action_material(&vault, resource)
        else {
            return BearerCheck::SecretUnavailable;
        };
        let Some(presented) = presented else {
            return BearerCheck::Unauthorized;
        };
        if constant_time_token_eq(expected, presented.as_bytes()) {
            BearerCheck::Authorized
        } else {
            BearerCheck::Unauthorized
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WebhookDelivery {
    Accepted,
    NotAccepting,
    Failed,
}

#[derive(Clone, Copy)]
struct RequestTimeouts {
    io: Duration,
    request: Duration,
}

struct InFlightGuard(Arc<AtomicUsize>);

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

fn accept_is_transient(error: &std::io::Error) -> bool {
    matches!(
        error.kind(),
        std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionAborted
    ) || matches!(
        error.raw_os_error(),
        Some(nix::libc::EMFILE | nix::libc::ENFILE | nix::libc::ENOBUFS)
    )
}

pub struct WebhookMount {
    address: SocketAddr,
    paused: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    shutdown_wake: Arc<crate::wake::Wake>,
    worker: Option<JoinHandle<()>>,
}

impl WebhookMount {
    #[cfg(test)]
    pub(crate) fn activate(
        config: &Value,
        secrets: SecretSource,
        paused: bool,
        delivery: impl Fn(String, ExternalOrigin) -> WebhookDelivery + Send + Sync + 'static,
        fallen: impl Fn(RegistrationFailure) + Send + Sync + 'static,
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> Result<Self, RegistrationFailure> {
        let parsed = WebhookConfig::from_value(config).map_err(|error| {
            RegistrationFailure::new(source::LISTEN_REJECTED, format!("ConfigRejected: {error}"))
        })?;
        Self::activate_granted(
            parsed.listen(),
            &parsed,
            secrets,
            paused,
            delivery,
            fallen,
            diagnostics,
        )
    }

    pub(crate) fn activate_granted(
        listen_addr: SocketAddr,
        config: &WebhookConfig,
        secrets: SecretSource,
        paused: bool,
        delivery: impl Fn(String, ExternalOrigin) -> WebhookDelivery + Send + Sync + 'static,
        fallen: impl Fn(RegistrationFailure) + Send + Sync + 'static,
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> Result<Self, RegistrationFailure> {
        let listener = TcpListener::bind(listen_addr).map_err(|error| {
            RegistrationFailure::new(
                source::LISTEN_REJECTED,
                format!("cannot bind webhook listener {listen_addr}: {error}"),
            )
        })?;
        listener.set_nonblocking(true).map_err(|error| {
            RegistrationFailure::new(
                source::LISTEN_REJECTED,
                format!("cannot configure webhook listener {listen_addr}: {error}"),
            )
        })?;
        let address = listener.local_addr().map_err(|error| {
            RegistrationFailure::new(
                source::LISTEN_REJECTED,
                format!("cannot inspect webhook listener address: {error}"),
            )
        })?;
        let shutdown_wake = Arc::new(crate::wake::Wake::new().map_err(|error| {
            RegistrationFailure::new(
                source::RECEIVER_UNSTARTED,
                format!("cannot open webhook shutdown wake: {error}"),
            )
        })?);
        let paused = Arc::new(AtomicBool::new(paused));
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_paused = Arc::clone(&paused);
        let worker_shutdown = Arc::clone(&shutdown);
        let worker_wake = Arc::clone(&shutdown_wake);
        let expected_path: Arc<str> = config.path().into();
        let bearer_secret: Option<Arc<str>> = config.bearer_secret().map(Into::into);
        let delivery = Arc::new(delivery);
        let mut nonce_bytes = [0_u8; 16];
        getrandom::fill(&mut nonce_bytes).expect("OS entropy for webhook listener nonce");
        let nonce_hex: Arc<str> = nonce_bytes
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            .into();

        let worker = std::thread::Builder::new()
            .name("circular-webhook-accept".to_owned())
            .spawn(move || {
                let sequence = Arc::new(AtomicU64::new(1));
                let in_flight = Arc::new(AtomicUsize::new(0));
                let backoff = Arc::new(crate::effect_retry::ReceiverBackoff::default());
                let connections: Mutex<Vec<JoinHandle<()>>> = Mutex::new(Vec::new());

                while !worker_shutdown.load(Ordering::Acquire) {
                    {
                        let mut active = connections.lock().expect("webhook connection handles");
                        active.retain(|handle| !handle.is_finished());
                    }
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            let mut current = in_flight.load(Ordering::Relaxed);
                            let reserved = loop {
                                if current >= MAX_IN_FLIGHT_CONNECTIONS {
                                    break false;
                                }
                                match in_flight.compare_exchange_weak(
                                    current,
                                    current + 1,
                                    Ordering::AcqRel,
                                    Ordering::Relaxed,
                                ) {
                                    Ok(_) => break true,
                                    Err(actual) => current = actual,
                                }
                            };
                            if !reserved {
                                reject_overload(&mut stream, backoff.refused());
                                continue;
                            }
                            if stream.set_nonblocking(true).is_err() {
                                in_flight.fetch_sub(1, Ordering::Release);
                                continue;
                            }
                            let stream_slot = Arc::new(Mutex::new(Some(stream)));
                            let worker_stream = Arc::clone(&stream_slot);
                            let guard = InFlightGuard(Arc::clone(&in_flight));
                            let expected_path = Arc::clone(&expected_path);
                            let bearer_secret = bearer_secret.clone();
                            let secrets = secrets.clone();
                            let paused = Arc::clone(&worker_paused);
                            let shutdown = Arc::clone(&worker_shutdown);
                            let shutdown_wake = Arc::clone(&worker_wake);
                            let nonce_hex = Arc::clone(&nonce_hex);
                            let sequence = Arc::clone(&sequence);
                            let backoff_worker = Arc::clone(&backoff);
                            let delivery = Arc::clone(&delivery);
                            match std::thread::Builder::new()
                                .name("circular-webhook-conn".to_owned())
                                .spawn(move || {
                                    let _guard = guard;
                                    let Some(mut stream) =
                                        worker_stream.lock().expect("webhook stream").take()
                                    else {
                                        return;
                                    };
                                    handle_connection_with_timeouts(
                                        &mut stream,
                                        peer,
                                        &expected_path,
                                        bearer_secret.as_deref(),
                                        &secrets,
                                        &paused,
                                        &shutdown,
                                        &shutdown_wake,
                                        &nonce_hex,
                                        &sequence,
                                        RequestTimeouts {
                                            io: IO_DEADLINE,
                                            request: REQUEST_DEADLINE,
                                        },
                                        &backoff_worker,
                                        &*delivery,
                                    );
                                }) {
                                Ok(handle) => {
                                    connections
                                        .lock()
                                        .expect("webhook connection handles")
                                        .push(handle);
                                }
                                Err(_) => {
                                    if let Some(mut stream) =
                                        stream_slot.lock().expect("webhook stream").take()
                                    {
                                        reject_overload(&mut stream, backoff.refused());
                                    }
                                }
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            if worker_shutdown.load(Ordering::Acquire) {
                                break;
                            }
                            worker_wake.drain();
                            if worker_shutdown.load(Ordering::Acquire) {
                                worker_wake.notify();
                                break;
                            }
                            if crate::wake::wait_readable(&[listener.as_fd(), worker_wake.as_fd()])
                                .is_err()
                            {
                                fallen(RegistrationFailure::new(
                                    source::RECEIVER_WAIT_FAILED,
                                    "webhook listener readability wait failed",
                                ));
                                break;
                            }
                        }
                        Err(error) if accept_is_transient(&error) => {
                            diagnostics
                                .send(format!("circular-kernel: webhook accept waits: {error}"));
                            if worker_shutdown.load(Ordering::Acquire) {
                                break;
                            }
                            worker_wake.drain();
                            if worker_shutdown.load(Ordering::Acquire) {
                                worker_wake.notify();
                                break;
                            }
                            if crate::wake::wait_readable(&[listener.as_fd(), worker_wake.as_fd()])
                                .is_err()
                            {
                                fallen(RegistrationFailure::new(
                                    source::RECEIVER_WAIT_FAILED,
                                    "webhook listener readability wait failed",
                                ));
                                break;
                            }
                        }
                        Err(error) => {
                            let message = format!(
                                "circular-kernel: webhook listener stopped accepting: {error}"
                            );
                            diagnostics.send(message.clone());
                            fallen(RegistrationFailure::new(
                                source::RECEIVER_ACCEPT_FAILED,
                                message,
                            ));
                            break;
                        }
                    }
                }

                drop(listener);
                worker_shutdown.store(true, Ordering::Release);
                worker_wake.notify();
                let active =
                    std::mem::take(&mut *connections.lock().expect("webhook connection handles"));
                for handle in active {
                    let _ = handle.join();
                }
            })
            .map_err(|error| {
                RegistrationFailure::new(
                    source::RECEIVER_UNSTARTED,
                    format!("webhook accept thread failed to start: {error}"),
                )
            })?;

        Ok(Self {
            address,
            paused,
            shutdown,
            shutdown_wake,
            worker: Some(worker),
        })
    }

    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn pause_input(&self, paused: bool) {
        self.paused.store(paused, Ordering::Release);
    }

    pub fn shutdown(mut self) -> Result<(), String> {
        self.shutdown.store(true, Ordering::Release);
        self.shutdown_wake.notify();
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| "webhook receiver thread panicked".to_owned())?;
        }
        Ok(())
    }
}

impl Drop for WebhookMount {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.shutdown_wake.notify();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_connection_with_timeouts(
    stream: &mut TcpStream,
    peer: SocketAddr,
    expected_path: &str,
    bearer_secret: Option<&str>,
    secrets: &SecretSource,
    paused: &AtomicBool,
    shutdown: &AtomicBool,
    shutdown_wake: &crate::wake::Wake,
    nonce_hex: &str,
    sequence: &AtomicU64,
    timeouts: RequestTimeouts,
    backoff: &crate::effect_retry::ReceiverBackoff,
    delivery: &dyn Fn(String, ExternalOrigin) -> WebhookDelivery,
) {
    let outcome = read_request(
        stream,
        peer,
        expected_path,
        bearer_secret,
        secrets,
        shutdown,
        shutdown_wake,
        nonce_hex,
        sequence,
        timeouts,
    );
    if matches!(outcome, Err(RequestRejection::Shutdown)) {
        return;
    }
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(timeouts.io));
    let _ = stream.set_write_timeout(Some(timeouts.io));
    let request = match outcome {
        Ok(request) => request,
        Err(RequestRejection::Http(status)) => {
            respond_and_close(stream, status, timeouts.io);
            return;
        }
        Err(RequestRejection::Unavailable) => {
            respond_and_close_after(stream, 503, Some(backoff.refused()), timeouts.io);
            return;
        }
        Err(RequestRejection::Shutdown) => return,
    };
    if paused.load(Ordering::Acquire) {
        respond_and_close_after(stream, 503, Some(backoff.refused()), timeouts.io);
        return;
    }
    let origin = ExternalOrigin::try_new(request.idempotency)
        .expect("webhook idempotency origin is non-empty");
    match delivery(request.body, origin) {
        WebhookDelivery::Accepted => {
            backoff.accepted();
            respond_and_close(stream, 202, timeouts.io);
        }
        WebhookDelivery::NotAccepting => {
            respond_and_close_after(stream, 503, Some(backoff.refused()), timeouts.io);
        }
        WebhookDelivery::Failed => {
            respond_and_close(stream, 500, timeouts.io);
        }
    }
}

struct ParsedRequest {
    body: String,
    idempotency: Vec<u8>,
}

#[derive(Debug, Eq, PartialEq)]
enum RequestRejection {
    Http(u16),
    Unavailable,
    Shutdown,
}

impl From<u16> for RequestRejection {
    fn from(status: u16) -> Self {
        Self::Http(status)
    }
}

fn read_some(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    started: Instant,
    timeouts: RequestTimeouts,
    shutdown: &AtomicBool,
    shutdown_wake: &crate::wake::Wake,
) -> Result<usize, RequestRejection> {
    loop {
        if shutdown.load(Ordering::Acquire) {
            return Err(RequestRejection::Shutdown);
        }
        if started.elapsed() >= timeouts.request {
            return Err(RequestRejection::Http(408));
        }
        match stream.read(buffer) {
            Ok(read) => {
                if started.elapsed() >= timeouts.request {
                    return Err(RequestRejection::Http(408));
                }
                return Ok(read);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                let io_limit = Instant::now() + timeouts.io;
                let request_limit = started + timeouts.request;
                let wait_until = io_limit.min(request_limit);
                if crate::wake::wait_readable_until(
                    &[stream.as_fd(), shutdown_wake.as_fd()],
                    Some(wait_until),
                )
                .is_err()
                {
                    return Err(RequestRejection::Http(400));
                }
                if shutdown.load(Ordering::Acquire) {
                    return Err(RequestRejection::Shutdown);
                }
                if started.elapsed() >= timeouts.request {
                    return Err(RequestRejection::Http(408));
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(RequestRejection::Http(400)),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn read_request(
    stream: &mut TcpStream,
    peer: SocketAddr,
    expected_path: &str,
    bearer_secret: Option<&str>,
    secrets: &SecretSource,
    shutdown: &AtomicBool,
    shutdown_wake: &crate::wake::Wake,
    nonce_hex: &str,
    sequence: &AtomicU64,
    timeouts: RequestTimeouts,
) -> Result<ParsedRequest, RequestRejection> {
    let started = Instant::now();
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    let header_end = loop {
        let read = read_some(
            stream,
            &mut buffer,
            started,
            timeouts,
            shutdown,
            shutdown_wake,
        )?;
        if read == 0 {
            return Err(400.into());
        }
        bytes.extend_from_slice(&buffer[..read]);
        if let Some(position) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            if position + 4 > MAX_HEADER_BYTES {
                return Err(431.into());
            }
            break position + 4;
        }
        if bytes.len() > MAX_HEADER_BYTES {
            return Err(431.into());
        }
    };
    let headers = std::str::from_utf8(&bytes[..header_end]).map_err(|_| 400_u16)?;
    let mut lines = headers.split("\r\n");
    let mut request_line = lines.next().ok_or(400_u16)?.split(' ');
    let method = request_line.next().ok_or(400_u16)?;
    let path = request_line.next().ok_or(400_u16)?;
    if !is_token(method)
        || path.is_empty()
        || !path.is_ascii()
        || path.bytes().any(|b| b.is_ascii_control())
        || request_line.next() != Some("HTTP/1.1")
        || request_line.next().is_some()
    {
        return Err(400.into());
    }

    let mut headers = BTreeMap::new();
    for line in lines.filter(|line| !line.is_empty()) {
        let (name, value) = line.split_once(':').ok_or(400_u16)?;
        if !is_token(name) || value.bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            return Err(400.into());
        }
        match headers.entry(name.to_ascii_lowercase()) {
            Entry::Vacant(entry) => {
                entry.insert(value.trim_matches([' ', '\t']));
            }
            Entry::Occupied(_) => return Err(400.into()),
        }
    }
    if !headers.get("host").is_some_and(|host| valid_host(host)) {
        return Err(400.into());
    }
    if method != "POST" {
        return Err(405.into());
    }
    if path != expected_path {
        return Err(404.into());
    }

    if let Some(resource) = bearer_secret {
        let presented = headers
            .get("authorization")
            .and_then(|value| value.strip_prefix("Bearer "));
        match secrets.check_bearer(resource, presented) {
            BearerCheck::Authorized => {}
            BearerCheck::Unauthorized => return Err(401.into()),
            BearerCheck::SecretUnavailable => return Err(RequestRejection::Unavailable),
        }
    }

    if headers.contains_key("transfer-encoding") || headers.contains_key("content-encoding") {
        return Err(415.into());
    }
    let length = headers.get("content-length").ok_or(411_u16)?;
    if length.is_empty() || !length.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(400.into());
    }
    let content_length = length.parse::<usize>().map_err(|_| 400_u16)?;
    if content_length > MAX_BODY_BYTES {
        return Err(413.into());
    }
    let idempotency = headers
        .get("idempotency-key")
        .filter(|value| !value.is_empty())
        .map(|value| format!("webhook-key:{value}").into_bytes());

    let mut body = bytes[header_end..].to_vec();
    if body.len() > content_length {
        body.truncate(content_length);
    }
    while body.len() < content_length {
        let remaining = content_length - body.len();
        let capacity = remaining.min(buffer.len());
        let read = read_some(
            stream,
            &mut buffer[..capacity],
            started,
            timeouts,
            shutdown,
            shutdown_wake,
        )?;
        if read == 0 {
            return Err(400.into());
        }
        body.extend_from_slice(&buffer[..read]);
    }
    let body = String::from_utf8(body).map_err(|_| 400_u16)?;
    let idempotency = idempotency.unwrap_or_else(|| {
        format!(
            "webhook:{nonce_hex}:{peer}:{}",
            sequence.fetch_add(1, Ordering::Relaxed)
        )
        .into_bytes()
    });
    Ok(ParsedRequest { body, idempotency })
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

fn valid_host(authority: &str) -> bool {
    let unreserved_or_subdelim =
        |b: u8| b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=".contains(&b);
    let valid_port = |port: &str| {
        !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok()
    };
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((literal, suffix)) = rest.split_once(']') else {
            return false;
        };
        if !suffix.is_empty() && !suffix.strip_prefix(':').is_some_and(valid_port) {
            return false;
        }
        return literal.parse::<std::net::Ipv6Addr>().is_ok()
            || literal
                .strip_prefix(['v', 'V'])
                .and_then(|future| future.split_once('.'))
                .is_some_and(|(version, address)| {
                    !version.is_empty()
                        && version.bytes().all(|b| b.is_ascii_hexdigit())
                        && !address.is_empty()
                        && address
                            .bytes()
                            .all(|b| b == b':' || unreserved_or_subdelim(b))
                });
    }
    let name = match authority.split_once(':') {
        Some((host, port)) if valid_port(port) => host,
        Some(_) => return false,
        None => authority,
    };
    let mut bytes = name.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            if !(bytes.next().is_some_and(|b| b.is_ascii_hexdigit())
                && bytes.next().is_some_and(|b| b.is_ascii_hexdigit()))
            {
                return false;
            }
        } else if !unreserved_or_subdelim(b) {
            return false;
        }
    }
    !name.is_empty()
}

/// Fixed header-bounded comparison work across `0..MAX_HEADER_BYTES`.
fn constant_time_token_eq(expected: &[u8], presented: &[u8]) -> bool {
    let within_limit = Choice::from(
        ((expected.len() <= MAX_HEADER_BYTES) & (presented.len() <= MAX_HEADER_BYTES)) as u8,
    );
    let mut equal = expected.len().ct_eq(&presented.len()) & within_limit;
    for index in 0..MAX_HEADER_BYTES {
        let expected = expected.get(index).copied().unwrap_or_default();
        let presented = presented.get(index).copied().unwrap_or_default();
        equal &= expected.ct_eq(&presented);
    }
    bool::from(equal)
}

fn reject_overload(stream: &mut TcpStream, retry_after: u64) {
    if stream.set_nonblocking(true).is_ok() {
        respond_and_close_after(stream, 503, Some(retry_after), IO_DEADLINE);
    }
}

fn respond_and_close(stream: &mut TcpStream, status: u16, io_timeout: Duration) {
    respond_and_close_after(stream, status, None, io_timeout);
}

fn respond_and_close_after(
    stream: &mut TcpStream,
    status: u16,
    retry_after: Option<u64>,
    io_timeout: Duration,
) {
    write_response_after(stream, status, retry_after);
    crate::http_close::close_after_response(stream, MAX_BODY_BYTES, io_timeout);
}

fn write_response_after(stream: &mut impl Write, status: u16, retry_after: Option<u64>) {
    let reason = match status {
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Content Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    };
    let body = format!("{status} {reason}\n");
    let retry_after = retry_after
        .map(|seconds| format!("Retry-After: {seconds}\r\n"))
        .unwrap_or_default();
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\n{retry_after}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};

    static NEXT_VAULT: AtomicU64 = AtomicU64::new(0);

    struct SecretsDir(PathBuf);

    impl SecretsDir {
        fn create() -> Self {
            let seq = NEXT_VAULT.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "circular-webhook-secrets-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&dir)
                .expect("create secrets dir");
            Self(dir)
        }

        fn write_secret(&self, name: &str, material: &[u8]) {
            let path = self.0.join(name);
            std::fs::write(&path, material).expect("write secret file");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .expect("set 0600 mode");
        }
    }

    impl Drop for SecretsDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn reserve_free_port() -> SocketAddr {
        let probe = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
        probe.local_addr().expect("local addr")
    }

    #[test]
    fn constant_time_compare_distinguishes_length_prefix_and_exact_match() {
        assert!(!constant_time_token_eq(b"secret", b"secret-longer"));
        assert!(!constant_time_token_eq(b"secret", b"secrex"));
        assert!(!constant_time_token_eq(b"secret", b"secret\0"));
        assert!(!constant_time_token_eq(
            &vec![b'x'; MAX_HEADER_BYTES + 1],
            &vec![b'x'; MAX_HEADER_BYTES + 1]
        ));
        assert!(constant_time_token_eq(b"secret", b"secret"));
    }
}
