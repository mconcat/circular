
use super::actor::{
    Column, EndReason, Incarnation, Injection, InjectionFailure, Refusal, Spawn, is_lifecycle,
    material_at,
};
use super::assemble::Unassembled;
use super::record::Issuer;
use super::share::{
    AssemblyShare, Credit, FlatShare, InletWire, Material, OutWire, Share, ShareFacts, TargetSet,
    holds_back,
};
use super::{Address, Control, Message};
use crate::actor_time::TimeActor;
use crate::arrival_commit::ArrivalCommitError;
use crate::declarations::{FlatRevision, RevisionDeclarations};
use circular_actors::ProductPayload;
use circular_core::{ActorType, ArrivalIndex, RevisionEpochId, Stamp};
use circular_plan::{ActorId, EdgeId, NamedActorId, PortId};
use circular_protocol::declaration_payload::PlanExportKey;
use circular_protocol::rejection_code::RejectionReason;
use circular_runtime::{EditAuthorityBearer, ExternalOrigin};
use circular_store::StreamId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::{Semaphore, mpsc, oneshot};

/// The writer stopped. System's supervisor owns the host disposition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Fatal {
    RecordOwnerFailed(ArrivalCommitError),
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum OperationError {
    Preparation(String),
    Interrupted,
    Recording(RecordError),
    Fatal(Fatal),
    Stopped,
}

impl std::fmt::Display for OperationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Preparation(reason) => f.write_str(reason),
            Self::Interrupted => {
                f.write_str("shutdown requested during recovery; the retained stream is untouched")
            }
            Self::Fatal(Fatal::RecordOwnerFailed(reason)) => write!(f, "{reason}"),
            Self::Recording(error) => write!(f, "{error}"),
            Self::Stopped => f.write_str("the actor kernel stopped"),
        }
    }
}

/// A record's construction and its submission have different failure owners.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum RecordError {
    Construction(String),
    Submission(ArrivalCommitError),
}

impl From<String> for RecordError {
    fn from(error: String) -> Self {
        Self::Construction(error)
    }
}

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Construction(error) => f.write_str(error),
            Self::Submission(error) => write!(f, "{error}"),
        }
    }
}

/// A supervisor's handle to every System task end, allocated before it starts.
pub(crate) struct FatalEnd {
    /// Ok(true) is an intended Shutdown/reclamation; Ok(false) is an unexpected
    /// return or unwind. Err retains the recorder's existing typed cause.
    outcome: std::sync::OnceLock<Result<bool, Fatal>>,
    reclaimed: std::sync::atomic::AtomicBool,
    wake: crate::wake::Wake,
    publication_wake: Arc<dyn Fn() + Send + Sync>,
}

impl FatalEnd {
    pub(crate) fn reason(&self) -> Option<&Fatal> {
        self.outcome
            .get()
            .and_then(|outcome| outcome.as_ref().err())
    }

    pub(crate) fn unexpected(&self) -> bool {
        matches!(self.outcome.get(), Some(Ok(false)))
    }

    pub(crate) fn completed_shutdown(&self) -> bool {
        matches!(self.outcome.get(), Some(Ok(true)))
    }

    /// Some System task end has set its outcome.
    pub(crate) fn ended(&self) -> bool {
        self.outcome.get().is_some()
    }

    pub(crate) fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.wake.as_fd()
    }
}

/// Owned by the task before its first poll. Unwind and cancellation drop the same
/// guard as a returning future; no mailbox-closure probe is needed by the host.
struct SystemLifetime {
    end: Arc<FatalEnd>,
    outcome: Result<bool, Fatal>,
}

impl Drop for SystemLifetime {
    fn drop(&mut self) {
        let outcome = if self.outcome == Ok(false) && self.end.reclaimed.load(Ordering::Acquire) {
            Ok(true)
        } else {
            self.outcome.clone()
        };
        let _ = self.end.outcome.set(outcome);
        self.end.wake.notify();
        (self.end.publication_wake)();
    }
}

circular_core::closed_table! {
    /// Facts written by System, named when their construction or submission is refused.
    pub(crate) enum SystemFactKind: u8 {
        Manifest = 1 => "Manifest",
        StreamStart = 3 => "StreamStart",
        Restart = 4 => "Restart",
        Health = 5 => "Health",
        ActivationOutcome = 6 => "ActivationOutcome",
        RevisionAdoptionOutcome = 7 => "RevisionAdoptionOutcome",
        RecoveryOutcome = 8 => "RecoveryOutcome",
        PauseAccepted = 9 => "PauseAccepted",
        ResumeAccepted = 10 => "ResumeAccepted",
        DaemonShutdown = 11 => "DaemonShutdown",
        DeadLetterEntry = 12 => "DeadLetterEntry",
        RecordRejected = 13 => "RecordRejected",
    }
}

/// The System column's vocabulary. Member consumption boundaries never occur here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OutcomeKind {
    Activation,
    RevisionAdoption,
    Recovery,
}

impl OutcomeKind {
    const ALL: [Self; 3] = [Self::Activation, Self::RevisionAdoption, Self::Recovery];

    fn name(self) -> SystemFactKind {
        match self {
            Self::Activation => SystemFactKind::ActivationOutcome,
            Self::RevisionAdoption => SystemFactKind::RevisionAdoptionOutcome,
            Self::Recovery => SystemFactKind::RecoveryOutcome,
        }
    }

    fn observation_name(self) -> circular_core::BuiltinObservationName {
        use circular_core::BuiltinObservationName as N;
        match self {
            Self::Activation => N::SystemActivationOutcome,
            Self::RevisionAdoption => N::SystemRevisionAdoptionOutcome,
            Self::Recovery => N::SystemRecoveryOutcome,
        }
    }

    fn failure(self) -> RejectionReason {
        match self {
            Self::Activation => RejectionReason::ActivationFailed,
            Self::RevisionAdoption => RejectionReason::RevisionAdoptionFailed,
            Self::Recovery => RejectionReason::RecoveryFailed,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum SystemBody {
    Outcome {
        kind: OutcomeKind,
        revision: RevisionEpochId,
        result: Result<(), RejectionReason>,
    },
    PauseAccepted {
        force: bool,
    },
    ResumeAccepted,
    /// A local record construction/submission was refused; the writer is still alive.
    RecordRejected {
        record: SystemFactKind,
    },
}

impl SystemBody {
    fn name(&self) -> SystemFactKind {
        match self {
            Self::Outcome { kind, .. } => kind.name(),
            Self::PauseAccepted { .. } => SystemFactKind::PauseAccepted,
            Self::ResumeAccepted => SystemFactKind::ResumeAccepted,
            Self::RecordRejected { .. } => SystemFactKind::RecordRejected,
        }
    }

    /// The catalog names this column's bodies carry — the same names the encoder writes.
    fn kinds() -> [circular_core::BuiltinObservationName; 6] {
        use circular_core::BuiltinObservationName as N;
        let [activation, adoption, recovery] = OutcomeKind::ALL.map(OutcomeKind::observation_name);
        [
            activation,
            adoption,
            recovery,
            N::SystemPauseAccepted,
            N::SystemResumeAccepted,
            N::SystemRecordRejected,
        ]
    }

    fn observation_name(&self) -> circular_core::BuiltinObservationName {
        use circular_core::BuiltinObservationName as N;
        match self {
            Self::Outcome { kind, .. } => kind.observation_name(),
            Self::PauseAccepted { .. } => N::SystemPauseAccepted,
            Self::ResumeAccepted => N::SystemResumeAccepted,
            Self::RecordRejected { .. } => N::SystemRecordRejected,
        }
    }

    pub(crate) fn to_value(&self) -> circular_core::Value {
        use circular_core::Value as V;
        let kind = V::UInt(u64::from(self.observation_name().tag()));
        V::array(match self {
            Self::Outcome {
                revision, result, ..
            } => vec![
                kind,
                V::UInt(revision.get()),
                result.as_ref().err().map_or(V::Null, |reason| {
                    V::UInt(u64::from(
                        reason
                            .code_in(circular_protocol::Partition::Query)
                            .expect("System outcomes use outside-lifecycle rejection codes"),
                    ))
                }),
                V::Null,
            ],
            Self::PauseAccepted { force } => vec![kind, V::Bool(*force)],
            Self::ResumeAccepted => vec![kind],
            Self::RecordRejected { record } => vec![kind, V::UInt(u64::from(record.tag()))],
        })
    }

    pub(crate) fn from_value(value: &circular_core::Value) -> Result<Self, String> {
        use circular_core::{BuiltinObservationName as N, Value as V};
        let V::Array(fields) = value else {
            return Err("System body is not an array".into());
        };
        let [V::UInt(tag), rest @ ..] = fields.as_slice() else {
            return Err("System body has an unknown shape".into());
        };
        let name = u8::try_from(*tag)
            .ok()
            .and_then(N::from_tag)
            .ok_or("System body has an unknown kind")?;
        match (name, rest) {
            (N::SystemPauseAccepted, [V::Bool(force)]) => Ok(Self::PauseAccepted { force: *force }),
            (N::SystemResumeAccepted, []) => Ok(Self::ResumeAccepted),
            (N::SystemRecordRejected, [V::UInt(record)]) => Ok(Self::RecordRejected {
                record: u8::try_from(*record)
                    .ok()
                    .and_then(SystemFactKind::from_tag)
                    .ok_or("System refusal has an unknown record name")?,
            }),
            (name, [V::UInt(revision), reason, V::Null]) => {
                let kind = OutcomeKind::ALL
                    .into_iter()
                    .find(|kind| kind.observation_name() == name)
                    .ok_or("System body has an unknown shape")?;
                let result = match reason {
                    V::Null => Ok(()),
                    V::UInt(code)
                        if Some(*code)
                            == kind
                                .failure()
                                .code_in(circular_protocol::Partition::Query)
                                .map(u64::from) =>
                    {
                        Err(kind.failure())
                    }
                    _ => return Err("System outcome has an invalid rejection code".into()),
                };
                Ok(Self::Outcome {
                    kind,
                    revision: RevisionEpochId::new(*revision),
                    result,
                })
            }
            _ => Err("System body has an unknown shape".into()),
        }
    }

    /// Catalog kind selects the body codec. System also produces other facts.
    pub(crate) fn read(
        record: &circular_store::Record<circular_store::ProductStore>,
    ) -> Result<Option<Self>, String> {
        use circular_store::{ClassKey, ObservationFact, ObservationKey, Record};
        if record.header().at().producer() != &ActorId::System(circular_plan::SystemActor::Pipeline)
        {
            return Ok(None);
        }
        let Record::Observation(observation) = record else {
            return Ok(None);
        };
        let ClassKey::Observation(ObservationKey::StreamItem(_, _, item)) = record.header().key()
        else {
            return Ok(None);
        };
        if !Self::kinds().contains(item.kind()) {
            return Ok(None);
        }
        let (payload, diagnostic) = match observation.fact() {
            ObservationFact::Diagnostic(payload) => (payload, true),
            ObservationFact::Lifecycle(payload) => (payload, false),
            _ => return Err("System observation has an invalid envelope".into()),
        };
        if payload.version_tag() != circular_core::PayloadVersionTag::FIRST {
            return Err("System observation has an unknown payload version".into());
        }
        let body = Self::from_value(
            &circular_core::decode(
                payload.body(),
                circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
            )
            .map_err(|e| format!("System body: {e:?}"))?,
        )?;
        if item.kind() != &body.observation_name()
            || diagnostic != matches!(body, Self::Outcome { .. } | Self::RecordRejected { .. })
        {
            return Err("System observation envelope and body disagree".into());
        }
        Ok(Some(body))
    }
}

pub(crate) type OutcomeReceipt = (Stamp<ActorId>, Result<(), RejectionReason>);
pub(crate) type Acceptance = Result<Stamp<ActorId>, RejectionReason>;

/// A pure projection of one System column, also used by daemon queries.
#[derive(Clone, Debug, Default)]
pub(crate) struct SystemFold {
    pub(crate) last_question: Option<RevisionEpochId>,
    pub(crate) pause: Option<bool>,
    pub(crate) last_activation: Option<OutcomeReceipt>,
    pub(crate) last_revision_adoption: Option<OutcomeReceipt>,
    pub(crate) last_recovery: Option<OutcomeReceipt>,
}

impl SystemFold {
    pub(crate) fn apply(&mut self, at: &Stamp<ActorId>, body: &SystemBody) {
        match body {
            SystemBody::Outcome { kind, result, .. } => {
                let slot = match kind {
                    OutcomeKind::Activation => &mut self.last_activation,
                    OutcomeKind::RevisionAdoption => &mut self.last_revision_adoption,
                    OutcomeKind::Recovery => &mut self.last_recovery,
                };
                *slot = Some((at.clone(), *result));
            }
            SystemBody::PauseAccepted { force } => self.pause = Some(*force),
            SystemBody::ResumeAccepted => self.pause = None,
            SystemBody::RecordRejected { .. } => {}
        }
    }

    pub(crate) fn read<'a>(
        records: impl IntoIterator<Item = &'a circular_store::Record<circular_store::ProductStore>>,
    ) -> Result<Self, String> {
        let mut state = Self::default();
        for record in records {
            if let Some(revision) = super::edit::system_question(record) {
                state.last_question = Some(revision);
            }
            if let Some(body) = SystemBody::read(record)? {
                state.apply(record.header().at(), &body);
            }
        }
        Ok(state)
    }

    pub(crate) fn to_value(&self) -> Result<circular_core::Value, String> {
        use circular_core::Value as V;
        let encode_receipt =
            |kind: OutcomeKind, receipt: &Option<OutcomeReceipt>| -> Result<V, String> {
                let Some((at, result)) = receipt else {
                    return Ok(V::Null);
                };
                let mut stamp = Vec::new();
                circular_store::push_stamp(&mut stamp, at).map_err(|e| format!("{e:?}"))?;
                let ok = result.is_ok();
                let _ = kind;
                Ok(V::array([V::bytes(stamp), V::Bool(ok)]))
            };
        Ok(V::array([
            self.last_question.map_or(V::Null, |r| V::UInt(r.get())),
            self.pause.map_or(V::Null, V::Bool),
            encode_receipt(OutcomeKind::Activation, &self.last_activation)?,
            encode_receipt(OutcomeKind::RevisionAdoption, &self.last_revision_adoption)?,
            encode_receipt(OutcomeKind::Recovery, &self.last_recovery)?,
        ]))
    }

    pub(crate) fn from_value(value: &circular_core::Value) -> Option<Self> {
        use circular_core::Value as V;
        let [last_question, pause, activation, adoption, recovery] = value.as_array()? else {
            return None;
        };
        let last_question = match last_question {
            V::Null => None,
            V::UInt(r) => Some(RevisionEpochId::new(*r)),
            _ => return None,
        };
        let pause = match pause {
            V::Null => None,
            V::Bool(force) => Some(*force),
            _ => return None,
        };
        let decode_receipt = |kind: OutcomeKind, v: &V| -> Option<Option<OutcomeReceipt>> {
            match v {
                V::Null => Some(None),
                V::Array(items) => {
                    let [V::Bytes(stamp_bytes), V::Bool(ok)] = items.as_slice() else {
                        return None;
                    };
                    let mut cursor = 0;
                    let stamp = circular_store::take_stamp(stamp_bytes, &mut cursor)?;
                    if cursor != stamp_bytes.len() {
                        return None;
                    }
                    let result = if *ok { Ok(()) } else { Err(kind.failure()) };
                    Some(Some((stamp, result)))
                }
                _ => None,
            }
        };
        Some(Self {
            last_question,
            pause,
            last_activation: decode_receipt(OutcomeKind::Activation, activation)?,
            last_revision_adoption: decode_receipt(OutcomeKind::RevisionAdoption, adoption)?,
            last_recovery: decode_receipt(OutcomeKind::Recovery, recovery)?,
        })
    }
}

/// Assembly's address. Blocking material preparation runs outside the System
/// judgment task and returns a value, including its failure, through a mailbox.
#[derive(Clone)]
pub(crate) struct Preparation(mpsc::UnboundedSender<Box<dyn FnOnce() + Send>>);

impl Preparation {
    pub(crate) fn spawn(runtime: &tokio::runtime::Handle) -> Self {
        let (send, mut receive) = mpsc::unbounded_channel::<Box<dyn FnOnce() + Send>>();
        runtime.spawn(async move {
            while let Some(job) = receive.recv().await {
                let _ = tokio::task::spawn_blocking(job).await;
            }
        });
        Self(send)
    }

    pub(crate) async fn ask<T: Send + 'static>(
        &self,
        prepare: impl FnOnce() -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (reply, answer) = oneshot::channel();
        self.0
            .send(Box::new(move || {
                let _ = reply.send(prepare());
            }))
            .map_err(|_| "the assembly task stopped".to_owned())?;
        answer
            .await
            .map_err(|_| "the assembly task did not answer".to_owned())?
    }
}

pub(crate) type RestorationAssembly = Box<
    dyn FnMut(
            circular_store::JournalView,
            RevisionEpochId,
            RecoveryInterrupt,
            Arc<crate::execution_profile::ProductExecutionProfile>,
            bool,
        ) -> Result<RestorationPrefix, Unprepared>
        + Send
        + Sync,
>;

#[derive(Debug)]
pub(crate) enum Unprepared {
    Interrupted,
    Preparation(String),
}

impl From<String> for Unprepared {
    fn from(reason: String) -> Self {
        Self::Preparation(reason)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct RecoveryInterrupt(pub(crate) fn() -> bool);
impl RecoveryInterrupt {
    pub(crate) const fn new(observe: fn() -> bool) -> Self {
        Self(observe)
    }
    pub(crate) fn observed(self) -> Result<(), Unprepared> {
        if (self.0)() {
            Err(Unprepared::Interrupted)
        } else {
            Ok(())
        }
    }
}

pub(crate) enum Resumed {
    AlreadyRunning,
    Accepted(Acceptance),
}

enum Rest {
    Held(Issuer, Settlement),
    Lost,
}

type Settlement = Result<super::outlet::Settled, String>;

fn unreadable_row(error: &str) -> String {
    format!("the settlement fold cannot read a row this actor holds: {error}")
}

fn latest_unread(
    unread: &mut BTreeMap<ActorId, (Stamp<ActorId>, String)>,
    owner: &ActorId,
    at: &Stamp<ActorId>,
    error: &str,
) {
    if unread
        .get(owner)
        .is_none_or(|(latest, _)| latest.hlc() < at.hlc())
    {
        unread.insert(owner.clone(), (at.clone(), unreadable_row(error)));
    }
}

#[cfg(test)]
#[derive(Clone)]
pub(crate) struct Standing {
    pub(crate) declarations: RevisionDeclarations,
    pub(crate) revision: RevisionEpochId,
}

#[derive(Debug, Default)]
pub(crate) struct Stood {
    pub(crate) actors: Vec<NamedActorId>,
    pub(crate) unboarded: Vec<(NamedActorId, ActorType)>,
    pub(crate) failures: Vec<Unassembled>,
    pub(crate) retired: Vec<NamedActorId>,
}

#[derive(Clone)]
pub(crate) struct Entrance {
    address: Address,
    listener: Option<super::source::ListenerToken>,
    diagnostics: crate::diagnostics::Diagnostics,
}

impl Entrance {
    pub(crate) const fn address(&self) -> &Address {
        &self.address
    }

    pub(crate) fn diagnostics(&self) -> crate::diagnostics::Diagnostics {
        self.diagnostics.clone()
    }

    pub(crate) fn of(address: Address, diagnostics: crate::diagnostics::Diagnostics) -> Self {
        Self {
            address,
            diagnostics,
            listener: None,
        }
    }

    pub(super) fn for_listener(&self) -> (Self, super::source::Notices) {
        let (token, notices) = tokio::sync::mpsc::unbounded_channel();
        let mut entrance = self.clone();
        entrance.listener = Some(token);
        (entrance, notices)
    }

    pub(crate) fn inject(
        &self,
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
    ) -> Result<bool, Refusal> {
        self.send(
            inlet,
            payload,
            origin,
            super::actor::InjectionWait::Immediate,
        )
    }

    pub(crate) fn inject_if_open(
        &self,
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
    ) -> Result<bool, Refusal> {
        self.send(
            inlet,
            payload,
            origin,
            super::actor::InjectionWait::RejectWhenBackedUp,
        )
    }

    pub(crate) fn inject_patiently(
        &self,
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
    ) -> Result<bool, Refusal> {
        self.send(inlet, payload, origin, super::actor::InjectionWait::Patient)
    }

    pub(crate) async fn inject_async(
        &self,
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
    ) -> Result<bool, Refusal> {
        self.inject_waiting(inlet, payload, origin, super::actor::InjectionWait::Patient)
            .await
    }

    pub(super) async fn inject_waiting(
        &self,
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
        wait: super::actor::InjectionWait,
    ) -> Result<bool, Refusal> {
        self.begin_injection(inlet, payload, origin, wait)?
            .await
            .map_err(|_| self.address.door().refusal(InjectionFailure::AnswerGone))?
    }

    fn begin_injection(
        &self,
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
        wait: super::actor::InjectionWait,
    ) -> Result<oneshot::Receiver<Result<bool, Refusal>>, Refusal> {
        use super::actor::{Closure, InjectionWait};
        let wait = match &self.listener {
            Some(token) if token.is_closed() => return Err(Refusal::NotAccepting(Closure::Retire)),
            Some(token) => InjectionWait::Listener {
                token: token.clone(),
                reject_when_backed_up: matches!(wait, InjectionWait::RejectWhenBackedUp),
            },
            None => wait,
        };
        let (reply, answer) = oneshot::channel();
        self.address
            .send(Message::Inject(Injection {
                inlet,
                payload,
                origin,
                reply,
                wait,
            }))
            .map_err(|_| self.address.door().refusal(InjectionFailure::BoundaryGone))?;
        Ok(answer)
    }

    fn send(
        &self,
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
        wait: super::actor::InjectionWait,
    ) -> Result<bool, Refusal> {
        self.begin_injection(inlet, payload, origin, wait)?
            .blocking_recv()
            .map_err(|_| self.address.door().refusal(InjectionFailure::AnswerGone))?
    }

    pub(crate) fn refuse(
        &self,
        inlet: Option<PortId>,
        subject: ProductPayload,
        reason: circular_runtime::DeadLetterReason,
    ) -> Result<(), ()> {
        self.source_notice(Message::Refused(Box::new(super::source::Refused {
            inlet,
            subject,
            reason,
        })))
    }

    pub(crate) fn fall(&self, failure: crate::activation_detail::RegistrationFailure) {
        self.diagnostics.send(format!(
            "circular-kernel: a source worker failed: {failure}"
        ));
        let _ = self.source_notice(Message::Fell(failure));
    }

    fn source_notice(&self, message: Message) -> Result<(), ()> {
        match &self.listener {
            Some(token) => token.send(message).map_err(|_| ()),
            None => self.address.send(message).map_err(|_| ()),
        }
    }
}

pub(crate) struct QuestionMaterial {
    pub(crate) targets: Targets,
    pub(crate) reads: ReadShare,
}

pub(crate) enum Targets {
    Delta {
        base: RevisionEpochId,
        shares: super::share::Shares,
    },
    All(super::share::Shares),
}

#[derive(Debug)]
pub(crate) struct RecoveryRefusal {
    pub(crate) reason: String,
    pub(crate) detail: Option<circular_actors::FailureDetail>,
}

impl From<circular_actors::FailureDetail> for RecoveryRefusal {
    fn from(detail: circular_actors::FailureDetail) -> Self {
        Self {
            reason: detail.code().to_owned(),
            detail: Some(detail),
        }
    }
}

impl From<String> for RecoveryRefusal {
    fn from(reason: String) -> Self {
        Self {
            reason,
            detail: None,
        }
    }
}

impl From<&str> for RecoveryRefusal {
    fn from(reason: &str) -> Self {
        reason.to_owned().into()
    }
}

type RecordedColumns = BTreeMap<NamedActorId, Result<ColumnRows, RecoveryRefusal>>;
type Checkpoint = (std::path::PathBuf, Option<super::snapshot::Snapshot>);

pub(crate) struct Selection {
    required: BTreeMap<NamedActorId, BTreeSet<RevisionEpochId>>,
    plans: BTreeMap<NamedActorId, LifePlan>,
    checkpoints: BTreeMap<NamedActorId, Checkpoint>,
    tail_seeded: BTreeSet<NamedActorId>,
    columns: RecordedColumns,
    cell_epoch_floors: BTreeMap<NamedActorId, RevisionEpochId>,
    channel_floors: BTreeMap<NamedActorId, RevisionEpochId>,
}

type FlatShapes = BTreeMap<NamedActorId, FlatShare>;

pub(crate) struct RestorationPrefix {
    pub(crate) through: super::edit::Through,
    pub(crate) selection: Selection,
    pub(crate) view: circular_store::JournalView,
    pub(crate) rows: RestorationRows,
}

impl RestorationPrefix {
    async fn resolve(
        mut self,
        preparation: &Preparation,
        execution: Arc<crate::execution_profile::ProductExecutionProfile>,
        interrupt: RecoveryInterrupt,
    ) -> Result<Restoration, Unprepared> {
        for (actor, (path, snapshot)) in &mut self.selection.checkpoints {
            interrupt.observed()?;
            if snapshot.is_none() {
                *snapshot =
                    super::snapshot::read(path.clone(), actor, &execution.diagnostics()).await;
            }
        }
        preparation
            .ask(move || {
                let result = self.through.into_shapes(&mut self.selection, interrupt)
                    .and_then(|through| through.resolve_selected(self.view, self.selection, &execution, interrupt))
                    .and_then(|(history, reads)| {
                        for (actor, RecoveryRefusal { reason, .. }) in &self.rows.refused {
                            execution.diagnostics().send(format!(
                                "circular-daemon: the recorded rows of {actor:?} cannot be restored: {reason}"
                            ));
                        }
                        interrupt.observed()?;
                        Ok(Restoration {
                            history,
                            reads,
                            rows: self.rows,
                        })
                    });
                Ok(result)
            })
            .await?
    }
}

pub(crate) struct AssemblyHistory {
    latest: RevisionEpochId,
    actors: BTreeMap<NamedActorId, ActorHistory>,
    revisions: BTreeSet<RevisionEpochId>,
    selection: Selection,
}

pub(crate) fn cell_owner(
    actor: &NamedActorId,
) -> Option<(NamedActorId, circular_runtime::InstanceKey)> {
    let segments = actor.scope().segments();
    segments.iter().enumerate().find_map(|(depth, segment)| {
        let circular_plan::ScopeSeg::Instance { of, key } = segment else {
            return None;
        };
        let scope = circular_plan::ScopeId::from_segments(segments[..depth].to_vec())
            .expect("a declared scope prefix");
        Some((NamedActorId::new(scope, of.clone()), key.clone()))
    })
}

impl super::edit::Through {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn select(
        &self,
        stream: StreamId,
        root: &std::path::Path,
        rows: crate::recorded::RecordedColumns,
        mut outcomes: BTreeMap<NamedActorId, Vec<super::column::Outcome>>,
        refused: &BTreeMap<NamedActorId, RecoveryRefusal>,
        tail_seeds: &BTreeMap<NamedActorId, super::snapshot::Snapshot>,
        execution: &crate::execution_profile::ProductExecutionProfile,
        interrupt: RecoveryInterrupt,
    ) -> Result<Selection, Unprepared> {
        let mut required = BTreeMap::new();
        let mut plans = BTreeMap::new();
        let mut checkpoints = BTreeMap::new();
        let mut tail_seeded = BTreeSet::new();
        let mut columns = RecordedColumns::new();
        let mut cell_epoch_floors = BTreeMap::new();
        let mut channel_floors = BTreeMap::new();
        if let Ok(latest) = &self.revisions[&self.last] {
            let mut rows = rows;
            let mut mints = BTreeMap::<_, BTreeSet<_>>::new();
            let mut roots = Vec::new();
            let actors: BTreeSet<_> = rows
                .keys()
                .chain(outcomes.keys())
                .chain(latest.graph.actors().keys())
                .cloned()
                .collect();
            for actor in actors {
                interrupt.observed()?;
                let owner = cell_owner(&actor)
                    .filter(|(owner, _)| latest.graph.actors().contains_key(owner));
                if owner.is_none() && !latest.graph.actors().contains_key(&actor) {
                    continue;
                }
                let input = rows.remove(&actor).unwrap_or_default();
                let rows = ColumnRows::read(
                    stream,
                    &actor,
                    &input,
                    outcomes.remove(&actor).unwrap_or_default(),
                );
                if let Some((owner, _)) = owner {
                    if let Ok(rows) = &rows {
                        mints.entry(owner).or_default().extend(
                            rows.arrivals
                                .iter()
                                .flat_map(|row| [row.at.revision(), row.revision]),
                        );
                    }
                    columns.insert(actor, rows);
                } else {
                    roots.push((actor, rows));
                }
            }
            for (actor, rows) in roots {
                interrupt.observed()?;
                let mut channel_floor = self.last;
                for (r, flat) in self.revisions.iter().rev() {
                    let Ok(flat) = flat else { continue };
                    let standing = flat.graph.actors().get(&actor).is_some_and(|decl| {
                        *decl.domain().actor_type() != ActorType::PipelineActor
                    });
                    if standing {
                        channel_floor = *r;
                    } else {
                        break;
                    }
                }
                channel_floors.insert(actor.clone(), channel_floor);
                let own = self.actor_declarations(&actor);
                let mut keys = BTreeSet::from([self.last]);
                if let Some(revisions) = mints.remove(&actor) {
                    keys.extend(
                        revisions
                            .into_iter()
                            .filter_map(|r| material_at(&own, r).map(|(key, _)| *key)),
                    );
                }
                let seed = tail_seeds
                    .get(&actor)
                    .filter(|_| !refused.contains_key(&actor));
                if seed.is_some() {
                    tail_seeded.insert(actor.clone());
                }
                if own
                    .values()
                    .any(|decl| *decl.domain().actor_type() == ActorType::Replicator)
                {
                    let mut previous_proto: Option<
                        super::share::CellPrototype<crate::tap_pilot::FlatDeclarations>,
                    > = None;
                    let mut seen_replicator = false;
                    let mut epoch_floor: Option<RevisionEpochId> = None;
                    for (r, flat) in &self.revisions {
                        let Ok(flat) = flat else { continue };
                        let Some(proto) = super::share::flat_cell_prototype(
                            &flat.graph,
                            &flat.declarations,
                            *r,
                            &actor,
                        ) else {
                            if previous_proto.is_some() {
                                epoch_floor = Some(*r);
                            }
                            previous_proto = None;
                            continue;
                        };
                        if let Some(prev) = &previous_proto {
                            if !proto.graph.keeps_cells_of(&prev.graph) {
                                epoch_floor = Some(*r);
                            }
                        } else if seen_replicator {
                            epoch_floor = Some(*r);
                        } else {
                            epoch_floor.get_or_insert(*r);
                        }
                        seen_replicator = true;
                        let changed = previous_proto
                            .as_ref()
                            .is_none_or(|prev| !proto.same_flat_material(prev));
                        if changed {
                            keys.insert(*r);
                            previous_proto = Some(proto);
                        }
                    }
                    if let Some(floor) = epoch_floor {
                        cell_epoch_floors.insert(actor.clone(), floor);
                    }
                }
                if let Ok(rows) = &rows {
                    plans.insert(
                        actor.clone(),
                        LifePlan::scan(self, &actor, &own, rows, seed, &mut keys),
                    );
                }
                if !refused.contains_key(&actor)
                    && let Ok(path) =
                        super::snapshot::path(root, stream, &actor, &execution.diagnostics())
                {
                    checkpoints.insert(actor.clone(), (path, seed.cloned()));
                }
                required.insert(actor.clone(), keys);
                columns.insert(actor, rows);
            }
        }
        Ok(Selection {
            required,
            plans,
            checkpoints,
            tail_seeded,
            columns,
            cell_epoch_floors,
            channel_floors,
        })
    }

    fn into_shapes(
        mut self,
        selection: &mut Selection,
        interrupt: RecoveryInterrupt,
    ) -> Result<super::edit::Through<FlatShapes>, Unprepared> {
        let mut revisions = BTreeMap::new();
        let mut targets = selection.life_targets();
        interrupt.observed()?;
        let latest = self
            .revisions
            .remove(&self.last)
            .expect("a recorded latest revision")
            .map(|flat| {
                revision_shapes(
                    flat,
                    self.last,
                    &targets.remove(&self.last).unwrap_or_default(),
                )
            });

        let materials = TargetSet {
            actors: selection
                .plans
                .iter()
                .filter(|(_, plan)| plan.tail.is_ok())
                .map(|(actor, _)| actor.clone())
                .collect(),
            ..TargetSet::default()
        };
        let mut active = materials.clone();
        for (at, mut target) in targets {
            interrupt.observed()?;
            let Some(revision) = self.revisions.remove(&at) else {
                continue;
            };
            let shapes = revision.map(|flat| {
                selection.retain_materials(&mut active, at, &latest);
                target.actors.extend(active.actors.iter().cloned());
                revision_shapes(flat, at, &target)
            });
            if let (Ok(shapes), Ok(latest)) = (&shapes, &latest) {
                for (actor, shape) in shapes {
                    if let Some(plan) = selection.plans.get_mut(actor) {
                        plan.set_current(shape, &latest[actor]);
                    }
                }
            }
            revisions.insert(at, shapes);
        }
        revisions.insert(self.last, latest);
        for (actor, plan) in &mut selection.plans {
            let required = selection.required.get_mut(actor).expect("a planned actor");
            if let Ok(tail) = &plan.tail
                && let Some(last) = &tail.last
                && let Some(first) = last.first
            {
                required.insert(last.current.unwrap_or(self.last).min(first));
            }
            for (before, after) in std::mem::take(&mut plan.comparisons) {
                let shape = |at| &revisions[&at].as_ref().expect("declared revision")[actor];
                if !shape(before).same_flat_declarations(shape(after)) {
                    required.insert(after);
                }
            }
        }

        let mut active = materials;
        for (at, revision) in self.revisions {
            interrupt.observed()?;
            let shapes = revision.map(|flat| {
                selection.retain_materials(&mut active, at, &revisions[&self.last]);
                revision_shapes(flat, at, &active)
            });
            revisions.insert(at, shapes);
        }
        Ok(super::edit::Through {
            last: self.last,
            revisions,
        })
    }
}

fn revision_shapes(flat: FlatRevision, at: RevisionEpochId, target: &TargetSet) -> FlatShapes {
    if target.actors.is_empty() && target.swept.is_empty() {
        return FlatShapes::new();
    }
    super::share::flat_shapes_for(&flat.graph, &flat.declarations, at, target).standing()
}

impl Selection {
    fn life_targets(&self) -> BTreeMap<RevisionEpochId, TargetSet> {
        let mut targets = BTreeMap::<RevisionEpochId, TargetSet>::new();
        for (actor, required) in &self.required {
            let comparisons = self
                .plans
                .get(actor)
                .into_iter()
                .flat_map(|plan| &plan.comparisons)
                .flat_map(|&(before, after)| [before, after]);
            let snapshot = self
                .checkpoints
                .get(actor)
                .and_then(|(_, snapshot)| snapshot.as_ref())
                .map(|s| s.revision);
            for at in required.iter().copied().chain(comparisons).chain(snapshot) {
                targets.entry(at).or_default().actors.insert(actor.clone());
            }
            if let Some(first) = self
                .plans
                .get(actor)
                .and_then(|plan| plan.tail.as_ref().ok())
                .and_then(|tail| tail.last.as_ref()?.first)
            {
                targets.entry(first).or_default();
            }
        }
        targets
    }

    fn retain_materials(
        &self,
        active: &mut TargetSet,
        at: RevisionEpochId,
        latest: &Result<FlatShapes, String>,
    ) {
        active.actors.retain(|actor| {
            let tail = self.plans[actor].tail.as_ref().expect("a readable column");
            at <= tail.flat_through(&latest.as_ref().expect("a planned latest revision")[actor])
        });
    }
}

impl super::edit::Through<FlatShapes> {
    pub(crate) fn resolve_selected(
        mut self,
        view: circular_store::JournalView,
        selection: Selection,
        execution: &crate::execution_profile::ProductExecutionProfile,
        interrupt: RecoveryInterrupt,
    ) -> Result<(AssemblyHistory, ReadShare), Unprepared> {
        let journal: BTreeSet<_> = selection
            .required
            .values()
            .flatten()
            .copied()
            .chain([self.last])
            .collect();
        let selected: BTreeSet<_> = journal
            .iter()
            .copied()
            .chain(
                selection
                    .checkpoints
                    .values()
                    .filter_map(|(_, snapshot)| Some(snapshot.as_ref()?.revision)),
            )
            .collect();
        let history = super::edit::History::new(Ok(Some(view)));
        let mut reading = history.reading_at(0)?;
        let mut actors: BTreeMap<NamedActorId, ActorHistory> = BTreeMap::new();
        let mut earlier_error = None;
        let mut reads = None;
        for (at, flat) in &self.revisions {
            interrupt.observed()?;
            if !selected.contains(at) {
                if let Err(error) = flat {
                    earlier_error.get_or_insert_with(|| error.clone());
                }
                continue;
            }
            history.advance_to(&mut reading, at.get())?;
            let plan = reading
                .state()?
                .current_plan()
                .map_err(|error| error.to_string())?;
            let revision = RevisionDeclarations::flat(&plan, crate::run_graph::flatten(&plan));
            let result = crate::declarations::resolve_ports(&plan, &revision).and_then(|ports| {
                if *at == self.last
                    && let Some(error) = earlier_error.take()
                {
                    return Err(error);
                }
                let shapes = flat.as_ref().map_err(Clone::clone)?;
                let declarations = RevisionDeclarations::attach(
                    revision.map_err(|error| error.to_string())?,
                    &ports,
                );
                for (actor, shape) in shapes {
                    let required = selection
                        .required
                        .get(actor)
                        .is_some_and(|own| own.contains(at));
                    let cache = selection
                        .checkpoints
                        .get(actor)
                        .and_then(|(_, snapshot)| snapshot.as_ref())
                        .is_some_and(|snapshot| snapshot.revision == *at);
                    if required || cache {
                        actors.entry(actor.clone()).or_default().attach(
                            actor,
                            shape,
                            declarations.parts().1,
                            required,
                            cache,
                            execution,
                        );
                    }
                }
                if *at == self.last {
                    reads = Some(ReadShare::from_plan(&plan, &ports, &declarations));
                }
                Ok(())
            });
            if let Err(error) = result {
                if *at == self.last {
                    return Err(error.into());
                }
                let refusal = if journal.contains(at) {
                    Some(&error)
                } else {
                    flat.as_ref().err()
                };
                if let Some(reason) = refusal {
                    earlier_error.get_or_insert_with(|| reason.clone());
                }
            }
        }
        let revisions = self.revisions.keys().copied().collect();
        for (actor, history) in &mut actors {
            if let Some(plan) = selection.plans.get(actor) {
                self.prepare_materials(actor, plan, history, execution, interrupt)?;
            }
        }
        Ok((
            AssemblyHistory {
                latest: self.last,
                actors,
                revisions,
                selection,
            },
            reads.ok_or_else(|| "restoration names no revision".to_owned())?,
        ))
    }
}

pub(crate) struct Restoration {
    pub(crate) history: AssemblyHistory,
    pub(crate) rows: RestorationRows,
    pub(crate) reads: ReadShare,
}

#[derive(Clone)]
pub(crate) struct RecordedChannels {
    activated: Stamp<ActorId>,
    prior: Vec<Stamp<ActorId>>,
}

impl RecordedChannels {
    pub(crate) fn from_lives(lives: &super::record::LifeStarts) -> BTreeMap<ActorId, Self> {
        lives
            .columns()
            .filter_map(|(actor, mut starts)| {
                Some((
                    actor.clone(),
                    Self {
                        activated: starts.next_back()?.at().clone(),
                        prior: starts.map(|start| start.at().clone()).collect(),
                    },
                ))
            })
            .collect()
    }
}

#[derive(Clone)]
struct TargetBinding {
    address: Address,
    birth: RevisionEpochId,
    prior: Vec<PriorChannel>,
    standing: bool,
}

#[derive(Clone)]
struct PriorChannel {
    activated: Stamp<ActorId>,
    address: Address,
    rebound: bool,
}

fn build_target_binding(
    address: Address,
    channel_floor: RevisionEpochId,
    recorded: Option<&RecordedChannels>,
    standing: bool,
) -> TargetBinding {
    let mut binding = TargetBinding {
        address,
        birth: channel_floor,
        prior: Vec::new(),
        standing,
    };
    if let Some(recorded) = recorded {
        let mut starts = recorded
            .prior
            .iter()
            .chain([&recorded.activated])
            .peekable();
        while let Some(start) = starts.next() {
            if let Some(next) = starts.peek() {
                binding.prior.push(PriorChannel {
                    activated: start.clone(),
                    address: Address::channel().0,
                    rebound: !(start.revision() < channel_floor
                        && channel_floor <= next.revision()),
                });
            } else if start.revision() >= channel_floor {
                binding.birth = start.revision();
            } else {
                binding.prior.push(PriorChannel {
                    activated: start.clone(),
                    address: Address::channel().0,
                    rebound: false,
                });
            }
        }
    }
    binding
}

/// The first declaring turn at a revision that received each causal parent.
#[derive(Default)]
struct RebindHistory<'a>(BTreeMap<RevisionEpochId, BTreeMap<&'a Stamp<ActorId>, ArrivalIndex>>);

impl<'a> RebindHistory<'a> {
    fn of(rows: &'a ColumnRows, skipped: &[std::ops::Range<ArrivalIndex>]) -> Self {
        let mut history = Self::default();
        for row in rows
            .declaring()
            .filter(|row| !skipped.iter().any(|range| range.contains(&row.index)))
        {
            for parent in row.event.causality().parents() {
                history
                    .0
                    .entry(row.at.revision())
                    .or_default()
                    .entry(parent.stamp())
                    .or_insert(row.index);
            }
        }
        history
    }

