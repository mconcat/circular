pub(crate) mod edge_depths;
pub(crate) mod pipeline_roots;
pub(crate) mod records;
pub(crate) mod session_signal;
use crate::daemon::declaration::malformed;
use crate::daemon::ledger;
use crate::daemon::session::{SUBSCRIBE_ACK, SUBSCRIPTION_ENDED, SUBSCRIPTION_FRAME, answer_with};
use crate::daemon::subscription_catalog::{
    AUTHORING_COMMITS_TARGET, AnsweredBy, SubscriptionTarget,
};
use circular_core::{Boundary, Ceilings, Value};
use circular_protocol::Partition;
use circular_protocol::declaration_payload::{Accepted, CommandResult, decode_scope_identity};
use circular_protocol::rejection_code::RejectionReason;
#[cfg(test)]
use circular_protocol::subscription_payload::decode_credit;
use circular_protocol::subscription_payload::{
    FrameOrigin, SubscriptionEndReason, SubscriptionEnded, SubscriptionFrame,
};
use circular_protocol::{
    CreditBalance, DeliveryDiscipline, EnvelopeHeader, INITIAL_PROTOCOL_VERSION, PositiveCredit,
    PositiveFrameCount, SubscriptionAction, SubscriptionEndReason as FsmEndReason, SubscriptionFsm,
    SubscriptionTerminationDomain,
};
use circular_transport::{LocalByteStream, OwnerLocalChannelId, SessionIoError, write_envelope};
use engine::authoring_assembly::ledger as authoring;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FrameCredits(pub(crate) u32);

impl PositiveFrameCount for FrameCredits {
    fn is_positive(&self) -> bool {
        self.0 > 0
    }
}

impl CreditBalance for FrameCredits {
    fn zero() -> Self {
        Self(0)
    }

    fn is_zero(&self) -> bool {
        self.0 == 0
    }

    fn checked_add(&self, amount: &Self) -> Option<Self> {
        self.0.checked_add(amount.0).map(Self)
    }

