use super::*;
use circular_core::ArrivalIndex;
use circular_protocol::replay_payload::LogCut as WireCut;

struct QueryCut {
    from: BTreeMap<ActorId, u64>,
    through: BTreeMap<ActorId, u64>,
    cut: Value,
    folded_from: Option<Value>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReadBound {
    extent: usize,
    arrivals: Arc<BTreeMap<ActorId, u64>>,
}

impl ReadBound {
    #[cfg(test)]
    pub(crate) fn at(end: usize) -> Self {
        Self {
            extent: end,
            arrivals: Arc::default(),
        }
    }

    pub(crate) const fn end(&self) -> usize {
        self.extent
    }

    pub(crate) const fn admits(&self, position: usize) -> bool {
        position < self.extent
    }

    pub(crate) fn arrival_end(&self, actor: &ActorId) -> u64 {
        self.arrivals.get(actor).copied().unwrap_or(0)
    }

    pub(crate) fn admits_arrival(&self, actor: &ActorId, ordinal: u64) -> bool {
        ordinal < self.arrival_end(actor)
    }

    pub(crate) fn within(&self, horizon: &Self) -> Self {
        let arrivals = self
            .arrivals
            .iter()
            .map(|(actor, end)| (actor.clone(), (*end).min(horizon.arrival_end(actor))))
            .collect();
        Self {
            extent: self.extent.min(horizon.extent),
            arrivals: Arc::new(arrivals),
        }
    }

