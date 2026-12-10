use super::*;
use circular_protocol::{Partition, declaration_payload::Rejected};
use circular_store::{BoundaryRecord, OpaqueWitness, ProductRecordCodec};

pub(crate) struct ProjectionRecord {
    pub(crate) witness: Vec<u8>,
    source: ProjectionSource,
}

const fn role_name(role: Role) -> &'static str {
    match role {
        Role::Request => "request",
        Role::Progress => "progress",
        Role::Result => "result",
        Role::Error => "error",
    }
}

enum ProjectionSource {
    Arrival {
        record: BoundaryRecord<ProductStore>,
        role: Role,
    },
    Value(Value),
}

impl ProjectionRecord {
    pub(super) fn new(record: &BoundaryRecord<ProductStore>, role: Role) -> Result<Self, String> {
        Ok(Self {
            witness: OpaqueWitness::for_record_ref(
                record.header().class(),
                record.header().key(),
                &ProductRecordCodec,
            )
            .map_err(|e| format!("projection record reference: {e:?}"))?
            .as_bytes()
            .to_vec(),
            source: ProjectionSource::Arrival {
                record: record.clone(),
                role,
            },
        })
    }

    pub(crate) fn recorded(witness: OpaqueWitness, value: Value) -> Self {
        Self::positioned(witness.as_bytes().to_vec(), value)
    }

    /// A records opening has an opaque cursor position, not a record-class witness.
    pub(crate) fn positioned(witness: Vec<u8>, value: Value) -> Self {
        Self {
            witness,
            source: ProjectionSource::Value(value),
        }
    }

    pub(crate) fn value(&self) -> Result<Value, circular_store::SqliteJournalError> {
        let (record, role) = match &self.source {
            ProjectionSource::Value(value) => return Ok(value.clone()),
            ProjectionSource::Arrival { record, role } => (record, role),
        };
        let mut fields = arrival_fields(record)?;
        let ClassKey::Boundary(BoundaryKey::Arrival { origin, .. }) = record.header().key() else {
            return Err(invalid_actor_event(
                "projection reference is not an arrival",
            ));
        };
        fields.extend([
            ("role".to_owned(), Value::string(role_name(*role))),
            ("kind".to_owned(), Value::Int(i64::from(origin.kind_tag()))),
            (
                "origin".to_owned(),
                match origin.as_ref() {
                    circular_store::ArrivalKey::ExternalInject { origin, .. } => {
                        Value::bytes(origin.body().to_vec())
                    }
                    _ => Value::Null,
                },
            ),
        ]);
        Value::object(fields).map_err(invalid_actor_event)
    }
}

pub(crate) trait ProjectionTail {
    fn fill(&mut self, records: &mut Vec<ProjectionRecord>, limit: usize)
    -> Result<bool, Rejected>;
}

impl ProjectionTail for crate::daemon::subscription::records::FrozenRecords {
    fn fill(
        &mut self,
        records: &mut Vec<ProjectionRecord>,
        limit: usize,
    ) -> Result<bool, Rejected> {
        self.fill(records, limit)
            .map_err(|error| error.reject(Partition::Query))
    }
}

pub(crate) struct ProjectionSnapshot {
    pub(crate) cut: Option<Value>,
    pub(crate) folded_from: Option<Value>,
    pub(crate) anchor: Value,
    pub(crate) records: Vec<ProjectionRecord>,
    pub(crate) records_tail: Option<Box<dyn ProjectionTail>>,
    /// Coordinates reached by `arrival.scan`, paired with the complete record prefix required.
    reached: Vec<(usize, Value)>,
}

impl ProjectionSnapshot {
    pub(crate) fn recorded(
        anchor: Value,
        records: Vec<ProjectionRecord>,
        reached: Vec<(usize, Value)>,
    ) -> Self {
        Self {
            anchor,
            records,
            records_tail: None,
            cut: None,
            folded_from: None,
            reached,
        }
    }

    #[cfg(test)]
    pub(crate) fn filled(mut self) -> Self {
        if let Some(mut tail) = self.records_tail.take() {
            assert!(
                tail.fill(&mut self.records, usize::MAX)
                    .expect("tail fills")
            );
        }
        self
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.records.len()
    }

    pub(crate) fn reached(&self, emitted: usize) -> Option<Value> {
        self.reached
            .iter()
            .rev()
            .find(|(required, _)| *required <= emitted)
            .map(|(_, value)| value.clone())
    }
}

#[cfg(test)]
pub(crate) fn test_snapshot(anchor: Value, values: Vec<Value>) -> ProjectionSnapshot {
    use circular_store::{ArrivalOrigin, RecordOrigin};
    let actor = NamedActorId::new(ScopeId::root(), circular_plan::Name::from_normalized("tap"));
    let records = values
        .into_iter()
        .enumerate()
        .map(|(index, value)| {
            let record = BoundaryRecord::arrival(
                actor.as_actor_id(),
                Stamp::from_event_producer(
                    Tick::new(1),
                    actor.clone(),
                    Sequence::new(index as u64 + 1).unwrap(),
                    RevisionEpochId::new(1),
                ),
                RecordOrigin::Stream,
                ArrivalOrigin::TimerFire {
                    timer: circular_runtime::EffectId::from_components(
                        actor.clone().into(),
                        vec![circular_plan::Generation::new(0)].into_boxed_slice(),
                        circular_runtime::EffectOccasion::Delivery(
                            None,
                            Stamp::from_event_producer(
                                Tick::new(1),
                                actor.clone(),
                                Sequence::FIRST,
                                RevisionEpochId::new(1),
                            ),
                        ),
                        index as u64,
                    )
                    .expect("root fixture has one generation and a distinct hook index"),
                },
                circular_store::ArrivalBody::Owned(crate::recorded::any_journal_body(
                    value.clone(),
                )),
                circular_core::ArrivalIndex::new(index as u64),
                Box::new([]),
                RecordedInstant::from_millis(10),
                Some(PortId::try_new("in").unwrap()),
            );
            ProjectionRecord::new(&record, Role::Request).unwrap()
        })
        .collect();
    ProjectionSnapshot {
        anchor,
        records,
        records_tail: None,
        cut: None,
        folded_from: None,
        reached: Vec::new(),
    }
}
