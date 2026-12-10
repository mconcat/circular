/// Enrich only this page's decisions by reading each target's indexed opening operation.
/// A failed lookup or projection is a fact on that row, not a failed event read.
pub(crate) fn actor_event_summaries<'a>(
    values: impl IntoIterator<Item = &'a mut Value>,
    approvals: Option<&RuntimeApprovalQueue>,
) {
    let decisions = values
        .into_iter()
        .filter_map(|value| {
            let approval = value.as_object()?.get("approval")?.as_object()?;
            let item = approval
                .get("item")
                .and_then(|key| crate::daemon::approval::key_from_value(key).ok());
            Some((value, item))
        })
        .collect::<Vec<_>>();
    let items = decisions
        .iter()
        .filter_map(|(_, item)| item.clone())
        .collect();
    let effects = approvals.map(|reader| reader.requested_effects(&items));
    for (value, item) in decisions {
        let summary = item
            .as_ref()
            .and_then(|item| effects.as_ref()?.as_ref().ok()?.get(item)?.as_ref().ok())
            .map_or_else(
                crate::daemon::approval_effect::unavailable,
                crate::daemon::approval_effect::summary,
            );
        let Value::Object(fields) = std::mem::replace(value, Value::Null) else {
            unreachable!()
        };
        let mut fields = fields.into_map();
        let Some(Value::Object(approval)) = fields.remove("approval") else {
            unreachable!()
        };
        let mut approval = approval.into_map();
        approval.insert(
            "summary".into(),
            circular_protocol::approval_payload::summary_value(&summary),
        );
        fields.insert(
            "approval".into(),
            Value::object(approval).expect("distinct approval fields"),
        );
        *value = Value::object(fields).expect("distinct event fields");
    }
}

/// The dead letter with its own stamp and recorded bucket as published by dead.letters and records.
pub(crate) fn dead_letter_row(record: &Record<ProductStore>) -> Result<Option<Value>, String> {
    let Some(value) = engine::dead_letter_value(record).map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    let (ClassKey::Observation(key), Value::Object(fields)) = (record.header().key(), value) else {
        unreachable!("validated dead letter observation")
    };
    let mut fields = fields.into_map();
    fields.insert(
        "at".into(),
        crate::daemon::restart_query::stamp_value(record.header().at())?,
    );
    fields.insert("observation_bucket".into(), Value::UInt(key.bucket().millis()));
    Ok(Some(Value::Object(circular_core::ObjectValue::from_map(fields))))
}

fn invalid_actor_event(error: impl std::fmt::Debug) -> circular_store::SqliteJournalError {
    circular_store::SqliteJournalError::Integrity {
        detail: format!("actor event projection: {error:?}"),
    }
}

fn recorded_display_frame(
    key: &circular_store::DisplayKey,
    display: &circular_store::DisplayRecord<ProductStore>,
) -> Result<Value, String> {
    let body = circular_core::decode(
        display.payload().body(),
        circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
    )
    .map_err(|error| format!("failed to decode display payload: {error:?}"))?;
    let actor = circular_store::named_actor_value(key.args())
        .map_err(|error| format!("display subject: {error:?}"))?;
    display_frame_value(key, display.header().at(), actor, body)
        .ok_or_else(|| "display key is too large for the published frame format".into())
}

