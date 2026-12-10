//! Named projection of the held effect. Term bytes remain owned by the runtime codec.
use crate::approval_payload::ApprovalPayloadRejection;
use circular_core::Value;

circular_core::closed_table! {
    /// Effect kinds in approval summaries; tags are independent of runtime term bytes.
    pub enum ApprovalEffectKind: i64 {
        Http = 1,
        FileRead = 2,
        FileWrite = 3,
        Spawn = 4,
        Notify = 5,
        AgentInvoke = 6,
        HarnessSend = 7,
        Edit = 8,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ApprovalEffect(Value);
impl ApprovalEffect {
    pub fn from_value(value: Value) -> Result<Self, ApprovalPayloadRejection> {
        if valid(&value) {
            Ok(Self(value))
        } else {
            Err(ApprovalPayloadRejection::WrongCarrier("summary.effect"))
        }
    }
    pub fn value(&self) -> &Value {
        &self.0
    }
}
fn text(v: &Value) -> bool {
    matches!(v, Value::String(_))
}
fn bytes(v: &Value) -> bool {
    matches!(v, Value::Bytes(_))
}
fn uint(v: &Value) -> bool {
    matches!(v, Value::UInt(_))
}
fn pair(v: &Value, a: fn(&Value) -> bool, b: fn(&Value) -> bool) -> bool {
    matches!(v.as_array(), Some([x,y]) if a(x) && b(y))
}
fn fields(v: &Value, checks: &[(&str, fn(&Value) -> bool)]) -> bool {
    v.as_object().is_some_and(|o| {
        o.len() == checks.len()
            && checks
                .iter()
                .all(|(name, check)| o.get(name).is_some_and(check))
    })
}
fn failure(v: &Value) -> bool {
    pair(v, text, |_| true)
}
fn outcome(v: &Value) -> bool {
    fields(v, &[("failure", failure)])
        || fields(
            v,
            &[("ok", |v| {
                fields(v, &[("bytes", bytes)])
                    || fields(v, &[("written_length", uint)])
                    || fields(
                        v,
                        &[
                            (
                                "exit_code",
                                |v| matches!(v, Value::Int(n) if i32::try_from(*n).is_ok()),
                            ),
                            ("stdout", bytes),
                            ("stderr", bytes),
                            ("truncated", |v| matches!(v, Value::Bool(_))),
                            ("egress_denied", |v| {
                                v.as_array().is_some_and(|denials| {
                                    denials
                                        .iter()
                                        .all(|d| fields(d, &[("at", text), ("count", uint)]))
                                })
                            }),
                        ],
                    )
            })],
        )
}
fn request(v: &Value) -> bool {
    fields(v, &[("user_turn", bytes)])
        || fields(
            v,
            &[("tool_result", |v| {
                fields(v, &[("call", bytes), ("effect", text), ("result", outcome)])
            })],
        )
}
fn names(v: &Value) -> bool {
    v.as_array().is_some_and(|items| items.iter().all(text))
}
fn endpoint(v: &Value) -> bool {
    fields(v, &[("actor", text), ("port", text)])
}
fn ordinal(v: &Value) -> bool {
    matches!(v, Value::Int(n) if u16::try_from(*n).is_ok())
}
fn wires(v: &Value) -> bool {
    v.as_array().is_some_and(|items| {
        items.iter().all(|v| {
            fields(
                v,
                &[("from", endpoint), ("to", endpoint), ("ordinal", ordinal)],
            )
        })
    })
}
/// The edit's actor declarations. `config` is carried as declared and not judged here.
fn placed(v: &Value) -> bool {
    v.as_array().is_some_and(|items| {
        items.iter().all(|v| {
            fields(
                v,
                &[
                    ("name", text),
                    ("kind", text),
                    ("template", |v| *v == Value::Null || text(v)),
                    ("config", |_| true),
                    ("config_refs", |v| {
                        v.as_array().is_some_and(|refs| {
                            refs.iter()
                                .all(|v| fields(v, &[("slot", names), ("from", endpoint)]))
                        })
                    }),
                ],
            )
        })
    })
}
fn valid(value: &Value) -> bool {
    let Some(o) = value.as_object() else {
        return false;
    };
    let Some(Value::Int(kind)) = o.get("kind") else {
        return false;
    };
    let Some(kind) = ApprovalEffectKind::from_tag(*kind) else {
        return false;
    };
    let fields: &[(&str, fn(&Value) -> bool)] = match kind {
        ApprovalEffectKind::Edit => &[
            ("scope", text),
            ("create", |v| {
                v.as_array().is_some_and(|items| {
                    items
                        .iter()
                        .all(|v| fields(v, &[("name", text), ("kind", text)]))
                })
            }),
            ("update", names),
            ("retire", names),
            ("connect", wires),
            ("disconnect", wires),
            ("declarations", placed),
        ],
        ApprovalEffectKind::Http => &[
            ("method", |v| matches!(v.as_str(), Some("get" | "post"))),
            ("url", text),
            ("host", text),
            ("headers", |v| {
                v.as_array().is_some_and(|headers| {
                    headers.iter().all(|h| {
                        h.as_object().is_some_and(|h| {
                            h.len() == 2
                                && h.get("name").is_some_and(text)
                                && match (h.get("value"), h.get("secret")) {
                                    (Some(v), None) | (None, Some(v)) => text(v),
                                    _ => false,
                                }
                        })
                    })
                })
            }),
            ("body", bytes),
        ],
        ApprovalEffectKind::FileRead => &[
            ("path", bytes),
            ("range", |v| *v == Value::Null || pair(v, uint, uint)),
        ],
        ApprovalEffectKind::FileWrite => &[
            ("path", bytes),
            ("body", bytes),
            ("mode", |v| matches!(v.as_str(), Some("create" | "replace"))),
        ],
        ApprovalEffectKind::Spawn => &[
            ("program", text),
            ("arguments", |v| {
                v.as_array().is_some_and(|a| a.iter().all(text))
            }),
            ("stdin", bytes),
        ],
        ApprovalEffectKind::Notify => &[("channel", text), ("title", text), ("body", text)],
        ApprovalEffectKind::HarnessSend => &[
            ("request", text),
            ("action", |v| {
                matches!(
                    v.as_str(),
                    Some("command" | "file_change" | "permissions" | "tool")
                )
            }),
            ("summary", text),
            ("detail", |_| true),
        ],
        ApprovalEffectKind::AgentInvoke => &[
            ("harness", text),
            ("session", |v| *v == Value::Null || pair(v, text, bytes)),
            ("request", request),
        ],
    };
    o.len() == fields.len() + 1
        && fields
            .iter()
            .all(|(name, check)| o.get(name).is_some_and(check))
}
