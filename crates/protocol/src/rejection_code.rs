
use circular_core::Value;

use crate::Partition;
use crate::declaration_payload::Rejected;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RejectionReason {
    Malformed,
    Unresolved,
    MalformedPayload,
    HelloRequired,
    SessionClosed,
    UnexpectedHello,
    OutboundOnly,
    RoleInsufficient,
    ProtocolVersionMismatch,
    IncompleteFeatures,
    OwnerLocalRequired,
    EntropyUnavailable,
    GrantedUnrequestedRole,
    LiveCorrelationUnavailable,
    QueryResultEncodingFailed,
    NoStandingPipeline,
    InputNotAccepted,
    ActivationFailed,
    ArrivalRecorderStopped,
    RevisionAdoptionFailed,
    RevisionConflict,
    JournalFormatRejected,
    ClosedByClient,
    RecoveryFailed,
    EndedBeforeAnswering,
    BypassUnsupported,
    /// The engine can no longer provide this subscription.
    SubscriptionFailed,
    /// The source owner is stopping this incarnation.
    InputStopping,
    /// The source owner has been retired from the graph.
    InputRetired,
    /// The selected harness does not declare this session transport.
    HarnessTransportUnsupported,
    /// The selected transport does not support this config key.
    HarnessConfigUnsupported,
    UnknownHarness,
    InvalidProgramPath,
    ProgramNotExecutable,
    InvalidAccountId,
    InvalidAccountHome,
    DuplicateAccount,
    AccountHomeUnavailable,
    AccountSessionPathConflict,
    AccountPoolUnsupported,
    AccountHomeSettingMissing,
    EmptyAccountPool,
    TerminalDeclarationRefused,
    HarnessPathReadFailed,
    HarnessVersionUnsupported,

    AlreadyRunning,
    RuntimeOpenFailed,
    LifecyclePersistenceFailed,
    DesiredRunningUnavailable,
    /// The root has lost its recording or System owner, or was retired; reads remain available.
    PipelineUnavailable,
    PipelineNotCreated,
    CreationOutcomeUnknown,
    QueryUnanswered,
    ForeignPipeline,
    IdempotencyConflict,
    /// An edit whose commit, if accepted, could not be read back in one value by its readers.
    CommitFrameTooLarge,
    ApprovalDenied,
    UnknownQuestion,
    TargetMismatch,
    /// An edge's output flow cannot connect directly to its destination inlet without preprocessing.
    IncompatibleConnection,
}

impl RejectionReason {
    pub const ALL: [Self; 60] = [
        Self::Malformed,
        Self::Unresolved,
        Self::MalformedPayload,
        Self::HelloRequired,
        Self::SessionClosed,
        Self::UnexpectedHello,
        Self::OutboundOnly,
        Self::RoleInsufficient,
        Self::ProtocolVersionMismatch,
        Self::IncompleteFeatures,
        Self::OwnerLocalRequired,
        Self::EntropyUnavailable,
        Self::GrantedUnrequestedRole,
        Self::LiveCorrelationUnavailable,
        Self::QueryResultEncodingFailed,
        Self::NoStandingPipeline,
        Self::InputNotAccepted,
        Self::ActivationFailed,
        Self::ArrivalRecorderStopped,
        Self::RevisionAdoptionFailed,
        Self::RevisionConflict,
        Self::JournalFormatRejected,
        Self::ClosedByClient,
        Self::RecoveryFailed,
        Self::EndedBeforeAnswering,
        Self::BypassUnsupported,
        Self::SubscriptionFailed,
        Self::InputStopping,
        Self::InputRetired,
        Self::HarnessTransportUnsupported,
        Self::HarnessConfigUnsupported,
        Self::UnknownHarness,
        Self::InvalidProgramPath,
        Self::ProgramNotExecutable,
        Self::InvalidAccountId,
        Self::InvalidAccountHome,
        Self::DuplicateAccount,
        Self::AccountHomeUnavailable,
        Self::AccountSessionPathConflict,
        Self::AccountPoolUnsupported,
        Self::AccountHomeSettingMissing,
        Self::EmptyAccountPool,
        Self::TerminalDeclarationRefused,
        Self::HarnessPathReadFailed,
        Self::HarnessVersionUnsupported,
        Self::AlreadyRunning,
        Self::RuntimeOpenFailed,
        Self::LifecyclePersistenceFailed,
        Self::DesiredRunningUnavailable,
        Self::PipelineUnavailable,
        Self::PipelineNotCreated,
        Self::CreationOutcomeUnknown,
        Self::QueryUnanswered,
        Self::ForeignPipeline,
        Self::IdempotencyConflict,
        Self::CommitFrameTooLarge,
        Self::ApprovalDenied,
        Self::UnknownQuestion,
        Self::TargetMismatch,
        Self::IncompatibleConnection,
    ];

