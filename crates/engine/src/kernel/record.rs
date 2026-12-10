
use circular_core::{ArrivalIndex, Hlc, RevisionEpochId, Sequence, Stamp, StampIssuer, Tick};
use circular_plan::{ActorId, NamedActorId};
use circular_store::{BoundaryFact, BoundaryKey, ClassKey, ProductStore, Record};
use std::collections::BTreeMap;

#[derive(Debug)]
pub(crate) enum IssueError {
    Exhausted,
    NotEventProducer,
    Stamp(circular_core::StampIssueError),
}

impl IssueError {
    pub(crate) fn detail(&self) -> circular_actors::FailureDetail {
        let code = match self {
            Self::Exhausted => "issue.exhausted",
            Self::NotEventProducer => "issue.not_event_producer",
            Self::Stamp(circular_core::StampIssueError::LogicalCounterExhausted { .. }) => {
                "issue.stamp_logical_counter_exhausted"
            }
            Self::Stamp(circular_core::StampIssueError::SequenceDidNotIncrease { .. }) => {
                "issue.stamp_sequence_did_not_increase"
            }
        };
        circular_actors::FailureDetail::new(code, None)
    }
}

impl std::fmt::Display for IssueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Exhausted => f.write_str("coordinate sequence exhausted"),
            Self::NotEventProducer => f.write_str("the actor is not an event producer"),
            Self::Stamp(error) => write!(f, "{error}"),
        }
    }
}

pub(crate) fn owner(record: &Record<ProductStore>) -> &ActorId {
    match record.header().key() {
        ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) => actor,
        _ => record.header().at().producer(),
    }
}

#[derive(Clone, Debug)]
pub(crate) struct LifeStart {
    index: ArrivalIndex,
    at: Stamp<ActorId>,
}

impl LifeStart {
    pub(crate) fn of(record: &Record<ProductStore>) -> Option<(&ActorId, Self)> {
        let (Record::Boundary(boundary), ClassKey::Boundary(BoundaryKey::Arrival { actor, .. })) =
            (record, record.header().key())
        else {
            return None;
        };
        let BoundaryFact::Arrival {
            inlet: Some(inlet),
            body,
            arrival_index,
            ..
        } = boundary.fact()
        else {
            return None;
        };
        if !super::actor::is_lifecycle(inlet) {
            return None;
        }
        let value = crate::recorded::RecordedPayload::journal_value(body.payload()?).ok()?;
        matches!(
            super::turn::lifecycle(inlet, &value),
            Ok(Some(super::actor::Life::Activate))
        )
        .then(|| {
            (
                actor,
                Self {
                    index: *arrival_index,
                    at: record.header().at().clone(),
                },
            )
        })
    }

    pub(crate) fn from_parts(index: ArrivalIndex, at: Stamp<ActorId>) -> Self {
        Self { index, at }
    }

    pub(crate) const fn at(&self) -> &Stamp<ActorId> {
        &self.at
    }

    pub(crate) const fn index(&self) -> ArrivalIndex {
        self.index
    }

    pub(crate) fn revision(&self) -> circular_core::RevisionEpochId {
        self.at.revision()
    }

    pub(crate) fn holds(&self, at: &Stamp<ActorId>) -> bool {
        at.hlc() >= self.at.hlc()
    }
}

#[derive(Clone, Default)]
pub(crate) struct LifeStarts(BTreeMap<ActorId, BTreeMap<ArrivalIndex, LifeStart>>);

impl LifeStarts {
    pub(crate) fn columns(
        &self,
    ) -> impl Iterator<Item = (&ActorId, impl DoubleEndedIterator<Item = &LifeStart>)> {
        self.0
            .iter()
            .map(|(actor, starts)| (actor, starts.values()))
    }

    pub(crate) fn entries(&self) -> impl Iterator<Item = (&ActorId, &LifeStart)> {
        self.columns()
            .flat_map(|(actor, starts)| starts.map(move |start| (actor, start)))
    }

    pub(crate) fn from_entries(entries: Vec<(ActorId, LifeStart)>) -> Self {
        let mut map = BTreeMap::<ActorId, BTreeMap<ArrivalIndex, LifeStart>>::new();
        for (actor, start) in entries {
            map.entry(actor).or_default().insert(start.index, start);
        }
        Self(map)
    }

    pub(crate) fn merge(&mut self, other: &Self) {
        for (actor, starts) in &other.0 {
            let target = self.0.entry(actor.clone()).or_default();
            for (&index, start) in starts {
                target.insert(index, start.clone());
            }
        }
    }

