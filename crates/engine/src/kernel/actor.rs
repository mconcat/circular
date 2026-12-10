
mod end_reason;
pub(crate) use end_reason::EndReason;

use super::inlet::{Inlets, Received, Recorded};
use super::outlet::{Outlets, Undelivered};
use super::record::Issuer;
use super::share::Share;
use super::turn::{Behavior, Hooked, InputOrigin, preprocess};
use super::{Control, Delivery, Message, ProductEvent};
use crate::actor_time::{TimeActor, TimeActorError};
use crate::arrival_commit::EventArrivalCommit;
use crate::inlet_preprocess::Element;
use crate::product_arrival_journal::ArrivalAnswer;
use circular_actors::ProductPayload;
use circular_core::{RecordedInstant, RevisionEpochId, Stamp, Tick};
use circular_plan::{ActorId, EdgeId, NamedActorId, PortId};
use circular_protocol::actor_events::{ActorHealthReason, ActorHealthReasonCode, ActorHealthState};
use circular_runtime::{
    ActorEffect, ActorLifecycle, ArrivalOrigin, DeadLetterOrigin, DeadLetterReason,
    DeadLetterRecord, EnvelopeResult, ExternalOrigin,
};
use circular_store::StreamId;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{Notify, mpsc, oneshot};

#[derive(Default)]
pub(crate) struct Door {
    closed: AtomicU8,
    opened: Notify,
    /// The end notice owns this same door even if Tokio drops the member.
    activation: Mutex<Activation>,
}

#[derive(Default)]
enum Activation {
    #[default]
    Absent,
    Writing(oneshot::Receiver<ArrivalAnswer>),
    Recorded(Stamp<ActorId>),
}

enum FlightAnswer {
    Ordinary(oneshot::Receiver<ArrivalAnswer>),
    Activate(Arc<Door>),
}

impl std::future::Future for FlightAnswer {
    type Output = Result<ArrivalAnswer, oneshot::error::RecvError>;

    fn poll(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        match self.get_mut() {
            Self::Ordinary(answer) => std::pin::Pin::new(answer).poll(cx),
            Self::Activate(door) => {
                let mut activation = door.activation.lock().expect("activation receipt");
                let Activation::Writing(answer) = &mut *activation else {
                    unreachable!("the actor owns its in-flight Activate")
                };
                let result = std::task::ready!(std::pin::Pin::new(answer).poll(cx));
                *activation = match &result {
                    Ok(Ok(receipt)) if receipt.needs_mailbox() => {
                        Activation::Recorded(receipt.at().clone())
                    }
                    _ => Activation::Absent,
                };
                std::task::Poll::Ready(result)
            }
        }
    }
}

/// The reason this incarnation no longer accepts external input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Closure {
    Pause = 1,
    Stop = 2,
    Retire = 3,
}

impl Closure {
    pub(crate) fn rejection(self) -> circular_protocol::rejection_code::RejectionReason {
        use circular_protocol::rejection_code::RejectionReason;
        match self {
            Self::Pause => RejectionReason::InputNotAccepted,
            Self::Stop => RejectionReason::InputStopping,
            Self::Retire => RejectionReason::InputRetired,
        }
    }
}

impl Door {
    pub(crate) fn restore_activation(&self, stamp: Stamp<ActorId>) {
        *self.activation.lock().expect("activation receipt") = Activation::Recorded(stamp);
    }

    pub(super) async fn ended_activation(&self) -> Option<Stamp<ActorId>> {
        let activation = std::mem::take(&mut *self.activation.lock().expect("activation receipt"));
        match activation {
            Activation::Absent => None,
            Activation::Recorded(at) => Some(at),
            Activation::Writing(answer) => {
                let receipt = answer.await.ok()?.ok()?;
                receipt.needs_mailbox().then(|| receipt.at().clone())
            }
        }
    }

    pub(crate) fn reason(&self) -> Option<Closure> {
        match self.closed.load(Ordering::SeqCst) {
            0 => None,
            1 => Some(Closure::Pause),
            2 => Some(Closure::Stop),
            3 => Some(Closure::Retire),
            _ => unreachable!("only Closure values are stored in a door"),
        }
    }

    pub(crate) fn closed(&self) -> bool {
        self.reason().is_some()
    }

    fn ending(&self) -> Option<Exit> {
        match self.reason() {
            Some(Closure::Stop) => Some(Exit::Stop),
            Some(Closure::Retire) => Some(Exit::Retire),
            Some(Closure::Pause) | None => None,
        }
    }

    /// The first terminal intent belongs to this incarnation; Resume cannot undo it.
    pub(crate) fn close(&self, reason: Closure) {
        let _ = self
            .closed
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                (current < Closure::Stop as u8).then_some(reason as u8)
            });
    }

    /// A recorded Pause/Resume changes only a nonterminal door.
    pub(crate) fn pause(&self, paused: bool) {
        let _ = self
            .closed
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |current| {
                (current < Closure::Stop as u8).then_some(if paused {
                    Closure::Pause as u8
                } else {
                    0
                })
            });
        if !self.closed() {
            self.opened.notify_waiters();
        }
    }

    /// A failed send/receipt preserves terminal intent. A stale Pause on a
    /// disappeared mailbox cannot explain that transport failure.
    pub(crate) fn refusal(&self, fallback: InjectionFailure) -> Refusal {
        match self.reason() {
            Some(reason @ (Closure::Stop | Closure::Retire)) => Refusal::NotAccepting(reason),
            Some(Closure::Pause) | None => Refusal::Rejected(fallback),
        }
    }
}

#[derive(Debug)]
pub(crate) enum Refusal {
    /// The owner carries the reason its door is closed.
    NotAccepting(Closure),
    BackedUp,
    Rejected(InjectionFailure),
}

#[derive(Debug)]
pub(crate) enum InjectionFailure {
    Issue(super::record::IssueError),
    Recording(crate::arrival_commit::ArrivalCommitError),
    BoundaryGone,
    AnswerGone,
}

impl InjectionFailure {
    pub(crate) fn detail(&self) -> circular_actors::FailureDetail {
        match self {
            Self::Issue(error) => error.detail(),
            Self::Recording(error) => error.detail(),
            Self::BoundaryGone => {
                circular_actors::FailureDetail::new("injection.boundary_gone", None)
            }
            Self::AnswerGone => circular_actors::FailureDetail::new("injection.answer_gone", None),
        }
    }
}

impl std::fmt::Display for InjectionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Issue(error) => write!(f, "{error}"),
            Self::Recording(error) => write!(f, "the injection was not recorded: {error}"),
            Self::BoundaryGone => f.write_str("this boundary is no longer standing"),
            Self::AnswerGone => f.write_str("this boundary stopped before recording"),
        }
    }
}

pub(crate) struct Injection {
    pub(crate) inlet: PortId,
    pub(crate) payload: ProductPayload,
    pub(crate) origin: ExternalOrigin,
    pub(crate) reply: oneshot::Sender<Result<bool, Refusal>>,
    pub(crate) wait: InjectionWait,
}

pub(crate) enum InjectionWait {
    Immediate,
    RejectWhenBackedUp,
    Patient,
    /// Shared with the submitting interpreter. Revocation survives an immediate Resume.
    UntilCancelled(tokio::sync::watch::Receiver<()>),
    Listener {
        token: super::source::ListenerToken,
        reject_when_backed_up: bool,
    },
}

impl InjectionWait {
    fn rejects_backlog(&self) -> bool {
        matches!(
            self,
            Self::RejectWhenBackedUp
                | Self::Listener {
                    reject_when_backed_up: true,
                    ..
                }
        )
    }
}

pub(crate) struct Incarnation {
    pub(crate) behavior: Behavior,
    pub(crate) replace: bool,
    pub(crate) cells: Option<super::system::CellHand>,
}

fn lifecycle_inlet() -> PortId {
    PortId::try_derived(circular_actors::LIFECYCLE_PORT_NAME.to_owned())
        .expect("reserved lifecycle inlet is canonical")
}

pub(crate) fn is_lifecycle(inlet: &PortId) -> bool {
    inlet.as_str() == circular_actors::LIFECYCLE_PORT_NAME
}

pub(crate) struct Spawn {
    pub(crate) diagnostics: crate::diagnostics::Diagnostics,
    pub(crate) cache: Option<super::snapshot::Writer>,
    /// This incarnation's entrusted end write, retained by Lifetime through cancellation.
    pub(crate) end_claim: EndClaim,
    pub(crate) actor: NamedActorId,
    pub(crate) address: super::Address,
    pub(crate) stream: StreamId,
    pub(crate) behavior: Behavior,
    pub(crate) share: Share,
    pub(crate) issuer: Issuer,
    pub(crate) journal: crate::ColumnJournal,
    pub(crate) approvals: crate::runtime_approval::ApprovalReturns,
    pub(crate) time: Arc<TimeActor>,
    pub(crate) pause: Option<bool>,
    pub(crate) mailbox_capacity: usize,
    pub(crate) cells: Option<super::system::CellHand>,
    pub(crate) edit: Option<super::capability::Capability<super::capability::Edit>>,
    pub(crate) cell_minted: Option<Stamp<ActorId>>,
}

struct CellPlane {
    restore_after: Option<RevisionEpochId>,
    hand: super::system::CellHand,
    prototype: Option<Arc<super::share::CellPrototype>>,
    staged: std::collections::BTreeMap<RevisionEpochId, Arc<super::share::CellPrototype>>,
    prototypes:
        std::collections::BTreeMap<circular_runtime::InstanceKey, Arc<super::share::CellPrototype>>,
    lifecycle: crate::instance_journal::InstanceLifecycle,
    recorded: std::collections::VecDeque<circular_store::Record<circular_store::ProductStore>>,
    declarations: std::collections::BTreeMap<RevisionEpochId, circular_plan::ActorDecl>,
    wires: std::collections::BTreeMap<
        circular_runtime::InstanceKey,
        std::collections::BTreeMap<
            RevisionEpochId,
            std::collections::BTreeMap<circular_plan::EdgeId, Vec<super::share::OutWire>>,
        >,
    >,
    /// Inner target identities can be resolved before System supplies addresses.
    targets: BTreeMap<RevisionEpochId, BTreeMap<EdgeId, Vec<EdgeId>>>,
    pending: BTreeMap<circular_runtime::InstanceKey, VecDeque<CellForward>>,
}

struct CellForward {
    outer: EdgeId,
    targets: BTreeSet<EdgeId>,
    event: ProductEvent,
    encoded: circular_core::EncodedPayload,
    result: EnvelopeResult,
}

impl CellPlane {
    fn install_targets(
        &mut self,
        revision: RevisionEpochId,
        prototype: &super::share::CellPrototype,
    ) {
        let targets = prototype.graph.forward_edges();
        if !self
            .targets
            .range(..=revision)
            .next_back()
            .is_some_and(|(_, previous)| previous == &targets)
        {
            self.targets.insert(revision, targets);
        }
    }
}

pub(crate) enum Life {
    Activate,
    Become(Option<Box<Incarnation>>),
    Stop(circular_core::ArrivalIndex),
    Pause {
        force: bool,
        consumed: circular_core::ArrivalIndex,
    },
    Resume,
    /// Retiring incarnation begins its own asynchronous close, before Stop.
    Close,
    /// Unbound endpoint retries its own bind on rebind or restart.
    Reopen,
}

#[derive(Default)]
struct Resumed {
    held_from: Option<circular_core::ArrivalIndex>,
    spans: Vec<(
        circular_core::ArrivalIndex,
        circular_core::ArrivalIndex,
        RecordedInstant,
    )>,
}

impl Resumed {
    fn fold(&mut self, index: circular_core::ArrivalIndex, life: &Life, at: RecordedInstant) {
        match life {
            Life::Pause { consumed, .. } => {
                self.held_from.get_or_insert(*consumed);
            }
            Life::Resume => {
                if let Some(from) = self.held_from.take() {
                    self.spans.push((from, index, at));
                }
            }
            _ => {}
        }
    }

    fn consumed(&mut self, index: circular_core::ArrivalIndex) {
        self.spans.retain(|(_, resume, _)| *resume > index);
    }

    fn floor(&mut self, index: circular_core::ArrivalIndex) -> Option<RecordedInstant> {
        self.consumed(index);
        self.spans
            .iter()
            .filter(|(from, _, _)| *from <= index)
            .map(|(_, _, at)| *at)
            .max()
    }
}

impl Life {
    pub(crate) fn declares(&self) -> bool {
        matches!(self, Self::Activate | Self::Become(_))
    }

    pub(crate) fn stop_coordinate(&self) -> Option<circular_core::ArrivalIndex> {
        match self {
            Self::Stop(consumed) => Some(*consumed),
            _ => None,
        }
    }
}

enum Pending {
    Lifecycle(Life),
    Outcome(Box<circular_runtime::EffectOutcome<circular_runtime::EffectId>>),
    Answer {
        answer: super::capability::MemberAnswer,
        body: circular_core::EncodedPayload,
    },
    Timer {
        timer: circular_runtime::EffectId,
        correlation: u64,
    },
    Wire(Delivery),
    Injection {
        inlet: PortId,
        payload: ProductPayload,
        origin: ExternalOrigin,
        reply: oneshot::Sender<Result<bool, Refusal>>,
    },
}

/// The parents travel with the exact lifecycle arrival, including successive Becomes at one revision.
#[derive(Default)]
struct QueuedLives(VecDeque<((RevisionEpochId, Life), Vec<Stamp<ActorId>>)>);

impl QueuedLives {
    fn push_back(&mut self, life: (RevisionEpochId, Life)) {
        self.0.push_back((life, Vec::new()));
    }

    fn become_at(
        &mut self,
        revision: RevisionEpochId,
        incarnation: Option<Box<Incarnation>>,
        causes: Vec<Stamp<ActorId>>,
    ) {
        self.0
            .push_back(((revision, Life::Become(incarnation)), causes));
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    #[cfg(test)]
    fn clear(&mut self) {
        self.0.clear();
    }

    #[cfg(test)]
    fn front(&self) -> Option<&(RevisionEpochId, Life)> {
        self.0.front().map(|(life, _)| life)
    }
}

struct InFlight {
    pending: Pending,
    parents: Box<[Stamp<ActorId>]>,
    revision: RevisionEpochId,
    observed_at: RecordedInstant,
    answer: FlightAnswer,
}

enum Next {
    Continue,
    Stop,
}

enum Port {
    Replay(crate::product_arrival_journal::EmissionBodyJournal),
    Live(crate::ColumnJournal),
}

impl Port {
    const fn is_live(&self) -> bool {
        matches!(self, Self::Live(_))
    }

    fn replay(&mut self) -> Option<crate::ColumnJournal> {
        let Self::Live(journal) = self else {
            return None;
        };
        let journal = journal.clone();
        *self = Self::Replay(journal.emission_bodies());
        Some(journal)
    }

    fn submit_emission_body(
        &self,
        at: Stamp<ActorId>,
        body: circular_store::EmissionFact,
    ) -> Result<(), crate::arrival_commit::ArrivalCommitError> {
        match self {
            Self::Live(journal) => journal.submit_emission_body(at, body),
            Self::Replay(journal) => journal.submit_emission_body(at, body),
        }
    }

    fn recorder_alive(&self) -> bool {
        matches!(self, Self::Live(journal) if journal.recorder_stop().is_none())
    }
}

pub(crate) struct Task {
    #[cfg(test)]
    replayed_turns: usize,
    cache: Option<super::snapshot::Writer>,
    last_turn: Option<(circular_core::ArrivalIndex, Stamp<ActorId>)>,
    life_start: circular_core::ArrivalIndex,
    life_revision: RevisionEpochId,
    incarnation_start: circular_core::ArrivalIndex,
    activated_outlets: Vec<(RevisionEpochId, u64)>,
    approvals: crate::runtime_approval::ApprovalReturns,
    edit: Option<super::capability::Capability<super::capability::Edit>>,
    actor: NamedActorId,
    stream: StreamId,
    behavior: Behavior,
    /// Fold of recorded _config arrivals; never a shared value cache.
    config_values: std::collections::BTreeMap<circular_core::FieldPath, circular_core::Value>,
    config_unresolved: Option<(ActorHealthReason, RecordedInstant)>,
    retiring: Vec<Retiring>,
    terminated: Vec<(circular_core::Hlc, u64)>,
    /// Last applied assembly material; queued edits are not facts of this member yet.
    applied: super::share::Material,
    staged_material: std::collections::BTreeMap<RevisionEpochId, super::share::Material>,
    revision: RevisionEpochId,
    turn_revision: RevisionEpochId,
    flags: circular_plan::ActorFlags,
    latest_flags: circular_plan::ActorFlags,
    staged_flags: std::collections::BTreeMap<RevisionEpochId, circular_plan::ActorFlags>,
    gate: circular_runtime::EmissionGate,
    staged: std::collections::BTreeMap<
        RevisionEpochId,
        std::collections::VecDeque<std::collections::BTreeMap<PortId, Vec<super::share::OutWire>>>,
    >,
    inlets: Inlets,
    outlets: Outlets,
    issuer: Issuer,
    port: Port,
    time: Arc<TimeActor>,
    door: Arc<Door>,
    /// System supplied this intent at spawn; the member records its own application.
    inherited_pause: Option<bool>,
    /// Fold of this member's Pause/Resume arrivals, including the force bit.
    applied_pause: Option<bool>,
    resumed: Resumed,
    injections: std::collections::VecDeque<Injection>,
    outcomes:
        std::collections::VecDeque<circular_runtime::EffectOutcome<circular_runtime::EffectId>>,
    answers: std::collections::VecDeque<super::capability::MemberAnswer>,
    firing: std::collections::VecDeque<(circular_runtime::EffectId, super::effect::Armed)>,
    pending_endpoint_reopen: bool,
    lifecycle: QueuedLives,
    prepared: std::collections::BTreeMap<circular_core::ArrivalIndex, Box<Incarnation>>,
    starts: std::collections::BTreeSet<circular_core::ArrivalIndex>,
    flying: Option<InFlight>,
    writes: std::collections::VecDeque<PendingWrite>,
    /// The acknowledgement of this incarnation's terminal health fact.
    end_record: Option<Result<(), EndReason>>,
    end_claim: EndClaim,
    poisoned: bool,
    fault: Option<EndReason>,
    health: crate::actor_records::ActorHealth,
    now: Tick,
    display: Option<DisplayWindow>,
    own: super::system::Entrance,
    listener_entrance: Option<(super::system::Entrance, super::source::Notices)>,
    source: Option<super::source::Worker>,
    listener_positions: super::source::ListenerPositions,
    restarting: Option<tokio::task::JoinHandle<()>>,
    faulted: bool,
    cells: Option<Box<CellPlane>>,
    cell_minted: Option<Stamp<ActorId>>,
    announce: bool,
    closing: Option<Closing>,
    stopped: Option<Recorded>,
    settled: super::outlet::Settled,
    replay_dead_letters: Vec<circular_store::Record<circular_store::ProductStore>>,
    sent: std::collections::BTreeMap<circular_plan::EdgeId, super::outlet::Sent>,
}

struct Closing {
    effects: Vec<circular_runtime::EffectId>,
    next: Option<(Box<super::turn::Behavior>, circular_core::ArrivalIndex)>,
    revision: RevisionEpochId,
}

struct Retiring {
    behavior: Behavior,
    replaced: RevisionEpochId,
    revision: RevisionEpochId,
    flags: circular_plan::ActorFlags,
    closing: Option<Closing>,
    poisoned: bool,
}

fn hand_over(
    from: &mut Behavior,
    from_poisoned: bool,
    to: &mut Behavior,
    to_poisoned: bool,
) -> bool {
    !from_poisoned && !to_poisoned && from.hand_over(to)
}

struct DisplayWindow {
    coordinate: crate::display_writer::DisplayCoordinate,
    count: i64,
    last: Stamp<ActorId>,
    end: Tick,
}

const DISPLAY_BUCKET_MILLIS: u64 = 1_000;

pub(crate) struct Ended {
    pub(crate) applied: super::share::Material,
    pub(crate) fault: Option<EndReason>,
    pub(crate) end_record: Option<Result<(), EndReason>>,
    pub(crate) issuer: Option<Issuer>,
}

/// A written batch's answer: its journal commit, which this actor does not read.
type WriteResult =
    Result<Result<u64, crate::arrival_commit::ArrivalCommitError>, oneshot::error::RecvError>;

/// The task and its lifetime guard share only this incarnation's terminal receipt.
/// Standing a successor drains the old writes before releasing this claim.
pub(crate) type EndClaim = Arc<Mutex<Option<Arc<EndWrite>>>>;

pub(crate) struct EndWrite {
    answer: Mutex<(
        oneshot::Receiver<Result<u64, crate::arrival_commit::ArrivalCommitError>>,
        Option<WriteResult>,
    )>,
}

impl EndWrite {
    fn poll(&self, cx: &mut std::task::Context<'_>) -> std::task::Poll<WriteResult> {
        use std::future::Future;
        let mut answer = self.answer.lock().expect("terminal receipt");
        if let Some(result) = &answer.1 {
            return std::task::Poll::Ready(result.clone());
        }
        let result = std::task::ready!(std::pin::Pin::new(&mut answer.0).poll(cx));
        answer.1 = Some(result.clone());
        std::task::Poll::Ready(result)
    }

    pub(crate) async fn written(&self) -> WriteResult {
        std::future::poll_fn(|cx| self.poll(cx)).await
    }
}

enum PendingWrite {
    Ordinary(oneshot::Receiver<Result<u64, crate::arrival_commit::ArrivalCommitError>>),
    End(Arc<EndWrite>),
}

impl PendingWrite {
    fn ordinary(
        answer: oneshot::Receiver<Result<u64, crate::arrival_commit::ArrivalCommitError>>,
    ) -> Self {
        Self::Ordinary(answer)
    }

    fn ends_incarnation(&self) -> bool {
        matches!(self, Self::End(_))
    }

