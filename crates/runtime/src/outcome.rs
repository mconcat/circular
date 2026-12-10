
use crate::{
    AgentProgressRecord, AgentStepResult, ApprovalRequestOutcome, Capability, ScheduleCorrelation,
};
use std::io;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessResult {
    exit_code: i32,
    stdout: Box<[u8]>,
    stderr: Box<[u8]>,
    egress_denied: Box<[EgressDenial]>,
    truncated: bool,
}

/// A destination refused by the process egress window, in first-denied order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EgressDenial {
    pub at: String,
    pub count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HttpResponse {
    status: u16,
    body: Box<[u8]>,
    truncated: bool,
    retry_after_seconds: Option<u64>,
}

impl HttpResponse {
    #[must_use]
    pub fn new(
        status: u16,
        body: impl Into<Box<[u8]>>,
        truncated: bool,
        retry_after_seconds: Option<u64>,
    ) -> Self {
        Self {
            status,
            body: body.into(),
            truncated,
            retry_after_seconds,
        }
    }

    #[must_use]
    pub const fn status(&self) -> u16 {
        self.status
    }

    #[must_use]
    pub const fn body(&self) -> &[u8] {
        &self.body
    }

    #[must_use]
    pub const fn truncated(&self) -> bool {
        self.truncated
    }

