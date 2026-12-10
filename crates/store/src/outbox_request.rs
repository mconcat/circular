use circular_core::{
    Boundary, Ceilings, EncodedPayload, PayloadVersionTag, RecordedInstant, Value,
};
use circular_runtime::{EffectId, EffectOccasion, EffectTerm};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductOutboxRequest {
    pub term: EffectTerm,
    pub cause: circular_core::Stamp<circular_runtime::ActorId>,
    pub submitted_at: RecordedInstant,
}

impl ProductOutboxRequest {
    pub fn encode(&self) -> Result<EncodedPayload, String> {
        let value = Value::array([
            Value::bytes(
                circular_runtime::try_encode_term(&self.term).map_err(|e| format!("{e:?}"))?,
            ),
            Value::bytes(
                circular_runtime::encode_effect_stamp(&self.cause).map_err(|e| e.to_string())?,
            ),
            Value::UInt(self.submitted_at.millis()),
        ]);
        let bytes = circular_core::encode(&value, Ceilings::for_boundary(Boundary::Journal))
            .map_err(|e| e.to_string())?;
        Ok(EncodedPayload::new(PayloadVersionTag::FIRST, &bytes))
    }

    pub fn decode(payload: &EncodedPayload) -> Result<Self, String> {
        if payload.version_tag() != PayloadVersionTag::FIRST {
            return Err("unsupported outbox request version".into());
        }
        let value =
            circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
                .map_err(|e| e.to_string())?;
        let Some([Value::Bytes(term), Value::Bytes(cause), Value::UInt(millis)]) = value.as_array()
        else {
            return Err("outbox request requires [term Bytes, cause Bytes, submitted UInt]".into());
        };
        Ok(Self {
            term: circular_runtime::decode_term(term).map_err(|e| format!("{e:?}"))?,
            cause: circular_runtime::decode_effect_stamp(cause).map_err(|e| e.to_string())?,
            submitted_at: RecordedInstant::from_millis(*millis),
        })
    }

    /// Validate the independent recorded cause against the canonical issuance coordinate.
    pub fn validate_key(&self, key: &EffectId) -> Result<(), String> {
        if let EffectOccasion::Delivery(_, cause) = key.occasion()
            && cause != &self.cause
        {
            return Err("outbox cause differs from its Delivery EffectId".into());
        }
        Ok(())
    }
}

/// Read-only custody image before the request owner chooses recovery actions.
/// Replaying transactions grants no writable handle and performs no dispatch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductOutboxCustody {
    request: ProductOutboxRequest,
    phase: crate::TransactionOutboxPhase,
}

impl ProductOutboxCustody {
    pub fn request(&self) -> &ProductOutboxRequest {
        &self.request
    }

    pub const fn phase(&self) -> crate::TransactionOutboxPhase {
        self.phase
    }
}

pub struct ProductCustodySnapshot {
    pub approval_requests: std::collections::BTreeMap<EffectId, EncodedPayload>,
    outboxes: Vec<(EffectId, ProductOutboxCustody)>,
}
impl ProductCustodySnapshot {
    /// Immutable validated key/request pairs. Callers may clone observations,
    /// but cannot replace a key or request inside this recovery authority.
    pub fn outboxes(&self) -> &[(EffectId, ProductOutboxCustody)] {
        &self.outboxes
    }

    pub fn read(
        snapshot: &crate::SqliteJournalSnapshot,
    ) -> Result<Self, crate::SqliteJournalError> {
        let invalid = |detail: String| crate::SqliteJournalError::Integrity { detail };
        let mut model =
            crate::RecoveredTransactionModel::<crate::ProductTransaction>::empty_for_journal_replay(
            );
        let mut fold = CustodyFold::default();
        let mut reader = crate::ProductJournalReader::default();
        for entry in snapshot.entries() {
            let transaction = reader.read_entry(entry)?;
            fold.observe_operations(&transaction).map_err(invalid)?;
            model = model
                .fold_committed(transaction)
                .map_err(|e| invalid(format!("custody fold: {e:?}")))?
                .0;
        }
        fold.finish(&model)
    }
}

#[derive(Default)]
pub struct CustodyFold {
    requests:
        std::collections::BTreeMap<EffectId, (ProductOutboxRequest, crate::TransactionOutboxPhase)>,
    approval_requests: std::collections::BTreeMap<EffectId, EncodedPayload>,
}

impl CustodyFold {
    pub fn observe_operations(
        &mut self,
        transaction: &crate::StoreTransaction<crate::ProductTransaction>,
    ) -> Result<(), String> {
        for operation in transaction.operations() {
            match operation {
                crate::StoreTransactionOp::OpenApproval { key, approval } => {
                    self.approval_requests.insert(key.clone(), approval.clone());
                }
                crate::StoreTransactionOp::OpenOutbox { effect, request } => {
                    let request = ProductOutboxRequest::decode(request)?;
                    request.validate_key(effect)?;
                    self.requests
                        .entry(effect.clone())
                        .or_insert((request, crate::TransactionOutboxPhase::Committed));
                }
                crate::StoreTransactionOp::SubmitOutbox { effect }
                | crate::StoreTransactionOp::AcquireOutboxDispatch { effect } => {
                    self.requests
                        .get_mut(effect)
                        .ok_or_else(|| "outbox submission lacks request".to_owned())?
                        .1 = crate::TransactionOutboxPhase::Submitted;
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn finish(
        &self,
        model: &crate::RecoveredTransactionModel<crate::ProductTransaction>,
    ) -> Result<ProductCustodySnapshot, crate::SqliteJournalError> {
        let invalid = |detail: String| crate::SqliteJournalError::Integrity { detail };
        let requests = &self.requests;
        let outboxes = model
            .open_outboxes()
            .map(|(key, row)| {
                let (request, _) = requests
                    .get(key)
                    .ok_or_else(|| invalid("open outbox lacks its decoded request".into()))?;
                Ok((
                    key.clone(),
                    ProductOutboxCustody {
                        request: request.clone(),
                        phase: row.phase(),
                    },
                ))
            })
            .collect::<Result<_, crate::SqliteJournalError>>()?;
        Ok(ProductCustodySnapshot {
            approval_requests: self.approval_requests.clone(),
            outboxes,
        })
    }
}

