
use crate::config::{ConfigRejection, Slot, Spelled, Text};
use crate::{ActorType, BaseShape, Flow, GroundShape, ProductPayload, ProductValue, Shape};
use circular_core::{Boundary, Ceilings, PortId};
use circular_protocol::port_type::{decode_port_shape, encode_port_shape};
use circular_runtime::{
    ActorContext, ActorEffects, ActorInput, ActorLifecycle, ActorRestoreError, ActorState,
    ActorTypes, ConfigChangeOutcome, EditableActor, EmittingActor, EmittingActorFactory,
    FoldedConfig, ProcessingCause,
};
use std::marker::PhantomData;

pub const TEXT_STATE_SCHEMA: u16 = 1;

circular_core::closed_table! {
    #[derive(Ord, PartialOrd)]
    pub enum TextFormat {
        Text => "text",
        Json => "json",
    }
}

pub const TEXT_FORMAT_FIELD: &str = "format";
pub const EMIT_ON_START_FIELD: &str = "emit_on_start";

pub(crate) static FORMAT_SLOT: Slot<Spelled<TextFormat>> = Slot::new(
    TEXT_FORMAT_FIELD,
    Spelled::new(&[TextFormat::Text, TextFormat::Json], TextFormat::as_str),
);
pub(crate) const TEXT_SLOT: Slot<Text> = Slot::new("text", Text);

#[must_use]
pub fn text_format_arms() -> [(&'static str, Shape); 2] {
    [
        (TextFormat::Text.as_str(), Shape::Base(BaseShape::String)),
        (TextFormat::Json.as_str(), Shape::Any),
    ]
}

fn port(name: &str) -> PortId {
    PortId::try_new(name).expect("registered text port")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TextFactoryError {
    InvalidConfig,
    Config(ConfigRejection),
    InvalidJson,
}

impl std::fmt::Display for TextFactoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig => {
                formatter.write_str("config belongs to a different actor type (expected text)")
            }
            Self::Config(rejection) => rejection.fmt(formatter),
            Self::InvalidJson => formatter.write_str("text must be valid JSON when format is json"),
        }
    }
}

impl std::error::Error for TextFactoryError {}

impl From<ConfigRejection> for TextFactoryError {
    fn from(rejection: ConfigRejection) -> Self {
        Self::Config(rejection)
    }
}

pub struct TextActor<V, I> {
    format: TextFormat,
    emit_on_start: bool,
    started: bool,
    current: ProductPayload,
    marker: PhantomData<fn() -> (V, I)>,
}

impl<V, I> TextActor<V, I> {
    #[must_use]
    pub const fn format(&self) -> TextFormat {
        self.format
    }

    #[must_use]
    pub const fn emit_on_start(&self) -> bool {
        self.emit_on_start
    }

    #[must_use]
    pub const fn started(&self) -> bool {
        self.started
    }

    #[must_use]
    pub const fn current(&self) -> &ProductPayload {
        &self.current
    }

    fn apply_set(&mut self, value: &ProductValue) -> Result<(), ProcessingCause> {
        match self.format {
            TextFormat::Text => match value {
                ProductValue::String(next) => {
                    self.current = text_payload(next);
                    Ok(())
                }
                ProductValue::Bytes(bytes) => match std::str::from_utf8(bytes) {
                    Ok(next) => {
                        self.current = text_payload(next);
                        Ok(())
                    }
                    Err(_) => Err(ProcessingCause::InputOutOfDomain),
                },
                _ => Err(ProcessingCause::InputOutOfDomain),
            },
            TextFormat::Json => match value {
                ProductValue::String(raw) => {
                    let parsed: serde_json::Value =
                        serde_json::from_str(raw).map_err(|_| ProcessingCause::InputOutOfDomain)?;
                    let decoded =
                        crate::json_value(parsed).map_err(|_| ProcessingCause::InputOutOfDomain)?;
                    self.current = any_payload(decoded);
                    Ok(())
                }
                ProductValue::Bytes(raw) => {
                    let parsed: serde_json::Value = serde_json::from_slice(raw)
                        .map_err(|_| ProcessingCause::InputOutOfDomain)?;
                    let decoded =
                        crate::json_value(parsed).map_err(|_| ProcessingCause::InputOutOfDomain)?;
                    self.current = any_payload(decoded);
                    Ok(())
                }
                other => {
                    self.current = any_payload(other.clone());
                    Ok(())
                }
            },
        }
    }
}

