
use super::actor::Refusal;
use super::system::Entrance;
use crate::activation_detail::{RegistrationFailure, source};
use crate::otlp_ingress::edge::{OtlpDelivery, OtlpRefusal};
use crate::otlp_ingress::mount::OtlpMount;
use crate::otlp_ingress::state::{DropReason, OtlpSignal};
use crate::peer_bridges::transcript::{
    FileIdentity, FilePosition, FileTail, Glob, TRANSCRIPT_LINE_OFFSET, TRANSCRIPT_LINE_PATH,
    TailDiagnostic, TailedLine, tail_path_allowed, transcript_payload,
};
use circular_actors::{FieldMap, GroundShape, ProductPayload, Shape};
use circular_core::Value;
use circular_plan::{NamedActorId, PortId};
use circular_runtime::{Capability, DeadLetterReason, ExternalOrigin, PathScopes};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub(crate) enum Plan {
    Listener(ListenerPlan),
    Otlp(OtlpPlan),
    Webhook(WebhookPlan),
}

pub(crate) struct ListenerPlan {
    glob: Glob,
    poll: Duration,
    roots: PathScopes,
    rewind: Arc<AtomicBool>,
}

#[derive(Clone, Default)]
pub(crate) struct ListenerPositions(std::collections::BTreeMap<PathBuf, FilePosition>);

impl ListenerPositions {
    pub(crate) fn recorded(&mut self, inlet: &PortId, origin: &super::turn::InputOrigin) {
        let circular_runtime::ArrivalOrigin::ExternalInject { origin } = origin else {
            return;
        };
        if inlet.as_str() != "line" {
            return;
        }
        let Some((path, position)) = read_line_key(origin) else {
            return;
        };
        let stored = self.0.entry(path).or_insert(position);
        if stored.file != position.file
            || stored.generation < position.generation
            || (stored.generation == position.generation && stored.read_end < position.read_end)
        {
            *stored = position;
        }
    }

    pub(crate) fn to_value(&self) -> Value {
        #[cfg(unix)]
        use std::os::unix::ffi::OsStrExt as _;
        Value::Array(
            self.0
                .iter()
                .map(|(path, pos)| {
                    #[cfg(unix)]
                    let path_bytes = path.as_os_str().as_bytes().to_vec();
                    #[cfg(not(unix))]
                    let path_bytes = path.to_string_lossy().as_bytes().to_vec();
                    Value::array([
                        Value::bytes(path_bytes),
                        Value::UInt(pos.file.device),
                        Value::UInt(pos.file.inode),
                        Value::UInt(pos.generation),
                        Value::UInt(pos.read_end),
                        Value::UInt(pos.read_start),
                        Value::UInt(pos.fingerprint),
                    ])
                })
                .collect(),
        )
    }

    pub(crate) fn from_value(value: &Value) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::ffi::OsStrExt as _;
        let rows = value.as_array()?;
        let mut map = std::collections::BTreeMap::new();
        for row in rows {
            let [
                Value::Bytes(path_bytes),
                Value::UInt(device),
                Value::UInt(inode),
                Value::UInt(generation),
                Value::UInt(read_end),
                Value::UInt(read_start),
                Value::UInt(fingerprint),
            ] = row.as_array()?
            else {
                return None;
            };
            #[cfg(unix)]
            let path = PathBuf::from(std::ffi::OsStr::from_bytes(path_bytes));
            #[cfg(not(unix))]
            let path = PathBuf::from(std::str::from_utf8(path_bytes).ok()?);
            map.insert(
                path,
                FilePosition {
                    file: FileIdentity {
                        device: *device,
                        inode: *inode,
                    },
                    generation: *generation,
                    read_end: *read_end,
                    read_start: *read_start,
                    fingerprint: *fingerprint,
                },
            );
        }
        Some(Self(map))
    }
}

pub(crate) struct OtlpPlan {
    config: Value,
}

pub(crate) struct WebhookPlan {
    listen_addr: std::net::SocketAddr,
    config: circular_actors::webhook::WebhookConfig,
    secrets: crate::webhook_ingress::SecretSource,
}