    pub(crate) fn precedes_somewhere(&self, other: &Self) -> bool {
        self.extent < other.extent
            || other
                .arrivals
                .iter()
                .any(|(actor, end)| self.arrival_end(actor) < *end)
    }
}

fn ordinals_before(
    first_at: impl Fn(u64) -> Result<Option<usize>, String>,
    end: u64,
    limit: usize,
) -> Result<u64, String> {
    let (mut low, mut high) = (0_u64, end);
    while low < high {
        let middle = low + (high - low).div_ceil(2);
        if first_at(middle - 1)?.is_some_and(|position| position < limit) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    Ok(low)
}

impl ServerRead {
    pub(crate) fn read_bound(&self, cut: &circular_runtime::LogCut) -> Result<ReadBound, String> {
        let bounds: BTreeMap<ActorId, u64> = self
            .store
            .arrival_coordinate_bounds()?
            .into_iter()
            .filter(|(actor, _)| matches!(actor, ActorId::Scoped { .. }))
            .collect();
        for (actor, index) in cut.components() {
            match bounds.get(actor) {
                Some(end) if index.get() <= *end => {}
                None if index.get() == 0 => {}
                _ => return Err("the cut is beyond this stream's recorded arrivals".to_owned()),
            }
        }
        let arrivals = bounds
            .keys()
            .map(|actor| {
                let at = cut.get(actor).map_or(0, circular_core::ArrivalIndex::get);
                (actor.clone(), at)
            })
            .collect();
        self.bound_of(arrivals)
    }

    fn bound_of(&self, arrivals: BTreeMap<ActorId, u64>) -> Result<ReadBound, String> {
        let mut extent = self.store.end();
        for (actor, from) in &arrivals {
            if let Some(position) = self.store.first_arrival_position(actor, *from)? {
                extent = extent.min(position);
            }
        }
        Ok(ReadBound {
            extent,
            arrivals: Arc::new(arrivals),
        })
    }

    pub(crate) fn record_horizon(&self) -> Result<ReadBound, String> {
        Ok(ReadBound {
            extent: self.store.end(),
            arrivals: Arc::new(
                self.store
                    .arrival_coordinate_bounds()?
                    .into_iter()
                    .filter(|(actor, _)| matches!(actor, ActorId::Scoped { .. }))
                    .collect(),
            ),
        })
    }

    pub(crate) fn bounded_cut(
        &self,
        bound: &ReadBound,
    ) -> Result<circular_runtime::LogCut, String> {
        Ok(circular_runtime::LogCut::new(
            self.store
                .arrival_coordinate_bounds()?
                .into_iter()
                .filter(|(actor, _)| matches!(actor, ActorId::Scoped { .. }))
                .map(|(actor, end)| {
                    let at = end.min(bound.arrival_end(&actor));
                    (actor, ArrivalIndex::new(at))
                })
                .collect::<Vec<_>>(),
        ))
    }

    fn arrival_instant(
        &self,
        actor: &ActorId,
        ordinal: u64,
    ) -> Result<Option<(usize, RecordedInstant)>, String> {
        let Some(position) = self.store.first_arrival_position(actor, ordinal)? else {
            return Ok(None);
        };
        let row = self.store.record_row(position)?;
        Ok(crate::daemon::record_rows::arrival_envelope(&row)?
            .map(|arrival| (position, arrival.observed_at)))
    }

    pub(crate) fn next_arrival_after(
        &self,
        bound: &ReadBound,
        horizon: &ReadBound,
    ) -> Result<Option<(usize, RecordedInstant)>, String> {
        let mut next: Option<(usize, RecordedInstant)> = None;
        for (actor, end) in horizon.arrivals.iter() {
            let at = bound.arrival_end(actor);
            if at >= *end {
                continue;
            }
            if let Some(found) = self.arrival_instant(actor, at)?
                && next.is_none_or(|(_, instant)| found.1 < instant)
            {
                next = Some(found);
            }
        }
        Ok(next)
    }

    pub(crate) fn advance_bound(
        &self,
        bound: &ReadBound,
        horizon: &ReadBound,
        until: RecordedInstant,
    ) -> Result<ReadBound, String> {
        let mut arrivals = (*bound.arrivals).clone();
        for (actor, end) in horizon.arrivals.iter() {
            let mut at = bound.arrival_end(actor);
            while at < *end {
                match self.arrival_instant(actor, at)? {
                    Some((_, instant)) if instant <= until => at += 1,
                    _ => break,
                }
            }
            arrivals.insert(actor.clone(), at);
        }
        let advanced = self.bound_of(arrivals)?;
        Ok(ReadBound {
            extent: advanced.extent.max(bound.extent).min(horizon.extent),
            arrivals: advanced.arrivals,
        })
    }

    fn arrival_positions_within(
        &self,
        actor: &ActorId,
        from: u64,
        bound: Option<&ReadBound>,
    ) -> Result<Vec<usize>, String> {
        let mut positions = self.store.arrival_positions_since(actor, from)?;
        if let Some(bound) = bound {
            let admitted = bound.arrival_end(actor).saturating_sub(from);
            positions.truncate(usize::try_from(admitted).unwrap_or(usize::MAX));
        }
        Ok(positions)
    }

    pub(crate) fn authoring_revision_within(
        &self,
        bound: &ReadBound,
    ) -> Result<Option<RevisionEpochId>, String> {
        let mut latest = None;
        for (actor, end) in bound.arrivals.iter() {
            if *end == 0 {
                continue;
            }
            for position in self.arrival_positions_within(actor, 0, Some(bound))? {
                let row = self.store.record_row(position)?;
                let revision = crate::daemon::record_rows::with_envelope(&row, |envelope| {
                    match envelope.origin {
                        circular_store::EnvelopeOrigin::Stamped { revision, .. } => Some(revision),
                    }
                })?
                .flatten()
                .unwrap_or_else(|| row.record().header().at().revision());
                latest = latest.max(Some(revision));
            }
        }
        Ok(latest)
    }

    fn query_cut_within(
        &self,
        stood: &BTreeSet<NamedActorId>,
        since: Option<&WireCut>,
        display: bool,
        bound: Option<&ReadBound>,
    ) -> Result<QueryCut, String> {
        let mut through: BTreeMap<_, _> =
            stood.iter().map(|actor| (actor.as_actor_id(), 0)).collect();
        if display {
            for (actor, index) in self.store.display_coordinate_bounds()? {
                through
                    .entry(actor)
                    .and_modify(|end| *end = (*end).max(index))
                    .or_insert(index);
            }
        } else {
            through.extend(
                self.store
                    .arrival_coordinate_bounds()?
                    .into_iter()
                    .filter(|(actor, _)| matches!(actor, ActorId::Scoped { .. })),
            );
        }
        if let Some(bound) = bound {
            for (actor, end) in &mut through {
                *end = if display {
                    self.store
                        .display_positions_since(actor, 0)?
                        .into_iter()
                        .filter(|position| bound.admits(*position))
                        .count() as u64
                } else {
                    (*end).min(bound.arrival_end(actor))
                };
            }
        }
        let mut from = BTreeMap::new();
        let mut invalid = false;
        if let Some(since) = since {
            for component in &since.components {
                let actor =
                    circular_runtime::product_identity::named_actor_from_wire(&component.actor)
                        .map_err(|error| format!("query cut actor: {error:?}"))?
                        .as_actor_id();
                if through.get(&actor).is_none_or(|end| component.index > *end) {
                    invalid = true;
                }
                from.insert(actor, component.index);
            }
        }
        if invalid {
            from.clear();
        }
        let cut = crate::daemon::replay::replay_wire_cut(
            self.project(),
            &circular_runtime::LogCut::new(
                through
                    .iter()
                    .map(|(actor, index)| (actor.clone(), ArrivalIndex::new(*index))),
            ),
        )?
        .to_value()
        .map_err(|error| format!("query cut: {error:?}"))?;
        let folded_from = invalid
            .then(|| {
                crate::daemon::replay::replay_wire_cut(
                    self.project(),
                    &circular_runtime::LogCut::empty(),
                )?
                .to_value()
                .map_err(|error| format!("query cut: {error:?}"))
            })
            .transpose()?;
        Ok(QueryCut {
            from,
            through,
            cut,
            folded_from,
        })
    }

    pub(crate) fn rollup_within(
        &self,
        publication: &crate::kernel::system::SystemPublication,
        since: Option<&WireCut>,
        bound: Option<&ReadBound>,
    ) -> Result<circular_protocol::declaration_payload::QueryPage, String> {
        let cut = self.query_cut_within(&publication.stood, since, true, bound)?;

        let mut positions = Vec::new();
        for actor in cut.through.keys() {
            positions.extend(
                self.store
                    .display_positions_since(actor, cut.from.get(actor).copied().unwrap_or(0))?
                    .into_iter()
                    .filter(|position| bound.is_none_or(|bound| bound.admits(*position))),
            );
        }
        let recorded_keys = self.store.recorded_display_keys()?;
        let key_order: std::collections::HashMap<_, _> = recorded_keys
            .iter()
            .enumerate()
            .map(|(index, key)| (key, index))
            .collect();
        let mut entries = Vec::new();
        for position in positions {
            let record = self.store.row(position)?;
            let Record::Display(display) = &*record else {
                unreachable!("display position")
            };
            let ClassKey::Display { key, .. } = display.header().key() else {
                unreachable!("display key")
            };
            let Some(order) = key_order.get(key) else {
                continue;
            };
            let value = recorded_display_frame(key, display)?;
            let subject = key.args();
            let cell = subject
                .scope()
                .segments()
                .iter()
                .any(|segment| matches!(segment, circular_runtime::ScopeSeg::Instance { .. }));
            entries.push((*order, position, cell, value));
        }
        entries.sort_by_key(|(key, position, _, _)| (*key, *position));
        let (mut rollup, mut cells) = (Vec::new(), Vec::new());
        for (_, _, cell, value) in entries {
            if cell {
                cells.push(value);
            } else {
                rollup.push(value);
            }
        }
        Ok(circular_protocol::declaration_payload::QueryPage {
            anchor: Value::Null,
            items: vec![Value::array([Value::Array(rollup), Value::Array(cells)])],
            terminal: circular_protocol::declaration_payload::Terminal::Complete,
            reached: None,
            cut: Some(cut.cut),
            folded_from: cut.folded_from,
        })
    }
}

use super::projection::{ProjectionRecord, ProjectionSnapshot, ProjectionTail};

enum PageReading {
    Event,
    Arrival(Role),
    OtherOutletsInTurn(Vec<usize>),
}

struct ArrivalPageTail<I> {
    approvals: Option<RuntimeApprovalQueue>,
    store: circular_store::JournalView,
    positions: I,
}
impl<I: Iterator<Item = (usize, PageReading)>> ProjectionTail for ArrivalPageTail<I> {
    fn fill(
        &mut self,
        rows: &mut Vec<ProjectionRecord>,
        limit: usize,
    ) -> Result<bool, circular_protocol::declaration_payload::Rejected> {
        let unresolved = |message: String| {
            circular_protocol::rejection_code::RejectionReason::Unresolved
                .reject(circular_protocol::Partition::Query, message)
        };
        let storage = |error| {
            crate::daemon::subscription::records::ReadFailure::from(error)
                .reject(circular_protocol::Partition::Query)
        };
        let mut events = Vec::new();
        let mut complete = false;
        while rows.len() + events.len() < limit {
            let Some((position, reading)) = self.positions.next() else {
                complete = true;
                break;
            };
            let record = self
                .store
                .record_row(position)
                .map_err(storage)?
                .into_record();
            if let PageReading::Arrival(role) = reading {
                let Record::Boundary(boundary) = &*record else {
                    unreachable!("arrival position")
                };
                let row = ProjectionRecord::new(boundary, role).map_err(unresolved)?;
                let value = row.value().map_err(storage)?;
                events.push((row.witness, value));
            } else if let Some(mut body) = actor_event_body(&record).map_err(storage)? {
                if let PageReading::OtherOutletsInTurn(positions) = reading {
                    let mut turn = Vec::with_capacity(positions.len());
                    for earlier in positions {
                        let sibling = self
                            .store
                            .record_row(earlier)
                            .map_err(storage)?
                            .into_record();
                        turn.push(
                            actor_event_body(&sibling)
                                .map_err(storage)?
                                .expect("indexed emission has an event body"),
                        );
                    }
                    let Value::Object(fields) = body else {
                        unreachable!("emission fields")
                    };
                    let mut fields = fields.into_map();
                    fields.insert("turn_emissions".into(), Value::Array(turn));
                    body = Value::Object(circular_core::ObjectValue::from_map(fields));
                }
                events.push((
                    record_witness(record.header())
                        .map_err(unresolved)?
                        .as_bytes()
                        .to_vec(),
                    body,
                ));
            }
        }
        actor_event_summaries(
            events.iter_mut().map(|(_, body)| body),
            self.approvals.as_ref(),
        );
        rows.extend(
            events
                .into_iter()
                .map(|(witness, body)| ProjectionRecord::positioned(witness, body)),
        );
        Ok(complete)
    }
}

impl ServerRead {
    pub(crate) fn actor_events_within(
        &self,
        publication: &crate::kernel::system::SystemPublication,
        since: Option<&WireCut>,
        bound: Option<&ReadBound>,
    ) -> Result<ProjectionSnapshot, String> {
        let cut = self.query_cut_within(&publication.stood, since, false, bound)?;
        let mut positions = Vec::new();
        for (actor, through) in &cut.through {
            let from = cut.from.get(actor).copied().unwrap_or(0);
            positions.extend(self.arrival_positions_within(actor, from, bound)?);
            positions.extend(
                self.store
                    .emission_positions_between(actor, from, *through)?,
            );
        }
        positions.sort_unstable();
        self.actor_event_snapshot(
            cut,
            positions.into_iter().map(|at| (at, PageReading::Event)),
        )
    }

    /// Take one head per outlet at the actor.events cut. Heads with the same cause
    /// share one row, with the last position as its page witness.
    pub(crate) fn actor_latest_emissions_within(
        &self,
        publication: &crate::kernel::system::SystemPublication,
        bound: Option<&ReadBound>,
    ) -> Result<ProjectionSnapshot, String> {
        let cut = self.query_cut_within(&publication.stood, None, false, bound)?;
        let mut turns = Vec::new();
        for (actor, through) in &cut.through {
            let mut by_cause = BTreeMap::<u64, Vec<usize>>::new();
            for (cause, at) in self.store.outlet_heads_before(actor, *through)? {
                by_cause.entry(cause).or_default().push(at);
            }
            for mut heads in by_cause.into_values() {
                heads.sort_unstable();
                let last = heads.pop().expect("each turn contains an outlet head");
                turns.push((last, PageReading::OtherOutletsInTurn(heads)));
            }
        }
        turns.sort_unstable_by_key(|(last, _)| *last);
        self.actor_event_snapshot(cut, turns.into_iter())
    }

    fn actor_event_snapshot(
        &self,
        cut: QueryCut,
        positions: impl Iterator<Item = (usize, PageReading)> + 'static,
    ) -> Result<ProjectionSnapshot, String> {
        let mut snapshot = ProjectionSnapshot::recorded(
            Value::UInt(self.anchor_mark()?.get()),
            Vec::new(),
            Vec::new(),
        );
        snapshot.records_tail = Some(Box::new(ArrivalPageTail {
            approvals: self.approval_owner.clone(),
            store: self.store.clone(),
            positions,
        }));
        snapshot.cut = Some(cut.cut);
        snapshot.folded_from = cut.folded_from;
        Ok(snapshot)
    }

    #[cfg(test)]
    pub(crate) fn arrivals_since(
        &self,
        mount: &str,
        since: Option<&WireCut>,
    ) -> Result<ProjectionSnapshot, String> {
        self.arrivals_within(&self.publication(), mount, since, None)
    }

    #[cfg(test)]
    pub(crate) fn arrivals_at_mount(&self, mount: &str) -> Result<Vec<Value>, String> {
        self.arrivals_since(mount, None)?
            .filled()
            .records
            .iter()
            .map(|record| record.value().map_err(|error| error.to_string()))
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn arrival_digests_at_mount(&self, mount: &str) -> Result<Vec<Value>, String> {
        Ok(self
            .arrivals_at_mount(mount)?
            .iter()
            .map(arrival_digest)
            .collect())
    }

    pub(crate) fn arrivals_within(
        &self,
        publication: &crate::kernel::system::SystemPublication,
        mount: &str,
        since: Option<&WireCut>,
        upto: Option<&ReadBound>,
    ) -> Result<ProjectionSnapshot, String> {
        let cut = self.query_cut_within(&publication.stood, since, false, upto)?;
        let address = PlanExportKey {
            scope: circular_runtime::product_identity::wire_scope(&ScopeId::root()),
            local: mount.to_owned(),
        };
        let row = &publication
            .mounts
            .get(&address)
            .ok_or_else(|| format!("this plan's export section has no `{mount}`"))?
            .row;
        let roles = row
            .request
            .as_ref()
            .map(|request| {
                (
                    Role::Request,
                    request.as_ref().map(|request| request.actor.clone()),
                )
            })
            .into_iter()
            .chain(
                row.observed
                    .iter()
                    .map(|(role, actor)| (*role, actor.as_ref().cloned())),
            )
            .collect::<Vec<_>>();
        if roles.is_empty() {
            return Err(format!("export `{mount}` has no roles"));
        }
        let mut selected = Vec::new();
        for (role, actor) in roles {
            let actor = actor
                .map_err(|_| "failed to resolve the boundary leaf validated during activation")?;
            for actor in self.recorded_observation_actors(&publication.scopes, actor)? {
                let actor = actor.as_actor_id();
                let mut column = Vec::new();
                for position in self.arrival_positions_within(
                    &actor,
                    cut.from.get(&actor).copied().unwrap_or(0),
                    upto,
                )? {
                    let record = self.store.row(position)?;
                    let effect_first = matches!(record.header().key(), ClassKey::Boundary(BoundaryKey::Arrival { origin, .. })
                        if matches!(origin.as_ref(), circular_store::ArrivalKey::EffectOutcome { .. }));
                    column.push((!effect_first, position));
                }
                column.sort_unstable();
                selected.extend(column.into_iter().map(|(_, position)| (position, role)));
            }
        }
        let revisions = self.revision_positions()?;
        let (revision, _) = revisions
            .last()
            .ok_or("the journal has no recorded question from System")?;
        let anchor = Value::object([
            ("lifecycle", self.lifecycle_anchor()),
            ("revision_epoch", Value::UInt(revision.get())),
            ("cut", cut.cut.clone()),
        ])
        .map_err(|error| format!("arrival anchor: {error:?}"))?;
        let mut delivered = BTreeMap::new();
        let mut emitted = 0_usize;
        let mut rows = Vec::with_capacity(selected.len());
        for (position, role) in &selected {
            let record = self.store.row(*position)?;
            if let Record::Boundary(row) = &*record
                && let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) = row.header().key()
                && let BoundaryFact::Arrival {
                    arrival_index,
                    inlet,
                    ..
                } = row.fact()
            {
                if !inlet
                    .as_ref()
                    .is_some_and(|port| port.as_str() == circular_actors::LIFECYCLE_PORT_NAME)
                {
                    emitted += 1;
                    rows.push((*position, *role));
                }
                delivered
                    .entry((actor.clone(), arrival_index.get()))
                    .or_insert(emitted);
            }
        }
        let mut prefixes = BTreeMap::new();
        for (actor, end) in &cut.through {
            let base = cut.from.get(actor).copied().unwrap_or(0);
            let mut required = vec![0];
            for index in base..*end {
                let Some(position) = delivered.get(&(actor.clone(), index)) else {
                    break;
                };
                required.push((*required.last().expect("zero prefix")).max(*position));
            }
            prefixes.insert(actor.clone(), (base, required));
        }
        let reached =
            self.query_timeline(&cut)?
                .into_iter()
                .filter_map(|(_, point)| {
                    let required =
                        point
                            .cut()
                            .components()
                            .try_fold(0, |maximum, (actor, index)| {
                                let (base, prefix) = prefixes.get(actor)?;
                                if index.get() <= *base {
                                    return Some(maximum);
                                }
                                prefix
                                    .get(usize::try_from(index.get() - base).ok()?)
                                    .map(|position| maximum.max(*position))
                            })?;
                    Some(
                        crate::daemon::replay::replay_wire_cut(self.project(), point.cut())
                            .and_then(|wire| {
                                let value = wire
                                    .to_value()
                                    .map_err(|error| format!("reached cut: {error:?}"))?;
                                Value::object([
                                    ("revision_epoch", Value::UInt(point.revision().get())),
                                    ("cut", value),
                                ])
                                .map(|value| (required, value))
                                .map_err(|error| format!("reached target: {error:?}"))
                            }),
                    )
                })
                .collect::<Result<Vec<_>, String>>()?;
        let mut snapshot = ProjectionSnapshot::recorded(anchor, Vec::new(), reached);
        snapshot.records_tail = Some(Box::new(ArrivalPageTail {
            approvals: self.approval_owner.clone(),
            store: self.store.clone(),
            positions: rows
                .into_iter()
                .map(|(at, role)| (at, PageReading::Arrival(role))),
        }));
        snapshot.cut = Some(cut.cut);
        snapshot.folded_from = cut.folded_from;
        Ok(snapshot)
    }
}

struct TimelineEpoch {
    revision: RevisionEpochId,
    activation: Option<(usize, circular_runtime::LogCut)>,
    counted: BTreeMap<ActorId, u64>,
    groups: Vec<(usize, Vec<(ActorId, u64)>)>,
}

struct TimelinePoints {
    epochs: std::vec::IntoIter<TimelineEpoch>,
    current: Option<TimelineEpoch>,
    group: usize,
}

impl TimelinePoints {
    fn new(epochs: Vec<TimelineEpoch>) -> Self {
        Self {
            epochs: epochs.into_iter(),
            current: None,
            group: 0,
        }
    }
}

impl Iterator for TimelinePoints {
    type Item = (usize, ServerReplayCheckpoint);
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            let Some(epoch) = self.current.as_mut() else {
                let mut epoch = self.epochs.next()?;
                self.group = 0;
                let activation = epoch.activation.take();
                let revision = epoch.revision;
                self.current = Some(epoch);
                if let Some((position, cut)) = activation {
                    return Some((position, ServerReplayCheckpoint { revision, cut }));
                }
                continue;
            };
            let Some((position, advanced)) = epoch.groups.get(self.group) else {
                self.current = None;
                continue;
            };
            self.group += 1;
            for (actor, n) in advanced {
                epoch.counted.insert(actor.clone(), *n);
            }
            return Some((
                *position,
                ServerReplayCheckpoint {
                    revision: epoch.revision,
                    cut: circular_runtime::LogCut::new(
                        epoch
                            .counted
                            .iter()
                            .map(|(actor, n)| (actor.clone(), ArrivalIndex::new(*n))),
                    ),
                },
            ));
        }
    }
}

