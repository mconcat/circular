
use crate::record::{
    ArrivalOrigin, BoundaryFact, Class, ClassKey, ObservationBucket, ObservationFact, Record,
    RecordOrigin, StoreSchema,
};
use circular_core::{
    ArrivalIndex, BigEndian, ByteReadError, ByteReader, RecordedInstant, RevisionEpochId, Stamp,
};
use std::fmt;

pub const RECORD_VERSION: u8 = circular_core::compatibility::RECORD_FORMAT_VERSION;

pub const CLASS_BOUNDARY: u8 = 1;
pub(crate) const CLASS_STRUCTURE: u8 = 2;
pub(crate) const CLASS_DISPLAY: u8 = 4;
pub const CLASS_OBSERVATION: u8 = 5;
pub const APPROVAL_OPENING_POSITION: u8 = 6;

pub(crate) const ORIGIN_ACTOR: u8 = 1;
pub(crate) const ORIGIN_STREAM: u8 = 2;

pub(crate) const POSITION_STAMPED: u8 = 0;

pub const ARRIVAL_KEY_TAG: u8 = 1;
pub(crate) const SCHEDULE_RESERVATION_KEY_TAG: u8 = 3;
pub(crate) const ADMISSION_KEY_TAG: u8 = 4;
pub(crate) const EMISSION_BODY_KEY_TAG: u8 = 5;
pub(crate) const MANIFEST_KEY_TAG: u8 = 1;
pub(crate) const DISPLAY_KEY_TAG: u8 = 1;
pub const STREAM_ITEM_KEY_TAG: u8 = 1;
pub(crate) const GLOBAL_ITEM_KEY_TAG: u8 = 2;

pub(crate) const EDGE_DELIVERY_ORIGIN_TAG: u8 = 1;
pub(crate) const TIMER_FIRE_ORIGIN_TAG: u8 = 2;
pub const EFFECT_OUTCOME_ORIGIN_TAG: u8 = 3;
pub(crate) const EXTERNAL_INJECT_ORIGIN_TAG: u8 = 4;
pub const CAPABILITY_ORIGIN_TAG: u8 = 5;

const fn class_tag(class: Class) -> u8 {
    match class {
        Class::Boundary => CLASS_BOUNDARY,
        Class::Structure => CLASS_STRUCTURE,
        Class::Display => CLASS_DISPLAY,
        Class::Observation => CLASS_OBSERVATION,
    }
}

const fn class_of_tag(tag: u8) -> Option<Class> {
    match tag {
        CLASS_BOUNDARY => Some(Class::Boundary),
        CLASS_STRUCTURE => Some(Class::Structure),
        CLASS_DISPLAY => Some(Class::Display),
        CLASS_OBSERVATION => Some(Class::Observation),
        _ => None,
    }
}

pub(crate) const fn class_key_tag<S: StoreSchema>(key: &ClassKey<S>) -> u8 {
    match key {
        ClassKey::Boundary(inner) => match inner {
            crate::record::BoundaryKey::Arrival { .. } => ARRIVAL_KEY_TAG,
            crate::record::BoundaryKey::ScheduleReservation { .. } => SCHEDULE_RESERVATION_KEY_TAG,
            crate::record::BoundaryKey::Admission { .. } => ADMISSION_KEY_TAG,
            crate::record::BoundaryKey::EmissionBody { .. } => EMISSION_BODY_KEY_TAG,
        },
        ClassKey::Structure(inner) => match inner {
            crate::record::StructureKey::Manifest => MANIFEST_KEY_TAG,
        },
        ClassKey::Display { .. } => DISPLAY_KEY_TAG,
        ClassKey::Observation(inner) => match inner {
            crate::record::ObservationKey::StreamItem(..) => STREAM_ITEM_KEY_TAG,
            crate::record::ObservationKey::GlobalItem(..) => GLOBAL_ITEM_KEY_TAG,
        },
    }
}

