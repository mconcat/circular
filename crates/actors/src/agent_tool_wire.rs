
use crate::{BaseShape, GroundShape, Name, ProductPayload, ProductValue, Shape};
use circular_runtime::{
    AgentPayload, AgentToolCall, AgentToolCallId, AgentToolResult, ConcreteExternalEffectTag,
    ConcreteOutcomePayload, DeadLetterReason, EffectFailure, EnvelopeResult, ProcessResult,
    ProcessingCause, ToolName,
};

fn ground(shape: Shape) -> GroundShape {
    GroundShape::try_new(shape).expect("tool wire shapes contain no variables")
}

fn lenient_bytes(value: &ProductValue) -> Option<Vec<u8>> {
    match value {
        ProductValue::Bytes(bytes) => Some(bytes.clone()),
        ProductValue::String(text) => Some(text.as_bytes().to_vec()),
        _ => None,
    }
}

#[must_use]
pub fn tool_call_payload(call: &AgentToolCall) -> ProductPayload {
    ProductPayload::new(
        ground(Shape::Object {
            fields: crate::FieldMap::try_new(vec![
                (Name::from_static("id"), Shape::Base(BaseShape::Bytes)),
                (Name::from_static("tool"), Shape::Base(BaseShape::String)),
                (
                    Name::from_static("arguments"),
                    Shape::Base(BaseShape::Bytes),
                ),
            ])
            .expect("tool-call fields are unique"),
            open: false,
        }),
        ProductValue::object([
            ("id", ProductValue::Bytes(call.id().as_bytes().to_vec())),
            (
                "tool",
                ProductValue::String(call.tool().as_str().to_owned()),
            ),
            (
                "arguments",
                ProductValue::Bytes(call.arguments().as_bytes().to_vec()),
            ),
        ])
        .expect("tool-call fields are unique"),
    )
}

#[must_use]
pub fn decode_tool_call(payload: &ProductPayload) -> Option<AgentToolCall> {
    let object = payload.value().as_object()?;
    let id = decode_tool_call_id(payload)?;
    let tool = ToolName::try_from_normalized(object.get("tool")?.as_str()?.to_owned()).ok()?;
    let arguments = AgentPayload::new(lenient_bytes(object.get("arguments")?)?);
    Some(AgentToolCall::new(id, tool, arguments))
}

#[must_use]
pub fn decode_tool_call_id(payload: &ProductPayload) -> Option<AgentToolCallId> {
    read_call_id(payload, "id")
}

#[must_use]
pub fn decode_tool_reply_call(payload: &ProductPayload) -> Option<AgentToolCallId> {
    read_call_id(payload, "call")
}

fn read_call_id(payload: &ProductPayload, field: &str) -> Option<AgentToolCallId> {
    AgentToolCallId::try_from_bytes(lenient_bytes(payload.value().as_object()?.get(field)?)?).ok()
}

#[must_use]
pub fn tool_failure_payload(
    call: &AgentToolCallId,
    effect: Option<ConcreteExternalEffectTag>,
) -> ProductPayload {
    let mut fields = vec![(Name::from_static("call"), Shape::Base(BaseShape::Bytes))];
    let mut values = vec![("call", ProductValue::Bytes(call.as_bytes().to_vec()))];
    if let Some(effect) = effect {
        fields.push((Name::from_static("effect"), Shape::Base(BaseShape::String)));
        values.push(("effect", ProductValue::string(effect.as_str())));
    }
    ProductPayload::new(
        ground(Shape::Object {
            fields: crate::FieldMap::try_new(fields).expect("distinct fields"),
            open: false,
        }),
        ProductValue::object(values).expect("distinct fields"),
    )
}

#[must_use]
pub fn tool_result_payload(result: &AgentToolResult) -> ProductPayload {
    let value = match result.result() {
        Ok(ConcreteOutcomePayload::FileBytes(bytes)) => ProductValue::Bytes(bytes.to_vec()),
        Ok(ConcreteOutcomePayload::WrittenLength(length)) => ProductValue::UInt(*length),
        Ok(ConcreteOutcomePayload::ProcessResult(process)) => ProductValue::object([
            ("exit", ProductValue::Int(i64::from(process.exit_code()))),
            ("stdout", ProductValue::Bytes(process.stdout().to_vec())),
            ("stderr", ProductValue::Bytes(process.stderr().to_vec())),
            (
                "egress_denied",
                ProductValue::array(process.egress_denied().iter().map(|denial| {
                    ProductValue::object([
                        ("at", ProductValue::string(&denial.at)),
                        ("count", ProductValue::UInt(denial.count)),
                    ])
                    .expect("distinct denial fields")
                })),
            ),
            ("truncated", ProductValue::Bool(process.truncated())),
        ])
        .expect("distinct process fields"),
        Err(_) => return tool_failure_payload(result.call(), Some(result.effect())),
    };
    ProductPayload::new(
        ground(Shape::Object {
            fields: crate::FieldMap::try_new(vec![
                (Name::from_static("call"), Shape::Base(BaseShape::Bytes)),
                (Name::from_static("effect"), Shape::Base(BaseShape::String)),
                (Name::from_static("value"), Shape::Any),
            ])
            .expect("distinct result fields"),
            open: false,
        }),
        ProductValue::object([
            (
                "call",
                ProductValue::Bytes(result.call().as_bytes().to_vec()),
            ),
            ("effect", ProductValue::string(result.effect().as_str())),
            ("value", value),
        ])
        .expect("distinct result fields"),
    )
}

