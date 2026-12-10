//! Disposable run-level recovery checkpoint outside the journal.
//!
//! The checkpoint binds to the namespace commit chain through its cut. A missing,
//! corrupt or foreign checkpoint falls back to full journal replay.

use crate::kernel::record::{Emitted, LifeStart};
use crate::kernel::system::{OutcomeKind, SystemBody, cell_owner};
use crate::product_arrival_journal::JournalCeilingPrefix;
use crate::runtime_approval::{ApprovalBoot, ApprovalRecord, own_effect_outcome};
use circular_core::{
    ArrivalIndex, Boundary, Ceilings, Hlc, LogicalCounter, RecordedInstant, RevisionEpochId,
    Sequence, Stamp, Tick, Value,
};
use circular_plan::{ActorId, EdgeId, LocalKey, NamedActorId, ScopeSeg, SystemActor};
use circular_store::{
    ArrivalOrigin, BoundaryFact, BoundaryKey, ClassKey, ObservationKey, OpaqueId,
    ProductJournalFold, ProductRowCodec, ProductShutdownBody, ProductStore, ProductTransaction,
    Record, RecordRowCodec as _, RestartReason, RunManifest, SqliteJournal, StoreTransaction,
    StoreTransactionOp, StreamId, TransactionObservation,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const RECOVERY_FORMAT_VERSION: u64 = 6;
const RECOVERY_CHECKPOINT_FILE: &str = "recovery.ckpt";

pub(crate) fn recovery_checkpoint_path(site: &Path) -> PathBuf {
    site.join("cache").join(RECOVERY_CHECKPOINT_FILE)
}

pub(crate) type CeilingSnapshot = (Option<String>, Option<(RecordedInstant, RevisionEpochId)>);
pub(crate) type LastTwoArrivals = (
    Option<(ArrivalIndex, Stamp<ActorId>)>,
    Option<(ArrivalIndex, Stamp<ActorId>)>,
);

/// Interleaved commit-ordered entry replayed into `ApprovalBoot` and `edit::Boot`.
#[derive(Clone)]
pub(crate) enum BootFoldEntry {
    Approval {
        ops: Vec<StoreTransactionOp<ProductTransaction>>,
        rows: Vec<Record<ProductStore>>,
    },
    EditRecord(Record<ProductStore>),
}

impl BootFoldEntry {
    fn replay(
        &self,
        edit: &mut crate::kernel::edit::Boot,
        approvals: &mut ApprovalBoot,
    ) -> Result<Option<StoreTransaction<ProductTransaction>>, String> {
        match self {
            Self::Approval { ops, rows } => {
                let rows: Vec<_> = rows
                    .iter()
                    .cloned()
                    .map(circular_store::EncodedRow::new)
                    .collect();
                let mut result = Ok(());
                let mut opened = |index, item| {
                    if result.is_ok() {
                        result = edit.retain_approval(index, item);
                    }
                };
                let transaction = if ops.is_empty() {
                    approvals.retain_records_only(&rows, &mut opened);
                    None
                } else {
                    let tx =
                        StoreTransaction::try_new(ops.clone()).map_err(|e| format!("{e:?}"))?;
                    approvals.retain(&tx, &rows, &mut opened);
                    Some(tx)
                };
                result.map(|()| transaction)
            }
            Self::EditRecord(record) => {
                edit.retain(record)?;
                Ok(None)
            }
        }
    }
}

/// Compact summary of actor input facts up to `cut_sequence`.
#[derive(Clone, Default)]
pub(crate) struct PreCutInputs {
    pub(crate) next_admission_seq: u64,
    pub(crate) pre_life_emitted: BTreeMap<ActorId, Emitted>,
    pub(crate) open_admissions:
        BTreeMap<(ActorId, EdgeId, Stamp<ActorId>), (u64, Record<ProductStore>)>,
    instances: crate::InstanceLifecycleReplay,
    lifecycle_error: Option<crate::instance_journal::InstanceTransitionRecordError>,
    stopped: BTreeSet<ActorId>,
    adopted: Option<RevisionEpochId>,
    indexed_lifecycle_end: u64,
    lifecycle_source: Option<(PathBuf, String)>,
    pub(crate) cell_facts: BTreeMap<ActorId, Vec<(u64, Record<ProductStore>)>>,
    pub(crate) last_two_arrivals: BTreeMap<ActorId, LastTwoArrivals>,
}

impl PreCutInputs {
    pub(crate) fn retain(
        &mut self,
        end_ordinal: u64,
        record: &Record<ProductStore>,
        system: &crate::kernel::system::Boot,
        edit: &crate::kernel::edit::Boot,
        prior_emissions: Option<(Option<Sequence>, Option<Hlc>)>,
    ) {
        let lives = system.lives();
        let change = match crate::kernel::edit::system_question(record) {
            Some(revision) => edit.flat_revision(revision).map_or(Ok(false), |flat| {
                self.instances
                    .declarations(revision, &flat.graph)
                    .map(|()| true)
            }),
            None => self.instances.read(record),
        };
        let mut check_retirements = match change {
            Ok(changed) => changed,
            Err(error) => {
                self.lifecycle_error.get_or_insert(error);
                false
            }
        };
        if matches!(record.header().at().producer(), ActorId::System(_))
            && matches!(record, Record::Boundary(row)
                if matches!(row.fact(), BoundaryFact::Arrival { origin, .. }
                    if matches!(origin.as_ref(), ArrivalOrigin::Capability { .. })))
        {
            if check_retirements {
                self.prune_retired(system, edit);
            }
            return;
        }
        if let Some((actor, _)) = LifeStart::of(record) {
            if let Some((last, own)) = prior_emissions {
                self.pre_life_emitted
                    .entry(actor.clone())
                    .or_default()
                    .retain_parts(last, own);
            }
            self.open_admissions
                .retain(|(adm_actor, _, _), _| adm_actor != actor);
            self.stopped.remove(actor);
            check_retirements = true;
            self.cell_facts
                .entry(actor.clone())
                .or_default()
                .retain(|(_, row)| lives.holds(actor, row.header().at()));
        }
        match record {
            Record::Boundary(boundary) => match boundary.fact() {
                BoundaryFact::EmissionBody { .. } => {
                    let at = record.header().at();
                    if !lives.holds(at.producer(), at) {
                        self.pre_life_emitted
                            .entry(at.producer().clone())
                            .or_default()
                            .retain_stamp(at);
                    }
                }
                BoundaryFact::Admission { origin, .. } => {
                    if let ClassKey::Boundary(BoundaryKey::Admission { actor, .. }) =
                        record.header().key()
                        && let ArrivalOrigin::EdgeDelivery { edge, sender } = origin.as_ref()
                    {
                        let next_seq = &mut self.next_admission_seq;
                        self.open_admissions
                            .entry((actor.clone(), edge.clone(), sender.clone()))
                            .or_insert_with(|| {
                                let ord = *next_seq;
                                *next_seq += 1;
                                (ord, record.clone())
                            });
                    }
                }
                BoundaryFact::Arrival {
                    origin,
                    arrival_index,
                    inlet,
                    body,
                    ..
                } => {
                    if let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) =
                        record.header().key()
                    {
                        if let Some(inlet) = inlet
                            && crate::kernel::actor::is_lifecycle(inlet)
                            && lives.holds(actor, record.header().at())
                            && let Some(value) = body.payload().and_then(|payload| {
                                crate::recorded::RecordedPayload::journal_value(payload).ok()
                            })
                            && matches!(
                                crate::kernel::turn::lifecycle(inlet, &value),
                                Ok(Some(crate::kernel::actor::Life::Stop(_)))
                            )
                            && self.cell_facts.contains_key(actor)
                        {
                            self.stopped.insert(actor.clone());
                            check_retirements = true;
                        }
                        if let ArrivalOrigin::EdgeDelivery { edge, sender } = origin.as_ref() {
                            self.open_admissions.remove(&(
                                actor.clone(),
                                edge.clone(),
                                sender.clone(),
                            ));
                        }
                        let entry = self.last_two_arrivals.entry(actor.clone()).or_default();
                        let current = (*arrival_index, record.header().at().clone());
                        if entry.0.as_ref().is_none_or(|(idx, _)| current.0 > *idx) {
                            entry.1 = entry.0.take();
                            entry.0 = Some(current);
                        } else if entry.0.as_ref().is_some_and(|(idx, _)| current.0 < *idx)
                            && entry.1.as_ref().is_none_or(|(idx, _)| current.0 > *idx)
                        {
                            entry.1 = Some(current);
                        }
                    }
                }
                _ => {}
            },
            Record::Observation(observation) => {
                if let ClassKey::Observation(ObservationKey::StreamItem(_, _, item)) =
                    observation.header().key()
                {
                    match item.kind() {
                        circular_core::BuiltinObservationName::InstanceTransition => {
                            self.indexed_lifecycle_end = end_ordinal;
                        }
                        circular_core::BuiltinObservationName::IncarnationTransition => {
                            let at = record.header().at();
                            if lives.holds(at.producer(), at)
                                && (lives.get(at.producer()).is_none()
                                    || self.cell_facts.contains_key(at.producer()))
                            {
                                self.cell_facts
                                    .entry(at.producer().clone())
                                    .or_default()
                                    .push((end_ordinal - 1, record.clone()));
                                check_retirements = true;
                            }
                        }
                        circular_core::BuiltinObservationName::DeadLetterEntry => {
                            if let Ok(Some(letter)) =
                                crate::dead_letter_writer::dead_letter_value(record)
                                && let Some(fields) = letter.as_object()
                                && let Some(origin_actor) = fields
                                    .get("origin")
                                    .and_then(|origin| origin.as_object())
                                    .and_then(|origin| origin.get("actor"))
                                    .and_then(|actor| {
                                        circular_runtime::product_identity::actor_from_value(actor)
                                            .ok()
                                    })
                                && let Some(edge) = fields.get("target").and_then(|target| {
                                    circular_runtime::product_identity::edge_from_value(target).ok()
                                })
                                && let Some(dropped) = fields.get("dropped").and_then(|dropped| {
                                    circular_store::record_stamp_from_value(dropped).ok()
                                })
                            {
                                self.open_admissions.remove(&(origin_actor, edge, dropped));
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if let Ok(Some(SystemBody::Outcome {
            kind,
            revision,
            result: Ok(()),
        })) = SystemBody::read(record)
        {
            if kind == OutcomeKind::RevisionAdoption {
                self.adopted = Some(revision);
            }
            check_retirements = true;
        }
        if check_retirements {
            self.prune_retired(system, edit);
        }
    }

    fn prune_retired(
        &mut self,
        system: &crate::kernel::system::Boot,
        edit: &crate::kernel::edit::Boot,
    ) {
        let Some(revision) = system.last_question() else {
            return;
        };
        let Some(flat) = edit.flat_revision(revision) else {
            return;
        };
        let adopted = self
            .adopted
            .and_then(|at| Some((at, edit.flat_revision(at)?)));
        self.cell_facts.retain(|actor, _| {
            let ActorId::Scoped {
                scope,
                local: LocalKey::Named(name),
            } = actor
            else {
                return true;
            };
            let start = system.lives().get(actor);
            if start.is_some_and(|life| life.revision() > revision) {
                return true;
            }
            let named = NamedActorId::new(scope.clone(), name.clone());
            let stopped = self.stopped.contains(actor);
            let Some((container, key)) = cell_owner(&named) else {
                return (!stopped && self.adopted != Some(revision))
                    || flat.graph.actors().contains_key(&named);
            };
            let set = container
                .scope()
                .append_segment(ScopeSeg::Child(container.name().clone()))
                .expect("a declared container scope");
            if !flat.graph.actors().contains_key(&container) || !self.instances.contains(&set, &key)
            {
                return false;
            }
            if stopped
                && let Some((at, adopted)) = adopted
                && start.is_none_or(|life| life.revision() <= at)
            {
                return adopted
                    .declarations
                    .prototype_of(&named)
                    .is_some_and(|prototype| {
                        adopted
                            .graph
                            .template(&container)
                            .is_some_and(|template| template.actors.contains_key(&prototype))
                    });
            }
            true
        });
        self.stopped
            .retain(|actor| self.cell_facts.contains_key(actor));
    }

    fn oldest_revision(&self, system: &crate::kernel::system::Boot) -> RevisionEpochId {
        let question = system.last_question().unwrap_or(RevisionEpochId::EMPTY);
        self.adopted
            .map_or(question, |adopted| adopted.min(question))
    }

    /// Attach the archived prefix for lazy reading by the active replicator assembly.
    pub(crate) fn load_cell_facts(
        &mut self,
        journal: &SqliteJournal,
        lives: &crate::kernel::record::LifeStarts,
        through_tail: &Self,
    ) -> Result<(), circular_store::SqliteJournalError> {
        self.cell_facts.retain(|actor, rows| {
            if !through_tail.cell_facts.contains_key(actor) {
                return false;
            }
            rows.retain(|(_, row)| lives.holds(actor, row.header().at()));
            !rows.is_empty()
        });
        if self.indexed_lifecycle_end != 0 {
            let namespace = journal
                .namespace()
                .ok_or("lifecycle records require a namespace".to_owned())?;
            self.lifecycle_source = Some((journal.path().to_owned(), namespace.to_owned()));
        }
        Ok(())
    }

    pub(crate) fn materialize_cell_facts(
        &mut self,
        lives: &crate::kernel::record::LifeStarts,
    ) -> Result<(), circular_store::SqliteJournalError> {
        let Some((path, namespace)) = self.lifecycle_source.take() else {
            return Ok(());
        };
        let journal = SqliteJournal::open_read_only_namespace(path, &namespace)?;
        let mut reader = circular_store::ProductJournalReader::default();
        journal.visit_lifecycle_records_before(
            circular_core::BuiltinObservationName::InstanceTransition,
            self.indexed_lifecycle_end,
            |ordinal, sequence, op| {
                let row = reader.read_record_at(&journal, sequence, op)?;
                let at = row.record().header().at();
                if lives.holds(at.producer(), at) {
                    self.cell_facts
                        .entry(at.producer().clone())
                        .or_default()
                        .push((ordinal, row.into_record()));
                }
                Ok(())
            },
        )?;
        for rows in self.cell_facts.values_mut() {
            rows.sort_unstable_by_key(|(ordinal, _)| *ordinal);
        }
        Ok(())
    }

    fn to_value(&self, lives: &crate::kernel::record::LifeStarts) -> Option<Value> {
        let opt_u64 = |v: Option<u64>| v.map_or(Value::Null, Value::UInt);
        let opt_hlc = |v: Option<Hlc>| match v {
            None => Value::Null,
            Some(h) => Value::array([Value::UInt(h.l().get()), Value::UInt(h.c().get())]),
        };
        let encode_row = |record: &Record<ProductStore>| -> Option<Value> {
            Some(Value::bytes(
                ProductRowCodec.encode(record)?.body().to_vec(),
            ))
        };
        let encode_pair = |pair: &Option<(ArrivalIndex, Stamp<ActorId>)>| -> Option<Value> {
            let Some((idx, stamp)) = pair else {
                return Some(Value::Null);
            };
            let mut bytes = Vec::new();
            circular_store::push_stamp(&mut bytes, stamp).ok()?;
            Some(Value::array([Value::UInt(idx.get()), Value::bytes(bytes)]))
        };
        let emitted = self
            .pre_life_emitted
            .iter()
            .map(|(actor, em)| {
                let (last, own) = em.parts();
                Some(Value::array([
                    circular_store::record_actor_value(actor).ok()?,
                    opt_u64(last.map(Sequence::get)),
                    opt_hlc(own),
                ]))
            })
            .collect::<Option<Vec<_>>>()?;
        let mut sorted_admissions: Vec<_> = self.open_admissions.values().collect();
        sorted_admissions.sort_by_key(|(ord, _)| *ord);
        let admissions = sorted_admissions
            .into_iter()
            .map(|(ord, record)| Some(Value::array([Value::UInt(*ord), encode_row(record)?])))
            .collect::<Option<Vec<_>>>()?;
        let cell_facts = self
            .cell_facts
            .iter()
            .map(|(actor, facts)| {
                let rows = facts
                    .iter()
                    .filter(|(_, row)| lives.holds(actor, row.header().at()))
                    .map(|(ordinal, row)| {
                        Some(Value::array([Value::UInt(*ordinal), encode_row(row)?]))
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(Value::array([
                    circular_store::record_actor_value(actor).ok()?,
                    Value::Bool(self.stopped.contains(actor)),
                    Value::Array(rows),
                ]))
            })
            .collect::<Option<Vec<_>>>()?;
        let last_two = self
            .last_two_arrivals
            .iter()
            .map(|(actor, (first, second))| {
                Some(Value::array([
                    circular_store::record_actor_value(actor).ok()?,
                    encode_pair(first)?,
                    encode_pair(second)?,
                ]))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Value::array([
            Value::Array(emitted),
            Value::Array(admissions),
            Value::UInt(self.indexed_lifecycle_end),
            Value::Array(cell_facts),
            opt_u64(self.adopted.map(RevisionEpochId::get)),
            Value::Array(last_two),
            self.instances.checkpoint_value()?,
        ]))
    }

    fn from_value(value: &Value) -> Option<Self> {
        let [
            Value::Array(emitted),
            Value::Array(admissions),
            Value::UInt(indexed_lifecycle_end),
            Value::Array(cell_facts),
            adopted,
            Value::Array(last_two),
            instances,
        ] = value.as_array()?
        else {
            return None;
        };
        let decode_row = |v: &Value| -> Option<Record<ProductStore>> {
            let Value::Bytes(bytes) = v else {
                return None;
            };
            ProductRowCodec.decode(&circular_core::EncodedPayload::new(
                circular_core::PayloadVersionTag::FIRST,
                bytes,
            ))
        };
        let decode_pair = |v: &Value| -> Option<Option<(ArrivalIndex, Stamp<ActorId>)>> {
            match v {
                Value::Null => Some(None),
                Value::Array(items) => {
                    let [Value::UInt(idx), Value::Bytes(bytes)] = items.as_slice() else {
                        return None;
                    };
                    let mut cursor = 0;
                    let stamp = circular_store::take_stamp(bytes, &mut cursor)?;
                    if cursor != bytes.len() {
                        return None;
                    }
                    Some(Some((ArrivalIndex::new(*idx), stamp)))
                }
                _ => None,
            }
        };
        let mut pre_life_emitted = BTreeMap::new();
        for row in emitted {
            let [actor, last, own] = row.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            let last = match last {
                Value::Null => None,
                Value::UInt(s) => Some(Sequence::new(*s).ok()?),
                _ => return None,
            };
            let own = match own {
                Value::Null => None,
                Value::Array(items) => {
                    let [Value::UInt(l), Value::UInt(c)] = items.as_slice() else {
                        return None;
                    };
                    Some(Hlc::new(Tick::new(*l), LogicalCounter::new(*c)))
                }
                _ => return None,
            };
            pre_life_emitted.insert(actor, Emitted::from_parts(last, own));
        }
        let mut open_admissions = BTreeMap::new();
        let mut max_admission_ord: Option<u64> = None;
        for row in admissions {
            let [Value::UInt(ord), record_val] = row.as_array()? else {
                return None;
            };
            let record = decode_row(record_val)?;
            let (
                Record::Boundary(boundary),
                ClassKey::Boundary(BoundaryKey::Admission { actor, .. }),
            ) = (&record, record.header().key())
            else {
                return None;
            };
            let BoundaryFact::Admission { origin, .. } = boundary.fact() else {
                return None;
            };
            let ArrivalOrigin::EdgeDelivery { edge, sender } = origin.as_ref() else {
                return None;
            };
            max_admission_ord = Some(max_admission_ord.map_or(*ord, |m| m.max(*ord)));
            open_admissions.insert(
                (actor.clone(), edge.clone(), sender.clone()),
                (*ord, record),
            );
        }
        let mut recent = BTreeMap::<ActorId, Vec<_>>::new();
        let mut stopped = BTreeSet::new();
        let adopted = match adopted {
            Value::Null => None,
            Value::UInt(revision) => Some(RevisionEpochId::new(*revision)),
            _ => return None,
        };
        for value in cell_facts {
            let [actor, Value::Bool(is_stopped), Value::Array(rows)] = value.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            let mut facts = Vec::with_capacity(rows.len());
            for row in rows {
                let [Value::UInt(ordinal), row] = row.as_array()? else {
                    return None;
                };
                let record = decode_row(row)?;
                if record.header().at().producer() != &actor {
                    return None;
                }
                facts.push((*ordinal, record));
            }
            if *is_stopped {
                stopped.insert(actor.clone());
            }
            recent.insert(actor, facts);
        }
        let mut last_two_arrivals = BTreeMap::new();
        for row in last_two {
            let [actor, first, second] = row.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            last_two_arrivals.insert(actor, (decode_pair(first)?, decode_pair(second)?));
        }
        Some(Self {
            next_admission_seq: max_admission_ord.map_or(0, |m| m.saturating_add(1)),
            pre_life_emitted,
            open_admissions,
            cell_facts: recent,
            instances: crate::InstanceLifecycleReplay::from_checkpoint_value(instances)?,
            lifecycle_error: None,
            stopped,
            adopted,
            indexed_lifecycle_end: *indexed_lifecycle_end,
            lifecycle_source: None,
            last_two_arrivals,
        })
    }
}

pub(crate) fn is_edit_fold_record(record: &Record<ProductStore>) -> bool {
    matches!(record, Record::Structure(_))
        || crate::kernel::record::owner(record) == &ActorId::System(SystemActor::Edit)
}

pub(crate) fn is_approval_op(op: &StoreTransactionOp<ProductTransaction>) -> bool {
    matches!(
        op,
        StoreTransactionOp::OpenApproval { .. }
            | StoreTransactionOp::ApproveApproval { .. }
            | StoreTransactionOp::SettleApproval { .. }
    )
}

pub(crate) fn is_approval_record(record: &Record<ProductStore>) -> bool {
    ApprovalRecord::read(record, own_effect_outcome(record)).is_some()
}

pub(crate) struct RecoveryCheckpoint {
    namespace: String,
    first_checksum: [u8; 32],
    pub(crate) stream: StreamId,
    pub(crate) cut_sequence: u64,
    cut_chain_sha256: [u8; 32],
    pub(crate) total_ordinals_at_cut: u64,
    pub(crate) next_record_key: u64,
    pub(crate) latest_tick: Option<u64>,
    pub(crate) manifest: Option<RunManifest<ProductStore>>,
    pub(crate) shutdown: Option<(u64, Option<ProductShutdownBody>)>,
    pub(crate) ceiling: Option<CeilingSnapshot>,
    pub(crate) column_heads: Vec<(ActorId, Stamp<ActorId>)>,
    pub(crate) boot_entries: Vec<BootFoldEntry>,
    pub(crate) system_boot: crate::kernel::system::Boot,
    pub(crate) pre_cut_inputs: PreCutInputs,
}

impl RecoveryCheckpoint {
    fn body(&self) -> Option<Value> {
        let opt_u64 = |v: Option<u64>| v.map_or(Value::Null, Value::UInt);
        let manifest = match &self.manifest {
            None => Value::Null,
            Some(m) => Value::bytes(circular_store::manifest_bytes(m).ok()?),
        };
        let shutdown = match &self.shutdown {
            None => Value::Null,
            Some((seq, body)) => Value::array([
                Value::UInt(*seq),
                match body {
                    None => Value::Null,
                    Some(b) => Value::string(b.reason.as_str()),
                },
            ]),
        };
        let ceiling = match &self.ceiling {
            None => Value::Null,
            Some((code, instant)) => Value::array([
                code.as_ref()
                    .map_or(Value::Null, |s| Value::string(s.clone())),
                match instant {
                    None => Value::Null,
                    Some((inst, rev)) => {
                        Value::array([Value::UInt(inst.millis()), Value::UInt(rev.get())])
                    }
                },
            ]),
        };
        let column_heads = self
            .column_heads
            .iter()
            .map(|(actor, stamp)| {
                let mut stamp_bytes = Vec::new();
                circular_store::push_stamp(&mut stamp_bytes, stamp).ok()?;
                Some(Value::array([
                    circular_store::record_actor_value(actor).ok()?,
                    Value::bytes(stamp_bytes),
                ]))
            })
            .collect::<Option<Vec<_>>>()?;
        let encode_row = |record: &Record<ProductStore>| -> Option<Value> {
            Some(Value::bytes(
                ProductRowCodec.encode(record)?.body().to_vec(),
            ))
        };
        let boot_entries = self
            .boot_entries
            .iter()
            .map(|entry| match entry {
                BootFoldEntry::Approval { ops, rows } => {
                    let ops_val = ops
                        .iter()
                        .map(encode_approval_op)
                        .collect::<Option<Vec<_>>>()?;
                    let rows_val = rows.iter().map(encode_row).collect::<Option<Vec<_>>>()?;
                    Some(Value::array([
                        Value::UInt(1),
                        Value::Array(ops_val),
                        Value::Array(rows_val),
                    ]))
                }
                BootFoldEntry::EditRecord(record) => {
                    Some(Value::array([Value::UInt(2), encode_row(record)?]))
                }
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Value::array([
            Value::UInt(RECOVERY_FORMAT_VERSION),
            Value::string(self.namespace.clone()),
            Value::bytes(self.first_checksum.to_vec()),
            Value::UInt(self.stream.get()),
            Value::UInt(self.cut_sequence),
            Value::bytes(self.cut_chain_sha256.to_vec()),
            Value::UInt(self.total_ordinals_at_cut),
            Value::UInt(self.next_record_key),
            opt_u64(self.latest_tick),
            manifest,
            shutdown,
            ceiling,
            Value::Array(column_heads),
            Value::Array(boot_entries),
            self.system_boot.to_value().ok()?,
            self.pre_cut_inputs.to_value(self.system_boot.lives())?,
        ]))
    }

    fn decode(file: &[u8]) -> Option<Self> {
        let (digest, body) = file.split_at_checked(32)?;
        if Sha256::digest(body).as_slice() != digest {
            return None;
        }
        let Value::Array(fields) =
            circular_core::decode(body, Ceilings::for_boundary(Boundary::Journal)).ok()?
        else {
            return None;
        };
        let [
            Value::UInt(version),
            Value::String(namespace),
            Value::Bytes(first_sha),
            Value::UInt(stream),
            Value::UInt(cut_sequence),
            Value::Bytes(cut_chain),
            Value::UInt(total_ordinals_at_cut),
            Value::UInt(next_record_key),
            latest_tick,
            manifest,
            shutdown,
            ceiling,
            Value::Array(column_heads),
            Value::Array(boot_entries),
            system_boot,
            pre_cut_inputs,
        ] = fields.as_slice()
        else {
            return None;
        };
        if *version != RECOVERY_FORMAT_VERSION {
            return None;
        }
        let cut_chain_sha256: [u8; 32] = cut_chain.as_slice().try_into().ok()?;
        let latest_tick = match latest_tick {
            Value::Null => None,
            Value::UInt(t) => Some(*t),
            _ => return None,
        };
        let manifest = match manifest {
            Value::Null => None,
            Value::Bytes(bytes) => Some(circular_store::manifest_from_bytes(bytes)?),
            _ => return None,
        };
        let shutdown = match shutdown {
            Value::Null => None,
            Value::Array(items) => {
                let [Value::UInt(seq), reason] = items.as_slice() else {
                    return None;
                };
                let body = match reason {
                    Value::Null => None,
                    Value::String(s) => Some(ProductShutdownBody {
                        reason: RestartReason::from_str(s)?,
                    }),
                    _ => return None,
                };
                Some((*seq, body))
            }
            _ => return None,
        };
        let ceiling = match ceiling {
            Value::Null => None,
            Value::Array(items) => {
                let [code, instant] = items.as_slice() else {
                    return None;
                };
                let code = match code {
                    Value::Null => None,
                    Value::String(s) => Some(s.clone()),
                    _ => return None,
                };
                let instant = match instant {
                    Value::Null => None,
                    Value::Array(pair) => {
                        let [Value::UInt(ms), Value::UInt(rev)] = pair.as_slice() else {
                            return None;
                        };
                        Some((
                            RecordedInstant::from_millis(*ms),
                            RevisionEpochId::new(*rev),
                        ))
                    }
                    _ => return None,
                };
                Some((code, instant))
            }
            _ => return None,
        };
        let mut heads = Vec::with_capacity(column_heads.len());
        for row in column_heads {
            let [actor, Value::Bytes(stamp_bytes)] = row.as_array()? else {
                return None;
            };
            let actor = circular_store::record_actor_from_value(actor).ok()?;
            let mut cursor = 0;
            let stamp = circular_store::take_stamp(stamp_bytes, &mut cursor)?;
            if cursor != stamp_bytes.len() {
                return None;
            }
            heads.push((actor, stamp));
        }
        let decode_row = |v: &Value| -> Option<Record<ProductStore>> {
            let Value::Bytes(bytes) = v else {
                return None;
            };
            ProductRowCodec.decode(&circular_core::EncodedPayload::new(
                circular_core::PayloadVersionTag::FIRST,
                bytes,
            ))
        };
        let boot_entries = boot_entries
            .iter()
            .map(|entry| match entry.as_array()? {
                [Value::UInt(1), Value::Array(ops), Value::Array(rows)] => {
                    let decoded_ops = ops
                        .iter()
                        .map(decode_approval_op)
                        .collect::<Option<Vec<_>>>()?;
                    let decoded_rows = rows.iter().map(decode_row).collect::<Option<Vec<_>>>()?;
                    Some(BootFoldEntry::Approval {
                        ops: decoded_ops,
                        rows: decoded_rows,
                    })
                }
                [Value::UInt(2), row] => Some(BootFoldEntry::EditRecord(decode_row(row)?)),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            namespace: namespace.clone(),
            first_checksum: first_sha.as_slice().try_into().ok()?,
            stream: StreamId::new(*stream),
            cut_sequence: *cut_sequence,
            cut_chain_sha256,
            total_ordinals_at_cut: *total_ordinals_at_cut,
            next_record_key: *next_record_key,
            latest_tick,
            manifest,
            shutdown,
            ceiling,
            column_heads: heads,
            boot_entries,
            system_boot: crate::kernel::system::Boot::from_value(system_boot)?,
            pre_cut_inputs: PreCutInputs::from_value(pre_cut_inputs)?,
        })
    }

    pub(crate) fn load_verified(journal_path: &Path, namespace: &str) -> Option<Self> {
        let site = journal_path.parent()?;
        let ckpt_path = recovery_checkpoint_path(site);
        let bytes = std::fs::read(ckpt_path).ok()?;
        let ckpt = Self::decode(&bytes)?;
        if ckpt.pre_cut_inputs.indexed_lifecycle_end > ckpt.total_ordinals_at_cut
            || ckpt.cut_sequence == 0
            || ckpt.namespace != namespace
            || ckpt
                .manifest
                .as_ref()
                .is_some_and(|m| m.stream() != &ckpt.stream)
        {
            return None;
        }
        let journal = SqliteJournal::open_read_only_namespace(journal_path, namespace).ok()?;
        let valid = journal
            .read_transaction(|journal| {
                Ok::<_, circular_store::SqliteJournalError>(
                    journal.first_namespace_checksum()? == Some(ckpt.first_checksum)
                        && journal
                            .matches_checkpoint_chain(ckpt.cut_sequence, ckpt.cut_chain_sha256)?
                        && journal.matches_checkpoint_counts(
                            ckpt.cut_sequence,
                            ckpt.total_ordinals_at_cut,
                            ckpt.next_record_key,
                        )?,
                )
            })
            .ok()?
            .ok()?;
        if !valid {
            return None;
        }
        Some(ckpt)
    }

    #[allow(clippy::type_complexity)]
    pub(crate) fn into_boot_parts(
        self,
        journal_path: &Path,
        namespace: &str,
        page_policy: circular_store::PagePolicy,
        ceiling_actor: Option<&NamedActorId>,
    ) -> Option<(
        crate::kernel::edit::Boot,
        ProductJournalFold,
        Option<u64>,
        crate::kernel::system::Boot,
        Option<JournalCeilingPrefix>,
        ApprovalBoot,
        usize,
        PreCutInputs,
        Vec<BootFoldEntry>,
        Option<RunManifest<ProductStore>>,
    )> {
        let origin = usize::try_from(self.total_ordinals_at_cut).ok()?;
        let mut edit = crate::kernel::edit::Boot::default();
        let mut approvals = ApprovalBoot::default();
        let mut approval_transactions = Vec::new();
        for entry in &self.boot_entries {
            if let Some(tx) = entry.replay(&mut edit, &mut approvals).ok()? {
                approval_transactions.push(tx);
            }
        }
        let ceiling = match ceiling_actor {
            None => None,
            Some(actor) => {
                let (code, instant) = self.ceiling.unwrap_or((None, None));
                Some(JournalCeilingPrefix::restore(actor, code, instant).ok()?)
            }
        };
        let journal_fold = ProductJournalFold::from_checkpoint(
            journal_path,
            namespace,
            page_policy,
            self.cut_sequence,
            origin,
            self.next_record_key,
            self.column_heads.into_iter().collect(),
            approval_transactions,
            self.shutdown,
        )
        .ok()?;
        Some((
            edit,
            journal_fold,
            self.latest_tick,
            self.system_boot,
            ceiling,
            approvals,
            origin,
            self.pre_cut_inputs,
            self.boot_entries,
            self.manifest,
        ))
    }
}

fn encode_approval_op(op: &StoreTransactionOp<ProductTransaction>) -> Option<Value> {
    match op {
        StoreTransactionOp::OpenApproval { key, approval } => Some(Value::array([
            Value::UInt(1),
            Value::bytes(key.encode().ok()?),
            Value::UInt(u64::from(approval.version_tag().get())),
            Value::bytes(approval.body().to_vec()),
        ])),
        StoreTransactionOp::ApproveApproval { key, ticket } => Some(Value::array([
            Value::UInt(2),
            Value::bytes(key.encode().ok()?),
            Value::bytes(ticket.encode().ok()?),
        ])),
        StoreTransactionOp::SettleApproval { key, observation } => Some(Value::array([
            Value::UInt(3),
            Value::bytes(key.encode().ok()?),
            Value::UInt(observation.key().get()),
            Value::UInt(u64::from(observation.value().version_tag().get())),
            Value::bytes(observation.value().body().to_vec()),
        ])),
        _ => None,
    }
}

fn decode_approval_op(value: &Value) -> Option<StoreTransactionOp<ProductTransaction>> {
    let fields = value.as_array()?;
    match fields {
        [
            Value::UInt(1),
            Value::Bytes(key),
            Value::UInt(ver),
            Value::Bytes(body),
        ] => Some(StoreTransactionOp::OpenApproval {
            key: circular_runtime::EffectId::decode(key).ok()?,
            approval: circular_core::EncodedPayload::new(
                circular_core::PayloadVersionTag::new(u16::try_from(*ver).ok()?).ok()?,
                body,
            ),
        }),
        [Value::UInt(2), Value::Bytes(key), Value::Bytes(ticket)] => {
            Some(StoreTransactionOp::ApproveApproval {
                key: circular_runtime::EffectId::decode(key).ok()?,
                ticket: circular_runtime::EffectId::decode(ticket).ok()?,
            })
        }
        [
            Value::UInt(3),
            Value::Bytes(key),
            Value::UInt(obs_key),
            Value::UInt(ver),
            Value::Bytes(body),
        ] => Some(StoreTransactionOp::SettleApproval {
            key: circular_runtime::EffectId::decode(key).ok()?,
            observation: TransactionObservation::new(
                OpaqueId::new(*obs_key),
                circular_core::EncodedPayload::new(
                    circular_core::PayloadVersionTag::new(u16::try_from(*ver).ok()?).ok()?,
                    body,
                ),
            ),
        }),
        _ => None,
    }
}

/// Incremental tracker owned by the group-commit writer to emit `recovery.ckpt`.
pub(crate) struct RecoveryTracker {
    pub(crate) stream: StreamId,
    pub(crate) cut_sequence: u64,
    pub(crate) total_ordinals: u64,
    pub(crate) next_record_key: u64,
    pub(crate) latest_tick: Option<u64>,
    pub(crate) manifest: Option<RunManifest<ProductStore>>,
    pub(crate) shutdown: Option<(u64, Option<ProductShutdownBody>)>,
    pub(crate) boot_entries: Vec<BootFoldEntry>,
    pub(crate) system_boot: crate::kernel::system::Boot,
    pub(crate) pre_cut_inputs: PreCutInputs,
    edit_boot: crate::kernel::edit::Boot,
    poisoned: bool,
    reported_failures: std::collections::BTreeSet<(&'static str, String)>,
}

impl RecoveryTracker {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        stream: StreamId,
        cut_sequence: u64,
        total_ordinals: u64,
        next_record_key: u64,
        latest_tick: Option<u64>,
        manifest: Option<RunManifest<ProductStore>>,
        shutdown: Option<(u64, Option<ProductShutdownBody>)>,
        boot_entries: Vec<BootFoldEntry>,
        system_boot: crate::kernel::system::Boot,
        pre_cut_inputs: PreCutInputs,
        folded_edit: &crate::kernel::edit::Boot,
        poisoned: bool,
    ) -> Self {
        let edit_boot =
            folded_edit.checkpoint_declarations(pre_cut_inputs.oldest_revision(&system_boot));
        Self {
            stream,
            cut_sequence,
            total_ordinals,
            next_record_key,
            latest_tick,
            manifest,
            shutdown,
            boot_entries,
            system_boot,
            pre_cut_inputs,
            poisoned,
            edit_boot,
            reported_failures: Default::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn empty(stream: StreamId) -> Self {
        Self::new(
            stream,
            0,
            0,
            0,
            None,
            None,
            None,
            Vec::new(),
            Default::default(),
            Default::default(),
            &Default::default(),
            false,
        )
    }

    pub(crate) fn on_committed_approval(
        &mut self,
        commit: u64,
        op: &StoreTransactionOp<ProductTransaction>,
        next_record_key: u64,
    ) {
        if self.poisoned {
            return;
        }
        self.cut_sequence = self.cut_sequence.max(commit);
        self.next_record_key = self.next_record_key.max(next_record_key);
        self.shutdown = Some((commit, None));
        if is_approval_op(op) {
            self.boot_entries.push(BootFoldEntry::Approval {
                ops: vec![op.clone()],
                rows: Vec::new(),
            });
        }
    }

    pub(crate) fn on_committed_records<'a>(
        &mut self,
        commit: u64,
        operation_count: usize,
        last_submitted_record: Option<&Record<ProductStore>>,
        records: impl IntoIterator<Item = &'a Record<ProductStore>, IntoIter: Clone>,
        next_record_key: u64,
    ) {
        if self.poisoned {
            return;
        }
        self.cut_sequence = self.cut_sequence.max(commit);
        self.next_record_key = self.next_record_key.max(next_record_key);
        match circular_store::last_shutdown(operation_count, last_submitted_record) {
            Ok(body) => self.shutdown = Some((commit, body)),
            Err(_) => {
                self.poisoned = true;
                return;
            }
        }
        let records = records.into_iter();
        let approval_rows: Vec<_> = records
            .clone()
            .filter(|record| is_approval_record(record))
            .cloned()
            .collect();
        if !approval_rows.is_empty() {
            self.boot_entries.push(BootFoldEntry::Approval {
                ops: Vec::new(),
                rows: approval_rows,
            });
        }
        for record in records {
            self.total_ordinals += 1;
            self.latest_tick = self
                .latest_tick
                .max(Some(record.header().at().physical_time().get()));
            if let Record::Structure(structure) = record {
                let circular_store::StructureFact::RunManifest(manifest) = structure.fact();
                if self.manifest.is_none() {
                    self.manifest = Some(manifest.clone());
                }
            }
            if is_edit_fold_record(record) {
                if self.edit_boot.retain_declarations(record).is_err() {
                    self.poisoned = true;
                    return;
                }
                self.boot_entries
                    .push(BootFoldEntry::EditRecord(record.clone()));
            }
            let prior_emissions = LifeStart::of(record)
                .and_then(|(actor, _)| self.system_boot.issuer_emissions(actor));
            let before = self.pre_cut_inputs.oldest_revision(&self.system_boot);
            if self.system_boot.retain(record).is_err() {
                self.poisoned = true;
                return;
            }
            self.pre_cut_inputs.retain(
                self.total_ordinals,
                record,
                &self.system_boot,
                &self.edit_boot,
                prior_emissions,
            );
            let oldest = self.pre_cut_inputs.oldest_revision(&self.system_boot);
            if oldest > before {
                self.edit_boot.discard_revisions_before(oldest);
            }
        }
    }

    pub(crate) fn write_checkpoint(
        &mut self,
        journal_path: &Path,
        journal: &SqliteJournal,
        column_heads: Vec<(ActorId, Stamp<ActorId>)>,
        ceiling: Option<CeilingSnapshot>,
        diagnostics: Option<&crate::diagnostics::Diagnostics>,
    ) {
        if let Err((code, detail)) =
            self.try_write_checkpoint(journal_path, journal, column_heads, ceiling)
            && self.reported_failures.insert((code, detail.clone()))
        {
            let message =
                format!("circular: recovery_checkpoint_write_failed reason={code} detail={detail}");
            if let Some(output) = diagnostics {
                output.send(message);
            } else {
                eprintln!("{message}");
            }
        }
    }

    fn try_write_checkpoint(
        &self,
        journal_path: &Path,
        journal: &SqliteJournal,
        column_heads: Vec<(ActorId, Stamp<ActorId>)>,
        ceiling: Option<CeilingSnapshot>,
    ) -> Result<(), (&'static str, String)> {
        if self.poisoned {
            return Err(("fold_failed", "invalid committed recovery input".into()));
        }
        if let Some(error) = self.pre_cut_inputs.lifecycle_error {
            return Err(("instance_lifecycle", error.to_string()));
        }
        if self.cut_sequence == 0 {
            return Ok(());
        }
        let site = journal_path
            .parent()
            .ok_or(("path", "missing site directory".into()))?;
        let namespace = journal
            .namespace()
            .ok_or(("namespace", "missing namespace".into()))?;
        let first_checksum = journal
            .first_namespace_checksum()
            .map_err(|e| ("first_checksum", format!("{:?}", e.kind())))?
            .ok_or(("first_checksum", "missing first namespace commit".into()))?;
        let cut_chain_sha256 = journal
            .verified_chain_checksum_at(self.cut_sequence)
            .map_err(|e| ("cut_checksum", format!("{:?}", e.kind())))?
            .ok_or(("cut_checksum", "missing namespace cut".into()))?;
        let ckpt = RecoveryCheckpoint {
            first_checksum,
            namespace: namespace.to_owned(),
            stream: self.stream,
            cut_sequence: self.cut_sequence,
            cut_chain_sha256,
            total_ordinals_at_cut: self.total_ordinals,
            next_record_key: self.next_record_key,
            latest_tick: self.latest_tick,
            manifest: self.manifest.clone(),
            shutdown: self.shutdown.clone(),
            ceiling,
            column_heads,
            boot_entries: self.boot_entries.clone(),
            system_boot: self.system_boot.clone(),
            pre_cut_inputs: self.pre_cut_inputs.clone(),
        };
        let body = ckpt
            .body()
            .ok_or(("encode_fields", "checkpoint field encoding failed".into()))?;
        let encoded = circular_core::encode(&body, Ceilings::for_boundary(Boundary::Journal))
            .map_err(|error| ("encode_body", format!("{error:?}")))?;
        let mut bytes = Sha256::digest(&encoded).to_vec();
        bytes.extend(encoded);
        let nonce = getrandom::u64().map_err(|e| ("temporary_name", e.to_string()))?;
        let path = recovery_checkpoint_path(site);
        let temporary = path.with_extension(format!("{nonce:016x}.tmp"));
        std::fs::create_dir_all(path.parent().expect("cache parent"))
            .map_err(|e| ("create_directory", format!("{:?}", e.kind())))?;
        let result = std::fs::write(&temporary, &bytes)
            .map_err(|e| ("write_file", format!("{:?}", e.kind())))
            .and_then(|()| {
                std::fs::rename(&temporary, &path)
                    .map_err(|e| ("replace_file", format!("{:?}", e.kind())))
            });
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result
    }
}
