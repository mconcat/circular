use super::*;
use crate::daemon::query::handlers::{complete, unresolved_arrival};
use crate::daemon::query::{Prepared, WireAsk};
use crate::inlet_preprocess::{CompiledPreprocess, Element};
use crate::kernel::inlet::WireQuestion;
use crate::kernel::share::InletWire;
use crate::kernel::{column, turn};
use circular_plan::EdgeId;
use circular_protocol::declaration_payload::QueryPage;
use circular_store::{ArrivalBody, ArrivalOrigin, BoundaryRecord};
use std::borrow::Cow;

pub(crate) enum Preprocess {
    Elements(Value),
    Ask {
        actor: NamedActorId,
        question: WireQuestion,
        elements: Box<dyn FnOnce(Option<&InletWire>) -> Result<Value, String>>,
    },
}

impl Preprocess {
    pub(crate) fn page(self, page: impl FnOnce(Value) -> QueryPage + 'static) -> Prepared<WireAsk> {
        match self {
            Self::Elements(elements) => Prepared::Page(page(elements)),
            Self::Ask {
                actor,
                question,
                elements,
            } => Prepared::Ask(WireAsk::new(
                move |pipeline, reply| pipeline.wire(actor, question, reply),
                move |wire| {
                    let wire = wire.map_err(unresolved_arrival)?;
                    Ok(Prepared::Page(page(
                        elements(wire.as_ref()).map_err(unresolved_arrival)?,
                    )))
                },
            )),
        }
    }
}

impl ServerRead {
    pub(crate) fn arrival_preprocess(
        &self,
        actor: &NamedActorId,
        index: u64,
    ) -> Result<Preprocess, String> {
        let (_, projection) = preprocess(&self.store, self.run, actor, index)?;
        Ok(projection)
    }

    pub(crate) fn actor_latest_received(
        self: &Arc<Self>,
        actor: NamedActorId,
    ) -> Prepared<WireAsk> {
        let read = self.clone();
        let recipient = actor.clone();
        Prepared::Ask(WireAsk::new(
            move |pipeline, reply| pipeline.latest_received(recipient, reply),
            move |latest| {
                let edges = latest.edge_arrivals_value();
                let page = move |arrival, elements| {
                    let item = Value::object([
                        ("arrival", arrival),
                        ("elements", elements),
                        ("edge_arrivals", edges),
                    ])
                    .expect("distinct item fields");
                    complete(Value::Null, vec![item])
                };
                let Some(index) = latest.passed else {
                    return Ok(Prepared::Page(page(Value::Null, Value::Array(Vec::new()))));
                };
                let store = read.arrival_prefix();
                let (row, projection) = preprocess(&store, read.run, &actor, index.get())
                    .map_err(unresolved_arrival)?;
                let mut arrival = actor_event_body(&row)
                    .map_err(|error| unresolved_arrival(error.to_string()))?
                    .ok_or_else(|| unresolved_arrival("arrival has no actor event row"))?;
                actor_event_summaries(std::iter::once(&mut arrival), read.approval_owner.as_ref());
                Ok(projection.page(move |elements| page(arrival, elements)))
            },
        ))
    }
}

fn preprocess<'a>(
    store: &'a circular_store::JournalView,
    stream: StreamId,
    actor: &NamedActorId,
    index: u64,
) -> Result<(Cow<'a, Record<ProductStore>>, Preprocess), String> {
    let position = store
        .first_arrival_position(&actor.as_actor_id(), index)?
        .ok_or("arrival not found")?;
    let row = store.row(position)?;
    let Record::Boundary(record) = &*row else {
        return Err("arrival not found".into());
    };
    let BoundaryFact::Arrival {
        arrival_index,
        origin,
        route_edge,
        ..
    } = record.fact()
    else {
        return Err("arrival not found".into());
    };
    if arrival_index.get() != index {
        return Err("arrival not found".into());
    }
    let wire = match route_edge {
        Some(edge @ EdgeId::Declared { .. }) => {
            let revision = match origin.as_ref() {
                ArrivalOrigin::EdgeDelivery { sender, .. } => sender.revision(),
                _ => record.header().at().revision(),
            };
            Some((edge.clone(), revision))
        }
        _ => None,
    };
    if wire.is_none()
        && !actor
            .scope()
            .segments()
            .iter()
            .any(|segment| matches!(segment, circular_plan::ScopeSeg::Instance { .. }))
    {
        let elements = elements(None, actor, record, stream)?;
        return Ok((row, Preprocess::Elements(elements)));
    }
    let question = WireQuestion {
        index: *arrival_index,
        wire,
    };
    let record = record.clone();
    let actor = actor.clone();
    Ok((
        row,
        Preprocess::Ask {
            actor: actor.clone(),
            question,
            elements: Box::new(move |wire| elements(wire, &actor, &record, stream)),
        },
    ))
}