    async fn written(&mut self) -> WriteResult {
        match self {
            Self::Ordinary(answer) => answer.await,
            Self::End(end) => end.written().await,
        }
    }
}

/// The supervisor has disposed of the preceding end before releasing this handoff.
pub(crate) type Handoff = oneshot::Receiver<Result<Option<Issuer>, EndReason>>;

pub(crate) async fn begin(
    inbox: mpsc::UnboundedReceiver<Message>,
    build: impl FnOnce(Issuer) -> Task + Send + 'static,
    assembled: impl std::future::Future<Output = Result<Issuer, String>> + Send + 'static,
    previous: Option<Handoff>,
) -> Result<Ended, EndReason> {
    let (handed, failure) = match previous {
        Some(previous) => match previous.await {
            Ok(Ok(issuer)) => (issuer, None),
            Ok(Err(reason)) => (None, Some(reason)),
            Err(_) => (
                None,
                Some(EndReason::Recovery(
                    "the supervisor for the previous incarnation stopped".into(),
                )),
            ),
        },
        None => (None, None),
    };
    let issuer = match handed {
        Some(issuer) => issuer,
        None => assembled.await.map_err(EndReason::Preparation)?,
    };
    let mut task = build(issuer);
    if let Some(reason) = failure {
        task.refuse_recovery(&reason).await;
        task.fault = Some(reason);
        return Ok(task.exit(inbox, Exit::Fault, None).await);
    }
    Ok(task.live(inbox).await)
}

pub(crate) struct Column {
    /// This actor's assembly material at each recorded revision, never a graph.
    pub(crate) materials: Vec<super::share::Material>,
    pub(crate) snapshot: Option<(super::snapshot::Snapshot, Behavior)>,
    pub(crate) arrivals: Vec<Recorded>,
    pub(crate) consumed: circular_core::ArrivalIndex,
    pub(crate) prepared: std::collections::BTreeMap<circular_core::ArrivalIndex, Box<Incarnation>>,
    pub(crate) pending: Option<(RevisionEpochId, Option<Box<Incarnation>>)>,
    pub(crate) activate: bool,
    pub(crate) inlets: Vec<(
        RevisionEpochId,
        std::collections::BTreeMap<circular_plan::EdgeId, super::share::InletWire>,
    )>,
    pub(crate) outlets: Vec<(
        RevisionEpochId,
        std::collections::BTreeMap<PortId, Vec<super::share::OutWire>>,
    )>,
    pub(crate) held: Vec<(Delivery, RecordedInstant)>,
    pub(crate) skipped: Vec<std::ops::Range<circular_core::ArrivalIndex>>,
    pub(crate) starts: std::collections::BTreeSet<circular_core::ArrivalIndex>,
    pub(crate) flags: Vec<(RevisionEpochId, circular_plan::ActorFlags)>,
    pub(crate) prototypes: Vec<(RevisionEpochId, Arc<super::share::CellPrototype>)>,
    pub(crate) cell_facts: Vec<circular_store::Record<circular_store::ProductStore>>,
    pub(crate) cell_declarations: Vec<(RevisionEpochId, circular_plan::ActorDecl)>,
    pub(crate) settled: super::outlet::Settled,
}

pub(crate) async fn restore_then_live(
    spawn: Spawn,
    column: Column,
    inbox: mpsc::UnboundedReceiver<Message>,
) -> Ended {
    match restore(spawn, column).await {
        Ok(task) => task.live(inbox).await,
        Err((mut task, reason)) => {
            task.refuse_recovery(&reason).await;
            task.fault = Some(reason);
            Ended {
                issuer: None,
                ..task.exit(inbox, Exit::Fault, None).await
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Exit {
    Stop,
    Retire,
    Fault,
}

/// Messages already received by the ending life, before their exit disposition.
#[derive(Default)]
struct ExitMessages {
    deliveries: Vec<Delivery>,
    refused: Vec<super::source::Refused>,
    fallen: Vec<crate::activation_detail::RegistrationFailure>,
}

pub(super) fn material_at<T>(
    materials: &std::collections::BTreeMap<RevisionEpochId, T>,
    revision: RevisionEpochId,
) -> Option<(&RevisionEpochId, &T)> {
    materials.range(..=revision).next_back()
}

pub(super) fn first_material<'a, T>(
    materials: &'a std::collections::BTreeMap<RevisionEpochId, T>,
    arrivals: &[Recorded],
) -> Option<(&'a RevisionEpochId, &'a T)> {
    material_at(materials, arrivals.first()?.at.revision())
}

async fn restore(mut spawn: Spawn, column: Column) -> Result<Task, (Box<Task>, EndReason)> {
    let Column {
        materials,
        snapshot,
        arrivals,
        consumed,
        prepared,
        pending,
        activate,
        inlets,
        outlets,
        held,
        skipped,
        starts,
        flags,
        prototypes,
        cell_facts,
        cell_declarations,
        mut settled,
    } = column;
    let mut rebind_causes = spawn.share.take_rebind_causes();
    let latest_outlets = (spawn.share.revision, spawn.share.outlets.clone());
    let first_cell_revision = spawn.share.cell.then(|| {
        inlets
            .first()
            .map(|(revision, _)| *revision)
            .or_else(|| outlets.first().map(|(revision, _)| *revision))
            .unwrap_or(spawn.share.revision)
    });
    let mut replay_outlets = Outlets::default();
    if let Some(revision) = first_cell_revision {
        replay_outlets.cell_revision(revision);
    }
    let mut positions = super::source::ListenerPositions::default();
    let mut listener = spawn.behavior.actor_type == circular_core::ActorType::File;
    for arrival in &arrivals {
        if let Some(incarnation) = prepared.get(&arrival.index) {
            listener = incarnation.behavior.actor_type == circular_core::ActorType::File;
        }
        if listener {
            positions.recorded(&arrival.inlet, &arrival.origin);
        }
    }
    let peer_results: Vec<_> = arrivals
        .iter()
        .filter_map(|arrival| arrival.outcome.as_deref())
        .filter(|outcome| {
            outcome
                .result()
                .as_ref()
                .is_ok_and(super::peer::PeerPort::resumes_binding)
        })
        .cloned()
        .collect();
    let mut task = Task::with_listener_positions(spawn, positions);
    task.staged_material.extend(
        materials
            .into_iter()
            .map(|material| (material.revision, material)),
    );
    if let Some((_, material)) = first_material(&task.staged_material, &arrivals) {
        task.applied = material.clone();
    }
    task.outlets = replay_outlets;
    settled.replay_after(task.issuer.emissions().0);
    let snapshot = snapshot.filter(|(snapshot, _)| {
        let covered = snapshot
            .emitted
            .is_none_or(|sequence| settled.recorded(sequence.get()))
            && snapshot
                .sent
                .iter()
                .all(|(edge, sent)| settled.covers_sent(edge, sent));
        if !covered {
            super::snapshot::miss(&task.own.diagnostics(), &task.actor, "unsettled_emission");
        }
        covered
    });
    task.settled = settled;
    for (revision, wires) in outlets {
        task.staged.entry(revision).or_default().push_back(wires);
    }
    if pending.is_some() || activate || !task.staged.contains_key(&latest_outlets.0) {
        task.staged
            .entry(latest_outlets.0)
            .or_default()
            .push_back(latest_outlets.1);
    }
    for (revision, wires) in &inlets {
        task.inlets.install(*revision, wires);
    }
    if let Some(revision) = first_cell_revision {
        task.inlets.cell_revision(revision);
    }
    let ticks_per_second = task.time.ticks_per_second();
    for (delivery, admitted_at) in held {
        let until = task
            .inlets
            .delay_of(&delivery, ticks_per_second)
            .filter(|ticks| *ticks > 0)
            .map(|ticks| Tick::new(admitted_at.millis().saturating_add(ticks)));
        task.inlets.rehold(delivery, until);
    }
    task.prepared = prepared;
    task.starts = starts;
    task.staged_flags.extend(flags);
    for record in &cell_facts {
        match crate::incarnation_transition::terminated_incarnation(record) {
            Ok(Some(generation)) => task
                .terminated
                .push((record.header().at().hlc(), generation)),
            Ok(None) => {}
            Err(reason) => return Err((Box::new(task), EndReason::Incarnation(reason))),
        }
    }
    if let Some(plane) = task.cells.as_mut() {
        for (revision, prototype) in prototypes {
            plane.install_targets(revision, &prototype);
            plane.staged.insert(revision, prototype);
        }
        plane.declarations.extend(cell_declarations);
        for record in cell_facts {
            let relevant = crate::instance_journal::decode_transition(&record)
                .map(|transition| transition.is_some())
                .map_err(EndReason::Instance)
                .and_then(|instance| {
                    crate::incarnation_transition::standing_incarnation(&record)
                        .map(|incarnation| instance || incarnation.is_some())
                        .map_err(EndReason::Incarnation)
                });
            match relevant {
                Ok(true) => plane.recorded.push_back(record),
                Ok(false) => {}
                Err(reason) => return Err((Box::new(task), reason)),
            }
        }
    }
    let mut cut = circular_core::ArrivalIndex::FIRST;
    let mut cached_pause = None;
    if let Some((snapshot, mut behavior)) = snapshot {
        let restored = match snapshot.state {
            Some(state) => behavior.restore_state(state).is_ok(),
            None => behavior.state().is_ok_and(|state| state.is_none()),
        };
        let restored_timers = super::effect::Timers::from_value(&snapshot.timers);
        let mut cached_outlets = super::outlet::Outlets::default();
        if restored
            && let Some(timers) = restored_timers
            && cached_outlets
                .restore_last(snapshot.last_emissions.clone())
                .is_some()
        {
            cut = snapshot.index;
            cached_pause = snapshot.applied_pause;
            behavior.timers = timers;
            let mut restored_positions = snapshot.listener_positions;
            let mut listener = behavior.actor_type == circular_core::ActorType::File;
            for arrival in arrivals.iter().filter(|arrival| arrival.index >= cut) {
                if let Some(incarnation) = task.prepared.get(&arrival.index) {
                    listener = incarnation.behavior.actor_type == circular_core::ActorType::File;
                }
                if listener {
                    restored_positions.recorded(&arrival.inlet, &arrival.origin);
                }
            }
            task.listener_positions = restored_positions;
            task.behavior = behavior;
            task.bind_source();
            task.life_start = snapshot.life_start;
            task.life_revision = snapshot.life_revision;
            task.incarnation_start = snapshot.incarnation_start;
            task.turn_revision = snapshot.revision;
            if !snapshot.activated_outlets.is_empty() {
                for &(revision, sequence) in &snapshot.activated_outlets {
                    task.activate_outlets(revision, sequence);
                }
            } else {
                for arrival in arrivals.iter().take_while(|arrival| arrival.index < cut) {
                    if is_lifecycle(&arrival.inlet)
                        && super::turn::lifecycle(&arrival.inlet, arrival.event.payload().value())
                            .is_ok_and(|life| life.is_some_and(|life| life.declares()))
                        && !skipped.iter().any(|range| range.contains(&arrival.index))
                    {
                        task.activate_outlets(arrival.at.revision(), arrival.index.get());
                    }
                }
            }
            task.outlets.take_last(cached_outlets);
            task.apply_material(snapshot.revision);
            task.flags = task
                .staged_flags
                .range(..=snapshot.revision)
                .next_back()
                .map_or(task.flags, |(_, flags)| *flags);
            task.staged_flags
                .retain(|revision, _| *revision > snapshot.revision);
            task.prepared.retain(|index, _| *index >= cut);
            task.starts.retain(|index| *index >= cut);
            task.issuer
                .resume_emissions(snapshot.emitted, snapshot.emission_clock);
            task.issuer.observe(&snapshot.previous);
            task.sent = snapshot.sent;
            task.inlets.restore_latest(snapshot.latest_received);
            task.inlets.cell_activations = snapshot.cell_activations;
            task.resumed = Resumed {
                held_from: snapshot.resumed_held_from,
                spans: snapshot.resumed_spans,
            };
            if cached_pause.is_some() {
                task.door.pause(true);
            }
            task.health.resumed();
            task.last_turn = Some((cut, snapshot.previous));
            task.own.diagnostics().send(format!(
                "circular-kernel: actor={:?} checkpoint_cache_hit cut={}",
                task.actor,
                cut.get()
            ));
        } else {
            super::snapshot::miss(&task.own.diagnostics(), &task.actor, "hook_state_invalid");
        }
    }
    let Some(journal) = task.port.replay() else {
        return Err((
            Box::new(task),
            EndReason::Recovery("a restored actor has no journal".to_owned()),
        ));
    };
    let mut next = cut;
    let mut restored_pause = cached_pause;
    let mut unconsumed_cell_declare: Option<RevisionEpochId> = None;
    for arrival in arrivals.iter().filter(|arrival| arrival.index >= cut) {
        if let Ok(Some(life)) =
            super::turn::lifecycle(&arrival.inlet, arrival.event.payload().value())
        {
            task.resumed.fold(arrival.index, &life, arrival.observed_at);
        }
    }
    for arrival in arrivals {
        if arrival.index < cut {
            continue;
        }
        task.issuer.observe(&arrival.at);
        let Some(following) = arrival.index.next() else {
            task.finish_replay(journal);
            return Err((
                Box::new(task),
                EndReason::Issue(super::record::IssueError::Exhausted),
            ));
        };
        next = following;
        let life = match super::turn::lifecycle(&arrival.inlet, arrival.event.payload().value()) {
            Ok(life) => life,
            Err(reason) => {
                task.finish_replay(journal);
                return Err((Box::new(task), EndReason::Lifecycle(reason)));
            }
        };
        match life {
            Some(Life::Pause { force, consumed }) => {
                task.door.pause(true);
                restored_pause = Some(force);
                if force {
                    task.interrupt_actors();
                    for effects in task
                        .behaviors_mut()
                        .filter_map(|behavior| behavior.effects.as_mut())
                    {
                        effects.replay_force_pause(consumed);
                    }
                }
                continue;
            }
            Some(Life::Resume) => {
                task.door.pause(false);
                restored_pause = None;
                continue;
            }
            Some(Life::Stop(_)) => continue,
            _ => {}
        }
        if arrival.index < cut || skipped.iter().any(|range| range.contains(&arrival.index)) {
            continue;
        }
        if arrival.index < consumed {
            if let Next::Stop = task.turn(arrival).await {
                let reason = task
                    .fault
                    .take()
                    .unwrap_or_else(|| EndReason::Recovery("replay stopped".to_owned()));
                task.finish_replay(journal);
                return Err((Box::new(task), reason));
            }
        } else {
            if life.as_ref().is_some_and(Life::declares) {
                let rev = arrival.at.revision();
                unconsumed_cell_declare =
                    Some(unconsumed_cell_declare.map_or(rev, |prev| prev.max(rev)));
            }
            if let (Some(outcome), Some(effects)) = (
                &arrival.outcome,
                arrival.outcome.as_ref().and_then(|outcome| {
                    task.effect_behavior(outcome.correlation()).effects.as_mut()
                }),
            ) {
                effects.answered(outcome);
            }
            if let ArrivalOrigin::TimerFire { timer } = &arrival.origin {
                task.effect_behavior(timer).timers.recorded(timer);
            }
            task.inlets.recorded(arrival);
        }
    }
    task.resumed.consumed(consumed);
    task.settled = super::outlet::Settled::default();
    while let Some(record) = task
        .cells
        .as_mut()
        .and_then(|plane| plane.recorded.pop_front())
    {
        if let Err(reason) = task.fold_cell_record(&record) {
            task.finish_replay(journal);
            return Err((Box::new(task), reason));
        }
    }
    for behavior in task.behaviors_mut() {
        if let Some(effects) = behavior.effects.as_mut() {
            for outcome in &peer_results {
                if outcome.correlation().generations() == behavior.incarnation.generations()
                    && let Ok(result) = outcome.result()
                {
                    effects.recorded_peer_result(result);
                }
            }
        }
    }
    task.retiring.retain(|old| {
        !task.terminated.iter().any(|(_, generation)| {
            old.behavior
                .incarnation
                .generations()
                .last()
                .is_some_and(|g| g.get() == *generation)
        })
    });
    task.terminated.clear();
    task.issuer.resume_at(next);
    task.finish_replay(journal);
    for behavior in task.behaviors_mut() {
        if let Some(effects) = behavior.effects.as_mut() {
            if effects.interrupt_replayed()
                && let Some(actor) = behavior.actor.as_mut()
            {
                circular_runtime::EditableActor::on_force_pause(actor);
            }
        }
    }
    task.apply_pause(restored_pause);
    if activate {
        task.activate(std::mem::take(&mut rebind_causes));
    }
    let intent = task.inherited_pause;
    if let Next::Stop = task.record_pause(intent).await {
        let reason = task.fault.take().unwrap_or_else(|| {
            EndReason::Recovery("restored pause intent could not be recorded".into())
        });
        return Err((Box::new(task), reason));
    }
    let outcomes: Vec<_> = task
        .behaviors_mut()
        .filter_map(|behavior| behavior.effects.as_mut())
        .flat_map(|effects| effects.resubmit())
        .collect();
    task.outcomes.extend(outcomes);
    if let Some(now) = task.time.query_tick().await {
        task.now = now;
    }
    task.harness_health(true);
    task.request_endpoint_reopen();
    let registered = task
        .behaviors()
        .filter_map(|behavior| behavior.effects.as_ref())
        .try_for_each(|effects| {
            effects.requests().try_for_each(|request| {
                task.approvals
                    .register(request.clone(), task.own.address().clone())
            })
        });
    if let Err(reason) = registered {
        return Err((Box::new(task), EndReason::ApprovalLedger(reason)));
    }

    if let Some(edit) = &task.edit
        && let Some(actor) = task.behavior.actor.as_ref()
    {
        for (question, ..) in circular_runtime::EditableActor::unanswered(actor) {
            edit.recall(question);
        }
    }
    let mut restore_after = unconsumed_cell_declare;
    if let Some((revision, incarnation)) = pending {
        restore_after = Some(restore_after.map_or(revision, |prev| prev.max(revision)));
        task.lifecycle
            .become_at(revision, incarnation, rebind_causes);
    }
    if let Some(plane) = task.cells.as_mut() {
        plane.restore_after = restore_after;
    }
    Ok(task)
}

impl Task {
    fn behaviors(&self) -> impl Iterator<Item = &Behavior> {
        std::iter::once(&self.behavior).chain(self.retiring.iter().map(|old| &old.behavior))
    }

    fn behaviors_mut(&mut self) -> impl Iterator<Item = &mut Behavior> {
        std::iter::once(&mut self.behavior)
            .chain(self.retiring.iter_mut().map(|old| &mut old.behavior))
    }

    fn effect_behavior(&mut self, id: &circular_runtime::EffectId) -> &mut Behavior {
        let old = self
            .retiring
            .iter_mut()
            .find(|old| old.behavior.incarnation.generations() == id.generations());
        old.map_or(&mut self.behavior, |old| &mut old.behavior)
    }

    fn for_revision<'a>(
        current: &'a Behavior,
        old: &'a [Retiring],
        revision: RevisionEpochId,
        inlet: &PortId,
    ) -> &'a Behavior {
        old.iter()
            .find(|old| !old.poisoned && revision < old.replaced && old.behavior.accepts(inlet))
            .map_or(current, |old| &old.behavior)
    }

    fn exchange(&mut self, index: usize) {
        let old = &mut self.retiring[index];
        std::mem::swap(&mut self.behavior, &mut old.behavior);
        std::mem::swap(&mut self.flags, &mut old.flags);
        std::mem::swap(&mut self.closing, &mut old.closing);
        std::mem::swap(&mut self.poisoned, &mut old.poisoned);
    }

    async fn prune(&mut self) -> Next {
        if !self.port.is_live() {
            return Next::Continue;
        }
        for index in (0..self.retiring.len()).rev() {
            let old = &self.retiring[index];
            let replaced = old.replaced;
            let previous = self.retiring[..index].last().map(|before| before.replaced);
            let owns =
                |revision| revision < replaced && previous.is_none_or(|before| before <= revision);
            if !old.behavior.timers.is_empty()
                || old
                    .behavior
                    .effects
                    .as_ref()
                    .is_some_and(|port| !port.idle())
                || (!old.poisoned
                    && (matches!(Self::close_status(&old.behavior, &[]), Ok(false))
                        || self.inlets.holds_revision(owns)
                        || self.flying.as_ref().is_some_and(|flying| {
                            matches!(flying.pending, Pending::Wire(_)) && owns(flying.revision)
                        })))
            {
                continue;
            }
            let incarnation = old
                .behavior
                .incarnation
                .generations()
                .last()
                .map_or(0, |g| g.get());
            self.record_incarnation(
                circular_runtime::IncarnationTransition::Terminated { incarnation },
                incarnation,
                self.turn_revision,
            )
            .await;
            self.finish_writes().await;
            if self.fault.is_some() {
                return Next::Stop;
            }
            self.retiring.remove(index);
        }
        Next::Continue
    }

    pub(crate) fn new(spawn: Spawn) -> Self {
        Self::with_listener_positions(spawn, super::source::ListenerPositions::default())
    }

    fn with_listener_positions(
        spawn: Spawn,
        listener_positions: super::source::ListenerPositions,
    ) -> Self {
        let mut inlets = Inlets::new(spawn.mailbox_capacity);
        inlets.install(spawn.share.revision, &spawn.share.inlets);
        let mut outlets = Outlets::new(spawn.share.revision, spawn.share.outlets);
        if spawn.share.cell {
            inlets.cell_revision(spawn.share.revision);
            outlets.cell_revision(spawn.share.revision);
        }
        let mut task = Self {
            #[cfg(test)]
            replayed_turns: 0,
            cache: spawn.cache,
            last_turn: None,
            life_start: circular_core::ArrivalIndex::FIRST,
            life_revision: spawn.share.revision,
            incarnation_start: circular_core::ArrivalIndex::FIRST,
            activated_outlets: Vec::new(),
            approvals: spawn.approvals,
            edit: spawn.edit,
            actor: spawn.actor,
            stream: spawn.stream,
            behavior: spawn.behavior,
            config_values: Default::default(),
            config_unresolved: None,
            retiring: Vec::new(),
            terminated: Vec::new(),
            applied: super::share::Material::Exact(spawn.share.material),
            staged_material: Default::default(),
            revision: spawn.share.revision,
            turn_revision: spawn.share.revision,
            flags: spawn.share.declaration.flags(),
            latest_flags: spawn.share.declaration.flags(),
            staged_flags: std::collections::BTreeMap::new(),
            gate: circular_runtime::EmissionGate::All,
            staged: std::collections::BTreeMap::new(),
            inlets,
            outlets,
            issuer: spawn.issuer,
            port: Port::Live(spawn.journal),
            time: spawn.time,
            door: spawn.address.door().clone(),
            inherited_pause: spawn.pause,
            pending_endpoint_reopen: false,
            applied_pause: None,
            resumed: Resumed::default(),
            injections: std::collections::VecDeque::new(),
            outcomes: std::collections::VecDeque::new(),
            answers: std::collections::VecDeque::new(),
            firing: std::collections::VecDeque::new(),
            lifecycle: QueuedLives::default(),
            prepared: std::collections::BTreeMap::new(),
            starts: std::collections::BTreeSet::new(),
            flying: None,
            writes: std::collections::VecDeque::new(),
            end_record: None,
            end_claim: spawn.end_claim,
            poisoned: false,
            fault: None,
            health: crate::actor_records::ActorHealth::default(),
            now: Tick::ZERO,
            display: None,
            listener_entrance: None,
            own: super::system::Entrance::of(spawn.address, spawn.diagnostics),
            source: None,
            listener_positions,
            restarting: None,
            faulted: false,
            cells: spawn.cells.map(|hand| {
                Box::new(CellPlane {
                    restore_after: None,
                    hand,
                    targets: spawn
                        .share
                        .prototype
                        .as_ref()
                        .map(|proto| (proto.graph.revision, proto.graph.forward_edges()))
                        .into_iter()
                        .collect(),
                    prototype: spawn.share.prototype,
                    staged: std::collections::BTreeMap::new(),
                    prototypes: std::collections::BTreeMap::new(),
                    lifecycle: Default::default(),
                    recorded: Default::default(),
                    declarations: std::collections::BTreeMap::from([(
                        spawn.share.revision,
                        spawn.share.declaration.clone(),
                    )]),
                    wires: std::collections::BTreeMap::new(),
                    pending: std::collections::BTreeMap::new(),
                })
            }),
            cell_minted: spawn.cell_minted,
            announce: false,
            closing: None,
            stopped: None,
            settled: super::outlet::Settled::default(),
            replay_dead_letters: Vec::new(),
            sent: std::collections::BTreeMap::new(),
        };
        task.bind_source();
        task
    }

    fn journal(&self) -> Option<crate::ColumnJournal> {
        match &self.port {
            Port::Live(journal) => Some(journal.clone()),
            Port::Replay(_) => None,
        }
    }

    fn finish_replay(&mut self, journal: crate::ColumnJournal) {
        self.port = Port::Live(journal);
        for record in std::mem::take(&mut self.replay_dead_letters) {
            self.write(vec![record]);
        }
    }

    fn activate(&mut self, causes: Vec<Stamp<ActorId>>) {
        self.lifecycle
            .0
            .push_back(((self.revision, Life::Activate), causes));
        self.announce = true;
    }

    pub(crate) fn activated(mut self) -> Self {
        let causes = match &mut self.applied {
            super::share::Material::Exact(material) => {
                super::share::AssemblyShare::take_rebind_causes(material)
            }
            super::share::Material::Inherited(_) => Vec::new(),
        };
        self.activate(causes);
        self
    }
}

impl Task {
    pub(crate) async fn live(mut self, mut inbox: mpsc::UnboundedReceiver<Message>) -> Ended {
        if let Some(exit) = self.door.ending() {
            return self.exit(inbox, exit, None).await;
        }
        if std::mem::take(&mut self.announce) {
            if let Some(now) = self.time.query_tick().await {
                self.now = now;
            }
            let since = self.sample();
            let unresolved = self.behavior.actor.is_none();
            if unresolved {
                self.wait_for_config(since);
            }
            let entries = self.health.lifecycle(
                if unresolved {
                    circular_protocol::actor_events::ActorHealthState::Waiting
                } else {
                    circular_protocol::actor_events::ActorHealthState::Running
                },
                self.health_condition().map(|(reason, _)| reason),
                since,
            );
            self.write_health(entries);
        }
        let intent = self.inherited_pause;
        if let Next::Stop = self.record_pause(intent).await {
            return self.exit(inbox, Exit::Fault, None).await;
        }
        self.start_source();
        self.request_restored_cells();
        let (exit, received) = loop {
            if let Some(exit) = self.door.ending() {
                break (exit, None);
            }
            if let Next::Stop = self.progress().await {
                break (Exit::Fault, None);
            }
            if let Some(exit) = self.door.ending() {
                break (exit, None);
            }
            let release = [
                self.inlets.next_release(),
                self.display.as_ref().map(|window| window.end),
            ]
            .into_iter()
            .chain(self.behaviors().flat_map(|behavior| {
                [
                    behavior.timers.next_deadline(),
                    behavior
                        .effects
                        .as_deref()
                        .and_then(super::effect::EffectPort::next_retry),
                ]
            }))
            .flatten()
            .min();
            let time = self.time.clone();
            let door = self.door.clone();
            let waiting = self.outlets.waiting();
            let worker_capacity = self
                .behavior
                .effects
                .as_ref()
                .and_then(|port| port.worker())
                .map(super::worker::Mailbox::capacity_wake);
            let awaiting = self.behaviors().any(|behavior| {
                behavior
                    .effects
                    .as_deref()
                    .is_some_and(super::effect::EffectPort::awaiting)
            });
            tokio::select! {
                message = Self::next_message(&mut inbox, &mut self.listener_entrance) => match message {
                    Some(message) => match self.handle(message).await {
                        Ok(Next::Continue) => {}
                        Ok(Next::Stop) => break (Exit::Fault, None),
                        Err(exit) => break exit,
                    },
                    None => break (Exit::Fault, None),
                },
                answer = async { (&mut self.flying.as_mut().expect("guarded").answer).await },
                    if self.flying.is_some() => {
                    if let Next::Stop = self.on_recorded(answer).await {
                        break (Exit::Fault, None);
                    }
                },
                () = async { time.wait_until(release.expect("guarded")).await },
                    if release.is_some() => {},
                () = async { door.opened.notified().await }, if self.door.closed() => {},
                () = async { worker_capacity.as_ref().expect("guarded").notified().await },
                    if worker_capacity.is_some() => {},
                gone = self.outlets.flush(&door), if waiting && !door.closed() => {
                    self.destinations_gone(gone);
                },
                outcome = std::future::poll_fn(|context| {
                    for port in std::iter::once(&mut self.behavior).chain(self.retiring.iter_mut().map(|old| &mut old.behavior)).filter_map(|behavior| behavior.effects.as_mut()) {
                        if let std::task::Poll::Ready(activity) = port.poll_activity(context) { return std::task::Poll::Ready(activity); }
                    }
                    std::task::Poll::Pending
                }), if awaiting => {
                    match outcome {
                        Some(outcome) => self.outcomes.push_back(outcome),
                        None => self.harness_health(false),
                    }
                },
                _ = async { self.restarting.as_mut().expect("guarded").await },
                    if self.restarting.is_some() => {
                    self.restarting = None;
                    self.start_source();
                },
                written = async { self.writes.front_mut().expect("guarded").written().await },
                    if !self.writes.is_empty() => {
                    let pending = self.writes.pop_front().expect("the answered write");
                    if let Next::Stop = self.on_written(written, pending.ends_incarnation()) {
                        break (Exit::Fault, None);
                    }
                },
            }
        };
        self.exit(inbox, exit, received).await
    }

    async fn exit(
        mut self,
        mut inbox: mpsc::UnboundedReceiver<Message>,
        exit: Exit,
        received: Option<Message>,
    ) -> Ended {
        if exit == Exit::Stop {
            self.door.close(Closure::Stop);
        } else if exit == Exit::Retire {
            self.door.close(Closure::Retire);
        }
        let session_retire = exit == Exit::Retire
            && self.behaviors().any(|behavior| {
                behavior
                    .effects
                    .as_deref()
                    .is_some_and(|p| p.has_session() || p.worker().is_some())
            });
        let mut messages = ExitMessages::default();
        if let Some(message) = received {
            let _ = self.dispose(message, Some(&mut messages)).await;
        }
        self.stop_source(&mut inbox, &mut messages).await;
        if !session_retire {
            inbox.close();
        }
        while let Ok(message) = inbox.try_recv() {
            let _ = self.dispose(message, Some(&mut messages)).await;
        }
        self.record_outcomes().await;
        if self.faulted {
            self.record_fault().await;
        }
        for failure in messages.fallen.drain(..) {
            self.fell(failure);
        }
        if session_retire && self.fault.is_none() && !self.poisoned {
            let queued = std::mem::take(&mut self.injections);
            for injection in queued {
                if self.behaviors().any(|b| {
                    b.effects
                        .as_deref()
                        .is_some_and(|p| p.owns_session_inlet(&injection.inlet))
                }) {
                    self.injections.push_back(injection);
                } else {
                    let _ = injection
                        .reply
                        .send(Err(self.door.refusal(InjectionFailure::AnswerGone)));
                }
            }
            let _ = self.record_boundary(|_| Life::Close).await;
            self.record_closing(Some((&mut inbox, &mut messages))).await;
        }
        if session_retire {
            inbox.close();
            while let Ok(message) = inbox.try_recv() {
                let _ = self.dispose(message, Some(&mut messages)).await;
            }
            self.record_outcomes().await;
            if self.faulted {
                self.record_fault().await;
            }
            for failure in messages.fallen.drain(..) {
                self.fell(failure);
            }
        }
        for refused in messages.refused {
            self.refused(refused);
        }
        match exit {
            Exit::Stop => self.stop_here().await,
            Exit::Retire => self.retire(messages.deliveries, session_retire).await,
            Exit::Fault => {
                let unrecorded = self.inlets.drain_unadmitted();
                self.gone_here(unrecorded.into_iter().chain(messages.deliveries));
            }
        }
        self.record_outcomes().await;
        if exit != Exit::Fault && self.faulted {
            self.record_fault().await;
        }
        for injection in self.injections.drain(..) {
            let _ = injection
                .reply
                .send(Err(self.door.refusal(InjectionFailure::AnswerGone)));
        }
        if exit == Exit::Retire {
            let waiting = self.outlets.abandon();
            self.discard_output(waiting, DeadLetterReason::SenderRetired);
        }
        self.settle().await;
        if self.faulted {
            self.record_fault().await;
        }
        self.finish_writes().await;
        if let Some(cache) = self.cache.as_mut() {
            cache.finish().await;
        }
        self.ended()
    }

    fn request_restored_cells(&mut self) {
        if self
            .cells
            .as_ref()
            .is_some_and(|plane| plane.restore_after.is_some())
        {
            return;
        }
        if let Some(plane) = self.cells.as_mut() {
            plane.hand.retain(&plane.lifecycle);
        }
        let restored: Vec<_> = self
            .cells
            .as_ref()
            .into_iter()
            .flat_map(|plane| {
                plane
                    .lifecycle
                    .minted()
                    .filter(|(key, _)| !plane.wires.contains_key(*key))
                    .map(|(key, minted)| (key.clone(), minted.clone()))
            })
            .collect();
        for (key, minted) in restored {
            self.request_cell(&key, minted, true);
        }
    }

    fn ended(&mut self) -> Ended {
        Ended {
            applied: self.applied.clone(),
            fault: self.fault.take(),
            end_record: self.end_record.take(),
            issuer: Some(std::mem::replace(
                &mut self.issuer,
                Issuer::new(self.actor.clone()),
            )),
        }
    }

    async fn progress(&mut self) -> Next {
        loop {
            if self.door.ending().is_some() {
                break;
            }
            let now = self.time.query_tick().await;
            let Some(now) = now else {
                return self.gone(EndReason::TimeActor(TimeActorError::Unavailable));
            };
            self.now = now;
            let quiet = self.quiet();
            let wire_open = self.wire_open();
            let worker_writable = !self.worker_backpressure();
            let turn_revision = self.turn_revision;
            let behavior = &self.behavior;
            let retiring = &self.retiring;
            self.inlets.release(now, turn_revision, |delivery| {
                quiet
                    && ((wire_open && worker_writable) || delivery.inlet.as_str() == "_config")
                    && Self::for_revision(
                        behavior,
                        retiring,
                        delivery.event.stamp().revision(),
                        &delivery.inlet,
                    )
                    .accepts(&delivery.inlet)
            });
            let due: Vec<_> = self
                .behaviors_mut()
                .flat_map(|behavior| behavior.timers.due(now))
                .collect();
            self.firing.extend(due);
            if self
                .display
                .as_ref()
                .is_some_and(|window| window.end <= now)
            {
                self.close_display();
            }
            for port in self
                .behaviors_mut()
                .filter_map(|behavior| behavior.effects.as_mut())
            {
                port.release_retries(now);
            }
            self.harness_health(false);
            let mut moved = false;
            if self.can_consume() {
                let Some(arrival) = self.inlets.next_arrival() else {
                    break;
                };
                if let Next::Stop = self.turn(arrival).await {
                    return Next::Stop;
                }
                moved = true;
            }
            if self.flying.is_none() {
                moved |= self.fly(now);
            }
            if !moved {
                break;
            }
        }
        self.prune().await
    }

    fn quiet(&self) -> bool {
        !self.latest_flags.pause()
            && !(self.behaviors().any(|behavior| behavior.effects.is_some())
                && self.inlets.has_arrival())
    }

    fn wire_open(&self) -> bool {
        self.config_unresolved.is_none() && self.life_end() != Some(LifeEnd::Own)
    }

    fn worker_backpressure(&self) -> bool {
        self.behavior
            .effects
            .as_ref()
            .and_then(|port| port.worker())
            .is_some_and(super::worker::Mailbox::backpressure)
    }

    fn can_consume(&self) -> bool {
        self.life_end() != Some(LifeEnd::Kernel)
            && (!self.door.closed() || self.closing.is_some())
            && !self.outlets.blocked()
            && self.inlets.front().is_some_and(|arrival| {
                !self.worker_backpressure()
                    || is_lifecycle(&arrival.inlet)
                    || arrival.inlet.as_str() == "_config"
                    || arrival.outcome.is_some()
                    || matches!(
                        arrival.origin,
                        ArrivalOrigin::TimerFire { .. } | ArrivalOrigin::Capability { .. }
                    )
            })
    }

    fn fly(&mut self, now: Tick) -> bool {
        let Some(journal) = self.journal() else {
            return false;
        };
        self.now = now;
        if let Some(((revision, life), mut causes)) = self.lifecycle.0.pop_front() {
            let observed_at = self.sample();
            if life.declares() {
                causes.extend(self.cell_minted.iter().cloned());
            }
            causes.sort_unstable();
            causes.dedup();
            let parents = causes.into_boxed_slice();
            for parent in &parents {
                self.issuer.observe(parent);
            }
            let revision = parents
                .iter()
                .map(Stamp::revision)
                .fold(revision, RevisionEpochId::max);
            if matches!(life, Life::Activate | Life::Become(_)) {
                self.issuer.begin_life();
            }
            let (index, at) = match self.issuer.arrival(now, std::iter::empty(), revision) {
                Ok(issued) => issued,
                Err(error) => {
                    self.poison(EndReason::Issue(error));
                    return false;
                }
            };
            let candidate = EventArrivalCommit::new(
                self.actor.clone(),
                lifecycle_inlet(),
                index,
                at.clone(),
                ArrivalOrigin::EdgeDelivery {
                    edge: circular_plan::EdgeId::outcome(self.actor.clone()),
                    stamp: at,
                },
                parents.clone(),
                super::turn::lifecycle_payload(&life),
                observed_at,
            );
            let answer = journal.submit_event(candidate);
            let answer = if matches!(life, Life::Activate) {
                *self.door.activation.lock().expect("activation receipt") =
                    Activation::Writing(answer);
                FlightAnswer::Activate(self.door.clone())
            } else {
                FlightAnswer::Ordinary(answer)
            };
            self.flying = Some(InFlight {
                pending: Pending::Lifecycle(life),
                parents,
                revision,
                observed_at,
                answer,
            });
            return true;
        }
        if let Some(outcome) = self.outcomes.pop_front() {
            return self.fly_outcome(now, outcome);
        }
        if let Some(answer) = self.answers.pop_front() {
            return self.fly_answer(now, answer);
        }
        if !self.latest_flags.pause()
            && self.applied_pause.is_none()
            && self.config_unresolved.is_none()
            && let Some((timer, armed)) = self.firing.pop_front()
        {
            return self.fly_timer(now, timer, armed);
        }
        if self.injections.front().is_some_and(|i| {
            matches!(&i.wait, InjectionWait::UntilCancelled(stop) if !matches!(stop.has_changed(), Ok(false)))
        }) {
            let injection = self.injections.pop_front().unwrap();
            let _ = injection.reply.send(Err(self.door.refusal(InjectionFailure::AnswerGone)));
            return true;
        }
        if self.injections.front().is_some_and(
            |i| matches!(&i.wait, InjectionWait::Listener { token, .. } if token.is_closed()),
        ) {
            let injection = self
                .injections
                .pop_front()
                .expect("the retired listener input");
            let _ = injection
                .reply
                .send(Err(Refusal::NotAccepting(Closure::Retire)));
            return true;
        }
        let backed_up = self.outlets.blocked()
            || self.inlets.full()
            || (self
                .injections
                .front()
                .is_some_and(|i| matches!(i.wait, InjectionWait::Listener { .. }))
                && !self.prepared.is_empty());
        let session_arrival = self.injections.front().is_some_and(|i| {
            self.behaviors().any(|b| {
                b.effects
                    .as_deref()
                    .is_some_and(|p| p.owns_session_inlet(&i.inlet))
            })
        });
        let closure = self
            .input_closure()
            .filter(|_| !(session_arrival && self.closing.is_some()));
        let closed = closure.is_some();
        let writer_blocked = !session_arrival && self.worker_backpressure();
        if self.injections.front().is_some_and(|injection| {
            if session_arrival && closed {
                false
            } else if self.config_unresolved.is_some() && !session_arrival {
                injection.wait.rejects_backlog()
            } else {
                closed
                    || matches!(injection.wait, InjectionWait::Immediate)
                    || injection.wait.rejects_backlog()
                    || (!backed_up && !writer_blocked)
            }
        }) && let Some(injection) = self.injections.pop_front()
        {
            if let Some(reason) = closure {
                let _ = injection.reply.send(Err(Refusal::NotAccepting(reason)));
                return true;
            }
            if writer_blocked
                || ((backed_up || self.config_unresolved.is_some())
                    && injection.wait.rejects_backlog())
            {
                let _ = injection.reply.send(Err(Refusal::BackedUp));
                return true;
            }
            let observed_at = self.sample();
            let revision = super::harness::session_effect(
                &injection.inlet,
                &ArrivalOrigin::ExternalInject {
                    origin: injection.origin.clone(),
                },
            )
            .and_then(|id| {
                self.retiring
                    .iter()
                    .find(|old| old.behavior.incarnation.generations() == id.generations())
            })
            .map_or(self.revision, |old| old.revision);
            let (index, at) = match self.issuer.arrival(now, std::iter::empty(), revision) {
                Ok(issued) => issued,
                Err(error) => {
                    let _ = injection
                        .reply
                        .send(Err(Refusal::Rejected(InjectionFailure::Issue(error))));
                    return true;
                }
            };
            let candidate = EventArrivalCommit::new(
                self.actor.clone(),
                injection.inlet.clone(),
                index,
                at,
                ArrivalOrigin::ExternalInject {
                    origin: injection.origin.clone(),
                },
                Box::new([]),
                injection.payload.clone(),
                observed_at,
            );
            let answer = journal.submit_event(candidate);
            self.flying = Some(InFlight {
                pending: Pending::Injection {
                    inlet: injection.inlet,
                    payload: injection.payload,
                    origin: injection.origin,
                    reply: injection.reply,
                },
                parents: Box::new([]),
                revision,
                observed_at,
                answer: FlightAnswer::Ordinary(answer),
            });
            return true;
        }
        let quiet = self.quiet();
        let wire_open = self.wire_open();
        let worker_writable = !self.worker_backpressure();
        let turn_revision = self.turn_revision;
        let behavior = &self.behavior;
        let retiring = &self.retiring;
        let next = self.inlets.next_to_record(turn_revision, |delivery| {
            quiet
                && ((wire_open && worker_writable) || delivery.inlet.as_str() == "_config")
                && Self::for_revision(
                    behavior,
                    retiring,
                    delivery.event.stamp().revision(),
                    &delivery.inlet,
                )
                .accepts(&delivery.inlet)
        });
        self.admit_unrecorded(false);
        let Some(delivery) = next else {
            return false;
        };
        self.observe_pressure(&delivery.edge, false);
        let observed_at = self.sample();
        let sender = delivery.event.stamp().clone();
        let revision = delivery.event.stamp().revision();
        let (index, at) = match self.issuer.arrival(now, std::iter::once(&sender), revision) {
            Ok(issued) => issued,
            Err(error) => {
                self.poison(EndReason::Issue(error));
                return false;
            }
        };
        let parents: Box<[Stamp<ActorId>]> = delivery
            .event
            .causality()
            .parents()
            .iter()
            .map(circular_core::EventId::stamp)
            .cloned()
            .collect();
        let candidate = EventArrivalCommit::new_encoded(
            self.actor.clone(),
            delivery.inlet.clone(),
            index,
            at,
            ArrivalOrigin::EdgeDelivery {
                edge: delivery.edge.clone(),
                stamp: sender.clone(),
            },
            parents.clone(),
            observed_at,
            Ok(delivery.encoded.clone()),
        )
        .with_body(circular_store::ArrivalBody::emitted(&sender))
        .with_route_edge(Some(delivery.edge.clone()))
        .with_result(delivery.result.clone());
        let answer = journal.submit_event(candidate);
        self.flying = Some(InFlight {
            revision,
            pending: Pending::Wire(delivery),
            parents,
            observed_at,
            answer: FlightAnswer::Ordinary(answer),
        });
        true
    }

    fn fly_timer(
        &mut self,
        now: Tick,
        timer: circular_runtime::EffectId,
        armed: super::effect::Armed,
    ) -> bool {
        let Some(journal) = self.journal() else {
            return false;
        };
        let observed_at = self.sample();
        let (index, at) = match self.issuer.arrival(now, std::iter::empty(), self.revision) {
            Ok(issued) => issued,
            Err(error) => {
                self.poison(EndReason::Issue(error));
                return false;
            }
        };
        let candidate = EventArrivalCommit::new(
            self.actor.clone(),
            timer_inlet(),
            index,
            at,
            ArrivalOrigin::TimerFire {
                timer: timer.clone(),
            },
            Box::new([]),
            super::turn::correlation_payload(armed.correlation),
            observed_at,
        );
        let answer = journal.submit_event(candidate);
        self.flying = Some(InFlight {
            pending: Pending::Timer {
                timer,
                correlation: armed.correlation,
            },
            parents: Box::new([]),
            revision: self.revision,
            observed_at,
            answer: FlightAnswer::Ordinary(answer),
        });
        true
    }

    fn fly_answer(&mut self, now: Tick, answer: super::capability::MemberAnswer) -> bool {
        let Some(journal) = self.journal() else {
            return false;
        };
        let observed_at = self.sample();
        let (index, at) = match self.issuer.arrival(now, [], self.revision) {
            Ok(issued) => issued,
            Err(error) => {
                self.poison(EndReason::Issue(error));
                return false;
            }
        };
        let bytes = match answer.result.encode(circular_core::Ceilings::for_boundary(
            circular_core::Boundary::Journal,
        )) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.poison(EndReason::Column(error.to_string()));
                return false;
            }
        };
        let body =
            circular_core::EncodedPayload::new(circular_core::PayloadVersionTag::FIRST, &bytes);
        let receipt = journal.submit_capability(
            at,
            index,
            circular_runtime::CapabilitySender::System(circular_plan::SystemActor::Edit),
            circular_runtime::CapabilityQuestion::Request(answer.question.clone()),
            circular_runtime::CapabilityRight::Answer,
            answer.correlation,
            body.clone(),
            observed_at,
        );
        self.flying = Some(InFlight {
            pending: Pending::Answer { answer, body },
            parents: Box::new([]),
            revision: self.revision,
            observed_at,
            answer: FlightAnswer::Ordinary(receipt),
        });
        true
    }

