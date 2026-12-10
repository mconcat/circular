
use crate::actor_catalog::{CreateAdmissionArm, CreateInputState};
use crate::authoring_assembly::verb::ContentKind;
use crate::execution_profile::{
    ProductCapabilityAuthority, ProductCapabilityCondition, ProductCapabilityDecisionArm,
    ProductCapabilitySubjectArm,
};
use circular_actors::approval_config::APPROVAL_VALUES;
use circular_actors::config::{ConfigConstraintArm, CreateInputRelationArm, RequiredArm};
use circular_actors::{GraphPresentationRole, IntervalDomain, TextDomain};
use circular_core::{
    BaseShape, Boundary, BuiltinObservationName, Ceilings, MAX_REASSEMBLED_BODY_BYTES,
    MAX_SEGMENT_BODY_BYTES,
};
use circular_expr::EvalMode;
use circular_protocol::actor_events::{
    ActorHealthReasonCode, ActorHealthState, ApprovalDecisionKind,
};
use circular_protocol::boundary_port::BoundaryActivationRejection;
use circular_protocol::dead_letter::DeadLetterReasonKind;
use circular_protocol::declaration_payload::{
    AnnotationKind, Axis, PreprocessKind, Relation, WirePolicy,
};
use circular_protocol::lifecycle::LifecycleWord;
use circular_protocol::move_to_scope::MoveToScopeRejection;
use circular_protocol::port_type::{PORT_OBJECT_MAX_FIELDS, PORT_SHAPE_MAX_DEPTH};
use circular_protocol::rejection_code::RejectionReason;
use circular_protocol::subscription_payload::{
    FrameOrigin, SubscriptionEndReasonArm, SubscriptionFrameArm,
};
use circular_protocol::timeline::{TIMELINE_MAX_BINS, TimelineMarkKind};
use circular_protocol::{
    DeclarationVerb, LifecycleAccepted, MAX_LIVE_CORRELATIONS, Partition, PauseMode,
    RESERVED_CAPABILITY_PARTITION_TAG, RESERVED_CAPABILITY_VERB_TAG_COUNT,
    RESERVED_CAPABILITY_VERB_TAG_FIRST, StableVerb, partition_tag, verb_tag,
};
use circular_runtime::harness_session::SESSION_EVENT_FORMS;
use circular_transport::{Exit, OWNER_LOCAL_SOCKET_NAME};
use serde_json::{Map, Value, json};

pub const MODULE: &str = "sdk/typescript/packages/protocol/src/tables.generated.js";
pub const TYPES: &str = "sdk/typescript/packages/protocol/src/tables.generated.d.ts";
pub const AGENT_REFERENCE: &str = "reference/actors/agent.md";

pub const REGENERATE: &str = "cargo run --locked -p engine --example closed_tables";

fn named(name: impl std::fmt::Debug, tag: impl Into<Value>) -> Value {
    json!({ "name": format!("{name:?}"), "tag": tag.into() })
}

fn ceilings(boundary: Boundary) -> Value {
    let ceilings = Ceilings::for_boundary(boundary);
    json!({
        "max_bytes": ceilings.max_bytes(),
        "max_depth": ceilings.max_depth(),
        "max_container_entries": ceilings.max_container_entries(),
        "max_string_bytes": ceilings.max_string_bytes(),
    })
}

fn verb_name(verb: StableVerb) -> String {
    match verb {
        StableVerb::SessionMechanics(verb) => format!("{verb:?}"),
        StableVerb::Declaration(verb) => format!("{verb:?}"),
        StableVerb::Query(verb) => format!("{verb:?}"),
        StableVerb::Subscription(verb) => format!("{verb:?}"),
        StableVerb::EventInjection(verb) => format!("{verb:?}"),
        StableVerb::LedgerTransition(verb) => format!("{verb:?}"),
        StableVerb::ReplayControl(verb) => format!("{verb:?}"),
        StableVerb::Lifecycle(verb) => format!("{verb:?}"),
    }
}

