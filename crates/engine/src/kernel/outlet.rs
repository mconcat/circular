
use super::share::OutWire;
use super::{Delivery, ProductEvent};
use circular_core::{RevisionEpochId, Sequence, Stamp};
use circular_plan::{ActorId, EdgeId, PortId};
use circular_runtime::{DeadLetterReason, DeadLetterRecord, PreprocessFailurePoint};
use circular_store::{ArrivalOrigin, BoundaryFact, ProductStore, Record};
use std::collections::{BTreeMap, VecDeque};

pub(crate) struct Undelivered(pub(crate) Box<Delivery>);

#[derive(Clone, Debug, Default)]
pub(crate) struct Settled {
    edges: BTreeMap<EdgeId, Sequences>,
    bodies: Sequences,
    turn_dead_letters: BTreeMap<Stamp<ActorId>, Vec<TurnDeadLetter>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TurnDeadLetter {
    reason: DeadLetterReason,
    point: Option<PreprocessFailurePoint>,
}

impl Settled {
    pub(crate) fn take_dead_letter<D>(&mut self, record: &DeadLetterRecord<ActorId, D>) -> bool {
        let Some(letters) = self.turn_dead_letters.get_mut(record.admitted()) else {
            return false;
        };
        let Some(index) = letters.iter().position(|letter| {
            &letter.reason == record.reason() && letter.point.as_ref() == record.failure_point()
        }) else {
            return false;
        };
        letters.remove(index);
        if letters.is_empty() {
            self.turn_dead_letters.remove(record.admitted());
        }
        true
    }

    fn settle(&mut self, edge: EdgeId, sequence: Sequence) {
        self.edges.entry(edge).or_default().insert(sequence);
    }

    fn body(&mut self, sequence: Sequence) {
        self.bodies.insert(sequence);
    }

    pub(crate) fn recorded(&self, at: u64) -> bool {
        self.bodies.contains(at)
    }

    pub(crate) fn covers(&self, edge: &EdgeId, sequence: Sequence) -> bool {
        self.edges
            .get(edge)
            .is_some_and(|set| set.contains(sequence.get()))
    }

    pub(crate) fn replay_after(&mut self, before: Option<Sequence>) {
        if let Some(before) = before {
            self.edges.retain(|_, set| {
                set.retain_after(before);
                !set.0.is_empty()
            });
        }
    }

    pub(crate) fn covers_sent(&self, edge: &EdgeId, sent: &Sent) -> bool {
        self.edges
            .get(edge)
            .map_or(0, |set| set.count_through(sent.max.get()))
            == sent.count
    }