impl Plan {
    pub(crate) fn of(
        config: &circular_runtime::FoldedConfig,
        actor: &super::turn::ProductActor,
        listen_grant: Option<&circular_runtime::NetworkListenGrant>,
        execution: Option<&crate::execution_profile::ProductExecutionProfile>,
    ) -> Result<Option<Self>, RegistrationFailure> {
        use crate::activation_detail::activation;
        let actor_type = config.actor_type();
        if !matches!(
            actor_type,
            circular_core::ActorType::File
                | circular_core::ActorType::Otlp
                | circular_core::ActorType::Webhook
        ) {
            return Ok(None);
        }
        let value = config.value();
        if actor_type == circular_core::ActorType::Otlp {
            return Ok(Some(Self::Otlp(OtlpPlan {
                config: value.clone(),
            })));
        }
        if actor_type == circular_core::ActorType::Webhook {
            let circular_actors::ProductActor::Webhook(webhook) = actor else {
                return Err(RegistrationFailure::new(
                    activation::UNEXPECTED_ACTOR_TYPE,
                    "the webhook declaration started a different actor",
                ));
            };
            let config = webhook.config();
            let listen_addr = config.granted_listen(listen_grant).map_err(|error| {
                RegistrationFailure::new(
                    circular_actors::ProductFactoryError::Webhook(error).detail(),
                    error.to_string(),
                )
            })?;
            return Ok(Some(Self::Webhook(WebhookPlan {
                listen_addr,
                config: config.clone(),
                secrets: execution
                    .map(crate::execution_profile::ProductExecutionProfile::secret_source)
                    .unwrap_or_default(),
            })));
        }
        let circular_actors::ProductActor::File(file_actor) = actor else {
            return Err(RegistrationFailure::new(
                activation::UNEXPECTED_ACTOR_TYPE,
                "the file declaration started a different actor",
            ));
        };
        let Some((glob, poll, rewind)) = file_actor.tail_spec() else {
            return Ok(None);
        };
        let glob = Glob::parse(glob).map_err(|error| match source::glob(&error) {
            Some(detail) => RegistrationFailure::new(detail, format!("glob {error:?}")),
            None => RegistrationFailure::new(
                circular_actors::FailureDetail::new("file.invalid_path", Some("path")),
                format!("glob {error:?}"),
            ),
        })?;
        let roots = circular_actors::capability_config::roots(value, Capability::FsRead).map_err(
            |error| RegistrationFailure::new(activation::CAPABILITIES_ADMISSION, error.to_string()),
        )?;
        Ok(Some(Self::Listener(ListenerPlan {
            glob,
            poll: Duration::from_millis(poll.get().get()),
            roots,
            rewind,
        })))
    }
}

impl OtlpPlan {
    pub(crate) fn start(
        &self,
        actor: &NamedActorId,
        entrance: Entrance,
        custody_root: &Path,
        stream: circular_store::StreamId,
    ) -> Result<Worker, RegistrationFailure> {
        let custody = otlp_custody(custody_root, stream, actor)?;
        let delivery = otlp_delivery(entrance.clone());
        let fallen = {
            let entrance = entrance.clone();
            move |failure: RegistrationFailure| entrance.fall(failure)
        };
        let mount = if custody.exists() {
            OtlpMount::resume(
                &self.config,
                &custody,
                delivery,
                fallen,
                entrance.diagnostics(),
            )
        } else {
            OtlpMount::activate(
                &self.config,
                &custody,
                delivery,
                fallen,
                entrance.diagnostics(),
            )
        }?;
        let refusals = entrance.clone();
        mount
            .edge()
            .arm_refusals(Arc::new(move |refusal| {
                let (inlet, subject, reason) = otlp_refusal(&refusal);
                let _ = refusals.refuse(inlet, subject, reason);
            }))
            .map_err(|message| RegistrationFailure::new(source::REFUSAL_DRAIN_FAILED, message))?;
        Ok(Worker {
            mount: Some(RunningSource::Otlp(mount)),
            diagnostics: entrance.diagnostics(),
        })
    }
}

