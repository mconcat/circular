
use circular_actors::{FailureDetail, ProductPayload};
use circular_core::{ProducerIdentity, RecordedInstant, Stamp};
use circular_plan::{ActorId, EdgeId, NamedActorId, PortId};
use circular_runtime::ArrivalOrigin;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArrivalWitness<P: ProducerIdentity, C, T, D> {
    actor: NamedActorId,
    stamp: Stamp<P>,
    index: circular_core::ArrivalIndex,
    origin: ArrivalOrigin<P, C, T>,
    causal_parents: Box<[Stamp<P>]>,
    inlet: PortId,
    route_edge: Option<EdgeId>,
    payload: D,
    observed_at: RecordedInstant,
    result: circular_runtime::EnvelopeResult,
}

impl<P: ProducerIdentity, C, T, D> ArrivalWitness<P, C, T, D> {
    #[must_use]
    pub fn new(
        actor: NamedActorId,
        stamp: Stamp<P>,
        index: circular_core::ArrivalIndex,
        origin: ArrivalOrigin<P, C, T>,
        inlet: PortId,
        payload: D,
        observed_at: RecordedInstant,
    ) -> Self {
        let route_edge = match &origin {
            ArrivalOrigin::EdgeDelivery { edge, .. } => Some(edge.clone()),
            _ => None,
        };
        Self {
            result: circular_runtime::EnvelopeResult::Ok,
            route_edge,
            actor,
            stamp,
            index,
            origin,
            causal_parents: Box::new([]),
            inlet,
            payload,
            observed_at,
        }
    }

    pub fn with_result(mut self, result: circular_runtime::EnvelopeResult) -> Self {
        self.result = result;
        self
    }
    pub fn result(&self) -> &circular_runtime::EnvelopeResult {
        &self.result
    }

    pub fn with_route_edge(mut self, edge: Option<EdgeId>) -> Self {
        self.route_edge = edge;
        self
    }
    pub fn route_edge(&self) -> Option<&EdgeId> {
        self.route_edge.as_ref()
    }

    #[must_use]
    pub const fn actor(&self) -> &NamedActorId {
        &self.actor
    }

    #[must_use]
    pub const fn stamp(&self) -> &Stamp<P> {
        &self.stamp
    }

    #[must_use]
    pub const fn index(&self) -> circular_core::ArrivalIndex {
        self.index
    }

    /// Restore the exact causal parent column carried by a durable arrival.
    #[must_use]
    pub fn with_causal_parents(mut self, causal_parents: Box<[Stamp<P>]>) -> Self {
        self.causal_parents = causal_parents;
        self
    }

    #[must_use]
    pub const fn origin(&self) -> &ArrivalOrigin<P, C, T> {
        &self.origin
    }

    #[must_use]
    pub const fn causal_parents(&self) -> &[Stamp<P>] {
        &self.causal_parents
    }

    #[must_use]
    pub const fn inlet(&self) -> &PortId {
        &self.inlet
    }

    #[must_use]
    pub const fn edge(&self) -> Option<&EdgeId> {
        match &self.origin {
            ArrivalOrigin::EdgeDelivery { edge, .. } => Some(edge),
            ArrivalOrigin::TimerFire { .. }
            | ArrivalOrigin::EffectOutcome { .. }
            | ArrivalOrigin::ExternalInject { .. } => None,
            ArrivalOrigin::Capability { .. } => None,
        }
    }

    #[must_use]
    pub const fn sender(&self) -> Option<&Stamp<P>> {
        match &self.origin {
            ArrivalOrigin::EdgeDelivery { stamp, .. } => Some(stamp),
            ArrivalOrigin::TimerFire { .. }
            | ArrivalOrigin::EffectOutcome { .. }
            | ArrivalOrigin::ExternalInject { .. } => None,
            ArrivalOrigin::Capability { .. } => None,
        }
    }

    #[must_use]
    pub const fn payload(&self) -> &D {
        &self.payload
    }

    #[must_use]
    pub const fn observed_at(&self) -> RecordedInstant {
        self.observed_at
    }

    #[must_use]
    pub fn map_payload<E>(self, map: impl FnOnce(D) -> E) -> ArrivalWitness<P, C, T, E> {
        ArrivalWitness {
            actor: self.actor,
            stamp: self.stamp,
            index: self.index,
            origin: self.origin,
            causal_parents: self.causal_parents,
            inlet: self.inlet,
            route_edge: self.route_edge,
            payload: map(self.payload),
            observed_at: self.observed_at,
            result: self.result,
        }
    }
}

#[derive(Clone, Debug, Eq)]
pub struct RecordedPayload {
    shape: circular_core::GroundShape<circular_actors::Name>,
    body: RecordedBody,
}
#[derive(Clone, Debug, Eq, PartialEq)]
enum RecordedBody {
    Event(circular_core::EncodedPayload),
    Capability(circular_core::EncodedPayload),
}

