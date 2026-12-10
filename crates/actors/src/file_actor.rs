
use crate::actor_support::{answer_err, outcome_subject};
use crate::config::{ConfigRejection, NonZeroInterval, Slot, SlotKind, Spelled};
use crate::{ActorType, BaseShape, GroundShape, ProductPayload, ProductValue, Shape};
use circular_core::{PortId, Value};
use circular_runtime::{
    ActorContext, ActorEffect, ActorEffects, ActorInput, ActorLifecycle, ActorTypes, Capability,
    ConfigChangeOutcome, EditableActor, Effect, EffectFailure, EffectOutcome, EmittingActor,
    EmittingActorFactory, FileReadSpec, FileWriteMode, FileWriteSpec, FilesystemAuthorityBearer,
    FoldedConfig, NonZeroMillis, NormalizedPath, OutcomePayload, PathNormalizationError,
    ProcessingCause, classify_effect_failure,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{error::Error, fmt, marker::PhantomData};

pub const FILE_MODE_FIELD: &str = "mode";
pub const FILE_POLL_FIELD: &str = "poll";
pub const DEFAULT_TAIL_POLL_MS: u64 = 1_000;
const LINE_PORT: &str = "line";
const CONTROL_OP: &str = "op";

circular_core::closed_table! {
    #[derive(Ord, PartialOrd)]
    pub enum FileMode {
        Rw => "rw",
        Tail => "tail",
    }
}

circular_core::closed_table! {
    #[derive(Ord, PartialOrd)]
    pub enum ControlPulse {
        ReplayFromStart => "replay_from_start",
    }
}

impl ControlPulse {
    #[must_use]
    pub fn to_value(self) -> Value {
        Value::object([(CONTROL_OP.to_owned(), Value::string(self.as_str()))])
            .expect("one field has no duplicate")
    }

    pub fn from_value(value: &Value) -> Result<Self, ()> {
        let op = value
            .as_object()
            .ok_or(())?
            .get(CONTROL_OP)
            .and_then(Value::as_str)
            .ok_or(())?;
        Self::from_str(op).ok_or(())
    }
}

pub(crate) static MODE_SLOT: Slot<Spelled<FileMode>> = Slot::new(
    FILE_MODE_FIELD,
    Spelled::new(&[FileMode::Rw, FileMode::Tail], FileMode::as_str),
);

circular_core::closed_table! {
    #[derive(Ord, PartialOrd)]
    pub enum TailRefusal {
        NotUtf8 => "not_utf8",
        FileUnreadable => "file_unreadable",
        RootUnreadable => "root_unreadable",
        InjectionRejected => "injection_rejected",
    }
}

impl TailRefusal {
    #[must_use]
    pub fn declared(self) -> circular_runtime::DeclaredReason {
        TAIL_DEAD_LETTER_REASONS
            .resolve(self.as_str())
            .expect("tail refusal declares every arm of its closed sum")
    }
}

pub static TAIL_DEAD_LETTER_REASONS: std::sync::LazyLock<
    circular_runtime::ReasonDecl<circular_runtime::DeadLettering>,
> = std::sync::LazyLock::new(|| {
    circular_runtime::ReasonDecl::try_from_names(TailRefusal::ALL.map(TailRefusal::as_str))
        .expect("tail refusal names are distinct")
});

fn port(name: &str) -> PortId {
    PortId::try_new(name).expect("registered file port")
}

fn payload(shape: BaseShape, value: ProductValue) -> ProductPayload {
    ProductPayload::new(
        GroundShape::try_new(Shape::Base(shape)).expect("file output is ground"),
        value,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pending {
    Read,
    Write,
}

enum ModeState {
    Rw {
        pending: Option<Pending>,
    },
    Tail {
        raw_glob: Box<str>,
        poll: NonZeroMillis,
        rewind: Arc<AtomicBool>,
    },
}

pub struct FileActor<V, I> {
    path: NormalizedPath,
    mode: ModeState,
    marker: PhantomData<fn() -> (V, I)>,
}

impl<V, I> FileActor<V, I> {
    #[must_use]
    pub fn tail_spec(&self) -> Option<(&str, NonZeroMillis, Arc<AtomicBool>)> {
        match &self.mode {
            ModeState::Rw { .. } => None,
            ModeState::Tail {
                raw_glob,
                poll,
                rewind,
            } => Some((raw_glob.as_ref(), *poll, rewind.clone())),
        }
    }

    fn submit_rw(
        pending_slot: &mut Option<Pending>,
        kind: Pending,
        effect: Effect,
    ) -> ActorEffects<ProductPayload> {
        *pending_slot = Some(kind);
        ActorEffects::external(effect)
    }
}

impl<V: Clone, I: Clone + Ord> EditableActor for FileActor<V, I> {
    type StateVersion = V;
    type EffectId = I;

    fn on_config_change(&mut self, _config: &FoldedConfig) -> ConfigChangeOutcome {
        ConfigChangeOutcome::ReplaceIncarnation
    }
}

impl<T> EmittingActor<T, ProductPayload> for FileActor<T::StateVersion, T::EffectId>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::Grants: FilesystemAuthorityBearer,
{
    fn on_lifecycle(
        &mut self,
        life: ActorLifecycle,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        if life != ActorLifecycle::Opened || !matches!(self.mode, ModeState::Tail { .. }) {
            return ActorEffects::empty();
        }
        let Ok(grant) = context.grants().fs_read_authority(&self.path) else {
            return ActorEffects::reject(
                outcome_subject(),
                classify_effect_failure(EffectFailure::ParameterDenied {
                    capability: Capability::FsRead,
                }),
            );
        };
        ActorEffects::external(Effect::file_read(
            grant,
            None,
            FileReadSpec::new(self.path.clone(), None),
        ))
    }

    fn on_event(
        &mut self,
        input: &ActorInput<T::Event>,
        context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        match &mut self.mode {
            ModeState::Rw { pending } => match input.inlet().as_str() {
                "read" => {
                    let Ok(grant) = context.grants().fs_read_authority(&self.path) else {
                        return answer_err(
                            "content",
                            outcome_subject(),
                            classify_effect_failure(EffectFailure::ParameterDenied {
                                capability: Capability::FsRead,
                            }),
                        );
                    };
                    Self::submit_rw(
                        pending,
                        Pending::Read,
                        Effect::file_read(grant, None, FileReadSpec::new(self.path.clone(), None)),
                    )
                }
                "write" => {
                    let body = match input.payload::<T>().value() {
                        ProductValue::Bytes(bytes) => bytes.clone(),
                        ProductValue::String(text) => text.as_bytes().to_vec(),
                        _ => {
                            return ActorEffects::reject(
                                input.payload::<T>().clone(),
                                ProcessingCause::InputOutOfDomain,
                            );
                        }
                    };
                    let Ok(grant) = context.grants().fs_write_authority(&self.path) else {
                        return ActorEffects::reject(
                            input.payload::<T>().clone(),
                            classify_effect_failure(EffectFailure::ParameterDenied {
                                capability: Capability::FsWrite,
                            }),
                        );
                    };
                    Self::submit_rw(
                        pending,
                        Pending::Write,
                        Effect::file_write(
                            grant,
                            None,
                            FileWriteSpec::new(self.path.clone(), body, FileWriteMode::Replace),
                        ),
                    )
                }
                _ => ActorEffects::reject(
                    input.payload::<T>().clone(),
                    ProcessingCause::InputOutOfDomain,
                ),
            },
            ModeState::Tail { rewind, .. } => match input.inlet().as_str() {
                LINE_PORT => ActorEffects::singleton(ActorEffect::Emit {
                    port: input.inlet().clone(),
                    payload: input.payload::<T>().clone(),
                    key: None,
                    result: input.result().clone(),
                }),
                "control" => match ControlPulse::from_value(input.payload::<T>().value()) {
                    Ok(_) => {
                        rewind.store(true, Ordering::Release);
                        ActorEffects::empty()
                    }
                    Err(()) => ActorEffects::reject(
                        input.payload::<T>().clone(),
                        ProcessingCause::InputOutOfDomain,
                    ),
                },
                _ => ActorEffects::reject(
                    input.payload::<T>().clone(),
                    ProcessingCause::InputOutOfDomain,
                ),
            },
        }
    }

    fn on_outcome(
        &mut self,
        outcome: &EffectOutcome<T::EffectId>,
        _context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        let ModeState::Rw { pending } = &mut self.mode else {
            return ActorEffects::empty();
        };
        let taken = pending.take();
        debug_assert!(taken.is_some(), "engine must correlate file outcomes");
        match (taken, outcome.result()) {
            (Some(Pending::Read), Ok(OutcomePayload::FileBytes(bytes))) => ActorEffects::emit(
                port("content"),
                payload(BaseShape::Bytes, ProductValue::Bytes(bytes.to_vec())),
            ),
            (Some(Pending::Write), Ok(OutcomePayload::WrittenLength(_))) => ActorEffects::empty(),
            (Some(Pending::Write), Err(_)) => ActorEffects::empty(),
            (Some(Pending::Write), Ok(_)) => {
                ActorEffects::reject(outcome_subject(), ProcessingCause::InputOutOfDomain)
            }
            (Some(Pending::Read), Err(failure)) => answer_err(
                "content",
                outcome_subject(),
                classify_effect_failure(failure.clone()),
            ),
            (Some(Pending::Read), Ok(_)) => answer_err(
                "content",
                outcome_subject(),
                ProcessingCause::InputOutOfDomain,
            ),
            (None, _) => ActorEffects::reject(outcome_subject(), ProcessingCause::OutcomeUnclaimed),
        }
    }

    fn accepts(&self, _inlet: &PortId) -> bool {
        match &self.mode {
            ModeState::Rw { pending } => pending.is_none(),
            ModeState::Tail { .. } => true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileFactoryError {
    InvalidConfig,
    Config(ConfigRejection),
    InvalidPathType,
    EmptyPath,
    InvalidPath(PathNormalizationError),
    PollOutsideTail,
    InvalidPoll,
}

impl fmt::Display for FileFactoryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig => formatter.write_str("expected config for the file actor type"),
            Self::Config(rejection) => rejection.fmt(formatter),
            Self::InvalidPathType => formatter.write_str("file path must be a string"),
            Self::EmptyPath => formatter.write_str("file path must not be empty"),
            Self::InvalidPath(error) => write!(formatter, "file path is invalid: {error}"),
            Self::PollOutsideTail => {
                formatter.write_str("poll interval is only allowed when mode is tail")
            }
            Self::InvalidPoll => {
                formatter.write_str("poll interval must be a positive integer in milliseconds")
            }
        }
    }
}
impl Error for FileFactoryError {}

impl From<crate::config::ConfigRejection> for FileFactoryError {
    fn from(rejection: crate::config::ConfigRejection) -> Self {
        Self::Config(rejection)
    }
}

pub struct FileFactory<T>(PhantomData<fn() -> T>);

impl<T> EmittingActorFactory<ProductPayload> for FileFactory<T>
where
    T: ActorTypes<Payload = ProductPayload>,
    T::Grants: FilesystemAuthorityBearer,
{
    const TYPE: ActorType = ActorType::File;
    const DISPOSITION: circular_runtime::EditDisposition =
        circular_runtime::EditDisposition::Restarts;
    const CHECKPOINTS: bool = false;
    type Grants = T::Grants;
    type Types = T;
    type Instance = FileActor<T::StateVersion, T::EffectId>;
    type Error = FileFactoryError;

    fn create(
        config: &FoldedConfig,
        _grants: &Self::Grants,
    ) -> Result<Self::Instance, Self::Error> {
        let declared = declared_config(config)?;
        Ok(FileActor {
            path: declared.path,
            mode: match declared.tail {
                None => ModeState::Rw { pending: None },
                Some((raw_glob, poll)) => ModeState::Tail {
                    raw_glob,
                    poll,
                    rewind: Arc::new(AtomicBool::new(false)),
                },
            },
            marker: PhantomData,
        })
    }
}

struct DeclaredFile {
    path: NormalizedPath,
    tail: Option<(Box<str>, NonZeroMillis)>,
}

fn declared_config(config: &FoldedConfig) -> Result<DeclaredFile, FileFactoryError> {
    let value = config
        .for_type(ActorType::File)
        .map_err(|_| FileFactoryError::InvalidConfig)?;
    let schema = crate::registration(ActorType::File).spec().config();
    let mut fields = schema.open(value)?;
    let mode = schema.read(&mut fields, &MODE_SLOT)?;
    let raw_path = schema
        .raw(&mut fields, "path")?
        .as_str()
        .ok_or(FileFactoryError::InvalidPathType)?
        .to_owned();
    if raw_path.is_empty() {
        return Err(FileFactoryError::EmptyPath);
    }
    let path = NormalizedPath::new(&raw_path).map_err(FileFactoryError::InvalidPath)?;
    let poll = match fields.take(FILE_POLL_FIELD) {
        None => None,
        Some(raw_poll) => {
            let decoded = NonZeroInterval
                .decode(raw_poll)
                .map_err(|_| FileFactoryError::InvalidPoll)?;
            Some(decoded)
        }
    };
    match mode {
        FileMode::Rw => {
            if poll.is_some() {
                return Err(FileFactoryError::PollOutsideTail);
            }
            Ok(DeclaredFile { path, tail: None })
        }
        FileMode::Tail => {
            let poll = poll.unwrap_or_else(|| {
                NonZeroMillis::new(DEFAULT_TAIL_POLL_MS).expect("default tail poll is nonzero")
            });
            Ok(DeclaredFile {
                path,
                tail: Some((raw_path.into_boxed_str(), poll)),
            })
        }
    }
}

#[must_use]
pub fn is_tail_config(config: &FoldedConfig) -> bool {
    config
        .for_type(ActorType::File)
        .ok()
        .and_then(Value::as_object)
        .and_then(|object| object.get(FILE_MODE_FIELD))
        .and_then(Value::as_str)
        == Some(FileMode::Tail.as_str())
}

pub(crate) fn judge(
    config: &FoldedConfig,
    _inlets: &crate::inlet_shapes::ResolvedInletShapes,
) -> Result<(), FileFactoryError> {
    declared_config(config).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_core::StreamIdentity;
    use circular_plan::{
        Config, Generation, GenerationVector, Incarnation, Name, NamedActorId, ScopeId,
    };
    use circular_runtime::{
        ActorEffect, EffectFailure, FsRead, FsReadGrant, FsWrite, FsWriteGrant, GrantIssuer,
        Granted, PathScope, PathScopes,
    };

    #[derive(Clone, Debug, Eq, Hash, PartialEq)]
    struct Run;
    impl StreamIdentity for Run {}
    struct Grants {
        read: Option<Granted<FsRead>>,
        write: Option<Granted<FsWrite>>,
    }
    impl FilesystemAuthorityBearer for Grants {
        fn fs_read_authority(
            &self,
            _path: &circular_runtime::NormalizedPath,
        ) -> Result<Granted<FsRead>, EffectFailure> {
            self.read.ok_or(EffectFailure::ParameterDenied {
                capability: Capability::FsRead,
            })
        }
        fn fs_write_authority(
            &self,
            _path: &circular_runtime::NormalizedPath,
        ) -> Result<Granted<FsWrite>, EffectFailure> {
            self.write.ok_or(EffectFailure::ParameterDenied {
                capability: Capability::FsWrite,
            })
        }
    }
    struct Types;
    impl ActorTypes for Types {
        type Stream = Run;
        type Event = ProductPayload;
        type Payload = ProductPayload;
        type EffectId = u64;
        type StateVersion = u16;
        type Observation = ();
        type Grants = Grants;
        fn payload(event: &Self::Event) -> &Self::Payload {
            event
        }
    }
    fn grants() -> Grants {
        let issuer = GrantIssuer::new();
        let scope = PathScopes::new([PathScope::new(NormalizedPath::new("/file-test").unwrap())]);
        Grants {
            read: Some(issuer.issue(&FsReadGrant::fs_read(scope.clone()))),
            write: Some(issuer.issue(&FsWriteGrant::fs_write(scope))),
        }
    }
    fn folded(value: ProductValue) -> FoldedConfig {
        FoldedConfig::minted(ActorType::File, value)
    }

    #[test]
    fn rw_and_tail_modes_validate_path_and_poll_cleanly() {
        let grants = grants();
        let rw = folded(
            ProductValue::object([("path", ProductValue::string("/file-test/data"))]).unwrap(),
        );
        let rw_actor = FileFactory::<Types>::create(&rw, &grants).unwrap();
        assert!(rw_actor.tail_spec().is_none());

        let tail = folded(
            ProductValue::object([
                ("mode", ProductValue::string("tail")),
                ("path", ProductValue::string("/file-test/*.jsonl")),
                ("poll", ProductValue::Int(250)),
            ])
            .unwrap(),
        );
        let mut tail_actor = FileFactory::<Types>::create(&tail, &grants).unwrap();
        let (glob, poll, rewind) = tail_actor.tail_spec().unwrap();
        assert_eq!(glob, "/file-test/*.jsonl");
        assert_eq!(poll.get().get(), 250);
        assert!(!rewind.load(Ordering::Acquire));

        let named = NamedActorId::new(ScopeId::root(), Name::from_normalized("file"));
        let generations = GenerationVector::for_actor(
            named.as_scoped(),
            vec![Generation::new(0)].into_boxed_slice(),
        )
        .unwrap();
        let incarnation = Incarnation::new(Run, named.as_scoped().clone(), generations);
        let actor_id = named.as_actor_id();
        let cfg = Config::default();
        let ctx = ActorContext::new(&actor_id, &incarnation, &cfg, &grants);

        let opened = <FileActor<u16, u64> as EmittingActor<Types, ProductPayload>>::on_lifecycle(
            &mut tail_actor,
            ActorLifecycle::Opened,
            &ctx,
        );
        assert!(matches!(
            opened.as_slice(),
            [ActorEffect::External(Effect::FileRead { .. })]
        ));

        let pulse = ControlPulse::ReplayFromStart.to_value();
        let _ = <FileActor<u16, u64> as EmittingActor<Types, ProductPayload>>::on_event(
            &mut tail_actor,
            &ActorInput::new(
                port("control"),
                ProductPayload::new(GroundShape::try_new(Shape::Any).unwrap(), pulse),
            ),
            &ctx,
        );
        assert!(rewind.load(Ordering::Acquire));
    }
}
