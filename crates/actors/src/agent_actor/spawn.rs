
use super::AgentFactoryError;
use super::spawn_session::Stage;
use crate::actor_support::{answer_err, outcome_subject};
use crate::config::{HarnessName, Slot, Spelled};
use crate::{ActorType, BaseShape, GroundShape, ProductPayload, ProductValue, Shape};
use circular_core::PortId;
use circular_runtime::{
    ActorContext, ActorEffects, ActorInput, ActorTypes, AgentHarnessName, AgentInvokeSpec,
    AgentPayload, AgentProgressRecord, AgentStepNext, AgentStepRequest, AgentStepResult,
    AgentToolCall, Effect, EffectOutcome, FoldedConfig, OutcomePayload, ProcessingCause, ToolName,
    classify_effect_failure,
};
use std::collections::BTreeSet;

pub(super) fn port(name: &str) -> PortId {
    PortId::try_new(name).expect("registered agent port names are canonical")
}

pub(super) fn payload_shape(shape: Shape) -> GroundShape {
    GroundShape::try_new(shape).expect("agent product shapes contain no variables")
}

pub(super) fn out_of_domain(subject: &ProductPayload) -> ActorEffects<ProductPayload> {
    ActorEffects::reject(subject.clone(), ProcessingCause::InputOutOfDomain)
}

pub(super) fn failed_turn(cause: ProcessingCause) -> ActorEffects<ProductPayload> {
    answer_err("result", outcome_subject(), cause)
}

pub(super) fn outcome_cause(
    result: &Result<OutcomePayload, circular_runtime::EffectFailure>,
) -> ProcessingCause {
    match result {
        Err(failure) => classify_effect_failure(failure.clone()),
        Ok(_) => ProcessingCause::InputOutOfDomain,
    }
}

pub(super) fn bytes_payload(bytes: &[u8]) -> ProductPayload {
    ProductPayload::new(
        payload_shape(Shape::Base(BaseShape::Bytes)),
        ProductValue::Bytes(bytes.to_vec()),
    )
}

/// Strings and bytes pass as UTF-8 prompt bytes; structured Object/Array events (e.g. webhook,
/// form) serialize canonically as JSON text; Null and bare scalar primitives are rejected.
pub(super) fn turn_payload(payload: &ProductPayload) -> Option<AgentPayload> {
    match payload.value() {
        ProductValue::Bytes(bytes) => Some(AgentPayload::new(bytes.clone())),
        ProductValue::String(text) => Some(AgentPayload::new(text.as_bytes().to_vec())),
        ProductValue::Object(_) | ProductValue::Array(_) => {
            let json = crate::parse_config::value_json(payload.value())?;
            let encoded = serde_json::to_vec(&json).ok()?;
            Some(AgentPayload::new(encoded))
        }
        _ => None,
    }
}

circular_core::closed_table! {
    pub enum AgentResultKind {
        Text => "text",
        Bytes => "bytes",
        Json => "json",
    }
}

pub const AGENT_RESULT_FIELD: &str = "result";

impl AgentResultKind {
    #[must_use]
    pub fn shape(self) -> Shape {
        match self {
            Self::Text => Shape::Base(BaseShape::String),
            Self::Bytes => Shape::Base(BaseShape::Bytes),
            Self::Json => Shape::Any,
        }
    }

    pub(super) fn payload(self, output: &[u8]) -> Option<ProductPayload> {
        match self {
            Self::Text => {
                let text = String::from_utf8(output.to_vec()).ok()?;
                Some(ProductPayload::new(
                    payload_shape(Shape::Base(BaseShape::String)),
                    ProductValue::String(text),
                ))
            }
            Self::Bytes => Some(bytes_payload(output)),
            Self::Json => {
                let parsed: serde_json::Value = serde_json::from_slice(output).ok()?;
                let value = crate::parse_config::json_value(parsed).ok()?;
                Some(ProductPayload::new(payload_shape(Shape::Any), value))
            }
        }
    }
}

