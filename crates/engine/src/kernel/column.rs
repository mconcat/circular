
use super::inlet::Recorded;
use super::turn::InputOrigin;
use crate::recorded::RecordedArrival;
use circular_core::{CausalParents, Causality, EventId};
use circular_plan::PortId;
use circular_runtime::ArrivalOrigin;
use circular_store::StreamId;

use super::system::RecoveryRefusal;

impl super::actor::Column {
    /// Check recorded data inlets against this actor's own revision declarations
    /// before either replay or a checkpoint can feed the column to its behavior.
    pub(crate) fn check_inlets(self, actor: &circular_plan::NamedActorId) -> Result<Self, String> {
        let mut life_revision: Option<circular_core::RevisionEpochId> = None;
        let mut turn_revision: Option<circular_core::RevisionEpochId> = None;
        for arrival in &self.arrivals {
            if super::actor::is_lifecycle(&arrival.inlet) {
                if let Ok(Some(life)) =
                    super::turn::lifecycle(&arrival.inlet, arrival.event.payload().value())
                    && life.declares()
                {
                    let revision = arrival.at.revision();
                    turn_revision = Some(revision);
                    if matches!(life, super::actor::Life::Activate) {
                        life_revision = Some(revision);
                    }
                }
                continue;
            }
            if arrival.outcome.is_some()
                || matches!(
                    arrival.origin,
                    ArrivalOrigin::TimerFire { .. } | ArrivalOrigin::Capability { .. }
                )
            {
                continue;
            }
            if let Some(edge @ circular_plan::EdgeId::ConfigReference { .. }) = &arrival.route {
                let revision = turn_revision.unwrap_or_else(|| arrival.at.revision());
                let material = self
                    .materials
                    .iter()
                    .filter(|material| material.revision <= revision)
                    .max_by_key(|material| material.revision)
                    .ok_or("a recorded arrival has no actor declaration")?;
                if material
                    .inlets
                    .get(&edge.reference_declaration())
                    .is_some_and(|inlet| inlet.port == arrival.inlet)
                    || arrival.inlet.as_str() == "_config"
                {
                    continue;
                }
            }
            let target = life_revision.map_or(arrival.at.revision(), |minted| {
                arrival.at.revision().max(minted)
            });
            let material = self
                .materials
                .iter()
                .filter(|material| material.revision <= target)
                .max_by_key(|material| material.revision)
                .ok_or("a recorded arrival has no actor declaration")?;
            let declaration = &material.declaration;
            let actor_type = *declaration.domain().actor_type();
            let ports = crate::actor_registry::resolve_ports(
                Some(actor),
                actor_type,
                declaration.domain().config(),
                circular_protocol::boundary_port::BoundaryActorGeneration::new(
                    declaration.authored_generation(),
                ),
            )
            .map_err(|error| error.to_string())?;
            let spec = circular_actors::get(actor_type);
            let receives_output = spec.is_source()
                || spec
                    .boundary()
                    .is_some_and(|rule| rule.side() == circular_actors::Side::Outlet);
            let declared = ports
                .inlets()
                .iter()
                .any(|port| port.id() == &arrival.inlet)
                || spec
                    .runtime_inlets()
                    .iter()
                    .any(|port| port.id() == arrival.inlet)
                || receives_output
                    && ports
                        .outlets()
                        .iter()
                        .any(|port| port.id() == &arrival.inlet);
            if !declared {
                return Err(format!(
                    "a recorded arrival has no declared inlet: {:?}",
                    arrival.inlet
                ));
            }
        }
        Ok(self)
    }
}

pub(crate) fn recorded(
    stream: StreamId,
    row: &RecordedArrival,
) -> Result<Recorded, RecoveryRefusal> {
    let payload = row.payload().decode()?;
    let (origin, event_stamp, causality): (InputOrigin, _, _) = match row.origin() {
        ArrivalOrigin::EdgeDelivery { edge, stamp } => {
            let parents = row
                .causal_parents()
                .iter()
                .map(|parent| EventId::derive(stream, parent.clone()))
                .collect::<Vec<_>>();
            let causality = match parents.len() {
                1 => Causality::Derived(parents.into_iter().next().expect("one parent")),
                _ => Causality::Aggregated(
                    CausalParents::try_new(parents)
                        .map_err(|error| format!("causal parents: {error:?}"))?,
                ),
            };
            (
                ArrivalOrigin::EdgeDelivery {
                    edge: edge.clone(),
                    stamp: stamp.clone(),
                },
                stamp.clone(),
                causality,
            )
        }
        ArrivalOrigin::ExternalInject { origin } => (
            ArrivalOrigin::ExternalInject {
                origin: origin.clone(),
            },
            row.stamp().clone(),
            Causality::Source,
        ),
        ArrivalOrigin::TimerFire { timer } => (
            ArrivalOrigin::TimerFire {
                timer: timer.clone(),
            },
            row.stamp().clone(),
            Causality::Aggregated(CausalParents::try_new(Vec::new()).expect("empty parents")),
        ),
        ArrivalOrigin::EffectOutcome { .. } => {
            return Err("an effect outcome belongs to the outcome turn".into());
        }
        ArrivalOrigin::Capability {
            sender: circular_runtime::CapabilitySender::System(circular_plan::SystemActor::Edit),
            question: question @ circular_runtime::CapabilityQuestion::Request(_),
            right: circular_runtime::CapabilityRight::Answer,
            correlation,
            life: (),
        } => (
            ArrivalOrigin::Capability {
                life: (),
                sender: circular_runtime::CapabilitySender::System(
                    circular_plan::SystemActor::Edit,
                ),
                question: question.clone(),
                right: circular_runtime::CapabilityRight::Answer,
                correlation: *correlation,
            },
            row.stamp().clone(),
            Causality::Source,
        ),
        ArrivalOrigin::Capability { .. } => {
            return Err("a member only receives edit answers".into());
        }
    };
    let event = circular_core::admit(
        stream,
        circular_core::Emission::from_runtime(circular_core::emit(payload), causality, None),
        event_stamp,
    )
    .map_err(|error| format!("recorded event: {error:?}"))?;
    Ok(Recorded {
        index: row.index(),
        at: row.stamp().clone(),
        observed_at: row.observed_at(),
        route: row.route_edge().cloned(),
        origin,
        inlet: row.inlet().clone(),
        revision: event.stamp().revision(),
        event,
        emission_body: row.route_edge().map(|_| row.payload().bytes().clone()),
        result: row.result().clone(),
        outcome: None,
    })
}

