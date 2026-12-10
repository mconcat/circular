//! Unrecorded fragments from the session effect resolved once at subscription open.
use super::*;
use engine::harness_session::{SignalEnd, SignalReceiver, signal_channel};

pub(crate) struct Feed {
    receiver: SignalReceiver,
    delivered: u64,
}
pub(crate) fn open(
    open: &circular_protocol::subscription_payload::Subscribe,
    correlation: u32,
    execution: &crate::daemon::root_execution::Execution,
    wake: &std::sync::Arc<engine::wake::Wake>,
    live: &mut Option<Subscription>,
) -> CommandResult {
    if let Some(failure) = execution.failure() {
        return CommandResult::Rejected(failure.reject(Partition::Subscription));
    }
    let reject = |reason: RejectionReason, message: &str| {
        CommandResult::Rejected(reason.reject(Partition::Subscription, message.to_owned()))
    };
    if open.lens.is_some() {
        return reject(
            RejectionReason::Malformed,
            "signals do not support a replay lens",
        );
    }
    let actor = circular_protocol::scope_identity::decode_plan_actor_key(open.args.clone())
        .ok()
        .and_then(|key| circular_runtime::product_identity::named_actor_from_wire(&key).ok());
    let Some(actor) = actor else {
        return reject(RejectionReason::Malformed, "signal args must name an actor");
    };
    let Some(system) = execution.standing() else {
        return reject(RejectionReason::Unresolved, "the actor is not standing");
    };
    let (subscriber, receiver) = signal_channel(wake.clone());
    if !matches!(system.pipeline.session_signal(&actor, subscriber), Ok(true)) {
        return reject(RejectionReason::Unresolved, "the actor is not standing");
    }
    *live = Some(Subscription {
        source: SubscriptionSource::SessionSignal {
            feed: Feed {
                receiver,
                delivered: 0,
            },
        },
        diagnostics: Default::default(),
        flow: credit_flow(0),
        correlation,
        lens: None,
    });
    CommandResult::Accepted(Accepted::Nothing)
}
pub(super) fn pump(
    stream: &mut impl LocalByteStream<Error = std::io::Error>,
    feed: &mut Feed,
    flow: &mut FlowFsm,
    correlation: u32,
) -> Result<PumpResult, SessionIoError> {
    loop {
        if let Some(end) = feed.receiver.ended() {
            let (fsm, reason) = match end {
                SignalEnd::Gone => (FsmEndReason::TargetGone, SubscriptionEndReason::TargetGone),
            };
            let _ = flow.end(fsm, 0);
            write_subscription_end_at(
                stream,
                correlation,
                &SubscriptionEnded {
                    reason,
                    code: 0,
                    anchor: feed.delivered.to_be_bytes().to_vec(),
                },
            )?;
            return Ok(PumpResult::Ended);
        }
        if flow.credit().0 == 0 {
            return Ok(PumpResult::Open {
                pending: u64::from(feed.receiver.pending()),
            });
        }
        let Some(fragment) = feed.receiver.receive() else {
            return Ok(PumpResult::Open { pending: 0 });
        };
        let frame = SubscriptionFrame::Signal {
            origin: FrameOrigin::Live,
            payload: Value::object([
                ("rows", Value::Int(i64::from(fragment.size.rows.get()))),
                ("cols", Value::Int(i64::from(fragment.size.cols.get()))),
                ("bytes", Value::Bytes(fragment.bytes)),
            ])
            .expect("unique terminal fragment fields"),
        };
        match write_subscription_frame_at(stream, correlation, &frame, flow, feed.delivered + 1) {
            Ok(true) => {
                feed.delivered += 1;
            }
            Ok(false) => return Ok(PumpResult::Open { pending: 1 }),
            Err(FrameFailure::Rejected(reason)) => {
                return withdraw_subscription(stream, flow, correlation, reason, None);
            }
            Err(FrameFailure::Closed) => return Ok(PumpResult::Ended),
            Err(FrameFailure::Transport(error)) => return Err(error),
        }
    }
}
