use crate::daemon::session::LIFECYCLE_RESULT;
use crate::daemon::{approval, ledger};
use circular_core::{Boundary, Ceilings, Value};
use circular_protocol::Partition;
use circular_protocol::approval_payload::ApprovalDecisionValue;
use circular_protocol::declaration_payload::{Accepted, CommandResult, Rejected};
use circular_protocol::rejection_code::RejectionReason;
use circular_protocol::{EnvelopeHeader, LifecycleAccepted, LifecycleResult};

pub(crate) fn decide_decoded_approval(
    item: Value,
    decision: ApprovalDecisionValue,
    owner: Option<engine::RuntimeApprovalQueue>,
) -> CommandResult {
    let Some(queue) = owner else {
        return CommandResult::Rejected(RejectionReason::Unresolved.reject(
            Partition::LedgerTransition,
            "there is no approval queue for this decision".to_owned(),
        ));
    };
    let decision = match decision {
        ApprovalDecisionValue::Approve => circular_runtime::ApprovalDecision::Approve,
        ApprovalDecisionValue::Deny => circular_runtime::ApprovalDecision::Deny,
    };
    let item = match approval::key_from_value(&item) {
        Ok(item) => item,
        Err(_) => {
            return CommandResult::Rejected(RejectionReason::Unresolved.reject(
                Partition::LedgerTransition,
                "approval item is not a canonical EffectId",
            ));
        }
    };
    let applied = match queue.decide(item.clone(), decision) {
        Ok(applied) => applied,
        Err(error) => {
            return CommandResult::Rejected(RejectionReason::Unresolved.reject(
                Partition::LedgerTransition,
                format!("approval decision failed: {error:?}"),
            ));
        }
    };
    match approval::decision_result(item, applied) {
        Ok(receipt) => CommandResult::Accepted(Accepted::Transition(receipt)),
        Err(rejected) => CommandResult::Rejected(rejected),
    }
}

pub(crate) fn answer_run_control(
    stream: &mut impl circular_transport::LocalByteStream<Error = std::io::Error>,
    header: EnvelopeHeader,
    result: LifecycleResult,
) -> Result<(), circular_transport::SessionIoError> {
    crate::daemon::session::answer_encoded(
        stream,
        header,
        LIFECYCLE_RESULT,
        result.encode(Ceilings::for_boundary(Boundary::Wire)),
    )
}

/// Resume is explicit. Recovery success alone does not release a recorded Pause. Every open root's
/// System stands from its creation, so a root before its first edit answers as any other does.
pub(crate) fn start(world: &crate::daemon::read_world::SharedWorld) -> LifecycleResult {
    let prefix = world.read();
    let system = match prefix.system.serving() {
        Ok(system) => system,
        Err(failure) => return LifecycleResult::Rejected(failure.reject(Partition::Lifecycle)),
    };
    match system.pipeline.resume(ledger::RecoveryInterrupt::process()) {
        Ok(crate::kernel::system::Resumed::AlreadyRunning) => run_control_rejected(
            RejectionReason::AlreadyRunning,
            "the pipeline is already running".into(),
            Some("Pause the pipeline before using Resume again".into()),
            None,
        ),
        Ok(crate::kernel::system::Resumed::Accepted(Ok(_))) => {
            LifecycleResult::Accepted(LifecycleAccepted::Resumed)
        }
        Ok(crate::kernel::system::Resumed::Accepted(Err(reason))) => run_control_rejected(
            RejectionReason::LifecyclePersistenceFailed,
            format!("System refused Resume: {reason:?}"),
            None,
            None,
        ),
        Err(error) => open_failed(error.to_string()),
    }
}

/// Pause goes directly to System. The receipt acknowledges its durable acceptance,
/// not a barrier over member application, a second history append, or a world lock.
pub(crate) fn stop(
    world: &crate::daemon::read_world::SharedWorld,
    mode: Option<circular_protocol::PauseMode>,
) -> LifecycleResult {
    let prefix = world.read();
    let system = match prefix.system.serving() {
        Ok(system) => system,
        Err(failure) => return LifecycleResult::Rejected(failure.reject(Partition::Lifecycle)),
    };
    let force = mode == Some(circular_protocol::PauseMode::ForcePause);
    let accepted = system.pipeline.pause(force);
    match accepted {
        Ok(_) => LifecycleResult::Accepted(LifecycleAccepted::Paused),
        Err(reason) => run_control_rejected(
            RejectionReason::LifecyclePersistenceFailed,
            format!("System refused Pause: {reason:?}"),
            None,
            None,
        ),
    }
}

fn open_failed(reason: String) -> LifecycleResult {
    run_control_rejected(RejectionReason::RuntimeOpenFailed, reason, None, None)
}

fn run_control_rejected(
    reason: RejectionReason,
    message: String,
    hint: Option<String>,
    at: Option<Value>,
) -> LifecycleResult {
    LifecycleResult::Rejected(Rejected {
        hint,
        at,
        ..reason.reject(Partition::Lifecycle, message)
    })
}

