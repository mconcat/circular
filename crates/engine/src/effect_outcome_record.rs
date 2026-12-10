//! Effect outcome record placement: the term and the exact runtime result body.
//! Store codecs keep these fields opaque. Strict replay identity/feed remains a separate step.

use circular_actors::FailureDetail;
use circular_core::{
    ArrivalIndex, EncodedPayload, EventId, PayloadVersionTag, RecordedInstant, Stamp, Value,
};
use circular_plan::{ActorId, LocalKey, NamedActorId};
use circular_runtime::{
    AgentProgressRecord, EffectFailure, EffectTerm, OutcomePayload, PeerEffectTerm, decode_outcome,
    decode_term, encode_outcome, try_encode_term,
};
use circular_store::{
    ArrivalOrigin, BoundaryFact, BoundaryKey, BoundaryRecord, ClassKey, ProductRecordCodec,
    ProductStore, Record, RecordIdentityCodec, RecordOrigin, StreamId,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EncodedOutcome {
    pub term: Vec<u8>,
    pub body: Vec<u8>,
}

fn validate_result(
    term: Option<&EffectTerm>,
    result: &Result<OutcomePayload, EffectFailure>,
) -> Result<(), FailureDetail> {
    use FailureDetail as D;
    match (term, result) {
        (
            Some(EffectTerm::Peer(PeerEffectTerm::Receive { binding, after })),
            Ok(OutcomePayload::PeerEnvelope(envelope)),
        ) => {
            if envelope.binding() != binding {
                Err(D::EFFECT_RECORD_RECEIVE_BINDING_MISMATCH)
            } else if after.is_some_and(|cursor| envelope.cursor() <= cursor) {
                Err(D::EFFECT_RECORD_RECEIVE_CURSOR_MISMATCH)
            } else {
                Ok(())
            }
        }
        (
            Some(EffectTerm::Peer(PeerEffectTerm::Acknowledge(request))),
            Ok(OutcomePayload::PeerAcknowledged(envelope)),
        ) => {
            if request == envelope {
                Ok(())
            } else {
                Err(D::EFFECT_RECORD_ACKNOWLEDGEMENT_MISMATCH)
            }
        }
        (
            Some(EffectTerm::Peer(PeerEffectTerm::Acknowledge(_) | PeerEffectTerm::Receive { .. })),
            Ok(_),
        )
        | (_, Ok(OutcomePayload::PeerEnvelope(_) | OutcomePayload::PeerAcknowledged(_))) => {
            Err(D::EFFECT_RECORD_RESULT_REQUEST_MISMATCH)
        }
        (_, Err(EffectFailure::PeerAcknowledgement(_)))
            if !matches!(term, Some(EffectTerm::Peer(PeerEffectTerm::Acknowledge(_)))) =>
        {
            Err(D::EFFECT_RECORD_RESULT_REQUEST_MISMATCH)
        }
        _ => Ok(()),
    }
}

impl EncodedOutcome {
    pub(crate) fn new(
        term: Option<&EffectTerm>,
        result: &Result<OutcomePayload, EffectFailure>,
        failure_progress: &[AgentProgressRecord],
    ) -> Result<Self, String> {
        validate_result(term, result).map_err(|detail| detail.code())?;
        let body = encode_outcome(result, failure_progress)
            .map_err(|error| format!("effect body encoding: {error:?}"))?;
        let term = term
            .map(try_encode_term)
            .transpose()
            .map_err(|error| format!("effect term encoding: {error:?}"))?
            .unwrap_or_default();

        Ok(Self { term, body })
    }
}

fn metadata_length(
    actor: usize,
    at_producer: usize,
    cause_producer: usize,
    effect_key: usize,
) -> Result<usize, String> {
    u16::try_from(at_producer).map_err(|_| "effect header producer exceeds u16")?;
    u32::try_from(actor).map_err(|_| "effect actor identity exceeds u32")?;
    u32::try_from(cause_producer).map_err(|_| "effect cause producer exceeds u32")?;
    u32::try_from(effect_key).map_err(|_| "effect key exceeds u32")?;
    [actor, at_producer, cause_producer, effect_key]
        .into_iter()
        .try_fold(146_usize, |size, length| {
            size.checked_add(length)
                .ok_or_else(|| "effect metadata length overflow".to_owned())
        })
}

pub(crate) fn check_record_lengths(
    actor: &NamedActorId,
    at_producer: &ActorId,
    cause: &Stamp<ActorId>,
    encoded: &EncodedOutcome,
    effect: &circular_runtime::EffectId,
) -> Result<(), String> {
    let identity = |actor: &ActorId| {
        ProductRecordCodec
            .producer(actor)
            .map_err(|error| format!("effect record identity encoding: {error:?}"))
    };
    let metadata = metadata_length(
        identity(&actor.as_actor_id())?.len(),
        identity(at_producer)?.len(),
        identity(cause.producer())?.len(),
        circular_runtime::EffectId::encode(effect)
            .map_err(|e| e.to_string())?
            .len(),
    )?;
    check_lengths(metadata, [encoded.term.len(), encoded.body.len()])
}

fn check_lengths(empty_record: usize, lengths: [usize; 2]) -> Result<(), String> {
    let mut total = empty_record
        .checked_add(2)
        .ok_or("effect record length overflow")?;
    for length in lengths {
        let field = length
            .checked_add(2)
            .ok_or("effect field length overflow")?;
        u32::try_from(field).map_err(|_| "effect field exceeds u32")?;
        total = total
            .checked_add(length)
            .ok_or("effect record length overflow")?;
    }
    u32::try_from(total).map_err(|_| "effect record exceeds u32")?;
    Ok(())
}

/// Construct both product writers' records with their original supplied coordinates.
#[allow(clippy::too_many_arguments)]
pub fn effect_outcome_record(
    run: StreamId,
    actor: &NamedActorId,
    at: Stamp<ActorId>,
    index: ArrivalIndex,
    effect: circular_runtime::EffectId,
    cause: &Stamp<ActorId>,
    term: Option<&EffectTerm>,
    result: &Result<OutcomePayload, EffectFailure>,
    failure_progress: &[AgentProgressRecord],
    observed_at: RecordedInstant,
) -> Result<Record<ProductStore>, String> {
    let encoded = EncodedOutcome::new(term, result, failure_progress)?;
    check_record_lengths(actor, at.producer(), cause, &encoded, &effect)?;
    Ok(Record::Boundary(BoundaryRecord::effect_outcome_arrival(
        actor.as_actor_id(),
        at,
        RecordOrigin::Stream,
        index,
        effect,
        EncodedPayload::new(PayloadVersionTag::FIRST, &encoded.term),
        EncodedPayload::new(PayloadVersionTag::FIRST, &encoded.body),
        Box::new([EventId::derive(run, cause.clone())]),
        observed_at,
    )))
}

/// Decoded body together with the borrowed original record; no synthesized inlet or stamp.
#[derive(Debug)]
pub struct RecordedEffectOutcome {
    pub record: Record<ProductStore>,
    pub actor: NamedActorId,
    pub effect: circular_runtime::EffectId,
    pub term: Option<EffectTerm>,
    pub result: Result<OutcomePayload, EffectFailure>,
    pub failure_progress: Vec<AgentProgressRecord>,
}

#[path = "effect_outcome_value.rs"]
mod value;
pub use value::effect_key_value;

impl RecordedEffectOutcome {
    pub fn body_value(&self) -> Result<Value, FailureDetail> {
        value::body(&self.result, &self.failure_progress)
    }

    pub fn approval(&self) -> Result<Option<RecordedApproval>, FailureDetail> {
        let ticket = match self.term.as_ref() {
            Some(
                EffectTerm::Http { ticket, .. }
                | EffectTerm::FileRead { ticket, .. }
                | EffectTerm::FileWrite { ticket, .. }
                | EffectTerm::Spawn { ticket, .. }
                | EffectTerm::Notify { ticket, .. }
                | EffectTerm::AgentInvoke { ticket, .. }
                | EffectTerm::HarnessSend { ticket, .. },
            ) => ticket.as_ref(),
            Some(EffectTerm::RequestApproval(_)) => {
                return match &self.result {
                    Ok(OutcomePayload::Approval(decision)) => {
                        Ok(Some(RecordedApproval::Decision {
                            item: self.effect.clone(),
                            decision: decision.clone(),
                        }))
                    }
                    Ok(_) => Err(FailureDetail::EFFECT_PROJECTION_APPROVAL_RESULT_MISMATCH),
                    Err(_) => Ok(None),
                };
            }
            _ => None,
        };
        Ok(ticket.cloned().map(RecordedApproval::Ticket))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RecordedApproval {
    Decision {
        item: circular_runtime::EffectId,
        decision: circular_runtime::ApprovalRequestOutcome,
    },
    Ticket(circular_runtime::ApprovalTicket),
}

#[derive(Debug)]
pub enum EffectOutcomeReadError {
    Body {
        detail: FailureDetail,
        message: String,
    },
    Record(FailureDetail),
}

impl EffectOutcomeReadError {
    pub fn detail(&self) -> FailureDetail {
        match self {
            Self::Body { detail, .. } | Self::Record(detail) => *detail,
        }
    }
}

impl std::fmt::Display for EffectOutcomeReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Body { message, .. } => f.write_str(message),
            Self::Record(detail) => f.write_str(detail.code()),
        }
    }
}

