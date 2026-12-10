
use crate::actor_registry::{ProductPayload, ProductValue};
use crate::{BaseShape, Shape};
use circular_core::GroundShape;
use std::error::Error;
use std::fmt;

#[must_use]
pub fn bang_event() -> ProductPayload {
    ProductPayload::new(
        GroundShape::try_new(Shape::Base(BaseShape::Null))
            .expect("Null pulse shape contains no variable"),
        ProductValue::Null,
    )
}

pub fn reject_nonempty_config(config: &ProductValue) -> Result<(), EmptyConfigFactoryError> {
    match config {
        ProductValue::Object(fields) if fields.is_empty() => Ok(()),
        _ => Err(EmptyConfigFactoryError::NonEmptyConfig),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EmptyConfigFactoryError {
    NonEmptyConfig,
}

impl fmt::Display for EmptyConfigFactoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonEmptyConfig => formatter.write_str("config must be empty"),
        }
    }
}

impl Error for EmptyConfigFactoryError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_pulse_value_matches_the_registered_null_shape() {
        let payload = bang_event();
        assert_eq!(payload.shape().as_shape(), &Shape::Base(BaseShape::Null));
        assert_eq!(payload.value(), &ProductValue::Null);
    }
}
