//! Recorded outcome values shared by actor.events, records and arrival.scan.
use circular_actors::FailureDetail;
use circular_core::{Boundary, Ceilings, Value};
use circular_runtime::*;

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::object(fields).expect("distinct outcome fields")
}
fn bytes(value: &[u8]) -> Value {
    Value::Bytes(value.to_vec())
}
fn progress(records: &[AgentProgressRecord]) -> Result<Value, FailureDetail> {
    records
        .iter()
        .map(|record| {
            match circular_core::decode(
                record.payload().as_bytes(),
                Ceilings::for_boundary(Boundary::Journal),
            ) {
                Ok(value @ Value::Object(_)) => Ok(value),
                Ok(_) => Err(FailureDetail::EFFECT_PROJECTION_PROGRESS_NOT_OBJECT),
                Err(error) => Err(FailureDetail::codec(&error)),
            }
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}
fn egress_denied(value: &[EgressDenial]) -> Value {
    Value::array(value.iter().map(|denial| {
        object([
            ("at", Value::string(&denial.at)),
            ("count", Value::UInt(denial.count)),
        ])
    }))
}
pub fn effect_key_value(value: &EffectId) -> Result<Value, FailureDetail> {
    let encoded = value
        .encode()
        .map_err(|_| FailureDetail::EFFECT_PROJECTION_INVALID_EFFECT_KEY)?;
    circular_core::decode(&encoded, Ceilings::for_boundary(Boundary::Identity))
        .map_err(|error| FailureDetail::codec(&error))
}

pub(super) fn body(
    result: &Result<OutcomePayload, EffectFailure>,
    failure_progress: &[AgentProgressRecord],
) -> Result<Value, FailureDetail> {
    Ok(match result {
        Ok(value) => object([
            ("ok", Value::Bool(true)),
            ("kind", Value::string(value.kind_tag())),
            ("value", success(value)?),
        ]),
        Err(failure) => object([
            ("ok", Value::Bool(false)),
            ("kind", Value::string(failure.kind_tag())),
            (
                "value",
                object([
                    ("tag", Value::UInt(failure.tag().into())),
                    ("detail", failure_value::effect_failure_detail(failure)),
                ]),
            ),
            ("failure_progress", progress(failure_progress)?),
        ]),
    })
}

fn success(value: &OutcomePayload) -> Result<Value, FailureDetail> {
    Ok(match value {
        OutcomePayload::FileBytes(value) => bytes(value),
        OutcomePayload::WrittenLength(value) => Value::UInt(*value),
        OutcomePayload::ProcessResult(value) => object([
            ("exit", Value::Int(value.exit_code().into())),
            ("stdout", bytes(value.stdout())),
            ("stderr", bytes(value.stderr())),
            ("egress_denied", egress_denied(value.egress_denied())),
            ("truncated", Value::Bool(value.truncated())),
        ]),
        OutcomePayload::HttpResponse(value) => object([
            ("status", Value::UInt(value.status().into())),
            ("body", bytes(value.body())),
            ("truncated", Value::Bool(value.truncated())),
            (
                "retry_after_seconds",
                value.retry_after_seconds().map_or(Value::Null, Value::UInt),
            ),
        ]),
        OutcomePayload::NotificationDelivered(value) => object([
            ("channel", Value::string(value.channel().as_str())),
            ("egress_denied", egress_denied(value.egress_denied())),
        ]),
        OutcomePayload::HarnessOpen { progress: records } => {
            object([("progress", progress(records)?)])
        }
        OutcomePayload::HarnessSend => Value::Null,
        OutcomePayload::EditSubmitted { question } => object([("question", bytes(question))]),
        OutcomePayload::AgentStepResult(value) => {
            let (tag, next) = match value.next() {
                AgentStepNext::Final { output, metadata } => (
                    1,
                    object([
                        ("output", bytes(output.as_bytes())),
                        ("metadata", bytes(metadata.as_bytes())),
                    ]),
                ),
                AgentStepNext::ToolRequest { call } => (
                    2,
                    object([
                        ("id", bytes(call.id().as_bytes())),
                        ("tool", Value::string(call.tool().as_str())),
                        ("arguments", bytes(call.arguments().as_bytes())),
                    ]),
                ),
            };
            object([
                (
                    "session",
                    object([
                        ("harness", Value::string(value.session().harness().as_str())),
                        ("opaque", bytes(value.session().opaque())),
                    ]),
                ),
                ("progress", progress(value.progress())?),
                ("next", object([("tag", Value::UInt(tag)), ("value", next)])),
            ])
        }
        OutcomePayload::Approval(ApprovalRequestOutcome::Approved(ticket)) => object([
            ("decision", Value::string("approved")),
            ("item", effect_key_value(ticket.ledger_item())?),
            ("target_effect", effect_key_value(ticket.target_effect())?),
        ]),
        OutcomePayload::Approval(ApprovalRequestOutcome::Denied) => {
            object([("decision", Value::string("denied"))])
        }
        OutcomePayload::ScheduleArmed(value) => Value::UInt(value.get()),
        OutcomePayload::PeerBinding(value) => binding(value),
        OutcomePayload::SubmissionReceipt(value) => object([
            ("message", bytes(value.message().as_bytes())),
            (
                "provider_id",
                value
                    .provider_id()
                    .map_or(Value::Null, |id| bytes(id.as_bytes())),
            ),
            ("disposition", Value::string(value.disposition().as_str())),
            ("accepted_at", Value::UInt(value.accepted_at().get())),
            ("provider", provider(value.provider())),
        ]),
        OutcomePayload::UnbindReceipt(value) => object([
            ("binding", bytes(value.binding().as_bytes())),
            ("address", address(value.address())),
            ("closed_at", Value::UInt(value.closed_at().get())),
        ]),
        OutcomePayload::PeerEnvelope(value) | OutcomePayload::PeerAcknowledged(value) => {
            envelope(value)
        }
    })
}

fn address(value: &PeerAddress) -> Value {
    object([
        ("adapter", Value::string(value.adapter().as_str())),
        ("realm", bytes(value.realm().as_bytes())),
        ("peer", bytes(value.peer().as_bytes())),
    ])
}
fn binding(value: &PeerBinding) -> Value {
    object([
        ("id", bytes(value.id().as_bytes())),
        (
            "actor",
            object([
                ("actor", bytes(value.actor().actor())),
                ("incarnation", bytes(value.actor().incarnation())),
            ]),
        ),
        ("address", address(value.address())),
        (
            "effective_name",
            Value::string(value.effective_name().as_str()),
        ),
        (
            "lease",
            match value.lease() {
                BindingLease::Process => Value::string("process"),
                BindingLease::Until(until) => object([("until", Value::UInt(until.get()))]),
            },
        ),
        (
            "capabilities",
            object([
                (
                    "receive_text",
                    Value::Bool(value.capabilities().receive_text()),
                ),
                (
                    "provider_ack",
                    Value::Bool(value.capabilities().provider_ack()),
                ),
            ]),
        ),
    ])
}
fn provider(value: &OpaqueProviderFields) -> Value {
    Value::object(value.iter().map(|(key, value)| (key, bytes(value))))
        .expect("unique provider fields")
}
fn message(value: &PeerMessage) -> Value {
    object([
        ("id", bytes(value.id().as_bytes())),
        (
            "provider_id",
            value
                .provider_id()
                .map_or(Value::Null, |id| bytes(id.as_bytes())),
        ),
        ("from", address(value.from())),
        ("to", address(value.to())),
        ("reply_to", value.reply_to().map_or(Value::Null, address)),
        (
            "correlation",
            value
                .correlation()
                .map_or(Value::Null, |id| bytes(id.as_bytes())),
        ),
        ("body", Value::string(value.body().as_str())),
        ("provenance", Value::string(value.provenance().as_str())),
        ("provider_fields", provider(value.provider_fields())),
    ])
}
fn envelope(value: &PeerEventEnvelope) -> Value {
    let (tag, event) = match value.event() {
        PeerEvent::Inbound(value) => (1, message(value)),
        PeerEvent::BindingStateChanged { binding, state } => (
            3,
            object([
                ("binding", bytes(binding.as_bytes())),
                ("state", Value::string(state.as_str())),
            ]),
        ),
        PeerEvent::DeliveryChanged { message, state } => (
            4,
            object([
                ("message", bytes(message.as_bytes())),
                ("state", Value::string(state.as_str())),
            ]),
        ),
        PeerEvent::AdapterDiagnostic(value) => (
            5,
            object([
                ("code", Value::string(value.code())),
                ("detail", Value::string(value.detail())),
            ]),
        ),
    };
    object([
        ("binding", bytes(value.binding().as_bytes())),
        ("cursor", Value::UInt(value.cursor().get())),
        (
            "event",
            object([("tag", Value::UInt(tag)), ("value", event)]),
        ),
    ])
}
