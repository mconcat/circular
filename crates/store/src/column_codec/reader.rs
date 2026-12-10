use super::*;
use crate::sqlite::SegmentFrames;
use std::collections::btree_map::Entry;

/// The inline approval key of an approval operation, as bytes. The one reader of that
/// field: key recovery, index rows and index agreement all use it.
pub(super) fn approval_key<'a>(op: &Operation<'a>) -> Result<&'a [u8], Error> {
    let mut fields = Reader::new(op.bytes);
    if fields.uint()? == 0 {
        return Err(invalid());
    }
    fields.field()
}

fn decode_approval_key(tag: u8, key: &[u8]) -> Result<circular_runtime::EffectId, Error> {
    circular_runtime::EffectId::decode(key).map_err(|_| Error::MalformedField { tag, field: 0 })
}

/// Decode a logical transaction and require its canonical spelling.
fn decode_canonical(logical: &[u8]) -> Result<StoreTransaction<ProductTransaction>, Error> {
    let transaction =
        crate::transaction_codec::decode_transaction(logical, &crate::ProductTransactionCodec)?;
    let canonical = crate::transaction_codec::encode_transaction(
        &transaction,
        &crate::ProductTransactionCodec,
    )?;
    if canonical != logical {
        return Err(invalid());
    }
    Ok(transaction)
}

impl crate::ApprovalOperationAddress {
    /// The row's key as an effect identity, failing exactly as `approval_keys` does.
    pub fn decode_key(&self) -> Result<circular_runtime::EffectId, Error> {
        decode_approval_key(self.tag, &self.key)
    }
}

/// Disposable decoding material for one forward read. A column is a sequence
/// of segments, one per writing hand its actor opened. A segment starts at a
/// CURRENT keyframe and every later item of it names that start, so the read
/// keeps one state per segment start it has met. Segments of one owner may
/// interleave (a closing hand's queued submissions after the next hand's
/// start); each decodes against its own state. Sparse/backward reads rebuild
/// the needed segment, or only its names for an observation frame; physical
/// cuts never become replay cuts.
#[derive(Default)]
pub struct ProductJournalReader {
    segments: BTreeMap<(u64, u32), Context>,
    through: Option<u64>,
    cached_commits: [Option<(u64, Vec<u8>)>; 2],
    next_commit_slot: usize,
    point_segments: BTreeMap<(u64, u32), ((u64, u32), Context)>,
    emission_segments: BTreeMap<(u64, u32), ((u64, u32), Context)>,
}

impl std::fmt::Debug for ProductJournalReader {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ProductJournalReader")
            .field("segments", &self.segments.len())
            .field("through", &self.through)
            .field("point_segments", &self.point_segments.len())
            .finish()
    }
}

/// One segment's decoding material, held for one read only.
#[derive(Clone)]
enum Context {
    /// Everything the segment's writing hand reached. Decodes any frame.
    Whole(State),
    /// Only the segment's names (owner, segment address, definitions).
    /// Decodes observation frames only.
    Names(State),
}
impl Context {
    fn at_frame(
        frame: &record::Frame<'_>,
        journal: Option<&crate::SqliteJournal>,
        segment: (u64, u32),
        at: (u64, u32),
    ) -> Result<Self, crate::SqliteJournalError> {
        if frame.full && at == segment {
            return Ok(Self::Whole(State::default()));
        }
        let journal = journal.ok_or_else(|| journal_error(at.0, invalid()))?;
        if frame.names_only() {
            Ok(Self::Names(restore_segment(
                journal,
                segment,
                at,
                SegmentFrames::Names,
            )?))
        } else {
            Ok(Self::Whole(restore_segment(
                journal,
                segment,
                at,
                SegmentFrames::All,
            )?))
        }
    }

    /// Decode one frame of this segment with the material it needs. Names
    /// decode an observation frame; any other frame takes the whole segment:
    /// a keyframe from itself, checked against the names, else a restore.
    fn decode(
        &mut self,
        frame: &record::Frame<'_>,
        journal: Option<&crate::SqliteJournal>,
        segment: (u64, u32),
        at: (u64, u32),
    ) -> Result<circular_core::EncodedPayload, crate::SqliteJournalError> {
        let error = |e| journal_error(at.0, e);
        match self {
            Self::Whole(state) => frame.decode(state, at).map_err(error),
            Self::Names(names) if frame.names_only() => {
                let payload = frame.decode(names, at).map_err(error)?;
                names.keep_names();
                Ok(payload)
            }
            Self::Names(names) => {
                let mut whole = if frame.full {
                    State::default()
                } else {
                    restore_segment(
                        journal.ok_or_else(|| error(invalid()))?,
                        segment,
                        at,
                        SegmentFrames::All,
                    )?
                };
                let payload = frame.decode(&mut whole, at).map_err(error)?;
                if frame.full && !whole.restates_names(names) {
                    return Err(error(invalid()));
                }
                *self = Self::Whole(whole);
                Ok(payload)
            }
        }
    }
}
impl ProductJournalReader {
    /// Read only approval identities from a framed commit that could not be decoded.
    /// Approval keys are inline fields, independent of column dictionaries and payload bodies.
    /// This never accepts the failed transaction or advances the decoder's context.
    pub fn approval_keys(
        bytes: &[u8],
    ) -> Result<Vec<circular_runtime::EffectId>, crate::TransactionCodecError> {
        let mut keys = Vec::new();
        for op in operations(bytes)? {
            if matches!(op.tag, OPEN_APPROVAL | APPROVE_APPROVAL | SETTLE_APPROVAL) {
                keys.push(decode_approval_key(op.tag, approval_key(&op)?)?);
            }
        }
        Ok(keys)
    }