pub(crate) struct Outcome {
    pub(crate) index: circular_core::ArrivalIndex,
    pub(crate) at: circular_core::Stamp<circular_plan::ActorId>,
    pub(crate) observed_at: circular_core::RecordedInstant,
    pub(crate) outcome: circular_runtime::EffectOutcome<circular_runtime::EffectId>,
}

pub(crate) fn outcome(
    stream: StreamId,
    actor: circular_plan::NamedActorId,
    recorded: Outcome,
) -> Result<Recorded, RecoveryRefusal> {
    let event = super::turn::lifecycle_event(
        stream,
        recorded.at.clone(),
        super::turn::null_payload(),
        &[],
    )?;
    Ok(Recorded {
        index: recorded.index,
        revision: recorded.at.revision(),
        observed_at: recorded.observed_at,
        route: None,
        origin: ArrivalOrigin::EdgeDelivery {
            edge: circular_plan::EdgeId::outcome(actor),
            stamp: recorded.at.clone(),
        },
        inlet: super::actor::outcome_inlet(),
        at: recorded.at,
        event,
        emission_body: None,
        result: circular_runtime::EnvelopeResult::Ok,
        outcome: Some(Box::new(recorded.outcome)),
    })
}

pub(crate) fn timer_fire(
    stream: StreamId,
    index: circular_core::ArrivalIndex,
    at: circular_core::Stamp<circular_plan::ActorId>,
    observed_at: circular_core::RecordedInstant,
    timer: circular_runtime::EffectId,
    payload: circular_actors::ProductPayload,
) -> Result<Recorded, RecoveryRefusal> {
    let event = super::turn::lifecycle_event(stream, at.clone(), payload, &[])?;
    Ok(Recorded {
        index,
        revision: at.revision(),
        observed_at,
        route: None,
        origin: ArrivalOrigin::TimerFire { timer },
        inlet: PortId::try_derived(circular_actors::TIMER_PORT_NAME.to_owned())
            .map_err(|error| format!("timer inlet: {error:?}"))?,
        at,
        event,
        emission_body: None,
        result: circular_runtime::EnvelopeResult::Ok,
        outcome: None,
    })
}

pub(crate) struct Admitted {
    pub(crate) edge: circular_plan::EdgeId,
    pub(crate) inlet: circular_plan::PortId,
    pub(crate) sender: circular_core::Stamp<circular_plan::ActorId>,
    pub(crate) parents: Box<[circular_core::Stamp<circular_plan::ActorId>]>,
    pub(crate) payload: crate::recorded::RecordedPayload,
    pub(crate) result: circular_runtime::EnvelopeResult,
    pub(crate) observed_at: circular_core::RecordedInstant,
}

pub(crate) fn admitted(
    stream: StreamId,
    admitted: &Admitted,
    credits: &std::collections::BTreeMap<circular_plan::EdgeId, super::share::Credit>,
) -> Result<super::Delivery, RecoveryRefusal> {
    let payload = admitted.payload.decode()?;
    let parents = admitted
        .parents
        .iter()
        .map(|parent| EventId::derive(stream, parent.clone()))
        .collect::<Vec<_>>();
    let causality = match parents.len() {
        1 => Causality::Derived(parents.into_iter().next().expect("one parent")),
        _ => Causality::Aggregated(
            CausalParents::try_new(parents)
                .map_err(|error| format!("causal parents: {error:?}"))?,
        ),
    };
    let event = circular_core::admit(
        stream,
        circular_core::Emission::from_runtime(circular_core::emit(payload), causality, None),
        admitted.sender.clone(),
    )
    .map_err(|error| format!("admitted event: {error:?}"))?;
    Ok(super::Delivery {
        edge: admitted.edge.clone(),
        inlet: admitted.inlet.clone(),
        event,
        encoded: admitted.payload.bytes().clone(),
        result: admitted.result.clone(),
        credit: credits
            .get(&admitted.edge.reference_declaration())
            .and_then(|credit| credit.clone().try_acquire_owned().ok()),
    })
}