    fn fly_outcome(
        &mut self,
        now: Tick,
        outcome: circular_runtime::EffectOutcome<circular_runtime::EffectId>,
    ) -> bool {
        let Some(journal) = self.journal() else {
            return false;
        };
        let progress = self
            .effect_behavior(outcome.correlation())
            .effects
            .as_ref()
            .and_then(|port| port.worker())
            .and_then(|worker| worker.take_failure_progress(outcome.correlation()));
        let outcome = if let Some(progress) = progress {
            let mut records = outcome.failure_progress().to_vec();
            records.extend(progress);
            outcome.with_failure_progress(records)
        } else {
            outcome
        };
        let ticks_per_second = self.time.ticks_per_second();
        let poisoned = self.retiring.iter().any(|old| {
            old.poisoned
                && old.behavior.incarnation.generations() == outcome.correlation().generations()
        });
        let outcome = match self.effect_behavior(outcome.correlation()).effects.as_mut() {
            _ if poisoned => outcome,
            Some(port) => match port.settle_or_retry(outcome, now, ticks_per_second) {
                Some(outcome) => outcome,
                None => return true,
            },
            None => outcome,
        };
        let Some((cause, term)) = self
            .effect_behavior(outcome.correlation())
            .effects
            .as_ref()
            .and_then(|effects| effects.recorded(outcome.correlation()))
        else {
            let body = match circular_runtime::encode_outcome(
                outcome.result(),
                outcome.failure_progress(),
            ) {
                Ok(body) => body,
                Err(error) => {
                    self.poison(EndReason::DeadLetter(format!(
                        "effect body encoding: {error:?}"
                    )));
                    return false;
                }
            };
            let at = match self.issuer.observation(now, self.revision) {
                Ok(at) => at,
                Err(error) => {
                    self.poison(EndReason::Issue(error));
                    return false;
                }
            };
            let record = DeadLetterRecord::new(
                ProductPayload::new(
                    circular_core::GroundShape::try_new(circular_core::Shape::Base(
                        circular_core::BaseShape::Bytes,
                    ))
                    .expect("Bytes is a ground shape"),
                    circular_core::Value::bytes(body),
                ),
                DeadLetterOrigin::new(self.actor.as_actor_id(), None),
                DeadLetterReason::OutcomeUnclaimed,
                at.clone(),
            );
            self.write_dead_letter(&record, at);
            return true;
        };
        let observed_at = self.sample();
        let (revision, parent) = if term
            .as_ref()
            .is_some_and(|term| term.constructor().is_external_entry())
        {
            self.issuer.observe(&cause);
            (cause.revision().max(self.revision), None)
        } else {
            (self.revision, Some(&cause))
        };
        let (index, at) = match self.issuer.arrival(now, parent, revision) {
            Ok(issued) => issued,
            Err(error) => {
                self.poison(EndReason::Issue(error));
                return false;
            }
        };
        let candidate = crate::arrival_commit::EffectArrivalCommit::new(
            self.actor.clone(),
            index,
            at,
            outcome.correlation().clone(),
            cause,
            term,
            outcome.result().clone(),
            observed_at,
        )
        .with_failure_progress(outcome.failure_progress());
        let answer = journal.submit_effect(candidate);
        self.flying = Some(InFlight {
            pending: Pending::Outcome(Box::new(outcome)),
            parents: Box::new([]),
            revision,
            observed_at,
            answer: FlightAnswer::Ordinary(answer),
        });
        true
    }

