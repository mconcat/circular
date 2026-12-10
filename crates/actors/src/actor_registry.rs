
use crate::actor_support::StampedEvent;
use crate::bang::EmptyConfigFactoryError;
use crate::boundary_actor::{FormFactory, InputFactory, OutputFactory};
use crate::debounce::DebounceFactory;
use crate::match_actor::{MatchActor, MatchFactory};
use crate::replicator_actor::ReplicatorFactory;
use crate::route_actor::{RouteActor, RouteFactory};
use crate::route_config::RouteConfigError;
use crate::tap::{TapActor, TapFactory};
use crate::text_actor::TextFactory;
use crate::webhook::WebhookFactory;
use crate::{ActorSpec, ActorType, Name, get};
use crate::{
    AgentFactory, AlertFactory, FileFactory, NotifyFactory, RequestFactory, TimerFactory,
    ToolExecutorFactory, fixture_panic::FixturePanicFactory,
};
use circular_core::Payload;
pub use circular_core::Value as ProductValue;
use circular_runtime::{
    ActorContext, ActorEffects, ActorInput, ActorRestoreError, ActorState, ActorTypes,
    ConfigChangeOutcome, EditableActor, EffectOutcome, EmittingActor, EmittingActorFactory,
    FoldedConfig,
};
use std::error::Error;
use std::fmt;
use std::marker::PhantomData;

pub type ProductPayload = Payload<Name, ProductValue>;

