use circular_core::{BaseShape, Boundary, Ceilings, Value};

pub type SessionResume = String;
circular_core::closed_table! {
    pub enum AccountStatus {
        Available => "available",
        QuotaExhausted => "quota_exhausted",
        AuthenticationRequired => "authentication_required",
        QueryFailed => "query_failed",
        RequestLimited => "request_limited",
    }
}
impl AccountStatus {
    /// The effect failure a turn ends with when the harness adapter declared this status as
    /// the reason the harness refused that turn. Statuses that are not refusals have none.
    #[must_use]
    pub const fn refusal(self) -> Option<crate::EffectFailure> {
        match self {
            Self::QuotaExhausted => Some(crate::EffectFailure::QuotaExhausted),
            Self::AuthenticationRequired => Some(crate::EffectFailure::AuthenticationRequired),
            Self::RequestLimited => Some(crate::EffectFailure::RequestLimited),
            Self::Available | Self::QueryFailed => None,
        }
    }

    /// The health reason this status blocks its account with until the account is checked
    /// again. An agent whose turn the harness refused with this status waits with this reason
    /// until a later completed turn of that incarnation clears it. `request_limited` refuses one
    /// turn and blocks nothing.
    #[must_use]
    pub const fn blocks(self) -> Option<circular_protocol::actor_events::ActorHealthReasonCode> {
        use circular_protocol::actor_events::ActorHealthReasonCode;
        match self {
            Self::QuotaExhausted => Some(ActorHealthReasonCode::QuotaExhausted),
            Self::AuthenticationRequired => Some(ActorHealthReasonCode::AuthenticationRequired),
            Self::Available | Self::QueryFailed | Self::RequestLimited => None,
        }
    }
}

/// This agent's account history, folded from its recorded harness arrivals.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountState {
    pub current: Option<String>,
    observations: std::collections::BTreeMap<(String, String), AccountObservation>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct AccountObservation {
    latest: HarnessSessionEvent,
    blocked: Option<HarnessSessionEvent>,
}
impl AccountState {
    /// Returns whether the arrival carries new information.
    pub fn observe(&mut self, event: &HarnessSessionEvent) -> bool {
        match event.kind() {
            "account_selected" | "account_in_use" => {
                let account = event.text("account").unwrap().to_owned();
                let changed = self.current.as_ref() != Some(&account);
                self.current = Some(account);
                changed
            }
            "account_recheck" => {
                let account = event.text("account").unwrap();
                for ((id, _), row) in &mut self.observations {
                    if id == account {
                        row.blocked = None;
                    }
                }
                true
            }
            "account_observation" => {
                let Some(account) = event.text("account") else {
                    return false;
                };
                let key = (account.to_owned(), event.text("scope").unwrap().to_owned());
                let previous = self.observations.get(&key);
                let status = event.account_status().unwrap();
                let blocked = match status {
                    AccountStatus::QueryFailed | AccountStatus::RequestLimited => {
                        previous.and_then(|row| row.blocked.clone())
                    }
                    AccountStatus::Available
                    | AccountStatus::QuotaExhausted
                    | AccountStatus::AuthenticationRequired => {
                        status.blocks().map(|_| event.clone())
                    }
                };
                if previous.is_some_and(|row| row.latest == *event && row.blocked == blocked) {
                    return false;
                }
                self.observations.insert(
                    key,
                    AccountObservation {
                        latest: event.clone(),
                        blocked,
                    },
                );
                true
            }
            _ => false,
        }
    }
    pub fn reason(&self, account: &str) -> Option<AccountStatus> {
        self.observations.iter().find_map(|((id, _), row)| {
            (id == account)
                .then(|| {
                    row.blocked
                        .as_ref()
                        .and_then(HarnessSessionEvent::account_status)
                })
                .flatten()
        })
    }
    pub fn reset_observations(&self) -> Value {
        Value::array(
            self.observations
                .values()
                .filter_map(|row| row.blocked.as_ref().map(|event| event.value().clone())),
        )
    }
    pub fn value(&self) -> Value {
        Value::array([
            self.current.as_ref().map_or(Value::Null, Value::string),
            Value::array(self.observations.values().map(|row| {
                Value::array([
                    row.latest.value().clone(),
                    row.blocked
                        .as_ref()
                        .map_or(Value::Null, |event| event.value().clone()),
                ])
            })),
        ])
    }
    pub fn from_value(value: &Value) -> Option<Self> {
        let [current, observations] = value.as_array()? else {
            return None;
        };
        let current = match current {
            Value::Null => None,
            Value::String(id) => Some(id.clone()),
            _ => return None,
        };
        let mut state = Self {
            current,
            ..Self::default()
        };
        for row in observations.as_array()? {
            let [event, blocked] = row.as_array()? else {
                return None;
            };
            let latest = HarnessSessionEvent::from_value(event.clone())?;
            if latest.kind() != "account_observation" {
                return None;
            }
            let blocked = if *blocked == Value::Null {
                None
            } else {
                let event = HarnessSessionEvent::from_value(blocked.clone())?;
                if event.kind() != "account_observation"
                    || event.text("account") != latest.text("account")
                    || event.text("scope") != latest.text("scope")
                    || event
                        .account_status()
                        .and_then(AccountStatus::blocks)
                        .is_none()
                {
                    return None;
                }
                Some(event)
            };
            let key = (
                latest.text("account")?.to_owned(),
                latest.text("scope")?.to_owned(),
            );
            if state
                .observations
                .insert(key, AccountObservation { latest, blocked })
                .is_some()
            {
                return None;
            }
        }
        Some(state)
    }
}

