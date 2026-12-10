//! Edge programs compiled during flattening, shared by live inlets and replay prediction.
use std::sync::Arc;

use circular_actors::{CompiledDecoder, ParseConfig, ProductPayload};
use circular_expr::snippet::Snippet;
use circular_plan::{EdgeId, PreprocessChain, PreprocessKind, PreprocessStep};
use circular_runtime::ProcessingCause;

use crate::authoring_assembly::rejection::ConfigFault;
use crate::run_graph::GraphError;

#[derive(Debug)]
pub enum CompiledStep {
    Map(Snippet),
    Filter(Snippet),
    Bang,
    Parse(ParseConfig, CompiledDecoder),
    Flatten(circular_actors::flatten::FlattenConfig),
    Encode(circular_actors::encode_config::EncodeConfig),
}

impl CompiledStep {
    pub(crate) fn compile(step: &PreprocessStep) -> Result<Self, ConfigFault> {
        let value = crate::activation_config::fold_preprocess_config(step.config())
            .map_err(ConfigFault::PreprocessFold)?;
        Ok(match step.kind() {
            PreprocessKind::Map => {
                Self::Map(circular_actors::accept_transform(&value).map_err(ConfigFault::Map)?)
            }
            PreprocessKind::Filter => Self::Filter(
                circular_actors::accept_predicate(&value).map_err(ConfigFault::Filter)?,
            ),
            PreprocessKind::Bang => {
                circular_actors::reject_nonempty_config(&value).map_err(ConfigFault::Bang)?;
                Self::Bang
            }
            PreprocessKind::Flatten => Self::Flatten(
                circular_actors::flatten::FlattenConfig::from_value(&value)
                    .map_err(ConfigFault::Flatten)?,
            ),
            PreprocessKind::Encode => Self::Encode(
                circular_actors::encode_config::EncodeConfig::from_value(&value)
                    .map_err(ConfigFault::Encode)?,
            ),
            PreprocessKind::Parse => {
                let config = ParseConfig::from_value(&value).map_err(ConfigFault::Parse)?;
                let decoder = CompiledDecoder::compile(config.decoder())
                    .map_err(|error| ConfigFault::PreprocessFold(error.to_string()))?;
                Self::Parse(config, decoder)
            }
        })
    }

    /// Wire type rules, preserving the former unary flow algebra. Map's
    /// item is inferred by the same Snippet that evaluates its payload.
    pub(crate) fn flows(&self) -> (circular_actors::Flow, circular_actors::Flow) {
        use circular_actors::{BaseShape, Flow, Name, Shape};
        let variable = Shape::Var(Name::from_static("T"));
        let (input, output) = match self {
            Self::Map(snippet) => {
                let output = circular_actors::types::from_unnamed_shape(
                    &snippet.output_shape(&circular_actors::map_config::shape_env(&variable)),
                );
                (variable, output)
            }
            Self::Filter(_) => (variable.clone(), variable),
            Self::Bang => (Shape::Any, Shape::Base(BaseShape::Null)),
            Self::Flatten(config) => config.shapes(),
            Self::Encode(config) => config.shapes(),
            Self::Parse(config, _) => config.shapes(),
        };
        (Flow::Stream(input), Flow::Stream(output))
    }
}

#[derive(Clone, Debug, Default)]
pub struct CompiledPreprocess {
    source: Arc<PreprocessChain>,
    steps: Arc<[Arc<CompiledStep>]>,
    failure_points: Arc<[circular_runtime::PreprocessFailurePoint]>,
}

impl PartialEq for CompiledPreprocess {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source && self.failure_points == other.failure_points
    }
}
impl Eq for CompiledPreprocess {}