pub trait RecordIdentityCodec<S: StoreSchema> {
    fn producer(&self, producer: &S::Producer) -> Result<Vec<u8>>;
    fn origin_body(&self, origin: &RecordOrigin<S>) -> Result<Vec<u8>>;
    fn class_key_body(&self, key: &ClassKey<S>) -> Result<Vec<u8>>;
    fn payload(&self, record: &Record<S>) -> Result<Vec<u8>>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecordCodecError {
    Truncated,
    UnknownVersion(u8),
    UnknownClass(u8),
    UnknownArrivalOrigin(u8),
    UnknownObservationFact(u8),
    OriginFactMismatch,
    UnknownOrigin(u8),
    InvalidPositionTag(u8),
    LengthOutOfRange,
    LengthMismatch,
    Identity(crate::product_identity::ProductIdentityError),
}

impl fmt::Display for RecordCodecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => {
                formatter.write_str("record bytes ended before the field was complete")
            }
            Self::UnknownVersion(version) => {
                write!(formatter, "unknown stored batch version {version}")
            }
            Self::UnknownClass(tag) => write!(formatter, "unknown record class tag {tag}"),
            Self::UnknownOrigin(tag) => write!(formatter, "unknown attribution tag {tag}"),
            Self::UnknownArrivalOrigin(tag) => {
                write!(formatter, "unknown arrival source tag {tag}")
            }
            Self::UnknownObservationFact(tag) => {
                write!(formatter, "unknown observed fact tag {tag}")
            }
            Self::OriginFactMismatch => {
                formatter.write_str("record origin arm does not match its observed fact arm")
            }
            Self::Identity(source) => {
                write!(formatter, "cannot encode identity as bytes: {source}")
            }
            Self::InvalidPositionTag(byte) => {
                write!(formatter, "unknown record position tag: {byte:#04x}")
            }
            Self::LengthOutOfRange => formatter.write_str("declared length exceeds the boundary"),
            Self::LengthMismatch => {
                formatter.write_str("declared length differs from the consumed byte count")
            }
        }
    }
}

impl std::error::Error for RecordCodecError {}

type Result<T> = std::result::Result<T, RecordCodecError>;

type RecordReader<'bytes> = ByteReader<'bytes, BigEndian>;

