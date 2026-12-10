//! Project the recorded target, without consulting its actor or resolving secrets.
use crate::actor_capability::RangeError;
use crate::authoring_assembly::{
    admission::config_path_value,
    fold::{self, AuthoringActorPortFact, PlacedDeclaration},
    ledger::AuthoringState,
    verb,
};
use crate::execution_profile::ProductExecutionProfile;
use crate::kernel::edit::{Widening, member_requires_approval, member_rights, widenings};
use circular_actors::{Side, capability_config};
use circular_core::Value;
use circular_protocol::approval_effect::{ApprovalEffect, ApprovalEffectKind as Kind};
use circular_protocol::approval_payload::{
    ApprovalSummaryAvailability, ApprovalSummaryUnavailable,
    ApprovalSummaryUnavailable::{EffectProjectionFailed, RangeFromConfigReference},
    ApprovalWidening, ApprovalWidenings, unavailable_value,
};
use circular_protocol::declaration_payload::{Edit, PlanActorKey};
use circular_runtime::{
    AgentStepRequest, Capability, ConcreteOutcomePayload, EffectTerm, FileWriteMode,
    HttpHeaderValue,
};
use std::collections::{BTreeMap, BTreeSet};
use std::os::unix::ffi::OsStrExt;

pub(super) fn unavailable() -> ApprovalSummaryAvailability {
    ApprovalSummaryAvailability::Unavailable(EffectProjectionFailed)
}

pub(super) fn summary(term: &EffectTerm) -> ApprovalSummaryAvailability {
    project_effect(term).unwrap_or_else(|_| unavailable())
}

pub(super) struct EditApproval {
    pub summary: ApprovalSummaryAvailability,
    pub widenings: ApprovalWidenings,
    pub approval_path: Option<Value>,
}

/// All three fields use the same recorded sender and arrival revision.
pub(super) fn edit_approval(
    queue: &crate::RuntimeApprovalQueue,
    index: circular_core::ArrivalIndex,
    profile: &ProductExecutionProfile,
) -> Result<EditApproval, String> {
    let Ok((edit, before, sender)) = queue.edit_request(index) else {
        return Ok(EditApproval {
            summary: unavailable(),
            widenings: ApprovalWidenings::Unavailable(EffectProjectionFailed),
            approval_path: None,
        });
    };
    let tables = before.current().tables();
    let member = member_rights(&sender, tables);
    let approval_path = member_requires_approval(member.as_ref())
        .then(|| config_path_value(&capability_config::approval_path(Capability::Edit)))
        .transpose()?;
    let placed = fold::placed_declarations(&verb::edit_contents(&edit.commands), tables);
    let widenings = match member {
        Some(member) => widenings(&placed, &member)
            .into_iter()
            .map(|row| project_widening(profile, row))
            .collect::<Result<Vec<_>, _>>()
            .map(ApprovalWidenings::Read)
            .unwrap_or(ApprovalWidenings::Unavailable(EffectProjectionFailed)),
        None if matches!(sender, circular_runtime::CapabilitySender::Actor(_)) => {
            ApprovalWidenings::Unavailable(EffectProjectionFailed)
        }
        None => ApprovalWidenings::Read(Vec::new()),
    };
    Ok(EditApproval {
        summary: project_edit(edit, &before, placed).unwrap_or_else(|_| unavailable()),
        widenings,
        approval_path,
    })
}

fn project_widening(
    profile: &ProductExecutionProfile,
    row: Widening<'_>,
) -> Result<ApprovalWidening, String> {
    Ok(ApprovalWidening {
        command: u64::try_from(row.placed.command).map_err(|e| e.to_string())?,
        actor: row.placed.actor.to_string(),
        template: row
            .placed
            .template
            .as_ref()
            .map(|name| name.as_str().to_owned()),
        capability: row.capability.to_owned(),
        at: config_path_value(&row.slot)?,
        range: widening_range(profile, &row).unwrap_or_else(unavailable_value),
    })
}

