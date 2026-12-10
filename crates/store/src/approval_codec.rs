//! Version-1 core Value bodies for approval custody.
//! Nested term/Stamp bytes belong to their canonical codec owner. This module
//! cannot fall back to process-local u64 effect IDs or invent a Stamp encoding.

use crate::ApprovalTerminal;
use circular_core::{
    ArrivalIndex, Boundary, Ceilings, EncodedPayload, PayloadVersionTag, RecordedInstant, Value,
};
use circular_runtime::ActorId;

/// Supplied by the canonical coordinate/term owner, never by a fallback encoder.
/// decode_approval_term must reject non-RequestApproval terms. Both decoders must
/// consume the whole byte string and reject noncanonical nested representations.
pub trait RestoreNestedCodec {
    type ApprovalTerm: Clone;
    type Stamp: Clone;
    fn encode_approval_term(&self, term: &Self::ApprovalTerm) -> Result<Vec<u8>, String>;
    fn decode_approval_term(&self, bytes: &[u8]) -> Result<Self::ApprovalTerm, String>;
    fn encode_target_term(&self, term: &Self::ApprovalTerm) -> Result<Vec<u8>, String>;
    fn decode_target_term(&self, bytes: &[u8]) -> Result<Self::ApprovalTerm, String>;
    fn encode_stamp(&self, stamp: &Self::Stamp) -> Result<Vec<u8>, String>;
    fn decode_stamp(&self, bytes: &[u8]) -> Result<Self::Stamp, String>;
}

/// The target is either a held term or the arrival in edit's own column.
/// No edit verbs are repeated in the approval ledger.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalTarget<T> {
    Effect(T),
    Edit(ArrivalIndex),
}

/// `[actor, request_term, [cause_index, cause_stamp], submitted_at, target]`.
/// Target is `[1, term_bytes]` or `[2, edit_request_index]`. Untagged old targets
/// are rejected.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApprovalRestoreBody<T, S> {
    pub actor: ActorId,
    pub request_term: T,
    pub target: ApprovalTarget<T>,
    pub cause: (ArrivalIndex, S),
    pub submitted_at: RecordedInstant,
}

fn encode(value: Value) -> Result<EncodedPayload, String> {
    circular_core::encode(&value, Ceilings::for_boundary(Boundary::Journal))
        .map(|bytes| EncodedPayload::new(PayloadVersionTag::FIRST, &bytes))
        .map_err(|error| format!("restore body encoding: {error}"))
}
fn decode(payload: &EncodedPayload) -> Result<Value, String> {
    if payload.version_tag() != PayloadVersionTag::FIRST {
        return Err("unsupported restore body version".into());
    }
    circular_core::decode(payload.body(), Ceilings::for_boundary(Boundary::Journal))
        .map_err(|error| format!("restore body decoding: {error}"))
}
fn array<const N: usize>(value: &Value) -> Result<&[Value; N], String> {
    value
        .as_array()
        .and_then(|items| items.try_into().ok())
        .ok_or_else(|| format!("restore body must be an array of length {N}"))
}
fn uint(value: &Value) -> Result<u64, String> {
    match value {
        Value::UInt(value) => Ok(*value),
        _ => Err("restore body requires UInt".into()),
    }
}

fn bytes(value: &Value) -> Result<&[u8], String> {
    value
        .as_bytes()
        .ok_or_else(|| "restore body requires Bytes".into())
}

pub fn encode_approval_body<C: RestoreNestedCodec>(
    codec: &C,
    body: &ApprovalRestoreBody<C::ApprovalTerm, C::Stamp>,
) -> Result<EncodedPayload, String> {
    encode(Value::array([
        crate::actor_value(&body.actor).map_err(|error| format!("approval actor: {error:?}"))?,
        Value::bytes(codec.encode_approval_term(&body.request_term)?),
        Value::array([
            Value::UInt(body.cause.0.get()),
            Value::bytes(codec.encode_stamp(&body.cause.1)?),
        ]),
        Value::UInt(body.submitted_at.millis()),
        match &body.target {
            ApprovalTarget::Effect(term) => {
                Value::array([Value::Int(1), Value::bytes(codec.encode_target_term(term)?)])
            }
            ApprovalTarget::Edit(index) => Value::array([Value::Int(2), Value::UInt(index.get())]),
        },
    ]))
}

