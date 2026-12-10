use crate::{
    ArrivalProjection, CustodyFold, MemoryStore, PagePolicy, ProductCustodySnapshot,
    ProductJournalCodec, ProductStore, ProductTransaction, Record, RecoveredTransactionModel,
    SqliteJournalError, SqliteJournalSnapshot, StoreTransaction, StoreTransactionOp,
};

pub struct JournalFoldHooks<'a> {
    pub transaction: &'a mut dyn FnMut(
        &StoreTransaction<ProductTransaction>,
        &[crate::EncodedRow<ProductStore>],
    ),
    pub record: &'a mut dyn FnMut(u64, &Record<ProductStore>) -> Result<(), String>,
    /// Newly admitted records, excluding idempotent repeats, before encoding.
    pub published_record: &'a mut dyn FnMut(u64, &Record<ProductStore>) -> Result<(), String>,
}

pub struct ProductJournalFold {
    through: u64,
    reader: crate::ProductJournalReader,
    /// Pre-checkpoint SQLite read handle used only when a post-checkpoint commit
    /// references an emission body recorded before the checkpoint cut, or when reading
    /// mid-journal frames.
    prior_journal: Option<(crate::SqliteJournal, crate::ProductJournalReader)>,
    model: Option<RecoveredTransactionModel<ProductTransaction>>,
    custody: CustodyFold,
    published: MemoryStore<ProductStore>,
    next_record_key: u64,
    /// Most recent commit in this namespace, independent of the file scan position.
    last_namespace_sequence: u64,
    /// The last namespace commit may precede the file's physical head.
    shutdown: Option<(u64, Result<Option<crate::ProductShutdownBody>, String>)>,
}

impl ProductJournalFold {
    #[must_use]
    pub fn new(_namespace: String, page_policy: PagePolicy) -> Self {
        Self {
            through: 0,
            reader: crate::ProductJournalReader::default(),
            prior_journal: None,
            model: Some(RecoveredTransactionModel::empty_for_journal_replay()),
            custody: CustodyFold::default(),
            published: MemoryStore::new(page_policy),
            next_record_key: 0,
            last_namespace_sequence: 0,
            shutdown: None,
        }
    }

    /// Start a boot fold from a verified checkpoint at `cut_sequence` without reading
    /// historical arrival commits before `cut_sequence`.
    pub fn from_checkpoint(
        path: &std::path::Path,
        namespace: &str,
        page_policy: PagePolicy,
        cut_sequence: u64,
        origin: usize,
        next_record_key: u64,
        columns: std::collections::HashMap<
            circular_runtime::ActorId,
            circular_core::Stamp<circular_runtime::ActorId>,
        >,
        approvals: impl IntoIterator<Item = StoreTransaction<ProductTransaction>>,
        shutdown_at_cut: Option<(u64, Option<crate::ProductShutdownBody>)>,
    ) -> Result<Self, SqliteJournalError> {
        let prior_journal = crate::SqliteJournal::open_read_only_namespace(path, namespace)?;
        let mut model = RecoveredTransactionModel::empty_for_journal_replay();
        let mut custody = CustodyFold::default();
        for tx in approvals {
            custody
                .observe_operations(&tx)
                .map_err(|error| format!("checkpoint approval custody: {error}"))?;
            model = model
                .fold_committed(tx)
                .map_err(|error| format!("checkpoint approval model: {error:?}"))?
                .0;
        }
        let key_cutoff = crate::OpaqueId::new(next_record_key);
        model.prune_keys_below(&key_cutoff, &key_cutoff);
        Ok(Self {
            through: cut_sequence,
            reader: crate::ProductJournalReader::default(),
            prior_journal: Some((prior_journal, crate::ProductJournalReader::default())),
            model: Some(model),
            custody,
            published: MemoryStore::with_origin(page_policy, origin, cut_sequence, columns),
            next_record_key,
            last_namespace_sequence: cut_sequence,
            shutdown: shutdown_at_cut.map(|(seq, body)| (seq, Ok(body))),
        })
    }