    fn pending(
        &self,
        revision: RevisionEpochId,
        shape: &ShareFacts,
        targets: &BTreeMap<NamedActorId, TargetBinding>,
    ) -> Vec<Stamp<ActorId>> {
        let mut causes = BTreeSet::new();
        for wire in shape.outlets.values().flatten() {
            if matches!(wire.edge, EdgeId::ConfigReference { .. })
                && let Some(binding) = targets.get(wire.to.actor())
                && binding.standing
                && binding.birth >= revision
            {
                let channel = self.channel(binding, revision, None).unwrap_or(0);
                causes.extend(
                    binding.prior[channel..]
                        .iter()
                        .filter(|prior| prior.rebound)
                        .map(|prior| prior.activated.clone()),
                );
            }
        }
        causes.into_iter().collect()
    }

    /// Walk back from the last channel standing at this revision to the one installed
    /// by this producer turn. Successive lives at one revision have distinct stamps.
    fn channel(
        &self,
        binding: &TargetBinding,
        revision: RevisionEpochId,
        step: Option<ArrivalIndex>,
    ) -> Option<usize> {
        let mut index = binding.last_at(revision)?;
        while let Some(previous) = index.checked_sub(1) {
            let prior = &binding.prior[previous];
            if binding.birth_at(index) < revision
                || !prior.rebound
                || self
                    .0
                    .get(&revision)
                    .and_then(|turns| turns.get(&prior.activated))
                    .is_some_and(|turn| step.is_none_or(|step| *turn <= step))
            {
                break;
            }
            index = previous;
        }
        Some(index)
    }

    fn address(
        &self,
        wire: &super::share::OutletShape,
        targets: &BTreeMap<NamedActorId, TargetBinding>,
        revision: RevisionEpochId,
        step: Option<ArrivalIndex>,
        last_step: bool,
    ) -> Option<Address> {
        let binding = targets.get(wire.to.actor())?;
        let index = match step {
            Some(index) if matches!(wire.edge, EdgeId::ConfigReference { .. }) => {
                self.channel(binding, revision, Some(index))?
            }
            _ => {
                let index = binding.last_at(revision)?;
                if !last_step && binding.birth_at(index) == revision {
                    index.saturating_sub(1)
                } else {
                    index
                }
            }
        };
        Some(
            binding
                .prior
                .get(index)
                .map_or(&binding.address, |prior| &prior.address)
                .clone(),
        )
    }
}

impl TargetBinding {
    fn birth_at(&self, index: usize) -> RevisionEpochId {
        self.prior
            .get(index)
            .map_or(self.birth, |prior| prior.activated.revision())
    }

    fn last_at(&self, revision: RevisionEpochId) -> Option<usize> {
        (0..=self.prior.len())
            .rev()
            .find(|&index| self.birth_at(index) <= revision)
    }
}

pub(crate) struct RestorationRows {
    pub(crate) admitted: BTreeMap<NamedActorId, Vec<super::column::Admitted>>,
    pub(crate) cell_facts:
        BTreeMap<NamedActorId, Vec<circular_store::Record<circular_store::ProductStore>>>,
    pub(crate) refused: BTreeMap<NamedActorId, RecoveryRefusal>,
    pub(crate) emitted: BTreeMap<ActorId, super::record::Emitted>,
    pub(crate) recorded_lives: BTreeMap<ActorId, RecordedChannels>,
}

#[derive(Clone)]
pub(crate) struct ReadShare {
    pub(crate) mounts: Vec<MountShare>,
    pub(crate) scopes: Arc<circular_plan::ScopeRoleTable>,
}

impl ReadShare {
    pub(crate) fn from_plan(
        plan: &crate::authoring_assembly::projection::AuthoredProjection,
        ports: &crate::ResolvedRevisionPorts,
        declarations: &crate::RevisionDeclarations,
    ) -> Self {
        use crate::actor_registry::RequestExportIngress;
        use crate::authoring_assembly::projection::fold_projection;
        use circular_plan::Role;
        let mut observations = None;
        let mut mounts = Vec::new();
        fold_projection::<()>(plan, |layer| {
            let scope = layer.scope();
            for (name, export) in layer.exports() {
                let address = PlanExportKey {
                    scope: circular_runtime::product_identity::wire_scope(scope),
                    local: name.name().as_str().to_owned(),
                };
                let request = export.roles().get(&Role::Request).map(|_| {
                    ports.request(scope, name).map_or_else(
                        || {
                            Err(format!(
                                "admitted revision has no resolved request mount: {address}"
                            ))
                        },
                        |RequestExportIngress { actor, port, side }| {
                            Ok(RequestMount {
                                declared: ports
                                    .shape(actor, port, *side == circular_actors::Side::Inlet)
                                    .ok()
                                    .flatten(),
                                actor: actor.clone(),
                                port: port.clone(),
                            })
                        },
                    )
                });
                let observed = [Role::Result, Role::Progress, Role::Error]
                    .into_iter()
                    .filter_map(|role| {
                        let bound = export.roles().get(&role)?;
                        Some((
                            role,
                            observations
                                .get_or_insert_with(|| {
                                    crate::ObservationMounts::of(plan, Ok(declarations.graph()))
                                })
                                .actor(bound.actor(), bound.port())
                                .map_err(|rejection| rejection.as_str().to_owned()),
                        ))
                    })
                    .collect();
                mounts.push(MountShare {
                    address,
                    request,
                    observed,
                });
            }
        });
        Self {
            mounts,
            scopes: Arc::new(crate::authoring_assembly::projection::scope_roles(plan)),
        }
    }
}

impl Default for ReadShare {
    fn default() -> Self {
        Self {
            mounts: Vec::new(),
            scopes: Arc::new(circular_plan::ScopeRoleTable::new()),
        }
    }
}

#[derive(Clone)]
pub(crate) struct MountShare {
    pub(crate) address: PlanExportKey,
    pub(crate) request: Option<Result<RequestMount, String>>,
    pub(crate) observed: Vec<(circular_plan::Role, Result<NamedActorId, String>)>,
}

#[derive(Clone)]
pub(crate) struct RequestMount {
    pub(crate) actor: NamedActorId,
    pub(crate) port: PortId,
    pub(crate) declared: Option<circular_actors::GroundShape>,
}

pub(crate) struct MountBinding {
    pub(crate) actor: NamedActorId,
    pub(crate) port: PortId,
    pub(crate) declared: Option<circular_actors::GroundShape>,
    pub(crate) input: Entrance,
}

pub(crate) type MountCustody =
    Arc<std::sync::Mutex<circular_protocol::InjectionLedger<PlanExportKey, ExternalOrigin>>>;

pub(crate) struct MountEntrance {
    pub(crate) row: MountShare,
    pub(crate) binding: Result<MountBinding, String>,
    pub(crate) custody: MountCustody,
}

pub(crate) type BoundHarness = (
    circular_runtime::AgentHarnessName,
    circular_runtime::NormalizedPath,
    BTreeMap<String, String>,
    Option<circular_protocol::agent_harness_payload::HarnessPool>,
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Applied {
    At(RevisionEpochId),
    #[default]
    NotRestored,
}

impl Applied {
    pub(crate) fn revision(self) -> Option<RevisionEpochId> {
        match self {
            Self::At(revision) => Some(revision),
            Self::NotRestored => None,
        }
    }
}

#[derive(Clone)]
pub(crate) struct SystemPublication {
    #[cfg(test)]
    pub(crate) shapes: Arc<BTreeMap<NamedActorId, AssemblyShare>>,
    pub(crate) state: Arc<SystemFold>,
    pub(crate) applied: Applied,
    pub(crate) stood: Arc<BTreeSet<NamedActorId>>,
    /// Members of the applied revision that System remembers as unstood.
    /// An empty list means System remembers no such members. `None` means no revision is applied.
    pub(crate) unstood: Option<Arc<[NamedActorId]>>,
    pub(crate) mounts: Arc<BTreeMap<PlanExportKey, Arc<MountEntrance>>>,
    pub(crate) scopes: Arc<circular_plan::ScopeRoleTable>,
    pub(crate) harnesses: Arc<Vec<BoundHarness>>,
}

impl Default for SystemPublication {
    fn default() -> Self {
        Self {
            state: Arc::default(),
            applied: Applied::NotRestored,
            stood: Arc::default(),
            unstood: None,
            mounts: Arc::default(),
            scopes: ReadShare::default().scopes,
            harnesses: Arc::default(),
            #[cfg(test)]
            shapes: Arc::default(),
        }
    }
}

pub(crate) fn cell_facts(
    records: &[circular_store::Record<circular_store::ProductStore>],
    lives: &super::record::LifeStarts,
) -> BTreeMap<NamedActorId, Vec<circular_store::Record<circular_store::ProductStore>>> {
    use circular_store::{ClassKey, ObservationKey};
    let mut columns: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for record in records {
        let ClassKey::Observation(ObservationKey::StreamItem(_, _, item)) = record.header().key()
        else {
            continue;
        };
        if !lives.holds(record.header().at().producer(), record.header().at()) {
            continue;
        }
        if !matches!(
            item.kind(),
            circular_core::BuiltinObservationName::InstanceTransition
                | circular_core::BuiltinObservationName::IncarnationTransition
        ) {
            continue;
        }
        let ActorId::Scoped {
            scope,
            local: circular_plan::LocalKey::Named(name),
        } = record.header().at().producer()
        else {
            continue;
        };
        columns
            .entry(NamedActorId::new(scope.clone(), name.clone()))
            .or_default()
            .push(record.clone());
    }
    columns
}

pub(super) struct CellRestore {
    actors: BTreeMap<NamedActorId, CellMaterial>,
    prototypes: BTreeMap<RevisionEpochId, Option<Arc<super::share::CellPrototype>>>,
    recorded_lives: BTreeMap<ActorId, RecordedChannels>,
}

struct CellMaterial {
    rows: Result<ColumnRows, RecoveryRefusal>,
    admitted: Vec<super::column::Admitted>,
    facts: Vec<circular_store::Record<circular_store::ProductStore>>,
    refused: Option<RecoveryRefusal>,
    emitted: super::record::Emitted,
}

enum CellLife {
    New {
        previous: Option<super::actor::Handoff>,
        held: Option<Issuer>,
    },
    Restored(Issuer, Column),
}

enum CellColumn {
    Fresh(super::turn::Behavior),
    Restored(super::turn::Behavior, Column, RevisionEpochId),
}

impl RestorationRows {
    fn claim(
        &mut self,
        columns: &mut RecordedColumns,
        actor: &NamedActorId,
    ) -> Option<CellMaterial> {
        let material = CellMaterial {
            rows: columns
                .remove(actor)
                .unwrap_or_else(|| Ok(ColumnRows::default())),
            admitted: self.admitted.remove(actor).unwrap_or_default(),
            facts: self.cell_facts.remove(actor).unwrap_or_default(),
            refused: self.refused.remove(actor),
            emitted: self
                .emitted
                .remove(&actor.as_actor_id())
                .unwrap_or_default(),
        };
        (!material
            .rows
            .as_ref()
            .is_ok_and(|rows| rows.arrivals.is_empty())
            || !material.admitted.is_empty()
            || !material.facts.is_empty()
            || material.refused.is_some())
        .then_some(material)
    }

    fn cells(
        &mut self,
        columns: &mut RecordedColumns,
        revisions: &BTreeSet<RevisionEpochId>,
        history: &ActorHistory,
        container: &NamedActorId,
    ) -> BTreeMap<circular_runtime::InstanceKey, CellRestore> {
        let actors: BTreeSet<_> = columns
            .keys()
            .chain(self.admitted.keys())
            .chain(self.cell_facts.keys())
            .chain(self.refused.keys())
            .cloned()
            .collect();
        let mut cells: BTreeMap<_, CellRestore> = BTreeMap::new();
        for actor in actors {
            let Some((owner, key)) = cell_owner(&actor) else {
                continue;
            };
            if &owner != container {
                continue;
            }
            let Some(material) = self.claim(columns, &actor) else {
                continue;
            };
            let cell = cells.entry(key.clone()).or_insert_with(|| {
                let prototypes = history
                    .exact
                    .iter()
                    .filter(|(revision, _)| revisions.contains(revision))
                    .map(|(revision, shape)| (*revision, shape.prototype.clone()))
                    .collect();
                CellRestore {
                    actors: BTreeMap::new(),
                    prototypes,
                    recorded_lives: BTreeMap::new(),
                }
            });
            if let Some(recorded_life) = self.recorded_lives.remove(&actor.as_actor_id()) {
                cell.recorded_lives
                    .insert(actor.as_actor_id(), recorded_life);
            }
            if let Ok(rows) = &material.rows {
                for row in rows.declaring() {
                    let revision = row.at.revision();
                    if revisions.contains(&revision) {
                        cell.prototypes.entry(revision).or_insert_with(|| {
                            history
                                .exact
                                .range(..=revision)
                                .next_back()
                                .and_then(|(_, shape)| shape.prototype.clone())
                        });
                    }
                }
            }
            cell.actors.insert(actor, material);
        }
        cells
    }
}

impl CellRestore {
    fn leaves(
        &self,
        actor: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        from: RevisionEpochId,
        to: RevisionEpochId,
    ) -> bool {
        use std::ops::Bound::{Excluded, Included};
        if from >= to {
            return false;
        }
        self.prototypes
            .range((Excluded(from), Included(to)))
            .any(|(_, proto)| {
                proto.as_ref().is_none_or(|proto| {
                    super::share::cell_shapes(proto, key)
                        .is_ok_and(|shapes| !shapes.actors.contains_key(actor))
                })
            })
    }

    fn replaces(
        &self,
        actor: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        from: RevisionEpochId,
        to: RevisionEpochId,
    ) -> bool {
        use std::ops::Bound::{Excluded, Included};
        if from >= to {
            return false;
        }
        let before = self
            .prototypes
            .get(&from)
            .and_then(|proto| proto.as_ref())
            .and_then(|proto| super::share::cell_shapes(proto, key).ok())
            .and_then(|mut shapes| shapes.actors.remove(actor));
        let Some(before) = before else {
            return false;
        };
        self.prototypes
            .range((Excluded(from), Included(to)))
            .any(|(_, proto)| match proto.as_ref() {
                None => true,
                Some(proto) => {
                    super::share::cell_shapes(proto, key).is_ok_and(|shapes| {
                        match shapes.actors.get(actor) {
                            None => true,
                            Some(shape) => {
                                shape.declaration.domain().actor_type()
                                    != before.declaration.domain().actor_type()
                                    || shape.declaration.authored_generation()
                                        != before.declaration.authored_generation()
                            }
                        }
                    })
                }
            })
    }

    #[allow(clippy::too_many_arguments)]
    fn column(
        &self,
        material: CellMaterial,
        stream: StreamId,
        execution: &Arc<crate::execution_profile::ProductExecutionProfile>,
        actor: &NamedActorId,
        share: &mut super::share::Share,
        key: &circular_runtime::InstanceKey,
        minted: &Stamp<ActorId>,
        latest: super::turn::Behavior,
        targets: &BTreeMap<NamedActorId, TargetBinding>,
        credits: &BTreeMap<EdgeId, Credit>,
    ) -> Result<CellColumn, RecoveryRefusal> {
        let CellMaterial {
            rows,
            admitted,
            facts,
            refused,
            emitted: _,
        } = material;
        if let Some(reason) = refused {
            return Err(reason);
        }
        let rows = rows?;
        let arrivals = &rows.arrivals;
        if arrivals
            .first()
            .is_some_and(|first| !is_lifecycle(&first.inlet))
        {
            return Err("the recorded column does not begin with this cell's activation".into());
        }
        if !arrivals.is_empty() && !rows.minted_by(minted) {
            return Ok(CellColumn::Fresh(latest));
        }
        let mut starts = BTreeSet::new();
        let mut skipped = Vec::new();
        let mut stopped = None;
        let mut initial = None;
        let mut last_decl: Option<(RevisionEpochId, AssemblyShare)> = None;
        let mut first_life_revision: Option<RevisionEpochId> = None;
        let mut prepared = BTreeMap::new();
        let mut inlets = BTreeMap::new();
        let mut declared_shapes: Vec<(ArrivalIndex, RevisionEpochId, AssemblyShare)> = Vec::new();
        let mut materials = BTreeMap::new();
        let mut declaration_actor = self
            .prototypes
            .last_key_value()
            .and_then(|(_, proto)| proto.as_ref())
            .and_then(|proto| proto.standing().prototype_of(actor))
            .unwrap_or_else(|| actor.clone());
        let mut flags = BTreeMap::new();
        for (i, life) in &rows.lifecycle {
            let arrival = &arrivals[*i];
            let decoded = life.as_ref().map_err(Clone::clone)?;
            let is_activate = matches!(decoded, Some(super::actor::Life::Activate));
            match decoded {
                Some(super::actor::Life::Stop(consumed)) => {
                    stopped = Some((*consumed, arrival.index));
                    continue;
                }
                Some(life) if life.declares() => {}
                _ => continue,
            }
            let revision = arrival.at.revision();
            let prototype = self
                .prototypes
                .get(&revision)
                .ok_or("a cell activation names an absent revision")?
                .as_ref()
                .ok_or("a cell activation names an absent prototype")?;
            declaration_actor = prototype
                .standing()
                .prototype_of(actor)
                .unwrap_or_else(|| actor.clone());
            let mut shape = super::share::cell_shapes(prototype, key)
                .map_err(|error| error.to_string())?
                .actors
                .remove(actor)
                .ok_or("a cell activation names an absent actor")?;
            shape.restamp(revision);
            let left = last_decl
                .as_ref()
                .is_some_and(|(before_rev, _)| self.leaves(actor, key, *before_rev, revision));
            let replaced = left
                || last_decl.as_ref().is_some_and(|(before_rev, _)| {
                    self.replaces(actor, key, *before_rev, revision)
                });
            if last_decl.is_none() || left || is_activate {
                first_life_revision = Some(revision);
                starts.insert(arrival.index);
                if let Some((consumed, at)) = stopped.take() {
                    skipped.push(consumed..at);
                }
            }
            stopped = None;
            let change = last_decl.as_ref().and_then(|(_, before_shape)| {
                super::edit::Through::change(
                    &before_shape.declaration,
                    &shape.declaration,
                    replaced || is_activate,
                )
            });
            if last_decl.is_none() || change.is_some() {
                let mut assembly = prototype.assembly(stream).executing(execution.clone());
                let behavior = assembly
                    .behavior(actor, &shape.declaration)
                    .map_err(|failure| failure.reason)?;
                if let Some(replace) = change {
                    prepared.insert(
                        arrival.index,
                        Box::new(Incarnation {
                            behavior,
                            replace,
                            cells: None,
                        }),
                    );
                } else {
                    initial = Some(behavior);
                }
            }
            flags.insert(revision, shape.declaration.flags());
            materials.insert(revision, Material::Exact(Arc::new(shape.clone())));
            let (ins, _) = bind_wires((*shape).clone(), |_| None, credits);
            inlets.insert(revision, ins);
            declared_shapes.push((arrival.index, revision, shape.clone()));
            last_decl = Some((revision, shape));
        }
        if let Some((last_rev, _)) = &last_decl
            && self.leaves(actor, key, *last_rev, share.revision)
        {
            return Ok(CellColumn::Fresh(latest));
        }
        let consumed = rows.consumption_boundary()?;
        let rebinds = RebindHistory::of(&rows, &skipped);
        let causes;
        let (behavior, pending, activate, current_revision) = match (initial, last_decl) {
            (Some(initial), Some((last_rev, last_shape))) => {
                causes = rebinds.pending(last_rev, &share.material, targets);
                let tail_replaced = self.replaces(actor, key, last_rev, share.revision);
                let tail_change = super::edit::Through::change(
                    &last_shape.declaration,
                    &share.declaration,
                    tail_replaced,
                );
                let rebound_target = share.outlets.values().flatten().any(|wire| {
                    targets
                        .get(wire.to.actor())
                        .is_some_and(|binding| binding.standing && binding.birth > last_rev)
                });
                let current_revision = if tail_change.is_some()
                    || !last_shape.same_as(&share.material)
                    || (last_rev < share.revision && share.material.is_entry())
                    || rebound_target
                    || !causes.is_empty()
                {
                    share.revision
                } else {
                    last_rev
                };
                let pending = (current_revision != last_rev || !causes.is_empty()).then(|| {
                    (
                        current_revision,
                        tail_change.map(|replace| {
                            Box::new(Incarnation {
                                behavior: latest,
                                replace,
                                cells: None,
                            })
                        }),
                    )
                });
                (initial, pending, false, current_revision)
            }
            _ => {
                causes = rebinds.pending(share.revision, &share.material, targets);
                (latest, None, arrivals.is_empty(), share.revision)
            }
        };
        let life_floor = first_life_revision.unwrap_or_else(|| minted.revision());
        let mut coalesced_shapes = BTreeMap::new();
        if life_floor < current_revision {
            for (&revision, prototype) in self.prototypes.range(life_floor..current_revision) {
                if inlets.contains_key(&revision) {
                    continue;
                }
                let Some(prototype) = prototype.as_ref() else {
                    continue;
                };
                let Ok(mut cell) = super::share::cell_shapes(prototype, key) else {
                    continue;
                };
                let Some(mut shape) = cell.actors.remove(actor) else {
                    continue;
                };
                shape.restamp(revision);
                flags.insert(revision, shape.declaration.flags());
                materials.insert(revision, Material::Exact(Arc::new(shape.clone())));
                let (ins, _) = bind_wires((*shape).clone(), |_| None, credits);
                inlets.insert(revision, ins);
                coalesced_shapes.insert(revision, shape);
            }
        }
        inlets.remove(&current_revision);
        let mut shapes_by_rev: BTreeMap<
            RevisionEpochId,
            Vec<(Option<ArrivalIndex>, AssemblyShare)>,
        > = BTreeMap::new();
        for (idx, rev, shape) in declared_shapes {
            if skipped.iter().any(|range| range.contains(&idx)) {
                continue;
            }
            shapes_by_rev
                .entry(rev)
                .or_default()
                .push((Some(idx), shape));
        }
        for (rev, shape) in coalesced_shapes {
            shapes_by_rev
                .entry(rev)
                .or_insert_with(|| vec![(None, shape)]);
        }
        let mut outlets = Vec::new();
        for (rev, list) in shapes_by_rev {
            let list_len = list.len();
            for (step, (index, shape)) in list.into_iter().enumerate() {
                let (_, outs) = bind_wires(
                    (*shape).clone(),
                    |wire| rebinds.address(wire, targets, rev, index, step + 1 == list_len),
                    credits,
                );
                outlets.push((rev, outs));
            }
        }
        flags.insert(current_revision, share.declaration.flags());
        let mut current_material = (*share.material).clone();
        current_material.restamp(current_revision);
        materials.insert(
            current_revision,
            Material::Exact(Arc::new(current_material)),
        );
        let held = admitted
            .iter()
            .map(|admitted| {
                super::column::admitted(stream, admitted, credits)
                    .map(|delivery| (delivery, admitted.observed_at))
            })
            .collect::<Result<Vec<_>, _>>()?;
        share.set_rebind_causes(causes);
        Ok(CellColumn::Restored(
            behavior,
            Column {
                materials: materials.into_values().collect(),
                snapshot: None,
                activate,
                arrivals: rows.arrivals,
                consumed,
                prepared,
                pending,
                inlets: inlets.into_iter().collect(),
                outlets,
                held,
                skipped,
                starts,
                flags: flags.into_iter().collect(),
                prototypes: Vec::new(),
                cell_facts: facts,
                cell_declarations: vec![(current_revision, share.declaration.clone())],
                settled: super::outlet::Settled::default(),
            }
            .check_inlets(&declaration_actor)?,
            current_revision,
        ))
    }
}

/// Unstamped daemon facts. Assembly supplies bodies; only the System task
/// gives them coordinates and submits them through its own column.
pub(crate) enum DaemonFact {
    Health {
        actor: NamedActorId,
        state: circular_protocol::actor_events::ActorHealthState,
        reason: Option<circular_protocol::actor_events::ActorHealthReason>,
        since: circular_core::RecordedInstant,
    },
}

impl DaemonFact {
    fn name(&self) -> SystemFactKind {
        use SystemFactKind as N;
        match self {
            Self::Health { .. } => N::Health,
        }
    }
}

pub(crate) enum Opening {
    Created {
        origin: circular_core::Tick,
        manifest: circular_store::RunManifest<circular_store::ProductStore>,
        stream_start: circular_store::ProductStreamStartBody,
    },
    Reopened {
        origin: circular_core::Tick,
        restart: circular_store::ProductRestartBody,
    },
}

/// System's first step stood.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FirstStep {
    /// This opening's first durable submission.
    pub(crate) at: u64,
}

/// System did not stand. Codec and record rejections know nothing was recorded; any other commit
/// error leaves the first record's outcome unknown.
#[derive(Debug)]
pub(crate) enum StartFailure {
    /// The executor, the approval ledger or this column did not open, or the first record could
    /// not be built. Nothing was sent.
    Io(String),
    NotRecorded(ArrivalCommitError),
    Unknown(ArrivalCommitError),
}

impl From<RecordError> for StartFailure {
    fn from(error: RecordError) -> Self {
        match error {
            RecordError::Construction(reason) => {
                Self::Io(format!("System could not build its first record: {reason}"))
            }
            RecordError::Submission(
                error @ (ArrivalCommitError::Codec(_) | ArrivalCommitError::RecordRejected(_)),
            ) => Self::NotRecorded(error),
            RecordError::Submission(error) => Self::Unknown(error),
        }
    }
}

pub(super) enum Command {
    Question(super::capability::Question),
    Restore(
        RecoveryInterrupt,
        oneshot::Sender<Result<Applied, OperationError>>,
    ),
    Entrance(NamedActorId, oneshot::Sender<Option<Entrance>>),
    Pause {
        force: bool,
        reply: oneshot::Sender<Acceptance>,
    },
    Harness {
        harness: circular_runtime::AgentHarnessName,
        binding: Option<crate::execution_profile::HarnessBinding>,
        reply: oneshot::Sender<()>,
    },
    Terminal {
        terminal: circular_runtime::AgentTerminalName,
        binding: Option<crate::harness_session::TerminalBinding>,
        reply: oneshot::Sender<()>,
    },
    ReleaseHarnessWaits {
        reply: oneshot::Sender<()>,
    },
    Depths {
        wake: Arc<crate::wake::Wake>,
        reply: oneshot::Sender<Vec<Asked>>,
    },
    Wire {
        actor: NamedActorId,
        message: Message,
    },
    Resume {
        interrupt: RecoveryInterrupt,
        reply: oneshot::Sender<Result<Resumed, OperationError>>,
    },
    Shutdown {
        body: circular_store::ProductShutdownBody,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Ended(Box<EndNotice>),
    Mint {
        container: NamedActorId,
        key: circular_runtime::InstanceKey,
        prototype: Arc<super::share::CellPrototype>,
        minted: Stamp<ActorId>,
        reply: Address,
        restore: bool,
        restoration: Option<CellRestore>,
    },
    RetireCell {
        container: NamedActorId,
        key: circular_runtime::InstanceKey,
        minted: Stamp<ActorId>,
        retired: Stamp<ActorId>,
    },
}

pub(crate) struct Asked {
    pub(crate) actor: NamedActorId,
    pub(crate) answer: oneshot::Receiver<Vec<super::inlet::EdgeDepth>>,
}

pub(crate) struct CellHand {
    commands: mpsc::UnboundedSender<Command>,
    restoration: BTreeMap<circular_runtime::InstanceKey, CellRestore>,
    recovery: Option<CellForwardRecovery>,
}

struct CellForwardRecovery {
    through: ArrivalIndex,
    unresolved: BTreeMap<ArrivalIndex, BTreeSet<EdgeId>>,
}

impl CellForwardRecovery {
    fn for_column(
        rows: &ColumnRows,
        history: &ActorHistory,
        producers: &BTreeMap<ActorId, Rest>,
    ) -> Option<Self> {
        let through = rows.arrivals.last()?.index;
        let mut targets = BTreeMap::<_, BTreeSet<_>>::new();
        for prototype in history.exact.values().filter_map(|s| s.prototype.as_ref()) {
            for (outer, inner) in prototype.graph.forward_edges() {
                targets.entry(outer).or_default().extend(inner);
            }
        }
        if targets.is_empty() {
            return None;
        }
        let mut unresolved = BTreeMap::new();
        for arrival in &rows.arrivals {
            let Some(edges) = arrival.route.as_ref().and_then(|edge| targets.get(edge)) else {
                continue;
            };
            let sender = arrival.event.stamp();
            let evidence = producers.get(sender.producer());
            for edge in edges {
                if !matches!(evidence, Some(Rest::Held(_, Ok(settled))) if settled.covers(edge, sender.sequence()))
                {
                    unresolved
                        .entry(arrival.index)
                        .or_insert_with(BTreeSet::new)
                        .insert(edge.clone());
                }
            }
        }
        Some(Self {
            through,
            unresolved,
        })
    }
}

impl CellHand {
    /// For a recorded boundary return exactly the inner edges without a receipt.
    /// Inputs beyond the boot prefix are new and use all of their own targets.
    pub(super) fn unresolved(&mut self, index: ArrivalIndex) -> Option<BTreeSet<EdgeId>> {
        let recovery = self.recovery.as_mut()?;
        if index > recovery.through {
            self.recovery = None;
            return None;
        }
        Some(recovery.unresolved.remove(&index).unwrap_or_default())
    }