impl From<ByteReadError> for RecordCodecError {
    fn from(error: ByteReadError) -> Self {
        match error {
            ByteReadError::Truncated => Self::Truncated,
            ByteReadError::LengthOverflow => Self::LengthOutOfRange,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnvelopeOrigin<'bytes> {
    Stamped {
        l: u64,
        c: u64,
        producer: &'bytes [u8],
        sequence: u64,
        revision: RevisionEpochId,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordEnvelope<'bytes> {
    pub version: u8,
    pub class: Class,
    pub origin: EnvelopeOrigin<'bytes>,
    pub attribution_tag: u8,
    pub attribution_body: &'bytes [u8],
    pub class_key_tag: u8,
    pub arrival_origin_tag: Option<u8>,
    pub arrival_index: Option<ArrivalIndex>,
    pub observation_fact_tag: Option<u8>,
    pub observation_bucket: Option<ObservationBucket>,
    pub observed_at: Option<RecordedInstant>,
    pub class_key_body: &'bytes [u8],
    pub payload: &'bytes [u8],
    pub total_len: usize,
}

pub fn encode_record<S, C>(record: &Record<S>, codec: &C) -> Result<Vec<u8>>
where
    S: StoreSchema,
    C: RecordIdentityCodec<S>,
{
    let header = record.header();
    let mut body = Vec::new();

    body.push(class_tag(header.class()));

    body.push(POSITION_STAMPED);
    encode_stamp(&mut body, header.at(), codec)?;

    body.push(match header.origin() {
        RecordOrigin::Actor(_) => ORIGIN_ACTOR,
        RecordOrigin::Stream => ORIGIN_STREAM,
    });
    push_len_prefixed(&mut body, &codec.origin_body(header.origin())?)?;

    let key_tag = class_key_tag(header.key());
    body.push(key_tag);
    if let ClassKey::Boundary(
        crate::record::BoundaryKey::Arrival { origin, .. }
        | crate::record::BoundaryKey::Admission { origin, .. },
    ) = header.key()
    {
        body.push(arrival_key_tag(origin));
    }
    if let Record::Observation(observation) = record {
        body.push(observation_fact_tag(observation.fact()));
    }
    push_len_prefixed(&mut body, &codec.class_key_body(header.key())?)?;

    if let ClassKey::Observation(key) = header.key() {
        body.extend_from_slice(&key.bucket().millis().to_be_bytes());
    }

    if let Some(BoundaryFact::Arrival { arrival_index, .. }) = arrival_fact(record) {
        body.extend_from_slice(&arrival_index.get().to_be_bytes());
    }

    if let Some(
        BoundaryFact::Arrival { observed_at, .. } | BoundaryFact::Admission { observed_at, .. },
    ) = arrival_fact(record)
    {
        body.extend_from_slice(&observed_at.millis().to_be_bytes());
    }

    push_len_prefixed(&mut body, &codec.payload(record)?)?;

    let mut output = Vec::with_capacity(body.len() + 5);
    output.push(RECORD_VERSION);
    let length = u32::try_from(body.len()).map_err(|_| RecordCodecError::LengthOutOfRange)?;
    output.extend_from_slice(&length.to_be_bytes());
    output.extend_from_slice(&body);
    Ok(output)
}

pub(crate) const fn arrival_origin_tag<S: StoreSchema>(origin: &ArrivalOrigin<S>) -> u8 {
    match origin {
        ArrivalOrigin::EdgeDelivery { .. } => EDGE_DELIVERY_ORIGIN_TAG,
        ArrivalOrigin::TimerFire { .. } => TIMER_FIRE_ORIGIN_TAG,
        ArrivalOrigin::EffectOutcome { .. } => EFFECT_OUTCOME_ORIGIN_TAG,
        ArrivalOrigin::ExternalInject { .. } => EXTERNAL_INJECT_ORIGIN_TAG,
        ArrivalOrigin::Capability { .. } => CAPABILITY_ORIGIN_TAG,
    }
}

pub(crate) const fn arrival_key_tag<S: StoreSchema>(origin: &crate::record::ArrivalKey<S>) -> u8 {
    match origin {
        crate::record::ArrivalKey::EdgeDelivery { .. } => EDGE_DELIVERY_ORIGIN_TAG,
        crate::record::ArrivalKey::TimerFire { .. } => TIMER_FIRE_ORIGIN_TAG,
        crate::record::ArrivalKey::EffectOutcome { .. } => EFFECT_OUTCOME_ORIGIN_TAG,
        crate::record::ArrivalKey::ExternalInject { .. } => EXTERNAL_INJECT_ORIGIN_TAG,
        crate::record::ArrivalKey::Capability { .. } => CAPABILITY_ORIGIN_TAG,
    }
}

#[must_use]
pub const fn observation_fact_tag<S: StoreSchema>(fact: &ObservationFact<S>) -> u8 {
    match fact {
        ObservationFact::Lifecycle(_) => LIFECYCLE_FACT_TAG,
        ObservationFact::Diagnostic(_) => DIAGNOSTIC_FACT_TAG,
        ObservationFact::Accounting(_) => ACCOUNTING_FACT_TAG,
        ObservationFact::DeadLetter(_) => DEAD_LETTER_FACT_TAG,
        ObservationFact::ReplaySessionTransition(_) => REPLAY_SESSION_FACT_TAG,
        ObservationFact::Restart(_) => RESTART_FACT_TAG,
    }
}

pub const LIFECYCLE_FACT_TAG: u8 = 1;
pub const DIAGNOSTIC_FACT_TAG: u8 = 2;
pub const ACCOUNTING_FACT_TAG: u8 = 3;
pub const DEAD_LETTER_FACT_TAG: u8 = 4;
pub const REPLAY_SESSION_FACT_TAG: u8 = 6;
pub const RESTART_FACT_TAG: u8 = 7;

fn arrival_fact<S: StoreSchema>(record: &Record<S>) -> Option<&BoundaryFact<S>> {
    match record {
        Record::Boundary(boundary) => Some(boundary.fact()),
        _ => None,
    }
}

fn encode_stamp<S, C>(output: &mut Vec<u8>, stamp: &Stamp<S::Producer>, codec: &C) -> Result<()>
where
    S: StoreSchema,
    C: RecordIdentityCodec<S>,
{
    let producer = codec.producer(stamp.producer())?;
    let length = u16::try_from(producer.len()).map_err(|_| RecordCodecError::LengthOutOfRange)?;
    output.extend_from_slice(&stamp.hlc().l().get().to_be_bytes());
    output.extend_from_slice(&stamp.hlc().c().get().to_be_bytes());
    output.extend_from_slice(&length.to_be_bytes());
    output.extend_from_slice(&producer);
    output.extend_from_slice(&stamp.sequence().get().to_be_bytes());
    output.extend_from_slice(&stamp.revision().get().to_be_bytes());
    Ok(())
}

fn push_len_prefixed(output: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    let length = u32::try_from(bytes.len()).map_err(|_| RecordCodecError::LengthOutOfRange)?;
    output.extend_from_slice(&length.to_be_bytes());
    output.extend_from_slice(bytes);
    Ok(())
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OpaqueWitness(Box<[u8]>);

impl OpaqueWitness {
    pub fn for_record_ref<S, C>(class: Class, key: &ClassKey<S>, codec: &C) -> Result<Self>
    where
        S: StoreSchema,
        C: RecordIdentityCodec<S>,
    {
        let body = codec.class_key_body(key)?;
        let mut bytes = Vec::with_capacity(2 + body.len());
        bytes.push(class_tag(class));
        bytes.push(class_key_tag(key));
        bytes.extend_from_slice(&body);
        Ok(Self(bytes.into_boxed_slice()))
    }

    #[must_use]
    pub fn for_envelope(envelope: &RecordEnvelope<'_>) -> Self {
        let mut bytes = Vec::with_capacity(2 + envelope.class_key_body.len());
        bytes.push(class_tag(envelope.class));
        bytes.push(envelope.class_key_tag);
        bytes.extend_from_slice(envelope.class_key_body);
        Self(bytes.into_boxed_slice())
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 2 {
            return Err(RecordCodecError::Truncated);
        }
        if class_of_tag(bytes[0]).is_none() {
            return Err(RecordCodecError::UnknownClass(bytes[0]));
        }
        Ok(Self(bytes.to_vec().into_boxed_slice()))
    }

    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    #[must_use]
    pub fn class(&self) -> Class {
        class_of_tag(self.0[0]).expect("the construction path checks the class tag")
    }
}

pub fn decode_envelope(bytes: &[u8]) -> Result<RecordEnvelope<'_>> {
    let mut reader = RecordReader::new(bytes);
    let version = reader.byte()?;
    if version != RECORD_VERSION {
        return Err(RecordCodecError::UnknownVersion(version));
    }
    let declared = reader.u32()? as usize;
    let body = reader.take(declared)?;
    let total_len = 5 + declared;

    let mut body_reader = RecordReader::new(body);
    let class =
        class_of_tag(body_reader.byte()?).ok_or_else(|| RecordCodecError::UnknownClass(body[0]))?;

    let position_tag = body_reader.byte()?;
    let origin = match position_tag {
        POSITION_STAMPED => decode_stamped(&mut body_reader)?,
        other => return Err(RecordCodecError::InvalidPositionTag(other)),
    };

    let attribution_tag = body_reader.byte()?;
    if attribution_tag != ORIGIN_ACTOR && attribution_tag != ORIGIN_STREAM {
        return Err(RecordCodecError::UnknownOrigin(attribution_tag));
    }
    let attribution_body = body_reader.len_prefixed()?;

    let class_key_tag = body_reader.byte()?;
    let arrival_origin = if class == Class::Boundary
        && (class_key_tag == ARRIVAL_KEY_TAG || class_key_tag == ADMISSION_KEY_TAG)
    {
        let tag = body_reader.byte()?;
        if !matches!(
            tag,
            EDGE_DELIVERY_ORIGIN_TAG
                | TIMER_FIRE_ORIGIN_TAG
                | EFFECT_OUTCOME_ORIGIN_TAG
                | EXTERNAL_INJECT_ORIGIN_TAG
                | CAPABILITY_ORIGIN_TAG
        ) {
            return Err(RecordCodecError::UnknownArrivalOrigin(tag));
        }
        Some(tag)
    } else {
        None
    };
    let observation_fact = if class == Class::Observation {
        let tag = body_reader.byte()?;
        if !matches!(
            tag,
            LIFECYCLE_FACT_TAG
                | DIAGNOSTIC_FACT_TAG
                | ACCOUNTING_FACT_TAG
                | DEAD_LETTER_FACT_TAG
                | REPLAY_SESSION_FACT_TAG
                | RESTART_FACT_TAG
        ) {
            return Err(RecordCodecError::UnknownObservationFact(tag));
        }
        Some(tag)
    } else {
        None
    };
    let class_key_body = body_reader.len_prefixed()?;

    let observation_bucket = if class == Class::Observation {
        Some(ObservationBucket::from_millis(body_reader.u64()?))
    } else {
        None
    };

    let arrival_index = if arrival_origin.is_some() && class_key_tag == ARRIVAL_KEY_TAG {
        Some(ArrivalIndex::new(body_reader.u64()?))
    } else {
        None
    };

    let observed_at = if arrival_origin.is_some() {
        Some(RecordedInstant::from_millis(body_reader.u64()?))
    } else {
        None
    };

    let payload = body_reader.len_prefixed()?;

    if !body_reader.finished() {
        return Err(RecordCodecError::LengthMismatch);
    }

    Ok(RecordEnvelope {
        version,
        class,
        origin,
        attribution_tag,
        attribution_body,
        class_key_tag,
        arrival_origin_tag: arrival_origin,
        arrival_index,
        observation_fact_tag: observation_fact,
        observation_bucket,
        observed_at,
        class_key_body,
        payload,
        total_len,
    })
}

fn decode_stamped<'bytes>(reader: &mut RecordReader<'bytes>) -> Result<EnvelopeOrigin<'bytes>> {
    let l = reader.u64()?;
    let c = reader.u64()?;
    let producer_len = reader.u16()? as usize;
    let producer = reader.take(producer_len)?;
    let sequence = reader.u64()?;
    let revision = RevisionEpochId::new(reader.u64()?);
    Ok(EnvelopeOrigin::Stamped {
        l,
        c,
        producer,
        sequence,
        revision,
    })
}

pub fn decode_many(bytes: &[u8]) -> Result<Vec<RecordEnvelope<'_>>> {
    let mut envelopes = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let envelope = decode_envelope(&bytes[at..])?;
        at += envelope.total_len;
        envelopes.push(envelope);
    }
    Ok(envelopes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::ManifestSchema;
    use circular_core::{EncodedPayload, PayloadVersionTag, Sequence};

    #[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
    struct Id(u64);

    impl circular_core::StreamIdentity for Id {}

    impl circular_core::ProducerIdentity for Id {
        type EventProducer = Self;
        fn from_event_producer(producer: Self) -> Self {
            producer
        }
    }

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    struct TestSchema;

    macro_rules! u64_types {
        ($($name:ident),* $(,)?) => { $(type $name = Id;)* };
    }

    impl ManifestSchema for TestSchema {
        u64_types!(
            Stream,
            Producer,
            Placement,
            Failure,
            Versions,
            RevisionId,
            Creation,
            ScopeId,
            GrantSet,
            InputValue,
            CadencePolicy,
            TickOrigin,
        );
    }

    impl StoreSchema for TestSchema {
        type CapabilitySender = Id;
        type CapabilityQuestion = Id;
        type CapabilityRight = bool;
        fn capability_is_answer(right: &bool) -> bool {
            *right
        }
        u64_types!(
            Incarnation,
            ActorId,
            EdgeId,
            EffectId,
            TimerId,
            DisplayKey,
            ObservationKindKey,
            ObservationIdentityKey,
            ExternalOrigin,
            EffectTerm,
            EffectOutcome,
            DisplayPayload,
            ObservationPayload,
        );
    }

    struct BigEndianCodec;

    impl RecordIdentityCodec<TestSchema> for BigEndianCodec {
        fn producer(&self, producer: &Id) -> Result<Vec<u8>> {
            Ok(producer.0.to_be_bytes().to_vec())
        }
        fn origin_body(&self, origin: &RecordOrigin<TestSchema>) -> Result<Vec<u8>> {
            Ok(match origin {
                RecordOrigin::Actor(incarnation) => incarnation.0.to_be_bytes().to_vec(),
                RecordOrigin::Stream => Vec::new(),
            })
        }
        fn class_key_body(&self, _key: &ClassKey<TestSchema>) -> Result<Vec<u8>> {
            Ok(Vec::new())
        }
        fn payload(&self, _record: &Record<TestSchema>) -> Result<Vec<u8>> {
            Ok(EncodedPayload::new(PayloadVersionTag::FIRST, b"body")
                .as_bytes()
                .to_vec())
        }
    }

    fn stamp(producer: u64, sequence: u64) -> circular_core::Stamp<Id> {
        circular_core::Stamp::from_event_producer(
            circular_core::Tick::new(0),
            Id(producer),
            Sequence::new(sequence).expect("fixture sequence"),
            circular_core::RevisionEpochId::new(1),
        )
    }

    fn boundary_record() -> Record<TestSchema> {
        Record::Boundary(crate::record::BoundaryRecord::arrival(
            Id(42),
            circular_core::Stamp::from_event_producer_at(
                circular_core::Hlc::new(
                    circular_core::Tick::new(13),
                    circular_core::LogicalCounter::new(17),
                ),
                Id(3),
                Sequence::new(11).unwrap(),
                circular_core::RevisionEpochId::new(1),
            ),
            RecordOrigin::Actor(Id(42)),
            ArrivalOrigin::TimerFire { timer: Id(5) },
            crate::ArrivalBody::Owned(EncodedPayload::new(PayloadVersionTag::FIRST, b"body")),
            ArrivalIndex::new(6),
            Box::new([]),
            RecordedInstant::from_millis(9),
            None,
        ))
    }

    fn display_record() -> Record<TestSchema> {
        Record::Display(crate::record::DisplayRecord::new(
            stamp(3, 11),
            RecordOrigin::Actor(Id(42)),
            Id(5),
            Id(9),
        ))
    }

    fn arrival_record(origin: ArrivalOrigin<TestSchema>) -> Record<TestSchema> {
        Record::Boundary(crate::record::BoundaryRecord::arrival(
            Id(42),
            stamp(42, 3),
            RecordOrigin::Actor(Id(42)),
            origin,
            crate::ArrivalBody::Owned(EncodedPayload::new(PayloadVersionTag::FIRST, b"arrived")),
            ArrivalIndex::new(6),
            Box::new([]),
            RecordedInstant::from_millis(1_234),
            None,
        ))
    }

    #[test]
    fn a_record_that_is_not_an_arrival_carries_neither_slot() {
        let bytes = encode_record(&display_record(), &BigEndianCodec).expect("encode");
        let envelope = decode_envelope(&bytes).expect("decode");
        assert_eq!(envelope.arrival_origin_tag, None);
        assert_eq!(envelope.observed_at, None);
    }

    #[test]
    fn a_reserved_or_unassigned_arrival_tag_is_refused() {
        let record = arrival_record(ArrivalOrigin::TimerFire { timer: Id(77) });
        let good = encode_record(&record, &BigEndianCodec).expect("encode");
        let tag_at = 5 + 1 + 1 + (8 + 8 + 2 + 8 + 8 + 8) + (1 + 4 + 8) + 1;
        for bad in [0_u8, 6, 255] {
            let mut broken = good.clone();
            broken[tag_at] = bad;
            assert!(
                matches!(
                    decode_envelope(&broken),
                    Err(RecordCodecError::UnknownArrivalOrigin(_) | RecordCodecError::Truncated)
                ),
                "tag {bad} passed"
            );
        }
    }

    #[test]
    fn all_class_key_variants_take_a_distinct_tag_in_their_class() {
        use crate::record::{
            DisplayRecord, ObservationBucket, ObservationItemKey, ObservationRecord,
        };

        let by = || RecordOrigin::Stream;
        let bucket = ObservationBucket::from_millis(60_000);
        let item = || ObservationItemKey::new(Id(1), Id(2));

        let records = [
            arrival_record(ArrivalOrigin::TimerFire { timer: Id(77) }),
            Record::Boundary(crate::BoundaryRecord::schedule_reservation(
                Id(8),
                stamp(3, 11),
                by(),
                circular_core::EncodedPayload::new(circular_core::PayloadVersionTag::FIRST, &[]),
            )),
            Record::Display(DisplayRecord::new(stamp(3, 11), by(), Id(42), Id(9))),
            Record::Observation(ObservationRecord::accounting(
                stamp(3, 11),
                bucket,
                by(),
                item(),
                Id(9),
            )),
            Record::Observation(ObservationRecord::global_accounting(
                stamp(3, 11),
                bucket,
                by(),
                item(),
                Id(9),
            )),
        ];

        let mut seen = Vec::new();
        for record in &records {
            let bytes = encode_record(record, &BigEndianCodec).expect("encode");
            let envelope = decode_envelope(&bytes).expect("decode");
            let pair = (envelope.class, envelope.class_key_tag);
            assert_eq!(
                record.header().key().arm(),
                pair,
                "the value and its encoded bytes must identify the same variant"
            );
            assert_ne!(envelope.class_key_tag, 0, "no variant has tag zero");
            assert!(
                !seen.contains(&pair),
                "each variant needs a distinct (class, tag) pair, got {pair:?} twice"
            );
            seen.push(pair);
        }

        assert_eq!(seen.len(), 5);
        assert_eq!(
            crate::record::ClassKey::<TestSchema>::ARM_COUNT,
            8,
            "the coverage denominator must match the variant count"
        );
        let boundary = seen
            .iter()
            .filter(|(class, _)| *class == Class::Boundary)
            .count();
        assert_eq!(boundary, 2, "Boundary arrival and reservation fixtures");
    }

    #[test]
    fn the_six_observation_facts_take_distinct_tags_in_one_shape() {
        use crate::record::{ObservationBucket, ObservationItemKey, ObservationRecord};

        let bucket = ObservationBucket::from_millis(60_000);
        let by = || RecordOrigin::Stream;
        let item = || ObservationItemKey::new(Id(1), Id(2));
        let facts = [
            ObservationRecord::lifecycle(stamp(3, 11), bucket, by(), item(), Id(9)),
            ObservationRecord::diagnostic(stamp(3, 11), bucket, by(), item(), Id(9)),
            ObservationRecord::accounting(stamp(3, 11), bucket, by(), item(), Id(9)),
            ObservationRecord::dead_letter(stamp(3, 11), bucket, by(), item(), Id(9)),
            ObservationRecord::replay_session_transition(stamp(3, 11), bucket, by(), item(), Id(9)),
            ObservationRecord::restart(stamp(3, 11), bucket, by(), item(), Id(9)),
        ];
        let mut seen = Vec::new();
        for fact in facts {
            let bytes = encode_record(&Record::Observation(fact), &BigEndianCodec).expect("encode");
            let envelope = decode_envelope(&bytes).expect("decode");
            assert_eq!(envelope.class, Class::Observation);
            seen.push(
                envelope
                    .observation_fact_tag
                    .expect("an observation carries a fact tag"),
            );
        }
        assert_eq!(seen, [1, 2, 3, 4, 6, 7]);
        assert_eq!(
            seen,
            [
                LIFECYCLE_FACT_TAG,
                DIAGNOSTIC_FACT_TAG,
                ACCOUNTING_FACT_TAG,
                DEAD_LETTER_FACT_TAG,
                REPLAY_SESSION_FACT_TAG,
                RESTART_FACT_TAG,
            ]
        );
    }

    #[test]
    fn a_reserved_or_unassigned_observation_fact_tag_is_refused() {
        use crate::record::{ObservationBucket, ObservationItemKey, ObservationRecord};

        let record = Record::Observation(ObservationRecord::dead_letter(
            stamp(3, 11),
            ObservationBucket::from_millis(60_000),
            RecordOrigin::Stream,
            ObservationItemKey::new(Id(1), Id(2)),
            Id(9),
        ));
        let good = encode_record(&record, &BigEndianCodec).expect("encode");
        let tag_at = good
            .windows(2)
            .position(|window| window == [1, 4])
            .expect("the encoded record contains the fact tag")
            + 1;
        for bad in [0_u8, 5, 8, 9, 255] {
            let mut broken = good.clone();
            broken[tag_at] = bad;
            assert!(
                matches!(
                    decode_envelope(&broken),
                    Err(RecordCodecError::UnknownObservationFact(_)
                        | RecordCodecError::Truncated
                        | RecordCodecError::LengthMismatch)
                ),
                "tag {bad} passed"
            );
        }
    }

    #[test]
    fn the_envelope_round_trips_without_opening_the_payload() {
        let bytes = encode_record(&boundary_record(), &BigEndianCodec).expect("encode");
        assert_eq!(bytes[0], RECORD_VERSION);

        let envelope = decode_envelope(&bytes).expect("decode");
        assert_eq!(envelope.class, Class::Boundary);
        assert_eq!(
            envelope.origin,
            EnvelopeOrigin::Stamped {
                l: 13,
                c: 17,
                producer: &3_u64.to_be_bytes()[..],
                sequence: 11,
                revision: RevisionEpochId::new(1),
            }
        );
        assert_eq!(envelope.attribution_tag, ORIGIN_ACTOR);
        assert_eq!(envelope.class_key_tag, 1);
        assert_eq!(envelope.arrival_index, Some(ArrivalIndex::new(6)));
        assert_eq!(envelope.total_len, bytes.len());

        assert_eq!(&envelope.payload[..2], &1_u16.to_be_bytes()[..]);
    }

    #[test]
    fn concatenated_records_recover_their_boundaries() {
        let one = encode_record(&boundary_record(), &BigEndianCodec).expect("encode");
        let mut stream = one.clone();
        stream.extend_from_slice(&one);
        stream.extend_from_slice(&one);

        let envelopes = decode_many(&stream).expect("walk");
        assert_eq!(envelopes.len(), 3);
        assert!(envelopes.iter().all(|e| e.total_len == one.len()));
    }

    #[test]
    fn reserved_and_unknown_versions_are_refused() {
        let mut bytes = encode_record(&boundary_record(), &BigEndianCodec).expect("encode");
        for version in [0x00_u8, 0xff, 0x03] {
            bytes[0] = version;
            assert_eq!(
                decode_envelope(&bytes),
                Err(RecordCodecError::UnknownVersion(version))
            );
        }
    }

    #[test]
    fn a_truncated_record_yields_no_partial_header() {
        let bytes = encode_record(&boundary_record(), &BigEndianCodec).expect("encode");
        for cut in 1..bytes.len() {
            assert!(
                decode_envelope(&bytes[..cut]).is_err(),
                "{cut} bytes decoded a partial record"
            );
        }
    }

    #[test]
    fn run_inputs_adds_only_the_payload_tag() {
        use crate::manifest::{RunInputs, encode_run_inputs};
        let inputs = RunInputs::from_primary_data(vec![7_u8, 8, 9]);
        let payload = encode_run_inputs(&inputs, |value| value.clone());
        assert_eq!(payload.version_tag(), PayloadVersionTag::FIRST);
        assert_eq!(payload.body(), &[7, 8, 9]);
        assert_eq!(payload.as_bytes(), &[0, 1, 7, 8, 9]);
    }
}