#[must_use]
pub fn is_entry_actor(actor_type: ActorType) -> bool {
    let registration = crate::registration(actor_type);
    let spec = registration.spec();
    spec.boundary().is_some_and(|boundary| {
        boundary.direction() == circular_protocol::boundary_port::BoundaryPortDirection::Inlet
    }) || spec.is_source()
        || spec.ports().has_injectable_inlet()
        || spec.effect().stand_ins().is_some_and(|effects| {
            effects
                .iter()
                .any(|(constructor, _)| constructor.is_external_entry())
        })
        || registration.issues_schedule()
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct EditabilityRun;

impl circular_core::StreamIdentity for EditabilityRun {}

struct EditabilityTypes;

impl ActorTypes for EditabilityTypes {
    type Stream = EditabilityRun;
    type Event = ProductPayload;
    type Payload = ProductPayload;
    type EffectId = circular_runtime::EffectId;
    type StateVersion = u16;
    type Observation = ();
    type Grants = ();

    fn payload(event: &Self::Event) -> &Self::Payload {
        event
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProductFactoryError {
    EmptyConfig(EmptyConfigFactoryError),
    Route(RouteConfigError),
    Debounce(crate::debounce::DebounceFactoryError),
    Agent(crate::agent_actor::AgentFactoryError),
    ToolExecutor(crate::tool_executor_actor::ToolExecutorFactoryError),
    File(crate::file_actor::FileFactoryError),
    Request(crate::request_actor::RequestFactoryError),
    Notify(crate::notify_actor::NotifyFactoryError),
    Timer(crate::timer_actor::TimerFactoryError),
    Text(crate::text_actor::TextFactoryError),
    Alert(crate::alert_actor::AlertFactoryError),
    Replicator(crate::replicator_actor::ReplicatorFactoryError),
    FoldMismatch(circular_runtime::FoldedConfigMismatch),
    FixturePanic(crate::fixture_panic::FixturePanicConfigError),
    Otlp(crate::otlp::OtlpConfigError),
    Webhook(crate::webhook::WebhookConfigError),
}

impl From<std::convert::Infallible> for ProductFactoryError {
    fn from(never: std::convert::Infallible) -> Self {
        match never {}
    }
}

macro_rules! product_factory_error_rows {
    (@display $formatter:ident, $error:ident, bare) => {
        $error.fmt($formatter)
    };
    (@display $formatter:ident, $error:ident, $label:literal) => {
        write!($formatter, concat!($label, ": {}"), $error)
    };
    ($(($variant:ident, $inner:ty, $($display:tt)+)),+ $(,)?) => {
        $(
            impl From<$inner> for ProductFactoryError {
                fn from(error: $inner) -> Self {
                    Self::$variant(error)
                }
            }
        )+

        impl fmt::Display for ProductFactoryError {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    $(
                        Self::$variant(error) => product_factory_error_rows!(
                            @display formatter, error, $($display)+
                        ),
                    )+
                }
            }
        }
    };
}

product_factory_error_rows! {
    (Otlp, crate::otlp::OtlpConfigError, "ConfigRejected"),
    (Webhook, crate::webhook::WebhookConfigError, "ConfigRejected"),
    (EmptyConfig, EmptyConfigFactoryError, bare),
    (Route, RouteConfigError, "failed to read route config"),
    (
        Debounce,
        crate::debounce::DebounceFactoryError,
        "failed to read debounce config"
    ),
    (Agent, crate::agent_actor::AgentFactoryError, "agent failed to start"),
    (
        ToolExecutor,
        crate::tool_executor_actor::ToolExecutorFactoryError,
        "tool_executor failed to start"
    ),
    (File, crate::file_actor::FileFactoryError, "file failed to start"),
    (Request, crate::request_actor::RequestFactoryError, "request failed to start"),
    (Notify, crate::notify_actor::NotifyFactoryError, "notify failed to start"),
    (Timer, crate::timer_actor::TimerFactoryError, "timer failed to start"),
    (Text, crate::text_actor::TextFactoryError, "text failed to start"),
    (Alert, crate::alert_actor::AlertFactoryError, "alert failed to start"),
    (Replicator, crate::replicator_actor::ReplicatorFactoryError, "replicator failed to start"),
    (FoldMismatch, circular_runtime::FoldedConfigMismatch, bare),
    (
        FixturePanic,
        crate::fixture_panic::FixturePanicConfigError,
        "fixture_panic could not be built"
    ),
}

impl Error for ProductFactoryError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::EmptyConfig(error) => Some(error),
            Self::FoldMismatch(error) => Some(error),
            Self::Otlp(error) => Some(error),
            Self::Webhook(error) => Some(error),
            Self::Route(_)
            | Self::Debounce(_)
            | Self::Replicator(_)
            | Self::Agent(_)
            | Self::ToolExecutor(_)
            | Self::File(_)
            | Self::Request(_)
            | Self::Notify(_)
            | Self::Timer(_)
            | Self::Text(_)
            | Self::Alert(_)
            | Self::FixturePanic(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ProductObservation {}

impl ProductObservation {
    #[must_use]
    pub fn slots(self) -> Box<[circular_core::Value]> {
        match self {}
    }
}

pub trait ProductAuthorityBearer:
    circular_runtime::InstanceAuthorityBearer
    + circular_runtime::AgentHarnessAuthorityBearer
    + circular_runtime::FilesystemAuthorityBearer
    + circular_runtime::HttpFetchAuthorityBearer
    + circular_runtime::PeerAuthorityBearer
    + circular_runtime::ProcessAuthorityBearer
    + circular_runtime::UserNotifyAuthorityBearer
{
}

impl<G> ProductAuthorityBearer for G where
    G: circular_runtime::InstanceAuthorityBearer
        + circular_runtime::AgentHarnessAuthorityBearer
        + circular_runtime::FilesystemAuthorityBearer
        + circular_runtime::HttpFetchAuthorityBearer
        + circular_runtime::PeerAuthorityBearer
        + circular_runtime::ProcessAuthorityBearer
        + circular_runtime::UserNotifyAuthorityBearer
{
}

macro_rules! product_actor_table {
    (
        published: [ $( $(#[$pmeta:meta])* $pvariant:ident => {
            actor: $pnode:ident, actor: $pactor:ty, factory: $pfactory:ident,
            $(judge: $pjudge:path,)?
            boarded_without: $pwithout:expr, reason: $preason:literal $(,)?
        } ),+ $(,)? ],
        fixture: [ $( $(#[$fmeta:meta])* $fvariant:ident => {
            actor: $fnode:ident, actor: $factor:ty, factory: $ffactory:ident,
            $(judge: $fjudge:path,)?
            boarded_without: $fwithout:expr, reason: $freason:literal $(,)?
        } ),+ $(,)? ] $(,)?
    ) => {
        pub(crate) const FACTORY_EDITABILITY: [crate::editability::Editability;
            [$(stringify!($pvariant),)+ $(stringify!($fvariant),)+].len()
        ] = [
            $(crate::editability::Editability::from_disposition(
                <$pfactory<EditabilityTypes> as EmittingActorFactory<ProductPayload>>::TYPE,
                concat!(stringify!($pvariant), "Actor"),
                <$pfactory<EditabilityTypes> as EmittingActorFactory<ProductPayload>>::DISPOSITION,
                <$pfactory<EditabilityTypes> as EmittingActorFactory<ProductPayload>>::CHECKPOINTS,
                true,
                $pwithout,
                $preason,
            ),)+
            $(crate::editability::Editability::from_disposition(
                <$ffactory<EditabilityTypes> as EmittingActorFactory<ProductPayload>>::TYPE,
                concat!(stringify!($fvariant), "Actor"),
                <$ffactory<EditabilityTypes> as EmittingActorFactory<ProductPayload>>::DISPOSITION,
                <$ffactory<EditabilityTypes> as EmittingActorFactory<ProductPayload>>::CHECKPOINTS,
                false,
                $fwithout,
                $freason,
            ),)+
        ];

        pub enum ProductActor<T>
        where
            T: ActorTypes,
            T::Grants: circular_runtime::InstanceAuthorityBearer,
        {
            Source(crate::otlp::OtlpSource<T::StateVersion, T::EffectId>),
            $( $(#[$pmeta])* $pvariant($pactor), )+
            $( $(#[$fmeta])* $fvariant($factor), )+
        }

        impl<T> EditableActor for ProductActor<T>
        where
            T: ActorTypes,
            T::StateVersion: From<u16> + PartialEq,
            T::Grants: circular_runtime::InstanceAuthorityBearer,
        {
            type StateVersion = T::StateVersion;
            type EffectId = T::EffectId;

            fn on_instance_disposition(&mut self, intent: &circular_runtime::InstanceIntent,
                disposition: circular_runtime::InstanceDisposition) -> Option<circular_runtime::ScheduleSpec> {
                match self {
                    Self::Source(actor) => actor.on_instance_disposition(intent, disposition),
                    $( Self::$pvariant(actor) => actor.on_instance_disposition(intent, disposition), )+
                    $( Self::$fvariant(actor) => actor.on_instance_disposition(intent, disposition), )+
                }
            }

            fn instance_retirements(&self) -> Vec<circular_runtime::InstanceIntent> {
                match self {
                    Self::Source(actor) => actor.instance_retirements(),
                    $( Self::$pvariant(actor) => actor.instance_retirements(), )+
                    $( Self::$fvariant(actor) => actor.instance_retirements(), )+
                }
            }

            fn on_config_change(&mut self, config: &FoldedConfig) -> ConfigChangeOutcome {
                match self {
                    Self::Source(actor) => actor.on_config_change(config),
                    $( Self::$pvariant(actor) => actor.on_config_change(config), )+
                    $( Self::$fvariant(actor) => actor.on_config_change(config), )+
                }
            }

            fn on_force_pause(&mut self) {
                match self {
                    Self::Source(actor) => actor.on_force_pause(),
                    $( Self::$pvariant(actor) => actor.on_force_pause(), )+
                    $( Self::$fvariant(actor) => actor.on_force_pause(), )+
                }
            }

            fn close_status(&self) -> Result<bool, circular_runtime::EffectFailure> {
                match self {
                    Self::Source(actor) => actor.close_status(),
                    $( Self::$pvariant(actor) => actor.close_status(), )+
                    $( Self::$fvariant(actor) => actor.close_status(), )+
                }
            }

            fn waiting(&self) -> Option<(circular_protocol::actor_events::ActorHealthReason, circular_core::RecordedInstant)> {
                match self {
                    Self::Source(actor) => actor.waiting(),
                    $( Self::$pvariant(actor) => actor.waiting(), )+
                    $( Self::$fvariant(actor) => actor.waiting(), )+
                }
            }

            fn unanswered(&self) -> Vec<(Box<[u8]>, circular_core::RecordedInstant, String)> {
                match self {
                    Self::Source(actor) => actor.unanswered(),
                    $( Self::$pvariant(actor) => actor.unanswered(), )+
                    $( Self::$fvariant(actor) => actor.unanswered(), )+
                }
            }
            fn hand_over(&mut self, to: &mut Self) -> bool {
                match (self, to) {
                    (Self::Source(actor), Self::Source(to)) => actor.hand_over(to),
                    $( (Self::$pvariant(actor), Self::$pvariant(to)) => actor.hand_over(to), )+
                    $( (Self::$fvariant(actor), Self::$fvariant(to)) => actor.hand_over(to), )+
                    _ => false,
                }
            }
            fn try_checkpoint(&self) -> Result<Option<ActorState<Self::StateVersion>>, circular_runtime::ActorCheckpointError> {
                match self {
                    Self::Source(actor) => actor.try_checkpoint(),
                    $( Self::$pvariant(actor) => actor.try_checkpoint(), )+
                    $( Self::$fvariant(actor) => actor.try_checkpoint(), )+
                }
            }

            fn stateless(&self) -> bool {
                match self {
                    Self::Source(actor) => actor.stateless(),
                    $( Self::$pvariant(actor) => actor.stateless(), )+
                    $( Self::$fvariant(actor) => actor.stateless(), )+
                }
            }

            fn restore(
                &mut self,
                state: ActorState<Self::StateVersion>,
            ) -> Result<(), ActorRestoreError<Self::StateVersion>> {
                match self {
                    Self::Source(actor) => actor.restore(state),
                    $( Self::$pvariant(actor) => actor.restore(state), )+
                    $( Self::$fvariant(actor) => actor.restore(state), )+
                }
            }
        }

        impl<T> EmittingActor<T, ProductPayload> for ProductActor<T>
        where
            T: ActorTypes<
                    Payload = ProductPayload,
                    Observation = ProductObservation,
                >,
            T::Event: StampedEvent,
            T::StateVersion: From<u16> + PartialEq,
            T::Grants: ProductAuthorityBearer,
        {
            fn observe(&self) -> Option<T::Observation> {
                product_observation(self)
            }

            fn on_event(
                &mut self,
                input: &ActorInput<T::Event>,
                context: &ActorContext<'_, T::Stream, T::Grants>,
            ) -> ActorEffects<ProductPayload> {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::on_event(actor, input, context),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::on_event(actor, input, context), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::on_event(actor, input, context), )+
                }
            }

            fn on_outcome(
                &mut self,
                outcome: &EffectOutcome<T::EffectId>,
                context: &ActorContext<'_, T::Stream, T::Grants>,
            ) -> ActorEffects<ProductPayload> {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::on_outcome(actor, outcome, context),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::on_outcome(actor, outcome, context), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::on_outcome(actor, outcome, context), )+
                }
            }

            fn on_issued(&mut self, effect: &T::EffectId) {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::on_issued(actor, effect),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::on_issued(actor, effect), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::on_issued(actor, effect), )+
                }
            }

            fn on_answer(
                &mut self,
                question: &[u8],
                result: &circular_protocol::declaration_payload::CommandResult,
                context: &ActorContext<'_, T::Stream, T::Grants>,
            ) -> ActorEffects<ProductPayload> {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::on_answer(actor, question, result, context),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::on_answer(actor, question, result, context), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::on_answer(actor, question, result, context), )+
                }
            }

            fn on_adopted(
                &mut self,
                context: &ActorContext<'_, T::Stream, T::Grants>,
            ) -> ActorEffects<ProductPayload> {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::on_adopted(actor, context),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::on_adopted(actor, context), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::on_adopted(actor, context), )+
                }
            }

            fn on_lifecycle(
                &mut self,
                life: circular_runtime::ActorLifecycle,
                context: &ActorContext<'_, T::Stream, T::Grants>,
            ) -> ActorEffects<ProductPayload> {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::on_lifecycle(actor, life, context),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::on_lifecycle(actor, life, context), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::on_lifecycle(actor, life, context), )+
                }
            }

            fn owns_pending_reply(&self, inlet: &circular_core::PortId, payload: &ProductPayload) -> bool {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::owns_pending_reply(actor, inlet, payload),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::owns_pending_reply(actor, inlet, payload), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::owns_pending_reply(actor, inlet, payload), )+
                }
            }

            fn accepts(&self, inlet: &circular_core::PortId) -> bool {
                match self {
                    Self::Source(actor) => <crate::otlp::OtlpSource<T::StateVersion, T::EffectId> as EmittingActor<T, ProductPayload>>::accepts(actor, inlet),
                    $( Self::$pvariant(actor) => <$pactor as EmittingActor<T, ProductPayload>>
                        ::accepts(actor, inlet), )+
                    $( Self::$fvariant(actor) => <$factor as EmittingActor<T, ProductPayload>>
                        ::accepts(actor, inlet), )+
                }
            }
        }

        #[derive(Clone, Copy)]
        enum ProductFactoryKind {
            $( $pvariant, )+
            $( $fvariant, )+
            Source,
        }

        impl<T> ProductActorFactory<T>
        where
            T: ActorTypes<Payload = ProductPayload>,
            T::Event: StampedEvent,
            T::StateVersion: From<u16> + PartialEq,
            T::Grants: ProductAuthorityBearer,
            circular_runtime::InstanceAuthority<
                <T::Grants as circular_runtime::InstanceAuthorityBearer>::Seal,
            >: Clone,
        {
            #[must_use]
            pub const fn actor_type(&self) -> ActorType {
                match self.kind {
                    ProductFactoryKind::Source => ActorType::Otlp,
                    $( ProductFactoryKind::$pvariant => ActorType::$pnode, )+
                    $( ProductFactoryKind::$fvariant => ActorType::$fnode, )+
                }
            }

            #[must_use]
            pub fn spec(&self) -> &'static ActorSpec {
                get(self.actor_type())
            }

            pub fn create(
                &self,
                config: &circular_runtime::FoldedConfig,
                grants: &T::Grants,
                inlets: &crate::inlet_shapes::ResolvedInletShapes,
            ) -> Result<ProductActor<T>, ProductFactoryError> {
                judge_activation_config(self.actor_type(), config, inlets)?;
                match self.kind {
                    ProductFactoryKind::Source => crate::otlp::OtlpSource::create(config)
                        .map(ProductActor::Source)
                        .map_err(ProductFactoryError::Otlp),
                    $( ProductFactoryKind::$pvariant => {
                        <$pfactory<T> as EmittingActorFactory<ProductPayload>>::create(config, grants)
                            .map(ProductActor::$pvariant)
                            .map_err(ProductFactoryError::from)
                    } )+
                    $( ProductFactoryKind::$fvariant => {
                        <$ffactory<T> as EmittingActorFactory<ProductPayload>>::create(config, grants)
                            .map(ProductActor::$fvariant)
                            .map_err(ProductFactoryError::from)
                    } )+
                }
            }
        }

        pub fn judge_activation_config(
            actor_type: ActorType,
            config: &FoldedConfig,
            inlets: &crate::inlet_shapes::ResolvedInletShapes,
        ) -> Result<(), ProductFactoryError> {
            config.for_type(actor_type)?;
            match actor_type {
                $( $( ActorType::$pnode => $pjudge(config, inlets).map_err(ProductFactoryError::from), )? )+
                $( $( ActorType::$fnode => $fjudge(config, inlets).map_err(ProductFactoryError::from), )? )+
                ActorType::Otlp => crate::otlp::judge(config).map_err(ProductFactoryError::Otlp),
                _ => Ok(()),
            }
        }

        #[must_use]
        pub fn product_actor_factory<T>(actor_type: ActorType) -> Option<ProductActorFactory<T>>
        where
            T: ActorTypes,
        {
            match actor_type {
                ActorType::Otlp => Some(ProductActorFactory {
                    kind: ProductFactoryKind::Source,
                    marker: PhantomData,
                }),
                $( ActorType::$pnode => Some(ProductActorFactory {
                    kind: ProductFactoryKind::$pvariant,
                    marker: PhantomData,
                }), )+
                _ => None,
            }
        }

        #[must_use]
        pub fn fixture_actor_factory<T>(actor_type: ActorType) -> Option<ProductActorFactory<T>>
        where
            T: ActorTypes,
        {
            match actor_type {
                $( ActorType::$fnode => Some(ProductActorFactory {
                    kind: ProductFactoryKind::$fvariant,
                    marker: PhantomData,
                }), )+
                other => product_actor_factory(other),
            }
        }
    };
}