impl WebhookPlan {
    pub(crate) fn start(
        &self,
        entrance: Entrance,
        paused: bool,
    ) -> Result<Worker, RegistrationFailure> {
        let delivery = webhook_delivery(entrance.clone());
        let fallen = {
            let entrance = entrance.clone();
            move |failure: RegistrationFailure| entrance.fall(failure)
        };
        let mount = crate::webhook_ingress::WebhookMount::activate_granted(
            self.listen_addr,
            &self.config,
            self.secrets.clone(),
            paused,
            delivery,
            fallen,
            entrance.diagnostics(),
        )?;
        Ok(Worker {
            mount: Some(RunningSource::Webhook(mount)),
            diagnostics: entrance.diagnostics(),
        })
    }
}

enum RunningSource {
    Otlp(OtlpMount),
    Webhook(crate::webhook_ingress::WebhookMount),
}

/// Closing the standing source's receiver retires its callback token.
pub(crate) type ListenerToken = tokio::sync::mpsc::UnboundedSender<super::Message>;
pub(crate) type Notices = tokio::sync::mpsc::UnboundedReceiver<super::Message>;

pub(crate) struct Worker {
    mount: Option<RunningSource>,
    diagnostics: crate::diagnostics::Diagnostics,
}

impl Worker {
    pub(crate) fn pause(&self, paused: bool) {
        match &self.mount {
            Some(RunningSource::Otlp(mount)) => mount.edge().pause_input(paused),
            Some(RunningSource::Webhook(mount)) => mount.pause_input(paused),
            None => {}
        }
    }

    pub(crate) fn stop(mut self) -> impl FnOnce() + Send + 'static {
        let mount = self.mount.take();
        move || match mount {
            Some(RunningSource::Otlp(mount)) => {
                if let Err(error) = mount.shutdown() {
                    self.diagnostics.send(format!(
                        "circular-kernel: an OTLP receiver stopped with: {error}"
                    ));
                }
            }
            Some(RunningSource::Webhook(mount)) => {
                if let Err(error) = mount.shutdown() {
                    self.diagnostics.send(format!(
                        "circular-kernel: a webhook receiver stopped with: {error}"
                    ));
                }
            }
            None => {}
        }
    }
}

fn webhook_delivery(
    entrance: Entrance,
) -> impl Fn(String, ExternalOrigin) -> crate::webhook_ingress::WebhookDelivery + Send + Sync + 'static
{
    use crate::webhook_ingress::WebhookDelivery;
    use circular_actors::{BaseShape, Name};
    let port = PortId::try_new("event").expect("webhook primary port");
    let shape = GroundShape::try_new(Shape::Object {
        fields: FieldMap::try_new(vec![(
            Name::from_static("body"),
            Shape::Base(BaseShape::String),
        )])
        .expect("single body field"),
        open: false,
    })
    .expect("closed body object shape");
    move |body, origin| {
        let value = Value::object([("body", Value::String(body))]).expect("single body field");
        let payload = ProductPayload::new(shape.clone(), value);
        match entrance.inject_if_open(port.clone(), payload, origin) {
            Ok(_) => WebhookDelivery::Accepted,
            Err(Refusal::NotAccepting(_) | Refusal::BackedUp) => WebhookDelivery::NotAccepting,
            Err(Refusal::Rejected(message)) => {
                entrance.diagnostics().send(format!(
                    "circular-kernel: webhook request injection rejected: {message}"
                ));
                WebhookDelivery::Failed
            }
        }
    }
}

