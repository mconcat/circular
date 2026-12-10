//! One agent owns one harness session relationship.
mod spawn;
mod spawn_gate;
mod spawn_session;

use crate::config::{ConfigRejection, Slot, Spelled, Text};
use crate::{ActorType, BaseShape, ProductPayload, ProductValue, Shape};
use circular_runtime::{
    ActorContext, ActorEffects, ActorInput, ActorTypes, AgentHarnessAuthorityBearer, EditableActor,
    EffectOutcome, EmittingActor, EmittingActorFactory, FoldedConfig,
};
use spawn::TurnState;
pub use spawn::{
    AGENT_RESULT_FIELD, AgentActorPhase, AgentResultKind, agent_result_kind_arms, declared_harness,
    is_harness_identifier,
};
pub(crate) use spawn::{HARNESS, RESULT};
use spawn_session::{LeftKind, Opening, Stage};
use std::{error::Error, fmt, marker::PhantomData};

enum AgentSession {
    Spawn(TurnState),
}

fn reconnects(
    result: &Result<circular_runtime::OutcomePayload, circular_runtime::EffectFailure>,
    closing: bool,
) -> bool {
    !closing
        && matches!(
            result,
            Err(circular_runtime::EffectFailure::InterpreterFault(
                circular_runtime::InterpreterFault::Interrupted
            ))
        )
}

pub struct AgentActor<V, I> {
    config: FoldedConfig,
    session: AgentSession,
    marker: PhantomData<fn() -> (V, I)>,
}

pub(crate) const TERMINAL: Slot<crate::config::TerminalName> =
    Slot::new("terminal", crate::config::TerminalName);

pub(crate) const INSTRUCTIONS: Slot<Text> = Slot::new("instructions", Text);
pub(crate) const MODEL: Slot<Text> = Slot::new("model", Text);

circular_core::closed_table! {
    /// The session's byte transport, independent of the selected harness.
    pub enum AgentTransport {
        Pipe => "pipe",
        Pty => "pty",
    }
}
pub(crate) const TRANSPORT: Slot<Spelled<AgentTransport>> = Slot::new(
    "transport",
    Spelled::new(&AgentTransport::ALL, AgentTransport::as_str),
);

/// The transport the config writes, if any. An unwritten transport is the selected harness's
/// declared default; the engine resolves it and assembly hands it to `enable_session`.
pub fn declared_transport(
    config: &FoldedConfig,
) -> Result<Option<AgentTransport>, ConfigRejection> {
    let schema = crate::registration(ActorType::Agent).spec().config();
    let mut fields = schema.open(config.value())?;
    fields
        .take("transport")
        .map(|_| schema.read(&mut fields, &TRANSPORT))
        .transpose()
}

struct DeclaredSession {
    instructions: Option<String>,
    model: Option<String>,
    working_folder: Option<circular_runtime::NormalizedPath>,
    terminal: Option<circular_runtime::AgentTerminalName>,
}

/// The effect port receives instructions decoded by the agent config reader.
pub fn declared_instructions(config: &FoldedConfig) -> Result<Option<String>, AgentFactoryError> {
    declared_session(config).map(|session| session.instructions)
}

/// The model name a spawned harness receives when the session opens.
pub fn declared_model(config: &FoldedConfig) -> Result<Option<String>, AgentFactoryError> {
    declared_session(config).map(|session| session.model)
}

/// The folder a spawned harness starts in and may write, decoded by the agent config reader.
pub fn declared_working_folder(
    config: &FoldedConfig,
) -> Result<Option<circular_runtime::NormalizedPath>, AgentFactoryError> {
    declared_session(config).map(|session| session.working_folder)
}

/// The terminal name decoded by the shared agent reader; assembly interprets its tty default.
pub fn declared_terminal(
    config: &FoldedConfig,
) -> Result<Option<circular_runtime::AgentTerminalName>, AgentFactoryError> {
    declared_session(config).map(|session| session.terminal)
}