    async fn on_recorded(
        &mut self,
        answer: Result<ArrivalAnswer, oneshot::error::RecvError>,
    ) -> Next {
        let flying = self
            .flying
            .take()
            .expect("an answer belongs to the flying record");
        let receipt = match answer {
            Ok(Ok(receipt)) => receipt,
            Ok(Err(error)) if self.port.recorder_alive() => {
                if let Pending::Injection { reply, .. } = flying.pending {
                    let _ = reply.send(Err(Refusal::Rejected(InjectionFailure::Recording(error))));
                    return Next::Continue;
                }
                return self.stop(EndReason::Recording(error));
            }
            Ok(Err(error)) => {
                let reason = if matches!(flying.pending, Pending::Injection { .. }) {
                    EndReason::Injection(InjectionFailure::Recording(error))
                } else {
                    EndReason::Recording(error)
                };
                return self.gone(reason);
            }
            Err(_) => return self.gone(EndReason::RecorderGone),
        };
        let needs_mailbox = receipt.needs_mailbox();
        if needs_mailbox && let Err(error) = self.issuer.recorded(receipt.index()) {
            return self.stop(EndReason::Issue(error));
        }
        match flying.pending {
            Pending::Lifecycle(life) => {
                if !needs_mailbox {
                    return self.stop(EndReason::Invariant(
                        "a lifecycle arrival folded into an earlier record".to_owned(),
                    ));
                }
                let edge = circular_plan::EdgeId::outcome(self.actor.clone());
                let payload = super::turn::lifecycle_payload(&life);
                let event = match super::turn::lifecycle_event(
                    self.stream,
                    receipt.at().clone(),
                    payload,
                    &flying.parents,
                ) {
                    Ok(event) => event,
                    Err(error) => return self.stop(EndReason::Lifecycle(error)),
                };
                let stop = matches!(life, Life::Stop(_));
                let control = matches!(life, Life::Pause { .. } | Life::Resume);
                self.resumed
                    .fold(receipt.index(), &life, receipt.observed_at());
                match life {
                    Life::Activate => {
                        self.starts.insert(receipt.index());
                    }
                    Life::Become(Some(incarnation)) => {
                        self.prepared.insert(receipt.index(), incarnation);
                    }
                    Life::Pause { force, consumed } => {
                        self.resumed.consumed(consumed);
                        self.apply_pause(Some(force));
                    }
                    Life::Resume => {
                        self.apply_pause(None);
                        self.start_source();
                    }
                    Life::Become(None) | Life::Stop(_) | Life::Close | Life::Reopen => {}
                }
                let recorded = Recorded {
                    index: receipt.index(),
                    at: receipt.at().clone(),
                    observed_at: receipt.observed_at(),
                    route: None,
                    origin: ArrivalOrigin::EdgeDelivery {
                        edge,
                        stamp: receipt.at().clone(),
                    },
                    inlet: lifecycle_inlet(),
                    revision: flying.revision,
                    event,
                    emission_body: None,
                    result: EnvelopeResult::Ok,
                    outcome: None,
                };
                if stop {
                    self.stopped = Some(recorded);
                } else if !control {
                    self.inlets.recorded(recorded);
                }
            }
            Pending::Outcome(outcome) => {
                if let Some(port) = self.effect_behavior(outcome.correlation()).effects.as_mut() {
                    port.recorded_peer_receive(outcome.correlation());
                }
                if !needs_mailbox {
                    return Next::Continue;
                }
                if let (Some(port), Ok(result)) = (
                    self.effect_behavior(outcome.correlation()).effects.as_mut(),
                    outcome.result(),
                ) {
                    port.recorded_peer_result(result);
                }
                let recorded = super::column::outcome(
                    self.stream,
                    self.actor.clone(),
                    super::column::Outcome {
                        index: receipt.index(),
                        at: receipt.at().clone(),
                        observed_at: receipt.observed_at(),
                        outcome: *outcome,
                    },
                );
                match recorded {
                    Ok(recorded) => self.inlets.recorded(recorded),
                    Err(unreadable) => return self.stop(EndReason::Column(unreadable.reason)),
                }
            }
            Pending::Answer { answer, body } => {
                if !needs_mailbox {
                    return Next::Continue;
                }
                let body = match crate::recorded::RecordedPayload::from_capability(&body) {
                    Ok(body) => body,
                    Err(error) => return self.stop(EndReason::Column(error.code().to_owned())),
                };
                let row = crate::recorded::RecordedArrival::new(
                    self.actor.clone(),
                    receipt.at().clone(),
                    receipt.index(),
                    ArrivalOrigin::Capability {
                        sender: circular_runtime::CapabilitySender::System(
                            circular_plan::SystemActor::Edit,
                        ),
                        life: (),
                        question: circular_runtime::CapabilityQuestion::Request(answer.question),
                        right: circular_runtime::CapabilityRight::Answer,
                        correlation: answer.correlation,
                    },
                    outcome_inlet(),
                    body,
                    receipt.observed_at(),
                );
                match super::column::recorded(self.stream, &row) {
                    Ok(recorded) => self.inlets.recorded(recorded),
                    Err(error) => return self.stop(EndReason::Column(error.reason)),
                }
            }
            Pending::Timer { timer, correlation } => {
                if !needs_mailbox {
                    return Next::Continue;
                }
                let recorded = super::column::timer_fire(
                    self.stream,
                    receipt.index(),
                    receipt.at().clone(),
                    receipt.observed_at(),
                    timer,
                    super::turn::correlation_payload(correlation),
                );
                match recorded {
                    Ok(recorded) => self.inlets.recorded(recorded),
                    Err(unreadable) => return self.stop(EndReason::Column(unreadable.reason)),
                }
            }
            Pending::Wire(delivery) => {
                if !needs_mailbox {
                    self.inlets.folded(&delivery.edge);
                    return Next::Continue;
                }
                let origin: InputOrigin = ArrivalOrigin::EdgeDelivery {
                    edge: delivery.edge.clone(),
                    stamp: delivery.event.stamp().clone(),
                };
                self.inlets.recorded(Recorded {
                    index: receipt.index(),
                    at: receipt.at().clone(),
                    observed_at: receipt.observed_at(),
                    route: Some(delivery.edge),
                    origin,
                    inlet: delivery.inlet,
                    revision: flying.revision,
                    event: delivery.event,
                    emission_body: Some(delivery.encoded),
                    result: delivery.result,
                    outcome: None,
                });
            }
            Pending::Injection {
                inlet,
                payload,
                origin,
                reply,
            } => {
                if !needs_mailbox {
                    let _ = reply.send(Ok(false));
                    return Next::Continue;
                }
                if self.behavior.actor_type == circular_core::ActorType::File {
                    self.listener_positions.recorded(
                        &inlet,
                        &ArrivalOrigin::ExternalInject {
                            origin: origin.clone(),
                        },
                    );
                }
                let event = match circular_core::admit(
                    self.stream,
                    circular_core::Emission::from_runtime(
                        circular_core::emit(payload),
                        circular_core::Causality::Source,
                        None,
                    ),
                    receipt.at().clone(),
                ) {
                    Ok(event) => event,
                    Err(error) => return self.stop(EndReason::Event(error)),
                };
                self.inlets.recorded(Recorded {
                    index: receipt.index(),
                    at: receipt.at().clone(),
                    observed_at: receipt.observed_at(),
                    route: None,
                    origin: ArrivalOrigin::ExternalInject { origin },
                    inlet,
                    revision: flying.revision,
                    event,
                    emission_body: None,
                    result: EnvelopeResult::Ok,
                    outcome: None,
                });
                let _ = reply.send(Ok(true));
            }
        }
        let _ = flying.parents;
        let _ = flying.observed_at;
        Next::Continue
    }

    async fn handle(&mut self, message: Message) -> Result<Next, (Exit, Option<Message>)> {
        if let Some(exit) = self.door.ending() {
            return Err((exit, Some(message)));
        }
        self.dispose(message, None)
            .await
            .map_err(|exit| (exit, None))
    }

    fn input_closure(&self) -> Option<Closure> {
        self.door
            .reason()
            .or_else(|| self.latest_flags.pause().then_some(Closure::Pause))
    }

    /// One message policy serves running turns and the exiting life.
    async fn dispose(
        &mut self,
        message: Message,
        exiting: Option<&mut ExitMessages>,
    ) -> Result<Next, Exit> {
        match message {
            Message::Settled(outcome) => self.outcomes.push_back(*outcome),
            Message::MemberAnswer(answer) => self.answers.push_back(answer),
            Message::ApprovalUnavailable(reason) => {
                return Ok(self.stop(EndReason::ApprovalLedger(reason)));
            }
            Message::Refused(refused) => match exiting {
                Some(messages) => messages.refused.push(*refused),
                None => self.refused(*refused),
            },
            Message::Fell(failure) => match exiting {
                Some(messages) => messages.fallen.push(failure),
                None => self.fell(failure),
            },
            Message::CellStood(stood) => {
                if exiting.is_none() {
                    self.cell_stood(*stood);
                }
            }
            Message::Depths(reply) => {
                if exiting.is_none() {
                    reply.answer(self.inlets.depths());
                }
            }
            Message::Wire(question, reply) => {
                if exiting.is_none() {
                    reply.answer(self.inlets.asked_wire(&question).map(|wire| wire.cloned()));
                }
            }
            Message::LatestReceived(reply) => {
                if exiting.is_none() {
                    reply.answer(self.inlets.latest());
                }
            }
            Message::TypeKeys(bytes, reply) => {
                use circular_protocol::rejection_code::RejectionReason;
                if let Some(reason) = self.input_closure() {
                    reply.answer(Err(reason.rejection()));
                } else if exiting.is_some() {
                    reply.answer(Err(RejectionReason::EndedBeforeAnswering));
                } else if let Some(port) = &self.behavior.effects {
                    port.type_keys(bytes, reply);
                } else {
                    reply.answer(Err(RejectionReason::InputNotAccepted));
                }
            }
            Message::ResizeTerminal { cols, rows, reply } => {
                use circular_protocol::rejection_code::RejectionReason;
                let result = if exiting.is_some() {
                    Err(RejectionReason::EndedBeforeAnswering)
                } else if let Some(port) = &self.behavior.effects {
                    port.resize_terminal(cols, rows)
                } else {
                    Err(RejectionReason::InputNotAccepted)
                };
                reply.answer(result);
            }
            Message::SessionSignal(subscriber) => {
                if exiting.is_none()
                    && let Some(port) = self.behavior.effects.as_ref()
                {
                    port.subscribe_signal(subscriber);
                }
            }
            Message::Deliver(delivery) => {
                if let Some(messages) = exiting {
                    messages.deliveries.push(delivery);
                    return Ok(Next::Continue);
                }
                let Some(now) = self.time.query_tick().await else {
                    return Ok(self.gone(EndReason::TimeActor(TimeActorError::Unavailable)));
                };
                self.now = now;
                let edge = delivery.edge.clone();
                match self
                    .inlets
                    .receive(delivery, now, self.time.ticks_per_second())
                {
                    Received::Admitted => self.observe_pressure(&edge, false),
                    Received::Held => {
                        self.admit_held();
                        self.observe_pressure(&edge, false);
                    }
                    Received::Shed(delivery) => {
                        self.shed(*delivery, DeadLetterReason::Capacity);
                        self.observe_pressure(&edge, true);
                    }
                    Received::Unknown(delivery) => {
                        return Ok(self.stop(EndReason::Invariant(format!(
                            "delivery on a wire not connected to this actor: {:?}",
                            delivery.edge
                        ))));
                    }
                }
            }
            Message::Inject(injection) => self.injections.push_back(injection),
            Message::Inlets(share) => {
                if exiting.is_none() || self.door.reason() == Some(Closure::Stop) {
                    self.inlets.install(share.revision, &share.inlets);
                    if let (Some(plane), Some(proto)) =
                        (self.cells.as_mut(), share.prototype.as_ref())
                    {
                        plane.install_targets(share.revision, proto);
                    }
                }
            }
            Message::Share(mut share, mut incarnation) => {
                if exiting.is_some() && self.door.reason() != Some(Closure::Stop) {
                    return Ok(Next::Continue);
                }
                if self.cells.is_none()
                    && let Some(hand) = incarnation
                        .as_mut()
                        .and_then(|incarnation| incarnation.cells.take())
                {
                    self.cells = Some(Box::new(CellPlane {
                        restore_after: None,
                        hand,
                        prototype: None,
                        targets: BTreeMap::new(),
                        staged: std::collections::BTreeMap::new(),
                        prototypes: std::collections::BTreeMap::new(),
                        lifecycle: Default::default(),
                        recorded: Default::default(),
                        declarations: std::collections::BTreeMap::new(),
                        wires: std::collections::BTreeMap::new(),
                        pending: std::collections::BTreeMap::new(),
                    }));
                }
                let revision = share.revision;
                let causes = share.take_rebind_causes();
                self.install(*share);
                self.lifecycle.become_at(revision, incarnation, causes);
            }
            Message::Control(Control::Retire) => {
                if exiting.is_none() {
                    return Err(Exit::Retire);
                }
            }
            Message::Control(Control::Stop) => {
                if exiting.is_none() {
                    return Err(Exit::Stop);
                }
            }
            Message::Control(Control::Pause { force }) => {
                if exiting.is_none() {
                    return Ok(self.record_pause(Some(force)).await);
                }
            }
            Message::Control(Control::Resume) => {
                if exiting.is_none() {
                    return Ok(self.record_pause(None).await);
                }
            }
            Message::Control(Control::Harness { harness, executor }) => {
                if exiting.is_none() {
                    self.rebind(&harness, executor.as_ref()).await;
                }
            }
            Message::Control(Control::Terminal { terminal, binding }) => {
                if exiting.is_none() {
                    self.rebind_terminal(&terminal, binding.as_ref()).await;
                }
            }
            Message::Control(Control::ReleaseHarnessWaits) => {
                if exiting.is_none() {
                    self.release_harness_waits().await;
                }
            }
        }
        Ok(Next::Continue)
    }

    async fn rebind(
        &mut self,
        harness: &circular_runtime::AgentHarnessName,
        executor: Option<&crate::execution_profile::HarnessBinding>,
    ) {
        let queued = self
            .lifecycle
            .0
            .iter_mut()
            .filter_map(|((_, life), _)| match life {
                Life::Become(Some(incarnation)) => Some(&mut incarnation.behavior),
                _ => None,
            });
        let flying = self
            .flying
            .iter_mut()
            .filter_map(|flying| match &mut flying.pending {
                Pending::Lifecycle(Life::Become(Some(incarnation))) => {
                    Some(&mut incarnation.behavior)
                }
                _ => None,
            });
        let prepared = self
            .prepared
            .values_mut()
            .map(|incarnation| &mut incarnation.behavior);
        let closing = self
            .closing
            .iter_mut()
            .filter_map(|closing| closing.next.as_mut().map(|(behavior, _)| behavior.as_mut()));
        let mut rebound_current = false;
        for (index, behavior) in std::iter::once(&mut self.behavior)
            .chain(self.retiring.iter_mut().map(|old| &mut old.behavior))
            .chain(queued)
            .chain(flying)
            .chain(prepared)
            .chain(closing)
            .enumerate()
        {
            if let Some(execution) = &mut behavior.execution {
                *execution = Arc::new(
                    (**execution)
                        .clone()
                        .with_agent_binding(harness.clone(), executor.cloned()),
                );
            }
            if let Some(port) = &mut behavior.effects {
                let changed = port.rebind(
                    harness,
                    executor,
                    behavior
                        .execution
                        .as_deref()
                        .expect("an effect port has execution assembly"),
                );
                if index == 0 && changed {
                    rebound_current = true;
                }
            }
        }
        if rebound_current {
            self.request_endpoint_reopen();
        }
        if let Some(now) = self.time.query_tick().await {
            self.now = now;
        }
        self.harness_health(false);
    }

    fn endpoint_unbound(&self) -> bool {
        self.behavior.waiting().is_some_and(|(reason, _)| {
            reason.code == circular_protocol::actor_events::ActorHealthReasonCode::EndpointUnbound
        })
    }

    fn request_endpoint_reopen(&mut self) {
        self.pending_endpoint_reopen = self
            .behavior
            .effects
            .as_ref()
            .is_some_and(|port| port.awaiting());
        self.queue_endpoint_reopen();
    }

    fn queue_endpoint_reopen(&mut self) {
        if self.poisoned || self.closing.is_some() {
            self.pending_endpoint_reopen = false;
            return;
        }
        if !self.endpoint_unbound() {
            self.pending_endpoint_reopen |= !self.outcomes.is_empty()
                || self
                    .flying
                    .as_ref()
                    .is_some_and(|flight| matches!(flight.pending, Pending::Outcome(_)))
                || self.inlets.has_unconsumed_outcome();
            return;
        }
        self.pending_endpoint_reopen = false;
        let already_queued =
            self.lifecycle
                .0
                .iter()
                .any(|((_, life), _)| matches!(life, Life::Reopen))
                || self.flying.as_ref().is_some_and(|flying| {
                    matches!(flying.pending, Pending::Lifecycle(Life::Reopen))
                })
                || self.inlets.has_queued_reopen();
        if !already_queued {
            self.lifecycle.push_back((self.revision, Life::Reopen));
        }
    }

    async fn rebind_terminal(
        &mut self,
        terminal: &circular_runtime::AgentTerminalName,
        binding: Option<&crate::harness_session::TerminalBinding>,
    ) {
        let queued = self
            .lifecycle
            .0
            .iter_mut()
            .filter_map(|((_, life), _)| match life {
                Life::Become(Some(incarnation)) => Some(&mut incarnation.behavior),
                _ => None,
            });
        let flying = self
            .flying
            .iter_mut()
            .filter_map(|flying| match &mut flying.pending {
                Pending::Lifecycle(Life::Become(Some(incarnation))) => {
                    Some(&mut incarnation.behavior)
                }
                _ => None,
            });
        let prepared = self
            .prepared
            .values_mut()
            .map(|incarnation| &mut incarnation.behavior);
        let closing = self
            .closing
            .iter_mut()
            .filter_map(|closing| closing.next.as_mut().map(|(behavior, _)| behavior.as_mut()));
        for behavior in std::iter::once(&mut self.behavior)
            .chain(self.retiring.iter_mut().map(|old| &mut old.behavior))
            .chain(queued)
            .chain(flying)
            .chain(prepared)
            .chain(closing)
        {
            if let Some(execution) = &mut behavior.execution {
                *execution = Arc::new(
                    (**execution)
                        .clone()
                        .with_terminal_binding(terminal.clone(), binding.cloned()),
                );
            }
            if let (Some(port), Some(execution)) =
                (&mut behavior.effects, behavior.execution.as_deref())
            {
                let adjusted = execution.terminal_binding(terminal);
                port.rebind_terminal(terminal, adjusted.as_ref());
            } else if let Some(port) = &mut behavior.effects {
                port.rebind_terminal(terminal, binding);
            }
        }
        if let Some(now) = self.time.query_tick().await {
            self.now = now;
        }
        self.harness_health(false);
    }

    async fn release_harness_waits(&mut self) {
        let queued = self
            .lifecycle
            .0
            .iter_mut()
            .filter_map(|((_, life), _)| match life {
                Life::Become(Some(incarnation)) => Some(&mut incarnation.behavior),
                _ => None,
            });
        let flying = self
            .flying
            .iter_mut()
            .filter_map(|flying| match &mut flying.pending {
                Pending::Lifecycle(Life::Become(Some(incarnation))) => {
                    Some(&mut incarnation.behavior)
                }
                _ => None,
            });
        let prepared = self
            .prepared
            .values_mut()
            .map(|incarnation| &mut incarnation.behavior);
        let closing = self
            .closing
            .iter_mut()
            .filter_map(|closing| closing.next.as_mut().map(|(behavior, _)| behavior.as_mut()));
        let mut peer_ready = false;
        for (index, behavior) in std::iter::once(&mut self.behavior)
            .chain(self.retiring.iter_mut().map(|old| &mut old.behavior))
            .chain(queued)
            .chain(flying)
            .chain(prepared)
            .chain(closing)
            .enumerate()
        {
            if let (Some(port), Some(execution)) =
                (&mut behavior.effects, behavior.execution.as_deref())
            {
                let ready = port.release_waiting_harnesses(execution);
                if index == 0 && ready {
                    peer_ready = true;
                }
            }
        }
        if peer_ready {
            self.request_endpoint_reopen();
        }
        if let Some(now) = self.time.query_tick().await {
            self.now = now;
        }
        self.harness_health(false);
    }