    fn checked_consume_frame(&self) -> Option<Self> {
        self.0.checked_sub(1).map(Self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DaemonSubscriptionTermination;

impl SubscriptionTerminationDomain for DaemonSubscriptionTermination {
    type ResetFloorOrCursor = u64;
    type StructureCursor = u64;
    type AuthoringEnvironment = Vec<u8>;
}

type FlowFsm = SubscriptionFsm<DaemonSubscriptionTermination, FrameCredits, u64, u16>;

fn credit_flow(anchor: u64) -> FlowFsm {
    let mut flow = FlowFsm::new(DeliveryDiscipline::Credit, anchor);
    flow.opened().expect("a newly constructed flow opens once");
    flow
}

pub(crate) struct Subscription {
    diagnostics: crate::daemon::session::Output,
    pub(crate) source: SubscriptionSource,
    flow: FlowFsm,
    correlation: u32,
    lens: Option<u32>,
}

impl Subscription {
    pub(crate) const fn lens(&self) -> Option<u32> {
        self.lens
    }
}

pub(crate) enum SubscriptionSource {
    PipelineRoots {
        feed: pipeline_roots::Feed,
    },
    SessionSignal {
        feed: session_signal::Feed,
    },
    Records {
        reader: records::Records,
    },
    ActorEvents {
        next: circular_store::SurfaceSequence,
        opened: Option<ledger::ReadBound>,
    },
    DisplayFrames {
        next: circular_store::SurfaceSequence,
    },
    EdgeDepths {
        feed: edge_depths::Feed,
    },
    AuthoringCommits {
        scope: Vec<circular_protocol::declaration_payload::ScopeSegment>,
        position: AuthoringPosition,
        live_cut: u64,
        reset_floor: Option<u64>,
    },
}

#[derive(Clone)]
pub(crate) struct AuthoringPosition {
    fold: Arc<crate::kernel::edit::Reading>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.flow.session_closed(0);
    }
}

#[derive(Default)]
pub(crate) struct Subscriptions(std::collections::BTreeMap<u32, Subscription>);

impl Subscriptions {
    pub(crate) fn bind_output(
        &mut self,
        correlation: u32,
        output: &crate::daemon::session::Output,
    ) {
        if let Some(subscription) = self.0.get_mut(&correlation) {
            subscription.diagnostics = output.clone();
        }
    }
    pub(crate) fn contains(&self, correlation: u32) -> bool {
        self.0.contains_key(&correlation)
    }

    pub(crate) fn slot<R>(
        &mut self,
        correlation: u32,
        use_slot: impl FnOnce(&mut Option<Subscription>) -> R,
    ) -> R {
        let mut slot = self.0.remove(&correlation);
        let result = use_slot(&mut slot);
        if let Some(subscription) = slot {
            self.0.insert(correlation, subscription);
        }
        result
    }

    pub(crate) fn each(
        &mut self,
        mut use_slot: impl FnMut(&mut Option<Subscription>) -> Result<(), SessionIoError>,
    ) -> Result<Vec<u32>, SessionIoError> {
        let correlations: Vec<u32> = self.0.keys().copied().collect();
        let mut ended = Vec::new();
        for correlation in correlations {
            self.slot(correlation, &mut use_slot)?;
            if !self.contains(correlation) {
                ended.push(correlation);
            }
        }
        Ok(ended)
    }

    #[cfg(test)]
    pub(crate) fn get(&self, correlation: u32) -> Option<&Subscription> {
        self.0.get(&correlation)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
}

pub(crate) fn answer_subscription(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    result: CommandResult,
) -> Result<(), circular_transport::SessionIoError> {
    answer_with(stream, header, SUBSCRIBE_ACK, result)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn subscribe_decoded(
    open: circular_protocol::subscription_payload::Subscribe,
    correlation: u32,
    server: Option<&ledger::ServerRead>,
    authoring: &authoring::AuthoringState,
    retained: &crate::kernel::edit::History,
    live: &mut Option<Subscription>,
    lens: Option<&crate::daemon::replay::ReplayLens>,
    project: [u8; 32],
) -> CommandResult {
    let Some(target) = crate::daemon::subscription_catalog::resolve(&open.target) else {
        return CommandResult::Rejected(RejectionReason::Unresolved.reject(
            Partition::Subscription,
            format!("no target named {:?} is registered", open.target),
        ));
    };
    if target.answered_by() == AnsweredBy::StateJournal {
        return malformed(format!(
            "{} requires the state journal reader",
            target.name()
        ));
    }
    if target.answered_by() == AnsweredBy::Actors {
        return malformed(format!(
            "{} requires the standing members and the session wake",
            target.name()
        ));
    }
    let unrecorded = || match lens {
        None => Ok(circular_store::SurfaceSequence::from_index(0)),
        Some(_) => Err(CommandResult::Rejected(
            RejectionReason::Unresolved
                .reject(
                    Partition::Subscription,
                    "the stream used by this replay is no longer available".to_owned(),
                )
                .hint(
                    "end the replay and start one from a timeline.at coordinate of the held stream"
                        .to_owned(),
                ),
        )),
    };
    match (target, server) {
        (SubscriptionTarget::PipelineRoots, _) => {
            return CommandResult::Rejected(RejectionReason::TargetMismatch.reject(
                Partition::Subscription,
                "pipeline.roots requires a daemon session",
            ));
        }
        (SubscriptionTarget::Records, _) => {
            unreachable!("the state journal target is answered by the session port")
        }
        (SubscriptionTarget::EdgeDepths | SubscriptionTarget::SessionSignal, _) => {
            unreachable!("the members' target is answered by the session port")
        }
        (SubscriptionTarget::AuthoringCommits, _) if open.lens.is_some() => {
            CommandResult::Rejected(RejectionReason::Malformed.reject(
                Partition::Subscription,
                format!("{AUTHORING_COMMITS_TARGET} does not support a replay lens"),
            ))
        }
        (SubscriptionTarget::ActorEvents, server) => {
            let mark = match server.map_or_else(unrecorded, |standing| feed_mark(standing, lens)) {
                Ok(mark) => mark,
                Err(rejected) => return rejected,
            };
            let opened = lens
                .filter(|lens| {
                    server.is_some_and(|standing| lens.stream() == standing.stream().get())
                })
                .map(|lens| lens.position().clone());
            *live = Some(Subscription {
                diagnostics: Default::default(),
                source: crate::daemon::subscription::SubscriptionSource::ActorEvents {
                    next: mark,
                    opened,
                },
                flow: credit_flow(mark.get()),
                correlation,
                lens: open.lens,
            });
            CommandResult::Accepted(Accepted::Nothing)
        }
        (SubscriptionTarget::DisplayFrames, server) => {
            let mark = match server.map_or_else(unrecorded, |standing| feed_mark(standing, lens)) {
                Ok(mark) => mark,
                Err(rejected) => return rejected,
            };
            *live = Some(Subscription {
                diagnostics: Default::default(),
                source: crate::daemon::subscription::SubscriptionSource::DisplayFrames {
                    next: mark,
                },
                flow: credit_flow(mark.get()),
                correlation,
                lens: open.lens,
            });
            CommandResult::Accepted(Accepted::Nothing)
        }
        (SubscriptionTarget::AuthoringCommits, _) => {
            let (scope, after, after_project) = match authoring_commit_args(open.args) {
                Ok(args) => args,
                Err(message) => return malformed(message),
            };
            if after_project != project {
                let reason = RejectionReason::ForeignPipeline;
                return CommandResult::Rejected(
                    reason.reject(Partition::Subscription, reason.message()),
                );
            }
            if after > authoring.cursor() {
                return CommandResult::Rejected(RejectionReason::Malformed.reject(
                    Partition::Subscription,
                    format!(
                        "{AUTHORING_COMMITS_TARGET}.after {after} is beyond current cursor {}",
                        authoring.cursor()
                    ),
                ));
            }
            if !authoring.scope_exists(&scope) {
                return CommandResult::Rejected(RejectionReason::Unresolved.reject(
                    Partition::Subscription,
                    format!("{AUTHORING_COMMITS_TARGET} target scope does not exist"),
                ));
            }
            let published =
                usize::try_from(authoring.cursor()).expect("edit cursor fits the retained index");
            let first_retained = if published == 0 {
                authoring.cursor().saturating_add(1)
            } else {
                1
            };
            let reset_floor = (after.saturating_add(1) < first_retained).then_some(first_retained);
            let next_index = retained.index_after(after).min(published);
            let fold = match retained.reading_at(next_index as u64) {
                Ok(fold) => fold,
                Err(message) => return malformed(message),
            };
            *live = Some(Subscription {
                diagnostics: Default::default(),
                source: crate::daemon::subscription::SubscriptionSource::AuthoringCommits {
                    scope,
                    position: AuthoringPosition {
                        fold: Arc::new(fold),
                    },
                    live_cut: authoring.cursor(),
                    reset_floor,
                },
                flow: credit_flow(authoring.cursor()),
                correlation,
                lens: None,
            });
            CommandResult::Accepted(Accepted::Nothing)
        }
    }
}

fn feed_mark(
    standing: &ledger::ServerRead,
    lens: Option<&crate::daemon::replay::ReplayLens>,
) -> Result<circular_store::SurfaceSequence, CommandResult> {
    match lens {
        None => Ok(standing.mark()),
        Some(lens) if lens.stream() == standing.stream().get() => Ok(
            circular_store::SurfaceSequence::from_index(lens.position().end()),
        ),
        Some(_) => Err(CommandResult::Rejected(
            RejectionReason::Unresolved
                .reject(
                    Partition::Subscription,
                    "the stream used by this replay is no longer available".to_owned(),
                )
                .hint(
                    "end the replay and start one from a timeline.at coordinate of the held stream"
                        .to_owned(),
                ),
        )),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LensMove {
    Rewound { floor: u64 },
    Closed,
}

pub(crate) fn end_lens_feeds(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    subscriptions: &mut Subscriptions,
    lens: u32,
    moved: LensMove,
) -> Result<Vec<u32>, SessionIoError> {
    subscriptions.each(|live| {
        if live.as_ref().and_then(Subscription::lens) != Some(lens) {
            return Ok(());
        }
        if records::end_for_lens(stream, live, moved)? {
            return Ok(());
        }
        let Some(Subscription {
            source:
                SubscriptionSource::ActorEvents { next, .. }
                | SubscriptionSource::DisplayFrames { next },
            flow,
            correlation,
            ..
        }) = live.as_mut()
        else {
            return Ok(());
        };
        let correlation = *correlation;
        let (fsm, reason, anchor) = match moved {
            LensMove::Rewound { floor } => (
                FsmEndReason::ResetRequired {
                    floor_or_cursor: floor,
                },
                SubscriptionEndReason::ResetRequired {
                    floor_or_cursor: floor.to_be_bytes().to_vec(),
                },
                floor,
            ),
            LensMove::Closed => (
                FsmEndReason::TargetGone,
                SubscriptionEndReason::TargetGone,
                next.get(),
            ),
        };
        let _ = flow.end(fsm, 0);
        write_subscription_end_at(
            stream,
            correlation,
            &SubscriptionEnded {
                reason,
                code: RejectionReason::Unresolved.number_in(Partition::Subscription),
                anchor: anchor.to_be_bytes().to_vec(),
            },
        )?;
        *live = None;
        Ok(())
    })
}

fn authoring_commit_args(
    args: Value,
) -> Result<
    (
        Vec<circular_protocol::declaration_payload::ScopeSegment>,
        u64,
        [u8; 32],
    ),
    String,
> {
    let Value::Object(object) = args else {
        return Err(format!("Pass an object to {AUTHORING_COMMITS_TARGET}"));
    };
    let mut fields = object.into_map();
    let after = match fields.remove("after") {
        Some(Value::Int(value)) if value >= 0 => u64::try_from(value)
            .map_err(|_| format!("{AUTHORING_COMMITS_TARGET}.after exceeds u64"))?,
        Some(_) => {
            return Err(format!(
                "{AUTHORING_COMMITS_TARGET}.after is not a non-negative Int"
            ));
        }
        None => return Err(format!("{AUTHORING_COMMITS_TARGET}.after is absent")),
    };
    let project = match fields.remove("project") {
        Some(Value::Bytes(bytes)) => <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| {
            format!("{AUTHORING_COMMITS_TARGET}.project is not the 32-byte project of a pipeline")
        })?,
        Some(_) => {
            return Err(format!(
                "{AUTHORING_COMMITS_TARGET}.project is not the 32-byte project of a pipeline"
            ));
        }
        None => return Err(format!("{AUTHORING_COMMITS_TARGET}.project is absent")),
    };
    let scope = decode_scope_identity(
        fields
            .remove("scope")
            .ok_or_else(|| format!("{AUTHORING_COMMITS_TARGET}.scope is absent"))?,
    )
    .map_err(|error| format!("{AUTHORING_COMMITS_TARGET}.scope: {error}"))?;
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(format!(
            "{AUTHORING_COMMITS_TARGET} has an unknown argument {unknown:?}"
        ));
    }
    Ok((scope, after, project))
}

#[derive(Debug)]
enum FrameFailure {
    Closed,
    Rejected(RejectionReason),
    Transport(SessionIoError),
}
fn write_subscription_frame_at(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    correlation: u32,
    frame: &SubscriptionFrame,
    flow: &mut FlowFsm,
    anchor: u64,
) -> Result<bool, FrameFailure> {
    let encoded = frame
        .encode(Ceilings::for_boundary(Boundary::Wire))
        .map_err(|_| FrameFailure::Rejected(RejectionReason::QueryResultEncodingFailed))?;
    let mut next_flow = flow.clone();
    match next_flow.observe(anchor) {
        Ok(SubscriptionAction::Emit) => {}
        Ok(SubscriptionAction::Backpressured) => return Ok(false),
        Err(_) => return Err(FrameFailure::Closed),
    }
    write_envelope(
        stream,
        OwnerLocalChannelId::new(1),
        INITIAL_PROTOCOL_VERSION,
        SUBSCRIPTION_FRAME,
        correlation,
        &encoded,
    )
    .map_err(FrameFailure::Transport)?;
    *flow = next_flow;
    Ok(true)
}

fn withdraw_subscription(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    flow: &mut FlowFsm,
    correlation: u32,
    reason: RejectionReason,
    records: Option<&records::Records>,
) -> Result<PumpResult, SessionIoError> {
    if matches!(
        flow.phase(),
        circular_protocol::SubscriptionPhase::Closed(_)
    ) {
        return Ok(PumpResult::Ended);
    }
    let code = reason.number_in(Partition::Subscription);
    flow.end(FsmEndReason::Withdrawn, code as u16)
        .expect("an installed subscription has opened and can be withdrawn");
    write_flow_end(
        stream,
        flow,
        correlation,
        SubscriptionEndReason::Withdrawn,
        code,
        records,
    )?;
    Ok(PumpResult::Ended)
}

fn write_flow_end(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    flow: &FlowFsm,
    correlation: u32,
    reason: SubscriptionEndReason,
    code: u32,
    records: Option<&records::Records>,
) -> Result<(), SessionIoError> {
    let circular_protocol::SubscriptionPhase::Closed(termination) = flow.phase() else {
        unreachable!("end closed the flow")
    };
    let anchor = match records {
        Some(reader) => reader.encoded_cursor()?,
        None => termination.last_anchor().to_be_bytes().to_vec(),
    };
    write_subscription_end_at(
        stream,
        correlation,
        &SubscriptionEnded {
            reason,
            code,
            anchor,
        },
    )
}

fn write_subscription_end_at(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    correlation: u32,
    ended: &SubscriptionEnded,
) -> Result<(), SessionIoError> {
    let encoded = ended
        .encode(Ceilings::for_boundary(Boundary::Wire))
        .map_err(ending_encoding_error)?;
    write_envelope(
        stream,
        OwnerLocalChannelId::new(1),
        INITIAL_PROTOCOL_VERSION,
        SUBSCRIPTION_ENDED,
        correlation,
        &encoded,
    )
}

fn ending_encoding_error(error: circular_core::CodecError) -> SessionIoError {
    SessionIoError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, error))
}

#[cfg(test)]
pub(crate) fn credit(payload: &[u8], live: &mut Option<Subscription>) -> CommandResult {
    match decode_credit(payload, Ceilings::for_boundary(Boundary::Wire)) {
        Ok(grant) => grant_credit(
            PositiveCredit::try_new(FrameCredits(grant.frames))
                .expect("wire decoder admits only positive frame credit"),
            live,
        ),
        Err(rejection) => malformed(format!("{rejection:?}")),
    }
}

pub(crate) fn grant_credit(
    credit: PositiveCredit<FrameCredits>,
    live: &mut Option<Subscription>,
) -> CommandResult {
    let Some(subscription) = live.as_mut() else {
        return CommandResult::Rejected(RejectionReason::Unresolved.reject(
            Partition::Subscription,
            "there is no live subscription for this correlation".to_owned(),
        ));
    };
    let flow = &mut subscription.flow;
    if let Err(reason) = flow.grant_credit(&credit) {
        return CommandResult::Rejected(RejectionReason::Malformed.reject(
            Partition::Subscription,
            format!("credit transition rejected: {reason:?}"),
        ));
    }
    CommandResult::Accepted(Accepted::Nothing)
}

/// Owned frames projected from one published immutable prefix.
/// No world lock, cursor transition, or flow transition occurs here.
struct PreparedFrames<C> {
    frames: Vec<PreparedFrame<C>>,
    pending: u64,
    scanned_to: Option<C>,
    reset: Option<(u64, u64)>,
    failure: Option<RejectionReason>,
}

impl<C> Default for PreparedFrames<C> {
    fn default() -> Self {
        Self {
            frames: Vec::new(),
            pending: 0,
            scanned_to: None,
            reset: None,
            failure: None,
        }
    }
}

struct PreparedFrame<C> {
    frame: SubscriptionFrame,
    anchor: u64,
    next_cursor: C,
    retires_scope: bool,
}

pub(crate) enum PumpResult {
    Open { pending: u64 },
    Ended,
}

impl PumpResult {
    fn finish(self, live: &mut Option<Subscription>) -> u64 {
        match self {
            Self::Open { pending } => pending,
            Self::Ended => {
                *live = None;
                0
            }
        }
    }
}

pub(crate) fn after(surface: circular_store::SurfaceSequence) -> circular_store::SurfaceSequence {
    circular_store::SurfaceSequence::from_index(
        usize::try_from(surface.get()).unwrap_or(usize::MAX),
    )
}

fn feed_read_rejection(error: &circular_store::SqliteJournalError) -> RejectionReason {
    use circular_store::SqliteJournalError as E;
    match error {
        E::UnsupportedJournalFormat { .. }
        | E::UnsupportedRecordFormat { .. }
        | E::WrongApplicationId { .. }
        | E::UnsupportedSchema { .. }
        | E::SchemaObjects { .. }
        | E::Integrity { .. }
        | E::MetadataRows { .. }
        | E::MetadataSequenceMismatch { .. }
        | E::SequenceOutOfRange(_)
        | E::SequenceGap { .. }
        | E::PayloadChecksum { .. } => RejectionReason::JournalFormatRejected,
        _ => RejectionReason::SubscriptionFailed,
    }
}

fn prepare_credit_feed(
    server: Option<&ledger::ServerRead>,
    next: circular_store::SurfaceSequence,
    limit: usize,
    lens: Option<&crate::daemon::replay::ReplayLens>,
    opened: Option<&ledger::ReadBound>,
    feed: fn(
        &ledger::ServerRead,
        circular_store::SurfaceSequence,
        usize,
        Option<(Option<&ledger::ReadBound>, &ledger::ReadBound)>,
    ) -> Result<ledger::LiveFeedPage, circular_store::SqliteJournalError>,
    diagnostics: &crate::daemon::session::Output,
) -> PreparedFrames<circular_store::SurfaceSequence> {
    let Some(standing) = server else {
        return PreparedFrames::default();
    };
    if limit == 0 {
        return PreparedFrames::default();
    }
    let (bound, origin) = match lens {
        Some(lens) if lens.stream() == standing.stream().get() => {
            (Some((opened, lens.position())), FrameOrigin::Retained)
        }
        Some(_) => return PreparedFrames::default(),
        None => (None, FrameOrigin::Live),
    };
    let page = match feed(standing, next, limit, bound) {
        Ok(page) => page,
        Err(error) => {
            diagnostics.send(format!(
                "circular-daemon: subscription feed read failed: {error}"
            ));
            return PreparedFrames {
                failure: Some(feed_read_rejection(&error)),
                ..PreparedFrames::default()
            };
        }
    };
    let pending = page.pending;
    let frames = page
        .frames
        .into_iter()
        .enumerate()
        .map(|(offset, (surface, body))| PreparedFrame {
            frame: SubscriptionFrame::Credit {
                pending_after: pending - offset as u64 - 1,
                origin,
                payload: body,
            },
            anchor: surface.get(),
            next_cursor: after(surface),
            retires_scope: false,
        })
        .collect();
    PreparedFrames {
        frames,
        pending,
        ..PreparedFrames::default()
    }
}

fn prepare_authoring(
    scope: &[circular_protocol::declaration_payload::ScopeSegment],
    position: &AuthoringPosition,
    live_cut: u64,
    reset_floor: Option<u64>,
    limit: usize,
    authoring: &authoring::AuthoringState,
    retained: &crate::kernel::edit::History,
    diagnostics: &crate::daemon::session::Output,
) -> PreparedFrames<AuthoringPosition> {
    if let Some(floor) = reset_floor {
        return PreparedFrames {
            reset: Some((floor, authoring.cursor())),
            ..PreparedFrames::default()
        };
    }
    let published =
        usize::try_from(authoring.cursor()).expect("edit cursor fits the retained index");
    let mut reading = position.fold.as_ref().clone();
    let mut prepared = PreparedFrames::default();
    let mut count = 0;
    let mut retired = false;
    let mut scanned = false;
    let mut encoding_failure = None;
    while !retired {
        let read = retained
            .next_edit(&mut reading, published as u64)
            .and_then(|delta| {
                delta
                    .map(|delta| {
                        let commit = reading
                            .state()?
                            .last_commit()
                            .ok_or("accepted edit has no terminal commit")?;
                        Ok((delta, commit))
                    })
                    .transpose()
            });
        let (delta, commit) = match read {
            Ok(Some(read)) => read,
            Ok(None) => break,
            Err(reason) => {
                diagnostics.send(format!(
                    "circular-daemon: retained authoring commit is unreadable: {reason}"
                ));
                return PreparedFrames {
                    failure: Some(RejectionReason::JournalFormatRejected),
                    ..PreparedFrames::default()
                };
            }
        };
        let affects_scope = commit.affects_scope(scope);
        if affects_scope {
            count += 1;
            retired = commit.retires_scope(scope);
        }
        if prepared.frames.len() >= limit || encoding_failure.is_some() {
            continue;
        }
        if !affects_scope {
            scanned = true;
            continue;
        }
        let frame = match reading.state().and_then(|state| {
            state
                .current_plan()
                .and_then(|plan| {
                    commit.frame(
                        &plan,
                        &delta,
                        scope,
                        0,
                        if commit.cursor <= live_cut {
                            FrameOrigin::Retained
                        } else {
                            FrameOrigin::Live
                        },
                    )
                })
                .map_err(|rejection| rejection.to_string())
        }) {
            Ok(frame) => frame,
            Err(reason) => {
                encoding_failure = Some(reason);
                continue;
            }
        };
        prepared.frames.push(PreparedFrame {
            frame,
            anchor: commit.cursor,
            next_cursor: AuthoringPosition {
                fold: Arc::new(reading.clone()),
            },
            retires_scope: retired,
        });
        scanned = true;
    }
    if let Some(reason) = encoding_failure {
        diagnostics.send(format!(
            "circular-daemon: authoring commit frame did not encode: {reason}"
        ));
        prepared.failure = Some(RejectionReason::QueryResultEncodingFailed);
    }
    prepared.pending = count;
    for (offset, frame) in prepared.frames.iter_mut().enumerate() {
        if let SubscriptionFrame::Credit { pending_after, .. } = &mut frame.frame {
            *pending_after = count - offset as u64 - 1;
        }
    }
    if scanned && prepared.failure.is_none() {
        prepared.scanned_to = if prepared.frames.len() >= limit || retired {
            prepared
                .frames
                .last()
                .map(|frame| frame.next_cursor.clone())
        } else {
            Some(AuthoringPosition {
                fold: Arc::new(reading),
            })
        };
    }
    prepared
}

/// Session-local phase two: gate → write → commit credit and cursor.
/// Both polling and Credit requests use this path, preserving wire order.
fn pump_prepared<C>(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    cursor: &mut C,
    flow: &mut FlowFsm,
    correlation: u32,
    prepared: PreparedFrames<C>,
) -> Result<PumpResult, SessionIoError> {
    if let Some(reason) = prepared.failure {
        return withdraw_subscription(stream, flow, correlation, reason, None);
    }
    let mut remaining = prepared.pending;
    if let Some((floor, anchor)) = prepared.reset {
        let _ = flow.end(
            FsmEndReason::ResetRequired {
                floor_or_cursor: floor,
            },
            0,
        );
        write_subscription_end_at(
            stream,
            correlation,
            &SubscriptionEnded {
                reason: SubscriptionEndReason::ResetRequired {
                    floor_or_cursor: floor.to_be_bytes().to_vec(),
                },
                code: RejectionReason::Unresolved.number_in(Partition::Subscription),
                anchor: anchor.to_be_bytes().to_vec(),
            },
        )?;
        return Ok(PumpResult::Ended);
    }
    for pending in prepared.frames {
        match write_subscription_frame_at(stream, correlation, &pending.frame, flow, pending.anchor)
        {
            Ok(true) => {}
            Ok(false) => return Ok(PumpResult::Open { pending: remaining }),
            Err(FrameFailure::Rejected(reason)) => {
                return withdraw_subscription(stream, flow, correlation, reason, None);
            }
            Err(FrameFailure::Closed) => return Ok(PumpResult::Ended),
            Err(FrameFailure::Transport(error)) => return Err(error),
        }
        remaining -= 1;
        *cursor = pending.next_cursor;
        if pending.retires_scope {
            let _ = flow.end(
                FsmEndReason::ScopeGone {
                    cursor: pending.anchor,
                },
                0,
            );
            write_subscription_end_at(
                stream,
                correlation,
                &SubscriptionEnded {
                    reason: SubscriptionEndReason::ScopeGone {
                        cursor: pending.anchor.to_be_bytes().to_vec(),
                    },
                    code: RejectionReason::Unresolved.number_in(Partition::Subscription),
                    anchor: pending.anchor.to_be_bytes().to_vec(),
                },
            )?;
            return Ok(PumpResult::Ended);
        }
    }
    if let Some(scanned_to) = prepared.scanned_to {
        *cursor = scanned_to;
    }
    Ok(PumpResult::Open { pending: remaining })
}

/// These owned feeds have no journal cursor and read no journal. `pipeline.roots`
/// reads what each root published (its execution and System's own fold projection).
pub(crate) fn pump_unrecorded(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    live: &mut Option<Subscription>,
) -> Result<Option<u64>, SessionIoError> {
    let Some(Subscription {
        source,
        flow,
        correlation,
        ..
    }) = live.as_mut()
    else {
        return Ok(Some(0));
    };
    let result = match source {
        SubscriptionSource::PipelineRoots { feed } => {
            pipeline_roots::pump(stream, feed, flow, *correlation)
        }
        SubscriptionSource::EdgeDepths { feed } => {
            edge_depths::pump(stream, feed, flow, *correlation)
        }
        SubscriptionSource::SessionSignal { feed } => {
            session_signal::pump(stream, feed, flow, *correlation)
        }
        _ => return Ok(None),
    }?;
    Ok(Some(result.finish(live)))
}

pub(crate) fn pump_subscription(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    live: &mut Option<Subscription>,
    server: Option<&ledger::ServerRead>,
    authoring: &authoring::AuthoringState,
    retained: &crate::kernel::edit::History,
    records: &records::Sources,
    lens: Option<&crate::daemon::replay::ReplayLens>,
) -> Result<u64, SessionIoError> {
    if let Some(pending) = pump_unrecorded(stream, live)? {
        return Ok(pending);
    }
    let Some(Subscription {
        source,
        flow,
        correlation,
        diagnostics,
        ..
    }) = live.as_mut()
    else {
        return Ok(0);
    };
    let result = match source {
        SubscriptionSource::Records { reader } => {
            records::pump_reader(stream, reader, flow, *correlation, records)
        }
        SubscriptionSource::ActorEvents { next, opened } => {
            let prepared = prepare_credit_feed(
                server,
                *next,
                flow.credit().0 as usize,
                lens,
                opened.as_ref(),
                ledger::ServerRead::actor_events_feed_within,
                diagnostics,
            );
            pump_prepared(stream, next, flow, *correlation, prepared)
        }
        SubscriptionSource::DisplayFrames { next } => {
            let prepared = prepare_credit_feed(
                server,
                *next,
                flow.credit().0 as usize,
                lens,
                None,
                ledger::ServerRead::display_frames_feed_within,
                diagnostics,
            );
            pump_prepared(stream, next, flow, *correlation, prepared)
        }
        SubscriptionSource::PipelineRoots { .. }
        | SubscriptionSource::EdgeDepths { .. }
        | SubscriptionSource::SessionSignal { .. } => {
            unreachable!("owned feed already pumped")
        }
        SubscriptionSource::AuthoringCommits {
            scope,
            position,
            live_cut,
            reset_floor,
        } => {
            let prepared = prepare_authoring(
                scope,
                position,
                *live_cut,
                *reset_floor,
                flow.credit().0 as usize,
                authoring,
                retained,
                diagnostics,
            );
            pump_prepared(stream, position, flow, *correlation, prepared)
        }
    }?;
    Ok(result.finish(live))
}

pub(crate) fn unsubscribe_live(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    live: &mut Option<Subscription>,
) -> Result<CommandResult, SessionIoError> {
    let answer = unsubscribe_flow(live);
    if matches!(answer, CommandResult::Accepted(_))
        && let Some(subscription) = live.take()
    {
        let records = match &subscription.source {
            SubscriptionSource::Records { reader } => Some(reader),
            _ => None,
        };
        write_flow_end(
            stream,
            &subscription.flow,
            subscription.correlation,
            SubscriptionEndReason::ByClient,
            0,
            records,
        )?;
    }
    Ok(answer)
}

fn unsubscribe_flow(live: &mut Option<Subscription>) -> CommandResult {
    let Some(subscription) = live.as_mut() else {
        return CommandResult::Rejected(RejectionReason::Unresolved.reject(
            Partition::Subscription,
            "there is no live subscription for this correlation".to_owned(),
        ));
    };
    let flow = &mut subscription.flow;
    match flow.unsubscribe(0) {
        Ok(()) => CommandResult::Accepted(Accepted::Nothing),
        Err(reason) => CommandResult::Rejected(RejectionReason::Unresolved.reject(
            Partition::Subscription,
            format!("unsubscribe transition rejected: {reason:?}"),
        )),
    }
}