    pub fn extend(
        &mut self,
        snapshot: &SqliteJournalSnapshot,
        hooks: &mut JournalFoldHooks<'_>,
    ) -> Result<(), SqliteJournalError> {
        for entry in snapshot.entries() {
            let sequence = entry.sequence().get();
            if sequence <= self.through {
                return Err(format!(
                    "journal fold tail overlaps its prefix: commit {sequence} at or before {}",
                    self.through
                )
                .into());
            }
            let transaction = match &self.prior_journal {
                Some((journal, _)) => self.reader.read_at(journal, sequence, entry.payload())?,
                None => self.reader.read_entry(entry)?,
            };
            self.custody
                .observe_operations(&transaction)
                .map_err(|error| format!("custody commit {sequence}: {error}"))?;
            for operation in transaction.operations() {
                let key = match operation {
                    StoreTransactionOp::Append(append) => Some(append.key()),
                    StoreTransactionOp::AppendObservation(observation)
                    | StoreTransactionOp::CancelCommittedOutbox { observation, .. }
                    | StoreTransactionOp::SettleOutbox { observation, .. }
                    | StoreTransactionOp::SettleApproval { observation, .. } => {
                        Some(observation.key())
                    }
                    _ => None,
                };
                if let Some(key) = key {
                    self.next_record_key = self.next_record_key.max(
                        key.get()
                            .checked_add(1)
                            .ok_or_else(|| "no arrival journal record keys remain".to_owned())?,
                    );
                }
            }
            let positioned = ArrivalProjection::new()
                .project_positions(&transaction)
                .map_err(|rejection| {
                    ProductJournalCodec.projection_error(entry, &transaction, rejection)
                })?;
            self.shutdown = Some((
                sequence,
                crate::shutdown::last_shutdown(
                    transaction.operations().len(),
                    positioned.last().map(|(_, row)| row.record()),
                ),
            ));
            let mut rows: Vec<crate::EncodedRow<ProductStore>> =
                Vec::with_capacity(positioned.len());
            for (operation, mut row) in positioned {
                let published = &self.published;
                let prior = &mut self.prior_journal;
                crate::product_journal::resolve_emitted_body(&mut row, |producer, emission| {
                    if let Some(payload) = rows
                        .iter()
                        .find_map(|row| {
                            crate::product_journal::emission_body_of(
                                row.record(),
                                producer,
                                emission,
                            )
                        })
                        .or_else(|| {
                            crate::product_journal::emission_body_in(published, producer, emission)
                        })
                    {
                        return Ok::<_, String>(Some(payload));
                    }
                    if let Some((journal, reader)) = prior {
                        return reader
                            .emission_body_before(
                                journal,
                                producer,
                                emission,
                                (sequence, operation),
                            )
                            .map_err(String::from);
                    }
                    Ok(None)
                })?;
                (hooks.record)(sequence, row.record())?;
                rows.push(row);
            }
            (hooks.transaction)(&transaction, &rows);
            self.published.note_commit(sequence);
            if !rows.is_empty() {
                let batch = crate::memory::AppendBatch::try_new_rows(rows)
                    .map_err(|_| format!("arrival journal batch {sequence} is empty"))?
                    .at_commit(sequence);
                let mut observed = Ok(());
                let prior_origin = self.published.origin() as u64;
                let prior = &mut self.prior_journal;
                let prepared = self.published.prepare_append_with_prior(batch, &[], |key| {
                    let Some((journal, reader)) = prior.as_mut() else {
                        return Ok(None);
                    };
                    let key_bytes = crate::surface_key_bytes(key)
                        .map_err(|e| e.to_string().into_boxed_str())?;
                    let Some((seq, op, ord)) = journal
                        .surface_key_address(&key_bytes)
                        .map_err(|e| e.to_string().into_boxed_str())?
                    else {
                        return Ok(None);
                    };
                    if ord >= prior_origin || seq >= sequence {
                        return Ok(None);
                    }
                    let row = reader
                        .read_record_at(journal, seq, op)
                        .map_err(|e| e.to_string().into_boxed_str())?;
                    Ok(Some(row.into_record()))
                });
                match prepared {
                    Ok(prepared) => {
                        for row in prepared.rows() {
                            if observed.is_ok() {
                                observed = (hooks.published_record)(sequence, row.record());
                            }
                        }
                        let _ = self.published.append_prepared(prepared);
                        self.published.seal_all();
                    }
                    Err(failure) => {
                        return Err(
                            format!("arrival journal append {sequence}: {failure:?}").into()
                        );
                    }
                }
                observed?;
            }
            if let Some(mut model) = self.model.take() {
                if let Some((journal, _)) = &self.prior_journal {
                    use crate::TransactionSchema;
                    for op in transaction.operations() {
                        match op {
                            StoreTransactionOp::Append(append) => {
                                if model.record_digest(append.key()).is_none()
                                    && let Some(bytes) =
                                        ProductTransaction::indexed_record_key(append.key())
                                    && let Some(digest) =
                                        journal.tx_record_key_digest_before(&bytes, sequence)?
                                {
                                    model.seed_committed_record(
                                        *append.key(),
                                        crate::transaction::RecordDigest::from_digest_bytes(digest),
                                    );
                                }
                            }
                            StoreTransactionOp::AppendObservation(observation)
                            | StoreTransactionOp::SettleOutbox { observation, .. }
                            | StoreTransactionOp::CancelCommittedOutbox { observation, .. }
                            | StoreTransactionOp::SettleApproval { observation, .. } => {
                                if model.observation_digest(observation.key()).is_none()
                                    && let Some(bytes) = ProductTransaction::indexed_observation_key(
                                        observation.key(),
                                    )
                                    && let Some((digest, owner_bytes)) =
                                        journal.tx_observation_key_entry_before(&bytes, sequence)?
                                {
                                    let owner = crate::transaction::ObservationOwner::<
                                        ProductTransaction,
                                    >::decode(
                                        &owner_bytes
                                    )
                                    .ok_or_else(|| SqliteJournalError::Integrity {
                                        detail: "indexed observation owner could not be decoded"
                                            .into(),
                                    })?;
                                    model.seed_committed_observation(
                                        *observation.key(),
                                        owner,
                                        crate::transaction::RecordDigest::from_digest_bytes(digest),
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                }
                self.model = Some(
                    model
                        .fold_committed(transaction)
                        .map_err(|error| format!("arrival journal commit {sequence}: {error:?}"))?
                        .0,
                );
            }
            self.through = sequence;
            self.last_namespace_sequence = sequence;
        }
        if let Some(through) = snapshot.through() {
            self.through = self.through.max(through.get());
            self.published.note_commit(self.through);
        }
        Ok(())
    }

    pub(crate) fn transaction_key_count(&self) -> Option<usize> {
        self.model
            .as_ref()
            .map(RecoveredTransactionModel::transaction_key_count)
    }

    pub(crate) fn restored_from_checkpoint(&self) -> bool {
        self.prior_journal.is_some()
    }

    #[must_use]
    pub const fn through(&self) -> u64 {
        self.through
    }

    /// Last commit folded from the namespace, or zero before its first commit.
    #[must_use]
    pub const fn last_namespace_sequence(&self) -> u64 {
        self.last_namespace_sequence
    }

    #[must_use]
    pub const fn shutdown_state(
        &self,
    ) -> Option<&(u64, Result<Option<crate::ProductShutdownBody>, String>)> {
        self.shutdown.as_ref()
    }

    pub fn custody(&self) -> Result<ProductCustodySnapshot, String> {
        let model = self
            .model
            .as_ref()
            .ok_or("custody is read before the writer takes the transaction model")?;
        self.custody
            .finish(model)
            .map_err(|error| error.to_string())
    }

    /// Assembly consumes these facts before the recovered model goes to the
    /// writer. Recovery commits have already extended this same fold.
    pub fn restart_facts(
        &self,
        model: &RecoveredTransactionModel<ProductTransaction>,
    ) -> Result<crate::RestartFacts, String> {
        let custody = self
            .custody
            .finish(model)
            .map_err(|error| error.to_string())?;
        let unsettled = custody
            .outboxes()
            .iter()
            .map(|(key, _)| {
                circular_runtime::EffectId::encode(key)
                    .map_err(|error| format!("restart EffectId: {error:?}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        crate::restart::validate_unsettled(&unsettled)?;
        let reason = match &self.shutdown {
            Some((commit, result)) if *commit == self.through => {
                result.clone()?.map(|exit| exit.reason)
            }
            _ => None,
        }
        .unwrap_or(crate::RestartReason::Crash);
        Ok(crate::RestartFacts {
            previous_sequence: self.through,
            reason,
            unsettled,
        })
    }

    pub fn take_model(&mut self) -> Option<RecoveredTransactionModel<ProductTransaction>> {
        self.model.take()
    }

    #[must_use]
    pub const fn next_record_key(&self) -> u64 {
        self.next_record_key
    }

    #[must_use]
    pub const fn is_fresh(&self) -> bool {
        self.last_namespace_sequence == 0
    }

    #[must_use]
    pub const fn published(&self) -> &MemoryStore<ProductStore> {
        &self.published
    }

    #[must_use]
    pub fn into_published(self) -> MemoryStore<ProductStore> {
        self.published
    }
}