impl ServerRead {
    fn query_timeline(
        &self,
        cut: &QueryCut,
    ) -> Result<Vec<(usize, ServerReplayCheckpoint)>, String> {
        Ok(TimelinePoints::new(self.timeline_epochs(cut)?).collect())
    }

    pub(super) fn revision_positions(&self) -> Result<Vec<(RevisionEpochId, usize)>, String> {
        crate::kernel::edit::question_positions(&self.store)
    }

    fn epoch_positions(
        revisions: &[(RevisionEpochId, usize)],
        index: usize,
    ) -> (usize, Option<usize>) {
        (
            revisions[index].1,
            revisions.get(index + 1).map(|(_, position)| *position),
        )
    }

    fn arrivals_before(
        &self,
        actor: &ActorId,
        recorded: u64,
        position: usize,
    ) -> Result<u64, String> {
        ordinals_before(
            |ordinal| self.store.first_arrival_position(actor, ordinal),
            recorded,
            position,
        )
    }

    pub(crate) fn replay_checkpoint_at(
        &self,
        revision: RevisionEpochId,
        cut: circular_runtime::LogCut,
    ) -> Result<circular_runtime::LogCut, String> {
        let revisions = self.revision_positions()?;
        let index = revisions
            .iter()
            .position(|(recorded, _)| *recorded == revision)
            .ok_or_else(|| format!("unknown revision epoch {}", revision.get()))?;
        let (opened, closed) = Self::epoch_positions(&revisions, index);
        let recorded: BTreeMap<ActorId, u64> = self
            .store
            .arrival_coordinate_bounds()?
            .into_iter()
            .filter(|(actor, _)| matches!(actor, ActorId::Scoped { .. }))
            .collect();
        for (actor, at) in cut.components() {
            if at.get() > recorded.get(actor).copied().unwrap_or(0) {
                return Err(format!(
                    "revision replay target is invalid: actor `{actor}` at {} is beyond this stream's recorded arrivals",
                    at.get()
                ));
            }
        }
        for (actor, &end) in &recorded {
            let at = cut.get(actor).map_or(0, ArrivalIndex::get);
            let start = self.arrivals_before(actor, end, opened)?;
            let finish = match closed {
                Some(closed) => self.arrivals_before(actor, end, closed)?,
                None => end,
            };
            if at < start || at > finish {
                return Err(format!(
                    "revision replay target is invalid: actor `{actor}` at {at} is outside revision {}, which spans {start} to {finish}",
                    revision.get()
                ));
            }
        }
        Ok(cut)
    }