    fn health_condition(&self) -> Option<(ActorHealthReason, RecordedInstant)> {
        if let Some(condition) = &self.config_unresolved {
            return Some(condition.clone());
        }
        if let Some((wait, at)) = self
            .behaviors()
            .filter_map(|behavior| behavior.effects.as_ref()?.harness_wait())
            .min_by_key(|(_, at)| *at)
        {
            return Some((wait.reason(), at));
        }
        let own = self.behavior.waiting();
        if own
            .as_ref()
            .is_some_and(|(reason, _)| reason.code != ActorHealthReasonCode::EditPending)
        {
            return own;
        }
        own.map(|(_, at)| at)
            .into_iter()
            .chain(
                self.behaviors()
                    .filter_map(|behavior| behavior.effects.as_ref()?.edit_pending()),
            )
            .min()
            .map(|at| {
                (
                    ActorHealthReason {
                        code: ActorHealthReasonCode::EditPending,
                        detail: circular_core::Value::Null,
                    },
                    at,
                )
            })
    }

    fn harness_health(&mut self, restated: bool) {
        if self.poisoned {
            return;
        }
        if !self.behaviors().any(|behavior| {
            behavior
                .effects
                .as_ref()
                .is_some_and(|port| port.harness().is_some())
        }) {
            return;
        }
        let waiting = self.health_condition();
        let changed = self.health.set_condition(waiting);
        if changed || restated {
            let entries = self.health.waiting(restated, self.sample());
            self.write_health(entries);
        }
    }

    fn install(&mut self, share: Share) {
        self.staged_material.insert(
            share.revision,
            super::share::Material::Exact(share.material),
        );
        self.revision = share.revision;
        self.latest_flags = share.declaration.flags();
        self.staged_flags
            .insert(share.revision, share.declaration.flags());
        self.inlets.install(share.revision, &share.inlets);
        self.staged
            .entry(share.revision)
            .or_default()
            .push_back(share.outlets);
        if let Some(plane) = self.cells.as_mut() {
            if let Some(prototype) = share.prototype {
                plane.install_targets(share.revision, &prototype);
                plane.staged.insert(share.revision, prototype);
            }
            plane.declarations.insert(share.revision, share.declaration);
        }
    }

    async fn turn(&mut self, arrival: Recorded) -> Next {
        self.inlets.record_edge_arrival(&arrival);
        #[cfg(test)]
        if !self.port.is_live() {
            self.replayed_turns += 1;
        }
        let boundary = arrival.index.next().map(|next| (next, arrival.at.clone()));
        let observed_at = arrival.observed_at;
        let life = match super::turn::lifecycle(&arrival.inlet, arrival.event.payload().value()) {
            Ok(life) => life,
            Err(reason) => return self.stop(EndReason::Lifecycle(reason)),
        };
        let stop = matches!(life, Some(Life::Close));
        if !stop {
            self.health.arrived(observed_at);
        }
        if !is_lifecycle(&arrival.inlet)
            && arrival.outcome.is_none()
            && !matches!(arrival.origin, ArrivalOrigin::Capability { .. })
        {
            self.tally(&arrival);
        }
        if !self.port.is_live() {
            self.retiring.retain(|old| {
                !self.terminated.iter().any(|(at, generation)| {
                    *at < arrival.at.hlc()
                        && old
                            .behavior
                            .incarnation
                            .generations()
                            .last()
                            .is_some_and(|g| g.get() == *generation)
                })
            });
        }
        let session = super::harness::session_effect(&arrival.inlet, &arrival.origin);
        let selected = (!is_lifecycle(&arrival.inlet)
            && arrival.inlet.as_str() != "_config"
            && !matches!(arrival.origin, ArrivalOrigin::Capability { .. }))
        .then(|| {
            self.retiring
                .iter()
                .position(|old| match (&arrival.outcome, &arrival.origin) {
                    (Some(outcome), _) => {
                        old.behavior.incarnation.generations()
                            == outcome.correlation().generations()
                    }
                    (_, ArrivalOrigin::TimerFire { timer }) => {
                        old.behavior.incarnation.generations() == timer.generations()
                    }
                    _ if session.is_some() => {
                        old.behavior.incarnation.generations()
                            == session.as_ref().unwrap().generations()
                    }
                    _ => {
                        !old.poisoned
                            && arrival.revision < old.replaced
                            && old.behavior.accepts(&arrival.inlet)
                    }
                })
        })
        .flatten();
        if let Some(index) = selected {
            self.exchange(index);
        }
        let adopting = selected.map(|index| (index, arrival.clone()));
        let check_reopen =
            selected.is_none() && arrival.outcome.is_some() && self.pending_endpoint_reopen;
        let mut next = self.turn_inner(arrival).await;
        if check_reopen && self.pending_endpoint_reopen {
            self.pending_endpoint_reopen = false;
            self.queue_endpoint_reopen();
        }
        if let Some((index, arrival)) = adopting {
            self.exchange(index);
            let old = &mut self.retiring[index];
            if hand_over(
                &mut old.behavior,
                old.poisoned,
                &mut self.behavior,
                self.poisoned,
            ) && matches!(next, Next::Continue)
            {
                next = self.adopted(&arrival).await;
            }
        }
        if let Next::Stop = self.prune().await {
            return Next::Stop;
        }
        if !stop && !self.poisoned {
            let condition = self.health_condition();
            self.health.set_condition(condition);
            let entries = self.health.turn_end();
            self.write_health(entries);
        }
        if matches!(next, Next::Continue) {
            self.last_turn = boundary;
            if !stop
                && self
                    .last_turn
                    .as_ref()
                    .is_some_and(|(index, _)| index.get() % super::snapshot::EVERY == 0)
            {
                self.settle().await;
                if self.fault.is_some() {
                    return Next::Stop;
                }
                self.snapshot(false).await;
            }
        }
        next
    }

    async fn turn_inner(&mut self, mut arrival: Recorded) -> Next {
        if arrival.inlet.as_str() == "_config" {
            return self.config_turn(arrival).await;
        }
        if let ArrivalOrigin::TimerFire { timer } = &arrival.origin {
            self.behavior.timers.fired(timer);
        }
        if self.poisoned && !is_lifecycle(&arrival.inlet) {
            if let Some(outcome) = &arrival.outcome {
                self.health.settled(outcome.correlation());
                if let Some(port) = self.behavior.effects.as_mut() {
                    port.settle(outcome);
                }
            }
            self.poisoned_arrival(&arrival);
            return Next::Continue;
        }
        if let Some(outcome) = arrival.outcome.take() {
            return self.outcome_turn(arrival, &outcome).await;
        }
        if let ArrivalOrigin::Capability {
            question: circular_runtime::CapabilityQuestion::Request(question),
            ..
        } = &arrival.origin
        {
            let result = match circular_protocol::declaration_payload::CommandResult::from_value(
                arrival.event.payload().value().clone(),
            ) {
                Ok(result) => result,
                Err(error) => return self.stop(EndReason::Column(error.to_string())),
            };
            self.gate = gate_of(self.flags);
            return match self.behavior.on_answer(
                question,
                &result,
                arrival.index,
                arrival.observed_at,
            ) {
                Hooked::Effects(effects) => {
                    let occasion =
                        circular_runtime::EffectOccasion::Delivery(None, arrival.at.clone());
                    self.apply_effects_issuing(&arrival, effects, occasion)
                        .await
                        .0
                }
                Hooked::Panicked => {
                    self.poisoned_health(arrival.observed_at);
                    self.poisoned_arrival(&arrival);
                    Next::Continue
                }
            };
        }
        let runtime_session_inlet = self.behavior.actor_type == circular_core::ActorType::Agent
            && arrival.inlet == circular_actors::AGENT_SESSION_INLET.id();
        if runtime_session_inlet
            && let ArrivalOrigin::ExternalInject { .. } = &arrival.origin
            && !super::harness::session_effect(&arrival.inlet, &arrival.origin).is_some_and(|id| {
                self.behavior
                    .effects
                    .as_ref()
                    .is_some_and(|port| port.knows(&id))
            })
        {
            self.dead_letter(DeadLetterRecord::new(
                arrival.event.payload().clone(),
                DeadLetterOrigin::new(self.actor.as_actor_id(), Some(arrival.inlet.clone())),
                DeadLetterReason::OutcomeUnclaimed,
                arrival.at.clone(),
            ));
            return Next::Continue;
        }
        if is_lifecycle(&arrival.inlet) {
            let life = match super::turn::lifecycle(&arrival.inlet, arrival.event.payload().value())
            {
                Ok(Some(Life::Close)) => return self.close_behaviors(&arrival).await,
                Ok(Some(Life::Reopen)) => {
                    if self.poisoned || self.closing.is_some() || !self.endpoint_unbound() {
                        return Next::Continue;
                    }
                    return self
                        .lifecycle_effects(&arrival, ActorLifecycle::Opened)
                        .await
                        .0;
                }
                Ok(Some(life @ (Life::Activate | Life::Become(_)))) => life,
                Ok(_) => return Next::Continue,
                Err(reason) => return self.stop(EndReason::Lifecycle(reason)),
            };
            let revision = arrival.at.revision();
            let next = self.lifecycle_turn(arrival, life).await;
            if matches!(next, Next::Continue)
                && self.port.is_live()
                && let Some(plane) = self.cells.as_mut()
                && plane.restore_after.is_some_and(|after| revision >= after)
            {
                plane.restore_after = None;
                self.request_restored_cells();
            }
            return next;
        }
        let elements = match &arrival.route {
            Some(edge) => match self.inlets.wire(edge, arrival.revision) {
                Some(wire) => {
                    let elements = preprocess(wire, &arrival);
                    if matches!(elements.as_slice(), [Element::Suppressed { .. }])
                        && !wire.shape.program.steps().iter().any(|step| {
                            matches!(
                                step.as_ref(),
                                crate::inlet_preprocess::CompiledStep::Flatten(_)
                            )
                        })
                    {
                        return Next::Continue;
                    }
                    elements
                }
                None => {
                    return self.stop(EndReason::Invariant(format!(
                        "recorded arrival on a wire no longer connected to this actor: {edge:?}"
                    )));
                }
            },
            None => vec![Element::Input(
                arrival.event.payload().clone(),
                arrival.result.clone(),
            )],
        };
        let mut inputs = Vec::with_capacity(elements.len());
        for element in elements {
            match element {
                Element::Suppressed { .. } => {}
                Element::Input(payload, result) => inputs.push((payload, result)),
                Element::Failed {
                    subject,
                    cause,
                    point,
                } => {
                    let record = DeadLetterRecord::new(
                        subject,
                        DeadLetterOrigin::new(
                            self.actor.as_actor_id(),
                            Some(arrival.inlet.clone()),
                        ),
                        DeadLetterReason::Processing(cause),
                        arrival.at.clone(),
                    )
                    .with_failure_point(point);
                    self.dead_letter(record);
                }
            }
        }
        if !inputs.is_empty() && super::inlet::received(&arrival.origin) {
            self.inlets.latest_received = Some(arrival.index);
        }
        let mut ordinal = 0;
        if inputs.iter().any(|(payload, _)| {
            self.retiring
                .iter()
                .any(|old| old.behavior.owns_pending_reply(&arrival.inlet, payload))
        }) {
            for input in inputs {
                if self
                    .behaviors()
                    .filter(|behavior| behavior.owns_pending_reply(&arrival.inlet, &input.0))
                    .count()
                    > 1
                {
                    self.dead_letter(DeadLetterRecord::new(
                        input.0,
                        DeadLetterOrigin::new(
                            self.actor.as_actor_id(),
                            Some(arrival.inlet.clone()),
                        ),
                        DeadLetterReason::Processing(
                            circular_runtime::ProcessingCause::DomainRejected,
                        ),
                        arrival.at.clone(),
                    ));
                    continue;
                }
                let selected = (!self.behavior.owns_pending_reply(&arrival.inlet, &input.0))
                    .then(|| {
                        self.retiring.iter().position(|old| {
                            old.behavior.owns_pending_reply(&arrival.inlet, &input.0)
                        })
                    })
                    .flatten();
                if let Some(index) = selected {
                    self.exchange(index);
                }
                let next = self.input_turn(&arrival, vec![input], &mut ordinal).await;
                if let Some(index) = selected {
                    self.exchange(index);
                }
                if let Next::Stop = next {
                    return Next::Stop;
                }
            }
            return Next::Continue;
        }
        self.input_turn(&arrival, inputs, &mut ordinal).await
    }

    async fn input_turn(
        &mut self,
        arrival: &Recorded,
        inputs: Vec<(ProductPayload, circular_runtime::EnvelopeResult)>,
        ordinal: &mut u64,
    ) -> Next {
        if self.poisoned {
            self.poisoned_arrival(arrival);
            return Next::Continue;
        }
        let bypass = circular_actors::bypass_ports(self.behavior.actor_type);
        let decision = match circular_runtime::decide_input_flags(self.flags, bypass.is_some()) {
            Ok(decision) => decision,
            Err(error) => {
                self.poison(EndReason::InputFlags(error));
                return Next::Stop;
            }
        };
        self.gate = match decision {
            circular_runtime::InputFlagDecision::Invoke { emissions }
            | circular_runtime::InputFlagDecision::Bypass {
                passthrough: emissions,
            } => emissions,
            circular_runtime::InputFlagDecision::Paused => gate_of(self.flags),
        };
        if let (circular_runtime::InputFlagDecision::Bypass { .. }, Some((inlet, outlet))) =
            (decision, &bypass)
            && &arrival.inlet == inlet
        {
            for (payload, result) in inputs {
                if let Next::Stop = self.emit(&arrival, outlet, payload, &result) {
                    return Next::Stop;
                }
            }
            return Next::Continue;
        }
        let origin: InputOrigin = arrival.origin.clone();
        let effects = match self.behavior.on_arrival(&arrival, &origin, inputs) {
            Hooked::Effects(effects) => effects,
            Hooked::Panicked => {
                self.poisoned_health(arrival.observed_at);
                self.poisoned_arrival(&arrival);
                return Next::Continue;
            }
        };
        let occasion = circular_runtime::EffectOccasion::Delivery(
            arrival.route.clone(),
            arrival.event.stamp().clone(),
        );
        self.apply_effects(arrival, effects, occasion, ordinal)
            .await
    }

    async fn outcome_turn(
        &mut self,
        arrival: Recorded,
        outcome: &circular_runtime::EffectOutcome<circular_runtime::EffectId>,
    ) -> Next {
        if !self
            .behavior
            .effects
            .as_ref()
            .is_some_and(|port| port.knows(outcome.correlation()))
        {
            return Next::Continue;
        }
        if self
            .behavior
            .effects
            .as_ref()
            .is_some_and(|port| port.is_request(outcome.correlation()))
        {
            return self.decision_turn(outcome);
        }
        self.health.settled(outcome.correlation());
        let live = self.port.is_live();
        if let Some(port) = self.behavior.effects.as_mut() {
            let interrupted = port.session_ended(outcome.correlation(), live);
            if let Some(closing) = self.closing.as_mut() {
                closing.effects.extend(interrupted);
            }
        }
        self.gate = gate_of(self.flags);
        let next = match self
            .behavior
            .on_outcome(outcome, arrival.index, arrival.observed_at)
        {
            Hooked::Effects(effects) => {
                let occasion = circular_runtime::EffectOccasion::Delivery(
                    Some(circular_plan::EdgeId::outcome(self.actor.clone())),
                    arrival.at.clone(),
                );
                let (next, issued) = self
                    .apply_effects_issuing(&arrival, effects, occasion)
                    .await;
                if let Some(closing) = self.closing.as_mut() {
                    closing.effects.extend(issued);
                }
                next
            }
            Hooked::Panicked => {
                self.poisoned_health(arrival.observed_at);
                self.poisoned_arrival(&arrival);
                Next::Continue
            }
        };
        if let Some(effects) = self.behavior.effects.as_mut() {
            effects.settle(outcome);
        }
        if let Next::Stop = next {
            return Next::Stop;
        }
        self.closed(arrival, outcome.correlation()).await
    }

    /// Closing has one terminal judgement for replacement and retirement. A
    /// resource failure is terminal even if other close effects cannot finish.
    /// The actor records that failure in its outcome turn before this judgement.
    fn close_status(
        behavior: &super::turn::Behavior,
        effects: &[circular_runtime::EffectId],
    ) -> Result<bool, circular_runtime::EffectFailure> {
        behavior
            .actor
            .as_ref()
            .map_or(Ok(true), circular_runtime::EditableActor::close_status)
            .map(|released| released && effects.is_empty())
    }

    async fn closed(&mut self, arrival: Recorded, id: &circular_runtime::EffectId) -> Next {
        let Some(closing) = self.closing.as_mut() else {
            return Next::Continue;
        };
        closing.effects.retain(|effect| effect != id);
        if matches!(
            Self::close_status(&self.behavior, &closing.effects),
            Ok(false)
        ) {
            return Next::Continue;
        }
        let Some(Closing { next, revision, .. }) = self.closing.take() else {
            return Next::Continue;
        };
        let Some((next, sequence)) = next else {
            return Next::Continue;
        };
        if self
            .stand(*next, true, revision, sequence.get())
            .await
            .is_err()
        {
            return Next::Stop;
        }
        self.opened(arrival, true).await
    }

    fn decision_turn(
        &mut self,
        outcome: &circular_runtime::EffectOutcome<circular_runtime::EffectId>,
    ) -> Next {
        let live = self.port.is_live();
        let request = outcome.correlation().clone();
        let decision = match outcome.result() {
            Ok(circular_runtime::OutcomePayload::Approval(decision)) => Ok(decision.clone()),
            Ok(_) => Err(circular_runtime::EffectFailure::InterpreterFault(
                circular_runtime::InterpreterFault::InvalidInput,
            )),
            Err(failure) => Err(failure.clone()),
        };
        let Some(port) = self.behavior.effects.as_mut() else {
            return Next::Continue;
        };
        match port.decided(&request, decision, live) {
            Some(super::effect::Decided::Approved { standing }) => {
                if let Some(target) = standing {
                    self.health.settled(&target);
                }
                if let Some(journal) = self.journal() {
                    self.writes
                        .push_back(PendingWrite::ordinary(journal.submit_approval(
                            crate::product_arrival_journal::ApprovalMutation::Settle(
                                request,
                                circular_store::ApprovalTerminal::Consumed,
                            ),
                        )));
                }
                Next::Continue
            }
            Some(super::effect::Decided::Failed(failed)) => {
                if live {
                    self.outcomes.push_back(failed);
                }
                Next::Continue
            }
            None => Next::Continue,
        }
    }

    fn open_approval(
        &mut self,
        arrival: &Recorded,
        request: circular_runtime::EffectId,
        spec: circular_runtime::ApprovalSpec,
        target_term: circular_runtime::EffectTerm,
    ) -> Result<(), EndReason> {
        let body = crate::restart_custody_codec::encode_approval_body(
            &crate::restart_custody_codec::ProductRestoreNestedCodec,
            &crate::restart_custody_codec::ApprovalRestoreBody {
                actor: self.actor.as_actor_id(),
                request_term: circular_runtime::EffectTerm::RequestApproval(spec),
                target: crate::restart_custody_codec::ApprovalTarget::Effect(target_term),
                cause: (arrival.index, arrival.at.clone()),
                submitted_at: arrival.observed_at,
            },
        )
        .map_err(EndReason::Custody)?;
        let journal = self.journal().ok_or_else(|| {
            EndReason::Invariant("an approval request is opened only on the live port".into())
        })?;
        self.writes
            .push_back(PendingWrite::ordinary(journal.submit_approval(
                crate::product_arrival_journal::ApprovalMutation::Open(request.clone(), body),
            )));
        self.approvals
            .register(request, self.own.address().clone())
            .map_err(EndReason::ApprovalLedger)?;
        Ok(())
    }

    async fn apply_effects(
        &mut self,
        arrival: &Recorded,
        effects: Vec<ActorEffect<ProductPayload>>,
        occasion: circular_runtime::EffectOccasion,
        ordinal: &mut u64,
    ) -> Next {
        let (next, issued) = self
            .apply_effects_from(arrival, effects, occasion, ordinal)
            .await;
        if let Some(closing) = self.closing.as_mut() {
            closing.effects.extend(issued);
        }
        next
    }

    async fn apply_effects_issuing(
        &mut self,
        arrival: &Recorded,
        effects: Vec<ActorEffect<ProductPayload>>,
        occasion: circular_runtime::EffectOccasion,
    ) -> (Next, Vec<circular_runtime::EffectId>) {
        self.apply_effects_from(arrival, effects, occasion, &mut 0)
            .await
    }

