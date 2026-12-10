//! The session half of spawn. All state below is folded from this actor's arrivals.
use super::spawn::{
    TurnState, bytes_payload, failed_turn, out_of_domain, outcome_cause, payload_shape, port,
    turn_payload,
};
use crate::actor_support::{answer_err, outcome_subject};
use crate::{ProductPayload, ProductValue as Value, Shape};
use circular_core::RecordedInstant;
use circular_runtime::{
    ActorEffects, AgentPayload, AgentToolCall, AgentToolCallId, Effect, EffectFailure,
    EffectOutcome, EffectTerm, HarnessCommand, HarnessSessionEvent, InterpreterFault,
    OutcomePayload, ProcessingCause, ToolName, classify_effect_failure,
    harness_session::AccountStatus,
};

/// Owned from arrival. Text is held only until session_opened submits this turn.
pub(super) struct SessionTurn {
    pub r#ref: u64,
    harness_id: Option<String>,
    pub pending_text: Option<String>,
    reply: TurnReply,
}
enum TurnReply {
    /// A wire submission or terminal input has an answer on result.
    Result,
    /// The harness continued an open session on its own.
    Record,
}
impl SessionTurn {
    pub fn pending(r#ref: u64, text: String) -> Self {
        Self {
            r#ref,
            harness_id: None,
            pending_text: Some(text),
            reply: TurnReply::Result,
        }
    }
    fn session_failed(self, cause: ProcessingCause) -> ActorEffects<ProductPayload> {
        match self.reply {
            TurnReply::Result => failed_turn(cause),
            TurnReply::Record => self.interrupted(),
        }
    }
    fn interrupted(self) -> ActorEffects<ProductPayload> {
        record(
            Value::object([
                ("kind", Value::string("turn_completed")),
                ("ref", Value::UInt(self.r#ref)),
                ("turn", self.harness_id.map_or(Value::Null, Value::string)),
                ("status", Value::string("interrupted")),
                ("text", Value::string("")),
            ])
            .unwrap(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Stage {
    Opening(Opening),
    Open,
    Closing,
    Ended {
        at: RecordedInstant,
        opening: Option<Opening>,
    },
    Closed(Option<Left>),
}
pub(super) enum Demand<'a> {
    Life,
    Turn,
    Settled(&'a Result<OutcomePayload, EffectFailure>),
}
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Opening {
    pub since: Option<RecordedInstant>,
    pub left: Option<Left>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Left {
    pub kind: LeftKind,
    pub at: RecordedInstant,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum LeftKind {
    Refused,
    Ended,
}

impl Default for Stage {
    fn default() -> Self {
        Self::Opening(Opening::default())
    }
}
impl Opening {
    fn value(self) -> [Value; 2] {
        [
            self.since
                .map_or(Value::Null, |at| Value::UInt(at.millis())),
            self.left.map_or(Value::Null, Left::value),
        ]
    }
    fn from_value(since: &Value, left: &Value) -> Option<Self> {
        Some(Self {
            since: match since {
                Value::Null => None,
                Value::UInt(at) => Some(RecordedInstant::from_millis(*at)),
                _ => return None,
            },
            left: Left::from_value(left)?,
        })
    }
}
impl Left {
    fn value(self) -> Value {
        Value::array([
            Value::string(match self.kind {
                LeftKind::Refused => "refused",
                LeftKind::Ended => "ended",
            }),
            Value::UInt(self.at.millis()),
        ])
    }
    fn from_value(value: &Value) -> Option<Option<Self>> {
        match value {
            Value::Null => Some(None),
            Value::Array(fields) => {
                let [Value::String(kind), Value::UInt(at)] = fields.as_slice() else {
                    return None;
                };
                let kind = match kind.as_str() {
                    "refused" => LeftKind::Refused,
                    "ended" => LeftKind::Ended,
                    _ => return None,
                };
                Some(Some(Self {
                    kind,
                    at: RecordedInstant::from_millis(*at),
                }))
            }
            _ => None,
        }
    }
}
impl Stage {
    pub(super) fn value(self) -> Value {
        match self {
            Self::Opening(opening) => {
                let [since, left] = opening.value();
                Value::array([Value::UInt(0), since, left])
            }
            Self::Open => Value::array([Value::UInt(1)]),
            Self::Closing => Value::array([Value::UInt(2)]),
            Self::Ended { at, opening } => Value::array([
                Value::UInt(3),
                Value::UInt(at.millis()),
                opening.map_or(Value::Null, |opening| Value::array(opening.value())),
            ]),
            Self::Closed(left) => {
                Value::array([Value::UInt(4), left.map_or(Value::Null, Left::value)])
            }
        }
    }
    pub(super) fn from_value(value: &Value) -> Option<Self> {
        match value.as_array()? {
            [Value::UInt(0), since, left] => Some(Self::Opening(Opening::from_value(since, left)?)),
            [Value::UInt(1)] => Some(Self::Open),
            [Value::UInt(2)] => Some(Self::Closing),
            [Value::UInt(3), Value::UInt(at), opening] => Some(Self::Ended {
                at: RecordedInstant::from_millis(*at),
                opening: match opening {
                    Value::Null => None,
                    Value::Array(fields) => {
                        let [since, left] = fields.as_slice() else {
                            return None;
                        };
                        Some(Opening::from_value(since, left)?)
                    }
                    _ => return None,
                },
            }),
            [Value::UInt(4), left] => Some(Self::Closed(Left::from_value(left)?)),
            _ => None,
        }
    }
}

/// One half of an Edit question, folded only from the actor's recorded outcome and answer
/// arrivals. The reply input names the captured program, which only the Edit outcome carries.
#[derive(Clone)]
pub(super) enum Asked {
    /// The Edit outcome came first: when it was recorded and the captured program.
    Waiting(RecordedInstant, String),
    /// The answer came first: its reply fields wait for the program the Edit outcome names.
    AnsweredFirst(serde_json::Map<String, serde_json::Value>),
    /// The Edit outcome came first and failed while this incarnation was closing: the captured
    /// program and the failed reply fields, held until the incarnation that follows takes them.
    Failed(String, serde_json::Map<String, serde_json::Value>),
}

/// One edit reply input line: the reply fields and the captured program they answer.
pub(super) fn edit_reply(
    program: &str,
    mut reply: serde_json::Map<String, serde_json::Value>,
) -> String {
    reply.insert("program".into(), program.into());
    serde_json::Value::Object(reply).to_string()
}

#[derive(Default)]
pub(super) struct SessionState {
    pub asked: std::collections::BTreeMap<Box<[u8]>, Asked>,
    pub edit_inputs: std::collections::VecDeque<String>,
    pub resume: Option<String>,
    /// An unidentified opening still owes a notice on the next open.
    pub unannounced: bool,
    pub accounts: circular_runtime::harness_session::AccountState,
    pub stage: Stage,
    /// The wire turn waiting for a prompt receipt. Its send may already be in flight.
    pub accepted: Option<SessionTurn>,
    /// The turn the harness has actually started.
    pub turn: Option<SessionTurn>,
    pub next_ref: u64,
    pub window_dirty: bool,
    pub written_keys: Option<circular_core::ArrivalIndex>,
    pub pending_keys: std::collections::BTreeSet<circular_core::ArrivalIndex>,
    pub cleared_keys: Option<circular_core::ArrivalIndex>,
    pub dirty_at: Option<RecordedInstant>,
    pub tools: std::collections::BTreeSet<AgentToolCallId>,
    /// The harness's pending question and the recorded instant of its `question` arrival.
    pub question: Option<(String, RecordedInstant)>,
    pub closing: bool,
    pub gate: super::spawn_gate::Gate,
    pub refused: Option<(AccountStatus, circular_core::RecordedInstant)>,
}
impl SessionState {
    /// The one fold of an Edit question's two halves: the answer (`AnsweredFirst`) and the
    /// outcome (`Waiting`, or `Failed`). Whichever comes second empties the question and makes
    /// the reply input line from the outcome's program and the answer's fields; edit's
    /// disposition comes before a failed outcome. A failed outcome with nothing to meet is its
    /// own reply, except in a closing incarnation, which holds it for the one that follows.
    /// The same half twice keeps the first (the member column admits one answer per question).
    pub(super) fn fold_asked(&mut self, question: Box<[u8]>, half: Asked) -> Option<String> {
        let (program, reply) = match (self.asked.remove(&question), half) {
            (
                Some(Asked::AnsweredFirst(reply)),
                Asked::Waiting(_, program) | Asked::Failed(program, _),
            )
            | (
                Some(Asked::Waiting(_, program) | Asked::Failed(program, _)),
                Asked::AnsweredFirst(reply),
            ) => (program, reply),
            (None, Asked::Failed(program, reply)) if !self.closing => (program, reply),
            (held, half) => {
                self.asked.insert(question, held.unwrap_or(half));
                return None;
            }
        };
        Some(edit_reply(&program, reply))
    }
    /// Move this incarnation's questions and the inputs they owe into the incarnation that
    /// follows: these inputs after that incarnation's own, then each question folded there.
    /// True when something moved.
    pub(super) fn hand_over(&mut self, to: &mut Self) -> bool {
        if self.asked.is_empty() && self.edit_inputs.is_empty() {
            return false;
        }
        to.edit_inputs.append(&mut self.edit_inputs);
        for (question, half) in std::mem::take(&mut self.asked) {
            if let Some(text) = to.fold_asked(question, half) {
                to.edit_inputs.push_back(text);
            }
        }
        true
    }
    pub(super) fn asked_value(&self) -> Value {
        Value::array(self.asked.iter().map(|(question, state)| {
            let (at, text) = match state {
                Asked::Waiting(at, program) => (Value::UInt(at.millis()), program.clone()),
                Asked::AnsweredFirst(reply) => (
                    Value::Null,
                    serde_json::Value::Object(reply.clone()).to_string(),
                ),
                Asked::Failed(program, reply) => (
                    Value::String(program.clone()),
                    serde_json::Value::Object(reply.clone()).to_string(),
                ),
            };
            Value::array([Value::Bytes(question.to_vec()), at, Value::String(text)])
        }))
    }
    pub(super) fn read_asked(value: Value) -> Option<std::collections::BTreeMap<Box<[u8]>, Asked>> {
        let Value::Array(rows) = value else {
            return None;
        };
        let mut asked = std::collections::BTreeMap::new();
        for row in rows {
            let Value::Array(fields) = row else {
                return None;
            };
            let [Value::Bytes(question), at, Value::String(text)] =
                <[Value; 3]>::try_from(fields).ok()?
            else {
                return None;
            };
            let reply = |text: &str| match serde_json::from_str(text).ok()? {
                serde_json::Value::Object(reply) => Some(reply),
                _ => None,
            };
            let state = match at {
                Value::UInt(at) => Asked::Waiting(RecordedInstant::from_millis(at), text),
                Value::Null => Asked::AnsweredFirst(reply(&text)?),
                Value::String(program) => Asked::Failed(program, reply(&text)?),
                _ => return None,
            };
            if asked.insert(question.into_boxed_slice(), state).is_some() {
                return None;
            }
        }
        Some(asked)
    }
    pub fn input_dirty(&self) -> bool {
        self.window_dirty || self.written_keys > self.cleared_keys || !self.pending_keys.is_empty()
    }
    pub fn busy(&self) -> bool {
        self.turn.is_some() || self.accepted.is_some()
    }
    fn submitted(&mut self, reference: Option<u64>, id: Option<&str>) -> bool {
        if self
            .accepted
            .as_ref()
            .is_some_and(|turn| Some(turn.r#ref) == reference)
        {
            if self.turn.is_some() {
                return false;
            }
            self.turn = self.accepted.take();
        }
        let Some(turn) = self
            .turn
            .as_mut()
            .filter(|turn| Some(turn.r#ref) == reference)
        else {
            return false;
        };
        turn.harness_id = id.map(str::to_owned);
        true
    }
    fn end_current(&mut self) -> Option<SessionTurn> {
        let turn = self.turn.take();
        self.tools.clear();
        self.question = None;
        self.gate.finish_turn();
        turn
    }
    /// Take the matching turn. A stale reference leaves the current turn alone.
    fn end_turn(&mut self, reference: Option<u64>) -> Option<SessionTurn> {
        if self
            .accepted
            .as_ref()
            .is_some_and(|turn| Some(turn.r#ref) == reference)
        {
            if self.turn.is_none() {
                self.end_current();
            }
            return self.accepted.take();
        }
        if self
            .turn
            .as_ref()
            .is_some_and(|turn| Some(turn.r#ref) == reference)
        {
            return self.end_current();
        }
        None
    }
}
fn emit(name: &str, value: Value) -> ActorEffects<ProductPayload> {
    ActorEffects::emit(
        port(name),
        ProductPayload::new(
            payload_shape(Shape::Object {
                fields: crate::FieldMap::try_new(Vec::new()).unwrap(),
                open: true,
            }),
            value,
        ),
    )
}
pub(super) fn record(value: Value) -> ActorEffects<ProductPayload> {
    emit("record", value)
}
fn refused(cause: ProcessingCause) -> ActorEffects<ProductPayload> {
    ActorEffects::reject(outcome_subject(), cause)
}
fn settle_session_turns(
    turns: [Option<SessionTurn>; 2],
    cause: Option<ProcessingCause>,
) -> ActorEffects<ProductPayload> {
    turns
        .into_iter()
        .flatten()
        .fold(ActorEffects::empty(), |effects, turn| {
            effects.concat(match &cause {
                Some(cause) => turn.session_failed(cause.clone()),
                None => turn.interrupted(),
            })
        })
}

fn open_failed(
    turns: [Option<SessionTurn>; 2],
    cause: ProcessingCause,
) -> ActorEffects<ProductPayload> {
    if turns.iter().all(Option::is_none) {
        refused(cause)
    } else {
        settle_session_turns(turns, Some(cause))
    }
}
impl TurnState {
    /// Append the input-line transition after this recorded input's other effects.
    pub(super) fn session_input(
        &mut self,
        at: Option<RecordedInstant>,
        handle: impl FnOnce(&mut Self) -> ActorEffects<ProductPayload>,
    ) -> ActorEffects<ProductPayload> {
        let before = self.live.as_ref().unwrap().input_dirty();
        let effects = handle(self);
        let effects = effects.concat(self.send_edit_input_at(at));
        let s = self.live.as_mut().unwrap();
        let dirty = s.input_dirty();
        if before == dirty {
            return effects;
        }
        s.dirty_at = if dirty { at } else { None };
        let event = HarnessSessionEvent::input_line(dirty);
        effects.concat(record(event.value().clone()))
    }
    /// The reply input line a folded Edit question made, if it made one.
    pub(super) fn edit_replied(
        &mut self,
        text: Option<String>,
        at: Option<RecordedInstant>,
    ) -> ActorEffects<ProductPayload> {
        match text {
            Some(text) => self.session_input(at, |state| state.edit_input(text, at)),
            None => ActorEffects::empty(),
        }
    }
    pub(super) fn edit_input(
        &mut self,
        text: String,
        at: Option<RecordedInstant>,
    ) -> ActorEffects<ProductPayload> {
        self.live.as_mut().unwrap().edit_inputs.push_back(text);
        self.send_edit_input_at(at)
    }
    fn send_edit_input_at(&mut self, at: Option<RecordedInstant>) -> ActorEffects<ProductPayload> {
        if !self.accepts(&port("turn")) {
            return ActorEffects::empty();
        }
        let Some(text) = self.live.as_mut().unwrap().edit_inputs.pop_front() else {
            return ActorEffects::empty();
        };
        self.session_event(
            "turn",
            &bytes_payload(text.as_bytes()),
            &circular_runtime::EnvelopeResult::Ok,
            at,
            None,
        )
    }
    pub(super) fn open_on(
        &mut self,
        demand: Demand<'_>,
        at: Option<RecordedInstant>,
    ) -> Option<ActorEffects<ProductPayload>> {
        let s = self.live.as_ref().unwrap();
        let opens = match demand {
            Demand::Life => true,
            Demand::Turn => s.stage != Stage::Open,
            Demand::Settled(result) => {
                super::reconnects(result, s.closing)
                    && matches!(s.stage, Stage::Opening(_) | Stage::Open)
            }
        };
        opens.then(|| self.session_open(at))
    }
    fn session_open(&mut self, at: Option<RecordedInstant>) -> ActorEffects<ProductPayload> {
        let state = self.live.as_mut().unwrap();
        let left = match state.stage {
            Stage::Closed(left) | Stage::Opening(Opening { left, .. }) => left,
            _ => None,
        };
        state.stage = Stage::Opening(Opening { since: at, left });
        let open = ActorEffects::external(Effect::HarnessOpen {
            grant: self.grant,
            session: state.resume.clone(),
            accounts: state.accounts.clone(),
        });
        if std::mem::take(&mut state.unannounced) {
            record(
                Value::object([
                    ("kind", Value::string("notification")),
                    ("reason", Value::string("continuation_unavailable")),
                    ("cause", Value::string("session_unannounced")),
                ])
                .unwrap(),
            )
            .concat(open)
        } else {
            open
        }
    }
    pub(super) fn send(&self, command: HarnessCommand) -> ActorEffects<ProductPayload> {
        ActorEffects::external(Effect::HarnessSend {
            grant: self.grant,
            ticket: None,
            command,
        })
    }
    fn send_pending_turn(&mut self) -> ActorEffects<ProductPayload> {
        let Some(turn) = self.live.as_mut().unwrap().accepted.as_mut() else {
            return ActorEffects::empty();
        };
        let Some(text) = turn.pending_text.take() else {
            return ActorEffects::empty();
        };
        let reference = turn.r#ref;
        self.send(HarnessCommand::new(
            "turn",
            [
                ("ref", Value::UInt(reference)),
                ("text", Value::string(text)),
            ],
        ))
    }
    pub(super) fn session_close(&mut self, drain: bool) -> ActorEffects<ProductPayload> {
        let s = self.live.as_mut().unwrap();
        s.closing = true;
        if !matches!(s.stage, Stage::Opening(_) | Stage::Open) || (drain && s.busy()) {
            return ActorEffects::empty();
        }
        s.stage = Stage::Closing;
        self.send(HarnessCommand::new("close", []))
    }
    fn close_if_drained(&mut self) -> ActorEffects<ProductPayload> {
        if self.live.as_ref().unwrap().closing {
            self.session_close(true)
        } else {
            ActorEffects::empty()
        }
    }
    pub(super) fn session_event(
        &mut self,
        inlet: &str,
        payload: &ProductPayload,
        result: &circular_runtime::EnvelopeResult,
        at: Option<circular_core::RecordedInstant>,
        arrival: Option<circular_core::ArrivalIndex>,
    ) -> ActorEffects<ProductPayload> {
        if inlet == crate::TIMER_PORT_NAME {
            return self.budget_fire(payload);
        }
        if inlet == "keys" {
            let Value::Bytes(bytes) = payload.value() else {
                return out_of_domain(payload);
            };
            let s = self.live.as_mut().unwrap();
            let arrival = arrival.expect("keys have a recorded receiving coordinate");
            s.pending_keys.insert(arrival);
            return self.send(HarnessCommand::new(
                "keys",
                [
                    ("ref", Value::UInt(arrival.get())),
                    ("bytes", Value::Bytes(bytes.clone())),
                ],
            ));
        }
        if inlet == "control" {
            if payload
                .value()
                .as_object()
                .and_then(|o| o.get("op"))
                .and_then(Value::as_str)
                == Some("decide")
            {
                return self.decide(payload, at);
            }
            let s = self.live.as_ref().unwrap();
            if !s.busy() {
                return out_of_domain(payload);
            }
            let Some(command) = HarnessCommand::from_value(payload.value().clone())
                .filter(|c| matches!(c.op(), "steer" | "interrupt" | "answer"))
            else {
                return out_of_domain(payload);
            };
            if s.turn.is_none()
                && s.accepted
                    .as_ref()
                    .is_some_and(|t| t.pending_text.is_some())
            {
                if command.op() != "interrupt" {
                    return out_of_domain(payload);
                }
                let turn = self.live.as_mut().unwrap().accepted.take().unwrap();
                return turn.interrupted().concat(self.close_if_drained());
            }
            if command.op() == "answer" {
                if !self.answers_question(command.field("request").and_then(Value::as_str)) {
                    return out_of_domain(payload);
                }
                self.live.as_mut().unwrap().question = None;
            }
            return self.send(command);
        }
        if inlet == "turn" {
            let Some(text) =
                turn_payload(payload).and_then(|p| String::from_utf8(p.as_bytes().to_vec()).ok())
            else {
                return answer_err("result", payload.clone(), ProcessingCause::InputOutOfDomain);
            };
            let s = self.live.as_mut().unwrap();
            let text = s.gate.prefix(text);
            let r#ref = s.next_ref;
            s.next_ref += 1;
            s.accepted = Some(SessionTurn::pending(r#ref, text));
            return self
                .open_on(Demand::Turn, at)
                .unwrap_or_else(|| self.send_pending_turn());
        }
        if inlet == "tool_result" {
            let Some(reply) = crate::agent_tool_wire::decode_tool_reply_call(payload) else {
                return out_of_domain(payload);
            };
            let s = self.live.as_mut().unwrap();
            if !s.tools.remove(&reply) {
                return out_of_domain(payload);
            }
            let request =
                String::from_utf8(reply.as_bytes().to_vec()).expect("session call IDs are UTF-8");
            return self.send(HarnessCommand::new(
                "tool_result",
                [
                    ("request", Value::string(request)),
                    (
                        "result",
                        crate::agent_tool_wire::harness_tool_result(payload, result),
                    ),
                ],
            ));
        }
        if inlet != crate::AGENT_SESSION_INLET.name() {
            return out_of_domain(payload);
        }
        let Some(event) = HarnessSessionEvent::from_value(payload.value().clone()) else {
            return out_of_domain(payload);
        };
        let s = self.live.as_mut().unwrap();
        s.accounts.observe(&event);
        if matches!(
            event.kind(),
            "session_opened" | "session_started" | "prompt_submitted"
        ) {
            s.resume = event.text("session").map(str::to_owned);
            s.unannounced = s.resume.is_none();
        }
        s.cleared_keys = s
            .cleared_keys
            .max(event.keys_through().map(circular_core::ArrivalIndex::new));
        if let Some(dirty) = event.input_line_dirty() {
            s.window_dirty = dirty;
            return ActorEffects::empty();
        }
        match event.kind() {
            "prompt_submitted" => {
                let s = self.live.as_mut().unwrap();
                if let Some(reference) = event.turn_ref() {
                    if !s.submitted(Some(reference), event.text("session")) {
                        return out_of_domain(payload);
                    }
                    return record(event.value().clone());
                }
                if s.turn.is_some() {
                    return record(event.value().clone());
                }
                let reference = s.next_ref;
                let cause = event
                    .key_cause()
                    .or_else(|| arrival.filter(|_| s.window_dirty).map(|index| index.get()));
                let (reply, started) = match cause {
                    Some(cause) => (
                        TurnReply::Result,
                        Value::object([
                            ("kind", Value::string("turn_started")),
                            ("ref", Value::UInt(reference)),
                            ("turn", Value::string(event.text("session").unwrap())),
                            ("cause", Value::UInt(cause)),
                        ])
                        .unwrap(),
                    ),
                    None if s.stage == Stage::Open && arrival.is_some() => {
                        (TurnReply::Record, event.value().clone())
                    }
                    None => return out_of_domain(payload),
                };
                s.next_ref += 1;
                s.turn = Some(SessionTurn {
                    r#ref: reference,
                    harness_id: event.text("session").map(str::to_owned),
                    pending_text: None,
                    reply,
                });
                record(started)
            }
            "turn_stopped" => {
                let s = self.live.as_mut().unwrap();
                let Some(turn) = s
                    .turn
                    .as_ref()
                    .filter(|turn| turn.harness_id.as_deref() == event.text("session"))
                else {
                    return out_of_domain(payload);
                };
                let completed = ProductPayload::new(
                    payload.shape().clone(),
                    Value::object(
                        [
                            ("kind", Value::string("turn_completed")),
                            ("ref", Value::UInt(turn.r#ref)),
                            ("turn", Value::string(event.text("session").unwrap())),
                            (
                                "status",
                                Value::string(event.text("status").unwrap_or("completed")),
                            ),
                            ("text", event.field("text").unwrap().clone()),
                        ]
                        .into_iter()
                        .chain(
                            ["reason", "edit_program", "edit_capture"]
                                .into_iter()
                                .filter_map(|name| {
                                    event.field(name).map(|value| (name, value.clone()))
                                }),
                        ),
                    )
                    .unwrap(),
                );
                self.session_event(inlet, &completed, result, at, arrival)
            }
            "session_started"
            | "notification"
            | "account_observation"
            | "account_selected"
            | "account_recheck"
            | "account_in_use" => record(event.value().clone()),
            "session_opened" => {
                let s = self.live.as_mut().unwrap();
                if matches!(s.stage, Stage::Opening(_)) {
                    s.stage = Stage::Open;
                }
                self.send_pending_turn()
            }
            "resume_refused" => {
                self.live.as_mut().unwrap().resume = None;
                record(event.value().clone())
            }
            "turn_started" => {
                let s = self.live.as_mut().unwrap();
                if !s.submitted(event.turn_ref(), event.text("turn")) {
                    return out_of_domain(payload);
                }
                ActorEffects::empty()
            }
            "progress" => {
                let s = self.live.as_mut().unwrap();
                if event.text("phase") == Some("end")
                    && s.question
                        .as_ref()
                        .is_some_and(|(request, _)| event.text("item") == Some(request.as_str()))
                {
                    s.question = None;
                }
                record(event.value().clone()).concat(self.command_progress(&event, at))
            }
            "question" => {
                self.live.as_mut().unwrap().question = event.text("request").map(|request| {
                    (
                        request.to_owned(),
                        at.expect("session events have a recorded instant"),
                    )
                });
                record(event.value().clone())
            }
            "permission" => {
                if self.controlled {
                    let gate = arrival
                        .expect("a permission has recorded receiving coordinates")
                        .get();
                    let value = Value::object(
                        event
                            .value()
                            .as_object()
                            .unwrap()
                            .iter()
                            .map(|(key, value)| (key.to_owned(), value.clone()))
                            .chain([(String::from("gate"), Value::UInt(gate))]),
                    )
                    .unwrap();
                    self.live
                        .as_mut()
                        .unwrap()
                        .gate
                        .permissions
                        .insert(gate, event);
                    record(value)
                } else {
                    record(event.value().clone()).concat(self.send(HarnessCommand::new(
                        "permission",
                        [
                            ("request", event.field("request").unwrap().clone()),
                            ("allow", Value::Bool(true)),
                            ("action", event.field("action").unwrap().clone()),
                            ("summary", event.field("summary").unwrap().clone()),
                            ("detail", event.field("detail").unwrap().clone()),
                        ],
                    )))
                }
            }
            "tool_call" => {
                let request = event.text("request").unwrap();
                let Ok(tool) =
                    ToolName::try_from_normalized(event.text("tool").unwrap().to_owned())
                else {
                    return self.refuse_tool_call(
                        request,
                        payload,
                        ProcessingCause::DomainRejected,
                    );
                };
                if !self.tool_allowed(&tool) {
                    return self.refuse_tool_call(
                        request,
                        payload,
                        ProcessingCause::DomainRejected,
                    );
                }
                let Ok(id) = AgentToolCallId::try_from_bytes(request.as_bytes().to_vec()) else {
                    return self.refuse_tool_call(
                        request,
                        payload,
                        ProcessingCause::InputOutOfDomain,
                    );
                };
                let call = AgentToolCall::new(
                    id,
                    tool,
                    AgentPayload::new(event.text("arguments").unwrap().as_bytes()),
                );
                if !self.live.as_mut().unwrap().tools.insert(call.id().clone()) {
                    return self.refuse_tool_call(
                        request,
                        payload,
                        ProcessingCause::InputOutOfDomain,
                    );
                }
                ActorEffects::emit(
                    port("tool_request"),
                    crate::agent_tool_wire::tool_call_payload(&call),
                )
            }
            "turn_completed" => {
                let s = self.live.as_mut().unwrap();
                let Some(turn) = s.end_turn(event.turn_ref()) else {
                    return out_of_domain(payload);
                };
                let status = event.text("status").unwrap();
                let refusal = event.turn_refusal();
                if status == "completed" {
                    s.refused = None;
                } else if status == "failed"
                    && let Some(block) = refusal.filter(|r| r.blocks().is_some())
                    && s.refused.is_none_or(|(held, _)| held != block)
                {
                    s.refused = Some((block, at.expect("session events have a recorded instant")));
                }
                let effects = match (turn.reply, status) {
                    (TurnReply::Result, "completed") => {
                        let text = event.text("text").unwrap().as_bytes();
                        match self.result_kind.payload(text) {
                            Some(p) => ActorEffects::emit(port("result"), p),
                            None => answer_err(
                                "result",
                                bytes_payload(text),
                                ProcessingCause::InputOutOfDomain,
                            ),
                        }
                    }
                    (TurnReply::Result, "failed") => answer_err(
                        "result",
                        payload.clone(),
                        classify_effect_failure(
                            refusal
                                .and_then(AccountStatus::refusal)
                                .unwrap_or(EffectFailure::HarnessRefused),
                        ),
                    ),
                    _ => record(event.value().clone()),
                };
                let edit = if let Some(program) = event.text("edit_program") {
                    ActorEffects::external(Effect::Edit {
                        program: program.to_owned(),
                    })
                } else {
                    ActorEffects::empty()
                };
                effects.concat(edit).concat(self.close_if_drained())
            }
            "session_ended" => {
                let s = self.live.as_mut().unwrap();
                s.window_dirty = false;
                s.written_keys = None;
                s.cleared_keys = None;
                s.stage = Stage::Ended {
                    at: at.expect("session events have a recorded instant"),
                    opening: match s.stage {
                        Stage::Opening(opening) => Some(opening),
                        _ => None,
                    },
                };
                ActorEffects::empty()
            }
            _ => unreachable!("checked session event"),
        }
    }
    /// A `control` `answer` for `request` answers the pending question only in a pipe session:
    /// a terminal session's question takes its answer in the harness's own prompt.
    pub(super) fn answers_question(&self, request: Option<&str>) -> bool {
        self.transport == Some(crate::agent_actor::AgentTransport::Pipe)
            && self
                .live
                .as_ref()
                .and_then(|s| s.question.as_ref())
                .is_some_and(|(pending, _)| Some(pending.as_str()) == request)
    }
    pub(super) fn session_outcome<I>(
        &mut self,
        outcome: &EffectOutcome<I>,
        term: Option<&EffectTerm>,
        at: Option<RecordedInstant>,
    ) -> ActorEffects<ProductPayload> {
        if let Some(EffectTerm::HarnessSend { command, .. }) = term
            && command.op() == "keys"
        {
            let reference = circular_core::ArrivalIndex::new(command.turn_ref().unwrap());
            let s = self.live.as_mut().unwrap();
            s.pending_keys.remove(&reference);
            if matches!(outcome.result(), Ok(OutcomePayload::HarnessSend)) {
                if !matches!(s.stage, Stage::Ended { .. } | Stage::Closed(_))
                    && matches!(command.field("bytes"), Some(Value::Bytes(bytes)) if !bytes.is_empty())
                {
                    s.written_keys = s.written_keys.max(Some(reference));
                }
            }
        }
        match term {
            Some(EffectTerm::HarnessOpen { .. }) => {
                let reopened = self.open_on(Demand::Settled(outcome.result()), at);
                let s = self.live.as_mut().unwrap();
                let turns = [s.end_current(), s.accepted.take()];
                if let Some(open) = reopened {
                    s.window_dirty = false;
                    s.written_keys = None;
                    s.cleared_keys = None;
                    return Self::emit_progress(outcome.failure_progress())
                        .concat(settle_session_turns(turns, None))
                        .concat(open);
                }
                let opening = matches!(
                    s.stage,
                    Stage::Opening(_)
                        | Stage::Ended {
                            opening: Some(_),
                            ..
                        }
                );
                s.stage = Stage::Closed(if s.closing {
                    None
                } else {
                    Some(Left {
                        kind: if matches!(outcome.result(), Err(EffectFailure::HarnessRefused)) {
                            LeftKind::Refused
                        } else {
                            LeftKind::Ended
                        },
                        at: match s.stage {
                            Stage::Ended { at, .. } => at,
                            _ => at.expect("session outcomes have a recorded instant"),
                        },
                    })
                });
                s.window_dirty = false;
                s.written_keys = None;
                s.cleared_keys = None;
                let closing = s.closing;
                match outcome.result() {
                    Ok(OutcomePayload::HarnessOpen { progress }) if opening && !closing => {
                        Self::emit_progress(progress).concat(open_failed(
                            turns,
                            classify_effect_failure(EffectFailure::TransportTerminal),
                        ))
                    }
                    Ok(OutcomePayload::HarnessOpen { progress }) => {
                        Self::emit_progress(progress).concat(settle_session_turns(turns, None))
                    }
                    Ok(_) => open_failed(turns, ProcessingCause::InputOutOfDomain),
                    Err(EffectFailure::InterpreterFault(InterpreterFault::Interrupted)) => {
                        Self::emit_progress(outcome.failure_progress())
                            .concat(settle_session_turns(turns, None))
                    }
                    Err(_) if closing => Self::emit_progress(outcome.failure_progress())
                        .concat(settle_session_turns(turns, None)),
                    Err(failure) => Self::emit_progress(outcome.failure_progress()).concat(
                        settle_session_turns(turns, Some(classify_effect_failure(failure.clone()))),
                    ),
                }
            }
            Some(EffectTerm::HarnessSend { command, .. }) => match outcome.result() {
                Err(EffectFailure::InterpreterFault(InterpreterFault::Interrupted))
                    if command.op() == "turn" =>
                {
                    let s = self.live.as_mut().unwrap();
                    s.end_turn(command.turn_ref())
                        .map_or_else(ActorEffects::empty, SessionTurn::interrupted)
                        .concat(self.close_if_drained())
                }
                Ok(OutcomePayload::HarnessSend) => ActorEffects::empty(),
                Err(_) | Ok(_) if command.op() == "turn" => {
                    let progress = Self::emit_progress(outcome.failure_progress());
                    if let Some(turn) = self.live.as_mut().unwrap().end_turn(command.turn_ref()) {
                        progress
                            .concat(turn.session_failed(outcome_cause(outcome.result())))
                            .concat(self.close_if_drained())
                    } else {
                        progress.concat(refused(ProcessingCause::OutcomeUnclaimed))
                    }
                }
                Err(EffectFailure::ApprovalDenied) if command.permission_allow() => {
                    self.send(command.deny().unwrap())
                }
                Err(EffectFailure::InterpreterFault(InterpreterFault::Interrupted)) => {
                    ActorEffects::empty()
                }
                Err(_) => Self::emit_progress(outcome.failure_progress()),
                Ok(_) => refused(ProcessingCause::InputOutOfDomain),
            },
            _ => Self::emit_progress(outcome.failure_progress())
                .concat(refused(ProcessingCause::OutcomeUnclaimed)),
        }
    }
    fn refuse_tool_call(
        &self,
        request: &str,
        payload: &ProductPayload,
        cause: ProcessingCause,
    ) -> ActorEffects<ProductPayload> {
        self.send(HarnessCommand::new(
            "tool_result",
            [
                ("request", Value::string(request)),
                (
                    "result",
                    crate::agent_tool_wire::harness_tool_result(
                        payload,
                        &circular_runtime::EnvelopeResult::Err {
                            reason: circular_runtime::DeadLetterReason::Processing(cause),
                            failure_point: None,
                        },
                    ),
                ),
            ],
        ))
    }
}