/// Validate before any replay actor or external executor is constructed.
pub fn read_effect_outcome(
    record: &Record<ProductStore>,
) -> Result<Option<RecordedEffectOutcome>, EffectOutcomeReadError> {
    use EffectOutcomeReadError::{Body, Record as InvalidRecord};
    let Record::Boundary(boundary) = record else {
        return Ok(None);
    };
    let BoundaryFact::Arrival {
        origin,
        causal_parents,
        ..
    } = boundary.fact()
    else {
        return Ok(None);
    };
    let ArrivalOrigin::EffectOutcome {
        effect,
        term,
        outcome,
    } = origin.as_ref()
    else {
        return Ok(None);
    };
    let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) = boundary.header().key() else {
        return Err(InvalidRecord(
            FailureDetail::EFFECT_RECORD_MISSING_ARRIVAL_IDENTITY,
        ));
    };
    let ActorId::Scoped {
        scope,
        local: LocalKey::Named(name),
    } = actor
    else {
        return Err(InvalidRecord(FailureDetail::EFFECT_RECORD_UNNAMED_ACTOR));
    };
    let actor = NamedActorId::new(scope.clone(), name.clone());
    if effect.actor() != &actor.as_actor_id() {
        return Err(InvalidRecord(
            FailureDetail::EFFECT_RECORD_EFFECT_ACTOR_MISMATCH,
        ));
    }
    if term.version_tag() != PayloadVersionTag::FIRST
        || outcome.version_tag() != PayloadVersionTag::FIRST
    {
        return Err(InvalidRecord(
            FailureDetail::EFFECT_RECORD_UNSUPPORTED_PAYLOAD_VERSION,
        ));
    }
    if causal_parents.len() != 1 {
        return Err(InvalidRecord(
            FailureDetail::EFFECT_RECORD_INVALID_CAUSAL_PARENT_COUNT,
        ));
    }
    let term = if term.body().is_empty() {
        None
    } else {
        Some(decode_term(term.body()).map_err(|error| Body {
            detail: FailureDetail::term_codec(&error),
            message: format!("effect term decoding: {error:?}"),
        })?)
    };
    let (result, failure_progress) = decode_outcome(outcome.body()).map_err(|error| Body {
        detail: FailureDetail::outcome_codec(&error),
        message: format!("effect body decoding: {error:?}"),
    })?;
    validate_result(term.as_ref(), &result).map_err(InvalidRecord)?;
    if let (
        Some(EffectTerm::AgentInvoke { invoke, .. }),
        Ok(OutcomePayload::AgentStepResult(result)),
    ) = (&term, &result)
    {
        if invoke.harness() != result.session().harness() {
            return Err(InvalidRecord(FailureDetail::EFFECT_RECORD_HARNESS_MISMATCH));
        }
    }
    Ok(Some(RecordedEffectOutcome {
        record: record.clone(),
        actor,
        effect: effect.clone(),
        term,
        result,
        failure_progress,
    }))
}