pub(crate) struct ListenerInterpreter {
    plan: ListenerPlan,
    positions: ListenerPositions,
    entrance: Entrance,
    control: Arc<Control>,
    submitted: Option<circular_runtime::EffectId>,
    settled: Arc<AtomicBool>,
    outcomes:
        std::sync::mpsc::Receiver<circular_runtime::EffectOutcome<circular_runtime::EffectId>>,
    sender: std::sync::mpsc::Sender<circular_runtime::EffectOutcome<circular_runtime::EffectId>>,
    wake: crate::direct_effect::OutcomeWake,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ListenerInterpreter {
    pub(crate) fn new(
        plan: ListenerPlan,
        entrance: Entrance,
        paused: bool,
        positions: ListenerPositions,
    ) -> Self {
        let (sender, outcomes) = std::sync::mpsc::channel();
        Self {
            plan,
            positions,
            entrance,
            control: Arc::new(Control {
                state: Mutex::new(State {
                    paused,
                    stopped: false,
                }),
                changed: Condvar::new(),
            }),
            submitted: None,
            settled: Arc::new(AtomicBool::new(false)),
            outcomes,
            sender,
            wake: crate::direct_effect::OutcomeWake::default(),
            worker: None,
        }
    }

    fn cancel(&mut self) {
        self.control.set(|state| state.stopped = true);
        if let Some(id) = self.submitted.as_ref()
            && !self.settled.swap(true, Ordering::AcqRel)
        {
            let _ = self.sender.send(circular_runtime::EffectOutcome::new(
                id.clone(),
                Err(circular_runtime::EffectFailure::InterpreterFault(
                    circular_runtime::InterpreterFault::Interrupted,
                )),
            ));
            self.wake.notify();
        }
    }
}

impl circular_runtime::Interpreter<circular_runtime::EffectId> for ListenerInterpreter {
    fn submit(
        &mut self,
        id: circular_runtime::EffectId,
        effect: &circular_runtime::Effect,
    ) -> Result<(), circular_runtime::SubmitError<circular_runtime::EffectId>> {
        use circular_runtime::{Effect, EffectFailure, EffectOutcome, InterpreterFault};
        if self.submitted.is_some() {
            return Err(circular_runtime::SubmitError::DuplicateEffectId(id));
        }
        self.submitted = Some(id.clone());
        let failure = match effect {
            _ if self.control.stopped() => Some(EffectFailure::InterpreterFault(
                InterpreterFault::Interrupted,
            )),
            Effect::FileRead { .. }
                if tail_path_allowed(&self.plan.roots, &self.plan.glob.root()) =>
            {
                None
            }
            Effect::FileRead { .. } => Some(EffectFailure::ParameterDenied {
                capability: Capability::FsRead,
            }),
            _ => Some(EffectFailure::EndpointGone),
        };
        if let Some(failure) = failure {
            self.settled.store(true, Ordering::Release);
            let _ = self.sender.send(EffectOutcome::new(id, Err(failure)));
            self.wake.notify();
            return Ok(());
        }
        self.plan.rewind.store(false, Ordering::Release);
        let tail = FileTail::resume(
            self.plan.glob.clone(),
            self.plan.roots.clone(),
            std::mem::take(&mut self.positions).0,
        );
        let poll = self.plan.poll;
        let rewind = self.plan.rewind.clone();
        let entrance = self.entrance.clone();
        let control = self.control.clone();
        let sender = self.sender.clone();
        let wake = self.wake.clone();
        let settled = self.settled.clone();
        self.worker = Some(std::thread::spawn(move || {
            let result = crate::direct_effect::caught_worker(|| {
                listen(tail, poll, &rewind, &entrance, &control);
            });
            let failure = match result {
                Err(message) => {
                    entrance.diagnostics().send(format!(
                        "circular-kernel: listener effect failed: {message}"
                    ));
                    EffectFailure::InterpreterFault(InterpreterFault::Other)
                }
                Ok(()) if control.stopped() => {
                    EffectFailure::InterpreterFault(InterpreterFault::Interrupted)
                }
                Ok(()) => EffectFailure::TransportTerminal,
            };
            if !settled.swap(true, Ordering::AcqRel) {
                let _ = sender.send(EffectOutcome::new(id, Err(failure)));
                wake.notify();
            }
        }));
        Ok(())
    }

    fn submit_peer(
        &mut self,
        id: circular_runtime::EffectId,
        _effect: &circular_runtime::PeerEffect,
    ) -> Result<(), circular_runtime::SubmitError<circular_runtime::EffectId>> {
        if self.submitted.is_some() {
            return Err(circular_runtime::SubmitError::DuplicateEffectId(id));
        }
        self.submitted = Some(id.clone());
        self.settled.store(true, Ordering::Release);
        let _ = self.sender.send(circular_runtime::EffectOutcome::new(
            id,
            Err(circular_runtime::EffectFailure::EndpointGone),
        ));
        self.wake.notify();
        Ok(())
    }