    async fn apply_effects_from(
        &mut self,
        arrival: &Recorded,
        effects: Vec<ActorEffect<ProductPayload>>,
        occasion: circular_runtime::EffectOccasion,
        index: &mut u64,
    ) -> (Next, Vec<circular_runtime::EffectId>) {
        let mut issued = Vec::new();
        let mut forward = None;
        let mut worker_inputs = Vec::new();
        for effect in effects {
            let at = *index;
            *index += 1;
            match effect {
                ActorEffect::Emit {
                    port,
                    payload,
                    key: _,
                    result,
                } => {
                    if let Next::Stop = self.emit(arrival, &port, payload, &result) {
                        return (Next::Stop, issued);
                    }
                }
                ActorEffect::Reject { subject, cause } => {
                    let record = DeadLetterRecord::new(
                        subject,
                        DeadLetterOrigin::new(
                            self.actor.as_actor_id(),
                            Some(arrival.inlet.clone()),
                        ),
                        DeadLetterReason::Processing(cause),
                        arrival.at.clone(),
                    );
                    self.dead_letter(record);
                }
                ActorEffect::DeadLetter { subject, reason } => {
                    let record = DeadLetterRecord::new(
                        subject,
                        DeadLetterOrigin::new(self.actor.as_actor_id(), None),
                        DeadLetterReason::ActorDeclared(reason),
                        arrival.at.clone(),
                    );
                    self.dead_letter(record);
                }
                ActorEffect::WorkerSend { inlet, payload } => {
                    if self.port.is_live() {
                        worker_inputs.push((inlet, payload));
                    }
                }
                ActorEffect::BoundaryFailed { code } => {
                    if let Some(port) = self.behavior.effects.as_mut() {
                        port.closing(self.port.is_live(), false);
                    }
                    self.fail_incarnation(
                        ActorHealthReasonCode::SourceFailure,
                        circular_actors::FailureDetail::record_value(code, None),
                        arrival.observed_at,
                    );
                }
                ActorEffect::Suppress { .. } => {}
                ActorEffect::External(effect) => {
                    if let circular_runtime::Effect::MutateInstance { spec } = &effect {
                        let id = circular_runtime::EffectId::at_hook(
                            &self.behavior.incarnation,
                            occasion.clone(),
                            at,
                        );
                        if let Next::Stop =
                            self.mutate_instance(arrival, spec, id, &mut forward).await
                        {
                            return (Next::Stop, issued);
                        }
                        continue;
                    }
                    if matches!(effect, circular_runtime::Effect::RequestApproval { .. }) {
                        return (
                            self.stop(EndReason::Invariant(
                                "this kernel does not support approval requests from actors"
                                    .to_owned(),
                            )),
                            issued,
                        );
                    }
                    let id = circular_runtime::EffectId::at_hook(
                        &self.behavior.incarnation,
                        occasion.clone(),
                        at,
                    );
                    if let circular_runtime::Effect::Schedule { spec } = effect {
                        let after = super::inlet::delay_ticks(
                            spec.after().get().get(),
                            1_000,
                            self.time.ticks_per_second(),
                        );
                        let from = self
                            .resumed
                            .floor(arrival.index)
                            .map_or(arrival.observed_at, |resumed| {
                                resumed.max(arrival.observed_at)
                            });
                        self.behavior.timers.arm(
                            id,
                            super::effect::Armed {
                                deadline: Tick::new(from.millis().saturating_add(after)),
                                correlation: spec.correlation().get(),
                            },
                        );
                        continue;
                    }
                    let required = match crate::actor_approval::required(
                        &self.behavior.approval,
                        self.behavior
                            .actor
                            .as_ref()
                            .expect("an effect has a standing actor"),
                        &effect,
                    ) {
                        Ok(required) => required && effect.approval_ticket().is_none(),
                        Err(reason) => {
                            return (self.stop(EndReason::ApprovalDemand(reason)), issued);
                        }
                    };
                    let live = self.port.is_live();
                    if required {
                        *index += 1;
                        let target = circular_runtime::EffectId::at_hook(
                            &self.behavior.incarnation,
                            occasion.clone(),
                            at + 1,
                        );
                        let Some(port) = self.behavior.effects.as_mut() else {
                            return (
                                self.stop(EndReason::Invariant(
                                    "this actor type declares no external effect".to_owned(),
                                )),
                                issued,
                            );
                        };
                        let (spec, target_term) = match port.hold(
                            id.clone(),
                            target.clone(),
                            effect,
                            arrival.at.clone(),
                            arrival.observed_at,
                        ) {
                            Ok(held) => held,
                            Err(reason) => {
                                return (self.stop(EndReason::ApprovalHold(reason)), issued);
                            }
                        };
                        self.behavior.note_issued(&target);
                        self.health.submitted(target.clone(), arrival.observed_at);
                        issued.push(target);
                        if live
                            && let Err(reason) = self.open_approval(arrival, id, spec, target_term)
                        {
                            return (self.stop(reason), issued);
                        }
                        continue;
                    }
                    let Some(port) = self.behavior.effects.as_mut() else {
                        return (
                            self.stop(EndReason::Invariant(
                                "this actor type declares no external effect".to_owned(),
                            )),
                            issued,
                        );
                    };
                    let standing = port.stands(effect.constructor());
                    port.begin(
                        id.clone(),
                        effect,
                        arrival.at.clone(),
                        arrival.observed_at,
                        live,
                    );
                    self.behavior.note_issued(&id);
                    if !standing {
                        self.health.submitted(id.clone(), arrival.observed_at);
                    }
                    issued.push(id);
                }
                ActorEffect::Peer(effect) => {
                    let id = circular_runtime::EffectId::at_hook(
                        &self.behavior.incarnation,
                        occasion.clone(),
                        at,
                    );
                    let live = self.port.is_live();
                    let Some(port) = self.behavior.effects.as_mut() else {
                        return (
                            self.stop(EndReason::Invariant(
                                "this actor type declares no external effect".to_owned(),
                            )),
                            issued,
                        );
                    };
                    let standing = port.stands(effect.constructor());
                    if !port.begin_peer(
                        id.clone(),
                        effect,
                        arrival.at.clone(),
                        arrival.observed_at,
                        live,
                    ) {
                        return (
                            self.stop(EndReason::Invariant(
                                "this actor holds no peer binding".to_owned(),
                            )),
                            issued,
                        );
                    }
                    if !standing {
                        self.health.submitted(id.clone(), arrival.observed_at);
                    }
                    issued.push(id);
                }
            }
        }
        if !worker_inputs.is_empty()
            && !self
                .behavior
                .effects
                .as_ref()
                .and_then(|port| port.worker())
                .is_some_and(|worker| worker.send(arrival.index, &worker_inputs))
        {
            for (inlet, payload) in worker_inputs {
                self.dead_letter(DeadLetterRecord::new(
                    payload,
                    DeadLetterOrigin::new(self.actor.as_actor_id(), Some(inlet)),
                    DeadLetterReason::Processing(circular_runtime::ProcessingCause::EffectFailed(
                        circular_runtime::EffectFailure::EndpointGone,
                    )),
                    arrival.at.clone(),
                ));
            }
        }
        if let Some(key) = forward {
            self.forward_to_cell(&key, arrival);
        }
        (Next::Continue, issued)
    }

    async fn mutate_instance(
        &mut self,
        arrival: &Recorded,
        spec: &circular_runtime::InstanceMutationSpec,
        id: circular_runtime::EffectId,
        forward: &mut Option<circular_runtime::InstanceKey>,
    ) -> Next {
        use circular_runtime::{InstanceDisposition, InstanceIntent};
        let Some(plane) = self.cells.as_mut() else {
            return self.stop(EndReason::Invariant(
                "actor with no cells attempted to change an instance".to_owned(),
            ));
        };
        let (disposition, key) = match spec.intent() {
            InstanceIntent::Instantiate { key } => {
                *forward = Some(key.clone());
                (
                    if plane.lifecycle.get(key).is_some() {
                        InstanceDisposition::AlreadyLive
                    } else {
                        InstanceDisposition::Minted
                    },
                    key.clone(),
                )
            }
            InstanceIntent::Retire { key } => (
                if plane.lifecycle.get(key).is_some() {
                    InstanceDisposition::Retired
                } else {
                    InstanceDisposition::NotLive
                },
                key.clone(),
            ),
        };
        let target = plane.lifecycle.get(&key).cloned();
        let transition = self.write_instance_transition(disposition, &key).await;
        if self.fault.is_some() {
            return Next::Stop;
        }
        if matches!(
            disposition,
            InstanceDisposition::Minted | InstanceDisposition::Retired
        ) && transition.is_none()
        {
            *forward = None;
            return Next::Continue;
        }
        if self.port.is_live() {
            match disposition {
                InstanceDisposition::Minted => {
                    if let Some(minted) = transition {
                        self.request_cell(&key, minted, false);
                    }
                }
                InstanceDisposition::Retired => {
                    if let (Some(plane), Some(target), Some(retired)) =
                        (self.cells.as_ref(), target, transition)
                    {
                        plane.hand.retire(&self.actor, &key, target, retired);
                    }
                }
                _ => {}
            }
        }
        if disposition != InstanceDisposition::Retired
            && let Some(schedule) = self
                .behavior
                .instance_disposition(spec.intent(), disposition)
        {
            let after = super::inlet::delay_ticks(
                schedule.after().get().get(),
                1_000,
                self.time.ticks_per_second(),
            );
            self.behavior.timers.arm(
                id,
                super::effect::Armed {
                    deadline: Tick::new(arrival.observed_at.millis().saturating_add(after)),
                    correlation: schedule.correlation().get(),
                },
            );
        }
        Next::Continue
    }

    fn fold_cell_record(
        &mut self,
        record: &circular_store::Record<circular_store::ProductStore>,
    ) -> Result<Vec<(circular_runtime::InstanceKey, Stamp<ActorId>)>, EndReason> {
        let Some(plane) = self.cells.as_mut() else {
            return Ok(Vec::new());
        };
        let before: Vec<_> = plane
            .lifecycle
            .minted()
            .map(|(key, at)| (key.clone(), at.clone()))
            .collect();
        plane.lifecycle.read(record).map_err(EndReason::Instance)?;
        if let Some(transition) =
            crate::instance_journal::decode_transition(record).map_err(EndReason::Instance)?
            && transition.disposition == circular_runtime::InstanceDisposition::Minted
            && plane.lifecycle.get(&transition.key) == Some(record.header().at())
            && let Some(prototype) = plane.prototype.clone()
        {
            plane.prototypes.insert(transition.key, prototype);
        }
        let ended: Vec<_> = before
            .into_iter()
            .filter(|(key, at)| plane.lifecycle.get(key) != Some(at))
            .collect();
        self.forget_cells(&ended);
        Ok(ended)
    }

    fn forget_cells(&mut self, ended: &[(circular_runtime::InstanceKey, Stamp<ActorId>)]) {
        let Some(plane) = self.cells.as_mut() else {
            return;
        };
        let mut abandoned = VecDeque::new();
        for (key, _) in ended {
            self.behavior.instance_disposition(
                &circular_runtime::InstanceIntent::Retire { key: key.clone() },
                circular_runtime::InstanceDisposition::Retired,
            );
            plane.prototypes.remove(key);
            plane.wires.remove(key);
            if let Some(mut pending) = plane.pending.remove(key) {
                abandoned.append(&mut pending);
            }
        }
        for pending in abandoned {
            for target in pending.targets {
                self.cell_target_gone(&pending.event, target);
            }
        }
    }

    async fn write_instance_transition(
        &mut self,
        disposition: circular_runtime::InstanceDisposition,
        key: &circular_runtime::InstanceKey,
    ) -> Option<Stamp<ActorId>> {
        use circular_runtime::InstanceDisposition;
        if !matches!(
            disposition,
            InstanceDisposition::Minted | InstanceDisposition::Retired
        ) {
            return None;
        }
        if !self.port.is_live() {
            let plane = self.cells.as_mut()?;
            let record = plane.recorded.front()?;
            let transition = match crate::instance_journal::decode_transition(record) {
                Ok(Some(transition)) => transition,
                Ok(None) => return None,
                Err(error) => {
                    self.poison(EndReason::Instance(error));
                    return None;
                }
            };
            if transition.disposition != disposition
                || &transition.key != key
                || record.header().at().revision() != self.turn_revision
            {
                return None;
            }
            let record = plane.recorded.pop_front().expect("the recorded transition");
            let at = record.header().at().clone();
            if let Err(reason) = self.fold_cell_record(&record) {
                self.poison(reason);
                return None;
            }
            return Some(at);
        }
        let Ok(scope) = self
            .actor
            .scope()
            .append_segment(circular_plan::ScopeSeg::Child(self.actor.name().clone()))
        else {
            self.poison(EndReason::Invariant(
                "an instance set scope does not extend its container".to_owned(),
            ));
            return None;
        };
        let incarnation = self
            .behavior
            .incarnation
            .generations()
            .last()
            .map_or(0, |generation| generation.get());
        let written = self
            .issuer
            .observation(self.now, self.turn_revision)
            .map_err(EndReason::Issue)
            .and_then(|at| {
                crate::instance_journal::instance_transition_record(
                    disposition,
                    scope,
                    key.clone(),
                    at,
                    incarnation,
                )
                .map_err(EndReason::Instance)
            });
        match written {
            Ok(Some(record)) => {
                let at = record.header().at().clone();
                let record = circular_store::Record::Observation(record);
                self.write(vec![record.clone()]);
                self.settle().await;
                if self.fault.is_some() {
                    return None;
                }
                if let Err(reason) = self.fold_cell_record(&record) {
                    self.poison(reason);
                    return None;
                }
                Some(at)
            }
            Ok(None) => None,
            Err(error) => {
                self.poison(error);
                None
            }
        }
    }

    async fn retire_cells(
        &mut self,
        cells: Vec<(circular_runtime::InstanceKey, Stamp<ActorId>)>,
    ) -> Next {
        for (key, minted) in cells {
            let retired = self
                .write_instance_transition(circular_runtime::InstanceDisposition::Retired, &key)
                .await;
            if self.fault.is_some() {
                return Next::Stop;
            }
            if let Some(plane) = self.cells.as_mut() {
                if self.port.is_live()
                    && let Some(retired) = retired
                {
                    plane.hand.retire(&self.actor, &key, minted, retired);
                }
            }
        }
        self.settle().await;
        if self.fault.is_some() {
            Next::Stop
        } else {
            Next::Continue
        }
    }

    async fn close_cells(&mut self) -> Next {
        let cells = self
            .cells
            .as_ref()
            .map(|plane| {
                plane
                    .lifecycle
                    .minted()
                    .map(|(key, at)| (key.clone(), at.clone()))
                    .collect()
            })
            .unwrap_or_default();
        self.retire_cells(cells).await
    }

    fn forward_to_cell(&mut self, key: &circular_runtime::InstanceKey, arrival: &Recorded) {
        let (Some(outer), Some(plane)) = (arrival.route.as_ref(), self.cells.as_mut()) else {
            return;
        };
        let revision = plane.lifecycle.get(key).map_or(arrival.revision, |minted| {
            arrival.revision.max(minted.revision())
        });
        let Some(targets) = plane
            .targets
            .range(..=revision)
            .next_back()
            .and_then(|(_, edges)| edges.get(outer))
        else {
            if self.port.is_live() {
                self.cell_target_gone(&arrival.event, outer.clone());
            }
            return;
        };
        let unresolved = plane.hand.unresolved(arrival.index);
        let targets: BTreeSet<_> = targets
            .iter()
            .filter(|edge| {
                unresolved
                    .as_ref()
                    .is_none_or(|missing| missing.contains(*edge))
            })
            .cloned()
            .collect();
        if targets.is_empty() {
            return;
        }
        let forward = CellForward {
            outer: outer.clone(),
            targets,
            event: arrival.event.clone(),
            encoded: arrival
                .emission_body
                .clone()
                .expect("a recorded wire retains its producer body"),
            result: arrival.result.clone(),
        };
        if !plane.wires.contains_key(key) {
            plane
                .pending
                .entry(key.clone())
                .or_default()
                .push_back(forward);
            return;
        }
        self.send_to_cell(key, revision, forward);
    }

    fn send_to_cell(
        &mut self,
        key: &circular_runtime::InstanceKey,
        revision: RevisionEpochId,
        forward: CellForward,
    ) {
        let plane = self.cells.as_ref().expect("the cell owner");
        let wires = plane.wires[key]
            .range(..=revision)
            .next_back()
            .and_then(|(_, edges)| edges.get(&forward.outer))
            .cloned()
            .unwrap_or_default();
        let mut outstanding = forward.targets;
        for wire in wires {
            if outstanding.remove(&wire.edge)
                && let Some(gone) = self.outlets.forward(
                    wire,
                    &forward.event,
                    &forward.encoded,
                    &forward.result,
                    &self.door,
                )
            {
                self.destinations_gone(vec![gone]);
            }
        }
        for target in outstanding {
            self.cell_target_gone(&forward.event, target);
        }
    }

    fn cell_target_gone(&mut self, event: &ProductEvent, target: EdgeId) {
        let letter = DeadLetterRecord::new(
            event.payload().clone(),
            DeadLetterOrigin::new(self.actor.as_actor_id(), None),
            DeadLetterReason::DestinationGone,
            event.stamp().clone(),
        )
        .with_target(target);
        self.issue_dead_letter(&letter);
    }

    fn current_cell(
        &mut self,
        key: &circular_runtime::InstanceKey,
        minted: &Stamp<ActorId>,
    ) -> bool {
        let Some(plane) = self.cells.as_ref() else {
            return false;
        };
        if plane.lifecycle.get(key) == Some(minted) {
            return true;
        }
        self.dead_letter(DeadLetterRecord::new(
            super::turn::null_payload(),
            DeadLetterOrigin::new(self.actor.as_actor_id(), None),
            DeadLetterReason::DestinationGone,
            minted.clone(),
        ));
        false
    }

    fn request_cell(
        &mut self,
        key: &circular_runtime::InstanceKey,
        minted: Stamp<ActorId>,
        restore: bool,
    ) {
        if !self.current_cell(key, &minted) {
            return;
        }
        let plane = self.cells.as_mut().expect("the cell owner");
        let prototype = plane
            .prototypes
            .get(key)
            .expect("a recorded mint holds its prototype");
        plane.hand.mint(
            &self.actor,
            key,
            prototype.clone(),
            minted,
            self.own.address().clone(),
            restore,
        );
    }

    fn cell_stood(&mut self, stood: super::system::CellStood) {
        if !self.current_cell(&stood.key, &stood.minted) {
            return;
        }
        let plane = self.cells.as_mut().expect("the cell owner");
        let pending = plane.pending.remove(&stood.key).unwrap_or_default();
        let revisions = plane.wires.entry(stood.key.clone()).or_default();
        super::share::install_forward_wires(revisions, stood.wires);
        for forward in pending {
            let revision = forward
                .event
                .stamp()
                .revision()
                .max(stood.minted.revision());
            self.send_to_cell(&stood.key, revision, forward);
        }
    }

    async fn fold_cell_arrival(
        &mut self,
        revision: RevisionEpochId,
        replace_incarnation: bool,
    ) -> Next {
        if let Some(plane) = self.cells.as_mut() {
            let before: Vec<_> = plane
                .lifecycle
                .minted()
                .map(|(key, at)| (key.clone(), at.clone()))
                .collect();
            if replace_incarnation && let Err(error) = plane.lifecycle.declare(revision, None) {
                return self.stop(EndReason::Instance(error));
            }
            while let Some((&at, _)) = plane.declarations.first_key_value() {
                if at > revision {
                    break;
                }
                let declaration = plane
                    .declarations
                    .remove(&at)
                    .expect("a staged cell declaration");
                if let Err(error) = plane.lifecycle.declare(at, Some(&declaration)) {
                    return self.stop(EndReason::Instance(error));
                }
            }
            plane.lifecycle.arrive(revision);
            let ended: Vec<_> = before
                .into_iter()
                .filter(|(key, at)| plane.lifecycle.get(key) != Some(at))
                .collect();
            self.forget_cells(&ended);
            if let Next::Stop = self.retire_cells(ended).await {
                return Next::Stop;
            }
        }
        Next::Continue
    }

    async fn lifecycle_turn(&mut self, arrival: Recorded, life: Life) -> Next {
        let index = arrival.index;
        let revision = arrival.at.revision();
        self.turn_revision = revision;
        self.inlets.begin_life(&life, index, revision);
        self.outlets.begin_life(&life, revision);
        let before_prototype = self
            .cells
            .as_ref()
            .and_then(|plane| plane.prototype.clone());
        let fallback_is_replicator = *self
            .turn_material(revision)
            .declaration
            .domain()
            .actor_type()
            == circular_core::ActorType::Replicator;
        if let Some(plane) = self.cells.as_mut() {
            let turn_is_replicator = plane
                .declarations
                .range(..=revision)
                .next_back()
                .map_or(fallback_is_replicator, |(_, decl)| {
                    *decl.domain().actor_type() == circular_core::ActorType::Replicator
                });
            while let Some((&at, _)) = plane.staged.first_key_value() {
                if at > revision {
                    break;
                }
                plane.prototype = Some(plane.staged.remove(&at).expect("a staged prototype"));
            }
            if !turn_is_replicator {
                plane.prototype = None;
            }
        }
        self.activate_outlets(revision, index.get());
        let flagged: Vec<RevisionEpochId> = self
            .staged_flags
            .range(..=revision)
            .map(|(r, _)| *r)
            .collect();
        if let Some(latest) = flagged.last() {
            self.flags = self.staged_flags[latest];
        }
        for stale in flagged {
            self.staged_flags.remove(&stale);
        }
        let replace_incarnation = self
            .prepared
            .get(&index)
            .is_some_and(|incarnation| incarnation.replace);
        if let Next::Stop = self.fold_cell_arrival(revision, replace_incarnation).await {
            return Next::Stop;
        }
        if !replace_incarnation
            && let (Some(plane), Some(before)) = (self.cells.as_mut(), before_prototype)
            && let Some(current_proto) = plane.prototype.as_ref()
            && current_proto.graph.keeps_cells_of(&before.graph)
        {
            let current_proto = current_proto.clone();
            let surviving: Vec<_> = plane
                .lifecycle
                .minted()
                .map(|(key, _)| key.clone())
                .collect();
            for key in surviving {
                plane.prototypes.insert(key, current_proto.clone());
            }
        }
        let started = self.starts.remove(&index);
        if started {
            self.life_start = index;
            self.life_revision = revision;
            self.incarnation_start = index;
            self.activated_outlets
                .retain(|(_, seq)| *seq >= index.get());
        }
        let material = self.turn_material(revision);
        self.config_values.retain(|slot, _| {
            material.declaration.config_refs().iter().any(|reference| {
                &reference.slot == slot
                    && self.applied.declaration.config_refs().contains(reference)
            })
        });
        let prepared = self.prepared.remove(&index);
        let configured = material.configured();
        if let Some(material) = configured
            && (prepared.is_some() || !self.poisoned)
        {
            let replace = prepared.is_some_and(|incarnation| incarnation.replace);
            return self.configure(arrival, material, replace, started).await;
        }
        if configured.is_none() {
            self.config_unresolved = None;
        }
        let Some(incarnation) = prepared else {
            match self.closing.as_mut() {
                Some(closing) if closing.next.is_some() => closing.revision = revision,
                None => self.apply_material(revision),
                _ => {}
            }
            if !started {
                return Next::Continue;
            }
            self.behavior.born_at(arrival.index.get());
            self.write_transition(
                |incarnation| circular_runtime::IncarnationTransition::Activated { incarnation },
                revision,
            )
            .await;
            if self.fault.is_some() {
                return Next::Stop;
            }
            return self.opened(arrival, true).await;
        };
        let Incarnation {
            behavior,
            replace,
            cells: _,
        } = *incarnation;
        self.apply_behavior(arrival, behavior, replace, started, revision)
            .await
    }

    async fn apply_behavior(
        &mut self,
        arrival: Recorded,
        behavior: Behavior,
        replace: bool,
        started: bool,
        revision: RevisionEpochId,
    ) -> Next {
        if let Some(closing) = self.closing.as_mut() {
            closing.next = Some((Box::new(behavior), arrival.index));
            closing.revision = revision;
            return Next::Continue;
        }
        let standing = self.behavior.actor.is_some();
        if !replace
            && standing
            && arrival.inlet.as_str() != "_config"
            && !self.poisoned
            && behavior.actor_type == self.behavior.actor_type
            && behavior.config == self.behavior.config
        {
            self.apply_material(revision);
            return if started {
                self.opened(arrival, false).await
            } else {
                Next::Continue
            };
        }
        let absorbed = !replace
            && standing
            && !self.poisoned
            && behavior.actor_type == self.behavior.actor_type
            && self.behavior.absorbs(behavior.folded.as_ref());
        if absorbed {
            self.behavior.config = behavior.config;
            self.behavior.folded = behavior.folded;
            self.behavior.grants = behavior.grants;
            self.behavior.approval = behavior.approval;
            self.apply_material(revision);
            self.write_transition(
                |incarnation| circular_runtime::IncarnationTransition::ConfigApplied {
                    incarnation,
                },
                revision,
            )
            .await;
            return self.opened(arrival, false).await;
        }
        self.pending_endpoint_reopen = false;
        self.listener_entrance.take();
        self.lifecycle
            .0
            .retain(|((_, life), _)| !matches!(life, Life::Reopen));
        if !self.poisoned {
            let (next, effects) = self
                .lifecycle_effects(&arrival, ActorLifecycle::Replacing)
                .await;
            if let Next::Stop = next {
                return Next::Stop;
            }
            if self
                .behavior
                .effects
                .as_deref()
                .is_some_and(super::effect::EffectPort::serial_close)
                && matches!(Self::close_status(&self.behavior, &effects), Ok(false))
            {
                self.closing = Some(Closing {
                    effects,
                    next: Some((Box::new(behavior), arrival.index)),
                    revision,
                });
                return Next::Continue;
            }
        }
        let instance = match self
            .stand(behavior, replace, revision, arrival.index.get())
            .await
        {
            Ok(instance) => instance,
            Err(()) => return Next::Stop,
        };
        if !standing {
            let entries =
                self.health
                    .lifecycle(ActorHealthState::Running, None, arrival.observed_at);
            self.write_health(entries);
        }
        self.opened(arrival, instance).await
    }

