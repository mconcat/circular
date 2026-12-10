
use crate::EffectFailure;
use circular_core::{ProducerIdentity, Stamp, Tick};
use circular_plan::{ActorId, EdgeId, PortId};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProcessingCause {
    EffectFailed(EffectFailure),
    OutcomeUnclaimed,
    InputOutOfDomain,
    DomainRejected,
    Poisoned,
    ApprovalRequired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PreprocessFailurePoint {
    pub edge: EdgeId,
    pub index: usize,
    pub kind: circular_plan::PreprocessKind,
    pub code: Option<String>,
}

#[must_use]
pub const fn classify_effect_failure(failure: EffectFailure) -> ProcessingCause {
    match failure {
        EffectFailure::ApprovalRequired => ProcessingCause::ApprovalRequired,
        other => ProcessingCause::EffectFailed(other),
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeadLetterReason {
    Processing(ProcessingCause),
    OutcomeUnclaimed,
    DestinationGone,
    Poisoned,
    ActorDeclared(crate::reason::DeclaredReason),
    /// The destination mailbox already holds its declared wire capacity.
    Capacity,
    /// The producer left the graph with output still waiting to be sent.
    SenderRetired,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeadLetterOrigin {
    actor: ActorId,
    port: Option<PortId>,
}

impl DeadLetterOrigin {
    #[must_use]
    pub const fn new(actor: ActorId, port: Option<PortId>) -> Self {
        Self { actor, port }
    }

    #[must_use]
    pub const fn actor(&self) -> &ActorId {
        &self.actor
    }

    #[must_use]
    pub const fn port(&self) -> Option<&PortId> {
        self.port.as_ref()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeadLetterRecord<P: ProducerIdentity, D> {
    subject: D,
    origin: DeadLetterOrigin,
    reason: DeadLetterReason,
    admitted: Stamp<P>,
    target: Option<EdgeId>,
    failure_point: Option<PreprocessFailurePoint>,
}

impl<P: ProducerIdentity, D> DeadLetterRecord<P, D> {
    #[must_use]
    pub const fn new(
        subject: D,
        origin: DeadLetterOrigin,
        reason: DeadLetterReason,
        admitted: Stamp<P>,
    ) -> Self {
        Self {
            subject,
            origin,
            reason,
            admitted,
            target: None,
            failure_point: None,
        }
    }

    #[must_use]
    pub fn with_target(mut self, edge: EdgeId) -> Self {
        self.target = Some(edge);
        self
    }

    #[must_use]
    pub fn with_failure_point(mut self, point: Option<PreprocessFailurePoint>) -> Self {
        self.failure_point = point;
        self
    }

    #[must_use]
    pub const fn failure_point(&self) -> Option<&PreprocessFailurePoint> {
        self.failure_point.as_ref()
    }

    #[must_use]
    pub const fn target(&self) -> Option<&EdgeId> {
        self.target.as_ref()
    }

    #[must_use]
    pub const fn subject(&self) -> &D {
        &self.subject
    }

    #[must_use]
    pub const fn origin(&self) -> &DeadLetterOrigin {
        &self.origin
    }

    #[must_use]
    pub const fn reason(&self) -> &DeadLetterReason {
        &self.reason
    }

    #[must_use]
    pub const fn admitted(&self) -> &Stamp<P> {
        &self.admitted
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IncarnationTransition {
    Activated {
        incarnation: u64,
    },
    Restarted {
        retired: u64,
        prepared: u64,
        remaining: usize,
    },
    ConfigRestarted {
        retired: u64,
        prepared: u64,
    },
    Abandoned {
        incarnation: u64,
        next_recovery: Tick,
    },
    ResumeDenied {
        incarnation: u64,
        next_recovery: Tick,
    },
    Draining {
        incarnation: u64,
    },
    Terminated {
        incarnation: u64,
    },
    ConfigApplied {
        incarnation: u64,
    },
}

#[cfg(test)]
mod tests {
    #[test]
    fn two_declared_reasons_stay_distinct_in_the_record() {
        let vocabulary = crate::ReasonDecl::<crate::DeadLettering>::try_from_names([
            "transform_failed",
            "output_shape_unresolved",
        ])
        .expect("two names");

        let one = super::DeadLetterReason::ActorDeclared(
            vocabulary.resolve("transform_failed").expect("declared"),
        );
        let other = super::DeadLetterReason::ActorDeclared(
            vocabulary
                .resolve("output_shape_unresolved")
                .expect("declared"),
        );

        assert_ne!(one, other, "two declared reasons folded into one value");
        let super::DeadLetterReason::ActorDeclared(carried) = &one else {
            panic!("it is an actor-declared reason");
        };
        assert_eq!(
            carried.name(),
            "transform_failed",
            "the name did not reach the record"
        );
    }

    use super::*;

    #[test]
    fn approval_required_keeps_its_processing_cause_instead_of_becoming_effect_failed() {
        assert_eq!(
            classify_effect_failure(EffectFailure::ApprovalRequired),
            ProcessingCause::ApprovalRequired
        );
        assert_eq!(
            classify_effect_failure(EffectFailure::EndpointGone),
            ProcessingCause::EffectFailed(EffectFailure::EndpointGone)
        );
    }
}