    pub(crate) fn to_value(&self) -> Result<circular_core::Value, String> {
        use circular_core::Value;
        let edges = self
            .edges
            .iter()
            .map(|(edge, seqs)| {
                Ok(Value::array([
                    circular_store::edge_value(edge).map_err(|e| format!("{e:?}"))?,
                    seqs.to_value(),
                ]))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let turn_dead_letters = self
            .turn_dead_letters
            .iter()
            .map(|(stamp, letters)| {
                let mut stamp_bytes = Vec::new();
                circular_store::push_stamp(&mut stamp_bytes, stamp)
                    .map_err(|e| format!("{e:?}"))?;
                let items = letters
                    .iter()
                    .map(|letter| {
                        circular_runtime::failure_value::dead_letter_reason_with_failure_point(
                            &letter.reason,
                            letter.point.as_ref(),
                        )
                    })
                    .collect();
                Ok(Value::array([
                    Value::bytes(stamp_bytes),
                    Value::Array(items),
                ]))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Value::array([
            Value::Array(edges),
            Value::array([]),
            self.bodies.to_value(),
            Value::Array(turn_dead_letters),
        ]))
    }

    pub(crate) fn from_value(value: &circular_core::Value) -> Option<Self> {
        use circular_core::Value;
        let [
            Value::Array(edges),
            Value::Array(max_hlcs),
            bodies,
            Value::Array(letters),
        ] = value.as_array()?
        else {
            return None;
        };
        let mut edge_map = BTreeMap::new();
        for row in edges {
            let [edge, seqs] = row.as_array()? else {
                return None;
            };
            edge_map.insert(
                circular_runtime::product_identity::edge_from_value(edge).ok()?,
                Sequences::from_value(seqs)?,
            );
        }
        for row in max_hlcs {
            let [edge, Value::UInt(_), Value::UInt(_)] = row.as_array()? else {
                return None;
            };
            circular_runtime::product_identity::edge_from_value(edge).ok()?;
        }
        let bodies = Sequences::from_value(bodies)?;
        let mut turn_dead_letters = BTreeMap::new();
        for row in letters {
            let [Value::Bytes(stamp_bytes), Value::Array(items)] = row.as_array()? else {
                return None;
            };
            let mut cursor = 0;
            let stamp = circular_store::take_stamp(stamp_bytes, &mut cursor)?;
            if cursor != stamp_bytes.len() {
                return None;
            }
            let mut decoded = Vec::with_capacity(items.len());
            for item in items {
                let (reason, point) =
                    circular_runtime::failure_value::decode_runtime_reason(item.clone())?;
                decoded.push(TurnDeadLetter { reason, point });
            }
            turn_dead_letters.insert(stamp, decoded);
        }
        Some(Self {
            edges: edge_map,
            bodies,
            turn_dead_letters,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Sent {
    pub(crate) max: Sequence,
    pub(crate) count: u64,
}

impl Sent {
    pub(crate) fn first(sequence: Sequence) -> Self {
        Self {
            max: sequence,
            count: 1,
        }
    }

    pub(crate) fn insert(&mut self, sequence: Sequence) {
        if sequence > self.max {
            self.max = sequence;
            self.count += 1;
        }
    }
}

/// Exact receipt sequences on one edge. A run can skip other outlets' emissions
/// while keeping gaps distinguishable from receipts, including on replay.
#[derive(Clone, Debug, Default)]
struct Sequences(BTreeMap<u64, Run>);

#[derive(Clone, Copy, Debug)]
struct Run {
    end: u64,
    stride: u64,
}

impl Run {
    fn contains(self, start: u64, at: u64) -> bool {
        at <= self.end && (at - start) % self.stride == 0
    }

    fn join(self, start: u64, next: u64, right: Self) -> Option<Self> {
        let gap = next - self.end;
        ((start == self.end || self.stride == gap) && (next == right.end || right.stride == gap))
            .then_some(Self {
                end: right.end,
                stride: gap,
            })
    }
}

impl Sequences {
    fn to_value(&self) -> circular_core::Value {
        use circular_core::Value;
        Value::Array(
            self.0
                .iter()
                .map(|(&start, run)| {
                    let mut row = vec![Value::UInt(start), Value::UInt(run.end)];
                    if run.stride != 1 && start != run.end {
                        row.push(Value::UInt(run.stride));
                    }
                    Value::Array(row)
                })
                .collect(),
        )
    }

    fn from_value(value: &circular_core::Value) -> Option<Self> {
        use circular_core::Value;
        let mut runs = Self::default();
        for row in value.as_array()? {
            let (start, end, stride) = match row.as_array()? {
                [Value::UInt(start), Value::UInt(end)] => (*start, *end, 1),
                [Value::UInt(start), Value::UInt(end), Value::UInt(stride)] => {
                    (*start, *end, *stride)
                }
                _ => return None,
            };
            if end == u64::MAX
                || start > end
                || stride == 0
                || (end - start) % stride != 0
                || runs
                    .0
                    .last_key_value()
                    .is_some_and(|(_, previous)| previous.end >= start)
            {
                return None;
            }
            runs.insert_run(start, Run { end, stride });
        }
        Some(runs)
    }

    fn insert(&mut self, sequence: Sequence) {
        let at = sequence.get();
        if let Some((&start, &run)) = self.0.range(..=at).next_back()
            && at <= run.end
        {
            if run.contains(start, at) {
                return;
            }
            let before = at - (at - start) % run.stride;
            self.0.insert(start, Run { end: before, ..run });
            self.0.insert(before + run.stride, run);
        }
        self.insert_run(at, Run { end: at, stride: 1 });
    }

    fn insert_run(&mut self, mut start: u64, mut run: Run) {
        if let Some((&left, &previous)) = self.0.range(..start).next_back()
            && let Some(joined) = previous.join(left, start, run)
        {
            self.0.remove(&left);
            start = left;
            run = joined;
        }
        if let Some((&right, &next)) = self.0.range(start..).next()
            && let Some(joined) = run.join(start, right, next)
        {
            self.0.remove(&right);
            run = joined;
        }
        self.0.insert(start, run);
    }

    fn contains(&self, at: u64) -> bool {
        self.0
            .range(..=at)
            .next_back()
            .is_some_and(|(&start, run)| run.contains(start, at))
    }

    fn count_through(&self, at: u64) -> u64 {
        self.0
            .range(..=at)
            .map(|(&start, run)| (run.end.min(at) - start) / run.stride + 1)
            .sum()
    }

    fn retain_after(&mut self, before: Sequence) {
        let cut = before.get();
        let crossing = self
            .0
            .range(..=cut)
            .next_back()
            .map(|(&start, &run)| (start, run));
        self.0 = self.0.split_off(&(cut + 1));
        if let Some((start, run)) = crossing
            && run.end > cut
        {
            let last = cut - (cut - start) % run.stride;
            self.0.insert(last + run.stride, run);
        }
    }
}

pub(crate) fn settle(
    settled: &mut BTreeMap<ActorId, Settled>,
    record: &Record<ProductStore>,
) -> Result<(), String> {
    match record {
        Record::Boundary(boundary) => match boundary.fact() {
            BoundaryFact::EmissionBody { .. } => {
                let at = record.header().at();
                settled
                    .entry(at.producer().clone())
                    .or_default()
                    .body(at.sequence());
            }
            BoundaryFact::Arrival {
                route_edge: Some(edge),
                origin,
                ..
            }
            | BoundaryFact::Admission {
                route_edge: Some(edge),
                origin,
                ..
            } => {
                if let ArrivalOrigin::EdgeDelivery { sender, .. } = origin.as_ref() {
                    settled
                        .entry(sender.producer().clone())
                        .or_default()
                        .settle(edge.clone(), sender.sequence());
                }
            }
            _ => {}
        },
        Record::Observation(_) => {
            let Some(letter) =
                crate::dead_letter_writer::dead_letter_value(record).map_err(|e| e.to_string())?
            else {
                return Ok(());
            };
            let field = |name: &str| letter.as_object().and_then(|fields| fields.get(name));
            let reason = field("reason").ok_or("rejected input has no recorded reason")?;
            if matches!(
                circular_protocol::dead_letter::decode_dead_letter_reason(reason.clone()),
                Ok(circular_protocol::dead_letter::DeadLetterReason::Processing(_))
            ) {
                let (reason, point) =
                    circular_runtime::failure_value::decode_runtime_reason(reason.clone())
                        .ok_or("rejected input from this turn has an invalid runtime reason")?;
                let dropped = circular_store::record_stamp_from_value(
                    field("dropped").ok_or("rejected input has no recorded stamp for the drop")?,
                )?;
                settled
                    .entry(record.header().at().producer().clone())
                    .or_default()
                    .turn_dead_letters
                    .entry(dropped)
                    .or_default()
                    .push(TurnDeadLetter { reason, point });
            }
            let Some(target) = field("target") else {
                return Ok(());
            };
            let edge = circular_runtime::product_identity::edge_from_value(target)
                .map_err(|error| format!("rejected input target wire: {error}"))?;
            let dropped = circular_store::record_stamp_from_value(
                field("dropped").ok_or("rejected input has no recorded stamp for the drop")?,
            )?;
            settled
                .entry(dropped.producer().clone())
                .or_default()
                .settle(edge, dropped.sequence());
        }
        _ => {}
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Outlets {
    initial: bool,
    cell: Option<RevisionEpochId>,
    wires: BTreeMap<RevisionEpochId, BTreeMap<PortId, Vec<OutWire>>>,
    waiting: VecDeque<(OutWire, Delivery)>,
    /// A stopped destination cannot reopen this address. The recorded emission
    /// remains unresolved until this producer's next life reconstructs it.
    retained: Vec<Delivery>,
    /// The last emission per port as it was sent: its payload and recorded body, both shared
    /// with the deliveries that carried them. A resend decodes nothing.
    last: BTreeMap<PortId, LastEmission>,
}

struct LastEmission {
    stamp: Stamp<ActorId>,
    parent: Stamp<ActorId>,
    operation: Option<circular_store::OperationId>,
    payload: circular_actors::ProductPayload,
    encoded: circular_core::EncodedPayload,
    result: circular_runtime::EnvelopeResult,
}

impl LastEmission {
    fn event(&self, stream: circular_store::StreamId) -> ProductEvent {
        circular_core::admit(
            stream,
            circular_core::Emission::from_runtime(
                circular_core::emit(self.payload.clone()),
                circular_core::Causality::Derived(circular_core::EventId::derive(
                    stream,
                    self.parent.clone(),
                )),
                self.operation.clone(),
            ),
            self.stamp.clone(),
        )
        .expect("recorded emission coordinates")
    }
}

impl Outlets {
    pub(crate) fn new(revision: RevisionEpochId, wires: BTreeMap<PortId, Vec<OutWire>>) -> Self {
        Self {
            initial: true,
            cell: None,
            wires: BTreeMap::from([(revision, wires)]),
            waiting: VecDeque::new(),
            retained: Vec::new(),
            last: BTreeMap::new(),
        }
    }

    pub(crate) fn cell_revision(&mut self, revision: RevisionEpochId) {
        self.cell = Some(revision);
    }

    pub(crate) fn begin_life(&mut self, life: &super::actor::Life, revision: RevisionEpochId) {
        if matches!(life, super::actor::Life::Activate) && self.cell.is_some() {
            self.cell = Some(revision);
        }
    }

    pub(crate) fn bind_initial(&mut self, sequence: u64) {
        if std::mem::take(&mut self.initial) {
            for wire in self
                .wires
                .values_mut()
                .flat_map(|ports| ports.values_mut().flatten())
            {
                if let EdgeId::ConfigReference { installed, .. } = &mut wire.edge {
                    *installed = sequence;
                }
            }
        }
    }

    pub(crate) fn install(
        &mut self,
        revision: RevisionEpochId,
        mut wires: BTreeMap<PortId, Vec<OutWire>>,
        sequence: u64,
    ) -> Vec<(PortId, OutWire)> {
        let before = self.wires.last_key_value().map(|(_, wires)| wires);
        let mut added = Vec::new();
        for (port, wires) in &mut wires {
            for wire in wires {
                if !matches!(wire.edge, EdgeId::ConfigReference { .. }) {
                    continue;
                }
                let declaration = wire.edge.reference_declaration();
                let previous = before.and_then(|before| {
                    before
                        .values()
                        .flatten()
                        .find(|old| old.edge.reference_declaration() == declaration)
                });
                if let Some(previous) = previous
                    && (previous.address.same_channel(&wire.address)
                        || wire.address.same_channel(&super::system::absent_target()))
                {
                    wire.edge = previous.edge.clone();
                    continue;
                }
                let EdgeId::ConfigReference { installed, .. } = &mut wire.edge else {
                    unreachable!("reference sender")
                };
                *installed = sequence;
                added.push((port.clone(), wire.clone()));
            }
        }
        self.wires.insert(revision, wires);
        added
    }

    pub(crate) fn wires(&self, port: &PortId, revision: RevisionEpochId) -> Option<&[OutWire]> {
        let target = self.cell.map_or(revision, |minted| revision.max(minted));
        let wires = self.wires.range(..=target).next_back()?.1;
        Some(wires.get(port).map(Vec::as_slice).unwrap_or_default())
    }

    pub(crate) fn remember(
        &mut self,
        port: &PortId,
        event: &ProductEvent,
        encoded: &circular_core::EncodedPayload,
        result: &circular_runtime::EnvelopeResult,
    ) {
        self.last.insert(
            port.clone(),
            LastEmission {
                stamp: event.stamp().clone(),
                parent: event.causality().parents()[0].stamp().clone(),
                operation: event.operation().cloned(),
                payload: event.payload().clone(),
                encoded: encoded.clone(),
                result: result.clone(),
            },
        );
    }

    pub(crate) fn resend_current(
        &mut self,
        stream: circular_store::StreamId,
        port: &PortId,
        wire: OutWire,
        settled: &Settled,
    ) -> Option<Sequence> {
        let last = self.last.get(port)?;
        let sequence = last.stamp.sequence();
        if settled.covers(&wire.edge, sequence) {
            return Some(sequence);
        }
        let event = last.event(stream);
        let encoded = last.encoded.clone();
        let result = last.result.clone();
        self.resend(wire, &event, &encoded, &result);
        Some(sequence)
    }

    /// Disposable cache of the same recorded bodies and emission metadata.
    pub(crate) fn checkpoint(&self) -> Option<circular_core::Value> {
        use circular_core::Value;
        Some(Value::Array(
            self.last
                .iter()
                .map(|(port, last)| {
                    Some(Value::array([
                        Value::string(port.as_str()),
                        circular_store::record_stamp_value(&last.stamp).ok()?,
                        circular_store::record_stamp_value(&last.parent).ok()?,
                        Value::bytes(last.encoded.as_bytes().to_vec()),
                        match &last.operation {
                            None => Value::Null,
                            Some(operation) => Value::array([
                                circular_store::record_actor_value(operation.producer()).ok()?,
                                Value::UInt(operation.sequence().get()),
                            ]),
                        },
                        circular_runtime::failure_value::envelope_result_value(&last.result),
                    ]))
                })
                .collect::<Option<Vec<_>>>()?,
        ))
    }

    pub(crate) fn take_last(&mut self, cached: Self) {
        self.last = cached.last;
    }

    pub(crate) fn restore_last(&mut self, value: circular_core::Value) -> Option<()> {
        use circular_core::Value;
        let Value::Array(rows) = value else {
            return None;
        };
        let mut last = BTreeMap::new();
        for row in rows {
            let Value::Array(fields) = row else {
                return None;
            };
            let [
                Value::String(port),
                stamp,
                parent,
                Value::Bytes(bytes),
                operation,
                result,
            ] = fields.as_slice()
            else {
                return None;
            };
            let result = match result {
                Value::Array(parts) => match parts.as_slice() {
                    [Value::UInt(1)] => circular_runtime::EnvelopeResult::Ok,
                    [Value::UInt(2), reason] => {
                        let (reason, failure_point) =
                            circular_runtime::failure_value::decode_runtime_reason(reason.clone())?;
                        circular_runtime::EnvelopeResult::Err {
                            reason,
                            failure_point,
                        }
                    }
                    _ => return None,
                },
                _ => return None,
            };
            let operation = match operation {
                Value::Null => None,
                Value::Array(parts) => {
                    let [actor, Value::UInt(sequence)] = parts.as_slice() else {
                        return None;
                    };
                    Some(circular_store::OperationId::new(
                        circular_store::record_actor_from_value(actor).ok()?,
                        circular_core::Sequence::new(*sequence).ok()?,
                    ))
                }
                _ => return None,
            };
            let encoded = circular_core::EncodedPayload::from_bytes(bytes).ok()?;
            let payload = crate::recorded::RecordedPayload::from_journal(&encoded)
                .ok()?
                .decode()
                .ok()?;
            last.insert(
                PortId::try_new(port.clone()).ok()?,
                LastEmission {
                    stamp: circular_store::record_stamp_from_value(stamp).ok()?,
                    parent: circular_store::record_stamp_from_value(parent).ok()?,
                    operation,
                    payload,
                    encoded,
                    result,
                },
            );
        }
        self.last = last;
        Some(())
    }

    pub(crate) fn emit(
        &mut self,
        wires: Vec<OutWire>,
        event: &ProductEvent,
        encoded: &circular_core::EncodedPayload,
        result: &circular_runtime::EnvelopeResult,
        door: &super::actor::Door,
    ) -> Vec<Undelivered> {
        let mut gone = Vec::new();
        for wire in wires {
            let delivery = Delivery {
                edge: wire.edge.clone(),
                inlet: wire.to.port().clone(),
                event: event.clone(),
                encoded: encoded.clone(),
                result: result.clone(),
                credit: None,
            };
            if let Some(refused) = self.offer(wire, delivery, door) {
                gone.push(refused);
            }
        }
        gone
    }

    pub(crate) fn forward(
        &mut self,
        wire: OutWire,
        event: &ProductEvent,
        encoded: &circular_core::EncodedPayload,
        result: &circular_runtime::EnvelopeResult,
        door: &super::actor::Door,
    ) -> Option<Undelivered> {
        let delivery = Delivery {
            edge: wire.edge.clone(),
            inlet: wire.to.port().clone(),
            event: event.clone(),
            encoded: encoded.clone(),
            result: result.clone(),
            credit: None,
        };
        self.offer(wire, delivery, door)
    }

    pub(crate) fn resend(
        &mut self,
        wire: OutWire,
        event: &ProductEvent,
        encoded: &circular_core::EncodedPayload,
        result: &circular_runtime::EnvelopeResult,
    ) {
        let delivery = Delivery {
            edge: wire.edge.clone(),
            inlet: wire.to.port().clone(),
            event: event.clone(),
            encoded: encoded.clone(),
            result: result.clone(),
            credit: None,
        };
        self.waiting.push_back((wire, delivery));
    }

    fn offer(
        &mut self,
        wire: OutWire,
        mut delivery: Delivery,
        door: &super::actor::Door,
    ) -> Option<Undelivered> {
        if wire.address.stopped() {
            return self.dispose_failed(wire, Box::new(delivery), door, false);
        }
        if let Some(credit) = &wire.credit {
            if !self.waiting.is_empty() {
                self.waiting.push_back((wire, delivery));
                return None;
            }
            match credit.clone().try_acquire_owned() {
                Ok(permit) => delivery.credit = Some(permit),
                Err(_) => {
                    self.waiting.push_back((wire, delivery));
                    return None;
                }
            }
        }
        match wire.address.deliver(delivery) {
            Ok(()) => None,
            Err(delivery) => self.dispose_failed(wire, delivery, door, false),
        }
    }

    /// Failed immediate and queued sends have the same disposition. Queue
    /// placement only preserves the position that the send occupied before failure.
    fn dispose_failed(
        &mut self,
        wire: OutWire,
        mut delivery: Box<Delivery>,
        door: &super::actor::Door,
        was_front: bool,
    ) -> Option<Undelivered> {
        if wire.address.stopped() {
            delivery.credit = None;
            self.retained.push(*delivery);
        } else if door.closed() {
            delivery.credit = None;
            if was_front {
                self.waiting.push_front((wire, *delivery));
            } else {
                self.waiting.push_back((wire, *delivery));
            }
        } else {
            return Some(Undelivered(delivery));
        }
        None
    }

    pub(crate) fn blocked(&self) -> bool {
        !self.waiting.is_empty() || !self.retained.is_empty()
    }

    /// Retained output blocks consumption but does not keep polling a closed address.
    pub(crate) fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    pub(crate) async fn flush(&mut self, door: &super::actor::Door) -> Vec<Undelivered> {
        while !door.closed() {
            let Some((wire, _)) = self.waiting.front() else {
                break;
            };
            if wire.address.stopped() {
                let (wire, delivery) = self.waiting.pop_front().expect("the waiting delivery");
                if let Some(refused) = self.dispose_failed(wire, Box::new(delivery), door, true) {
                    return vec![refused];
                }
                continue;
            }
            let acquired = match wire.credit.clone() {
                Some(credit) => tokio::select! {
                    permit = credit.acquire_owned() => Some(permit),
                    () = wire.address.closed() => None,
                },
                None => None,
            };
            if door.closed() {
                break;
            }
            let (wire, mut delivery) = self.waiting.pop_front().expect("the waiting delivery");
            let failure = match acquired {
                Some(Ok(permit)) => {
                    delivery.credit = Some(permit);
                    wire.address.deliver(delivery).err()
                }
                Some(Err(_)) => Some(Box::new(delivery)),
                None => wire.address.deliver(delivery).err(),
            };
            if let Some(delivery) = failure
                && let Some(refused) = self.dispose_failed(wire, delivery, door, true)
            {
                return vec![refused];
            }
        }
        Vec::new()
    }

    pub(crate) fn abandon(&mut self) -> Vec<Undelivered> {
        self.waiting
            .drain(..)
            .map(|(_, delivery)| delivery)
            .chain(self.retained.drain(..))
            .map(|delivery| Undelivered(Box::new(delivery)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::{Sent, Settled};
    use circular_core::Sequence;
    use circular_plan::{EdgeId, Name, NamedActorId, ScopeId};
    use std::collections::{BTreeMap, BTreeSet};

    fn edge(name: &str) -> EdgeId {
        EdgeId::outcome(NamedActorId::new(
            ScopeId::root(),
            Name::from_normalized(name),
        ))
    }

    #[test]
    fn the_fold_answers_like_the_set_model_for_generated_records() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |bound: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % bound
        };
        let edges = [edge("a"), edge("b"), edge("c")];
        for _ in 0..500 {
            let mut fold = Settled::default();
            let mut bodies = BTreeSet::new();
            let mut settled = BTreeMap::<_, BTreeSet<_>>::new();
            for _ in 0..next(60) {
                let sequence = next(40);
                if next(3) == 0 {
                    let edge = &edges[usize::try_from(next(3)).unwrap()];
                    fold.settle(edge.clone(), Sequence::new(sequence).unwrap());
                    settled.entry(edge.clone()).or_default().insert(sequence);
                } else {
                    fold.body(Sequence::new(sequence).unwrap());
                    bodies.insert(sequence);
                }
            }
            for edge in &edges {
                for sequence in 0..42 {
                    let at = Sequence::new(sequence).unwrap();
                    let covered = settled.get(edge).is_some_and(|set| set.contains(&sequence));
                    assert_eq!(fold.recorded(sequence), bodies.contains(&sequence));
                    assert_eq!(fold.covers(edge, at), covered);
                }
            }
        }
    }

    /// Two alternating ports, conditional outputs and repeated resends. Settlement
    /// may arrive out of order and extend beyond the cache cut, but only for actual
    /// deliveries on that edge. An independent set model decides whether to replay.
    #[test]
    fn sent_counts_match_the_set_model_with_conditional_ports_and_resends() {
        let edges = [edge("a"), edge("b")];
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = |bound: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % bound
        };
        for case in 0..500 {
            let mut deliveries = Vec::new();
            let base = if case % 3 == 0 { u64::MAX - 100 } else { 0 };
            for input in 0..(2 + next(60)) {
                if input < 2 || next(3) != 0 {
                    deliveries.push((input as usize % 2, base + deliveries.len() as u64));
                }
            }
            for cut in 0..=deliveries.len() {
                let mut sent = BTreeMap::<_, Sent>::new();
                let mut expected = [BTreeSet::new(), BTreeSet::new()];
                for (index, &(port, sequence)) in deliveries[..cut].iter().enumerate() {
                    let at = Sequence::new(sequence).unwrap();
                    sent.entry(port)
                        .and_modify(|sent| sent.insert(at))
                        .or_insert_with(|| Sent::first(at));
                    expected[port].insert(sequence);
                    sent.get_mut(&port).unwrap().insert(at);
                    let (old_port, old) = deliveries[next(index as u64 + 1) as usize];
                    sent.get_mut(&old_port)
                        .unwrap()
                        .insert(Sequence::new(old).unwrap());
                }
                let mut restored = sent.clone();
                for &(port, sequence) in deliveries[..cut].iter().rev() {
                    restored
                        .get_mut(&port)
                        .unwrap()
                        .insert(Sequence::new(sequence).unwrap());
                }
                let mut settled = [BTreeSet::new(), BTreeSet::new()];
                let mut fold = Settled::default();
                let before = base.checked_sub(1).map(|at| Sequence::new(at).unwrap());
                if let Some(before) = before {
                    for edge in &edges {
                        fold.settle(edge.clone(), Sequence::FIRST);
                        fold.settle(edge.clone(), before);
                    }
                }
                for (index, &(port, sequence)) in deliveries.iter().enumerate().rev() {
                    if index >= cut || next(2) == 0 {
                        settled[port].insert(sequence);
                        let at = Sequence::new(sequence).unwrap();
                        fold.settle(edges[port].clone(), at);
                        fold.settle(edges[port].clone(), at);
                    }
                }
                fold.replay_after(before);
                for (&port, summary) in &restored {
                    assert_eq!(summary.max.get(), *expected[port].last().unwrap());
                    assert_eq!(summary.count, expected[port].len() as u64);
                    assert_eq!(
                        fold.covers_sent(&edges[port], summary),
                        expected[port].is_subset(&settled[port]),
                        "case={case} cut={cut} port={port}"
                    );
                    for &sequence in &expected[port] {
                        fold.settle(edges[port].clone(), Sequence::new(sequence).unwrap());
                    }
                    assert!(fold.covers_sent(&edges[port], summary));
                }
            }
        }
    }

    #[test]
    fn alternating_lossless_outlets_keep_one_receipt_run_each() {
        let edges = [edge("even"), edge("odd")];
        let mut fold = Settled::default();
        for i in 0..4096 {
            fold.settle(edges[i % 2].clone(), Sequence::new(i as u64).unwrap());
        }
        let mut restored = Settled::from_value(&fold.to_value().unwrap()).unwrap();
        restored.replay_after(Some(Sequence::new(2000).unwrap()));
        for (i, edge) in edges.iter().enumerate() {
            assert_eq!(restored.edges[edge].0.len(), 1);
            for at in 1999..4096 {
                assert_eq!(
                    restored.covers(edge, Sequence::new(at).unwrap()),
                    at > 2000 && at % 2 == i as u64
                );
            }
        }
    }

    #[test]
    fn earlier_life_settlements_do_not_cover_a_missing_current_delivery() {
        let edge = edge("recreated");
        let mut fold = Settled::default();
        for sequence in [0, 1] {
            fold.settle(edge.clone(), Sequence::new(sequence).unwrap());
        }
        let mut sent = Sent::first(Sequence::new(1).unwrap());
        sent.insert(Sequence::new(2).unwrap());
        fold.body(Sequence::new(0).unwrap());
        fold.replay_after(Some(Sequence::new(0).unwrap()));
        assert!(
            fold.recorded(0),
            "the inherited emission clock still has its body"
        );
        assert!(
            !fold.covers_sent(&edge, &sent),
            "delivery 2 must be replayed"
        );
        fold.settle(edge.clone(), Sequence::new(2).unwrap());
        assert!(fold.covers_sent(&edge, &sent));
        fold.replay_after(Some(Sequence::new(u64::MAX - 1).unwrap()));
        assert!(!fold.covers(&edge, Sequence::new(2).unwrap()));
    }

    #[test]
    fn settlement_ranges_keep_gaps_at_the_sequence_boundaries() {
        let edge = edge("boundary");
        let mut fold = Settled::default();
        for at in [2, 0, u64::MAX - 1, u64::MAX - 3, 2] {
            fold.settle(edge.clone(), Sequence::new(at).unwrap());
        }
        for (at, expected) in [
            (0, true),
            (1, false),
            (2, true),
            (3, false),
            (u64::MAX - 4, false),
            (u64::MAX - 3, true),
            (u64::MAX - 2, false),
            (u64::MAX - 1, true),
        ] {
            assert_eq!(fold.covers(&edge, Sequence::new(at).unwrap()), expected);
        }
        let mut sent = Sent {
            max: Sequence::new(u64::MAX - 1).unwrap(),
            count: 4,
        };
        assert!(fold.covers_sent(&edge, &sent));
        sent.count = 5;
        assert!(!fold.covers_sent(&edge, &sent));
        for at in [1, u64::MAX - 2] {
            fold.settle(edge.clone(), Sequence::new(at).unwrap());
        }
        sent.count = 6;
        assert!(fold.covers_sent(&edge, &sent));
        assert_eq!(
            fold.edges[&edge]
                .0
                .iter()
                .map(|(&start, run)| (start, run.end))
                .collect::<Vec<_>>(),
            vec![(0, 2), (u64::MAX - 3, u64::MAX - 1)]
        );
    }

    #[test]
    fn cell_outlets_clamp_to_mint_revision_advance_on_become_and_drop_removed_wires() {
        use crate::kernel::Address;
        use crate::kernel::actor::Life;
        use crate::kernel::outlet::Outlets;
        use crate::kernel::share::OutWire;
        use circular_core::{PortId, RevisionEpochId};
        use circular_plan::Endpoint;

        let out = PortId::try_new("count").unwrap();
        let make_wire = |name: &str| OutWire {
            edge: edge(name),
            to: Endpoint::new(
                circular_plan::NamedActorId::new(ScopeId::root(), Name::from_normalized(name)),
                PortId::try_new("event").unwrap(),
            ),
            address: Address::channel().0,
            credit: None,
        };
        let w1 = make_wire("sink1");
        let w2 = make_wire("sink2");
        let r = RevisionEpochId::new;

        let mut outlets = Outlets::new(r(5), BTreeMap::from([(out.clone(), vec![w1.clone()])]));
        outlets.cell_revision(r(5));
        outlets.begin_life(&Life::Activate, r(5));

        let edges_at = |outlets: &Outlets, rev: u64| -> Vec<EdgeId> {
            outlets
                .wires(&out, r(rev))
                .unwrap()
                .iter()
                .map(|w| w.edge.clone())
                .collect()
        };
        assert_eq!(edges_at(&outlets, 1), vec![w1.edge.clone()]);
        assert_eq!(edges_at(&outlets, 6), vec![w1.edge.clone()]);

        outlets.install(
            r(8),
            BTreeMap::from([(out.clone(), vec![w1.clone(), w2.clone()])]),
            2,
        );
        outlets.begin_life(&Life::Become(None), r(8));

        assert_eq!(edges_at(&outlets, 1), vec![w1.edge.clone()]);
        assert_eq!(edges_at(&outlets, 6), vec![w1.edge.clone()]);
        assert_eq!(
            edges_at(&outlets, 8),
            vec![w1.edge.clone(), w2.edge.clone()]
        );
        assert_eq!(
            edges_at(&outlets, 9),
            vec![w1.edge.clone(), w2.edge.clone()]
        );

        outlets.install(r(10), BTreeMap::new(), 3);
        outlets.begin_life(&Life::Become(None), r(10));

        assert_eq!(
            edges_at(&outlets, 8),
            vec![w1.edge.clone(), w2.edge.clone()]
        );
        assert!(edges_at(&outlets, 10).is_empty());
    }

    #[test]
    fn config_reference_channel_change_updates_installed_sequence_and_triggers_resend() {
        use crate::kernel::Address;
        use crate::kernel::outlet::Outlets;
        use crate::kernel::share::OutWire;
        use circular_core::{FieldPath, PortId, RevisionEpochId};
        use circular_plan::Endpoint;

        let out = PortId::try_new("value").unwrap();
        let producer =
            circular_plan::NamedActorId::new(ScopeId::root(), Name::from_normalized("p"));
        let consumer =
            circular_plan::NamedActorId::new(ScopeId::root(), Name::from_normalized("c"));
        let slot = FieldPath::root().key("pass");
        let ref_wire = |address: Address| OutWire {
            edge: EdgeId::ConfigReference {
                from: Endpoint::new(producer.clone(), out.clone()),
                target: consumer.clone(),
                slot: slot.clone(),
                installed: 0,
            },
            to: Endpoint::new(
                consumer.clone(),
                PortId::try_derived("_config".to_owned()).unwrap(),
            ),
            address,
            credit: None,
        };

        let mut absent = Outlets::new(
            RevisionEpochId::new(1),
            BTreeMap::from([(
                out.clone(),
                vec![ref_wire(crate::kernel::system::absent_target())],
            )]),
        );
        absent.bind_initial(3);
        assert!(
            absent
                .install(
                    RevisionEpochId::new(2),
                    BTreeMap::from([(
                        out.clone(),
                        vec![ref_wire(crate::kernel::system::absent_target())]
                    )]),
                    7,
                )
                .is_empty()
        );
        assert!(matches!(
            absent.wires(&out, RevisionEpochId::new(2)).unwrap()[0].edge,
            EdgeId::ConfigReference { installed: 3, .. }
        ));
        let (standing, _receiver) = Address::channel();
        assert_eq!(
            absent
                .install(
                    RevisionEpochId::new(2),
                    BTreeMap::from([(out.clone(), vec![ref_wire(standing)])]),
                    8,
                )
                .len(),
            1
        );

        let addr1 = Address::channel().0;
        let addr2 = Address::channel().0;
        let r = RevisionEpochId::new;

        let mut outlets = Outlets::new(r(1), BTreeMap::new());
        let added_r2 = outlets.install(
            r(2),
            BTreeMap::from([(out.clone(), vec![ref_wire(addr1.clone())])]),
            5,
        );
        assert_eq!(added_r2.len(), 1);
        assert!(matches!(
            added_r2[0].1.edge,
            EdgeId::ConfigReference { installed: 5, .. }
        ));

        let added_r3 = outlets.install(
            r(3),
            BTreeMap::from([(out.clone(), vec![ref_wire(addr1)])]),
            8,
        );
        assert!(added_r3.is_empty());
        assert!(matches!(
            outlets.wires(&out, r(3)).unwrap()[0].edge,
            EdgeId::ConfigReference { installed: 5, .. }
        ));

        let added_r4 = outlets.install(
            r(4),
            BTreeMap::from([(out.clone(), vec![ref_wire(addr2)])]),
            11,
        );
        assert_eq!(added_r4.len(), 1);
        assert!(matches!(
            added_r4[0].1.edge,
            EdgeId::ConfigReference { installed: 11, .. }
        ));
    }
}