/// A checked command. Only `steer`, `interrupt` and `answer` are public controls.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessCommand(Value);
/// A checked arrival from this actor's own harness session.
#[derive(Clone, Debug, PartialEq)]
pub struct HarnessSessionEvent(Value);
impl Eq for HarnessCommand {}
impl Eq for HarnessSessionEvent {}

const EVENT_KIND: &str = "kind";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionEventForm {
    pub kind: &'static str,
    pub fields: &'static [SessionEventField],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionEventField {
    pub name: &'static str,
    pub shape: BaseShape,
    pub about: &'static str,
}

pub const INPUT_LINE: SessionEventForm = SessionEventForm {
    kind: "input_line",
    fields: &[SessionEventField {
        name: "dirty",
        shape: BaseShape::Bool,
        about: "True if the terminal's input line holds input that has not been submitted or cleared.",
    }],
};
pub const SESSION_EVENT_FORMS: &[SessionEventForm] = &[INPUT_LINE];

impl SessionEventForm {
    pub fn admits(&self, value: &Value) -> bool {
        let names: Vec<_> = std::iter::once(EVENT_KIND)
            .chain(self.fields.iter().map(|field| field.name))
            .collect();
        word(value, EVENT_KIND) == Some(self.kind)
            && fields(value, &names, &[])
            && self.fields.iter().all(|field| {
                value
                    .as_object()
                    .and_then(|object| object.get(field.name))
                    .is_some_and(|value| value.kind().base_shape() == Some(field.shape))
            })
    }

    pub fn event(&self, values: &[Value]) -> Option<HarnessSessionEvent> {
        if values.len() != self.fields.len() {
            return None;
        }
        let fields = self
            .fields
            .iter()
            .zip(values)
            .map(|(field, value)| (field.name, value.clone()));
        let kind = (EVENT_KIND, Value::string(self.kind));
        HarnessSessionEvent::from_value(Value::object(std::iter::once(kind).chain(fields)).ok()?)
    }
}

