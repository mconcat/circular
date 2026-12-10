#[path = "ledger_preprocess.rs"]
mod preprocess;
#[path = "ledger_projection.rs"]
pub(crate) mod projection;
#[path = "ledger_query_cut.rs"]
mod query_cut;
#[path = "ledger_timeline.rs"]
mod timeline;
pub(crate) use preprocess::Preprocess;
pub(crate) use query_cut::ReadBound;
pub(crate) use timeline::unrecorded_timeline_bins;

use crate::authoring_assembly::projection::AuthoredProjection;
use crate::kernel::system::RecoveryRefusal;
use circular_actors::ProductPayload;
#[cfg(test)]
use circular_core::Sequence;
use circular_core::{BuiltinObservationName, Value};
use circular_core::{
    EncodedPayload, NonZeroTicks, PayloadVersionTag, RecordedInstant, Stamp, Tick, TicksPerSecond,
    TimeSourceKind, TimeSourcePlan, WallAnchored,
};
use circular_plan::{ActorId, NamedActorId, PortId, Role, ScopeId, ScopeRole};
use circular_protocol::InjectionLookup;
use circular_protocol::actor_events::ActorHealthState;
use circular_protocol::declaration_payload::PlanExportKey;
#[cfg(test)]
use circular_store::AppendBatch;
use circular_store::{
    BoundaryFact, BoundaryKey, ClassKey, FailureParams, LiveFrame, ManifestGroups, ObservationKey,
    OpaqueId, PlacementParams, ProductStore, Record, RevisionContext, RunInputs, RunManifest,
    StreamId, TimeParams,
};
use engine::execution_profile::ProductExecutionProfile;
use engine::{RevisionEpochId, RuntimeApprovalQueue, RuntimeApprovalQueueSnapshot};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

/// An Observation cursor completes its envelope-owned class-key prefix with
/// the occurrence coordinates and bucket. ProductRecordCodec and its durable
/// record bytes stay unchanged.
///
/// An emission record's identity `(producer, sequence)` is its stamp,
/// which the envelope holds; its class-key body is empty. Its cursor carries that
/// stamp for the same reason — without it every emission row is one witness, and a
/// page that ends on one repeats the cursor of an earlier page that did.
pub(crate) fn record_witness(
    header: &circular_store::RecordHeader<ProductStore>,
) -> Result<circular_store::OpaqueWitness, String> {
    use circular_store::{ObservationKey, OpaqueWitness, ProductRecordCodec};
    let witness = OpaqueWitness::for_record_ref(header.class(), header.key(), &ProductRecordCodec)
        .map_err(|e| format!("record reference: {e:?}"))?;
    if let ClassKey::Boundary(BoundaryKey::EmissionBody { .. }) = header.key() {
        let mut bytes = witness.as_bytes().to_vec();
        circular_store::push_stamp(&mut bytes, header.at())
            .map_err(|e| format!("record stamp: {e:?}"))?;
        return OpaqueWitness::from_bytes(&bytes).map_err(|e| format!("record reference: {e:?}"));
    }
    let ClassKey::Observation(key) = header.key() else {
        return Ok(witness);
    };
    let mut bytes = witness.as_bytes().to_vec();
    match key {
        ObservationKey::StreamItem(at, _, _) | ObservationKey::GlobalItem(at, _, _) => {
            circular_store::push_stamp(&mut bytes, at)
                .map_err(|e| format!("record stamp: {e:?}"))?;
        }
    }
    bytes.extend(key.bucket().millis().to_be_bytes());
    OpaqueWitness::from_bytes(&bytes).map_err(|e| format!("record reference: {e:?}"))
}

/// Read the complete state-observation cursor issued by `record_witness`.
/// `OpaqueWitness::from_bytes` only checks a class prefix; it does not read a cursor.
pub(crate) fn read_record_witness(bytes: &[u8]) -> Result<(), String> {
    if bytes.first() == Some(&circular_store::APPROVAL_OPENING_POSITION) {
        return circular_runtime::EffectId::decode(&bytes[1..])
            .map(|_| ())
            .map_err(|e| format!("records approval opening cursor: {e:?}"));
    }
    if bytes.starts_with(&[
        circular_store::CLASS_BOUNDARY,
        circular_store::ARRIVAL_KEY_TAG,
    ]) {
        return effect_outcome_owner(&bytes[2..]).map(|_| ());
    }
    let issued = || -> Option<()> {
        let mut reader = circular_core::ByteReader::<circular_core::BigEndian>::new(bytes);
        if reader.byte().ok()? != circular_store::CLASS_OBSERVATION {
            return None;
        }
        let arm = reader.byte().ok()?;
        circular_core::BuiltinObservationName::from_tag(reader.byte().ok()?)?;
        reader.u64().ok()?;
        match arm {
            circular_store::STREAM_ITEM_KEY_TAG => {
                let mut consumed = 0;
                circular_store::take_stamp(reader.rest(), &mut consumed)?;
                reader.take(consumed).ok()?;
            }
            _ => return None,
        }
        reader.u64().ok()?;
        reader.finished().then_some(())
    };
    issued().ok_or_else(|| "records cursor is not an issued record reference".into())
}

/// Read the existing EffectOutcome arrival key, including its recorded owner.
pub(crate) fn effect_outcome_owner(bytes: &[u8]) -> Result<ActorId, String> {
    circular_store::effect_outcome_arrival_owner(bytes)
        .ok_or_else(|| "records reference is not an effect outcome arrival".into())
}

pub(crate) fn actor_health_producer() -> NamedActorId {
    NamedActorId::new(
        circular_plan::ScopeId::root(),
        circular_plan::Name::from_normalized("actor-health-transitions"),
    )
}

/// Why a root's System did not open. Codec and record rejections of its first record know nothing
/// was recorded; any other commit error leaves that record's outcome unknown.
#[derive(Debug)]
pub(crate) enum SystemOpenError {
    /// The approval queue, the root settings owner or the kernel did not open.
    Open(String),
    NotRecorded(engine::arrival_commit::ArrivalCommitError),
    Unknown(engine::arrival_commit::ArrivalCommitError),
}

impl std::fmt::Display for SystemOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Open(reason) => f.write_str(reason),
            Self::NotRecorded(error) => {
                write!(f, "System's first record was not recorded: {error}")
            }
            Self::Unknown(error) => write!(f, "System's first record outcome is unknown: {error}"),
        }
    }
}

impl From<crate::kernel::system::StartFailure> for SystemOpenError {
    fn from(failure: crate::kernel::system::StartFailure) -> Self {
        use crate::kernel::system::StartFailure as F;
        match failure {
            F::Io(error) => Self::Open(format!("failed to start the actor kernel: {error}")),
            F::NotRecorded(error) => Self::NotRecorded(error),
            F::Unknown(error) => Self::Unknown(error),
        }
    }
}

/// What this life's first record is made of before its clock stands: a created root's manifest of
/// the creation fact, or a reopened root's restart facts from its boot fold. [`SystemRuntime::open`]
/// adds the start tick, this boot's id and the wall time at that tick.
pub(crate) enum FirstRecord {
    Created(RunManifest<ProductStore>),
    Reopened(circular_store::RestartFacts),
}

impl FirstRecord {
    pub(crate) fn created(stream: StreamId, project: [u8; 32]) -> Self {
        Self::Created(manifest_of(
            stream,
            circular_store::ProductCreation {
                project,
                environment: engine::authoring_assembly::ledger::genesis_environment(),
            },
        ))
    }
}