    fn new(commands: mpsc::UnboundedSender<Command>) -> Self {
        Self {
            commands,
            restoration: BTreeMap::new(),
            recovery: None,
        }
    }

    pub(super) fn retain(&mut self, lifecycle: &crate::instance_journal::InstanceLifecycle) {
        self.restoration
            .retain(|key, _| lifecycle.get(key).is_some());
    }

    #[cfg(test)]
    pub(super) fn for_test() -> Self {
        Self::new(mpsc::unbounded_channel().0)
    }

    pub(crate) fn mint(
        &mut self,
        container: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        prototype: Arc<super::share::CellPrototype>,
        minted: Stamp<ActorId>,
        reply: Address,
        restore: bool,
    ) {
        let restoration = self.restoration.remove(key).filter(|_| restore);
        let _ = self.commands.send(Command::Mint {
            container: container.clone(),
            key: key.clone(),
            prototype,
            minted,
            reply,
            restore,
            restoration,
        });
    }

    pub(crate) fn retire(
        &self,
        container: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        minted: Stamp<ActorId>,
        retired: Stamp<ActorId>,
    ) {
        let _ = self.commands.send(Command::RetireCell {
            container: container.clone(),
            key: key.clone(),
            minted,
            retired,
        });
    }
}

struct Lifetime {
    notice: Option<EndNotice>,
    end_claim: super::actor::EndClaim,
}

/// Assembly gives each life its own completion and issuer handoff channels.
/// The JoinHandle is moved into this notice, so no later sweep owns its result.
pub(super) struct EndNotice {
    actor: NamedActorId,
    address: Address,
    result: Option<Result<super::actor::Ended, EndReason>>,
    end_claim: Option<Arc<super::actor::EndWrite>>,
    task: oneshot::Receiver<tokio::task::JoinHandle<()>>,
    handoff: oneshot::Sender<Result<Option<Issuer>, EndReason>>,
    commands: mpsc::UnboundedSender<Command>,
}

impl Drop for Lifetime {
    fn drop(&mut self) {
        let mut notice = self.notice.take().expect("one notice per life");
        notice.end_claim = self.end_claim.lock().expect("terminal claim").take();
        let commands = notice.commands.clone();
        let _ = commands.send(Command::Ended(Box::new(notice)));
    }
}

pub(crate) struct CellStood {
    pub(crate) key: circular_runtime::InstanceKey,
    pub(crate) minted: Stamp<ActorId>,
    pub(crate) wires: BTreeMap<RevisionEpochId, BTreeMap<EdgeId, Vec<super::share::OutWire>>>,
}

struct Cell {
    owner: Address,
    minted: Stamp<ActorId>,
    superseded: bool,
    shapes: BTreeMap<NamedActorId, AssemblyShare>,
    credits: BTreeMap<EdgeId, Credit>,
    forward_history:
        BTreeMap<RevisionEpochId, Arc<BTreeMap<EdgeId, Vec<super::share::OutletShape>>>>,
}

impl Cell {
    fn record_forwards(
        &mut self,
        revision: RevisionEpochId,
        forwards: &BTreeMap<EdgeId, Vec<super::share::OutletShape>>,
        rebound: bool,
    ) -> bool {
        if let Some((_, old)) = self.forward_history.last_key_value()
            && old.as_ref() == forwards
        {
            if rebound {
                self.forward_history.insert(revision, old.clone());
            }
            return rebound;
        }
        self.forward_history
            .insert(revision, Arc::new(forwards.clone()));
        true
    }
}

struct PreparedCell {
    container: NamedActorId,
    key: circular_runtime::InstanceKey,
    minted: Stamp<ActorId>,
    prototype: Arc<super::share::CellPrototype>,
    next_actors: BTreeMap<NamedActorId, AssemblyShare>,
    next_forwards: BTreeMap<EdgeId, Vec<super::share::OutletShape>>,
    new_credits: BTreeMap<EdgeId, Credit>,
    renewed: BTreeSet<EdgeId>,
    removed: Vec<NamedActorId>,
    raised: Vec<NamedActorId>,
    changed: Vec<NamedActorId>,
    touched: Vec<NamedActorId>,
    stood_actors: Vec<NamedActorId>,
    unstood: Vec<NamedActorId>,
}

#[derive(Clone)]
pub(crate) struct Pipeline {
    approvals: crate::runtime_approval::ApprovalReturns,
    time: Arc<TimeActor>,
    preparation: Preparation,
    commands: mpsc::UnboundedSender<Command>,
    fatal_end: Arc<FatalEnd>,
    execution: Arc<std::sync::Mutex<Execution>>,
    published: Arc<arc_swap::ArcSwap<SystemPublication>>,
    #[cfg(test)]
    system_end: Arc<tokio::sync::Notify>,
}

enum Execution {
    Standing(tokio::runtime::Runtime),
    Reclaimed,
}

#[derive(Debug)]
pub(crate) struct Stopped;

/// One boot fold, consumed when System stands. Issuers and settlement evidence
/// move to their owners through the existing resting-actor materials.
#[derive(Clone, Default)]
pub(crate) struct Boot {
    state: SystemFold,
    issuers: BTreeMap<ActorId, Issuer>,
    settled: BTreeMap<ActorId, super::outlet::Settled>,
    unread: BTreeMap<ActorId, (Stamp<ActorId>, String)>,
    lives: super::record::LifeStarts,
}

impl Boot {
    pub(crate) const fn last_question(&self) -> Option<RevisionEpochId> {
        self.state.last_question
    }

    pub(crate) fn settled_map(&self) -> &BTreeMap<ActorId, super::outlet::Settled> {
        &self.settled
    }

    pub(crate) fn lives(&self) -> &super::record::LifeStarts {
        &self.lives
    }

    pub(crate) fn next_index(&self, actor: &ActorId) -> Option<ArrivalIndex> {
        self.issuers.get(actor).map(Issuer::next_index)
    }

    pub(crate) fn next_indices(&self) -> BTreeMap<ActorId, ArrivalIndex> {
        self.issuers
            .iter()
            .map(|(actor, issuer)| (actor.clone(), issuer.next_index()))
            .collect()
    }

    pub(crate) fn issuer_emissions(
        &self,
        actor: &ActorId,
    ) -> Option<(Option<circular_core::Sequence>, Option<circular_core::Hlc>)> {
        self.issuers.get(actor).map(Issuer::emissions)
    }

