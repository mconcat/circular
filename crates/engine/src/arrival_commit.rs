//! Delivery admission boundary between durable recording and an actor mailbox.
//!
//! The receiving actor supplies its own stamp and `ArrivalIndex`; only a successful commit
//! authorizes mailbox delivery. Exact retries return the first index and
//! are marked [`ArrivalCommitDisposition::Folded`]. The mailbox mutates only for `Recorded` or a
//! crash-window `Recovered` retry.

use circular_core::{ArrivalIndex, PortId, RecordedInstant, Stamp};
use circular_plan::{ActorId, NamedActorId};
use circular_runtime::{ArrivalOrigin, EffectFailure, EffectTerm, OutcomePayload};

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EventArrivalCommit {
    actor: NamedActorId,
    inlet: PortId,
    route_edge: Option<circular_plan::EdgeId>,
    expected_horizon: ArrivalIndex,
    at: Stamp<ActorId>,
    origin: ArrivalOrigin<ActorId, circular_runtime::EffectId, circular_runtime::EffectId>,
    causal_parents: Box<[Stamp<ActorId>]>,
    body: Result<circular_store::ArrivalBody<ActorId>, ArrivalCommitError>,
    encoded: Result<circular_core::EncodedPayload, ArrivalCommitError>,
    observed_at: RecordedInstant,
    result: circular_runtime::EnvelopeResult,
}

