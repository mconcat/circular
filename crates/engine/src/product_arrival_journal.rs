//! Product delivery and observation journal backed by the existing transaction/group-commit chain.
//!
//! Each receiving actor supplies its arrival stamp and ordinal. The writer returns a receipt
//! after SQLite FULL-sync. Producers enqueue emission bodies on the same FIFO before fanout. The
//! accepted `32 / 2 ms` group policy is injected unchanged.
//!
//! Observation payloads still use the provisional product `Value` encoding. The journal treats
//! them as opaque record bytes, so this on-disk representation may change after beta when the
//! canonical Value codec replaces it.

use crate::arrival_commit::{
    ArrivalCommitError, ArrivalCommitReceipt, EffectArrivalCommit, EventArrivalCommit,
};
use crate::runtime_approval::{ApprovalCommit, ApprovalRecord, RuntimeApprovalFold};
use circular_actors::ProductPayload;
use circular_core::{ArrivalIndex, EncodedPayload, EventId, PayloadVersionTag};
use circular_plan::{ActorId, NamedActorId};
use circular_runtime::ArrivalOrigin as RuntimeArrivalOrigin;
use circular_store::{
    ACCEPTED_GROUP_COMMIT, AppendBatch, ArrivalOrigin, BoundaryFact, BoundaryKey, BoundaryRecord,
    ClassKey, ColumnWriteContext, GroupCommitCoordinator, GroupCommitPolicy, MemoryStore, OpaqueId,
    PagePolicy, ProductJournalCodec, ProductRecordCodec, ProductStore, ProductTransaction, Record,
    RecordOrigin, RecoveringSqliteTransactionStore, StoreTransaction, StoreTransactionOp,
    StoreTransactionRef, StreamId, SubmissionOutcome, TransactionAppend, TransactionObservation,
    arrival_transaction, encode_record,
};
use std::collections::BTreeMap;
#[cfg(test)]
use std::convert::Infallible;
use std::path::Path;
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    mpsc,
};
use std::time::Instant;

#[path = "journal_ceiling.rs"]
mod ceiling;
use ceiling::JournalCeiling;
#[cfg(test)]
pub(crate) use ceiling::recorded_journal_ceiling;
pub(crate) use ceiling::{
    JournalCeilingChange, JournalCeilingPrefix, JournalMeasure, RuntimeArrivalLimits, ceiling_code,
};

const LIVE_TAIL_COMPACT_THRESHOLD: usize = 4_096;
const LIVE_TAIL_RETAIN_ROWS: usize = 1_024;

pub const PRODUCT_STORE_PAGE_MAXIMUM: std::num::NonZeroUsize =
    std::num::NonZeroUsize::new(64).expect("the product store page ceiling is positive");

/// One run journal's physical and logical growth.
///
/// `bytes` counts retained transaction bytes in this run namespace. `records` is
/// the ProductStore record-key prefix, so observation records count beside
/// arrivals instead of disappearing inside one group-commit transaction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProductArrivalJournalUsage {
    pub bytes: u64,
    pub records: u64,
}

pub(crate) struct ArrivalBootFold {
    edit: crate::kernel::edit::Boot,
    journal: circular_store::ProductJournalFold,
    journal_path: Option<std::path::PathBuf>,
    records: Option<(Vec<Record<ProductStore>>, Vec<u64>)>,
    /// The latest tick a published record stands at; none before the first record.
    latest: Option<u64>,
    system: Option<crate::kernel::system::Boot>,
    ceiling: Option<JournalCeilingPrefix>,
    approvals: Option<crate::runtime_approval::ApprovalBoot>,
    pre_cut: Option<(usize, crate::recovery_checkpoint::PreCutInputs)>,
    live_inputs: crate::recovery_checkpoint::PreCutInputs,
    boot_entries: Vec<crate::recovery_checkpoint::BootFoldEntry>,
    manifest: Option<circular_store::RunManifest<ProductStore>>,
    scanned_commits: u64,
}

/// Owned assembly output; it is never retained on the journal handle.
pub(crate) struct ArrivalBoot {
    pub(crate) edit: crate::kernel::edit::Boot,
    pub(crate) restart: circular_store::RestartFacts,
    /// The start tick of the next life's clock: the tick after every recorded one, 0 when nothing
    /// is recorded. No point of an earlier life stands at it.
    pub(crate) origin: circular_core::Tick,
    pub(crate) system: crate::kernel::system::Boot,
    pub(crate) approvals: RuntimeApprovalFold,
    pub(crate) pre_cut: Option<(usize, crate::recovery_checkpoint::PreCutInputs)>,
}

impl ArrivalBootFold {
    pub(crate) fn new(collect_records: bool) -> Self {
        let page = PRODUCT_STORE_PAGE_MAXIMUM;
        Self {
            edit: Default::default(),
            journal: circular_store::ProductJournalFold::new(
                crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE.to_owned(),
                PagePolicy::new(page, page).expect("accepted page policy"),
            ),
            journal_path: None,
            records: collect_records.then(|| (Vec::new(), Vec::new())),
            latest: None,
            system: None,
            ceiling: None,
            approvals: None,
            pre_cut: None,
            live_inputs: Default::default(),
            boot_entries: Vec::new(),
            manifest: None,
            scanned_commits: 0,
        }
    }

    pub(crate) fn authoring(
        &self,
    ) -> Result<&Arc<crate::authoring_assembly::ledger::AuthoringState>, String> {
        self.edit
            .authority()
            .ok_or_else(|| "the edit prefix has no creation".into())
    }
    pub(crate) fn read_view(mut self) -> circular_store::JournalView {
        let path = self.journal_path.take();
        let (mut prefix, _) = self.into_writer(0);
        prefix.seal_all();
        match path {
            Some(path) => circular_store::JournalView::split(
                circular_store::PrefixSource::new(
                    Arc::new(path),
                    crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
                ),
                Arc::new(prefix),
            ),
            None => circular_store::JournalView::memory(Arc::new(prefix)),
        }
    }

    pub(crate) fn extend(
        &mut self,
        snapshot: &circular_store::SqliteJournalSnapshot,
        input: &mut dyn FnMut(&Record<ProductStore>),
    ) -> Result<(), circular_store::SqliteJournalError> {
        self.scanned_commits = self
            .scanned_commits
            .saturating_add(snapshot.entries().len() as u64);
        let Self {
            edit,
            journal,
            journal_path: _,
            records,
            latest,
            system,
            ceiling,
            approvals,
            pre_cut: _,
            live_inputs,
            boot_entries,
            manifest,
            scanned_commits: _,
        } = self;
        let restoring = approvals.is_some();
        let edit = std::cell::RefCell::new(edit);
        let approval_error = std::cell::RefCell::new(Ok(()));
        let boot_entries = std::cell::RefCell::new(boot_entries);
        let mut end_ordinal =
            (journal.published().origin() + journal.published().records().len()) as u64;
        let mut publish = |_commit: u64, record: &Record<ProductStore>| -> Result<(), String> {
            approval_error.borrow().clone()?;
            input(record);
            if restoring {
                edit.borrow_mut().retain(record)?;
                if let Record::Structure(structure) = record {
                    let circular_store::StructureFact::RunManifest(m) = structure.fact();
                    if manifest.is_none() {
                        *manifest = Some(m.clone());
                    }
                }
                if crate::recovery_checkpoint::is_edit_fold_record(record) {
                    boot_entries.borrow_mut().push(
                        crate::recovery_checkpoint::BootFoldEntry::EditRecord(record.clone()),
                    );
                }
            } else {
                edit.borrow_mut().retain_authority(record)?;
            }
            if let Some(ceiling) = ceiling {
                ceiling.retain(record)?;
            }
            *latest = (*latest).max(Some(record.header().at().physical_time().get()));
            if let Some(system) = system {
                let prior = crate::kernel::record::LifeStart::of(record)
                    .and_then(|(actor, _)| system.issuer_emissions(actor));
                system.retain(record)?;
                if restoring {
                    end_ordinal += 1;
                    live_inputs.retain(end_ordinal, record, system, &edit.borrow(), prior);
                }
            }
            Ok(())
        };
        let mut observe = |commit: u64, record: &Record<ProductStore>| -> Result<(), String> {
            if let Some((rows, commits)) = records.as_mut() {
                rows.push(record.clone());
                commits.push(commit);
            }
            Ok(())
        };
        journal.extend(
            snapshot,
            &mut circular_store::JournalFoldHooks {
                transaction: &mut |transaction, rows| {
                    if let Some(approvals) = approvals {
                        approvals.retain(transaction, rows, |index, item| {
                            if approval_error.borrow().is_ok() {
                                *approval_error.borrow_mut() =
                                    edit.borrow_mut().retain_approval(index, item);
                            }
                        });
                        let ops: Vec<_> = transaction
                            .operations()
                            .iter()
                            .filter(|op| crate::recovery_checkpoint::is_approval_op(op))
                            .cloned()
                            .collect();
                        let app_rows: Vec<_> = rows
                            .iter()
                            .map(circular_store::EncodedRow::record)
                            .filter(|r| crate::recovery_checkpoint::is_approval_record(r))
                            .cloned()
                            .collect();
                        if !ops.is_empty() || !app_rows.is_empty() {
                            boot_entries.borrow_mut().push(
                                crate::recovery_checkpoint::BootFoldEntry::Approval {
                                    ops,
                                    rows: app_rows,
                                },
                            );
                        }
                    }
                },
                record: &mut observe,
                published_record: &mut publish,
            },
        )?;
        approval_error.into_inner().map_err(Into::into)
    }

