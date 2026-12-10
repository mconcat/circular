
use super::share::InletWire;
use super::{Delivery, ProductEvent};
use circular_core::{ArrivalIndex, RecordedInstant, RevisionEpochId, Stamp, Tick, Value};
use circular_plan::{ActorId, Delivery as Policy, EdgeId, PortId, Shed};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Clone)]
pub(crate) struct Recorded {
    pub(crate) index: ArrivalIndex,
    pub(crate) at: Stamp<ActorId>,
    pub(crate) observed_at: RecordedInstant,
    pub(crate) route: Option<EdgeId>,
    pub(crate) origin: super::turn::InputOrigin,
    pub(crate) inlet: PortId,
    pub(crate) revision: RevisionEpochId,
    pub(crate) event: ProductEvent,
    /// Producer bytes retained only for forwarding a recorded wire to a cell.
    pub(crate) emission_body: Option<circular_core::EncodedPayload>,
    pub(crate) result: circular_runtime::EnvelopeResult,
    pub(crate) outcome: Option<Box<circular_runtime::EffectOutcome<circular_runtime::EffectId>>>,
}

pub(crate) fn received(origin: &super::turn::InputOrigin) -> bool {
    use circular_runtime::ArrivalOrigin::{
        Capability, EdgeDelivery, EffectOutcome, ExternalInject, TimerFire,
    };
    match origin {
        EdgeDelivery {
            edge: EdgeId::Declared { .. },
            ..
        }
        | ExternalInject { .. } => true,
        EdgeDelivery {
            edge: EdgeId::Outcome { .. } | EdgeId::ConfigReference { .. },
            ..
        }
        | TimerFire { .. }
        | EffectOutcome { .. }
        | Capability { .. } => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EdgeDepth {
    pub(crate) edge: EdgeId,
    pub(crate) depth: usize,
    pub(crate) queued: usize,
    pub(crate) capacity: usize,
}

pub(crate) struct WireQuestion {
    pub(crate) index: ArrivalIndex,
    pub(crate) wire: Option<(EdgeId, RevisionEpochId)>,
}

enum PendingState {
    Held(Option<Tick>),
    Ready,
}

struct Pending {
    delivery: Delivery,
    state: PendingState,
    admitted: bool,
}

pub(crate) enum Received {
    Admitted,
    Held,
    Shed(Box<Delivery>),
    Unknown(Box<Delivery>),
}

#[derive(Default)]
struct InletEdge {
    revisions: BTreeMap<RevisionEpochId, InletWire>,
    last_arrival: Option<ArrivalIndex>,
}

#[derive(Clone)]
pub(crate) struct LatestReceived {
    pub(crate) passed: Option<ArrivalIndex>,
    pub(crate) edge_arrivals: Vec<(EdgeId, ArrivalIndex)>,
}

impl LatestReceived {
    pub(crate) fn edge_arrivals_value(&self) -> Value {
        Value::Array(
            self.edge_arrivals
                .iter()
                .map(|(edge, index)| {
                    Value::array([
                        circular_store::edge_value(edge).expect("a declared edge has its carrier"),
                        Value::UInt(index.get()),
                    ])
                })
                .collect(),
        )
    }
}

pub(crate) struct Inlets {
    minted_revision: Option<RevisionEpochId>,
    latest_revision: Option<RevisionEpochId>,
    installed_revisions: BTreeSet<RevisionEpochId>,
    pub(crate) latest_received: Option<ArrivalIndex>,
    pub(crate) cell_activations: Vec<(ArrivalIndex, RevisionEpochId)>,
    wires: BTreeMap<EdgeId, InletEdge>,
    pending: VecDeque<Pending>,
    mailbox: VecDeque<Recorded>,
    mailbox_capacity: usize,
    occupied: BTreeMap<EdgeId, usize>,
}

fn matches_declaration(edge: &EdgeId, declaration: &EdgeId) -> bool {
    edge == declaration
        || matches!(edge, EdgeId::ConfigReference { .. })
            && edge.reference_declaration() == *declaration
}

impl Inlets {
    pub(crate) fn new(mailbox_capacity: usize) -> Self {
        Self {
            minted_revision: None,
            latest_revision: None,
            installed_revisions: BTreeSet::new(),
            latest_received: None,
            cell_activations: Vec::new(),
            wires: BTreeMap::new(),
            pending: VecDeque::new(),
            mailbox: VecDeque::new(),
            mailbox_capacity,
            occupied: BTreeMap::new(),
        }
    }

    pub(crate) fn cell_revision(&mut self, revision: RevisionEpochId) {
        self.minted_revision = Some(revision);
    }

    pub(crate) fn begin_life(
        &mut self,
        life: &super::actor::Life,
        index: ArrivalIndex,
        revision: RevisionEpochId,
    ) {
        if matches!(life, super::actor::Life::Activate) {
            self.latest_received = None;
            for wire in self.wires.values_mut() {
                wire.last_arrival = None;
            }
            self.cell_activations.clear();
            if self.minted_revision.is_some() {
                self.minted_revision = Some(revision);
                self.cell_activations.push((index, revision));
            }
        }
    }

    pub(crate) fn install(
        &mut self,
        revision: RevisionEpochId,
        wires: &BTreeMap<EdgeId, InletWire>,
    ) {
        self.latest_revision = Some(
            self.latest_revision
                .map_or(revision, |latest| latest.max(revision)),
        );
        self.installed_revisions.insert(revision);
        for (edge, wire) in wires {
            self.wires
                .entry(edge.clone())
                .or_default()
                .revisions
                .insert(revision, wire.clone());
        }
    }

    pub(crate) fn config_ready(&self, delivery: &Delivery, turn_revision: RevisionEpochId) -> bool {
        if delivery.inlet.as_str() != "_config" {
            return true;
        }
        let EdgeId::ConfigReference { .. } = &delivery.edge else {
            return true;
        };
        let Some(entry) = self.wires.get(&delivery.edge.reference_declaration()) else {
            return true;
        };
        let target = self
            .current_cell_revision()
            .map_or(turn_revision, |minted| turn_revision.max(minted));
        let active_now = self
            .installed_revisions
            .range(..=target)
            .next_back()
            .is_some_and(|at| entry.revisions.contains_key(at));
        let pending_future = entry
            .revisions
            .range((
                std::ops::Bound::Excluded(target),
                std::ops::Bound::Unbounded,
            ))
            .next()
            .is_some();
        active_now || !pending_future
    }

    pub(crate) fn wire(&self, edge: &EdgeId, revision: RevisionEpochId) -> Option<&InletWire> {
        self.wire_of(edge, revision, self.current_cell_revision())
    }

    fn current_cell_revision(&self) -> Option<RevisionEpochId> {
        self.cell_activations
            .last()
            .map(|(_, revision)| *revision)
            .or(self.minted_revision)
    }

    pub(crate) fn asked_wire(
        &self,
        question: &WireQuestion,
    ) -> Result<Option<&InletWire>, &'static str> {
        let missing = "arrival has no inlet wire";
        let life = if self.minted_revision.is_some() {
            let end = self
                .cell_activations
                .partition_point(|(start, _)| *start <= question.index);
            Some(self.cell_activations[..end].last().ok_or(missing)?.1)
        } else {
            None
        };
        question
            .wire
            .as_ref()
            .map(|(edge, revision)| self.wire_of(edge, *revision, life).ok_or(missing))
            .transpose()
    }

    fn wire_of(
        &self,
        edge: &EdgeId,
        revision: RevisionEpochId,
        life: Option<RevisionEpochId>,
    ) -> Option<&InletWire> {
        if matches!(edge, EdgeId::ConfigReference { .. }) {
            return self
                .wires
                .get(&edge.reference_declaration())?
                .revisions
                .last_key_value()
                .map(|(_, wire)| wire);
        }
        let wires = &self.wires.get(edge)?.revisions;
        let target = life.map_or(revision, |minted| revision.max(minted));
        wires.range(..=target).next_back().map(|(_, wire)| wire)
    }

    fn policy(&self, delivery: &Delivery) -> Option<&InletWire> {
        self.wire(&delivery.edge, delivery.event.stamp().revision())
    }

    pub(crate) fn receive(
        &mut self,
        delivery: Delivery,
        now: Tick,
        ticks_per_second: u32,
    ) -> Received {
        let Some(wire) = self.policy(&delivery).cloned() else {
            return Received::Unknown(Box::new(delivery));
        };
        if let Policy::BestEffort { on_full } = wire.shape.policy.delivery {
            let capacity = wire.shape.policy.effective_capacity();
            let edge = delivery.edge.reference_declaration();
            let occupied = self.occupied.get(&edge).copied().unwrap_or(0);
            if occupied >= capacity {
                match on_full {
                    Shed::DropNewest => return Received::Shed(Box::new(delivery)),
                    Shed::DropOldest => {
                        if let Some(oldest) = self.take_oldest(&edge) {
                            self.admit(delivery, &wire, now, ticks_per_second);
                            return Received::Shed(Box::new(oldest));
                        }
                        return Received::Shed(Box::new(delivery));
                    }
                }
            }
            *self.occupied.entry(edge).or_default() += 1;
        }
        self.admit(delivery, &wire, now, ticks_per_second)
    }

    fn admit(
        &mut self,
        delivery: Delivery,
        wire: &InletWire,
        now: Tick,
        ticks_per_second: u32,
    ) -> Received {
        let delay = wire.shape.delay;
        let (state, received) = if delay.is_zero() {
            (PendingState::Ready, Received::Admitted)
        } else {
            let ticks = delay_ticks(delay.numerator(), delay.denominator(), ticks_per_second);
            let until = Tick::new(now.get().saturating_add(ticks));
            (PendingState::Held(Some(until)), Received::Held)
        };
        self.pending.push_back(Pending {
            delivery,
            state,
            admitted: false,
        });
        received
    }

    fn take_oldest(&mut self, edge: &EdgeId) -> Option<Delivery> {
        let position = self
            .pending
            .iter()
            .position(|entry| {
                matches_declaration(&entry.delivery.edge, edge)
                    && matches!(entry.state, PendingState::Held(_))
            })
            .or_else(|| {
                self.pending
                    .iter()
                    .position(|entry| matches_declaration(&entry.delivery.edge, edge))
            })?;
        self.pending.remove(position).map(|entry| entry.delivery)
    }

    pub(crate) fn release(
        &mut self,
        now: Tick,
        turn_revision: RevisionEpochId,
        open: impl Fn(&Delivery) -> bool,
    ) {
        let mut ready_indices = Vec::new();
        for (idx, entry) in self.pending.iter().enumerate() {
            if let PendingState::Held(until) = entry.state
                && until.is_none_or(|tick| tick <= now)
                && self.config_ready(&entry.delivery, turn_revision)
                && open(&entry.delivery)
            {
                ready_indices.push(idx);
            }
        }
        for entry in &mut self.pending {
            if let PendingState::Held(until) = &mut entry.state
                && until.is_none_or(|tick| tick <= now)
            {
                *until = None;
            }
        }
        for idx in ready_indices {
            self.pending[idx].state = PendingState::Ready;
        }
    }

    pub(crate) fn admit_last(&mut self) -> Option<&Delivery> {
        let entry = self.pending.back_mut()?;
        entry.admitted = true;
        Some(&entry.delivery)
    }

    pub(crate) fn admit_unrecorded(&mut self, stopping: bool, mut admit: impl FnMut(&Delivery)) {
        for entry in &mut self.pending {
            if !entry.admitted && (stopping || matches!(entry.state, PendingState::Held(_))) {
                admit(&entry.delivery);
                entry.admitted = true;
            }
        }
    }

    pub(crate) fn drain_unrecorded(&mut self) -> Vec<Delivery> {
        self.pending.drain(..).map(|entry| entry.delivery).collect()
    }

    pub(crate) fn drain_unadmitted(&mut self) -> Vec<Delivery> {
        let mut unadmitted = Vec::new();
        for entry in std::mem::take(&mut self.pending) {
            if entry.admitted {
                self.pending.push_back(entry);
            } else {
                unadmitted.push(entry.delivery);
            }
        }
        unadmitted
    }

    pub(crate) fn rehold(&mut self, delivery: Delivery, until: Option<Tick>) {
        if let Some(wire) = self.wire(&delivery.edge, delivery.event.stamp().revision())
            && !super::share::holds_back(&wire.shape.policy)
        {
            *self
                .occupied
                .entry(delivery.edge.reference_declaration())
                .or_default() += 1;
        }
        self.pending.push_back(Pending {
            delivery,
            state: PendingState::Held(until),
            admitted: true,
        });
    }

    pub(crate) fn delay_of(&self, delivery: &Delivery, ticks_per_second: u32) -> Option<u64> {
        let delay = self
            .wire(&delivery.edge, delivery.event.stamp().revision())?
            .shape
            .delay;
        Some(delay_ticks(
            delay.numerator(),
            delay.denominator(),
            ticks_per_second,
        ))
    }

    pub(crate) fn pressure(&self, edge: &EdgeId) -> Option<(usize, usize)> {
        let edge = edge.reference_declaration();
        let wire = self
            .wires
            .get(&edge)
            .and_then(|wire| wire.revisions.values().next_back())?;
        let capacity = wire.shape.policy.effective_capacity();
        Some((self.unrecorded(&edge), capacity))
    }

    fn unrecorded(&self, edge: &EdgeId) -> usize {
        self.pending
            .iter()
            .filter(|entry| matches_declaration(&entry.delivery.edge, edge))
            .count()
    }

    pub(crate) fn depths(&self) -> Vec<EdgeDepth> {
        let current = self.latest_revision.or_else(|| {
            self.wires
                .values()
                .filter_map(|wire| wire.revisions.keys().next_back().copied())
                .max()
        });
        self.wires
            .iter()
            .filter_map(|(edge, entry)| {
                let revisions = &entry.revisions;
                let wire = revisions.values().next_back()?;
                let depth = self.unrecorded(edge);
                let queued = self
                    .mailbox
                    .iter()
                    .filter(|arrival| {
                        arrival
                            .route
                            .as_ref()
                            .is_some_and(|route| matches_declaration(route, edge))
                    })
                    .count();
                let standing = current.is_some_and(|revision| revisions.contains_key(&revision));
                (standing || depth > 0 || queued > 0).then(|| EdgeDepth {
                    edge: edge.clone(),
                    depth,
                    queued,
                    capacity: wire.shape.policy.effective_capacity(),
                })
            })
            .collect()
    }

    pub(crate) fn next_release(&self) -> Option<Tick> {
        self.pending
            .iter()
            .filter_map(|entry| match entry.state {
                PendingState::Held(until) => until,
                PendingState::Ready => None,
            })
            .min()
    }

    pub(crate) fn next_to_record(
        &mut self,
        turn_revision: RevisionEpochId,
        open: impl Fn(&Delivery) -> bool,
    ) -> Option<Delivery> {
        if self.full() {
            return None;
        }
        let mut chosen = None;
        let mut to_hold = Vec::new();
        for (idx, entry) in self.pending.iter().enumerate() {
            if matches!(entry.state, PendingState::Held(Some(_))) {
                continue;
            }
            if self.config_ready(&entry.delivery, turn_revision) && open(&entry.delivery) {
                chosen = Some(idx);
                break;
            }
            to_hold.push(idx);
        }
        for idx in to_hold {
            self.pending[idx].state = PendingState::Held(None);
        }
        self.pending.remove(chosen?).map(|entry| entry.delivery)
    }

    pub(crate) fn latest(&self) -> LatestReceived {
        LatestReceived {
            passed: self.latest_received,
            edge_arrivals: self
                .wires
                .iter()
                .filter_map(|(edge, wire)| wire.last_arrival.map(|index| (edge.clone(), index)))
                .collect(),
        }
    }

    pub(crate) fn restore_latest(&mut self, latest: LatestReceived) {
        self.latest_received = latest.passed;
        for (edge, index) in latest.edge_arrivals {
            self.wires.entry(edge).or_default().last_arrival = Some(index);
        }
    }

    pub(crate) fn record_edge_arrival(&mut self, arrival: &Recorded) {
        if let Some(edge @ EdgeId::Declared { .. }) = &arrival.route {
            self.wires.entry(edge.clone()).or_default().last_arrival = Some(arrival.index);
        }
    }

    pub(crate) fn recorded(&mut self, arrival: Recorded) {
        if let Some(edge) = &arrival.route {
            self.release_occupancy(edge);
        }
        self.mailbox.push_back(arrival);
    }

    pub(crate) fn folded(&mut self, edge: &EdgeId) {
        self.release_occupancy(edge);
    }

    fn release_occupancy(&mut self, edge: &EdgeId) {
        if let Some(count) = self.occupied.get_mut(&edge.reference_declaration()) {
            *count = count.saturating_sub(1);
        }
    }

    pub(super) fn front(&self) -> Option<&Recorded> {
        self.mailbox.front()
    }

    pub(crate) fn next_arrival(&mut self) -> Option<Recorded> {
        self.mailbox.pop_front()
    }

    pub(crate) fn first_unconsumed(&self, next: ArrivalIndex) -> ArrivalIndex {
        self.mailbox.front().map_or(next, |arrival| arrival.index)
    }

    pub(crate) fn full(&self) -> bool {
        self.mailbox.len() >= self.mailbox_capacity
    }

    pub(crate) fn has_arrival(&self) -> bool {
        !self.mailbox.is_empty()
    }

    pub(crate) fn has_unconsumed_outcome(&self) -> bool {
        self.mailbox.iter().any(|arrival| arrival.outcome.is_some())
    }

    pub(crate) fn has_queued_reopen(&self) -> bool {
        self.mailbox.iter().any(|arrival| {
            matches!(
                super::turn::lifecycle(&arrival.inlet, arrival.event.payload().value()),
                Ok(Some(super::actor::Life::Reopen))
            )
        })
    }

    pub(crate) fn holds_revision(&self, owns: impl Fn(RevisionEpochId) -> bool) -> bool {
        self.pending
            .iter()
            .any(|entry| owns(entry.delivery.event.stamp().revision()))
            || self.mailbox.iter().any(|arrival| owns(arrival.revision))
    }
}

pub(crate) fn delay_ticks(numerator: u64, denominator: u64, ticks_per_second: u32) -> u64 {
    let scaled = u128::from(numerator) * u128::from(ticks_per_second);
    let denominator = u128::from(denominator);
    u64::try_from(scaled.div_ceil(denominator)).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inlet_preprocess::CompiledPreprocess;
    use crate::kernel::actor::Life;
    use crate::kernel::share::InletShape;
    use circular_core::ActorType;
    use circular_plan::{
        ActorDecl, ActorDomain, ActorFlags, Config, Delivery as PlanDelivery, Endpoint, Name,
        PositiveCapacity, ScopeId, WirePolicy,
    };
    use circular_protocol::declaration_payload::DeclaredDelay;

    fn actor(name: &str) -> circular_plan::NamedActorId {
        circular_plan::NamedActorId::new(ScopeId::root(), Name::from_normalized(name))
    }

    fn edge(from: &str, to: &str, ordinal: u16) -> EdgeId {
        EdgeId::declared(
            Endpoint::new(actor(from), PortId::try_new("event").unwrap()),
            Endpoint::new(actor(to), PortId::try_new("event").unwrap()),
            ordinal,
        )
    }

    fn inlet_wire(delay_secs: u64, declaration: &ActorDecl) -> InletWire {
        InletWire::bind(
            InletShape {
                port: PortId::try_new("event").unwrap(),
                program: CompiledPreprocess::default(),
                delay: DeclaredDelay::from_whole_seconds(delay_secs),
                policy: WirePolicy::new(
                    PlanDelivery::Lossless,
                    Some(PositiveCapacity::new(4).unwrap()),
                ),
            },
            declaration,
        )
    }

    #[test]
    fn cell_inlets_clamp_to_mint_revision_advance_on_become_and_update_standing_depths() {
        let declaration = ActorDecl::new(
            ActorDomain::new(ActorType::Tap, Config::default()),
            ActorFlags::default(),
        );
        let e1 = edge("src1", "worker", 0);
        let e2 = edge("src2", "worker", 1);
        let r = RevisionEpochId::new;

        let mut inlets = Inlets::new(8);
        inlets.cell_revision(r(5));
        inlets.install(
            r(5),
            &BTreeMap::from([(e1.clone(), inlet_wire(1, &declaration))]),
        );
        inlets.begin_life(&Life::Activate, ArrivalIndex::FIRST, r(5));

        assert_eq!(inlets.wire(&e1, r(1)).unwrap().shape.delay.numerator(), 1);
        assert_eq!(inlets.wire(&e1, r(6)).unwrap().shape.delay.numerator(), 1);

        inlets.install(
            r(8),
            &BTreeMap::from([
                (e1.clone(), inlet_wire(8, &declaration)),
                (e2.clone(), inlet_wire(2, &declaration)),
            ]),
        );
        inlets.begin_life(&Life::Become(None), ArrivalIndex::new(2), r(8));

        assert_eq!(inlets.wire(&e1, r(1)).unwrap().shape.delay.numerator(), 1);
        assert_eq!(inlets.wire(&e1, r(6)).unwrap().shape.delay.numerator(), 1);
        assert_eq!(inlets.wire(&e1, r(8)).unwrap().shape.delay.numerator(), 8);
        assert_eq!(inlets.wire(&e1, r(9)).unwrap().shape.delay.numerator(), 8);
        assert_eq!(inlets.wire(&e2, r(8)).unwrap().shape.delay.numerator(), 2);

        let asked = inlets
            .asked_wire(&WireQuestion {
                index: ArrivalIndex::new(3),
                wire: Some((e1.clone(), r(8))),
            })
            .unwrap()
            .unwrap();
        assert_eq!(asked.shape.delay.numerator(), 8);

        inlets.install(
            r(10),
            &BTreeMap::from([(e2.clone(), inlet_wire(2, &declaration))]),
        );
        inlets.begin_life(&Life::Become(None), ArrivalIndex::new(4), r(10));

        assert_eq!(inlets.wire(&e1, r(8)).unwrap().shape.delay.numerator(), 8);
        let standing: Vec<_> = inlets.depths().into_iter().map(|row| row.edge).collect();
        assert_eq!(standing, vec![e2]);
    }

    #[test]
    fn config_reference_delivery_before_become_is_held_until_turn_revision_catches_up() {
        use circular_actors::ProductPayload;
        use circular_core::{
            Causality, Emission, EncodedPayload, EventId, FieldPath, GroundShape,
            PayloadVersionTag, Sequence, Shape, Stamp, Value, admit, emit,
        };
        use circular_runtime::EnvelopeResult;
        use circular_store::StreamId;

        let declaration = ActorDecl::new(
            ActorDomain::new(ActorType::Tap, Config::default()),
            ActorFlags::default(),
        );
        let r = RevisionEpochId::new;
        let producer = actor("cfg_src");
        let consumer = actor("gate");
        let slot = FieldPath::root().key("pass");
        let from = Endpoint::new(producer.clone(), PortId::try_new("value").unwrap());
        let ref_decl = EdgeId::ConfigReference {
            from: from.clone(),
            target: consumer.clone(),
            slot: slot.clone(),
            installed: 0,
        };
        let sent_edge = EdgeId::ConfigReference {
            from,
            target: consumer,
            slot,
            installed: 7,
        };
        let config_port = PortId::try_derived("_config".to_owned()).unwrap();
        let config_wire = InletWire::bind(
            InletShape {
                port: config_port.clone(),
                program: CompiledPreprocess::default(),
                delay: DeclaredDelay::from_whole_seconds(0),
                policy: WirePolicy::new(
                    PlanDelivery::Lossless,
                    Some(PositiveCapacity::new(4).unwrap()),
                ),
            },
            &declaration,
        );
        let make_delivery = |seq: u64, rev: RevisionEpochId| -> Delivery {
            let stamp = Stamp::from_event_producer(
                Tick::new(10 + seq),
                producer.clone(),
                Sequence::new(seq).unwrap(),
                rev,
            );
            let parent = Stamp::from_event_producer(
                Tick::new(1 + seq),
                producer.clone(),
                Sequence::FIRST,
                rev,
            );
            let shape = GroundShape::try_new(Shape::Base(circular_core::BaseShape::Bool)).unwrap();
            let payload = ProductPayload::new(shape, Value::Bool(true));
            let bytes = circular_core::encode(
                payload.value(),
                circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
            )
            .unwrap();
            Delivery {
                edge: sent_edge.clone(),
                inlet: config_port.clone(),
                event: admit(
                    StreamId::new(1),
                    Emission::from_runtime(
                        emit(payload),
                        Causality::Derived(EventId::derive(StreamId::new(1), parent)),
                        None,
                    ),
                    stamp,
                )
                .unwrap(),
                encoded: EncodedPayload::new(PayloadVersionTag::FIRST, &bytes),
                result: EnvelopeResult::Ok,
                credit: None,
            }
        };

        let mut inlets = Inlets::new(8);
        inlets.install(r(2), &BTreeMap::new());
        inlets.install(r(3), &BTreeMap::from([(ref_decl.clone(), config_wire)]));

        assert!(matches!(
            inlets.receive(make_delivery(1, r(2)), Tick::new(20), 1000),
            Received::Admitted
        ));
        assert_eq!(inlets.pressure(&sent_edge), Some((1, 4)));
        assert_eq!(
            inlets.depths(),
            vec![EdgeDepth {
                edge: ref_decl.clone(),
                depth: 1,
                queued: 0,
                capacity: 4,
            }]
        );
        assert!(inlets.next_to_record(r(2), |_| true).is_none());
        inlets.release(Tick::new(25), r(2), |_| true);
        assert!(inlets.next_to_record(r(2), |_| true).is_none());

        inlets.release(Tick::new(30), r(3), |_| true);
        assert!(inlets.next_to_record(r(3), |_| true).is_some());

        let delivery = make_delivery(2, r(2));
        let admission = crate::kernel::column::Admitted {
            edge: delivery.edge.clone(),
            inlet: delivery.inlet,
            sender: delivery.event.stamp().clone(),
            parents: Box::default(),
            payload: crate::recorded::RecordedPayload::encode(delivery.event.payload()).unwrap(),
            result: delivery.result,
            observed_at: RecordedInstant::from_millis(20),
        };
        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
        let credits = BTreeMap::from([(ref_decl.clone(), semaphore.clone())]);
        let restored =
            crate::kernel::column::admitted(StreamId::new(1), &admission, &credits).unwrap();
        assert_eq!(restored.edge, sent_edge);
        assert_eq!(semaphore.available_permits(), 0);
        drop(restored);
        assert_eq!(semaphore.available_permits(), 1);

        inlets.install(r(4), &BTreeMap::new());
        assert!(matches!(
            inlets.receive(make_delivery(2, r(3)), Tick::new(40), 1000),
            Received::Admitted
        ));
        assert!(inlets.next_to_record(r(4), |_| true).is_some());
    }
}
