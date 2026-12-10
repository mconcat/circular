//! Strict daemon projection for live runtime approval custody.

use super::ledger::projection::{ProjectionRecord, ProjectionSnapshot};
use circular_actors::FailureDetail;
use circular_core::Value;
use circular_plan::{ActorId, InstanceKey, LocalKey, ScopeSeg, SystemActor};
use circular_protocol::approval_payload::{
    ApprovalCause, ApprovalDecisionOutcome, ApprovalDecisionReceipt, ApprovalEmitterIdentity,
    ApprovalOpenState, ApprovalProducerAvailability, ApprovalQueueAnchor, ApprovalQueuePersistence,
    ApprovalQueuePersistenceUnavailable, ApprovalQueueRow, approval_decision_receipt_value,
    approval_queue_anchor_value, approval_queue_row_value,
};
use circular_protocol::declaration_payload::Rejected;
use circular_protocol::rejection_code::RejectionReason;
use circular_protocol::scope_identity::ScopeSegment as WireScopeSegment;
use circular_runtime::{ApprovalRequestOutcome, OpenApprovalState};
use engine::execution_profile::ProductExecutionProfile;
use engine::{RuntimeApprovalDecision, RuntimeApprovalQueueSnapshot, RuntimeApprovalRow};

pub(crate) fn queue_snapshot(
    snapshot: RuntimeApprovalQueueSnapshot,
    producer: ApprovalProducerAvailability,
    project: [u8; 32],
    queue: &engine::RuntimeApprovalQueue,
    profile: &ProductExecutionProfile,
) -> Result<ProjectionSnapshot, String> {
    if !matches!(producer, ApprovalProducerAvailability::Available) && !snapshot.rows().is_empty() {
        return Err("approval queue has rows while the product producer is unavailable".to_owned());
    }
    let anchor = approval_queue_anchor_value(&ApprovalQueueAnchor {
        producer,
        persistence: match snapshot.persistence() {
            engine::RuntimeApprovalPersistence::Durable => ApprovalQueuePersistence::Durable,
            engine::RuntimeApprovalPersistence::Unavailable(
                engine::RuntimeApprovalPersistenceUnavailable::PendingOutcomeRouteIsProcessLocal,
            ) => ApprovalQueuePersistence::Unavailable(
                ApprovalQueuePersistenceUnavailable::PendingOutcomeRouteIsProcessLocal,
            ),
        },
    })
    .map_err(|error| format!("approval anchor: {error:?}"))?;
    let records = snapshot
        .rows()
        .iter()
        .map(|row| {
            let row = project_row(row, project, queue, profile)?;
            let position = circular_core::encode(
                &row.item,
                circular_core::Ceilings::for_boundary(circular_core::Boundary::Identity),
            )
            .map_err(|error| format!("effect key: {error:?}"))?;
            let value = approval_queue_row_value(&row)
                .map_err(|error| format!("approval row: {error:?}"))?;
            Ok(ProjectionRecord::positioned(position, value))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(ProjectionSnapshot::recorded(anchor, records, Vec::new()))
}

/// Projects the recorded approval answer for the records subscription.
pub(crate) fn decision_receipt(
    item: circular_runtime::EffectId,
    decision: RuntimeApprovalDecision,
) -> Result<Value, String> {
    decision_result(item, decision).map_err(|rejected| rejected.message)
}

pub(crate) fn decision_result(
    item: circular_runtime::EffectId,
    decision: RuntimeApprovalDecision,
) -> Result<Value, Rejected> {
    let reject = |message: String| {
        RejectionReason::Unresolved.reject(circular_protocol::Partition::LedgerTransition, message)
    };
    let reject_key = |detail: FailureDetail| reject(detail.code().to_owned());
    let outcome = match decision {
        RuntimeApprovalDecision::Applied(ApprovalRequestOutcome::Approved(ticket)) => {
            ApprovalDecisionOutcome::Approved {
                ledger_item: key_value(ticket.ledger_item()).map_err(reject_key)?,
                target_effect: key_value(ticket.target_effect()).map_err(reject_key)?,
            }
        }
        RuntimeApprovalDecision::Applied(ApprovalRequestOutcome::Denied) => {
            ApprovalDecisionOutcome::Denied
        }
        RuntimeApprovalDecision::Rejected => {
            return Err(
                reject("approval item already has a terminal decision".into())
                    .at(FailureDetail::APPROVAL_TERMINAL_DECISION.to_value()),
            );
        }
        RuntimeApprovalDecision::Unknown => {
            return Err(
                reject("approval item is not pending in the standing pipeline".into())
                    .at(FailureDetail::APPROVAL_NOT_PENDING.to_value()),
            );
        }
    };
    approval_decision_receipt_value(&ApprovalDecisionReceipt {
        item: key_value(&item).map_err(reject_key)?,
        outcome,
    })
    .map_err(|error| reject(format!("approval decision receipt: {error:?}")))
}

pub(crate) fn actor_event_approval(
    fact: engine::effect_outcome_record::RecordedApproval,
) -> Result<(&'static str, Value), FailureDetail> {
    use circular_protocol::actor_events::ApprovalDecisionKind as Kind;
    use engine::effect_outcome_record::RecordedApproval;
    let object =
        |fields: Vec<(&str, Value)>| Value::object(fields).expect("distinct approval fields");
    match fact {
        RecordedApproval::Decision { item, decision } => {
            let mut fields = vec![("item", key_value(&item)?)];
            match decision {
                ApprovalRequestOutcome::Approved(ticket) => {
                    fields.push(("decision", Value::string(Kind::Approved.as_str())));
                    fields.push(("target_effect", key_value(ticket.target_effect())?));
                }
                ApprovalRequestOutcome::Denied => {
                    fields.push(("decision", Value::string(Kind::Denied.as_str())));
                }
            }
            Ok(("approval", object(fields)))
        }
        RecordedApproval::Ticket(ticket) => Ok((
            "ticket",
            object(vec![("item", key_value(ticket.ledger_item())?)]),
        )),
    }
}

fn project_row(
    row: &RuntimeApprovalRow,
    project: [u8; 32],
    queue: &engine::RuntimeApprovalQueue,
    profile: &ProductExecutionProfile,
) -> Result<ApprovalQueueRow, String> {
    use engine::restart_custody_codec::ApprovalTarget;

    let (summary, widenings, approval_path) = match row.summary() {
        ApprovalTarget::Effect(term) => (super::approval_effect::summary(term), None, None),
        ApprovalTarget::Edit(index) => {
            let edit = super::approval_effect::edit_approval(queue, *index, profile)?;
            (edit.summary, Some(edit.widenings), edit.approval_path)
        }
    };
    Ok(ApprovalQueueRow {
        item: key_value(&row.item()).map_err(|detail| detail.code())?,
        project,
        emitter: emitter(row.emitter())?,
        target_effect: key_value(&row.target_effect()).map_err(|detail| detail.code())?,
        state: match row.state() {
            OpenApprovalState::Requested => ApprovalOpenState::Requested,
            OpenApprovalState::Approved(ticket) => ApprovalOpenState::Approved {
                ledger_item: key_value(ticket.ledger_item()).map_err(|detail| detail.code())?,
                target_effect: key_value(ticket.target_effect()).map_err(|detail| detail.code())?,
            },
        },
        summary,
        widenings,
        approval_path,
        cause: cause(row.emitter(), row.cause()),
    })
}

pub(crate) fn cause(
    actor: &ActorId,
    index: Option<circular_core::ArrivalIndex>,
) -> Option<ApprovalCause> {
    let index = index?;
    let ActorId::Scoped {
        scope,
        local: LocalKey::Named(name),
    } = actor
    else {
        return None;
    };
    Some(ApprovalCause {
        actor: circular_runtime::product_identity::wire_named_actor(
            &circular_plan::NamedActorId::new(scope.clone(), name.clone()),
        ),
        index: index.get(),
    })
}

pub(crate) fn emitter(actor: &ActorId) -> Result<ApprovalEmitterIdentity, String> {
    Ok(match actor {
        ActorId::Scoped { scope, local } => {
            let scope = scope
                .segments()
                .iter()
                .map(scope_segment)
                .collect::<Result<Vec<_>, _>>()?;
            match local {
                LocalKey::Named(name) => ApprovalEmitterIdentity::Named {
                    scope,
                    local: name.as_str().to_owned(),
                },
                LocalKey::Ephemeral(uuid) => ApprovalEmitterIdentity::Ephemeral {
                    scope,
                    uuid: *uuid.as_bytes(),
                },
            }
        }
        ActorId::System(SystemActor::Stream) => ApprovalEmitterIdentity::SystemStream,
        ActorId::System(SystemActor::Heartbeat) => ApprovalEmitterIdentity::SystemHeartbeat,
        ActorId::System(SystemActor::Pipeline) => {
            return Err("Pipeline only records events and cannot issue approval requests".into());
        }
        ActorId::System(SystemActor::Edit) => {
            return Err("Edit only records events and cannot issue approval requests".into());
        }
    })
}

fn scope_segment(segment: &ScopeSeg) -> Result<WireScopeSegment, String> {
    if let ScopeSeg::Instance {
        key: InstanceKey::Tuple(values),
        ..
    } = segment
        && values.is_empty()
    {
        return Err("runtime approval emitter has an empty instance tuple".to_owned());
    }
    Ok(circular_runtime::product_identity::wire_scope_segment(
        segment,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_core::Tick;
    use circular_plan::{Name, ScopeId};
    use circular_protocol::approval_payload::{
        ApprovalProducerUnavailable, decode_approval_queue_anchor,
    };
    use engine::RuntimeApprovalQueue;

    #[test]
    fn producer_unavailable_is_not_an_empty_available_queue() {
        let snapshot = queue_snapshot(
            RuntimeApprovalQueue::new().snapshot().unwrap(),
            ApprovalProducerAvailability::Unavailable(
                ApprovalProducerUnavailable::NoRegisteredApprovalEmitter,
            ),
            [0; 32],
            &RuntimeApprovalQueue::new(),
            &ProductExecutionProfile::default(),
        )
        .unwrap();
        assert!(snapshot.records.is_empty());
        assert!(matches!(
            decode_approval_queue_anchor(snapshot.anchor)
                .unwrap()
                .producer,
            ApprovalProducerAvailability::Unavailable(
                ApprovalProducerUnavailable::NoRegisteredApprovalEmitter
            )
        ));
    }
}

pub(crate) use engine::effect_outcome_record::effect_key_value as key_value;

/// The same boundary in the receiving direction — a decision arrives carrying
/// the carrier and is answered by the runtime, which speaks `EffectId`.
pub(crate) fn key_from_value(value: &Value) -> Result<circular_runtime::EffectId, String> {
    let bytes = circular_core::encode(
        value,
        circular_core::Ceilings::for_boundary(circular_core::Boundary::Identity),
    )
    .map_err(|e| format!("effect key: {e:?}"))?;
    circular_runtime::EffectId::decode(&bytes).map_err(|e| e.to_string())
}