#[must_use]
pub fn agent_result_kind_arms() -> Vec<(&'static str, Shape)> {
    [
        AgentResultKind::Text,
        AgentResultKind::Bytes,
        AgentResultKind::Json,
    ]
    .into_iter()
    .map(|kind| (kind.as_str(), kind.shape()))
    .collect()
}

/// Identifier accepted for a declared harness and its state-directory file stem.
pub fn is_harness_identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

pub(super) fn read_harness(
    schema: &crate::config::ConfigSchema,
    fields: &mut circular_core::Fields<'_>,
) -> Result<AgentHarnessName, AgentFactoryError> {
    let name = schema.read(fields, &HARNESS)?;
    if is_harness_identifier(name.as_str()) {
        Ok(name)
    } else {
        Err(AgentFactoryError::InvalidConfig {
            slot: Some("harness"),
        })
    }
}

pub(crate) const HARNESS: Slot<HarnessName> = Slot::new("harness", HarnessName);

pub(crate) const RESULT: Slot<Spelled<AgentResultKind>> = Slot::new(
    AGENT_RESULT_FIELD,
    Spelled::new(&AgentResultKind::ALL, AgentResultKind::as_str),
);

#[must_use]
pub fn declared_harness(config: &FoldedConfig) -> Option<AgentHarnessName> {
    let value = config.for_type(ActorType::Agent).ok()?;
    let schema = crate::registration(ActorType::Agent).spec().config();
    let mut fields = circular_core::Fields::open(value).ok()?;
    read_harness(schema, &mut fields).ok()
}