    #[must_use]
    pub const fn retry_after_seconds(&self) -> Option<u64> {
        self.retry_after_seconds
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NotificationReceipt {
    channel: crate::NotificationChannel,
    egress_denied: Box<[EgressDenial]>,
}

impl NotificationReceipt {
    #[must_use]
    pub fn delivered(
        channel: crate::NotificationChannel,
        egress_denied: impl Into<Box<[EgressDenial]>>,
    ) -> Self {
        Self {
            channel,
            egress_denied: egress_denied.into(),
        }
    }

    #[must_use]
    pub const fn channel(&self) -> &crate::NotificationChannel {
        &self.channel
    }

    #[must_use]
    pub fn egress_denied(&self) -> &[EgressDenial] {
        &self.egress_denied
    }
}

impl ProcessResult {
    #[must_use]
    pub fn direct(
        exit_code: i32,
        stdout: impl Into<Box<[u8]>>,
        stderr: impl Into<Box<[u8]>>,
        egress_denied: impl Into<Box<[EgressDenial]>>,
        truncated: bool,
    ) -> Self {
        Self {
            exit_code,
            stdout: stdout.into(),
            stderr: stderr.into(),
            egress_denied: egress_denied.into(),
            truncated,
        }
    }

    #[must_use]
    pub fn egress_denied(&self) -> &[EgressDenial] {
        &self.egress_denied
    }

    #[must_use]
    pub const fn truncated(&self) -> bool {
        self.truncated
    }

    #[must_use]
    pub const fn exit_code(&self) -> i32 {
        self.exit_code
    }

    #[must_use]
    pub const fn stdout(&self) -> &[u8] {
        &self.stdout
    }

    #[must_use]
    pub const fn stderr(&self) -> &[u8] {
        &self.stderr
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutcomePayload<I = crate::EffectId> {
    HttpResponse(HttpResponse),
    FileBytes(Box<[u8]>),
    WrittenLength(u64),
    ProcessResult(ProcessResult),
    NotificationDelivered(NotificationReceipt),
    AgentStepResult(AgentStepResult),
    Approval(ApprovalRequestOutcome<I>),
    ScheduleArmed(ScheduleCorrelation),
    PeerBinding(crate::PeerBinding),
    SubmissionReceipt(crate::SubmissionReceipt),
    UnbindReceipt(crate::UnbindReceipt),
    PeerEnvelope(crate::PeerEventEnvelope),
    PeerAcknowledged(crate::PeerEventEnvelope),
    HarnessOpen {
        progress: Vec<AgentProgressRecord>,
    },
    HarnessSend,
    EditSubmitted {
        question: Box<[u8]>,
    },
}

impl<I> OutcomePayload<I> {
    #[must_use]
    pub const fn kind_tag(&self) -> &'static str {
        match self {
            Self::HttpResponse(_) => "http_response",
            Self::FileBytes(_) => "file_bytes",
            Self::WrittenLength(_) => "written_length",
            Self::ProcessResult(_) => "process_result",
            Self::NotificationDelivered(_) => "notification_delivered",
            Self::AgentStepResult(_) => "agent_step_result",
            Self::Approval(_) => "approval",
            Self::ScheduleArmed(_) => "schedule_armed",
            Self::PeerBinding(_) => "peer_binding",
            Self::SubmissionReceipt(_) => "submission_receipt",
            Self::UnbindReceipt(_) => "unbind_receipt",
            Self::PeerEnvelope(_) => "peer_envelope",
            Self::PeerAcknowledged(_) => "peer_acknowledged",
            Self::HarnessOpen { .. } => "harness_open",
            Self::HarnessSend => "harness_send",
            Self::EditSubmitted { .. } => "edit_submitted",
        }
    }
}

circular_core::closed_table! {
    pub enum Divergence: u8 {
        MissingRecord = 1 => "missing_record",
        EffectMismatch = 2 => "effect_mismatch",
    }
}

circular_core::closed_table! {
    pub enum InterpreterFault: u8 {
        NotFound = 1 => "not_found",
        PermissionDenied = 2 => "permission_denied",
        AlreadyExists = 3 => "already_exists",
        InvalidInput = 4 => "invalid_input",
        BrokenPipe = 5 => "broken_pipe",
        ResourceExhausted = 6 => "resource_exhausted",
        Interrupted = 7 => "interrupted",
        Other = 8 => "other",
    }
}

impl From<io::ErrorKind> for InterpreterFault {
    fn from(kind: io::ErrorKind) -> Self {
        match kind {
            io::ErrorKind::NotFound => Self::NotFound,
            io::ErrorKind::PermissionDenied => Self::PermissionDenied,
            io::ErrorKind::AlreadyExists => Self::AlreadyExists,
            io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => Self::InvalidInput,
            io::ErrorKind::BrokenPipe => Self::BrokenPipe,
            io::ErrorKind::OutOfMemory | io::ErrorKind::StorageFull => Self::ResourceExhausted,
            _ => Self::Other,
        }
    }
}

circular_core::closed_table! {
    pub enum EffectFailureKind {
        ParameterDenied => "parameter_denied",
        TransportTerminal => "transport_terminal",
        ApprovalRequired => "approval_required",
        Diverged => "diverged",
        EndpointGone => "endpoint_gone",
        InterpreterFault => "interpreter_fault",
        RetryExhausted => "retry_exhausted",
        TransportUnreached => "transport_unreached",
        RemoteDeferred => "remote_deferred",
        HarnessRefused => "harness_refused",
        ApprovalDenied => "approval_denied",
        QuotaExhausted => "quota_exhausted",
        AuthenticationRequired => "authentication_required",
        RequestLimited => "request_limited",
        EditProgram => "edit_program",
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EffectFailure {
    ParameterDenied {
        capability: Capability,
    },
    TransportTerminal,
    ApprovalRequired,
    Diverged(Divergence),
    EndpointGone,
    InterpreterFault(InterpreterFault),
    Peer(crate::PeerFailureKind),
    /// Acknowledgement failed after the receive arrival was durably recorded.
    PeerAcknowledgement(crate::PeerFailureKind),
    RetryExhausted {
        attempts: u32,
    },
    TransportUnreached,
    RemoteDeferred,
    /// The harness received the command and replied with a refusal; transport remains distinct.
    HarnessRefused,
    ApprovalDenied,
    QuotaExhausted,
    AuthenticationRequired,
    RequestLimited,
    EditProgram,
}

impl EffectFailure {
    #[must_use]
    pub const fn tag(&self) -> u8 {
        match self {
            Self::ParameterDenied { .. } => 1,
            Self::TransportTerminal => 2,
            Self::ApprovalRequired => 3,
            Self::Diverged(_) => 4,
            Self::EndpointGone => 5,
            Self::InterpreterFault(_) => 6,
            Self::Peer(_) => 7,
            Self::RetryExhausted { .. } => 8,
            Self::TransportUnreached => 9,
            Self::RemoteDeferred => 10,
            Self::PeerAcknowledgement(_) => 11,
            Self::HarnessRefused => 12,
            Self::ApprovalDenied => 13,
            Self::QuotaExhausted => 14,
            Self::AuthenticationRequired => 15,
            Self::RequestLimited => 16,
            Self::EditProgram => 17,
        }
    }

    #[must_use]
    pub const fn kind_tag(&self) -> &'static str {
        let kind = match self {
            Self::ParameterDenied { .. } => EffectFailureKind::ParameterDenied,
            Self::TransportTerminal => EffectFailureKind::TransportTerminal,
            Self::ApprovalRequired => EffectFailureKind::ApprovalRequired,
            Self::Diverged(_) => EffectFailureKind::Diverged,
            Self::EndpointGone => EffectFailureKind::EndpointGone,
            Self::InterpreterFault(_) => EffectFailureKind::InterpreterFault,
            Self::RetryExhausted { .. } => EffectFailureKind::RetryExhausted,
            Self::TransportUnreached => EffectFailureKind::TransportUnreached,
            Self::RemoteDeferred => EffectFailureKind::RemoteDeferred,
            Self::HarnessRefused => EffectFailureKind::HarnessRefused,
            Self::ApprovalDenied => EffectFailureKind::ApprovalDenied,
            Self::QuotaExhausted => EffectFailureKind::QuotaExhausted,
            Self::AuthenticationRequired => EffectFailureKind::AuthenticationRequired,
            Self::RequestLimited => EffectFailureKind::RequestLimited,
            Self::EditProgram => EffectFailureKind::EditProgram,
            Self::Peer(kind) | Self::PeerAcknowledgement(kind) => return kind.as_str(),
        };
        kind.as_str()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectOutcome<I> {
    correlation: I,
    result: Result<OutcomePayload, EffectFailure>,
    failure_progress: Vec<AgentProgressRecord>,
}

impl<I> EffectOutcome<I> {
    #[must_use]
    pub const fn new(correlation: I, result: Result<OutcomePayload, EffectFailure>) -> Self {
        Self {
            correlation,
            result,
            failure_progress: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_failure_progress(mut self, progress: Vec<AgentProgressRecord>) -> Self {
        self.failure_progress = progress;
        self
    }

    #[must_use]
    pub fn failure_progress(&self) -> &[AgentProgressRecord] {
        &self.failure_progress
    }

    #[must_use]
    pub const fn correlation(&self) -> &I {
        &self.correlation
    }

    pub const fn result(&self) -> &Result<OutcomePayload, EffectFailure> {
        &self.result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_response_has_the_published_kind_tag() {
        let response = HttpResponse::new(200, b"ok".to_vec(), false, None);
        assert_eq!(
            OutcomePayload::<u64>::HttpResponse(response).kind_tag(),
            "http_response"
        );
    }
}