    pub const RETIRED_OUTSIDE_LIFECYCLE: [u32; 4] = [12, 13, 14, 18];

    const fn numbers(self) -> (Option<u32>, Option<u32>) {
        match self {
            Self::Malformed => (Some(1), Some(1)),
            Self::Unresolved => (Some(2), None),
            Self::MalformedPayload => (Some(3), Some(1)),
            Self::HelloRequired => (Some(4), Some(10)),
            Self::SessionClosed => (Some(5), Some(11)),
            Self::UnexpectedHello => (Some(6), None),
            Self::OutboundOnly => (Some(7), Some(12)),
            Self::RoleInsufficient => (Some(8), Some(13)),
            Self::ProtocolVersionMismatch => (Some(9), None),
            Self::IncompleteFeatures => (Some(10), None),
            Self::OwnerLocalRequired => (Some(11), None),
            Self::EntropyUnavailable => (Some(15), None),
            Self::GrantedUnrequestedRole => (Some(16), None),
            Self::LiveCorrelationUnavailable => (Some(17), Some(14)),
            Self::QueryResultEncodingFailed => (Some(19), Some(15)),
            Self::NoStandingPipeline => (Some(20), None),
            Self::InputNotAccepted => (Some(21), None),
            Self::ActivationFailed => (Some(22), None),
            Self::ArrivalRecorderStopped => (Some(23), None),
            Self::RevisionAdoptionFailed => (Some(24), None),
            Self::RevisionConflict => (Some(26), None),
            Self::JournalFormatRejected => (Some(28), None),
            Self::ClosedByClient => (Some(29), None),
            Self::RecoveryFailed => (Some(30), None),
            Self::EndedBeforeAnswering => (Some(31), None),
            Self::BypassUnsupported => (Some(32), None),
            Self::SubscriptionFailed => (Some(33), None),
            Self::InputStopping => (Some(34), None),
            Self::InputRetired => (Some(35), None),
            Self::HarnessTransportUnsupported => (Some(36), None),
            Self::HarnessConfigUnsupported => (Some(37), None),
            Self::UnknownHarness => (Some(6_401), None),
            Self::InvalidProgramPath => (Some(6_402), None),
            Self::ProgramNotExecutable => (Some(6_403), None),
            Self::InvalidAccountId => (Some(6404), None),
            Self::InvalidAccountHome => (Some(6405), None),
            Self::DuplicateAccount => (Some(6406), None),
            Self::AccountHomeUnavailable => (Some(6407), None),
            Self::AccountSessionPathConflict => (Some(6408), None),
            Self::AccountPoolUnsupported => (Some(6409), None),
            Self::AccountHomeSettingMissing => (Some(6410), None),
            Self::EmptyAccountPool => (Some(6411), None),
            Self::TerminalDeclarationRefused => (Some(6412), None),
            Self::HarnessPathReadFailed => (Some(6413), None),
            Self::HarnessVersionUnsupported => (Some(6414), None),

            Self::AlreadyRunning => (None, Some(4)),
            Self::RuntimeOpenFailed => (None, Some(7)),
            Self::LifecyclePersistenceFailed => (None, Some(8)),
            Self::DesiredRunningUnavailable => (None, Some(9)),
            Self::PipelineUnavailable => (Some(38), Some(16)),
            Self::PipelineNotCreated => (Some(39), None),
            Self::CreationOutcomeUnknown => (Some(40), None),
            Self::QueryUnanswered => (Some(41), None),
            Self::ForeignPipeline => (Some(42), None),
            Self::IdempotencyConflict => (Some(43), None),
            Self::CommitFrameTooLarge => (Some(44), None),
            Self::ApprovalDenied => (Some(46), None),
            Self::UnknownQuestion => (Some(47), None),
            Self::TargetMismatch => (Some(48), Some(17)),
            Self::IncompatibleConnection => (Some(49), None),
        }
    }

    #[must_use]
    pub const fn code_in(self, partition: Partition) -> Option<u32> {
        let (outside, lifecycle) = self.numbers();
        match partition {
            Partition::Lifecycle => lifecycle,
            _ => outside,
        }
    }