    async fn config_turn(&mut self, arrival: Recorded) -> Next {
        let Some(circular_plan::EdgeId::ConfigReference { target, slot, .. }) =
            arrival.route.as_ref()
        else {
            return self.stop(EndReason::Invariant(
                "_config arrival has no reference identity".into(),
            ));
        };
        let material = self.turn_material(self.turn_revision);
        let Some(material) = material.configured().filter(|material| {
            material.declaration.config_refs().iter().any(|reference| {
                &reference.slot == slot
                    && target == &self.actor
                    && material.inlets.contains_key(
                        &arrival
                            .route
                            .as_ref()
                            .expect("reference edge")
                            .reference_declaration(),
                    )
            })
        }) else {
            self.dead_letter(DeadLetterRecord::new(
                arrival.event.payload().clone(),
                DeadLetterOrigin::new(self.actor.as_actor_id(), Some(arrival.inlet.clone())),
                DeadLetterReason::DestinationGone,
                arrival.at.clone(),
            ));
            return Next::Continue;
        };
        self.config_values
            .insert(slot.clone(), arrival.event.payload().value().clone());
        self.configure(arrival, material, false, false).await
    }

    fn wait_for_config(&mut self, since: RecordedInstant) {
        if !matches!(&self.config_unresolved, Some((reason, _)) if reason.code == ActorHealthReasonCode::ConfigUnresolved)
        {
            self.config_unresolved = Some((
                ActorHealthReason {
                    code: ActorHealthReasonCode::ConfigUnresolved,
                    detail: circular_core::Value::Null,
                },
                since,
            ));
        }
    }

    async fn configure(
        &mut self,
        arrival: Recorded,
        material: &super::share::AssemblyShare,
        replace: bool,
        started: bool,
    ) -> Next {
        let revision = material.revision;
        let mut assembly = material.assembly(self.stream);
        if let Some(execution) = &self.behavior.execution {
            assembly = assembly.executing(execution.clone());
        }
        let behavior = match assembly.behavior_with_values(
            &self.actor,
            &material.declaration,
            &self.config_values,
        ) {
            Ok(behavior) => behavior,
            Err(error) => {
                self.own.diagnostics().send(format!(
                    "circular-kernel: actor={:?} config reference rejected: {}",
                    self.actor, error.reason
                ));
                if self.behavior.actor.is_none() {
                    let reason = ActorHealthReason {
                        code: ActorHealthReasonCode::ActivationFailed,
                        detail: error
                            .detail
                            .map_or(circular_core::Value::Null, |detail| detail.to_value()),
                    };
                    let entries = self.health.lifecycle(
                        ActorHealthState::Failed,
                        Some(reason.clone()),
                        arrival.observed_at,
                    );
                    self.config_unresolved = Some((reason, arrival.observed_at));
                    self.write_health(entries);
                }
                self.dead_letter(DeadLetterRecord::new(
                    arrival.event.payload().clone(),
                    DeadLetterOrigin::new(self.actor.as_actor_id(), Some(arrival.inlet.clone())),
                    DeadLetterReason::Processing(circular_runtime::ProcessingCause::DomainRejected),
                    arrival.at.clone(),
                ));
                return Next::Continue;
            }
        };
        if behavior.actor.is_none() {
            self.wait_for_config(arrival.observed_at);
            self.apply_material(revision);
            return Next::Continue;
        }
        self.config_unresolved = None;
        self.apply_behavior(arrival, behavior, replace, started, revision)
            .await
    }

    fn turn_material(&self, revision: RevisionEpochId) -> super::share::Material {
        material_at(&self.staged_material, revision)
            .map_or(&self.applied, |(_, material)| material)
            .clone()
    }

    fn apply_material(&mut self, revision: RevisionEpochId) {
        while self
            .staged_material
            .first_key_value()
            .is_some_and(|(at, _)| *at <= revision)
        {
            self.applied = self
                .staged_material
                .pop_first()
                .expect("an applied share")
                .1;
        }
    }

    fn install_activated_outlets(
        &mut self,
        at: RevisionEpochId,
        wires: std::collections::BTreeMap<PortId, Vec<super::share::OutWire>>,
        sequence: u64,
    ) {
        for (port, wire) in self.outlets.install(at, wires, sequence) {
            let edge = wire.edge.clone();
            if let Some(sequence) =
                self.outlets
                    .resend_current(self.stream, &port, wire, &self.settled)
            {
                self.sent
                    .entry(edge)
                    .and_modify(|sent| sent.insert(sequence))
                    .or_insert_with(|| super::outlet::Sent::first(sequence));
            }
        }
    }

    fn activate_outlets(&mut self, revision: RevisionEpochId, sequence: u64) {
        self.activated_outlets.push((revision, sequence));
        self.outlets.bind_initial(sequence);
        let older: Vec<RevisionEpochId> = self.staged.range(..revision).map(|(r, _)| *r).collect();
        for at in older {
            let queue = self.staged.remove(&at).expect("a staged revision");
            for wires in queue {
                self.install_activated_outlets(at, wires, sequence);
            }
        }
        if let Some(wires) = self
            .staged
            .get_mut(&revision)
            .and_then(std::collections::VecDeque::pop_front)
        {
            if self
                .staged
                .get(&revision)
                .is_some_and(std::collections::VecDeque::is_empty)
            {
                self.staged.remove(&revision);
            }
            self.install_activated_outlets(revision, wires, sequence);
        }
    }

    async fn stand(
        &mut self,
        mut behavior: super::turn::Behavior,
        fresh: bool,
        revision: RevisionEpochId,
        sequence: u64,
    ) -> Result<bool, ()> {
        behavior.born_at(sequence);
        if self.end_claim.lock().expect("terminal claim").is_some() {
            self.finish_writes().await;
            if self.fault.is_some() {
                return Err(());
            }
        }
        let incarnation = behavior
            .incarnation
            .generations()
            .last()
            .map_or(0, |g| g.get());
        let transition = if fresh || self.poisoned || self.behavior.actor.is_none() {
            self.incarnation_start = circular_core::ArrivalIndex::new(sequence);
            circular_runtime::IncarnationTransition::Activated { incarnation }
        } else {
            circular_runtime::IncarnationTransition::ConfigApplied { incarnation }
        };
        self.record_incarnation(transition, incarnation, revision)
            .await;
        if self.fault.is_some() {
            return Err(());
        }
        hand_over(&mut self.behavior, self.poisoned, &mut behavior, false);
        let before = std::mem::replace(&mut self.behavior, behavior);
        if !self.poisoned
            && before.actor.is_some()
            && !before
                .effects
                .as_deref()
                .is_some_and(super::effect::EffectPort::serial_close)
        {
            self.retiring.push(Retiring {
                behavior: before,
                replaced: revision,
                revision: self.applied.revision,
                flags: self.applied.declaration.flags(),
                closing: self.closing.take(),
                poisoned: false,
            });
        } else {
            self.firing
                .retain(|(timer, _)| timer.generations() != before.incarnation.generations());
        }
        self.apply_material(revision);
        self.poisoned = false;
        self.end_record = None;
        *self.end_claim.lock().expect("terminal claim") = None;
        self.bind_source();
        if let (Some(pause), Some(port)) = (self.applied_pause, self.behavior.effects.as_mut()) {
            port.pause(pause, self.port.is_live());
        }
        self.restand_source();
        Ok(true)
    }

    async fn adopted(&mut self, arrival: &Recorded) -> Next {
        let effects = match self.behavior.on_adopted(arrival.index, arrival.observed_at) {
            Hooked::Effects(effects) => effects,
            Hooked::Panicked => {
                self.poisoned_health(arrival.observed_at);
                self.poisoned_arrival(arrival);
                return Next::Continue;
            }
        };
        self.gate = gate_of(self.flags);
        let occasion = circular_runtime::EffectOccasion::Delivery(
            Some(circular_plan::EdgeId::outcome(self.actor.clone())),
            arrival.at.clone(),
        );
        self.apply_effects_issuing(arrival, effects, occasion)
            .await
            .0
    }

    async fn opened(&mut self, arrival: Recorded, instance: bool) -> Next {
        if instance {
            let (next, _) = self
                .lifecycle_effects(&arrival, ActorLifecycle::Opened)
                .await;
            if let Next::Stop = next {
                return Next::Stop;
            }
        }
        self.start_pulse(arrival).await
    }

    async fn close_behaviors(&mut self, arrival: &Recorded) -> Next {
        for selected in std::iter::once(None).chain((0..self.retiring.len()).map(Some)) {
            if let Some(index) = selected {
                self.exchange(index);
            }
            let (next, effects) = self
                .lifecycle_effects(arrival, ActorLifecycle::Closing)
                .await;
            if let Some(closing) = self.closing.as_mut() {
                closing.next = None;
                closing.effects.extend(effects);
            } else {
                self.closing = Some(Closing {
                    effects,
                    next: None,
                    revision: arrival.revision,
                });
            }
            if let Some(index) = selected {
                self.exchange(index);
            }
            if let Next::Stop = next {
                return Next::Stop;
            }
        }
        Next::Continue
    }

    async fn lifecycle_effects(
        &mut self,
        arrival: &Recorded,
        life: ActorLifecycle,
    ) -> (Next, Vec<circular_runtime::EffectId>) {
        if self.poisoned {
            return (Next::Continue, Vec::new());
        }
        let effects = match self
            .behavior
            .on_lifecycle(life, arrival.index, arrival.observed_at)
        {
            Hooked::Effects(effects) => effects,
            Hooked::Panicked => {
                self.poisoned_health(arrival.observed_at);
                self.poisoned_arrival(arrival);
                return (Next::Continue, Vec::new());
            }
        };
        if life != ActorLifecycle::Opened
            && let Some(port) = &mut self.behavior.effects
        {
            port.closing(self.port.is_live(), life == ActorLifecycle::Replacing);
        }
        self.gate = gate_of(self.flags);
        let occasion = circular_runtime::EffectOccasion::Delivery(
            Some(circular_plan::EdgeId::outcome(self.actor.clone())),
            arrival.at.clone(),
        );
        self.apply_effects_issuing(arrival, effects, occasion).await
    }

    async fn start_pulse(&mut self, lifecycle: Recorded) -> Next {
        let Some(inlet) = circular_actors::start_inlet(self.behavior.actor_type) else {
            return Next::Continue;
        };
        let Ok(inlet) = PortId::try_new(inlet) else {
            return self.stop(EndReason::Invariant(
                "a registered start inlet is not a port name".to_owned(),
            ));
        };
        let pulse = Recorded {
            inlet,
            route: None,
            ..lifecycle
        };
        Box::pin(self.turn_inner(pulse)).await
    }

    fn emit(
        &mut self,
        arrival: &Recorded,
        port: &PortId,
        payload: ProductPayload,
        result: &EnvelopeResult,
    ) -> Next {
        let class = if matches!(result, EnvelopeResult::Err { .. }) {
            circular_runtime::EmissionClass::Error
        } else {
            circular_runtime::EmissionClass::Ordinary
        };
        if matches!(
            self.gate.decide(class),
            circular_runtime::EmissionDisposition::Discarded(_)
        ) {
            return Next::Continue;
        }
        let revision =
            self.issuer
                .emission_revision(&arrival.at, arrival.event.stamp(), self.turn_revision);
        let Some(wires) = self.outlets.wires(port, revision) else {
            return self.stop(EndReason::Invariant(format!(
                "an emission has no outlet share: port {port:?}, revision {:?}",
                revision
            )));
        };
        let encoded = match crate::product_arrival_journal::encode_event_payload(&payload) {
            Ok(encoded) => encoded,
            Err(error) => return self.stop(EndReason::Recording(error)),
        };
        let wires = wires.to_vec();
        let stamp =
            match self
                .issuer
                .emission(&arrival.at, arrival.event.stamp(), self.turn_revision)
            {
                Ok(stamp) => stamp,
                Err(error) => {
                    self.poison(EndReason::Issue(error));
                    return Next::Continue;
                }
            };
        let event: ProductEvent =
            match super::turn::emission_event(&self.stream, &arrival.event, payload, stamp) {
                Ok(event) => event,
                Err(error) => {
                    self.poison(EndReason::Event(error));
                    return Next::Continue;
                }
            };
        let sequence = event.stamp().sequence();
        for wire in &wires {
            self.sent
                .entry(wire.edge.clone())
                .and_modify(|sent| sent.insert(sequence))
                .or_insert_with(|| super::outlet::Sent::first(sequence));
        }
        if self.port.is_live() || !self.settled.recorded(sequence.get()) {
            let emission = circular_store::EmissionFact {
                port: port.clone(),
                cause: arrival.index,
                observed_at: arrival.observed_at,
                result: result.clone(),
                payload: encoded.clone(),
            };
            if let Err(error) = self
                .port
                .submit_emission_body(event.stamp().clone(), emission)
            {
                return self.gone(EndReason::Recording(error));
            }
        }
        self.outlets.remember(port, &event, &encoded, result);
        if !self.port.is_live() {
            for wire in wires {
                if !self.settled.covers(&wire.edge, sequence) {
                    self.outlets.resend(wire, &event, &encoded, result);
                }
            }
            return Next::Continue;
        }
        let gone = self
            .outlets
            .emit(wires, &event, &encoded, result, &self.door);
        self.destinations_gone(gone);
        Next::Continue
    }

    fn destinations_gone(&mut self, gone: Vec<Undelivered>) {
        self.discard_output(gone, DeadLetterReason::DestinationGone);
    }

    fn discard_output(&mut self, gone: Vec<Undelivered>, reason: DeadLetterReason) {
        for Undelivered(delivery) in gone {
            let record = DeadLetterRecord::new(
                delivery.event.payload().clone(),
                DeadLetterOrigin::new(self.actor.as_actor_id(), None),
                reason.clone(),
                delivery.event.stamp().clone(),
            )
            .with_target(delivery.edge.clone());
            self.dead_letter(record);
        }
    }

    fn shed(&mut self, delivery: Delivery, reason: DeadLetterReason) {
        let record = DeadLetterRecord::new(
            delivery.event.payload().clone(),
            DeadLetterOrigin::new(self.actor.as_actor_id(), Some(delivery.inlet.clone())),
            reason,
            delivery.event.stamp().clone(),
        )
        .with_target(delivery.edge.clone());
        self.dead_letter(record);
    }

    fn dead_letter(&mut self, record: DeadLetterRecord<ActorId, ProductPayload>) {
        if !self.port.is_live()
            && (!matches!(record.reason(), DeadLetterReason::Processing(_))
                || self.settled.take_dead_letter(&record))
        {
            return;
        }
        self.issue_dead_letter(&record);
    }

    fn issue_dead_letter(&mut self, record: &DeadLetterRecord<ActorId, ProductPayload>) {
        match self.issuer.observation(self.now, self.revision) {
            Ok(at) => self.write_dead_letter(record, at),
            Err(error) => self.poison(EndReason::Issue(error)),
        }
    }

    fn write_dead_letter(
        &mut self,
        record: &DeadLetterRecord<ActorId, ProductPayload>,
        at: Stamp<ActorId>,
    ) {
        let incarnation = self
            .behavior
            .incarnation
            .generations()
            .last()
            .map_or(0, |generation| generation.get());
        let written = crate::dead_letter_writer::product_dead_letter_record(
            self.actor.scope(),
            record,
            at,
            circular_store::RecordOrigin::Actor(circular_store::IncarnationId::new(incarnation)),
        );
        match written {
            Ok(record) if !self.port.is_live() => self.replay_dead_letters.push(record),
            Ok(record) => self.write(vec![record]),
            Err(error) => {
                self.poison(EndReason::DeadLetter(error));
            }
        }
    }

    fn tally(&mut self, arrival: &Recorded) {
        if !self.port.is_live() {
            return;
        }
        let bucket = circular_runtime::NonZeroMillis::new(DISPLAY_BUCKET_MILLIS)
            .expect("the display bucket is nonzero");
        let coordinate = crate::display_writer::DisplayCoordinate::at(
            circular_core::BuiltinObservationName::Tally,
            self.actor.clone(),
            bucket,
            arrival.observed_at,
        );
        let Ok(sequence) = circular_core::Sequence::new(arrival.index.get().saturating_add(1))
        else {
            return;
        };
        let last = Stamp::from_event_producer(
            Tick::new(arrival.observed_at.millis()),
            self.actor.clone(),
            sequence,
            arrival.at.revision(),
        );
        if let Some(window) = self.display.as_mut()
            && window.coordinate == coordinate
        {
            window.count += 1;
            window.last = last;
            return;
        }
        self.close_display();
        let end = Tick::new(
            coordinate
                .window()
                .saturating_add(1)
                .saturating_mul(DISPLAY_BUCKET_MILLIS),
        );
        self.display = Some(DisplayWindow {
            coordinate,
            count: 1,
            last,
            end,
        });
    }