pub(crate) fn harness_tool_result(
    payload: &ProductPayload,
    result: &EnvelopeResult,
) -> ProductValue {
    let (ok, value) = match result {
        EnvelopeResult::Ok if decode_tool_result(payload, result).is_some() => (
            true,
            payload
                .value()
                .as_object()
                .unwrap()
                .get("value")
                .unwrap()
                .clone(),
        ),
        EnvelopeResult::Ok => (
            false,
            circular_runtime::failure_value::dead_letter_reason_value(
                &DeadLetterReason::Processing(ProcessingCause::InputOutOfDomain),
            ),
        ),
        EnvelopeResult::Err {
            reason,
            failure_point,
        } => (
            false,
            circular_runtime::failure_value::dead_letter_reason_with_failure_point(
                reason,
                failure_point.as_ref(),
            ),
        ),
    };
    ProductValue::object([("ok", ProductValue::Bool(ok)), ("value", value)])
        .expect("distinct harness fields")
}

#[must_use]
pub fn decode_tool_result(
    payload: &ProductPayload,
    result: &EnvelopeResult,
) -> Option<AgentToolResult> {
    let object = payload.value().as_object()?;
    let call = decode_tool_reply_call(payload)?;
    let effect = ConcreteExternalEffectTag::from_str(object.get("effect")?.as_str()?)?;
    if matches!(result, EnvelopeResult::Ok) {
        let value = object.get("value")?;
        let outcome = match effect {
            ConcreteExternalEffectTag::FileRead => {
                ConcreteOutcomePayload::FileBytes(value.as_bytes()?.to_vec().into())
            }
            ConcreteExternalEffectTag::FileWrite => {
                let ProductValue::UInt(length) = value else {
                    return None;
                };
                ConcreteOutcomePayload::WrittenLength(*length)
            }
            ConcreteExternalEffectTag::Spawn => {
                let process = value.as_object()?;
                let ProductValue::Int(exit) = process.get("exit")? else {
                    return None;
                };
                ConcreteOutcomePayload::ProcessResult(ProcessResult::direct(
                    i32::try_from(*exit).ok()?,
                    process.get("stdout")?.as_bytes()?.to_vec(),
                    process.get("stderr")?.as_bytes()?.to_vec(),
                    process
                        .get("egress_denied")?
                        .as_array()?
                        .iter()
                        .map(|entry| {
                            let entry = entry.as_object()?;
                            let ProductValue::UInt(count) = entry.get("count")? else {
                                return None;
                            };
                            Some(circular_runtime::EgressDenial {
                                at: entry.get("at")?.as_str()?.to_owned(),
                                count: *count,
                            })
                        })
                        .collect::<Option<Vec<_>>>()?,
                    process.get("truncated")?.as_bool()?,
                ))
            }
        };
        AgentToolResult::succeeded(call, effect, outcome).ok()
    } else {
        let failure = match result {
            EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(ProcessingCause::EffectFailed(failure)),
                ..
            } => failure.clone(),
            EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(ProcessingCause::ApprovalRequired),
                ..
            } => EffectFailure::ApprovalRequired,
            _ => return None,
        };
        Some(AgentToolResult::failed(call, effect, failure))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_runtime::{Capability, Divergence, InterpreterFault};

    fn call(id: &[u8]) -> AgentToolCall {
        AgentToolCall::new(
            AgentToolCallId::try_from_bytes(id.to_vec()).expect("nonempty call id"),
            ToolName::try_from_normalized("write-note".to_owned()).expect("nonempty tool"),
            AgentPayload::new(b"arguments".to_vec()),
        )
    }

    #[test]
    fn a_tool_call_round_trips_through_the_wire_payload() {
        let sent = call(b"call-1");
        let decoded =
            decode_tool_call(&tool_call_payload(&sent)).expect("encoded call decodes back");
        assert_eq!(decoded, sent);
    }

    #[test]
    fn every_success_payload_kind_round_trips() {
        let results = [
            AgentToolResult::succeeded(
                call(b"c1").id().clone(),
                ConcreteExternalEffectTag::FileRead,
                ConcreteOutcomePayload::FileBytes(b"contents".to_vec().into()),
            )
            .expect("matching pair"),
            AgentToolResult::succeeded(
                call(b"c2").id().clone(),
                ConcreteExternalEffectTag::FileWrite,
                ConcreteOutcomePayload::WrittenLength(16),
            )
            .expect("matching pair"),
            AgentToolResult::succeeded(
                call(b"c3").id().clone(),
                ConcreteExternalEffectTag::Spawn,
                ConcreteOutcomePayload::ProcessResult(ProcessResult::direct(
                    3,
                    b"out".to_vec(),
                    b"err".to_vec(),
                    [circular_runtime::EgressDenial {
                        at: "blocked.test:443".into(),
                        count: 3,
                    }],
                    true,
                )),
            )
            .expect("matching pair"),
        ];
        for sent in results {
            let decoded = decode_tool_result(&tool_result_payload(&sent), &EnvelopeResult::Ok)
                .expect("encoded result decodes back");
            assert_eq!(decoded, sent);
        }
    }

    #[test]
    fn failure_envelopes_preserve_the_original_details() {
        for failure in [
            EffectFailure::EndpointGone,
            EffectFailure::ApprovalRequired,
            EffectFailure::ApprovalDenied,
            EffectFailure::TransportTerminal,
            EffectFailure::TransportUnreached,
            EffectFailure::RemoteDeferred,
            EffectFailure::RetryExhausted { attempts: 7 },
            EffectFailure::HarnessRefused,
            EffectFailure::Diverged(Divergence::MissingRecord),
            EffectFailure::Diverged(Divergence::EffectMismatch),
            EffectFailure::InterpreterFault(InterpreterFault::NotFound),
        ]
        .into_iter()
        .chain(
            Capability::ALL
                .into_iter()
                .map(|capability| EffectFailure::ParameterDenied { capability }),
        ) {
            let sent = AgentToolResult::failed(
                call(b"c4").id().clone(),
                ConcreteExternalEffectTag::FileWrite,
                failure.clone(),
            );
            let envelope = EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(match &failure {
                    EffectFailure::ApprovalRequired => ProcessingCause::ApprovalRequired,
                    failure => ProcessingCause::EffectFailed(failure.clone()),
                }),
                failure_point: None,
            };
            let payload = tool_result_payload(&sent);
            assert_eq!(
                payload.value(),
                &ProductValue::object([
                    ("call", ProductValue::bytes(b"c4".to_vec())),
                    ("effect", ProductValue::string("file_write")),
                ])
                .unwrap()
            );
            let decoded =
                decode_tool_result(&payload, &envelope).expect("failure decodes without loss");
            assert_eq!(decoded.result(), &Err(failure));
        }
    }

    fn failure_input(effect: ProductValue) -> ProductPayload {
        ProductPayload::new(
            ground(Shape::Any),
            ProductValue::object([
                ("call", ProductValue::Bytes(b"recorded-call".to_vec())),
                ("effect", effect),
            ])
            .expect("distinct fields"),
        )
    }

    #[test]
    fn non_effect_failures_cannot_become_invocation_tool_results() {
        for cause in [
            ProcessingCause::DomainRejected,
            ProcessingCause::InputOutOfDomain,
        ] {
            let envelope = EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(cause),
                failure_point: None,
            };
            let input = failure_input(ProductValue::string("file_write"));
            assert!(decode_tool_reply_call(&input).is_some());
            assert_eq!(decode_tool_result(&input, &envelope), None);
        }
        for effect in [
            ProductValue::Null,
            ProductValue::UInt(1),
            ProductValue::string("unknown"),
        ] {
            let input = failure_input(effect);
            let envelope = EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(ProcessingCause::EffectFailed(
                    EffectFailure::EndpointGone,
                )),
                failure_point: None,
            };
            assert!(decode_tool_reply_call(&input).is_some());
            assert_eq!(decode_tool_result(&input, &envelope), None);
        }
    }

    #[test]
    fn recorded_interpreter_fault_is_not_reinterpreted_as_a_new_failure() {
        let envelope = EnvelopeResult::Err {
            reason: DeadLetterReason::Processing(ProcessingCause::EffectFailed(
                EffectFailure::InterpreterFault(InterpreterFault::NotFound),
            )),
            failure_point: None,
        };
        let result = decode_tool_result(
            &failure_input(ProductValue::string("file_write")),
            &envelope,
        )
        .unwrap();
        assert_eq!(
            result.result(),
            &Err(EffectFailure::InterpreterFault(InterpreterFault::NotFound))
        );
    }
}