product_actor_table! {
    published: [
        Match => {
            actor: Match,
            actor: MatchActor<T::StateVersion, T::EffectId>,
            factory: MatchFactory,
            boarded_without: None,
            reason: "Stateless envelope branching has no configuration to restart",
        },
        Tap => {
            actor: Tap,
            actor: TapActor<T::StateVersion, T::EffectId>,
            factory: TapFactory,
            boarded_without: None,
            reason: "data-invariant pass-through: config does not decide the output, so absorbing a change does not change what is observed",
        },
        Input => {
            actor: Input,
            actor: crate::boundary_actor::BoundaryActor<T::StateVersion, T::EffectId>,
            factory: InputFactory,
            boarded_without: None,
            reason: "label names the boundary for people; the port identity is the actor key's, so a label edit is absorbed",
        },
        Output => {
            actor: Output,
            actor: crate::boundary_actor::BoundaryActor<T::StateVersion, T::EffectId>,
            factory: OutputFactory,
            boarded_without: None,
            reason: "label names the boundary for people; the port identity is the actor key's, so a label edit is absorbed",
        },
        Form => {
            actor: Form,
            actor: crate::boundary_actor::BoundaryActor<T::StateVersion, T::EffectId>,
            factory: FormFactory,
            boarded_without: None,
            reason: "fields type what may be injected; the pass-through does not read them, so a field edit is absorbed",
        },
        Route => {
            actor: Route,
            actor: RouteActor<T::StateVersion, T::EffectId>,
            factory: RouteFactory,
            boarded_without: None,
            reason: "editing the cases changes the port set and the selection function together; absorbing would select an outlet that no longer exists",
        },
        Debounce => {
            actor: Debounce,
            actor: crate::debounce::DebounceActor<T::StateVersion, T::EffectId>,
            factory: DebounceFactory,
            boarded_without: None,
            reason: "with nothing pending, a quiet-window edit is absorbed; while pending, this hook cannot re-reserve, so an expiry measured against the old window would read as the new one and the actor restarts",
        },
        Replicator => {
            actor: Replicator,
            actor: crate::replicator_actor::ReplicatorActor<
                <T::Grants as circular_runtime::InstanceAuthorityBearer>::Seal,
                T::StateVersion,
                T::EffectId,
            >,
            factory: ReplicatorFactory,
            boarded_without: None,
            reason: "changing at changes what the key means, so a new incarnation; ttl and capacity are absorbed",
        },
        Agent => {
            actor: Agent,
            actor: crate::agent_actor::AgentActor<T::StateVersion, T::EffectId>,
            factory: AgentFactory,
            judge: crate::agent_actor::judge,
            boarded_without: Some(
                "provider transport: the state checkpoint and the concrete harness adapter are a later vertical slice",
            ),
            reason: "changing only capabilities.Edit.approval on an existing grant preserves the session; other config changes require a new incarnation because the active session and its in-flight work use the previous settings, including the harness and tools",
        },
        ToolExecutor => {
            actor: ToolExecutor,
            actor: crate::tool_executor_actor::ToolExecutorActor<T::StateVersion, T::EffectId>,
            factory: ToolExecutorFactory,
            judge: crate::tool_executor_actor::judge,
            boarded_without: None,
            reason: "changing the allowlist or the effect template changes the external effect the same tool name produces, so the actor restarts",
        },
        Webhook => {
            actor: Webhook,
            actor: crate::webhook::WebhookActor<T::StateVersion, T::EffectId>,
            factory: WebhookFactory,
            judge: crate::webhook::judge,
            boarded_without: None,
            reason: "changing listen, path, or bearer_secret replaces only the webhook listener",
        },
        File => {
            actor: File,
            actor: crate::file_actor::FileActor<T::StateVersion, T::EffectId>,
            factory: FileFactory,
            judge: crate::file_actor::judge,
            boarded_without: None,
            reason: "changing path or mode means a different file or tail subscription, so a new incarnation",
        },
        Request => {
            actor: Request,
            actor: crate::request_actor::RequestActor<T::StateVersion, T::EffectId>,
            factory: RequestFactory,
            judge: crate::request_actor::judge,
            boarded_without: None,
            reason: "the method, url and headers config changes the external request an event is projected into, so the actor restarts",
        },
        Notify => {
            actor: Notify,
            actor: crate::notify_actor::NotifyActor<T::StateVersion, T::EffectId>,
            factory: NotifyFactory,
            judge: crate::notify_actor::judge,
            boarded_without: Some(
                "cooldown policy: during_interval accepts suppress, latest and queue, and minimum_interval=0 means no cooling",
            ),
            reason: "changing the notification sink or disposition policy changes the external recipient and what submission means, so the actor restarts",
        },
        Alert => {
            actor: Alert,
            actor: crate::alert_actor::AlertActor<T::StateVersion, T::EffectId>,
            factory: AlertFactory,
            judge: crate::alert_actor::judge,
            boarded_without: Some("restore on restart is not wired yet"),
            reason: "changing the predicate or the interval changes what sampling and reservation mean, so a new incarnation",
        },
        Text => {
            actor: Text,
            actor: crate::text_actor::TextActor<T::StateVersion, T::EffectId>,
            factory: TextFactory,
            judge: crate::text_actor::judge,
            boarded_without: None,
            reason: "a readable text edit when emit_on_start is false becomes the current content in place; startup emission or format edits replace the incarnation",
        },
        Timer => {
            actor: Timer,
            actor: crate::timer_actor::TimerActor<T::StateVersion, T::EffectId>,
            factory: TimerFactory,
            boarded_without: None,
            reason: "changing every changes what the next relative delay means; the generation and sequence are checkpointed and rearmed by the daemon bang in the new incarnation",
        },
    ],
    fixture: [
        FixturePanic => {
            actor: FixturePanic,
            actor: crate::fixture_panic::FixturePanicActor<T::StateVersion, T::EffectId>,
            factory: FixturePanicFactory,
            boarded_without: None,
            reason: "fixture-local deliberate failure: moving the position while keeping the arrivals already counted would spread the intent across two revisions",
        },
    ],
}