struct PublicBody {
    body: Value,
    approval: Option<(&'static str, Value)>,
}

type BodyRead = Result<PublicBody, circular_actors::FailureDetail>;

fn recorded_body(
    record: &circular_store::BoundaryRecord<ProductStore>,
    payload: &circular_core::EncodedPayload,
) -> BodyRead {
    if let Some(outcome) =
        engine::effect_outcome_record::read_effect_outcome(&Record::Boundary(record.clone()))
            .map_err(|error| error.detail())?
    {
        return Ok(PublicBody {
            body: outcome.body_value()?,
            approval: outcome
                .approval()?
                .map(crate::daemon::approval::actor_event_approval)
                .transpose()?,
        });
    }
    Ok(PublicBody {
        body: crate::recorded::RecordedPayload::journal_value(payload)?,
        approval: None,
    })
}

fn body_fields(read: BodyRead) -> impl Iterator<Item = (&'static str, Value)> {
    let (field, approval) = match read {
        Ok(read) => (("body", read.body), read.approval),
        Err(detail) => (("body_unreadable", detail.to_value()), None),
    };
    std::iter::once(field).chain(approval)
}

/// Event rows and export scans share these arrival fields. Each caller supplies its kind and origin.
/// An unresolved emission reference is an integrity failure.
pub(crate) fn arrival_fields(
    record: &circular_store::BoundaryRecord<ProductStore>,
) -> Result<Vec<(String, Value)>, circular_store::SqliteJournalError> {
    let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) = record.header().key() else {
        return Err(invalid_actor_event("record has no arrival identity"));
    };
    let BoundaryFact::Arrival {
        origin,
        body: arrival_body,
        observed_at,
        route_edge,
        inlet,
        arrival_index,
        causal_parents,
        result,
        ..
    } = record.fact()
    else {
        return Err(invalid_actor_event("record is not an arrival"));
    };
    let payload = match arrival_body {
        circular_store::ArrivalBody::Owned(payload) => payload,
        circular_store::ArrivalBody::Emitted { .. } => {
            return Err(invalid_actor_event(
                "arrival body is an unresolved emission reference",
            ));
        }
    };
    let actor = circular_store::actor_value(actor).map_err(invalid_actor_event)?;
    let mut fields = vec![
        (
            "result".to_owned(),
            circular_runtime::failure_value::envelope_result_value(result),
        ),
        ("actor".to_owned(), actor),
        (
            "at".to_owned(),
            crate::daemon::restart_query::stamp_value(record.header().at())
                .map_err(invalid_actor_event)?,
        ),
        (
            "causal_parents".to_owned(),
            Value::array(
                causal_parents
                    .iter()
                    .map(|parent| {
                        crate::daemon::restart_query::stamp_value(
                            circular_core::EventId::stamp(parent),
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(invalid_actor_event)?,
            ),
        ),
        (
            "index".to_owned(),
            Value::int(i64::try_from(arrival_index.get()).unwrap_or(i64::MAX)),
        ),
        (
            "observed_at_ms".to_owned(),
            Value::int(i64::try_from(observed_at.millis()).unwrap_or(i64::MAX)),
        ),
    ];
    if let Some(port) = inlet {
        fields.push(("port".into(), Value::string(port.as_str())));
    }
    let edge = match origin.as_ref() {
        circular_store::ArrivalOrigin::EdgeDelivery { edge, .. } => Some(edge),
        circular_store::ArrivalOrigin::ExternalInject { .. } => route_edge.as_ref(),
        _ => None,
    };
    if let Some(edge) = edge {
        fields.push((
            "edge".to_owned(),
            circular_store::edge_value(edge).map_err(invalid_actor_event)?,
        ));
    }
    if let circular_store::ArrivalOrigin::EffectOutcome { effect, .. } = origin.as_ref()
        && let circular_runtime::EffectOccasion::Delivery(edge, stamp) = effect.occasion()
    {
        let mut occasion = vec![(
            "origin",
            crate::daemon::restart_query::stamp_value(stamp)
                .map_err(invalid_actor_event)?,
        )];
        if let Some(edge) = edge {
            occasion.push((
                "edge",
                circular_store::edge_value(edge).map_err(invalid_actor_event)?,
            ));
        }
        fields.push((
            "occasion".to_owned(),
            Value::object(occasion).map_err(invalid_actor_event)?,
        ));
    }
    fields.extend(
        body_fields(recorded_body(record, payload)).map(|(key, value)| (key.to_owned(), value)),
    );
    Ok(fields)
}

pub(crate) fn actor_event_body(
    record: &Record<ProductStore>,
) -> Result<Option<Value>, circular_store::SqliteJournalError> {
    let body = match LiveFrame::of(record) {
        Some(LiveFrame::ActorEvent { record, .. }) => {
            if matches!(record.fact(), BoundaryFact::Arrival { origin, .. }
                if matches!(origin.as_ref(), circular_store::ArrivalOrigin::Capability { .. }))
            {
                return Ok(None);
            }
            let mut fields = arrival_fields(record)?;
            fields.push((
                "kind".into(),
                Value::string(circular_protocol::actor_events::ACTOR_ARRIVAL_KIND),
            ));
            if let Some(stamp) = arrival_origin_stamp(record) {
                fields.push((
                    "origin".into(),
                    crate::daemon::restart_query::stamp_value(stamp)
                        .map_err(invalid_actor_event)?,
                ));
            }
            Value::object(fields).map_err(invalid_actor_event)?
        }
        Some(LiveFrame::ActorEmission { producer, record }) => {
            let BoundaryFact::EmissionBody {
                port,
                cause,
                observed_at,
                result,
                payload,
            } = record.fact()
            else {
                return Ok(None);
            };
            Value::object(
                [
                    (
                        "kind",
                        Value::string(circular_protocol::actor_events::ACTOR_EMISSION_KIND),
                    ),
                    (
                        "result",
                        circular_runtime::failure_value::envelope_result_value(result),
                    ),
                    (
                        "actor",
                        circular_store::actor_value(producer).map_err(invalid_actor_event)?,
                    ),
                    (
                        "at",
                        crate::daemon::restart_query::stamp_value(record.header().at())
                            .map_err(invalid_actor_event)?,
                    ),
                    (
                        "index",
                        Value::int(i64::try_from(cause.get()).unwrap_or(i64::MAX)),
                    ),
                    (
                        "observed_at_ms",
                        Value::int(i64::try_from(observed_at.millis()).unwrap_or(i64::MAX)),
                    ),
                    ("port", Value::string(port.as_str())),
                ]
                .into_iter()
                .chain(body_fields(recorded_body(record, payload))),
            )
            .map_err(invalid_actor_event)?
        }
        _ => return Ok(None),
    };
    Ok(Some(body))
}

pub(crate) struct LiveFeedPage {
    pub(crate) frames: Vec<(circular_store::SurfaceSequence, Value)>,
    pub(crate) pending: u64,
}

impl LiveFeedPage {
    pub(crate) fn take(
        mut rows: impl Iterator<
            Item = Result<
                (circular_store::SurfaceSequence, Value),
                circular_store::SqliteJournalError,
            >,
        >,
        limit: usize,
    ) -> Result<Self, circular_store::SqliteJournalError> {
        let mut frames = Vec::new();
        while frames.len() < limit {
            let Some(row) = rows.next() else {
                return Ok(Self {
                    pending: frames.len() as u64,
                    frames,
                });
            };
            frames.push(row?);
        }
        let mut pending = frames.len() as u64;
        for row in rows {
            row?;
            pending += 1;
        }
        Ok(Self { frames, pending })
    }
}

#[cfg(test)]
pub(crate) struct TestRecords<'a>(&'a circular_store::JournalView);

#[cfg(test)]
impl<'a> TestRecords<'a> {
    pub(crate) fn len(&self) -> usize {
        self.0.end()
    }

    pub(crate) fn row(&self, position: usize) -> std::borrow::Cow<'a, Record<ProductStore>> {
        self.0.row(position).expect("test journal row")
    }

    pub(crate) fn iter(
        &self,
    ) -> impl Iterator<Item = std::borrow::Cow<'a, Record<ProductStore>>> + 'a {
        self.0
            .rows(0..self.0.end())
            .map(|row| row.expect("test journal row").into_record())
    }

    #[allow(dead_code)]
    pub(crate) fn to_vec(&self) -> Vec<Record<ProductStore>> {
        self.iter().map(std::borrow::Cow::into_owned).collect()
    }
}

impl ServerRead {
            pub(crate) fn view(&self) -> &circular_store::JournalView {
                &self.store
            }

