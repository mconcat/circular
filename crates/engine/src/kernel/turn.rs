
use super::ProductEvent;
use super::inlet::Recorded;
use super::share::InletWire;
use crate::inlet_preprocess::Element;
use circular_actors::ProductPayload;
use circular_core::{ActorType, ArrivalIndex, Emission, EventId, RecordedInstant};
use circular_plan::{ActorId, Config, Incarnation, PortId};
use circular_runtime::{
    ActorContext, ActorEffect, ActorInput, ArrivalOrigin, EffectId, EmittingActor, EnvelopeResult,
};
use circular_store::StreamId;
use std::panic::{AssertUnwindSafe, catch_unwind};

pub(crate) struct ProductTypes;

impl circular_runtime::ActorTypes for ProductTypes {
    type Stream = StreamId;
    type Event = super::ProductEvent;
    type Payload = ProductPayload;
    type EffectId = circular_runtime::EffectId;
    type StateVersion = u16;
    type Observation = circular_actors::ProductObservation;
    type Grants = Grants;

    fn payload(event: &Self::Event) -> &Self::Payload {
        event.payload()
    }
}
pub(crate) type ProductActor = circular_actors::ProductActor<ProductTypes>;
pub(crate) type Grants = crate::tap_pilot::TapPilotGrantBundle;
pub(crate) type InputOrigin = ArrivalOrigin<ActorId, std::convert::Infallible, EffectId>;

pub(crate) struct Behavior {
    pub(crate) execution: Option<std::sync::Arc<crate::execution_profile::ProductExecutionProfile>>,
    pub(crate) id: ActorId,
    pub(crate) actor_type: ActorType,
    pub(crate) incarnation: Incarnation<StreamId>,
    pub(crate) config: Config,
    pub(crate) folded: Option<circular_runtime::FoldedConfig>,
    pub(crate) grants: Option<Grants>,
    pub(crate) actor: Option<ProductActor>,
    pub(crate) effects: Option<Box<super::effect::EffectPort>>,
    pub(crate) timers: super::effect::Timers,
    pub(crate) approval: crate::actor_approval::ApprovalDemand,
    pub(crate) source: Option<super::source::Plan>,
}

pub(crate) fn preprocess(wire: &InletWire, arrival: &Recorded) -> Vec<Element<ProductPayload>> {
    wire.shape.program.apply_result_to_inlet(
        arrival.event.payload(),
        &arrival.result,
        wire.accepts_result,
    )
}

pub(crate) enum Hooked {
    Effects(Vec<ActorEffect<ProductPayload>>),
    Panicked,
}

impl Behavior {
    pub(crate) fn waiting(
        &self,
    ) -> Option<(
        circular_protocol::actor_events::ActorHealthReason,
        RecordedInstant,
    )> {
        circular_runtime::EditableActor::waiting(self.actor.as_ref()?)
    }

    pub(crate) fn born_at(&mut self, sequence: u64) {
        let mut generations = self.incarnation.generations().to_vec();
        *generations.last_mut().expect("an actor generation") =
            circular_plan::Generation::new(sequence);
        self.incarnation = Incarnation::new(
            *self.incarnation.stream(),
            self.incarnation.actor().clone(),
            circular_plan::GenerationVector::for_actor(self.incarnation.actor(), generations)
                .expect("unchanged generation vector length"),
        );
    }

    pub(crate) fn owns_pending_reply(&self, inlet: &PortId, payload: &ProductPayload) -> bool {
        self.actor
            .as_ref()
            .is_some_and(|actor| actor.owns_pending_reply(inlet, payload))
    }