    pub(crate) fn retain(&mut self, record: &Record<ProductStore>) {
        let Some((actor, start)) = LifeStart::of(record) else {
            return;
        };
        self.0
            .entry(actor.clone())
            .or_default()
            .insert(start.index, start);
    }

    pub(crate) fn of<'a>(records: impl IntoIterator<Item = &'a Record<ProductStore>>) -> Self {
        let mut starts = Self::default();
        for record in records {
            starts.retain(record);
        }
        starts
    }

    pub(crate) fn get(&self, actor: &ActorId) -> Option<&LifeStart> {
        self.0.get(actor)?.values().next_back()
    }

    pub(crate) fn holds(&self, actor: &ActorId, at: &Stamp<ActorId>) -> bool {
        self.get(actor).is_none_or(|start| start.holds(at))
    }

    pub(crate) fn emitted<'a>(
        &self,
        stamps: impl IntoIterator<Item = &'a Stamp<ActorId>>,
    ) -> BTreeMap<ActorId, Emitted> {
        let mut emitted = BTreeMap::<ActorId, Emitted>::new();
        for at in stamps {
            if self.holds(at.producer(), at) {
                continue;
            }
            emitted.entry(at.producer().clone()).or_default().retain(at);
        }
        emitted
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Emitted {
    last: Option<Sequence>,
    own: Option<Hlc>,
}

impl Emitted {
    pub(crate) const fn from_parts(last: Option<Sequence>, own: Option<Hlc>) -> Self {
        Self { last, own }
    }

    pub(crate) const fn parts(&self) -> (Option<Sequence>, Option<Hlc>) {
        (self.last, self.own)
    }

    pub(crate) fn retain_parts(&mut self, last: Option<Sequence>, own: Option<Hlc>) {
        if let Some(last) = last {
            self.last = self.last.max(Some(last));
        }
        if let Some(own) = own {
            self.own = self.own.max(Some(own));
        }
    }

    pub(crate) fn retain_stamp(&mut self, at: &Stamp<ActorId>) {
        self.retain(at);
    }

    fn retain(&mut self, at: &Stamp<ActorId>) {
        self.last = self.last.max(Some(at.sequence()));
        self.own = self.own.max(Some(at.hlc()));
    }
}

#[derive(Clone)]
pub(crate) struct Issuer {
    actor: ActorId,
    stamps: StampIssuer<ActorId>,
    emissions: StampIssuer<ActorId>,
    next: ArrivalIndex,
}

impl Issuer {
    pub(crate) fn new(actor: impl Into<ActorId>) -> Self {
        Self {
            actor: actor.into(),
            stamps: StampIssuer::new(),
            emissions: StampIssuer::new(),
            next: ArrivalIndex::FIRST,
        }
    }

    pub(crate) fn retain(&mut self, record: &Record<ProductStore>) -> Result<(), String> {
        let at = record.header().at();
        if let Record::Boundary(boundary) = record {
            match boundary.fact() {
                BoundaryFact::Arrival { arrival_index, .. } => {
                    self.observe(at);
                    self.next = self
                        .next
                        .max(arrival_index.next().ok_or("arrival index exhausted")?);
                }
                BoundaryFact::EmissionBody { .. } => {
                    self.resume_emissions(Some(at.sequence()), Some(at.hlc()));
                }
                _ => {}
            }
        }
        let arrival = matches!(record, Record::Boundary(boundary)
            if matches!(boundary.fact(), BoundaryFact::Arrival { .. }));
        if (matches!(self.actor, ActorId::System(_)) && !arrival)
            || matches!(record, Record::Observation(_))
        {
            self.stamps
                .retain_issued(Some(at.hlc()), &self.actor, Some(at.sequence()));
        }
        Ok(())
    }

    pub(crate) fn replaying(mut self, before: &Emitted) -> Self {
        self.emissions = StampIssuer::new();
        self.resume_emissions(before.last, before.own);
        self
    }

    pub(crate) fn begin_life(&mut self) {
        self.stamps
            .retain_issued(self.emissions.own(), &self.actor, None);
    }

    fn named(&self) -> Result<NamedActorId, IssueError> {
        match &self.actor {
            ActorId::Scoped {
                scope,
                local: circular_plan::LocalKey::Named(name),
            } => Ok(NamedActorId::new(scope.clone(), name.clone())),
            _ => Err(IssueError::NotEventProducer),
        }
    }

    pub(crate) const fn next_index(&self) -> ArrivalIndex {
        self.next
    }

    pub(crate) fn arrival<'a>(
        &mut self,
        sample: Tick,
        parents: impl IntoIterator<Item = &'a Stamp<ActorId>>,
        revision: RevisionEpochId,
    ) -> Result<(ArrivalIndex, Stamp<ActorId>), IssueError> {
        let index = self.next;
        let sequence = Sequence::new(index.get()).map_err(|_| IssueError::Exhausted)?;
        let at = match &self.actor {
            ActorId::System(_) => self
                .stamps
                .issue_system_arrival(sample, self.actor.clone(), sequence, parents, revision)
                .ok_or(IssueError::NotEventProducer)?,
            _ => self
                .stamps
                .issue_arrival(sample, self.named()?, sequence, parents, revision),
        }
        .map_err(IssueError::Stamp)?;
        Ok((index, at))
    }

    pub(crate) fn recorded(&mut self, index: ArrivalIndex) -> Result<(), IssueError> {
        self.next = index.next().ok_or(IssueError::Exhausted)?;
        Ok(())
    }

    pub(crate) fn observe(&mut self, recorded: &Stamp<ActorId>) {
        self.stamps.retain_recorded(recorded, false);
    }

    pub(crate) fn resume_at(&mut self, next: ArrivalIndex) {
        self.next = next;
    }

    pub(crate) fn emissions(&self) -> (Option<Sequence>, Option<Hlc>) {
        (
            self.emissions.last_sequence(&self.actor),
            self.emissions.own(),
        )
    }

    pub(crate) fn resume_emissions(&mut self, last: Option<Sequence>, own: Option<Hlc>) {
        self.emissions.retain_issued(own, &self.actor, last);
    }

    pub(crate) fn snapshot_parts(
        &self,
    ) -> (
        Option<Hlc>,
        Option<Sequence>,
        Option<Hlc>,
        Option<Sequence>,
        ArrivalIndex,
    ) {
        (
            self.stamps.own(),
            self.stamps.last_sequence(&self.actor),
            self.emissions.own(),
            self.emissions.last_sequence(&self.actor),
            self.next,
        )
    }

    pub(crate) fn from_snapshot_parts(
        actor: ActorId,
        stamp_own: Option<Hlc>,
        stamp_last: Option<Sequence>,
        emission_own: Option<Hlc>,
        emission_last: Option<Sequence>,
        next: ArrivalIndex,
    ) -> Self {
        let mut issuer = Self::new(actor);
        issuer
            .stamps
            .retain_issued(stamp_own, &issuer.actor, stamp_last);
        issuer
            .emissions
            .retain_issued(emission_own, &issuer.actor, emission_last);
        issuer.next = next;
        issuer
    }

    pub(crate) fn observation(
        &mut self,
        now: Tick,
        revision: RevisionEpochId,
    ) -> Result<Stamp<ActorId>, IssueError> {
        let producer = self.actor.clone();
        let sequence = match self.stamps.last_sequence(&producer) {
            Some(last) => last
                .get()
                .checked_add(1)
                .and_then(|next| Sequence::new(next).ok())
                .ok_or(IssueError::Exhausted)?,
            None => Sequence::FIRST,
        };
        match &self.actor {
            ActorId::System(_) => self
                .stamps
                .issue_record(now, producer, sequence, revision)
                .ok_or(IssueError::NotEventProducer)?,
            _ => self
                .stamps
                .issue(now, self.named()?, sequence, [], revision),
        }
        .map_err(IssueError::Stamp)
    }

    pub(crate) fn emission_revision(
        &self,
        input: &Stamp<ActorId>,
        cause: &Stamp<ActorId>,
        current: RevisionEpochId,
    ) -> RevisionEpochId {
        circular_core::inherited_revision([cause, input], current)
    }

    pub(crate) fn emission(
        &mut self,
        input: &Stamp<ActorId>,
        cause: &Stamp<ActorId>,
        revision: RevisionEpochId,
    ) -> Result<Stamp<ActorId>, IssueError> {
        let producer = self.actor.clone();
        let sequence = match self.emissions.last_sequence(&producer) {
            Some(last) => last
                .get()
                .checked_add(1)
                .and_then(|next| Sequence::new(next).ok())
                .ok_or(IssueError::Exhausted)?,
            None => Sequence::FIRST,
        };
        self.emissions
            .issue(
                input.physical_time(),
                self.named()?,
                sequence,
                [cause, input],
                revision,
            )
            .map_err(IssueError::Stamp)
    }
}