/// This life's clock and the wall time at its start tick, read at one instant: the
/// clock anchors on the host monotonic clock when it stands, and the wall clock is read beside it.
fn life_clock(origin: Tick) -> Result<(Arc<WallAnchored>, u64), String> {
    let clock = WallAnchored::new(
        NonZeroTicks::new(1).unwrap(),
        TicksPerSecond::new(1_000).unwrap(),
    )
    .starting_at(origin);
    let wall_millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| {
            format!("the wall clock was before the Unix epoch when this clock started: {error}")
        })?
        .as_millis();
    let wall_millis = u64::try_from(wall_millis)
        .map_err(|_| "the wall clock at this life's clock start overflows".to_owned())?;
    Ok((Arc::new(clock), wall_millis))
}

fn restoration_assembly(
    history: crate::kernel::edit::RevisionHistory,
    inputs: InputRows,
    root: std::path::PathBuf,
    stream: StreamId,
) -> crate::kernel::system::RestorationAssembly {
    let mut boot = Some((history, inputs));
    Box::new(move |view, revision, interrupt, execution, at_boot| {
        let initial = boot.take();
        let prefix = RecordedPrefix::from_edit(
            &view,
            revision,
            interrupt,
            stream,
            &root,
            &execution,
            if at_boot { initial } else { None },
        )?;
        let through = prefix.history;
        let selected = through.select(
            stream,
            &root,
            prefix.recorded,
            prefix.outcomes,
            &prefix.refused,
            &prefix.tail_seeds,
            &execution,
            interrupt,
        )?;
        Ok(crate::kernel::system::RestorationPrefix {
            through,
            view,
            selection: selected,
            rows: crate::kernel::system::RestorationRows {
                admitted: prefix.admitted,
                cell_facts: prefix.cell_facts,
                refused: prefix.refused,
                emitted: prefix.emitted,
                recorded_lives: prefix.recorded_lives,
            },
        })
    })
}

/// The record owner and System outlive user assembly and recovery failures.
/// World receives this handle after Restore and before edit's first publication.
pub(crate) struct SystemRuntime {
    pub(crate) run: Arc<ServerRead>,
    pub(crate) edit: crate::kernel::capability::Root<crate::kernel::capability::Edit>,
    pub(crate) authoring: crate::kernel::edit::Publication,
    pub(crate) edit_end: Arc<crate::kernel::edit::EditEnd>,
    pub(crate) stream: StreamId,
    pub(crate) pipeline: crate::kernel::system::Pipeline,
    pub(crate) journal: engine::ProductDurableArrivalJournal,
    approvals: RuntimeApprovalQueue,
}

impl SystemRuntime {
    pub(crate) fn approval_reader(&self) -> &RuntimeApprovalQueue {
        &self.approvals
    }
    /// Open this root's System on its recorder and boot material. This life's clock starts at
    /// `origin`, and the wall time at that tick is read where the clock stands. System
    /// records `first`, stamped at `origin` with this boot's id and that wall time, as this life's
    /// first record before it reads any command. The root settings inbox orders
    /// initial material and subsequent System applications.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        runtime_directory: &Path,
        stream: StreamId,
        project: [u8; 32],
        journal: engine::ProductDurableArrivalJournal,
        boot: crate::kernel::system::Boot,
        mut edit_boot: crate::kernel::edit::Boot,
        inputs: InputRows,
        interrupt: RecoveryInterrupt,
        limits: crate::daemon::runtime_arrival_retention::RuntimeArrivalLimits,
        approval_boot: crate::runtime_approval::RuntimeApprovalFold,
        origin: Tick,
        first: FirstRecord,
        execution: &ProductExecutionProfile,
        settings: &crate::daemon::harness_settings::RootSettings,
    ) -> crate::daemon::harness_settings::Opened {
        journal.set_record_wake(execution.publication_wake());
        let approvals = RuntimeApprovalQueue::from_boot(journal.clone(), approval_boot);
        let (clock, wall_millis) = life_clock(origin).map_err(SystemOpenError::Open)?;
        let boot_id = execution.boot_id();
        let opening = match first {
            FirstRecord::Created(manifest) => crate::kernel::system::Opening::Created {
                origin,
                manifest,
                stream_start: circular_store::ProductStreamStartBody {
                    boot_id,
                    wall_millis,
                },
            },
            FirstRecord::Reopened(facts) => crate::kernel::system::Opening::Reopened {
                origin,
                restart: circular_store::ProductRestartBody {
                    previous_sequence: facts.previous_sequence,
                    boot_id,
                    wall_millis,
                    reason: facts.reason,
                    unsettled: facts.unsettled,
                },
            },
        };
        let assembly = crate::kernel::edit::Assembly::new(
            circular_plan::ScopeId::root(),
            execution.publication_wake(),
        )
        .map_err(|e| SystemOpenError::Open(e.to_string()))?;
        if let crate::kernel::system::Opening::Created { manifest, .. } = &opening {
            edit_boot = crate::kernel::edit::Boot::created(manifest.groups().revision().creation());
        }
        let (history, edit_boot) = edit_boot.split();
        let restoration = restoration_assembly(
            history,
            inputs,
            journal.source_custody_root().to_owned(),
            stream,
        );
        let authoring = edit_boot
            .authority()
            .ok_or_else(|| SystemOpenError::Open("the edit prefix has no creation".into()))?
            .clone();
        let slot_settings = settings.clone();
        let state_directory = runtime_directory.to_owned();
        let bindings = execution.authoring_bindings().clone();
        settings.open(execution, runtime_directory, move |execution| {
            let diagnostics = execution.diagnostics();
            let reading = execution.clone();
            let (pipeline, step) = crate::kernel::system::Pipeline::start(
                clock,
                stream,
                journal.clone(),
                Arc::new(execution),
                &approvals,
                boot,
                opening,
                restoration,
                assembly.root.clone(),
            )?;
            if let Err(error) = pipeline.restore(interrupt) {
                match error {
                    crate::kernel::system::OperationError::Preparation(reason) => {
                        diagnostics.send(format!(
                            "circular-daemon: recorded recovery failure: {reason}"
                        ));
                    }
                    crate::kernel::system::OperationError::Interrupted => {}
                    other => return Err(SystemOpenError::Open(other.to_string())),
                }
            }
            let column = journal
                .open_column(&ActorId::System(circular_plan::SystemActor::Edit))
                .map_err(SystemOpenError::Open)?;
            let run = Arc::new(ServerRead {
                journal: Some(journal.reader()),
                input: Some(ServerIngress {
                    diagnostics: reading.diagnostics(),
                    published: pipeline.published(),
                    journal: Some(journal.clone()),
                    limits,
                }),
                approval_owner: Some(approvals.clone()),
                run: stream,
                project,
                store: circular_store::JournalView::empty_placeholder(),
                published: pipeline.published(),
                execution: reading,
            });
            let stand_slot = interrupt.observed().is_ok();
            let slot_pipeline = pipeline.clone();
            let place = move |opened: crate::kernel::edit::Opened| {
                let crate::kernel::edit::Opened {
                    root: edit,
                    door,
                    publication,
                    end: edit_end,
                } = opened;
                let owner = Arc::new(Self {
                    run,
                    edit,
                    authoring: publication,
                    edit_end,
                    stream,
                    pipeline: slot_pipeline,
                    journal,
                    approvals,
                });
                let slot = stand_slot.then(|| {
                    Arc::new(crate::daemon::read_world::SharedWorld::new(
                        crate::daemon::platform::World {
                            settings: slot_settings,
                            system: crate::daemon::root_execution::Execution::Standing(
                                owner.clone(),
                            ),
                            edit_door: Some(door),
                            state_directory,
                        },
                        authoring,
                    ))
                });
                (owner, slot)
            };
            let (owner, slot) = if stand_slot {
                pipeline
                    .start_edit(assembly, edit_boot, column, bindings, place)
                    .map_err(SystemOpenError::Open)?
            } else {
                let (opened, _, _) = assembly.into_parts();
                place(opened)
            };
            Ok((owner, step, slot))
        })
    }

    pub(crate) fn read_view(&self) -> circular_store::JournalView {
        self.journal.read_view()
    }
}