/// The config reader is shared by admission, assembly and activation.
fn declared_session(config: &FoldedConfig) -> Result<DeclaredSession, AgentFactoryError> {
    let value = config
        .for_type(ActorType::Agent)
        .map_err(|_| AgentFactoryError::InvalidConfig { slot: None })?;
    let schema = crate::registration(ActorType::Agent).spec().config();
    let mut fields = schema.open(value)?;
    let _harness = spawn::read_harness(schema, &mut fields)?;
    declared_transport(config)?;
    let terminal = fields
        .take("terminal")
        .map(|_| schema.read(&mut fields, &TERMINAL))
        .transpose()?;
    schema.read(&mut fields, &RESULT)?;
    let instructions = fields
        .take("instructions")
        .map(|_| schema.read(&mut fields, &INSTRUCTIONS))
        .transpose()?;
    let model = fields
        .take("model")
        .map(|_| schema.read(&mut fields, &MODEL))
        .transpose()?;
    let tools = fields.take("tools").map_or(Ok(&[][..]), |value| {
        value.as_array().ok_or(AgentFactoryError::InvalidTools)
    })?;
    spawn::allowed_tool_policy(tools)?;
    let working_folder = fields
        .take("working_folder")
        .map(|value| {
            value
                .as_str()
                .and_then(|text| {
                    circular_runtime::NormalizedPath::new(text)
                        .ok()
                        .filter(|path| path.as_path() == std::path::Path::new(text))
                })
                .ok_or(AgentFactoryError::InvalidWorkingFolder)
        })
        .transpose()?;
    Ok(DeclaredSession {
        instructions,
        model,
        working_folder,
        terminal,
    })
}

pub(crate) fn judge(
    config: &FoldedConfig,
    inlets: &crate::inlet_shapes::ResolvedInletShapes,
) -> Result<(), AgentFactoryError> {
    declared_session(config)?;
    if let Ok(turn) = circular_core::PortId::try_new("turn")
        && let Some(ground) = inlets.get(&turn)
        && matches!(
            ground.as_shape(),
            Shape::Base(
                BaseShape::Null
                    | BaseShape::Bool
                    | BaseShape::Int
                    | BaseShape::UInt
                    | BaseShape::Float
            )
        )
    {
        return Err(AgentFactoryError::InvalidTurnShape);
    }
    Ok(())
}

