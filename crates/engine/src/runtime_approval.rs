
use crate::restart_custody_codec::{ApprovalTarget, requested_approval};
use circular_plan::ActorId;
use circular_runtime::{
    ApprovalDecision, ApprovalRequestOutcome, EffectOutcome, OpenApprovalState, OutcomePayload,
};
use circular_store::{
    ApprovalLedger, ApprovalLedgerDecision, ApprovalLedgerDiagnostic, ApprovalRequest,
    ApprovalRequestDisposition,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Whether this queue has a durable run-journal owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeApprovalPersistence {
    Durable,
    Unavailable(RuntimeApprovalPersistenceUnavailable),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RuntimeApprovalPersistenceUnavailable {
    PendingOutcomeRouteIsProcessLocal,
}

/// One open row projected from the real store ledger plus producer identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeApprovalRow {
    item: circular_runtime::EffectId,
    emitter: ActorId,
    target_effect: circular_runtime::EffectId,
    state: OpenApprovalState<circular_runtime::EffectId>,
    summary: ApprovalTarget<circular_runtime::EffectTerm>,
    cause: Option<circular_core::ArrivalIndex>,
}

impl RuntimeApprovalRow {
    #[must_use]
    pub fn item(&self) -> circular_runtime::EffectId {
        self.item.clone()
    }

    #[must_use]
    pub const fn emitter(&self) -> &ActorId {
        &self.emitter
    }

    #[must_use]
    pub fn target_effect(&self) -> circular_runtime::EffectId {
        self.target_effect.clone()
    }

    #[must_use]
    pub const fn state(&self) -> &OpenApprovalState<circular_runtime::EffectId> {
        &self.state
    }

    #[must_use]
    pub const fn summary(&self) -> &ApprovalTarget<circular_runtime::EffectTerm> {
        &self.summary
    }

    #[must_use]
    pub const fn cause(&self) -> Option<circular_core::ArrivalIndex> {
        self.cause
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct RuntimeApprovalContext {
    emitter: ActorId,
    cause: Option<circular_core::ArrivalIndex>,
}

/// Queue-local diagnostics not representable by the underlying ledger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeApprovalDiagnostic {
    UnreadableCommit { sequence: u64 },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeApprovalDecision {
    Applied(ApprovalRequestOutcome<circular_runtime::EffectId>),
    Rejected,
    Unknown,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeApprovalDecisionError {
    Durable(String),
    QueuePoisoned,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RuntimeApprovalInvariantError {
    MissingProducerContext { item: circular_runtime::EffectId },
    OrphanedProducerContext { item: circular_runtime::EffectId },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeApprovalQueueSnapshot {
    rows: Vec<RuntimeApprovalRow>,
    diagnostics: Vec<RuntimeApprovalDiagnostic>,
    ledger_diagnostics: Vec<ApprovalLedgerDiagnostic<circular_runtime::EffectId>>,
    persistence: RuntimeApprovalPersistence,
}

impl RuntimeApprovalQueueSnapshot {
    #[must_use]
    pub fn rows(&self) -> &[RuntimeApprovalRow] {
        &self.rows
    }

    #[must_use]
    pub fn diagnostics(&self) -> &[RuntimeApprovalDiagnostic] {
        &self.diagnostics
    }

    #[must_use]
    pub fn ledger_diagnostics(&self) -> &[ApprovalLedgerDiagnostic<circular_runtime::EffectId>] {
        &self.ledger_diagnostics
    }

    #[must_use]
    pub const fn persistence(&self) -> RuntimeApprovalPersistence {
        self.persistence
    }
}

#[derive(Default)]
struct RuntimeApprovalQueueState {
    submitted: BTreeSet<circular_runtime::EffectId>,
    /// Finished targets still standing in the ledger; unrelated results are never retained.
    /// This is a read projection, never an approval-ledger transition.
    completed: BTreeSet<circular_runtime::EffectId>,
    ledger:
        ApprovalLedger<circular_runtime::EffectId, ApprovalTarget<circular_runtime::EffectTerm>>,
    contexts: BTreeMap<circular_runtime::EffectId, RuntimeApprovalContext>,
    outcomes: VecDeque<(EffectOutcome<circular_runtime::EffectId>, bool)>,
    refused: BTreeMap<circular_runtime::EffectId, String>,
    diagnostics: Vec<RuntimeApprovalDiagnostic>,
}

/// The effect whose own outcome arrival this record is. The fold and the recorder's
/// approval index rows use this one predicate.
pub(crate) fn own_effect_outcome(
    record: &circular_store::Record<circular_store::ProductStore>,
) -> Option<&circular_runtime::EffectId> {
    if let circular_store::ClassKey::Boundary(circular_store::BoundaryKey::Arrival {
        actor,
        origin,
    }) = record.header().key()
        && let circular_store::ArrivalKey::EffectOutcome { effect } = origin.as_ref()
        && actor == effect.actor()
        && record.header().at().producer() == actor
    {
        Some(effect)
    } else {
        None
    }
}

type ApprovalOperation = circular_store::StoreTransactionOp<circular_store::ProductTransaction>;
type ProductRecord = circular_store::Record<circular_store::ProductStore>;

/// The approval facts of one recorded row, in its commit's append order.
pub(crate) struct ApprovalRecord {
    outcome: Option<circular_runtime::EffectId>,
    edit_decision: Option<circular_runtime::EffectId>,
    edit_disposition: Option<circular_core::ArrivalIndex>,
}

impl ApprovalRecord {
    pub(crate) fn read(
        record: &ProductRecord,
        outcome: Option<&circular_runtime::EffectId>,
    ) -> Option<Self> {
        let edit_decision = crate::kernel::edit::approval_decision(record)
            .ok()
            .flatten()
            .map(|(_, decision)| decision.correlation().clone());
        let edit_disposition = crate::kernel::edit::disposition(record)
            .ok()
            .flatten()
            .map(|disposition| disposition.request());
        (outcome.is_some() || edit_decision.is_some() || edit_disposition.is_some()).then(|| Self {
            outcome: outcome.cloned(),
            edit_decision,
            edit_disposition,
        })
    }
}

pub(crate) struct ApprovalCommit {
    pub(crate) sequence: u64,
    pub(crate) operation: Option<ApprovalOperation>,
    pub(crate) records: Vec<ApprovalRecord>,
}

impl RuntimeApprovalQueueState {
    fn retain(
        &mut self,
        operations: &[ApprovalOperation],
        records: impl IntoIterator<Item = ApprovalRecord>,
        mut opened: impl FnMut(circular_core::ArrivalIndex, circular_runtime::EffectId),
    ) {
        for op in operations {
            if let Some((index, item)) = self.operation(op) {
                opened(index, item);
            }
        }
        for record in records {
            if let Some(effect) = &record.outcome {
                self.outcome(effect);
            }
            self.edit_record(record);
        }
    }

    fn edit_record(&mut self, record: ApprovalRecord) {
        if let Some(item) = record.edit_decision {
            self.outcomes
                .retain(|(pending, _)| pending.correlation() != &item);
        }
        if let Some(request) = record.edit_disposition {
            for (key, row) in self.ledger.rows() {
                if !self.refused.contains_key(key)
                    && row.request().summary() == &ApprovalTarget::Edit(request)
                {
                    self.completed.insert(row.request().target().clone());
                }
            }
        }
    }

    fn operation(
        &mut self,
        op: &circular_store::StoreTransactionOp<circular_store::ProductTransaction>,
    ) -> Option<(circular_core::ArrivalIndex, circular_runtime::EffectId)> {
        let state = self;
        match op {
            circular_store::StoreTransactionOp::OpenApproval { key, approval } => {
                if !state.refused.contains_key(key) {
                    match state.open(key, approval) {
                        Ok(Some(index)) => return Some((index, key.clone())),
                        Ok(None) => {}
                        Err(reason) => state.refuse(key, reason),
                    }
                }
            }
            circular_store::StoreTransactionOp::ApproveApproval { key, .. } => {
                let edit = state.edit_owned(key);
                if !state.refused.contains_key(key)
                    && let ApprovalLedgerDecision::Applied(outcome) =
                        state.ledger.decide(key, ApprovalDecision::Approve)
                {
                    state.outcomes.push_back((
                        EffectOutcome::new(key.clone(), Ok(OutcomePayload::Approval(outcome))),
                        edit,
                    ));
                }
            }
            circular_store::StoreTransactionOp::SettleApproval { key, observation } => {
                let target = state
                    .ledger
                    .row(key)
                    .map(|row| row.request().target().clone());
                if !state.refused.contains_key(key)
                    && let Err(reason) = state.settle(key, observation.value())
                {
                    state.refuse(key, reason);
                }
                state.contexts.remove(key);
                if let Some(target) = target {
                    state.completed.remove(&target);
                }
            }
            _ => {}
        }
        None
    }

    fn edit_owned(&self, key: &circular_runtime::EffectId) -> bool {
        self.ledger
            .row(key)
            .is_some_and(|row| matches!(row.request().summary(), ApprovalTarget::Edit(_)))
    }

    fn outcome(&mut self, effect: &circular_runtime::EffectId) {
        self.outcomes
            .retain(|(outcome, edit)| *edit || outcome.correlation() != effect);
        if self.ledger.rows().iter().any(|(key, row)| {
            !self.refused.contains_key(key)
                && row.request().target() == effect
                && matches!(row.request().summary(), ApprovalTarget::Effect(_))
        }) {
            self.completed.insert(effect.clone());
        }
    }

    fn refuse_commit(
        &mut self,
        output: &crate::diagnostics::Diagnostics,
        sequence: u64,
        keys: Result<Vec<circular_runtime::EffectId>, circular_store::TransactionCodecError>,
        reason: String,
    ) {
        output.send(format!("circular: approval commit {}: {reason}", sequence));
        match keys {
            Ok(keys) => {
                for key in keys {
                    self.refuse(&key, reason.clone());
                }
            }
            Err(error) => {
                self.diagnostics
                    .push(RuntimeApprovalDiagnostic::UnreadableCommit { sequence });
                output.send(format!(
                    "circular: approval commit {} identity: {error:?}",
                    sequence
                ));
            }
        }
    }

    fn refuse(&mut self, key: &circular_runtime::EffectId, reason: String) {
        if let Some(row) = self.ledger.row(key) {
            self.completed.remove(row.request().target());
        }
        self.refused.insert(key.clone(), reason);
    }

    fn open(
        &mut self,
        key: &circular_runtime::EffectId,
        approval: &circular_core::EncodedPayload,
    ) -> Result<Option<circular_core::ArrivalIndex>, String> {
        let (body, target) = requested_approval(approval)?;
        if !self.submitted.insert(key.clone()) {
            return Ok(None);
        }
        let edit = match &body.target {
            ApprovalTarget::Edit(index) => Some(*index),
            ApprovalTarget::Effect(_) => None,
        };
        if self
            .ledger
            .request(ApprovalRequest::new(key.clone(), body.target, target))
            != ApprovalRequestDisposition::Inserted
        {
            return Err("approval request conflicts in journal".into());
        }
        self.contexts.insert(
            key.clone(),
            RuntimeApprovalContext {
                emitter: body.actor,
                cause: Some(body.cause.0),
            },
        );
        Ok(edit)
    }

    fn settle(
        &mut self,
        key: &circular_runtime::EffectId,
        observation: &circular_core::EncodedPayload,
    ) -> Result<(), String> {
        match crate::restart_custody_codec::decode_approval_terminal(observation)? {
            circular_store::ApprovalTerminal::Denied => {
                let edit = self.edit_owned(key);
                if let ApprovalLedgerDecision::Applied(outcome) =
                    self.ledger.decide(key, ApprovalDecision::Deny)
                {
                    self.outcomes.push_back((
                        EffectOutcome::new(key.clone(), Ok(OutcomePayload::Approval(outcome))),
                        edit,
                    ));
                }
            }
            circular_store::ApprovalTerminal::Consumed => {
                if let Some(OpenApprovalState::Approved(ticket)) =
                    self.ledger.row(key).map(|row| row.state().clone())
                {
                    let _ = self.ledger.authorize(ticket.target_effect(), Some(&ticket));
                }
            }
        }
        if self.ledger.row(key).is_some() {
            return Err("recorded approval settlement does not close the request".into());
        }
        Ok(())
    }
}

/// A recorded approval opening and its position inside the arrival journal commit.
/// This is a read result, never an additional ledger or a live queue snapshot.
#[derive(Debug)]
pub struct RuntimeApprovalOpening {
    pub sequence: u64,
    pub operation: u32,
    pub item: circular_runtime::EffectId,
    pub emitter: ActorId,
    pub target_effect: circular_runtime::EffectId,
    pub cause: circular_core::ArrivalIndex,
}

fn read_opening(
    source: &circular_store::SqliteJournal,
    address: &circular_store::ApprovalOperationAddress,
) -> Result<Option<RuntimeApprovalOpening>, circular_store::SqliteJournalError> {
    let Ok((item, approval)) =
        circular_store::ProductJournalReader::approval_opening(source, address)?
    else {
        return Ok(None);
    };
    let Ok((body, target_effect)) = requested_approval(&approval) else {
        return Ok(None);
    };
    Ok(Some(RuntimeApprovalOpening {
        sequence: address.sequence,
        operation: address.operation,
        item,
        emitter: body.actor,
        target_effect,
        cause: body.cause.0,
    }))
}

type PublishedApprovals = Result<RuntimeApprovalQueueSnapshot, RuntimeApprovalInvariantError>;

#[derive(Clone, Default)]
pub struct RuntimeApprovalQueue {
    source: Option<ApprovalSource>,
    returns: Option<ApprovalReturns>,
    inbox: std::sync::Arc<
        std::sync::Mutex<
            Option<(
                tokio::sync::mpsc::UnboundedReceiver<ApprovalCommand>,
                RuntimeApprovalFold,
            )>,
        >,
    >,
}

#[derive(Clone)]
pub(crate) struct ApprovalReturns(tokio::sync::mpsc::UnboundedSender<ApprovalCommand>);

type DecisionResult = Result<RuntimeApprovalDecision, RuntimeApprovalDecisionError>;

enum ApprovalCommand {
    Register(circular_runtime::EffectId, ApprovalReturn),
    Decide(
        circular_runtime::EffectId,
        ApprovalDecision,
        std::sync::mpsc::SyncSender<DecisionResult>,
    ),
    Snapshot(std::sync::mpsc::SyncSender<Result<RuntimeApprovalQueueSnapshot, String>>),
}

/// A return hand names the owner that records the decision arrival.
#[derive(Clone)]
enum ApprovalReturn {
    Member(crate::kernel::Address),
    Edit(crate::kernel::Address<crate::kernel::edit::EditMessage>),
}
impl ApprovalReturn {
    fn settled(&self, outcome: EffectOutcome<circular_runtime::EffectId>) {
        match self {
            Self::Member(address) => {
                let _ = address.send(crate::kernel::Message::Settled(Box::new(outcome)));
            }
            Self::Edit(address) => {
                let _ = address.send(crate::kernel::edit::EditMessage::Approval(Ok(outcome)));
            }
        }
    }
    fn unavailable(&self, reason: String) {
        match self {
            Self::Member(address) => {
                let _ = address.send(crate::kernel::Message::ApprovalUnavailable(reason));
            }
            Self::Edit(address) => {
                let _ = address.send(crate::kernel::edit::EditMessage::Approval(Err(reason)));
            }
        }
    }
}

impl ApprovalReturns {
    pub(crate) fn register(
        &self,
        item: circular_runtime::EffectId,
        address: crate::kernel::Address,
    ) -> Result<(), String> {
        self.0
            .send(ApprovalCommand::Register(
                item,
                ApprovalReturn::Member(address),
            ))
            .map_err(|_| "the approval ledger stopped receiving return addresses".to_owned())
    }
    pub(crate) fn register_edit(
        &self,
        item: circular_runtime::EffectId,
        address: crate::kernel::Address<crate::kernel::edit::EditMessage>,
    ) -> Result<(), String> {
        self.0
            .send(ApprovalCommand::Register(
                item,
                ApprovalReturn::Edit(address),
            ))
            .map_err(|_| "the approval ledger stopped receiving return addresses".to_owned())
    }
}

#[derive(Clone)]
enum ApprovalSource {
    Live(crate::ProductDurableArrivalJournal),
    Recorded(std::path::PathBuf, crate::diagnostics::Diagnostics),
}

/// Approval's share of the first boot fold. It moves to the ledger actor;
/// no other owner retains or queries this state.
#[derive(Default)]
pub(crate) struct ApprovalBoot {
    state: RuntimeApprovalQueueState,
}

impl ApprovalBoot {
    pub(crate) fn retain(
        &mut self,
        transaction: &circular_store::StoreTransaction<circular_store::ProductTransaction>,
        records: &[circular_store::EncodedRow<circular_store::ProductStore>],
        opened: impl FnMut(circular_core::ArrivalIndex, circular_runtime::EffectId),
    ) {
        self.state.retain(
            transaction.operations(),
            records.iter().filter_map(|row| {
                let record = row.record();
                ApprovalRecord::read(record, own_effect_outcome(record))
            }),
            opened,
        );
    }

    pub(crate) fn retain_records_only(
        &mut self,
        records: &[circular_store::EncodedRow<circular_store::ProductStore>],
        opened: impl FnMut(circular_core::ArrivalIndex, circular_runtime::EffectId),
    ) {
        self.state.retain(
            &[],
            records.iter().filter_map(|row| {
                let record = row.record();
                ApprovalRecord::read(record, own_effect_outcome(record))
            }),
            opened,
        );
    }
}

/// The recorder hands off the final boot fold and the receiver for its subsequent commits together.
pub(crate) struct RuntimeApprovalFold {
    state: RuntimeApprovalQueueState,
    commits: tokio::sync::mpsc::UnboundedReceiver<ApprovalCommit>,
    addresses: BTreeMap<circular_runtime::EffectId, ApprovalReturn>,
}

impl RuntimeApprovalFold {
    pub(crate) fn new(
        boot: ApprovalBoot,
        commits: tokio::sync::mpsc::UnboundedReceiver<ApprovalCommit>,
    ) -> Self {
        Self {
            state: boot.state,
            commits,
            addresses: BTreeMap::new(),
        }
    }

    fn committed(&mut self, commit: ApprovalCommit) {
        self.state
            .retain(commit.operation.as_slice(), commit.records, |_, _| {});
        let item = match commit.operation {
            Some(
                ApprovalOperation::OpenApproval { key, .. }
                | ApprovalOperation::ApproveApproval { key, .. }
                | ApprovalOperation::SettleApproval { key, .. },
            ) => key,
            _ => return,
        };
        if let Some(address) = self.addresses.get(&item)
            && self.return_decision(&item, address)
        {
            self.addresses.remove(&item);
        }
    }

    fn return_decision(&self, item: &circular_runtime::EffectId, address: &ApprovalReturn) -> bool {
        if let Some(reason) = self.state.refused.get(item) {
            address.unavailable(format!("recorded approval request is refused: {reason}"));
        } else if let Some((outcome, _)) = self
            .state
            .outcomes
            .iter()
            .find(|(outcome, _)| outcome.correlation() == item)
        {
            address.settled(outcome.clone());
        } else {
            return false;
        }
        true
    }

    fn drain(&mut self) {
        while let Ok(commit) = self.commits.try_recv() {
            self.committed(commit);
        }
    }

    fn snapshot(&self) -> Result<RuntimeApprovalQueueSnapshot, String> {
        project_snapshot(&self.state, RuntimeApprovalPersistence::Durable)
            .map_err(|e| format!("approval snapshot: {e:?}"))
    }
}

impl RuntimeApprovalQueue {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(journal: crate::ProductDurableArrivalJournal) -> Result<Self, String> {
        let folded = journal
            .take_approval_fold()
            .ok_or("the standalone approval boot fold is unavailable")?;
        Ok(Self::from_boot(journal, folded))
    }

    pub(crate) fn from_boot(
        journal: crate::ProductDurableArrivalJournal,
        folded: RuntimeApprovalFold,
    ) -> Self {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        Self {
            source: Some(ApprovalSource::Live(journal)),
            returns: Some(ApprovalReturns(sender)),
            inbox: std::sync::Arc::new(std::sync::Mutex::new(Some((receiver, folded)))),
        }
    }

    #[must_use]
    pub fn recorded(
        path: &std::path::Path,
        execution: &crate::execution_profile::ProductExecutionProfile,
    ) -> Self {
        Self {
            source: Some(ApprovalSource::Recorded(
                path.to_path_buf(),
                execution.diagnostics(),
            )),
            returns: None,
            inbox: Default::default(),
        }
    }

    pub(crate) fn start(&self, runtime: &tokio::runtime::Handle) -> Option<ApprovalReturns> {
        let Some(ApprovalSource::Live(journal)) = &self.source else {
            return None;
        };
        let (inbox, folded) = self.inbox.lock().ok()?.take()?;
        runtime.spawn(Self::receive(journal.clone(), inbox, folded));
        self.returns.clone()
    }

    async fn receive(
        journal: crate::ProductDurableArrivalJournal,
        mut receiver: tokio::sync::mpsc::UnboundedReceiver<ApprovalCommand>,
        mut folded: RuntimeApprovalFold,
    ) {
        loop {
            let command = tokio::select! {
                Some(commit) = folded.commits.recv() => {
                    folded.committed(commit);
                    continue;
                }
                command = receiver.recv() => match command {
                    Some(command) => command,
                    None => break,
                }
            };
            folded.drain();
            match command {
                ApprovalCommand::Register(item, address) => {
                    if !folded.return_decision(&item, &address) {
                        folded.addresses.insert(item, address);
                    }
                }
                ApprovalCommand::Decide(item, decision, reply) => {
                    let result = Self::decide_recorded(&journal, &mut folded, item, decision).await;
                    let _ = reply.send(result);
                }
                ApprovalCommand::Snapshot(reply) => {
                    let _ = reply.send(folded.snapshot());
                }
            }
        }
    }

    pub fn decide(
        &self,
        item: circular_runtime::EffectId,
        decision: ApprovalDecision,
    ) -> DecisionResult {
        let Some(returns) = &self.returns else {
            return Err(RuntimeApprovalDecisionError::Durable(
                "a stopped stream cannot accept an approval decision".into(),
            ));
        };
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        returns
            .0
            .send(ApprovalCommand::Decide(item, decision, reply))
            .map_err(|_| {
                RuntimeApprovalDecisionError::Durable("the approval ledger stopped".into())
            })?;
        answer.recv().map_err(|_| {
            RuntimeApprovalDecisionError::Durable(
                "the approval ledger stopped before returning a decision".into(),
            )
        })?
    }

    /// Apply a human decision through the canonical store ledger.
    ///
    /// Only an applied first decision is recorded. The ledger then sends the outcome to the
    /// request's return address; the actor records its own arrival. Rejected, unknown, and
    /// duplicate decisions fail closed.
    async fn decide_recorded(
        journal: &crate::ProductDurableArrivalJournal,
        folded: &mut RuntimeApprovalFold,
        item: circular_runtime::EffectId,
        decision: ApprovalDecision,
    ) -> DecisionResult {
        let state = &folded.state;
        if let Some(reason) = state.refused.get(&item) {
            return Err(RuntimeApprovalDecisionError::Durable(format!(
                "recorded approval request is refused: {reason}"
            )));
        }
        let Some(row) = state.ledger.row(&item) else {
            return Ok(RuntimeApprovalDecision::Unknown);
        };
        let mut candidate = circular_runtime::ApprovalMachine::restore(
            item.clone(),
            row.request().target().clone(),
            row.state().clone(),
        );
        let outcome = match candidate.decide(decision) {
            circular_runtime::ApprovalDecisionDisposition::Applied(
                circular_runtime::ApprovalState::Approved(ticket),
            ) => ApprovalRequestOutcome::Approved(ticket),
            circular_runtime::ApprovalDecisionDisposition::Applied(
                circular_runtime::ApprovalState::Denied,
            ) => ApprovalRequestOutcome::Denied,
            circular_runtime::ApprovalDecisionDisposition::Ignored(_) => {
                return Ok(RuntimeApprovalDecision::Rejected);
            }
            circular_runtime::ApprovalDecisionDisposition::Applied(_) => {
                unreachable!("closed transition of the Requested decision")
            }
        };
        let mutation = match &outcome {
            ApprovalRequestOutcome::Approved(_) => {
                crate::product_arrival_journal::ApprovalMutation::Approve(item.clone())
            }
            ApprovalRequestOutcome::Denied => {
                crate::product_arrival_journal::ApprovalMutation::Settle(
                    item.clone(),
                    circular_store::ApprovalTerminal::Denied,
                )
            }
        };
        let sequence = journal
            .submit_approval(mutation)
            .await
            .map_err(|_| {
                RuntimeApprovalDecisionError::Durable("the approval writer stopped".into())
            })?
            .map_err(|error| RuntimeApprovalDecisionError::Durable(error.to_string()))?;
        loop {
            let commit = folded.commits.try_recv().map_err(|error| {
                RuntimeApprovalDecisionError::Durable(format!(
                    "approval commit {sequence}: {error}"
                ))
            })?;
            let decided = commit.sequence == sequence;
            folded.committed(commit);
            if decided {
                break;
            }
        }
        Ok(RuntimeApprovalDecision::Applied(outcome))
    }

    /// A query reads recorded edit facts from its own journal view, never a live actor publication.
    pub(crate) fn edit_request(
        &self,
        index: circular_core::ArrivalIndex,
    ) -> Result<
        (
            circular_protocol::declaration_payload::Edit,
            crate::authoring_assembly::ledger::AuthoringState,
            circular_runtime::CapabilitySender,
        ),
        String,
    > {
        let view = match &self.source {
            Some(ApprovalSource::Live(journal)) => journal.read_view(),
            Some(ApprovalSource::Recorded(path, _)) => {
                crate::ProductDurableArrivalJournal::open_read_view::<String>(path)?
            }
            None => return Err("approval request has no journal".into()),
        };
        crate::kernel::edit::recorded_request(&view, index)
    }

    /// Read the published interval once in a disposable read-only transaction.
    /// A process-local queue without a journal has no recorded openings.
    pub fn openings(
        &self,
        after: u64,
        through: u64,
    ) -> Result<Vec<RuntimeApprovalOpening>, circular_store::SqliteJournalError> {
        let Some(path) = self.source_path() else {
            return Ok(Vec::new());
        };
        let source = approval_source(path)?;
        source.read_transaction(|source| {
            let mut openings = Vec::new();
            for address in source.approval_openings(after, through)? {
                if let Some(opening) = read_opening(source, &address)? {
                    openings.push(opening);
                }
            }
            Ok(openings)
        })?
    }

    /// Resolve a records cursor in the same index used for interval reads.
    /// A process-local queue without a journal cannot have a recorded opening key.
    pub fn opening(
        &self,
        key: &[u8],
    ) -> Result<Option<RuntimeApprovalOpening>, circular_store::SqliteJournalError> {
        let Some(path) = self.source_path() else {
            return Ok(None);
        };
        let source = approval_source(path)?;
        source.read_transaction(|source| match source.approval_opening(key)? {
            Some(address) => read_opening(source, &address),
            None => Ok(None),
        })?
    }

    fn source_path(&self) -> Option<&std::path::Path> {
        match &self.source {
            Some(ApprovalSource::Live(journal)) => Some(journal.path()),
            Some(ApprovalSource::Recorded(path, _)) => Some(path.as_path()),
            None => None,
        }
    }

    /// Read each requested target through its indexed opening operation, including closed requests.
    /// This projection is discarded with the page; it is not a retained summary cache.
    pub fn requested_effects(
        &self,
        items: &BTreeSet<circular_runtime::EffectId>,
    ) -> Result<
        BTreeMap<circular_runtime::EffectId, Result<circular_runtime::EffectTerm, String>>,
        String,
    > {
        if items.is_empty() {
            return Ok(BTreeMap::new());
        }
        let path = self
            .source_path()
            .ok_or("approval request has no journal")?;
        let source = approval_source(path).map_err(|e| e.to_string())?;
        source
            .read_transaction(|source| {
                let mut effects = BTreeMap::new();
                for item in items {
                    let key = match item.encode() {
                        Ok(key) => key,
                        Err(error) => {
                            effects
                                .insert(item.clone(), Err(format!("approval identity: {error:?}")));
                            continue;
                        }
                    };
                    let effect = match source.approval_opening(&key).map_err(|e| e.to_string())? {
                        None => Err("approval request is absent from journal".into()),
                        Some(address) => {
                            match circular_store::ProductJournalReader::approval_opening(
                                source, &address,
                            )
                            .map_err(|e| e.to_string())?
                            {
                                Err(error) => Err(format!("approval journal: {error:?}")),
                                Ok((_key, approval)) => {
                                    crate::restart_custody_codec::decode_approval_body(
                                        &crate::restart_custody_codec::ProductRestoreNestedCodec,
                                        &approval,
                                    )
                                    .and_then(|body| match body.target {
                                        ApprovalTarget::Effect(term) => Ok(term),
                                        ApprovalTarget::Edit(_) => Err("edit approval has a request arrival, not a held effect".into()),
                                    })
                                }
                            }
                        }
                    };
                    effects.insert(item.clone(), effect);
                }
                Ok(effects)
            })
            .map_err(|e| e.to_string())?
    }

    pub fn snapshot(&self) -> Result<RuntimeApprovalQueueSnapshot, String> {
        if let Some(returns) = &self.returns {
            let (reply, answer) = std::sync::mpsc::sync_channel(1);
            returns
                .0
                .send(ApprovalCommand::Snapshot(reply))
                .map_err(|_| "the approval ledger stopped".to_owned())?;
            return answer
                .recv()
                .map_err(|_| "the approval ledger stopped before answering".to_owned())?;
        }
        if let Some(ApprovalSource::Recorded(path, output)) = &self.source {
            return recorded_snapshot(path, output);
        }
        project_snapshot(
            &RuntimeApprovalQueueState::default(),
            RuntimeApprovalPersistence::Unavailable(
                RuntimeApprovalPersistenceUnavailable::PendingOutcomeRouteIsProcessLocal,
            ),
        )
        .map_err(|e| format!("approval snapshot: {e:?}"))
    }
}

/// Approval reads' own read-only connection to the arrival journal file.
fn approval_source(
    path: &std::path::Path,
) -> Result<circular_store::SqliteJournal, circular_store::SqliteJournalError> {
    circular_store::SqliteJournal::open_read_only_namespace(
        path,
        crate::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
    )
}

/// A stopped stream's answer folds the whole approval history, so it walks the approval
/// index from its first row and the selected edit dispositions, never all journal commits.
/// Operation rows are checked
/// against their commit's bytes; outcome rows are the recorder's facts from the same
/// SQLite transaction and are not compared with an append frame (that needs a segment
/// restore). Storage disagreement refuses the read; only a codec failure refuses its key.
fn recorded_snapshot(
    path: &std::path::Path,
    output: &crate::diagnostics::Diagnostics,
) -> Result<RuntimeApprovalQueueSnapshot, String> {
    let source = approval_source(path).map_err(|e| e.to_string())?;
    source
        .read_transaction(|source| {
            let addresses = source.approval_addresses().map_err(|e| e.to_string())?;
            let mut state = RuntimeApprovalQueueState::default();
            for commit in addresses.chunk_by(|a, b| a.sequence() == b.sequence()) {
                for address in commit {
                    if let circular_store::ApprovalAddress::Operation(address) = address {
                        match circular_store::ProductJournalReader::approval_operation(
                            source, address,
                        )
                        .map_err(|e| e.to_string())?
                        {
                            Ok(operation) => {
                                state.operation(&operation);
                            }
                            Err(error) => state.refuse_commit(
                                output,
                                address.sequence,
                                address.decode_key().map(|key| vec![key]),
                                format!("approval journal: {error:?}"),
                            ),
                        }
                    }
                }
                for address in commit {
                    if let circular_store::ApprovalAddress::Outcome { effect, .. } = address {
                        let effect =
                            circular_runtime::EffectId::decode(effect).map_err(|error| {
                                circular_store::SqliteJournalError::Integrity {
                                    detail: format!("approval outcome identity: {error:?}"),
                                }
                                .to_string()
                            })?;
                        state.outcome(&effect);
                    }
                }
            }
            if state
                .ledger
                .rows()
                .iter()
                .any(|(_, row)| matches!(row.request().summary(), ApprovalTarget::Edit(_)))
            {
                let through = source.last_commit_sequence().map_err(|e| e.to_string())?;
                let mut selections = Vec::new();
                for kind in [
                    circular_core::BuiltinObservationName::EditAccepted,
                    circular_core::BuiltinObservationName::EditRejected,
                ] {
                    selections.extend(
                        source
                            .selections_of_kind(kind.tag(), i64::MAX as u64, through)
                            .map_err(|e| e.to_string())?,
                    );
                }
                for (_, record) in crate::actor_records::read_selected_records(source, selections)?
                {
                    if let Some(facts) = ApprovalRecord::read(&record, None) {
                        state.edit_record(facts);
                    }
                }
            }
            project_snapshot(&state, RuntimeApprovalPersistence::Durable)
                .map_err(|e| format!("approval snapshot: {e:?}"))
        })
        .map_err(|e| e.to_string())?
}

fn project_snapshot(
    state: &RuntimeApprovalQueueState,
    persistence: RuntimeApprovalPersistence,
) -> PublishedApprovals {
    let standing = |item: &&circular_runtime::EffectId| !state.refused.contains_key(*item);
    for item in state.contexts.keys().filter(standing) {
        if state.ledger.row(item).is_none() {
            return Err(RuntimeApprovalInvariantError::OrphanedProducerContext {
                item: item.clone(),
            });
        }
    }
    let rows = state
        .ledger
        .rows()
        .iter()
        .filter(|(item, row)| standing(item) && !state.completed.contains(row.request().target()))
        .map(|(item, row)| project_row(state, item, row))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RuntimeApprovalQueueSnapshot {
        rows,
        diagnostics: state.diagnostics.clone(),
        ledger_diagnostics: state.ledger.diagnostics().to_vec(),
        persistence,
    })
}

fn project_row(
    state: &RuntimeApprovalQueueState,
    item: &circular_runtime::EffectId,
    row: &circular_store::ApprovalRow<
        circular_runtime::EffectId,
        ApprovalTarget<circular_runtime::EffectTerm>,
    >,
) -> Result<RuntimeApprovalRow, RuntimeApprovalInvariantError> {
    let context = state
        .contexts
        .get(item)
        .ok_or(RuntimeApprovalInvariantError::MissingProducerContext { item: item.clone() })?;
    Ok(RuntimeApprovalRow {
        item: item.clone(),
        emitter: context.emitter.clone(),
        target_effect: row.request().target().clone(),
        state: row.state().clone(),
        summary: row.request().summary().clone(),
        cause: context.cause,
    })
}