/// Immutable, consistently sealed journal prefix. It owns no runtime driver.
#[derive(Clone)]
pub(crate) struct ServerRead {
    journal: Option<crate::product_arrival_journal::ArrivalReadPrefix>,
    input: Option<ServerIngress>,
    approval_owner: Option<RuntimeApprovalQueue>,
    run: StreamId,
    project: [u8; 32],
    store: circular_store::JournalView,
    published: Arc<arc_swap::ArcSwap<crate::kernel::system::SystemPublication>>,
    execution: ProductExecutionProfile,
}
impl ServerRead {
    pub(crate) fn publication(&self) -> Arc<crate::kernel::system::SystemPublication> {
        self.published.load_full()
    }

    pub(crate) const fn project(&self) -> [u8; 32] {
        self.project
    }

    pub(crate) fn frozen(&self) -> Self {
        Self {
            store: self.arrival_prefix(),
            input: None,
            approval_owner: self.reading_directory().map(|directory| {
                RuntimeApprovalQueue::recorded(
                    &engine::state_journal::state_journal_path(directory),
                    &self.execution,
                )
            }),
            ..self.clone()
        }
    }

    fn reading_directory(&self) -> Option<&Path> {
        self.journal
            .as_ref()
            .map(|journal| journal.source_custody_root())
    }
    pub(crate) fn approval_reader(&self) -> Option<&RuntimeApprovalQueue> {
        self.approval_owner.as_ref()
    }
    pub(crate) fn caught_up(&self) -> Option<Self> {
        let view = self.journal.as_ref()?.read_view();
        (!view.same(&self.store)
            && (self.store.is_placeholder()
                || view.origin() != self.store.origin()
                || view.surface_mark() != self.store.surface_mark()))
        .then(|| Self {
            store: view,
            ..self.clone()
        })
    }
    pub(crate) fn arrival_prefix(&self) -> circular_store::JournalView {
        self.journal
            .as_ref()
            .map(crate::product_arrival_journal::ArrivalReadPrefix::read_view)
            .unwrap_or_else(|| self.store.clone())
    }
    pub(crate) fn approval_snapshot(&self) -> Result<RuntimeApprovalQueueSnapshot, String> {
        self.approval_owner.as_ref().map_or_else(
            || RuntimeApprovalQueue::new().snapshot(),
            RuntimeApprovalQueue::snapshot,
        )
    }
}
/// Arrival origin shared by live queries, subscriptions, and replay projection.
/// External arrivals without a recorded causal parent keep their origin unknown.
fn arrival_origin_stamp(
    record: &circular_store::BoundaryRecord<ProductStore>,
) -> Option<&Stamp<ActorId>> {
    let BoundaryFact::Arrival {
        origin,
        causal_parents,
        ..
    } = record.fact()
    else {
        return None;
    };
    match origin.as_ref() {
        circular_store::ArrivalOrigin::EdgeDelivery { sender, .. } => Some(sender),
        circular_store::ArrivalOrigin::ExternalInject { .. } => {
            causal_parents.last().map(circular_core::EventId::stamp)
        }
        circular_store::ArrivalOrigin::Capability { .. } => None,
        _ => Some(record.header().at()),
    }
}

#[cfg(test)]
pub(crate) fn arrival_digest(row: &Value) -> Value {
    let fields = row.as_object().expect("arrival row is an object");
    Value::object(["role", "kind", "origin", "body"].map(|key| {
        (
            key,
            fields
                .get(key)
                .unwrap_or_else(|| panic!("arrival row has `{key}`"))
                .clone(),
        )
    }))
    .expect("four distinct keys")
}

#[cfg(test)]
pub(crate) fn external_arrival_digest(role: &str, origin: &[u8], body: Value) -> Value {
    Value::object([
        ("role", Value::string(role)),
        ("kind", Value::Int(4)),
        ("origin", Value::bytes(origin.to_vec())),
        ("body", body),
    ])
    .expect("four distinct keys")
}

include!("ledger_read.rs");

pub(crate) struct ServerReplayCheckpoint {
    revision: RevisionEpochId,
    cut: circular_runtime::LogCut,
}

impl ServerReplayCheckpoint {
    pub(crate) const fn revision(&self) -> RevisionEpochId {
        self.revision
    }

    pub(crate) const fn cut(&self) -> &circular_runtime::LogCut {
        &self.cut
    }
}

type RecordedColumns = engine::recorded::RecordedColumns;

pub(crate) use crate::kernel::system::RecoveryInterrupt;
impl RecoveryInterrupt {
    pub(crate) fn process() -> Self {
        Self::new(crate::daemon::shutdown::requested)
    }
}

pub(crate) struct RecordedPrefix {
    cell_facts: BTreeMap<NamedActorId, Vec<Record<ProductStore>>>,
    emitted: BTreeMap<ActorId, crate::kernel::record::Emitted>,
    recorded_lives: BTreeMap<ActorId, crate::kernel::system::RecordedChannels>,
    history: crate::kernel::edit::Through,
    recorded: RecordedColumns,
    admitted: BTreeMap<NamedActorId, Vec<crate::kernel::column::Admitted>>,
    outcomes: BTreeMap<NamedActorId, Vec<crate::kernel::column::Outcome>>,
    refused: BTreeMap<NamedActorId, RecoveryRefusal>,
    tail_seeds: BTreeMap<NamedActorId, crate::kernel::snapshot::Snapshot>,
}

impl RecordedPrefix {
    #[allow(clippy::too_many_arguments)]
    fn from_edit(
        view: &circular_store::JournalView,
        revision: RevisionEpochId,
        interrupt: RecoveryInterrupt,
        stream: StreamId,
        root: &Path,
        execution: &ProductExecutionProfile,
        boot: Option<(crate::kernel::edit::RevisionHistory, InputRows)>,
    ) -> Result<Self, crate::kernel::system::Unprepared> {
        interrupt.observed()?;
        let (history, mut inputs) = match boot {
            Some((history, mut inputs)) => {
                for row in view.rows(inputs.read_through..view.end()) {
                    interrupt.observed()?;
                    inputs.retain(&row.map_err(String::from)?.into_record());
                }
                (history, inputs)
            }
            None => {
                let mut edit = crate::kernel::edit::Boot::default();
                let mut inputs = InputRows::default();
                for row in view.rows(0..view.end()) {
                    interrupt.observed()?;
                    let row = row.map_err(String::from)?.into_record();
                    inputs.retain(&row);
                    if row.header().at().revision() <= revision {
                        edit.retain_declarations(&row)?;
                    }
                }
                (edit.take_history(), inputs)
            }
        };
        let history = history.through(revision)?;
        let tail_seeds =
            inputs.materialize_pre_cut(view, &history, stream, root, execution, interrupt)?;
        let RecordedInputs {
            columns: recorded,
            admitted,
            outcomes,
            refused,
            cell_facts,
            emitted,
            recorded_lives,
        } = stopped_run_arrivals_after(
            inputs,
            history.revisions.keys().copied(),
            &tail_seeds,
            interrupt,
        )?;
        Ok(Self {
            cell_facts,
            emitted,
            recorded_lives,
            history,
            recorded,
            admitted,
            outcomes,
            refused,
            tail_seeds,
        })
    }
}