    pub(crate) fn into_writer(self, next_record_key: u64) -> (MemoryStore<ProductStore>, u64) {
        let next_record_key = next_record_key.max(self.journal.next_record_key());
        (self.journal.into_published(), next_record_key)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArrivalRecorderStop {
    reason: ArrivalCommitError,
}

impl ArrivalRecorderStop {
    #[must_use]
    pub const fn code(&self) -> circular_protocol::rejection_code::RejectionReason {
        circular_protocol::rejection_code::RejectionReason::ArrivalRecorderStopped
    }

    #[must_use]
    pub const fn reason(&self) -> &ArrivalCommitError {
        &self.reason
    }
}

#[derive(Clone)]
pub struct ProductDurableArrivalJournal {
    path: Arc<std::path::PathBuf>,
    prefix_source: circular_store::PrefixSource,
    boot_scanned_commits: u64,
    sender: WriterSender,
    /// A standalone open returns only the journal. Its approval owner takes this handoff once.
    standalone_approvals: Option<Arc<Mutex<Option<RuntimeApprovalFold>>>>,
    prefix: Arc<arc_swap::ArcSwap<MemoryStore<ProductStore>>>,
    record_count: Arc<AtomicU64>,
    /// This run namespace's retained bytes, republished by the writer after every
    /// group commit. The writer's journal handle carries the value forward, so
    /// neither an injection nor a publication reads the file to learn the size.
    namespace_bytes: Arc<AtomicU64>,
    ceiling_changes: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<JournalCeilingChange>>>>,
    recorder_stop: Arc<OnceLock<ArrivalRecorderStop>>,
    publication_finished: Arc<AtomicBool>,
    drained_through: Arc<AtomicUsize>,
    record_wake: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

/// Read custody of the writer's publication, without a sender or an executor.
/// A failed batch may still publish its already committed receipts before returning.
#[derive(Clone)]
pub(crate) struct ArrivalReadPrefix {
    publication_finished: Arc<AtomicBool>,
    /// The same writer's stop fact ([`ArrivalRecorderStop`]): set once, never cleared.
    recorder_stop: Arc<OnceLock<ArrivalRecorderStop>>,
    path: Arc<std::path::PathBuf>,
    prefix_source: circular_store::PrefixSource,
    prefix: Arc<arc_swap::ArcSwap<MemoryStore<ProductStore>>>,
}

impl ArrivalReadPrefix {
    /// The writer's stop fact, when it stopped; `None` while it stands or after a normal close.
    pub(crate) fn recorder_stop(&self) -> Option<ArrivalRecorderStop> {
        self.recorder_stop.get().cloned()
    }

    /// Acquire this before the prefix: a terminal subscription must include every
    /// publication that preceded the writer's end, even after failure was known.
    pub(crate) fn finished(&self) -> bool {
        self.publication_finished.load(Ordering::Acquire)
    }

    pub(crate) fn read_view(&self) -> circular_store::JournalView {
        circular_store::JournalView::split(self.prefix_source.clone(), self.prefix.load_full())
    }

    pub(crate) fn source_custody_root(&self) -> &Path {
        self.path.parent().expect("owned journal directory")
    }
}

/// One producer's writing hand: every submission stamped by this producer goes
/// through it. The context owns the producer identity and its committed bases.
#[derive(Clone)]
pub struct ColumnJournal {
    context: ColumnWriteContext,
    journal: ProductDurableArrivalJournal,
}

/// One producer's emission-body submissions, without access to other journal writes.
pub(crate) struct EmissionBodyJournal(ColumnJournal);

impl EmissionBodyJournal {
    pub(crate) fn submit_emission_body(
        &self,
        at: circular_core::Stamp<ActorId>,
        body: circular_store::EmissionFact,
    ) -> Result<(), ArrivalCommitError> {
        self.0.submit_emission_body(at, body)
    }
}

/// An owned read-only journal prefix with no arrival submission authority.
pub struct ProductReadOnlyArrivalJournal {
    records: Box<[Record<ProductStore>]>,
    #[cfg(test)]
    commits: Box<[u64]>,
}

impl ProductReadOnlyArrivalJournal {
    #[must_use]
    pub fn records(&self) -> &[Record<ProductStore>] {
        &self.records
    }
}

pub(crate) enum ApprovalMutation {
    Open(circular_runtime::EffectId, EncodedPayload),
    Approve(circular_runtime::EffectId),
    Settle(circular_runtime::EffectId, circular_store::ApprovalTerminal),
}

struct WriterOwner {
    sender: Option<tokio::sync::mpsc::UnboundedSender<WriterCommand>>,
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Drop for WriterOwner {
    fn drop(&mut self) {
        drop(self.sender.take());
        if let Some(worker) = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
            && worker.thread().id() != std::thread::current().id()
        {
            let _ = worker.join();
        }
    }
}

#[derive(Clone)]
struct WriterSender(Arc<WriterOwner>);
impl WriterSender {
    fn new(
        sender: tokio::sync::mpsc::UnboundedSender<WriterCommand>,
        worker: Option<std::thread::JoinHandle<()>>,
    ) -> Self {
        Self(Arc::new(WriterOwner {
            sender: Some(sender),
            worker: Mutex::new(worker),
        }))
    }

    fn send_raw(
        &self,
        command: WriterCommand,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<WriterCommand>> {
        self.0
            .sender
            .as_ref()
            .expect("live writer owner holds sender")
            .send(command)
    }

    fn send(
        &self,
        command: Command,
        context: Option<ColumnWriteContext>,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<WriterCommand>> {
        let shutdown = matches!(&command, Command::Records(records, _, _)
            if matches!(records.as_ref(), [Record::Observation(row)]
                if matches!(row.header().key(), ClassKey::Observation(circular_store::ObservationKey::StreamItem(_, _, item))
                    if *item.kind() == circular_core::BuiltinObservationName::DaemonShutdown)));
        self.send_raw(if shutdown {
            WriterCommand::Shutdown(command, context)
        } else {
            WriterCommand::Append(command, context)
        })
    }
}
enum WriterCommand {
    /// Carries System's finished submission, never stamp material. It is the
    /// final transaction; later queued commands cannot follow its exit fact.
    Shutdown(Command, Option<ColumnWriteContext>),
    Close {
        reply: mpsc::SyncSender<Result<(), String>>,
        #[cfg(test)]
        failure: Option<ArrivalCommitError>,
    },
    /// Every Append-bearing command comes from a [`ColumnJournal`] submission
    /// with that producer's own context. `None` is only the approval
    /// operations, which carry no Append.
    Append(Command, Option<ColumnWriteContext>),
}

pub(crate) type ArrivalAnswer = Result<ArrivalCommitReceipt, ArrivalCommitError>;
type ArrivalReply = tokio::sync::oneshot::Sender<ArrivalAnswer>;

enum Command {
    EmissionBody {
        at: circular_core::Stamp<ActorId>,
        body: circular_store::EmissionFact,
    },
    Approval(ApprovalMutation, RecordsReply),
    Event(Box<EventArrivalCommit>, ArrivalReply),
    Capability(Box<Record<ProductStore>>, ArrivalReply),
    Effect(Box<EffectArrivalCommit>, ArrivalReply),
    Records(
        Box<[Record<ProductStore>]>,
        Vec<(usize, EncodedPayload)>,
        RecordsReply,
    ),
}

pub(crate) enum RecordsReply {
    #[cfg(test)]
    Blocking(mpsc::SyncSender<Result<(), String>>),
    Task(tokio::sync::oneshot::Sender<Result<u64, ArrivalCommitError>>),
}

impl RecordsReply {
    fn send(self, result: Result<u64, ArrivalCommitError>) {
        match self {
            #[cfg(test)]
            Self::Blocking(sender) => {
                let _ = sender.send(
                    result
                        .map(|_| ())
                        .map_err(|error| format!("product record append failed: {error}")),
                );
            }
            Self::Task(sender) => {
                let _ = sender.send(result);
            }
        }
    }
}

impl ProductDurableArrivalJournal {
    /// Assembly opens a producer's writing hand for a life: a new segment of
    /// its column, starting at the first submission's CURRENT keyframe. Nothing
    /// is read from the journal; later submissions carry this context.
    pub fn open_column(&self, producer: &ActorId) -> Result<ColumnJournal, String> {
        let context = ColumnWriteContext::new(producer).map_err(|error| format!("{error:?}"))?;
        Ok(ColumnJournal {
            context,
            journal: self.clone(),
        })
    }

    pub fn set_record_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.record_wake.lock().expect("record wake") = Some(wake);
    }

    pub(crate) fn submit_approval(
        &self,
        mutation: ApprovalMutation,
    ) -> tokio::sync::oneshot::Receiver<Result<u64, ArrivalCommitError>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.send_with_reply(Command::Approval(mutation, RecordsReply::Task(reply)), None);
        answer
    }

    pub(crate) fn path(&self) -> &Path {
        self.path.as_path()
    }

    pub(crate) fn take_approval_fold(&self) -> Option<RuntimeApprovalFold> {
        self.standalone_approvals
            .as_ref()?
            .lock()
            .expect("approval assembly")
            .take()
    }

    /// Open the state journal without creating a writer thread
    /// or retaining any writable SQLite handle. It folds the journal once from its first commit.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<ProductReadOnlyArrivalJournal, String> {
        let path = path.as_ref();
        let snapshot = circular_store::SqliteJournal::read_only_namespace_after(
            path,
            crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            0,
        )
        .map_err(|error| format!("product arrival read-only open failed: {error}"))?;
        let mut fold = ArrivalBootFold::new(true);
        fold.extend(&snapshot, &mut |_| {})
            .map_err(|error| format!("product arrival read-only rehydrate failed: {error}"))?;
        drop(snapshot);
        fold.journal.custody()?;
        let (records, _commits) = fold.records.take().unwrap_or_default();
        Ok(ProductReadOnlyArrivalJournal {
            records: records.into_boxed_slice(),
            #[cfg(test)]
            commits: _commits.into_boxed_slice(),
        })
    }

    /// Retain the readable publication when opening a root's writer failed.
    /// This opens no writer and performs no recovery writes.
    pub(crate) fn open_read_view<E>(path: &Path) -> Result<circular_store::JournalView, E>
    where
        E: From<circular_store::SqliteJournalError> + From<String>,
    {
        let snapshot = circular_store::SqliteJournal::read_only_namespace_after(
            path,
            crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            0,
        )?;
        let mut fold = ArrivalBootFold::new(false);
        fold.extend(&snapshot, &mut |_| {}).map_err(String::from)?;
        let (mut prefix, _) = fold.into_writer(0);
        prefix.seal_all();
        Ok(circular_store::JournalView::split(
            circular_store::PrefixSource::new(
                Arc::new(path.to_path_buf()),
                crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            ),
            Arc::new(prefix),
        ))
    }

    /// Open the writer without committing records. Assembly gives System its
    /// issuer and column; only System's first submission starts the stream.
    /// The writer folds the journal here, once, from its first commit; boot recovery reads the
    /// prefix it publishes ([`Self::read_prefix`]) instead of folding the journal again.
    pub fn open_unseeded(path: impl AsRef<Path>, run: StreamId) -> Result<Self, String> {
        Self::open_writer(path.as_ref(), run, None, &mut |_| {}, None).map(Self::standalone)
    }

    fn standalone((mut journal, boot): (Self, ArrivalBoot)) -> Self {
        journal.standalone_approvals = Some(Arc::new(Mutex::new(Some(boot.approvals))));
        journal
    }

    #[cfg(test)]
    pub(crate) fn open_with_ceiling(
        path: impl AsRef<Path>,
        run: StreamId,
        limits: RuntimeArrivalLimits,
        actor: NamedActorId,
    ) -> Result<Self, String> {
        Self::open_writer(
            path.as_ref(),
            run,
            Some((limits, actor)),
            &mut |_| {},
            Some(Default::default()),
        )
        .map(Self::standalone)
    }

    pub(crate) fn ceiling_changes(
        &self,
    ) -> tokio::sync::mpsc::UnboundedReceiver<JournalCeilingChange> {
        self.ceiling_changes
            .lock()
            .expect("ceiling changes")
            .take()
            .unwrap_or_else(|| tokio::sync::mpsc::unbounded_channel().1)
    }

    pub(crate) fn open_for_boot(
        path: &Path,
        run: StreamId,
        ceiling: Option<(RuntimeArrivalLimits, NamedActorId)>,
        input: &mut dyn FnMut(&Record<ProductStore>),
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> Result<(Self, ArrivalBoot), String> {
        Self::open_writer(path, run, ceiling, input, Some(diagnostics))
    }

    fn open_writer(
        path: &Path,
        run: StreamId,
        ceiling: Option<(RuntimeArrivalLimits, NamedActorId)>,
        input: &mut dyn FnMut(&Record<ProductStore>),
        diagnostics: Option<crate::diagnostics::Diagnostics>,
    ) -> Result<(Self, ArrivalBoot), String> {
        let mut fold = Self::boot_fold(ceiling.as_ref())?;
        fold.journal_path = Some(path.to_path_buf());
        match circular_store::SqliteJournal::read_only_namespace_after(
            path,
            crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            0,
        ) {
            Ok(snapshot) => {
                fold.extend(&snapshot, input)
                    .map_err(|error| format!("product arrival rehydrate failed: {error}"))?;
            }
            Err(circular_store::SqliteJournalError::Missing(_)) => {}
            Err(error) => return Err(format!("product arrival journal open failed: {error}")),
        }
        Self::open_after_boot(path, run, ceiling, input, diagnostics, fold)
    }

    fn boot_fold(
        ceiling: Option<&(RuntimeArrivalLimits, NamedActorId)>,
    ) -> Result<ArrivalBootFold, String> {
        let mut fold = ArrivalBootFold::new(false);
        fold.system = Some(crate::kernel::system::Boot::default());
        fold.approvals = Some(Default::default());
        fold.ceiling = ceiling
            .map(|(_, actor)| JournalCeilingPrefix::new(actor))
            .transpose()?;
        Ok(fold)
    }

    pub(crate) fn read_for_boot(
        path: &Path,
        ceiling: Option<&(RuntimeArrivalLimits, NamedActorId)>,
        input: &mut dyn FnMut(&Record<ProductStore>),
    ) -> Result<ArrivalBootFold, circular_store::SqliteJournalError> {
        let page = PRODUCT_STORE_PAGE_MAXIMUM;
        let page_policy = PagePolicy::new(page, page).expect("accepted page policy");
        let ceiling_actor = ceiling.map(|(_, actor)| actor);
        if let Some(ckpt) = crate::recovery_checkpoint::RecoveryCheckpoint::load_verified(
            path,
            crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
        ) && let Some((
            edit,
            journal,
            latest,
            system,
            ceiling_prefix,
            approvals,
            origin,
            pre_cut_inputs,
            boot_entries,
            manifest,
        )) = ckpt.into_boot_parts(
            path,
            crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            page_policy,
            ceiling_actor,
        ) {
            let c_scan = journal.through();
            let mut fold = ArrivalBootFold {
                edit,
                journal,
                journal_path: Some(path.to_path_buf()),
                records: None,
                latest,
                system: Some(system),
                ceiling: ceiling_prefix,
                approvals: Some(approvals),
                pre_cut: Some((origin, pre_cut_inputs.clone())),
                live_inputs: pre_cut_inputs,
                boot_entries,
                manifest,
                scanned_commits: 0,
            };
            let tail = circular_store::SqliteJournal::read_only_namespace_after(
                path,
                crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
                c_scan,
            )?;
            fold.extend(&tail, input)?;
            return Ok(fold);
        }
        let mut fold = Self::boot_fold(ceiling)?;
        fold.journal_path = Some(path.to_path_buf());
        let snapshot = circular_store::SqliteJournal::read_only_namespace_after(
            path,
            crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            0,
        )?;
        fold.extend(&snapshot, input)?;
        Ok(fold)
    }

    pub(crate) fn open_after_boot(
        path: &Path,
        run: StreamId,
        ceiling: Option<(RuntimeArrivalLimits, NamedActorId)>,
        input: &mut dyn FnMut(&Record<ProductStore>),
        diagnostics: Option<crate::diagnostics::Diagnostics>,
        mut fold: ArrivalBootFold,
    ) -> Result<(Self, ArrivalBoot), String> {
        let (journal, tail) = circular_store::SqliteJournal::open_namespace_after(
            path,
            crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            fold.journal.through(),
        )
        .map_err(|error| format!("product arrival journal open failed: {error}"))?;
        fold.extend(&tail, input)
            .map_err(|error| format!("product arrival rehydrate failed: {error}"))?;
        drop(tail);
        journal.restore_product_indexes(
            &fold.journal,
            crate::actor_records::selection_subject,
            |record| outcome_address(record).map_err(|e| e.to_string()),
        )?;
        let mut next_record_key = fold.journal.next_record_key();
        let model = fold
            .journal
            .take_model()
            .ok_or("boot fold's transaction model was already taken")?;
        let recovering =
            RecoveringSqliteTransactionStore::from_recovered(journal, ProductJournalCodec, model);
        let recovered = recovering
            .recover_outboxes(
                |_, _| -> Result<Option<TransactionObservation<ProductTransaction>>, String> {
                    Err("an open outbox has no owner in this kernel".into())
                },
            )
            .map_err(|error| format!("product arrival recovery failed: {:?}", error.failure()))?;
        let (store, _) = recovered.into_parts();

        let mut store = store;
        let snapshot = store.path().to_path_buf();
        let retained_bytes = store
            .retained_namespace_bytes()
            .map_err(|error| format!("arrival journal metadata failed: {error}"))?
            .ok_or_else(|| "arrival journal store routes no namespace".to_owned())?;
        let committed = store
            .journal_snapshot_since(fold.journal.through())
            .map_err(|error| format!("product arrival snapshot failed: {error:?}"))?;
        fold.extend(&committed, input)
            .map_err(|error| format!("product arrival rehydrate failed: {error}"))?;
        drop(committed);
        let origin = match fold.latest {
            None => 0,
            Some(latest) => latest.checked_add(1).ok_or_else(|| {
                format!("cannot start the clock after the last recorded tick, {latest}")
            })?,
        };
        let boot_scanned_commits = fold.scanned_commits;
        let mut pre_cut = fold.pre_cut.take();
        let system_boot = fold.system.take().expect("writer assembly fold");
        let from_checkpoint = pre_cut.is_some();
        if let Some((_, pre)) = &mut pre_cut {
            pre.pre_life_emitted = fold.live_inputs.pre_life_emitted.clone();
            pre.load_cell_facts(store.journal(), system_boot.lives(), &fold.live_inputs)?;
        }
        let tracker_system = system_boot.clone();
        let tracker_cut = fold.journal.last_namespace_sequence();
        let tracker_latest = fold.latest;
        let tracker_manifest = fold.manifest.take();
        let (tracker_shutdown, tracker_poisoned) = match fold.journal.shutdown_state() {
            None => (None, false),
            Some((seq, Ok(body))) => (Some((*seq, body.clone())), false),
            Some((_, Err(_))) => (None, true),
        };
        let tracker_entries = std::mem::take(&mut fold.boot_entries);
        let tracker_inputs = std::mem::take(&mut fold.live_inputs);
        let (approval_commits, commits) = tokio::sync::mpsc::unbounded_channel();
        let boot = ArrivalBoot {
            edit: std::mem::take(&mut fold.edit),
            restart: fold.journal.restart_facts(store.model())?,
            origin: circular_core::Tick::new(origin),
            system: system_boot,
            approvals: RuntimeApprovalFold::new(
                fold.approvals.take().expect("approval assembly fold"),
                commits,
            ),
            pre_cut,
        };
        let recorded_ceiling = fold.ceiling.take();
        let (changes, ceiling_changes) = tokio::sync::mpsc::unbounded_channel();
        let ceiling = ceiling.map(|(limits, actor)| {
            JournalCeiling::new(
                limits,
                actor,
                recorded_ceiling.expect("ceiling boot fold"),
                changes,
                diagnostics.clone().expect("ceiling assembly diagnostics"),
            )
        });
        let (mut rehydrated, following_key) = fold.into_writer(next_record_key);
        next_record_key = following_key;
        if from_checkpoint {
            store.set_pruned_key_ceiling(next_record_key);
        }
        rehydrated.seal_all();
        let total_ordinals = (rehydrated.origin() + rehydrated.records().len()) as u64;
        let mut tracker = crate::recovery_checkpoint::RecoveryTracker::new(
            run,
            tracker_cut,
            total_ordinals,
            next_record_key,
            tracker_latest,
            tracker_manifest,
            tracker_shutdown,
            tracker_entries,
            tracker_system,
            tracker_inputs,
            &boot.edit,
            tracker_poisoned,
        );
        if ceiling.is_some() && rehydrated.records().len() >= LIVE_TAIL_COMPACT_THRESHOLD {
            let ceiling_snap = ceiling.as_ref().map(JournalCeiling::snapshot);
            tracker.write_checkpoint(
                store.path(),
                store.journal(),
                rehydrated
                    .column_heads()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                ceiling_snap,
                diagnostics.as_ref(),
            );
            let target_origin =
                rehydrated.origin() + rehydrated.records().len() - LIVE_TAIL_RETAIN_ROWS;
            rehydrated.roll_origin_to(target_origin);
            let cutoff = next_record_key.saturating_sub(LIVE_TAIL_RETAIN_ROWS as u64);
            let cutoff_id = OpaqueId::new(cutoff);
            store.prune_model_keys_below(&cutoff_id, &cutoff_id, cutoff);
        }
        let prefix_source = store.prefix_source()?;
        let drained_through = Arc::new(AtomicUsize::new(rehydrated.records().len()));
        let prefix = Arc::new(arc_swap::ArcSwap::from_pointee(
            rehydrated.published_prefix(),
        ));
        let record_count = Arc::new(AtomicU64::new(next_record_key));
        let namespace_bytes = Arc::new(AtomicU64::new(retained_bytes));
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        let path = Arc::new(snapshot);
        let commit_boundary = Arc::new(std::sync::RwLock::new(()));
        let recorder_stop = Arc::new(OnceLock::new());
        let publication_finished = Arc::new(AtomicBool::new(false));
        let record_wake: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>> =
            Arc::new(Mutex::new(None));
        let shared = SharedWriterState {
            approval_commits,
            diagnostics,
            prefix: prefix.clone(),
            record_count: record_count.clone(),
            namespace_bytes: namespace_bytes.clone(),
            commit_boundary: commit_boundary.clone(),
            recorder_stop: recorder_stop.clone(),
            publication_finished: publication_finished.clone(),
            record_wake: record_wake.clone(),
        };
        let writer_runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(|error| error.to_string())?;
        let worker = std::thread::Builder::new()
            .name("circular-arrival-group-commit".to_owned())
            .spawn(move || {
                writer_runtime.block_on(writer_loop(
                    receiver,
                    run,
                    store,
                    rehydrated,
                    next_record_key,
                    shared,
                    ceiling,
                    tracker,
                ));
            })
            .map_err(|error| {
                format!(
                    "product arrival writer thread failed for {}: {error}",
                    path.display()
                )
            })?;
        let journal = Self {
            path,
            prefix_source,
            boot_scanned_commits,
            sender: WriterSender::new(sender, Some(worker)),
            standalone_approvals: None,
            prefix,
            record_count,
            namespace_bytes,
            ceiling_changes: Arc::new(Mutex::new(Some(ceiling_changes))),
            recorder_stop,
            publication_finished,
            drained_through,
            record_wake,
        };
        Ok((journal, boot))
    }

    /// Read this run's namespace size and record-key prefix.
    ///
    /// Both are values the writer carries forward as it appends, so this answer
    /// costs two atomic loads. It measures only this run's namespace, never the
    /// shared file's other runs.
    #[must_use]
    pub fn usage(&self) -> ProductArrivalJournalUsage {
        ProductArrivalJournalUsage {
            bytes: self.namespace_bytes.load(Ordering::Acquire),
            records: self.record_count.load(Ordering::Acquire),
        }
    }

    pub fn file_bytes(&self) -> Result<u64, String> {
        crate::state_journal::state_journal_file_bytes(&self.path)
    }

    pub(crate) fn source_custody_root(&self) -> &Path {
        self.path.parent().expect("owned journal directory")
    }

    /// Drain submitted commands and close the writer without issuing a fact.
    /// Product shutdown instead closes with System's final stamped submission.
    pub fn close(&self) -> Result<(), String> {
        if let Some(stop) = self.recorder_stop() {
            return Err(stop.reason().to_string());
        }
        let (reply, answer) = mpsc::sync_channel(0);
        self.sender
            .send_raw(WriterCommand::Close {
                reply,
                #[cfg(test)]
                failure: None,
            })
            .map_err(|_| self.closed_reason().to_string())?;
        answer
            .recv()
            .map_err(|_| self.closed_reason().to_string())?
    }

    #[cfg(test)]
    pub(crate) fn fail_recording(&self, reason: ArrivalCommitError) {
        let (reply, answer) = mpsc::sync_channel(0);
        if self
            .sender
            .send_raw(WriterCommand::Close {
                reply,
                failure: Some(reason),
            })
            .is_ok()
        {
            let _ = answer.recv();
        }
    }

    #[must_use]
    pub fn recorder_stop(&self) -> Option<ArrivalRecorderStop> {
        self.recorder_stop.get().cloned()
    }

    /// The writer publishes only a sealed, committed journal prefix. Reads take no lock.
    pub fn read_prefix(&self) -> Arc<MemoryStore<ProductStore>> {
        self.prefix.load_full()
    }

    #[must_use]
    pub fn boot_scanned_commits(&self) -> u64 {
        self.boot_scanned_commits
    }

    #[must_use]
    pub fn read_view(&self) -> circular_store::JournalView {
        circular_store::JournalView::split(self.prefix_source.clone(), self.read_prefix())
    }

    pub(crate) fn reader(&self) -> ArrivalReadPrefix {
        ArrivalReadPrefix {
            publication_finished: self.publication_finished.clone(),
            recorder_stop: self.recorder_stop.clone(),
            path: self.path.clone(),
            prefix_source: self.prefix_source.clone(),
            prefix: self.prefix.clone(),
        }
    }
}

#[cfg(test)]
impl ProductDurableArrivalJournal {
    /// Fixture seeding is unavailable to product callers.
    pub(crate) fn open(
        path: impl AsRef<Path>,
        run: StreamId,
        seed: Vec<Record<ProductStore>>,
    ) -> Result<Self, String> {
        let journal = Self::open_unseeded(path, run)?;
        if journal.usage().records == 0 {
            if !seed.is_empty() {
                journal.append_records(
                    AppendBatch::try_new(seed).map_err(|e| format!("seed: {e:?}"))?,
                )?;
            }
        }
        Ok(journal)
    }

    /// Each fixture submission uses its column owner's writing hand: the
    /// receiving actor for Arrival and Admission, otherwise the producer.
    pub(crate) fn append_records(&self, batch: AppendBatch<ProductStore>) -> Result<(), String> {
        let records: Vec<_> = batch.records().cloned().collect();
        for records in records
            .chunk_by(|a, b| circular_store::fixture_column(a) == circular_store::fixture_column(b))
        {
            self.open_column(circular_store::fixture_column(&records[0]))?
                .append_records(records.to_vec())?;
        }
        Ok(())
    }

    pub(crate) fn commit_event(
        &self,
        candidate: &EventArrivalCommit,
    ) -> Result<ArrivalCommitReceipt, ArrivalCommitError> {
        self.open_column(&candidate.actor().as_actor_id())
            .expect("test column opens")
            .submit_event(candidate.clone())
            .blocking_recv()
            .map_err(|_| self.closed_reason())?
    }

    pub(crate) fn commit_effect(
        &self,
        candidate: &EffectArrivalCommit,
    ) -> Result<ArrivalCommitReceipt, ArrivalCommitError> {
        self.open_column(&candidate.actor().as_actor_id())
            .expect("test column opens")
            .submit_effect(candidate.clone())
            .blocking_recv()
            .map_err(|_| self.closed_reason())?
    }
}

impl ProductDurableArrivalJournal {
    fn closed_reason(&self) -> ArrivalCommitError {
        self.recorder_stop()
            .map_or(ArrivalCommitError::CoordinatorGone, |stop| stop.reason)
    }

    fn send_command(
        &self,
        command: Command,
        context: Option<ColumnWriteContext>,
    ) -> Result<(), (Command, ArrivalCommitError)> {
        if let Some(stop) = self.recorder_stop() {
            return Err((command, stop.reason().clone()));
        }
        self.sender.send(command, context).map_err(|refused| {
            let (WriterCommand::Append(command, _) | WriterCommand::Shutdown(command, _)) =
                refused.0
            else {
                unreachable!("WriterSender::send wraps a submission")
            };
            (command, self.closed_reason())
        })
    }

    fn send_with_reply(&self, command: Command, context: Option<ColumnWriteContext>) {
        if let Err((command, error)) = self.send_command(command, context) {
            reply_failure(command, error);
        }
    }
}

impl ColumnJournal {
    pub(crate) fn read_view(&self) -> circular_store::JournalView {
        self.journal.read_view()
    }

    #[cfg(test)]
    pub(crate) fn fail_recording(&self, reason: ArrivalCommitError) {
        self.journal.fail_recording(reason);
    }

    /// Narrow this column's writing hand to emission bodies only.
    pub(crate) fn emission_bodies(&self) -> EmissionBodyJournal {
        EmissionBodyJournal(self.clone())
    }

    #[cfg(test)]
    fn append_records(&self, records: Vec<Record<ProductStore>>) -> Result<(), String> {
        let (reply, answer) = mpsc::sync_channel(0);
        self.journal
            .send_command(
                Command::Records(
                    records.into_boxed_slice(),
                    Vec::new(),
                    RecordsReply::Blocking(reply),
                ),
                Some(self.context.clone()),
            )
            .map_err(|(_, error)| format!("product record append failed: {error}"))?;
        answer
            .recv()
            .map_err(|_| self.journal.closed_reason().to_string())?
    }

    /// Approval transactions are keyed by approval and use no column context.
    pub(crate) fn submit_approval(
        &self,
        mutation: ApprovalMutation,
    ) -> tokio::sync::oneshot::Receiver<Result<u64, ArrivalCommitError>> {
        self.journal.submit_approval(mutation)
    }

    /// Status of the same writer queue used by this column.
    #[must_use]
    pub fn recorder_stop(&self) -> Option<ArrivalRecorderStop> {
        self.journal.recorder_stop()
    }

    /// The fixed custody path; this does not read the journal.
    pub(crate) fn source_custody_root(&self) -> &Path {
        self.journal.source_custody_root()
    }

    /// Queue a producer-owned emission before fanout; success is not a durable receipt. Every
    /// emission is recorded once, whether or not a wire leaves its outlet.
    pub fn submit_emission_body(
        &self,
        at: circular_core::Stamp<ActorId>,
        body: circular_store::EmissionFact,
    ) -> Result<(), ArrivalCommitError> {
        self.journal
            .send_command(
                Command::EmissionBody { at, body },
                Some(self.context.clone()),
            )
            .map_err(|(_, reason)| reason)
    }

    pub(crate) fn submit_event(
        &self,
        candidate: EventArrivalCommit,
    ) -> tokio::sync::oneshot::Receiver<ArrivalAnswer> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.journal.send_with_reply(
            Command::Event(Box::new(candidate), reply),
            Some(self.context.clone()),
        );
        answer
    }

    pub(crate) fn submit_capability(
        &self,
        at: circular_core::Stamp<ActorId>,
        index: circular_core::ArrivalIndex,
        sender: circular_runtime::CapabilitySender,
        question: circular_runtime::CapabilityQuestion,
        right: circular_runtime::CapabilityRight,
        correlation: Option<circular_core::ArrivalIndex>,
        body: EncodedPayload,
        observed_at: circular_core::RecordedInstant,
    ) -> tokio::sync::oneshot::Receiver<ArrivalAnswer> {
        let record = Record::Boundary(BoundaryRecord::arrival(
            at.producer().clone(),
            at,
            RecordOrigin::Stream,
            ArrivalOrigin::Capability {
                sender,
                life: (),
                question,
                right,
                correlation,
            },
            circular_store::ArrivalBody::Owned(body),
            index,
            Box::new([]),
            observed_at,
            None,
        ));
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.journal.send_with_reply(
            Command::Capability(Box::new(record), reply),
            Some(self.context.clone()),
        );
        answer
    }

    pub fn submit_records(
        &self,
        records: Vec<Record<ProductStore>>,
        live_bodies: Vec<(usize, EncodedPayload)>,
    ) -> tokio::sync::oneshot::Receiver<Result<u64, ArrivalCommitError>> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.journal.send_with_reply(
            Command::Records(
                records.into_boxed_slice(),
                live_bodies,
                RecordsReply::Task(reply),
            ),
            Some(self.context.clone()),
        );
        answer
    }

    pub(crate) fn submit_effect(
        &self,
        candidate: EffectArrivalCommit,
    ) -> tokio::sync::oneshot::Receiver<ArrivalAnswer> {
        let (reply, answer) = tokio::sync::oneshot::channel();
        self.journal.send_with_reply(
            Command::Effect(Box::new(candidate), reply),
            Some(self.context.clone()),
        );
        answer
    }
}

/// Address facts one recorded row hands to the store's index, built in the same pass as
/// `rows`.
struct RowAddress {
    /// Observation selection kind and subject (A1).
    selection: Option<(u8, Option<Vec<u8>>)>,
    port: Option<circular_store::PortKey>,
    /// The effect identity bytes when this row is that effect's own outcome arrival.
    outcome: Option<Vec<u8>>,
}

fn outcome_address(record: &Record<ProductStore>) -> Result<Option<Vec<u8>>, ArrivalCommitError> {
    crate::runtime_approval::own_effect_outcome(record)
        .map(|effect| effect.encode())
        .transpose()
        .map_err(|_| ArrivalCommitError::RecordEncoding)
}

struct PendingWrite {
    command: Command,
    rows: Box<[circular_store::EncodedRow<ProductStore>]>,
    addresses: Box<[RowAddress]>,
    approval: Option<StoreTransactionOp<ProductTransaction>>,
    admitted: Option<circular_store::PreparedAppend<ProductStore>>,
    rejection: Option<ArrivalCommitError>,
    record_keys: Box<[OpaqueId]>,
    arrival: Option<PendingArrival>,
    restored: Vec<(usize, EncodedPayload)>,
}

impl PendingWrite {
    fn notify_approvals(
        &mut self,
        commit: u64,
        approval_outcomes: &[u32],
        shared: &SharedWriterState,
    ) {
        let operation = self.approval.take();
        let mut indexed = approval_outcomes.iter().copied().peekable();
        let records: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(position, row)| {
                let record = row.record();
                let outcome = indexed.next_if(|&op| op as usize == position).map(|_| {
                    crate::runtime_approval::own_effect_outcome(record)
                        .expect("indexed outcome arrival")
                });
                ApprovalRecord::read(record, outcome)
            })
            .collect();
        if (operation.is_some() || !records.is_empty())
            && shared
                .approval_commits
                .send(ApprovalCommit {
                    sequence: commit,
                    operation,
                    records,
                })
                .is_err()
        {
            let detail =
                format!("circular: approval ledger stopped receiving journal commits at {commit}");
            if let Some(output) = &shared.diagnostics {
                output.send(detail);
            } else {
                eprintln!("{detail}");
            }
        }
    }
}

struct PendingArrival {
    index: ArrivalIndex,
}

struct SharedWriterState {
    approval_commits: tokio::sync::mpsc::UnboundedSender<ApprovalCommit>,
    diagnostics: Option<crate::diagnostics::Diagnostics>,
    prefix: Arc<arc_swap::ArcSwap<MemoryStore<ProductStore>>>,
    record_count: Arc<AtomicU64>,
    namespace_bytes: Arc<AtomicU64>,
    commit_boundary: Arc<std::sync::RwLock<()>>,
    recorder_stop: Arc<OnceLock<ArrivalRecorderStop>>,
    publication_finished: Arc<AtomicBool>,
    record_wake: Arc<Mutex<Option<Arc<dyn Fn() + Send + Sync>>>>,
}

fn stop_recording(shared: &SharedWriterState, reason: ArrivalCommitError) {
    let stop = ArrivalRecorderStop { reason };
    if shared.recorder_stop.set(stop.clone()).is_ok() {
        if let Some(diagnostics) = &shared.diagnostics {
            diagnostics.send(format!(
                "circular: arrival recorder stopped with code {} ({}). This pipeline is no longer recording arrivals: {}",
                stop.code().recorded_code(),
                stop.code().message(),
                stop.reason(),
            ));
        }
        shared.wake_readers();
    }
}

impl SharedWriterState {
    fn wake_readers(&self) {
        let wake = self.record_wake.lock().ok().and_then(|wake| wake.clone());
        if let Some(wake) = wake {
            wake();
        }
    }
}

impl Drop for SharedWriterState {
    fn drop(&mut self) {
        self.publication_finished.store(true, Ordering::Release);
        self.wake_readers();
    }
}

fn publish_prefix(shared: &SharedWriterState, rehydrated: &MemoryStore<ProductStore>) {
    shared.prefix.store(Arc::new(rehydrated.published_prefix()));
    let wake = shared.record_wake.lock().ok().and_then(|wake| wake.clone());
    if let Some(wake) = wake {
        wake();
    }
}

async fn writer_loop<
    C: circular_store::SqliteTransactionCodec<
            ProductTransaction,
            Error = circular_store::TransactionCodecError,
        >,
>(
    mut receiver: tokio::sync::mpsc::UnboundedReceiver<WriterCommand>,
    run: StreamId,
    store: circular_store::RecoveredSqliteTransactionStore<ProductTransaction, C>,
    mut rehydrated: MemoryStore<ProductStore>,
    mut next_key: u64,
    shared: SharedWriterState,
    mut ceiling: Option<JournalCeiling>,
    mut tracker: crate::recovery_checkpoint::RecoveryTracker,
) {
    let policy = GroupCommitPolicy::from(ACCEPTED_GROUP_COMMIT.candidate());
    let mut coordinator = GroupCommitCoordinator::new(store, policy);
    let mut prior_reader = circular_store::ProductJournalReader::default();
    if let Some(ceiling) = &mut ceiling {
        ceiling.measure(writer_usage(&shared), coordinator.store().path());
    }
    let mut deferred = None;
    loop {
        let first = match deferred.take() {
            Some(command) => command,
            None => match receiver.recv().await {
                Some(command) => command,
                None => break,
            },
        };
        let closing = matches!(&first, WriterCommand::Shutdown(..));
        let mut commands = match first {
            WriterCommand::Close {
                reply,
                #[cfg(test)]
                failure,
            } => {
                #[cfg(test)]
                let reason = if let Some(reason) = failure {
                    stop_recording(&shared, reason.clone());
                    reason
                } else {
                    ArrivalCommitError::CoordinatorGone
                };
                #[cfg(not(test))]
                let reason = ArrivalCommitError::CoordinatorGone;
                let queued = drain_queued(&mut receiver, deferred.take()).await;
                drop(coordinator);
                drop(shared);
                reject_drained(queued, &reason);
                let _ = reply.send(Ok(()));
                return;
            }
            WriterCommand::Append(command, context) | WriterCommand::Shutdown(command, context) => {
                vec![(command, context)]
            }
        };
        let deadline = Instant::now() + policy.max_wait();
        while !closing && !commands.is_empty() && commands.len() < policy.max_batch_size().get() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match tokio::time::timeout(deadline.saturating_duration_since(now), receiver.recv())
                .await
            {
                Ok(Some(
                    shutdown @ (WriterCommand::Close { .. } | WriterCommand::Shutdown(..)),
                )) => {
                    deferred = Some(shutdown);
                    break;
                }
                Ok(Some(WriterCommand::Append(command, context))) => {
                    commands.push((command, context))
                }
                Ok(None) | Err(_) => {
                    break;
                }
            }
        }
        let mut pending = BTreeMap::new();
        let mut prep_replies: Vec<Box<dyn FnOnce() + Send>> = Vec::new();
        let mut commands = commands.into_iter();
        while let Some((command, context)) = commands.next() {
            let non_arrival = matches!(
                &command,
                Command::Records(_, _, _) | Command::Approval(_, _) | Command::EmissionBody { .. }
            );
            let prepared = prepare_command(
                &rehydrated,
                coordinator.store().journal(),
                &mut prior_reader,
                run,
                command,
                next_key,
            )
            .and_then(|prepared| {
                match prepared {
                    Prepared::Write(mut write, mut transaction, following_key) => {
                        if let Some(context) = context {
                            transaction = Box::new(context.bind(*transaction));
                        }
                        match prepare_live_rows(&transaction, &write.restored).and_then(|rows| {
                            let addresses = rows
                                .iter()
                                .map(|row| {
                                    let selection =
                                        crate::actor_records::selection_subject(row.record())
                                            .map_err(|_| ArrivalCommitError::RecordDecoding)?;
                                    let outcome = outcome_address(row.record())?;
                                    let port = circular_store::PortKey::of(row.record())
                                        .map_err(|_| ArrivalCommitError::RecordEncoding)?;
                                    Ok(RowAddress {
                                        selection,
                                        outcome,
                                        port,
                                    })
                                })
                                .collect::<Result<Vec<_>, ArrivalCommitError>>()?;
                            Ok((rows, addresses.into_boxed_slice()))
                        }) {
                            Ok((rows, addresses)) => {
                                write.addresses = addresses;
                                write.rows = rows;
                                Ok(Prepared::Write(write, transaction, following_key))
                            }
                            Err(error) => Err((write.command, error)),
                        }
                    }
                    folded => Ok(folded),
                }
            });
            match prepared {
                Ok(Prepared::Folded(reply, receipt)) => {
                    prep_replies.push(Box::new(move || {
                        let _ = reply.send(Ok(receipt));
                    }));
                }
                Ok(Prepared::Write(write, transaction, following_key)) => {
                    let id = coordinator.submit(Instant::now(), *transaction);
                    pending.insert(id, *write);
                    next_key = following_key;
                }
                Err((command, error)) => {
                    if non_arrival {
                        stop_recording(&shared, error.clone());
                        let queued = drain_queued(&mut receiver, deferred.take()).await;
                        drop(coordinator);
                        drop(shared);
                        for send_reply in prep_replies {
                            send_reply();
                        }
                        reply_failure(command, error.clone());
                        for (_, write) in pending {
                            reply_failure(write.command, error.clone());
                        }
                        for (command, _) in commands {
                            reply_failure(command, error.clone());
                        }
                        reject_drained(queued, &error);
                        return;
                    }
                    prep_replies.push(Box::new(move || reply_failure(command, error)));
                }
            }
        }
        if pending.is_empty() {
            for send_reply in prep_replies {
                send_reply();
            }
            continue;
        }
        let _boundary = shared
            .commit_boundary
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut observation_failed = false;
        let emissions = pending
            .iter()
            .filter_map(|(id, write)| {
                matches!(write.command, Command::EmissionBody { .. }).then_some(*id)
            })
            .collect::<Vec<_>>();
        let mut admission_failure = None;
        let flushed = coordinator.flush_stopping_on_with(
            |id| emissions.contains(&id),
            |store, submissions| {
                let transactions = submissions
                    .iter()
                    .map(|(_, transaction)| transaction.clone())
                    .collect();
                store.commit_group_admitting_with_journal(transactions, |journal, _| {
                    let mut addresses = circular_store::PendingAddresses::default();
                    let mut zero_based_ordinal =
                        (rehydrated.origin() + rehydrated.records().len()) as u64;
                    let mut accepted: Vec<(
                        circular_store::SubmissionId,
                        circular_store::PreparedAppend<ProductStore>,
                    )> = Vec::new();
                    let mut batch_reader = circular_store::ProductJournalReader::default();
                    for (transaction, (id, submitted)) in submissions.iter().enumerate() {
                        let write = pending
                            .get_mut(id)
                            .expect("queued submission has its owner");
                        write.admitted = None;
                        if write.rows.is_empty() {
                            continue;
                        }
                        let preceding = accepted
                            .iter()
                            .flat_map(|(_, batch)| batch.rows())
                            .collect::<Vec<_>>();
                        let batch = AppendBatch::try_new_rows(write.rows.to_vec())
                            .expect("nonempty records");
                        let admitted =
                            match rehydrated.prepare_append_with_prior(batch, &preceding, |key| {
                                journal
                                    .surface_record_for_key(&mut batch_reader, key)
                                    .map_err(|e| format!("{e}").into_boxed_str())
                            }) {
                                Ok(admitted) => admitted,
                                Err(failure) => {
                                    let circular_store::AppendFailure::Rejected { index, .. } =
                                        &failure
                                    else {
                                        let detail = format!("{failure:?}");
                                        admission_failure =
                                            Some(ArrivalCommitError::RecordRejected(failure));
                                        return Err(circular_store::GroupCommitFailure::Backend(
                                            circular_store::SqliteJournalError::Integrity {
                                                detail,
                                            },
                                        ));
                                    };
                                    let (operation, key) = submitted
                                        .operations()
                                        .iter()
                                        .enumerate()
                                        .filter_map(|(operation, op)| match op {
                                            StoreTransactionOp::Append(append) => {
                                                Some((operation, *append.key()))
                                            }
                                            _ => None,
                                        })
                                        .nth(*index)
                                        .expect("rejection names an append");
                                    write.rejection =
                                        Some(ArrivalCommitError::RecordRejected(failure));
                                    return Err(circular_store::GroupCommitFailure::Rejected {
                                        transaction,
                                        operation,
                                        reason:
                                            circular_store::StoreTransactionReject::RecordRejected {
                                                key,
                                            },
                                    });
                                }
                            };
                        let appends = submitted
                            .operations()
                            .iter()
                            .enumerate()
                            .filter_map(|(operation, op)| {
                                matches!(op, StoreTransactionOp::Append(_)).then_some(operation)
                            })
                            .collect::<Vec<_>>();
                        for &row in admitted.additions() {
                            let row_position = zero_based_ordinal;
                            zero_based_ordinal += 1;
                            let operation =
                                u32::try_from(appends[row]).expect("encoded operation position");
                            let record = write.rows[row].record();
                            let address = &write.addresses[row];
                            addresses
                                .index_published_record(
                                    transaction,
                                    operation,
                                    row_position,
                                    record,
                                    address.port.clone(),
                                    address.selection.clone(),
                                )
                                .map_err(|error| {
                                    circular_store::GroupCommitFailure::Backend(
                                        circular_store::SqliteJournalError::Integrity {
                                            detail: error.to_string(),
                                        },
                                    )
                                })?;
                        }
                        for (row, address) in write.addresses.iter().enumerate() {
                            if let Some(effect) = &address.outcome {
                                addresses.approvals.push(
                                    circular_store::PendingApproval::Outcome {
                                        transaction,
                                        operation: u32::try_from(appends[row])
                                            .expect("encoded operation position"),
                                        effect: effect.clone(),
                                    },
                                );
                            }
                        }
                        accepted.push((*id, admitted));
                    }
                    for (id, admitted) in accepted {
                        pending.get_mut(&id).expect("accepted submission").admitted =
                            Some(admitted);
                    }
                    Ok(addresses)
                })
            },
        );
        let settled = match flushed {
            Ok(settled) => settled,
            Err(failure) => {
                let (settled, unsettled, source) = failure.into_parts();
                let reason = admission_failure.unwrap_or_else(|| match source {
                    circular_store::SqliteCommitError::Journal(error) => {
                        ArrivalCommitError::BackendAmbiguous(error.kind())
                    }
                    circular_store::SqliteCommitError::Codec(error) => {
                        ArrivalCommitError::Codec(error)
                    }
                });
                stop_recording(&shared, reason.clone());
                let mut deferred_replies = Vec::with_capacity(settled.len());
                for item in settled {
                    let (_, reply) =
                        settle_one(item, &mut pending, &mut rehydrated, &shared, &mut tracker);
                    deferred_replies.push(reply);
                }
                drop(_boundary);
                let queued = drain_queued(&mut receiver, deferred.take()).await;
                drop(coordinator);
                drop(shared);
                for send_reply in prep_replies {
                    send_reply();
                }
                for reply in deferred_replies {
                    reply();
                }
                for (id, _) in unsettled {
                    if let Some(write) = pending.remove(&id) {
                        reply_failure(write.command, reason.clone());
                    }
                }
                for (_, write) in pending {
                    reply_failure(write.command, reason.clone());
                }
                reject_drained(queued, &reason);
                return;
            }
        };
        if settled
            .iter()
            .any(|item| matches!(item.outcome(), SubmissionOutcome::Committed { .. }))
            && let Err(source) = publish_namespace_bytes(&coordinator, &shared)
        {
            let reason = ArrivalCommitError::CommittedMetadataReadFailed(source.kind());
            stop_recording(&shared, reason.clone());
            let mut deferred_replies = Vec::with_capacity(settled.len());
            for item in settled {
                let (_, reply) =
                    settle_one(item, &mut pending, &mut rehydrated, &shared, &mut tracker);
                deferred_replies.push(reply);
            }
            drop(_boundary);
            let queued = drain_queued(&mut receiver, deferred.take()).await;
            drop(coordinator);
            drop(shared);
            for send_reply in prep_replies {
                send_reply();
            }
            for reply in deferred_replies {
                reply();
            }
            for (_, write) in pending {
                reply_failure(write.command, reason.clone());
            }
            reject_drained(queued, &reason);
            return;
        }
        let emission_failure = settled.iter().find_map(|item| {
            if !pending
                .get(&item.id())
                .is_some_and(|write| matches!(write.command, Command::EmissionBody { .. }))
            {
                return None;
            }
            match item.outcome() {
                SubmissionOutcome::Rejected { operation, reason } => Some(
                    pending
                        .get(&item.id())
                        .and_then(|write| write.rejection.clone())
                        .unwrap_or(ArrivalCommitError::Rejected {
                            operation: *operation,
                            reason: reason.clone(),
                        }),
                ),
                SubmissionOutcome::Codec(error) => Some(ArrivalCommitError::Codec(*error)),
                _ => None,
            }
        });
        if let Some(reason) = emission_failure {
            stop_recording(&shared, reason.clone());
            let mut deferred_replies = Vec::with_capacity(settled.len());
            for item in settled {
                let (_, reply) =
                    settle_one(item, &mut pending, &mut rehydrated, &shared, &mut tracker);
                deferred_replies.push(reply);
            }
            drop(_boundary);
            let queued = drain_queued(&mut receiver, deferred.take()).await;
            drop(coordinator);
            drop(shared);
            for send_reply in prep_replies {
                send_reply();
            }
            for reply in deferred_replies {
                reply();
            }
            for (_, write) in pending {
                reply_failure(write.command, reason.clone());
            }
            reject_drained(queued, &reason);
            return;
        }
        let mut deferred_replies = Vec::with_capacity(settled.len());
        for item in settled {
            if let Some(ceiling) = &mut ceiling
                && matches!(item.outcome(), SubmissionOutcome::Committed { .. })
                && let Some(admitted) = pending
                    .get(&item.id())
                    .and_then(|write| write.admitted.as_ref())
            {
                for row in admitted.rows() {
                    if ceiling.retain(row.record()).is_err() {
                        stop_recording(&shared, ArrivalCommitError::RecordDecoding);
                        observation_failed = true;
                        break;
                    }
                }
            }
            let (failed, reply) =
                settle_one(item, &mut pending, &mut rehydrated, &shared, &mut tracker);
            observation_failed |= failed;
            deferred_replies.push(reply);
        }
        if observation_failed {
            let reason = shared
                .recorder_stop
                .get()
                .expect("fatal settlement published its cause")
                .reason()
                .clone();
            drop(_boundary);
            let queued = drain_queued(&mut receiver, deferred.take()).await;
            drop(coordinator);
            drop(shared);
            for send_reply in prep_replies {
                send_reply();
            }
            for reply in deferred_replies {
                reply();
            }
            for (_, write) in pending {
                reply_failure(write.command, reason.clone());
            }
            reject_drained(queued, &reason);
            return;
        }
        if let Some(ceiling) = &mut ceiling {
            ceiling.measure(writer_usage(&shared), coordinator.store().path());
        }
        if !closing
            && ceiling.is_some()
            && rehydrated.records().len() >= LIVE_TAIL_COMPACT_THRESHOLD
        {
            let ceiling_snap = ceiling.as_ref().map(JournalCeiling::snapshot);
            tracker.write_checkpoint(
                coordinator.store().path(),
                coordinator.store().journal(),
                rehydrated
                    .column_heads()
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
                ceiling_snap,
                shared.diagnostics.as_ref(),
            );
            let target_origin =
                rehydrated.origin() + rehydrated.records().len() - LIVE_TAIL_RETAIN_ROWS;
            rehydrated.roll_origin_to(target_origin);
            let cutoff = next_key.saturating_sub(LIVE_TAIL_RETAIN_ROWS as u64);
            let cutoff_id = OpaqueId::new(cutoff);
            coordinator
                .store_mut()
                .prune_model_keys_below(&cutoff_id, &cutoff_id, cutoff);
            publish_prefix(&shared, &rehydrated);
        }
        drop(_boundary);
        if closing {
            if ceiling.is_some() {
                let ceiling_snap = ceiling.as_ref().map(JournalCeiling::snapshot);
                tracker.write_checkpoint(
                    coordinator.store().path(),
                    coordinator.store().journal(),
                    rehydrated
                        .column_heads()
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                    ceiling_snap,
                    shared.diagnostics.as_ref(),
                );
            }
            let queued = drain_queued(&mut receiver, deferred.take()).await;
            drop(coordinator);
            drop(shared);
            reject_drained(queued, &ArrivalCommitError::CoordinatorGone);
            for send_reply in prep_replies {
                send_reply();
            }
            for reply in deferred_replies {
                reply();
            }
            return;
        }
        for send_reply in prep_replies {
            send_reply();
        }
        for reply in deferred_replies {
            reply();
        }
    }
}