/// A reference can supply a range input at activation, even when a literal is also present.
fn widening_range(
    profile: &ProductExecutionProfile,
    row: &Widening<'_>,
) -> Result<Value, ApprovalSummaryUnavailable> {
    let range_reason = |error| match error {
        RangeError::FromConfigReference => RangeFromConfigReference,
        RangeError::Invalid(_) => EffectProjectionFailed,
    };
    let declaration = &row.placed.declaration;
    let capability = Capability::from_name(row.capability);
    Ok(match capability {
        Some(kind @ (Capability::FsRead | Capability::FsWrite)) => {
            let roots =
                crate::actor_capability::roots(&declaration.config, kind, &declaration.config_refs)
                    .map_err(range_reason)?;
            let paths = roots
                .iter()
                .map(|scope| scope.root().as_path().to_str().map(Value::string))
                .collect::<Option<Vec<_>>>()
                .ok_or(EffectProjectionFailed)?;
            Value::Array(paths)
        }
        Some(Capability::ProcessSpawn) => {
            let kind = circular_core::ActorType::from_str(&declaration.actor_type)
                .ok_or(EffectProjectionFailed)?;
            let (targets, egress) = profile
                .process_range(kind, &declaration.config, &declaration.config_refs)
                .map_err(range_reason)?;
            object([
                (
                    "targets",
                    Value::array(
                        targets
                            .iter()
                            .map(|program| Value::string(program.as_str())),
                    ),
                ),
                (
                    "egress",
                    Value::array(egress.iter().map(|entry| Value::string(entry.as_str()))),
                ),
            ])
        }
        Some(Capability::HttpFetch) => {
            let kind = circular_core::ActorType::from_str(&declaration.actor_type)
                .ok_or(EffectProjectionFailed)?;
            let hosts = crate::actor_http::declared_hosts_folded(
                kind,
                &declaration.config,
                &declaration.config_refs,
            )
            .map_err(range_reason)?;
            Value::array(hosts.iter().map(Value::string))
        }
        Some(Capability::NetworkListen) => {
            crate::actor_capability::literal_range(
                &circular_actors::ConfigPath::root().join_key("listen"),
                &declaration.config_refs,
            )
            .map_err(range_reason)?;
            let webhook = circular_actors::webhook::WebhookConfig::from_value(&declaration.config)
                .map_err(|_| EffectProjectionFailed)?;
            Value::array([Value::string(webhook.listen().to_string())])
        }
        Some(Capability::UserNotify) => {
            for key in ["program", "webhook_url", "webhook_secret"] {
                crate::actor_capability::literal_range(
                    &circular_actors::ConfigPath::root().join_key(key),
                    &declaration.config_refs,
                )
                .map_err(range_reason)?;
            }
            let sink = circular_actors::notify_actor::parse_sink_from_value(&declaration.config)
                .map_err(|_| EffectProjectionFailed)?;
            Value::string(sink.target())
        }
        Some(Capability::Edit) => {
            Value::string(circular_core::spelling::ScopeText(&row.placed.actor.scope).to_string())
        }
        _ => Value::Null,
    })
}

fn endpoint(
    (actor, id): &(PlanActorKey, String),
    side: Side,
    rows: &[AuthoringActorPortFact],
) -> Value {
    let label = rows.iter().find(|row| &row.actor == actor).and_then(|row| {
        let ports = match side {
            Side::Inlet => &row.in_ports,
            Side::Outlet => &row.out_ports,
        };
        let port = ports.iter().find(|port| &port.id == id)?;
        port.label.as_deref().or(port.display_label.as_deref())
    });
    object([
        ("actor", Value::string(actor.to_string())),
        ("port", Value::string(label.unwrap_or(id))),
    ])
}