fn tables() -> Vec<(&'static str, Value)> {
    vec![
        ("ActorType", circular_core::ActorType::ALL.into_iter().map(|actor| json!({
            "name": actor.as_str(), "tag": actor.tag()
        })).collect()),
        (
            "Partition",
            Partition::ALL
                .into_iter()
                .map(|partition| named(partition, partition_tag(partition)))
                .collect(),
        ),
        (
            "RESERVED_CAPABILITY_PARTITION_TAG",
            json!(RESERVED_CAPABILITY_PARTITION_TAG),
        ),
        (
            "StableVerb",
            StableVerb::all()
                .map(|verb| {
                    json!({
                        "partition": format!("{:?}", verb.partition()),
                        "name": verb_name(verb),
                        "tag": verb_tag(verb),
                        "body": format!("{:?}", verb.body()),
                    })
                })
                .collect(),
        ),
        (
            "RESERVED_CAPABILITY_VERB_TAG_FIRST",
            json!(RESERVED_CAPABILITY_VERB_TAG_FIRST),
        ),
        (
            "RESERVED_CAPABILITY_VERB_TAG_COUNT",
            json!(RESERVED_CAPABILITY_VERB_TAG_COUNT),
        ),
        (
            "DeclarationCommand",
            DeclarationVerb::ALL
                .into_iter()
                .filter(|verb| *verb == DeclarationVerb::Edit || verb.is_content())
                .map(|verb| json!(format!("{verb:?}")))
                .collect(),
        ),
        ("ContentKind", json!(ContentKind::ALL.map(ContentKind::as_str))),
        ("HarnessRotation", json!(circular_protocol::agent_harness_payload::HarnessRotation::ALL.map(circular_protocol::agent_harness_payload::HarnessRotation::as_str))),
        ("HarnessLoginStatus", json!(circular_protocol::agent_harness_payload::HarnessLoginStatus::ALL.map(circular_protocol::agent_harness_payload::HarnessLoginStatus::as_str))),
        ("HarnessLoginReason", json!(circular_protocol::agent_harness_payload::HarnessLoginReason::ALL.map(circular_protocol::agent_harness_payload::HarnessLoginReason::as_str))),
        ("HarnessVersionStatus", json!(circular_protocol::agent_harness_payload::HarnessVersionStatus::ALL.map(circular_protocol::agent_harness_payload::HarnessVersionStatus::as_str))),
        ("AccountStatus", json!(circular_runtime::harness_session::AccountStatus::ALL.map(circular_runtime::harness_session::AccountStatus::as_str))),
        (
            "SESSION_EVENT_FORMS",
            SESSION_EVENT_FORMS
                .iter()
                .map(|form| {
                    let fields: Vec<_> = form
                        .fields
                        .iter()
                        .map(|field| {
                            json!({
                                "name": field.name,
                                "shape": field.shape.as_str(),
                                "about": field.about,
                            })
                        })
                        .collect();
                    json!({ "kind": form.kind, "fields": fields })
                })
                .collect(),
        ),
        (
            "RejectionReason",
            RejectionReason::ALL
                .into_iter()
                .map(|reason| {
                    let codes: Map<String, Value> = Partition::ALL
                        .into_iter()
                        .filter_map(|partition| {
                            reason
                                .code_in(partition)
                                .map(|code| (format!("{partition:?}"), json!(code)))
                        })
                        .collect();
                    json!({ "name": format!("{reason:?}"), "codes": codes })
                })
                .collect(),
        ),
        (
            "BoundaryActivationRejection",
            json!(BoundaryActivationRejection::ALL.map(BoundaryActivationRejection::as_str)),
        ),
        (
            "MoveToScopeRejection",
            json!(MoveToScopeRejection::ALL.map(MoveToScopeRejection::as_str)),
        ),
        (
            "Relation",
            Relation::ALL.into_iter().map(|value| named(value, value.tag())).collect(),
        ),
        (
            "Axis",
            Axis::ALL.into_iter().map(|value| named(value, value.tag())).collect(),
        ),
        (
            "AnnotationKind",
            AnnotationKind::ALL.into_iter().map(|kind| named(kind, kind.tag())).collect(),
        ),
        (
            "GraphPresentationRole",
            GraphPresentationRole::ALL.into_iter().map(|role| {
                json!({"name": role.name(), "tag": role.tag(), "argument": role.argument()})
            }).collect(),
        ),
        (
            "Required",
            RequiredArm::ALL.into_iter().map(|arm| named(arm, arm.tag())).collect(),
        ),
        (
            "CreateInputRelation",
            CreateInputRelationArm::ALL.into_iter().map(|arm| named(arm, arm.tag())).collect(),
        ),
        (
            "ConfigConstraint",
            ConfigConstraintArm::ALL.into_iter().map(|arm| named(arm, arm.tag())).collect(),
        ),
        (
            "CreateInputState",
            CreateInputState::ALL.into_iter().map(|arm| named(arm, arm.tag())).collect(),
        ),
        (
            "CreateAdmission",
            CreateAdmissionArm::ALL.into_iter().map(|arm| named(arm, arm.tag())).collect(),
        ),
        (
            "IntervalDomain",
            json!(IntervalDomain::ALL.map(IntervalDomain::as_str)),
        ),
        (
            "TextDomain",
            json!(TextDomain::ALL.into_iter().filter_map(TextDomain::catalog_name).collect::<Vec<_>>()),
        ),
        ("APPROVAL_VALUES", json!(APPROVAL_VALUES)),
        (
            "LifecycleWord",
            LifecycleWord::ALL
                .into_iter()
                .map(|word| json!({ "as_str": word.as_str(), "pipeline_stands": word.pipeline_stands() }))
                .collect(),
        ),
        (
            "BuiltinObservationName",
            BuiltinObservationName::ALL
                .into_iter()
                .map(|name| json!({ "name": format!("{name:?}"), "tag": name.tag(), "as_str": name.as_str() }))
                .collect(),
        ),
        (
            "SystemFactKind",
            crate::kernel::system::SystemFactKind::ALL
                .into_iter()
                .map(|kind| json!({ "name": format!("{kind:?}"), "tag": kind.tag(), "as_str": kind.as_str() }))
                .collect(),
        ),
        (
            "ActorHealthState",
            json!(ActorHealthState::ALL.map(ActorHealthState::as_str).to_vec()),
        ),
        (
            "ActorHealthReasonCode",
            ActorHealthReasonCode::ALL
                .into_iter()
                .map(|reason| json!({ "as_str": reason.as_str(), "waits": reason.waits() }))
                .collect(),
        ),
        (
            "ApprovalSummaryUnavailable",
            circular_protocol::approval_payload::ApprovalSummaryUnavailable::ALL.into_iter()
                .map(|reason| named(reason, reason.tag())).collect(),
        ),
        (
            "ApprovalEffectKind",
            circular_protocol::approval_effect::ApprovalEffectKind::ALL.into_iter()
                .map(|kind| named(kind, kind.tag())).collect(),
        ),
        (
            "ApprovalDecisionKind",
            json!(
                ApprovalDecisionKind::ALL
                    .map(ApprovalDecisionKind::as_str)
                    .to_vec()
            ),
        ),
        (
            "PreprocessKind",
            json!(PreprocessKind::ALL.map(PreprocessKind::as_str).to_vec()),
        ),
        (
            "DeadLetterReasonKind",
            json!(
                DeadLetterReasonKind::ALL
                    .map(DeadLetterReasonKind::as_str)
                    .to_vec()
            ),
        ),
        (
            "LifecyclePhase",
            crate::incarnation_transition::LifecyclePhase::ALL
                .into_iter()
                .map(|phase| named(phase, phase.tag()))
                .collect(),
        ),
        (
            "PauseMode",
            PauseMode::ALL
                .into_iter()
                .map(|mode| named(mode, mode.tag()))
                .collect(),
        ),
        (
            "LifecycleAccepted",
            LifecycleAccepted::ALL
                .into_iter()
                .map(|accepted| named(accepted, accepted.tag()))
                .collect(),
        ),
        (
            "SubscriptionFrame",
            SubscriptionFrameArm::ALL
                .into_iter()
                .map(|arm| named(arm, arm.tag()))
                .collect(),
        ),
        (
            "FrameOrigin",
            FrameOrigin::ALL
                .into_iter()
                .map(|origin| named(origin, origin.tag()))
                .collect(),
        ),
        (
            "SubscriptionEndReason",
            SubscriptionEndReasonArm::ALL
                .into_iter()
                .map(|arm| named(arm, arm.tag()))
                .collect(),
        ),
        (
            "ProductCapabilityCondition",
            ProductCapabilityCondition::ALL
                .into_iter()
                .map(|condition| named(condition, condition.tag()))
                .collect(),
        ),
        (
            "ProductCapabilityAuthority",
            ProductCapabilityAuthority::ALL
                .into_iter()
                .map(|authority| named(authority, authority.tag()))
                .collect(),
        ),
        (
            "ProductCapabilityDecision",
            ProductCapabilityDecisionArm::ALL
                .into_iter()
                .map(|arm| named(arm, arm.tag()))
                .collect(),
        ),
        (
            "ProductCapabilitySubject",
            ProductCapabilitySubjectArm::ALL
                .into_iter()
                .map(|arm| named(arm, arm.tag()))
                .collect(),
        ),
        (
            "Exit",
            Exit::ALL
                .into_iter()
                .map(|exit| named(exit, exit.tag()))
                .collect(),
        ),
        (
            "Ceilings",
            json!({
                "Wire": ceilings(Boundary::Wire),
                "Identity": ceilings(Boundary::Identity),
            }),
        ),
        ("DEFAULT_WIRE_CAPACITY", json!(WirePolicy::DEFAULT_CAPACITY.get())),
        ("MAX_SEGMENT_BODY_BYTES", json!(MAX_SEGMENT_BODY_BYTES)),
        ("PORT_SHAPE_MAX_DEPTH", json!(PORT_SHAPE_MAX_DEPTH)),
        ("PORT_OBJECT_MAX_FIELDS", json!(PORT_OBJECT_MAX_FIELDS)),
        ("OWNER_LOCAL_SOCKET_NAME", json!(OWNER_LOCAL_SOCKET_NAME)),
        ("MAX_LIVE_CORRELATIONS", json!(MAX_LIVE_CORRELATIONS)),
        ("TIMELINE_MAX_BINS", json!(TIMELINE_MAX_BINS)),
        (
            "MAX_REASSEMBLED_BODY_BYTES",
            json!(MAX_REASSEMBLED_BODY_BYTES),
        ),
        (
            "QueryId",
            Value::Object(
                crate::daemon::query_wire_rows()
                    .map(|(id, name, paging)| (id, json!({ "name": name, "paging": paging })))
                    .collect::<Map<_, _>>(),
            ),
        ),
        (
            "SubscriptionTarget",
            Value::Object(
                crate::daemon::subscription_wire_rows()
                    .map(|(id, name, delivery)| (id, json!({ "name": name, "delivery": delivery })))
                    .collect::<Map<_, _>>(),
            ),
        ),
        (
            "TimelineMarkKind",
            json!(TimelineMarkKind::ALL.map(TimelineMarkKind::as_str).to_vec()),
        ),
        (
            "BaseShape",
            json!(BaseShape::ALL.map(BaseShape::as_str).to_vec()),
        ),
        (
            "EvalMode",
            json!(EvalMode::ALL.map(EvalMode::as_str).to_vec()),
        ),
    ]
}