struct RecordedInputs {
    columns: RecordedColumns,
    cell_facts: BTreeMap<NamedActorId, Vec<Record<ProductStore>>>,
    emitted: BTreeMap<ActorId, crate::kernel::record::Emitted>,
    recorded_lives: BTreeMap<ActorId, crate::kernel::system::RecordedChannels>,
    admitted: BTreeMap<NamedActorId, Vec<crate::kernel::column::Admitted>>,
    outcomes: BTreeMap<NamedActorId, Vec<crate::kernel::column::Outcome>>,
    refused: BTreeMap<NamedActorId, RecoveryRefusal>,
}

enum ReadRow {
    Arrival(engine::recorded::RecordedArrival),
    Outcome(crate::kernel::column::Outcome),
    Admitted(crate::kernel::column::Admitted),
}

struct AttachedPreCut {
    origin: usize,
    inputs: engine::recovery_checkpoint::PreCutInputs,
    lives: crate::kernel::record::LifeStarts,
    settled: BTreeMap<ActorId, crate::kernel::outlet::Settled>,
    next_indices: BTreeMap<ActorId, circular_core::ArrivalIndex>,
}

/// The first journal fold separates actor input rows from the other records.
/// Payload shapes travel with their recorded bodies. This material is moved
/// into one recovery request and then discarded.
#[derive(Default)]
pub(crate) struct InputRows {
    read_through: usize,
    actors: BTreeMap<ActorId, Vec<Record<ProductStore>>>,
    lives: crate::kernel::record::LifeStarts,
    observations: Vec<Record<ProductStore>>,
    dead_letters: Vec<Record<ProductStore>>,
    emissions: Vec<Stamp<ActorId>>,
    pre_cut_emitted: BTreeMap<ActorId, crate::kernel::record::Emitted>,
    pre_cut: Option<Box<AttachedPreCut>>,
}

impl InputRows {
    pub(crate) fn attach_pre_cut(
        &mut self,
        pre_cut: Option<(usize, engine::recovery_checkpoint::PreCutInputs)>,
        system: &crate::kernel::system::Boot,
    ) {
        let Some((origin, inputs)) = pre_cut else {
            return;
        };
        self.read_through = self.read_through.saturating_add(origin);
        self.pre_cut = Some(Box::new(AttachedPreCut {
            origin,
            inputs,
            lives: system.lives().clone(),
            settled: system.settled_map().clone(),
            next_indices: system.next_indices(),
        }));
    }