impl<V, I> EditableActor for TextActor<V, I>
where
    V: Clone + From<u16> + PartialEq,
    I: Clone + Ord,
{
    type StateVersion = V;
    type EffectId = I;

    fn on_config_change(&mut self, config: &FoldedConfig) -> ConfigChangeOutcome {
        let Ok(declared) = declared_config(config) else {
            return ConfigChangeOutcome::ReplaceIncarnation;
        };
        if declared.format != self.format
            || declared.emit_on_start != self.emit_on_start
            || self.emit_on_start
        {
            return ConfigChangeOutcome::ReplaceIncarnation;
        }
        self.current = declared.payload;
        ConfigChangeOutcome::Absorbed
    }

    fn try_checkpoint(
        &self,
    ) -> Result<Option<ActorState<V>>, circular_runtime::ActorCheckpointError> {
        let flow =
            crate::port_type_from_flow(&Flow::Stream(self.current.shape().as_shape().clone()));
        let shape = encode_port_shape(flow.item())?;
        let value = ProductValue::array([
            ProductValue::Bool(self.started),
            shape,
            self.current.value().clone(),
        ]);
        let bytes = circular_core::encode(&value, Ceilings::for_boundary(Boundary::ActorState))?;
        Ok(Some(ActorState::new(V::from(TEXT_STATE_SCHEMA), bytes)))
    }

    fn restore(&mut self, state: ActorState<V>) -> Result<(), ActorRestoreError<V>> {
        let (schema, bytes) = state.into_parts();
        if schema != V::from(TEXT_STATE_SCHEMA) {
            return Err(ActorRestoreError::SchemaBeyondLadder { schema });
        }
        let decode_error = || ActorRestoreError::DecodeFailed {
            schema: schema.clone(),
        };
        let value = circular_core::decode(&bytes, Ceilings::for_boundary(Boundary::ActorState))
            .map_err(|_| decode_error())?;
        let ProductValue::Array(fields) = value else {
            return Err(decode_error());
        };
        let [ProductValue::Bool(started), shape, value] = fields.as_slice() else {
            return Err(decode_error());
        };
        let shape = decode_port_shape(shape.clone()).map_err(|_| decode_error())?;
        let shape = crate::types::shape_from_port_type(shape);
        let shape = GroundShape::try_new(shape)
            .map_err(|_| ActorRestoreError::StateInvariantViolated { schema })?;
        self.current = ProductPayload::new(shape, value.clone());
        self.started = *started;
        Ok(())
    }
}

impl<T> EmittingActor<T, ProductPayload> for TextActor<T::StateVersion, T::EffectId>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::StateVersion: From<u16> + PartialEq,
{
    fn on_lifecycle(
        &mut self,
        life: ActorLifecycle,
        _context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        if life == ActorLifecycle::Opened && self.emit_on_start && !self.started {
            self.started = true;
            return ActorEffects::emit(port("text"), self.current.clone());
        }
        ActorEffects::empty()
    }

    fn on_event(
        &mut self,
        input: &ActorInput<T::Event>,
        _context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        match input.inlet().as_str() {
            "bang" => {
                self.started = true;
                ActorEffects::emit(port("text"), self.current.clone())
            }
            "set" => match self.apply_set(input.payload::<T>().value()) {
                Ok(()) => ActorEffects::empty(),
                Err(cause) => ActorEffects::reject(input.payload::<T>().clone(), cause),
            },
            _ => ActorEffects::reject(
                input.payload::<T>().clone(),
                ProcessingCause::InputOutOfDomain,
            ),
        }
    }
}