fn product_observation<T>(_actor: &ProductActor<T>) -> Option<T::Observation>
where
    T: ActorTypes<Observation = ProductObservation>,
    T::Grants: circular_runtime::InstanceAuthorityBearer,
{
    None
}

pub struct ProductActorFactory<T> {
    kind: ProductFactoryKind,
    marker: PhantomData<fn() -> T>,
}

#[cfg(test)]
mod tests {
    use super::*;

    use circular_testkit::types::TestRun;

    struct TestTypes;

    impl ActorTypes for TestTypes {
        type Stream = TestRun;
        type Event = ProductPayload;
        type Payload = ProductPayload;
        type EffectId = circular_runtime::EffectId;
        type StateVersion = u16;
        type Observation = ();
        type Grants = ();

        fn payload(event: &Self::Event) -> &Self::Payload {
            event
        }
    }

    struct StampedTypes;

    impl ActorTypes for StampedTypes {
        type Stream = TestRun;
        type Event = circular_core::Event<
            TestRun,
            circular_runtime::ActorId,
            ProductPayload,
            std::convert::Infallible,
        >;
        type Payload = ProductPayload;
        type EffectId = circular_runtime::EffectId;
        type StateVersion = u16;
        type Observation = ProductObservation;
        type Grants = ();

        fn payload(event: &Self::Event) -> &Self::Payload {
            event.payload()
        }
    }

