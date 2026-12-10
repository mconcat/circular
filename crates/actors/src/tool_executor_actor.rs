
use crate::agent_tool_wire::{tool_failure_payload, tool_result_payload};
use crate::config::ConfigRejection;
use crate::{ActorType, ProductPayload, ProductValue};
#[cfg(test)]
use circular_core::Tick;
use circular_core::{Fields, PortId};
#[cfg(test)]
use circular_runtime::OutcomePayload;
use circular_runtime::{
    ActorContext, ActorEffect, ActorEffects, ActorInput, ActorTypes, AgentToolCall,
    AgentToolResult, ConcreteExternalEffectTag, DeadLetterReason, EditableActor, Effect,
    EffectOutcome, EmittingActor, EmittingActorFactory, EnvelopeResult, FileReadSpec,
    FileWriteMode, FileWriteSpec, FilesystemAuthorityBearer, FoldedConfig, NormalizedPath,
    ProcessAuthorityBearer, ProcessSpec, ProcessingCause, ProgramName, ToolName,
    classify_effect_failure,
};
use std::collections::{BTreeMap, VecDeque};
use std::error::Error;
use std::fmt;
use std::marker::PhantomData;

pub(crate) const EXCLUSIVE_FIELD: &str = "exclusive";

fn port(name: &str) -> PortId {
    PortId::try_new(name).expect("registered tool executor port names are canonical")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolEffectTemplate {
    FileRead {
        path: NormalizedPath,
    },
    FileWrite {
        path: NormalizedPath,
        mode: FileWriteMode,
    },
    Spawn {
        program: ProgramName,
        arguments: Box<[Box<str>]>,
    },
}

impl ToolEffectTemplate {
    #[must_use]
    pub const fn effect(&self) -> ConcreteExternalEffectTag {
        match self {
            Self::FileRead { .. } => ConcreteExternalEffectTag::FileRead,
            Self::FileWrite { .. } => ConcreteExternalEffectTag::FileWrite,
            Self::Spawn { .. } => ConcreteExternalEffectTag::Spawn,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ToolExecutorConfig {
    tools: BTreeMap<ToolName, ToolEffectTemplate>,
    exclusive: bool,
}

impl ToolExecutorConfig {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            tools: BTreeMap::new(),
            exclusive: false,
        }
    }

    pub fn insert(
        &mut self,
        name: ToolName,
        template: ToolEffectTemplate,
    ) -> Result<(), ToolExecutorFactoryError> {
        if self.tools.insert(name, template).is_some() {
            Err(ToolExecutorFactoryError::DuplicateTool)
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Call {
    call: AgentToolCall,
    effect: ConcreteExternalEffectTag,
}

pub struct ToolExecutorActor<V, I> {
    config: ToolExecutorConfig,
    issuing: VecDeque<Call>,
    pending: BTreeMap<I, Call>,
    marker: PhantomData<fn() -> V>,
}

impl<V, I> ToolExecutorActor<V, I> {
    #[must_use]
    pub fn issuing_tool(&self) -> Option<&ToolName> {
        self.issuing.front().map(|issuing| issuing.call.tool())
    }
}

impl<V: Clone, I: Clone + Ord> EditableActor for ToolExecutorActor<V, I> {
    type StateVersion = V;
    type EffectId = I;

    fn on_config_change(
        &mut self,
        _config: &FoldedConfig,
    ) -> circular_runtime::ConfigChangeOutcome {
        circular_runtime::ConfigChangeOutcome::ReplaceIncarnation
    }
}

impl<T> EmittingActor<T, ProductPayload> for ToolExecutorActor<T::StateVersion, T::EffectId>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::Grants: FilesystemAuthorityBearer + ProcessAuthorityBearer,
{
    fn on_event(
        &mut self,
        input: &ActorInput<T::Event>,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        let Some(call) = crate::agent_tool_wire::decode_tool_call(input.payload::<T>()) else {
            return match crate::agent_tool_wire::decode_tool_call_id(input.payload::<T>()) {
                Some(call) => reply(
                    tool_failure_payload(&call, None),
                    ProcessingCause::InputOutOfDomain,
                ),
                None => ActorEffects::reject(
                    input.payload::<T>().clone(),
                    ProcessingCause::InputOutOfDomain,
                ),
            };
        };
        let Some(template) = self.config.tools.get(call.tool()) else {
            return reply(
                tool_failure_payload(call.id(), None),
                ProcessingCause::DomainRejected,
            );
        };
        let external = match template {
            ToolEffectTemplate::FileRead { path } => context
                .grants()
                .fs_read_authority(path)
                .map(|grant| Effect::file_read(grant, None, FileReadSpec::new(path.clone(), None))),
            ToolEffectTemplate::FileWrite { path, mode } => {
                context.grants().fs_write_authority(path).map(|grant| {
                    Effect::file_write(
                        grant,
                        None,
                        FileWriteSpec::new(
                            path.clone(),
                            call.arguments().as_bytes().to_vec(),
                            *mode,
                        ),
                    )
                })
            }
            ToolEffectTemplate::Spawn { program, arguments } => context
                .grants()
                .process_spawn_authority(program)
                .map(|grant| {
                    Effect::spawn(
                        grant,
                        None,
                        ProcessSpec::new(
                            program.clone(),
                            arguments.iter().map(AsRef::as_ref),
                            call.arguments().as_bytes().to_vec(),
                        ),
                    )
                }),
        };
        let external = match external {
            Ok(external) => external,
            Err(failure) => {
                return reply(
                    tool_failure_payload(call.id(), Some(template.effect())),
                    classify_effect_failure(failure),
                );
            }
        };
        self.issuing.push_back(Call {
            call,
            effect: template.effect(),
        });
        ActorEffects::external(external)
    }

    fn on_issued(&mut self, effect: &T::EffectId) {
        if let Some(call) = self.issuing.pop_front() {
            self.pending.insert(effect.clone(), call);
        }
    }

    fn accepts(&self, _inlet: &PortId) -> bool {
        !self.config.exclusive || self.pending.is_empty()
    }

    fn on_outcome(
        &mut self,
        outcome: &EffectOutcome<T::EffectId>,
        _context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        let Some(Call { call, effect }) = self.pending.remove(outcome.correlation()) else {
            return ActorEffects::reject(
                crate::actor_support::outcome_subject(),
                ProcessingCause::OutcomeUnclaimed,
            );
        };
        let result =
            match AgentToolResult::from_outcome(call.id().clone(), effect, outcome.result()) {
                Ok(result) => result,
                Err(_) => {
                    let payload = tool_failure_payload(call.id(), Some(effect));
                    return reply(payload, ProcessingCause::InputOutOfDomain);
                }
            };
        let envelope = match result.result() {
            Ok(_) => EnvelopeResult::Ok,
            Err(failure) => EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(classify_effect_failure(failure.clone())),
                failure_point: None,
            },
        };
        ActorEffects::singleton(ActorEffect::emit_result(
            port("result"),
            tool_result_payload(&result),
            envelope,
        ))
    }
}

fn reply(payload: ProductPayload, cause: ProcessingCause) -> ActorEffects<ProductPayload> {
    crate::actor_support::answer_err("result", payload, cause)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ToolExecutorFactoryError {
    InvalidConfig {
        slot: Option<&'static str>,
    },
    Config(ConfigRejection),
    DuplicateTool,
    InvalidTool,
    InvalidTemplate,
}

impl fmt::Display for ToolExecutorFactoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(rejection) => rejection.fmt(formatter),
            Self::InvalidConfig { slot: None } => formatter
                .write_str("config belongs to a different actor type (expected tool_executor)"),
            Self::InvalidConfig { slot: Some(slot) } => {
                write!(formatter, "tool_executor config.{slot} is invalid")
            }
            Self::DuplicateTool => formatter.write_str("tool_executor declares a tool twice"),
            Self::InvalidTool => formatter
                .write_str("a tool in tool_executor does not match the registered tool schema"),
            Self::InvalidTemplate => formatter.write_str("invalid tool template in tool_executor"),
        }
    }
}
impl Error for ToolExecutorFactoryError {}

impl From<ConfigRejection> for ToolExecutorFactoryError {
    fn from(rejection: ConfigRejection) -> Self {
        Self::Config(rejection)
    }
}

pub struct ToolExecutorFactory<T>(PhantomData<fn() -> T>);

impl<T> EmittingActorFactory<ProductPayload> for ToolExecutorFactory<T>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::Grants: FilesystemAuthorityBearer + ProcessAuthorityBearer,
{
    const TYPE: circular_core::ActorType = circular_core::ActorType::ToolExecutor;
    const DISPOSITION: circular_runtime::EditDisposition =
        circular_runtime::EditDisposition::Restarts;
    const CHECKPOINTS: bool = false;
    type Grants = T::Grants;
    type Types = T;
    type Instance = ToolExecutorActor<T::StateVersion, T::EffectId>;
    type Error = ToolExecutorFactoryError;

    fn create(
        config: &FoldedConfig,
        _grants: &Self::Grants,
    ) -> Result<Self::Instance, Self::Error> {
        Ok(ToolExecutorActor {
            config: declared_tools(config)?,
            issuing: VecDeque::new(),
            pending: BTreeMap::new(),
            marker: PhantomData,
        })
    }
}

fn declared_tools(config: &FoldedConfig) -> Result<ToolExecutorConfig, ToolExecutorFactoryError> {
    let value = config
        .for_type(ActorType::ToolExecutor)
        .map_err(|_| ToolExecutorFactoryError::InvalidConfig { slot: None })?;
    let schema = crate::registration(ActorType::ToolExecutor).spec().config();
    let mut fields = schema.open(value)?;
    let tools = schema.raw(&mut fields, "tools")?.as_object().ok_or(
        ToolExecutorFactoryError::InvalidConfig {
            slot: Some("tools"),
        },
    )?;
    let mut parsed = ToolExecutorConfig::new();
    parsed.exclusive = schema.raw(&mut fields, EXCLUSIVE_FIELD)?.as_bool().ok_or(
        ToolExecutorFactoryError::InvalidConfig {
            slot: Some(EXCLUSIVE_FIELD),
        },
    )?;
    for (name, value) in tools.iter() {
        let tool = ToolName::try_from_normalized(name.to_owned())
            .map_err(|_| ToolExecutorFactoryError::InvalidTool)?;
        let mut template_fields =
            Fields::open(value).map_err(|_| ToolExecutorFactoryError::InvalidTemplate)?;
        let _ = template_fields.take(crate::approval_config::APPROVAL_FIELD);
        let effect = template_fields
            .take("effect")
            .and_then(ProductValue::as_str)
            .ok_or(ToolExecutorFactoryError::InvalidTemplate)?;
        let template = match effect {
            "file_read" => ToolEffectTemplate::FileRead {
                path: template_path(&mut template_fields)?,
            },
            "file_write" => {
                let mode = match template_fields.take("mode").and_then(ProductValue::as_str) {
                    Some("create") => FileWriteMode::Create,
                    Some("replace") => FileWriteMode::Replace,
                    _ => return Err(ToolExecutorFactoryError::InvalidTemplate),
                };
                ToolEffectTemplate::FileWrite {
                    path: template_path(&mut template_fields)?,
                    mode,
                }
            }
            "spawn" => ToolEffectTemplate::Spawn {
                program: ProgramName::from_normalized(
                    template_fields
                        .take("program")
                        .and_then(ProductValue::as_str)
                        .ok_or(ToolExecutorFactoryError::InvalidTemplate)?,
                ),
                arguments: template_fields
                    .take("arguments")
                    .and_then(ProductValue::as_array)
                    .ok_or(ToolExecutorFactoryError::InvalidTemplate)?
                    .iter()
                    .map(|argument| {
                        argument
                            .as_str()
                            .map(|argument| Box::<str>::from(argument.to_owned()))
                            .ok_or(ToolExecutorFactoryError::InvalidTemplate)
                    })
                    .collect::<Result<Vec<_>, _>>()?
                    .into_boxed_slice(),
            },
            _ => return Err(ToolExecutorFactoryError::InvalidTemplate),
        };
        if template_fields.unknown().is_some() {
            return Err(ToolExecutorFactoryError::InvalidTemplate);
        }
        parsed.insert(tool, template)?;
    }
    Ok(parsed)
}

pub(crate) fn judge(
    config: &FoldedConfig,
    _inlets: &crate::inlet_shapes::ResolvedInletShapes,
) -> Result<(), ToolExecutorFactoryError> {
    declared_tools(config).map(drop)
}

fn template_path(fields: &mut Fields<'_>) -> Result<NormalizedPath, ToolExecutorFactoryError> {
    fields
        .take("path")
        .and_then(ProductValue::as_str)
        .ok_or(ToolExecutorFactoryError::InvalidTemplate)
        .and_then(|path| {
            NormalizedPath::new(path).map_err(|_| ToolExecutorFactoryError::InvalidTemplate)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tool_wire::tool_call_payload;
    use circular_plan::{
        ActorId, Config, Generation, GenerationVector, Incarnation, Name as PlanName, NamedActorId,
        ScopeId,
    };
    use circular_runtime::{
        ActorEffect, Ceiling, CpuTime, FsRead, FsReadGrant, FsWrite, FsWriteGrant, Granted,
        MemoryBytes, PathScope, PathScopes, ProcessCount, ProcessSpawn, ProcessTargets,
        ResourceCeilings, WorkspaceProcessGrant,
    };
    use circular_runtime::{AgentPayload, AgentToolCallId};

    use circular_testkit::types::TestRun;

    struct TestGrants {
        read: Granted<FsRead>,
        write: Granted<FsWrite>,
        process: Granted<ProcessSpawn>,
        paths: PathScopes,
    }
    impl FilesystemAuthorityBearer for TestGrants {
        fn fs_read_authority(
            &self,
            path: &circular_runtime::NormalizedPath,
        ) -> Result<Granted<FsRead>, circular_runtime::EffectFailure> {
            self.paths.allows(path).then_some(self.read).ok_or(
                circular_runtime::EffectFailure::ParameterDenied {
                    capability: circular_runtime::Capability::FsRead,
                },
            )
        }

        fn fs_write_authority(
            &self,
            path: &circular_runtime::NormalizedPath,
        ) -> Result<Granted<FsWrite>, circular_runtime::EffectFailure> {
            self.paths.allows(path).then_some(self.write).ok_or(
                circular_runtime::EffectFailure::ParameterDenied {
                    capability: circular_runtime::Capability::FsWrite,
                },
            )
        }
    }

    impl ProcessAuthorityBearer for TestGrants {
        fn process_spawn_authority(
            &self,
            _program: &ProgramName,
        ) -> Result<Granted<ProcessSpawn>, circular_runtime::EffectFailure> {
            Ok(self.process)
        }
    }

    type TestTypes = circular_testkit::types::TestTypes<ProductPayload, TestGrants>;

    fn grants(root: &NormalizedPath) -> TestGrants {
        let paths = PathScopes::new([PathScope::new(root.clone())]);
        let read = FsReadGrant::fs_read(paths.clone());
        let write = FsWriteGrant::fs_write(paths.clone());
        let process = WorkspaceProcessGrant::workspace_process(
            ProcessTargets::default(),
            paths.clone(),
            Vec::new(),
            ResourceCeilings::new(
                Ceiling::<CpuTime>::Unlimited,
                Ceiling::<MemoryBytes>::Unlimited,
                Ceiling::<ProcessCount>::Unlimited,
            ),
        );
        let issuer = circular_runtime::GrantIssuer::new();
        TestGrants {
            read: issuer.issue(&read),
            write: issuer.issue(&write),
            process: issuer.issue(&process),
            paths,
        }
    }

    fn context<'a>(
        actor: &'a ActorId,
        incarnation: &'a Incarnation<TestRun>,
        config: &'a Config,
        grants: &'a TestGrants,
    ) -> ActorContext<'a, TestRun, TestGrants> {
        ActorContext::new(actor, incarnation, config, grants)
    }

    #[test]
    fn tool_executor_template_keys_and_approval_are_judged_at_commit_admission() {
        let object = |fields: Vec<(&str, ProductValue)>| {
            ProductValue::object(fields).expect("unique fixture fields")
        };
        let invalid_template = Ok(Err(crate::FailureDetail::new(
            "tool_executor.invalid_template",
            Some("tools"),
        )));
        let invalid_approval = Err(crate::RegisteredCreateAdmissionError::Config(
            crate::CreateInputAdmissionError::OutsideSpace {
                path: crate::ConfigPath::root()
                    .join_key("tools")
                    .join_key("tool")
                    .join_key("approval"),
                space: Some(
                    crate::ConfigSpace::try_new(
                        crate::Shape::Base(crate::BaseShape::String),
                        crate::ConfigConstraint::ClosedTags(
                            crate::ClosedTags::try_from_members(["none", "required"]).unwrap(),
                        ),
                    )
                    .unwrap(),
                ),
            },
        ));
        let mut actual = Vec::new();
        let mut expected = Vec::new();
        for (effect, fields, extra) in [
            (
                "file_read",
                vec![("path", ProductValue::string("/tool-fixture/note"))],
                ("mode", ProductValue::string("create")),
            ),
            (
                "file_write",
                vec![
                    ("path", ProductValue::string("/tool-fixture/note")),
                    ("mode", ProductValue::string("create")),
                ],
                ("program", ProductValue::string("/tool-fixture/program")),
            ),
            (
                "spawn",
                vec![
                    ("program", ProductValue::string("/tool-fixture/program")),
                    ("arguments", ProductValue::Array(Vec::new())),
                ],
                ("cwd", ProductValue::string("/tmp")),
            ),
        ] {
            for (case, added, expected_result) in [
                ("omitted approval", None, Ok(Ok(()))),
                (
                    "approval none",
                    Some(("approval", ProductValue::string("none"))),
                    Ok(Ok(())),
                ),
                (
                    "approval required",
                    Some(("approval", ProductValue::string("required"))),
                    Ok(Ok(())),
                ),
                ("unknown key", Some(extra), invalid_template.clone()),
                (
                    "approval maybe",
                    Some(("approval", ProductValue::string("maybe"))),
                    invalid_approval.clone(),
                ),
                (
                    "approval null",
                    Some(("approval", ProductValue::Null)),
                    invalid_approval.clone(),
                ),
            ] {
                let mut template = fields.clone();
                template.push(("effect", ProductValue::string(effect)));
                template.extend(added);
                let filesystem = object(vec![
                    ("approval", ProductValue::string("none")),
                    (
                        "roots",
                        ProductValue::array([ProductValue::string("/tool-fixture")]),
                    ),
                ]);
                let config = object(vec![
                    ("tools", object(vec![("tool", object(template))])),
                    (
                        "capabilities",
                        object(vec![
                            ("FsRead", filesystem.clone()),
                            ("FsWrite", filesystem),
                            (
                                "ProcessSpawn",
                                object(vec![("approval", ProductValue::string("none"))]),
                            ),
                        ]),
                    ),
                ]);
                let result = crate::admit_registered_create(ActorType::ToolExecutor, &config).map(
                    |admitted| {
                        crate::judge_activation_config(
                            ActorType::ToolExecutor,
                            admitted.folded_config(),
                            &crate::ResolvedInletShapes::default(),
                        )
                        .map_err(|error| error.detail())
                    },
                );
                actual.push((effect, case, result));
                expected.push((effect, case, expected_result));
            }
        }
        assert_eq!(actual, expected);
    }

    #[test]
    fn parameter_denied_tool_result_preserves_the_failure_class() {
        let root = NormalizedPath::new("/tool-fixture/allowed").expect("absolute root");
        let grants = grants(&root);
        let tool = ToolName::try_from_normalized("write-note").expect("nonempty tool");
        let mut tools = ToolExecutorConfig::new();
        tools
            .insert(
                tool.clone(),
                ToolEffectTemplate::FileWrite {
                    path: NormalizedPath::new("/tool-fixture/denied.txt").expect("absolute path"),
                    mode: FileWriteMode::Replace,
                },
            )
            .expect("unique tool");
        let mut actor = ToolExecutorActor::<u16, u64> {
            config: tools,
            issuing: VecDeque::new(),
            pending: BTreeMap::new(),
            marker: PhantomData,
        };
        let named = NamedActorId::new(ScopeId::root(), PlanName::from_normalized("tools"));
        let generations = GenerationVector::for_actor(
            named.as_scoped(),
            vec![Generation::new(0)].into_boxed_slice(),
        )
        .expect("root generation");
        let incarnation =
            Incarnation::new(TestRun::default(), named.as_scoped().clone(), generations);
        let actor_id = named.as_actor_id();
        let config = Config::default();
        let context = context(&actor_id, &incarnation, &config, &grants);
        let call = AgentToolCall::new(
            AgentToolCallId::try_from_bytes(b"rollback".to_vec()).expect("nonempty id"),
            tool,
            AgentPayload::new(b"denied write".to_vec()),
        );
        let input = ActorInput::new(port("call"), tool_call_payload(&call));
        let submitted =
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_event(
                &mut actor, &input, &context,
            );
        let [
            ActorEffect::Emit {
                port,
                payload,
                result: envelope,
                ..
            },
        ] = submitted.as_slice()
        else {
            panic!("the denied tool call must emit one result before approval");
        };
        assert_eq!(port.as_str(), "result");
        let result = payload.value().as_object().expect("tool result object");
        assert_eq!(
            result.get("call"),
            Some(&ProductValue::Bytes(b"rollback".to_vec()))
        );
        assert_eq!(
            envelope,
            &EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(ProcessingCause::EffectFailed(
                    circular_runtime::EffectFailure::ParameterDenied {
                        capability: circular_runtime::Capability::FsWrite
                    }
                )),
                failure_point: None,
            }
        );
        let decoded = crate::agent_tool_wire::decode_tool_result(payload, envelope)
            .expect("the agent can read the failed tool result");
        assert_eq!(
            decoded.result(),
            &Err(circular_runtime::EffectFailure::ParameterDenied {
                capability: circular_runtime::Capability::FsWrite,
            })
        );
    }

    #[test]
    fn diverged_tool_result_preserves_both_replay_failures() {
        use circular_runtime::{Divergence, EffectFailure};

        let root = NormalizedPath::new("/tool-fixture").expect("absolute root");
        let grants = grants(&root);
        let tool = ToolName::try_from_normalized("read-note").expect("nonempty tool");
        let mut tools = ToolExecutorConfig::new();
        tools
            .insert(
                tool.clone(),
                ToolEffectTemplate::FileRead { path: root.clone() },
            )
            .expect("unique tool");
        let mut actor = ToolExecutorActor::<u16, u64> {
            config: tools,
            issuing: VecDeque::new(),
            pending: BTreeMap::new(),
            marker: PhantomData,
        };
        let named = NamedActorId::new(ScopeId::root(), PlanName::from_normalized("tools"));
        let generations = GenerationVector::for_actor(
            named.as_scoped(),
            vec![Generation::new(0)].into_boxed_slice(),
        )
        .expect("root generation");
        let incarnation =
            Incarnation::new(TestRun::default(), named.as_scoped().clone(), generations);
        let actor_id = named.as_actor_id();
        let config = Config::default();
        let context = context(&actor_id, &incarnation, &config, &grants);
        let call = AgentToolCall::new(
            AgentToolCallId::try_from_bytes(b"replayed-call".to_vec()).expect("nonempty id"),
            tool,
            AgentPayload::new(Vec::new()),
        );
        let input = ActorInput::new(port("call"), tool_call_payload(&call));

        for divergence in [Divergence::MissingRecord, Divergence::EffectMismatch] {
            let submitted = <ToolExecutorActor<u16, u64> as EmittingActor<
                TestTypes,
                ProductPayload,
            >>::on_event(&mut actor, &input, &context);
            let [ActorEffect::External(_)] = submitted.as_slice() else {
                panic!("one tool effect must be submitted");
            };
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_issued(
                &mut actor, &1,
            );
            let outcome = EffectOutcome::new(1, Err(EffectFailure::Diverged(divergence)));
            let completed = <ToolExecutorActor<u16, u64> as EmittingActor<
                TestTypes,
                ProductPayload,
            >>::on_outcome(&mut actor, &outcome, &context);
            let [
                ActorEffect::Emit {
                    port,
                    payload,
                    result: envelope,
                    ..
                },
            ] = completed.as_slice()
            else {
                panic!("the divergent tool call must emit one result");
            };
            assert_eq!(port.as_str(), "result");
            assert_eq!(
                envelope,
                &EnvelopeResult::Err {
                    reason: DeadLetterReason::Processing(ProcessingCause::EffectFailed(
                        EffectFailure::Diverged(divergence)
                    )),
                    failure_point: None,
                }
            );
            let decoded = crate::agent_tool_wire::decode_tool_result(payload, envelope)
                .expect("the agent can read the replay failure");
            assert_eq!(decoded.call(), call.id());
            assert_eq!(decoded.result(), &Err(EffectFailure::Diverged(divergence)));
        }
    }

    #[test]
    fn one_allowlisted_call_creates_one_effect_and_one_result() {
        let root = NormalizedPath::new("/tool-fixture").expect("absolute root");
        let path = NormalizedPath::new("/tool-fixture/output").expect("absolute path");
        let grants = grants(&root);
        let folded = FoldedConfig::minted(
            ActorType::ToolExecutor,
            ProductValue::object([(
                "tools",
                ProductValue::object([(
                    "write-note",
                    ProductValue::object([
                        ("effect", ProductValue::String("file_write".to_owned())),
                        (
                            "path",
                            ProductValue::String(path.as_path().to_string_lossy().into_owned()),
                        ),
                        ("mode", ProductValue::String("replace".to_owned())),
                    ])
                    .expect("template fields are unique"),
                )])
                .expect("tool names are unique"),
            )])
            .expect("config fields are unique"),
        );
        let mut actor =
            <ToolExecutorFactory<TestTypes> as EmittingActorFactory<ProductPayload>>::create(
                &folded, &grants,
            )
            .expect("file-write template parses");
        let named = NamedActorId::new(ScopeId::root(), PlanName::from_normalized("tools"));
        let generations = GenerationVector::for_actor(
            named.as_scoped(),
            vec![Generation::new(0)].into_boxed_slice(),
        )
        .expect("root generation");
        let incarnation =
            Incarnation::new(TestRun::default(), named.as_scoped().clone(), generations);
        let actor_id = named.as_actor_id();
        let raw_config = Config::default();
        let context = context(&actor_id, &incarnation, &raw_config, &grants);
        let call = AgentToolCall::new(
            AgentToolCallId::try_from_bytes(b"call-1".to_vec()).expect("nonempty id"),
            ToolName::try_from_normalized("write-note").expect("nonempty tool"),
            AgentPayload::new(b"hello".to_vec()),
        );
        let input = ActorInput::new(port("call"), tool_call_payload(&call));

        let submitted =
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_event(
                &mut actor, &input, &context,
            );
        assert!(matches!(
            submitted.as_slice(),
            [ActorEffect::External(Effect::FileWrite { spec, .. })]
                if spec.path() == &path && spec.body() == b"hello"
        ));
        <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_issued(
            &mut actor, &1,
        );

        let overlapping = <ToolExecutorActor<u16, u64> as EmittingActor<
            TestTypes,
            ProductPayload,
        >>::on_event(&mut actor, &input, &context);
        assert!(matches!(
            overlapping.as_slice(),
            [ActorEffect::External(Effect::FileWrite { .. })]
        ));
        <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_issued(
            &mut actor, &2,
        );

        let completed =
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_outcome(
                &mut actor,
                &EffectOutcome::new(1, Ok(OutcomePayload::WrittenLength(5))),
                &context,
            );
        assert!(
            matches!(completed.as_slice(), [ActorEffect::Emit { port, .. }] if port.as_str() == "result")
        );

        let unclaimed =
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_outcome(
                &mut actor,
                &EffectOutcome::new(1, Ok(OutcomePayload::WrittenLength(5))),
                &context,
            );
        assert!(
            matches!(unclaimed.as_slice(), [ActorEffect::Reject { subject, cause: ProcessingCause::OutcomeUnclaimed }] if subject.value() == &ProductValue::Null)
        );

        let mismatched =
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_outcome(
                &mut actor,
                &EffectOutcome::new(2, Ok(OutcomePayload::FileBytes(Box::from(&b"wrong"[..])))),
                &context,
            );
        assert!(matches!(
            mismatched.as_slice(),
            [ActorEffect::Emit {
                result: EnvelopeResult::Err {
                    reason: DeadLetterReason::Processing(ProcessingCause::InputOutOfDomain),
                    ..
                },
                ..
            }]
        ));

        let unknown = AgentToolCall::new(
            AgentToolCallId::try_from_bytes(b"call-2".to_vec()).expect("nonempty id"),
            ToolName::try_from_normalized("not-allowed").expect("nonempty tool"),
            AgentPayload::new(Vec::new()),
        );
        let unknown = ActorInput::new(port("call"), tool_call_payload(&unknown));
        let refused =
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_event(
                &mut actor, &unknown, &context,
            );
        let [
            ActorEffect::Emit {
                port,
                payload,
                result: envelope,
                ..
            },
        ] = refused.as_slice()
        else {
            panic!("one refusal on result: {refused:?}");
        };
        assert_eq!(port.as_str(), "result");
        assert_eq!(
            payload.value(),
            &ProductValue::object([("call", ProductValue::Bytes(b"call-2".to_vec())),])
                .expect("distinct refusal fields")
        );
        assert_eq!(
            envelope,
            &EnvelopeResult::Err {
                reason: DeadLetterReason::Processing(ProcessingCause::DomainRejected),
                failure_point: None,
            }
        );
    }

    #[test]
    fn spawn_template_preserves_exact_program_static_arguments_and_call_stdin() {
        let root = NormalizedPath::new("/tool-fixture").expect("absolute root");
        let grants = grants(&root);
        let folded = FoldedConfig::minted(
            ActorType::ToolExecutor,
            ProductValue::object([(
                "tools",
                ProductValue::object([(
                    "remediate",
                    ProductValue::object([
                        ("effect", ProductValue::String("spawn".to_owned())),
                        (
                            "program",
                            ProductValue::String("/opt/oncall/remediate".to_owned()),
                        ),
                        (
                            "arguments",
                            ProductValue::Array(
                                ["--mode", "safe"]
                                    .into_iter()
                                    .map(|value| ProductValue::String(value.to_owned()))
                                    .collect(),
                            ),
                        ),
                    ])
                    .expect("template fields are unique"),
                )])
                .expect("tool names are unique"),
            )])
            .expect("config fields are unique"),
        );
        let mut actor =
            <ToolExecutorFactory<TestTypes> as EmittingActorFactory<ProductPayload>>::create(
                &folded, &grants,
            )
            .expect("spawn template parses");
        let named = NamedActorId::new(ScopeId::root(), PlanName::from_normalized("tools"));
        let generations = GenerationVector::for_actor(
            named.as_scoped(),
            vec![Generation::new(0)].into_boxed_slice(),
        )
        .expect("root generation");
        let incarnation =
            Incarnation::new(TestRun::default(), named.as_scoped().clone(), generations);
        let actor_id = named.as_actor_id();
        let raw_config = Config::default();
        let context = context(&actor_id, &incarnation, &raw_config, &grants);
        let call = AgentToolCall::new(
            AgentToolCallId::try_from_bytes(b"call-process".to_vec()).expect("nonempty id"),
            ToolName::try_from_normalized("remediate").expect("nonempty tool"),
            AgentPayload::new(b"incident-42".to_vec()),
        );

        let submitted =
            <ToolExecutorActor<u16, u64> as EmittingActor<TestTypes, ProductPayload>>::on_event(
                &mut actor,
                &ActorInput::new(port("call"), tool_call_payload(&call)),
                &context,
            );

        assert!(matches!(
            submitted.as_slice(),
            [ActorEffect::External(Effect::Spawn { spec, .. })]
                if spec.program().as_str() == "/opt/oncall/remediate"
                    && spec.arguments().collect::<Vec<_>>() == ["--mode", "safe"]
                    && spec.stdin() == b"incident-42"
        ));
    }
}
