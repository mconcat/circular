
use crate::{GroundShape, ProductPayload, ProductValue, Shape};
use circular_core::{Event, EventPayload, OperationIdentity, ProducerIdentity, StreamIdentity};

/// Recorded envelope time visible to actor mechanisms, never a body binding.
pub trait StampedEvent {
    fn recorded_instant(&self) -> Option<circular_core::RecordedInstant> {
        None
    }
}

impl<R: StreamIdentity, P: ProducerIdentity, D: EventPayload, O: OperationIdentity> StampedEvent
    for Event<R, P, D, O>
{
    fn recorded_instant(&self) -> Option<circular_core::RecordedInstant> {
        Event::recorded_instant(self)
    }
}

impl StampedEvent for ProductPayload {}

pub(crate) fn outcome_subject() -> ProductPayload {
    ProductPayload::new(
        GroundShape::try_new(Shape::Any).expect("Any is ground"),
        ProductValue::Null,
    )
}

pub(crate) fn answer_err(
    outlet: &str,
    subject: ProductPayload,
    cause: circular_runtime::ProcessingCause,
) -> circular_runtime::ActorEffects<ProductPayload> {
    circular_runtime::ActorEffects::singleton(circular_runtime::ActorEffect::emit_result(
        circular_core::PortId::try_new(outlet).expect("answer outlet is a fixed port"),
        subject,
        circular_runtime::EnvelopeResult::Err {
            reason: circular_runtime::DeadLetterReason::Processing(cause),
            failure_point: None,
        },
    ))
}

pub(crate) enum ConfigUnsigned {
    Value(u64),
    Negative(i64),
    NotAnInteger,
}

pub(crate) fn read_config_unsigned(value: &ProductValue) -> ConfigUnsigned {
    match value {
        ProductValue::UInt(value) => ConfigUnsigned::Value(*value),
        ProductValue::Int(value) => match u64::try_from(*value) {
            Ok(value) => ConfigUnsigned::Value(value),
            Err(_) => ConfigUnsigned::Negative(*value),
        },
        _ => ConfigUnsigned::NotAnInteger,
    }
}

pub(crate) fn config_unsigned(value: &ProductValue) -> Option<u64> {
    match read_config_unsigned(value) {
        ConfigUnsigned::Value(value) => Some(value),
        ConfigUnsigned::Negative(_) | ConfigUnsigned::NotAnInteger => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_unsigned_reads_both_integer_variants_and_rejects_the_rest() {
        assert_eq!(config_unsigned(&ProductValue::UInt(7)), Some(7));
        assert_eq!(config_unsigned(&ProductValue::Int(7)), Some(7));
        assert_eq!(config_unsigned(&ProductValue::Int(-1)), None);
        assert_eq!(config_unsigned(&ProductValue::String("7".to_owned())), None);
    }
}