    fn close_display(&mut self) {
        let Some(window) = self.display.take() else {
            return;
        };
        let mut places = vec![circular_core::Value::int(window.count)];
        places.extend(self.behavior.observed_slots().iter().cloned());
        let bytes = match circular_core::encode(
            &circular_core::Value::array(places),
            circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
        ) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.poison(EndReason::Encoding(error));
                return;
            }
        };
        let key = circular_store::DisplayKey::new(
            window.coordinate.name(),
            self.actor.clone(),
            Some(window.coordinate.bucket()),
        );
        let record = crate::display_writer::project_display::<circular_store::ProductStore, _>(
            window.last,
            key,
            &(),
            |()| bytes,
        );
        self.write(vec![record]);
    }

    fn write_health(&mut self, entries: Vec<crate::actor_records::HealthEntry>) {
        if !self.port.is_live() || entries.is_empty() {
            return;
        }
        let ends_incarnation = self.poisoned
            && entries.iter().any(|entry| {
                entry.state == circular_protocol::actor_events::ActorHealthState::Failed
            });
        let mut records = Vec::with_capacity(entries.len());
        for entry in entries {
            let written = self
                .issuer
                .observation(self.now, self.revision)
                .map_err(EndReason::Issue)
                .and_then(|at| {
                    let fact = crate::actor_records::HealthFact {
                        actor: self.actor.clone(),
                        state: entry.state,
                        reason: entry.reason,
                        since: entry.since,
                        mailbox_depths: entry.mailbox_depths,
                        at: at.clone(),
                    };
                    crate::actor_records::actor_health_record(
                        at,
                        &crate::actor_records::health_transition(&fact)
                            .map_err(EndReason::Health)?,
                    )
                    .map_err(EndReason::Health)
                });
            match written {
                Ok(record) => records.push(record),
                Err(error) => {
                    if ends_incarnation {
                        self.end_record = Some(Err(error));
                    } else {
                        self.poison(error);
                    }
                    return;
                }
            }
        }
        if ends_incarnation {
            let Some(journal) = self.journal() else {
                return;
            };
            let end = Arc::new(EndWrite {
                answer: Mutex::new((journal.submit_records(records, Vec::new()), None)),
            });
            *self.end_claim.lock().expect("terminal claim") = Some(Arc::clone(&end));
            self.writes.push_back(PendingWrite::End(end));
        } else {
            self.write(records);
        }
    }

    async fn write_transition(
        &mut self,
        transition: impl FnOnce(u64) -> circular_runtime::IncarnationTransition,
        revision: RevisionEpochId,
    ) {
        let incarnation = self
            .behavior
            .incarnation
            .generations()
            .last()
            .map_or(0, |generation| generation.get());
        self.record_incarnation(transition(incarnation), incarnation, revision)
            .await;
    }

    async fn record_incarnation(
        &mut self,
        transition: circular_runtime::IncarnationTransition,
        incarnation: u64,
        revision: RevisionEpochId,
    ) {
        if !self.port.is_live() {
            let Some(plane) = self.cells.as_mut() else {
                return;
            };
            let Some(record) = plane.recorded.front() else {
                return;
            };
            match crate::incarnation_transition::standing_incarnation(record) {
                Ok(Some((_, recorded)))
                    if recorded == incarnation && record.header().at().revision() == revision => {}
                Ok(_) => return,
                Err(reason) => {
                    self.poison(EndReason::Incarnation(reason));
                    return;
                }
            }
            let record = plane
                .recorded
                .pop_front()
                .expect("the recorded incarnation");
            match self.fold_cell_record(&record) {
                Ok(ended) => {
                    self.retire_cells(ended).await;
                }
                Err(reason) => self.poison(reason),
            }
            return;
        }
        let written = self
            .issuer
            .observation(self.now, revision)
            .map_err(EndReason::Issue)
            .and_then(|at| {
                crate::incarnation_transition::incarnation_transition_record(
                    &self.actor,
                    incarnation,
                    revision,
                    transition,
                    at,
                    circular_store::OpaqueId::new(0),
                )
                .map_err(EndReason::Incarnation)
            });
        match written {
            Ok(record) => {
                self.write(vec![record.clone()]);
                if self.cells.is_some() {
                    self.settle().await;
                    if self.fault.is_some() {
                        return;
                    }
                    match self.fold_cell_record(&record) {
                        Ok(ended) => {
                            self.retire_cells(ended).await;
                        }
                        Err(reason) => self.poison(reason),
                    }
                }
            }
            Err(error) => {
                self.poison(error);
            }
        }
    }

    fn poisoned_health(&mut self, at: RecordedInstant) {
        if self.retiring.iter().any(|other| {
            other.behavior.incarnation.generations() > self.behavior.incarnation.generations()
        }) {
            self.poisoned = true;
        } else if let Some(reason) =
            crate::actor_records::dead_letter_actor_failure(&DeadLetterReason::Poisoned)
        {
            self.fail_incarnation(reason.code, reason.detail, at);
        }
    }

    fn poisoned_arrival(&mut self, arrival: &Recorded) {
        self.dead_letter(DeadLetterRecord::new(
            arrival.event.payload().clone(),
            DeadLetterOrigin::new(self.actor.as_actor_id(), Some(arrival.inlet.clone())),
            DeadLetterReason::Poisoned,
            arrival.at.clone(),
        ));
    }

    fn observe_pressure(&mut self, edge: &circular_plan::EdgeId, shed: bool) {
        if self.poisoned {
            return;
        }
        let Some((depth, capacity)) = self.inlets.pressure(edge) else {
            return;
        };
        let entries = self
            .health
            .pressure(vec![crate::mailbox_pressure::MailboxPressure {
                actor: self.actor.clone(),
                edge: edge.clone(),
                depth,
                capacity,
                overflow: shed || depth >= capacity,
                observed_at: self.sample(),
            }]);
        self.write_health(entries);
    }

    fn write(&mut self, records: Vec<circular_store::Record<circular_store::ProductStore>>) {
        self.write_bodies(records, Vec::new());
    }

    fn write_bodies(
        &mut self,
        records: Vec<circular_store::Record<circular_store::ProductStore>>,
        live_bodies: Vec<(usize, circular_core::EncodedPayload)>,
    ) {
        let Some(journal) = self.journal() else {
            return;
        };
        self.writes.push_back(PendingWrite::ordinary(
            journal.submit_records(records, live_bodies),
        ));
    }

    fn on_written(&mut self, written: WriteResult, ends_incarnation: bool) -> Next {
        if ends_incarnation {
            self.end_record = Some(match &written {
                Ok(result) => result.clone().map(|_| ()).map_err(EndReason::Recording),
                Err(_) => Err(EndReason::RecorderGone),
            });
        }
        match written {
            Ok(Ok(_)) => Next::Continue,
            Ok(Err(error)) if self.port.recorder_alive() => self.stop(EndReason::Recording(error)),
            Ok(Err(error)) => self.gone(EndReason::Recording(error)),
            Err(_) => self.gone(EndReason::RecorderGone),
        }
    }

    fn admit_held(&mut self) {
        let observed_at = self.sample();
        let record = match self.inlets.admit_last() {
            Some(delivery) => admission(self.stream, &self.actor, delivery, observed_at)
                .map(|record| (record, delivery.encoded.clone())),
            None => return,
        };
        match record {
            Ok((record, encoded)) => self.write_bodies(vec![record], vec![(0, encoded)]),
            Err(error) => {
                self.poison(EndReason::Recording(error));
            }
        }
    }

    async fn settle(&mut self) {
        for port in std::iter::once(&mut self.behavior)
            .chain(self.retiring.iter_mut().map(|old| &mut old.behavior))
            .filter_map(|behavior| behavior.effects.as_mut())
        {
            port.drain_deferred_waits();
        }
        self.harness_health(false);
        if let Some(flying) = self.flying.as_mut() {
            let answer = (&mut flying.answer).await;
            if let Next::Stop = self.on_recorded(answer).await {
                return;
            }
        }
        while let Some(mut written) = self.writes.pop_front() {
            if let Next::Stop = self.on_written(written.written().await, written.ends_incarnation())
            {
                return;
            }
        }
    }

    async fn finish_writes(&mut self) {
        while let Some(mut written) = self.writes.pop_front() {
            self.on_written(written.written().await, written.ends_incarnation());
        }
    }

    fn admit_unrecorded(&mut self, stopping: bool) {
        let mut records = Vec::new();
        let mut live_bodies = Vec::new();
        let mut failed = None;
        let (stream, actor, observed_at) = (self.stream, self.actor.clone(), self.sample());
        self.inlets.admit_unrecorded(stopping, |delivery| {
            match admission(stream, &actor, delivery, observed_at) {
                Ok(record) => {
                    live_bodies.push((records.len(), delivery.encoded.clone()));
                    records.push(record);
                }
                Err(error) => failed = Some(error),
            }
        });
        if let Some(error) = failed {
            self.fault = Some(EndReason::Recording(error));
        }
        if !records.is_empty() {
            self.write_bodies(records, live_bodies);
        }
    }

    /// Only replayable, actor-owned state crosses this disposable boundary.
    async fn snapshot(&mut self, clean: bool) {
        if self.cache.is_none()
            || !self.port.is_live()
            || !self.applied.declaration.config_refs().is_empty()
            || self.poisoned
            || self.fault.is_some()
            || self.cells.is_some()
            || self.cell_minted.is_some()
            || self.outlets.blocked()
            || self.closing.is_some()
            || !self.retiring.is_empty()
            || !self.lifecycle.is_empty()
            || !self.prepared.is_empty()
            || !self.staged.is_empty()
            || !self.staged_flags.is_empty()
            || self.revision != self.turn_revision
            || self.behavior.timers.has_dispatched()
            || !self.firing.is_empty()
            || !self.outcomes.is_empty()
            || !self.answers.is_empty()
            || self
                .behavior
                .effects
                .as_ref()
                .is_some_and(|effects| !effects.idle())
        {
            return;
        }
        let Some((index, previous)) = self.last_turn.as_ref() else {
            return;
        };
        let state = match self.behavior.state() {
            Ok(state) => state,
            Err(reason) => {
                super::snapshot::miss(&self.own.diagnostics(), &self.actor, reason);
                return;
            }
        };
        let Some(timers) = self.behavior.timers.to_value() else {
            return;
        };
        let (emitted, emission_clock) = self.issuer.emissions();
        let Some(last_emissions) = self.outlets.checkpoint() else {
            return;
        };
        let stopped = match &self.stopped {
            None => None,
            Some(recorded) => {
                match super::turn::lifecycle(&recorded.inlet, recorded.event.payload().value()) {
                    Ok(Some(Life::Stop(consumed))) => Some(super::snapshot::StoppedArrival {
                        index: recorded.index,
                        at: recorded.at.clone(),
                        observed_at: recorded.observed_at,
                        consumed,
                    }),
                    _ => return,
                }
            }
        };
        let snapshot = super::snapshot::Snapshot {
            last_emissions,
            latest_received: self.inlets.latest(),
            cell_activations: self.inlets.cell_activations.clone(),
            life_start: self.life_start,
            life_revision: self.life_revision,
            incarnation_start: self.incarnation_start,
            activated_outlets: self.activated_outlets.clone(),
            listener_positions: self.listener_positions.clone(),
            resumed_held_from: self.resumed.held_from,
            resumed_spans: self.resumed.spans.clone(),
            applied_pause: self.applied_pause,
            timers,
            stopped,
            stream: self.stream,
            index: *index,
            previous: previous.clone(),
            revision: self.turn_revision,
            generation: self
                .behavior
                .incarnation
                .generations()
                .last()
                .map_or(0, |g| g.get()),
            emitted,
            emission_clock,
            state,
            sent: self.sent.clone(),
        };
        self.cache
            .as_mut()
            .expect("writer present")
            .write(snapshot, clean)
            .await;
    }

    async fn stop_here(&mut self) {
        self.close_display();
        self.settle().await;
        self.admit_unrecorded(true);
        self.record_stop().await;
        self.snapshot(true).await;
    }

    async fn record_boundary(
        &mut self,
        life: impl FnOnce(circular_core::ArrivalIndex) -> Life,
    ) -> Next {
        loop {
            self.settle().await;
            if self.fault.is_some() {
                return Next::Stop;
            }
            let Some(now) = self.time.query_tick().await else {
                return self.gone(EndReason::TimeActor(TimeActorError::Unavailable));
            };
            if self.lifecycle.is_empty() {
                let consumed = self.inlets.first_unconsumed(self.issuer.next_index());
                self.lifecycle.push_back((self.revision, life(consumed)));
                self.fly(now);
                self.settle().await;
                return if self.fault.is_some() {
                    Next::Stop
                } else {
                    Next::Continue
                };
            }
            self.fly(now);
        }
    }

    async fn record_pause(&mut self, pause: Option<bool>) -> Next {
        loop {
            self.settle().await;
            if self.fault.is_some() {
                return Next::Stop;
            }
            if self.lifecycle.is_empty() {
                break;
            }
            let Some(now) = self.time.query_tick().await else {
                return self.gone(EndReason::TimeActor(TimeActorError::Unavailable));
            };
            self.fly(now);
        }
        if self.applied_pause == pause {
            return Next::Continue;
        }
        self.record_boundary(|consumed| match pause {
            Some(force) => Life::Pause { force, consumed },
            None => Life::Resume,
        })
        .await
    }

    fn interrupt_actors(&mut self) {
        for actor in self
            .behaviors_mut()
            .filter_map(|behavior| behavior.actor.as_mut())
        {
            circular_runtime::EditableActor::on_force_pause(actor);
        }
    }

    fn apply_pause(&mut self, pause: Option<bool>) {
        if pause == Some(true) {
            self.interrupt_actors();
        }
        self.applied_pause = pause;
        self.door.pause(pause.is_some());
        let ending = self.door.ending().is_some();
        let live = self.port.is_live();
        for port in self
            .behaviors_mut()
            .filter_map(|behavior| behavior.effects.as_mut())
        {
            match pause {
                Some(force) => port.pause(force, live),
                None if !ending => port.resume(),
                None => {}
            }
        }
        self.harness_health(false);
        if let Some(worker) = &self.source {
            worker.pause(self.door.closed());
        }
    }

    async fn record_stop(&mut self) {
        for injection in self.injections.drain(..) {
            let _ = injection
                .reply
                .send(Err(self.door.refusal(InjectionFailure::AnswerGone)));
        }
        let _ = self.record_boundary(Life::Stop).await;
    }

    async fn retire(&mut self, queued: Vec<Delivery>, already_closed: bool) {
        self.close_display();
        self.settle().await;
        let unrecorded = self.inlets.drain_unrecorded();
        self.gone_here(unrecorded.into_iter().chain(queued));
        let close_before_stop = self.behaviors().any(|behavior| behavior.effects.is_some());
        if self.fault.is_none() && !self.poisoned && close_before_stop && !already_closed {
            let _ = self.record_boundary(|_| Life::Close).await;
            self.record_closing(None).await;
        }
        if self.fault.is_none() {
            let _ = self.close_cells().await;
        }
        if self.fault.is_some() {
            return;
        }
        self.record_stop().await;
        if let Some(stop) = self.stopped.take()
            && self.fault.is_none()
            && !self.poisoned
            && !close_before_stop
        {
            let _ = self.close_behaviors(&stop).await;
        }
        self.record_outcomes().await;
        self.write_transition(
            |incarnation| circular_runtime::IncarnationTransition::Terminated { incarnation },
            self.revision,
        )
        .await;
        let entries = self.health.lifecycle(
            circular_protocol::actor_events::ActorHealthState::Stopped,
            None,
            self.sample(),
        );
        self.write_health(entries);
        self.settle().await;
    }

    /// The retiring actor continues its own mailbox turns until its close completes.
    /// Intake is already closed; earlier admitted turns precede Close, without skipping ordinals.
    async fn record_closing(
        &mut self,
        mut inbox: Option<(&mut mpsc::UnboundedReceiver<Message>, &mut ExitMessages)>,
    ) {
        loop {
            if !self.injections.is_empty() && self.flying.is_none() {
                if let Some(now) = self.time.query_tick().await {
                    self.fly(now);
                }
            }
            self.settle().await;
            if self.fault.is_some() {
                return;
            }
            while let Some(arrival) = self.inlets.next_arrival() {
                if let Next::Stop = self.turn(arrival).await {
                    return;
                }
            }
            let closed = std::iter::once((&self.behavior, &self.closing))
                .chain(
                    self.retiring
                        .iter()
                        .map(|old| (&old.behavior, &old.closing)),
                )
                .try_fold(true, |closed, (behavior, closing)| {
                    Self::close_status(
                        behavior,
                        closing.as_ref().map_or(&[][..], |c| c.effects.as_slice()),
                    )
                    .map(|done| closed && done)
                });
            match closed {
                Err(failure) => {
                    self.stop(EndReason::Effect(failure));
                    return;
                }
                Ok(true) => {
                    self.closing = None;
                    return;
                }
                Ok(false) => {}
            }
            if let Some(outcome) = self.outcomes.pop_front() {
                let Some(now) = self.time.query_tick().await else {
                    self.gone(EndReason::TimeActor(TimeActorError::Unavailable));
                    return;
                };
                self.fly_outcome(now, outcome);
                continue;
            }
            if let Some(answer) = self.answers.pop_front() {
                let Some(now) = self.time.query_tick().await else {
                    self.gone(EndReason::TimeActor(TimeActorError::Unavailable));
                    return;
                };
                self.fly_answer(now, answer);
                continue;
            }
            if !self
                .behaviors()
                .filter_map(|behavior| behavior.effects.as_ref())
                .any(|port| port.awaiting())
            {
                self.stop(EndReason::Invariant(
                    "closing incarnation has no pending result".to_owned(),
                ));
                return;
            }
            let outcome = std::future::poll_fn(|context| {
                for port in self
                    .behaviors_mut()
                    .filter_map(|behavior| behavior.effects.as_mut())
                {
                    if let std::task::Poll::Ready(outcome) = port.poll_activity(context) {
                        return std::task::Poll::Ready(outcome);
                    }
                }
                std::task::Poll::Pending
            });
            if let Some((inbox, messages)) = inbox.as_mut() {
                tokio::select! {
                    outcome=outcome=>self.outcomes.extend(outcome),
                    message=inbox.recv()=>match message {
                        Some(message) => {
                            if let Ok(Next::Stop) = self.dispose(message, Some(messages)).await {
                                return;
                            }
                        },
                        None=>return,
                    }
                }
            } else {
                let outcome = outcome.await;
                self.outcomes.extend(outcome);
            }
        }
    }

    fn gone_here(&mut self, deliveries: impl IntoIterator<Item = Delivery>) {
        for delivery in deliveries {
            let record = DeadLetterRecord::new(
                delivery.event.payload().clone(),
                DeadLetterOrigin::new(self.actor.as_actor_id(), Some(delivery.inlet.clone())),
                DeadLetterReason::DestinationGone,
                delivery.event.stamp().clone(),
            )
            .with_target(delivery.edge.clone());
            self.dead_letter(record);
        }
    }

    async fn record_outcomes(&mut self) {
        self.settle().await;
        while let Some(outcome) = self.outcomes.pop_front() {
            let Some(now) = self.time.query_tick().await else {
                return;
            };
            if self.fly_outcome(now, outcome) {
                self.settle().await;
            }
        }
        while let Some(answer) = self.answers.pop_front() {
            let Some(now) = self.time.query_tick().await else {
                return;
            };
            if self.fly_answer(now, answer) {
                self.settle().await;
            }
        }
    }

    fn bind_source(&mut self) {
        self.listener_entrance = self
            .behavior
            .source
            .as_ref()
            .map(|_| self.own.for_listener());
        if let Some(port) = self.behavior.effects.as_mut() {
            port.bind_session(self.own.clone(), self.edit.clone());
        }
        if matches!(self.behavior.source, Some(super::source::Plan::Listener(_))) {
            let Some(super::source::Plan::Listener(plan)) = self.behavior.source.take() else {
                unreachable!("the listener plan was just matched")
            };
            self.behavior
                .effects
                .as_mut()
                .expect("listener declares FileRead")
                .bind_listener(
                    plan,
                    self.listener_entrance
                        .as_ref()
                        .expect("listener entrance")
                        .0
                        .clone(),
                    self.door.closed(),
                    self.listener_positions.clone(),
                );
        }
    }

    fn start_source(&mut self) {
        let Some(journal) = self.journal() else {
            return;
        };
        if self.door.ending().is_some()
            || self.source.is_some()
            || self.restarting.is_some()
            || self.poisoned
        {
            return;
        }
        let Some((entrance, _)) = &self.listener_entrance else {
            return;
        };
        let paused = self.door.closed();
        let started = match self.behavior.source.as_ref() {
            Some(super::source::Plan::Otlp(plan)) => {
                if paused {
                    return;
                }
                plan.start(
                    &self.actor,
                    entrance.clone(),
                    journal.source_custody_root(),
                    self.stream,
                )
            }
            Some(super::source::Plan::Webhook(plan)) => plan.start(entrance.clone(), paused),
            _ => return,
        };
        match started {
            Ok(worker) => {
                if paused {
                    worker.pause(true);
                }
                self.source = Some(worker);
            }
            Err(failure) => self.fell(failure),
        }
    }

    fn restand_source(&mut self) {
        if !self.port.is_live() {
            return;
        }
        match self.source.take() {
            Some(worker) => {
                self.restarting = Some(tokio::task::spawn_blocking(worker.stop()));
            }
            None => self.start_source(),
        }
    }

    async fn next_message(
        inbox: &mut mpsc::UnboundedReceiver<Message>,
        listener: &mut Option<(super::system::Entrance, super::source::Notices)>,
    ) -> Option<Message> {
        match listener {
            Some((_, notices)) => tokio::select! {
                message = inbox.recv() => message,
                notice = notices.recv() => notice,
            },
            None => inbox.recv().await,
        }
    }

    async fn stop_source(
        &mut self,
        inbox: &mut mpsc::UnboundedReceiver<Message>,
        messages: &mut ExitMessages,
    ) {
        self.settle().await;
        if let Some(worker) = self.source.take() {
            self.restarting = Some(tokio::task::spawn_blocking(worker.stop()));
        }
        let mut stopping = self.restarting.take();
        while let Some(worker) = stopping.as_mut() {
            for injection in self.injections.drain(..) {
                let _ = injection
                    .reply
                    .send(Err(self.door.refusal(InjectionFailure::AnswerGone)));
            }
            tokio::select! {
                ended = worker => {
                    if let Err(error) = ended {
                        self.stop(EndReason::Task(error));
                    }
                    break;
                }
                Some(message) = Self::next_message(inbox, &mut self.listener_entrance) => {
                    let _ = self.dispose(message, Some(&mut *messages)).await;
                }
            }
        }
        if let Some((_, mut notices)) = self.listener_entrance.take() {
            notices.close();
            while let Ok(message) = notices.try_recv() {
                let _ = self.dispose(message, Some(&mut *messages)).await;
            }
        }
    }

    fn refused(&mut self, refused: super::source::Refused) {
        if !self.port.is_live() {
            return;
        }
        let at = match self.issuer.observation(self.now, self.revision) {
            Ok(at) => at,
            Err(error) => {
                self.poison(EndReason::Issue(error));
                return;
            }
        };
        let record = DeadLetterRecord::new(
            refused.subject,
            DeadLetterOrigin::new(self.actor.as_actor_id(), refused.inlet),
            refused.reason,
            at.clone(),
        );
        self.write_dead_letter(&record, at);
    }

    fn fell(&mut self, failure: crate::activation_detail::RegistrationFailure) {
        let failure = EndReason::Source(failure);
        self.fail_incarnation(
            circular_protocol::actor_events::ActorHealthReasonCode::SourceFailure,
            failure.detail().to_value(),
            self.sample(),
        );
    }

    async fn refuse_recovery(&mut self, reason: &EndReason) {
        self.own.diagnostics().send(format!(
            "circular-kernel: {:?} was not restored: {reason}",
            self.actor
        ));
        self.faulted = false;
        self.poisoned = false;
        self.end_record = None;
        *self.end_claim.lock().expect("terminal claim") = None;
        if let Some(now) = self.time.query_tick().await {
            self.now = now;
        }
        self.fail_incarnation(
            circular_protocol::actor_events::ActorHealthReasonCode::RecoveryRefused,
            reason.detail().to_value(),
            self.sample(),
        );
        self.settle().await;
    }

    fn sample(&self) -> RecordedInstant {
        let per_second = u128::from(self.time.ticks_per_second().max(1));
        let millis = u128::from(self.now.get()) * 1_000 / per_second;
        RecordedInstant::from_millis(u64::try_from(millis).unwrap_or(u64::MAX))
    }

    fn stop(&mut self, reason: EndReason) -> Next {
        self.own.diagnostics().send(format!(
            "circular-kernel: {:?} stopped: {reason}",
            self.actor
        ));
        self.fault = Some(reason);
        self.faulted = true;
        Next::Stop
    }

    fn gone(&mut self, reason: EndReason) -> Next {
        self.own
            .diagnostics()
            .send(format!("circular-kernel: {:?} ended: {reason}", self.actor));
        self.fault = Some(reason);
        self.faulted = self.port.recorder_alive();
        Next::Stop
    }

    async fn record_fault(&mut self) {
        if let Some(now) = self.time.query_tick().await {
            self.now = now;
        }
        self.fail_incarnation(
            circular_protocol::actor_events::ActorHealthReasonCode::KernelFault,
            self.fault
                .as_ref()
                .map_or(circular_core::Value::Null, |fault| {
                    fault.detail().to_value()
                }),
            self.sample(),
        );
        self.finish_writes().await;
    }

    fn poison(&mut self, fault: EndReason) {
        self.own.diagnostics().send(format!(
            "circular-kernel: {:?} stopped consuming: {fault}",
            self.actor
        ));
        self.fault = Some(fault);
        self.fail_incarnation(
            circular_protocol::actor_events::ActorHealthReasonCode::KernelFault,
            self.fault
                .as_ref()
                .map_or(circular_core::Value::Null, |fault| {
                    fault.detail().to_value()
                }),
            self.sample(),
        );
    }

    fn fail_incarnation(
        &mut self,
        code: circular_protocol::actor_events::ActorHealthReasonCode,
        detail: circular_core::Value,
        at: RecordedInstant,
    ) {
        if std::mem::replace(&mut self.poisoned, true) {
            return;
        }
        self.health.failed(
            circular_protocol::actor_events::ActorHealthReason { code, detail },
            at,
        );
        let entries = self.health.turn_end();
        self.write_health(entries);
        self.restand_source();
    }

    fn life_end(&self) -> Option<LifeEnd> {
        if !self.poisoned {
            return None;
        }
        Some(if self.fault.is_some() {
            LifeEnd::Kernel
        } else {
            LifeEnd::Own
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LifeEnd {
    Kernel,
    Own,
}

fn admission(
    stream: StreamId,
    actor: &NamedActorId,
    delivery: &Delivery,
    observed_at: RecordedInstant,
) -> Result<
    circular_store::Record<circular_store::ProductStore>,
    crate::arrival_commit::ArrivalCommitError,
> {
    let parents: Vec<Stamp<ActorId>> = delivery
        .event
        .causality()
        .parents()
        .iter()
        .map(circular_core::EventId::stamp)
        .cloned()
        .collect();
    crate::product_arrival_journal::admission_record(
        stream,
        actor,
        &delivery.inlet,
        &delivery.edge,
        delivery.event.stamp(),
        &parents,
        circular_store::ArrivalBody::emitted(delivery.event.stamp()),
        &delivery.result,
        observed_at,
    )
}

fn gate_of(flags: circular_plan::ActorFlags) -> circular_runtime::EmissionGate {
    if flags.mute() {
        circular_runtime::EmissionGate::ErrorOnly
    } else {
        circular_runtime::EmissionGate::All
    }
}

fn timer_inlet() -> PortId {
    PortId::try_derived(circular_actors::TIMER_PORT_NAME.to_owned())
        .expect("reserved timer inlet is canonical")
}

pub(crate) fn outcome_inlet() -> PortId {
    PortId::try_derived("_outcome".to_owned()).expect("reserved outcome inlet is canonical")
}