    #[test]
    fn registered_inlet_admission_keeps_authoring_and_activation_distinct() {
        let config = ProductValue::object([
            ("predicate", ProductValue::string("event > 1.0")),
            ("firing_delay", ProductValue::Int(10)),
            ("recovery_delay", ProductValue::Int(20)),
        ])
        .unwrap();
        let admitted = crate::admit_registered_create(ActorType::Alert, &config).unwrap();
        assert_eq!(admitted.folded_config().actor_type(), ActorType::Alert);
        assert_eq!(admitted.folded_config().value(), &config);
        let factory = product_actor_factory::<TestTypes>(ActorType::Alert).unwrap();
        let inlets = |shape| {
            crate::ResolvedInletShapes::new([(
                circular_core::PortId::try_new("event").unwrap(),
                crate::GroundShape::try_new(shape).unwrap(),
            )])
        };
        assert_eq!(
            factory
                .create(
                    admitted.folded_config(),
                    &(),
                    &inlets(crate::Shape::Base(crate::BaseShape::String)),
                )
                .map(|_| ()),
            Err(ProductFactoryError::Alert(
                crate::AlertFactoryError::PredicateKindSplit(circular_expr::shapes::KindSplit {
                    operator: "_>_",
                    left: crate::BaseShape::String,
                    right: crate::BaseShape::Float,
                }),
            ))
        );
        for known in [
            crate::ResolvedInletShapes::default(),
            inlets(crate::Shape::Any),
            inlets(crate::Shape::Base(crate::BaseShape::Float)),
            inlets(crate::Shape::Base(crate::BaseShape::Int)),
        ] {
            assert!(
                factory
                    .create(admitted.folded_config(), &(), &known)
                    .is_ok()
            );
        }
    }