fn writer_usage(shared: &SharedWriterState) -> ProductArrivalJournalUsage {
    ProductArrivalJournalUsage {
        bytes: shared.namespace_bytes.load(Ordering::Acquire),
        records: shared.record_count.load(Ordering::Acquire),
    }
}

/// Republish the namespace size maintained by the committing transaction.
///
/// Reading its metadata after a group commit obtains the retained size. Publishing it
/// beside the prefix is what lets `usage` answer without reading the file.
fn publish_namespace_bytes<
    C: circular_store::SqliteTransactionCodec<
            ProductTransaction,
            Error = circular_store::TransactionCodecError,
        >,
>(
    coordinator: &GroupCommitCoordinator<
        ProductTransaction,
        circular_store::RecoveredSqliteTransactionStore<ProductTransaction, C>,
    >,
    shared: &SharedWriterState,
) -> Result<(), circular_store::SqliteJournalError> {
    if let Some(bytes) = coordinator.store().retained_namespace_bytes()? {
        shared.namespace_bytes.store(bytes, Ordering::Release);
    }
    Ok(())
}

enum Prepared {
    Folded(ArrivalReply, ArrivalCommitReceipt),
    Write(
        Box<PendingWrite>,
        Box<StoreTransaction<ProductTransaction>>,
        u64,
    ),
}