fn project_edit(
    edit: Edit,
    before: &AuthoringState,
    placed: Vec<PlacedDeclaration>,
) -> Result<ApprovalSummaryAvailability, String> {
    use crate::authoring_assembly::{admission, tables::Change};
    let (candidate, delta) = admission::edit_candidate(
        before,
        edit.scope.clone(),
        edit.commands,
        circular_protocol::Partition::Declaration,
    )
    .map_err(|error| format!("approval edit: {error:?}"))?;
    let edges = delta.edges().rows();
    let port_rows = |state: &fold::EditCandidate, needed| {
        if needed {
            state
                .actor_ports(&edit.scope)
                .map_err(|error| format!("approval edit: {error:?}"))
        } else {
            Ok(Vec::new())
        }
    };
    let references = placed
        .iter()
        .filter(|p| !p.declaration.config_refs.is_empty());
    let after_ports = port_rows(
        &candidate,
        edges
            .iter()
            .any(|(_, change)| matches!(change, Change::Put(_)))
            || references.clone().any(|p| p.template.is_none()),
    )?;
    let before_ports = port_rows(
        before.current(),
        edges
            .iter()
            .any(|(_, change)| matches!(change, Change::Gone)),
    )?;
    let templates: BTreeSet<_> = references
        .filter_map(|p| p.template.as_ref().map(|name| name.as_str()))
        .collect();
    let template_ports: BTreeMap<_, _> = candidate
        .template_ports()
        .filter(|(name, _)| templates.contains(name))
        .take(templates.len())
        .filter_map(|(name, result)| result.ok().map(|rows| (name, rows)))
        .collect();
    let declarations = placed
        .into_iter()
        .map(|placed| {
            let ports = match &placed.template {
                Some(name) => template_ports
                    .get(name.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
                None => &after_ports,
            };
            let references = placed.declaration.config_refs.iter().map(|reference| {
                object([
                    (
                        "slot",
                        Value::array(reference.slot.segments().iter().map(Value::string)),
                    ),
                    ("from", endpoint(&reference.from, Side::Outlet, ports)),
                ])
            });
            object([
                ("name", Value::string(placed.actor.to_string())),
                ("kind", Value::string(&placed.declaration.actor_type)),
                (
                    "template",
                    placed
                        .template
                        .map_or(Value::Null, |name| Value::string(name.as_str())),
                ),
                ("config", placed.declaration.config),
                ("config_refs", Value::array(references)),
            ])
        })
        .collect::<Vec<_>>();
    let mut create = Vec::new();
    let mut update = Vec::new();
    let mut retire = Vec::new();
    for (actor, change) in delta.actors().rows() {
        match change {
            Change::Put(declaration) if before.current().tables().actors().get(actor).is_none() => {
                create.push(object([
                    ("name", Value::string(actor.to_string())),
                    ("kind", Value::string(&declaration.actor_type)),
                ]));
            }
            Change::Put(_) => update.push(Value::string(actor.to_string())),
            Change::Gone => retire.push(Value::string(actor.to_string())),
        }
    }
    let mut connect = Vec::new();
    let mut disconnect = Vec::new();
    for (edge, change) in edges {
        let (wires, ports) = match change {
            Change::Put(_) => (&mut connect, &after_ports),
            Change::Gone => (&mut disconnect, &before_ports),
        };
        wires.push(object([
            ("from", endpoint(&edge.from, Side::Outlet, ports)),
            ("to", endpoint(&edge.to, Side::Inlet, ports)),
            ("ordinal", Value::Int(i64::from(edge.ordinal))),
        ]));
    }
    let value = object([
        ("kind", Value::Int(Kind::Edit.tag())),
        (
            "scope",
            Value::string(circular_core::spelling::ScopeText(&edit.scope).to_string()),
        ),
        ("create", Value::array(create)),
        ("update", Value::array(update)),
        ("retire", Value::array(retire)),
        ("connect", Value::array(connect)),
        ("disconnect", Value::array(disconnect)),
        ("declarations", Value::array(declarations)),
    ]);
    ApprovalEffect::from_value(value)
        .map(ApprovalSummaryAvailability::Effect)
        .map_err(|e| format!("approval edit: {e:?}"))
}

fn project_effect(term: &EffectTerm) -> Result<ApprovalSummaryAvailability, String> {
    let (kind, mut fields) = match term {
        EffectTerm::Http { spec, .. } => (
            Kind::Http,
            vec![
                ("method", Value::string(spec.method().as_str())),
                ("url", Value::string(spec.url().as_str())),
                ("host", Value::string(spec.url().host())),
                (
                    "headers",
                    Value::array(spec.headers().iter().map(|header| {
                        let (field, value) = match header.value() {
                            HttpHeaderValue::Plain(value) => ("value", value),
                            HttpHeaderValue::Secret(resource) => ("secret", resource),
                        };
                        Value::object([
                            ("name", Value::string(header.name())),
                            (field, Value::string(value.as_ref())),
                        ])
                        .expect("distinct header fields")
                    })),
                ),
                ("body", Value::bytes(spec.body())),
            ],
        ),
        EffectTerm::FileRead { spec, .. } => (
            Kind::FileRead,
            vec![
                (
                    "path",
                    Value::bytes(spec.path().as_path().as_os_str().as_bytes()),
                ),
                (
                    "range",
                    spec.range().map_or(Value::Null, |range| {
                        Value::array([Value::UInt(range.start()), Value::UInt(range.length())])
                    }),
                ),
            ],
        ),
        EffectTerm::FileWrite { spec, .. } => (
            Kind::FileWrite,
            vec![
                (
                    "path",
                    Value::bytes(spec.path().as_path().as_os_str().as_bytes()),
                ),
                ("body", Value::bytes(spec.body())),
                (
                    "mode",
                    Value::string(match spec.mode() {
                        FileWriteMode::Create => "create",
                        FileWriteMode::Replace => "replace",
                    }),
                ),
            ],
        ),
        EffectTerm::Spawn { spec, .. } => (
            Kind::Spawn,
            vec![
                ("program", Value::string(spec.program().as_str())),
                (
                    "arguments",
                    Value::array(spec.arguments().map(Value::string)),
                ),
                ("stdin", Value::bytes(spec.stdin())),
            ],
        ),
        EffectTerm::Notify { spec, .. } => (
            Kind::Notify,
            vec![
                ("channel", Value::string(spec.channel().as_str())),
                ("title", Value::string(spec.title())),
                ("body", Value::string(spec.body())),
            ],
        ),
        EffectTerm::Edit { .. } => return Err("edit effects are approved by the edit actor".into()),
        EffectTerm::HarnessOpen { .. } => {
            return Err("standing session is not an approval target".into());
        }
        EffectTerm::HarnessSend { command, .. } => (
            Kind::HarnessSend,
            ["request", "action", "summary", "detail"]
                .into_iter()
                .map(|k| (k, command.field(k).cloned().unwrap_or(Value::Null)))
                .collect(),
        ),
        EffectTerm::AgentInvoke { invoke, .. } => (
            Kind::AgentInvoke,
            vec![
                ("harness", Value::string(invoke.harness().as_str())),
                (
                    "session",
                    invoke.session().map_or(Value::Null, |s| {
                        Value::array([
                            Value::string(s.harness().as_str()),
                            Value::bytes(s.opaque()),
                        ])
                    }),
                ),
                (
                    "request",
                    match invoke.request() {
                        AgentStepRequest::UserTurn(payload) => {
                            object([("user_turn", Value::bytes(payload.as_bytes()))])
                        }
                        AgentStepRequest::ToolResult { call, result } => object([(
                            "tool_result",
                            object([
                                ("call", Value::bytes(call.as_bytes())),
                                ("effect", Value::string(result.effect().as_str())),
                                (
                                    "result",
                                    match result.result() {
                                        Ok(payload) => object([(
                                            "ok",
                                            match payload {
                                                ConcreteOutcomePayload::FileBytes(b) => {
                                                    object([("bytes", Value::bytes(b.as_ref()))])
                                                }
                                                ConcreteOutcomePayload::WrittenLength(n) => {
                                                    object([("written_length", Value::UInt(*n))])
                                                }
                                                ConcreteOutcomePayload::ProcessResult(p) => {
                                                    object([
                                                        (
                                                            "exit_code",
                                                            Value::Int(i64::from(p.exit_code())),
                                                        ),
                                                        ("stdout", Value::bytes(p.stdout())),
                                                        ("stderr", Value::bytes(p.stderr())),
                                                        ("truncated", Value::Bool(p.truncated())),
                                                        (
                                                            "egress_denied",
                                                            Value::array(
                                                                p.egress_denied().iter().map(
                                                                    |denial| {
                                                                        object([
                                                                            (
                                                                                "at",
                                                                                Value::string(
                                                                                    &denial.at,
                                                                                ),
                                                                            ),
                                                                            (
                                                                                "count",
                                                                                Value::UInt(
                                                                                    denial.count,
                                                                                ),
                                                                            ),
                                                                        ])
                                                                    },
                                                                ),
                                                            ),
                                                        ),
                                                    ])
                                                }
                                            },
                                        )]),
                                        Err(f) => object([(
                                            "failure",
                                            circular_runtime::failure_value::effect_failure_value(
                                                f,
                                            ),
                                        )]),
                                    },
                                ),
                            ]),
                        )]),
                    },
                ),
            ],
        ),
        EffectTerm::RequestApproval(_) | EffectTerm::Peer(_) => {
            return Err("approval target is not a held external effect".into());
        }
    };
    fields.push(("kind", Value::Int(kind.tag())));
    let value = Value::object(fields).map_err(|e| format!("approval effect: {e:?}"))?;
    ApprovalEffect::from_value(value)
        .map(ApprovalSummaryAvailability::Effect)
        .map_err(|e| format!("approval effect: {e:?}"))
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::object(fields).expect("distinct approval effect fields")
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_runtime::{
        EffectFailure, HttpHeader, HttpMethod, HttpRequestSpec, HttpUrl, NotificationChannel,
        NotificationSpec,
    };
    #[test]
    fn an_unprojectable_target_has_its_own_unavailable_summary() {
        use circular_plan::{Generation, Name, NamedActorId, ScopeId};
        let item = circular_runtime::EffectId::from_components(
            NamedActorId::new(ScopeId::root(), Name::from_normalized("source")).into(),
            vec![Generation::new(0)].into_boxed_slice(),
            circular_runtime::EffectOccasion::Poll(circular_core::Tick::new(0), 0),
            0,
        )
        .unwrap();
        let term = EffectTerm::RequestApproval(circular_runtime::ApprovalSpec::new(item));
        assert_eq!(
            circular_protocol::approval_payload::summary_value(&summary(&term)),
            Value::array([Value::Int(2), Value::Int(2)])
        );
    }

    #[test]
    fn agent_tool_failure_uses_named_fields_and_the_published_failure_value() {
        use circular_runtime::{
            AgentHarnessName, AgentInvokeSpec, AgentToolCallId, AgentToolResult,
            ConcreteExternalEffectTag,
        };
        let call = AgentToolCallId::try_from_bytes(&b"call-1"[..]).unwrap();
        let term = EffectTerm::AgentInvoke {
            ticket: None,
            invoke: AgentInvokeSpec::try_new(
                AgentHarnessName::try_from_normalized("reference").unwrap(),
                None,
                AgentStepRequest::tool_result(
                    call.clone(),
                    AgentToolResult::failed(
                        call,
                        ConcreteExternalEffectTag::FileRead,
                        EffectFailure::EndpointGone,
                    ),
                )
                .unwrap(),
            )
            .unwrap(),
        };
        let projected = circular_protocol::approval_payload::summary_value(&summary(&term));
        let expected = Value::object([(
            "tool_result",
            Value::object([
                ("call", Value::bytes(b"call-1")),
                ("effect", Value::string("file_read")),
                (
                    "result",
                    Value::object([(
                        "failure",
                        Value::array([Value::string("endpoint_gone"), Value::Null]),
                    )])
                    .unwrap(),
                ),
            ])
            .unwrap(),
        )])
        .unwrap();
        assert_eq!(
            projected.as_array().unwrap()[1]
                .as_object()
                .unwrap()
                .get("request"),
            Some(&expected)
        );
    }

    #[test]
    fn recorded_http_and_notify_targets_project_named_fields_without_resolving_secrets() {
        let http = EffectTerm::Http {
            ticket: None,
            spec: HttpRequestSpec::try_new(
                HttpMethod::Get,
                HttpUrl::try_new("http://127.0.0.1:9/health").unwrap(),
                [HttpHeader::try_new_secret("authorization", "service-token").unwrap()],
                [],
            )
            .unwrap(),
        };
        let recorded =
            circular_runtime::decode_term(&circular_runtime::encode_term(&http)).unwrap();
        let expected = Value::object([
            ("kind", Value::Int(1)),
            ("method", Value::string("get")),
            ("url", Value::string("http://127.0.0.1:9/health")),
            ("host", Value::string("127.0.0.1:9")),
            (
                "headers",
                Value::array([Value::object([
                    ("name", Value::string("authorization")),
                    ("secret", Value::string("service-token")),
                ])
                .unwrap()]),
            ),
            ("body", Value::bytes([])),
        ])
        .unwrap();
        let wire = circular_protocol::approval_payload::summary_value(&summary(&recorded));
        assert_eq!(wire, Value::array([Value::Int(3), expected]));
        assert!(circular_protocol::approval_payload::decode_summary(wire).is_ok());
        let notify = EffectTerm::Notify {
            ticket: None,
            spec: NotificationSpec::new(
                NotificationChannel::from_normalized("desktop"),
                "Review",
                "Ready",
            ),
        };
        assert_eq!(
            circular_protocol::approval_payload::summary_value(&summary(&notify)),
            Value::array([
                Value::Int(3),
                Value::object([
                    ("kind", Value::Int(5)),
                    ("channel", Value::string("desktop")),
                    ("title", Value::string("Review")),
                    ("body", Value::string("Ready")),
                ])
                .unwrap(),
            ])
        );
    }
}
