
use std::collections::BTreeMap;

use circular_core::{RecordedInstant, Stamp};
use circular_plan::{ActorId, EdgeId, NamedActorId};
use circular_protocol::actor_events::{
    ActorHealthReason, ActorHealthReasonCode, ActorHealthState, ActorHealthTransition, MailboxDepth,
};
use circular_runtime::DeadLetterReason;

use crate::mailbox_pressure::MailboxPressure;

#[derive(Clone, Debug, PartialEq)]
pub struct HealthFact {
    pub actor: NamedActorId,
    pub state: ActorHealthState,
    pub reason: Option<ActorHealthReason>,
    pub since: RecordedInstant,
    pub mailbox_depths: Option<Vec<(EdgeId, usize)>>,
    pub at: Stamp<ActorId>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HealthEntry {
    pub(crate) state: ActorHealthState,
    pub(crate) reason: Option<ActorHealthReason>,
    pub(crate) since: RecordedInstant,
    pub(crate) mailbox_depths: Option<Vec<(EdgeId, usize)>>,
}

#[derive(Default)]
pub(crate) struct ActorHealth {
    recorded: Option<(ActorHealthState, Option<ActorHealthReason>)>,
    depths: BTreeMap<EdgeId, usize>,
    awaited: BTreeMap<circular_runtime::EffectId, RecordedInstant>,
    failures: Vec<(ActorHealthReason, RecordedInstant)>,
    arrived: Option<RecordedInstant>,
    condition: Option<(ActorHealthReason, RecordedInstant)>,
}

impl ActorHealth {
    pub(crate) fn submitted(&mut self, effect: circular_runtime::EffectId, at: RecordedInstant) {
        self.awaited.entry(effect).or_insert(at);
    }

    pub(crate) fn resumed(&mut self) {
        self.recorded = Some((ActorHealthState::Running, None));
    }

    pub(crate) fn settled(&mut self, effect: &circular_runtime::EffectId) {
        self.awaited.remove(effect);
    }

    pub(crate) fn arrived(&mut self, at: RecordedInstant) {
        self.arrived = Some(at);
    }

    pub(crate) fn failed(&mut self, reason: ActorHealthReason, at: RecordedInstant) {
        self.failures.push((reason, at));
    }

    fn depth_values(&self) -> Option<Vec<(EdgeId, usize)>> {
        (!self.depths.is_empty()).then(|| {
            self.depths
                .iter()
                .map(|(edge, depth)| (edge.clone(), *depth))
                .collect()
        })
    }

    fn record(
        &mut self,
        state: ActorHealthState,
        reason: Option<ActorHealthReason>,
        since: RecordedInstant,
        out: &mut Vec<HealthEntry>,
    ) {
        let fact = (state, reason);
        if self.recorded.as_ref() == Some(&fact) {
            return;
        }
        out.push(HealthEntry {
            state: fact.0,
            reason: fact.1.clone(),
            since,
            mailbox_depths: self.depth_values(),
        });
        self.recorded = Some(fact);
    }

    fn blocked(&self) -> Option<(ActorHealthState, Option<ActorHealthReason>, RecordedInstant)> {
        if let Some((reason, since)) = &self.condition {
            let state = if reason.code.waits() {
                ActorHealthState::Waiting
            } else {
                ActorHealthState::Failed
            };
            return Some((state, Some(reason.clone()), *since));
        }
        self.awaited
            .values()
            .min()
            .map(|since| (ActorHealthState::Waiting, None, *since))
    }

    pub(crate) fn set_condition(
        &mut self,
        condition: Option<(ActorHealthReason, RecordedInstant)>,
    ) -> bool {
        let changed = self.condition != condition;
        self.condition = condition;
        changed
    }

    pub(crate) fn waiting(&mut self, restated: bool, at: RecordedInstant) -> Vec<HealthEntry> {
        let mut out = Vec::new();
        if let Some((state, reason, since)) = self.blocked() {
            if restated {
                self.recorded = None;
            }
            self.record(state, reason, since, &mut out);
        } else if matches!(self.recorded, Some((ActorHealthState::Waiting, _))) {
            self.record(ActorHealthState::Running, None, at, &mut out);
        }
        out
    }

    pub(crate) fn lifecycle(
        &mut self,
        state: ActorHealthState,
        reason: Option<ActorHealthReason>,
        at: RecordedInstant,
    ) -> Vec<HealthEntry> {
        let mut out = Vec::new();
        self.record(state, reason, at, &mut out);
        out
    }