    #[test]
    fn admitted_dynamic_ports_and_factory_consume_the_same_folded_config() {
        let config = ProductValue::object([
            ("at", ProductValue::array([ProductValue::string("status")])),
            (
                "cases",
                ProductValue::object([
                    ("accepted", ProductValue::string("ok")),
                    ("rejected", ProductValue::string("no")),
                ])
                .unwrap(),
            ),
        ])
        .unwrap();
        let admitted = crate::admit_registered_create(ActorType::Route, &config).unwrap();
        assert_eq!(admitted.config(), &config);
        assert_eq!(admitted.ports().inlets().len(), 1);
        assert_eq!(admitted.ports().inlets()[0].id().as_str(), "event");
        let expected_flow = crate::Flow::Stream(crate::Shape::Var(Name::from_static("T")));
        assert_eq!(admitted.ports().inlets()[0].ty(), &expected_flow);
        assert_eq!(
            admitted
                .ports()
                .outlets()
                .iter()
                .map(|port| port.id().as_str())
                .collect::<Vec<_>>(),
            ["unmatched", "route_accepted", "route_rejected"],
        );
        for port in admitted.ports().outlets() {
            assert_eq!(port.ty(), &expected_flow);
        }
        let ProductActor::Route(actor) = product_actor_factory::<TestTypes>(ActorType::Route)
            .unwrap()
            .create(
                admitted.folded_config(),
                &(),
                &crate::ResolvedInletShapes::default(),
            )
            .unwrap()
        else {
            panic!("route factory arm");
        };
        for (status, expected) in [
            ("ok", "route_accepted"),
            ("no", "route_rejected"),
            ("later", "unmatched"),
        ] {
            assert_eq!(
                actor
                    .decide(
                        &ProductValue::object([("status", ProductValue::string(status))]).unwrap()
                    )
                    .as_str(),
                expected,
            );
        }
        let (kind, value, _, identity) = admitted.into_parts();
        assert_eq!(kind, ActorType::Route);
        assert_eq!(value, config);
        assert_eq!(identity, None);
    }