fn prepare_command(
    committed: &MemoryStore<ProductStore>,
    journal: &circular_store::SqliteJournal,
    prior_reader: &mut circular_store::ProductJournalReader,
    run: StreamId,
    command: Command,
    record_key: u64,
) -> Result<Prepared, (Command, ArrivalCommitError)> {
    let command = match command {
        Command::Approval(mutation, reply) => {
            let (operation, following) = match &mutation {
                ApprovalMutation::Open(key, payload) => (
                    StoreTransactionOp::OpenApproval {
                        key: key.clone(),
                        approval: payload.clone(),
                    },
                    record_key,
                ),
                ApprovalMutation::Approve(key) => (
                    StoreTransactionOp::ApproveApproval {
                        key: key.clone(),
                        ticket: key.clone(),
                    },
                    record_key,
                ),
                ApprovalMutation::Settle(key, terminal) => {
                    let payload =
                        match crate::restart_custody_codec::encode_approval_terminal(*terminal) {
                            Ok(payload) => payload,
                            Err(_) => {
                                return Err((
                                    Command::Approval(mutation, reply),
                                    ArrivalCommitError::RecordEncoding,
                                ));
                            }
                        };
                    let Some(following) = record_key.checked_add(1) else {
                        return Err((
                            Command::Approval(mutation, reply),
                            ArrivalCommitError::RecordEncoding,
                        ));
                    };
                    (
                        StoreTransactionOp::SettleApproval {
                            key: key.clone(),
                            observation: circular_store::TransactionObservation::new(
                                OpaqueId::new(record_key),
                                payload,
                            ),
                        },
                        following,
                    )
                }
            };
            let transaction =
                StoreTransaction::try_new(vec![operation.clone()]).expect("one approval operation");
            return Ok(Prepared::Write(
                Box::new(PendingWrite {
                    record_keys: if matches!(&mutation, ApprovalMutation::Settle(_, _)) {
                        vec![OpaqueId::new(record_key)].into_boxed_slice()
                    } else {
                        Box::new([])
                    },
                    command: Command::Approval(mutation, reply),
                    rows: Box::new([]),
                    addresses: Box::new([]),
                    approval: Some(operation),
                    admitted: None,
                    rejection: None,
                    arrival: None,
                    restored: Vec::new(),
                }),
                Box::new(transaction),
                following,
            ));
        }
        Command::EmissionBody { at, body } => {
            let record = Record::Boundary(BoundaryRecord::emission_body(
                at.clone(),
                RecordOrigin::Stream,
                body.clone(),
            ));
            let command = Command::EmissionBody { at, body };
            let Some(following) = record_key.checked_add(1) else {
                return Err((command, ArrivalCommitError::RecordKeyExhausted));
            };
            let transaction = match record_transaction(record_key, &record) {
                Ok(transaction) => transaction,
                Err(error) => return Err((command, error)),
            };
            return Ok(Prepared::Write(
                Box::new(PendingWrite {
                    command,
                    rows: Box::new([]),
                    addresses: Box::new([]),
                    approval: None,
                    admitted: None,
                    rejection: None,
                    record_keys: vec![OpaqueId::new(record_key)].into_boxed_slice(),
                    arrival: None,
                    restored: Vec::new(),
                }),
                Box::new(transaction),
                following,
            ));
        }
        Command::Records(records, live_bodies, reply) => {
            return prepare_records_command(records, live_bodies, reply, record_key);
        }
        command => command,
    };
    let (actor, expected) = match &command {
        Command::Capability(record, _) => (
            record.header().at().producer().clone(),
            capability_arrival(record).0,
        ),
        Command::Event(candidate, _) => (
            candidate.actor().as_actor_id(),
            candidate.expected_horizon(),
        ),
        Command::Effect(candidate, _) => (
            candidate.actor().as_actor_id(),
            candidate.expected_horizon(),
        ),
        Command::Records(_, _, _) | Command::Approval(_, _) | Command::EmissionBody { .. } => {
            unreachable!("non-arrival records return above")
        }
    };
    let identity = match arrival_identity(&command) {
        Ok(identity) => identity,
        Err(error) => return Err((command, error)),
    };
    let prior_recorded = match committed.record_for_key(&identity) {
        Some(recorded) => Some(recorded),
        None if committed.origin() > 0 => {
            match journal.surface_record_for_key(prior_reader, &identity) {
                Ok(Some(record)) => Some(std::borrow::Cow::Owned(record)),
                Ok(None) => None,
                Err(error) => {
                    return Err((command, ArrivalCommitError::BackendAmbiguous(error.kind())));
                }
            }
        }
        None => None,
    };
    if let Some(recorded) = prior_recorded {
        let matches = match same_facts(run, &recorded, &command) {
            Ok(matches) => matches,
            Err(error) => return Err((command, error)),
        };
        if !matches {
            return Err((
                command,
                ArrivalCommitError::IdentityCarriedDifferentFacts {
                    actor: actor.clone(),
                },
            ));
        }
        let receipt = match folded_receipt(&recorded, &actor, expected) {
            Ok(receipt) => receipt,
            Err(error) => return Err((command, error)),
        };
        let reply = match command {
            Command::Event(_, reply)
            | Command::Effect(_, reply)
            | Command::Capability(_, reply) => reply,
            Command::Records(..) | Command::Approval(..) | Command::EmissionBody { .. } => {
                unreachable!("non-arrival commands returned before identity lookup")
            }
        };
        return Ok(Prepared::Folded(reply, receipt));
    }
    let index = expected;
    let record_result = match &command {
        Command::Capability(record, _) => Ok((**record).clone()),
        Command::Event(candidate, _) => event_record(run, candidate, index),
        Command::Effect(candidate, _) => effect_record(run, candidate, index),
        Command::Records(_, _, _) | Command::Approval(_, _) | Command::EmissionBody { .. } => {
            unreachable!("non-arrival records return above")
        }
    };
    let record = match record_result {
        Ok(record) => record,
        Err(error) => return Err((command, error)),
    };
    let Some(following_key) = record_key.checked_add(1) else {
        return Err((command, ArrivalCommitError::RecordKeyExhausted));
    };
    let key = OpaqueId::new(record_key);
    let restored = match &command {
        Command::Event(candidate, _)
            if matches!(
                candidate.body().expect("event_record checked the body"),
                circular_store::ArrivalBody::Emitted { .. }
            ) =>
        {
            match candidate.encoded() {
                Ok(payload) => vec![(0, payload.clone())],
                Err(error) => return Err((command, error)),
            }
        }
        _ => Vec::new(),
    };
    let transaction = match record_transaction(record_key, &record) {
        Ok(transaction) => transaction,
        Err(error) => return Err((command, error)),
    };
    Ok(Prepared::Write(
        Box::new(PendingWrite {
            command,
            rows: Box::new([]),
            addresses: Box::new([]),
            approval: None,
            admitted: None,
            rejection: None,
            record_keys: vec![key].into_boxed_slice(),
            arrival: Some(PendingArrival { index }),
            restored,
        }),
        Box::new(transaction),
        following_key,
    ))
}