impl<V, I> AgentActor<V, I> {
    /// Assembly enables the session with the transport it opens: the written one, else the
    /// harness declaration's default.
    pub fn enable_session(&mut self, transport: AgentTransport) {
        let AgentSession::Spawn(s) = &mut self.session;
        s.transport = Some(transport);
        s.live = Some(Default::default());
    }
}
const AGENT_STATE_SCHEMA: u16 = 6;
fn edit_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl<V: Clone + From<u16> + PartialEq, I: Clone + Ord> EditableActor for AgentActor<V, I> {
    type StateVersion = V;
    type EffectId = I;
    fn on_config_change(&mut self, config: &FoldedConfig) -> circular_runtime::ConfigChangeOutcome {
        use crate::capability_config::{approval_path, edit_grant};
        use circular_runtime::{Capability, ConfigChangeOutcome};

        let old = self.config.value();
        let Ok(new) = config.for_type(ActorType::Agent) else {
            return ConfigChangeOutcome::ReplaceIncarnation;
        };
        if let (Some(before), Some(after)) = (
            edit_grant((ActorType::Agent, old)),
            edit_grant((ActorType::Agent, new)),
        ) && before != after
        {
            let path = approval_path(Capability::Edit);
            if let Some(previous) = crate::config::config_at(old, path.segments())
                && crate::flatten::replace(new, path.segments(), previous).as_ref() == Ok(old)
            {
                self.config = config.clone();
                return ConfigChangeOutcome::Absorbed;
            }
        }
        ConfigChangeOutcome::ReplaceIncarnation
    }
    fn close_status(&self) -> Result<bool, circular_runtime::EffectFailure> {
        match &self.session {
            AgentSession::Spawn(s) => Ok(s
                .live
                .as_ref()
                .map_or(matches!(s.phase, AgentActorPhase::Ready), |s| {
                    matches!(s.stage, Stage::Closed(_))
                })),
        }
    }
    fn waiting(
        &self,
    ) -> Option<(
        circular_protocol::actor_events::ActorHealthReason,
        circular_core::RecordedInstant,
    )> {
        use circular_protocol::actor_events::{ActorHealthReason, ActorHealthReasonCode};
        let AgentSession::Spawn(state) = &self.session;
        let s = state.live.as_ref()?;
        let dirty = s.dirty_at.filter(|_| {
            matches!(s.stage, Stage::Open) && !s.busy() && !s.closing && s.input_dirty()
        });
        let question = s
            .question
            .as_ref()
            .map(|(_, at)| *at)
            .filter(|_| matches!(s.stage, Stage::Open) && s.busy() && !s.closing);
        let refused = s
            .refused
            .and_then(|(status, at)| Some((status.blocks()?, at)));
        let stage = match s.stage {
            Stage::Ended {
                opening: Some(opening),
                ..
            } => Stage::Opening(opening),
            stage => stage,
        };
        let (code, at) = match (stage, refused) {
            (
                Stage::Opening(Opening {
                    since: Some(at),
                    left: None,
                }),
                _,
            ) if state.transport == Some(AgentTransport::Pty) && !s.closing => {
                (ActorHealthReasonCode::HookChannelPending, at)
            }
            (_, Some(refused)) => refused,
            (
                Stage::Closed(Some(left))
                | Stage::Opening(Opening {
                    left: Some(left), ..
                }),
                None,
            ) => (
                match left.kind {
                    LeftKind::Refused => ActorHealthReasonCode::SessionRefused,
                    LeftKind::Ended => ActorHealthReasonCode::SessionEnded,
                },
                left.at,
            ),
            _ => match dirty
                .map(|at| (ActorHealthReasonCode::InputLineDirty, at))
                .or(question.map(|at| (ActorHealthReasonCode::QuestionPending, at)))
            {
                Some(reason) => reason,
                None => (
                    ActorHealthReasonCode::EditPending,
                    s.asked
                        .values()
                        .filter_map(|state| match state {
                            spawn_session::Asked::Waiting(at, _) => Some(*at),
                            spawn_session::Asked::AnsweredFirst(_)
                            | spawn_session::Asked::Failed(..) => None,
                        })
                        .min()?,
                ),
            },
        };
        Some((
            ActorHealthReason {
                code,
                detail: ProductValue::Null,
            },
            at,
        ))
    }
    fn unanswered(&self) -> Vec<(Box<[u8]>, circular_core::RecordedInstant, String)> {
        let AgentSession::Spawn(state) = &self.session;
        state.live.as_ref().map_or_else(Vec::new, |session| {
            session
                .asked
                .iter()
                .filter_map(|(question, state)| match state {
                    spawn_session::Asked::Waiting(at, program) => {
                        Some((question.clone(), *at, program.clone()))
                    }
                    spawn_session::Asked::AnsweredFirst(_) | spawn_session::Asked::Failed(..) => {
                        None
                    }
                })
                .collect()
        })
    }
    fn hand_over(&mut self, to: &mut Self) -> bool {
        match (&mut self.session, &mut to.session) {
            (
                AgentSession::Spawn(TurnState {
                    live: Some(from), ..
                }),
                AgentSession::Spawn(TurnState {
                    live: Some(into), ..
                }),
            ) => from.hand_over(into),
            _ => false,
        }
    }
    fn try_checkpoint(
        &self,
    ) -> Result<Option<circular_runtime::ActorState<V>>, circular_runtime::ActorCheckpointError>
    {
        let (tag, value) = match &self.session {
            AgentSession::Spawn(state) => {
                if state.live.as_ref().is_some_and(|s| {
                    s.unannounced
                        || s.input_dirty()
                        || s.turn.is_some()
                        || s.accepted
                            .as_ref()
                            .is_some_and(|t| t.pending_text.is_none())
                }) || matches!(state.phase, AgentActorPhase::Invoking { .. })
                {
                    return Ok(None);
                }
                ("spawn", state.state_value())
            }
        };
        let value = ProductValue::array([ProductValue::string(tag), value]);
        Ok(Some(circular_runtime::ActorState::new(
            V::from(AGENT_STATE_SCHEMA),
            circular_core::encode(
                &value,
                circular_core::Ceilings::for_boundary(circular_core::Boundary::ActorState),
            )?,
        )))
    }
    fn restore(
        &mut self,
        checkpoint: circular_runtime::ActorState<V>,
    ) -> Result<(), circular_runtime::ActorRestoreError<V>> {
        let (schema, bytes) = checkpoint.into_parts();
        if schema != V::from(AGENT_STATE_SCHEMA) {
            return Err(circular_runtime::ActorRestoreError::SchemaBeyondLadder { schema });
        }
        let decoded = circular_core::decode(
            &bytes,
            circular_core::Ceilings::for_boundary(circular_core::Boundary::ActorState),
        )
        .ok();
        let restored = decoded.and_then(|value| {
            let ProductValue::Array(fields) = value else {
                return None;
            };
            let [tag, value] = <[ProductValue; 2]>::try_from(fields).ok()?;
            match (&mut self.session, tag.as_str()?) {
                (AgentSession::Spawn(state), "spawn") => {
                    if let Some(s) = &mut state.live {
                        let ProductValue::Array(fields) = value else {
                            return None;
                        };
                        let [
                            resume,
                            accounts,
                            ProductValue::UInt(next_ref),
                            ProductValue::UInt(next_timer),
                            ProductValue::Array(notices),
                            stage,
                            ProductValue::Bool(closing),
                            pending,
                            asked,
                            ProductValue::Array(edit_inputs),
                            refused,
                        ] = <[ProductValue; 11]>::try_from(fields).ok()?
                        else {
                            return None;
                        };
                        let asked = spawn_session::SessionState::read_asked(asked)?;
                        let edit_inputs = edit_inputs
                            .into_iter()
                            .map(|value| match value {
                                ProductValue::String(text) => Some(text),
                                _ => None,
                            })
                            .collect::<Option<std::collections::VecDeque<_>>>()?;
                        let stage = Stage::from_value(&stage)?;
                        let refused = match refused {
                            ProductValue::Null => None,
                            ProductValue::Array(fields) => {
                                let [ProductValue::String(status), ProductValue::UInt(at)] =
                                    <[ProductValue; 2]>::try_from(fields).ok()?
                                else {
                                    return None;
                                };
                                let status =
                                    circular_runtime::harness_session::AccountStatus::from_str(
                                        &status,
                                    )?;
                                status.blocks()?;
                                Some((status, circular_core::RecordedInstant::from_millis(at)))
                            }
                            _ => return None,
                        };
                        let resume = match resume {
                            ProductValue::Null => None,
                            ProductValue::String(v) => Some(v),
                            _ => return None,
                        };
                        let turn = match pending {
                            ProductValue::Null => None,
                            ProductValue::Array(fields) if matches!(stage, Stage::Opening(_)) => {
                                let [ProductValue::UInt(reference), ProductValue::String(text)] =
                                    <[ProductValue; 2]>::try_from(fields).ok()?
                                else {
                                    return None;
                                };
                                if reference >= next_ref {
                                    return None;
                                }
                                Some(spawn_session::SessionTurn::pending(reference, text))
                            }
                            _ => return None,
                        };
                        s.accounts =
                            circular_runtime::harness_session::AccountState::from_value(&accounts)?;
                        s.asked = asked;
                        s.edit_inputs = edit_inputs;
                        s.resume = resume;
                        s.unannounced = false;
                        s.stage = stage;
                        s.closing = closing;
                        s.accepted = turn;
                        s.turn = None;
                        s.next_ref = next_ref;
                        s.window_dirty = false;
                        s.written_keys = None;
                        s.pending_keys.clear();
                        s.cleared_keys = None;
                        s.dirty_at = None;
                        s.gate.next_timer = next_timer;
                        s.gate.notices = notices;
                        s.refused = refused;
                        return Some(());
                    }
                    let (session, phase) = state.restore_value(value)?;
                    state.session = session;
                    state.phase = phase;
                    Some(())
                }
                _ => None,
            }
        });
        restored.ok_or(circular_runtime::ActorRestoreError::DecodeFailed { schema })
    }
}