    pub(crate) fn on_arrival(
        &mut self,
        arrival: &Recorded,
        origin: &InputOrigin,
        inputs: Vec<(ProductPayload, EnvelopeResult)>,
    ) -> Hooked {
        if self.actor.is_none() {
            return Hooked::Effects(Vec::new());
        }
        let stream = self.incarnation.stream().clone();
        let inputs: Vec<ActorInput<ProductEvent>> = inputs
            .into_iter()
            .map(|(payload, result)| {
                let event = project(&stream, &arrival.event, payload)
                    .with_recorded_instant(Some(arrival.observed_at));
                ActorInput::new(arrival.inlet.clone(), event)
                    .with_arrival(arrival.index, arrival.route.clone(), origin.clone())
                    .with_result(result)
            })
            .collect();
        let context = ActorContext::new(
            &self.id,
            &self.incarnation,
            &self.config,
            self.grants.as_ref().expect("standing grants"),
        );
        let Some(actor) = self.actor.as_mut() else {
            return Hooked::Effects(Vec::new());
        };
        match catch_unwind(AssertUnwindSafe(|| {
            inputs
                .iter()
                .flat_map(|input| {
                    <ProductActor as EmittingActor<ProductTypes, ProductPayload>>::on_event(
                        actor, input, &context,
                    )
                    .into_iter()
                })
                .collect::<Vec<_>>()
        })) {
            Ok(effects) => Hooked::Effects(effects),
            Err(_) => Hooked::Panicked,
        }
    }

    pub(crate) fn on_outcome(
        &mut self,
        outcome: &circular_runtime::EffectOutcome<EffectId>,
        index: ArrivalIndex,
        observed_at: RecordedInstant,
    ) -> Hooked {
        if self.actor.is_none() {
            return Hooked::Effects(Vec::new());
        }
        let term = self
            .effects
            .as_ref()
            .and_then(|p| p.recorded(outcome.correlation()))
            .and_then(|(_, t)| t);
        let context = ActorContext::new(
            &self.id,
            &self.incarnation,
            &self.config,
            self.grants.as_ref().expect("standing grants"),
        )
        .with_effect(term.as_ref())
        .with_effect_identity(outcome.correlation())
        .with_arrival(index, observed_at);
        let Some(actor) = self.actor.as_mut() else {
            return Hooked::Effects(Vec::new());
        };
        match catch_unwind(AssertUnwindSafe(|| {
            <ProductActor as EmittingActor<ProductTypes, ProductPayload>>::on_outcome(
                actor, outcome, &context,
            )
            .into_iter()
            .collect::<Vec<_>>()
        })) {
            Ok(effects) => Hooked::Effects(effects),
            Err(_) => Hooked::Panicked,
        }
    }

    pub(crate) fn note_issued(&mut self, id: &EffectId) {
        if let Some(actor) = self.actor.as_mut() {
            <ProductActor as EmittingActor<ProductTypes, ProductPayload>>::on_issued(actor, id);
        }
    }

    pub(crate) fn on_lifecycle(
        &mut self,
        life: circular_runtime::ActorLifecycle,
        index: ArrivalIndex,
        observed_at: RecordedInstant,
    ) -> Hooked {
        if self.actor.is_none() {
            return Hooked::Effects(Vec::new());
        }
        let context = ActorContext::new(
            &self.id,
            &self.incarnation,
            &self.config,
            self.grants.as_ref().expect("standing grants"),
        )
        .with_arrival(index, observed_at);
        let Some(actor) = self.actor.as_mut() else {
            return Hooked::Effects(Vec::new());
        };
        match catch_unwind(AssertUnwindSafe(|| {
            <ProductActor as EmittingActor<ProductTypes, ProductPayload>>::on_lifecycle(
                actor, life, &context,
            )
            .into_iter()
            .collect::<Vec<_>>()
        })) {
            Ok(effects) => Hooked::Effects(effects),
            Err(_) => Hooked::Panicked,
        }
    }

    pub(crate) fn on_answer(
        &mut self,
        question: &[u8],
        result: &circular_protocol::declaration_payload::CommandResult,
        index: ArrivalIndex,
        observed_at: RecordedInstant,
    ) -> Hooked {
        if self.actor.is_none() {
            return Hooked::Effects(Vec::new());
        }
        let context = ActorContext::new(
            &self.id,
            &self.incarnation,
            &self.config,
            self.grants.as_ref().expect("standing grants"),
        )
        .with_arrival(index, observed_at);
        let Some(actor) = self.actor.as_mut() else {
            return Hooked::Effects(Vec::new());
        };
        match catch_unwind(AssertUnwindSafe(|| {
            <ProductActor as EmittingActor<ProductTypes, ProductPayload>>::on_answer(
                actor, question, result, &context,
            )
            .into_iter()
            .collect::<Vec<_>>()
        })) {
            Ok(effects) => Hooked::Effects(effects),
            Err(_) => Hooked::Panicked,
        }
    }