fn prepare_records_command(
    records: Box<[Record<ProductStore>]>,
    live_bodies: Vec<(usize, EncodedPayload)>,
    reply: RecordsReply,
    record_key: u64,
) -> Result<Prepared, (Command, ArrivalCommitError)> {
    let count = match u64::try_from(records.len()) {
        Ok(count) => count,
        Err(_) => {
            return Err((
                Command::Records(records, live_bodies, reply),
                ArrivalCommitError::RecordKeyExhausted,
            ));
        }
    };
    let following_key = match record_key.checked_add(count) {
        Some(following_key) => following_key,
        None => {
            return Err((
                Command::Records(records, live_bodies, reply),
                ArrivalCommitError::RecordKeyExhausted,
            ));
        }
    };
    let transaction = match records_transaction(record_key, &records) {
        Ok(transaction) => transaction,
        Err(error) => return Err((Command::Records(records, live_bodies, reply), error)),
    };
    let record_keys = (record_key..following_key)
        .map(OpaqueId::new)
        .collect::<Vec<_>>()
        .into_boxed_slice();
    Ok(Prepared::Write(
        Box::new(PendingWrite {
            command: Command::Records(records, Vec::new(), reply),
            rows: Box::new([]),
            addresses: Box::new([]),
            approval: None,
            admitted: None,
            rejection: None,
            record_keys,
            arrival: None,
            restored: live_bodies,
        }),
        Box::new(transaction),
        following_key,
    ))
}