    pub(crate) fn pressure(&mut self, observed: Vec<MailboxPressure>) -> Vec<HealthEntry> {
        let Some(last) = observed.last().map(|pressure| pressure.observed_at) else {
            return Vec::new();
        };
        let mut overflow = false;
        for pressure in observed {
            overflow |= pressure.overflow;
            self.depths.insert(pressure.edge, pressure.depth);
        }
        let mut out = Vec::new();
        if overflow {
            self.record(
                ActorHealthState::Backpressure,
                Some(ActorHealthReason {
                    code: ActorHealthReasonCode::Capacity,
                    detail: circular_core::Value::Null,
                }),
                last,
                &mut out,
            );
        } else if self.depths.values().all(|depth| *depth == 0)
            && matches!(self.recorded, Some((ActorHealthState::Backpressure, _)))
        {
            match self.blocked() {
                Some((state, reason, since)) => self.record(state, reason, since, &mut out),
                None => self.record(ActorHealthState::Running, None, last, &mut out),
            }
        }
        out
    }

    pub(crate) fn turn_end(&mut self) -> Vec<HealthEntry> {
        let failures = std::mem::take(&mut self.failures);
        let arrived = self.arrived.take();
        let mut out = Vec::new();
        for (reason, at) in &failures {
            self.record(
                ActorHealthState::Failed,
                Some(reason.clone()),
                *at,
                &mut out,
            );
        }
        if !failures.is_empty() {
            return out;
        }
        if let Some((state, reason, since)) = self.blocked() {
            self.record(state, reason, since, &mut out);
            return out;
        }
        let queued_under_pressure =
            matches!(self.recorded, Some((ActorHealthState::Backpressure, _)))
                && self.depths.values().any(|depth| *depth > 0);
        if failures.is_empty()
            && !queued_under_pressure
            && let Some(at) = arrived
        {
            self.record(ActorHealthState::Running, None, at, &mut out);
        }
        out
    }
}

pub(crate) fn dead_letter_actor_failure(reason: &DeadLetterReason) -> Option<ActorHealthReason> {
    match reason {
        DeadLetterReason::Poisoned => Some(ActorHealthReason {
            code: ActorHealthReasonCode::Poisoned,
            detail: circular_core::Value::Null,
        }),
        DeadLetterReason::OutcomeUnclaimed
        | DeadLetterReason::DestinationGone
        | DeadLetterReason::ActorDeclared(_)
        | DeadLetterReason::Processing(_)
        | DeadLetterReason::Capacity
        | DeadLetterReason::SenderRetired => None,
    }
}

/// The selected observation kind and its subject's canonical spelling.
/// Preparation and point readers use this same classification; storage owns subject numbers.
pub(crate) fn selection_subject(
    record: &circular_store::Record<circular_store::ProductStore>,
) -> Result<Option<(u8, Option<Vec<u8>>)>, String> {
    use circular_core::{Boundary, BuiltinObservationName as Kind, Ceilings, Value};
    use circular_store::{ClassKey, ObservationFact, ObservationKey, Record};
    let Record::Observation(observation) = record else {
        return Ok(None);
    };
    let ClassKey::Observation(ObservationKey::StreamItem(_, _, item)) = record.header().key()
    else {
        return Ok(None);
    };
    let kind = *item.kind();
    let subject = match (kind, observation.fact()) {
        (Kind::DiagnosticOccurrence, ObservationFact::Diagnostic(payload)) => {
            let body =
                circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
                    .map_err(|error| format!("pipeline health diagnostic body: {error:?}"))?;
            if !matches!(body.as_object().and_then(|fields| fields.get("kind")),
                Some(Value::String(kind)) if kind == circular_protocol::actor_events::ACTOR_HEALTH_TRANSITION_KIND)
            {
                return Ok(None);
            }
            let transition = circular_protocol::actor_events::decode_actor_health_transition(body)
                .map_err(|error| format!("pipeline health transition: {error:?}"))?
                .ok_or("recorded diagnostic is not a health transition")?;
            let actor =
                circular_protocol::boundary_port::encode_boundary_actor_key(&transition.actor)
                    .map_err(|error| format!("pipeline health actor: {error:?}"))?;
            Some(
                circular_core::encode(&actor, Ceilings::for_boundary(Boundary::Identity))
                    .map_err(|error| format!("pipeline health actor identity: {error:?}"))?,
            )
        }
        (Kind::DeadLetterEntry, ObservationFact::DeadLetter(_)) => {
            let actor = circular_runtime::product_identity::record_actor_value(
                record.header().at().producer(),
            )
            .map_err(|error| format!("rejected input producer: {error:?}"))?;
            Some(
                circular_runtime::product_identity::identity_bytes(&actor)
                    .map_err(|error| format!("rejected input producer identity: {error:?}"))?,
            )
        }
        (Kind::DeadLetterEntry, _) => {
            return Err("expected a DeadLetter observation in the rejected input record".into());
        }
        (Kind::InstanceTransition | Kind::IncarnationTransition, ObservationFact::Lifecycle(_)) => {
            return Ok(None);
        }
        (Kind::InstanceTransition | Kind::IncarnationTransition, _) => {
            return Err(format!("{kind:?} has no lifecycle fact"));
        }
        (Kind::StreamStart, ObservationFact::Lifecycle(_))
        | (Kind::Restart, ObservationFact::Restart(_)) => None,
        (
            Kind::SystemActivationOutcome
            | Kind::SystemRevisionAdoptionOutcome
            | Kind::SystemRecoveryOutcome
            | Kind::SystemPauseAccepted
            | Kind::SystemResumeAccepted,
            _,
        ) if record.header().at().producer()
            == &ActorId::System(circular_plan::SystemActor::Pipeline) =>
        {
            None
        }
        (Kind::EditAccepted, ObservationFact::Lifecycle(_))
        | (Kind::EditRejected, ObservationFact::Diagnostic(_))
            if record.header().at().producer()
                == &ActorId::System(circular_plan::SystemActor::Edit) =>
        {
            None
        }
        _ => return Ok(None),
    };
    Ok(Some((kind.tag(), subject)))
}

pub(crate) type SelectedRecord = (
    circular_store::SelectionAddress,
    circular_store::Record<circular_store::ProductStore>,
);

/// Rebuild each selected commit once, then check every address against its original record.
pub(crate) fn read_selected_records(
    journal: &circular_store::SqliteJournal,
    selections: Vec<circular_store::SelectionAddress>,
) -> Result<Vec<SelectedRecord>, String> {
    let mut commits = BTreeMap::<_, Vec<_>>::new();
    for selection in selections {
        commits
            .entry(selection.sequence)
            .or_default()
            .push(selection);
    }
    let mut reader = circular_store::ProductJournalReader::default();
    let mut records = Vec::new();
    for (sequence, selections) in commits {
        let transaction = reader
            .read_commit(journal, sequence)
            .map_err(|error| error.to_string())?;
        let rows = circular_store::ArrivalProjection::new()
            .project_positions(&transaction)
            .map_err(|error| format!("selected record projection: {error:?}"))?;
        let mut rows = rows.into_iter().collect::<BTreeMap<_, _>>();
        for selection in selections {
            let record = rows
                .remove(&selection.operation)
                .ok_or("selected operation has no record")?
                .into_record();
            if selection_subject(&record)? != Some((selection.kind, selection.subject.clone())) {
                return Err("selected address and record disagree".into());
            }
            records.push((selection, record));
        }
    }
    records.sort_unstable_by_key(|(selection, _)| selection.ordinal);
    Ok(records)
}

pub fn actor_health_record(
    at: Stamp<ActorId>,
    transition: &ActorHealthTransition,
) -> Result<circular_store::Record<circular_store::ProductStore>, String> {
    let value = transition
        .to_value()
        .map_err(|error| format!("actor-health transition does not encode: {error:?}"))?;
    let payload = circular_core::encode(
        &value,
        circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
    )
    .map_err(|error| format!("actor-health transition encoding: {error:?}"))?;
    Ok(circular_store::Record::Observation(
        circular_store::ObservationRecord::diagnostic(
            at,
            circular_store::ObservationBucket::from_millis(transition.since_ms),
            circular_store::RecordOrigin::Stream,
            circular_store::ObservationItemKey::new(
                circular_core::BuiltinObservationName::DiagnosticOccurrence,
                circular_store::OpaqueId::new(0),
            ),
            circular_core::EncodedPayload::new(circular_core::PayloadVersionTag::FIRST, &payload),
        ),
    ))
}

pub fn health_transition(fact: &HealthFact) -> Result<ActorHealthTransition, String> {
    let actor = circular_store::named_actor_value(&fact.actor)
        .map_err(|error| format!("health actor: {error}"))?;
    let actor = circular_protocol::declaration_payload::decode_plan_actor_key(actor)
        .map_err(|error| format!("health actor: {error:?}"))?;
    let mailbox_depths = fact
        .mailbox_depths
        .as_ref()
        .map(|rows| {
            rows.iter()
                .map(|(edge, depth)| {
                    Ok(MailboxDepth {
                        edge: circular_store::edge_value(edge)
                            .map_err(|error| format!("mailbox wire: {error}"))?,
                        depth: u64::try_from(*depth).map_err(|_| "mailbox depth exceeds u64")?,
                    })
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .transpose()?;
    Ok(ActorHealthTransition {
        actor,
        state: fact.state,
        since_ms: fact.since.millis(),
        reason: fact.reason.clone(),
        mailbox_depths,
    })
}