    pub(crate) fn hand_over(&mut self, to: &mut Behavior) -> bool {
        match (self.actor.as_mut(), to.actor.as_mut()) {
            (Some(from), Some(to)) => {
                <ProductActor as circular_runtime::EditableActor>::hand_over(from, to)
            }
            _ => false,
        }
    }

    pub(crate) fn on_adopted(
        &mut self,
        index: ArrivalIndex,
        observed_at: RecordedInstant,
    ) -> Hooked {
        if self.actor.is_none() {
            return Hooked::Effects(Vec::new());
        }
        let context = ActorContext::new(
            &self.id,
            &self.incarnation,
            &self.config,
            self.grants.as_ref().expect("standing grants"),
        )
        .with_arrival(index, observed_at);
        let Some(actor) = self.actor.as_mut() else {
            return Hooked::Effects(Vec::new());
        };
        match catch_unwind(AssertUnwindSafe(|| {
            <ProductActor as EmittingActor<ProductTypes, ProductPayload>>::on_adopted(
                actor, &context,
            )
            .into_iter()
            .collect::<Vec<_>>()
        })) {
            Ok(effects) => Hooked::Effects(effects),
            Err(_) => Hooked::Panicked,
        }
    }

    pub(crate) fn absorbs(&mut self, folded: Option<&circular_runtime::FoldedConfig>) -> bool {
        let (Some(actor), Some(folded)) = (self.actor.as_mut(), folded) else {
            return false;
        };
        <ProductActor as circular_runtime::EditableActor>::on_config_change(actor, folded)
            == circular_runtime::ConfigChangeOutcome::Absorbed
    }

    pub(crate) fn state(&self) -> Result<Option<circular_runtime::ActorState<u16>>, &'static str> {
        let Some(actor) = self.actor.as_ref() else {
            return Err("config_unresolved");
        };
        let state = <ProductActor as circular_runtime::EditableActor>::try_checkpoint(actor)
            .map_err(|_| "hook_state_encode_failed")?;
        if state.is_none() && !<ProductActor as circular_runtime::EditableActor>::stateless(actor) {
            return Err("hook_state_unavailable");
        }
        Ok(state)
    }

    pub(crate) fn restore_state(
        &mut self,
        state: circular_runtime::ActorState<u16>,
    ) -> Result<(), String> {
        <ProductActor as circular_runtime::EditableActor>::restore(
            self.actor.as_mut().ok_or("config_unresolved")?,
            state,
        )
        .map_err(|error| format!("{error:?}"))
    }

    pub(crate) fn observed_slots(&self) -> Box<[circular_core::Value]> {
        self.actor
            .as_ref()
            .and_then(<ProductActor as EmittingActor<ProductTypes, ProductPayload>>::observe)
            .map_or_else(
                || Box::new([]) as Box<[circular_core::Value]>,
                |observed| observed.slots(),
            )
    }

    pub(crate) fn instance_disposition(
        &mut self,
        intent: &circular_runtime::InstanceIntent,
        disposition: circular_runtime::InstanceDisposition,
    ) -> Option<circular_runtime::ScheduleSpec> {
        <ProductActor as circular_runtime::EditableActor>::on_instance_disposition(
            self.actor.as_mut()?,
            intent,
            disposition,
        )
    }

    pub(crate) fn accepts(&self, inlet: &PortId) -> bool {
        inlet.as_str() == "_config"
            || self.actor.as_ref().is_some_and(|actor| {
                <ProductActor as EmittingActor<ProductTypes, ProductPayload>>::accepts(actor, inlet)
            })
    }
}

fn project(stream: &StreamId, original: &ProductEvent, payload: ProductPayload) -> ProductEvent {
    if original.payload() == &payload {
        return original.clone();
    }
    circular_core::admit(
        stream.clone(),
        Emission::from_runtime(
            circular_core::emit(payload),
            original.causality().clone(),
            original.operation().cloned(),
        ),
        original.stamp().clone(),
    )
    .expect("a projection keeps the admitted causality of its original")
}