            #[cfg(test)]
            pub(crate) fn records(&self) -> TestRecords<'_> {
                TestRecords(&self.store)
            }

            pub(crate) const fn stream(&self) -> StreamId {
                self.run
            }

            pub(crate) fn mark(&self) -> circular_store::SurfaceSequence {
                self.store.surface_mark()
            }

            fn anchor_mark(&self) -> Result<circular_store::SurfaceSequence, String> {
                self.store.ordinal(self.store.end())
            }

            fn actor_event_records_since(
                &self,
                since: circular_store::SurfaceSequence,
            ) -> impl Iterator<
                Item = Result<
                    (
                        circular_store::SurfaceSequence,
                        std::borrow::Cow<'_, Record<ProductStore>>,
                        Value,
                    ),
                    circular_store::SqliteJournalError,
                >,
            > + '_ {
                let from = usize::try_from(since.get().saturating_sub(1)).unwrap_or(usize::MAX);
                self.store
                    .rows(from.min(self.store.end())..self.store.end())
                    .filter_map(move |row| {
                        let row = match row {
                            Ok(row) => row,
                            Err(error) => return Some(Err(error)),
                        };
                        let surface = circular_store::SurfaceSequence::from_index(row.position());
                        let stored = row.into_record();
                        actor_event_body(&stored)
                            .transpose()
                            .map(|body| body.map(|body| (surface, stored, body)))
                    })
            }

            pub(crate) fn actor_events_feed_within(
                &self,
                since: circular_store::SurfaceSequence,
                limit: usize,
                window: Option<(
                    Option<&crate::daemon::ledger::ReadBound>,
                    &crate::daemon::ledger::ReadBound,
                )>,
            ) -> Result<LiveFeedPage, circular_store::SqliteJournalError> {
                let admits = move |record: &Record<ProductStore>,
                                   bound: &crate::daemon::ledger::ReadBound| {
                    match record {
                        Record::Boundary(boundary) => {
                            match (boundary.header().key(), boundary.fact()) {
                                (
                                    ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }),
                                    BoundaryFact::Arrival { arrival_index, .. },
                                ) => bound.admits_arrival(actor, arrival_index.get()),
                                (
                                    ClassKey::Boundary(BoundaryKey::EmissionBody {
                                        producer, ..
                                    }),
                                    BoundaryFact::EmissionBody { cause, .. },
                                ) => bound.admits_arrival(producer, cause.get()),
                                _ => false,
                            }
                        }
                        _ => false,
                    }
                };
                let mut page = LiveFeedPage::take(
                    self.actor_event_records_since(since)
                        .filter(move |row| {
                            row.as_ref().map_or(true, |(_, record, _)| {
                                window.is_none_or(|(opened, _)| {
                                    opened.is_none_or(|opened| !admits(record, opened))
                                })
                            })
                        })
                        .take_while(move |row| {
                            row.as_ref().map_or(true, |(_, record, _)| {
                                window.is_none_or(|(_, position)| admits(record, position))
                            })
                        })
                        .map(|row| row.map(|(surface, _, body)| (surface, body))),
                    limit,
                )?;
                actor_event_summaries(
                    page.frames.iter_mut().map(|(_, body)| body),
                    self.approval_reader(),
                );
                Ok(page)
            }

            fn display_bodies_since(
                &self,
                since: circular_store::SurfaceSequence,
                end: usize,
            ) -> impl Iterator<
                Item = Result<
                    (circular_store::SurfaceSequence, Value),
                    circular_store::SqliteJournalError,
                >,
            > + '_ {
                let from = usize::try_from(since.get().saturating_sub(1)).unwrap_or(usize::MAX);
                self.store
                    .rows(from..end)
                    .filter_map(|row| {
                        let row = match row {
                            Ok(row) => row,
                            Err(error) => return Some(Err(error)),
                        };
                        let surface = circular_store::SurfaceSequence::from_index(row.position());
                        let row = row.record();
                        match LiveFrame::of(&row)? {
                            LiveFrame::Display { key, record } => Some(
                                recorded_display_frame(key, record)
                                    .map(|value| (surface, value))
                                    .map_err(circular_store::SqliteJournalError::from),
                            ),
                            _ => None,
                        }
                    })
            }

            pub(crate) fn display_frames_feed_within(
                &self,
                since: circular_store::SurfaceSequence,
                limit: usize,
                window: Option<(
                    Option<&crate::daemon::ledger::ReadBound>,
                    &crate::daemon::ledger::ReadBound,
                )>,
            ) -> Result<LiveFeedPage, circular_store::SqliteJournalError> {
                let end = window.map_or(self.store.end(), |(_, bound)| bound.end());
                LiveFeedPage::take(self.display_bodies_since(since, end), limit)
            }

            pub(crate) fn presentation(&self) -> Result<Value, String> {
                let revision = crate::kernel::edit::question_positions(&self.store)?
                    .last()
                    .map(|(revision, _)| *revision)
                    .ok_or("this run has no recorded edit question")?;
                let replayed = crate::kernel::edit::authoring_at(&self.store, revision)?;
                let plan = replayed.current_plan().map_err(|e| e.to_string())?;
                Ok(presentation_value(&plan))
            }

            fn recorded_observation_actors(
                &self,
                scopes: &circular_plan::ScopeRoleTable,
                actor: NamedActorId,
            ) -> Result<Vec<NamedActorId>, String> {
                if circular_plan::admit_runtime_scope(scopes, actor.scope()).is_ok() {
                    return Ok(vec![actor]);
                }
                let mut actors = Vec::new();
                let mut seen = BTreeSet::new();
                for position in self
                    .store
                    .lifecycle_positions_of(&BuiltinObservationName::InstanceTransition)?
                {
                    let record = self.store.row(position)?;
                    let Some(cell) =
                        engine::minted_instance_scope(&record).map_err(|e| e.to_string())?
                    else {
                        continue;
                    };
                    let Ok(admitted) = circular_plan::admit_runtime_scope(scopes, &cell) else {
                        continue;
                    };
                    if !admitted.declared().is_ancestor_of(actor.scope()) {
                        continue;
                    }
                    let mut segments = cell.segments().to_vec();
                    segments.extend_from_slice(
                        &actor.scope().segments()[admitted.declared().depth()..],
                    );
                    let scope = ScopeId::from_segments(segments).map_err(|e| format!("{e:?}"))?;
                    if circular_plan::admit_runtime_scope(scopes, &scope).is_err() {
                        continue;
                    }
                    let cell_actor = NamedActorId::new(scope, actor.name().clone());
                    if seen.insert(cell_actor.clone()) {
                        actors.push(cell_actor);
                    }
                }
                Ok(actors)
            }

            pub(crate) fn transitions(&self) -> Result<Vec<Value>, String> {
                Ok(self
                    .transition_projection(None)?
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect())
            }

            fn transition_projection(
                &self,
                bound: Option<&crate::daemon::ledger::ReadBound>,
            ) -> Result<Vec<(circular_store::OpaqueWitness, Value)>, String> {
                let mut projected = Vec::new();
                let mut instances = self
                    .store
                    .lifecycle_positions_of(&BuiltinObservationName::InstanceTransition)?
                    .into_iter()
                    .peekable();
                let mut incarnations = self
                    .store
                    .lifecycle_positions_of(&BuiltinObservationName::IncarnationTransition)?
                    .into_iter()
                    .peekable();
                let ordered = std::iter::from_fn(|| match (instances.peek(), incarnations.peek()) {
                    (Some(instance), Some(incarnation)) if instance < incarnation => {
                        instances.next()
                    }
                    (_, Some(_)) => incarnations.next(),
                    _ => instances.next(),
                });
                for position in ordered {
                    if bound.is_some_and(|bound| !bound.admits(position)) {
                        break;
                    }
                    let record = self.store.row(position)?;
                    let mut value = match engine::instance_transition_value(&record)
                        .map_err(|error| error.to_string())?
                    {
                        Some(value) => value,
                        None => match engine::incarnation_transition_value(&record)? {
                            Some(value) => value,
                            None => continue,
                        },
                    };
                    if let Value::Array(fields) = &mut value
                        && fields.first() == Some(&Value::Int(1))
                    {
                        fields.push(crate::daemon::restart_query::stamp_value(
                            record.header().at(),
                        )?);
                    }
                    projected.push((
                        crate::daemon::ledger::record_witness(record.header())?,
                        value,
                    ));
                }
                Ok(projected)
            }

            pub(crate) fn transitions_snapshot_within(
                &self,
                bound: Option<&crate::daemon::ledger::ReadBound>,
            ) -> Result<crate::daemon::ledger::projection::ProjectionSnapshot, String> {
                Ok(
                    crate::daemon::ledger::projection::ProjectionSnapshot::recorded(
                        Value::Null,
                        self.transition_projection(bound)?
                            .into_iter()
                            .map(|(witness, value)| {
                                crate::daemon::ledger::projection::ProjectionRecord::recorded(
                                    witness, value,
                                )
                            })
                            .collect(),
                        Vec::new(),
                    ),
                )
            }

            fn lifecycle_anchor(&self) -> Value {
                Value::int(i64::try_from(self.run.get()).unwrap_or(i64::MAX))
            }

            pub(crate) fn dead_letters(&self) -> Result<Vec<Value>, String> {
                Ok(self
                    .dead_letter_projection(None)?
                    .into_iter()
                    .map(|(_, value)| value)
                    .collect())
            }

            fn dead_letter_projection(
                &self,
                bound: Option<&crate::daemon::ledger::ReadBound>,
            ) -> Result<Vec<(circular_store::OpaqueWitness, Value)>, String> {
                let mut projected = Vec::new();
                let directory = self
                    .reading_directory()
                    .ok_or("rejected input journal unavailable")?;
                let journal = circular_store::SqliteJournal::open_read_only_namespace(
                    engine::state_journal::state_journal_path(directory),
                    engine::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
                )?;
                let end = bound.map_or(self.store.end(), |bound| self.store.end().min(bound.end()));
                let records = journal.read_transaction(|journal| {
                    let selections = journal.selections_of_kind_all_subjects(
                        BuiltinObservationName::DeadLetterEntry.tag(),
                        end as u64,
                        self.store.applied_through(),
                    )?;
                    crate::actor_records::read_selected_records(journal, selections)
                })??;
                for (_, record) in records {
                    let Some(value) = dead_letter_row(&record)? else {
                        continue;
                    };
                    projected.push((
                        crate::daemon::ledger::record_witness(record.header())?,
                        value,
                    ));
                }
                Ok(projected)
            }

            pub(crate) fn dead_letters_snapshot_within(
                &self,
                bound: Option<&crate::daemon::ledger::ReadBound>,
            ) -> Result<crate::daemon::ledger::projection::ProjectionSnapshot, String> {
                Ok(
                    crate::daemon::ledger::projection::ProjectionSnapshot::recorded(
                        Value::Null,
                        self.dead_letter_projection(bound)?
                            .into_iter()
                            .map(|(witness, value)| {
                                crate::daemon::ledger::projection::ProjectionRecord::recorded(
                                    witness, value,
                                )
                            })
                            .collect(),
                        Vec::new(),
                    ),
                )
            }

            pub(crate) fn structure(&self) -> Result<usize, String> {
                self.store.sealed_structure_count()
            }

            /// Concrete child pipeline scopes of System's applied revision.
            ///
            /// The scope table, the stood members and the applied revision come from one
            /// System publication the query read once. Template branches are omitted rather
            /// than projected as empty runnable pipelines. Scope identity uses the
            /// already-published product carrier, and the table walk gives a unique canonical
            /// order.
            pub(crate) fn standing_pipelines(
                &self,
                publication: &crate::kernel::system::SystemPublication,
                applied: RevisionEpochId,
            ) -> Result<(Value, Vec<Value>), String> {
                standing_pipeline_projection(
                    &publication.scopes,
                    &publication.stood,
                    self.run.get(),
                    applied.get(),
                )
            }
}