fn settle_one(
    item: circular_store::SettledSubmission<
        ProductTransaction,
        circular_store::TransactionCodecError,
    >,
    pending: &mut BTreeMap<circular_store::SubmissionId, PendingWrite>,
    rehydrated: &mut MemoryStore<ProductStore>,
    shared: &SharedWriterState,
    tracker: &mut crate::recovery_checkpoint::RecoveryTracker,
) -> (bool, Box<dyn FnOnce()>) {
    let (id, outcome) = item.into_parts();
    let Some(mut write) = pending.remove(&id) else {
        return (false, Box::new(|| {}));
    };
    let next_after = write
        .record_keys
        .last()
        .and_then(|key| key.get().checked_add(1))
        .unwrap_or_else(|| shared.record_count.load(Ordering::Acquire));
    if let SubmissionOutcome::Committed {
        commit,
        approval_outcomes,
        ..
    } = &outcome
    {
        if let Some(op) = &write.approval {
            tracker.on_committed_approval(*commit, op, next_after);
        }
        write.notify_approvals(*commit, approval_outcomes, shared);
        rehydrated.note_commit(*commit);
        if matches!(write.command, Command::Approval(..)) {
            publish_prefix(shared, rehydrated);
        }
    }
    let approval = matches!(write.command, Command::Approval(..));
    let observation = write.arrival.is_none();
    let expected_refs = match &write.command {
        Command::Approval(ApprovalMutation::Open(key, _), _) => {
            vec![StoreTransactionRef::ApprovalOpened(key.clone())]
        }
        Command::Approval(ApprovalMutation::Approve(key), _) => {
            vec![StoreTransactionRef::ApprovalApproved(key.clone())]
        }
        Command::Approval(ApprovalMutation::Settle(key, _), _) => vec![
            StoreTransactionRef::ApprovalSettled(key.clone()),
            StoreTransactionRef::Observation(write.record_keys[0]),
        ],
        _ => write
            .record_keys
            .iter()
            .cloned()
            .map(StoreTransactionRef::Appended)
            .collect(),
    };
    if let SubmissionOutcome::Committed { commit, .. } = &outcome
        && !approval
    {
        let admitted = write
            .admitted
            .take()
            .expect("durable records were admitted before commit");
        tracker.on_committed_records(
            *commit,
            write.rows.len(),
            write.rows.last().map(circular_store::EncodedRow::record),
            admitted
                .additions()
                .iter()
                .map(|&idx| write.rows[idx].record()),
            next_after,
        );
        rehydrated.append_prepared(admitted.at_commit(*commit));
        rehydrated.seal_all();
        publish_prefix(shared, rehydrated);
        if let Some(following) = write
            .record_keys
            .last()
            .and_then(|key| key.get().checked_add(1))
        {
            shared.record_count.fetch_max(following, Ordering::Release);
        }
    }
    match outcome {
        SubmissionOutcome::Committed {
            receipt, commit, ..
        } if receipt.refs() == expected_refs.as_slice() => {
            if approval {
                let cmd = write.command;
                return (false, Box::new(move || reply_success(cmd, None, commit)));
            }
            let receipt_val = if let Some(arrival) = write.arrival {
                let (at, observed_at) = match &write.command {
                    Command::Capability(record, _) => {
                        (record.header().at().clone(), capability_arrival(record).1)
                    }
                    Command::Event(candidate, _) => {
                        (candidate.at().clone(), candidate.observed_at())
                    }
                    Command::Effect(candidate, _) => {
                        (candidate.at().clone(), candidate.observed_at())
                    }
                    Command::Records(_, _, _)
                    | Command::Approval(_, _)
                    | Command::EmissionBody { .. } => {
                        unreachable!("arrival metadata has an arrival command")
                    }
                };
                Some(ArrivalCommitReceipt::recorded_event(
                    arrival.index,
                    at,
                    observed_at,
                ))
            } else {
                None
            };
            let cmd = write.command;
            (
                false,
                Box::new(move || reply_success(cmd, receipt_val, commit)),
            )
        }
        SubmissionOutcome::Committed { .. } => {
            if observation {
                stop_recording(shared, ArrivalCommitError::UnexpectedReceipt);
            }
            let cmd = write.command;
            (
                observation,
                Box::new(move || reply_failure(cmd, ArrivalCommitError::UnexpectedReceipt)),
            )
        }
        SubmissionOutcome::Rejected { operation, reason } => {
            let emission = matches!(write.command, Command::EmissionBody { .. });
            let err = write
                .rejection
                .unwrap_or(ArrivalCommitError::Rejected { operation, reason });
            let cmd = write.command;
            (emission, Box::new(move || reply_failure(cmd, err)))
        }
        SubmissionOutcome::Codec(error) => {
            let emission = matches!(write.command, Command::EmissionBody { .. });
            let cmd = write.command;
            (
                emission,
                Box::new(move || reply_failure(cmd, ArrivalCommitError::Codec(error))),
            )
        }
    }
}

