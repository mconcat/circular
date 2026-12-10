use super::*;
use crate::daemon::ledger::projection::{ProjectionRecord, ProjectionSnapshot};
use circular_core::BuiltinObservationName;
use circular_store::Class;

type Environment = circular_protocol::declaration_payload::AuthoringEnvironment;

pub(crate) struct FrozenRecords {
    reader: Records,
    sources: Sources,
    cut: u64,
    rows: usize,
    end_rows: usize,
    records: VecDeque<BufferedRow>,
    final_environment: Option<Environment>,
    after: Option<Vec<u8>>,
    #[cfg(test)]
    pub(super) records_rebuilt: usize,
}

fn kind(
    envelope: &circular_store::RecordEnvelope<'_>,
) -> Result<Option<BuiltinObservationName>, String> {
    if envelope.class != Class::Observation {
        return Ok(None);
    }
    let tag = *envelope
        .class_key_body
        .first()
        .ok_or("records observation kind is absent")?;
    let kind = BuiltinObservationName::from_tag(tag)
        .ok_or_else(|| "records observation kind is unknown".to_owned())?;
    if envelope.class_key_tag != circular_store::STREAM_ITEM_KEY_TAG {
        return Ok(None);
    }
    Ok(Some(kind))
}

pub(super) fn is_cell_lifecycle(bytes: &[u8]) -> Result<bool, String> {
    let envelope =
        circular_store::decode_envelope(bytes).map_err(|e| format!("records envelope: {e:?}"))?;
    cell_lifecycle(&envelope)
}

fn cell_lifecycle(envelope: &circular_store::RecordEnvelope<'_>) -> Result<bool, String> {
    Ok(envelope.class == Class::Structure
        || (envelope.class == Class::Boundary && envelope.arrival_index.is_some())
        || matches!(
            kind(envelope)?,
            Some(
                BuiltinObservationName::InstanceTransition
                    | BuiltinObservationName::IncarnationTransition
            )
        ))
}

/// A filter over the existing record envelope, before typed record rebuild.
/// Candidate payload validation still belongs to the existing selected reader.
/// Scope comes from the recorded owner or observation body; no current declaration is read.
pub(super) fn selected_envelope(
    bytes: &[u8],
    scope: &circular_plan::ScopeId,
) -> Result<bool, String> {
    let envelope =
        circular_store::decode_envelope(bytes).map_err(|e| format!("records envelope: {e:?}"))?;
    if envelope.class == Class::Boundary
        && envelope.class_key_tag == circular_store::ARRIVAL_KEY_TAG
        && envelope.arrival_origin_tag == Some(circular_store::EFFECT_OUTCOME_ORIGIN_TAG)
    {
        let actor = crate::daemon::ledger::effect_outcome_owner(envelope.class_key_body)?;
        return Ok(super::selected_owner(&actor, scope));
    }
    if envelope.class == Class::Boundary
        && envelope.class_key_tag == circular_store::ARRIVAL_KEY_TAG
        && envelope.arrival_origin_tag == Some(circular_store::CAPABILITY_ORIGIN_TAG)
    {
        return Ok(true);
    }
    let Some(kind) = kind(&envelope)? else {
        return Ok(false);
    };
    let Some(fact_tag) = envelope.observation_fact_tag else {
        return Ok(false);
    };
    if !super::published_fact(kind, fact_tag) {
        return Ok(false);
    }
    if kind == BuiltinObservationName::DeadLetterEntry && scope == &circular_plan::ScopeId::root() {
        return Ok(true);
    }
    let health = kind == BuiltinObservationName::DiagnosticOccurrence;
    let payload = circular_core::EncodedPayload::from_bytes(envelope.payload)
        .map_err(|e| format!("observation payload: {e:?}"))?;
    let body = circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
        .map_err(|e| format!("observation body: {e:?}"))?;
    if health
        && !matches!(body.as_object().and_then(|o| o.get("kind")), Some(Value::String(k)) if k == engine::ACTOR_HEALTH_TRANSITION_KIND)
    {
        return Ok(false);
    }
    if scope == &circular_plan::ScopeId::root() {
        return Ok(true);
    }
    let found = if kind == BuiltinObservationName::InstanceTransition {
        body.as_array()
            .and_then(|fields| fields.get(1))
            .map(circular_store::scope_from_value)
            .transpose()
            .map_err(|e| format!("instance transition scope: {e:?}"))?
    } else if let Some(value) = body.as_object().and_then(|o| o.get("scope")) {
        Some(
            circular_store::scope_from_value(value)
                .map_err(|e| format!("observation scope: {e:?}"))?,
        )
    } else if let Some(value) = body.as_object().and_then(|o| o.get("actor")) {
        Some(
            circular_store::actor_parts_from_value(value)
                .map_err(|e| format!("observation actor: {e:?}"))?
                .0,
        )
    } else {
        None
    };
    Ok(found.is_none_or(|found| &found == scope))
}