fn fields(value: &Value, names: &[&str], text: &[&str]) -> bool {
    optional_fields(value, names, text, &[])
}
fn optional_fields(value: &Value, names: &[&str], text: &[&str], optional: &[&str]) -> bool {
    value.as_object().is_some_and(|o| {
        o.iter()
            .all(|(name, _)| names.contains(&name) || optional.contains(&name))
            && names.iter().all(|n| o.get(n).is_some())
            && text
                .iter()
                .all(|n| o.get(n).and_then(Value::as_str).is_some())
    })
}
fn word<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.as_object()?.get(key)?.as_str()
}
fn turn_ref(value: &Value) -> Option<u64> {
    uint(value.as_object()?.get("ref")?)
}
fn uint(value: &Value) -> Option<u64> {
    match value {
        Value::UInt(value) => Some(*value),
        Value::Int(value) => (*value).try_into().ok(),
        _ => None,
    }
}
fn answers(value: &Value) -> bool {
    value.as_object().is_some_and(|o| {
        o.iter().all(|(_, v)| {
            v.as_array()
                .is_some_and(|a| a.iter().all(|s| s.as_str().is_some()))
        })
    })
}
impl HarnessCommand {
    pub fn from_value(value: Value) -> Option<Self> {
        let ok = match word(&value, "op")? {
            "turn" => {
                fields(&value, &["op", "ref", "text"], &["text"]) && turn_ref(&value).is_some()
            }
            "steer" => fields(&value, &["op", "text"], &["text"]),
            "keys" => {
                fields(&value, &["op", "ref", "bytes"], &[])
                    && turn_ref(&value).is_some()
                    && matches!(value.as_object()?.get("bytes"), Some(Value::Bytes(_)))
            }
            "interrupt" | "close" | "account_refresh" | "prompt_ready" => {
                fields(&value, &["op"], &[])
            }
            "answer" => {
                fields(&value, &["op", "request", "answers"], &["request"])
                    && answers(value.as_object()?.get("answers")?)
            }
            "tool_result" => fields(&value, &["op", "request", "result"], &["request"]),
            "permission" => {
                optional_fields(
                    &value,
                    &["op", "request", "allow", "action", "summary", "detail"],
                    &["request", "action", "summary"],
                    &["reason", "budget_ms"],
                ) && matches!(
                    word(&value, "action"),
                    Some("command" | "file_change" | "permissions" | "tool")
                ) && matches!(value.as_object()?.get("allow"), Some(Value::Bool(_)))
                    && value
                        .as_object()?
                        .get("reason")
                        .is_none_or(|v| v.as_str().is_some())
                    && value
                        .as_object()?
                        .get("budget_ms")
                        .is_none_or(|v| uint(v).is_some())
            }
            _ => false,
        };
        (ok && circular_core::encode(&value, Ceilings::for_boundary(Boundary::Journal)).is_ok())
            .then_some(Self(value))
    }
    pub fn value(&self) -> &Value {
        &self.0
    }
    pub fn op(&self) -> &str {
        word(&self.0, "op").unwrap()
    }
    pub fn turn_ref(&self) -> Option<u64> {
        turn_ref(&self.0)
    }
    pub fn field(&self, key: &str) -> Option<&Value> {
        self.0.as_object()?.get(key)
    }
    pub fn permission_allow(&self) -> bool {
        self.op() == "permission" && self.field("allow") == Some(&Value::Bool(true))
    }
    pub fn deny(&self) -> Option<Self> {
        if self.op() != "permission" {
            return None;
        }
        let value = Value::object(self.0.as_object()?.iter().map(|(k, v)| {
            (
                k.to_owned(),
                if k == "allow" {
                    Value::Bool(false)
                } else {
                    v.clone()
                },
            )
        }))
        .ok()?;
        Self::from_value(value)
    }
    pub fn new(op: &str, fields: impl IntoIterator<Item = (&'static str, Value)>) -> Self {
        Self::from_value(
            Value::object(std::iter::once(("op", Value::string(op))).chain(fields))
                .expect("distinct command fields"),
        )
        .expect("internal command has the declared shape")
    }
    pub(crate) fn encode(&self) -> Vec<u8> {
        circular_core::encode(&self.0, Ceilings::for_boundary(Boundary::Journal))
            .expect("checked command fits the journal boundary")
    }
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        Self::from_value(
            circular_core::decode(bytes, Ceilings::for_boundary(Boundary::Journal)).ok()?,
        )
    }
}
impl HarnessSessionEvent {
    pub fn input_line(dirty: bool) -> Self {
        INPUT_LINE
            .event(&[Value::Bool(dirty)])
            .expect("input line event has the declared shape")
    }