impl<T> EmittingActor<T, ProductPayload> for AgentActor<T::StateVersion, T::EffectId>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::Event: crate::StampedEvent,
    T::StateVersion: From<u16> + PartialEq,
    T::Grants: AgentHarnessAuthorityBearer,
{
    fn owns_pending_reply(&self, inlet: &crate::PortId, payload: &ProductPayload) -> bool {
        let AgentSession::Spawn(s) = &self.session;
        if inlet.as_str() == "tool_result" {
            let Some(reply) = crate::agent_tool_wire::decode_tool_reply_call(payload) else {
                return false;
            };
            return match &s.live {
                Some(session) => session.tools.contains(&reply),
                None => match &s.phase {
                    spawn::AgentActorPhase::AwaitingTool { call } => &reply == call.id(),
                    _ => false,
                },
            };
        }
        let Some(fields) = payload.value().as_object() else {
            return false;
        };
        if inlet.as_str() != "control" {
            return false;
        }
        let Some(session) = &s.live else {
            return false;
        };
        match fields.get("op").and_then(ProductValue::as_str) {
            Some("answer") => {
                return s.answers_question(fields.get("request").and_then(ProductValue::as_str));
            }
            Some("decide") => {}
            _ => return false,
        }
        let identity = match fields.get("gate") {
            Some(ProductValue::UInt(n)) => Some(*n),
            Some(ProductValue::Int(n)) => (*n).try_into().ok(),
            _ => None,
        };
        identity.is_some_and(|id| session.gate.permissions.contains_key(&id))
    }

    fn accepts(&self, inlet: &circular_core::PortId) -> bool {
        let AgentSession::Spawn(state) = &self.session;
        state.accepts(inlet)
    }
    fn on_event(
        &mut self,
        input: &ActorInput<T::Event>,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        let AgentSession::Spawn(state) = &mut self.session;
        state.on_event::<T>(input, context)
    }
    fn on_answer(
        &mut self,
        question: &[u8],
        result: &circular_protocol::declaration_payload::CommandResult,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        use circular_protocol::declaration_payload::{Accepted, CommandResult};
        let AgentSession::Spawn(state) = &mut self.session;
        let Some(session) = state.live.as_mut() else {
            return ActorEffects::empty();
        };
        let mut input = serde_json::Map::new();
        match result {
            CommandResult::Rejected(rejected) => {
                input.insert("result".into(), "rejected".into());
                input.insert("code".into(), rejected.code.into());
                input.insert("message".into(), rejected.message.as_str().into());
                if let Some(hint) = &rejected.hint {
                    input.insert("hint".into(), hint.as_str().into());
                }
                if let Some(at) = rejected
                    .at
                    .as_ref()
                    .and_then(crate::parse_config::value_json)
                {
                    input.insert("at".into(), at);
                }
            }
            CommandResult::Accepted(accepted) => {
                input.insert("result".into(), "accepted".into());
                let revision = match accepted {
                    Accepted::Transition(value) => value.as_object().and_then(|object| {
                        let target = object.get("target_scope")?;
                        let ProductValue::Array(revisions) = object.get("revisions")? else {
                            return None;
                        };
                        revisions
                            .iter()
                            .filter_map(ProductValue::as_object)
                            .find(|row| row.get("scope") == Some(target))?
                            .get("authoring_after")
                    }),
                    Accepted::Nothing => None,
                };
                let revision = match revision {
                    Some(ProductValue::Array(fields)) => match fields.as_slice() {
                        [ProductValue::Int(2), ProductValue::Bytes(bytes)] => {
                            edit_hex(bytes).into()
                        }
                        _ => serde_json::Value::Null,
                    },
                    _ => serde_json::Value::Null,
                };
                input.insert("revision".into(), revision);
            }
        }
        let text = session.fold_asked(question.into(), spawn_session::Asked::AnsweredFirst(input));
        state.edit_replied(text, context.recorded_instant())
    }
    fn on_adopted(
        &mut self,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        match &mut self.session {
            AgentSession::Spawn(state) if state.live.is_some() => {
                state.session_input(context.recorded_instant(), |_| ActorEffects::empty())
            }
            _ => ActorEffects::empty(),
        }
    }
    fn on_outcome(
        &mut self,
        outcome: &EffectOutcome<T::EffectId>,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        let AgentSession::Spawn(state) = &mut self.session;
        state.on_outcome::<T>(outcome, context)
    }
    fn on_lifecycle(
        &mut self,
        life: circular_runtime::ActorLifecycle,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        match &mut self.session {
            AgentSession::Spawn(s) if s.live.is_some() => match life {
                circular_runtime::ActorLifecycle::Opened => s
                    .open_on(spawn_session::Demand::Life, context.recorded_instant())
                    .unwrap_or_else(ActorEffects::empty),
                circular_runtime::ActorLifecycle::Closing => s.session_close(false),
                circular_runtime::ActorLifecycle::Replacing => s.session_close(true),
            },
            AgentSession::Spawn(_) => ActorEffects::empty(),
        }
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AgentFactoryError {
    InvalidConfig {
        slot: Option<&'static str>,
    },
    Config(ConfigRejection),
    InvalidTools,
    /// `working_folder` is not a string holding an absolute path without `..`.
    InvalidWorkingFolder,
    InvalidTurnShape,
    MissingGrant,
}

impl fmt::Display for AgentFactoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(rejection) => rejection.fmt(formatter),
            Self::InvalidConfig { slot: None } => {
                formatter.write_str("config belongs to a different actor type (expected agent)")
            }
            Self::InvalidConfig { slot: Some(slot) } => {
                write!(formatter, "agent config.{slot} is invalid")
            }
            Self::InvalidTools => {
                formatter.write_str("agent tools do not match the registered tool schema")
            }
            Self::InvalidWorkingFolder => {
                formatter.write_str("agent working_folder must be an absolute path with no `..`")
            }
            Self::InvalidTurnShape => formatter.write_str(
                "agent turn inlet requires text, bytes, or a structured event object (trigger a text actor with bang for pulses)",
            ),
            Self::MissingGrant => formatter.write_str("agent has no harness grant"),
        }
    }
}

