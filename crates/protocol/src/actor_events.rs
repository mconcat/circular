
use circular_core::Value;

use crate::boundary_port::{BoundaryPortIdError, encode_boundary_actor_key};
use crate::declaration_payload::{PlanActorKey, decode_plan_actor_key};
use crate::wire_value::{WireError, exhausted, object_from_value, optional, take};

pub const ACTOR_HEALTH_TRANSITION_KIND: &str = "actor_health_transition";
/// The arrival arm's own discriminator. Absence is not this arm — it is a refusal.
pub const ACTOR_ARRIVAL_KIND: &str = "actor_arrival";
/// The emission arm's own discriminator: one row per emission its producer recorded in
/// its own column, whether or not a wire leaves the outlet. `actor` is the producer, `port` the
/// outlet, `at` the emission stamp, `index` the producer's own arrival that caused it and
/// `observed_at_ms` that arrival's recorded instant.
pub const ACTOR_EMISSION_KIND: &str = "actor_emission";

circular_core::closed_table! {
    pub enum ApprovalDecisionKind {
        Approved => "approved",
        Denied => "denied",
    }
}

circular_core::closed_table! {
    /// Approved actor-health state vocabulary.
    ///
    /// Producers emit only states supported by an actual observation. In particular, the presence
    /// of `Waiting` and `Backpressure` here does not authorize a daemon to infer them from idleness.
    pub enum ActorHealthState {
        Running => "running",
        Waiting => "waiting",
        Backpressure => "backpressure",
        Failed => "failed",
        Stopped => "stopped",
    }
}

circular_core::closed_table! {
    pub enum ActorHealthReasonCode {
        Poisoned => "poisoned",
        SourceFailure => "source_failure",
        Capacity => "capacity",
        /// The actor factory refused this activation; other actors keep running.
        ActivationFailed => "activation_failed",
        RecoveryRefused => "recovery_refused",
        KernelFault => "kernel_fault",
        HarnessUnbound => "harness_unbound",
        HarnessUnusable => "harness_unusable",
        ConfigUnresolved => "config_unresolved",
        /// This PTY session is opening without a previous session end while the incarnation is
        /// not closing, and has not yet received a hook through its relay and owned socket.
        HookChannelPending => "hook_channel_pending",
        /// The harness refused one of this agent's turns because its usage limit is reached.
        /// Only `waiting` carries it, and a later completed turn of that incarnation clears it.
        /// `detail` is `Null`.
        QuotaExhausted => "quota_exhausted",
        /// The harness refused one of this agent's turns because it is not signed in. Only
        /// `waiting` carries it, and a later completed turn of that incarnation clears it.
        /// `detail` is `Null`.
        AuthenticationRequired => "authentication_required",
        /// Waiting for its terminal binding; detail is Null.
        TerminalUnbound => "terminal_unbound",
        /// Waiting for its executable; detail is {code: "agent_terminal.program_not_executable", slot: Null}.
        TerminalUnusable => "terminal_unusable",
        /// This agent's last session settled with harness_refused, before opening (including
        /// working-folder or account preparation refusal) or after opening. It clears on the
        /// next session_opened. A closing incarnation's close settlement does not leave it, and
        /// a standing authentication_required or quota_exhausted comes first; detail is Null.
        SessionRefused => "session_refused",
        /// This agent's last session ended otherwise, including program exit or interruption
        /// on daemon restart. It clears on the next session_opened. A closing incarnation's
        /// close settlement does not leave it, and a standing authentication_required or
        /// quota_exhausted comes first; detail is Null.
        SessionEnded => "session_ended",
        /// Its edit question has no recorded answer yet; detail is Null.
        EditPending => "edit_pending",
        /// Its open session has no turn and is not closing. A pending or unconsumed `keys`
        /// batch or unconsumed terminal window input keeps its turn inlet closed. The reason
        /// dates from the record that made the line dirty and clears when the line is clear,
        /// a turn runs, or the session closes or ends. Detail is Null.
        InputLineDirty => "input_line_dirty",
        QuestionPending => "question_pending",
        /// This endpoint actor's bind failed while the incarnation is not closing; it waits for a
        /// harness rebind or daemon restart to retry binding. Detail is Null.
        EndpointUnbound => "endpoint_unbound",
        /// The bound harness program on disk reports a version older than its declared minimum.
        /// Detail is Null.
        HarnessVersionUnsupported => "harness_version_unsupported",
    }
}