    pub fn input_line_dirty(&self) -> Option<bool> {
        if self.kind() != INPUT_LINE.kind {
            return None;
        }
        self.field(INPUT_LINE.fields[0].name)?.as_bool()
    }

    /// Last key batch wholly consumed by startup, submission, or an answer to a question the
    /// harness asked in its own terminal.
    pub fn keys_through(&self) -> Option<u64> {
        uint(self.field("keys_through")?)
    }
    /// Receiving coordinate of the key batch containing the human submit key.
    pub fn key_cause(&self) -> Option<u64> {
        uint(self.field("cause")?)
    }
    pub fn from_value(value: Value) -> Option<Self> {
        let ok = match word(&value, EVENT_KIND)? {
            "session_opened" => {
                fields(&value, &["kind", "session"], &[])
                    && matches!(
                        value.as_object()?.get("session")?,
                        Value::String(_) | Value::Null
                    )
            }
            "resume_refused" => fields(&value, &["kind", "session"], &["session"]),
            kind if kind == INPUT_LINE.kind => INPUT_LINE.admits(&value),
            "session_started" => {
                fields(&value, &["kind", "session", "keys_through"], &["session"])
                    && value
                        .as_object()?
                        .get("keys_through")
                        .is_some_and(|v| *v == Value::Null || uint(v).is_some())
            }
            "turn_started" => {
                fields(&value, &["kind", "turn", "ref"], &["turn"]) && turn_ref(&value).is_some()
            }
            "prompt_submitted" => {
                fields(
                    &value,
                    &["kind", "session", "prompt", "cause", "ref", "keys_through"],
                    &["session", "prompt"],
                ) && ["cause", "ref", "keys_through"].iter().all(|key| {
                    value
                        .as_object()
                        .unwrap()
                        .get(key)
                        .is_some_and(|v| *v == Value::Null || uint(v).is_some())
                }) && (value.as_object()?.get("cause") == Some(&Value::Null)
                    || value.as_object()?.get("ref") == Some(&Value::Null))
            }
            "turn_stopped" => {
                optional_fields(
                    &value,
                    &["kind", "session", "text"],
                    &["session", "text"],
                    &["status", "reason", "edit_program", "edit_capture"],
                ) && edit_capture_fields(&value)
                    && turn_end_fields(&value)
            }
            "notification" => {
                optional_fields(
                    &value,
                    &["kind", "reason"],
                    &["reason"],
                    &["cause", "session", "observations"],
                ) && ["cause", "session"].iter().all(|k| {
                    value
                        .as_object()
                        .unwrap()
                        .get(k)
                        .is_none_or(|v| v.as_str().is_some())
                }) && value.as_object()?.get("observations").is_none_or(|v| {
                    v.as_array().is_some_and(|rows| {
                        rows.iter().all(|row| {
                            Self::from_value(row.clone())
                                .is_some_and(|event| event.kind() == "account_observation")
                        })
                    })
                })
            }
            "progress" => {
                optional_fields(
                    &value,
                    &["kind", "turn", "part", "text"],
                    &["turn", "part", "text"],
                    &["item", "phase", "elapsed_ms", "keys_through"],
                ) && matches!(
                    word(&value, "part"),
                    Some(
                        "message"
                            | "plan"
                            | "command"
                            | "file_change"
                            | "reasoning"
                            | "tool"
                            | "unsupported"
                    )
                ) && value
                    .as_object()?
                    .get("item")
                    .is_none_or(|v| v.as_str().is_some())
                    && value.as_object()?.get("phase").is_none_or(|v| {
                        matches!(v.as_str(), Some("start" | "end"))
                            && matches!(
                                word(&value, "part"),
                                Some("command" | "file_change" | "tool")
                            )
                    })
                    && value
                        .as_object()?
                        .get("elapsed_ms")
                        .is_none_or(|v| uint(v).is_some() && word(&value, "phase") == Some("end"))
                    && value
                        .as_object()?
                        .get("keys_through")
                        .is_none_or(|v| *v == Value::Null || uint(v).is_some())
            }
            "tool_call" => fields(
                &value,
                &["kind", "turn", "request", "tool", "arguments"],
                &["turn", "request", "tool", "arguments"],
            ),
            "permission" => {
                optional_fields(
                    &value,
                    &["kind", "turn", "request", "action", "summary", "detail"],
                    &["turn", "request", "action", "summary"],
                    &["item"],
                ) && matches!(
                    word(&value, "action"),
                    Some("command" | "file_change" | "permissions" | "tool")
                ) && value
                    .as_object()?
                    .get("item")
                    .is_none_or(|v| v.as_str().is_some())
            }
            "question" => fields(
                &value,
                &["kind", "turn", "request", "questions"],
                &["turn", "request", "questions"],
            ),
            "turn_completed" => {
                optional_fields(
                    &value,
                    &["kind", "turn", "ref", "status", "text"],
                    &["turn", "status", "text"],
                    &["reason", "edit_program", "edit_capture"],
                ) && edit_capture_fields(&value)
                    && turn_end_fields(&value)
                    && turn_ref(&value).is_some()
            }
            "account_observation" => {
                optional_fields(
                    &value,
                    &[
                        "kind",
                        "status",
                        "source",
                        "scope",
                        "used_percent",
                        "reset_at",
                    ],
                    &["status", "source", "scope"],
                    &["account"],
                ) && word(&value, "status")
                    .and_then(AccountStatus::from_str)
                    .is_some()
                    && value
                        .as_object()?
                        .get("used_percent")
                        .is_some_and(|v| match v {
                            Value::Null => true,
                            Value::Float(number) => number.get() >= 0.0,
                            _ => uint(v).is_some(),
                        })
                    && ["reset_at"].iter().all(|k| {
                        value
                            .as_object()
                            .unwrap()
                            .get(k)
                            .is_some_and(|v| *v == Value::Null || uint(v).is_some())
                    })
                    && value
                        .as_object()?
                        .get("account")
                        .is_none_or(|v| v.as_str().is_some())
            }
            "account_selected" | "account_in_use" | "account_recheck" => fields(
                &value,
                &["kind", "account", "reason"],
                &["account", "reason"],
            ),
            "session_ended" => fields(&value, &["kind", "reason"], &["reason"]),
            _ => false,
        };
        (ok && circular_core::encode(&value, Ceilings::for_boundary(Boundary::Journal)).is_ok())
            .then_some(Self(value))
    }
    pub fn account_status(&self) -> Option<AccountStatus> {
        self.text("status").and_then(AccountStatus::from_str)
    }
    /// The declared refusal a completed turn carries in its optional `reason`.
    /// This is the one reading of that field as a harness refusal.
    pub fn turn_refusal(&self) -> Option<AccountStatus> {
        if self.kind() != "turn_completed" {
            return None;
        }
        self.text("reason")
            .and_then(AccountStatus::from_str)
            .filter(|status| status.refusal().is_some())
    }
    pub fn value(&self) -> &Value {
        &self.0
    }
    pub fn kind(&self) -> &str {
        word(&self.0, EVENT_KIND).unwrap()
    }
    pub fn turn_ref(&self) -> Option<u64> {
        turn_ref(&self.0)
    }
    pub fn text(&self, key: &str) -> Option<&str> {
        word(&self.0, key)
    }
    pub fn field(&self, key: &str) -> Option<&Value> {
        self.0.as_object()?.get(key)
    }
}