    fn next_outcome_with_detail(
        &mut self,
    ) -> Option<(
        circular_runtime::EffectOutcome<circular_runtime::EffectId>,
        Option<String>,
    )> {
        self.outcomes.try_recv().ok().map(|outcome| (outcome, None))
    }

    fn set_outcome_waker(&mut self, waker: std::task::Waker) {
        self.wake.bind(waker);
    }

    fn begin_cancel(&mut self) {
        self.cancel();
    }

    fn pause(&mut self, _force: bool) {
        self.control.set(|state| state.paused = true);
    }

    fn resume(&mut self) {
        self.control.set(|state| state.paused = false);
    }
}

impl Drop for ListenerInterpreter {
    fn drop(&mut self) {
        self.control.set(|state| state.stopped = true);
        if let Some(thread) = self.worker.take() {
            std::thread::spawn(move || {
                let _ = thread.join();
            });
        }
    }
}

#[derive(Default)]
struct State {
    paused: bool,
    stopped: bool,
}

#[derive(Default)]
struct Control {
    state: Mutex<State>,
    changed: Condvar,
}

impl Control {
    fn set(&self, change: impl FnOnce(&mut State)) {
        if let Ok(mut state) = self.state.lock() {
            change(&mut state);
        }
        self.changed.notify_all();
    }

    fn stopped(&self) -> bool {
        self.state.lock().map_or(true, |state| state.stopped)
    }

    fn open(&self) -> Option<bool> {
        let state = self.state.lock().ok()?;
        (!state.stopped).then_some(!state.paused)
    }