    #[test]
    fn lookup_accepts_exactly_the_boarded_set_and_rejects_every_other_declared_actor_type() {
        let boarded = FACTORY_EDITABILITY
            .into_iter()
            .filter(|row| row.boarded)
            .map(|row| row.actor_type)
            .chain(std::iter::once(ActorType::Otlp))
            .collect::<Vec<_>>();
        for boarded in boarded.iter().copied() {
            let factory = product_actor_factory::<TestTypes>(boarded)
                .expect("boarded actor has a product factory");
            assert_eq!(factory.actor_type(), boarded);
            assert!(std::ptr::eq(factory.spec(), get(boarded)));
            assert_eq!(
                crate::registration(boarded).factory(),
                if matches!(boarded, ActorType::Otlp | ActorType::Webhook) {
                    crate::FactoryArm::Source
                } else {
                    crate::FactoryArm::Actor
                }
            );
        }

        let rejected: Vec<_> = ActorType::ALL
            .into_iter()
            .filter(|kind| product_actor_factory::<TestTypes>(*kind).is_none())
            .collect();
        let expected: Vec<_> = ActorType::ALL
            .into_iter()
            .filter(|kind| !boarded.contains(kind))
            .collect();
        assert_eq!(rejected, expected);
        assert_eq!(rejected.len(), ActorType::COUNT - boarded.len());
    }