    fn synthesize_stop_record(
        actor: &NamedActorId,
        stop: &crate::kernel::snapshot::StoppedArrival,
    ) -> Record<ProductStore> {
        let life = crate::kernel::actor::Life::Stop(stop.consumed);
        let payload = crate::kernel::turn::lifecycle_payload(&life);
        let body =
            crate::recorded::RecordedPayload::encode_journal(&payload).expect("lifecycle payload");
        Record::Boundary(circular_store::BoundaryRecord::arrival(
            actor.as_actor_id(),
            stop.at.clone(),
            circular_store::RecordOrigin::Stream,
            circular_store::ArrivalOrigin::EdgeDelivery {
                edge: circular_plan::EdgeId::outcome(actor.clone()),
                sender: stop.at.clone(),
            },
            circular_store::ArrivalBody::Owned(body),
            stop.index,
            Box::new([]),
            stop.observed_at,
            Some(
                PortId::try_derived(circular_actors::LIFECYCLE_PORT_NAME.to_owned())
                    .expect("lifecycle inlet"),
            ),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    fn materialize_pre_cut(
        &mut self,
        view: &circular_store::JournalView,
        history: &crate::kernel::edit::Through,
        stream: StreamId,
        root: &Path,
        execution: &ProductExecutionProfile,
        interrupt: RecoveryInterrupt,
    ) -> Result<
        BTreeMap<NamedActorId, crate::kernel::snapshot::Snapshot>,
        crate::kernel::system::Unprepared,
    > {
        let Some(attached) = self.pre_cut.take() else {
            return Ok(BTreeMap::new());
        };
        let AttachedPreCut {
            origin,
            inputs: mut pre,
            lives: mut combined_lives,
            settled,
            next_indices,
        } = *attached;
        combined_lives.merge(&self.lives);
        self.lives = combined_lives;

        if history.revisions[&history.last]
            .as_ref()
            .is_ok_and(|latest| {
                latest.graph.actors().values().any(|declaration| {
                    *declaration.domain().actor_type() == circular_plan::ActorType::Replicator
                })
            })
        {
            pre.materialize_cell_facts(&self.lives)
                .map_err(String::from)?;
        }

        let mut merged_obs = Vec::new();
        for (actor, rows) in pre.cell_facts {
            for (_, row) in rows {
                if self.lives.holds(&actor, row.header().at()) {
                    merged_obs.push(row);
                }
            }
        }
        merged_obs.append(&mut self.observations);
        self.observations = merged_obs;

        for (actor, em) in pre.pre_life_emitted {
            let (last, own) = em.parts();
            self.pre_cut_emitted
                .entry(actor)
                .or_default()
                .retain_parts(last, own);
        }
        for at in &self.emissions {
            if !self.lives.holds(at.producer(), at) {
                self.pre_cut_emitted
                    .entry(at.producer().clone())
                    .or_default()
                    .retain_stamp(at);
            }
        }

        let mut admissions_by_actor: BTreeMap<ActorId, Vec<(u64, Record<ProductStore>)>> =
            BTreeMap::new();
        for ((actor, _, _), entry) in std::mem::take(&mut pre.open_admissions) {
            admissions_by_actor.entry(actor).or_default().push(entry);
        }
        for (actor, mut prefix) in admissions_by_actor {
            prefix.sort_by_key(|(ord, _)| *ord);
            let mut records: Vec<_> = prefix.into_iter().map(|(_, record)| record).collect();
            let tail = self.actors.remove(&actor).unwrap_or_default();
            records.extend(tail);
            self.actors.insert(actor, records);
        }

        let Ok(latest_flat) = &history.revisions[&history.last] else {
            return Ok(BTreeMap::new());
        };

        let cell_facts_by_actor =
            crate::kernel::system::cell_facts(&self.observations, &self.lives);
        for actor_id in next_indices.keys() {
            let ActorId::Scoped {
                scope,
                local: circular_plan::LocalKey::Named(name),
            } = actor_id
            else {
                continue;
            };
            let actor = NamedActorId::new(scope.clone(), name.clone());
            let Some((owner, _)) = crate::kernel::system::cell_owner(&actor) else {
                continue;
            };
            if !latest_flat.graph.actors().get(&owner).is_some_and(|decl| {
                *decl.domain().actor_type() == circular_plan::ActorType::Replicator
            }) {
                continue;
            }
            let life_start = self.lives.get(actor_id).map_or(0, |l| l.index().get());
            let mut prefix_rows = Vec::new();
            for pos in view.arrival_positions_since(actor_id, life_start)? {
                interrupt.observed()?;
                if pos >= origin {
                    break;
                }
                prefix_rows.push(view.row(pos)?.into_owned());
            }
            if !prefix_rows.is_empty() {
                let tail = self.actors.remove(actor_id).unwrap_or_default();
                prefix_rows.extend(tail);
                self.actors.insert(actor_id.clone(), prefix_rows);
            }
        }

        let mut last_config_outlet = BTreeMap::new();
        for (revision, flat) in &history.revisions {
            if let Ok(flat) = flat {
                for edge in flat.graph.edges() {
                    if matches!(edge.id(), circular_plan::EdgeId::ConfigReference { .. }) {
                        last_config_outlet.insert(edge.from().actor(), *revision);
                    }
                }
            }
        }
        let mut tail_seeds = BTreeMap::new();
        let mut standing_cache = BTreeMap::new();
        for actor in latest_flat.graph.actors().keys() {
            interrupt.observed()?;
            let actor_id = actor.as_actor_id();
            let life_start = self.lives.get(&actor_id).map_or(0, |l| l.index().get());
            let cut_next = pre
                .last_two_arrivals
                .get(&actor_id)
                .and_then(|(first, _)| first.as_ref())
                .map_or(0, |(idx, _)| idx.get() + 1);
            if cut_next <= life_start {
                continue;
            }
            let valid_seed = (|| -> Option<crate::kernel::snapshot::Snapshot> {
                let ckpt_path =
                    crate::kernel::snapshot::path(root, stream, actor, &execution.diagnostics())
                        .ok()?;
                let snap = crate::kernel::snapshot::read_sync(&ckpt_path)?;
                let end_next = next_indices
                    .get(&actor_id)
                    .copied()
                    .map_or(0, circular_core::ArrivalIndex::get);
                if snap.stream != stream
                    || snap.previous.producer() != &actor_id
                    || snap.life_start.get() != life_start
                    || snap.index.get() <= life_start
                    || snap.index.get() > end_next
                {
                    return None;
                }
                if let Some(stop) = &snap.stopped
                    && snap.index > stop.consumed
                {
                    return None;
                }
                if let Some(tail_rows) = self.actors.get(&actor_id) {
                    for record in tail_rows {
                        if let Record::Boundary(boundary) = record
                            && let BoundaryFact::Arrival {
                                inlet,
                                arrival_index,
                                ..
                            } = boundary.fact()
                        {
                            if *arrival_index < snap.index {
                                return None;
                            }
                            if inlet
                                .as_ref()
                                .is_some_and(|p| p.as_str() == circular_actors::LIFECYCLE_PORT_NAME)
                            {
                                return None;
                            }
                        }
                    }
                }
                if !history.can_tail_seed_actor(
                    actor,
                    snap.revision,
                    snap.life_revision,
                    last_config_outlet.get(actor).copied(),
                ) {
                    return None;
                }
                if !history.can_restore_tail_seed_behavior(
                    view,
                    &mut standing_cache,
                    stream,
                    actor,
                    &snap,
                    execution,
                ) {
                    return None;
                }
                if crate::kernel::outlet::Outlets::default()
                    .restore_last(snap.last_emissions.clone())
                    .is_none()
                    || crate::kernel::effect::Timers::from_value(&snap.timers).is_none()
                {
                    return None;
                }
                if let Some(facts) = cell_facts_by_actor.get(actor) {
                    let mut latest_inc: Option<(circular_core::Hlc, u64)> = None;
                    for record in facts {
                        if matches!(
                            record.header().key(),
                            ClassKey::Observation(ObservationKey::StreamItem(_, _, item))
                                if item.kind() == &BuiltinObservationName::InstanceTransition
                        ) {
                            return None;
                        }
                        match engine::incarnation_transition::standing_incarnation(record) {
                            Ok(Some((_, generation))) => {
                                let hlc = record.header().at().hlc();
                                if hlc > snap.previous.hlc() {
                                    return None;
                                }
                                if latest_inc.is_none_or(|(prev, _)| prev <= hlc) {
                                    latest_inc = Some((hlc, generation));
                                }
                            }
                            Err(_) => return None,
                            Ok(None) => {}
                        }
                    }
                    if let Some((_, generation)) = latest_inc
                        && generation != snap.generation
                    {
                        return None;
                    }
                }
                let mut actor_settled = settled.get(&actor_id).cloned().unwrap_or_default();
                let pre_em = self
                    .pre_cut_emitted
                    .get(&actor_id)
                    .and_then(|e| e.parts().0);
                actor_settled.replay_after(pre_em);
                if !snap
                    .emitted
                    .is_none_or(|seq| actor_settled.recorded(seq.get()))
                    || !snap
                        .sent
                        .iter()
                        .all(|(edge, sent)| actor_settled.covers_sent(edge, sent))
                {
                    return None;
                }
                let prev_idx = snap.index.get() - 1;
                let last_two = pre.last_two_arrivals.get(&actor_id);
                let prev_matches = if let Some((first, second)) = last_two {
                    if first.as_ref().is_some_and(|(idx, _)| idx.get() == prev_idx) {
                        first.as_ref().is_some_and(|(_, st)| st == &snap.previous)
                    } else if second
                        .as_ref()
                        .is_some_and(|(idx, _)| idx.get() == prev_idx)
                    {
                        second.as_ref().is_some_and(|(_, st)| st == &snap.previous)
                    } else if prev_idx < cut_next {
                        let pos = view.first_arrival_position(&actor_id, prev_idx).ok()??;
                        view.row(pos).ok()?.header().at() == &snap.previous
                    } else {
                        self.actors
                            .get(&actor_id)
                            .into_iter()
                            .flatten()
                            .any(|r| {
                                matches!(r, Record::Boundary(b)
                                    if matches!(b.fact(), BoundaryFact::Arrival { arrival_index, .. }
                                        if arrival_index.get() == prev_idx))
                                    && r.header().at() == &snap.previous
                            })
                    }
                } else {
                    false
                };
                if !prev_matches {
                    return None;
                }
                Some(snap)
            })();

            if let Some(snap) = valid_seed {
                let mut prefix_rows = Vec::new();
                let clean_stop_at_cut = snap.stopped.as_ref().is_some_and(|stop| {
                    stop.index == snap.index
                        && stop.index.get() + 1 == cut_next
                        && pre
                            .last_two_arrivals
                            .get(&actor_id)
                            .and_then(|(first, _)| first.as_ref())
                            .is_some_and(|(idx, st)| *idx == stop.index && st == &stop.at)
                });
                if clean_stop_at_cut {
                    let stop = snap.stopped.as_ref().expect("checked above");
                    prefix_rows.push(Self::synthesize_stop_record(actor, stop));
                } else if snap.index.get() < cut_next {
                    for pos in view.arrival_positions_since(&actor_id, snap.index.get())? {
                        interrupt.observed()?;
                        if pos >= origin {
                            break;
                        }
                        prefix_rows.push(view.row(pos)?.into_owned());
                    }
                }
                if !prefix_rows.is_empty() {
                    let tail = self.actors.remove(&actor_id).unwrap_or_default();
                    prefix_rows.extend(tail);
                    self.actors.insert(actor_id, prefix_rows);
                }
                tail_seeds.insert(actor.clone(), snap);
            } else {
                let mut prefix_rows = Vec::new();
                for pos in view.arrival_positions_since(&actor_id, life_start)? {
                    interrupt.observed()?;
                    if pos >= origin {
                        break;
                    }
                    prefix_rows.push(view.row(pos)?.into_owned());
                }
                if !prefix_rows.is_empty() {
                    let tail = self.actors.remove(&actor_id).unwrap_or_default();
                    prefix_rows.extend(tail);
                    self.actors.insert(actor_id, prefix_rows);
                }
            }
        }
        Ok(tail_seeds)
    }

    pub(crate) fn retain(&mut self, record: &Record<ProductStore>) {
        self.read_through += 1;
        if matches!(record.header().at().producer(), ActorId::System(_))
            && matches!(record, Record::Boundary(row)
                if matches!(row.fact(), BoundaryFact::Arrival { origin, .. }
                    if matches!(origin.as_ref(), circular_store::ArrivalOrigin::Capability { .. })))
        {
            return;
        }
        self.lives.retain(record);
        match record {
            Record::Boundary(boundary) => match boundary.fact() {
                BoundaryFact::EmissionBody { .. } => {
                    self.emissions.push(record.header().at().clone())
                }
                _ => {}
            },
            Record::Observation(observation) => {
                if let ClassKey::Observation(ObservationKey::StreamItem(_, _, item)) =
                    observation.header().key()
                {
                    match item.kind() {
                        BuiltinObservationName::InstanceTransition
                        | BuiltinObservationName::IncarnationTransition => {
                            self.observations.push(record.clone())
                        }
                        BuiltinObservationName::DeadLetterEntry => {
                            self.dead_letters.push(record.clone())
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if let ClassKey::Boundary(
            BoundaryKey::Arrival { actor, .. } | BoundaryKey::Admission { actor, .. },
        ) = record.header().key()
        {
            self.actors
                .entry(actor.clone())
                .or_default()
                .push(record.clone());
        }
    }
}

/// Read the immutable prefix once into actor-owned recovery material. Each
/// column is restricted to its final recorded activation before any hook runs.
/// The encoded journal remains shared; a decoded whole-prefix buffer is never built.
fn stopped_run_arrivals_after(
    records: InputRows,
    revisions: impl IntoIterator<Item = RevisionEpochId>,
    tail_seeds: &BTreeMap<NamedActorId, crate::kernel::snapshot::Snapshot>,
    interrupt: RecoveryInterrupt,
) -> Result<RecordedInputs, crate::kernel::system::Unprepared> {
    let mut outcomes = BTreeMap::<NamedActorId, Vec<crate::kernel::column::Outcome>>::new();
    let revisions = revisions
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>();
    let mut columns: RecordedColumns = BTreeMap::new();
    let mut indices = BTreeMap::<NamedActorId, Vec<circular_core::ArrivalIndex>>::new();
    let mut admitted = BTreeMap::<NamedActorId, Vec<crate::kernel::column::Admitted>>::new();
    let mut delivered =
        std::collections::HashSet::<(NamedActorId, circular_plan::EdgeId, Stamp<ActorId>)>::new();
    let mut unread = Vec::new();
    let InputRows {
        actors,
        lives,
        observations,
        dead_letters,
        emissions,
        mut pre_cut_emitted,
        read_through: _,
        pre_cut: _,
    } = records;
    for record in &dead_letters {
        if let Ok(Some(letter)) = engine::dead_letter_writer::dead_letter_value(record)
            && let Some(fields) = letter.as_object()
            && let Some(origin_actor) = fields
                .get("origin")
                .and_then(|origin| origin.as_object())
                .and_then(|origin| origin.get("actor"))
                .and_then(|actor| circular_runtime::product_identity::actor_from_value(actor).ok())
            && let ActorId::Scoped {
                scope,
                local: circular_plan::LocalKey::Named(name),
            } = origin_actor
            && let Some(edge) = fields
                .get("target")
                .and_then(|target| circular_runtime::product_identity::edge_from_value(target).ok())
            && let Some(dropped) = fields
                .get("dropped")
                .and_then(|dropped| circular_store::record_stamp_from_value(dropped).ok())
        {
            delivered.insert((NamedActorId::new(scope, name), edge, dropped));
        }
    }
    for (actor_id, actor_records) in actors {
        let life = lives.get(&actor_id);
        let is_tail_seeded = match &actor_id {
            ActorId::Scoped {
                scope,
                local: circular_plan::LocalKey::Named(name),
            } => tail_seeds.contains_key(&NamedActorId::new(scope.clone(), name.clone())),
            _ => false,
        };
        let mut life_opened = life.is_none() || is_tail_seeded;
        for record in actor_records {
            let record = &record;
            interrupt.observed()?;
            let Record::Boundary(boundary) = record else {
                continue;
            };
            let ClassKey::Boundary(
                BoundaryKey::Arrival { actor, .. } | BoundaryKey::Admission { actor, .. },
            ) = boundary.header().key()
            else {
                continue;
            };
            let ActorId::Scoped {
                scope,
                local: circular_plan::LocalKey::Named(name),
            } = actor
            else {
                return Err(crate::kernel::system::Unprepared::Preparation(
                    "stopped-run journal contains an unnamed arrival actor".into(),
                ));
            };
            let actor = NamedActorId::new(scope.clone(), name.clone());
            let (result, origin, arrival_index, causal_parents, observed_at, route_edge) =
                match boundary.fact() {
                    BoundaryFact::Arrival {
                        result,
                        origin,
                        arrival_index,
                        causal_parents,
                        observed_at,
                        route_edge,
                        ..
                    } => (
                        result,
                        origin,
                        Some(arrival_index),
                        causal_parents,
                        observed_at,
                        route_edge,
                    ),
                    BoundaryFact::Admission {
                        result,
                        origin,
                        causal_parents,
                        observed_at,
                        route_edge,
                        ..
                    } => (
                        result,
                        origin,
                        None,
                        causal_parents,
                        observed_at,
                        route_edge,
                    ),
                    _ => continue,
                };
            if let Some(arrival_index) = arrival_index {
                if let circular_store::ArrivalOrigin::EdgeDelivery { edge, sender } =
                    origin.as_ref()
                {
                    delivered.insert((actor.clone(), edge.clone(), sender.clone()));
                }
                if life.is_some_and(|life| *arrival_index == life.index()) {
                    life_opened = true;
                }
                if life.is_some_and(|life| *arrival_index < life.index()) {
                    continue;
                }
                indices
                    .entry(actor.clone())
                    .or_default()
                    .push(*arrival_index);
            } else if !life_opened {
                continue;
            }
            let read = || -> Result<ReadRow, RecoveryRefusal> {
                let revision = boundary.header().at().revision();
                if !revisions.contains(&revision) {
                    return Err("arrival revision missing".into());
                }
                if matches!(
                    origin.as_ref(),
                    circular_store::ArrivalOrigin::EffectOutcome { .. }
                ) {
                    let index =
                        arrival_index.ok_or("a recorded effect outcome is not an arrival")?;
                    use engine::effect_outcome_record::{
                        EffectOutcomeReadError, read_effect_outcome,
                    };
                    let recorded = read_effect_outcome(record)
                        .map_err(|error| match error {
                            EffectOutcomeReadError::Body { detail, message } => RecoveryRefusal {
                                reason: message,
                                detail: Some(detail),
                            },
                            EffectOutcomeReadError::Record(detail) => detail.into(),
                        })?
                        .ok_or("a recorded effect outcome carries no recorded result")?;
                    return Ok(ReadRow::Outcome(crate::kernel::column::Outcome {
                        index: *index,
                        at: boundary.header().at().clone(),
                        observed_at: *observed_at,
                        outcome: circular_runtime::EffectOutcome::new(
                            recorded.effect,
                            recorded.result,
                        )
                        .with_failure_progress(recorded.failure_progress),
                    }));
                }
                let (runtime_origin, inlet, body) = arrival_material(&actor, boundary)?;
                let parents = causal_parents
                    .iter()
                    .map(|parent| parent.stamp().clone())
                    .collect::<Vec<_>>()
                    .into_boxed_slice();
                let Some(arrival_index) = arrival_index else {
                    let circular_runtime::ArrivalOrigin::EdgeDelivery { edge, stamp } =
                        runtime_origin
                    else {
                        return Err("a recorded admission is not an owned wire delivery".into());
                    };
                    return Ok(ReadRow::Admitted(crate::kernel::column::Admitted {
                        edge,
                        inlet,
                        sender: stamp,
                        parents,
                        payload: body,
                        result: result.clone(),
                        observed_at: *observed_at,
                    }));
                };
                let arrival = engine::recorded::RecordedArrival::new(
                    actor.clone(),
                    boundary.header().at().clone(),
                    *arrival_index,
                    runtime_origin,
                    inlet,
                    body,
                    *observed_at,
                )
                .with_causal_parents(parents)
                .with_route_edge(route_edge.clone())
                .with_result(result.clone());
                Ok(ReadRow::Arrival(arrival))
            };
            match read() {
                Ok(ReadRow::Arrival(arrival)) => columns.entry(actor).or_default().push(arrival),
                Ok(ReadRow::Admitted(admission)) => {
                    admitted.entry(actor).or_default().push(admission);
                }
                Ok(ReadRow::Outcome(outcome)) => outcomes.entry(actor).or_default().push(outcome),
                Err(reason) => {
                    unread.push((actor, arrival_index.copied(), reason));
                }
            }
        }
    }
    let belongs = |actor: &NamedActorId, index: circular_core::ArrivalIndex| {
        lives
            .get(&actor.as_actor_id())
            .is_none_or(|life| index >= life.index())
    };
    let mut refused = BTreeMap::new();
    for (actor, index, reason) in unread {
        if index.is_none_or(|index| belongs(&actor, index)) {
            refused.entry(actor).or_insert(reason);
        }
    }
    for (actor, column) in &mut columns {
        column.retain(|row| belongs(actor, row.index()));
        column.sort_by_key(engine::recorded::RecordedArrival::index);
    }
    for (actor, column) in &mut outcomes {
        column.retain(|row| belongs(actor, row.index));
    }
    for (actor, indices) in &mut indices {
        indices.retain(|index| belongs(actor, *index));
        indices.sort();
        let first = tail_seeds.get(actor).map_or_else(
            || {
                lives
                    .get(&actor.as_actor_id())
                    .map_or(0, |life| life.index().get())
            },
            |seed| seed.index.get(),
        );
        if indices
            .iter()
            .enumerate()
            .any(|(offset, index)| index.get() != first + offset as u64)
        {
            refused.entry(actor.clone()).or_insert_with(|| {
                format!("recorded arrival column for {actor:?} is not dense").into()
            });
        }
    }
    for (actor, admissions) in &mut admitted {
        admissions.retain(|admission| {
            !delivered.contains(&(
                actor.clone(),
                admission.edge.clone(),
                admission.sender.clone(),
            ))
        });
    }
    admitted.retain(|_, admissions| !admissions.is_empty());
    for (actor, em) in lives.emitted(emissions.iter()) {
        let (last, own) = em.parts();
        pre_cut_emitted
            .entry(actor)
            .or_default()
            .retain_parts(last, own);
    }
    Ok(RecordedInputs {
        cell_facts: crate::kernel::system::cell_facts(&observations, &lives),
        emitted: pre_cut_emitted,
        recorded_lives: crate::kernel::system::RecordedChannels::from_lives(&lives),
        columns,
        admitted,
        outcomes,
        refused,
    })
}

fn arrival_material(
    actor: &NamedActorId,
    boundary: &circular_store::BoundaryRecord<ProductStore>,
) -> Result<
    (
        circular_runtime::ArrivalOrigin<
            ActorId,
            circular_runtime::EffectId,
            circular_runtime::EffectId,
        >,
        PortId,
        engine::recorded::RecordedPayload,
    ),
    RecoveryRefusal,
> {
    let (origin, recorded_inlet, route_edge, body) = match boundary.fact() {
        BoundaryFact::Arrival {
            origin,
            inlet,
            route_edge,
            body,
            ..
        }
        | BoundaryFact::Admission {
            origin,
            inlet,
            route_edge,
            body,
            ..
        } => (origin, inlet, route_edge, body),
        _ => return Err("only an arrival or admission can supply inlet data".into()),
    };
    let runtime_origin = match origin.as_ref() {
        circular_store::ArrivalOrigin::EdgeDelivery { edge, sender } => {
            if matches!(edge, circular_plan::EdgeId::Outcome { target } if target != actor) {
                return Err("reserved ingress target differs from arrival actor".into());
            }
            circular_runtime::ArrivalOrigin::EdgeDelivery {
                edge: edge.clone(),
                stamp: sender.clone(),
            }
        }
        circular_store::ArrivalOrigin::TimerFire { timer } => {
            circular_runtime::ArrivalOrigin::TimerFire {
                timer: timer.clone(),
            }
        }
        circular_store::ArrivalOrigin::ExternalInject { origin } => {
            if matches!(route_edge, Some(edge) if !matches!(edge, circular_plan::EdgeId::Declared { .. }))
            {
                return Err("external arrival route is not a declared edge".into());
            }
            circular_runtime::ArrivalOrigin::ExternalInject {
                origin: circular_runtime::ExternalOrigin::try_new(origin.body().to_vec())
                    .map_err(|_| "recorded external origin is empty".to_owned())?,
            }
        }
        circular_store::ArrivalOrigin::EffectOutcome { .. } => {
            return Err("effect outcome has no inlet payload".into());
        }
        circular_store::ArrivalOrigin::Capability {
            sender: circular_runtime::CapabilitySender::System(circular_plan::SystemActor::Edit),
            question: question @ circular_runtime::CapabilityQuestion::Request(_),
            right: circular_runtime::CapabilityRight::Answer,
            correlation,
            ..
        } => {
            let body = body.payload().ok_or("capability answer has no body")?;
            return Ok((
                circular_runtime::ArrivalOrigin::Capability {
                    sender: circular_runtime::CapabilitySender::System(
                        circular_plan::SystemActor::Edit,
                    ),
                    life: (),
                    question: question.clone(),
                    right: circular_runtime::CapabilityRight::Answer,
                    correlation: *correlation,
                },
                crate::kernel::actor::outcome_inlet(),
                engine::recorded::RecordedPayload::from_capability(body)?,
            ));
        }
        circular_store::ArrivalOrigin::Capability { .. } => {
            return Err("a member only receives edit answers".into());
        }
    };
    let inlet = recorded_inlet
        .clone()
        .ok_or("arrival has no recorded inlet")?;
    let body = body
        .payload()
        .ok_or("stopped-run journal carries an unresolved arrival body")?;
    Ok((
        runtime_origin,
        inlet,
        engine::recorded::RecordedPayload::from_journal(body)?,
    ))
}

fn standing_pipeline_projection(
    scopes: &circular_plan::ScopeRoleTable,
    stood: &BTreeSet<NamedActorId>,
    lifecycle: u64,
    plan_revision: u64,
) -> Result<(Value, Vec<Value>), String> {
    let anchor = Value::object([
        ("plan_revision", Value::UInt(plan_revision)),
        (
            "lifecycle",
            Value::Int(
                i64::try_from(lifecycle)
                    .map_err(|_| "lifecycle identity exceeds Int".to_owned())?,
            ),
        ),
    ])
    .map_err(|error| format!("pipelines anchor: {error:?}"))?;
    let mut items = Vec::new();
    for (scope, _) in scopes.iter() {
        if scope.depth() == 0 {
            continue;
        }
        let mut at = Some(scope.clone());
        let mut templated = false;
        while let Some(current) = at {
            if scopes.role_at(&current).is_some_and(ScopeRole::is_template) {
                templated = true;
                break;
            }
            at = current.parent();
        }
        if templated {
            continue;
        }
        let scope_value = circular_store::scope_value(scope)
            .map_err(|error| format!("pipelines scope identity: {error}"))?;
        let stood_actors = stood.iter().filter(|actor| actor.scope() == scope).count();
        items.push(
            Value::object([
                ("scope", scope_value),
                (
                    "stood_actors",
                    Value::UInt(u64::try_from(stood_actors).map_err(|_| {
                        "the standing actor count (stood_actors) in pipelines is too large for UInt".to_owned()
                    })?),
                ),
            ])
            .map_err(|error| format!("pipelines item: {error:?}"))?,
        );
    }
    Ok((anchor, items))
}

/// Canonical live display carrier. The axis comes from `DisplayKey`; the window comes from the
/// record's outer `at` coordinate.
fn display_frame_value(
    key: &circular_store::DisplayKey,
    at: &Stamp<ActorId>,
    actor: Value,
    body: Value,
) -> Option<Value> {
    let bucket = key.bucket()?;
    let bucket_millis = bucket.get().get();
    let bucket_ms = i64::try_from(bucket_millis).ok()?;
    let window = i64::try_from(at.physical_time().get() / bucket_millis).ok()?;
    let fields = vec![
        ("body", body),
        ("bucket_ms", Value::int(bucket_ms)),
        ("name", Value::string(key.name().as_str().to_owned())),
        ("actor", actor),
        ("window", Value::int(window)),
    ];
    Value::object(fields).ok()
}

fn presentation_value(plan: &AuthoredProjection) -> Value {
    use circular_protocol::declaration_payload::{
        PlanAnnotationKey, PresentationOwner, presentation_owner_value,
    };
    use circular_protocol::scope_identity::{
        AddressRef, plan_actor_key_value, scope_identity_value,
    };
    use circular_runtime::product_identity::{wire_named_actor, wire_scope};

    let coord = |value: circular_plan::LayoutCoord| Value::int(i64::from(value.get()));
    let actor = |id: &circular_plan::NamedActorId| Value::string(format!("{id:?}"));
    let anchor = |anchor: &circular_plan::Anchor| match anchor {
        circular_plan::Anchor::Flow => Value::array(vec![Value::int(1)]),
        circular_plan::Anchor::Relative { target, relation } => Value::array(vec![
            Value::int(2),
            actor(target),
            Value::int(relation.tag()),
        ]),
        circular_plan::Anchor::Align { target, axis } => {
            Value::array(vec![Value::int(3), actor(target), Value::int(axis.tag())])
        }
    };

    let mut rows: Vec<(PresentationOwner, circular_plan::Presentation)> =
        crate::authoring_assembly::projection::fold_projection(plan, |layer| {
            let mut rows: Vec<_> = layer
                .presentation()
                .iter()
                .map(|(id, presentation)| {
                    let owner = id.clone().map(
                        |id| wire_named_actor(&id),
                        |id| PlanAnnotationKey {
                            scope: wire_scope(layer.scope()),
                            local: id.name().as_str().to_owned(),
                        },
                    );
                    (owner, presentation.clone())
                })
                .collect();
            for mut child in layer.into_scopes().into_values() {
                rows.append(&mut child);
            }
            rows
        });
    rows.sort_by(|(left, _), (right, _)| left.cmp(right));

    let mut entries = Vec::new();
    for (owner, presentation) in &rows {
        entries.push(Value::array(vec![
            presentation_owner_value(
                owner,
                |key| {
                    Ok::<_, std::convert::Infallible>(
                        AddressRef::Absolute(key.clone()).to_value_with(plan_actor_key_value),
                    )
                },
                |key| {
                    Ok(AddressRef::Absolute(key).to_value_with(|key| {
                        Value::object([
                            ("scope", scope_identity_value(&key.scope)),
                            ("local", Value::string(key.local.clone())),
                        ])
                        .expect("annotation identity fields are unique")
                    }))
                },
            )
            .expect("presentation owner encoding is infallible"),
            presentation
                .label()
                .map_or(Value::Null, |label| Value::string(label.to_owned())),
            presentation.anchor().map_or(Value::Null, anchor),
            presentation.fixed().map_or(Value::Null, |point| {
                Value::array(vec![coord(point.x()), coord(point.y())])
            }),
            presentation.size().map_or(Value::Null, |size| {
                Value::array(vec![Value::UInt(size.width()), Value::UInt(size.height())])
            }),
            presentation
                .view()
                .map_or(Value::Null, |view| Value::string(view.kind.clone())),
            Value::bool(presentation.collapsed()),
            presentation.board().map_or(Value::Null, |board| {
                Value::array([
                    Value::UInt(u64::from(board.col())),
                    Value::UInt(u64::from(board.row())),
                    Value::UInt(u64::from(board.w())),
                    Value::UInt(u64::from(board.h())),
                ])
            }),
            presentation
                .group()
                .map_or(Value::Null, |name| Value::string(name.as_str().to_owned())),
        ]));
    }
    Value::array(entries)
}

pub(crate) fn manifest_of(
    run: StreamId,
    creation: circular_store::ProductCreation,
) -> RunManifest<ProductStore> {
    let payload = || EncodedPayload::new(PayloadVersionTag::FIRST, b"");
    RunManifest::new(
        run,
        ManifestGroups::new(
            TimeParams::new(
                TicksPerSecond::new(1_000).expect("resolution"),
                NonZeroTicks::new(1).expect("cadence"),
                payload(),
                TimeSourcePlan::Single(TimeSourceKind::Manual),
                OpaqueId::new(0),
            ),
            PlacementParams::from_validated(payload()),
            FailureParams::from_validated(payload()),
            EncodedPayload::new(
                PayloadVersionTag::FIRST,
                &circular_core::encode(
                    &circular_core::compatibility::current().to_value(),
                    circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
                )
                .expect("the fixed compatibility axes fit the value codec ceilings"),
            ),
            RevisionContext::try_new(creation, Vec::new()).expect("empty grant"),
            RunInputs::from_primary_data(payload()),
        ),
    )
}

struct ObservedPrefix {
    next: u64,
    early: BTreeSet<u64>,
}

impl ObservedPrefix {
    fn from(next: u64) -> Self {
        Self {
            next,
            early: BTreeSet::new(),
        }
    }

    fn observe(&mut self, ordinal: u64) -> bool {
        if ordinal < self.next {
            return false;
        }
        self.early.insert(ordinal);
        let before = self.next;
        while self.early.remove(&self.next) {
            self.next += 1;
        }
        self.next > before
    }

    const fn len(&self) -> u64 {
        self.next
    }
}

include!("boundary_ingress.rs");