impl PartialEq for RecordedPayload {
    fn eq(&self, other: &Self) -> bool {
        self.shape == other.shape && self.body == other.body
    }
}

impl RecordedPayload {
    #[must_use]
    pub const fn shape(&self) -> &circular_core::GroundShape<circular_actors::Name> {
        &self.shape
    }

    #[must_use]
    pub const fn bytes(&self) -> &circular_core::EncodedPayload {
        match &self.body {
            RecordedBody::Event(bytes) | RecordedBody::Capability(bytes) => bytes,
        }
    }

    /// The one bound of a recorded body, used by [`Self::encode_journal`] and
    /// [`Self::from_journal`] alike. The whole body is one store payload, so its bytes take the
    /// journal ceiling. One object shape adds three Value levels: arm, fields, field object.
    /// `decode_payload_shape` separately bounds the payload's semantic nesting.
    fn ceilings() -> circular_core::Ceilings {
        let journal = circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal);
        journal.with_max_depth(journal.max_depth() * 3)
    }

    /// Journal event body: shape byte length (u32be), port-shape Value, tagged value.
    /// Only the shape is opened during assembly; the value retains its journal allocation.
    pub fn from_journal(encoded: &circular_core::EncodedPayload) -> Result<Self, FailureDetail> {
        use circular_core::PayloadVersionTag;
        if encoded.version_tag() != PayloadVersionTag::FIRST {
            return Err(FailureDetail::RECORDED_PAYLOAD_UNSUPPORTED_VERSION);
        }
        let (length, contents) = encoded
            .body()
            .split_first_chunk::<4>()
            .ok_or(FailureDetail::RECORDED_PAYLOAD_INVALID_SHAPE_LENGTH)?;
        let (shape, value) = contents
            .split_at_checked(u32::from_be_bytes(*length) as usize)
            .ok_or(FailureDetail::RECORDED_PAYLOAD_INVALID_SHAPE_LENGTH)?;
        let shape = circular_core::decode(shape, Self::ceilings())
            .map_err(|error| FailureDetail::codec(&error))?;
        let shape = circular_protocol::port_type::decode_payload_shape(shape)
            .map_err(|_| FailureDetail::RECORDED_PAYLOAD_INVALID_SHAPE)?;
        let flow = circular_actors::flow_from_port_type(
            circular_protocol::port_type::PortFlow::Stream(shape),
        );
        let shape = circular_actors::GroundShape::try_new(flow.item().clone())
            .map_err(|_| FailureDetail::RECORDED_PAYLOAD_NON_GROUND_SHAPE)?;
        let value = encoded
            .shared_subpayload(value)
            .ok_or(FailureDetail::RECORDED_PAYLOAD_MISSING_VALUE)?;
        if value.version_tag() != PayloadVersionTag::FIRST {
            return Err(FailureDetail::RECORDED_PAYLOAD_UNSUPPORTED_VALUE_VERSION);
        }
        Ok(Self {
            shape,
            body: RecordedBody::Event(encoded.clone()),
        })
    }

    /// Capability answers carry the existing CommandResult value, without an event shape.
    pub fn from_capability(bytes: &circular_core::EncodedPayload) -> Result<Self, FailureDetail> {
        if bytes.version_tag() != circular_core::PayloadVersionTag::FIRST {
            return Err(FailureDetail::RECORDED_PAYLOAD_UNSUPPORTED_VERSION);
        }
        Ok(Self {
            shape: circular_actors::GroundShape::try_new(circular_actors::Shape::Any)
                .expect("Any has no type variable"),
            body: RecordedBody::Capability(bytes.clone()),
        })
    }

    pub(crate) fn encode_journal(
        payload: &ProductPayload,
    ) -> Result<circular_core::EncodedPayload, String> {
        use circular_core::{Ceilings, EncodedPayload, PayloadVersionTag};
        let value = circular_core::encode(
            payload.value(),
            Ceilings::for_boundary(circular_core::Boundary::Journal),
        )
        .map_err(|error| format!("arrival payload does not encode: {error:?}"))?;
        let value = EncodedPayload::new(PayloadVersionTag::FIRST, &value);
        let flow = circular_actors::port_type_from_flow(&circular_actors::Flow::Stream(
            payload.shape().as_shape().clone(),
        ));
        let shape = circular_protocol::port_type::encode_payload_shape(flow.item())
            .map_err(|error| error.to_string())?;
        let ceilings = Self::ceilings();
        let shape = circular_core::encode(&shape, ceilings)
            .map_err(|error| format!("arrival shape does not encode: {error:?}"))?;
        let length = u32::try_from(shape.len()).map_err(|_| "arrival shape does not encode")?;
        let size = 4 + shape.len() + value.as_bytes().len();
        if size > ceilings.max_bytes() {
            return Err(format!(
                "arrival body is {size} bytes, too large for one journal payload"
            ));
        }
        let mut body = Vec::with_capacity(size);
        body.extend_from_slice(&length.to_be_bytes());
        body.extend_from_slice(&shape);
        body.extend_from_slice(value.as_bytes());
        Ok(EncodedPayload::new(PayloadVersionTag::FIRST, &body))
    }

    pub fn journal_value(
        encoded: &circular_core::EncodedPayload,
    ) -> Result<circular_core::Value, FailureDetail> {
        Self::from_journal(encoded)?.decode_value()
    }

    pub fn decode(&self) -> Result<ProductPayload, FailureDetail> {
        Ok(ProductPayload::new(
            self.shape.clone(),
            self.decode_value()?,
        ))
    }

    fn decode_value(&self) -> Result<circular_core::Value, FailureDetail> {
        let bytes = self.bytes().body();
        let value = match &self.body {
            RecordedBody::Capability(_) => bytes,
            RecordedBody::Event(_) => {
                let length = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
                &bytes[4 + length + 2..]
            }
        };
        circular_core::decode(
            value,
            circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
        )
        .map_err(|error| FailureDetail::codec(&error))
    }

    pub fn encode(payload: &ProductPayload) -> Result<Self, String> {
        Ok(Self {
            shape: payload.shape().clone(),
            body: RecordedBody::Event(Self::encode_journal(payload)?),
        })
    }
}