pub fn decode_approval_body<C: RestoreNestedCodec>(
    codec: &C,
    payload: &EncodedPayload,
) -> Result<ApprovalRestoreBody<C::ApprovalTerm, C::Stamp>, String> {
    let value = decode(payload)?;
    let [actor, term, cause, submitted, target] = array(&value)?;
    let [cause_index, cause_stamp] = array(cause)?;
    let body = ApprovalRestoreBody {
        actor: crate::actor_from_value(actor)
            .map_err(|error| format!("approval actor: {error:?}"))?,
        request_term: codec.decode_approval_term(bytes(term)?)?,
        target: match array(target)? {
            [Value::Int(1), term] => {
                ApprovalTarget::Effect(codec.decode_target_term(bytes(term)?)?)
            }
            [Value::Int(2), index] => ApprovalTarget::Edit(ArrivalIndex::new(uint(index)?)),
            _ => return Err("unknown approval target".into()),
        },
        cause: (
            ArrivalIndex::new(uint(cause_index)?),
            codec.decode_stamp(bytes(cause_stamp)?)?,
        ),
        submitted_at: RecordedInstant::from_millis(uint(submitted)?),
    };
    if encode_approval_body(codec, &body)? != *payload {
        return Err("noncanonical approval restore body".into());
    }
    Ok(body)
}

pub fn encode_approval_terminal(terminal: ApprovalTerminal) -> Result<EncodedPayload, String> {
    encode(Value::UInt(terminal.tag()))
}
pub fn decode_approval_terminal(payload: &EncodedPayload) -> Result<ApprovalTerminal, String> {
    ApprovalTerminal::from_tag(uint(&decode(payload)?)?)
        .ok_or_else(|| "unknown approval settlement kind".into())
}

/// The product codec uses the existing term representation for RequestApproval.
/// Stamp uses the same body representation as the arrival journal.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProductRestoreNestedCodec;

impl RestoreNestedCodec for ProductRestoreNestedCodec {
    type ApprovalTerm = circular_runtime::EffectTerm;
    type Stamp = circular_core::Stamp<ActorId>;

    fn encode_approval_term(&self, term: &Self::ApprovalTerm) -> Result<Vec<u8>, String> {
        if !matches!(term, circular_runtime::EffectTerm::RequestApproval(_)) {
            return Err("approval restore requires RequestApproval".into());
        }
        circular_runtime::try_encode_term(term).map_err(|error| format!("{error:?}"))
    }
    fn decode_approval_term(&self, bytes: &[u8]) -> Result<Self::ApprovalTerm, String> {
        let term = circular_runtime::decode_term(bytes).map_err(|error| format!("{error:?}"))?;
        if self.encode_approval_term(&term)? != bytes {
            return Err("noncanonical approval restore term".into());
        }
        Ok(term)
    }
    fn encode_target_term(&self, term: &Self::ApprovalTerm) -> Result<Vec<u8>, String> {
        if matches!(
            term,
            circular_runtime::EffectTerm::RequestApproval(_)
                | circular_runtime::EffectTerm::Peer(_)
        ) {
            return Err("approval restore requires a held external effect".into());
        }
        circular_runtime::try_encode_term(term).map_err(|error| format!("{error:?}"))
    }
    fn decode_target_term(&self, bytes: &[u8]) -> Result<Self::ApprovalTerm, String> {
        let term = circular_runtime::decode_term(bytes).map_err(|error| format!("{error:?}"))?;
        if self.encode_target_term(&term)? != bytes {
            return Err("noncanonical approval target term".into());
        }
        Ok(term)
    }
    fn encode_stamp(&self, stamp: &Self::Stamp) -> Result<Vec<u8>, String> {
        circular_runtime::encode_effect_stamp(stamp).map_err(|error| error.to_string())
    }
    fn decode_stamp(&self, bytes: &[u8]) -> Result<Self::Stamp, String> {
        circular_runtime::decode_effect_stamp(bytes).map_err(|error| error.to_string())
    }
}

/// An opening's decoded body and the target effect it names. The ledger row and the
/// recorder's indexed target come from this one function.
pub fn requested_approval(
    approval: &EncodedPayload,
) -> Result<
    (
        ApprovalRestoreBody<circular_runtime::EffectTerm, circular_core::Stamp<ActorId>>,
        circular_runtime::EffectId,
    ),
    String,
> {
    let body = decode_approval_body(&ProductRestoreNestedCodec, approval)?;
    let circular_runtime::EffectTerm::RequestApproval(spec) = &body.request_term else {
        return Err("approval body has another term".into());
    };
    let target = spec.target_effect().clone();
    Ok((body, target))
}

/// An unreadable opening is still indexed by its request key. Target encoding errors
/// fail the transaction, just like other unencodable identities.
pub fn approval_target_effect_bytes(
    approval: &EncodedPayload,
) -> Result<Option<Vec<u8>>, crate::TransactionCodecError> {
    let Ok((_, target)) = requested_approval(approval) else {
        return Ok(None);
    };
    target
        .encode()
        .map(Some)
        .map_err(|_| crate::TransactionCodecError::UnencodableIdentity("approval target"))
}