fn elements(
    wire: Option<&InletWire>,
    actor: &NamedActorId,
    record: &BoundaryRecord<ProductStore>,
    stream: StreamId,
) -> Result<Value, String> {
    let Some(wire) = wire else {
        let (payload, result) = raw(record)?;
        return encode(vec![Element::Input(payload, result)], None);
    };
    if wire.shape.program.steps().is_empty() {
        let (payload, result) = raw(record)?;
        let elements =
            wire.shape
                .program
                .apply_result_to_inlet(&payload, &result, wire.accepts_result);
        return encode(elements, Some(&wire.shape.program));
    }
    let material = arrival_material(actor, record).map_err(|error| error.reason)?;
    let arrival = recorded(actor, record, material, stream)?;
    encode(turn::preprocess(wire, &arrival), Some(&wire.shape.program))
}

fn encode(
    elements: Vec<Element<circular_actors::ProductPayload>>,
    program: Option<&CompiledPreprocess>,
) -> Result<Value, String> {
    use circular_runtime::failure_value::{
        dead_letter_reason_with_failure_point, envelope_result_value, failure_point_value,
    };
    let mut encoded = Vec::with_capacity(elements.len());
    for element in elements {
        encoded.push(match element {
            Element::Input(payload, result) => Value::array([
                Value::UInt(1),
                payload.value().clone(),
                envelope_result_value(&result),
            ]),
            Element::Suppressed { step } => {
                let point = program
                    .and_then(|program| program.step_location(step))
                    .ok_or("suppressed element has no recorded step location")?;
                Value::array([Value::UInt(2), failure_point_value(point)])
            }
            Element::Failed { cause, point, .. } => Value::array([
                Value::UInt(3),
                dead_letter_reason_with_failure_point(
                    &circular_runtime::DeadLetterReason::Processing(cause),
                    point.as_ref(),
                ),
            ]),
        });
    }
    Ok(Value::Array(encoded))
}

fn raw(
    record: &BoundaryRecord<ProductStore>,
) -> Result<
    (
        circular_actors::ProductPayload,
        circular_runtime::EnvelopeResult,
    ),
    String,
> {
    let BoundaryFact::Arrival {
        body: ArrivalBody::Owned(body),
        result,
        origin,
        ..
    } = record.fact()
    else {
        return Err("arrival body is unresolved".into());
    };
    let payload = if matches!(origin.as_ref(), ArrivalOrigin::EffectOutcome { .. }) {
        circular_actors::ProductPayload::new(
            circular_actors::GroundShape::try_new(circular_actors::Shape::Any).expect("Any ground"),
            engine::effect_outcome_record::read_effect_outcome(&Record::Boundary(record.clone()))
                .map_err(|error| error.to_string())?
                .ok_or("effect outcome projection is absent")?
                .body_value()
                .map_err(|detail| detail.code().to_owned())?,
        )
    } else {
        engine::recorded::RecordedPayload::from_journal(body)
            .and_then(|record| record.decode())
            .map_err(|detail| detail.code().to_owned())?
    };
    Ok((payload, result.clone()))
}

fn recorded(
    actor: &NamedActorId,
    record: &BoundaryRecord<ProductStore>,
    material: (
        circular_runtime::ArrivalOrigin<
            ActorId,
            circular_runtime::EffectId,
            circular_runtime::EffectId,
        >,
        PortId,
        engine::recorded::RecordedPayload,
    ),
    stream: StreamId,
) -> Result<crate::kernel::inlet::Recorded, String> {
    let BoundaryFact::Arrival {
        body: ArrivalBody::Owned(_),
        arrival_index,
        causal_parents,
        observed_at,
        route_edge,
        result,
        ..
    } = record.fact()
    else {
        return Err("arrival body is unresolved".into());
    };
    let (origin, inlet, payload) = material;
    let row = engine::recorded::RecordedArrival::new(
        actor.clone(),
        record.header().at().clone(),
        *arrival_index,
        origin,
        inlet,
        payload,
        *observed_at,
    )
    .with_causal_parents(
        causal_parents
            .iter()
            .map(|parent| parent.stamp().clone())
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    )
    .with_route_edge(route_edge.clone())
    .with_result(result.clone());
    column::recorded(stream, &row).map_err(|error| error.reason)
}