    #[must_use]
    pub fn from_code(partition: Partition, code: u32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.code_in(partition) == Some(code))
    }

    #[must_use]
    pub const fn message(self) -> &'static str {
        match self {
            Self::Malformed => "malformed command payload",
            Self::Unresolved => "the command's target could not be found",
            Self::MalformedPayload => "malformed session command payload",
            Self::HelloRequired => "establish a session with Hello before sending commands",
            Self::SessionClosed => "the session is closed",
            Self::UnexpectedHello => "Hello can be sent only once per session",
            Self::OutboundOnly => "the verb is outbound-only",
            Self::RoleInsufficient => "the session's roles do not allow this command",
            Self::ProtocolVersionMismatch => "the Hello protocol version does not match",
            Self::IncompleteFeatures => "Hello must declare every partition feature",
            Self::OwnerLocalRequired => "the owner-local transport identity is required",
            Self::EntropyUnavailable => "the OS session token source is unavailable",
            Self::GrantedUnrequestedRole => "the establishment policy granted an unrequested role",
            Self::LiveCorrelationUnavailable => {
                "the correlation is already in use or the session has reached its limit of 4096 live correlations"
            }
            Self::QueryResultEncodingFailed => "query result encoding failed",
            Self::NoStandingPipeline => "no pipeline is standing — commit an edit first",
            Self::InputNotAccepted => {
                "the source owner has recorded a pause and is not accepting input"
            }
            Self::ActivationFailed => {
                "the edit was committed, but its pipeline could not be activated"
            }
            Self::ArrivalRecorderStopped => {
                "this pipeline's arrival recorder has stopped recording new arrivals"
            }
            Self::RevisionAdoptionFailed => {
                "the pipeline stands, but it could not adopt the committed revision"
            }
            Self::RevisionConflict => {
                "the expected authoring revision differs from the current revision"
            }
            Self::JournalFormatRejected => "the stored journal format is not supported",
            Self::ClosedByClient => "the client closed the page sequence before its end",
            Self::RecoveryFailed => {
                "the stream could not be recovered after restart. Resume retries recovery for the retained stream"
            }
            Self::EndedBeforeAnswering => "the actor ended before it answered",
            Self::BypassUnsupported => "the actor does not support bypass",
            Self::SubscriptionFailed => "the engine can no longer provide this subscription",
            Self::InputStopping => "the source owner is stopping and is not accepting input",
            Self::InputRetired => "the source owner is retired and is not accepting input",
            Self::HarnessTransportUnsupported => {
                "the harness does not declare this session transport"
            }
            Self::HarnessConfigUnsupported => {
                "the selected transport does not support this config key"
            }
            Self::UnknownHarness => "unknown agent harness",
            Self::InvalidProgramPath => "agent program path is not an absolute normalized path",
            Self::ProgramNotExecutable => {
                "agent program does not exist or is not an executable file"
            }
            Self::InvalidAccountId => "invalid_account_id",
            Self::InvalidAccountHome => "invalid_account_home",
            Self::DuplicateAccount => "duplicate_account",
            Self::AccountHomeUnavailable => "account_home_unavailable",
            Self::AccountSessionPathConflict => "account_session_path_conflict",
            Self::AccountPoolUnsupported => "account_pool_unsupported",
            Self::AccountHomeSettingMissing => "account_home_setting_missing",
            Self::EmptyAccountPool => "empty_account_pool",
            Self::TerminalDeclarationRefused => "terminal declaration was refused",
            Self::HarnessPathReadFailed => "could not read the login shell PATH",
            Self::HarnessVersionUnsupported => {
                "installed agent harness version is older than the minimum supported version"
            }
            Self::AlreadyRunning => "a pipeline is already standing",
            Self::RuntimeOpenFailed => "the runtime could not be opened",
            Self::LifecyclePersistenceFailed => "the pipeline lifecycle could not be recorded",
            Self::DesiredRunningUnavailable => "the desired running state is unavailable",
            Self::PipelineUnavailable => {
                "the pipeline is unavailable. Its retained records are still readable"
            }
            Self::PipelineNotCreated => {
                "the pipeline was not created and nothing was recorded. You can send the request again"
            }
            Self::CreationOutcomeUnknown => {
                "the pipeline may have been created. Check for its site in pipeline.roots before sending the request again"
            }
            Self::QueryUnanswered => "the daemon did not return an answer for this query",
            Self::ForeignPipeline => {
                "the value belongs to another pipeline. Read it again in this pipeline's session"
            }
            Self::IdempotencyConflict => {
                "this idempotency key already identifies a recorded arrival with different details"
            }
            Self::CommitFrameTooLarge => {
                "this edit is too large for its commit to be read back in one value"
            }
            Self::ApprovalDenied => "approval was denied for this edit request",
            Self::TargetMismatch => "the session's target does not support this command",
            Self::UnknownQuestion => "the edit actor has no request that matches this question",
            Self::IncompatibleConnection => {
                "the wire's output type is incompatible with the destination inlet"
            }
        }
    }

    #[must_use]
    pub const fn number_in(self, partition: Partition) -> u32 {
        match self.code_in(partition) {
            Some(code) => code,
            None => panic!("the reason has no number in this partition"),
        }
    }

    #[must_use]
    pub const fn recorded_code(self) -> u32 {
        self.number_in(Partition::Query)
    }

    #[must_use]
    pub fn reject(self, partition: Partition, message: impl Into<String>) -> Rejected {
        Rejected {
            code: self.number_in(partition),
            message: message.into(),
            hint: None,
            at: None,
        }
    }
}