impl FrozenRecords {
    pub(crate) fn capture(
        args: Value,
        sources: Sources,
    ) -> Result<ProjectionSnapshot, ReadFailure> {
        let reader = Self::read_with(args, sources)?;
        let mut snapshot =
            ProjectionSnapshot::recorded(reader.reader.anchor.clone(), Vec::new(), Vec::new());
        snapshot.records_tail = Some(Box::new(reader));
        Ok(snapshot)
    }

    pub(super) fn read_with(args: Value, sources: Sources) -> Result<Self, ReadFailure> {
        let arrivals = sources.arrivals()?;
        let (mut reader, since, live) =
            Records::prepare(args, &sources.creation).map_err(ReadFailure::unresolved)?;
        own_cursor(since.as_ref(), &reader.anchor)?;
        if live {
            return Err(ReadFailure::unresolved(
                "records.live opens a subscription. Omit it from a records query",
            ));
        }
        let cut = sources.capped(sources.mark()?);
        reader.authoring = sources
            .edit_history()
            .reading_through_commit(cut)
            .map_err(ReadFailure::unresolved)?;
        let end_rows = match arrivals {
            Some(prefix) => rows_through(prefix, cut)?,
            None => 0,
        };
        if reader.concrete()
            && let Some(prefix) = arrivals
        {
            let start = prefix.start()?;
            for row in prefix.rows(start..start + end_rows) {
                let row = row?;
                let lifecycle =
                    match crate::daemon::record_rows::with_envelope(&row, cell_lifecycle)
                        .map_err(ReadFailure::invalid)?
                    {
                        Some(found) => found.map_err(ReadFailure::invalid)?,
                        None => true,
                    };
                if !lifecycle {
                    continue;
                }
                let record = crate::daemon::record_rows::rebuild(&row);
                reader
                    .fold_instances(&record, &sources)
                    .map_err(ReadFailure::invalid)?;
            }
        }
        if !reader
            .scope_exists(&sources)
            .map_err(ReadFailure::unresolved)?
        {
            return Err(ReadFailure {
                reason: RejectionReason::Unresolved,
                message: "records.scope does not exist in the retained authoring prefix".into(),
            });
        }
        let final_environment = Some(
            reader
                .authoring
                .state()
                .map_err(ReadFailure::unresolved)?
                .environment()
                .clone(),
        );
        let after = since
            .as_ref()
            .map(|c| position(c, &reader.anchor))
            .transpose()
            .map_err(ReadFailure::unresolved)?;
        let mut result = Self {
            reader,
            sources,
            cut,
            rows: 0,
            end_rows,
            records: VecDeque::new(),
            final_environment,
            after,
            #[cfg(test)]
            records_rebuilt: 0,
        };
        if let Some(position) = &result.after
            && position.first() == Some(&circular_store::APPROVAL_OPENING_POSITION)
        {
            let opening = result
                .sources
                .opening_at(position, &result.reader.scope, cut)?
                .ok_or_else(|| ReadFailure::unresolved("records snapshot prefix requires reset"))?;
            result.check_environment(opening.sequence)?;
            result.rows = match result.sources.arrivals()? {
                Some(prefix) => rows_through(prefix, opening.sequence)?,
                None => 0,
            };
            result.reader.read_opening = (opening.sequence, opening.operation);
            result.after = None;
        }
        Ok(result)
    }