fn reply_success(command: Command, receipt: Option<ArrivalCommitReceipt>, commit: u64) {
    match command {
        Command::EmissionBody { .. } => {}
        Command::Event(_, sender) | Command::Effect(_, sender) | Command::Capability(_, sender) => {
            let _ = sender.send(Ok(receipt.expect("arrival success carries a receipt")));
        }
        Command::Records(_, _, reply) | Command::Approval(_, reply) => {
            debug_assert!(receipt.is_none());
            reply.send(Ok(commit));
        }
    }
}

fn reply_failure(command: Command, error: ArrivalCommitError) {
    match command {
        Command::EmissionBody { .. } => {}
        Command::Event(_, sender) | Command::Effect(_, sender) | Command::Capability(_, sender) => {
            let _ = sender.send(Err(error));
        }
        Command::Records(_, _, reply) | Command::Approval(_, reply) => {
            reply.send(Err(error));
        }
    }
}

fn prepare_live_rows(
    transaction: &StoreTransaction<ProductTransaction>,
    live_bodies: &[(usize, EncodedPayload)],
) -> Result<Box<[circular_store::EncodedRow<ProductStore>]>, ArrivalCommitError> {
    let mut rows = transaction
        .operations()
        .iter()
        .filter_map(|operation| match operation {
            StoreTransactionOp::Append(append) => Some(append.record().clone()),
            _ => None,
        })
        .map(|bytes| circular_store::EncodedRow::decoded(&circular_store::ProductRowCodec, bytes))
        .collect::<Option<Vec<_>>>()
        .ok_or(ArrivalCommitError::RecordDecoding)?;
    if !publish_live_bodies(&mut rows, live_bodies) {
        return Err(ArrivalCommitError::RecordDecoding);
    }
    Ok(rows.into_boxed_slice())
}

async fn drain_queued(
    receiver: &mut tokio::sync::mpsc::UnboundedReceiver<WriterCommand>,
    deferred: Option<WriterCommand>,
) -> Vec<WriterCommand> {
    receiver.close();
    let mut queued = Vec::new();
    if let Some(first) = deferred {
        queued.push(first);
    }
    while let Some(command) = receiver.recv().await {
        queued.push(command);
    }
    queued
}

fn reject_drained(queued: Vec<WriterCommand>, reason: &ArrivalCommitError) {
    for queued in queued {
        match queued {
            WriterCommand::Append(command, _) | WriterCommand::Shutdown(command, _) => {
                reply_failure(command, reason.clone())
            }
            WriterCommand::Close { reply, .. } => {
                let _ = reply.send(Err(reason.to_string()));
            }
        }
    }
}

fn publish_live_bodies(
    rows: &mut [circular_store::EncodedRow<ProductStore>],
    restored: &[(usize, EncodedPayload)],
) -> bool {
    for (index, payload) in restored {
        match rows
            .get_mut(*index)
            .map(circular_store::EncodedRow::record_mut)
        {
            Some(Record::Boundary(boundary)) => {
                if !boundary.resolve_arrival_body(payload.clone()) {
                    return false;
                }
            }
            _ => return false,
        }
    }
    rows.iter().all(|row| {
        !matches!(row.record(), Record::Boundary(boundary)
        if matches!(boundary.arrival_body(), Some(circular_store::ArrivalBody::Emitted { .. })))
    })
}

pub(crate) fn record_transaction(
    key: u64,
    record: &Record<ProductStore>,
) -> Result<StoreTransaction<ProductTransaction>, ArrivalCommitError> {
    let bytes =
        encode_record(record, &ProductRecordCodec).map_err(ArrivalCommitError::RecordCodec)?;
    Ok(
        StoreTransaction::try_new(vec![StoreTransactionOp::Append(TransactionAppend::new(
            OpaqueId::new(key),
            EncodedPayload::new(PayloadVersionTag::FIRST, &bytes),
        ))])
        .expect("one append operation"),
    )
}

fn records_transaction(
    first_key: u64,
    records: &[Record<ProductStore>],
) -> Result<StoreTransaction<ProductTransaction>, ArrivalCommitError> {
    let batch = AppendBatch::try_new(records.to_vec()).map_err(ArrivalCommitError::RecordBatch)?;
    let encoded = arrival_transaction(&batch).map_err(ArrivalCommitError::RecordCodec)?;
    let operations = encoded
        .operations()
        .iter()
        .enumerate()
        .map(|(offset, operation)| {
            let StoreTransactionOp::Append(append) = operation else {
                unreachable!("arrival_transaction emits append operations only")
            };
            let offset =
                u64::try_from(offset).map_err(|_| ArrivalCommitError::RecordKeyExhausted)?;
            let key = first_key
                .checked_add(offset)
                .ok_or(ArrivalCommitError::RecordKeyExhausted)?;
            Ok(StoreTransactionOp::Append(TransactionAppend::new(
                OpaqueId::new(key),
                append.record().clone(),
            )))
        })
        .collect::<Result<Vec<_>, ArrivalCommitError>>()?;
    Ok(StoreTransaction::try_new(operations)
        .expect("a nonempty record batch has append operations"))
}

fn arrival_identity(command: &Command) -> Result<ClassKey<ProductStore>, ArrivalCommitError> {
    let (actor, origin) = match command {
        Command::Capability(record, _) => return Ok(record.header().key().clone()),
        Command::Event(candidate, _) => {
            let origin = event_arrival_origin(candidate)?;
            let mut key = origin.key();
            if let circular_store::ArrivalKey::ExternalInject { route_edge, .. } = &mut key {
                *route_edge = candidate.route_edge().cloned();
            }
            (candidate.actor().as_actor_id(), key)
        }
        Command::Effect(candidate, _) => (
            candidate.actor().as_actor_id(),
            circular_store::ArrivalKey::EffectOutcome {
                effect: candidate.effect(),
            },
        ),
        Command::Records(_, _, _) | Command::Approval(_, _) | Command::EmissionBody { .. } => {
            unreachable!("non-arrival records return before identity")
        }
    };
    Ok(ClassKey::Boundary(BoundaryKey::Arrival {
        actor,
        origin: Box::new(origin),
    }))
}

fn same_facts(
    run: StreamId,
    record: &Record<ProductStore>,
    command: &Command,
) -> Result<bool, ArrivalCommitError> {
    let Record::Boundary(boundary) = record else {
        return Ok(false);
    };
    let BoundaryFact::Arrival {
        result,
        origin,
        inlet,
        route_edge,
        body,
        causal_parents,
        ..
    } = boundary.fact()
    else {
        return Ok(false);
    };
    Ok(match command {
        Command::Capability(candidate, _) => match candidate.as_ref() {
            Record::Boundary(candidate) => match candidate.fact() {
                BoundaryFact::Arrival {
                    origin: other_origin,
                    body: other_body,
                    inlet: other_inlet,
                    route_edge: other_route,
                    causal_parents: other_parents,
                    result: other_result,
                    ..
                } => {
                    origin == other_origin
                        && body == other_body
                        && inlet == other_inlet
                        && route_edge == other_route
                        && causal_parents == other_parents
                        && result == other_result
                }
                _ => false,
            },
            _ => false,
        },
        Command::Event(candidate, _) => {
            let Some(payload) = body.payload() else {
                return Ok(false);
            };
            let encoded = candidate.encoded()?;
            let parents = candidate
                .causal_parents()
                .iter()
                .cloned()
                .map(|stamp| EventId::derive(run, stamp))
                .collect::<Vec<_>>();
            result == candidate.result()
                && route_edge.as_ref() == candidate.route_edge()
                && inlet.as_ref() == Some(candidate.inlet())
                && payload == encoded
                && causal_parents.as_ref() == parents.as_slice()
                && runtime_origin_matches(origin, candidate.origin())
        }
        Command::Effect(candidate, _) => match origin.as_ref() {
            ArrivalOrigin::EffectOutcome {
                effect,
                term,
                outcome,
            } => {
                let encoded = crate::effect_outcome_record::EncodedOutcome::new(
                    candidate.term(),
                    candidate.result(),
                    candidate.failure_progress(),
                )
                .map_err(|_| ArrivalCommitError::RecordEncoding)?;
                *effect == candidate.effect()
                    && term.version_tag() == PayloadVersionTag::FIRST
                    && outcome.version_tag() == PayloadVersionTag::FIRST
                    && term.body() == encoded.term
                    && outcome.body() == encoded.body
                    && causal_parents.as_ref() == [EventId::derive(run, candidate.cause().clone())]
            }
            _ => false,
        },
        Command::Records(_, _, _) | Command::Approval(_, _) | Command::EmissionBody { .. } => false,
    })
}

fn runtime_origin_matches(
    stored: &ArrivalOrigin<ProductStore>,
    runtime: &RuntimeArrivalOrigin<ActorId, circular_runtime::EffectId, circular_runtime::EffectId>,
) -> bool {
    match (stored, runtime) {
        (
            ArrivalOrigin::EdgeDelivery { edge, sender },
            RuntimeArrivalOrigin::EdgeDelivery {
                edge: candidate_edge,
                stamp,
            },
        ) => edge == candidate_edge && sender == stamp,
        (
            ArrivalOrigin::TimerFire { timer },
            RuntimeArrivalOrigin::TimerFire {
                timer: candidate_timer,
            },
        ) => timer == candidate_timer,
        (
            ArrivalOrigin::ExternalInject { origin },
            RuntimeArrivalOrigin::ExternalInject {
                origin: candidate_origin,
            },
        ) => origin.body() == candidate_origin.as_bytes(),
        (
            ArrivalOrigin::Capability {
                sender,
                life,
                question,
                right,
                correlation,
            },
            RuntimeArrivalOrigin::Capability {
                sender: candidate_sender,
                life: candidate_life,
                question: candidate_question,
                right: candidate_right,
                correlation: candidate_correlation,
            },
        ) => {
            sender == candidate_sender
                && life == candidate_life
                && question == candidate_question
                && right == candidate_right
                && correlation == candidate_correlation
        }
        _ => false,
    }
}

fn capability_arrival(
    record: &Record<ProductStore>,
) -> (circular_core::ArrivalIndex, circular_core::RecordedInstant) {
    match record {
        Record::Boundary(row) => match row.fact() {
            BoundaryFact::Arrival {
                arrival_index,
                observed_at,
                ..
            } => (*arrival_index, *observed_at),
            _ => unreachable!("submit_capability constructs an arrival"),
        },
        _ => unreachable!("submit_capability constructs a boundary record"),
    }
}

fn folded_receipt(
    recorded: &Record<ProductStore>,
    actor: &ActorId,
    mailbox_horizon: ArrivalIndex,
) -> Result<ArrivalCommitReceipt, ArrivalCommitError> {
    let Record::Boundary(boundary) = recorded else {
        return Err(ArrivalCommitError::MissingBoundaryArrival);
    };
    let BoundaryFact::Arrival {
        arrival_index,
        observed_at,
        ..
    } = boundary.fact()
    else {
        return Err(ArrivalCommitError::MissingBoundaryArrival);
    };
    let recorded_index = *arrival_index;
    if mailbox_horizon < recorded_index {
        return Err(ArrivalCommitError::FoldedHorizonMismatch {
            actor: actor.clone(),
            recorded: recorded_index,
            mailbox: mailbox_horizon,
        });
    }
    Ok(ArrivalCommitReceipt::folded_event(
        recorded_index,
        if mailbox_horizon == recorded_index {
            crate::arrival_commit::ArrivalCommitDisposition::Recovered
        } else {
            crate::arrival_commit::ArrivalCommitDisposition::Folded
        },
        recorded.header().at().clone(),
        *observed_at,
    ))
}