pub fn read_effect_outcomes<R: std::borrow::Borrow<Record<ProductStore>>>(
    records: impl IntoIterator<Item = R>,
) -> Result<Vec<RecordedEffectOutcome>, String> {
    let mut seen = BTreeSet::new();
    let mut outcomes = Vec::new();
    let mut indices = BTreeMap::<_, BTreeSet<_>>::new();
    for record in records {
        let record = record.borrow();
        if let Record::Boundary(boundary) = record {
            let BoundaryFact::Arrival { arrival_index, .. } = boundary.fact() else {
                continue;
            };
            let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) = boundary.header().key()
            else {
                return Err("arrival record has no identity".to_owned());
            };
            if !indices
                .entry(actor.clone())
                .or_default()
                .insert(*arrival_index)
            {
                return Err("duplicate arrival index in recorded input".to_owned());
            }
        }
        if let Some(outcome) = read_effect_outcome(record).map_err(|error| error.to_string())? {
            if !seen.insert((outcome.actor.clone(), outcome.effect.clone())) {
                return Err("duplicate effect outcome identity in recorded input".to_owned());
            }
            outcomes.push(outcome);
        }
    }
    for column in indices.values() {
        let base = column.first().map_or(0, |index| index.get());
        for (offset, index) in column.iter().enumerate() {
            let expected = u64::try_from(offset)
                .ok()
                .and_then(|offset| base.checked_add(offset))
                .ok_or("arrival index overflow")?;
            if index.get() != expected {
                return Err("recorded arrival column is not dense".to_owned());
            }
        }
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    fn test_effect(index: u64) -> circular_runtime::EffectId {
        circular_runtime::EffectId::from_components(
            actor().into(),
            vec![circular_plan::Generation::new(0)].into_boxed_slice(),
            circular_runtime::EffectOccasion::Poll(circular_core::Tick::new(5), 0),
            index,
        )
        .unwrap()
    }

    use super::*;
    use circular_core::{RevisionEpochId, Sequence, Tick};
    use circular_plan::{Name, ScopeId};

    fn actor() -> NamedActorId {
        NamedActorId::new(ScopeId::root(), Name::from_normalized("sink"))
    }
    fn stamp(tick: u64, sequence: u64) -> Stamp<ActorId> {
        Stamp::from_event_producer(
            Tick::new(tick),
            actor(),
            Sequence::new(sequence).unwrap(),
            RevisionEpochId::new(1),
        )
    }

    fn record(
        index: u64,
        effect: circular_runtime::EffectId,
        result: &Result<OutcomePayload, EffectFailure>,
    ) -> Record<ProductStore> {
        effect_outcome_record(
            StreamId::new(31),
            &actor(),
            stamp(20 - index, index),
            ArrivalIndex::new(index),
            effect,
            &stamp(12, 0),
            None,
            result,
            &[],
            RecordedInstant::from_millis(19),
        )
        .unwrap()
    }
    fn fields(
        record: &mut Record<ProductStore>,
        mutate: impl FnOnce(&mut EncodedPayload, &mut EncodedPayload),
    ) {
        let Record::Boundary(boundary) = record else {
            panic!()
        };
        let ClassKey::Boundary(BoundaryKey::Arrival { actor, .. }) = boundary.header().key() else {
            panic!()
        };
        let BoundaryFact::Arrival {
            origin,
            arrival_index,
            causal_parents,
            observed_at,
            ..
        } = boundary.fact()
        else {
            panic!("fixture requires an Arrival record");
        };
        let ArrivalOrigin::EffectOutcome {
            effect,
            term,
            outcome,
        } = origin.as_ref()
        else {
            panic!()
        };
        let (mut term, mut outcome) = (term.clone(), outcome.clone());
        mutate(&mut term, &mut outcome);
        *record = Record::Boundary(BoundaryRecord::effect_outcome_arrival(
            actor.clone(),
            boundary.header().at().clone(),
            boundary.header().origin().clone(),
            *arrival_index,
            effect.clone(),
            term,
            outcome,
            causal_parents.clone(),
            *observed_at,
        ));
    }

    #[test]
    fn reader_rejects_unknown_versions_truncation_and_trailing() {
        let original = record(0, test_effect(41), &Err(EffectFailure::EndpointGone));
        for position in 0..2 {
            let mut invalid = original.clone();
            fields(&mut invalid, |term, body| {
                let field = if position == 0 { term } else { body };
                *field = EncodedPayload::new(PayloadVersionTag::new(2).unwrap(), field.body());
            });
            assert_eq!(
                read_effect_outcome(&invalid).unwrap_err().detail().code(),
                "effect_record.unsupported_payload_version"
            );
        }
        for bytes in [
            &[][..],
            &[1][..],
            &[1, 2][..],
            &[1, 2, 5, 0][..],
            &[2, 2, 5][..],
            &[1, 3, 5][..],
        ] {
            let mut invalid = original.clone();
            fields(&mut invalid, |_, body| {
                *body = EncodedPayload::new(PayloadVersionTag::FIRST, bytes)
            });
            assert!(
                read_effect_outcome(&invalid)
                    .unwrap_err()
                    .to_string()
                    .contains("body decoding")
            );
        }
        let mut invalid_term = original.clone();
        fields(&mut invalid_term, |term, _| {
            *term = EncodedPayload::new(PayloadVersionTag::FIRST, &[1, 5])
        });
        assert!(
            read_effect_outcome(&invalid_term)
                .unwrap_err()
                .to_string()
                .contains("term decoding")
        );
    }

    #[test]
    fn reader_compares_agent_session_to_recorded_request_harness() {
        use circular_runtime::{
            AgentHarnessName, AgentInvokeSpec, AgentPayload, AgentSessionId, AgentStepNext,
            AgentStepRequest, AgentStepResult,
        };
        let request_harness = AgentHarnessName::try_from_normalized("requested").unwrap();
        let result_harness = AgentHarnessName::try_from_normalized("returned").unwrap();
        let term = EffectTerm::AgentInvoke {
            ticket: None,
            invoke: AgentInvokeSpec::try_new(
                request_harness,
                None,
                AgentStepRequest::user_turn(AgentPayload::new(&b"turn"[..])),
            )
            .unwrap(),
        };
        let result = Ok(OutcomePayload::AgentStepResult(
            AgentStepResult::try_new(
                &result_harness,
                AgentSessionId::new(result_harness.clone(), &b"session"[..]),
                Vec::new(),
                AgentStepNext::Final {
                    output: AgentPayload::new(&b"result"[..]),
                    metadata: AgentPayload::new(&b"memory"[..]),
                },
            )
            .unwrap(),
        ));
        let record = effect_outcome_record(
            StreamId::new(31),
            &actor(),
            stamp(20, 0),
            ArrivalIndex::FIRST,
            test_effect(41),
            &stamp(12, 0),
            Some(&term),
            &result,
            &[],
            RecordedInstant::from_millis(19),
        )
        .unwrap();
        assert_eq!(
            read_effect_outcome(&record).unwrap_err().detail().code(),
            "effect_record.harness_mismatch"
        );
    }

    #[test]
    fn system_header_lengths_and_public_plan_rejection_match_the_record_codec() {
        let producer = ActorId::System(circular_plan::SystemActor::Pipeline);
        let carrier = circular_store::record_actor_value(&producer).unwrap();
        assert!(circular_protocol::scope_identity::decode_plan_actor_key(carrier).is_err());
        let user = NamedActorId::new(ScopeId::root(), Name::from_normalized("effect-outcomes"));
        let named_carrier = circular_store::actor_value(&user.as_actor_id()).unwrap();
        assert!(circular_protocol::scope_identity::decode_plan_actor_key(named_carrier).is_ok());
        let at = Stamp::from_system_record_producer_at(
            circular_core::Hlc::from_physical(Tick::new(13)),
            circular_plan::ActorId::System(circular_plan::SystemActor::Pipeline),
            Sequence::new(1).unwrap(),
            RevisionEpochId::new(1),
        )
        .unwrap();
        let cause = stamp(12, 0);
        let result = Err(EffectFailure::EndpointGone);
        let encoded = EncodedOutcome::new(None, &result, &[]).unwrap();
        check_record_lengths(&actor(), &producer, &cause, &encoded, &test_effect(41)).unwrap();
        assert_eq!(metadata_length(37, 9, 37, 97).unwrap(), 326);
        let record = effect_outcome_record(
            StreamId::new(31),
            &actor(),
            at,
            ArrivalIndex::FIRST,
            test_effect(41),
            &cause,
            None,
            &result,
            &[],
            RecordedInstant::from_millis(19),
        )
        .unwrap();
        let bytes = circular_store::encode_record(&record, &ProductRecordCodec).unwrap();
        assert_eq!(bytes.len(), 333);
        assert!(circular_store::reencodes_identically(&record));
        assert_eq!(
            read_effect_outcome(&record).unwrap().unwrap().result,
            result
        );
    }

    #[test]
    fn metadata_lengths_match_independent_record_literal_and_distinct_prefix_widths() {
        assert_eq!(metadata_length(37, 37, 37, 97).unwrap(), 354);
        assert_eq!(354 + 46 + 7, 407);
        assert_eq!(metadata_length(39, 42, 43, 99).unwrap(), 369);
        assert_eq!(metadata_length(37, 65_535, 37, 97).unwrap(), 65_852);
        assert!(metadata_length(37, 65_536, 37, 97).is_err());
        assert_eq!(metadata_length(37, 37, 65_536, 97).unwrap(), 65_853);
        assert!(metadata_length(usize::MAX, 37, 37, 97).is_err());
        let max = u32::MAX as usize;
        assert!(check_lengths(354, [46, max - 402]).is_ok());
        assert!(check_lengths(354, [46, max - 401]).is_err());
    }

    #[test]
    fn actual_identity_codec_keeps_header_u16_and_cause_u32_limits_separate() {
        let named =
            |length| NamedActorId::new(ScopeId::root(), Name::from_normalized("n".repeat(length)));
        let at = |producer| {
            Stamp::from_event_producer(
                Tick::new(20),
                producer,
                Sequence::new(0).unwrap(),
                RevisionEpochId::new(1),
            )
        };
        let result = Err(EffectFailure::EndpointGone);
        let valid = effect_outcome_record(
            StreamId::new(31),
            &actor(),
            at(named(65_502)),
            ArrivalIndex::FIRST,
            test_effect(41),
            &stamp(12, 0),
            None,
            &result,
            &[],
            RecordedInstant::from_millis(19),
        )
        .unwrap();
        assert_eq!(
            circular_store::encode_record(&valid, &ProductRecordCodec)
                .unwrap()
                .len(),
            65_859
        );
        assert!(
            effect_outcome_record(
                StreamId::new(31),
                &actor(),
                at(named(65_503)),
                ArrivalIndex::FIRST,
                test_effect(41),
                &stamp(12, 0),
                None,
                &result,
                &[],
                RecordedInstant::from_millis(19)
            )
            .unwrap_err()
            .contains("u16")
        );
        let valid_cause = effect_outcome_record(
            StreamId::new(31),
            &actor(),
            stamp(20, 0),
            ArrivalIndex::FIRST,
            test_effect(41),
            &at(named(65_503)),
            None,
            &result,
            &[],
            RecordedInstant::from_millis(19),
        )
        .unwrap();
        assert_eq!(
            circular_store::encode_record(&valid_cause, &ProductRecordCodec)
                .unwrap()
                .len(),
            65_860
        );
    }

    #[test]
    fn checked_envelopes_include_payload_prefixes_and_combined_record_size() {
        let max = u32::MAX as usize;
        assert!(check_lengths(100, [max - 102, 0]).is_ok());
        assert!(check_lengths(100, [max - 101, 0]).is_err());
        assert!(check_lengths(0, [max - 1, 0]).is_err());
        assert!(check_lengths(100, [max / 2, max / 2]).is_err());
        assert!(check_lengths(100, [usize::MAX, 0]).is_err());
        assert!(check_lengths(usize::MAX, [0, 0]).is_err());
    }

    #[test]
    fn opaque_body_has_no_new_one_megabyte_ceiling() {
        let result = Ok(OutcomePayload::FileBytes(
            vec![255; 1024 * 1024 + 1].into_boxed_slice(),
        ));
        let record = record(0, test_effect(41), &result);
        assert_eq!(
            read_effect_outcome(&record).unwrap().unwrap().result,
            result
        );
    }
}

/// The strict lookup domain is exactly one recorded (run, actor) column.
/// Runtime owns key + term comparison and duplicate rejection; no scan-by-order fallback.
pub fn read_effect_log(
    records: &[Record<ProductStore>],
    actor: &NamedActorId,
) -> Result<circular_runtime::OutcomeLog<circular_runtime::EffectId, Option<EffectTerm>>, String> {
    let mut column = Vec::new();
    for recorded in read_effect_outcomes(records)? {
        if &recorded.actor != actor {
            continue;
        }
        let Record::Boundary(boundary) = recorded.record else {
            unreachable!()
        };
        let BoundaryFact::Arrival { arrival_index, .. } = boundary.fact() else {
            continue;
        };
        column.push((
            *arrival_index,
            circular_runtime::LoggedOutcome::new(
                recorded.term,
                circular_runtime::EffectOutcome::new(recorded.effect, recorded.result)
                    .with_failure_progress(recorded.failure_progress),
            ),
        ));
    }
    circular_runtime::OutcomeLog::try_new(actor.as_actor_id(), column)
        .map_err(|error| format!("strict effect column: {error:?}"))
}