    fn check_environment(&self, commit: u64) -> Result<(), ReadFailure> {
        let environment = Some(
            self.sources
                .edit_history()
                .through_commit(commit.saturating_sub(1))
                .map_err(ReadFailure::unresolved)?
                .environment()
                .clone(),
        );
        if environment != self.final_environment {
            return Err(ReadFailure::unresolved(
                "records snapshot prefix requires reset",
            ));
        }
        Ok(())
    }

    fn next(
        &mut self,
        openings: &mut std::iter::Peekable<std::vec::IntoIter<engine::RuntimeApprovalOpening>>,
    ) -> Result<Option<ProjectionRecord>, ReadFailure> {
        loop {
            if self.records.is_empty() && self.rows < self.end_rows {
                let prefix = self.sources.arrivals()?.expect("counted arrival prefix");
                let start = prefix.start()?;
                let end = self
                    .rows
                    .saturating_add(RECORD_BATCH_SIZE)
                    .min(self.end_rows);
                buffer_rows(
                    &mut self.records,
                    record_rows(prefix, start + self.rows..start + end),
                );
                self.rows += self.records.len();
            }
            if openings
                .peek()
                .is_some_and(|opening| opening_precedes_row(opening.sequence, self.records.front()))
            {
                let opening = openings.next().expect("selected opening");
                self.reader.read_opening = (opening.sequence, opening.operation);
                if self.after.is_some() {
                    continue;
                }
                let position = opening_position(&opening)?;
                let value = ItemBody::approval(&opening)?
                    .payload(cursor(&self.reader.anchor, position.clone()))?;
                return Ok(Some(ProjectionRecord::positioned(position, value)));
            }
            if let Some(row) = self.records.pop_front() {
                let (commit, bytes) = row.map_err(|(_, error)| error)?;
                if let Some(target) = &self.after {
                    let envelope = circular_store::decode_envelope(&bytes)
                        .map_err(|e| ReadFailure::invalid(format!("records envelope: {e:?}")))?;
                    let head = circular_store::OpaqueWitness::for_envelope(&envelope);
                    if !target.starts_with(head.as_bytes()) {
                        continue;
                    }
                }
                let Some(admitted) = admitted(&bytes, &self.reader.scope)? else {
                    continue;
                };
                #[cfg(test)]
                {
                    self.records_rebuilt += 1;
                }
                let witness = crate::daemon::ledger::record_witness(admitted.record.header())
                    .map_err(ReadFailure::invalid)?;
                let key = witness.as_bytes().to_vec();
                if let Some(target) = &self.after {
                    if &key == target {
                        self.check_environment(commit)?;
                        self.after = None;
                    }
                    continue;
                }
                let cursor = cursor(&self.reader.anchor, key);
                let body = circular_store::encode_record(&admitted.record, &ProductRecordCodec)
                    .map_err(|e| ReadFailure::invalid(format!("record body: {e:?}")))?;
                let value = admitted
                    .body(body, self.sources.approvals.as_ref())?
                    .payload(cursor)?;
                return Ok(Some(ProjectionRecord::recorded(witness, value)));
            }
            if self.after.is_some() {
                return Err(ReadFailure::unresolved(
                    "records snapshot prefix requires reset",
                ));
            }
            return Ok(None);
        }
    }

    /// Fill only this page and one selected lookahead needed to distinguish
    /// More from Complete. Rows already materialized are never rebuilt again.
    pub(crate) fn fill(
        &mut self,
        rows: &mut Vec<ProjectionRecord>,
        count: usize,
    ) -> Result<bool, ReadFailure> {
        let read_opening = self.reader.read_opening;
        let mut openings = self.sources.openings(
            read_opening.0.saturating_sub(1),
            self.cut,
            &self.reader.scope,
        )?;
        openings.retain(|opening| (opening.sequence, opening.operation) > read_opening);
        let mut openings = openings.into_iter().peekable();
        while rows.len() < count {
            let Some(row) = self.next(&mut openings)? else {
                return Ok(true);
            };
            rows.push(row);
        }
        Ok(false)
    }
}