pub(super) fn allowed_tool_policy(
    tools: &[ProductValue],
) -> Result<BTreeSet<ToolName>, AgentFactoryError> {
    let mut allowed = BTreeSet::new();
    for element in tools {
        let declaration = element.as_object().ok_or(AgentFactoryError::InvalidTools)?;
        if declaration
            .get("description")
            .is_some_and(|value| value.as_str().is_none())
            || declaration
                .get("input_schema")
                .is_some_and(|value| value.as_object().is_none())
        {
            return Err(AgentFactoryError::InvalidTools);
        }
        let name = declaration
            .get("name")
            .and_then(ProductValue::as_str)
            .ok_or(AgentFactoryError::InvalidTools)?;
        let name = ToolName::try_from_normalized(name.to_owned())
            .map_err(|_| AgentFactoryError::InvalidTools)?;
        allowed.insert(name);
    }
    Ok(allowed)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentActorPhase {
    Ready,
    Invoking { request: AgentStepRequest },
    AwaitingTool { call: AgentToolCall },
}

pub(super) struct TurnState {
    pub(super) harness: AgentHarnessName,
    /// The transport the session opens, which assembly gives with `enable_session`; none
    /// before the session is enabled.
    pub(super) transport: Option<crate::agent_actor::AgentTransport>,
    pub(super) grant: circular_runtime::Granted<circular_runtime::AgentHarness>,
    pub(super) allowed_tools: BTreeSet<ToolName>,
    pub(super) result_kind: AgentResultKind,
    pub(super) session: Option<circular_runtime::AgentSessionId>,
    pub(super) phase: AgentActorPhase,
    pub(super) live: Option<super::spawn_session::SessionState>,
    pub(super) controlled: bool,
}

impl TurnState {
    #[cfg(test)]
    pub(crate) fn for_test(
        harness: AgentHarnessName,
        grant: circular_runtime::Granted<circular_runtime::AgentHarness>,
    ) -> Self {
        Self {
            harness,
            transport: None,
            grant,
            allowed_tools: BTreeSet::new(),
            result_kind: AgentResultKind::Bytes,
            session: None,
            phase: AgentActorPhase::Ready,
            live: None,
            controlled: false,
        }
    }

    pub(super) fn tool_allowed(&self, tool: &ToolName) -> bool {
        self.allowed_tools.contains(tool)
    }

    fn invoke(&mut self, request: AgentStepRequest) -> ActorEffects<ProductPayload> {
        let session = self
            .session
            .as_ref()
            .filter(|session| session.harness() == &self.harness)
            .cloned();
        let invoke = AgentInvokeSpec::try_new(self.harness.clone(), session, request.clone())
            .expect("actor keeps session and request identities aligned");
        self.phase = AgentActorPhase::Invoking { request };
        ActorEffects::external(Effect::agent_invoke(self.grant, None, invoke))
    }

    fn accept_turn(&mut self, payload: &ProductPayload) -> ActorEffects<ProductPayload> {
        match turn_payload(payload) {
            Some(turn) => self.invoke(AgentStepRequest::user_turn(turn)),
            None => answer_err("result", payload.clone(), ProcessingCause::InputOutOfDomain),
        }
    }

    pub(super) fn emit_progress(records: &[AgentProgressRecord]) -> ActorEffects<ProductPayload> {
        records
            .iter()
            .fold(ActorEffects::empty(), |effects, record| {
                let decoded = circular_core::decode(
                    record.payload().as_bytes(),
                    circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
                );
                let effect = match decoded {
                    Ok(value @ ProductValue::Object(_)) => ActorEffects::emit(
                        port("record"),
                        ProductPayload::new(
                            payload_shape(Shape::Object {
                                fields: crate::FieldMap::try_new(Vec::new())
                                    .expect("empty field map is unique"),
                                open: true,
                            }),
                            value,
                        ),
                    ),
                    _ => ActorEffects::reject(
                        bytes_payload(record.payload().as_bytes()),
                        ProcessingCause::InputOutOfDomain,
                    ),
                };
                effects.concat(effect)
            })
    }

    fn complete_invocation(&mut self, result: &AgentStepResult) -> ActorEffects<ProductPayload> {
        self.session = Some(result.session().clone());
        let mut effects = Self::emit_progress(result.progress());
        match result.next() {
            AgentStepNext::Final { output, .. } => {
                effects = match self.result_kind.payload(output.as_bytes()) {
                    Some(payload) => effects.concat(ActorEffects::emit(port("result"), payload)),
                    None => effects.concat(answer_err(
                        "result",
                        bytes_payload(output.as_bytes()),
                        ProcessingCause::InputOutOfDomain,
                    )),
                };
                self.phase = AgentActorPhase::Ready;
                effects
            }
            AgentStepNext::ToolRequest { call } if !self.tool_allowed(call.tool()) => {
                self.phase = AgentActorPhase::Ready;
                effects.concat(ActorEffects::singleton(
                    circular_runtime::ActorEffect::emit_result(
                        port("result"),
                        crate::agent_tool_wire::tool_failure_payload(call.id(), None),
                        circular_runtime::EnvelopeResult::Err {
                            reason: circular_runtime::DeadLetterReason::Processing(
                                ProcessingCause::DomainRejected,
                            ),
                            failure_point: None,
                        },
                    ),
                ))
            }
            AgentStepNext::ToolRequest { call } => {
                self.phase = AgentActorPhase::AwaitingTool { call: call.clone() };
                effects.concat(ActorEffects::emit(
                    port("tool_request"),
                    crate::agent_tool_wire::tool_call_payload(call),
                ))
            }
        }
    }
}

impl TurnState {
    pub(super) fn state_value(&self) -> ProductValue {
        if let Some(s) = &self.live {
            return ProductValue::array([
                s.resume
                    .as_ref()
                    .map_or(ProductValue::Null, ProductValue::string),
                s.accounts.value(),
                ProductValue::UInt(s.next_ref),
                ProductValue::UInt(s.gate.next_timer),
                ProductValue::array(s.gate.notices.clone()),
                s.stage.value(),
                ProductValue::Bool(s.closing),
                s.accepted.as_ref().map_or(ProductValue::Null, |turn| {
                    ProductValue::array([
                        ProductValue::UInt(turn.r#ref),
                        ProductValue::string(
                            turn.pending_text
                                .as_ref()
                                .expect("submitted turns have no checkpoint"),
                        ),
                    ])
                }),
                s.asked_value(),
                ProductValue::array(s.edit_inputs.iter().map(ProductValue::string)),
                s.refused.map_or(ProductValue::Null, |(status, at)| {
                    ProductValue::array([
                        ProductValue::string(status.as_str()),
                        ProductValue::UInt(at.millis()),
                    ])
                }),
            ]);
        }
        let session = self.session.as_ref().map_or(ProductValue::Null, |session| {
            ProductValue::array([
                ProductValue::string(session.harness().as_str()),
                ProductValue::Bytes(session.opaque().to_vec()),
            ])
        });
        let phase = match &self.phase {
            AgentActorPhase::Ready => ProductValue::array([ProductValue::UInt(0)]),
            AgentActorPhase::Invoking { .. } => {
                unreachable!("an invoking agent has no checkpoint")
            }
            AgentActorPhase::AwaitingTool { call } => ProductValue::array([
                ProductValue::UInt(2),
                ProductValue::Bytes(call.id().as_bytes().to_vec()),
                ProductValue::string(call.tool().as_str()),
                ProductValue::Bytes(call.arguments().as_bytes().to_vec()),
            ]),
        };
        ProductValue::array([session, phase])
    }

    pub(super) fn restore_value(
        &self,
        value: ProductValue,
    ) -> Option<(Option<circular_runtime::AgentSessionId>, AgentActorPhase)> {
        let ProductValue::Array(fields) = value else {
            return None;
        };
        let [session, phase] = <[ProductValue; 2]>::try_from(fields).ok()?;
        let session = match session {
            ProductValue::Null => None,
            ProductValue::Array(parts) => {
                let [harness, opaque] = <[ProductValue; 2]>::try_from(parts).ok()?;
                let harness =
                    AgentHarnessName::try_from_normalized(harness.as_str()?.to_owned()).ok()?;
                let ProductValue::Bytes(opaque) = opaque else {
                    return None;
                };
                Some(circular_runtime::AgentSessionId::new(harness, opaque))
            }
            _ => return None,
        };
        let ProductValue::Array(phase) = phase else {
            return None;
        };
        let mut phase = phase.into_iter();
        let phase = match (
            phase.next()?,
            phase.next(),
            phase.next(),
            phase.next(),
            phase.next(),
        ) {
            (ProductValue::UInt(0), None, None, None, None) => AgentActorPhase::Ready,
            (
                ProductValue::UInt(2),
                Some(ProductValue::Bytes(id)),
                Some(tool),
                Some(ProductValue::Bytes(arguments)),
                None,
            ) => AgentActorPhase::AwaitingTool {
                call: AgentToolCall::new(
                    circular_runtime::AgentToolCallId::try_from_bytes(id).ok()?,
                    ToolName::try_from_normalized(tool.as_str()?.to_owned()).ok()?,
                    AgentPayload::new(arguments),
                ),
            },
            _ => return None,
        };
        Some((session, phase))
    }
}

impl TurnState {
    pub(super) fn accepts(&self, inlet: &PortId) -> bool {
        if let Some(s) = &self.live {
            return inlet.as_str() != "turn"
                || (matches!(s.stage, Stage::Open | Stage::Closed(_))
                    && !s.busy()
                    && !s.input_dirty()
                    && !s.closing);
        }
        inlet.as_str() != "turn" || matches!(self.phase, AgentActorPhase::Ready)
    }

    pub(super) fn on_event<T: ActorTypes<Payload = ProductPayload>>(
        &mut self,
        input: &ActorInput<T::Event>,
        _context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload>
    where
        T::Event: crate::StampedEvent,
    {
        if self.live.is_some() {
            return self.session_input(
                crate::StampedEvent::recorded_instant(input.event()),
                |state| {
                    state.session_event(
                        input.inlet().as_str(),
                        input.payload::<T>(),
                        input.result(),
                        crate::StampedEvent::recorded_instant(input.event()),
                        input.arrival_index(),
                    )
                },
            );
        }
        if input.inlet().as_str() == "control" {
            return out_of_domain(input.payload::<T>());
        }
        if input.inlet() == &port("tool_result") {
            let Some(reply) = crate::agent_tool_wire::decode_tool_reply_call(input.payload::<T>())
            else {
                return out_of_domain(input.payload::<T>());
            };
            let AgentActorPhase::AwaitingTool { call } = &self.phase else {
                return out_of_domain(input.payload::<T>());
            };
            let expected = call.id().clone();
            if reply != expected {
                return out_of_domain(input.payload::<T>());
            }
            let Some(result) =
                crate::agent_tool_wire::decode_tool_result(input.payload::<T>(), input.result())
            else {
                self.phase = AgentActorPhase::Ready;
                let result = match input.result() {
                    circular_runtime::EnvelopeResult::Ok => circular_runtime::EnvelopeResult::Err {
                        reason: circular_runtime::DeadLetterReason::Processing(
                            ProcessingCause::InputOutOfDomain,
                        ),
                        failure_point: None,
                    },
                    result => result.clone(),
                };
                return ActorEffects::singleton(circular_runtime::ActorEffect::emit_result(
                    port("result"),
                    input.payload::<T>().clone(),
                    result,
                ));
            };
            let request = AgentStepRequest::tool_result(expected, result)
                .expect("call identity was checked immediately above");
            return self.invoke(request);
        }
        if input.inlet() != &port("turn") {
            return out_of_domain(input.payload::<T>());
        }
        self.accept_turn(input.payload::<T>())
    }

    pub(super) fn on_outcome<T: ActorTypes<Payload = ProductPayload>>(
        &mut self,
        outcome: &EffectOutcome<T::EffectId>,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        if self.live.is_some()
            && let Some(circular_runtime::EffectTerm::Edit { program }) = context.effect()
        {
            match outcome.result() {
                Ok(OutcomePayload::EditSubmitted { question }) => {
                    let text = self.live.as_mut().unwrap().fold_asked(
                        question.clone(),
                        super::spawn_session::Asked::Waiting(
                            context.recorded_instant().expect("recorded Edit outcome"),
                            program.clone(),
                        ),
                    );
                    return self.edit_replied(text, context.recorded_instant());
                }
                Err(failure) => {
                    let mut reply = serde_json::Map::new();
                    reply.insert("result".into(), "failed".into());
                    reply.insert("failure".into(), failure.kind_tag().into());
                    if matches!(failure, circular_runtime::EffectFailure::EditProgram) {
                        reply.insert(
                            "diagnostics".into(),
                            format!(
                                "{}.diagnostics.json",
                                program.strip_suffix(".ts").unwrap_or(program)
                            )
                            .into(),
                        );
                    }
                    let text = match context
                        .effect_identity()
                        .map(circular_runtime::EffectId::question)
                    {
                        Some(Ok(question)) => self.live.as_mut().unwrap().fold_asked(
                            question,
                            super::spawn_session::Asked::Failed(program.clone(), reply),
                        ),
                        _ => Some(super::spawn_session::edit_reply(program, reply)),
                    };
                    return self.edit_replied(text, context.recorded_instant());
                }
                _ => {
                    return ActorEffects::reject(
                        outcome_subject(),
                        ProcessingCause::OutcomeUnclaimed,
                    );
                }
            }
        }
        if self.live.is_some() {
            return self.session_input(context.recorded_instant(), |state| {
                state.session_outcome(outcome, context.effect(), context.recorded_instant())
            });
        }
        if !matches!(self.phase, AgentActorPhase::Invoking { .. }) {
            return ActorEffects::reject(outcome_subject(), ProcessingCause::OutcomeUnclaimed);
        }
        if let Ok(OutcomePayload::AgentStepResult(result)) = outcome.result() {
            return self.complete_invocation(result);
        }
        self.phase = AgentActorPhase::Ready;
        Self::emit_progress(outcome.failure_progress())
            .concat(failed_turn(outcome_cause(outcome.result())))
    }
}