/// How a turn ended, shared by `turn_stopped` and `turn_completed`: a present `status` is
/// `completed`, `interrupted` or `failed`, and a present `reason` is text.
fn turn_end_fields(value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    fields.get("status").is_none_or(|_| {
        matches!(
            word(value, "status"),
            Some("completed" | "interrupted" | "failed")
        )
    }) && fields.get("reason").is_none_or(|v| v.as_str().is_some())
}
fn edit_capture_fields(value: &Value) -> bool {
    let Some(fields) = value.as_object() else {
        return false;
    };
    match (fields.get("edit_program"), fields.get("edit_capture")) {
        (None, None) => true,
        (Some(Value::String(_)), None) => true,
        (None, Some(Value::String(code))) => matches!(code.as_str(), "exists" | "not_file" | "io"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_submission_preserves_cause_separately_from_consumed_keys() {
        for (cause, reference, through) in [
            (Value::UInt(12), Value::Null, Value::UInt(9)),
            (Value::UInt(12), Value::Null, Value::UInt(12)),
            (Value::Null, Value::UInt(3), Value::UInt(12)),
        ] {
            let value = Value::object([
                ("kind", Value::string("prompt_submitted")),
                ("session", Value::string("s")),
                ("prompt", Value::string("hello")),
                ("cause", cause.clone()),
                ("ref", reference.clone()),
                ("keys_through", through.clone()),
            ])
            .unwrap();
            let event = HarnessSessionEvent::from_value(value.clone()).unwrap();
            assert_eq!(event.value(), &value);
            assert_eq!(
                event.key_cause(),
                if cause == Value::Null { None } else { Some(12) }
            );
            assert_eq!(
                event.turn_ref(),
                if reference == Value::Null {
                    None
                } else {
                    Some(3)
                }
            );
            assert_eq!(
                event.keys_through(),
                if through == Value::UInt(9) {
                    Some(9)
                } else {
                    Some(12)
                }
            );
            for (key, bad) in [
                ("cause", Value::string("12")),
                ("keys_through", Value::Int(-1)),
                ("ref", Value::Bool(false)),
                (
                    if cause == Value::Null { "cause" } else { "ref" },
                    Value::UInt(5),
                ),
            ] {
                let invalid =
                    Value::object(value.as_object().unwrap().iter().map(|(k, v)| {
                        (k.to_owned(), if k == key { bad.clone() } else { v.clone() })
                    }))
                    .unwrap();
                assert!(HarnessSessionEvent::from_value(invalid).is_none());
            }
        }
    }

    #[test]
    fn stop_has_no_input_line_boundary() {
        let stop = Value::object([
            ("kind", Value::string("turn_stopped")),
            ("session", Value::string("s")),
            ("text", Value::string("hello")),
        ])
        .unwrap();
        assert_eq!(
            HarnessSessionEvent::from_value(stop.clone())
                .unwrap()
                .value(),
            &stop
        );
        let obsolete = Value::object(
            stop.as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.to_owned(), v.clone()))
                .chain([("keys_through".to_owned(), Value::UInt(12))]),
        )
        .unwrap();
        assert!(HarnessSessionEvent::from_value(obsolete).is_none());
    }

    #[test]
    fn session_start_requires_a_nullable_consumed_key_boundary() {
        for through in [Value::Null, Value::UInt(12), Value::Int(12)] {
            let start = Value::object([
                ("kind", Value::string("session_started")),
                ("session", Value::string("s")),
                ("keys_through", through.clone()),
            ])
            .unwrap();
            let event = HarnessSessionEvent::from_value(start.clone()).unwrap();
            assert_eq!(event.value(), &start);
            assert_eq!(
                event.keys_through(),
                if through == Value::Null {
                    None
                } else {
                    Some(12)
                }
            );
        }
        for through in [
            None,
            Some(Value::Int(-1)),
            Some(Value::string("12")),
            Some(Value::Bool(false)),
        ] {
            let start = Value::object(
                [
                    ("kind", Value::string("session_started")),
                    ("session", Value::string("s")),
                ]
                .into_iter()
                .chain(through.map(|v| ("keys_through", v))),
            )
            .unwrap();
            assert!(HarnessSessionEvent::from_value(start).is_none());
        }
    }

    #[test]
    fn raw_keys_preserve_non_utf8_bytes_in_the_existing_command_codec() {
        let value = Value::object([
            ("op", Value::string("keys")),
            ("ref", Value::UInt(7)),
            ("bytes", Value::Bytes(vec![0, 27, 255, 13])),
        ])
        .unwrap();
        let command = HarnessCommand::from_value(value.clone()).unwrap();
        assert_eq!(
            HarnessCommand::decode(&command.encode()).unwrap().value(),
            &value
        );
        assert!(
            HarnessCommand::from_value(
                Value::object([
                    ("op", Value::string("keys")),
                    ("ref", Value::UInt(7)),
                    ("bytes", Value::string("text"))
                ])
                .unwrap()
            )
            .is_none()
        );
    }

    #[test]
    fn resume_refusal_is_an_independent_event_with_a_required_session() {
        let value = Value::object([
            ("kind", Value::string("resume_refused")),
            ("session", Value::string("old-session")),
        ])
        .unwrap();
        assert_eq!(
            HarnessSessionEvent::from_value(value.clone())
                .unwrap()
                .value(),
            &value
        );
        for value in [
            Value::object([("kind", Value::string("resume_refused"))]).unwrap(),
            Value::object([
                ("kind", Value::string("resume_refused")),
                ("session", Value::Null),
            ])
            .unwrap(),
            Value::object([
                ("kind", Value::string("session_opened")),
                ("session", Value::string("new-session")),
                ("resume_refused", Value::string("old-session")),
            ])
            .unwrap(),
        ] {
            assert!(HarnessSessionEvent::from_value(value).is_none());
        }
    }

    fn progress(
        extra: impl IntoIterator<Item = (&'static str, Value)>,
    ) -> Option<HarnessSessionEvent> {
        HarnessSessionEvent::from_value(
            Value::object(
                [
                    ("kind", Value::string("progress")),
                    ("turn", Value::string("t")),
                    ("part", Value::string("command")),
                    ("text", Value::string("echo one")),
                ]
                .into_iter()
                .chain(extra),
            )
            .unwrap(),
        )
    }

    #[test]
    fn session_item_lifecycle_fields_are_optional_and_typed() {
        assert!(progress([]).is_some());
        assert!(
            progress([
                ("item", Value::string("i")),
                ("phase", Value::string("start"))
            ])
            .is_some()
        );
        assert!(
            progress([
                ("phase", Value::string("end")),
                ("elapsed_ms", Value::Int(0))
            ])
            .is_some()
        );
        assert!(
            progress([
                ("phase", Value::string("end")),
                ("elapsed_ms", Value::UInt(27))
            ])
            .is_some()
        );
        for extra in [
            vec![("item", Value::Int(1))],
            vec![("phase", Value::string("running"))],
            vec![("elapsed_ms", Value::Int(1))],
            vec![
                ("phase", Value::string("start")),
                ("elapsed_ms", Value::Int(1)),
            ],
            vec![
                ("phase", Value::string("end")),
                ("elapsed_ms", Value::Int(-1)),
            ],
        ] {
            assert!(progress(extra).is_none());
        }
    }
}