pub type RecordedArrival = ArrivalWitness<
    ActorId,
    circular_runtime::EffectId,
    circular_runtime::EffectId,
    RecordedPayload,
>;

pub type RecordedColumns = BTreeMap<NamedActorId, Vec<RecordedArrival>>;

#[cfg(test)]
pub(crate) fn any_journal_body(value: circular_core::Value) -> circular_core::EncodedPayload {
    let payload = ProductPayload::new(
        circular_actors::GroundShape::try_new(circular_actors::Shape::Any).unwrap(),
        value,
    );
    RecordedPayload::encode_journal(&payload).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_actors::{BaseShape, GroundShape, Name, Shape};
    use circular_core::{Boundary, Ceilings, Value};

    #[test]
    fn journal_preserves_producer_shape_and_shares_value_bytes() {
        let mut deep_shape = Shape::Base(BaseShape::Int);
        let mut deep_value = Value::Int(7);
        let mut empty_shape = Shape::Array(Box::new(Shape::Any));
        let mut empty_value = Value::array([]);
        let mut deep_object_shape = Shape::Base(BaseShape::Int);
        let mut deep_object_value = Value::Int(7);
        for _ in 1..Ceilings::for_boundary(Boundary::Journal).max_depth() {
            deep_shape = Shape::Array(Box::new(deep_shape));
            deep_value = Value::array([deep_value]);
            empty_shape = Shape::Array(Box::new(empty_shape));
            empty_value = Value::array([empty_value]);
            deep_object_shape = Shape::Object {
                fields: circular_actors::FieldMap::try_new(vec![(
                    Name::from_normalized("item"),
                    deep_object_shape,
                )])
                .unwrap(),
                open: false,
            };
            deep_object_value = Value::object([("item", deep_object_value)]).unwrap();
        }
        let object_shape = Shape::Object {
            fields: circular_actors::FieldMap::try_new(
                (0..65)
                    .map(|n| {
                        (
                            Name::from_normalized(if n == 0 {
                                String::new()
                            } else {
                                n.to_string()
                            }),
                            Shape::Base(BaseShape::Int),
                        )
                    })
                    .collect(),
            )
            .unwrap(),
            open: false,
        };
        let object_value = Value::object((0..65).map(|n| {
            (
                if n == 0 { String::new() } else { n.to_string() },
                Value::Int(n),
            )
        }))
        .unwrap();
        for (shape, value) in [
            (Shape::Any, Value::Int(7)),
            (Shape::Base(BaseShape::Int), Value::Int(7)),
            (deep_shape, deep_value),
            (empty_shape, empty_value),
            (deep_object_shape, deep_object_value),
            (object_shape, object_value),
        ] {
            let payload = ProductPayload::new(GroundShape::try_new(shape).unwrap(), value);
            let journal = RecordedPayload::encode_journal(&payload).unwrap();
            let restored = RecordedPayload::from_journal(&journal).unwrap();
            assert_eq!(restored.decode().unwrap(), payload);
            assert_eq!(restored, RecordedPayload::encode(&payload).unwrap());
            assert_eq!(restored.bytes(), &journal);
            assert_eq!(
                journal.as_bytes().as_ptr(),
                restored.bytes().as_bytes().as_ptr()
            );
            let old_body = circular_core::EncodedPayload::new(
                circular_core::PayloadVersionTag::FIRST,
                &circular_core::encode(payload.value(), Ceilings::for_boundary(Boundary::Journal))
                    .unwrap(),
            );
            assert!(RecordedPayload::from_journal(&old_body).is_err());
        }
    }
}