pub struct TextFactory<T>(PhantomData<fn() -> T>);

impl<T> EmittingActorFactory<ProductPayload> for TextFactory<T>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::StateVersion: From<u16> + PartialEq,
{
    const TYPE: ActorType = ActorType::Text;
    const DISPOSITION: circular_runtime::EditDisposition =
        circular_runtime::EditDisposition::AbsorbsSome;
    const CHECKPOINTS: bool = true;
    type Grants = T::Grants;
    type Types = T;
    type Instance = TextActor<T::StateVersion, T::EffectId>;
    type Error = TextFactoryError;

    fn create(
        config: &FoldedConfig,
        _grants: &Self::Grants,
    ) -> Result<Self::Instance, Self::Error> {
        let declared = declared_config(config)?;
        Ok(TextActor {
            format: declared.format,
            emit_on_start: declared.emit_on_start,
            started: false,
            current: declared.payload,
            marker: PhantomData,
        })
    }
}

struct DeclaredText {
    format: TextFormat,
    emit_on_start: bool,
    payload: ProductPayload,
}

fn declared_config(config: &FoldedConfig) -> Result<DeclaredText, TextFactoryError> {
    let value = config
        .for_type(ActorType::Text)
        .map_err(|_| TextFactoryError::InvalidConfig)?;
    let schema = crate::registration(ActorType::Text).spec().config();
    let mut fields = schema.open(value)?;
    let format = schema.read(&mut fields, &FORMAT_SLOT)?;
    let emit_on_start = match schema.raw(&mut fields, EMIT_ON_START_FIELD)? {
        ProductValue::Bool(flag) => *flag,
        _ => return Err(TextFactoryError::InvalidConfig),
    };
    let raw_text = schema.read(&mut fields, &TEXT_SLOT)?;
    let payload = match format {
        TextFormat::Text => text_payload(&raw_text),
        TextFormat::Json => {
            let parsed: serde_json::Value =
                serde_json::from_str(&raw_text).map_err(|_| TextFactoryError::InvalidJson)?;
            let value = crate::json_value(parsed).map_err(|_| TextFactoryError::InvalidJson)?;
            any_payload(value)
        }
    };
    Ok(DeclaredText {
        format,
        emit_on_start,
        payload,
    })
}

pub(crate) fn judge(
    config: &FoldedConfig,
    _inlets: &crate::inlet_shapes::ResolvedInletShapes,
) -> Result<(), TextFactoryError> {
    declared_config(config).map(drop)
}

fn text_payload(text: &str) -> ProductPayload {
    ProductPayload::new(
        GroundShape::try_new(Shape::Base(BaseShape::String)).expect("String is ground"),
        ProductValue::string(text),
    )
}

