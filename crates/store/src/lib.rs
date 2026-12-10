#![forbid(unsafe_code)]

mod approval;
pub mod approval_codec;
pub mod atomic_file;
mod column_codec;
pub use column_codec::{ColumnWriteContext, KeyframePolicy, ProductJournalReader};
#[cfg(any(test, feature = "test-support"))]
pub use column_codec::{commit_fixture_transactions, fixture_column};
mod group_commit;
mod journal_fold;
mod journal_view;
mod live_feed;
mod manifest;
mod memory;
mod outbox_request;
mod port;
mod product_identity;
mod product_journal;
mod product_schema;
mod query;
#[cfg(feature = "test-support")]
pub mod read_measurement;
mod record;
mod record_codec;
mod record_stamp_value;
mod rehydrate;
mod restart;
mod schedule_reservation;
mod shutdown;
mod stream_start;
pub use schedule_reservation::{ProductScheduleReservation, read_schedule_reservation};
mod sqlite;
mod surface_index;
mod transaction;
mod transaction_codec;

#[cfg(feature = "test-support")]
pub mod scripted_port;

pub use outbox_request::{
    CustodyFold, ProductCustodySnapshot, ProductOutboxCustody, ProductOutboxRequest,
};
#[cfg(any(test, feature = "test-support"))]
pub mod manifest_test_support;