impl Error for AgentFactoryError {}

impl From<ConfigRejection> for AgentFactoryError {
    fn from(rejection: ConfigRejection) -> Self {
        Self::Config(rejection)
    }
}

pub struct AgentFactory<T>(PhantomData<fn() -> T>);
impl<T> EmittingActorFactory<ProductPayload> for AgentFactory<T>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::Event: crate::StampedEvent,
    T::StateVersion: From<u16> + PartialEq,
    T::Grants: AgentHarnessAuthorityBearer,
{
    const TYPE: ActorType = ActorType::Agent;
    const DISPOSITION: circular_runtime::EditDisposition =
        circular_runtime::EditDisposition::AbsorbsSome;
    const CHECKPOINTS: bool = true;
    type Grants = T::Grants;
    type Types = T;
    type Instance = AgentActor<T::StateVersion, T::EffectId>;
    type Error = AgentFactoryError;
    fn create(config: &FoldedConfig, grants: &Self::Grants) -> Result<Self::Instance, Self::Error> {
        declared_session(config)?;
        let schema = crate::registration(ActorType::Agent).spec().config();
        let mut fields = schema.open(config.value())?;
        let harness = spawn::read_harness(schema, &mut fields)?;
        let result_kind = schema.read(&mut fields, &RESULT)?;
        let tools = fields.take("tools").map_or(&[][..], |value| {
            value
                .as_array()
                .expect("shared config reader checked tools")
        });
        let session = AgentSession::Spawn(TurnState {
            harness,
            transport: None,
            result_kind,
            allowed_tools: spawn::allowed_tool_policy(tools)?,
            grant: grants
                .agent_harness_authority()
                .ok_or(AgentFactoryError::MissingGrant)?,
            session: None,
            phase: AgentActorPhase::Ready,
            live: None,
            controlled: crate::approval_config::controlled(fields.take("approval")),
        });
        Ok(AgentActor {
            config: config.clone(),
            session,
            marker: PhantomData,
        })
    }
}