fn any_payload(value: ProductValue) -> ProductPayload {
    ProductPayload::new(
        GroundShape::try_new(Shape::Any).expect("Any is ground"),
        value,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_plan::{
        ActorId, Config, Generation, GenerationVector, Incarnation, Name as PlanName, NamedActorId,
        ScopeId,
    };
    use circular_runtime::ActorEffect;
    use circular_testkit::types::TestRun;

    type TestTypes = circular_testkit::types::TestTypes<ProductPayload>;

    fn folded(value: ProductValue) -> FoldedConfig {
        FoldedConfig::minted(ActorType::Text, value)
    }

    #[test]
    fn json_format_validates_syntax_and_emits_on_start_when_enabled() {
        let bad = folded(
            ProductValue::object([
                ("format", ProductValue::string("json")),
                ("text", ProductValue::string("{broken")),
            ])
            .unwrap(),
        );
        assert_eq!(
            TextFactory::<TestTypes>::create(&bad, &()).err(),
            Some(TextFactoryError::InvalidJson)
        );

        let good = folded(
            ProductValue::object([
                ("format", ProductValue::string("json")),
                ("emit_on_start", ProductValue::Bool(true)),
                ("text", ProductValue::string(r#"{"count":7}"#)),
            ])
            .unwrap(),
        );
        let mut actor = TextFactory::<TestTypes>::create(&good, &()).unwrap();
        let named = NamedActorId::new(ScopeId::root(), PlanName::from_normalized("text"));
        let generations = GenerationVector::for_actor(
            named.as_scoped(),
            vec![Generation::new(0)].into_boxed_slice(),
        )
        .unwrap();
        let incarnation =
            Incarnation::new(TestRun::default(), named.as_scoped().clone(), generations);
        let id: ActorId = named.as_actor_id();
        let cfg = Config::default();
        let ctx = ActorContext::new(&id, &incarnation, &cfg, &());

        let opened =
            <TextActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_lifecycle(
                &mut actor,
                ActorLifecycle::Opened,
                &ctx,
            );
        match opened.as_slice() {
            [ActorEffect::Emit { port, payload, .. }] => {
                assert_eq!(port.as_str(), "text");
                assert_eq!(
                    payload.value(),
                    &ProductValue::object([("count", ProductValue::Int(7))]).unwrap()
                );
            }
            other => panic!("expected startup emission, got {other:?}"),
        }
    }

    #[test]
    fn json_and_text_set_parse_or_reject_out_of_domain_inputs() {
        let json_cfg = folded(
            ProductValue::object([
                ("format", ProductValue::string("json")),
                ("emit_on_start", ProductValue::Bool(false)),
                ("text", ProductValue::string(r#"{"initial":true}"#)),
            ])
            .unwrap(),
        );
        let mut json_actor = TextFactory::<TestTypes>::create(&json_cfg, &()).unwrap();

        assert_eq!(
            json_actor.apply_set(&ProductValue::string(r#"{"updated":42}"#)),
            Ok(())
        );
        assert_eq!(
            json_actor.current().value(),
            &ProductValue::object([("updated", ProductValue::Int(42))]).unwrap()
        );

        assert_eq!(
            json_actor.apply_set(&ProductValue::bytes(br#"[1,true]"#.to_vec())),
            Ok(())
        );
        assert_eq!(
            json_actor.current().value(),
            &ProductValue::array([ProductValue::Int(1), ProductValue::Bool(true)])
        );

        let structured = ProductValue::object([("direct", ProductValue::Bool(true))]).unwrap();
        assert_eq!(json_actor.apply_set(&structured), Ok(()));
        assert_eq!(json_actor.current().value(), &structured);

        assert_eq!(
            json_actor.apply_set(&ProductValue::string("{broken")),
            Err(ProcessingCause::InputOutOfDomain)
        );
        assert_eq!(
            json_actor.apply_set(&ProductValue::bytes(b"{broken".to_vec())),
            Err(ProcessingCause::InputOutOfDomain)
        );
        assert_eq!(json_actor.current().value(), &structured);

        let text_cfg = folded(
            ProductValue::object([
                ("format", ProductValue::string("text")),
                ("emit_on_start", ProductValue::Bool(false)),
                ("text", ProductValue::string("seed")),
            ])
            .unwrap(),
        );
        let mut text_actor = TextFactory::<TestTypes>::create(&text_cfg, &()).unwrap();
        assert_eq!(
            text_actor.apply_set(&ProductValue::bytes(b"from-bytes".to_vec())),
            Ok(())
        );
        assert_eq!(
            text_actor.current().value(),
            &ProductValue::string("from-bytes")
        );
        assert_eq!(
            text_actor.apply_set(&ProductValue::bytes(vec![0xff, 0xfe])),
            Err(ProcessingCause::InputOutOfDomain)
        );
        assert_eq!(
            text_actor.apply_set(&ProductValue::Int(9)),
            Err(ProcessingCause::InputOutOfDomain)
        );
        assert_eq!(
            text_actor.current().value(),
            &ProductValue::string("from-bytes")
        );
    }
}
