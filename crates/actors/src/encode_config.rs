use crate::{BaseShape, FieldMap, GroundShape, ProductPayload, Shape};
use circular_core::Value;

pub const ENCODERS: [&str; 1] = ["json"];

#[derive(Clone, Debug)]
pub struct EncodeConfig {
    field: Option<String>,
}

impl EncodeConfig {
    pub const ENCODER: &'static str = "encoder";
    pub const FIELD: &'static str = "field";

    pub fn from_value(value: &Value) -> Result<Self, String> {
        let fields = value.as_object().ok_or("encode config must be an object")?;
        if fields
            .keys()
            .any(|key| ![Self::ENCODER, Self::FIELD].contains(&key))
        {
            return Err("encode accepts only the fields encoder and field".into());
        }
        if fields.get(Self::ENCODER).and_then(Value::as_str) != Some(ENCODERS[0]) {
            return Err("encode requires encoder to be set to json".into());
        }
        let field = fields
            .get(Self::FIELD)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or("encode field must be a string")
            })
            .transpose()?;
        Ok(Self { field })
    }

    pub fn shapes(&self) -> (Shape, Shape) {
        match self.field {
            None => (Shape::Any, Shape::Base(BaseShape::String)),
            Some(_) => {
                let object = Shape::Object {
                    fields: FieldMap::try_new(Vec::new()).expect("empty field map"),
                    open: true,
                };
                (object.clone(), object)
            }
        }
    }

    pub fn encode(&self, input: &ProductPayload) -> Option<ProductPayload> {
        let encode = |value: &Value| {
            crate::parse_config::value_json(value).map(|json| Value::string(json.to_string()))
        };
        let value = match &self.field {
            None => encode(input.value())?,
            Some(field) => {
                let fields = input.value().as_object()?;
                let encoded = encode(fields.get(field)?)?;
                Value::object(fields.iter().map(|(key, value)| {
                    (
                        key,
                        if key == field {
                            encoded.clone()
                        } else {
                            value.clone()
                        },
                    )
                }))
                .expect("existing object keys are distinct")
            }
        };
        Some(ProductPayload::new(
            GroundShape::try_new(self.shapes().1).expect("encode output is ground"),
            value,
        ))
    }
}