    /// Read one indexed approval operation without restoring any append frame.
    /// Storage disagreement is the outer error; logical decoding is the inner error.
    pub fn approval_operation(
        journal: &crate::SqliteJournal,
        address: &crate::ApprovalOperationAddress,
    ) -> Result<
        Result<crate::StoreTransactionOp<ProductTransaction>, crate::SqliteJournalError>,
        crate::SqliteJournalError,
    > {
        Self::read_approval(journal, address, |tag, op| match (tag, op) {
            (OPEN_APPROVAL, op @ crate::StoreTransactionOp::OpenApproval { .. })
            | (APPROVE_APPROVAL, op @ crate::StoreTransactionOp::ApproveApproval { .. })
            | (SETTLE_APPROVAL, op @ crate::StoreTransactionOp::SettleApproval { .. }) => Some(op),
            _ => None,
        })
    }

    /// The opening reader returns only the key and body of an OpenApproval.
    pub fn approval_opening(
        journal: &crate::SqliteJournal,
        address: &crate::ApprovalOperationAddress,
    ) -> Result<
        Result<
            (circular_runtime::EffectId, circular_core::EncodedPayload),
            crate::SqliteJournalError,
        >,
        crate::SqliteJournalError,
    > {
        Self::read_approval(journal, address, |tag, op| match (tag, op) {
            (OPEN_APPROVAL, crate::StoreTransactionOp::OpenApproval { key, approval }) => {
                Some((key, approval))
            }
            _ => None,
        })
    }

    fn read_approval<T>(
        journal: &crate::SqliteJournal,
        address: &crate::ApprovalOperationAddress,
        narrow: impl FnOnce(u8, crate::StoreTransactionOp<ProductTransaction>) -> Option<T>,
    ) -> Result<Result<T, crate::SqliteJournalError>, crate::SqliteJournalError> {
        let disagreement = || crate::SqliteJournalError::Integrity {
            detail: "approval index disagrees with journal payload".into(),
        };
        let (_, bytes) = journal.namespace_payload_at(address.sequence)?;
        let ops = operations(&bytes).map_err(|_| disagreement())?;
        let op = ops
            .get(address.operation as usize)
            .ok_or_else(disagreement)?;
        if op.tag != address.tag || approval_key(op).map_err(|_| disagreement())? != address.key {
            return Err(disagreement());
        }
        let decoded = (|| {
            let mut logical = 1u32.to_be_bytes().to_vec();
            logical.extend(logical_operation(op.tag, op.bytes, None)?);
            Ok(decode_canonical(&logical)?.operations()[0].clone())
        })();
        match decoded {
            Ok(op) => narrow(address.tag, op).map(Ok).ok_or_else(disagreement),
            Err(error) => Ok(Err(journal_error(address.sequence, error))),
        }
    }

    pub fn read_entry(
        &mut self,
        entry: &crate::SqliteJournalEntry,
    ) -> Result<StoreTransaction<ProductTransaction>, crate::SqliteJournalError> {
        self.read_payload(entry.sequence().get(), entry.payload())
    }
    /// Forward read of one namespace's payload at its commit sequence. The
    /// caller supplies that namespace's commits in order from its first.
    /// Do not mix it with journal reads (`read_at`, `read_commit`) on one reader.
    pub fn read_payload(
        &mut self,
        sequence: u64,
        bytes: &[u8],
    ) -> Result<StoreTransaction<ProductTransaction>, crate::SqliteJournalError> {
        self.read(None, sequence, bytes)
    }
    pub fn read_at(
        &mut self,
        journal: &crate::SqliteJournal,
        sequence: u64,
        bytes: &[u8],
    ) -> Result<StoreTransaction<ProductTransaction>, crate::SqliteJournalError> {
        self.read(Some(journal), sequence, bytes)
    }
    pub fn read_commit(
        &mut self,
        journal: &crate::SqliteJournal,
        sequence: u64,
    ) -> Result<StoreTransaction<ProductTransaction>, crate::SqliteJournalError> {
        let (_, bytes) = journal.namespace_payload_at(sequence)?;
        self.read_at(journal, sequence, &bytes)
    }