pub use approval::{
    ApprovalLedger, ApprovalLedgerDecision, ApprovalLedgerDiagnostic, ApprovalLedgerSnapshot,
    ApprovalRequest, ApprovalRequestDisposition, ApprovalRow, ApprovalTerminal,
    ApprovalTerminalObservation,
};
pub use group_commit::{
    ACCEPTED_GROUP_COMMIT, AcceptedGroupCommit, AcceptedValueProvenance, BackendFailureParts,
    FlushResult, GroupCommitBackendFailure, GroupCommitCoordinator, GroupCommitPolicy,
    SettledSubmission, SubmissionId, SubmissionOutcome, UnsettledSubmissions,
};
pub use journal_fold::{JournalFoldHooks, ProductJournalFold};
pub use journal_view::{JournalView, PrefixSource, ViewRow, ViewRows};
pub use live_feed::LiveFrame;
pub use manifest::{
    Creation, FailureParams, ManifestGroups, ManifestSchema, PlacementParams, RevisionContext,
    RevisionContextError, RunInputs, RunManifest, TimeParams, encode_run_inputs,
};
pub use memory::{
    AppendBatch, AppendBatchError, AppendFailure, AppendRejectReason, AppendResult, MemoryStore,
    PagePolicy, PagePolicyError, PreparedAppend, Receipt, RecordRef,
};
pub use port::Store;
pub use product_identity::{
    ProductIdentityError, actor_from_value, actor_parts_from_value, actor_value, edge_value,
    identity_bytes, instance_key_from_value, instance_key_value, named_actor_value,
    record_actor_from_value, record_actor_value, record_stamp, scope_from_value, scope_value,
};
pub use product_journal::{
    ArrivalProjection, PositionedProjection, PositionedRecord, ProductJournalCodec,
    ProductRecordCodec, ProductRowCodec, ProductTransactionCodec, arrival_transaction,
    creation_bytes, creation_from_bytes, display_key_bytes, display_key_from_bytes,
    effect_outcome_arrival_owner, manifest_bytes, manifest_from_bytes, push_stamp,
    reencodes_identically, rehydrate_arrivals, take_stamp,
};
pub use product_schema::{
    DisplayKey, IncarnationId, OpaqueId, OperationId, ProductCreation, ProductStore,
    ProductTransaction, StreamId,
};
pub use query::{
    Bound, BucketRange, BucketRangeError, Cursor, CursorRejection, ObservationScope, Page, Query,
    ScanStart, StoreError, SurfaceSequence,
};
pub use record::{
    ArrivalBody, ArrivalKey, ArrivalOrigin, BoundaryFact, BoundaryKey, BoundaryRecord, Class,
    ClassKey, DisplayRecord, EmissionFact, EncodedRow, ObservationBucket, ObservationFact,
    ObservationItemKey, ObservationKey, ObservationRecord, Record, RecordHeader, RecordOrigin,
    RecordRowCodec, StoreSchema, StructureFact, StructureKey, StructureRecord,
};
pub use record_codec::{
    ACCOUNTING_FACT_TAG, APPROVAL_OPENING_POSITION, ARRIVAL_KEY_TAG, CAPABILITY_ORIGIN_TAG,
    CLASS_BOUNDARY, CLASS_OBSERVATION, DEAD_LETTER_FACT_TAG, DIAGNOSTIC_FACT_TAG,
    EFFECT_OUTCOME_ORIGIN_TAG, EnvelopeOrigin, LIFECYCLE_FACT_TAG, OpaqueWitness, RECORD_VERSION,
    REPLAY_SESSION_FACT_TAG, RESTART_FACT_TAG, RecordCodecError, RecordEnvelope,
    RecordIdentityCodec, STREAM_ITEM_KEY_TAG, decode_envelope, decode_many, encode_record,
    observation_fact_tag,
};
pub use record_stamp_value::{record_stamp_from_value, record_stamp_value};
pub use rehydrate::{JournalProjection, ProjectionRejection, RehydrateError, rehydrate};
pub use sqlite::{
    ApprovalAddress, ApprovalOperationAddress, JOURNAL_FORMAT_VERSION, PendingAddresses,
    PendingApproval, PendingOrdinal, PendingPortHead, PendingRecordKey, PendingSelection, PortKey,
    PortSide, PreparedSqliteBatch, RecoveredSqliteTransactionStore,
    RecoveringSqliteTransactionStore, SQLITE_FIXED_SCHEMA_VERSION, SelectionAddress,
    SqliteCommitError, SqliteCommitGroupReceipt, SqliteCommitReceipt, SqliteCommitSequence,
    SqliteGroupCommitCandidate, SqliteJournal, SqliteJournalEntry, SqliteJournalError,
    SqliteJournalErrorKind, SqliteJournalSnapshot, SqlitePayloadChecksum, SqliteRecoveryError,
    SqliteRecoveryFailure, SqliteRecoveryResult, SqliteTransactionCodec,
    SqliteTransactionGroupFailure, SqliteTransactionGroupFailureReason,
    SqliteTransactionGroupReceipt, SqliteTransactionOpenError, surface_key_bytes,
};
pub use transaction::{
    AtomicStoreTransactionPort, CommittedTransaction, CrashDurableTransactionPort,
    EmptyTransaction, GroupCommitFailure, GroupTransactionPort, RecordDigest,
    RecoveredTransactionModel, RecoveringTransactionModel, StoreTransaction,
    StoreTransactionFailure, StoreTransactionFailureReason, StoreTransactionOp,
    StoreTransactionReceipt, StoreTransactionRef, StoreTransactionReject, TransactionAppend,
    TransactionApproval, TransactionApprovalPhase, TransactionObservation, TransactionOutbox,
    TransactionOutboxPhase, TransactionRecoveryError, TransactionRecoveryFailure,
    TransactionRecoveryPlan, TransactionRecoveryResult, TransactionSchema,
};
pub use transaction_codec::{
    APPEND_FRONTIER, TransactionCodecError, TransactionParts, TransactionValueCodec,
    decode_transaction, encode_transaction, op_tag,
};

pub use circular_core::EncodedPayload;

pub use restart::{ProductRestartBody, RestartFacts, RestartReason, restart_record};
pub use shutdown::{ProductShutdownBody, last_shutdown, shutdown_record};
pub use stream_start::{ProductStreamStartBody, stream_start_record};

mod record_segments;
pub use record_segments::{RecordRow, RecordSegments, RecordSlice, RowIter, StoredRow};

mod arrival_result;

mod query_positions;