pub trait Reasoned: std::fmt::Display {
    fn reason(&self) -> RejectionReason;

    fn at(&self) -> Option<Value> {
        None
    }

    fn rejected(&self, partition: Partition) -> Rejected {
        let rejected = self.reason().reject(partition, self.to_string());
        match self.at() {
            Some(at) => rejected.at(at),
            None => rejected,
        }
    }
}

impl Rejected {
    #[must_use]
    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    #[must_use]
    pub fn at(mut self, at: Value) -> Self {
        self.at = Some(at);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTSIDE: Partition = Partition::Declaration;
    const LIFECYCLE: Partition = Partition::Lifecycle;

    const OUTSIDE_TABLE: [(RejectionReason, u32); 56] = [
        (RejectionReason::Malformed, 1),
        (RejectionReason::Unresolved, 2),
        (RejectionReason::MalformedPayload, 3),
        (RejectionReason::HelloRequired, 4),
        (RejectionReason::SessionClosed, 5),
        (RejectionReason::UnexpectedHello, 6),
        (RejectionReason::OutboundOnly, 7),
        (RejectionReason::RoleInsufficient, 8),
        (RejectionReason::ProtocolVersionMismatch, 9),
        (RejectionReason::IncompleteFeatures, 10),
        (RejectionReason::OwnerLocalRequired, 11),
        (RejectionReason::EntropyUnavailable, 15),
        (RejectionReason::GrantedUnrequestedRole, 16),
        (RejectionReason::LiveCorrelationUnavailable, 17),
        (RejectionReason::QueryResultEncodingFailed, 19),
        (RejectionReason::NoStandingPipeline, 20),
        (RejectionReason::InputNotAccepted, 21),
        (RejectionReason::ActivationFailed, 22),
        (RejectionReason::ArrivalRecorderStopped, 23),
        (RejectionReason::RevisionAdoptionFailed, 24),
        (RejectionReason::RevisionConflict, 26),
        (RejectionReason::JournalFormatRejected, 28),
        (RejectionReason::ClosedByClient, 29),
        (RejectionReason::RecoveryFailed, 30),
        (RejectionReason::EndedBeforeAnswering, 31),
        (RejectionReason::BypassUnsupported, 32),
        (RejectionReason::SubscriptionFailed, 33),
        (RejectionReason::InputStopping, 34),
        (RejectionReason::InputRetired, 35),
        (RejectionReason::HarnessTransportUnsupported, 36),
        (RejectionReason::HarnessConfigUnsupported, 37),
        (RejectionReason::PipelineUnavailable, 38),
        (RejectionReason::PipelineNotCreated, 39),
        (RejectionReason::CreationOutcomeUnknown, 40),
        (RejectionReason::QueryUnanswered, 41),
        (RejectionReason::ForeignPipeline, 42),
        (RejectionReason::IdempotencyConflict, 43),
        (RejectionReason::CommitFrameTooLarge, 44),
        (RejectionReason::ApprovalDenied, 46),
        (RejectionReason::UnknownQuestion, 47),
        (RejectionReason::TargetMismatch, 48),
        (RejectionReason::IncompatibleConnection, 49),
        (RejectionReason::UnknownHarness, 6_401),
        (RejectionReason::InvalidProgramPath, 6_402),
        (RejectionReason::ProgramNotExecutable, 6_403),
        (RejectionReason::InvalidAccountId, 6404),
        (RejectionReason::InvalidAccountHome, 6405),
        (RejectionReason::DuplicateAccount, 6406),
        (RejectionReason::AccountHomeUnavailable, 6407),
        (RejectionReason::AccountSessionPathConflict, 6408),
        (RejectionReason::AccountPoolUnsupported, 6409),
        (RejectionReason::AccountHomeSettingMissing, 6410),
        (RejectionReason::EmptyAccountPool, 6411),
        (RejectionReason::TerminalDeclarationRefused, 6412),
        (RejectionReason::HarnessPathReadFailed, 6413),
        (RejectionReason::HarnessVersionUnsupported, 6414),
    ];
    const LIFECYCLE_TABLE: [(RejectionReason, u32); 14] = [
        (RejectionReason::Malformed, 1),
        (RejectionReason::MalformedPayload, 1),
        (RejectionReason::AlreadyRunning, 4),
        (RejectionReason::RuntimeOpenFailed, 7),
        (RejectionReason::LifecyclePersistenceFailed, 8),
        (RejectionReason::DesiredRunningUnavailable, 9),
        (RejectionReason::HelloRequired, 10),
        (RejectionReason::SessionClosed, 11),
        (RejectionReason::OutboundOnly, 12),
        (RejectionReason::RoleInsufficient, 13),
        (RejectionReason::LiveCorrelationUnavailable, 14),
        (RejectionReason::QueryResultEncodingFailed, 15),
        (RejectionReason::PipelineUnavailable, 16),
        (RejectionReason::TargetMismatch, 17),
    ];

    fn expected(table: &[(RejectionReason, u32)], reason: RejectionReason) -> Option<u32> {
        table
            .iter()
            .find(|(arm, _)| *arm == reason)
            .map(|(_, code)| *code)
    }

    #[test]
    fn every_reason_answers_the_published_number_of_each_partition() {
        for reason in RejectionReason::ALL {
            assert_eq!(
                reason.code_in(OUTSIDE),
                expected(&OUTSIDE_TABLE, reason),
                "{reason:?} outside Lifecycle"
            );
            assert_eq!(
                reason.code_in(LIFECYCLE),
                expected(&LIFECYCLE_TABLE, reason),
                "{reason:?} in Lifecycle"
            );
        }
        for (reason, _) in OUTSIDE_TABLE.iter().chain(&LIFECYCLE_TABLE) {
            assert!(RejectionReason::ALL.contains(reason), "{reason:?}");
        }
    }

    #[test]
    fn every_partition_but_lifecycle_shares_one_line() {
        for partition in [
            Partition::SessionMechanics,
            Partition::Declaration,
            Partition::Query,
            Partition::Subscription,
            Partition::EventInjection,
            Partition::LedgerTransition,
            Partition::ReplayControl,
        ] {
            for reason in RejectionReason::ALL {
                assert_eq!(reason.code_in(partition), reason.code_in(OUTSIDE));
            }
        }
    }

    #[test]
    fn a_number_reads_back_as_its_reason_within_its_partition() {
        for (reason, code) in OUTSIDE_TABLE {
            assert_eq!(RejectionReason::from_code(OUTSIDE, code), Some(reason));
        }
        for (reason, code) in LIFECYCLE_TABLE {
            let read = RejectionReason::from_code(LIFECYCLE, code);
            if reason == RejectionReason::MalformedPayload {
                assert_eq!(read, Some(RejectionReason::Malformed));
            } else {
                assert_eq!(read, Some(reason));
            }
        }
    }

    #[test]
    fn a_number_outside_the_tables_does_not_resolve() {
        for code in [0_u32, 12, 13, 14, 18, 50, u32::MAX] {
            assert_eq!(RejectionReason::from_code(OUTSIDE, code), None, "{code}");
        }
        for code in [0_u32, 3, 18, 26, u32::MAX] {
            assert_eq!(RejectionReason::from_code(LIFECYCLE, code), None, "{code}");
        }
        for code in RejectionReason::RETIRED_OUTSIDE_LIFECYCLE {
            assert_eq!(RejectionReason::from_code(OUTSIDE, code), None, "{code}");
        }
    }

    #[test]
    fn every_reason_carries_a_message() {
        for reason in RejectionReason::ALL {
            assert!(!reason.message().is_empty(), "{reason:?}");
        }
    }

    #[test]
    fn a_rejection_carries_the_number_of_its_partition_and_its_builders() {
        let rejected = RejectionReason::PipelineUnavailable
            .reject(LIFECYCLE, "none")
            .hint("reopen the pipeline")
            .at(Value::string("lifecycle"));
        assert_eq!(rejected.code, 16);
        assert_eq!(rejected.message, "none");
        assert_eq!(rejected.hint.as_deref(), Some("reopen the pipeline"));
        assert_eq!(rejected.at, Some(Value::string("lifecycle")));
        assert_eq!(
            RejectionReason::PipelineUnavailable
                .reject(OUTSIDE, "none")
                .code,
            38
        );
    }
}
