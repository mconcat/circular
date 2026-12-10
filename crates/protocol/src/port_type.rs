//! Closed, lossless port Flow/Shape carrier for read-side projections.
//!
//! Runtime and actor-registration crates keep their own strongly typed names.
//! This module is the single physical `Value` codec shared by daemon producers
//! and app consumers, so neither side maintains a parallel tag table.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;

use circular_core::{BaseShape, Boundary, Ceilings, NonZeroTicks, Shape, Value};

use crate::wire_value::{WireError, exhausted, object_from_value, take};

/// Canonical type-expression nesting ceiling.
pub const PORT_SHAPE_MAX_DEPTH: usize = 16;
/// Canonical object-shape width ceiling.
pub const PORT_OBJECT_MAX_FIELDS: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PortShape {
    Any,
    Base(BaseShape),
    Array(Box<Self>),
    Object {
        fields: Vec<PortShapeField>,
        open: bool,
    },
    Variable(String),
}

impl PortShape {
    /// Lossless projection from the core shape vocabulary once its name type
    /// has already crossed into owned strings.
    #[must_use]
    pub fn from_core(shape: &Shape<String>) -> Self {
        match shape {
            Shape::Any => Self::Any,
            Shape::Base(base) => Self::Base(*base),
            Shape::Array(item) => Self::Array(Box::new(Self::from_core(item))),
            Shape::Object { fields, open } => Self::Object {
                fields: fields
                    .as_slice()
                    .iter()
                    .map(|(name, shape)| PortShapeField {
                        name: name.clone(),
                        shape: Self::from_core(shape),
                    })
                    .collect(),
                open: *open,
            },
            Shape::Var(name) => Self::Variable(name.clone()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortShapeField {
    pub name: String,
    pub shape: PortShape,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PortFlow {
    Stream(PortShape),
    Signal { item: PortShape, rate: PortRate },
}

impl PortFlow {
    #[must_use]
    pub const fn item(&self) -> &PortShape {
        match self {
            Self::Stream(item) | Self::Signal { item, .. } => item,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PortRate {
    Period(NonZeroTicks),
    Variable(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortTypeCodecError {
    pub detail: String,
}

impl fmt::Display for PortTypeCodecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.detail)
    }
}

impl Error for PortTypeCodecError {}

pub fn encode_port_shape(shape: &PortShape) -> Result<Value, PortTypeCodecError> {
    validate_port_shape(shape, 0, None)?;
    encode_port_shape_unchecked(shape)
}

/// Recorded payload shapes use the same arms as declarations, with value bounds.
pub fn encode_payload_shape(shape: &PortShape) -> Result<Value, PortTypeCodecError> {
    validate_port_shape(shape, 0, Some(Ceilings::for_boundary(Boundary::Journal)))?;
    encode_port_shape_unchecked(shape)
}

pub fn decode_payload_shape(value: Value) -> Result<PortShape, PortTypeCodecError> {
    decode_port_shape_at(value, 0, Some(Ceilings::for_boundary(Boundary::Journal)))
}

fn encode_port_shape_unchecked(shape: &PortShape) -> Result<Value, PortTypeCodecError> {
    match shape {
        PortShape::Any => Ok(Value::array([Value::Int(1)])),
        PortShape::Base(base) => Ok(Value::array([
            Value::Int(2),
            Value::String(base.as_str().to_owned()),
        ])),
        PortShape::Array(item) => Ok(Value::array([
            Value::Int(3),
            encode_port_shape_unchecked(item)?,
        ])),
        PortShape::Object { fields, open } => {
            let fields = fields
                .iter()
                .map(|field| {
                    Value::object([
                        ("name", Value::String(field.name.clone())),
                        ("shape", encode_port_shape_unchecked(&field.shape)?),
                    ])
                    .map_err(|error| codec_error(format!("port shape field: {error:?}")))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Value::array([
                Value::Int(4),
                Value::Array(fields),
                Value::Bool(*open),
            ]))
        }
        PortShape::Variable(name) => Ok(Value::array([Value::Int(5), Value::String(name.clone())])),
    }
}

pub fn decode_port_shape(value: Value) -> Result<PortShape, PortTypeCodecError> {
    decode_port_shape_at(value, 0, None)
}

fn decode_port_shape_at(
    value: Value,
    depth: usize,
    payload: Option<Ceilings>,
) -> Result<PortShape, PortTypeCodecError> {
    let max_depth = payload.map_or(PORT_SHAPE_MAX_DEPTH, Ceilings::max_depth);
    let max_fields = payload.map_or(PORT_OBJECT_MAX_FIELDS, Ceilings::max_container_entries);
    if depth > max_depth {
        return fail(format!("port shape depth exceeds {max_depth}"));
    }
    let Value::Array(arm) = value else {
        return fail("port shape is not an Array");
    };
    match arm.as_slice() {
        [Value::Int(1)] => Ok(PortShape::Any),
        [Value::Int(2), Value::String(base)] => Ok(PortShape::Base(decode_base(base)?)),
        [Value::Int(3), item] => Ok(PortShape::Array(Box::new(decode_port_shape_at(
            item.clone(),
            depth + 1,
            payload,
        )?))),
        [Value::Int(4), Value::Array(raw_fields), Value::Bool(open)] => {
            if raw_fields.len() > max_fields {
                return fail(format!(
                    "port object shape has {} fields; maximum is {max_fields}",
                    raw_fields.len()
                ));
            }
            let mut seen = BTreeSet::new();
            let mut fields = Vec::with_capacity(raw_fields.len());
            for raw in raw_fields {
                let mut raw = object_from_value(raw.clone()).map_err(port_shape_field)?;
                let name = text(
                    take(&mut raw, "name").map_err(port_shape_field)?,
                    "field name",
                )?;
                if payload.is_none() && name.is_empty() {
                    return fail("port object shape has an empty field name");
                }
                let shape = decode_port_shape_at(
                    take(&mut raw, "shape").map_err(port_shape_field)?,
                    depth + 1,
                    payload,
                )?;
                exhausted(raw).map_err(port_shape_field)?;
                if !seen.insert(name.clone()) {
                    return fail(format!("port object shape repeats field {name:?}"));
                }
                fields.push(PortShapeField { name, shape });
            }
            Ok(PortShape::Object {
                fields,
                open: *open,
            })
        }
        [Value::Int(5), Value::String(name)] if !name.is_empty() => {
            Ok(PortShape::Variable(name.clone()))
        }
        [Value::Int(1), ..] => fail("Any shape takes no arguments"),
        [Value::Int(2), ..] => fail("Base shape requires one string argument"),
        [Value::Int(3), ..] => fail("Array shape requires one item shape"),
        [Value::Int(4), ..] => fail("Object shape requires a field array and a boolean open flag"),
        [Value::Int(5), ..] => fail("Variable shape requires one nonempty string name"),
        _ => fail(format!("port shape has an unknown tag: {arm:?}")),
    }
}

fn validate_port_shape(
    shape: &PortShape,
    depth: usize,
    payload: Option<Ceilings>,
) -> Result<(), PortTypeCodecError> {
    let max_depth = payload.map_or(PORT_SHAPE_MAX_DEPTH, Ceilings::max_depth);
    let max_fields = payload.map_or(PORT_OBJECT_MAX_FIELDS, Ceilings::max_container_entries);
    if depth > max_depth {
        return fail(format!("port shape depth exceeds {max_depth}"));
    }
    match shape {
        PortShape::Array(item) => validate_port_shape(item, depth + 1, payload),
        PortShape::Object { fields, .. } => {
            if fields.len() > max_fields {
                return fail(format!(
                    "port object shape has {} fields; maximum is {max_fields}",
                    fields.len()
                ));
            }
            let mut names = BTreeSet::new();
            for field in fields {
                if (payload.is_none() && field.name.is_empty())
                    || !names.insert(field.name.as_str())
                {
                    return fail(format!(
                        "port object shape has an empty or duplicate field {:?}",
                        field.name
                    ));
                }
                validate_port_shape(&field.shape, depth + 1, payload)?;
            }
            Ok(())
        }
        PortShape::Variable(name) if name.is_empty() => {
            fail("port shape has an empty variable name")
        }
        PortShape::Any | PortShape::Base(_) | PortShape::Variable(_) => Ok(()),
    }
}

pub fn encode_port_flow(flow: &PortFlow) -> Result<Value, PortTypeCodecError> {
    match flow {
        PortFlow::Stream(item) => Ok(Value::array([Value::Int(1), encode_port_shape(item)?])),
        PortFlow::Signal { item, rate } => Ok(Value::array([
            Value::Int(2),
            encode_port_shape(item)?,
            encode_port_rate(rate)?,
        ])),
    }
}

pub fn decode_port_flow(value: Value) -> Result<PortFlow, PortTypeCodecError> {
    let Value::Array(arm) = value else {
        return fail("port flow is not an Array");
    };
    match arm.as_slice() {
        [Value::Int(1), item] => Ok(PortFlow::Stream(decode_port_shape(item.clone())?)),
        [Value::Int(2), item, rate] => Ok(PortFlow::Signal {
            item: decode_port_shape(item.clone())?,
            rate: decode_port_rate(rate.clone())?,
        }),
        [Value::Int(1), ..] => fail("Stream flow requires one item shape"),
        [Value::Int(2), ..] => fail("Signal flow requires an item shape and a rate"),
        _ => fail(format!("port flow has an unknown tag: {arm:?}")),
    }
}

fn encode_port_rate(rate: &PortRate) -> Result<Value, PortTypeCodecError> {
    match rate {
        PortRate::Period(period) => {
            let ticks = i64::try_from(period.get().get())
                .map_err(|_| codec_error("port signal period is too large for Value::Int"))?;
            Ok(Value::array([Value::Int(1), Value::Int(ticks)]))
        }
        PortRate::Variable(name) => Ok(Value::array([Value::Int(2), Value::String(name.clone())])),
    }
}

fn decode_port_rate(value: Value) -> Result<PortRate, PortTypeCodecError> {
    let Value::Array(arm) = value else {
        return fail("port rate is not an Array");
    };
    match arm.as_slice() {
        [Value::Int(1), Value::Int(ticks)] if *ticks > 0 => {
            let ticks = u64::try_from(*ticks).expect("positive i64 fits u64");
            Ok(PortRate::Period(
                NonZeroTicks::new(ticks).expect("positive period"),
            ))
        }
        [Value::Int(2), Value::String(name)] => Ok(PortRate::Variable(name.clone())),
        [Value::Int(1), ..] => fail("Period rate requires one positive integer tick count"),
        [Value::Int(2), ..] => fail("Variable rate requires one string name"),
        _ => fail(format!("port rate has an unknown tag: {arm:?}")),
    }
}

fn decode_base(name: &str) -> Result<BaseShape, PortTypeCodecError> {
    BaseShape::from_str(name)
        .ok_or_else(|| codec_error(format!("port shape has unknown base {name:?}")))
}

fn port_shape_field(error: WireError) -> PortTypeCodecError {
    codec_error(format!("port shape field {error}"))
}

fn text(value: Value, label: &str) -> Result<String, PortTypeCodecError> {
    match value {
        Value::String(value) => Ok(value),
        _ => fail(format!("{label} is not a String")),
    }
}

fn codec_error(detail: impl Into<String>) -> PortTypeCodecError {
    PortTypeCodecError {
        detail: detail.into(),
    }
}

fn fail<T>(detail: impl Into<String>) -> Result<T, PortTypeCodecError> {
    Err(codec_error(detail))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested_shape(seed: u64) -> PortShape {
        PortShape::Object {
            fields: vec![
                PortShapeField {
                    name: "items".to_owned(),
                    shape: PortShape::Array(Box::new(PortShape::Object {
                        fields: vec![PortShapeField {
                            name: format!("value{seed}"),
                            shape: PortShape::Variable(format!("T{seed}")),
                        }],
                        open: seed & 1 == 0,
                    })),
                },
                PortShapeField {
                    name: "source".to_owned(),
                    shape: PortShape::Base(BaseShape::String),
                },
            ],
            open: seed & 2 == 0,
        }
    }

    #[test]
    fn generated_port_flows_round_trip_canonically() {
        let ceilings = circular_core::Ceilings::for_boundary(circular_core::Boundary::Wire);
        for seed in 1_u64..=32 {
            for flow in [
                PortFlow::Stream(nested_shape(seed)),
                PortFlow::Signal {
                    item: nested_shape(seed),
                    rate: PortRate::Period(NonZeroTicks::new(seed).unwrap()),
                },
                PortFlow::Signal {
                    item: PortShape::Variable(format!("Sample{seed}")),
                    rate: PortRate::Variable(format!("R{seed}")),
                },
            ] {
                let context = format!("seed={seed} input={flow:?}");
                let value = encode_port_flow(&flow).expect(&context);
                let bytes = circular_core::encode(&value, ceilings).expect(&context);
                let decoded = decode_port_flow(value).expect(&context);
                assert_eq!(decoded, flow, "{context}");
                assert_eq!(
                    circular_core::encode(&encode_port_flow(&decoded).unwrap(), ceilings),
                    Ok(bytes),
                    "{context}"
                );
            }
        }
    }

    #[test]
    fn payload_shapes_share_arms_but_keep_value_bounds() {
        let wide = PortShape::Object {
            fields: (0..=PORT_OBJECT_MAX_FIELDS)
                .map(|n| PortShapeField {
                    name: n.to_string(),
                    shape: PortShape::Base(BaseShape::Int),
                })
                .collect(),
            open: false,
        };
        let mut deep = PortShape::Any;
        for _ in 0..Ceilings::for_boundary(Boundary::Journal).max_depth() {
            deep = PortShape::Array(Box::new(deep));
        }
        for shape in [wide, deep] {
            let value = encode_payload_shape(&shape).unwrap();
            assert_eq!(decode_payload_shape(value.clone()).unwrap(), shape);
            assert!(encode_port_shape(&shape).is_err());
            assert!(decode_port_shape(value).is_err());
        }
        let ordinary = nested_shape(1);
        assert_eq!(
            encode_payload_shape(&ordinary),
            encode_port_shape(&ordinary)
        );
        let mut beyond = PortShape::Any;
        for _ in 0..=Ceilings::for_boundary(Boundary::Journal).max_depth() {
            beyond = PortShape::Array(Box::new(beyond));
        }
        assert!(encode_payload_shape(&beyond).is_err());
        assert!(decode_payload_shape(encode_port_shape_unchecked(&beyond).unwrap()).is_err());
    }

    #[test]
    fn unknown_arms_extra_fields_zero_rate_and_duplicate_fields_are_rejected() {
        assert!(decode_port_flow(Value::array([Value::Int(9)])).is_err());
        assert!(
            decode_port_flow(Value::array([
                Value::Int(2),
                Value::array([Value::Int(1)]),
                Value::array([Value::Int(1), Value::Int(0)]),
            ]))
            .is_err()
        );
        let field = |extra: bool| {
            let mut values = vec![
                ("name", Value::String("same".to_owned())),
                ("shape", Value::array([Value::Int(1)])),
            ];
            if extra {
                values.push(("extra", Value::Null));
            }
            Value::object(values).expect("unique fields")
        };
        let object =
            |fields| Value::array([Value::Int(4), Value::Array(fields), Value::Bool(false)]);
        assert!(decode_port_shape(object(vec![field(true)])).is_err());
        assert!(decode_port_shape(object(vec![field(false), field(false)])).is_err());
    }
}