    fn wait(&self, interval: Duration) -> bool {
        let Ok(state) = self.state.lock() else {
            return false;
        };
        if state.stopped {
            return false;
        }
        match self.changed.wait_timeout(state, interval) {
            Ok((state, _)) => !state.stopped,
            Err(_) => false,
        }
    }
}

fn listen(
    mut tail: FileTail,
    poll: Duration,
    rewind: &AtomicBool,
    entrance: &Entrance,
    control: &Control,
) {
    let line_port = PortId::try_new("line").expect("the listener outlet");
    loop {
        match control.open() {
            None => return,
            Some(false) => {
                if !control.wait(poll) {
                    return;
                }
                continue;
            }
            Some(true) => {}
        }
        if rewind.swap(false, Ordering::AcqRel) {
            tail.replay_from_start();
        }
        let lines = tail.poll();
        for diagnostic in tail.take_diagnostics() {
            let (reason, subject) = listener_refusal(diagnostic);
            let reason = DeadLetterReason::ActorDeclared(reason.declared());
            if entrance
                .refuse(Some(line_port.clone()), subject, reason)
                .is_err()
            {
                return;
            }
        }
        for line in lines {
            if !deliver(entrance, control, poll, &line_port, &line) {
                return;
            }
        }
        if !control.wait(poll) {
            return;
        }
    }
}

fn deliver(
    entrance: &Entrance,
    control: &Control,
    poll: Duration,
    port: &PortId,
    line: &TailedLine,
) -> bool {
    let Some(payload) = transcript_payload(line) else {
        return true;
    };
    let origin =
        ExternalOrigin::try_new(line_key(line).into_bytes()).expect("a line key is never empty");
    loop {
        if control.stopped() {
            return false;
        }
        match entrance.inject_patiently(port.clone(), payload.clone(), origin.clone()) {
            Ok(_) => return true,
            Err(Refusal::NotAccepting(_) | Refusal::BackedUp) => {
                if !control.wait(poll) {
                    return false;
                }
            }
            Err(Refusal::Rejected(message)) => {
                if control.stopped() {
                    return false;
                }
                entrance.diagnostics().send(format!(
                    "circular-kernel: listener line injection rejected: {message}"
                ));
                let reason = circular_actors::file_actor::TailRefusal::InjectionRejected;
                return entrance
                    .refuse(
                        Some(port.clone()),
                        listener_refusal_subject(&line.path, Some(line.offset)),
                        DeadLetterReason::ActorDeclared(reason.declared()),
                    )
                    .is_ok();
            }
        }
    }
}

fn line_key(line: &TailedLine) -> String {
    format!(
        "{}#{}:{}#{}#{}:{}#{:016x}",
        line.path.display(),
        line.file.device,
        line.file.inode,
        line.generation,
        line.offset,
        line.end_offset,
        line.fingerprint,
    )
}

fn read_line_key(origin: &ExternalOrigin) -> Option<(PathBuf, FilePosition)> {
    let text = std::str::from_utf8(origin.as_bytes()).ok()?;
    let mut fields = text.rsplitn(5, '#');
    let fingerprint = fields.next()?;
    if fingerprint.len() != 16 {
        return None;
    }
    let fingerprint = u64::from_str_radix(fingerprint, 16).ok()?;
    let (start, end) = fields.next()?.split_once(':')?;
    let start: u64 = start.parse().ok()?;
    let read_end: u64 = end.parse().ok()?;
    if read_end <= start {
        return None;
    }
    let generation = fields.next()?.parse().ok()?;
    let (device, inode) = fields.next()?.split_once(':')?;
    let path = PathBuf::from(fields.next()?);
    if !path.is_absolute() {
        return None;
    }
    Some((
        path,
        FilePosition {
            file: FileIdentity {
                device: device.parse().ok()?,
                inode: inode.parse().ok()?,
            },
            generation,
            read_end,
            read_start: start,
            fingerprint,
        },
    ))
}

fn listener_refusal(
    diagnostic: TailDiagnostic,
) -> (circular_actors::file_actor::TailRefusal, ProductPayload) {
    use circular_actors::file_actor::TailRefusal;
    let (reason, path, offset) = match diagnostic {
        TailDiagnostic::NotUtf8 { path, offset } => (TailRefusal::NotUtf8, path, Some(offset)),
        TailDiagnostic::FileUnreadable { path } => (TailRefusal::FileUnreadable, path, None),
        TailDiagnostic::RootUnreadable { root } => (TailRefusal::RootUnreadable, root, None),
    };
    (reason, listener_refusal_subject(&path, offset))
}

fn listener_refusal_subject(path: &Path, offset: Option<u64>) -> ProductPayload {
    use circular_actors::{BaseShape, Name};
    let mut fields = vec![(
        Name::from_static(TRANSCRIPT_LINE_PATH),
        Shape::Base(BaseShape::String),
    )];
    let mut value = vec![(
        TRANSCRIPT_LINE_PATH,
        Value::string(path.display().to_string()),
    )];
    if let Some(offset) = offset {
        fields.push((
            Name::from_static(TRANSCRIPT_LINE_OFFSET),
            Shape::Base(BaseShape::Int),
        ));
        value.push((
            TRANSCRIPT_LINE_OFFSET,
            Value::Int(i64::try_from(offset).unwrap_or(i64::MAX)),
        ));
    }
    let shape = GroundShape::try_new(Shape::Object {
        fields: FieldMap::try_new(fields).expect("distinct refusal fields"),
        open: false,
    })
    .expect("a closed object of base fields is ground");
    let value = Value::object(value).expect("distinct refusal fields");
    ProductPayload::new(shape, value)
}

fn otlp_custody(
    root: &Path,
    stream: circular_store::StreamId,
    actor: &NamedActorId,
) -> Result<PathBuf, RegistrationFailure> {
    let unavailable =
        |message: String| RegistrationFailure::new(source::CUSTODY_UNAVAILABLE, message);
    let name = circular_store::actor_value(&actor.as_actor_id())
        .map_err(|error| unavailable(error.to_string()))?;
    let bytes = circular_core::encode(
        &name,
        circular_core::Ceilings::for_boundary(circular_core::Boundary::Identity),
    )
    .map_err(|error| unavailable(format!("{error:?}")))?;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let directory = root
        .join("otlp-source")
        .join(stream.get().to_string())
        .join(hex);
    if let Some(parent) = directory.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| unavailable(format!("cannot create OTLP owner directory: {error}")))?;
    }
    Ok(directory)
}