    fn timeline_epochs(&self, cut: &QueryCut) -> Result<Vec<TimelineEpoch>, String> {
        let mut arrivals: BTreeMap<ActorId, Vec<(u64, RecordedInstant, usize)>> = BTreeMap::new();
        for actor in cut.through.keys() {
            let ActorId::Scoped {
                local: circular_plan::LocalKey::Named(_),
                ..
            } = actor
            else {
                continue;
            };
            let mut column = Vec::new();
            for position in self
                .store
                .arrival_positions_since(actor, cut.from.get(actor).copied().unwrap_or(0))?
            {
                if let Some(arrival) =
                    crate::daemon::record_rows::arrival_envelope(&self.store.record_row(position)?)?
                {
                    column.push((arrival.index, arrival.observed_at, position));
                }
            }
            arrivals.insert(actor.clone(), column);
        }
        let revisions = self.revision_positions()?;
        let mut planned = Vec::new();
        for (epoch_index, (revision, _)) in revisions.iter().enumerate() {
            let (opened, closed) = Self::epoch_positions(&revisions, epoch_index);
            let mut counted = BTreeMap::new();
            let mut ordered = Vec::new();
            let mut activation_cut = BTreeMap::new();
            for (actor, column) in &arrivals {
                let recorded = cut.through[actor];
                let start = self.arrivals_before(actor, recorded, opened)?;
                let end = match closed {
                    Some(closed) => self.arrivals_before(actor, recorded, closed)?,
                    None => recorded,
                };
                if start > 0 {
                    activation_cut.insert(actor.clone(), start);
                }
                let from = start
                    .max(cut.from.get(actor).copied().unwrap_or(0))
                    .min(end);
                if activation_cut.contains_key(actor) || from > 0 {
                    counted.insert(actor.clone(), from);
                }
                let lower = column.partition_point(|(index, _, _)| *index < from);
                for &(index, instant, position) in &column[lower..] {
                    if index >= end {
                        break;
                    }
                    ordered.push((instant, actor.clone(), index, position));
                }
            }
            let activation = if cut.from.is_empty()
                || activation_cut
                    .iter()
                    .any(|(actor, index)| *index > cut.from.get(actor).copied().unwrap_or(0))
            {
                Some((
                    opened,
                    circular_runtime::LogCut::new(
                        activation_cut
                            .iter()
                            .map(|(actor, index)| (actor.clone(), ArrivalIndex::new(*index))),
                    ),
                ))
            } else {
                None
            };
            ordered.sort_by(|a, b| (&a.0, &a.1, a.2).cmp(&(&b.0, &b.1, b.2)));
            let mut prefixes = counted
                .iter()
                .map(|(actor, from)| (actor.clone(), ObservedPrefix::from(*from)))
                .collect::<BTreeMap<_, _>>();
            let mut groups = Vec::new();
            let mut index = 0;
            while index < ordered.len() {
                let instant = ordered[index].0;
                let mut position = ordered[index].3;
                let mut advanced = BTreeMap::new();
                while index < ordered.len() && ordered[index].0 == instant {
                    let (_, actor, ordinal, source) = &ordered[index];
                    let prefix = prefixes
                        .entry(actor.clone())
                        .or_insert_with(|| ObservedPrefix::from(0));
                    if prefix.observe(*ordinal) {
                        advanced.insert(actor.clone(), prefix.len());
                    }
                    position = *source;
                    index += 1;
                }
                if !advanced.is_empty() {
                    groups.push((position, advanced.into_iter().collect()));
                }
            }
            planned.push(TimelineEpoch {
                revision: *revision,
                activation,
                counted,
                groups,
            });
        }
        Ok(planned)
    }
}