impl ActorHealthReasonCode {
    #[must_use]
    pub const fn waits(self) -> bool {
        matches!(
            self,
            Self::HarnessUnbound
                | Self::HarnessUnusable
                | Self::ConfigUnresolved
                | Self::HookChannelPending
                | Self::QuotaExhausted
                | Self::AuthenticationRequired
                | Self::TerminalUnbound
                | Self::TerminalUnusable
                | Self::SessionRefused
                | Self::SessionEnded
                | Self::EditPending
                | Self::InputLineDirty
                | Self::QuestionPending
                | Self::EndpointUnbound
                | Self::HarnessVersionUnsupported
        )
    }
}

/// A reason code plus detail already carried by its runtime signal.
#[derive(Clone, Debug, PartialEq)]
pub struct ActorHealthReason {
    pub code: ActorHealthReasonCode,
    pub detail: Value,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MailboxDepth {
    pub edge: Value,
    pub depth: u64,
}

/// The discriminated `actor.events` health arm.
#[derive(Clone, Debug, PartialEq)]
pub struct ActorHealthTransition {
    pub actor: PlanActorKey,
    pub state: ActorHealthState,
    pub since_ms: u64,
    pub reason: Option<ActorHealthReason>,
    pub mailbox_depths: Option<Vec<MailboxDepth>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActorHealthTransitionRejection {
    /// The frame's object structure — shared with every object decoder.
    Wire(WireError),
    MissingKind,
    KindIsNotText,
    UnknownKind(String),
    InvalidActor,
    InvalidSince,
    StateIsNotText,
    UnknownState(String),
    ReasonIsNotObject,
    ReasonCodeIsNotText,
    UnknownReason(String),
    MissingReason,
    UnexpectedReason,
    InvalidActorEncoding,
    InvalidMailboxDepths,
}

impl From<WireError> for ActorHealthTransitionRejection {
    fn from(error: WireError) -> Self {
        Self::Wire(error)
    }
}

impl From<BoundaryPortIdError> for ActorHealthTransitionRejection {
    fn from(_: BoundaryPortIdError) -> Self {
        Self::InvalidActorEncoding
    }
}

impl ActorHealthTransition {
    /// Encode the health arm. The arrival arm's body is the runtime's, but its discriminator is
    /// this module's [`ACTOR_ARRIVAL_KIND`] so the two arms cannot drift into two spellings.
    pub fn to_value(&self) -> Result<Value, ActorHealthTransitionRejection> {
        validate_reason_position(self.state, self.reason.as_ref())?;
        let mut fields = vec![
            (
                "kind",
                Value::String(ACTOR_HEALTH_TRANSITION_KIND.to_owned()),
            ),
            ("actor", encode_boundary_actor_key(&self.actor)?),
            (
                "since_ms",
                Value::Int(
                    i64::try_from(self.since_ms)
                        .map_err(|_| ActorHealthTransitionRejection::InvalidSince)?,
                ),
            ),
            ("state", Value::String(self.state.as_str().to_owned())),
        ];
        if let Some(reason) = &self.reason {
            fields.push((
                "reason",
                Value::object([
                    ("code", Value::String(reason.code.as_str().to_owned())),
                    ("detail", reason.detail.clone()),
                ])
                .expect("two distinct reason fields"),
            ));
        }
        if let Some(rows) = &self.mailbox_depths {
            fields.push((
                "mailbox_depths",
                Value::Array(
                    rows.iter()
                        .map(|row| {
                            Value::object([
                                ("edge", row.edge.clone()),
                                ("depth", Value::UInt(row.depth)),
                            ])
                            .expect("distinct mailbox row fields")
                        })
                        .collect(),
                ),
            ));
        }
        Ok(Value::object(fields).expect("health fields are distinct"))
    }
}

pub fn decode_actor_health_transition(
    value: Value,
) -> Result<Option<ActorHealthTransition>, ActorHealthTransitionRejection> {
    let mut fields = object_from_value(value)?;
    match optional(&mut fields, "kind") {
        None => return Err(ActorHealthTransitionRejection::MissingKind),
        Some(Value::String(kind)) if kind == ACTOR_ARRIVAL_KIND || kind == ACTOR_EMISSION_KIND => {
            return Ok(None);
        }
        Some(Value::String(kind)) if kind == ACTOR_HEALTH_TRANSITION_KIND => {}
        Some(Value::String(kind)) => {
            return Err(ActorHealthTransitionRejection::UnknownKind(kind));
        }
        Some(_) => return Err(ActorHealthTransitionRejection::KindIsNotText),
    }
    let actor = decode_plan_actor_key(take(&mut fields, "actor")?)
        .map_err(|_| ActorHealthTransitionRejection::InvalidActor)?;
    let since_ms = match take(&mut fields, "since_ms")? {
        Value::Int(value) if value >= 0 => {
            u64::try_from(value).map_err(|_| ActorHealthTransitionRejection::InvalidSince)?
        }
        _ => return Err(ActorHealthTransitionRejection::InvalidSince),
    };
    let state = match take(&mut fields, "state")? {
        Value::String(value) => ActorHealthState::from_str(&value)
            .ok_or(ActorHealthTransitionRejection::UnknownState(value))?,
        _ => return Err(ActorHealthTransitionRejection::StateIsNotText),
    };
    let reason = optional(&mut fields, "reason")
        .map(decode_reason)
        .transpose()?;
    let mailbox_depths = optional(&mut fields, "mailbox_depths")
        .map(decode_mailbox_depths)
        .transpose()?;
    exhausted(fields)?;
    validate_reason_position(state, reason.as_ref())?;
    Ok(Some(ActorHealthTransition {
        actor,
        state,
        since_ms,
        reason,
        mailbox_depths,
    }))
}

fn decode_mailbox_depths(
    value: Value,
) -> Result<Vec<MailboxDepth>, ActorHealthTransitionRejection> {
    let Value::Array(rows) = value else {
        return Err(ActorHealthTransitionRejection::InvalidMailboxDepths);
    };
    rows.into_iter()
        .map(|row| {
            if !matches!(row, Value::Object(_)) {
                return Err(ActorHealthTransitionRejection::InvalidMailboxDepths);
            }
            let mut row = object_from_value(row)?;
            let edge = take(&mut row, "edge")?;
            let Value::UInt(depth) = take(&mut row, "depth")? else {
                return Err(ActorHealthTransitionRejection::InvalidMailboxDepths);
            };
            exhausted(row)?;
            Ok(MailboxDepth { edge, depth })
        })
        .collect()
}

fn decode_reason(value: Value) -> Result<ActorHealthReason, ActorHealthTransitionRejection> {
    if !matches!(value, Value::Object(_)) {
        return Err(ActorHealthTransitionRejection::ReasonIsNotObject);
    }
    let mut fields = object_from_value(value)?;
    let code = match take(&mut fields, "code")? {
        Value::String(value) => ActorHealthReasonCode::from_str(&value)
            .ok_or(ActorHealthTransitionRejection::UnknownReason(value))?,
        _ => return Err(ActorHealthTransitionRejection::ReasonCodeIsNotText),
    };
    let detail = take(&mut fields, "detail")?;
    exhausted(fields)?;
    Ok(ActorHealthReason { code, detail })
}

fn validate_reason_position(
    state: ActorHealthState,
    reason: Option<&ActorHealthReason>,
) -> Result<(), ActorHealthTransitionRejection> {
    match (state, reason) {
        (ActorHealthState::Failed | ActorHealthState::Backpressure, None) => {
            Err(ActorHealthTransitionRejection::MissingReason)
        }
        (ActorHealthState::Waiting, Some(reason)) if reason.code.waits() => Ok(()),
        (_, Some(reason)) if reason.code.waits() => {
            Err(ActorHealthTransitionRejection::UnexpectedReason)
        }
        (
            ActorHealthState::Running | ActorHealthState::Waiting | ActorHealthState::Stopped,
            Some(_),
        ) => Err(ActorHealthTransitionRejection::UnexpectedReason),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::declaration_payload::AuthoredLocal;

    fn actor() -> PlanActorKey {
        PlanActorKey {
            scope: Vec::new(),
            local: AuthoredLocal::try_new("worker")
                .expect("authored local")
                .into(),
        }
    }

    #[test]
    fn every_health_state_and_reason_has_one_published_spelling() {
        assert_eq!(
            ActorHealthState::ALL.map(ActorHealthState::as_str),
            ["running", "waiting", "backpressure", "failed", "stopped"]
        );
        assert_eq!(
            ActorHealthReasonCode::ALL.map(ActorHealthReasonCode::as_str),
            [
                "poisoned",
                "source_failure",
                "capacity",
                "activation_failed",
                "recovery_refused",
                "kernel_fault",
                "harness_unbound",
                "harness_unusable",
                "config_unresolved",
                "hook_channel_pending",
                "quota_exhausted",
                "authentication_required",
                "terminal_unbound",
                "terminal_unusable",
                "session_refused",
                "session_ended",
                "edit_pending",
                "input_line_dirty",
                "question_pending",
                "endpoint_unbound",
                "harness_version_unsupported",
            ]
        );
    }

    #[test]
    fn generated_health_transitions_round_trip_canonically() {
        let ceilings = circular_core::Ceilings::for_boundary(circular_core::Boundary::Wire);
        for seed in 0_u64..64 {
            let transition = ActorHealthTransition {
                mailbox_depths: None,
                actor: actor(),
                state: ActorHealthState::Failed,
                since_ms: seed.wrapping_mul(0x9e3779b97f4a7c15) & i64::MAX as u64,
                reason: Some(ActorHealthReason {
                    code: ActorHealthReasonCode::KernelFault,
                    detail: Value::Null,
                }),
            };
            let context = format!("seed={seed} input={transition:?}");
            let value = transition.to_value().expect(&context);
            let bytes = circular_core::encode(&value, ceilings).expect(&context);
            let decoded = decode_actor_health_transition(value)
                .expect(&context)
                .expect(&context);
            assert_eq!(decoded, transition, "{context}");
            assert_eq!(
                circular_core::encode(&decoded.to_value().unwrap(), ceilings),
                Ok(bytes),
                "{context}"
            );
        }
    }

    /// Waiting reasons encode only in waiting, with independent literal wire expectations.
    #[test]
    fn waiting_carries_harness_reasons_and_no_other_state_does() {
        let row = |state, code, detail: &Value| ActorHealthTransition {
            mailbox_depths: None,
            actor: actor(),
            state,
            since_ms: 42,
            reason: Some(ActorHealthReason {
                code,
                detail: detail.clone(),
            }),
        };
        let unusable = Value::object([
            (
                "code",
                Value::string("agent_harness.program_not_executable"),
            ),
            ("slot", Value::Null),
        ])
        .unwrap();
        for (code, spelling, detail) in [
            (
                ActorHealthReasonCode::HarnessUnbound,
                "harness_unbound",
                Value::Null,
            ),
            (
                ActorHealthReasonCode::HarnessUnusable,
                "harness_unusable",
                unusable,
            ),
            (
                ActorHealthReasonCode::HookChannelPending,
                "hook_channel_pending",
                Value::Null,
            ),
            (
                ActorHealthReasonCode::EndpointUnbound,
                "endpoint_unbound",
                Value::Null,
            ),
            (
                ActorHealthReasonCode::HarnessVersionUnsupported,
                "harness_version_unsupported",
                Value::Null,
            ),
        ] {
            let waiting = row(ActorHealthState::Waiting, code, &detail);
            let value = waiting.to_value().expect("the harness wait encodes");
            assert_eq!(
                value.as_object().and_then(|fields| fields.get("reason")),
                Some(
                    &Value::object([
                        ("code", Value::string(spelling)),
                        ("detail", detail.clone())
                    ])
                    .unwrap()
                )
            );
            assert_eq!(decode_actor_health_transition(value), Ok(Some(waiting)));
            for state in [
                ActorHealthState::Running,
                ActorHealthState::Stopped,
                ActorHealthState::Failed,
                ActorHealthState::Backpressure,
            ] {
                assert_eq!(
                    row(state, code, &detail).to_value(),
                    Err(ActorHealthTransitionRejection::UnexpectedReason),
                    "{state:?} {code:?}"
                );
            }
        }
        assert_eq!(
            row(
                ActorHealthState::Waiting,
                ActorHealthReasonCode::Poisoned,
                &Value::Null
            )
            .to_value(),
            Err(ActorHealthTransitionRejection::UnexpectedReason)
        );
    }

    #[test]
    fn unknown_reason_and_unknown_state_fail_closed() {
        let replace = |field: &str, value: Value| {
            let transition = ActorHealthTransition {
                mailbox_depths: None,
                actor: actor(),
                state: ActorHealthState::Failed,
                since_ms: 42,
                reason: Some(ActorHealthReason {
                    code: ActorHealthReasonCode::Poisoned,
                    detail: Value::Null,
                }),
            };
            let Value::Object(object) = transition.to_value().expect("health value encodes") else {
                unreachable!()
            };
            let mut fields = object.into_map();
            fields.insert(field.to_owned(), value);
            Value::object(fields).expect("replacement keeps unique fields")
        };

        assert!(matches!(
            decode_actor_health_transition(replace(
                "state",
                Value::String("unknown".to_owned())
            )),
            Err(ActorHealthTransitionRejection::UnknownState(state)) if state == "unknown"
        ));
        let reason = Value::object([
            ("code", Value::String("invented".to_owned())),
            ("detail", Value::Null),
        ])
        .expect("reason fields");
        assert!(matches!(
            decode_actor_health_transition(replace("reason", reason)),
            Err(ActorHealthTransitionRejection::UnknownReason(reason)) if reason == "invented"
        ));
        assert_eq!(
            decode_actor_health_transition(replace("extra", Value::Null)),
            Err(ActorHealthTransitionRejection::Wire(WireError::unknown(
                "extra".to_owned()
            )))
        );
    }
}