#[cfg(test)]
thread_local! { pub(crate) static COMPILE_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

impl CompiledPreprocess {
    pub(crate) fn compile(edge: &EdgeId, chain: &PreprocessChain) -> Result<Self, GraphError> {
        #[cfg(test)]
        COMPILE_COUNT.with(|count| count.set(count.get() + usize::from(!chain.steps().is_empty())));
        let mut steps = Vec::new();
        for (index, step) in chain.steps().iter().enumerate() {
            steps.push(Arc::new(CompiledStep::compile(step).map_err(|detail| {
                GraphError::PreprocessInvariant {
                    edge: Box::new(edge.clone()),
                    step: index,
                    detail: crate::activation_config::config_rejection(
                        match edge {
                            EdgeId::Declared { to, .. } => to.actor(),
                            EdgeId::Outcome { target } | EdgeId::ConfigReference { target, .. } => {
                                target
                            }
                        },
                        &format!("preprocess[{index}].config"),
                        step.config(),
                        detail,
                    ),
                }
            })?));
        }
        Ok(Self {
            source: Arc::new(chain.clone()),
            steps: steps.into(),
            failure_points: chain
                .steps()
                .iter()
                .enumerate()
                .map(|(index, step)| circular_runtime::PreprocessFailurePoint {
                    edge: edge.clone(),
                    index,
                    kind: step.kind(),
                    code: None,
                })
                .collect(),
        })
    }

    /// Bind the authored instruction locations to this routed edge's canonical coordinates.
    pub(crate) fn for_edge(&self, edge: &EdgeId) -> Self {
        let mut program = self.clone();
        program.failure_points = self
            .failure_points
            .iter()
            .cloned()
            .map(|mut point| {
                point.edge = edge.clone();
                point
            })
            .collect();
        program
    }

    pub(crate) fn then(&self, next: &Self) -> Self {
        Self {
            source: Arc::new(PreprocessChain::new(
                self.source
                    .steps()
                    .iter()
                    .chain(next.source.steps())
                    .cloned()
                    .collect::<Vec<_>>(),
            )),
            failure_points: self
                .failure_points
                .iter()
                .chain(next.failure_points.iter())
                .cloned()
                .collect(),
            steps: self
                .steps
                .iter()
                .chain(next.steps.iter())
                .cloned()
                .collect(),
        }
    }

    pub(crate) fn step_location(
        &self,
        step: usize,
    ) -> Option<&circular_runtime::PreprocessFailurePoint> {
        self.failure_points.get(step)
    }

    /// Err skips the remaining program, preserving the value the failed step received and the
    /// first reason. This is rerun from each raw recorded arrival, in its admitted revision.
    pub(crate) fn apply<D: InletPreprocess + Clone>(&self, input: &D) -> Vec<Element<D>> {
        let mut values = vec![Element::Input(
            input.clone(),
            circular_runtime::EnvelopeResult::Ok,
        )];
        for (index, step) in self.steps().iter().enumerate() {
            let mut next = Vec::new();
            for element in values {
                let Element::Input(payload, tag) = element else {
                    next.push(element);
                    continue;
                };
                if matches!(tag, circular_runtime::EnvelopeResult::Err { .. }) {
                    next.push(Element::Input(payload, tag));
                    continue;
                }
                match payload.apply(step) {
                    StepVerdict::Emitted(value) => next.push(Element::Input(value, tag)),
                    StepVerdict::Batch(batch) => {
                        next.extend(batch.into_iter().map(|v| Element::Input(v, tag.clone())))
                    }
                    StepVerdict::Suppressed => next.push(Element::Suppressed { step: index }),
                    StepVerdict::Failed(detail) => next.push(Element::Input(
                        payload,
                        circular_runtime::EnvelopeResult::Err {
                            reason: circular_runtime::DeadLetterReason::Processing(
                                ProcessingCause::InputOutOfDomain,
                            ),
                            failure_point: self.failure_points.get(index).cloned().map(
                                |mut point| {
                                    point.code = detail.map(|detail| detail.code().to_owned());
                                    point
                                },
                            ),
                        },
                    )),
                }
            }
            values = next;
        }
        values
    }

    pub(crate) fn apply_result_to_inlet<D: InletPreprocess + Clone>(
        &self,
        input: &D,
        result: &circular_runtime::EnvelopeResult,
        accepts_result: bool,
    ) -> Vec<Element<D>> {
        let evaluated = match result {
            circular_runtime::EnvelopeResult::Ok => self.apply(input),
            circular_runtime::EnvelopeResult::Err { .. } => {
                vec![Element::Input(input.clone(), result.clone())]
            }
        };
        evaluated
            .into_iter()
            .map(|element| {
                let Element::Input(payload, result) = element else {
                    return element;
                };
                match result {
                    circular_runtime::EnvelopeResult::Err {
                        reason: circular_runtime::DeadLetterReason::Processing(cause),
                        failure_point,
                    } if !accepts_result => Element::Failed {
                        subject: payload,
                        cause,
                        point: failure_point,
                    },
                    result @ circular_runtime::EnvelopeResult::Err { .. } if accepts_result => {
                        Element::Input(input.clone(), result)
                    }
                    result => Element::Input(payload, result),
                }
            })
            .collect()
    }

    pub(crate) fn steps(&self) -> &[Arc<CompiledStep>] {
        &self.steps
    }
}

pub enum Element<D> {
    Input(D, circular_runtime::EnvelopeResult),
    Failed {
        subject: D,
        cause: ProcessingCause,
        point: Option<circular_runtime::PreprocessFailurePoint>,
    },
    Suppressed { step: usize },
}

pub enum StepVerdict<D> {
    Emitted(D),
    Batch(Vec<D>),
    Suppressed,
    Failed(Option<circular_actors::FailureDetail>),
}

pub trait InletPreprocess: Sized {
    fn apply(&self, step: &CompiledStep) -> StepVerdict<Self>;
}

impl InletPreprocess for ProductPayload {
    fn apply(&self, step: &CompiledStep) -> StepVerdict<Self> {
        use crate::activation_detail::preprocess;
        match step {
            CompiledStep::Flatten(config) => match config.expand(self) {
                Ok(values) => StepVerdict::Batch(values),
                Err(failure) => StepVerdict::Failed(Some(preprocess::flatten(failure))),
            },
            CompiledStep::Map(snippet) => match circular_actors::map_event(snippet, self) {
                Ok(payload) => StepVerdict::Emitted(payload),
                Err(failure) => StepVerdict::Failed(Some(preprocess::map(&failure))),
            },
            CompiledStep::Filter(snippet) => match circular_actors::filter_event(snippet, self) {
                Ok(true) => StepVerdict::Emitted(self.clone()),
                Ok(false) => StepVerdict::Suppressed,
                Err(failure) => StepVerdict::Failed(Some(preprocess::filter(&failure))),
            },
            CompiledStep::Bang => StepVerdict::Emitted(circular_actors::bang_event()),
            CompiledStep::Encode(config) => match config.encode(self) {
                Some(payload) => StepVerdict::Emitted(payload),
                None => StepVerdict::Failed(None),
            },
            CompiledStep::Parse(config, decoder) => {
                match circular_actors::parse_event(config, decoder, self) {
                    Ok(payload) => StepVerdict::Emitted(payload),
                    Err(failure) => StepVerdict::Failed(Some(preprocess::parse(&failure))),
                }
            }
        }
    }
}

#[cfg(test)]
macro_rules! identity {
    ($($ty:ty),*) => { $(impl InletPreprocess for $ty {
        fn apply(&self, _: &CompiledStep) -> StepVerdict<Self> { StepVerdict::Emitted(self.clone()) }
    })* };
}
#[cfg(test)]
identity!(i64, (), &str, circular_core::Value);
#[cfg(test)]
impl<N: Clone> InletPreprocess for circular_core::Payload<N, i64> {
    fn apply(&self, _: &CompiledStep) -> StepVerdict<Self> {
        StepVerdict::Emitted(self.clone())
    }
}

#[cfg(test)]
mod result_tests {
    use super::*;
    use circular_actors::{GroundShape, Shape};
    use circular_core::Value;
    use circular_runtime::{DeadLetterReason, EnvelopeResult};

    fn program(steps: Vec<CompiledStep>) -> CompiledPreprocess {
        CompiledPreprocess {
            source: Arc::default(),
            steps: steps.into_iter().map(Arc::new).collect(),
            failure_points: Arc::default(),
        }
    }
    fn map(text: &str) -> CompiledStep {
        CompiledStep::Map(
            circular_actors::accept_transform(
                &Value::object([("transform", Value::string(text))]).unwrap(),
            )
            .unwrap(),
        )
    }
    fn filter(text: &str) -> CompiledStep {
        CompiledStep::Filter(
            circular_actors::accept_predicate(
                &Value::object([("predicate", Value::string(text))]).unwrap(),
            )
            .unwrap(),
        )
    }
    fn parse() -> CompiledStep {
        let config = ParseConfig::from_value(
            &Value::object([
                ("decoder", Value::string("json")),
                ("field", Value::string("raw")),
            ])
            .unwrap(),
        )
        .unwrap();
        let decoder = CompiledDecoder::compile(config.decoder()).unwrap();
        CompiledStep::Parse(config, decoder)
    }
    fn payload(value: Value) -> ProductPayload {
        ProductPayload::new(GroundShape::try_new(Shape::Any).unwrap(), value)
    }

    fn flatten(at: &str) -> CompiledStep {
        CompiledStep::Flatten(
            circular_actors::flatten::FlattenConfig::from_value(
                &Value::object([("at", Value::array([Value::string(at)]))]).unwrap(),
            )
            .unwrap(),
        )
    }
    fn object(entries: &[(&str, Value)]) -> Value {
        Value::object(entries.iter().cloned()).unwrap()
    }

    fn encode(field: Option<&str>) -> CompiledStep {
        let mut config = vec![("encoder", Value::string("json"))];
        if let Some(field) = field {
            config.push(("field", Value::string(field)));
        }
        CompiledStep::Encode(
            circular_actors::encode_config::EncodeConfig::from_value(
                &Value::object(config).unwrap(),
            )
            .unwrap(),
        )
    }

    #[test]
    fn encode_parse_roundtrip_preserves_generated_json_values() {
        let parse_config = ParseConfig::from_value(&object(&[
            ("decoder", Value::string("json")),
            ("field", Value::string("x")),
        ]))
        .unwrap();
        let chain = program(vec![
            encode(Some("x")),
            CompiledStep::Parse(
                parse_config,
                CompiledDecoder::compile(&circular_actors::parse_config::Decoder::Json).unwrap(),
            ),
        ]);
        let mut values = vec![
            Value::Null,
            Value::Bool(false),
            Value::Bool(true),
            Value::int(i64::MIN),
            Value::int(i64::MAX),
            Value::float(-0.0),
            Value::float(f64::MIN_POSITIVE),
            Value::float(f64::MAX),
            Value::string("한글\n\"\\"),
            Value::array([]),
            object(&[]),
        ];
        for n in 0..256u64 {
            values.push(Value::int(n as i64 - 128));
            values.push(Value::float(f64::from_bits(n << 44)));
            values.push(Value::float(n as f64 / 37.0));
            values.push(Value::string(format!("값{n}")));
        }
        for v in values {
            for v in [
                v.clone(),
                Value::array([v.clone(), Value::Bool(true)]),
                object(&[("nested", v)]),
            ] {
                let expected = object(&[("x", v)]);
                let input = payload(object(&[("x", expected.clone())]));
                let items = chain.apply(&input);
                assert_eq!(items.len(), 1);
                let Element::Input(output, result) = &items[0] else {
                    panic!("input")
                };
                assert_eq!(*result, EnvelopeResult::Ok);
                assert_eq!(output.value(), &expected);
            }
        }
    }

    #[test]
    fn encode_json_is_compact_utf8_and_preserves_other_fields() {
        let input = payload(object(&[
            ("z", Value::int(1)),
            ("a", Value::string("한글")),
        ]));
        let StepVerdict::Emitted(output) = input.apply(&encode(None)) else {
            panic!("JSON text")
        };
        assert_eq!(output.value(), &Value::string(r#"{"a":"한글","z":1}"#));
        let input = payload(object(&[
            ("x", input.value().clone()),
            ("kept", Value::bytes([0xff])),
        ]));
        let StepVerdict::Emitted(output) = input.apply(&encode(Some("x"))) else {
            panic!("JSON field")
        };
        assert_eq!(
            output.value(),
            &object(&[
                ("x", Value::string(r#"{"a":"한글","z":1}"#)),
                ("kept", Value::bytes([0xff]))
            ])
        );
    }

    #[test]
    fn encode_selected_field_requires_an_existing_object_member() {
        for value in [Value::Null, object(&[("other", Value::int(1))])] {
            assert!(matches!(
                payload(value).apply(&encode(Some("x"))),
                StepVerdict::Failed(None)
            ));
        }
        for config in [
            object(&[]),
            object(&[("encoder", Value::string("yaml"))]),
            object(&[("encoder", Value::string("json")), ("field", Value::int(1))]),
        ] {
            assert!(circular_actors::encode_config::EncodeConfig::from_value(&config).is_err());
        }
    }

    #[test]
    fn encode_outside_json_domain_is_processing_at_encode() {
        use circular_plan::{Config, PreprocessStep};
        let actor = circular_plan::NamedActorId::new(
            circular_plan::ScopeId::root(),
            circular_plan::Name::from_normalized("sink"),
        );
        let edge = EdgeId::Outcome { target: actor };
        let chain = CompiledPreprocess::compile(
            &edge,
            &PreprocessChain::new(vec![PreprocessStep::new(
                PreprocessKind::Encode,
                Config::from_wire_value(&object(&[("encoder", Value::string("json"))])).unwrap(),
            )]),
        )
        .unwrap();
        for value in [
            Value::uint(1),
            Value::bytes([1]),
            Value::float(f64::NAN),
            Value::float(f64::INFINITY),
            Value::float(f64::NEG_INFINITY),
            object(&[("nested", Value::uint(1))]),
        ] {
            let input = payload(value);
            let items = chain.apply_result_to_inlet(&input, &EnvelopeResult::Ok, false);
            let [
                Element::Failed {
                    cause,
                    point: Some(point),
                    subject,
                },
            ] = items.as_slice()
            else {
                panic!("ordinary inlet settles one dead letter")
            };
            assert_eq!(*cause, ProcessingCause::InputOutOfDomain);
            assert_eq!(point.kind.as_str(), "encode");
            assert_eq!(point.code, None);
            assert_eq!(subject.value(), input.value());
        }
    }

    #[test]
    fn result_failures_skip_the_remaining_chain_and_preserve_the_first_error() {
        let input = payload(
            Value::object([("raw", Value::string("{")), ("exit", Value::uint(0))]).unwrap(),
        );
        for step in [parse(), map("event.missing"), filter("event.exit != 'x'")] {
            let chain = program(vec![
                step,
                CompiledStep::Bang,
                filter("false"),
                map("event.missing"),
            ]);
            let elements = chain.apply(&input);
            let [Element::Input(actual, result)] = elements.as_slice() else {
                panic!("one element: {}", elements.len());
            };
            assert_eq!(actual, &input, "no later transform may touch Err");
            assert_eq!(
                result,
                &EnvelopeResult::Err {
                    reason: DeadLetterReason::Processing(ProcessingCause::InputOutOfDomain),
                    failure_point: None,
                }
            );
        }
    }
    #[test]
    fn result_false_is_suppressed_and_success_keeps_its_payload_type() {
        assert!(matches!(
            program(vec![filter("false"), map("event.missing")])
                .apply(&payload(Value::int(1)))
                .as_slice(),
            [Element::Suppressed { step: 0 }]
        ));
        let input = payload(Value::object([("raw", Value::string("{\"n\":21}"))]).unwrap());
        let elements = program(vec![parse(), map("event.n * 2")]).apply(&input);
        let [Element::Input(output, result)] = elements.as_slice() else {
            panic!("one element: {}", elements.len());
        };
        assert_eq!(output.value(), &Value::int(42));
        assert_eq!(result, &EnvelopeResult::Ok);
    }

    fn split(
        chain: &CompiledPreprocess,
        input: &ProductPayload,
        result: &EnvelopeResult,
        accepts_result: bool,
    ) -> (Vec<Value>, Vec<Value>) {
        let elements = chain.apply_result_to_inlet(input, result, accepts_result);
        let mut inputs = Vec::new();
        let mut failures = Vec::new();
        for element in elements {
            match element {
                Element::Suppressed { .. } => {}
                Element::Input(payload, result) => {
                    assert_eq!(result, EnvelopeResult::Ok);
                    inputs.push(payload.value().clone());
                }
                Element::Failed { subject, cause, .. } => {
                    assert_eq!(cause, ProcessingCause::InputOutOfDomain);
                    failures.push(subject.value().clone());
                }
            }
        }
        (inputs, failures)
    }
}