impl EventArrivalCommit {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        actor: NamedActorId,
        inlet: PortId,
        expected_horizon: ArrivalIndex,
        at: Stamp<ActorId>,
        origin: ArrivalOrigin<ActorId, circular_runtime::EffectId, circular_runtime::EffectId>,
        causal_parents: Box<[Stamp<ActorId>]>,
        payload: circular_actors::ProductPayload,
        observed_at: RecordedInstant,
    ) -> Self {
        let encoded = crate::product_arrival_journal::encode_event_payload(&payload);
        Self::new_encoded(
            actor,
            inlet,
            expected_horizon,
            at,
            origin,
            causal_parents,
            observed_at,
            encoded,
        )
    }

    /// Wire delivery carries the producer's encoding through to live publication.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_encoded(
        actor: NamedActorId,
        inlet: PortId,
        expected_horizon: ArrivalIndex,
        at: Stamp<ActorId>,
        origin: ArrivalOrigin<ActorId, circular_runtime::EffectId, circular_runtime::EffectId>,
        causal_parents: Box<[Stamp<ActorId>]>,
        observed_at: RecordedInstant,
        encoded: Result<circular_core::EncodedPayload, ArrivalCommitError>,
    ) -> Self {
        let route_edge = match &origin {
            ArrivalOrigin::EdgeDelivery { edge, .. } => Some(edge.clone()),
            ArrivalOrigin::Capability { .. } => None,
            _ => None,
        };
        let body = encoded.clone().map(circular_store::ArrivalBody::Owned);
        Self {
            body,
            encoded,
            result: circular_runtime::EnvelopeResult::Ok,
            actor,
            inlet,
            route_edge,
            expected_horizon,
            at,
            origin,
            causal_parents,
            observed_at,
        }
    }

    /// The durable reference and the live payload have separate ownership.
    pub(crate) fn with_body(mut self, body: circular_store::ArrivalBody<ActorId>) -> Self {
        self.body = Ok(body);
        self
    }

    pub(crate) fn body(&self) -> Result<&circular_store::ArrivalBody<ActorId>, ArrivalCommitError> {
        self.body.as_ref().map_err(Clone::clone)
    }

    pub(crate) fn encoded(&self) -> Result<&circular_core::EncodedPayload, ArrivalCommitError> {
        self.encoded.as_ref().map_err(Clone::clone)
    }

    pub(crate) fn with_result(mut self, result: circular_runtime::EnvelopeResult) -> Self {
        self.result = result;
        self
    }
    pub(crate) fn result(&self) -> &circular_runtime::EnvelopeResult {
        &self.result
    }

    pub(crate) fn with_route_edge(mut self, edge: Option<circular_plan::EdgeId>) -> Self {
        self.route_edge = edge;
        self
    }
    pub(crate) fn route_edge(&self) -> Option<&circular_plan::EdgeId> {
        self.route_edge.as_ref()
    }

    pub(crate) const fn actor(&self) -> &NamedActorId {
        &self.actor
    }

    pub(crate) const fn inlet(&self) -> &PortId {
        &self.inlet
    }

    pub(crate) const fn expected_horizon(&self) -> ArrivalIndex {
        self.expected_horizon
    }

    pub(crate) const fn at(&self) -> &Stamp<ActorId> {
        &self.at
    }

    pub(crate) const fn origin(
        &self,
    ) -> &ArrivalOrigin<ActorId, circular_runtime::EffectId, circular_runtime::EffectId> {
        &self.origin
    }

    pub(crate) const fn causal_parents(&self) -> &[Stamp<ActorId>] {
        &self.causal_parents
    }

    pub(crate) const fn observed_at(&self) -> RecordedInstant {
        self.observed_at
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EffectArrivalCommit {
    actor: NamedActorId,
    expected_horizon: ArrivalIndex,
    at: Stamp<ActorId>,
    effect: circular_runtime::EffectId,
    cause: Stamp<ActorId>,
    term: Option<EffectTerm>,
    result: Result<OutcomePayload, EffectFailure>,
    failure_progress: Vec<circular_runtime::AgentProgressRecord>,
    observed_at: RecordedInstant,
}

impl EffectArrivalCommit {
    #[allow(clippy::too_many_arguments)]
    pub(crate) const fn new(
        actor: NamedActorId,
        expected_horizon: ArrivalIndex,
        at: Stamp<ActorId>,
        effect: circular_runtime::EffectId,
        cause: Stamp<ActorId>,
        term: Option<EffectTerm>,
        result: Result<OutcomePayload, EffectFailure>,
        observed_at: RecordedInstant,
    ) -> Self {
        Self {
            actor,
            expected_horizon,
            at,
            effect,
            cause,
            term,
            result,
            failure_progress: Vec::new(),
            observed_at,
        }
    }

    #[must_use]
    pub(crate) fn with_failure_progress(
        mut self,
        progress: &[circular_runtime::AgentProgressRecord],
    ) -> Self {
        self.failure_progress = progress.to_vec();
        self
    }

    pub(crate) fn failure_progress(&self) -> &[circular_runtime::AgentProgressRecord] {
        &self.failure_progress
    }

    pub(crate) const fn actor(&self) -> &NamedActorId {
        &self.actor
    }

    pub(crate) const fn expected_horizon(&self) -> ArrivalIndex {
        self.expected_horizon
    }

    pub(crate) const fn at(&self) -> &Stamp<ActorId> {
        &self.at
    }

    pub(crate) fn effect(&self) -> circular_runtime::EffectId {
        self.effect.clone()
    }

    pub(crate) const fn cause(&self) -> &Stamp<ActorId> {
        &self.cause
    }

    pub(crate) const fn term(&self) -> Option<&EffectTerm> {
        self.term.as_ref()
    }

    pub(crate) const fn result(&self) -> &Result<OutcomePayload, EffectFailure> {
        &self.result
    }

    pub(crate) const fn observed_at(&self) -> RecordedInstant {
        self.observed_at
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ArrivalCommitDisposition {
    Recorded,
    Recovered,
    Folded,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ArrivalCommitReceipt {
    index: ArrivalIndex,
    disposition: ArrivalCommitDisposition,
    at: Stamp<ActorId>,
    observed_at: RecordedInstant,
}

impl ArrivalCommitReceipt {
    pub(crate) fn recorded_event(
        index: ArrivalIndex,
        at: Stamp<ActorId>,
        observed_at: RecordedInstant,
    ) -> Self {
        Self::folded_event(index, ArrivalCommitDisposition::Recorded, at, observed_at)
    }

    pub(crate) fn folded_event(
        index: ArrivalIndex,
        disposition: ArrivalCommitDisposition,
        at: Stamp<ActorId>,
        observed_at: RecordedInstant,
    ) -> Self {
        Self {
            index,
            disposition,
            at,
            observed_at,
        }
    }

    pub(crate) const fn needs_mailbox(&self) -> bool {
        matches!(
            self.disposition,
            ArrivalCommitDisposition::Recorded | ArrivalCommitDisposition::Recovered
        )
    }

    pub(crate) const fn index(&self) -> ArrivalIndex {
        self.index
    }

    #[cfg(test)]
    pub(crate) const fn disposition(&self) -> ArrivalCommitDisposition {
        self.disposition
    }

    pub(crate) const fn observed_at(&self) -> RecordedInstant {
        self.observed_at
    }

    pub(crate) const fn at(&self) -> &Stamp<ActorId> {
        &self.at
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ArrivalCommitError {
    FoldedHorizonMismatch {
        actor: ActorId,
        recorded: ArrivalIndex,
        mailbox: ArrivalIndex,
    },
    UnexpectedReceipt,
    Rejected {
        operation: usize,
        reason: circular_store::StoreTransactionReject<circular_store::ProductTransaction>,
    },
    Codec(circular_store::TransactionCodecError),
    RecordRejected(circular_store::AppendFailure<circular_store::ProductStore>),
    RecordEncoding,
    RecordDecoding,
    MissingBoundaryArrival,
    WrongRecordConstructor,
    CoordinatorGone,
    BackendAmbiguous(circular_store::SqliteJournalErrorKind),
    /// The backend committed; reading its namespace metadata then failed.
    CommittedMetadataReadFailed(circular_store::SqliteJournalErrorKind),
    RecordCodec(circular_store::RecordCodecError),
    RecordBatch(circular_store::AppendBatchError),
    RecordKeyExhausted,
    IdentityCarriedDifferentFacts {
        actor: ActorId,
    },
}

impl std::fmt::Display for ArrivalCommitError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FoldedHorizonMismatch {
                actor,
                recorded,
                mailbox,
            } => write!(
                formatter,
                "folded arrival horizon mismatch for {actor:?}: recorded={}, mailbox={}",
                recorded.get(),
                mailbox.get()
            ),
            Self::UnexpectedReceipt => {
                formatter.write_str("arrival commit returned a receipt of the wrong kind")
            }
            Self::Rejected { operation, reason } => {
                write!(
                    formatter,
                    "arrival transaction rejected at operation {operation}: {reason:?}"
                )
            }
            Self::Codec(error) => {
                write!(
                    formatter,
                    "arrival transaction encoding rejected: {error:?}"
                )
            }
            Self::RecordRejected(reason) => write!(
                formatter,
                "record admission rejected the submission before commit: {reason:?}"
            ),
            Self::RecordEncoding => {
                formatter.write_str("arrival record encoding did not produce canonical form")
            }
            Self::RecordDecoding => {
                formatter.write_str("failed to decode stored arrival transaction")
            }
            Self::MissingBoundaryArrival => {
                formatter.write_str("stored record has no Boundary arrival")
            }
            Self::WrongRecordConstructor => {
                formatter.write_str("effect outcomes require the dedicated record constructor")
            }
            Self::CoordinatorGone => formatter
                .write_str("the arrival commit coordinator stopped before replying. The commit status is unknown."),
            Self::BackendAmbiguous(source) => {
                write!(
                    formatter,
                    "arrival group commit has an ambiguous backend outcome: {source:?}"
                )
            }
            Self::CommittedMetadataReadFailed(source) => write!(
                formatter,
                "committed arrival metadata read failed: {source:?}"
            ),
            Self::RecordCodec(source) => write!(formatter, "arrival record codec: {source:?}"),
            Self::RecordBatch(source) => write!(formatter, "arrival record batch: {source:?}"),
            Self::RecordKeyExhausted => formatter.write_str("journal record key space exhausted"),
            Self::IdentityCarriedDifferentFacts { actor } => write!(
                formatter,
                "the same arrival identity carried different facts at {actor:?}"
            ),
        }
    }
}

impl std::error::Error for ArrivalCommitError {}

impl From<circular_store::AppendFailure<circular_store::ProductStore>> for ArrivalCommitError {
    fn from(failure: circular_store::AppendFailure<circular_store::ProductStore>) -> Self {
        Self::RecordRejected(failure)
    }
}

impl ArrivalCommitError {
    /// The cause's literal family.arm code, using the shared failure-detail vocabulary.
    /// No configuration slot owns a recorder failure, so the detail's slot is Null.
    #[must_use]
    pub fn detail(&self) -> circular_actors::FailureDetail {
        use circular_store::{
            AppendRejectReason as A, ProductIdentityError as I, RecordCodecError as C,
            SqliteJournalErrorKind as S, StoreTransactionReject as R, TransactionCodecError as T,
        };
        let code = match self {
            Self::Rejected { reason, .. } => match reason {
                R::RecordRejected { .. } => "transaction_rejected.record_rejected",
                R::AppendConflict { .. } => "transaction_rejected.append_conflict",
                R::OutboxConflict { .. } => "transaction_rejected.outbox_conflict",
                R::OutboxMissing { .. } => "transaction_rejected.outbox_missing",
                R::OutboxAlreadySettled { .. } => "transaction_rejected.outbox_already_settled",
                R::OutboxAlreadySubmitted { .. } => "transaction_rejected.outbox_already_submitted",
                R::OutboxNotSubmitted { .. } => "transaction_rejected.outbox_not_submitted",
                R::ApprovalConflict { .. } => "transaction_rejected.approval_conflict",
                R::ApprovalMissing { .. } => "transaction_rejected.approval_missing",
                R::ApprovalDecisionConflict { .. } => {
                    "transaction_rejected.approval_decision_conflict"
                }
                R::ObservationConflict { .. } => "transaction_rejected.observation_conflict",
            },
            Self::Codec(reason) => match reason {
                T::Truncated => "transaction_codec.truncated",
                T::UnencodableIdentity(_) => "transaction_codec.unencodable_identity",
                T::UnknownOperation(_) => "transaction_codec.unknown_operation",
                T::UnsupportedRecordFormat { .. } => "transaction_codec.unsupported_record_format",
                T::UnexpectedFieldCount { .. } => "transaction_codec.unexpected_field_count",
                T::MalformedField { .. } => "transaction_codec.malformed_field",
                T::LengthOutOfRange => "transaction_codec.length_out_of_range",
                T::Empty => "transaction_codec.empty",
            },
            Self::RecordRejected(circular_store::AppendFailure::Rejected { reason, .. }) => {
                match reason {
                    A::ConflictingRecord(_) => "append_rejected.conflicting_record",
                    A::MissingManifest => "append_rejected.missing_manifest",
                    A::BoundaryAtOrBeforeSealedTick { .. } => {
                        "append_rejected.boundary_at_or_before_sealed_tick"
                    }
                    A::StampDidNotIncrease { .. } => "append_rejected.stamp_did_not_increase",
                }
            }
            Self::RecordRejected(circular_store::AppendFailure::StorageUnavailable { .. }) => {
                "append_failure.storage_unavailable"
            }
            Self::RecordRejected(circular_store::AppendFailure::IntegrityLost { .. }) => {
                "append_failure.integrity_lost"
            }
            Self::RecordCodec(reason) => match reason {
                C::Truncated => "record_codec.truncated",
                C::UnknownVersion(_) => "record_codec.unknown_version",
                C::UnknownClass(_) => "record_codec.unknown_class",
                C::UnknownArrivalOrigin(_) => "record_codec.unknown_arrival_origin",
                C::UnknownObservationFact(_) => "record_codec.unknown_observation_fact",
                C::OriginFactMismatch => "record_codec.origin_fact_mismatch",
                C::UnknownOrigin(_) => "record_codec.unknown_origin",
                C::InvalidPositionTag(_) => "record_codec.invalid_position_tag",
                C::LengthOutOfRange => "record_codec.length_out_of_range",
                C::LengthMismatch => "record_codec.length_mismatch",
                C::Identity(reason) => match reason {
                    I::UnpublishedArm(_) => "record_identity.unpublished_arm",
                    I::Codec => "record_identity.codec",
                    I::Malformed(_) => "record_identity.malformed",
                },
            },
            Self::RecordBatch(circular_store::AppendBatchError::Empty) => "record_batch.empty",
            Self::BackendAmbiguous(reason) => match reason {
                S::Io => "backend_ambiguous.io",
                S::Database => "backend_ambiguous.database",
                S::ReadOnly => "backend_ambiguous.read_only",
                S::PermissionDenied => "backend_ambiguous.permission_denied",
                S::AlreadyExists => "backend_ambiguous.already_exists",
                S::Missing => "backend_ambiguous.missing",
                S::NotRegularFile => "backend_ambiguous.not_regular_file",
                S::PermissionsTooBroad => "backend_ambiguous.permissions_too_broad",
                S::Poisoned => "backend_ambiguous.poisoned",
                S::Contended => "backend_ambiguous.contended",
                S::WrongApplicationId => "backend_ambiguous.wrong_application_id",
                S::UnsupportedSchema => "backend_ambiguous.unsupported_schema",
                S::UnsupportedJournalFormat => "backend_ambiguous.unsupported_journal_format",
                S::UnsupportedRecordFormat => "backend_ambiguous.unsupported_record_format",
                S::SchemaObjects => "backend_ambiguous.schema_objects",
                S::Integrity => "backend_ambiguous.integrity",
                S::MetadataRows => "backend_ambiguous.metadata_rows",
                S::MetadataSequenceMismatch => "backend_ambiguous.metadata_sequence_mismatch",
                S::SequenceExhausted => "backend_ambiguous.sequence_exhausted",
                S::SequenceOutOfRange => "backend_ambiguous.sequence_out_of_range",
                S::SequenceGap => "backend_ambiguous.sequence_gap",
                S::PayloadChecksum => "backend_ambiguous.payload_checksum",
                S::EmptyCommitGroup => "backend_ambiguous.empty_commit_group",
                S::ReceiptMismatch => "backend_ambiguous.receipt_mismatch",
            },
            Self::CommittedMetadataReadFailed(reason) => match reason {
                S::Io => "committed_metadata_read.io",
                S::Database | S::ReadOnly | S::PermissionDenied => {
                    "committed_metadata_read.database"
                }
                S::AlreadyExists => "committed_metadata_read.already_exists",
                S::Missing => "committed_metadata_read.missing",
                S::NotRegularFile => "committed_metadata_read.not_regular_file",
                S::PermissionsTooBroad => "committed_metadata_read.permissions_too_broad",
                S::Poisoned => "committed_metadata_read.poisoned",
                S::Contended => "committed_metadata_read.contended",
                S::WrongApplicationId => "committed_metadata_read.wrong_application_id",
                S::UnsupportedSchema => "committed_metadata_read.unsupported_schema",
                S::UnsupportedJournalFormat => "committed_metadata_read.unsupported_journal_format",
                S::UnsupportedRecordFormat => "committed_metadata_read.unsupported_record_format",
                S::SchemaObjects => "committed_metadata_read.schema_objects",
                S::Integrity => "committed_metadata_read.integrity",
                S::MetadataRows => "committed_metadata_read.metadata_rows",
                S::MetadataSequenceMismatch => "committed_metadata_read.metadata_sequence_mismatch",
                S::SequenceExhausted => "committed_metadata_read.sequence_exhausted",
                S::SequenceOutOfRange => "committed_metadata_read.sequence_out_of_range",
                S::SequenceGap => "committed_metadata_read.sequence_gap",
                S::PayloadChecksum => "committed_metadata_read.payload_checksum",
                S::EmptyCommitGroup => "committed_metadata_read.empty_commit_group",
                S::ReceiptMismatch => "committed_metadata_read.receipt_mismatch",
            },
            Self::FoldedHorizonMismatch { .. } => "arrival_commit.folded_horizon_mismatch",
            Self::UnexpectedReceipt => "arrival_commit.unexpected_receipt",
            Self::RecordEncoding => "arrival_commit.record_encoding",
            Self::RecordDecoding => "arrival_commit.record_decoding",
            Self::MissingBoundaryArrival => "arrival_commit.missing_boundary_arrival",
            Self::WrongRecordConstructor => "arrival_commit.wrong_record_constructor",
            Self::CoordinatorGone => "arrival_commit.coordinator_gone",
            Self::RecordKeyExhausted => "arrival_commit.record_key_exhausted",
            Self::IdentityCarriedDifferentFacts { .. } => {
                "arrival_commit.identity_carried_different_facts"
            }
        };
        circular_actors::FailureDetail::new(code, None)
    }
}