pub(crate) fn emission_event(
    stream: &StreamId,
    cause: &ProductEvent,
    payload: ProductPayload,
    stamp: circular_core::Stamp<ActorId>,
) -> Result<ProductEvent, circular_core::AdmissionError<ActorId>> {
    let parent: EventId<StreamId, ActorId> = cause.id();
    circular_core::admit(
        stream.clone(),
        Emission::from_runtime(
            circular_core::emit(payload),
            circular_core::Causality::Derived(parent),
            cause.operation().cloned(),
        ),
        stamp,
    )
}

pub(crate) fn null_payload() -> ProductPayload {
    ProductPayload::new(
        circular_actors::GroundShape::try_new(circular_actors::Shape::Any)
            .expect("Any has no type variable"),
        circular_actors::ProductValue::Null,
    )
}

pub(crate) fn correlation_payload(correlation: u64) -> ProductPayload {
    ProductPayload::new(
        circular_actors::GroundShape::try_new(circular_actors::Shape::Base(
            circular_actors::BaseShape::UInt,
        ))
        .expect("UInt is ground"),
        circular_actors::ProductValue::UInt(correlation),
    )
}

pub(crate) fn lifecycle_event(
    stream: StreamId,
    at: circular_core::Stamp<ActorId>,
    payload: ProductPayload,
    parents: &[circular_core::Stamp<ActorId>],
) -> Result<ProductEvent, String> {
    let parents: Vec<_> = parents
        .iter()
        .map(|at| EventId::derive(stream, at.clone()))
        .collect();
    let causality = match parents.as_slice() {
        [parent] => circular_core::Causality::Derived(parent.clone()),
        _ => circular_core::Causality::Aggregated(
            circular_core::CausalParents::try_new(parents)
                .map_err(|error| format!("lifecycle parents: {error:?}"))?,
        ),
    };
    circular_core::admit(
        stream,
        Emission::from_runtime(circular_core::emit(payload), causality, None),
        at,
    )
    .map_err(|error| format!("lifecycle event: {error:?}"))
}

pub(crate) fn lifecycle_payload(life: &super::actor::Life) -> ProductPayload {
    use super::actor::Life;
    use circular_actors::ProductValue as V;
    let fields = match life {
        Life::Activate => vec![V::UInt(0)],
        Life::Become(_) => vec![V::UInt(1)],
        Life::Stop(consumed) => vec![V::UInt(2), V::UInt(consumed.get())],
        Life::Pause { force, consumed } => {
            vec![V::UInt(3), V::Bool(*force), V::UInt(consumed.get())]
        }
        Life::Resume => vec![V::UInt(4)],
        Life::Close => vec![V::UInt(5)],
        Life::Reopen => vec![V::UInt(6)],
    };
    ProductPayload::new(
        circular_actors::GroundShape::try_new(circular_actors::Shape::Any)
            .expect("Any has no type variable"),
        V::Array(fields),
    )
}

pub(crate) fn lifecycle(
    inlet: &PortId,
    value: &circular_actors::ProductValue,
) -> Result<Option<super::actor::Life>, String> {
    use super::actor::Life;
    use circular_actors::ProductValue as V;
    if !super::actor::is_lifecycle(inlet) {
        return Ok(None);
    }
    let V::Array(fields) = value else {
        return Err("lifecycle arrival requires a tagged body".into());
    };
    let life = match fields.as_slice() {
        [V::UInt(0)] => Life::Activate,
        [V::UInt(1)] => Life::Become(None),
        [V::UInt(2), V::UInt(consumed)] => Life::Stop(circular_core::ArrivalIndex::new(*consumed)),
        [V::UInt(3), V::Bool(force), V::UInt(consumed)] => Life::Pause {
            force: *force,
            consumed: circular_core::ArrivalIndex::new(*consumed),
        },
        [V::UInt(4)] => Life::Resume,
        [V::UInt(5)] => Life::Close,
        [V::UInt(6)] => Life::Reopen,
        _ => return Err("lifecycle arrival has an unknown kind or invalid fields".into()),
    };
    Ok(Some(life))
}