    #[test]
    fn text_and_file_from_product_table_honor_unified_modes() {
        use circular_plan::{
            Config, Generation, GenerationVector, Incarnation, NamedActorId, ScopeId,
        };
        use circular_runtime::{ActorEffect, ActorLifecycle};

        let text_factory = product_actor_factory::<TestTypes>(ActorType::Text).unwrap();
        let ProductActor::Text(mut text_actor) = text_factory
            .create(
                &folded(
                    ActorType::Text,
                    ProductValue::object([
                        ("format", ProductValue::string("json")),
                        ("text", ProductValue::string("{\"n\":7}")),
                        ("emit_on_start", ProductValue::Bool(true)),
                    ])
                    .unwrap(),
                ),
                &(),
                &crate::ResolvedInletShapes::default(),
            )
            .unwrap()
        else {
            panic!("Text factory arm");
        };
        let named = NamedActorId::new(ScopeId::root(), circular_plan::Name::from_normalized("txt"));
        let generations = GenerationVector::for_actor(
            named.as_scoped(),
            vec![Generation::new(0)].into_boxed_slice(),
        )
        .unwrap();
        let incarnation =
            Incarnation::new(TestRun::default(), named.as_scoped().clone(), generations);
        let actor_id = named.as_actor_id();
        let config = Config::default();
        let context = ActorContext::new(&actor_id, &incarnation, &config, &());
        let opened = <crate::TextActor<u16, circular_runtime::EffectId> as EmittingActor<
            TestTypes,
            ProductPayload,
        >>::on_lifecycle(&mut text_actor, ActorLifecycle::Opened, &context);
        let [ActorEffect::Emit { port, payload, .. }] = opened.as_slice() else {
            panic!("one startup emit");
        };
        assert_eq!(port.as_str(), "text");
        assert_eq!(
            payload.value(),
            &ProductValue::object([("n", ProductValue::Int(7))]).unwrap()
        );

        let file_factory = product_actor_factory::<StampedTypes>(ActorType::File).unwrap();
        let ProductActor::File(file_actor) = file_factory
            .create(
                &folded(
                    ActorType::File,
                    ProductValue::object([
                        ("mode", ProductValue::string("tail")),
                        ("path", ProductValue::string("/tmp/logs/*.jsonl")),
                        ("poll", ProductValue::Int(500)),
                    ])
                    .unwrap(),
                ),
                &(),
                &crate::ResolvedInletShapes::default(),
            )
            .unwrap()
        else {
            panic!("File factory arm");
        };
        let (glob, poll, _) = file_actor.tail_spec().expect("tail mode spec");
        assert_eq!(glob, "/tmp/logs/*.jsonl");
        assert_eq!(poll.get().get(), 500);
    }

    fn empty_config() -> ProductValue {
        ProductValue::object(std::iter::empty::<(String, ProductValue)>())
            .expect("an empty object has no duplicate keys")
    }

    fn folded(actor_type: ActorType, value: ProductValue) -> circular_runtime::FoldedConfig {
        circular_runtime::FoldedConfig::minted(actor_type, value)
    }

    #[test]
    fn a_folded_config_of_another_actor_type_never_reaches_the_arm() {
        let factory = product_actor_factory::<TestTypes>(ActorType::Route).unwrap();
        let Err(error) = factory.create(
            &folded(ActorType::Tap, empty_config()),
            &(),
            &crate::ResolvedInletShapes::default(),
        ) else {
            panic!("a folded value of another kind is refused");
        };
        let ProductFactoryError::FoldMismatch(mismatch) = error else {
            panic!("the reason is a pairing mismatch, not a route config defect");
        };
        assert_eq!(mismatch.expected(), ActorType::Route);
        assert_eq!(mismatch.found(), ActorType::Tap);
    }
}