const HEADER: &str = "/*! Generated from the Rust declarations by crates/engine/src/closed_tables.rs. Do not edit.\n";

#[must_use]
pub fn module() -> String {
    let mut out = format!("{HEADER} * Regenerate: {REGENERATE} */\n");
    for (name, value) in tables() {
        let body = serde_json::to_string_pretty(&value).expect("the tables are JSON");
        out.push_str(&format!("export const {name} = {body};\n"));
    }
    out
}

#[must_use]
pub fn types() -> String {
    let mut out = format!("{HEADER} * Regenerate: {REGENERATE} */\n");
    for (name, value) in tables() {
        let mut ty = String::new();
        literal_type(&value, 0, &mut ty);
        out.push_str(&format!("export declare const {name}: {ty};\n"));
    }
    out
}

pub fn agent_reference(current: &str) -> Result<String, String> {
    let mut doc = current.to_owned();
    for form in SESSION_EVENT_FORMS {
        let prefix = format!("| `{}` |", form.kind);
        let mut found = false;
        let mut out = String::with_capacity(doc.len());
        for line in doc.split_inclusive('\n') {
            let Some(rest) = line.strip_prefix(&prefix) else {
                out.push_str(line);
                continue;
            };
            if found {
                return Err(format!(
                    "{AGENT_REFERENCE} has multiple rows for {}",
                    form.kind
                ));
            }
            found = true;
            let end = rest.find('|').ok_or_else(|| {
                format!(
                    "{AGENT_REFERENCE} is missing the field cell delimiter for {}",
                    form.kind
                )
            })?;
            let fields = form
                .fields
                .iter()
                .map(|field| format!("`{}` ({:?})", field.name, field.shape))
                .collect::<Vec<_>>()
                .join(", ");
            out.push_str(&format!("{prefix} {fields} "));
            out.push_str(&rest[end..]);
        }
        if !found {
            return Err(format!(
                "{AGENT_REFERENCE} is missing the row for {}",
                form.kind
            ));
        }
        doc = out;
    }
    Ok(doc)
}

fn literal_type(value: &Value, depth: usize, out: &mut String) {
    let indent = |depth: usize| "  ".repeat(depth);
    match value {
        Value::Array(items) => {
            out.push_str("readonly [\n");
            for item in items {
                out.push_str(&indent(depth + 1));
                literal_type(item, depth + 1, out);
                out.push_str(",\n");
            }
            out.push_str(&indent(depth));
            out.push(']');
        }
        Value::Object(fields) => {
            out.push_str("{\n");
            for (key, field) in fields {
                out.push_str(&indent(depth + 1));
                out.push_str("readonly ");
                out.push_str(&Value::String(key.clone()).to_string());
                out.push_str(": ");
                literal_type(field, depth + 1, out);
                out.push_str(";\n");
            }
            out.push_str(&indent(depth));
            out.push('}');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