    pub(crate) fn to_value(&self) -> Result<circular_core::Value, String> {
        use circular_core::Value as V;
        let opt_u64 = |v: Option<u64>| v.map_or(V::Null, V::UInt);
        let opt_hlc = |v: Option<circular_core::Hlc>| match v {
            None => V::Null,
            Some(h) => V::array([V::UInt(h.l().get()), V::UInt(h.c().get())]),
        };
        let issuers = self
            .issuers
            .iter()
            .map(|(actor, issuer)| {
                let (s_own, s_last, e_own, e_last, next) = issuer.snapshot_parts();
                Ok(V::array([
                    circular_store::record_actor_value(actor).map_err(|e| format!("{e:?}"))?,
                    opt_hlc(s_own),
                    opt_u64(s_last.map(circular_core::Sequence::get)),
                    opt_hlc(e_own),
                    opt_u64(e_last.map(circular_core::Sequence::get)),
                    V::UInt(next.get()),
                ]))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let settled = self
            .settled
            .iter()
            .map(|(actor, s)| {
                Ok(V::array([
                    circular_store::record_actor_value(actor).map_err(|e| format!("{e:?}"))?,
                    s.to_value()?,
                ]))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let unread = self
            .unread
            .iter()
            .map(|(actor, (at, reason))| {
                let mut stamp = Vec::new();
                circular_store::push_stamp(&mut stamp, at).map_err(|e| format!("{e:?}"))?;
                Ok(V::array([
                    circular_store::record_actor_value(actor).map_err(|e| format!("{e:?}"))?,
                    V::bytes(stamp),
                    V::string(reason.clone()),
                ]))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let lives = self
            .lives
            .entries()
            .map(|(actor, start)| {
                let mut stamp = Vec::new();
                circular_store::push_stamp(&mut stamp, start.at()).map_err(|e| format!("{e:?}"))?;
                Ok(V::array([
                    circular_store::record_actor_value(actor).map_err(|e| format!("{e:?}"))?,
                    V::UInt(start.index().get()),
                    V::bytes(stamp),
                ]))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(V::array([
            self.state.to_value()?,
            V::Array(issuers),
            V::Array(settled),
            V::Array(unread),
            V::Array(lives),
        ]))
    }

    pub(crate) fn from_value(value: &circular_core::Value) -> Option<Self> {
        use circular_core::{Hlc, LogicalCounter, Sequence, Tick, Value as V};
        let [
            state,
            V::Array(issuers),
            V::Array(settled),
            V::Array(unread),
            V::Array(lives),
        ] = value.as_array()?
        else {
            return None;
        };
        let decode_hlc = |v: &V| -> Option<Option<Hlc>> {
            match v {
                V::Null => Some(None),
                V::Array(items) => {
                    let [V::UInt(l), V::UInt(c)] = items.as_slice() else {
                        return None;
                    };
                    Some(Some(Hlc::new(Tick::new(*l), LogicalCounter::new(*c))))
                }
                _ => None,
            }
        };
        let decode_seq = |v: &V| -> Option<Option<Sequence>> {
            match v {
                V::Null => Some(None),
                V::UInt(s) => Some(Some(Sequence::new(*s).ok()?)),
                _ => None,
            }
        };
        let mut issuer_map = BTreeMap::new();
        for row in issuers {
            let [actor, s_own, s_last, e_own, e_last, V::UInt(next)] = row.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            issuer_map.insert(
                actor.clone(),
                Issuer::from_snapshot_parts(
                    actor,
                    decode_hlc(s_own)?,
                    decode_seq(s_last)?,
                    decode_hlc(e_own)?,
                    decode_seq(e_last)?,
                    ArrivalIndex::new(*next),
                ),
            );
        }
        let mut settled_map = BTreeMap::new();
        for row in settled {
            let [actor, s] = row.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            settled_map.insert(actor, super::outlet::Settled::from_value(s)?);
        }
        let mut unread_map = BTreeMap::new();
        for row in unread {
            let [actor, V::Bytes(stamp_bytes), V::String(reason)] = row.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            let mut cursor = 0;
            let stamp = circular_store::take_stamp(stamp_bytes, &mut cursor)?;
            if cursor != stamp_bytes.len() {
                return None;
            }
            unread_map.insert(actor, (stamp, reason.clone()));
        }
        let mut life_entries = Vec::with_capacity(lives.len());
        for row in lives {
            let [actor, V::UInt(index), V::Bytes(stamp_bytes)] = row.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            let mut cursor = 0;
            let stamp = circular_store::take_stamp(stamp_bytes, &mut cursor)?;
            if cursor != stamp_bytes.len() {
                return None;
            }
            life_entries.push((
                actor,
                super::record::LifeStart::from_parts(ArrivalIndex::new(*index), stamp),
            ));
        }
        Some(Self {
            state: SystemFold::from_value(state)?,
            issuers: issuer_map,
            settled: settled_map,
            unread: unread_map,
            lives: super::record::LifeStarts::from_entries(life_entries),
        })
    }

    pub(crate) fn retain(
        &mut self,
        record: &circular_store::Record<circular_store::ProductStore>,
    ) -> Result<(), String> {
        if let Some(revision) = super::edit::system_question(record) {
            self.state.last_question = Some(revision);
        }
        if let Some(body) = SystemBody::read(record)? {
            self.state.apply(record.header().at(), &body);
        }
        let owner = super::record::owner(record);
        if owner == &ActorId::System(circular_plan::SystemActor::Edit) {
            return Ok(());
        }
        self.lives.retain(record);
        if let Err(error) = super::outlet::settle(&mut self.settled, record) {
            latest_unread(&mut self.unread, owner, record.header().at(), &error);
        }
        self.issuers
            .entry(owner.clone())
            .or_insert_with(|| Issuer::new(owner.clone()))
            .retain(record)
    }
}

impl Pipeline {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start(
        clock: Arc<dyn circular_core::TickSource>,
        stream: StreamId,
        journal: crate::ProductDurableArrivalJournal,
        execution: Arc<crate::execution_profile::ProductExecutionProfile>,
        approvals: &crate::RuntimeApprovalQueue,
        boot: Boot,
        opening: Opening,
        restoration: RestorationAssembly,
        edit: super::capability::Root<super::capability::Edit>,
    ) -> Result<(Self, FirstStep), StartFailure> {
        Self::spawn(
            clock,
            stream,
            journal,
            execution,
            approvals,
            boot,
            opening,
            restoration,
            edit,
        )
        .map_err(|error| StartFailure::Io(error.to_string()))?
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn(
        clock: Arc<dyn circular_core::TickSource>,
        stream: StreamId,
        journal: crate::ProductDurableArrivalJournal,
        execution: Arc<crate::execution_profile::ProductExecutionProfile>,
        approvals: &crate::RuntimeApprovalQueue,
        boot: Boot,
        opening: Opening,
        restoration: RestorationAssembly,
        edit: super::capability::Root<super::capability::Edit>,
    ) -> std::io::Result<Result<(Self, FirstStep), StartFailure>> {
        let actor = ActorId::System(circular_plan::SystemActor::Pipeline);
        let column = journal.open_column(&actor).map_err(std::io::Error::other)?;
        let Boot {
            state,
            mut issuers,
            mut settled,
            mut unread,
            lives,
        } = boot;
        let issuer = issuers.remove(&actor).unwrap_or_else(|| Issuer::new(actor));
        let applied = match state.last_question {
            None => Applied::At(RevisionEpochId::EMPTY),
            Some(_) => Applied::NotRestored,
        };
        let published = Arc::new(arc_swap::ArcSwap::from_pointee(SystemPublication {
            state: Arc::new(state.clone()),
            applied,
            unstood: applied.revision().map(|_| Arc::default()),
            harnesses: Arc::new(bound_harnesses(&execution)),
            ..SystemPublication::default()
        }));
        let fatal_end = Arc::new(FatalEnd {
            outcome: std::sync::OnceLock::new(),
            reclaimed: std::sync::atomic::AtomicBool::new(false),
            wake: crate::wake::Wake::new()?,
            publication_wake: execution.publication_wake(),
        });
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_time()
            .thread_name("circular-actor")
            .build()?;
        let approvals = approvals.start(runtime.handle()).ok_or_else(|| {
            std::io::Error::other("the approval ledger is already standing or unavailable")
        })?;
        let time = Arc::new(TimeActor::spawn(runtime.handle(), clock, &execution));
        let (commands, inbox) = mpsc::unbounded_channel();
        let own = commands.clone();
        let ceiling_changes = journal.ceiling_changes();
        let preparation = Preparation::spawn(runtime.handle());
        let edit_approvals = approvals.clone();
        let mut system = System {
            edit,
            restoration: Some(restoration),
            runtime: runtime.handle().clone(),
            stream,
            journal,
            ceiling_changes,
            column,
            time: time.clone(),
            execution,
            approvals,
            members: BTreeMap::new(),
            retiring: Vec::new(),
            resting: issuers
                .into_iter()
                .map(|(actor, issuer)| {
                    let settled = match unread.remove(&actor) {
                        Some((at, reason)) if lives.holds(&actor, &at) => Err(reason),
                        _ => Ok(settled.remove(&actor).unwrap_or_default()),
                    };
                    (actor, Rest::Held(issuer, settled))
                })
                .collect(),
            state,
            published: published.clone(),
            issuer,
            preparation: preparation.clone(),
            shapes: BTreeMap::new(),
            credits: BTreeMap::new(),
            commands: own,
            cells: BTreeMap::new(),
            cell_epoch_floor: BTreeMap::new(),
            prototypes: BTreeMap::new(),
            refused: BTreeMap::new(),
            applied,
            stood: Arc::default(),
            scopes: ReadShare::default().scopes,
            mounts: Arc::default(),
        };
        let mut lifetime = SystemLifetime {
            end: fatal_end.clone(),
            outcome: Ok(false),
        };
        let (first, first_step) = oneshot::channel();
        #[cfg(test)]
        let system_end = Arc::new(tokio::sync::Notify::new());
        #[cfg(test)]
        let test_end = system_end.clone();
        let task = runtime.spawn(async move {
            match system.open(opening).await {
                Ok(step) => {
                    let _ = first.send(Ok(step));
                    #[cfg(test)]
                    let outcome = tokio::select! {
                        outcome = system.live(inbox) => outcome,
                        _ = test_end.notified() => panic!("System test end"),
                    };
                    #[cfg(not(test))]
                    let outcome = system.live(inbox).await;
                    lifetime.outcome = outcome;
                }
                Err(failure) => {
                    let _ = first.send(Err(failure));
                }
            }
            drop(lifetime);
        });
        drop(task);
        let step = match first_step.blocking_recv() {
            Ok(Ok(step)) => step,
            Ok(Err(failure)) => return Ok(Err(failure)),
            Err(_) => {
                return Ok(Err(StartFailure::Io(
                    "System ended before its first record".into(),
                )));
            }
        };
        Ok(Ok((
            Self {
                approvals: edit_approvals,
                time,
                preparation,
                commands,
                fatal_end,
                execution: Arc::new(std::sync::Mutex::new(Execution::Standing(runtime))),
                published,
                #[cfg(test)]
                system_end,
            },
            step,
        )))
    }

    /// Release this pipeline's executor even when an earlier reader retains a handle.
    /// This is an unrecorded failure disposition, never a Pause or Shutdown fact.
    pub(crate) fn reclaim(&self) {
        self.fatal_end.reclaimed.store(true, Ordering::Release);
        let previous = std::mem::replace(
            &mut *self
                .execution
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            Execution::Reclaimed,
        );
        if let Execution::Standing(runtime) = previous {
            drop(runtime);
        }
    }

    pub(crate) fn fatal_end(&self) -> Arc<FatalEnd> {
        self.fatal_end.clone()
    }

    fn operation_stopped(&self, _: Stopped) -> OperationError {
        match self.fatal_end.reason() {
            Some(reason) => OperationError::Fatal(reason.clone()),
            None => OperationError::Stopped,
        }
    }

    fn ask<T>(&self, command: impl FnOnce(oneshot::Sender<T>) -> Command) -> Result<T, Stopped> {
        let (reply, answer) = oneshot::channel();
        self.commands.send(command(reply)).map_err(|_| Stopped)?;
        answer.blocking_recv().map_err(|_| Stopped)
    }

    pub(crate) fn restore(&self, interrupt: RecoveryInterrupt) -> Result<Applied, OperationError> {
        self.ask(|reply| Command::Restore(interrupt, reply))
            .map_err(|stopped| self.operation_stopped(stopped))?
    }

    pub(crate) fn start_edit<T>(
        &self,
        assembly: super::edit::Assembly,
        boot: super::edit::Live,
        column: crate::ColumnJournal,
        bindings: crate::execution_profile::AuthoringBindings,
        place: impl FnOnce(super::edit::Opened) -> T,
    ) -> Result<T, String> {
        let accepted = assembly.accepted(self.commands.clone());
        let (opened, publisher, inbox) = assembly.into_parts();
        let placed = place(opened);
        let spawn = super::edit::Spawn {
            approvals: self.approvals.clone(),
            column,
            boot,
            accepted,
            publisher,
            time: self.time.clone(),
            bindings,
            preparation: self.preparation.clone(),
        };
        let execution = self
            .execution
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Execution::Standing(runtime) = &*execution else {
            return Err("the actor kernel stopped".into());
        };
        let (_, ready) = super::edit::spawn(runtime.handle(), spawn, inbox);
        drop(execution);
        ready
            .blocking_recv()
            .map_err(|_| "edit stopped before its first publication".to_owned())?;
        Ok(placed)
    }

    pub(crate) fn entrance(&self, actor: &NamedActorId) -> Result<Option<Entrance>, Stopped> {
        self.ask(|reply| Command::Entrance(actor.clone(), reply))
    }

    pub(crate) fn pause(&self, force: bool) -> Acceptance {
        self.ask(|reply| Command::Pause { force, reply })
            .map_err(|_| RejectionReason::ArrivalRecorderStopped)?
    }

    pub(crate) fn bind_harness(
        &self,
        harness: circular_runtime::AgentHarnessName,
        binding: Option<crate::execution_profile::HarnessBinding>,
    ) -> Result<(), Stopped> {
        self.ask(|reply| Command::Harness {
            harness,
            binding,
            reply,
        })
    }

    pub(crate) fn bind_terminal(
        &self,
        terminal: circular_runtime::AgentTerminalName,
        binding: Option<crate::harness_session::TerminalBinding>,
    ) -> Result<(), Stopped> {
        self.ask(|reply| Command::Terminal {
            terminal,
            binding,
            reply,
        })
    }

    pub(crate) fn release_harness_waits(&self) -> Result<(), Stopped> {
        self.ask(|reply| Command::ReleaseHarnessWaits { reply })
    }

    pub(crate) fn edge_depths(&self, wake: Arc<crate::wake::Wake>) -> Result<Vec<Asked>, Stopped> {
        self.ask(|reply| Command::Depths { wake, reply })
    }

    pub(crate) fn wire(
        &self,
        actor: NamedActorId,
        question: super::inlet::WireQuestion,
        reply: crate::wake::WakeReply<Result<Option<super::share::InletWire>, &'static str>>,
    ) -> Result<(), Stopped> {
        self.read_inlet(actor, Message::Wire(question, reply))
    }

    pub(crate) fn latest_received(
        &self,
        actor: NamedActorId,
        reply: crate::wake::WakeReply<super::inlet::LatestReceived>,
    ) -> Result<(), Stopped> {
        self.read_inlet(actor, Message::LatestReceived(reply))
    }

    fn read_inlet(&self, actor: NamedActorId, message: Message) -> Result<(), Stopped> {
        self.commands
            .send(Command::Wire { actor, message })
            .map_err(|_| Stopped)
    }

    /// Resolve once when opening; subsequent fragments use only the effect's sender.
    pub(crate) fn session_signal(
        &self,
        actor: &NamedActorId,
        subscriber: crate::harness_session::SignalSender,
    ) -> Result<bool, Stopped> {
        let Some(entrance) = self.entrance(actor)? else {
            return Ok(false);
        };
        Ok(entrance
            .address
            .send(Message::SessionSignal(subscriber))
            .is_ok())
    }

    pub(crate) fn resize_terminal(
        &self,
        actor: &NamedActorId,
        cols: u64,
        rows: u64,
        reply: crate::harness_session::KeyReply,
    ) -> Result<(), RejectionReason> {
        let entrance = self
            .entrance(actor)
            .map_err(|_| RejectionReason::Unresolved)?
            .ok_or(RejectionReason::Unresolved)?;
        entrance
            .address
            .send(Message::ResizeTerminal { cols, rows, reply })
            .map_err(|_| RejectionReason::EndedBeforeAnswering)
    }

    pub(crate) fn resume(&self, interrupt: RecoveryInterrupt) -> Result<Resumed, OperationError> {
        self.ask(|reply| Command::Resume { interrupt, reply })
            .map_err(|stopped| self.operation_stopped(stopped))?
    }

    pub(crate) fn publication(&self) -> Arc<SystemPublication> {
        self.published.load_full()
    }

    pub(crate) fn published(&self) -> Arc<arc_swap::ArcSwap<SystemPublication>> {
        self.published.clone()
    }

    #[cfg(test)]
    pub(crate) fn end_for_test(&self) {
        self.system_end.notify_one();
    }

    /// Stop members, commit System's final fact, then answer. That submission
    /// also closes the writer, including interrupted recovery.
    pub(crate) fn shutdown(&self, body: circular_store::ProductShutdownBody) -> Result<(), String> {
        self.ask(|reply| Command::Shutdown { body, reply })
            .map_err(|_| "System stopped before shutdown".to_owned())?
    }
}

fn bound_harnesses(
    execution: &crate::execution_profile::ProductExecutionProfile,
) -> Vec<BoundHarness> {
    execution
        .bound_harnesses()
        .map(|(harness, binding)| {
            (
                harness.clone(),
                binding.program.clone().expect("bound program"),
                binding.settings.clone(),
                binding.session.as_ref().and_then(|s| s.pool().cloned()),
            )
        })
        .collect()
}

struct Retiring {
    actor: NamedActorId,
    address: Address,
    handoff: Option<super::actor::Handoff>,
}

/// A new life whose address can already receive its assembly messages.
struct PreparedLaunch {
    runtime: tokio::runtime::Handle,
    life: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    join: oneshot::Sender<tokio::task::JoinHandle<()>>,
}

impl PreparedLaunch {
    fn start(self) -> tokio::task::AbortHandle {
        let task = self.runtime.spawn(self.life);
        let abort = task.abort_handle();
        let _ = self.join.send(task);
        abort
    }
}

#[derive(Default)]
struct RefusedMember {
    applied: Option<Material>,
    prior: Option<PriorChannel>,
}

struct Member {
    address: Address,
    task: super::actor::Handoff,
    actor_type: ActorType,
    birth: RevisionEpochId,
    prior: Vec<PriorChannel>,
}

struct System {
    edit: super::capability::Root<super::capability::Edit>,
    restoration: Option<RestorationAssembly>,
    runtime: tokio::runtime::Handle,
    shapes: BTreeMap<NamedActorId, AssemblyShare>,
    credits: BTreeMap<EdgeId, Credit>,
    stream: StreamId,
    journal: crate::ProductDurableArrivalJournal,
    ceiling_changes:
        tokio::sync::mpsc::UnboundedReceiver<crate::product_arrival_journal::JournalCeilingChange>,
    column: crate::ColumnJournal,
    time: Arc<TimeActor>,
    execution: Arc<crate::execution_profile::ProductExecutionProfile>,
    approvals: crate::runtime_approval::ApprovalReturns,
    members: BTreeMap<NamedActorId, Member>,
    retiring: Vec<Retiring>,
    resting: BTreeMap<ActorId, Rest>,
    state: SystemFold,
    published: Arc<arc_swap::ArcSwap<SystemPublication>>,
    issuer: Issuer,
    preparation: Preparation,
    commands: mpsc::UnboundedSender<Command>,
    cells: BTreeMap<NamedActorId, BTreeMap<circular_runtime::InstanceKey, Cell>>,
    cell_epoch_floor: BTreeMap<NamedActorId, RevisionEpochId>,
    prototypes: BTreeMap<NamedActorId, BTreeMap<RevisionEpochId, Arc<super::share::CellPrototype>>>,
    /// System keeps the last material it tried for a failed or ended member outside a replicator cell.
    /// A change to that material permits another attempt.
    refused: BTreeMap<NamedActorId, RefusedMember>,
    applied: Applied,
    stood: Arc<BTreeSet<NamedActorId>>,
    scopes: Arc<circular_plan::ScopeRoleTable>,
    mounts: Arc<BTreeMap<PlanExportKey, Arc<MountEntrance>>>,
}

impl System {
    async fn live(mut self, mut inbox: mpsc::UnboundedReceiver<Command>) -> Result<bool, Fatal> {
        let mut ceiling_open = true;
        loop {
            let command = tokio::select! {
                command = inbox.recv() => match command {
                    Some(command) => command,
                    None => break,
                },
                change = self.ceiling_changes.recv(), if ceiling_open => {
                    let Some(change) = change else {
                        ceiling_open = false;
                        continue;
                    };
                    let revision = change.revision;
                    if let Err(error) = self.record_facts(revision, vec![change.fact()]).await {
                        self.background_record_error("journal ceiling health was not recorded", error)?;
                    }
                    continue;
                }
            };
            match command {
                Command::Question(question) => match self.question(question).await {
                    Ok(()) => {}
                    Err(OperationError::Fatal(fatal)) => return Err(fatal),
                    Err(OperationError::Recording(RecordError::Submission(reason))) => {
                        return Err(Fatal::RecordOwnerFailed(reason));
                    }
                    Err(error) => {
                        self.execution.diagnostics().send(format!(
                            "circular-kernel: edit question could not be recorded: {error}"
                        ));
                        return Ok(false);
                    }
                },
                Command::Restore(interrupt, reply) => {
                    let result = self.restore_requested(interrupt, true).await;
                    let ended = Self::operation_end(&result);
                    let _ = reply.send(result);
                    ended?;
                }
                Command::Entrance(actor, reply) => {
                    let entrance = self.members.get(&actor).map(|member| {
                        Entrance::of(member.address.clone(), self.execution.diagnostics())
                    });
                    let _ = reply.send(entrance);
                }
                Command::Pause { force, reply } => {
                    let revision = self.state.last_question.unwrap_or(RevisionEpochId::EMPTY);
                    let accepted = self
                        .record(revision, SystemBody::PauseAccepted { force })
                        .await;
                    if accepted.is_ok() {
                        for member in self.members.values() {
                            let _ = member
                                .address
                                .send(Message::Control(Control::Pause { force }));
                        }
                    }
                    let _ = reply.send(accepted.map_err(|error| {
                        if self.recorder_stopped(&error) {
                            RejectionReason::ArrivalRecorderStopped
                        } else {
                            RejectionReason::LifecyclePersistenceFailed
                        }
                    }));
                }
                Command::Harness {
                    harness,
                    binding,
                    reply,
                } => {
                    self.bind_harness(harness, binding);
                    let _ = reply.send(());
                }
                Command::Terminal {
                    terminal,
                    binding,
                    reply,
                } => {
                    self.bind_terminal(terminal, binding);
                    let _ = reply.send(());
                }
                Command::ReleaseHarnessWaits { reply } => {
                    self.release_harness_waits();
                    let _ = reply.send(());
                }
                Command::Depths { wake, reply } => {
                    let asked =
                        self.members
                            .iter()
                            .map(|(actor, member)| {
                                let (ask, answer) = oneshot::channel();
                                let _ = member.address.send(Message::Depths(
                                    crate::wake::WakeReply::new(ask, wake.clone()),
                                ));
                                Asked {
                                    actor: actor.clone(),
                                    answer,
                                }
                            })
                            .collect();
                    let _ = reply.send(asked);
                }
                Command::Wire { actor, message } => {
                    if let Some(member) = self.members.get(&actor) {
                        let _ = member.address.send(message);
                    }
                }
                Command::Resume { interrupt, reply } => {
                    let result = self.resume_requested(interrupt).await;
                    let ended = Self::operation_end(&result);
                    let _ = reply.send(result);
                    ended?;
                }
                request @ (Command::Mint { .. } | Command::RetireCell { .. }) => {
                    self.cell_command(request).await?
                }
                Command::Ended(notice) => {
                    let revision = self.state.last_question.unwrap_or(RevisionEpochId::EMPTY);
                    if let Err(error) = self.ended(*notice, revision).await {
                        self.background_record_error("member end was not recorded", error)?;
                    }
                }
                Command::Shutdown { body, reply } => {
                    let revision = self.state.last_question.unwrap_or(RevisionEpochId::EMPTY);
                    let result = self
                        .shutdown(revision, body, &mut inbox)
                        .await
                        .map_err(|error| self.operation_record_error(error));
                    let ended = match &result {
                        Err(OperationError::Fatal(reason)) => Err(reason.clone()),
                        Ok(()) => Ok(true),
                        Err(_) => Ok(false),
                    };
                    let _ = reply.send(result.map_err(|error| error.to_string()));
                    return ended;
                }
            }
        }
        Ok(false)
    }

    async fn cell_command(&mut self, request: Command) -> Result<(), Fatal> {
        match request {
            Command::Mint {
                container,
                key,
                prototype,
                minted,
                reply,
                restore,
                restoration,
            } => {
                self.mint(
                    &container,
                    &key,
                    &prototype,
                    &minted,
                    reply,
                    restore,
                    restoration,
                )
                .await?;
            }
            Command::RetireCell {
                container,
                key,
                minted,
                retired,
            } => {
                if !self.retire_cell(&container, &key, &minted)
                    && self
                        .cells
                        .get(&container)
                        .is_some_and(|cells| cells.contains_key(&key))
                {
                    self.reject_cell_request(&container, &retired).await?;
                }
            }
            _ => unreachable!("only cell requests enter cell_command"),
        }
        Ok(())
    }

    async fn shutdown(
        &mut self,
        revision: RevisionEpochId,
        body: circular_store::ProductShutdownBody,
        inbox: &mut mpsc::UnboundedReceiver<Command>,
    ) -> Result<(), RecordError> {
        for member in self.members.values() {
            let _ = member.address.stop();
        }
        let mut failure = None;
        while !self.members.is_empty() || !self.retiring.is_empty() {
            let Some(command) = inbox.recv().await else {
                unreachable!("System holds its own command sender");
            };
            match command {
                request @ (Command::Mint { .. } | Command::RetireCell { .. }) => {
                    self.cell_command(request).await.map_err(
                        |Fatal::RecordOwnerFailed(error)| RecordError::Submission(error),
                    )?;
                }
                Command::Ended(notice) => {
                    if let Err(error) = self.finish_ended(*notice, revision, false).await {
                        if self.recorder_stopped(&error) {
                            return Err(error);
                        }
                        failure.get_or_insert(error);
                    }
                }
                _ => {}
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        self.record_shutdown(revision, body).await
    }

    fn bind_harness(
        &mut self,
        harness: circular_runtime::AgentHarnessName,
        binding: Option<crate::execution_profile::HarnessBinding>,
    ) {
        self.execution = Arc::new(
            (*self.execution)
                .clone()
                .with_agent_binding(harness.clone(), binding),
        );
        let executor = self.execution.resolved_agent_binding(&harness);
        self.publish_with(Arc::new(bound_harnesses(&self.execution)));
        for member in self
            .members
            .values()
            .filter(|member| member.actor_type == ActorType::Agent)
        {
            let _ = member.address.send(Message::Control(Control::Harness {
                harness: harness.clone(),
                executor: executor.clone(),
            }));
        }
    }

    fn bind_terminal(
        &mut self,
        terminal: circular_runtime::AgentTerminalName,
        binding: Option<crate::harness_session::TerminalBinding>,
    ) {
        let executor = binding.clone();
        self.execution = Arc::new(
            (*self.execution)
                .clone()
                .with_terminal_binding(terminal.clone(), binding),
        );
        for member in self
            .members
            .values()
            .filter(|member| member.actor_type == ActorType::Agent)
        {
            let _ = member.address.send(Message::Control(Control::Terminal {
                terminal: terminal.clone(),
                binding: executor.clone(),
            }));
        }
    }

    fn release_harness_waits(&mut self) {
        for member in self
            .members
            .values()
            .filter(|member| member.actor_type == ActorType::Agent)
        {
            let _ = member
                .address
                .send(Message::Control(Control::ReleaseHarnessWaits));
        }
    }

    async fn stamp(
        &mut self,
        revision: RevisionEpochId,
        origin: Option<circular_core::Tick>,
    ) -> Result<Stamp<ActorId>, String> {
        let sample = match origin {
            Some(sample) => sample,
            None => self.time.query_tick().await.ok_or("time actor stopped")?,
        };
        self.issuer
            .observation(sample, revision)
            .map_err(|e| format!("System stamp: {e:?}"))
    }

    fn recorder_stopped(&self, error: &RecordError) -> bool {
        match error {
            RecordError::Construction(_) => false,
            RecordError::Submission(error) => {
                matches!(error, ArrivalCommitError::CoordinatorGone)
                    || self.column.recorder_stop().is_some()
            }
        }
    }

    fn operation_record_error(&self, error: RecordError) -> OperationError {
        if self.recorder_stopped(&error) {
            let reason = self
                .column
                .recorder_stop()
                .map(|stop| stop.reason().clone())
                .unwrap_or_else(|| match error {
                    RecordError::Submission(reason) => reason,
                    RecordError::Construction(_) => {
                        unreachable!("construction does not stop the recorder")
                    }
                });
            OperationError::Fatal(Fatal::RecordOwnerFailed(reason))
        } else {
            OperationError::Recording(error)
        }
    }

    fn background_record_error(&self, context: &str, error: RecordError) -> Result<(), Fatal> {
        match self.operation_record_error(error) {
            OperationError::Fatal(fatal) => Err(fatal),
            error => {
                self.execution
                    .diagnostics()
                    .send(format!("circular-kernel: {context}: {error}"));
                Ok(())
            }
        }
    }

    /// Send records to the writer; the answer is the journal commit that carried them.
    async fn submit_raw(
        &self,
        records: Vec<circular_store::Record<circular_store::ProductStore>>,
    ) -> Result<u64, RecordError> {
        self.column
            .submit_records(records, Vec::new())
            .await
            .unwrap_or_else(|_| {
                Err(self
                    .column
                    .recorder_stop()
                    .map_or(ArrivalCommitError::CoordinatorGone, |stop| {
                        stop.reason().clone()
                    }))
            })
            .map_err(RecordError::Submission)
    }

    async fn rejection_record(
        &mut self,
        revision: RevisionEpochId,
        record: SystemFactKind,
    ) -> Result<circular_store::Record<circular_store::ProductStore>, RecordError> {
        let at = self.stamp(revision, None).await?;
        self.body_record(
            at.clone(),
            at.physical_time(),
            &SystemBody::RecordRejected { record },
        )
    }

    async fn record_rejection(
        &mut self,
        revision: RevisionEpochId,
        record: SystemFactKind,
    ) -> Result<(), RecordError> {
        let row = self.rejection_record(revision, record).await?;
        self.submit_raw(vec![row]).await.map(|_| ())
    }

    async fn construction_result<T>(
        &mut self,
        revision: RevisionEpochId,
        record: SystemFactKind,
        result: Result<T, RecordError>,
    ) -> Result<T, RecordError> {
        if record != SystemFactKind::RecordRejected
            && matches!(&result, Err(RecordError::Construction(_)))
        {
            self.record_rejection(revision, record).await?;
        }
        result
    }

    async fn submit(
        &mut self,
        records: Vec<(
            SystemFactKind,
            circular_store::Record<circular_store::ProductStore>,
        )>,
    ) -> Result<u64, RecordError> {
        let revision = records
            .first()
            .expect("nonempty System submission")
            .1
            .header()
            .at()
            .revision();
        let (names, records): (Vec<_>, Vec<_>) = records.into_iter().unzip();
        let result = self.submit_raw(records).await;
        if let Err(error) = &result
            && !self.recorder_stopped(error)
        {
            for name in names {
                if name != SystemFactKind::RecordRejected {
                    self.record_rejection(revision, name).await?;
                }
            }
        }
        result
    }

    async fn record_facts(
        &mut self,
        revision: RevisionEpochId,
        facts: Vec<DaemonFact>,
    ) -> Result<(), RecordError> {
        let mut records = Vec::with_capacity(facts.len());
        for fact in facts {
            let name = fact.name();
            let result = async {
                let at = self.stamp(revision, None).await?;
                let record = match fact {
                    DaemonFact::Health {
                        actor,
                        state,
                        reason,
                        since,
                    } => {
                        let fact = crate::actor_records::HealthFact {
                            actor,
                            state,
                            reason,
                            since,
                            mailbox_depths: None,
                            at: at.clone(),
                        };
                        let transition = crate::actor_records::health_transition(&fact)?;
                        crate::actor_records::actor_health_record(at, &transition)?
                    }
                };
                Ok(record)
            }
            .await;
            let record = self.construction_result(revision, name, result).await?;
            records.push((name, record));
        }
        if records.is_empty() {
            return Ok(());
        }
        self.submit(records).await?;
        Ok(())
    }

    /// The first step of this life: its first record, before any command is read.
    ///
    /// A created pipeline records its manifest and stream start at revision 0 in one submission.
    /// That step does not record a refusal: the manifest must be the column's first record
    /// (`engine::state_manifest`), so a refusal before it would stand in its place. A reopened
    /// pipeline records one restart at its last recorded question revision (0 without one), and a
    /// refusal is recorded as any System fact's is.
    async fn open(&mut self, opening: Opening) -> Result<FirstStep, StartFailure> {
        use circular_store::{Record, StructureRecord};
        match opening {
            Opening::Created {
                origin,
                manifest,
                stream_start,
            } => {
                let revision = RevisionEpochId::EMPTY;
                let at = self
                    .stamp(revision, Some(origin))
                    .await
                    .map_err(RecordError::Construction)?;
                let manifest = Record::Structure(StructureRecord::manifest(at, manifest));
                let at = self
                    .stamp(revision, Some(origin))
                    .await
                    .map_err(RecordError::Construction)?;
                let start = circular_store::stream_start_record(at, &stream_start)
                    .map_err(RecordError::Construction)?;
                let at = self.submit_raw(vec![manifest, start]).await?;
                self.publish();
                Ok(FirstStep { at })
            }
            Opening::Reopened { origin, restart } => {
                let revision = self.state.last_question.unwrap_or(RevisionEpochId::EMPTY);
                let row = async {
                    let at = self.stamp(revision, Some(origin)).await?;
                    Ok(circular_store::restart_record(at, &restart)?)
                }
                .await;
                let row = self
                    .construction_result(revision, SystemFactKind::Restart, row)
                    .await?;
                let at = self.submit(vec![(SystemFactKind::Restart, row)]).await?;
                self.publish();
                Ok(FirstStep { at })
            }
        }
    }

    async fn record_shutdown(
        &mut self,
        revision: RevisionEpochId,
        body: circular_store::ProductShutdownBody,
    ) -> Result<(), RecordError> {
        let at = self.stamp(revision, None).await?;
        self.submit(vec![(
            SystemFactKind::DaemonShutdown,
            circular_store::shutdown_record(at, &body)?,
        )])
        .await
        .map(|_| ())
    }

    fn sample_millis(&self, sample: circular_core::Tick) -> u64 {
        let millis =
            u128::from(sample.get()) * 1_000 / u128::from(self.time.ticks_per_second().max(1));
        u64::try_from(millis).unwrap_or(u64::MAX)
    }

    fn body_record(
        &self,
        at: Stamp<ActorId>,
        sample: circular_core::Tick,
        body: &SystemBody,
    ) -> Result<circular_store::Record<circular_store::ProductStore>, RecordError> {
        use circular_core::{Boundary, Ceilings, EncodedPayload, PayloadVersionTag};
        use circular_store::{
            ObservationBucket, ObservationItemKey, ObservationRecord, OpaqueId, Record,
            RecordOrigin,
        };
        let bytes =
            circular_core::encode(&body.to_value(), Ceilings::for_boundary(Boundary::Journal))
                .map_err(|error| RecordError::Construction(format!("System body: {error:?}")))?;
        let bucket = ObservationBucket::from_millis(self.sample_millis(sample));
        let origin = RecordOrigin::Stream;
        let item = ObservationItemKey::new(body.observation_name(), OpaqueId::new(0));
        let payload = EncodedPayload::new(PayloadVersionTag::FIRST, &bytes);
        let row = match body {
            SystemBody::Outcome { .. } | SystemBody::RecordRejected { .. } => {
                ObservationRecord::diagnostic(at, bucket, origin, item, payload)
            }
            _ => ObservationRecord::lifecycle(at, bucket, origin, item, payload),
        };
        Ok(Record::Observation(row))
    }

    async fn record(
        &mut self,
        revision: RevisionEpochId,
        body: SystemBody,
    ) -> Result<Stamp<ActorId>, RecordError> {
        let result = async {
            let sample = self
                .time
                .query_tick()
                .await
                .ok_or_else(|| RecordError::Construction("time actor stopped".into()))?;
            let at = self.stamp(revision, Some(sample)).await?;
            let row = self.body_record(at.clone(), sample, &body)?;
            Ok((at, row))
        }
        .await;
        let (at, row) = self
            .construction_result(revision, body.name(), result)
            .await?;
        self.submit(vec![(body.name(), row)]).await?;
        self.state.apply(&at, &body);
        self.publish();
        Ok(at)
    }

    fn publish(&self) {
        self.publish_with(self.published.load().harnesses.clone());
    }

    fn publish_with(&self, harnesses: Arc<Vec<BoundHarness>>) {
        self.published.store(Arc::new(SystemPublication {
            #[cfg(test)]
            shapes: Arc::new(self.shapes.clone()),
            state: Arc::new(self.state.clone()),
            applied: self.applied,
            stood: self.stood.clone(),
            unstood: self.applied.revision().map(|_| {
                self.refused
                    .keys()
                    .filter(|actor| self.shapes.contains_key(*actor))
                    .chain(
                        self.cells
                            .values()
                            .flat_map(|cells| cells.values())
                            .flat_map(|cell| cell.shapes.keys())
                            .filter(|actor| !self.members.contains_key(*actor)),
                    )
                    .cloned()
                    .collect()
            }),
            mounts: self.mounts.clone(),
            scopes: self.scopes.clone(),
            harnesses,
        }));
        (self.execution.publication_wake())();
    }

    fn take_reads(&mut self, reads: ReadShare) {
        let ReadShare { mounts, scopes } = reads;
        let previous = std::mem::take(&mut self.mounts);
        let diagnostics = self.execution.diagnostics();
        let mounts = mounts
            .into_iter()
            .map(|row| {
                let address = row.address.clone();
                let binding = match &row.request {
                    None => Err(format!(
                        "export `{address}` has no bound request role, so there is no target for injection"
                    )),
                    Some(Err(reason)) => Err(reason.clone()),
                    Some(Ok(request)) => match self.members.get(&request.actor) {
                        Some(member) => Ok(MountBinding {
                            actor: request.actor.clone(),
                            port: request.port.clone(),
                            declared: request.declared.clone(),
                            input: Entrance::of(member.address.clone(), diagnostics.clone()),
                        }),
                        None => Err(format!(
                            "the request boundary of `{address}` is not standing"
                        )),
                    },
                };
                let custody = previous.get(&address).map_or_else(
                    || Arc::new(std::sync::Mutex::new(circular_protocol::InjectionLedger::new())),
                    |old| old.custody.clone(),
                );
                (
                    address,
                    Arc::new(MountEntrance {
                        row,
                        binding,
                        custody,
                    }),
                )
            })
            .collect();
        self.mounts = Arc::new(mounts);
        self.scopes = scopes;
    }

    async fn finish(
        &mut self,
        kind: OutcomeKind,
        revision: RevisionEpochId,
        stood: Result<Stood, String>,
    ) -> Result<Stood, OperationError> {
        if let Ok(stood) = &stood {
            self.record_unstood(kind, revision, &stood.failures)
                .await
                .map_err(|error| self.operation_record_error(error))?;
        }
        let result = match &stood {
            Ok(_) => Ok(()),
            Err(_) => Err(kind.failure()),
        };
        self.record(
            revision,
            SystemBody::Outcome {
                kind,
                revision,
                result,
            },
        )
        .await
        .map_err(|error| self.operation_record_error(error))?;
        stood.map_err(OperationError::Preparation)
    }

    async fn record_unstood(
        &mut self,
        kind: OutcomeKind,
        revision: RevisionEpochId,
        failures: &[Unassembled],
    ) -> Result<(), RecordError> {
        use circular_protocol::actor_events::{
            ActorHealthReason, ActorHealthReasonCode, ActorHealthState,
        };
        if failures.is_empty() {
            return Ok(());
        }
        let sample = self
            .time
            .query_tick()
            .await
            .ok_or_else(|| RecordError::Construction("time actor stopped".into()))?;
        let since = circular_core::RecordedInstant::from_millis(self.sample_millis(sample));
        let facts = failures
            .iter()
            .map(|failure| {
                self.execution.diagnostics().send(format!(
                    "circular-kernel: {:?} did not stand: {}",
                    failure.actor, failure.reason
                ));
                let reason = ActorHealthReason {
                    code: match kind {
                        OutcomeKind::Recovery => ActorHealthReasonCode::RecoveryRefused,
                        OutcomeKind::Activation | OutcomeKind::RevisionAdoption => {
                            ActorHealthReasonCode::ActivationFailed
                        }
                    },
                    detail: failure
                        .detail
                        .map_or(circular_core::Value::Null, |detail| detail.to_value()),
                };
                DaemonFact::Health {
                    actor: failure.actor.clone(),
                    state: ActorHealthState::Failed,
                    reason: Some(reason),
                    since,
                }
            })
            .collect();
        self.record_facts(revision, facts).await
    }

    fn cell_shape(&self, actor: &NamedActorId) -> Option<&AssemblyShare> {
        let (container, key) = cell_owner(actor)?;
        self.cells.get(&container)?.get(&key)?.shapes.get(actor)
    }

    fn remember_unstood(&mut self, stood: &Stood) {
        for actor in &stood.actors {
            self.refused.remove(actor);
        }
        for failure in &stood.failures {
            let material = self
                .shapes
                .get(&failure.actor)
                .or_else(|| self.cell_shape(&failure.actor))
                .cloned()
                .map(|shape| Material::Exact(Arc::new(shape)));
            self.refused
                .entry(failure.actor.clone())
                .or_default()
                .applied = material;
        }
    }

    #[cfg(test)]
    async fn stand(&mut self, standing: Standing) -> Stood {
        let mut shapes = super::share::shapes_for(
            &standing.declarations,
            standing.revision,
            &super::share::all(),
        )
        .standing();
        for (actor, shape) in &mut shapes {
            super::share::grant(actor, shape, &self.execution);
        }
        let actors: Vec<NamedActorId> = shapes.keys().cloned().collect();
        let mut stood = Stood::default();
        self.credits = credits(&shapes, &BTreeMap::new(), &BTreeMap::new());
        let behaviors = self.assemble(&shapes, actors.iter(), &mut stood);
        for launch in self.prepare_lives(behaviors, &shapes, &mut stood).await {
            launch.start();
        }
        for (actor, shape) in &shapes {
            if let Some(prototype) = &shape.prototype {
                self.prototypes.insert(
                    actor.clone(),
                    BTreeMap::from([(standing.revision, prototype.clone())]),
                );
            }
        }
        self.shapes = shapes;
        self.remember_unstood(&stood);
        self.applied = Applied::At(standing.revision);
        self.publish();
        stood
    }

    fn operation_end<T>(result: &Result<T, OperationError>) -> Result<(), Fatal> {
        match result {
            Err(OperationError::Fatal(reason)) => Err(reason.clone()),
            _ => Ok(()),
        }
    }

    async fn restore_requested(
        &mut self,
        interrupt: RecoveryInterrupt,
        boot: bool,
    ) -> Result<Applied, OperationError> {
        let Some(revision) = self.state.last_question else {
            return Ok(self.applied);
        };
        if boot
            && self
                .state
                .last_recovery
                .as_ref()
                .is_some_and(|(_, result)| result.is_err())
        {
            return Ok(Applied::NotRestored);
        }
        let mut assemble = self.restoration.take().ok_or(OperationError::Stopped)?;
        let view = self.journal.read_view();
        let execution = self.execution.clone();
        let prepared = self
            .preparation
            .ask(move || {
                let material = assemble(view, revision, interrupt, execution, boot);
                Ok((assemble, material))
            })
            .await;
        let material = match prepared {
            Ok((assemble, material)) => {
                self.restoration = Some(assemble);
                material
            }
            Err(reason) => Err(Unprepared::Preparation(reason)),
        };
        let material = match material {
            Ok(prefix) => {
                prefix
                    .resolve(&self.preparation, self.execution.clone(), interrupt)
                    .await
            }
            Err(reason) => Err(reason),
        };
        let stood = match material {
            Ok(restoration) => self.restore(restoration).await,
            Err(Unprepared::Interrupted) => return Err(OperationError::Interrupted),
            Err(Unprepared::Preparation(reason)) => Err(reason),
        };
        self.finish(OutcomeKind::Recovery, revision, stood).await?;
        Ok(self.applied)
    }

    async fn resume_requested(
        &mut self,
        interrupt: RecoveryInterrupt,
    ) -> Result<Resumed, OperationError> {
        match self.applied {
            Applied::At(_) if self.state.pause.is_none() => return Ok(Resumed::AlreadyRunning),
            Applied::NotRestored => {
                self.restore_requested(interrupt, false).await?;
            }
            Applied::At(_) => {}
        }
        let revision = self.state.last_question.unwrap_or(RevisionEpochId::EMPTY);
        let accepted = self.record(revision, SystemBody::ResumeAccepted).await;
        if accepted.is_ok() {
            for member in self.members.values() {
                let _ = member.address.send(Message::Control(Control::Resume));
            }
        }
        Ok(Resumed::Accepted(accepted.map_err(|error| {
            if self.recorder_stopped(&error) {
                RejectionReason::ArrivalRecorderStopped
            } else {
                RejectionReason::LifecyclePersistenceFailed
            }
        })))
    }

    async fn question(
        &mut self,
        question: super::capability::Question,
    ) -> Result<(), OperationError> {
        use circular_runtime::{CapabilityQuestion, CapabilityRight};
        let super::capability::Question {
            revision,
            material,
            sender,
            reply,
        } = question;
        let body =
            super::edit::empty_question().map_err(|error| self.operation_record_error(error))?;
        let receipt = super::edit::arrival(
            &mut self.issuer,
            &self.column,
            &self.time,
            revision,
            sender,
            CapabilityQuestion::Revision(revision),
            CapabilityRight::Accepted,
            None,
            body,
        )
        .await
        .map_err(|error| self.operation_record_error(error))?;
        self.state.last_question = Some(
            self.state
                .last_question
                .map_or(revision, |last| last.max(revision)),
        );
        if receipt.needs_mailbox() {
            let kind = if self.applied == Applied::At(RevisionEpochId::EMPTY) {
                OutcomeKind::Activation
            } else {
                OutcomeKind::RevisionAdoption
            };
            let stood = match (self.applied, material) {
                (Applied::NotRestored, _) => {
                    Err("the recorded revision is not restored".to_owned())
                }
                (Applied::At(_), Ok(material)) => self.apply_material(revision, material).await,
                (Applied::At(_), Err(reason)) => Err(reason),
            };
            let kind = if stood.is_err() {
                OutcomeKind::RevisionAdoption
            } else {
                kind
            };
            match self.finish(kind, revision, stood).await {
                Ok(_) | Err(OperationError::Preparation(_)) => {}
                Err(error) => return Err(error),
            }
        }
        self.publish();
        reply.recorded(revision, receipt.index(), self.applied.revision());
        Ok(())
    }

    async fn apply_material(
        &mut self,
        revision: RevisionEpochId,
        material: QuestionMaterial,
    ) -> Result<Stood, String> {
        let QuestionMaterial { targets, reads } = material;
        let shares = match targets {
            Targets::All(shares) => shares,
            Targets::Delta { base, shares } if self.applied == Applied::At(base) => shares,
            Targets::Delta { base, .. } => {
                return Err(format!(
                    "revision {} carries the change from revision {} but this System applied {}",
                    revision.get(),
                    base.get(),
                    self.applied.revision().map_or_else(
                        || "no revision".to_owned(),
                        |applied| applied.get().to_string()
                    ),
                ));
            }
        };
        let stood = self.reconcile(revision, shares).await;
        let mut members = (*self.stood).clone();
        members.extend(stood.actors.iter().cloned());
        for actor in stood
            .failures
            .iter()
            .map(|failure| &failure.actor)
            .chain(&stood.retired)
        {
            members.remove(actor);
        }
        self.stood = Arc::new(members);
        self.take_reads(reads);
        self.publish();
        Ok(stood)
    }

    async fn reconcile(
        &mut self,
        revision: RevisionEpochId,
        shares: super::share::Shares,
    ) -> Stood {
        let next = self.received(revision, shares);
        let renewed = self.recredit(&next);
        let mut stood = Stood::default();
        let removed: Vec<NamedActorId> = next
            .iter()
            .filter(|(actor, shape)| shape.is_none() && self.members.contains_key(*actor))
            .map(|(actor, _)| actor.clone())
            .collect();
        for (actor, shape) in &next {
            if shape.is_none() {
                self.refused.remove(actor);
            }
        }
        let shapes: BTreeMap<NamedActorId, AssemblyShare> = next
            .iter()
            .filter_map(|(actor, shape)| Some((actor.clone(), shape.clone()?)))
            .collect();
        let raised: BTreeSet<NamedActorId> = shapes
            .iter()
            .filter(|(actor, shape)| {
                !self.members.contains_key(*actor)
                    && self.refused.get(*actor).is_none_or(|attempt| {
                        match &attempt.applied {
                            Some(applied) => !applied.same_attempt(shape),
                            None => self
                                .shapes
                                .get(*actor)
                                .is_none_or(|before| !before.same_attempt(shape)),
                        }
                    })
            })
            .map(|(actor, _)| actor.clone())
            .collect();
        let changed: Vec<NamedActorId> = shapes
            .iter()
            .filter(|(actor, shape)| {
                self.members.contains_key(*actor)
                    && self
                        .shapes
                        .get(*actor)
                        .is_none_or(|before| before.declaration != shape.declaration)
            })
            .map(|(actor, _)| actor.clone())
            .collect();
        let touched: Vec<NamedActorId> = shapes
            .iter()
            .filter(|(actor, shape)| {
                self.members.contains_key(*actor)
                    && (shape.is_entry()
                        || self
                            .shapes
                            .get(*actor)
                            .is_none_or(|before| !before.same_as(shape)))
            })
            .map(|(actor, _)| actor.clone())
            .collect();
        let mut incarnations = self.assemble(&shapes, changed.iter(), &mut stood);
        let mut unstood: Vec<NamedActorId> = changed
            .iter()
            .filter(|actor| !incarnations.contains_key(*actor))
            .cloned()
            .collect();
        let epoch_candidates: BTreeSet<NamedActorId> =
            next.keys().chain(&unstood).cloned().collect();
        for container in epoch_candidates {
            let before_proto = self
                .shapes
                .get(&container)
                .and_then(|shape| shape.prototype.as_ref());
            let after_proto = if unstood.contains(&container) {
                None
            } else {
                shapes
                    .get(&container)
                    .and_then(|shape| shape.prototype.as_ref())
            };
            match (before_proto, after_proto) {
                (Some(before), Some(after))
                    if self.members.contains_key(&container)
                        && after.graph.keeps_cells_of(&before.graph) =>
                {
                    self.prototypes
                        .entry(container)
                        .or_default()
                        .insert(revision, after.clone());
                }
                (Some(_), after) => {
                    if let Some(cells) = self.cells.get_mut(&container) {
                        for cell in cells.values_mut() {
                            cell.superseded = true;
                        }
                    }
                    self.cell_epoch_floor.insert(container.clone(), revision);
                    match after {
                        Some(after) => {
                            self.prototypes
                                .insert(container, BTreeMap::from([(revision, after.clone())]));
                        }
                        None => {
                            self.prototypes.remove(&container);
                        }
                    }
                }
                (None, Some(after)) => {
                    self.cell_epoch_floor.insert(container.clone(), revision);
                    self.prototypes
                        .insert(container, BTreeMap::from([(revision, after.clone())]));
                }
                (None, None) => {}
            }
        }
        let mut prepared_cells = self.prepare_cells(&shapes, &unstood, &mut stood.failures);
        for actor in &touched {
            let share = bind_with(
                shapes[actor].clone(),
                |to| self.address_of(to),
                &self.credits,
            );
            if let Some(member) = self.members.get(actor) {
                let _ = member.address.send(Message::Inlets(Box::new(share)));
            }
        }
        for prepared in &prepared_cells {
            let mut bound = self.credits.clone();
            bound.extend(prepared.new_credits.clone());
            for actor in &prepared.touched {
                let share = bind_with(
                    prepared.next_actors[actor].clone(),
                    |to| self.address_of(to),
                    &bound,
                );
                if let Some(member) = self.members.get(actor) {
                    let _ = member.address.send(Message::Inlets(Box::new(share)));
                }
            }
        }
        let behaviors = self.assemble(&shapes, raised.iter(), &mut stood);
        let mut launches = self.prepare_lives(behaviors, &shapes, &mut stood).await;
        for prepared in &mut prepared_cells {
            if prepared.raised.is_empty() {
                continue;
            }
            let mut bound = self.credits.clone();
            bound.extend(prepared.new_credits.clone());
            launches.extend(
                self.prepare_cell_actors(
                    &prepared.minted,
                    &prepared.prototype,
                    &prepared.next_actors,
                    &prepared.raised,
                    &bound,
                    &mut prepared.stood_actors,
                    &mut stood.failures,
                )
                .await,
            );
        }
        for cell in &prepared_cells {
            self.update_cell_forwards(revision, cell, true);
        }
        self.apply_prepared_cells(&mut prepared_cells, &mut stood);
        for actor in &touched {
            if stood.actors.contains(actor) || unstood.contains(actor) {
                continue;
            }
            let shape = &shapes[actor];
            let incarnation = incarnations.remove(actor).map(|behavior| {
                let replace = self.shapes.get(actor).is_none_or(|before| {
                    before.declaration.authored_generation()
                        != shape.declaration.authored_generation()
                        || before.declaration.domain().actor_type()
                            != shape.declaration.domain().actor_type()
                });
                let cells = (*shape.declaration.domain().actor_type() == ActorType::Replicator)
                    .then(|| CellHand::new(self.commands.clone()));
                Box::new(Incarnation {
                    behavior,
                    replace,
                    cells,
                })
            });
            let share = self.bind_live(shape.clone(), |to| self.address_of(to), &self.credits);
            if let Some(member) = self.members.get_mut(actor) {
                member.actor_type = *shape.declaration.domain().actor_type();
                let _ = member
                    .address
                    .send(Message::Share(Box::new(share), incarnation));
            }
        }
        for launch in launches {
            launch.start();
        }
        for (actor, shape) in next {
            match shape {
                Some(shape) => {
                    self.shapes.insert(actor, shape);
                }
                None => {
                    self.shapes.remove(&actor);
                }
            }
        }
        let cell_skip: BTreeSet<NamedActorId> = prepared_cells
            .iter()
            .flat_map(|prepared| {
                prepared
                    .touched
                    .iter()
                    .chain(&prepared.stood_actors)
                    .chain(&prepared.unstood)
                    .cloned()
            })
            .collect();
        self.rebind(revision, &stood, &renewed, &touched, &cell_skip);
        self.rebind_prepared_cells(&prepared_cells);
        unstood.extend(removed.iter().cloned());
        for actor in &unstood {
            if let Some(member) = self.members.remove(actor) {
                let _ = member.address.retire();
                self.retiring.push(Retiring {
                    actor: actor.clone(),
                    address: member.address,
                    handoff: Some(member.task),
                });
            }
        }
        for prepared in &prepared_cells {
            for actor in prepared.unstood.iter().chain(&prepared.removed) {
                if let Some(member) = self.members.remove(actor) {
                    let _ = member.address.retire();
                    self.retiring.push(Retiring {
                        actor: actor.clone(),
                        address: member.address,
                        handoff: Some(member.task),
                    });
                }
            }
        }
        stood.retired = removed;
        self.remember_unstood(&stood);
        self.applied = Applied::At(revision);
        stood
    }

    fn received(
        &self,
        revision: RevisionEpochId,
        shares: super::share::Shares,
    ) -> BTreeMap<NamedActorId, Option<AssemblyShare>> {
        let super::share::Shares { mut shapes, swept } = shares;
        for (actor, shape) in &mut shapes {
            if let Some(shape) = shape {
                super::share::grant(actor, shape, &self.execution);
            }
        }
        for scope in &swept {
            for (actor, _) in super::share::under(&self.shapes, scope) {
                shapes.entry(actor.clone()).or_insert(None);
            }
        }
        let mut lost: BTreeMap<NamedActorId, AssemblyShare> = BTreeMap::new();
        for (actor, shape) in &shapes {
            let Some(before) = self.shapes.get(actor) else {
                continue;
            };
            for edge in before.inlets.keys().filter(|edge| {
                shape
                    .as_ref()
                    .is_none_or(|shape| !shape.inlets.contains_key(*edge))
            }) {
                let Some(producer) = super::share::producer(edge) else {
                    continue;
                };
                if shapes.contains_key(producer) {
                    continue;
                }
                if let Some(record) = self.shapes.get(producer) {
                    if record.sends_on(edge) {
                        lost.entry(producer.clone())
                            .or_insert_with(|| record.clone())
                            .drop_outlet(edge);
                    } else if record.sends_outbound(edge) {
                        lost.entry(producer.clone())
                            .or_insert_with(|| record.clone())
                            .drop_outbound(edge);
                    }
                }
            }
            for outlet in before.outlets.values().flatten().filter(|outlet| {
                shape
                    .as_ref()
                    .is_none_or(|shape| !shape.sends_on(&outlet.edge))
            }) {
                let consumer = outlet.to.actor();
                if shapes.contains_key(consumer) {
                    continue;
                }
                if let Some(record) = self.shapes.get(consumer)
                    && record.inlets.contains_key(&outlet.edge)
                {
                    lost.entry(consumer.clone())
                        .or_insert_with(|| record.clone())
                        .inlets
                        .remove(&outlet.edge);
                }
            }
        }
        for (actor, mut shape) in lost {
            shape.restamp(revision);
            shapes.insert(actor, Some(shape));
        }
        for (actor, record) in &self.shapes {
            let has_cell_entry = record
                .prototype
                .as_ref()
                .is_some_and(|prototype| prototype.graph.has_entry());
            if (!record.is_entry() && !has_cell_entry) || shapes.contains_key(actor) {
                continue;
            }
            let mut shape = record.clone();
            shape.restamp(revision);
            shapes.insert(actor.clone(), Some(shape));
        }
        shapes
    }

    fn recredit(
        &mut self,
        next: &BTreeMap<NamedActorId, Option<AssemblyShare>>,
    ) -> BTreeSet<EdgeId> {
        let mut renewed = BTreeSet::new();
        for (actor, shape) in next {
            let before = self.shapes.get(actor);
            if let Some(before) = before {
                for edge in before.inlets.keys() {
                    let kept = shape.as_ref().is_some_and(|shape| {
                        shape
                            .inlets
                            .get(edge)
                            .is_some_and(|inlet| holds_back(&inlet.policy))
                    });
                    if !kept && self.credits.remove(edge).is_some() {
                        renewed.insert(edge.clone());
                    }
                }
            }
            let Some(shape) = shape else {
                continue;
            };
            for (edge, inlet) in &shape.inlets {
                if !holds_back(&inlet.policy) {
                    continue;
                }
                let unchanged = before
                    .and_then(|before| before.inlets.get(edge))
                    .is_some_and(|old| old.policy == inlet.policy);
                if unchanged && self.credits.contains_key(edge) {
                    continue;
                }
                let capacity = inlet.policy.effective_capacity();
                self.credits
                    .insert(edge.clone(), Arc::new(Semaphore::new(capacity)));
                renewed.insert(edge.clone());
            }
        }
        renewed
    }

    async fn raise<'a>(
        &mut self,
        shapes: &BTreeMap<NamedActorId, AssemblyShare>,
        actors: impl Iterator<Item = &'a NamedActorId>,
        stood: &mut Stood,
    ) {
        let behaviors = self.assemble(shapes, actors, stood);
        for launch in self.prepare_lives(behaviors, shapes, stood).await {
            launch.start();
        }
    }

    fn rebind(
        &mut self,
        revision: RevisionEpochId,
        stood: &Stood,
        renewed: &BTreeSet<EdgeId>,
        sent: &[NamedActorId],
        cell_skip: &BTreeSet<NamedActorId>,
    ) {
        let mut edges: BTreeSet<EdgeId> = renewed.clone();
        for actor in &stood.actors {
            if let Some(shape) = self.shapes.get(actor) {
                edges.extend(shape.inlets.keys().cloned());
            }
        }
        if edges.is_empty() {
            return;
        }
        let producers: Vec<NamedActorId> = edges
            .iter()
            .filter_map(|edge| super::share::producer(edge))
            .filter(|producer| !sent.contains(producer) && !stood.actors.contains(producer))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let mut top_rebinds = Vec::new();
        for producer in producers {
            let Some(shape) = self.shapes.get_mut(&producer) else {
                continue;
            };
            if !edges.iter().any(|edge| shape.sends_on(edge)) {
                continue;
            }
            shape.restamp(revision);
            top_rebinds.push((producer, shape.clone()));
        }
        for (producer, shape) in top_rebinds {
            if let Some(member) = self.members.get(&producer) {
                let share = self.bind_live(shape, |to| self.address_of(to), &self.credits);
                let _ = member.address.send(Message::Share(Box::new(share), None));
            }
        }
        let mut cell_rebinds = Vec::new();
        for cells in self.cells.values_mut() {
            for cell in cells.values_mut() {
                if cell.superseded {
                    continue;
                }
                let mut bound: Option<BTreeMap<EdgeId, Credit>> = None;
                for (actor, shape) in &mut cell.shapes {
                    if cell_skip.contains(actor) {
                        continue;
                    }
                    if !self.members.contains_key(actor) {
                        continue;
                    }
                    if !edges.iter().any(|edge| shape.sends_on(edge)) {
                        continue;
                    }
                    shape.restamp(revision);
                    let bound = bound.get_or_insert_with(|| {
                        let mut b = self.credits.clone();
                        b.extend(cell.credits.clone());
                        b
                    });
                    cell_rebinds.push((actor.clone(), shape.clone(), bound.clone()));
                }
            }
        }
        for (actor, shape, bound) in cell_rebinds {
            if let Some(member) = self.members.get(&actor) {
                let share = self.bind_live(shape, |to| self.address_of(to), &bound);
                let _ = member.address.send(Message::Share(Box::new(share), None));
            }
        }
    }

    fn prepare_cell_plan(
        &self,
        container: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        cell: &Cell,
        prototype: &Arc<super::share::CellPrototype>,
    ) -> Result<PreparedCell, Unassembled> {
        let next = super::share::cell_shapes(prototype, key).map_err(|reason| Unassembled {
            actor: container.clone(),
            reason: format!("could not reconcile cell {key:?}: {reason}"),
            detail: None,
        })?;
        let (new_credits, renewed) = Self::recredit_cell(&next.actors, &cell.shapes, &cell.credits);
        let removed: Vec<NamedActorId> = cell
            .shapes
            .keys()
            .filter(|actor| !next.actors.contains_key(*actor))
            .cloned()
            .collect();
        let raised: Vec<NamedActorId> = next
            .actors
            .iter()
            .filter(|(actor, shape)| {
                !self.members.contains_key(*actor)
                    && self
                        .refused
                        .get(*actor)
                        .is_none_or(|attempt| match &attempt.applied {
                            Some(applied) => !applied.same_attempt(shape),
                            None => cell
                                .shapes
                                .get(*actor)
                                .is_none_or(|before| !before.same_attempt(shape)),
                        })
            })
            .map(|(actor, _)| actor.clone())
            .collect();
        let changed: Vec<NamedActorId> = next
            .actors
            .iter()
            .filter(|(actor, shape)| {
                self.members.contains_key(*actor)
                    && cell
                        .shapes
                        .get(*actor)
                        .is_none_or(|before| before.declaration != shape.declaration)
            })
            .map(|(actor, _)| actor.clone())
            .collect();
        let touched: Vec<NamedActorId> = next
            .actors
            .iter()
            .filter(|(actor, shape)| {
                self.members.contains_key(*actor)
                    && (shape.is_entry()
                        || cell
                            .shapes
                            .get(*actor)
                            .is_none_or(|before| !before.same_as(shape)))
            })
            .map(|(actor, _)| actor.clone())
            .collect();
        Ok(PreparedCell {
            container: container.clone(),
            key: key.clone(),
            minted: cell.minted.clone(),
            prototype: prototype.clone(),
            next_actors: next.actors,
            next_forwards: next.forwards,
            new_credits,
            renewed,
            removed,
            raised,
            changed,
            touched,
            stood_actors: Vec::new(),
            unstood: Vec::new(),
        })
    }

    fn prepare_cells(
        &self,
        shapes: &BTreeMap<NamedActorId, AssemblyShare>,
        unstood_containers: &[NamedActorId],
        failures: &mut Vec<Unassembled>,
    ) -> Vec<PreparedCell> {
        let mut prepared = Vec::new();
        for (container, cells) in &self.cells {
            if cells.is_empty()
                || !self.members.contains_key(container)
                || unstood_containers.contains(container)
            {
                continue;
            }
            let Some(before_proto) = self
                .shapes
                .get(container)
                .and_then(|shape| shape.prototype.as_ref())
            else {
                continue;
            };
            let Some(after_proto) = shapes
                .get(container)
                .and_then(|shape| shape.prototype.as_ref())
            else {
                continue;
            };
            if !after_proto.graph.keeps_cells_of(&before_proto.graph) {
                continue;
            }
            for (key, cell) in cells {
                if cell.superseded {
                    continue;
                }
                match self.prepare_cell_plan(container, key, cell, after_proto) {
                    Ok(plan) => prepared.push(plan),
                    Err(failure) => failures.push(failure),
                }
            }
        }
        prepared
    }

    fn recredit_cell(
        next: &BTreeMap<NamedActorId, AssemblyShare>,
        before: &BTreeMap<NamedActorId, AssemblyShare>,
        previous: &BTreeMap<EdgeId, Credit>,
    ) -> (BTreeMap<EdgeId, Credit>, BTreeSet<EdgeId>) {
        let mut credits = BTreeMap::new();
        let mut renewed = BTreeSet::new();
        for old_shape in before.values() {
            for edge in old_shape.inlets.keys() {
                let kept = next.values().any(|shape| {
                    shape
                        .inlets
                        .get(edge)
                        .is_some_and(|inlet| holds_back(&inlet.policy))
                });
                if !kept && previous.contains_key(edge) {
                    renewed.insert(edge.clone());
                }
            }
        }
        for (actor, shape) in next {
            for (edge, inlet) in &shape.inlets {
                if !holds_back(&inlet.policy) {
                    continue;
                }
                let unchanged = before
                    .get(actor)
                    .and_then(|old| old.inlets.get(edge))
                    .is_some_and(|old| old.policy == inlet.policy);
                if let Some(existing) = previous.get(edge).filter(|_| unchanged) {
                    credits.insert(edge.clone(), existing.clone());
                } else {
                    credits.insert(
                        edge.clone(),
                        Arc::new(Semaphore::new(inlet.policy.effective_capacity())),
                    );
                    renewed.insert(edge.clone());
                }
            }
        }
        (credits, renewed)
    }

    #[allow(clippy::too_many_arguments)]
    async fn prepare_cell_actors(
        &mut self,
        minted: &Stamp<ActorId>,
        prototype: &super::share::CellPrototype,
        shapes: &BTreeMap<NamedActorId, AssemblyShare>,
        actors: &[NamedActorId],
        bound_credits: &BTreeMap<EdgeId, Credit>,
        stood_out: &mut Vec<NamedActorId>,
        failures: &mut Vec<Unassembled>,
    ) -> Vec<PreparedLaunch> {
        let mut launches = Vec::new();
        let mut assembly = prototype
            .assembly(self.stream)
            .executing(self.execution.clone());
        let mut behaviors = BTreeMap::new();
        for actor in actors {
            let Some(shape) = shapes.get(actor) else {
                continue;
            };
            match assembly.behavior(actor, &shape.declaration) {
                Ok(behavior) => {
                    behaviors.insert(actor.clone(), behavior);
                }
                Err(failure) => failures.push(failure),
            }
        }
        let mut receivers = BTreeMap::new();
        let mut fresh = BTreeMap::new();
        for actor in behaviors.keys() {
            let (address, receiver) = Address::channel();
            fresh.insert(actor.clone(), address);
            receivers.insert(actor.clone(), receiver);
        }
        for (actor, behavior) in behaviors {
            let shape = shapes[&actor].clone();
            let mailbox_capacity = mailbox_capacity(&shape);
            let share = self.bind_live(
                shape,
                |to| fresh.get(to).cloned().or_else(|| self.address_of(to)),
                bound_credits,
            );
            let address = fresh.get(&actor).expect("an address per actor").clone();
            let inbox = receivers.remove(&actor).expect("a receiver per actor");
            address.door().pause(self.state.pause.is_some());
            let actor_type = behavior.actor_type;
            let unopened = |actor: NamedActorId, reason: String| Unassembled {
                actor,
                reason,
                detail: Some(crate::activation_detail::activation::JOURNAL_UNAVAILABLE),
            };
            let journal = match self.hand(&actor) {
                Ok(journal) => journal,
                Err(reason) => {
                    failures.push(unopened(actor, reason));
                    continue;
                }
            };
            let previous = self.preceding(&actor);
            let held = match if previous.is_none() {
                self.issuer_for(&actor)
                    .await
                    .map(|(issuer, _)| Some(issuer))
            } else {
                Ok(None)
            } {
                Ok(held) => held,
                Err(reason) => {
                    failures.push(unopened(actor, reason));
                    continue;
                }
            };
            let lost = self.reread(&actor);
            let edit = behavior
                .grants
                .as_ref()
                .and_then(EditAuthorityBearer::edit_authority)
                .and_then(|_| {
                    self.edit
                        .member(actor.as_actor_id(), actor.scope().clone(), address.clone())
                });
            let cells = (behavior.actor_type == ActorType::Replicator)
                .then(|| CellHand::new(self.commands.clone()));
            let end_claim = Arc::default();
            let task_end_claim = Arc::clone(&end_claim);
            let stream = self.stream;
            let approvals = self.approvals.clone();
            let time = self.time.clone();
            let pause = self.state.pause;
            let cell_actor = actor.clone();
            let cell_address = address.clone();
            let cell_minted = minted.clone();
            let diagnostics = self.execution.diagnostics();
            let birth = share.revision;
            let life = super::actor::begin(
                inbox,
                move |issuer| {
                    super::actor::Task::new(Spawn {
                        diagnostics,
                        cache: None,
                        end_claim: task_end_claim,
                        address: cell_address,
                        actor: cell_actor,
                        stream,
                        issuer,
                        behavior,
                        share,
                        journal,
                        approvals,
                        time,
                        pause,
                        mailbox_capacity,
                        cells,
                        edit,
                        cell_minted: Some(cell_minted),
                    })
                    .activated()
                },
                async move {
                    match held {
                        Some(issuer) => Ok(issuer),
                        None => lost.await.map(|(issuer, _)| issuer),
                    }
                },
                previous,
            );
            let (task, launch) = self.prepare_launch(&actor, &address, end_claim, life);
            launches.push(launch);
            let prior = self
                .refused
                .remove(&actor)
                .and_then(|attempt| attempt.prior);
            stood_out.push(actor.clone());
            self.members.insert(
                actor,
                Member {
                    address,
                    task,
                    actor_type,
                    birth,
                    prior: prior.into_iter().collect(),
                },
            );
        }
        launches
    }

    fn update_cell_forwards(
        &mut self,
        revision: RevisionEpochId,
        prepared: &PreparedCell,
        notify: bool,
    ) {
        let rebound = prepared.next_forwards.values().flatten().any(|wire| {
            prepared.stood_actors.contains(wire.to.actor()) || prepared.renewed.contains(&wire.edge)
        });
        let Some(cell) = self
            .cells
            .get_mut(&prepared.container)
            .and_then(|cells| cells.get_mut(&prepared.key))
        else {
            return;
        };
        if cell.record_forwards(revision, &prepared.next_forwards, rebound) && notify {
            let owner = cell.owner.clone();
            let minted = cell.minted.clone();
            let wires = self.forward_wires_at(&prepared.next_forwards, &prepared.new_credits);
            let _ = owner.send(Message::CellStood(Box::new(CellStood {
                key: prepared.key.clone(),
                minted,
                wires: BTreeMap::from([(revision, wires)]),
            })));
        }
    }

    fn apply_prepared_cells(&mut self, prepared_cells: &mut [PreparedCell], stood: &mut Stood) {
        for prepared in prepared_cells {
            for actor in &prepared.removed {
                self.refused.remove(actor);
            }
            let mut assembly = prepared
                .prototype
                .assembly(self.stream)
                .executing(self.execution.clone());
            let mut incarnations = BTreeMap::new();
            for actor in &prepared.changed {
                let shape = &prepared.next_actors[actor];
                match assembly.behavior(actor, &shape.declaration) {
                    Ok(behavior) => {
                        incarnations.insert(actor.clone(), behavior);
                    }
                    Err(failure) => {
                        stood.failures.push(failure);
                        prepared.unstood.push(actor.clone());
                    }
                }
            }
            let mut bound = self.credits.clone();
            bound.extend(prepared.new_credits.clone());
            let before_shapes = self
                .cells
                .get(&prepared.container)
                .and_then(|cells| cells.get(&prepared.key))
                .map(|cell| &cell.shapes);
            let mut updates = Vec::new();
            for actor in &prepared.touched {
                if prepared.stood_actors.contains(actor) || prepared.unstood.contains(actor) {
                    continue;
                }
                let shape = &prepared.next_actors[actor];
                let incarnation = incarnations.remove(actor).map(|behavior| {
                    let replace = before_shapes
                        .and_then(|shapes| shapes.get(actor))
                        .is_none_or(|before| {
                            before.declaration.authored_generation()
                                != shape.declaration.authored_generation()
                                || before.declaration.domain().actor_type()
                                    != shape.declaration.domain().actor_type()
                        });
                    let cells = (*shape.declaration.domain().actor_type() == ActorType::Replicator)
                        .then(|| CellHand::new(self.commands.clone()));
                    Box::new(Incarnation {
                        behavior,
                        replace,
                        cells,
                    })
                });
                let share = self.bind_live(shape.clone(), |to| self.address_of(to), &bound);
                updates.push((
                    actor.clone(),
                    *shape.declaration.domain().actor_type(),
                    share,
                    incarnation,
                ));
            }
            for (actor, actor_type, share, incarnation) in updates {
                if let Some(member) = self.members.get_mut(&actor) {
                    member.actor_type = actor_type;
                    let _ = member
                        .address
                        .send(Message::Share(Box::new(share), incarnation));
                }
            }
            if let Some(cell) = self
                .cells
                .get_mut(&prepared.container)
                .and_then(|cells| cells.get_mut(&prepared.key))
            {
                cell.shapes = prepared.next_actors.clone();
                cell.credits = prepared.new_credits.clone();
            }
        }
    }

    fn rebind_prepared_cells(&self, prepared_cells: &[PreparedCell]) {
        for prepared in prepared_cells {
            let mut edges: BTreeSet<&EdgeId> = prepared.renewed.iter().collect();
            for actor in &prepared.stood_actors {
                if let Some(shape) = prepared.next_actors.get(actor) {
                    edges.extend(shape.inlets.keys());
                }
            }
            if edges.is_empty() {
                continue;
            }
            let mut bound = self.credits.clone();
            bound.extend(prepared.new_credits.clone());
            for (actor, shape) in &prepared.next_actors {
                if prepared.touched.contains(actor)
                    || prepared.stood_actors.contains(actor)
                    || prepared.unstood.contains(actor)
                {
                    continue;
                }
                let Some(member) = self.members.get(actor) else {
                    continue;
                };
                if !edges.iter().any(|edge| shape.sends_on(edge)) {
                    continue;
                }
                let share = self.bind_live(shape.clone(), |to| self.address_of(to), &bound);
                let _ = member.address.send(Message::Share(Box::new(share), None));
            }
        }
    }

    async fn reconcile_single_cell(
        &mut self,
        container: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        prototype: &Arc<super::share::CellPrototype>,
    ) -> Vec<Unassembled> {
        let Some(cell) = self.cells.get(container).and_then(|cells| cells.get(key)) else {
            return Vec::new();
        };
        let mut prepared = match self.prepare_cell_plan(container, key, cell, prototype) {
            Ok(plan) => plan,
            Err(failure) => return vec![failure],
        };
        let mut bound = self.credits.clone();
        bound.extend(prepared.new_credits.clone());
        for actor in &prepared.touched {
            let share = bind_with(
                prepared.next_actors[actor].clone(),
                |to| self.address_of(to),
                &bound,
            );
            if let Some(member) = self.members.get(actor) {
                let _ = member.address.send(Message::Inlets(Box::new(share)));
            }
        }
        let mut stood = Stood::default();
        if !prepared.raised.is_empty() {
            for launch in self
                .prepare_cell_actors(
                    &prepared.minted,
                    &prepared.prototype,
                    &prepared.next_actors,
                    &prepared.raised,
                    &bound,
                    &mut prepared.stood_actors,
                    &mut stood.failures,
                )
                .await
            {
                launch.start();
            }
        }
        self.update_cell_forwards(prototype.graph.revision, &prepared, false);
        self.apply_prepared_cells(std::slice::from_mut(&mut prepared), &mut stood);
        self.rebind_prepared_cells(std::slice::from_ref(&prepared));
        for actor in prepared.unstood.iter().chain(&prepared.removed) {
            if let Some(member) = self.members.remove(actor) {
                let _ = member.address.retire();
                self.retiring.push(Retiring {
                    actor: actor.clone(),
                    address: member.address,
                    handoff: Some(member.task),
                });
            }
        }
        self.remember_unstood(&stood);
        stood.failures
    }

    async fn mint(
        &mut self,
        container: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        prototype: &super::share::CellPrototype,
        minted: &Stamp<ActorId>,
        reply: Address,
        restore: bool,
        mut restoration: Option<CellRestore>,
    ) -> Result<(), Fatal> {
        if let Some(cell) = self.cells.get(container).and_then(|cells| cells.get(key)) {
            if &cell.minted != minted {
                let previous = cell.minted.clone();
                self.retire_cell(container, key, &previous);
            }
        }
        if !self
            .cells
            .get(container)
            .is_some_and(|cells| cells.contains_key(key))
        {
            let epoch_ok = self.members.contains_key(container)
                && self
                    .cell_epoch_floor
                    .get(container)
                    .is_none_or(|&floor| minted.revision() >= floor)
                && self
                    .shapes
                    .get(container)
                    .and_then(|shape| shape.prototype.as_ref())
                    .is_some_and(|current| current.graph.keeps_cells_of(&prototype.graph));
            let restored_with_rows = restore && restoration.is_some();
            let newer = self
                .shapes
                .get(container)
                .filter(|_| epoch_ok)
                .and_then(|shape| shape.prototype.clone())
                .filter(|current| {
                    current.graph.revision > prototype.graph.revision
                        && current.graph.keeps_cells_of(&prototype.graph)
                });
            let mint_proto = (!restored_with_rows)
                .then(|| {
                    self.prototypes
                        .get(container)
                        .filter(|_| epoch_ok)
                        .and_then(|map| map.range(..=minted.revision()).next_back())
                        .map(|(_, proto)| proto.clone())
                })
                .flatten();
            let stand_proto = if restored_with_rows {
                newer.as_deref().unwrap_or(prototype)
            } else {
                mint_proto.as_deref().unwrap_or(prototype)
            };
            let stood = self
                .stand_cell(
                    container,
                    key,
                    stand_proto,
                    minted,
                    !epoch_ok,
                    reply.clone(),
                    restoration.as_mut(),
                )
                .await;
            match stood {
                Ok(failures) => {
                    let (kind, at_revision) = if restore {
                        (OutcomeKind::Recovery, stand_proto.graph.revision)
                    } else {
                        (OutcomeKind::Activation, stand_proto.graph.revision)
                    };
                    if let Err(reason) = self.record_unstood(kind, at_revision, &failures).await {
                        self.background_record_error(
                            "a cell actor that did not stand was not recorded",
                            reason,
                        )?;
                    }
                    if !restored_with_rows && epoch_ok && !reply.stopped() {
                        let step_protos: Vec<Arc<super::share::CellPrototype>> = self
                            .prototypes
                            .get(container)
                            .into_iter()
                            .flat_map(|map| {
                                map.range((
                                    std::ops::Bound::Excluded(stand_proto.graph.revision),
                                    std::ops::Bound::Unbounded,
                                ))
                                .map(|(_, proto)| proto.clone())
                            })
                            .collect();
                        let mut prev_proto = stand_proto.clone();
                        for next_proto in step_protos {
                            if !next_proto.graph.keeps_cells_of(&prev_proto.graph) {
                                break;
                            }
                            if !next_proto.same_material(&prev_proto)
                                || next_proto.graph.has_entry()
                            {
                                let adoption_failures = self
                                    .reconcile_single_cell(container, key, &next_proto)
                                    .await;
                                let step_kind = if restore {
                                    OutcomeKind::Recovery
                                } else {
                                    OutcomeKind::RevisionAdoption
                                };
                                if let Err(reason) = self
                                    .record_unstood(
                                        step_kind,
                                        next_proto.graph.revision,
                                        &adoption_failures,
                                    )
                                    .await
                                {
                                    self.background_record_error(
                                        "a cell actor that did not adopt a revision was not recorded",
                                        reason,
                                    )?;
                                }
                            }
                            prev_proto = (*next_proto).clone();
                        }
                    }
                }
                Err(reason) => self.execution.diagnostics().send(format!(
                    "circular-kernel: {container:?} could not create cell {key:?}: {reason}"
                )),
            }
        }
        let wires = self
            .cells
            .get(container)
            .and_then(|cells| cells.get(key))
            .map(|cell| self.forward_wires_history(cell))
            .unwrap_or_default();
        let _ = reply.send(Message::CellStood(Box::new(CellStood {
            key: key.clone(),
            minted: minted.clone(),
            wires,
        })));
        Ok(())
    }

    /// Dispose of one completed life, both live and during shutdown. The actor
    /// owns its health fact; System records an unreturned life only if it
    /// has not already entrusted its terminal health fact to the recorder.
    /// The same result returns its issuer or hands it to an already raised successor.
    async fn ended(
        &mut self,
        notice: EndNotice,
        revision: RevisionEpochId,
    ) -> Result<(), RecordError> {
        self.finish_ended(notice, revision, true).await
    }

    async fn finish_ended(
        &mut self,
        notice: EndNotice,
        revision: RevisionEpochId,
        raise_successor: bool,
    ) -> Result<(), RecordError> {
        let EndNotice {
            actor,
            address,
            result,
            end_claim,
            task,
            handoff,
            ..
        } = notice;
        let joined = task.await.expect("launch supplies the task handle").await;
        let ended_activation = address.door().ended_activation().await;
        let result = match joined {
            Ok(()) => result.expect("a returning life supplies its result"),
            Err(error) => Err(EndReason::Task(error)),
        };
        let applied = result.as_ref().ok().map(|ended| ended.applied.clone());
        self.owner_ended(&actor, &address);
        let current = self
            .members
            .get(&actor)
            .is_some_and(|member| member.address.same_channel(&address));
        let held = if current {
            self.members.remove(&actor).map(|member| member.task)
        } else if let Some(index) = self
            .retiring
            .iter()
            .position(|life| life.address.same_channel(&address))
        {
            self.retiring.remove(index).handoff
        } else {
            None
        };
        let receipt = match end_claim {
            Some(end) => Some(match end.written().await {
                Ok(result) => result.map(|_| ()).map_err(RecordError::Submission),
                Err(_) => Err(RecordError::Submission(ArrivalCommitError::CoordinatorGone)),
            }),
            None => None,
        };
        let (next, recording) = match result {
            Ok(ended) => {
                if let Some(fault) = &ended.fault {
                    self.execution
                        .diagnostics()
                        .send(format!("circular-kernel: {actor:?} ended: {fault}"));
                }
                let recording = match (receipt, ended.end_record) {
                    (Some(result), _) => result,
                    (None, Some(Err(EndReason::Recording(error)))) => {
                        Err(RecordError::Submission(error))
                    }
                    (None, Some(Err(EndReason::RecorderGone))) => {
                        Err(RecordError::Submission(ArrivalCommitError::CoordinatorGone))
                    }
                    (None, Some(Err(reason))) => Err(RecordError::Construction(reason.to_string())),
                    _ => Ok(()),
                };
                let recording = recording.and_then(|()| match ended.fault {
                    Some(EndReason::Recording(error))
                        if self.recorder_stopped(&RecordError::Submission(error.clone())) =>
                    {
                        Err(RecordError::Submission(error))
                    }
                    Some(EndReason::RecorderGone) => {
                        Err(RecordError::Submission(ArrivalCommitError::CoordinatorGone))
                    }
                    _ => Ok(()),
                });
                let recording = self.end_record_result(revision, recording).await;
                (Ok(ended.issuer), recording)
            }
            Err(fault) => {
                self.execution
                    .diagnostics()
                    .send(format!("circular-kernel: {actor:?} ended: {fault}"));
                let recording = if let Some(result) = receipt {
                    self.end_record_result(revision, result).await
                } else {
                    self.record_member_end(&actor, revision, &fault).await
                };
                (Err(fault), recording)
            }
        };
        if held.is_some() {
            self.rest(&actor, next);
        } else {
            let _ = handoff.send(next);
        }
        if !current || !raise_successor {
            return recording;
        }
        let actor = &actor;
        let prior = ended_activation.map(|activated| PriorChannel {
            activated,
            address,
            rebound: true,
        });
        if !self.shapes.contains_key(actor) {
            let cell_context = cell_owner(actor).and_then(|(container, key)| {
                if !self.members.contains_key(&container) {
                    return None;
                }
                let proto = self.shapes.get(&container)?.prototype.clone()?;
                let cell = self.cells.get(&container)?.get(&key)?;
                if cell.superseded {
                    return None;
                }
                let current = cell.shapes.get(actor)?.clone();
                let mut bound = self.credits.clone();
                bound.extend(cell.credits.clone());
                Some((container, key, cell.minted.clone(), proto, current, bound))
            });
            let Some((container, key, cell_minted, proto, current, bound_credits)) = cell_context
            else {
                self.publish();
                return recording;
            };
            let correcting = applied
                .as_ref()
                .is_some_and(|applied| !applied.same_attempt(&current));
            self.refused
                .insert(actor.clone(), RefusedMember { applied, prior });
            self.publish();
            recording?;
            if correcting {
                let inlet_edges: BTreeSet<EdgeId> = current.inlets.keys().cloned().collect();
                let shapes = BTreeMap::from([(actor.clone(), current)]);
                let mut raised = Vec::new();
                let mut failures = Vec::new();
                for launch in self
                    .prepare_cell_actors(
                        &cell_minted,
                        &proto,
                        &shapes,
                        std::slice::from_ref(actor),
                        &bound_credits,
                        &mut raised,
                        &mut failures,
                    )
                    .await
                {
                    launch.start();
                }
                if !raised.is_empty() {
                    let rebind_rev = proto.graph.revision;
                    let mut sibling_rebinds = Vec::new();
                    let mut refresh_forwards = None;
                    if let Some(cell) = self
                        .cells
                        .get_mut(&container)
                        .and_then(|cells| cells.get_mut(&key))
                    {
                        for (sib, sib_shape) in &mut cell.shapes {
                            if sib != actor
                                && inlet_edges.iter().any(|edge| sib_shape.sends_on(edge))
                            {
                                sib_shape.restamp(rebind_rev);
                                sibling_rebinds.push((sib.clone(), sib_shape.clone()));
                            }
                        }
                        if let Some((_, forwards)) = cell.forward_history.last_key_value()
                            && forwards
                                .values()
                                .flatten()
                                .any(|outlet| outlet.to.actor() == actor)
                        {
                            let forwards = forwards.clone();
                            cell.forward_history.insert(rebind_rev, forwards.clone());
                            refresh_forwards = Some((
                                cell.owner.clone(),
                                cell.minted.clone(),
                                forwards,
                                cell.credits.clone(),
                            ));
                        }
                    }
                    for (sib, sib_shape) in sibling_rebinds {
                        if let Some(member) = self.members.get(&sib) {
                            let share =
                                self.bind_live(sib_shape, |to| self.address_of(to), &bound_credits);
                            let _ = member.address.send(Message::Share(Box::new(share), None));
                        }
                    }
                    if let Some((owner, minted, forwards, cell_credits)) = refresh_forwards {
                        let wires = self.forward_wires_at(&forwards, &cell_credits);
                        let _ = owner.send(Message::CellStood(Box::new(CellStood {
                            key,
                            minted,
                            wires: BTreeMap::from([(rebind_rev, wires)]),
                        })));
                    }
                }
                for failure in &failures {
                    let material = self
                        .cell_shape(&failure.actor)
                        .cloned()
                        .map(|shape| Material::Exact(Arc::new(shape)));
                    self.refused
                        .entry(failure.actor.clone())
                        .or_default()
                        .applied = material;
                }
                self.publish();
                self.record_unstood(OutcomeKind::RevisionAdoption, revision, &failures)
                    .await?;
            }
            return Ok(());
        }
        let correcting = applied.as_ref().is_some_and(|applied| {
            self.shapes
                .get(actor)
                .is_some_and(|current| !applied.same_attempt(current))
        });
        self.refused
            .insert(actor.clone(), RefusedMember { applied, prior });
        self.publish();
        recording?;
        if correcting {
            let applied_rev = self.applied.revision().unwrap_or(revision);
            let mut shape = self.shapes[actor].clone();
            shape.restamp(applied_rev);
            self.shapes.insert(actor.clone(), shape.clone());
            let shapes = BTreeMap::from([(actor.clone(), shape)]);
            let mut stood = Stood::default();
            self.raise(&shapes, std::iter::once(actor), &mut stood)
                .await;
            self.rebind(applied_rev, &stood, &BTreeSet::new(), &[], &BTreeSet::new());
            self.remember_unstood(&stood);
            self.publish();
            if let Err(reason) = self
                .record_unstood(OutcomeKind::RevisionAdoption, revision, &stood.failures)
                .await
            {
                return Err(reason);
            }
        }
        Ok(())
    }

    /// A refused actor-owned end stays a refusal, never a replacement end fact.
    ///
    /// The write belongs to the actor's exit. Once the recorder has a stop fact, a
    /// missing or refused end is explained by that stop, which daemon health shows;
    /// System wrote nothing of its own here, so the stop is not System's failure.
    async fn end_record_result(
        &mut self,
        revision: RevisionEpochId,
        result: Result<(), RecordError>,
    ) -> Result<(), RecordError> {
        if self.column.recorder_stop().is_some() {
            return Ok(());
        }
        if let Err(error) = &result
            && !self.recorder_stopped(error)
        {
            self.record_rejection(revision, SystemFactKind::Health)
                .await?;
        }
        result
    }

    async fn record_member_end(
        &mut self,
        actor: &NamedActorId,
        revision: RevisionEpochId,
        fault: &EndReason,
    ) -> Result<(), RecordError> {
        use circular_protocol::actor_events::{
            ActorHealthReason, ActorHealthReasonCode, ActorHealthState,
        };
        let sample = self
            .time
            .query_tick()
            .await
            .ok_or_else(|| RecordError::Construction("time actor stopped".into()))?;
        self.record_facts(
            revision,
            vec![DaemonFact::Health {
                actor: actor.clone(),
                state: ActorHealthState::Failed,
                reason: Some(ActorHealthReason {
                    code: ActorHealthReasonCode::KernelFault,
                    detail: fault.detail().to_value(),
                }),
                since: circular_core::RecordedInstant::from_millis(self.sample_millis(sample)),
            }],
        )
        .await
    }

    /// One actor task, with its end notification and successor handoff set at assembly.
    fn launch(
        &self,
        actor: &NamedActorId,
        address: &Address,
        end_claim: super::actor::EndClaim,
        life: impl std::future::Future<Output = Result<super::actor::Ended, EndReason>> + Send + 'static,
    ) -> (super::actor::Handoff, tokio::task::AbortHandle) {
        let (handoff, launch) = self.prepare_launch(actor, address, end_claim, life);
        (handoff, launch.start())
    }

    fn prepare_launch(
        &self,
        actor: &NamedActorId,
        address: &Address,
        end_claim: super::actor::EndClaim,
        life: impl std::future::Future<Output = Result<super::actor::Ended, EndReason>> + Send + 'static,
    ) -> (super::actor::Handoff, PreparedLaunch) {
        let (join, task) = oneshot::channel();
        let (handoff, next) = oneshot::channel();
        let lifetime = Lifetime {
            end_claim,
            notice: Some(EndNotice {
                commands: self.commands.clone(),
                actor: actor.clone(),
                address: address.clone(),
                result: None,
                end_claim: None,
                task,
                handoff,
            }),
        };
        let life = Box::pin(async move {
            let mut lifetime = lifetime;
            lifetime.notice.as_mut().expect("the living guard").result = Some(life.await);
        });
        (
            next,
            PreparedLaunch {
                runtime: self.runtime.clone(),
                life,
                join,
            },
        )
    }

    fn owner_ended(&mut self, container: &NamedActorId, owner: &Address) {
        let ended: Vec<_> = self
            .cells
            .get(container)
            .into_iter()
            .flat_map(|cells| cells.iter())
            .filter(|(_, cell)| cell.owner.same_channel(owner))
            .map(|(key, cell)| (key.clone(), cell.minted.clone()))
            .collect();
        for (key, minted) in ended {
            self.retire_cell(container, &key, &minted);
        }
    }

    fn retire_cell(
        &mut self,
        container: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        minted: &Stamp<ActorId>,
    ) -> bool {
        let Some(cells) = self.cells.get_mut(container) else {
            return false;
        };
        if !cells.get(key).is_some_and(|cell| &cell.minted == minted) {
            return false;
        }
        let cell = cells.remove(key).expect("the requested cell life");
        for actor in cell.shapes.into_keys() {
            self.refused.remove(&actor);
            if let Some(member) = self.members.remove(&actor) {
                let _ = member.address.retire();
                self.retiring.push(Retiring {
                    actor: actor.clone(),
                    address: member.address,
                    handoff: Some(member.task),
                });
            }
        }
        self.publish();
        true
    }

    async fn reject_cell_request(
        &mut self,
        container: &NamedActorId,
        dropped: &Stamp<ActorId>,
    ) -> Result<(), Fatal> {
        let record = circular_runtime::DeadLetterRecord::new(
            super::turn::null_payload(),
            circular_runtime::DeadLetterOrigin::new(container.as_actor_id(), None),
            circular_runtime::DeadLetterReason::DestinationGone,
            dropped.clone(),
        );
        let result = self
            .stamp(dropped.revision(), None)
            .await
            .and_then(|at| {
                crate::dead_letter_writer::product_dead_letter_record(
                    container.scope(),
                    &record,
                    at,
                    circular_store::RecordOrigin::Stream,
                )
            })
            .map_err(RecordError::Construction);
        let result = match self
            .construction_result(dropped.revision(), SystemFactKind::DeadLetterEntry, result)
            .await
        {
            Ok(record) => self
                .submit(vec![(SystemFactKind::DeadLetterEntry, record)])
                .await
                .map(|_| ()),
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => Ok(()),
            Err(error) => {
                self.background_record_error("cell request refusal was not recorded", error)
            }
        }
    }

    fn forward_wires_at(
        &self,
        forwards: &BTreeMap<EdgeId, Vec<super::share::OutletShape>>,
        credits: &BTreeMap<EdgeId, Credit>,
    ) -> BTreeMap<EdgeId, Vec<super::share::OutWire>> {
        self.forward_wires_for_revision(None, forwards, credits)
    }

    fn forward_wires_for_revision(
        &self,
        revision: Option<RevisionEpochId>,
        forwards: &BTreeMap<EdgeId, Vec<super::share::OutletShape>>,
        credits: &BTreeMap<EdgeId, Credit>,
    ) -> BTreeMap<EdgeId, Vec<super::share::OutWire>> {
        forwards
            .iter()
            .map(|(edge, outlets)| {
                let wires = outlets
                    .iter()
                    .map(|outlet| {
                        let address = self
                            .members
                            .get(outlet.to.actor())
                            .filter(|member| revision.is_none_or(|rev| rev >= member.birth))
                            .map(|member| member.address.clone())
                            .unwrap_or_else(absent_target);
                        super::share::OutWire {
                            edge: outlet.edge.clone(),
                            to: outlet.to.clone(),
                            address,
                            credit: credits.get(&outlet.edge).cloned(),
                        }
                    })
                    .collect();
                (edge.clone(), wires)
            })
            .collect()
    }

    fn forward_wires_history(
        &self,
        cell: &Cell,
    ) -> BTreeMap<RevisionEpochId, BTreeMap<EdgeId, Vec<super::share::OutWire>>> {
        cell.forward_history
            .iter()
            .map(|(revision, forwards)| {
                (
                    *revision,
                    self.forward_wires_for_revision(Some(*revision), forwards, &cell.credits),
                )
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    async fn stand_cell(
        &mut self,
        container: &NamedActorId,
        key: &circular_runtime::InstanceKey,
        prototype: &super::share::CellPrototype,
        minted: &Stamp<ActorId>,
        superseded: bool,
        owner: Address,
        mut restoration: Option<&mut CellRestore>,
    ) -> Result<Vec<Unassembled>, String> {
        let shapes =
            super::share::cell_shapes(prototype, key).map_err(|error| error.to_string())?;
        let cell_credits = credits(&shapes.actors, &BTreeMap::new(), &BTreeMap::new());
        let mut bound = self.credits.clone();
        bound.extend(cell_credits.clone());
        let mut assembly = prototype
            .assembly(self.stream)
            .executing(self.execution.clone());
        let mut failures = Vec::new();
        let mut behaviors = BTreeMap::new();
        let mut unstood_materials = Vec::new();
        for (actor, shape) in &shapes.actors {
            let material = restoration
                .as_deref_mut()
                .and_then(|restoration| restoration.actors.remove(actor));
            match assembly.behavior(actor, &shape.declaration) {
                Ok(behavior) => {
                    behaviors.insert(actor.clone(), (behavior, material));
                }
                Err(failure) => {
                    unstood_materials.push((actor.clone(), material));
                    failures.push(failure);
                }
            }
        }
        let mut addresses = self.addresses();
        let mut receivers = BTreeMap::new();
        for actor in behaviors.keys() {
            let (address, receiver) = Address::channel();
            if owner.stopped() {
                let _ = address.stop();
            }
            addresses.insert(actor.clone(), address);
            receivers.insert(actor.clone(), receiver);
        }
        let mut targets = self.target_bindings();
        for (actor, (_, material_opt)) in &behaviors {
            let mut cell_channel_floor = prototype.graph.revision;
            if let Some(rest) = restoration.as_deref() {
                for (&rev, past) in rest
                    .prototypes
                    .range(minted.revision()..=prototype.graph.revision)
                    .rev()
                {
                    let present = past.as_ref().is_some_and(|p| {
                        super::share::cell_shapes(p, key)
                            .is_ok_and(|s| s.actors.contains_key(actor))
                    });
                    if present {
                        cell_channel_floor = rev;
                    } else {
                        break;
                    }
                }
            }
            let belongs_to_minted = material_opt.as_ref().is_some_and(|mat| {
                mat.rows
                    .as_ref()
                    .is_ok_and(|rows| rows.arrivals.is_empty() || rows.minted_by(minted))
            });
            let recorded = if belongs_to_minted {
                restoration
                    .as_deref()
                    .and_then(|rest| rest.recorded_lives.get(&actor.as_actor_id()))
            } else {
                None
            };
            let effective_floor = if material_opt.is_none() || !belongs_to_minted {
                prototype.graph.revision
            } else {
                cell_channel_floor
            };
            targets.insert(
                actor.clone(),
                build_target_binding(addresses[actor].clone(), effective_floor, recorded, true),
            );
        }
        if let Some(rest) = restoration.as_deref() {
            for (actor, mat) in rest.actors.iter().chain(
                unstood_materials
                    .iter()
                    .filter_map(|(a, m)| Some((a, m.as_ref()?))),
            ) {
                if !targets.contains_key(actor)
                    && mat.rows.as_ref().is_ok_and(|rows| rows.minted_by(minted))
                    && let Some(recorded) = rest.recorded_lives.get(&actor.as_actor_id())
                {
                    targets.insert(
                        actor.clone(),
                        build_target_binding(
                            Address::channel().0,
                            RevisionEpochId::new(u64::MAX),
                            Some(recorded),
                            false,
                        ),
                    );
                }
            }
        }
        let mut ready = Vec::with_capacity(behaviors.len());
        for (actor, (behavior, material)) in behaviors {
            let inbox = receivers.remove(&actor).expect("a receiver per actor");
            let shape = shapes.actors[&actor].clone();
            let mailbox_capacity = mailbox_capacity(&shape);
            let mut share = bind(shape, &addresses, &bound);
            let unstood = |reason: String, detail| Unassembled {
                actor: actor.clone(),
                reason,
                detail,
            };
            let unavailable = Some(crate::activation_detail::activation::JOURNAL_UNAVAILABLE);
            let (behavior, column) = match material {
                None => (behavior, None),
                Some(mut material) => {
                    let emitted = std::mem::take(&mut material.emitted);
                    match restoration
                        .as_deref()
                        .expect("claimed material comes from the restoration")
                        .column(
                            material,
                            self.stream,
                            &self.execution,
                            &actor,
                            &mut share,
                            key,
                            minted,
                            behavior,
                            &targets,
                            &bound,
                        ) {
                        Ok(CellColumn::Fresh(behavior)) => (behavior, None),
                        Ok(CellColumn::Restored(behavior, column, revision)) => {
                            share.revision = revision;
                            (behavior, Some((column, emitted)))
                        }
                        Err(failure) => {
                            failures.push(unstood(failure.reason, failure.detail));
                            continue;
                        }
                    }
                }
            };
            let journal = match self.hand(&actor) {
                Ok(journal) => journal,
                Err(reason) => {
                    failures.push(unstood(reason, unavailable));
                    continue;
                }
            };
            if column.is_none() {
                share.set_rebind_causes(RebindHistory::default().pending(
                    share.revision,
                    &share.material,
                    &targets,
                ));
            }
            let life = match column {
                Some((mut column, emitted)) => match self.replay_for(&actor).await {
                    Ok((issuer, settled)) => {
                        column.settled = settled;
                        CellLife::Restored(issuer.replaying(&emitted), column)
                    }
                    Err(reason) => {
                        failures.push(unstood(reason, None));
                        continue;
                    }
                },
                None => {
                    let previous = self.preceding(&actor);
                    let held = match previous {
                        Some(_) => None,
                        None => match self.issuer_for(&actor).await {
                            Ok((issuer, _)) => Some(issuer),
                            Err(reason) => {
                                failures.push(unstood(reason, unavailable));
                                continue;
                            }
                        },
                    };
                    CellLife::New { previous, held }
                }
            };
            ready.push((
                actor,
                behavior,
                share,
                mailbox_capacity,
                journal,
                inbox,
                life,
            ));
        }
        for (actor, behavior, share, mailbox_capacity, journal, inbox, life) in ready {
            let address = addresses.get(&actor).expect("an address per actor").clone();
            address.door().pause(self.state.pause.is_some());
            let actor_type = behavior.actor_type;
            let edit = behavior
                .grants
                .as_ref()
                .and_then(EditAuthorityBearer::edit_authority)
                .and_then(|_| {
                    self.edit
                        .member(actor.as_actor_id(), actor.scope().clone(), address.clone())
                });
            let cells = (behavior.actor_type == ActorType::Replicator)
                .then(|| CellHand::new(self.commands.clone()));
            let end_claim = Arc::default();
            let task_end_claim = Arc::clone(&end_claim);
            let task = match life {
                CellLife::New { previous, held } => {
                    let lost = self.reread(&actor);
                    let stream = self.stream;
                    let approvals = self.approvals.clone();
                    let time = self.time.clone();
                    let pause = self.state.pause;
                    let cell_actor = actor.clone();
                    let cell_address = address.clone();
                    let cell_minted = minted.clone();
                    let diagnostics = self.execution.diagnostics();
                    let life = super::actor::begin(
                        inbox,
                        move |issuer| {
                            super::actor::Task::new(Spawn {
                                diagnostics,
                                cache: None,
                                end_claim: task_end_claim,
                                address: cell_address,
                                actor: cell_actor,
                                stream,
                                issuer,
                                behavior,
                                share,
                                journal,
                                approvals,
                                time,
                                pause,
                                mailbox_capacity,
                                cells,
                                edit,
                                cell_minted: Some(cell_minted),
                            })
                            .activated()
                        },
                        async move {
                            match held {
                                Some(issuer) => Ok(issuer),
                                None => lost.await.map(|(issuer, _)| issuer),
                            }
                        },
                        previous,
                    );
                    self.launch(&actor, &address, end_claim, life).0
                }
                CellLife::Restored(issuer, column) => {
                    if !column.activate
                        && let Some(life) = restoration
                            .as_deref()
                            .and_then(|rest| rest.recorded_lives.get(&actor.as_actor_id()))
                    {
                        address.door().restore_activation(life.activated.clone());
                    }
                    let spawn = Spawn {
                        diagnostics: self.execution.diagnostics(),
                        cache: None,
                        end_claim: task_end_claim,
                        address: address.clone(),
                        actor: actor.clone(),
                        stream: self.stream,
                        issuer,
                        behavior,
                        share,
                        journal,
                        approvals: self.approvals.clone(),
                        time: self.time.clone(),
                        pause: self.state.pause,
                        mailbox_capacity,
                        cells,
                        edit,
                        cell_minted: Some(minted.clone()),
                    };
                    self.launch(&actor, &address, end_claim, async move {
                        Ok(super::actor::restore_then_live(spawn, column, inbox).await)
                    })
                    .0
                }
            };
            let target_meta = targets
                .get(&actor)
                .cloned()
                .unwrap_or_else(|| TargetBinding {
                    address: address.clone(),
                    birth: prototype.graph.revision,
                    prior: Vec::new(),
                    standing: true,
                });
            self.members.insert(
                actor,
                Member {
                    address,
                    task,
                    actor_type,
                    birth: target_meta.birth,
                    prior: target_meta.prior,
                },
            );
        }
        let mut cell = Cell {
            owner,
            minted: minted.clone(),
            superseded,
            shapes: shapes.actors,
            credits: cell_credits,
            forward_history: BTreeMap::new(),
        };
        let mut history = BTreeMap::new();
        if let Some(restoration) = restoration.as_deref() {
            history.extend(
                restoration
                    .prototypes
                    .range(minted.revision()..)
                    .filter_map(|(&revision, past)| Some((revision, past.as_deref()?))),
            );
        }
        if !superseded && let Some(epoch) = self.prototypes.get(container) {
            history.extend(
                epoch
                    .range(minted.revision()..=prototype.graph.revision)
                    .map(|(&revision, past)| (revision, past.as_ref())),
            );
        }
        for (revision, past) in history {
            if revision < prototype.graph.revision
                && prototype.graph.keeps_cells_of(&past.graph)
                && let Ok(past_shapes) = super::share::cell_shapes(past, key)
            {
                let rebound = past_shapes.forwards.values().flatten().any(|outlet| {
                    self.members
                        .get(outlet.to.actor())
                        .is_some_and(|member| member.birth == revision)
                });
                cell.record_forwards(revision, &past_shapes.forwards, rebound);
            }
        }
        let revision = prototype.graph.revision;
        let rebound = shapes.forwards.values().flatten().any(|outlet| {
            self.members
                .get(outlet.to.actor())
                .is_some_and(|member| member.birth == revision)
        });
        cell.record_forwards(revision, &shapes.forwards, rebound);
        self.cells
            .entry(container.clone())
            .or_default()
            .insert(key.clone(), cell);
        self.publish();
        Ok(failures)
    }

    fn addresses(&self) -> BTreeMap<NamedActorId, Address> {
        self.members
            .iter()
            .map(|(actor, member)| (actor.clone(), member.address.clone()))
            .collect()
    }

    fn target_bindings(&self) -> BTreeMap<NamedActorId, TargetBinding> {
        self.members
            .iter()
            .map(|(actor, member)| {
                (
                    actor.clone(),
                    TargetBinding {
                        address: member.address.clone(),
                        birth: member.birth,
                        prior: member.prior.clone(),
                        standing: true,
                    },
                )
            })
            .collect()
    }

    /// Bind the producer's share with the committed starts of any destination channels
    /// replaced at this revision. Fresh peers may still be awaiting their Member slot.
    fn bind_live(
        &self,
        shape: AssemblyShare,
        address_of: impl Fn(&NamedActorId) -> Option<Address>,
        credits: &BTreeMap<EdgeId, Credit>,
    ) -> Share {
        let mut causes = Vec::new();
        let revision = shape.revision;
        let mut share = bind_with(
            shape,
            |to| {
                let address = address_of(to)?;
                let prior = match self.members.get(to) {
                    Some(member)
                        if member.birth == revision && member.address.same_channel(&address) =>
                    {
                        member.prior.last().filter(|prior| prior.rebound)
                    }
                    None => self
                        .refused
                        .get(to)
                        .and_then(|attempt| attempt.prior.as_ref()),
                    _ => None,
                };
                if let Some(prior) = prior {
                    causes.push(prior.activated.clone());
                }
                Some(address)
            },
            credits,
        );
        share.set_rebind_causes(causes);
        share
    }

    fn address_of(&self, actor: &NamedActorId) -> Option<Address> {
        self.members.get(actor).map(|member| member.address.clone())
    }

    fn assemble<'a>(
        &self,
        shapes: &BTreeMap<NamedActorId, AssemblyShare>,
        actors: impl Iterator<Item = &'a NamedActorId>,
        stood: &mut Stood,
    ) -> BTreeMap<NamedActorId, super::turn::Behavior> {
        let mut behaviors = BTreeMap::new();
        for actor in actors {
            let Some(shape) = shapes.get(actor) else {
                continue;
            };
            let actor_type = *shape.declaration.domain().actor_type();
            if actor_type == ActorType::PipelineActor {
                continue;
            }
            let mut assembly = shape
                .assembly(self.stream)
                .executing(self.execution.clone());
            if !assembly.boarded(actor_type) {
                if !shape.inlets.is_empty() {
                    stood.unboarded.push((actor.clone(), actor_type));
                }
                continue;
            }
            match assembly.behavior(actor, &shape.declaration) {
                Ok(behavior) => {
                    behaviors.insert(actor.clone(), behavior);
                }
                Err(failure) => stood.failures.push(failure),
            }
        }
        behaviors
    }

    async fn restore(&mut self, mut restoration: Restoration) -> Result<Stood, String> {
        let reads = std::mem::take(&mut restoration.reads);
        let AssemblyHistory {
            latest,
            actors: mut histories,
            revisions,
            mut selection,
        } = restoration.history;
        let shapes = histories
            .iter()
            .filter_map(|(actor, history)| {
                Some((actor.clone(), (**history.exact.get(&latest)?).clone()))
            })
            .collect::<BTreeMap<_, _>>();
        let mut stood = Stood::default();
        let actors: Vec<NamedActorId> = shapes
            .keys()
            .filter(|actor| match restoration.rows.refused.get(*actor) {
                Some(failure) => {
                    stood.failures.push(Unassembled {
                        actor: (*actor).clone(),
                        reason: failure.reason.clone(),
                        detail: failure.detail,
                    });
                    false
                }
                None => true,
            })
            .cloned()
            .collect();
        self.credits = credits(&shapes, &BTreeMap::new(), &BTreeMap::new());
        let behaviors = self.assemble(&shapes, actors.iter(), &mut stood);
        let mut receivers = BTreeMap::new();
        let mut addresses = self.addresses();
        for actor in behaviors.keys() {
            let (address, receiver) = Address::channel();
            addresses.insert(actor.clone(), address);
            receivers.insert(actor.clone(), receiver);
        }
        let mut targets: BTreeMap<NamedActorId, TargetBinding> = behaviors
            .keys()
            .map(|actor| {
                let floor = selection
                    .channel_floors
                    .get(actor)
                    .copied()
                    .unwrap_or(latest);
                let recorded = restoration.rows.recorded_lives.get(&actor.as_actor_id());
                (
                    actor.clone(),
                    build_target_binding(addresses[actor].clone(), floor, recorded, true),
                )
            })
            .collect();
        for (actor_id, recorded) in &restoration.rows.recorded_lives {
            let ActorId::Scoped {
                scope,
                local: circular_plan::LocalKey::Named(name),
            } = actor_id
            else {
                continue;
            };
            let named = NamedActorId::new(scope.clone(), name.clone());
            if !targets.contains_key(&named) && cell_owner(&named).is_none() {
                targets.insert(
                    named,
                    build_target_binding(
                        Address::channel().0,
                        RevisionEpochId::new(u64::MAX),
                        Some(recorded),
                        false,
                    ),
                );
            }
        }
        let mut cell_forwards: BTreeMap<_, _> = histories
            .iter()
            .filter_map(|(owner, history)| {
                let rows = selection.columns.get(owner)?.as_ref().ok()?;
                let recovery = CellForwardRecovery::for_column(rows, history, &self.resting)?;
                Some((owner.clone(), recovery))
            })
            .collect();
        let execution = self.execution.clone();
        let mut ready = Vec::with_capacity(behaviors.len());
        for (actor, behavior) in behaviors {
            let inbox = receivers.remove(&actor).expect("a receiver per actor");
            let shape = shapes
                .get(&actor)
                .expect("every standing actor has a shape")
                .clone();
            let mailbox_capacity = mailbox_capacity(&shape);
            let latest_shape = shape.clone();
            let mut share = bind(shape, &addresses, &self.credits);
            let history = histories.remove(&actor).expect("a standing actor history");
            let lives = Lives {
                stream: self.stream,
                history: &history,
                execution: &execution,
            };
            let rows = selection
                .columns
                .remove(&actor)
                .expect("a prepared actor column");
            let admissions = restoration.rows.admitted.remove(&actor).unwrap_or_default();
            let tail_seeded = selection.tail_seeded.remove(&actor);
            let (cache_path, snapshot) = selection
                .checkpoints
                .remove(&actor)
                .map_or((None, None), |(path, snapshot)| (Some(path), snapshot));
            let column = match rows.and_then(|rows| {
                lives.column(
                    &actor,
                    behavior,
                    &latest_shape,
                    rows,
                    selection
                        .plans
                        .remove(&actor)
                        .expect("a scanned actor column"),
                    snapshot,
                    tail_seeded,
                    restoration
                        .rows
                        .cell_facts
                        .remove(&actor)
                        .unwrap_or_default(),
                    &admissions,
                    &targets,
                    &self.credits,
                )
            }) {
                Ok(column) => column,
                Err(failure) => {
                    stood.failures.push(Unassembled {
                        actor,
                        reason: failure.reason,
                        detail: failure.detail,
                    });
                    continue;
                }
            };
            let door = addresses[&actor].door();
            door.pause(self.state.pause.is_some());
            let (behavior, mut column, revision, causes) = column;
            if !column.activate
                && let Some(life) = restoration.rows.recorded_lives.get(&actor.as_actor_id())
            {
                door.restore_activation(life.activated.clone());
            }
            share.set_rebind_causes(causes);
            share.revision = revision;
            let actor_type = behavior.actor_type;
            let has_replicator = behavior.actor_type == ActorType::Replicator
                || latest_shape.prototype.is_some()
                || history.exact.values().any(|s| s.prototype.is_some());
            let cells = has_replicator.then(|| {
                let floor = selection.cell_epoch_floors.remove(&actor);
                if let Some(floor) = floor {
                    self.cell_epoch_floor.insert(actor.clone(), floor);
                }
                if latest_shape.prototype.is_some() {
                    let epoch_protos: BTreeMap<RevisionEpochId, Arc<super::share::CellPrototype>> =
                        history
                            .exact
                            .iter()
                            .filter(|(rev, _)| floor.is_none_or(|f| **rev >= f))
                            .filter_map(|(rev, hist_shape)| {
                                Some((*rev, hist_shape.prototype.clone()?))
                            })
                            .collect();
                    if !epoch_protos.is_empty() {
                        self.prototypes.insert(actor.clone(), epoch_protos);
                    }
                }
                CellHand {
                    commands: self.commands.clone(),
                    recovery: cell_forwards.remove(&actor),
                    restoration: restoration.rows.cells(
                        &mut selection.columns,
                        &revisions,
                        &history,
                        &actor,
                    ),
                }
            });
            drop(history);
            let journal = match self.hand(&actor) {
                Ok(journal) => journal,
                Err(reason) => {
                    stood.failures.push(Unassembled {
                        actor,
                        reason,
                        detail: None,
                    });
                    continue;
                }
            };
            let issuer = match self.replay_for(&actor).await {
                Ok((issuer, settled)) => {
                    column.settled = settled;
                    issuer.replaying(
                        &restoration
                            .rows
                            .emitted
                            .remove(&actor.as_actor_id())
                            .unwrap_or_default(),
                    )
                }
                Err(reason) => {
                    stood.failures.push(Unassembled {
                        actor,
                        reason,
                        detail: None,
                    });
                    continue;
                }
            };
            let edit = behavior
                .grants
                .as_ref()
                .and_then(EditAuthorityBearer::edit_authority)
                .and_then(|_| {
                    self.edit.member(
                        actor.as_actor_id(),
                        actor.scope().clone(),
                        addresses.get(&actor).expect("an address per actor").clone(),
                    )
                });
            let spawn = Spawn {
                cache: cache_path
                    .map(|path| super::snapshot::Writer::new(path, self.execution.diagnostics())),
                diagnostics: self.execution.diagnostics(),
                end_claim: Arc::default(),
                address: addresses.get(&actor).expect("an address per actor").clone(),
                actor: actor.clone(),
                stream: self.stream,
                behavior,
                share,
                issuer,
                journal,
                approvals: self.approvals.clone(),
                time: self.time.clone(),
                pause: self.state.pause,
                mailbox_capacity,
                cells,
                edit,
                cell_minted: None,
            };
            let address = addresses.get(&actor).expect("an address per actor").clone();
            ready.push((actor, spawn, column, inbox, address, actor_type));
        }
        for (actor, spawn, column, inbox, address, actor_type) in ready {
            let end_claim = spawn.end_claim.clone();
            let handle = self
                .launch(&actor, &address, end_claim, async move {
                    Ok(super::actor::restore_then_live(spawn, column, inbox).await)
                })
                .0;
            stood.actors.push(actor.clone());
            let target_meta = targets
                .get(&actor)
                .cloned()
                .unwrap_or_else(|| TargetBinding {
                    address: address.clone(),
                    birth: latest,
                    prior: Vec::new(),
                    standing: true,
                });
            self.members.insert(
                actor,
                Member {
                    address,
                    task: handle,
                    actor_type,
                    birth: target_meta.birth,
                    prior: target_meta.prior,
                },
            );
        }
        self.shapes = shapes;
        self.remember_unstood(&stood);
        self.applied = Applied::At(latest);
        self.stood = Arc::new(stood.actors.iter().cloned().collect());
        self.take_reads(reads);
        self.publish();
        Ok(stood)
    }

    /// Transfer only the predecessor's issuer receipt. Supervision remains here
    /// until its own notice, even if the successor is cancelled before receiving it.
    fn preceding(&mut self, actor: &NamedActorId) -> Option<super::actor::Handoff> {
        self.retiring
            .iter_mut()
            .rev()
            .find(|life| &life.actor == actor)
            .and_then(|life| life.handoff.take())
    }

    fn rest(&mut self, actor: &NamedActorId, handoff: Result<Option<Issuer>, EndReason>) {
        let rest = match handoff {
            Ok(Some(issuer)) => Rest::Held(issuer, Ok(super::outlet::Settled::default())),
            Ok(None) | Err(_) => Rest::Lost,
        };
        self.resting.insert(actor.as_actor_id(), rest);
    }

    async fn issuer_for(&mut self, actor: &NamedActorId) -> Result<(Issuer, Settlement), String> {
        let id = actor.as_actor_id();
        match self.resting.remove(&id) {
            Some(Rest::Held(issuer, settled)) => Ok((issuer, settled)),
            Some(Rest::Lost) => {
                let read = self.reread(actor).await;
                if read.is_err() {
                    self.resting.insert(id, Rest::Lost);
                }
                read
            }
            None => Ok((Issuer::new(id), Ok(super::outlet::Settled::default()))),
        }
    }

    async fn replay_for(
        &mut self,
        actor: &NamedActorId,
    ) -> Result<(Issuer, super::outlet::Settled), String> {
        match self.issuer_for(actor).await? {
            (issuer, Ok(settled)) => Ok((issuer, settled)),
            (issuer, Err(reason)) => {
                self.resting
                    .insert(actor.as_actor_id(), Rest::Held(issuer, Err(reason.clone())));
                Err(reason)
            }
        }
    }

    fn reread(
        &self,
        actor: &NamedActorId,
    ) -> impl std::future::Future<Output = Result<(Issuer, Settlement), String>> + Send + 'static
    {
        let journal = self.journal.clone();
        let preparation = self.preparation.clone();
        let actor = actor.as_actor_id();
        async move { preparation.ask(move || reread(&journal, actor)).await }
    }

    fn hand(&self, actor: &NamedActorId) -> Result<crate::ColumnJournal, String> {
        self.journal.open_column(&actor.as_actor_id())
    }

    async fn prepare_lives(
        &mut self,
        behaviors: BTreeMap<NamedActorId, super::turn::Behavior>,
        shapes: &BTreeMap<NamedActorId, AssemblyShare>,
        stood: &mut Stood,
    ) -> Vec<PreparedLaunch> {
        let mut launches = Vec::new();
        let mut receivers = BTreeMap::new();
        let mut fresh = BTreeMap::new();
        for actor in behaviors.keys() {
            let (address, receiver) = Address::channel();
            fresh.insert(actor.clone(), address);
            receivers.insert(actor.clone(), receiver);
        }
        for (actor, behavior) in behaviors {
            let shape = shapes
                .get(&actor)
                .expect("every standing actor has a shape")
                .clone();
            let mailbox_capacity = mailbox_capacity(&shape);
            let share = self.bind_live(
                shape,
                |to| fresh.get(to).cloned().or_else(|| self.address_of(to)),
                &self.credits,
            );
            let address = fresh.get(&actor).expect("an address per actor").clone();
            let inbox = receivers.remove(&actor).expect("a receiver per actor");
            address.door().pause(self.state.pause.is_some());
            let actor_type = behavior.actor_type;
            let cells = (behavior.actor_type == ActorType::Replicator)
                .then(|| CellHand::new(self.commands.clone()));
            let unopened = |actor: NamedActorId, reason: String| Unassembled {
                actor,
                reason,
                detail: Some(crate::activation_detail::activation::JOURNAL_UNAVAILABLE),
            };
            let journal = match self.hand(&actor) {
                Ok(journal) => journal,
                Err(reason) => {
                    stood.failures.push(unopened(actor, reason));
                    continue;
                }
            };
            let previous = self.preceding(&actor);
            let held = match if previous.is_none() {
                self.issuer_for(&actor)
                    .await
                    .map(|(issuer, _)| Some(issuer))
            } else {
                Ok(None)
            } {
                Ok(held) => held,
                Err(reason) => {
                    stood.failures.push(unopened(actor, reason));
                    continue;
                }
            };
            let lost = self.reread(&actor);
            let cache = super::snapshot::path(
                self.journal.source_custody_root(),
                self.stream,
                &actor,
                &self.execution.diagnostics(),
            )
            .ok()
            .map(|path| super::snapshot::Writer::new(path, self.execution.diagnostics()));
            let edit = behavior
                .grants
                .as_ref()
                .and_then(EditAuthorityBearer::edit_authority)
                .and_then(|_| {
                    self.edit
                        .member(actor.as_actor_id(), actor.scope().clone(), address.clone())
                });
            let task_actor = actor.clone();
            let task_address = address.clone();
            let diagnostics = self.execution.diagnostics();
            let stream = self.stream;
            let approvals = self.approvals.clone();
            let time = self.time.clone();
            let pause = self.state.pause;
            let end_claim = Arc::default();
            let task_end_claim = Arc::clone(&end_claim);
            let birth = share.revision;
            let life = super::actor::begin(
                inbox,
                move |issuer| {
                    super::actor::Task::new(Spawn {
                        diagnostics,
                        cache,
                        end_claim: task_end_claim,
                        address: task_address,
                        actor: task_actor,
                        stream,
                        behavior,
                        share,
                        issuer,
                        journal,
                        approvals,
                        time,
                        pause,
                        mailbox_capacity,
                        cells,
                        edit,
                        cell_minted: None,
                    })
                    .activated()
                },
                async move {
                    match held {
                        Some(issuer) => Ok(issuer),
                        None => lost.await.map(|(issuer, _)| issuer),
                    }
                },
                previous,
            );
            let (task, launch) = self.prepare_launch(&actor, &address, end_claim, life);
            launches.push(launch);
            let prior = self
                .refused
                .remove(&actor)
                .and_then(|attempt| attempt.prior);
            stood.actors.push(actor.clone());
            self.members.insert(
                actor,
                Member {
                    address,
                    task,
                    actor_type,
                    birth,
                    prior: prior.into_iter().collect(),
                },
            );
        }
        launches
    }
}

#[derive(Default)]
struct ColumnRows {
    arrivals: Vec<super::inlet::Recorded>,
    lifecycle: Vec<(usize, Result<Option<super::actor::Life>, String>)>,
}

impl ColumnRows {
    fn read(
        stream: StreamId,
        actor: &NamedActorId,
        rows: &[crate::recorded::RecordedArrival],
        outcomes: Vec<super::column::Outcome>,
    ) -> Result<Self, RecoveryRefusal> {
        let mut arrivals = rows
            .iter()
            .map(|row| super::column::recorded(stream, row))
            .chain(
                outcomes
                    .into_iter()
                    .map(|outcome| super::column::outcome(stream, actor.clone(), outcome)),
            )
            .collect::<Result<Vec<_>, _>>()?;
        arrivals.sort_by_key(|arrival| arrival.index);
        let lifecycle = arrivals
            .iter()
            .enumerate()
            .filter(|(_, row)| is_lifecycle(&row.inlet))
            .map(|(i, row)| {
                (
                    i,
                    super::turn::lifecycle(&row.inlet, row.event.payload().value()),
                )
            })
            .collect();
        Ok(Self {
            arrivals,
            lifecycle,
        })
    }

    fn minted_by(&self, minted: &Stamp<ActorId>) -> bool {
        self.declaring().next_back().is_some_and(|row| {
            row.event
                .causality()
                .parents()
                .iter()
                .any(|parent| parent.stamp() == minted)
        })
    }

    fn declaring(&self) -> impl DoubleEndedIterator<Item = &super::inlet::Recorded> {
        self.lifecycle
            .iter()
            .filter(|(_, life)| {
                life.as_ref()
                    .is_ok_and(|life| life.as_ref().is_some_and(|life| life.declares()))
            })
            .map(|(i, _)| &self.arrivals[*i])
    }

    fn consumption_boundary(&self) -> Result<ArrivalIndex, String> {
        self.consumption_boundary_from(ArrivalIndex::FIRST)
    }

    fn consumption_boundary_from(
        &self,
        default_start: ArrivalIndex,
    ) -> Result<ArrivalIndex, String> {
        let mut paused = None;
        let mut stop = None;
        for (i, life) in &self.lifecycle {
            let life = life.as_ref().map_err(Clone::clone)?.as_ref();
            match life {
                Some(super::actor::Life::Pause { consumed, .. }) => paused = Some(*consumed),
                Some(super::actor::Life::Resume) => paused = None,
                _ => {}
            }
            if *i + 1 == self.arrivals.len() {
                stop = life.and_then(|life| life.stop_coordinate());
            }
        }
        Ok(paused.or(stop).unwrap_or_else(|| {
            self.arrivals
                .last()
                .map_or(default_start, |row| row.index.next().unwrap_or(row.index))
        }))
    }
}

struct LifePlan {
    comparisons: Vec<(RevisionEpochId, RevisionEpochId)>,
    builds: Vec<(ArrivalIndex, RevisionEpochId, Option<bool>)>,
    tail: Result<ColumnTail, String>,
}

struct ColumnTail {
    last: Option<LastDeclaration>,
    starts: BTreeSet<ArrivalIndex>,
    skipped: Vec<std::ops::Range<ArrivalIndex>>,
    consumed: ArrivalIndex,
    has_replicator: bool,
}

impl ColumnTail {
    fn flat_through<D>(&self, latest: &super::share::ShareShape<D>) -> RevisionEpochId {
        if self.has_replicator || latest.prototype.is_some() {
            return latest.revision;
        }
        self.last.as_ref().map_or(latest.revision, |last| {
            last.current.unwrap_or(last.revision)
        })
    }
}

struct LastDeclaration {
    first: Option<RevisionEpochId>,
    revision: RevisionEpochId,
    change: Option<bool>,
    current: Option<RevisionEpochId>,
}

impl LastDeclaration {
    fn current_revision<D: Clone + PartialEq>(
        &self,
        before: &super::share::ShareShape<D>,
        after: &super::share::ShareShape<D>,
    ) -> RevisionEpochId {
        if self.change.is_some()
            || !before.same_as(after)
            || (self.revision < after.revision && after.is_entry())
        {
            after.revision
        } else {
            self.revision
        }
    }
}

impl LifePlan {
    fn scan(
        history: &super::edit::Through,
        actor: &NamedActorId,
        own: &BTreeMap<RevisionEpochId, &circular_plan::ActorDecl>,
        rows: &ColumnRows,
        tail_seed: Option<&super::snapshot::Snapshot>,
        required: &mut BTreeSet<RevisionEpochId>,
    ) -> Self {
        let mut builds = Vec::new();
        let mut comparisons = Vec::new();
        let tail = history.scan_lives(
            actor,
            own,
            rows,
            tail_seed,
            required,
            &mut builds,
            &mut comparisons,
        );
        Self {
            builds,
            tail,
            comparisons,
        }
    }

    fn set_current(&mut self, before: &FlatShare, latest: &FlatShare) {
        let Ok(tail) = &mut self.tail else { return };
        if tail.has_replicator || latest.prototype.is_some() {
            return;
        }
        let Some(last) = &mut tail.last else { return };
        if last.revision == before.revision {
            last.current = Some(last.current_revision(before, latest));
        }
    }
}

impl super::edit::Through<FlatShapes> {
    fn prepare_materials(
        &mut self,
        actor: &NamedActorId,
        plan: &LifePlan,
        history: &mut ActorHistory,
        execution: &crate::execution_profile::ProductExecutionProfile,
        interrupt: RecoveryInterrupt,
    ) -> Result<(), Unprepared> {
        let Ok(tail) = &plan.tail else {
            return Ok(());
        };
        let latest = &history.exact[&self.last];
        let current = tail.last.as_ref().map_or(self.last, |last| {
            last.current
                .unwrap_or_else(|| last.current_revision(&history.exact[&last.revision], latest))
        });
        for (at, shapes) in self.revisions.range_mut(..=tail.flat_through(latest)) {
            interrupt.observed()?;
            if let Some(flat) = shapes
                .as_mut()
                .map_err(|error| error.to_string())?
                .remove(actor)
            {
                if *at <= current {
                    history.material(actor, flat, execution);
                } else {
                    history
                        .later_cell_declarations
                        .push((*at, flat.facts.declaration));
                }
            }
        }
        Ok(())
    }
}

impl super::edit::Through {
    pub(crate) fn can_tail_seed_actor(
        &self,
        actor: &NamedActorId,
        snapshot_revision: RevisionEpochId,
        life_revision: RevisionEpochId,
        last_config_outlet: Option<RevisionEpochId>,
    ) -> bool {
        if cell_owner(actor).is_some() || last_config_outlet.is_some_and(|at| at >= life_revision) {
            return false;
        }
        let own = self.actor_declarations(actor);
        if !own.contains_key(&snapshot_revision) || !own.contains_key(&life_revision) {
            return false;
        }
        let narrow = own.iter().all(|(at, declaration)| {
            declaration.config_refs().is_empty()
                && !matches!(
                    *declaration.domain().actor_type(),
                    ActorType::Replicator | ActorType::PipelineActor | ActorType::Agent
                )
                && self
                    .revisions
                    .get(at)
                    .and_then(|r| r.as_ref().ok())
                    .is_some_and(|flat| super::share::prototype_parts(&flat.graph, actor).is_none())
        });
        if !narrow {
            return false;
        }
        let mut prev = snapshot_revision;
        for (&rev, &decl) in own.range((
            std::ops::Bound::Excluded(snapshot_revision),
            std::ops::Bound::Unbounded,
        )) {
            let replaced = self.replaces(actor, prev, rev);
            if Self::change(own[&prev], decl, replaced) == Some(true) {
                return false;
            }
            prev = rev;
        }
        !self.replaces(actor, prev, self.last)
    }

    pub(crate) fn can_restore_tail_seed_behavior(
        &self,
        view: &circular_store::JournalView,
        standing_cache: &mut BTreeMap<
            RevisionEpochId,
            Option<crate::tap_pilot::StandingDeclarations>,
        >,
        stream: StreamId,
        actor: &NamedActorId,
        snap: &super::snapshot::Snapshot,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) -> bool {
        let Some(Ok(flat)) = self.revisions.get(&snap.revision) else {
            return false;
        };
        let standing = standing_cache
            .entry(snap.revision)
            .or_insert_with(|| {
                let edit_history = super::edit::History::new(Ok(Some(view.clone())));
                let reading = edit_history.reading_at(snap.revision.get()).ok()?;
                let plan = reading.state().ok()?.current_plan().ok()?;
                let ports = crate::declarations::resolve_ports(&plan, &Ok(flat.clone())).ok()?;
                Some(crate::tap_pilot::StandingDeclarations::from_flat(
                    flat.declarations.clone(),
                    &ports,
                ))
            })
            .as_ref();
        let Some(standing) = standing else {
            return false;
        };
        let target = TargetSet {
            actors: BTreeSet::from([actor.clone()]),
            ..TargetSet::default()
        };
        let Some(flat_share) =
            super::share::flat_shapes_for(&flat.graph, &flat.declarations, snap.revision, &target)
                .standing()
                .remove(actor)
        else {
            return false;
        };
        if flat_share.cell || flat_share.prototype.is_some() {
            return false;
        }
        let mut shape = flat_share.attach(standing, Default::default());
        super::share::grant(actor, &mut shape, execution);
        let Ok(mut behavior) = shape
            .assembly(stream)
            .executing(Arc::new(execution.clone()))
            .behavior(actor, &shape.declaration)
        else {
            return false;
        };
        if behavior.actor_type == ActorType::Replicator || behavior.actor.is_none() {
            return false;
        }
        match &snap.state {
            Some(state) => behavior.restore_state(state.clone()).is_ok(),
            None => behavior.state().is_ok_and(|state| state.is_none()),
        }
    }

    fn actor_declarations(
        &self,
        actor: &NamedActorId,
    ) -> BTreeMap<RevisionEpochId, &circular_plan::ActorDecl> {
        self.revisions
            .iter()
            .filter_map(|(r, flat)| Some((*r, flat.as_ref().ok()?.graph.actors().get(actor)?)))
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_lives(
        &self,
        actor: &NamedActorId,
        own: &BTreeMap<RevisionEpochId, &circular_plan::ActorDecl>,
        rows: &ColumnRows,
        tail_seed: Option<&super::snapshot::Snapshot>,
        required: &mut BTreeSet<RevisionEpochId>,
        builds: &mut Vec<(ArrivalIndex, RevisionEpochId, Option<bool>)>,
        comparisons: &mut Vec<(RevisionEpochId, RevisionEpochId)>,
    ) -> Result<ColumnTail, String> {
        if tail_seed.is_none()
            && rows
                .arrivals
                .first()
                .is_some_and(|row| !is_lifecycle(&row.inlet))
        {
            return Err("the recorded column does not begin with this actor's activation".into());
        }
        let narrow = own.iter().all(|(at, declaration)| {
            declaration.config_refs().is_empty()
                && *declaration.domain().actor_type() != ActorType::Replicator
                && super::share::prototype_parts(&self.revisions[at].as_ref().unwrap().graph, actor)
                    .is_none()
        });
        let mut stopped = None;
        let mut last = None;
        let mut starts = BTreeSet::new();
        let mut skipped = Vec::new();
        let mut declared = Vec::new();
        if let Some(seed) = tail_seed {
            if !own.contains_key(&seed.revision) {
                return Err(format!(
                    "revision {} does not declare this actor",
                    seed.revision.get()
                ));
            }
            starts.insert(seed.life_start);
            last = Some(seed.revision);
            builds.push((seed.incarnation_start, seed.revision, None));
            required.insert(seed.revision);
            declared.push((seed.incarnation_start, seed.revision));
            for (rev, _) in &seed.activated_outlets {
                if let Some((&key, _)) = material_at(own, *rev) {
                    required.insert(key);
                }
            }
        }
        for (i, body) in &rows.lifecycle {
            let arrival = &rows.arrivals[*i];
            if tail_seed.is_some_and(|seed| arrival.index < seed.index) {
                continue;
            }
            let revision = arrival.at.revision();
            if !narrow && let Some((&key, _)) = material_at(own, revision) {
                required.insert(key);
            }
            match body.as_ref().map_err(Clone::clone)? {
                Some(super::actor::Life::Stop(consumed)) => {
                    stopped = Some(*consumed..arrival.index);
                    continue;
                }
                Some(body) if body.declares() => {}
                _ => continue,
            }
            let declaration = own.get(&revision).copied().ok_or_else(|| {
                if self.revisions.contains_key(&revision) {
                    format!("revision {} does not declare this actor", revision.get())
                } else {
                    format!(
                        "a lifecycle arrival names revision {} which has no recorded declaration",
                        revision.get()
                    )
                }
            })?;
            let left = last.is_some_and(|before| self.leaves(actor, before, revision));
            let replaced =
                left || last.is_some_and(|before| self.replaces(actor, before, revision));
            if last.is_none() || left {
                starts.insert(arrival.index);
                skipped.extend(stopped.take());
            }
            stopped = None;
            let change = last.and_then(|before| Self::change(own[&before], declaration, replaced));
            if last.is_none() || change.is_some() {
                builds.push((arrival.index, revision, change));
                required.insert(revision);
            }
            if narrow
                && !replaced
                && let Some(before) = last
            {
                comparisons.push((before, revision));
            }
            last = Some(revision);
            declared.push((arrival.index, revision));
        }
        let first = match tail_seed {
            Some(seed) => material_at(own, seed.life_revision)
                .map(|(key, _)| *key)
                .or_else(|| super::actor::first_material(own, &rows.arrivals).map(|(key, _)| *key)),
            None => super::actor::first_material(own, &rows.arrivals).map(|(key, _)| *key),
        };
        if (!narrow || last.is_none())
            && let Some(key) = first
        {
            required.insert(key);
        }
        let last = last.map(|revision| {
            required.insert(revision);
            LastDeclaration {
                revision,
                change: Self::change(
                    own[&revision],
                    own[&self.last],
                    self.leaves(actor, revision, self.last)
                        || self.replaces(actor, revision, self.last),
                ),
                first: if narrow { first } else { None },
                current: None,
            }
        });
        let consumed =
            rows.consumption_boundary_from(tail_seed.map_or(ArrivalIndex::FIRST, |s| s.index))?;
        if let Some((_, r)) = declared
            .iter()
            .rev()
            .find(|(i, _)| *i < consumed && !skipped.iter().any(|range| range.contains(i)))
        {
            required.insert(*r);
        }
        let has_replicator = own
            .values()
            .any(|declaration| *declaration.domain().actor_type() == ActorType::Replicator);
        Ok(ColumnTail {
            last,
            starts,
            skipped,
            consumed,
            has_replicator,
        })
    }

    fn leaves(&self, actor: &NamedActorId, from: RevisionEpochId, to: RevisionEpochId) -> bool {
        use std::ops::Bound::{Excluded, Unbounded};
        self.revisions
            .range((Excluded(from), Unbounded))
            .take_while(|(r, _)| **r <= to)
            .any(|(_, shapes)| {
                shapes.as_ref().is_ok_and(|flat| {
                    !flat
                        .graph
                        .actors()
                        .get(actor)
                        .is_some_and(|decl| *decl.domain().actor_type() != ActorType::PipelineActor)
                })
            })
    }

    fn replaces(&self, actor: &NamedActorId, from: RevisionEpochId, to: RevisionEpochId) -> bool {
        use std::ops::Bound::{Excluded, Unbounded};
        let before = self
            .revisions
            .get(&from)
            .and_then(|shapes| shapes.as_ref().ok())
            .and_then(|flat| flat.graph.actors().get(actor));
        let Some(before) = before else {
            return false;
        };
        self.revisions
            .range((Excluded(from), Unbounded))
            .take_while(|(r, _)| **r <= to)
            .any(|(_, shapes)| {
                shapes
                    .as_ref()
                    .is_ok_and(|flat| match flat.graph.actors().get(actor) {
                        None => true,
                        Some(decl) => {
                            decl.domain().actor_type() != before.domain().actor_type()
                                || decl.authored_generation() != before.authored_generation()
                        }
                    })
            })
    }

    fn change(
        before: &circular_plan::ActorDecl,
        after: &circular_plan::ActorDecl,
        left: bool,
    ) -> Option<bool> {
        let replace = left
            || before.domain().actor_type() != after.domain().actor_type()
            || before.authored_generation() != after.authored_generation();
        (replace || before != after).then_some(replace)
    }
}

#[derive(Default)]
struct ActorHistory {
    later_cell_declarations: Vec<(RevisionEpochId, circular_plan::ActorDecl)>,
    materials: BTreeMap<RevisionEpochId, Material>,
    exact: BTreeMap<RevisionEpochId, Arc<AssemblyShare>>,
    cache_shape: Option<Arc<AssemblyShare>>,
}

impl ActorHistory {
    fn attach(
        &mut self,
        actor: &NamedActorId,
        flat: &FlatShare,
        standing: &crate::tap_pilot::StandingDeclarations,
        required: bool,
        cache: bool,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) {
        let mut shape = flat.clone().attach(standing, Default::default());
        super::share::grant(actor, &mut shape, execution);
        let shape = Arc::new(shape);
        if cache {
            self.cache_shape = Some(shape.clone());
        }
        if required {
            self.exact.insert(flat.revision, shape);
        }
    }

    fn material(
        &mut self,
        actor: &NamedActorId,
        flat: FlatShare,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) {
        let at = flat.revision;
        let material = match self.exact.get(&at) {
            Some(shape) => Material::Exact(shape.clone()),
            None => Material::inherit(actor, flat, &self.exact, execution),
        };
        self.materials.insert(at, material);
    }
}

struct Lives<'a> {
    stream: StreamId,
    history: &'a ActorHistory,
    execution: &'a Arc<crate::execution_profile::ProductExecutionProfile>,
}

impl Lives<'_> {
    fn cache(
        &self,
        actor: &NamedActorId,
        snapshot: super::snapshot::Snapshot,
        revision: Option<RevisionEpochId>,
        tail_seeded: bool,
        column: &mut Column,
    ) {
        let previous = column
            .arrivals
            .iter()
            .find(|arrival| arrival.index.next() == Some(snapshot.index));
        let previous_valid = if tail_seeded && previous.is_none() {
            snapshot.index > snapshot.life_start
        } else {
            previous.is_some_and(|arrival| arrival.at == snapshot.previous)
        };
        let valid = snapshot.stream == self.stream
            && snapshot.previous.producer() == &actor.as_actor_id()
            && snapshot.index <= column.consumed
            && previous_valid
            && revision == Some(snapshot.revision)
            && !column
                .skipped
                .iter()
                .any(|range| range.contains(&snapshot.index));
        if !valid {
            super::snapshot::miss(&self.execution.diagnostics(), actor, "column_mismatch");
            return;
        }
        if column
            .starts
            .iter()
            .any(|&start| start != snapshot.life_start)
            || column.prepared.iter().any(|(&index, incarnation)| {
                index > snapshot.incarnation_start && incarnation.replace
            })
            || column.pending.as_ref().is_some_and(|(_, incarnation)| {
                incarnation
                    .as_ref()
                    .is_some_and(|incarnation| incarnation.replace)
            })
        {
            super::snapshot::miss(
                &self.execution.diagnostics(),
                actor,
                "lifetime_history_changed",
            );
            return;
        }
        let mut latest_before_cut: Option<(circular_core::Hlc, u64)> = None;
        for record in &column.cell_facts {
            match crate::incarnation_transition::standing_incarnation(record) {
                Ok(Some((_, generation))) => {
                    let hlc = record.header().at().hlc();
                    if hlc > snapshot.previous.hlc() {
                        super::snapshot::miss(
                            &self.execution.diagnostics(),
                            actor,
                            "incarnation_history_changed",
                        );
                        return;
                    }
                    if latest_before_cut.is_none_or(|(prev_hlc, _)| prev_hlc <= hlc) {
                        latest_before_cut = Some((hlc, generation));
                    }
                }
                Err(_) => {
                    super::snapshot::miss(
                        &self.execution.diagnostics(),
                        actor,
                        "incarnation_history_unreadable",
                    );
                    return;
                }
                Ok(None) => {}
            }
        }
        if let Some((_, generation)) = latest_before_cut
            && generation != snapshot.generation
        {
            super::snapshot::miss(
                &self.execution.diagnostics(),
                actor,
                "incarnation_history_changed",
            );
            return;
        }
        if column.cell_facts.iter().any(|record| {
            matches!(record.header().key(), circular_store::ClassKey::Observation(
                circular_store::ObservationKey::StreamItem(_, _, item)
            ) if item.kind() == &circular_core::BuiltinObservationName::InstanceTransition)
        }) {
            super::snapshot::miss(&self.execution.diagnostics(), actor, "instance_history");
            return;
        }
        if self
            .history
            .exact
            .last_key_value()
            .map(|(_, shape)| shape)
            .is_some_and(|shape| shape.prototype.is_some() || shape.cell)
        {
            super::snapshot::miss(&self.execution.diagnostics(), actor, "cell_owner");
            return;
        }
        let Some(mut behavior) = self
            .history
            .cache_shape
            .as_ref()
            .and_then(|shape| self.behavior(actor, shape).ok())
        else {
            super::snapshot::miss(
                &self.execution.diagnostics(),
                actor,
                "declaration_unavailable",
            );
            return;
        };
        if behavior.actor_type == ActorType::Replicator {
            super::snapshot::miss(&self.execution.diagnostics(), actor, "cell_owner");
            return;
        }
        if behavior.actor.is_none() {
            super::snapshot::miss(&self.execution.diagnostics(), actor, "config_unresolved");
            return;
        }
        behavior.incarnation =
            crate::declarations::fresh_incarnation(self.stream, actor, snapshot.generation);
        column.snapshot = Some((snapshot, behavior));
    }

    #[allow(clippy::too_many_arguments)]
    fn column(
        &self,
        actor: &NamedActorId,
        latest: super::turn::Behavior,
        latest_shape: &AssemblyShare,
        rows: ColumnRows,
        plan: LifePlan,
        snapshot: Option<super::snapshot::Snapshot>,
        tail_seeded: bool,
        cell_facts: Vec<circular_store::Record<circular_store::ProductStore>>,
        admissions: &[super::column::Admitted],
        targets: &BTreeMap<NamedActorId, TargetBinding>,
        credits: &BTreeMap<EdgeId, Credit>,
    ) -> Result<
        (
            super::turn::Behavior,
            Column,
            RevisionEpochId,
            Vec<Stamp<ActorId>>,
        ),
        RecoveryRefusal,
    > {
        let LifePlan { builds, tail, .. } = plan;
        let mut initial = None;
        let mut prepared = BTreeMap::new();
        for (index, revision, replace) in builds {
            let behavior = self.behavior(actor, &self.history.exact[&revision])?;
            if let Some(replace) = replace {
                prepared.insert(
                    index,
                    Box::new(Incarnation {
                        replace,
                        behavior,
                        cells: None,
                    }),
                );
            } else {
                initial = Some(behavior);
            }
        }
        let ColumnTail {
            last,
            starts,
            skipped,
            consumed,
            has_replicator: _,
        } = tail?;
        let base_current = *self
            .history
            .materials
            .last_key_value()
            .expect("current actor material")
            .0;
        let rebinds = RebindHistory::of(&rows, &skipped);
        let causes;
        let (behavior, pending, activate, current_revision) = match (initial, last) {
            (Some(initial), Some(last)) => {
                causes = rebinds.pending(last.revision, latest_shape, targets);
                let rebound_target = latest_shape.outlets.values().flatten().any(|wire| {
                    targets
                        .get(wire.to.actor())
                        .is_some_and(|binding| binding.standing && binding.birth > last.revision)
                });
                let current_revision = if rebound_target || !causes.is_empty() {
                    latest_shape.revision
                } else {
                    base_current
                };
                let pending =
                    (current_revision != last.revision || !causes.is_empty()).then(|| {
                        (
                            current_revision,
                            last.change.map(|replace| {
                                Box::new(Incarnation {
                                    behavior: latest,
                                    replace,
                                    cells: None,
                                })
                            }),
                        )
                    });
                (initial, pending, false, current_revision)
            }
            _ => {
                causes = rebinds.pending(base_current, latest_shape, targets);
                (latest, None, true, base_current)
            }
        };
        let mut materials_map = self.history.materials.clone();
        if current_revision > base_current {
            materials_map
                .entry(current_revision)
                .or_insert_with(|| Material::Exact(Arc::new(latest_shape.clone())));
        }
        let inlets = materials_map
            .range(..current_revision)
            .map(|(r, material)| {
                let (ins, _) = bind_wires((**material).clone(), |_| None, credits);
                (*r, ins)
            })
            .collect();
        let mut declaring_revs: BTreeMap<RevisionEpochId, BTreeSet<ArrivalIndex>> = BTreeMap::new();
        if let Some(seed) = snapshot.as_ref().filter(|_| tail_seeded) {
            for &(revision, sequence) in &seed.activated_outlets {
                let index = ArrivalIndex::new(sequence);
                if index < seed.index {
                    declaring_revs.entry(revision).or_default().insert(index);
                }
            }
        }
        for row in rows.declaring() {
            if skipped.iter().any(|range| range.contains(&row.index)) {
                continue;
            }
            declaring_revs
                .entry(row.at.revision())
                .or_default()
                .insert(row.index);
        }
        let all_outlet_revs: BTreeSet<RevisionEpochId> = materials_map
            .range(..current_revision)
            .map(|(r, _)| *r)
            .chain(declaring_revs.keys().copied())
            .collect();
        let mut outlets = Vec::new();
        for r in all_outlet_revs {
            let material = material_at(&materials_map, r)
                .expect("material at or before declared revision")
                .1;
            let Some(indices) = declaring_revs.get(&r) else {
                let (_, outs) = bind_wires(
                    (**material).clone(),
                    |wire| rebinds.address(wire, targets, r, None, true),
                    credits,
                );
                outlets.push((r, outs));
                continue;
            };
            for (step, &index) in indices.iter().enumerate() {
                let (_, outs) = bind_wires(
                    (**material).clone(),
                    |wire| {
                        rebinds.address(wire, targets, r, Some(index), step + 1 == indices.len())
                    },
                    credits,
                );
                outlets.push((r, outs));
            }
        }
        let held = admissions
            .iter()
            .map(|admitted| {
                super::column::admitted(self.stream, admitted, credits)
                    .map(|delivery| (delivery, admitted.observed_at))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let cache = snapshot.map(|snapshot| {
            let revision = rows
                .declaring()
                .rev()
                .find(|row| row.index < snapshot.index)
                .map(|row| row.at.revision())
                .or_else(|| tail_seeded.then_some(snapshot.revision));
            (snapshot, revision)
        });
        let mut column = Column {
            materials: materials_map.values().cloned().collect(),
            snapshot: None,
            arrivals: rows.arrivals,
            consumed,
            prepared,
            pending,
            activate,
            inlets,
            outlets,
            held,
            skipped,
            starts,
            flags: materials_map
                .iter()
                .map(|(r, m)| (*r, m.declaration.flags()))
                .collect(),
            cell_facts,
            cell_declarations: materials_map
                .iter()
                .map(|(r, m)| (*r, m.declaration.clone()))
                .chain(
                    self.history
                        .later_cell_declarations
                        .iter()
                        .filter(|(r, _)| !materials_map.contains_key(r))
                        .cloned(),
                )
                .collect(),
            settled: super::outlet::Settled::default(),
            prototypes: self
                .history
                .exact
                .iter()
                .filter_map(|(r, s)| Some((*r, s.prototype.clone()?)))
                .collect(),
        }
        .check_inlets(actor)?;
        if let Some((snapshot, revision)) = cache {
            self.cache(actor, snapshot, revision, tail_seeded, &mut column);
        }
        Ok((behavior, column, current_revision, causes))
    }

    fn behavior(
        &self,
        actor: &NamedActorId,
        shape: &AssemblyShare,
    ) -> Result<super::turn::Behavior, String> {
        shape
            .assembly(self.stream)
            .executing(self.execution.clone())
            .behavior(actor, &shape.declaration)
            .map_err(|failure| failure.reason)
    }
}

fn credits(
    shapes: &BTreeMap<NamedActorId, AssemblyShare>,
    before: &BTreeMap<NamedActorId, AssemblyShare>,
    previous: &BTreeMap<EdgeId, Credit>,
) -> BTreeMap<EdgeId, Credit> {
    let mut credits = BTreeMap::new();
    for (actor, shape) in shapes {
        for (edge, inlet) in &shape.inlets {
            if !holds_back(&inlet.policy) {
                continue;
            }
            let unchanged = before
                .get(actor)
                .and_then(|old| old.inlets.get(edge))
                .is_some_and(|old| old.policy == inlet.policy);
            let credit = previous
                .get(edge)
                .filter(|_| unchanged)
                .cloned()
                .unwrap_or_else(|| Arc::new(Semaphore::new(inlet.policy.effective_capacity())));
            credits.insert(edge.clone(), credit);
        }
    }
    credits
}

/// The disconnected binding for a target that never stood. A closed historical
/// life still has its own distinct address.
pub(super) fn absent_target() -> Address {
    static ABSENT: std::sync::OnceLock<Address> = std::sync::OnceLock::new();
    ABSENT.get_or_init(|| Address::channel().0).clone()
}

fn bind(
    shape: AssemblyShare,
    addresses: &BTreeMap<NamedActorId, Address>,
    credits: &BTreeMap<EdgeId, Credit>,
) -> Share {
    bind_with(shape, |to| addresses.get(to).cloned(), credits)
}

fn bind_with(
    shape: AssemblyShare,
    mut address_of: impl FnMut(&NamedActorId) -> Option<Address>,
    credits: &BTreeMap<EdgeId, Credit>,
) -> Share {
    let material = Arc::new(shape.clone());
    let (inlets, outlets) = bind_wires(shape.facts, |wire| address_of(wire.to.actor()), credits);
    Share {
        revision: material.revision,
        declaration: material.declaration.clone(),
        cell: material.cell,
        material,
        inlets,
        outlets,
        prototype: shape.prototype,
    }
}

fn bind_wires(
    facts: ShareFacts,
    mut address_of: impl FnMut(&super::share::OutletShape) -> Option<Address>,
    credits: &BTreeMap<EdgeId, Credit>,
) -> (
    BTreeMap<EdgeId, InletWire>,
    BTreeMap<circular_plan::PortId, Vec<OutWire>>,
) {
    let inlets = facts
        .inlets
        .into_iter()
        .map(|(edge, inlet)| (edge, InletWire::bind(inlet, &facts.declaration)))
        .collect();
    let outlets = facts
        .outlets
        .into_iter()
        .map(|(port, wires)| {
            let wires = wires
                .into_iter()
                .map(|wire| {
                    let address = address_of(&wire).unwrap_or_else(absent_target);
                    OutWire {
                        credit: credits.get(&wire.edge).cloned(),
                        edge: wire.edge,
                        to: wire.to,
                        address,
                    }
                })
                .collect();
            (port, wires)
        })
        .collect();
    (inlets, outlets)
}

fn reread(
    journal: &crate::ProductDurableArrivalJournal,
    actor: ActorId,
) -> Result<(Issuer, Settlement), String> {
    let mut issuer = Issuer::new(actor.clone());
    let mut settled = BTreeMap::new();
    let mut unread = BTreeMap::new();
    let mut lives = super::record::LifeStarts::default();
    for row in journal.read_view().all_rows()? {
        let row = row?;
        let record = row.record();
        let own = super::record::owner(&record) == &actor;
        if own {
            issuer.retain(&record)?;
            lives.retain(&record);
        }
        if let Err(error) = super::outlet::settle(&mut settled, &record)
            && own
        {
            latest_unread(&mut unread, &actor, record.header().at(), &error);
        }
    }
    let settlement = match unread.remove(&actor) {
        Some((at, reason)) if lives.holds(&actor, &at) => Err(reason),
        _ => Ok(settled.remove(&actor).unwrap_or_default()),
    };
    Ok((issuer, settlement))
}

fn mailbox_capacity(shape: &AssemblyShare) -> usize {
    shape
        .inlets
        .values()
        .map(|inlet| inlet.policy.effective_capacity())
        .sum::<usize>()
        .max(1)
}

/// Model witness assembly uses the same column and cache admission as boot.
#[cfg(test)]
pub(super) async fn snapshot_test_column(
    stream: StreamId,
    actor: &NamedActorId,
    history: &[Standing],
    rows: &[crate::recorded::RecordedArrival],
    records: &[circular_store::Record<circular_store::ProductStore>],
    path: std::path::PathBuf,
    share: &Share,
) -> (super::turn::Behavior, Column) {
    let execution = Arc::new(crate::execution_profile::ProductExecutionProfile::default());
    let last = history.last().unwrap().revision;
    let through = super::edit::Through {
        last,
        revisions: history
            .iter()
            .map(|standing| {
                let (graph, table, _) = standing.declarations.parts();
                (
                    standing.revision,
                    Ok(FlatRevision {
                        graph: graph.clone(),
                        declarations: (**table).clone(),
                    }),
                )
            })
            .collect(),
    };
    let addresses: BTreeMap<NamedActorId, Address> = share
        .outlets
        .values()
        .flatten()
        .map(|wire| (wire.to.actor().clone(), wire.address.clone()))
        .collect();
    let outcomes = crate::effect_outcome_record::read_effect_outcomes(records)
        .unwrap()
        .into_iter()
        .filter(|outcome| &outcome.actor == actor)
        .map(|outcome| {
            let circular_store::Record::Boundary(row) = &outcome.record else {
                panic!("an effect outcome is an arrival");
            };
            let circular_store::BoundaryFact::Arrival {
                arrival_index,
                observed_at,
                ..
            } = row.fact()
            else {
                panic!("an effect outcome has its own ordinal");
            };
            super::column::Outcome {
                index: *arrival_index,
                at: row.header().at().clone(),
                observed_at: *observed_at,
                outcome: circular_runtime::EffectOutcome::new(outcome.effect, outcome.result)
                    .with_failure_progress(outcome.failure_progress),
            }
        })
        .collect();
    let snapshot = super::snapshot::read(path.clone(), actor, &execution.diagnostics()).await;
    let rows = ColumnRows::read(stream, actor, rows, outcomes).unwrap();
    let mut required = BTreeSet::from([last]);
    let plan = LifePlan::scan(
        &through,
        actor,
        &through.actor_declarations(actor),
        &rows,
        None,
        &mut required,
    );
    let mut selection = Selection {
        plans: BTreeMap::from([(actor.clone(), plan)]),
        required: BTreeMap::from([(actor.clone(), required)]),
        checkpoints: BTreeMap::from([(actor.clone(), (path, snapshot))]),
        columns: BTreeMap::new(),
        tail_seeded: BTreeSet::new(),
        cell_epoch_floors: BTreeMap::new(),
        channel_floors: BTreeMap::new(),
    };
    let mut through = through
        .into_shapes(&mut selection, RecoveryInterrupt(|| false))
        .unwrap();
    let plan = selection.plans.remove(actor).unwrap();
    let required = &selection.required[actor];
    let (_, snapshot) = selection.checkpoints.remove(actor).unwrap();
    let mut own = ActorHistory::default();
    for standing in history {
        let r = standing.revision;
        if let Some(shape) = through.revisions[&r].as_ref().unwrap().get(actor) {
            let cache = snapshot.as_ref().is_some_and(|s| s.revision == r);
            if required.contains(&r) || cache {
                own.attach(
                    actor,
                    shape,
                    standing.declarations.parts().1,
                    required.contains(&r),
                    cache,
                    &execution,
                );
            }
        }
    }
    through
        .prepare_materials(
            actor,
            &plan,
            &mut own,
            &execution,
            RecoveryInterrupt(|| false),
        )
        .unwrap();
    let lives = Lives {
        stream,
        history: &own,
        execution: &execution,
    };
    let targets: BTreeMap<_, _> = addresses
        .iter()
        .map(|(to, addr): (&NamedActorId, &Address)| {
            (
                to.clone(),
                build_target_binding(addr.clone(), RevisionEpochId::EMPTY, None, true),
            )
        })
        .collect();
    let latest_shape = &own.exact[&last];
    let latest = lives.behavior(actor, latest_shape).unwrap();
    let mut settled = BTreeMap::new();
    for record in records {
        super::outlet::settle(&mut settled, record).unwrap();
    }
    let (behavior, mut column, _, _) = lives
        .column(
            actor,
            latest,
            latest_shape,
            rows,
            plan,
            snapshot,
            false,
            cell_facts(records, &super::record::LifeStarts::of(records))
                .remove(actor)
                .unwrap_or_default(),
            &[],
            &targets,
            &BTreeMap::new(),
        )
        .unwrap();
    column.settled = settled.remove(&actor.as_actor_id()).unwrap_or_default();
    (behavior, column)
}

#[cfg(test)]
mod harness_tests {
    use super::*;
    use circular_core::{ManualTimeSource, NonZeroTicks, Tick, TicksPerSecond};
    use circular_plan::{Name, ScopeId};

    fn read_test_restoration(
        stream: circular_store::StreamId,
        root: &std::path::Path,
        journal: &crate::ProductDurableArrivalJournal,
        standings: &[(
            RevisionEpochId,
            (crate::ResolvedRevisionPorts, crate::RevisionDeclarations),
            crate::authoring_assembly::projection::AuthoredProjection,
        )],
    ) -> Restoration {
        use crate::recorded::{RecordedArrival, RecordedPayload};
        use circular_runtime::{ArrivalOrigin, ExternalOrigin};
        use circular_store::{BoundaryFact, BoundaryKey, ClassKey, Record};

        let last = standings.last().unwrap().0;
        let through = super::super::edit::Through {
            last,
            revisions: standings
                .iter()
                .map(|(rev, (_, decls), _)| {
                    let (graph, table, _) = decls.parts();
                    (
                        *rev,
                        Ok(FlatRevision {
                            graph: graph.clone(),
                            declarations: (**table).clone(),
                        }),
                    )
                })
                .collect(),
        };
        let records: Vec<Record<circular_store::ProductStore>> = journal
            .read_prefix()
            .records()
            .iter()
            .map(|r| r.as_ref().clone())
            .collect();
        let lives = super::super::record::LifeStarts::of(records.iter());
        let mut by_actor: BTreeMap<ActorId, Vec<&Record<circular_store::ProductStore>>> =
            BTreeMap::new();
        let mut emissions = Vec::new();
        for record in &records {
            match record.header().key() {
                ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) => {
                    by_actor.entry(actor.clone()).or_default().push(record);
                }
                ClassKey::Boundary(BoundaryKey::EmissionBody { .. }) => {
                    emissions.push(record.header().at());
                }
                _ => {}
            }
        }
        let mut recorded_cols: crate::recorded::RecordedColumns = BTreeMap::new();
        for (actor_id, actor_records) in by_actor {
            let ActorId::Scoped {
                scope,
                local: circular_plan::LocalKey::Named(name),
            } = &actor_id
            else {
                continue;
            };
            let actor = NamedActorId::new(scope.clone(), name.clone());
            let life = lives.get(&actor_id);
            for record in actor_records {
                let Record::Boundary(boundary) = record else {
                    continue;
                };
                if let BoundaryFact::Arrival {
                    inlet,
                    origin,
                    arrival_index,
                    causal_parents,
                    observed_at,
                    route_edge,
                    body,
                    result,
                } = boundary.fact()
                {
                    if life.is_some_and(|l| *arrival_index < l.index()) {
                        continue;
                    }
                    let runtime_origin = match origin.as_ref() {
                        circular_store::ArrivalOrigin::EdgeDelivery { edge, sender } => {
                            ArrivalOrigin::EdgeDelivery {
                                edge: edge.clone(),
                                stamp: sender.clone(),
                            }
                        }
                        circular_store::ArrivalOrigin::ExternalInject { origin } => {
                            ArrivalOrigin::ExternalInject {
                                origin: ExternalOrigin::try_new(origin.body().to_vec()).unwrap(),
                            }
                        }
                        circular_store::ArrivalOrigin::TimerFire { timer } => {
                            ArrivalOrigin::TimerFire {
                                timer: timer.clone(),
                            }
                        }
                        circular_store::ArrivalOrigin::EffectOutcome { .. }
                        | circular_store::ArrivalOrigin::Capability { .. } => continue,
                    };
                    let parents = causal_parents
                        .iter()
                        .map(|p| p.stamp().clone())
                        .collect::<Vec<_>>()
                        .into_boxed_slice();
                    let payload = RecordedPayload::from_journal(body.payload().unwrap()).unwrap();
                    let inlet = inlet
                        .clone()
                        .or_else(|| match route_edge {
                            Some(EdgeId::Declared { to, .. }) => Some(to.port().clone()),
                            Some(EdgeId::ConfigReference { .. }) => {
                                PortId::try_derived("_config".to_owned()).ok()
                            }
                            Some(EdgeId::Outcome { .. }) => {
                                PortId::try_derived("_lifecycle".to_owned()).ok()
                            }
                            None => None,
                        })
                        .unwrap();
                    recorded_cols.entry(actor.clone()).or_default().push(
                        RecordedArrival::new(
                            actor.clone(),
                            boundary.header().at().clone(),
                            *arrival_index,
                            runtime_origin,
                            inlet,
                            payload,
                            *observed_at,
                        )
                        .with_causal_parents(parents)
                        .with_route_edge(route_edge.clone())
                        .with_result(result.clone()),
                    );
                }
            }
        }
        let execution = Arc::new(crate::execution_profile::ProductExecutionProfile::default());
        let mut selection = through
            .select(
                stream,
                root,
                recorded_cols,
                BTreeMap::new(),
                &BTreeMap::new(),
                &BTreeMap::new(),
                &execution,
                RecoveryInterrupt(|| false),
            )
            .unwrap();
        let mut through = through
            .into_shapes(&mut selection, RecoveryInterrupt(|| false))
            .unwrap();
        let mut actors: BTreeMap<NamedActorId, ActorHistory> = BTreeMap::new();
        let mut reads = None;
        for (at, (ports, decls), plan) in standings {
            let shapes = through.revisions[at].as_ref().unwrap();
            for (actor, shape) in shapes {
                let required = selection
                    .required
                    .get(actor)
                    .is_some_and(|own| own.contains(at));
                if required {
                    actors.entry(actor.clone()).or_default().attach(
                        actor,
                        shape,
                        decls.parts().1,
                        true,
                        false,
                        &execution,
                    );
                }
            }
            if *at == through.last {
                reads = Some(ReadShare::from_plan(plan, ports, decls));
            }
        }
        let revisions = through.revisions.keys().copied().collect();
        for (actor, history) in &mut actors {
            if let Some(plan) = selection.plans.get(actor) {
                through
                    .prepare_materials(
                        actor,
                        plan,
                        history,
                        &execution,
                        RecoveryInterrupt(|| false),
                    )
                    .unwrap();
            }
        }
        Restoration {
            history: AssemblyHistory {
                latest: through.last,
                actors,
                revisions,
                selection,
            },
            reads: reads.unwrap(),
            rows: RestorationRows {
                admitted: BTreeMap::new(),
                cell_facts: cell_facts(&records, &lives),
                refused: BTreeMap::new(),
                emitted: lives.emitted(emissions.into_iter()),
                recorded_lives: RecordedChannels::from_lives(&lives),
            },
        }
    }

    #[test]
    fn config_reference_consumer_resurrection_preserves_installed_sequence_across_restart_replay() {
        use ProducerCut::*;
        check_config_reference_resurrection(&[
            (true, AfterRebind),
            (false, AfterRebind),
            (true, AfterEdit),
        ]);
    }

    #[test]
    fn same_tick_recovery_resends_config_only_to_the_second_resurrected_consumer() {
        check_config_reference_resurrection(&[(true, ProducerCut::AfterFirstResurrection)]);
    }

    #[derive(Clone, Copy, PartialEq)]
    enum ProducerCut {
        AfterRebind,
        AfterEdit,
        AfterFirstResurrection,
    }

    fn check_config_reference_resurrection(cases: &[(bool, ProducerCut)]) {
        use std::ops::{Bound, RangeBounds};

        use crate::authoring_assembly::projection::{
            AuthoredProjection, AuthoredProjectionBuilder,
        };
        use circular_core::{
            FieldPath, ManualTimeSource, NonZeroTicks, Sequence, Tick, Ticks, TicksPerSecond, Value,
        };
        use circular_plan::{
            ActorDomain, ActorFlags, Config, ConfigValue, Delivery, EdgeAttrs, Endpoint, Name,
            NonContainerActorDecl, PortId, PositiveCapacity, ScopeId, WirePolicy,
        };
        use circular_runtime::ExternalOrigin;
        use circular_store::{
            BoundaryFact, BoundaryKey, ClassKey, Record, StreamId, StructureRecord,
        };

        for &(cfg_changed_at_r2, producer_cut) in cases {
            let label_cfg = |label: &str| {
                Config::try_new(vec![(
                    Name::from_normalized("label"),
                    ConfigValue::from_wire_value(&Value::string(label)).unwrap(),
                )])
                .unwrap()
            };
            let build_plan = |mute_sink: bool, consumer_mute: bool, cfg_initial: i64| {
                let mut builder = AuthoredProjectionBuilder::new();
                let cfg_src = builder
                    .add_actor(
                        Name::from_normalized("cfg_src"),
                        NonContainerActorDecl::try_new(
                            ActorDomain::new(
                                ActorType::Text,
                                Config::try_new(vec![
                                    (
                                        Name::from_normalized("text"),
                                        ConfigValue::from_wire_value(&Value::string(format!(
                                            "v{cfg_initial}"
                                        )))
                                        .unwrap(),
                                    ),
                                    (
                                        Name::from_normalized("emit_on_start"),
                                        ConfigValue::from_wire_value(&Value::Bool(true)).unwrap(),
                                    ),
                                ])
                                .unwrap(),
                            ),
                            ActorFlags::default(),
                        )
                        .unwrap(),
                    )
                    .unwrap();
                let source = builder
                    .add_actor(
                        Name::from_normalized("source"),
                        NonContainerActorDecl::try_new(
                            ActorDomain::new(ActorType::Input, label_cfg("source")),
                            ActorFlags::default(),
                        )
                        .unwrap(),
                    )
                    .unwrap();
                let mut consumer_flags = ActorFlags::default();
                if consumer_mute {
                    consumer_flags = ActorFlags::new(false, true, false);
                }
                let consumer_decl = NonContainerActorDecl::try_new(
                    ActorDomain::new(
                        ActorType::Text,
                        Config::try_new(vec![(
                            Name::from_normalized("text"),
                            ConfigValue::from_wire_value(&Value::string("v2")).unwrap(),
                        )])
                        .unwrap(),
                    ),
                    consumer_flags,
                )
                .unwrap()
                .with_config_refs(vec![
                    circular_protocol::declaration_payload::ConfigReference {
                        slot: FieldPath::root().key("text"),
                        from: (cfg_src.clone(), "text".to_owned()),
                    },
                ]);
                let first_consumer =
                    (producer_cut == ProducerCut::AfterFirstResurrection).then(|| {
                        builder
                            .add_actor(
                                Name::from_normalized("first_consumer"),
                                consumer_decl.clone(),
                            )
                            .unwrap()
                    });
                let consumer = builder
                    .add_actor(Name::from_normalized("consumer"), consumer_decl)
                    .unwrap();
                let sink = builder
                    .add_actor(
                        Name::from_normalized("sink"),
                        NonContainerActorDecl::try_new(
                            ActorDomain::new(ActorType::Tap, Config::default()),
                            ActorFlags::new(false, mute_sink, false),
                        )
                        .unwrap(),
                    )
                    .unwrap();
                let ports = crate::actor_registry::resolve_declared_ports_for_plan_actor(
                    &source,
                    ActorType::Input,
                    &label_cfg("source"),
                    circular_protocol::boundary_port::BoundaryActorGeneration::initial(),
                )
                .unwrap();
                let s_port = ports.outlets()[0].id().clone();
                let event_port = PortId::try_new("event").unwrap();
                let text_port = PortId::try_new("text").unwrap();
                let policy = EdgeAttrs::new(
                    Ticks::ZERO,
                    WirePolicy::new(Delivery::Lossless, Some(PositiveCapacity::new(8).unwrap())),
                );
                builder
                    .add_edge(
                        Endpoint::new(source.clone(), s_port),
                        Endpoint::new(consumer.clone(), PortId::try_new("bang").unwrap()),
                        0,
                        policy.clone(),
                    )
                    .unwrap();
                builder
                    .add_edge(
                        Endpoint::new(consumer.clone(), text_port),
                        Endpoint::new(sink.clone(), event_port),
                        1,
                        policy,
                    )
                    .unwrap();
                (
                    builder.finish().unwrap(),
                    cfg_src,
                    source,
                    consumer,
                    first_consumer,
                    sink,
                )
            };

            let (plan_r1, cfg_src, source, consumer, first_consumer, sink) =
                build_plan(false, true, 2);
            let (plan_r2, _, _, _, _, _) =
                build_plan(false, false, if cfg_changed_at_r2 { 3 } else { 2 });
            let r = RevisionEpochId::new;
            let resolve_full = |plan: &AuthoredProjection| {
                let g = crate::run_graph::flatten(plan);
                let p = crate::ResolvedRevisionPorts::resolve(
                    plan,
                    g.as_ref(),
                    crate::actor_registry::RegistryProfile::Published,
                )
                .unwrap();
                let d = crate::RevisionDeclarations::admit(plan, &p, g).unwrap();
                (p, d)
            };
            let full_r1 = resolve_full(&plan_r1);
            let full_r2 = resolve_full(&plan_r2);

            let stream = StreamId::new(1);
            let directory = std::env::temp_dir().join(format!(
                "cfg-ref-resurrect-{}-{}-{}",
                first_consumer.is_some(),
                u8::from(cfg_changed_at_r2),
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&directory);
            std::fs::create_dir_all(&directory).unwrap();
            let journal = crate::ProductDurableArrivalJournal::open(
                directory.join("journal.sqlite3"),
                stream,
                vec![Record::Structure(StructureRecord::manifest(
                    Stamp::from_event_producer(
                        Tick::new(1),
                        cfg_src.clone(),
                        Sequence::FIRST,
                        r(1),
                    ),
                    circular_store::manifest_test_support::manifest(
                        stream,
                        circular_store::manifest_test_support::creation(),
                    ),
                ))],
            )
            .unwrap();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .unwrap();
            let clock = Arc::new(ManualTimeSource::new(
                Tick::new(1000),
                NonZeroTicks::new(1).unwrap(),
                TicksPerSecond::new(1000).unwrap(),
            ));
            let make_system =
                |handle: &tokio::runtime::Handle, journal: &crate::ProductDurableArrivalJournal| {
                    let time =
                        Arc::new(TimeActor::spawn(handle, clock.clone(), &Default::default()));
                    let approvals = crate::RuntimeApprovalQueue::open(journal.clone())
                        .unwrap()
                        .start(handle)
                        .unwrap();
                    let (commands, inbox) = mpsc::unbounded_channel();
                    (
                        System {
                            edit: crate::kernel::capability::Root::new(
                                crate::kernel::Address::channel().0,
                                ScopeId::root(),
                            ),
                            restoration: None,
                            runtime: handle.clone(),
                            stream,
                            journal: journal.clone(),
                            ceiling_changes: journal.ceiling_changes(),
                            column: journal
                                .open_column(&ActorId::System(circular_plan::SystemActor::Pipeline))
                                .unwrap(),
                            time,
                            execution: Arc::new(
                                crate::execution_profile::ProductExecutionProfile::default(),
                            ),
                            approvals,
                            members: BTreeMap::new(),
                            retiring: Vec::new(),
                            resting: BTreeMap::new(),
                            state: SystemFold::default(),
                            published: Default::default(),
                            issuer: Issuer::new(ActorId::System(
                                circular_plan::SystemActor::Pipeline,
                            )),
                            preparation: Preparation::spawn(handle),
                            shapes: BTreeMap::new(),
                            credits: BTreeMap::new(),
                            commands: commands.clone(),
                            cells: BTreeMap::new(),
                            cell_epoch_floor: BTreeMap::new(),
                            prototypes: BTreeMap::new(),
                            refused: BTreeMap::new(),
                            applied: Applied::NotRestored,
                            stood: Arc::default(),
                            scopes: ReadShare::default().scopes,
                            mounts: Arc::default(),
                        },
                        commands,
                        inbox,
                    )
                };

            let config_arrivals =
                |j: &crate::ProductDurableArrivalJournal, target: &NamedActorId| -> Vec<u64> {
                    j.read_prefix()
                        .records()
                        .iter()
                        .filter_map(|rec| {
                            let Record::Boundary(b) = rec.as_ref() else {
                                return None;
                            };
                            let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) =
                                b.header().key()
                            else {
                                return None;
                            };
                            if actor != &target.as_actor_id() {
                                return None;
                            }
                            let BoundaryFact::Arrival {
                                route_edge: Some(EdgeId::ConfigReference { installed, .. }),
                                ..
                            } = b.fact()
                            else {
                                return None;
                            };
                            Some(*installed)
                        })
                        .collect()
                };

            let config_arrivals_for_consumer =
                |journal: &crate::ProductDurableArrivalJournal| config_arrivals(journal, &consumer);
            let bumped_installed = runtime.block_on(async {
            let (mut sys1, commands1, mut inbox1) = make_system(runtime.handle(), &journal);
            for rev in [r(1), r(2)] {
                crate::kernel::edit::arrival(
                    &mut sys1.issuer,
                    &sys1.column,
                    &sys1.time,
                    rev,
                    circular_runtime::CapabilitySender::System(circular_plan::SystemActor::Edit),
                    circular_runtime::CapabilityQuestion::Revision(rev),
                    circular_runtime::CapabilityRight::Accepted,
                    None,
                    crate::kernel::edit::empty_question().unwrap(),
                )
                .await
                .unwrap();
                sys1.state.last_question = Some(rev);
            }
            sys1.stand(Standing {
                declarations: full_r1.1.clone(),
                revision: r(1),
            })
            .await;
            tokio::time::timeout(circular_testkit::FACT_LIVENESS, async {
                while config_arrivals_for_consumer(&journal).is_empty()
                    || first_consumer
                        .as_ref()
                        .is_some_and(|first| config_arrivals(&journal, first).is_empty())
                {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("consumer settled initial _config at R1");
            assert_eq!(config_arrivals_for_consumer(&journal), vec![0]);

            let addr_1 = sys1.members[&consumer].address.clone();
            assert!(
                addr_1
                    .send(Message::ApprovalUnavailable("consumer fault".to_owned()))
                    .is_ok()
            );
            let notice = loop {
                if let Some(Command::Ended(notice)) = inbox1.recv().await
                    && &notice.actor == &consumer
                {
                    break notice;
                }
            };

            let first_notice = if let Some(first) = &first_consumer {
                assert!(
                    sys1.members[first]
                        .address
                        .send(Message::ApprovalUnavailable("first consumer fault".to_owned()))
                        .is_ok()
                );
                loop {
                    if let Some(Command::Ended(notice)) = inbox1.recv().await
                        && &notice.actor == first
                    {
                        break Some(notice);
                    }
                }
            } else {
                None
            };
            let mut edited = BTreeSet::from([cfg_src.clone(), consumer.clone()]);
            edited.extend(first_consumer.iter().cloned());
            let shares_r2 = crate::kernel::share::shapes_for(
                &full_r2.1,
                r(2),
                &TargetSet {
                    actors: edited,
                    swept: BTreeSet::new(),
                },
            );
            sys1.reconcile(r(2), shares_r2).await;

            if cfg_changed_at_r2 {
                tokio::time::timeout(circular_testkit::FACT_LIVENESS, async {
                    loop {
                        let decl_count = journal
                            .read_prefix()
                            .records()
                            .iter()
                            .filter(|rec| {
                                matches!(rec.as_ref(), Record::Boundary(b)
                                    if matches!(b.header().key(), ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) if actor == &cfg_src.as_actor_id())
                                        && matches!(b.fact(), BoundaryFact::Arrival { arrival_index, .. } if *arrival_index == ArrivalIndex::new(1)))
                            })
                            .count();
                        if decl_count >= 1 {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("cfg_src recorded Become(R2) #1");
            }

            if let (Some(first), Some(notice)) = (&first_consumer, first_notice) {
                sys1.ended(*notice, r(2)).await.unwrap();
                tokio::time::timeout(circular_testkit::FACT_LIVENESS, async {
                    while config_arrivals(&journal, first).len() < 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("first consumer settled the resend before the second restarted");
            }
            sys1.ended(*notice, r(2)).await.unwrap();
            tokio::time::timeout(circular_testkit::FACT_LIVENESS, async {
                while config_arrivals_for_consumer(&journal).len() < 2 {
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("resurrected consumer settled bumped _config at R2");

            let installs = config_arrivals_for_consumer(&journal);
            assert_eq!(installs.len(), 2);
            assert!(
                installs[1] > installs[0],
                "second _config must carry bumped installed sequence: {installs:?}"
            );

            let (stop_tx, stop_rx) = oneshot::channel();
            let running1 = tokio::spawn(sys1.live(inbox1));
            commands1
                .send(Command::Shutdown {
                    body: circular_store::ProductShutdownBody {
                        reason: circular_store::RestartReason::Normal,
                    },
                    reply: stop_tx,
                })
                .unwrap();
            stop_rx.await.unwrap().unwrap();
            running1.await.unwrap().unwrap();
            installs[1]
        });

            let all_records_after_run1: Vec<Record<circular_store::ProductStore>> = journal
                .read_prefix()
                .records()
                .iter()
                .map(|r| r.as_ref().clone())
                .collect();
            drop(journal);
            let journal = crate::ProductDurableArrivalJournal::open_unseeded(
                &directory.join("journal.sqlite3"),
                stream,
            )
            .unwrap();

            runtime.block_on(async {
            let standings = vec![
                (r(1), full_r1.clone(), plan_r1.clone()),
                (r(2), full_r2.clone(), plan_r2.clone()),
            ];
            let restoration = read_test_restoration(stream, &directory, &journal, &standings);
            let (mut sys2, commands2, inbox2) = make_system(runtime.handle(), &journal);
            for rec in journal.read_prefix().records().iter() {
                if super::super::record::owner(rec.as_ref())
                    == &ActorId::System(circular_plan::SystemActor::Pipeline)
                {
                    sys2.issuer.retain(rec.as_ref()).unwrap();
                }
            }
            let stood = sys2.restore(restoration).await.unwrap();
            assert!(stood.failures.is_empty());
            let src_addr = sys2.members[&source].address.clone();
            let running2 = tokio::spawn(sys2.live(inbox2));

            let source_in_port = crate::actor_registry::resolve_declared_ports_for_plan_actor(
                &source,
                ActorType::Input,
                &label_cfg("source"),
                circular_protocol::boundary_port::BoundaryActorGeneration::initial(),
            )
            .unwrap()
            .outlets()[0]
                .id()
                .clone();
            let (tx, rx) = oneshot::channel();
            let payload = circular_actors::ProductPayload::new(
                circular_actors::GroundShape::try_new(circular_actors::Shape::Base(
                    circular_actors::BaseShape::Float,
                ))
                .unwrap(),
                Value::Float(10.0.into()),
            );
            assert!(
                src_addr
                    .send(Message::Inject(Injection {
                        inlet: source_in_port,
                        payload,
                        origin: ExternalOrigin::try_new(b"f1".to_vec()).unwrap(),
                        reply: tx,
                        wait: crate::kernel::actor::InjectionWait::Immediate,
                    }))
                    .is_ok()
            );
            rx.await.unwrap().unwrap();

            tokio::time::timeout(circular_testkit::FACT_LIVENESS, async {
                loop {
                    let sink_got = journal.read_prefix().records().iter().any(|rec| {
                        matches!(rec.as_ref(), Record::Boundary(b)
                            if matches!(b.header().key(), ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) if actor == &sink.as_actor_id())
                                && matches!(b.fact(), BoundaryFact::Arrival { route_edge: Some(EdgeId::Declared { .. }), .. }))
                    });
                    if sink_got {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("consumer processed float event into sink after restore");

            assert_eq!(
                config_arrivals_for_consumer(&journal),
                vec![0, bumped_installed],
                "settled bumped _config must not be duplicated on restart"
            );

            let (stop_tx, stop_rx) = oneshot::channel();
            commands2
                .send(Command::Shutdown {
                    body: circular_store::ProductShutdownBody {
                        reason: circular_store::RestartReason::Normal,
                    },
                    reply: stop_tx,
                })
                .unwrap();
            stop_rx.await.unwrap().unwrap();
            running2.await.unwrap().unwrap();
        });

            let directory_unsettled = std::env::temp_dir().join(format!(
                "cfg-ref-unsettled-{}-{}-{}",
                first_consumer.is_some(),
                u8::from(cfg_changed_at_r2),
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&directory_unsettled);
            std::fs::create_dir_all(&directory_unsettled).unwrap();
            let all_records = all_records_after_run1;
            let starts = super::super::record::LifeStarts::of(all_records.iter());
            let activation = starts.get(&consumer.as_actor_id()).unwrap();
            let consumer_second_act = activation.index();
            let consumer_second_hlc = activation.at().hlc();
            let mut becomes = BTreeMap::new();
            for rec in &all_records {
                let Record::Boundary(b) = rec else { continue };
                let at = b.header().at();
                if at.producer() != &cfg_src.as_actor_id() || at.revision() != r(2) {
                    continue;
                }
                if let BoundaryFact::Arrival {
                    arrival_index,
                    inlet: Some(inlet),
                    body,
                    ..
                } = b.fact()
                    && crate::kernel::actor::is_lifecycle(inlet)
                    && let Some(payload) = body.payload()
                    && let Ok(value) = crate::recorded::RecordedPayload::journal_value(payload)
                    && matches!(
                        crate::kernel::turn::lifecycle(inlet, &value),
                        Ok(Some(crate::kernel::actor::Life::Become(_)))
                    )
                {
                    becomes.insert(*arrival_index, at.hlc());
                }
            }
            let mut becomes = becomes.into_values();
            let producer_end = match producer_cut {
                ProducerCut::AfterRebind => Bound::Unbounded,
                ProducerCut::AfterEdit => {
                    let edit = becomes.next().unwrap();
                    assert_eq!(edit.l(), consumer_second_hlc.l());
                    Bound::Included(edit)
                }
                ProducerCut::AfterFirstResurrection => {
                    let first = starts
                        .get(&first_consumer.as_ref().unwrap().as_actor_id())
                        .unwrap();
                    assert_eq!(first.revision(), r(2));
                    assert_eq!(activation.revision(), r(2));
                    assert_eq!(first.at().physical_time(), activation.at().physical_time());
                    let [edit, first_rebind, second_rebind] = becomes.collect::<Vec<_>>()[..]
                    else {
                        panic!("expected the edit and both consumer rebinds on the producer");
                    };
                    for at in [edit, first_rebind, second_rebind] {
                        assert_eq!(at.l(), consumer_second_hlc.l());
                    }
                    Bound::Excluded(second_rebind)
                }
            };
            let producer_range = (Bound::Unbounded, producer_end);
            let cut_records: Vec<Record<circular_store::ProductStore>> = all_records
                .into_iter()
                .filter(|rec| {
                    if rec.header().at().producer() == &cfg_src.as_actor_id()
                        && !producer_range.contains(&rec.header().at().hlc())
                    {
                        return false;
                    }
                    if rec.header().at().producer() == &consumer.as_actor_id()
                        && rec.header().at().hlc() > consumer_second_hlc
                    {
                        return false;
                    }
                    if let Record::Boundary(b) = rec
                        && let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) =
                            b.header().key()
                        && actor == &consumer.as_actor_id()
                        && let BoundaryFact::Arrival { arrival_index, .. } = b.fact()
                        && *arrival_index > consumer_second_act
                    {
                        return false;
                    }
                    true
                })
                .collect();
            drop(
                crate::ProductDurableArrivalJournal::open(
                    directory_unsettled.join("journal.sqlite3"),
                    stream,
                    cut_records,
                )
                .unwrap(),
            );
            let journal_unsettled = crate::ProductDurableArrivalJournal::open_unseeded(
                &directory_unsettled.join("journal.sqlite3"),
                stream,
            )
            .unwrap();

            let settled_first = first_consumer.as_ref().map(|first| {
                let installs = config_arrivals(&journal_unsettled, first);
                assert_eq!(installs.len(), 2);
                assert_eq!(installs[0], 0);
                assert!(installs[1] > 0 && installs[1] < bumped_installed);
                installs
            });
            assert_eq!(config_arrivals_for_consumer(&journal_unsettled), vec![0]);
            runtime.block_on(async {
                let standings = vec![(r(1), full_r1, plan_r1), (r(2), full_r2, plan_r2)];
                let restoration = read_test_restoration(
                    stream,
                    &directory_unsettled,
                    &journal_unsettled,
                    &standings,
                );
                let (mut sys3, commands3, inbox3) =
                    make_system(runtime.handle(), &journal_unsettled);
                for rec in journal_unsettled.read_prefix().records().iter() {
                    if super::super::record::owner(rec.as_ref())
                        == &ActorId::System(circular_plan::SystemActor::Pipeline)
                    {
                        sys3.issuer.retain(rec.as_ref()).unwrap();
                    }
                }
                let stood = sys3.restore(restoration).await.unwrap();
                assert!(stood.failures.is_empty());
                let src_addr = sys3.members[&source].address.clone();
                let running3 = tokio::spawn(sys3.live(inbox3));

                tokio::time::timeout(circular_testkit::FACT_LIVENESS, async {
                    while config_arrivals_for_consumer(&journal_unsettled).len() < 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect(
                    "restored cfg_src must resend bumped _config so resurrected consumer resolves",
                );
                assert_eq!(
                    config_arrivals_for_consumer(&journal_unsettled),
                    vec![0, bumped_installed]
                );

                let source_in_port = crate::actor_registry::resolve_declared_ports_for_plan_actor(
                    &source,
                    ActorType::Input,
                    &label_cfg("source"),
                    circular_protocol::boundary_port::BoundaryActorGeneration::initial(),
                )
                .unwrap()
                .outlets()[0]
                    .id()
                    .clone();
                let (tx, rx) = oneshot::channel();
                let payload = circular_actors::ProductPayload::new(
                    circular_actors::GroundShape::try_new(circular_actors::Shape::Base(
                        circular_actors::BaseShape::Float,
                    ))
                    .unwrap(),
                    Value::Float(20.0.into()),
                );
                assert!(
                    src_addr
                        .send(Message::Inject(Injection {
                            inlet: source_in_port,
                            payload,
                            origin: ExternalOrigin::try_new(b"f2".to_vec()).unwrap(),
                            reply: tx,
                            wait: crate::kernel::actor::InjectionWait::Immediate,
                        }))
                        .is_ok()
                );
                rx.await.unwrap().unwrap();

                let (stop_tx, stop_rx) = oneshot::channel();
                commands3
                    .send(Command::Shutdown {
                        body: circular_store::ProductShutdownBody {
                            reason: circular_store::RestartReason::Normal,
                        },
                        reply: stop_tx,
                    })
                    .unwrap();
                stop_rx.await.unwrap().unwrap();
                running3.await.unwrap().unwrap();
            });

            if let (Some(first), Some(settled)) = (&first_consumer, settled_first) {
                assert_eq!(config_arrivals(&journal_unsettled, first), settled);
                assert_eq!(
                    config_arrivals_for_consumer(&journal_unsettled),
                    vec![0, bumped_installed]
                );
            }
            drop(runtime);
            drop(journal_unsettled);
            drop(journal);
            let _ = std::fs::remove_dir_all(directory_unsettled);
            let _ = std::fs::remove_dir_all(directory);
        }
    }
}