fn event_arrival_origin(
    candidate: &EventArrivalCommit,
) -> Result<ArrivalOrigin<ProductStore>, ArrivalCommitError> {
    Ok(match candidate.origin() {
        RuntimeArrivalOrigin::EdgeDelivery { edge, stamp } => ArrivalOrigin::EdgeDelivery {
            edge: edge.clone(),
            sender: stamp.clone(),
        },
        RuntimeArrivalOrigin::TimerFire { timer } => ArrivalOrigin::TimerFire {
            timer: timer.clone(),
        },
        RuntimeArrivalOrigin::ExternalInject { origin } => ArrivalOrigin::ExternalInject {
            origin: EncodedPayload::new(PayloadVersionTag::FIRST, origin.as_bytes()),
        },
        RuntimeArrivalOrigin::EffectOutcome { .. } => {
            return Err(ArrivalCommitError::WrongRecordConstructor);
        }
        RuntimeArrivalOrigin::Capability { .. } => {
            return Err(ArrivalCommitError::WrongRecordConstructor);
        }
    })
}

pub(crate) fn encode_event_payload(
    payload: &ProductPayload,
) -> Result<EncodedPayload, ArrivalCommitError> {
    crate::recorded::RecordedPayload::encode_journal(payload)
        .map_err(|_| ArrivalCommitError::RecordEncoding)
}

pub(crate) fn event_record(
    run: StreamId,
    candidate: &EventArrivalCommit,
    index: ArrivalIndex,
) -> Result<Record<ProductStore>, ArrivalCommitError> {
    let origin = event_arrival_origin(candidate)?;
    Ok(Record::Boundary(
        BoundaryRecord::arrival(
            candidate.actor().as_actor_id(),
            candidate.at().clone(),
            RecordOrigin::Stream,
            origin,
            candidate.body()?.clone(),
            index,
            candidate
                .causal_parents()
                .iter()
                .cloned()
                .map(|stamp| EventId::derive(run, stamp))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            candidate.observed_at(),
            Some(candidate.inlet().clone()),
        )
        .with_route_edge(candidate.route_edge().cloned())
        .with_result(candidate.result().clone()),
    ))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn admission_record(
    run: StreamId,
    actor: &NamedActorId,
    inlet: &circular_core::PortId,
    edge: &circular_plan::EdgeId,
    sender: &circular_core::Stamp<ActorId>,
    parents: &[circular_core::Stamp<ActorId>],
    body: circular_store::ArrivalBody<ActorId>,
    result: &circular_runtime::EnvelopeResult,
    observed_at: circular_core::RecordedInstant,
) -> Result<Record<ProductStore>, ArrivalCommitError> {
    Ok(Record::Boundary(
        BoundaryRecord::admission(
            actor.as_actor_id(),
            sender.clone(),
            RecordOrigin::Stream,
            ArrivalOrigin::EdgeDelivery {
                edge: edge.clone(),
                sender: sender.clone(),
            },
            body,
            parents
                .iter()
                .cloned()
                .map(|stamp| EventId::derive(run, stamp))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            observed_at,
            Some(inlet.clone()),
        )
        .with_result(result.clone()),
    ))
}

fn effect_record(
    run: StreamId,
    candidate: &EffectArrivalCommit,
    index: ArrivalIndex,
) -> Result<Record<ProductStore>, ArrivalCommitError> {
    crate::effect_outcome_record::effect_outcome_record(
        run,
        candidate.actor(),
        candidate.at().clone(),
        index,
        candidate.effect(),
        candidate.cause(),
        candidate.term(),
        candidate.result(),
        candidate.failure_progress(),
        candidate.observed_at(),
    )
    .map_err(|_| ArrivalCommitError::RecordEncoding)
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_actors::ProductValue;
    use circular_core::{Boundary, Ceilings, Value};
    use circular_core::{
        BuiltinObservationName, GroundShape, NonZeroTicks, Sequence, Shape, Stamp, Tick,
        TicksPerSecond, TimeSourceKind, TimeSourcePlan,
    };
    use circular_plan::{Name, ScopeId};
    use circular_runtime::{
        EffectFailure, EffectTerm, ExternalOrigin, NotificationChannel, NotificationSpec,
        decode_term,
    };
    use circular_store::rehydrate;
    use circular_store::{
        ArrivalProjection, AtomicStoreTransactionPort, FailureParams, JournalProjection,
        ManifestGroups, ObservationBucket, ObservationItemKey, ObservationRecord, PlacementParams,
        RevisionContext, RunInputs, RunManifest, SqliteTransactionCodec, StructureRecord,
        TimeParams,
    };
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(1);

    fn actor() -> NamedActorId {
        NamedActorId::new(ScopeId::root(), Name::from_normalized("sink"))
    }

    fn numbered_actor(ordinal: u64) -> NamedActorId {
        NamedActorId::new(
            ScopeId::root(),
            Name::from_normalized(format!("sink_{ordinal}")),
        )
    }

    fn seed(run: StreamId) -> Record<ProductStore> {
        let payload = || EncodedPayload::new(PayloadVersionTag::FIRST, b"");
        let revision = RevisionContext::try_new(
            circular_store::manifest_test_support::creation(),
            Vec::new(),
        )
        .expect("revision");
        let groups = ManifestGroups::new(
            TimeParams::new(
                TicksPerSecond::new(1_000).expect("resolution"),
                NonZeroTicks::new(1).expect("cadence"),
                payload(),
                TimeSourcePlan::Single(TimeSourceKind::Manual),
                OpaqueId::new(0),
            ),
            PlacementParams::from_validated(payload()),
            FailureParams::from_validated(payload()),
            payload(),
            revision,
            RunInputs::from_primary_data(payload()),
        );
        Record::Structure(StructureRecord::manifest(
            Stamp::from_event_producer(
                Tick::ZERO,
                actor(),
                Sequence::FIRST,
                circular_core::RevisionEpochId::new(1),
            ),
            RunManifest::new(run, groups),
        ))
    }

    fn candidate(expected: ArrivalIndex) -> EventArrivalCommit {
        candidate_for(
            actor(),
            expected,
            ExternalOrigin::try_new(b"durable-request".to_vec()).expect("origin"),
        )
    }

    fn candidate_for(
        actor: NamedActorId,
        expected: ArrivalIndex,
        origin: ExternalOrigin,
    ) -> EventArrivalCommit {
        EventArrivalCommit::new(
            actor.clone(),
            circular_core::PortId::try_new("event").unwrap(),
            expected,
            Stamp::from_event_producer(
                Tick::new(expected.get()),
                actor,
                Sequence::new(expected.get()).expect("arrival index is a sequence"),
                circular_core::RevisionEpochId::new(1),
            ),
            RuntimeArrivalOrigin::ExternalInject { origin },
            Box::new([]),
            ProductPayload::new(
                GroundShape::try_new(Shape::Any).expect("shape"),
                ProductValue::Null,
            ),
            circular_core::RecordedInstant::from_millis(7),
        )
    }

    fn observation_records(run: StreamId) -> Vec<Record<ProductStore>> {
        let producer = numbered_actor(70);
        let at = |ordinal: u64| {
            Stamp::from_event_producer(
                Tick::new(ordinal),
                producer.clone(),
                Sequence::new(ordinal).expect("positive observation sequence"),
                circular_core::RevisionEpochId::new(1),
            )
        };
        let payload = |body: &'static [u8]| EncodedPayload::new(PayloadVersionTag::FIRST, body);
        let by = || RecordOrigin::Stream;
        vec![
            Record::Observation(ObservationRecord::dead_letter(
                at(1),
                ObservationBucket::from_millis(1),
                by(),
                ObservationItemKey::new(BuiltinObservationName::DeadLetterEntry, OpaqueId::new(1)),
                payload(b"dead-letter"),
            )),
            Record::Observation(ObservationRecord::diagnostic(
                at(2),
                ObservationBucket::from_millis(2),
                by(),
                ObservationItemKey::new(
                    BuiltinObservationName::DiagnosticOccurrence,
                    OpaqueId::new(2),
                ),
                EncodedPayload::new(
                    PayloadVersionTag::FIRST,
                    &circular_core::encode(
                        &circular_protocol::actor_events::ActorHealthTransition {
                            actor: circular_protocol::declaration_payload::decode_plan_actor_key(
                                circular_store::named_actor_value(&producer).unwrap(),
                            )
                            .unwrap(),
                            state: circular_protocol::actor_events::ActorHealthState::Running,
                            reason: None,
                            since_ms: 2,
                            mailbox_depths: None,
                        }
                        .to_value()
                        .unwrap(),
                        circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
                    )
                    .unwrap(),
                ),
            )),
        ]
    }

    fn carrier_record(actor: NamedActorId, ordinal: u64) -> Record<ProductStore> {
        crate::display_writer::project_display::<ProductStore, _>(
            circular_core::Stamp::from_event_producer(
                circular_core::Tick::new(ordinal),
                actor.clone(),
                circular_core::Sequence::new(ordinal).unwrap(),
                circular_core::RevisionEpochId::new(1),
            ),
            circular_store::DisplayKey::new(
                circular_core::BuiltinObservationName::Tally,
                actor,
                None,
            ),
            &(),
            |()| vec![0],
        )
    }

    fn records_after_reopen(path: &Path, run: StreamId) -> Vec<Record<ProductStore>> {
        let mut recovering = RecoveringSqliteTransactionStore::from_journal(
            circular_store::SqliteJournal::open_namespace(
                path,
                crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
            )
            .unwrap(),
            ProductJournalCodec,
        )
        .expect("journal reopens for projection");
        let snapshot = recovering.journal_snapshot().expect("journal snapshot");
        let page = std::num::NonZeroUsize::new(64).expect("page size");
        rehydrate::<ProductTransaction, ProductStore, _, _>(
            &snapshot,
            &ProductJournalCodec,
            &ArrivalProjection::new(),
            PagePolicy::new(page, page).expect("page policy"),
        )
        .expect("the committed journal rehydrates")
        .records()
        .to_vec()
    }

    fn quantile(values: &[u128], percentile: usize) -> u128 {
        let mut ordered = values.to_vec();
        ordered.sort_unstable();
        let rank = percentile
            .checked_mul(ordered.len())
            .and_then(|value| value.checked_add(99))
            .expect("small measurement rank")
            / 100;
        ordered[rank.max(1) - 1]
    }

    fn outcome_candidate(
        index: u64,
        effect: circular_runtime::EffectId,
        result: Result<circular_runtime::OutcomePayload, EffectFailure>,
    ) -> EffectArrivalCommit {
        EffectArrivalCommit::new(
            actor(),
            ArrivalIndex::new(index),
            Stamp::from_event_producer(
                Tick::new(index + 10),
                actor(),
                Sequence::new(index).unwrap(),
                circular_core::RevisionEpochId::new(1),
            ),
            effect,
            Stamp::from_event_producer(
                Tick::new(9),
                actor(),
                Sequence::new(0).unwrap(),
                circular_core::RevisionEpochId::new(1),
            ),
            None,
            result,
            circular_core::RecordedInstant::from_millis(29),
        )
    }

    #[test]
    fn delivery_transaction_round_trips_at_and_sender_origin() {
        let run = StreamId::new(23);
        let receiver = actor();
        let upstream = numbered_actor(9);
        let index = ArrivalIndex::new(4);
        let at = Stamp::from_event_producer(
            Tick::new(11),
            receiver.clone(),
            Sequence::new(index.get()).unwrap(),
            circular_core::RevisionEpochId::new(1),
        );
        let sender = Stamp::from_event_producer(
            Tick::new(10),
            upstream,
            Sequence::new(2).unwrap(),
            circular_core::RevisionEpochId::new(1),
        );
        let origin = RuntimeArrivalOrigin::EdgeDelivery {
            edge: circular_plan::EdgeId::outcome(receiver.clone()),
            stamp: sender.clone(),
        };
        let payload = ProductPayload::new(
            GroundShape::try_new(Shape::Any).expect("shape"),
            ProductValue::Null,
        );
        let observed_at = circular_core::RecordedInstant::from_millis(17);
        let candidate = EventArrivalCommit::new(
            receiver.clone(),
            circular_core::PortId::try_new("event").unwrap(),
            index,
            at.clone(),
            origin.clone(),
            Box::new([]),
            payload.clone(),
            observed_at,
        )
        .with_body(circular_store::ArrivalBody::emitted(&sender));
        let durable = event_record(run, &candidate, index).expect("delivery transaction record");

        let transaction = record_transaction(7, &durable).expect("record encodes");
        let reopened = ArrivalProjection::new()
            .project(&transaction)
            .expect("record decodes through the product projection");
        let [Record::Boundary(reopened)] = reopened.as_slice() else {
            panic!("exactly one Boundary arrival round-trips")
        };
        let BoundaryFact::Arrival {
            origin: reopened_origin,
            body,
            ..
        } = reopened.fact()
        else {
            panic!("fixture requires an Arrival record");
        };
        assert!(matches!(
            reopened_origin.as_ref(),
            ArrivalOrigin::EdgeDelivery {
                sender: reopened_sender,
                ..
            } if reopened_sender == &sender
        ));
        assert_eq!(reopened.header().at(), &at);
        assert_eq!(
            body,
            &circular_store::ArrivalBody::Emitted {
                producer: numbered_actor(9).as_actor_id(),
                sequence: Sequence::new(2).unwrap(),
            }
        );
    }
}