    /// Clear any cached raw commit bytes while retaining nothing across separate
    /// external query transactions.
    pub fn clear_transient_cache(&mut self) {
        self.cached_commits = [None, None];
        self.point_segments.clear();
        self.emission_segments.clear();
    }

    /// Decode a single `APPEND` operation at `(sequence, operation)` in O(segment keyframe)
    /// without decoding unrelated operations in the same commit or earlier commits, and
    /// resolve any `ArrivalBody::Emitted` reference via `circular_record_keys`.
    pub fn read_record_at(
        &mut self,
        journal: &crate::SqliteJournal,
        sequence: u64,
        operation: u32,
    ) -> Result<crate::EncodedRow<crate::ProductStore>, crate::SqliteJournalError> {
        let mut row = self.read_raw_record_with_cache(journal, sequence, operation, false)?;
        crate::product_journal::resolve_emitted_body(&mut row, |producer, emission| {
            self.emission_body_before(journal, producer, emission, (sequence, operation))
        })?;
        Ok(row)
    }

    pub(crate) fn emission_body_before(
        &mut self,
        journal: &crate::SqliteJournal,
        producer: &circular_runtime::ActorId,
        emission: circular_core::Sequence,
        before: (u64, u32),
    ) -> Result<Option<circular_core::EncodedPayload>, crate::SqliteJournalError> {
        let key = crate::ClassKey::Boundary(crate::BoundaryKey::EmissionBody {
            producer: producer.clone(),
            sequence: emission,
        });
        let bytes = crate::surface_key_bytes(&key).map_err(|error| {
            crate::SqliteJournalError::Integrity {
                detail: format!("emission key encode: {error}"),
            }
        })?;
        let Some((seq, op, _)) = journal.surface_key_address(&bytes)? else {
            return Ok(None);
        };
        if (seq, op) >= before {
            return Ok(None);
        }
        let row = self.read_raw_record_with_cache(journal, seq, op, true)?;
        Ok(crate::product_journal::emission_body_of(
            row.record(),
            producer,
            emission,
        ))
    }

    fn read_raw_record_with_cache(
        &mut self,
        journal: &crate::SqliteJournal,
        sequence: u64,
        operation: u32,
        for_emission: bool,
    ) -> Result<crate::EncodedRow<crate::ProductStore>, crate::SqliteJournalError> {
        let error = |e| journal_error(sequence, e);
        let slot = if let Some(idx) = self
            .cached_commits
            .iter()
            .position(|entry| entry.as_ref().is_some_and(|(seq, _)| *seq == sequence))
        {
            idx
        } else {
            let (_, bytes) = journal.namespace_payload_at(sequence)?;
            let idx = self.next_commit_slot & 1;
            self.next_commit_slot = self.next_commit_slot.wrapping_add(1);
            self.cached_commits[idx] = Some((sequence, bytes));
            idx
        };
        let payload = {
            let bytes = &self.cached_commits[slot].as_ref().expect("cached commit").1;
            let seg_cache = if for_emission {
                &mut self.emission_segments
            } else {
                &mut self.point_segments
            };
            let ops = operations(bytes).map_err(error)?;
            let op = ops
                .get(operation as usize)
                .ok_or_else(|| error(invalid()))?;
            if op.tag != APPEND {
                return Err(crate::SqliteJournalError::Integrity {
                    detail: format!(
                        "indexed record address ({sequence}, {operation}) is not an append"
                    ),
                });
            }
            let (key, frame) = append_frame(op).map_err(error)?;
            let at = (sequence, operation);
            let segment = frame.address.position(at).map_err(error)?;
            let reusable = match seg_cache.get(&segment) {
                Some((reached, context))
                    if *reached < at
                        && !journal.has_segment_frame_between(segment, *reached, at)? =>
                {
                    Some(context.clone())
                }
                _ => None,
            };
            let mut context = match reusable {
                Some(context) => context,
                None => Context::at_frame(&frame, Some(journal), segment, at)?,
            };
            let raw_payload = context.decode(&frame, Some(journal), segment, at)?;
            let mut logical = 1u32.to_be_bytes().to_vec();
            logical.extend(
                logical_operation(APPEND, op.bytes, Some((key, raw_payload))).map_err(error)?,
            );
            let transaction = decode_canonical(&logical).map_err(error)?;
            let crate::StoreTransactionOp::Append(append) = &transaction.operations()[0] else {
                unreachable!("single append logical transaction")
            };
            let row = crate::EncodedRow::decoded(&crate::ProductRowCodec, append.record().clone())
                .ok_or_else(|| {
                    crate::ProductJournalCodec.projection_error_at(
                        sequence,
                        &transaction,
                        crate::ProjectionRejection { operation: 0 },
                    )
                })?;
            if seg_cache.len() >= 128 && !seg_cache.contains_key(&segment) {
                seg_cache.clear();
            }
            seg_cache.insert(segment, (at, context));
            row
        };
        Ok(payload)
    }
    pub(crate) fn decode_at(
        &mut self,
        sequence: u64,
        bytes: &[u8],
    ) -> Result<StoreTransaction<ProductTransaction>, Error> {
        self.read(None, sequence, bytes)
            .map_err(|error| match error {
                crate::SqliteJournalError::UnsupportedRecordFormat {
                    vocabulary, found, ..
                } => Error::UnsupportedRecordFormat { vocabulary, found },
                _ => invalid(),
            })
    }
    fn read(
        &mut self,
        journal: Option<&crate::SqliteJournal>,
        sequence: u64,
        bytes: &[u8],
    ) -> Result<StoreTransaction<ProductTransaction>, crate::SqliteJournalError> {
        let error = |e| journal_error(sequence, e);
        if let Some(previous) = self.through {
            let continuous = match journal {
                Some(journal) if previous.checked_add(1) != Some(sequence) => {
                    journal.next_namespace_commit(previous)? == Some(sequence)
                }
                _ => true,
            };
            if sequence <= previous || !continuous {
                self.segments.clear();
            }
        }
        let ops = operations(bytes).map_err(error)?;
        let mut logical = u32::try_from(ops.len())
            .map_err(|_| error(invalid()))?
            .to_be_bytes()
            .to_vec();
        let mut touched = BTreeMap::new();
        for (index, op) in ops.iter().enumerate() {
            let append = if op.tag == APPEND {
                let (key, frame) = append_frame(op).map_err(error)?;
                let at = (
                    sequence,
                    u32::try_from(index).map_err(|_| error(invalid()))?,
                );
                let segment = frame.address.position(at).map_err(error)?;
                let context = match touched.entry(segment) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(match self.segments.get(&segment) {
                        Some(context) => context.clone(),
                        None => Context::at_frame(&frame, journal, segment, at)?,
                    }),
                };
                let payload = context.decode(&frame, journal, segment, at)?;
                Some((key, payload))
            } else {
                None
            };
            logical.extend(logical_operation(op.tag, op.bytes, append).map_err(error)?);
        }
        let transaction = decode_canonical(&logical).map_err(error)?;
        self.segments.extend(touched);
        self.through = Some(sequence);
        Ok(transaction)
    }
}