#[cfg(test)]
impl<V, I> AgentActor<V, I> {
    pub(crate) fn for_test(
        harness: circular_runtime::AgentHarnessName,
        grant: circular_runtime::Granted<circular_runtime::AgentHarness>,
    ) -> Self {
        Self {
            config: FoldedConfig::minted(
                ActorType::Agent,
                ProductValue::Object(Default::default()),
            ),
            session: AgentSession::Spawn(TurnState::for_test(harness, grant)),
            marker: PhantomData,
        }
    }
    fn spawn(&self) -> &TurnState {
        let AgentSession::Spawn(state) = &self.session;
        state
    }
    fn phase(&self) -> &AgentActorPhase {
        &self.spawn().phase
    }
}

impl AgentFactoryError {
    pub(crate) fn create_rejection(self) -> crate::CreateInputAdmissionError {
        use crate::{ConfigPath, CreateInputAdmissionError as E};
        match self {
            Self::Config(error) => error.into(),
            error => {
                let detail = crate::actor_registry::ProductFactoryError::Agent(error).detail();
                let path = detail
                    .slot()
                    .unwrap_or("")
                    .split('.')
                    .filter(|part| !part.is_empty())
                    .fold(ConfigPath::root(), |path, part| path.join_key(part));
                E::outside_space(path)
            }
        }
    }
}
