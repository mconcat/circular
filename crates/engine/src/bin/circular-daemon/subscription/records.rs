//! Record-backed credit subscription. No actor or World handle is accepted.
use super::*;
use circular_protocol::Partition;
use circular_protocol::rejection_code::RejectionReason;
use circular_store::{
    ArrivalProjection, ClassKey, ObservationFact, ProductRecordCodec, ProductStore, Record,
    StoredRow,
};
use std::collections::VecDeque;
#[cfg(test)]
use std::path::{Path, PathBuf};

mod query;
pub(crate) use query::FrozenRecords;

pub(crate) use crate::daemon::subscription_catalog::RECORDS_TARGET as TARGET;

/// The fact bytes stay intact; observations carry their bucket and, when present, the daemon's
/// projection of the record under its published name.
#[derive(Clone, Debug, PartialEq)]
enum ItemBody {
    Record(Vec<u8>, Option<(&'static str, Value)>),
    Approval(Value),
}
impl ItemBody {
    fn approval(opening: &engine::RuntimeApprovalOpening) -> Result<Self, ReadFailure> {
        use crate::daemon::approval::{cause, emitter, key_value};
        use circular_protocol::approval_payload::{cause_value, emitter_value};
        let cause = cause(&opening.emitter, Some(opening.cause));
        let fields = [
            (
                "item",
                key_value(&opening.item).map_err(|detail| detail.code().to_owned())?,
            ),
            (
                "emitter",
                emitter_value(&emitter(&opening.emitter)?)
                    .map_err(|e| ReadFailure::encoding(format!("approval emitter: {e:?}")))?,
            ),
            (
                "target_effect",
                key_value(&opening.target_effect).map_err(|detail| detail.code().to_owned())?,
            ),
            (
                "cause",
                cause_value(cause.as_ref())
                    .map_err(|e| ReadFailure::encoding(format!("approval cause: {e:?}")))?,
            ),
        ];
        Ok(Self::Approval(
            Value::object(fields).expect("distinct opening fields"),
        ))
    }

    fn record(
        record: &Record<ProductStore>,
        bytes: Vec<u8>,
        approvals: Option<&engine::RuntimeApprovalQueue>,
    ) -> Result<Self, ReadFailure> {
        use crate::kernel::system::SystemBody;
        use circular_core::BuiltinObservationName as N;
        let projection = match record.header().key() {
            ClassKey::Boundary(circular_store::BoundaryKey::Arrival { origin, .. })
                if matches!(
                    origin.as_ref(),
                    circular_store::ArrivalKey::EffectOutcome { .. }
                ) =>
            {
                let mut event = crate::daemon::ledger::actor_event_body(record)?
                    .ok_or_else(|| ReadFailure::invalid("effect outcome has no actor event"))?;
                crate::daemon::ledger::actor_event_summaries(
                    std::iter::once(&mut event),
                    approvals,
                );
                Some(("actor_event", event))
            }
            ClassKey::Boundary(circular_store::BoundaryKey::Arrival { origin, .. })
                if matches!(
                    origin.as_ref(),
                    circular_store::ArrivalKey::Capability { .. }
                ) =>
            {
                Some((
                    "system",
                    capability_projection(record).map_err(ReadFailure::invalid)?,
                ))
            }
            ClassKey::Observation(circular_store::ObservationKey::StreamItem(_, _, item))
                if matches!(item.kind(), N::EditAccepted | N::EditRejected) =>
            {
                Some((
                    "system",
                    disposition_projection(record).map_err(ReadFailure::invalid)?,
                ))
            }
            ClassKey::Observation(circular_store::ObservationKey::StreamItem(_, _, item))
                if matches!(
                    item.kind(),
                    N::SystemActivationOutcome
                        | N::SystemRevisionAdoptionOutcome
                        | N::SystemRecoveryOutcome
                        | N::SystemPauseAccepted
                        | N::SystemResumeAccepted
                        | N::SystemRecordRejected
                ) =>
            {
                SystemBody::read(record)
                    .map_err(ReadFailure::invalid)?
                    .map(|body| {
                        let mut fields = vec![
                            ("producer", Value::string("pipeline")),
                            (
                                "kind",
                                Value::string(
                                    item.kind()
                                        .as_str()
                                        .strip_prefix("system_")
                                        .expect("System catalog prefix"),
                                ),
                            ),
                        ];
                        let revision = match body {
                            SystemBody::Outcome {
                                revision, result, ..
                            } => {
                                fields.push((
                                    "code",
                                    result.err().map_or(Value::Null, |reason| {
                                        Value::UInt(u64::from(
                                            reason
                                                .code_in(Partition::Query)
                                                .expect("System outcome code"),
                                        ))
                                    }),
                                ));
                                revision
                            }
                            SystemBody::PauseAccepted { force } => {
                                fields.push(("force", Value::Bool(force)));
                                record.header().at().revision()
                            }
                            SystemBody::RecordRejected { record: rejected } => {
                                fields.push(("record", Value::string(rejected.as_str())));
                                record.header().at().revision()
                            }
                            SystemBody::ResumeAccepted => record.header().at().revision(),
                        };
                        fields.push(("revision", Value::UInt(revision.get())));
                        (
                            "system",
                            Value::object(fields).expect("distinct System fields"),
                        )
                    })
            }
            _ => wall_clock(record)
                .map_err(ReadFailure::invalid)?
                .map(|pair| ("wall_clock", pair)),
        };
        Ok(Self::Record(bytes, projection))
    }
    /// Query and subscription publish the same projection of the recorded envelope.
    fn payload(&self, cursor: Value) -> Result<Value, ReadFailure> {
        let (bytes, projection) = match self {
            Self::Record(bytes, projection) => (bytes, projection),
            Self::Approval(approval) => {
                return Ok(
                    Value::object([("cursor", cursor), ("approval", approval.clone())])
                        .expect("distinct opening item fields"),
                );
            }
        };
        let envelope = circular_store::decode_envelope(bytes)
            .map_err(|e| ReadFailure::invalid(format!("records envelope: {e:?}")))?;
        let mut fields = vec![("cursor", cursor), ("fact", Value::Bytes(bytes.clone()))];
        if let Some(bucket) = envelope.observation_bucket {
            fields.push(("observation_bucket", Value::UInt(bucket.millis())));
        }
        if let Some((name, value)) = projection {
            fields.push((name, value.clone()));
        }
        Ok(Value::object(fields).expect("distinct records fields"))
    }
}

/// Keep storage failures typed until the shared subscription classifier sees them.
#[derive(Clone, Debug)]
pub(crate) struct ReadFailure {
    reason: RejectionReason,
    message: String,
}
impl ReadFailure {
    fn malformed(message: impl Into<String>) -> Self {
        Self {
            reason: RejectionReason::Malformed,
            message: message.into(),
        }
    }

    fn unresolved(message: impl Into<String>) -> Self {
        Self {
            reason: RejectionReason::Unresolved,
            message: message.into(),
        }
    }

    fn foreign_pipeline() -> Self {
        let reason = RejectionReason::ForeignPipeline;
        Self {
            reason,
            message: reason.message().to_owned(),
        }
    }

    pub(crate) fn reject(
        self,
        partition: Partition,
    ) -> circular_protocol::declaration_payload::Rejected {
        self.reason.reject(partition, self.message)
    }

    fn invalid(message: impl Into<String>) -> Self {
        circular_store::SqliteJournalError::Integrity {
            detail: message.into(),
        }
        .into()
    }

    fn encoding(message: impl Into<String>) -> Self {
        Self {
            reason: RejectionReason::QueryResultEncodingFailed,
            message: message.into(),
        }
    }
}
impl From<circular_store::SqliteJournalError> for ReadFailure {
    fn from(error: circular_store::SqliteJournalError) -> Self {
        Self {
            reason: super::feed_read_rejection(&error),
            message: error.to_string(),
        }
    }
}
impl From<String> for ReadFailure {
    fn from(message: String) -> Self {
        Self {
            reason: RejectionReason::SubscriptionFailed,
            message,
        }
    }
}
impl From<ReadFailure> for String {
    fn from(error: ReadFailure) -> Self {
        error.message
    }
}

/// One immutable fact. The record codec owns its classification and complete provenance.
struct Item {
    cursor: Value,
    body: ItemBody,
    retained: bool,
}

pub(crate) struct Records {
    anchor: Value,
    scope: circular_plan::ScopeId,
    cut: u64,
    arrivals: Held,
    read_arrivals: usize,
    /// Last materialized opening position, not a retained index answer or connection.
    read_opening: (u64, u32),
    remaining: usize,
    retained_cut: u64,
    authoring: crate::kernel::edit::Reading,
    questions: crate::kernel::edit::Reading,
    instances: engine::InstanceLifecycleReplay,
    authored_scope: Vec<circular_protocol::declaration_payload::ScopeSegment>,
    environment: Option<circular_protocol::declaration_payload::AuthoringEnvironment>,
    ending: Option<SubscriptionEndReason>,
    pending: VecDeque<Item>,
    boundary: bool,
    retained_left: usize,
    retained_delivered: u64,
    last: Value,
    reset: Option<Value>,
    replay: bool,
}

#[derive(Clone, Copy, Default)]
struct Held {
    seen: usize,
    last: u64,
}

impl Held {
    fn holds_in(
        self,
        range: std::ops::Range<usize>,
        commit_at: impl FnOnce(usize) -> Result<u64, circular_store::SqliteJournalError>,
    ) -> Result<bool, ReadFailure> {
        Ok(self.seen == 0
            || (self.seen <= range.len() && commit_at(range.start + self.seen - 1)? == self.last))
    }
    fn take(&mut self, commit: u64) {
        self.seen += 1;
        self.last = commit;
    }
}

#[derive(Clone)]
pub(crate) struct Sources {
    approvals: Option<engine::RuntimeApprovalQueue>,
    arrivals: Result<Option<circular_store::JournalView>, ReadFailure>,
    creation: engine::authoring_assembly::ledger::ProjectCreation,
    upto: Option<u64>,
    replay: bool,
    failure: Option<crate::daemon::root_execution::Failure>,
}

impl Sources {
    /// The existing approval reader owns the live/recorded journal path, even for a failed root.
    /// Only a root without a journal has no source and no recorded openings.
    /// Each call discards its read-only connection and answer.
    fn openings(
        &self,
        after: u64,
        through: u64,
        scope: &circular_plan::ScopeId,
    ) -> Result<Vec<engine::RuntimeApprovalOpening>, ReadFailure> {
        let Some(approvals) = &self.approvals else {
            return Ok(Vec::new());
        };
        let through = self.capped(through);
        if after >= through {
            return Ok(Vec::new());
        }
        let floor = self.opening_floor()?;
        let mut openings = approvals.openings(after, through)?;
        openings
            .retain(|opening| opening.sequence >= floor && selected_owner(&opening.emitter, scope));
        Ok(openings)
    }

    fn opening_floor(&self) -> Result<u64, ReadFailure> {
        let Some(prefix) = self.arrivals()? else {
            return Ok(0);
        };
        let start = prefix.start()?;
        if start == 0 {
            return Ok(0);
        }
        if start < prefix.end() {
            return Ok(prefix.row_commit(start)?);
        }
        Ok(prefix.applied_through().saturating_add(1))
    }

    /// Both query and subscription resume approval cursors through approval_opening(key).
    fn opening_at(
        &self,
        position: &[u8],
        scope: &circular_plan::ScopeId,
        through: u64,
    ) -> Result<Option<engine::RuntimeApprovalOpening>, ReadFailure> {
        let Some(approvals) = &self.approvals else {
            return Ok(None);
        };
        let opening = approvals.opening(&position[1..])?;
        let floor = self.opening_floor()?;
        Ok(opening.filter(|opening| {
            opening.sequence >= floor
                && opening.sequence <= self.capped(through)
                && selected_owner(&opening.emitter, scope)
        }))
    }

    fn edit_history(&self) -> crate::kernel::edit::History {
        crate::kernel::edit::History::new(self.arrivals.clone().map_err(|e| format!("{e:?}")))
    }
    pub(crate) fn of(world: &crate::daemon::read_world::WorldRead) -> Self {
        Self::from_parts(
            world.run().read(),
            Some(&world.system),
            world.authoring.creation(),
        )
    }

    pub(crate) fn from_parts(
        server: Option<&crate::daemon::ledger::ServerRead>,
        system: Option<&crate::daemon::root_execution::Execution>,
        creation: &engine::authoring_assembly::ledger::ProjectCreation,
    ) -> Self {
        let read = system
            .map(|owner| Ok((owner.terminal_failure()?, owner.read_view()?)))
            .unwrap_or(Ok((None, None)));
        let (failure, arrivals) = match read {
            Ok((failure, arrivals)) => (
                failure,
                Ok(arrivals
                    .or_else(|| server.map(crate::daemon::ledger::ServerRead::arrival_prefix))),
            ),
            Err(error) => (None, Err(error)),
        };
        Self {
            approvals: server
                .and_then(|server| server.approval_reader().cloned())
                .or_else(|| {
                    system
                        .and_then(crate::daemon::root_execution::Execution::approval_reader)
                        .cloned()
                }),
            arrivals,
            creation: creation.clone(),
            upto: None,
            replay: false,
            failure,
        }
    }

    fn arrivals(&self) -> Result<Option<&circular_store::JournalView>, ReadFailure> {
        self.arrivals
            .as_ref()
            .map(Option::as_ref)
            .map_err(Clone::clone)
    }

    pub(crate) fn of_read(
        world: &crate::daemon::read_world::WorldRead,
        lens: Option<&crate::daemon::replay::ReplayLens>,
    ) -> Result<Self, String> {
        let sources = Self::of(world);
        match lens {
            None => Ok(sources),
            Some(lens) => {
                let standing = world
                    .run()
                    .read()
                    .filter(|standing| standing.stream().get() == lens.stream())
                    .ok_or("the stream used by this replay is no longer available")?;
                sources.within(standing, lens.position())
            }
        }
    }

    pub(crate) fn within(
        self,
        standing: &crate::daemon::ledger::ServerRead,
        bound: &crate::daemon::ledger::ReadBound,
    ) -> Result<Self, String> {
        self.bounded(&standing.bounded_cut(bound)?)
    }

    pub(crate) fn with_upto(
        self,
        standing: &crate::daemon::ledger::ServerRead,
        bound: &crate::daemon::ledger::ReadBound,
    ) -> Result<Self, String> {
        let mut sources = self.within(standing, bound)?;
        sources.replay = false;
        Ok(sources)
    }

    fn bounded(mut self, cut: &circular_runtime::LogCut) -> Result<Self, String> {
        self.replay = true;
        let Ok(arrivals) = &self.arrivals else {
            return Ok(self);
        };
        self.upto = Some(match arrivals.as_ref() {
            None => 0,
            Some(prefix) => {
                let mut first_beyond = None::<usize>;
                for (actor, _) in prefix.arrival_coordinate_bounds()? {
                    if matches!(actor, circular_plan::ActorId::System(_)) {
                        continue;
                    }
                    let from = cut.get(&actor).map_or(0, circular_core::ArrivalIndex::get);
                    if let Some(position) = prefix.first_arrival_position(&actor, from)? {
                        first_beyond =
                            Some(first_beyond.map_or(position, |found| found.min(position)));
                    }
                }
                match first_beyond {
                    Some(position) => prefix.row_commit(position)?.saturating_sub(1),
                    None if prefix.is_empty()? => 0,
                    None => prefix
                        .row_commit(prefix.end() - 1)?
                        .max(prefix.applied_through()),
                }
            }
        });
        Ok(self)
    }

    fn capped(&self, through: u64) -> u64 {
        self.upto.map_or(through, |cap| through.min(cap))
    }

    #[cfg(test)]
    pub(crate) fn from_journal(path: &Path) -> Self {
        let manifest = engine::state_manifest::read_state_manifest(path).unwrap();
        let arrivals = manifest.map(|_| {
            let snapshot = circular_store::SqliteJournal::read_only_namespace(
                path,
                engine::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            )
            .unwrap();
            let mut fold = crate::product_arrival_journal::ArrivalBootFold::new(false);
            fold.extend(&snapshot, &mut |_| {}).unwrap();
            let (mut store, _) = fold.into_writer(0);
            store.seal_all();
            circular_store::JournalView::memory(std::sync::Arc::new(store.published_prefix()))
        });
        Self {
            approvals: Some(engine::RuntimeApprovalQueue::recorded(
                path,
                &Default::default(),
            )),
            upto: None,
            replay: false,
            failure: None,
            arrivals: Ok(arrivals),
            creation: engine::state_manifest::read_state_manifest(&path)
                .unwrap()
                .unwrap()
                .groups()
                .revision()
                .creation()
                .clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_arrivals_of(mut self, held: &Self) -> Self {
        self.arrivals = held.arrivals.clone();
        self
    }

    fn mark(&self) -> Result<u64, ReadFailure> {
        Ok(self
            .arrivals()?
            .map_or(0, circular_store::JournalView::applied_through))
    }
}

const RECORD_BATCH_SIZE: usize = 256;

fn row_bytes(row: &circular_store::ViewRow<'_>) -> Result<Vec<u8>, ReadFailure> {
    match row.stored() {
        StoredRow::Encoded(payload) => Ok(payload.body().to_vec()),
        StoredRow::Decoded(record) => circular_store::encode_record(record, &ProductRecordCodec)
            .map_err(|e| ReadFailure::encoding(format!("records prefix row: {e:?}"))),
    }
}

type BufferedRow = Result<(u64, Vec<u8>), (Option<u64>, ReadFailure)>;

fn record_rows(
    prefix: &circular_store::JournalView,
    positions: std::ops::Range<usize>,
) -> impl Iterator<Item = BufferedRow> + '_ {
    positions
        .clone()
        .zip(prefix.rows(positions))
        .map(move |(position, row)| {
            let row =
                row.map_err(|error| (prefix.row_commit(position).ok(), ReadFailure::from(error)))?;
            let commit = row.commit();
            row_bytes(&row)
                .map(|bytes| (commit, bytes))
                .map_err(|error| (Some(commit), error))
        })
}

fn buffer_rows(batch: &mut VecDeque<BufferedRow>, rows: impl Iterator<Item = BufferedRow>) {
    for row in rows {
        let failed = row.is_err();
        batch.push_back(row);
        if failed {
            break;
        }
    }
}

fn opening_precedes_row(sequence: u64, row: Option<&BufferedRow>) -> bool {
    match row {
        None => true,
        Some(Ok((commit, _)) | Err((Some(commit), _))) => sequence < *commit,
        Some(Err((None, _))) => false,
    }
}

fn rows_through(prefix: &circular_store::JournalView, cut: u64) -> Result<usize, ReadFailure> {
    let start = prefix.start()?;
    if cut >= prefix.applied_through() {
        return Ok(prefix.end() - start);
    }
    let (mut low, mut high) = (start, prefix.end());
    while low < high {
        let middle = low + (high - low) / 2;
        if prefix.row_commit(middle)? <= cut {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    Ok(low - start)
}

#[derive(Clone, Copy)]
enum Opening<'a> {
    Start,
    After(&'a [u8]),
    Head,
}

#[cfg(test)]
thread_local! {
    static BUILT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn thread_built() -> u64 {
    BUILT.with(std::cell::Cell::get)
}

fn opening_position(opening: &engine::RuntimeApprovalOpening) -> Result<Vec<u8>, ReadFailure> {
    let mut position = vec![circular_store::APPROVAL_OPENING_POSITION];
    position.extend(
        opening
            .item
            .encode()
            .map_err(|e| ReadFailure::encoding(format!("approval cursor: {e:?}")))?,
    );
    Ok(position)
}

fn anchor(project: &[u8; 32], scope: Value) -> Value {
    Value::array([Value::Bytes(project.to_vec()), scope])
}

/// The session cursor points to the accepted edit in the project's root records subscription.
pub(crate) fn accepted_edit_cursor(
    project: &[u8; 32],
    header: &circular_store::RecordHeader<ProductStore>,
) -> Result<Value, String> {
    let witness = crate::daemon::ledger::record_witness(header)?;
    Ok(cursor(
        &anchor(project, Value::array([])),
        witness.as_bytes().to_vec(),
    ))
}

fn cursor(anchor: &Value, position: Vec<u8>) -> Value {
    Value::object([
        ("anchor", anchor.clone()),
        ("domain", Value::String(TARGET.into())),
        ("position", Value::Bytes(position)),
    ])
    .expect("distinct cursor fields")
}

pub(crate) fn read_cursor(value: &Value) -> Result<(&[u8], &[u8]), String> {
    let Value::Object(fields) = value else {
        return Err("records cursor is not an object".into());
    };
    if fields.len() != 3 || fields.get("domain") != Some(&Value::String(TARGET.into())) {
        return Err("records cursor belongs to another state, target or scope".into());
    }
    let Some([Value::Bytes(project), scope]) = fields.get("anchor").and_then(Value::as_array)
    else {
        return Err("records cursor anchor is not a project and scope".into());
    };
    let parsed_scope = circular_store::scope_from_value(scope)
        .map_err(|error| format!("records cursor scope: {error:?}"))?;
    if project.len() != 32
        || circular_store::scope_value(&parsed_scope)
            .map_err(|error| format!("records cursor scope: {error:?}"))?
            != *scope
    {
        return Err("records cursor anchor is not canonical".into());
    }
    let Some(Value::Bytes(bytes)) = fields.get("position") else {
        return Err("records cursor position is not Bytes".into());
    };
    crate::daemon::ledger::read_record_witness(bytes)?;
    Ok((project, bytes))
}

fn own_cursor(since: Option<&Value>, anchor: &Value) -> Result<(), ReadFailure> {
    let Some(Ok((project, _))) = since.map(read_cursor) else {
        return Ok(());
    };
    match anchor.as_array().and_then(<[Value]>::first) {
        Some(Value::Bytes(own)) if own.as_slice() == project => Ok(()),
        _ => Err(ReadFailure::foreign_pipeline()),
    }
}

fn position(value: &Value, anchor: &Value) -> Result<Vec<u8>, String> {
    let (_, bytes) = read_cursor(value)?;
    if value.as_object().and_then(|fields| fields.get("anchor")) != Some(anchor) {
        return Err("records cursor belongs to another state, target or scope".into());
    }
    Ok(bytes.to_vec())
}

impl Item {
    fn payload(&self) -> Result<Value, ReadFailure> {
        self.body.payload(self.cursor.clone())
    }
}

impl Records {
    pub(super) fn encoded_cursor(&self) -> Result<Vec<u8>, SessionIoError> {
        circular_core::encode(&self.last, Ceilings::for_boundary(Boundary::Wire))
            .map_err(ending_encoding_error)
    }

    pub(crate) fn open(args: Value, sources: &Sources) -> Result<Self, ReadFailure> {
        sources.arrivals()?;
        let (mut result, since, live) =
            Self::prepare(args, &sources.creation).map_err(ReadFailure::malformed)?;
        own_cursor(since.as_ref(), &result.anchor)?;
        if live && (since.is_some() || sources.upto.is_some()) {
            return Err(ReadFailure::malformed(
                "records.live opens at the head and takes neither since nor a lens",
            ));
        }
        result.replay = sources.replay;
        let after = since
            .as_ref()
            .map(|c| position(c, &result.anchor))
            .transpose()
            .map_err(ReadFailure::malformed)?;
        let opening = match (live, after.as_deref()) {
            (true, _) => Opening::Head,
            (false, Some(after)) => Opening::After(after),
            (false, None) => Opening::Start,
        };
        let resumed_at = result.open_at(sources, opening)?;
        result
            .finish_open(since, resumed_at, sources)
            .map_err(ReadFailure::malformed)?;
        Ok(result)
    }

    fn prepare(
        args: Value,
        creation: &engine::authoring_assembly::ledger::ProjectCreation,
    ) -> Result<(Self, Option<Value>, bool), String> {
        let Value::Object(fields) = args else {
            return Err("Pass an object to records".into());
        };
        let mut fields = fields.into_map();
        let scope_value = fields.remove("scope").ok_or("records.scope is absent")?;
        let scope = circular_store::scope_from_value(&scope_value)
            .map_err(|e| format!("records.scope: {e:?}"))?;
        if circular_store::scope_value(&scope).map_err(|e| format!("records.scope: {e:?}"))?
            != scope_value
        {
            return Err("records.scope is not canonical".into());
        }
        let authored_scope = scope
            .segments()
            .iter()
            .map(|segment| {
                let name = match segment {
                    circular_plan::ScopeSeg::Child(name) => name,
                    circular_plan::ScopeSeg::Instance { of, .. } => of,
                };
                circular_protocol::declaration_payload::ScopeSegment::Child(
                    name.as_str().to_owned(),
                )
            })
            .collect();
        let since = fields.remove("since");
        let live = match fields.remove("live") {
            None => false,
            Some(Value::Bool(true)) => true,
            Some(_) => return Err("records.live is true when present".into()),
        };
        if !fields.is_empty() {
            return Err("unknown records argument".into());
        }
        let anchor = anchor(&creation.project, scope_value);
        let result = Self {
            anchor: anchor.clone(),
            scope,
            cut: 0,
            arrivals: Held::default(),
            read_arrivals: 0,
            read_opening: (0, u32::MAX),
            remaining: 0,
            retained_cut: 0,
            authoring: crate::kernel::edit::Reading::created(creation),
            questions: crate::kernel::edit::Reading::created(creation),
            instances: engine::InstanceLifecycleReplay::new(),
            authored_scope,
            environment: Some(creation.environment.clone()),
            ending: None,
            pending: VecDeque::new(),
            boundary: false,
            retained_left: 0,
            retained_delivered: 0,
            last: anchor,
            reset: None,
            replay: false,
        };
        Ok((result, since, live))
    }

    fn finish_open(
        &mut self,
        since: Option<Value>,
        resumed_at: Option<u64>,
        sources: &Sources,
    ) -> Result<(), String> {
        let result = self;
        result.environment = Some(result.authoring.state()?.environment().clone());
        let scope_exists = result.scope_exists(sources)?;
        if !scope_exists && since.is_none() {
            return Err("records.scope does not exist in the retained authoring prefix".into());
        }
        if let Some(since) = since {
            if let Some(commit) = resumed_at {
                let environment = Some(
                    sources
                        .edit_history()
                        .through_commit(commit.saturating_sub(1))?
                        .environment()
                        .clone(),
                );
                if environment != result.environment {
                    result.ending = result.environment.clone().map(|required_environment| {
                        SubscriptionEndReason::IncompatibleClient {
                            required_environment,
                        }
                    });
                    result.boundary = true;
                    result.remaining = 0;
                }
            } else {
                result.reset = Some(result.anchor.clone());
            }
            result.last = since;
        }
        if !scope_exists && result.reset.is_none() {
            return Err("records.scope does not exist in the retained authoring prefix".into());
        }
        result.retained_left = result.remaining;
        result.retained_cut = result.cut;
        Ok(())
    }

    fn concrete(&self) -> bool {
        self.scope
            .segments()
            .iter()
            .any(|segment| matches!(segment, circular_plan::ScopeSeg::Instance { .. }))
    }

    fn scope_exists(&self, sources: &Sources) -> Result<bool, String> {
        if !self.concrete() {
            return Ok(self.authored_scope.is_empty()
                || self.authoring.state()?.scope_exists(&self.authored_scope));
        }
        if !self.instances_live() {
            return Ok(false);
        }
        let (index, of, key) = self
            .scope
            .segments()
            .iter()
            .enumerate()
            .rev()
            .find_map(|(index, segment)| match segment {
                circular_plan::ScopeSeg::Instance { of, key } => Some((index, of, key)),
                _ => None,
            })
            .expect("a concrete scope");
        if index + 1 == self.scope.segments().len() {
            return Ok(true);
        }
        let mut scope = self.scope.segments()[..index].to_vec();
        scope.push(circular_plan::ScopeSeg::Child(of.clone()));
        let scope = circular_plan::ScopeId::from_segments(scope).expect("a validated scope prefix");
        let Some((_, minted)) = self.instances.minted(&scope).find(|(live, _)| *live == key) else {
            return Ok(false);
        };
        Ok(sources
            .edit_history()
            .at_cursor(minted.revision().get())?
            .scope_exists(&self.authored_scope))
    }

    fn instances_live(&self) -> bool {
        self.scope
            .segments()
            .iter()
            .enumerate()
            .all(|(index, segment)| {
                let circular_plan::ScopeSeg::Instance { of, key } = segment else {
                    return true;
                };
                let mut template = self.scope.segments()[..index].to_vec();
                template.push(circular_plan::ScopeSeg::Child(of.clone()));
                let template = circular_plan::ScopeId::from_segments(template)
                    .expect("prefix of validated scope");
                self.instances.live(&template).any(|live| live == key)
            })
    }

    fn fold_instances(
        &mut self,
        record: &Record<ProductStore>,
        sources: &Sources,
    ) -> Result<bool, String> {
        if let Some(revision) = crate::kernel::edit::system_question(record) {
            sources
                .edit_history()
                .advance_to(&mut self.questions, revision.get())?;
            let plan = self
                .questions
                .state()?
                .current_plan()
                .map_err(|e| e.to_string())?;
            let graph = engine::run_graph::flatten(&plan);
            let ports = engine::ResolvedRevisionPorts::resolve(
                &plan,
                graph.as_ref(),
                engine::actor_registry::RegistryProfile::Published,
            )
            .map_err(|e| e.to_string())?;
            let declarations = engine::RevisionDeclarations::admit(&plan, &ports, graph)
                .map_err(|e| e.to_string())?;
            self.instances
                .declarations(revision, declarations.graph())
                .map_err(|error| error.to_string())?;
            return Ok(true);
        }
        self.instances
            .read(record)
            .map_err(|e| format!("records instance lifecycle: {e}"))
    }

    fn refresh(&mut self, sources: &Sources) -> Result<(), ReadFailure> {
        sources.arrivals()?;
        if self.reset.is_some() {
            return Ok(());
        }
        self.advance(sources)
    }

    fn open_at(
        &mut self,
        sources: &Sources,
        opening: Opening<'_>,
    ) -> Result<Option<u64>, ReadFailure> {
        let cut = sources.capped(sources.mark()?);
        self.authoring = match sources.arrivals()? {
            Some(_) => sources
                .edit_history()
                .reading_through_commit(cut)
                .map_err(ReadFailure::invalid)?,
            None => crate::kernel::edit::Reading::created(&sources.creation),
        };
        self.cut = cut;
        let Some(prefix) = sources.arrivals()? else {
            return Ok(None);
        };
        let start = prefix.start()?;
        let head = rows_through(prefix, cut)?;
        if head > 0 {
            self.arrivals = Held {
                seen: head,
                last: prefix.row_commit(start + head - 1)?,
            };
        }
        if self.concrete() {
            for row in prefix.rows(start..start + head) {
                let row = row?;
                let bytes = row_bytes(&row)?;
                if query::is_cell_lifecycle(&bytes).map_err(ReadFailure::invalid)? {
                    self.fold_instances(&row.record(), sources)
                        .map_err(ReadFailure::invalid)?;
                }
            }
        }
        let openings = sources.openings(0, cut, &self.scope)?;
        let mut resumed_at = None;
        if let Opening::After(after) = opening
            && after.first() == Some(&circular_store::APPROVAL_OPENING_POSITION)
        {
            let Some(found) = sources.opening_at(after, &self.scope, cut)? else {
                return Ok(None);
            };
            self.read_arrivals = rows_through(prefix, found.sequence)?;
            self.read_opening = (found.sequence, found.operation);
            resumed_at = Some(found.sequence);
        }
        if matches!(opening, Opening::Head) {
            self.read_arrivals = head;
            self.read_opening = (cut, u32::MAX);
        }
        let mut last = None;
        let lower = if matches!(opening, Opening::Head) {
            0
        } else {
            self.read_arrivals
        };
        let mut upper = head;
        'search: while lower < upper {
            let from = upper.saturating_sub(RECORD_BATCH_SIZE).max(lower);
            let batch = prefix
                .rows(start + from..start + upper)
                .collect::<Result<Vec<_>, _>>()?;
            for row in batch.into_iter().rev() {
                let Some(admitted) = admitted(&row_bytes(&row)?, &self.scope)? else {
                    continue;
                };
                let witness = crate::daemon::ledger::record_witness(admitted.record.header())?;
                match opening {
                    Opening::Head => {
                        last = Some((row.commit(), witness.as_bytes().to_vec()));
                        break 'search;
                    }
                    Opening::After(after) if witness.as_bytes() == after => {
                        self.read_arrivals = row.position() - start + 1;
                        self.read_opening = (row.commit().saturating_sub(1), u32::MAX);
                        resumed_at = Some(row.commit());
                        break 'search;
                    }
                    _ => self.remaining += 1,
                }
            }
            upper = from;
        }
        if matches!(opening, Opening::Head) {
            if let Some(opening) = openings.last()
                && last
                    .as_ref()
                    .is_none_or(|(commit, _)| opening.sequence >= *commit)
            {
                last = Some((opening.sequence, opening_position(opening)?));
            }
            if let Some((_, position)) = last {
                self.last = cursor(&self.anchor, position);
            }
        } else {
            self.remaining += openings
                .iter()
                .filter(|opening| (opening.sequence, opening.operation) > self.read_opening)
                .count();
        }
        Ok(resumed_at)
    }

    fn advance(&mut self, sources: &Sources) -> Result<(), ReadFailure> {
        let arrivals = sources.arrivals()?;
        let arrivals_held = match arrivals {
            None => true,
            Some(prefix) => self
                .arrivals
                .holds_in(prefix.start()?..prefix.end(), |i| prefix.row_commit(i))?,
        };
        let held = arrivals_held;
        if !held {
            self.pending.clear();
            self.reset = Some(self.anchor.clone());
            return Ok(());
        }
        let cut = sources.capped(sources.mark()?).max(self.cut);
        if self.ending.is_some() {
            self.cut = cut;
            return Ok(());
        }
        let mut opening_cut = cut;
        if let Some(prefix) = arrivals {
            let start = prefix.start()?;
            let end_rows = rows_through(prefix, cut)?;
            for row in prefix.rows(start + self.arrivals.seen..start + end_rows) {
                let row = row?;
                let commit = row.commit();
                let bytes = row_bytes(&row)?;
                self.arrivals.take(commit);
                let record = row.record();
                if matches!(&*record, Record::Observation(observation)
                        if matches!(observation.header().key(), ClassKey::Observation(circular_store::ObservationKey::StreamItem(_, _, item))
                            if item.kind() == &circular_core::BuiltinObservationName::EditAccepted))
                {
                    sources
                        .edit_history()
                        .continue_to(&mut self.authoring, row.position() + 1)
                        .map_err(ReadFailure::invalid)?;
                    let concrete = self.concrete();
                    let state = self.authoring.state().map_err(ReadFailure::invalid)?;
                    if Some(state.environment()) != self.environment.as_ref() {
                        self.ending = Some(SubscriptionEndReason::IncompatibleClient {
                            required_environment: state.environment().clone(),
                        });
                    } else if !concrete && !state.scope_exists(&self.authored_scope) {
                        self.ending = Some(SubscriptionEndReason::ScopeGone { cursor: Vec::new() });
                    }
                    if self.ending.is_some() {
                        opening_cut = commit.saturating_sub(1);
                        break;
                    }
                }
                if self.concrete()
                    && query::is_cell_lifecycle(&bytes).map_err(ReadFailure::invalid)?
                    && self
                        .fold_instances(&record, sources)
                        .map_err(ReadFailure::invalid)?
                    && !self.instances_live()
                {
                    self.ending = Some(SubscriptionEndReason::ScopeGone { cursor: Vec::new() });
                    opening_cut = commit.saturating_sub(1);
                    break;
                }
                if admitted(&bytes, &self.scope)?.is_some() {
                    self.remaining += 1;
                }
            }
        }
        if self.cut < cut {
            self.remaining += sources
                .openings(self.cut, cut, &self.scope)?
                .iter()
                .filter(|opening| opening.sequence <= opening_cut)
                .count();
        }
        self.cut = cut;
        Ok(())
    }

    /// Materialize only the current credit window from the next unread position.
    fn fill(&mut self, sources: &Sources, credit: usize) -> Result<(), ReadFailure> {
        if self.reset.is_some() {
            return Ok(());
        }
        let slots = credit - usize::from(!self.boundary && credit > self.retained_left);
        if self.pending.len() >= slots.min(self.remaining) {
            return Ok(());
        }
        let mut openings =
            sources.openings(self.read_opening.0.saturating_sub(1), self.cut, &self.scope)?;
        openings.retain(|opening| (opening.sequence, opening.operation) > self.read_opening);
        let mut openings = openings.into_iter().peekable();
        let mut rows = match sources.arrivals()? {
            Some(prefix) => {
                let start = prefix.start()?;
                Some(record_rows(
                    prefix,
                    start + self.read_arrivals..start + self.arrivals.seen,
                ))
            }
            None => None,
        }
        .into_iter()
        .flatten();
        let mut batch = VecDeque::new();
        let target = slots.min(self.remaining);
        while self.pending.len() < target {
            if batch.is_empty() {
                let count = (target - self.pending.len()).min(RECORD_BATCH_SIZE);
                buffer_rows(&mut batch, rows.by_ref().take(count));
            }
            if openings
                .peek()
                .is_some_and(|opening| opening_precedes_row(opening.sequence, batch.front()))
            {
                let opening = openings.next().expect("selected opening");
                self.read_opening = (opening.sequence, opening.operation);
                #[cfg(test)]
                BUILT.with(|count| count.set(count.get() + 1));
                self.pending.push_back(Item {
                    cursor: cursor(&self.anchor, opening_position(&opening)?),
                    body: ItemBody::approval(&opening)?,
                    retained: opening.sequence <= self.retained_cut,
                });
                continue;
            }
            let Some(row) = batch.pop_front() else {
                self.read_opening = (self.cut, u32::MAX);
                break;
            };
            let (commit, bytes) = row.map_err(|(_, error)| error)?;
            self.read_arrivals += 1;
            if let Some(admitted) = admitted(&bytes, &self.scope)? {
                #[cfg(test)]
                BUILT.with(|count| count.set(count.get() + 1));
                let key = crate::daemon::ledger::record_witness(admitted.record.header())?;
                let body = circular_store::encode_record(&admitted.record, &ProductRecordCodec)
                    .map_err(|e| ReadFailure::encoding(format!("record body: {e:?}")))?;
                self.pending.push_back(Item {
                    cursor: cursor(&self.anchor, key.as_bytes().to_vec()),
                    body: admitted.body(body, sources.approvals.as_ref())?,
                    retained: commit <= self.retained_cut,
                });
            }
        }
        Ok(())
    }

    fn pending_after(&self) -> u64 {
        self.remaining as u64 + u64::from(!self.boundary)
    }

    #[cfg(test)]
    fn pump(
        &mut self,
        path: &Path,
        stream: &mut impl LocalByteStream<Error = std::io::Error>,
        flow: &mut FlowFsm,
        correlation: u32,
    ) -> Result<u64, String> {
        let sources = Sources::from_journal(path);
        self.refresh(&sources)?;
        self.fill(&sources, flow.credit().0 as usize)?;
        self.pump_prepared(stream, flow, correlation)
            .map_err(|reason| format!("{reason:?}"))
    }

    fn pump_prepared(
        &mut self,
        stream: &mut impl LocalByteStream<Error = std::io::Error>,
        flow: &mut FlowFsm,
        correlation: u32,
    ) -> Result<u64, FrameFailure> {
        if self.reset.is_some() {
            return Ok(0);
        }
        loop {
            if flow.credit().0 == 0 {
                return Ok(self.pending_after());
            }
            let (frame, is_boundary) = if !self.boundary && self.retained_left == 0 {
                (
                    SubscriptionFrame::RetentionComplete {
                        anchor: self.last.clone(),
                        delivered: self.retained_delivered,
                    },
                    true,
                )
            } else if let Some(item) = self.pending.front() {
                let payload = item
                    .payload()
                    .map_err(|error| FrameFailure::Rejected(error.reason))?;
                (
                    SubscriptionFrame::Credit {
                        origin: if item.retained || self.replay {
                            FrameOrigin::Retained
                        } else {
                            FrameOrigin::Live
                        },
                        payload,
                        pending_after: self.pending_after() - 1,
                    },
                    false,
                )
            } else {
                return Ok(0);
            };
            if !write_subscription_frame_at(stream, correlation, &frame, flow, self.cut)? {
                return Ok(self.pending_after());
            }
            if is_boundary {
                self.boundary = true;
            } else {
                let item = self.pending.pop_front().expect("prepared item");
                self.last = item.cursor;
                self.remaining -= 1;
                if item.retained {
                    self.retained_left -= 1;
                    self.retained_delivered += 1;
                }
            }
        }
    }
}

pub(crate) const PUBLISHED_OBSERVATION_FACTS: &[(circular_core::BuiltinObservationName, u8)] = &[
    (
        circular_core::BuiltinObservationName::EditAccepted,
        circular_store::LIFECYCLE_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::EditRejected,
        circular_store::DIAGNOSTIC_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::InstanceTransition,
        circular_store::LIFECYCLE_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::Restart,
        circular_store::RESTART_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::StreamStart,
        circular_store::LIFECYCLE_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::DiagnosticOccurrence,
        circular_store::DIAGNOSTIC_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::DeadLetterEntry,
        circular_store::DEAD_LETTER_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::SystemActivationOutcome,
        circular_store::DIAGNOSTIC_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::SystemRevisionAdoptionOutcome,
        circular_store::DIAGNOSTIC_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::SystemRecoveryOutcome,
        circular_store::DIAGNOSTIC_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::SystemPauseAccepted,
        circular_store::LIFECYCLE_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::SystemResumeAccepted,
        circular_store::LIFECYCLE_FACT_TAG,
    ),
    (
        circular_core::BuiltinObservationName::SystemRecordRejected,
        circular_store::DIAGNOSTIC_FACT_TAG,
    ),
];

pub(crate) fn published_fact(kind: circular_core::BuiltinObservationName, fact_tag: u8) -> bool {
    PUBLISHED_OBSERVATION_FACTS
        .iter()
        .any(|(published, tag)| *published == kind && *tag == fact_tag)
}

fn capability_projection(record: &Record<ProductStore>) -> Result<Value, String> {
    use circular_plan::SystemActor;
    use circular_runtime::{CapabilityQuestion as Q, CapabilityRight as R, CapabilitySender as S};
    let Record::Boundary(row) = record else {
        return Err("capability is not an arrival".into());
    };
    let circular_store::BoundaryFact::Arrival {
        origin,
        arrival_index,
        body,
        ..
    } = row.fact()
    else {
        return Err("capability has no arrival body".into());
    };
    let circular_store::ArrivalOrigin::Capability {
        sender,
        question,
        right,
        correlation,
        ..
    } = origin.as_ref()
    else {
        return Err("arrival is not a capability".into());
    };
    let payload = body.payload().ok_or("capability arrival has no body")?;
    let mut fields = vec![("arrival", Value::UInt(arrival_index.get()))];
    match (sender, question, right, correlation) {
        (S::Session { writer_scope }, question, R::Edit { .. }, None) => {
            let question = match question {
                Q::Request(key) => Value::Bytes(key.to_vec()),
                Q::Arrival(index) => Value::UInt(index.get()),
                _ => return Err("session arrival has no request question".into()),
            };
            fields.extend([
                ("producer", Value::string("edit")),
                ("kind", Value::string("request")),
                (
                    "scope",
                    circular_store::scope_value(writer_scope)
                        .map_err(|e| format!("writer scope: {e:?}"))?,
                ),
                ("question", question),
            ]);
        }
        (S::Actor(actor), Q::Request(question), R::Edit { .. }, None) => {
            fields.extend([
                ("producer", Value::string("edit")),
                ("kind", Value::string("request")),
                (
                    "actor",
                    circular_store::record_actor_value(actor)
                        .map_err(|e| format!("request actor: {e:?}"))?,
                ),
                ("question", Value::Bytes(question.to_vec())),
            ]);
        }
        (S::System(SystemActor::Edit), Q::Request(question), R::Answer, correlation) => {
            let result =
                circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
                    .map_err(|e| e.to_string())?;
            CommandResult::from_value(result.clone()).map_err(|e| e.to_string())?;
            fields.extend([
                (
                    "producer",
                    circular_store::record_actor_value(record.header().at().producer())
                        .map_err(|e| format!("answer actor: {e:?}"))?,
                ),
                ("kind", Value::string("answer")),
                ("question", Value::Bytes(question.to_vec())),
                (
                    "correlation",
                    correlation.map_or(Value::Null, |index| Value::UInt(index.get())),
                ),
                ("result", result),
            ]);
        }
        (S::System(SystemActor::Pipeline), Q::Request(question), R::Answer, Some(correlation)) => {
            let (_, outcome) = crate::kernel::edit::approval_decision(record)?
                .ok_or("answer is not an edit approval decision")?;
            let Ok(circular_runtime::OutcomePayload::Approval(decision)) = outcome.result() else {
                return Err("edit approval answer is not a decision".into());
            };
            let receipt = crate::daemon::approval::decision_receipt(
                outcome.correlation().clone(),
                crate::RuntimeApprovalDecision::Applied(decision.clone()),
            )?;
            fields.extend([
                ("producer", Value::string("edit")),
                ("kind", Value::string("answer")),
                ("question", Value::bytes(question.to_vec())),
                ("correlation", Value::UInt(correlation.get())),
                (
                    "result",
                    CommandResult::Accepted(
                        circular_protocol::declaration_payload::Accepted::Transition(receipt),
                    )
                    .to_value(),
                ),
            ]);
        }
        (S::System(SystemActor::Edit), Q::Revision(revision), R::Accepted, None) => {
            fields.extend([
                ("producer", Value::string("pipeline")),
                ("kind", Value::string("question")),
                ("revision", Value::UInt(revision.get())),
            ]);
        }
        (S::System(SystemActor::Pipeline), Q::Revision(revision), R::Answer, Some(correlation)) => {
            let applied =
                circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
                    .map_err(|e| e.to_string())?;
            let (Value::UInt(_) | Value::Null) = applied else {
                return Err("System answer is not an applied revision or Null".into());
            };
            fields.extend([
                ("producer", Value::string("edit")),
                ("kind", Value::string("answer")),
                ("revision", Value::UInt(revision.get())),
                ("correlation", Value::UInt(correlation.get())),
                ("applied", applied),
            ]);
        }
        _ => return Err("unknown capability arrival".into()),
    }
    Value::object(fields).map_err(|e| e.to_string())
}

fn disposition_projection(record: &Record<ProductStore>) -> Result<Value, String> {
    use crate::kernel::edit::Disposition;
    let Record::Observation(row) = record else {
        return Err("edit disposition is not an observation".into());
    };
    let payload = match row.fact() {
        ObservationFact::Lifecycle(payload) | ObservationFact::Diagnostic(payload) => payload,
        _ => return Err("edit disposition has an invalid fact".into()),
    };
    let body = circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
        .map_err(|e| e.to_string())?;
    let mut fields = vec![("producer", Value::string("edit"))];
    match Disposition::decode(&body)? {
        Disposition::Accepted {
            request,
            revision,
            transitions,
            terminal,
        } => fields.extend([
            ("kind", Value::string("accepted")),
            ("request", Value::UInt(request.get())),
            (
                "revision",
                revision.map_or(Value::Null, |r| Value::UInt(r.get())),
            ),
            ("transitions", transitions),
            ("terminal", terminal),
        ]),
        Disposition::Rejected { request, rejected } => fields.extend([
            ("kind", Value::string("rejected")),
            ("request", Value::UInt(request.get())),
            ("rejection", rejected.to_value()),
        ]),
    }
    Value::object(fields).map_err(|e| e.to_string())
}

pub(crate) fn wall_clock(record: &Record<ProductStore>) -> Result<Option<Value>, String> {
    use circular_core::BuiltinObservationName as N;
    let Record::Observation(observation) = record else {
        return Ok(None);
    };
    let ClassKey::Observation(circular_store::ObservationKey::StreamItem(_, _, item)) =
        observation.header().key()
    else {
        return Ok(None);
    };
    let wall_ms = match (item.kind(), observation.fact()) {
        (N::Restart, ObservationFact::Restart(payload)) => {
            circular_store::ProductRestartBody::decode(payload)
                .map_err(|e| format!("restart body: {e}"))?
                .wall_millis
        }
        (N::StreamStart, ObservationFact::Lifecycle(payload)) => {
            circular_store::ProductStreamStartBody::decode(payload)
                .map_err(|e| format!("stream start body: {e}"))?
                .wall_millis
        }
        _ => return Ok(None),
    };
    Value::object([
        (
            "at_ms",
            Value::UInt(record.header().at().physical_time().get()),
        ),
        ("wall_ms", Value::UInt(wall_ms)),
    ])
    .map(Some)
    .map_err(|e| format!("wall clock: {e:?}"))
}

struct AdmittedRecord {
    record: Record<ProductStore>,
    dead_letter: Option<Value>,
}

impl AdmittedRecord {
    fn body(
        self,
        bytes: Vec<u8>,
        approvals: Option<&engine::RuntimeApprovalQueue>,
    ) -> Result<ItemBody, ReadFailure> {
        match self.dead_letter {
            Some(letter) => Ok(ItemBody::Record(bytes, Some(("dead_letter", letter)))),
            None => ItemBody::record(&self.record, bytes, approvals),
        }
    }
}

/// Query pages, subscription counts and credit windows admit the same facts.
/// Counting discards each record; subscription filling retains its credit window.
fn admitted(
    bytes: &[u8],
    scope: &circular_plan::ScopeId,
) -> Result<Option<AdmittedRecord>, ReadFailure> {
    if !query::selected_envelope(bytes, scope).map_err(ReadFailure::invalid)? {
        return Ok(None);
    }
    let record = ArrivalProjection::new()
        .record(bytes)
        .map_err(|e| ReadFailure::invalid(format!("records projection: {e:?}")))?;
    let dead_letter =
        crate::daemon::ledger::dead_letter_row(&record).map_err(ReadFailure::invalid)?;
    let selected = match &dead_letter {
        Some(body) => selected_scope(body, scope),
        None => selected(&record, scope),
    }
    .map_err(ReadFailure::invalid)?;
    Ok(selected.then_some(AdmittedRecord {
        record,
        dead_letter,
    }))
}

fn selected_owner(actor: &circular_plan::ActorId, scope: &circular_plan::ScopeId) -> bool {
    matches!(actor, circular_plan::ActorId::Scoped { scope: owner, .. }
        if scope == &circular_plan::ScopeId::root() || owner == scope)
}

fn selected(record: &Record<ProductStore>, scope: &circular_plan::ScopeId) -> Result<bool, String> {
    if let Record::Boundary(boundary) = record
        && let circular_store::BoundaryFact::Arrival { origin, .. } = boundary.fact()
        && let circular_store::ArrivalOrigin::EffectOutcome { .. } = origin.as_ref()
        && let ClassKey::Boundary(circular_store::BoundaryKey::Arrival { actor, .. }) =
            boundary.header().key()
    {
        return Ok(selected_owner(actor, scope));
    }
    if let Record::Boundary(row) = record
        && let circular_store::BoundaryFact::Arrival { origin, .. } = row.fact()
        && matches!(
            origin.as_ref(),
            circular_store::ArrivalOrigin::Capability { .. }
        )
    {
        return capability_projection(record).map(|_| true);
    }
    let Record::Observation(observation) = record else {
        return Ok(false);
    };
    let item = match observation.header().key() {
        ClassKey::Observation(circular_store::ObservationKey::StreamItem(_, _, item)) => item,
        _ => return Ok(false),
    };
    if !published_fact(
        *item.kind(),
        circular_store::observation_fact_tag(observation.fact()),
    ) {
        return Ok(false);
    }
    let body = match item.kind() {
        circular_core::BuiltinObservationName::InstanceTransition => {
            let Some(body) = engine::instance_transition_value(record)
                .map_err(|e| format!("instance transition: {e}"))?
            else {
                return Ok(false);
            };
            let fields = body.as_array().expect("validated lifecycle carrier");
            return circular_store::scope_from_value(&fields[1])
                .map(|found| scope == &circular_plan::ScopeId::root() || &found == scope)
                .map_err(|e| format!("instance transition scope: {e:?}"));
        }
        circular_core::BuiltinObservationName::Restart
        | circular_core::BuiltinObservationName::StreamStart => {
            return wall_clock(record).map(|pair| pair.is_some());
        }
        circular_core::BuiltinObservationName::DiagnosticOccurrence => {
            let ObservationFact::Diagnostic(payload) = observation.fact() else {
                return Ok(false);
            };
            let body =
                circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
                    .map_err(|e| format!("observation body: {e:?}"))?;
            if !matches!(body.as_object().and_then(|o| o.get("kind")), Some(Value::String(k)) if k == engine::ACTOR_HEALTH_TRANSITION_KIND)
            {
                return Ok(false);
            }
            circular_protocol::actor_events::decode_actor_health_transition(body.clone())
                .map_err(|e| format!("health transition: {e:?}"))?;
            body
        }
        circular_core::BuiltinObservationName::EditAccepted
        | circular_core::BuiltinObservationName::EditRejected => {
            return disposition_projection(record).map(|_| true);
        }
        circular_core::BuiltinObservationName::SystemActivationOutcome
        | circular_core::BuiltinObservationName::SystemRevisionAdoptionOutcome
        | circular_core::BuiltinObservationName::SystemRecoveryOutcome
        | circular_core::BuiltinObservationName::SystemPauseAccepted
        | circular_core::BuiltinObservationName::SystemResumeAccepted
        | circular_core::BuiltinObservationName::SystemRecordRejected => {
            return crate::kernel::system::SystemBody::read(record).map(|body| body.is_some());
        }
        _ => return Ok(false),
    };
    selected_scope(&body, scope)
}

fn selected_scope(body: &Value, scope: &circular_plan::ScopeId) -> Result<bool, String> {
    if scope == &circular_plan::ScopeId::root() {
        return Ok(true);
    }
    if let Some(value) = body.as_object().and_then(|o| o.get("scope")) {
        return circular_store::scope_from_value(value)
            .map(|found| &found == scope)
            .map_err(|e| format!("observation scope: {e:?}"));
    }
    if let Some(value) = body.as_object().and_then(|o| o.get("actor")) {
        return circular_store::actor_parts_from_value(value)
            .map(|(found, _)| &found == scope)
            .map_err(|e| format!("observation actor: {e:?}"));
    }
    Err("record has no scope attribution for this filter".into())
}

pub(crate) fn open(
    args: Value,
    sources: &Sources,
    correlation: u32,
    lens: Option<u32>,
    live: &mut Option<Subscription>,
) -> CommandResult {
    match Records::open(args, sources) {
        Ok(reader) => {
            *live = Some(Subscription {
                diagnostics: Default::default(),
                source: crate::daemon::subscription::SubscriptionSource::Records { reader },
                flow: credit_flow(0),
                correlation,
                lens,
            });
            CommandResult::Accepted(Accepted::Nothing)
        }
        Err(error) => CommandResult::Rejected(error.reject(Partition::Subscription)),
    }
}

pub(crate) fn end_for_lens(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    live: &mut Option<Subscription>,
    moved: crate::daemon::subscription::LensMove,
) -> Result<bool, SessionIoError> {
    let Some(Subscription {
        source: crate::daemon::subscription::SubscriptionSource::Records { reader },
        correlation,
        ..
    }) = live
    else {
        return Ok(false);
    };
    let reason = match moved {
        crate::daemon::subscription::LensMove::Rewound { .. } => {
            SubscriptionEndReason::ResetRequired {
                floor_or_cursor: circular_core::encode(
                    &reader.anchor,
                    Ceilings::for_boundary(Boundary::Wire),
                )
                .map_err(ending_encoding_error)?,
            }
        }
        crate::daemon::subscription::LensMove::Closed => SubscriptionEndReason::TargetGone,
    };
    write_subscription_end_at(
        stream,
        *correlation,
        &SubscriptionEnded {
            reason,
            code: RejectionReason::Unresolved.number_in(Partition::Subscription),
            anchor: reader.encoded_cursor()?,
        },
    )?;
    *live = None;
    Ok(true)
}

#[cfg(test)]
pub(crate) fn pump(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    live: &mut Option<Subscription>,
    sources: &Sources,
) -> Option<u64> {
    let Some(Subscription {
        source: crate::daemon::subscription::SubscriptionSource::Records { reader },
        flow,
        correlation,
        ..
    }) = live
    else {
        return None;
    };
    let result = pump_reader(stream, reader, flow, *correlation, sources).unwrap();
    Some(result.finish(live))
}

pub(super) fn pump_reader(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    reader: &mut Records,
    flow: &mut FlowFsm,
    correlation: u32,
    sources: &Sources,
) -> Result<super::PumpResult, SessionIoError> {
    let refreshed = reader
        .refresh(sources)
        .and_then(|()| reader.fill(sources, flow.credit().0 as usize));
    if let Some(floor) = &reader.reset {
        write_subscription_end_at(
            stream,
            correlation,
            &SubscriptionEnded {
                reason: SubscriptionEndReason::ResetRequired {
                    floor_or_cursor: circular_core::encode(
                        floor,
                        Ceilings::for_boundary(Boundary::Wire),
                    )
                    .map_err(ending_encoding_error)?,
                },
                code: RejectionReason::Unresolved.number_in(Partition::Subscription),
                anchor: reader.encoded_cursor()?,
            },
        )?;
        return Ok(super::PumpResult::Ended);
    }
    match refreshed
        .map_err(|error| FrameFailure::Rejected(error.reason))
        .and_then(|()| reader.pump_prepared(stream, flow, correlation))
    {
        Ok(pending) => {
            if pending == 0
                && let Some(mut reason) = reader.ending.take()
            {
                let anchor = reader.encoded_cursor()?;
                if let SubscriptionEndReason::ScopeGone { cursor } = &mut reason {
                    *cursor = anchor.clone();
                }
                write_subscription_end_at(
                    stream,
                    correlation,
                    &SubscriptionEnded {
                        reason,
                        code: RejectionReason::Unresolved.number_in(Partition::Subscription),
                        anchor,
                    },
                )?;
                return Ok(super::PumpResult::Ended);
            }
            if pending == 0
                && !sources.replay
                && sources.upto.is_none()
                && let Some(failure) = &sources.failure
            {
                return withdraw_subscription(
                    stream,
                    flow,
                    correlation,
                    failure.reason(),
                    Some(reader),
                );
            }
            Ok(super::PumpResult::Open { pending })
        }
        Err(FrameFailure::Closed) => Ok(PumpResult::Ended),
        Err(FrameFailure::Transport(error)) => Err(error),
        Err(FrameFailure::Rejected(reason)) => {
            withdraw_subscription(stream, flow, correlation, reason, Some(reader))
        }
    }
}