fn otlp_delivery(
    entrance: Entrance,
) -> impl FnMut(OtlpSignal, &str, &[u8]) -> OtlpDelivery + Send + 'static {
    move |signal, id, bytes| {
        let payload = match fragment_payload(bytes) {
            Ok(payload) => payload,
            Err(failure) => {
                entrance.fall(failure);
                return OtlpDelivery::Held;
            }
        };
        let port = PortId::try_new(signal.as_str()).expect("a signal name is a port name");
        let origin = ExternalOrigin::try_new(format!("otlp#{id}").into_bytes())
            .expect("an OTLP split key is never empty");
        match entrance.inject_patiently(port, payload, origin) {
            Ok(_) => OtlpDelivery::Recorded,
            Err(Refusal::NotAccepting(_) | Refusal::BackedUp) => OtlpDelivery::Held,
            Err(Refusal::Rejected(message)) => {
                entrance.fall(RegistrationFailure::new(
                    source::SUBMIT_REJECTED,
                    message.to_string(),
                ));
                OtlpDelivery::Held
            }
        }
    }
}

fn fragment_payload(bytes: &[u8]) -> Result<ProductPayload, RegistrationFailure> {
    let json = serde_json::from_slice(bytes).map_err(|error| {
        RegistrationFailure::new(
            source::FRAGMENT_UNPARSABLE,
            format!("invalid scrubbed OTLP fragment: {error}"),
        )
    })?;
    let value = circular_actors::json_value(json).map_err(|error| {
        RegistrationFailure::new(
            source::FRAGMENT_VALUE_REJECTED,
            format!("OTLP value: {error:?}"),
        )
    })?;
    if !matches!(value, Value::Object(_)) {
        return Err(RegistrationFailure::new(
            source::FRAGMENT_NOT_OBJECT,
            "OTLP fragment is not an object",
        ));
    }
    Ok(ProductPayload::new(open_object(), value))
}

fn open_object() -> GroundShape {
    GroundShape::try_new(Shape::Object {
        fields: FieldMap::try_new(Vec::new()).expect("no fields"),
        open: true,
    })
    .expect("ground object")
}

fn otlp_refusal(refusal: &OtlpRefusal) -> (Option<PortId>, ProductPayload, DeadLetterReason) {
    let declared = |name: &str| {
        DeadLetterReason::ActorDeclared(
            circular_actors::otlp::OTLP_DEAD_LETTER_REASONS
                .resolve(name)
                .expect("the OTLP Source declares each of its refusal reasons"),
        )
    };
    let reason = match refusal {
        OtlpRefusal::Record { .. } => declared(circular_actors::otlp::OTLP_SCRUB_UNCLASSIFIABLE),
        OtlpRefusal::Request {
            kind: DropReason::QueueCapacity,
            ..
        } => DeadLetterReason::Capacity,
        OtlpRefusal::Request {
            kind: DropReason::ScrubFailure,
            ..
        } => declared(circular_actors::otlp::OTLP_SCRUB_UNCLASSIFIABLE),
        OtlpRefusal::Request { kind, .. } => declared(kind.as_str()),
    };
    let inlet = refusal
        .signal()
        .map(|signal| PortId::try_new(signal.as_str()).expect("a signal name is a port name"));
    let value = match refusal {
        OtlpRefusal::Record { signal, error } => Value::object([
            ("signal", Value::String(signal.as_str().into())),
            ("diagnostic", Value::String(error.to_string().into())),
        ])
        .expect("two distinct refusal fields"),
        OtlpRefusal::Request { signal, .. } => Value::object([(
            "signal",
            signal.map_or(Value::Null, |signal| Value::String(signal.as_str().into())),
        )])
        .expect("one refusal field"),
    };
    (inlet, ProductPayload::new(open_object(), value), reason)
}

pub(crate) struct Refused {
    pub(crate) inlet: Option<PortId>,
    pub(crate) subject: ProductPayload,
    pub(crate) reason: DeadLetterReason,
}