/// Rebuild only the selected segment's block, using persisted frame addresses.
/// Physical context can precede an actor cut; it is never folded as actor input.
fn restore_segment(
    journal: &crate::SqliteJournal,
    segment: (u64, u32),
    before: (u64, u32),
    frames: SegmentFrames,
) -> Result<State, crate::SqliteJournalError> {
    let mut state = State::default();
    let mut current = None;
    let mut bytes = Vec::new();
    journal.visit_segment_frames(segment, before, frames, |address| {
        let at = address.position;
        if current != Some(at.0) {
            bytes = journal.namespace_payload_at(at.0)?.1;
            current = Some(at.0);
        }
        let error = |e| journal_error(at.0, e);
        let ops = operations(&bytes).map_err(error)?;
        let op = ops.get(at.1 as usize).ok_or_else(|| error(invalid()))?;
        if op.tag != APPEND {
            return Err(error(invalid()));
        }
        let (_, frame) = append_frame(op).map_err(error)?;
        if frame.address.position(at).map_err(error)? != segment
            || frame.full != address.keyframe
            || frame.defines().map_err(error)? != address.defines
        {
            return Err(crate::SqliteJournalError::Integrity {
                detail: "column frame index disagrees with journal payload".into(),
            });
        }
        if !frame.full && matches!(frames, SegmentFrames::Names) {
            return frame.read_names(&mut state).map_err(error);
        }
        frame.decode(&mut state, at).map_err(error)?;
        if frame.full && at != segment {
            let (_, opening) = journal.namespace_payload_at(segment.0)?;
            let ops = operations(&opening).map_err(error)?;
            let op = ops
                .get(segment.1 as usize)
                .filter(|op| op.tag == APPEND)
                .ok_or_else(|| error(invalid()))?;
            let (_, first) = append_frame(op).map_err(error)?;
            if !first.full
                || first.address != record::Address::Current
                || first.owner != frame.owner
            {
                return Err(error(invalid()));
            }
            let mut names = State::default();
            first.decode(&mut names, segment).map_err(error)?;
            if !state.restates_names(&names) {
                return Err(error(invalid()));
            }
        }
        if matches!(frames, SegmentFrames::Names) {
            state.keep_names();
        }
        Ok(())
    })?;
    Ok(state)
}
