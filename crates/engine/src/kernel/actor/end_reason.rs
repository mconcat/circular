use super::InjectionFailure;
use crate::activation_detail::RegistrationFailure;
use crate::actor_time::TimeActorError;
use crate::arrival_commit::ArrivalCommitError;
use crate::kernel::record::IssueError;
use circular_actors::FailureDetail;
use circular_plan::ActorId;
use std::fmt;

#[derive(Debug)]
pub(crate) enum EndReason {
    Recording(ArrivalCommitError),
    Issue(IssueError),
    Injection(InjectionFailure),
    TimeActor(TimeActorError),
    RecorderGone,
    Source(RegistrationFailure),
    Task(tokio::task::JoinError),
    Event(circular_core::AdmissionError<ActorId>),
    Encoding(circular_core::CodecError),
    Instance(crate::instance_journal::InstanceTransitionRecordError),
    InputFlags(circular_runtime::InputFlagDecisionError),
    Effect(circular_runtime::EffectFailure),
    ApprovalLedger(String),
    ApprovalDemand(String),
    ApprovalHold(String),
    Custody(String),
    Column(String),
    Lifecycle(String),
    Incarnation(String),
    Health(String),
    DeadLetter(String),
    Recovery(String),
    Preparation(String),
    Invariant(String),
}

impl EndReason {
    pub(crate) fn detail(&self) -> FailureDetail {
        let code = match self {
            Self::Recording(error) => return error.detail(),
            Self::Issue(error) => return error.detail(),
            Self::Injection(error) => return error.detail(),
            Self::TimeActor(error) => return error.detail(),
            Self::Source(error) => return error.detail(),
            Self::RecorderGone => "end_reason.recorder_gone",
            Self::Task(_) => "end_reason.task",
            Self::Event(_) => "end_reason.event",
            Self::Encoding(_) => "end_reason.encoding",
            Self::Instance(_) => "end_reason.instance",
            Self::InputFlags(_) => "end_reason.input_flags",
            Self::Effect(_) => "end_reason.effect",
            Self::ApprovalLedger(_) => "end_reason.approval_ledger",
            Self::ApprovalDemand(_) => "end_reason.approval_demand",
            Self::ApprovalHold(_) => "end_reason.approval_hold",
            Self::Custody(_) => "end_reason.custody",
            Self::Column(_) => "end_reason.column",
            Self::Lifecycle(_) => "end_reason.lifecycle",
            Self::Incarnation(_) => "end_reason.incarnation",
            Self::Health(_) => "end_reason.health",
            Self::DeadLetter(_) => "end_reason.dead_letter",
            Self::Recovery(_) => "end_reason.recovery",
            Self::Preparation(_) => "end_reason.preparation",
            Self::Invariant(_) => "end_reason.invariant",
        };
        FailureDetail::new(code, None)
    }
}

impl fmt::Display for EndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Recording(error) => write!(f, "recording: {error}"),
            Self::Issue(error) => write!(f, "coordinate issuance: {error}"),
            Self::Injection(error) => write!(f, "injection: {error}"),
            Self::TimeActor(error) => error.fmt(f),
            Self::RecorderGone => f.write_str("the journal writer is gone"),
            Self::Source(error) => write!(f, "source worker: {error}"),
            Self::Task(error) => write!(f, "actor task: {error}"),
            Self::Event(error) => write!(f, "event admission: {error}"),
            Self::Encoding(error) => write!(f, "value encoding: {error}"),
            Self::Instance(error) => write!(f, "instance transition: {error}"),
            Self::InputFlags(error) => write!(f, "input flags: {error}"),
            Self::Effect(error) => write!(f, "incarnation close failed: {}", error.kind_tag()),
            Self::ApprovalLedger(message) => write!(f, "approval ledger: {message}"),
            Self::ApprovalDemand(message) => write!(f, "approval requirement: {message}"),
            Self::ApprovalHold(message) => write!(f, "approval hold: {message}"),
            Self::Custody(message) => write!(f, "approval request body: {message}"),
            Self::Column(message) => write!(f, "recorded column: {message}"),
            Self::Lifecycle(message) => write!(f, "lifecycle: {message}"),
            Self::Incarnation(message) => write!(f, "incarnation record: {message}"),
            Self::Health(message) => write!(f, "actor health: {message}"),
            Self::DeadLetter(message) => write!(f, "rejected input: {message}"),
            Self::Recovery(message) => write!(f, "recovery: {message}"),
            Self::Preparation(message) => write!(f, "preparation: {message}"),
            Self::Invariant(message) => write!(f, "actor invariant: {message}"),
        }
    }
}
