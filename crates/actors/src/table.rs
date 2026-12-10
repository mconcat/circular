
pub use circular_core::ActorType;

use crate::capabilities::EffectDecl;
use crate::registrations::{RegistrationAuthority, ScopeFor};
use crate::spec::{ActorSpec, FactoryArm, SpecSource};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixtureAssumption {
    field: &'static str,
    value: &'static str,
    reason: &'static str,
}

impl FixtureAssumption {
    #[must_use]
    pub const fn new(field: &'static str, value: &'static str, reason: &'static str) -> Self {
        Self {
            field,
            value,
            reason,
        }
    }

    #[must_use]
    pub const fn field(self) -> &'static str {
        self.field
    }

    #[must_use]
    pub const fn value(self) -> &'static str {
        self.value
    }

    #[must_use]
    pub const fn reason(self) -> &'static str {
        self.reason
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixtureManifest {
    source: &'static str,
    assumptions: &'static [FixtureAssumption],
}

impl FixtureManifest {
    #[must_use]
    pub const fn new(source: &'static str, assumptions: &'static [FixtureAssumption]) -> Self {
        Self {
            source,
            assumptions,
        }
    }

    #[must_use]
    pub const fn source(self) -> &'static str {
        self.source
    }

    #[must_use]
    pub const fn assumptions(self) -> &'static [FixtureAssumption] {
        self.assumptions
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Deferral {
    reason: &'static str,
}

impl Deferral {
    #[must_use]
    pub const fn new(reason: &'static str) -> Self {
        Self { reason }
    }

    #[must_use]
    pub const fn reason(self) -> &'static str {
        self.reason
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegistrationScope {
    Published,
    FixtureLocal(&'static FixtureManifest),
    Deferred(&'static Deferral),
}

/// Direction of a semantic system boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BoundaryDirection {
    Source,
    Sink,
}

/// Declared runtime cardinality of a recursive container family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContainerCardinality {
    One,
    KeyedMany,
}

/// Canonical graph-presentation family owned by the actor registration.
///
/// This is deliberately not derived from port cardinality, graph degree,
/// factory arm, catalog family, or a renderer-owned list.  Those axes do not
/// determine presentation semantics: for example `windowed_reduce` is backed
/// by a source factory but is an inline stream combinator, while several
/// request/result boundary actors remain full bodies.  Every registration row
/// therefore makes one closed choice and the daemon projects that choice to
/// clients.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GraphPresentationRole {
    Instrument,
    InlineOperation,
    SystemBoundary(BoundaryDirection),
    Container(ContainerCardinality),
}

impl GraphPresentationRole {
    pub const ALL: [Self; 6] = [
        Self::Instrument,
        Self::InlineOperation,
        Self::SystemBoundary(BoundaryDirection::Source),
        Self::SystemBoundary(BoundaryDirection::Sink),
        Self::Container(ContainerCardinality::One),
        Self::Container(ContainerCardinality::KeyedMany),
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Instrument => "Instrument",
            Self::InlineOperation => "InlineOperation",
            Self::SystemBoundary(_) => "SystemBoundary",
            Self::Container(_) => "Container",
        }
    }

    /// Existing catalog wire tag, shared by the daemon projection and SDK tables.
    #[must_use]
    pub const fn tag(self) -> i64 {
        match self {
            Self::Instrument => 1,
            Self::InlineOperation => 2,
            Self::SystemBoundary(_) => 3,
            Self::Container(_) => 4,
        }
    }

    #[must_use]
    pub const fn argument(self) -> Option<&'static str> {
        match self {
            Self::Instrument | Self::InlineOperation => None,
            Self::SystemBoundary(BoundaryDirection::Source) => Some("source"),
            Self::SystemBoundary(BoundaryDirection::Sink) => Some("sink"),
            Self::Container(ContainerCardinality::One) => Some("one"),
            Self::Container(ContainerCardinality::KeyedMany) => Some("keyed_many"),
        }
    }
}

#[must_use]
pub const fn start_inlet(actor_type: ActorType) -> Option<&'static str> {
    match actor_type {
        ActorType::Timer => Some("bang"),
        _ => None,
    }
}

/// Sealed presentation designation for the complete registered domain.
///
/// The inline-operation set is an explicit registration designation.  It intentionally
/// includes stateful fittings such as `collect`, `ema`, and `latch`, and
/// intentionally excludes similarly shaped bodies such as `store`, `gate`,
/// and `agent_action`.  Boundary roles likewise name semantic
/// system edges rather than asking the renderer to count ports.
const fn canonical_presentation(actor_type: ActorType) -> GraphPresentationRole {
    match actor_type {
        ActorType::Input
        | ActorType::Text
        | ActorType::Form
        | ActorType::Timer
        | ActorType::Otlp
        | ActorType::Webhook => GraphPresentationRole::SystemBoundary(BoundaryDirection::Source),
        ActorType::Output | ActorType::Notify => {
            GraphPresentationRole::SystemBoundary(BoundaryDirection::Sink)
        }
        ActorType::Debounce | ActorType::Tap => GraphPresentationRole::InlineOperation,
        ActorType::PipelineActor => GraphPresentationRole::Container(ContainerCardinality::One),
        ActorType::Replicator => GraphPresentationRole::Container(ContainerCardinality::KeyedMany),
        ActorType::Route
        | ActorType::Match
        | ActorType::FixtureInput
        | ActorType::FixtureMap
        | ActorType::FixtureFilter
        | ActorType::FixtureTap
        | ActorType::FixtureProjectOutput
        | ActorType::EditableCounter
        | ActorType::EditableAux
        | ActorType::EditableScopeProbe
        | ActorType::Alert
        | ActorType::Agent
        | ActorType::ToolExecutor
        | ActorType::File
        | ActorType::Request
        | ActorType::FixturePanic => GraphPresentationRole::Instrument,
    }
}

#[doc(hidden)]
#[derive(Debug, PartialEq)]
pub struct Registration {
    spec: ActorSpec,
    factory: FactoryArm,
    issues_schedule: bool,
    scope: RegistrationScope,
    presentation: GraphPresentationRole,
    adjudication: &'static str,
    semantics_key: &'static str,
}

impl Registration {
    pub(crate) fn from_source<E: EffectDecl, C: Into<crate::ConfigSchema>>(
        authority: &RegistrationAuthority,
        source: SpecSource<E, C>,
        factory: FactoryArm,
        scope: impl ScopeFor<C>,
        presentation: GraphPresentationRole,
        adjudication: &'static str,
        semantics_key: &'static str,
    ) -> Self {
        Self {
            spec: source.derive(factory, authority),
            factory,
            issues_schedule: false,
            scope: scope.scope(),
            presentation,
            adjudication,
            semantics_key,
        }
    }

    #[must_use]
    pub const fn spec(&self) -> &ActorSpec {
        &self.spec
    }

    #[must_use]
    pub const fn factory(&self) -> FactoryArm {
        self.factory
    }

    pub(crate) const fn issues_schedule(&self) -> bool {
        self.issues_schedule
    }

    #[must_use]
    pub const fn scope(&self) -> RegistrationScope {
        self.scope
    }

    /// The registration-authoritative graph-presentation family.
    #[must_use]
    pub const fn presentation(&self) -> GraphPresentationRole {
        self.presentation
    }

    #[must_use]
    pub const fn adjudication(&self) -> &'static str {
        self.adjudication
    }

    #[must_use]
    pub const fn semantics_key(&self) -> &'static str {
        self.semantics_key
    }
}

macro_rules! registration_scope {
    (Published($family:ident)) => {
        $crate::registrations::Published
    };
    (Deferred($deferral:expr)) => {
        $deferral
    };
    (FixtureLocal($manifest:expr)) => {
        $manifest
    };
}

macro_rules! define_actor_specs {
    (
        $(
                $variant:ident => {
                    source: $source:expr,
                    factory: $factory:expr,
                    $(issues_schedule: $issues_schedule:literal,)?
                    scope: $scope_kind:ident($($scope_value:tt)+),
                    adjudication: $adjudication:literal,
                    semantics: $semantics:literal $(,)?
            }
        ),+ $(,)?
    ) => {
        static TABLE: ::std::sync::LazyLock<[$crate::Registration; ActorType::COUNT]> =
            ::std::sync::LazyLock::new(|| ActorType::ALL.map(|actor_type| {
                #[deny(unreachable_patterns)]
                match actor_type {
                    $(ActorType::$variant => $crate::Registration {
                        $(issues_schedule: $issues_schedule,)?
                        ..$crate::registrations::register(
                            $source,
                            $factory,
                            registration_scope!($scope_kind($($scope_value)+)),
                            canonical_presentation(actor_type),
                            $adjudication,
                            $semantics,
                        )
                    }),+
                }
            }));

        #[must_use]
        pub fn get(actor_type: ActorType) -> &'static $crate::ActorSpec {
            TABLE[actor_type.registration_index()].spec()
        }

        #[must_use]
        pub fn registration(actor_type: ActorType) -> &'static $crate::Registration {
            &TABLE[actor_type.registration_index()]
        }

        #[cfg(test)]
        fn derive_registered_for_test(actor_type: ActorType) -> $crate::ActorSpec {
            #[deny(unreachable_patterns)]
            match actor_type {
                $(ActorType::$variant => $crate::registrations::register(
                    $source,
                    $factory,
                    registration_scope!($scope_kind($($scope_value)+)),
                    canonical_presentation(ActorType::$variant),
                    $adjudication,
                    $semantics,
                ).spec),+
            }
        }
    };
}

define_actor_specs! {
    Match => {
        source: crate::registrations::match_source(),
        factory: FactoryArm::Actor,
        scope: Published(Selection),
        adjudication: "published selection: envelope result branching; realization fields follow the fixed stream-port convention",
        semantics: "match",
    },
    Route => {
        source: crate::registrations::route_source(),
        factory: FactoryArm::Actor,
        scope: Published(Selection),
        adjudication: "published pilot: route catalog contract and semantics; realization choices are documented at the SpecSource",
        semantics: "route",
    },
    FixtureInput => {
        source: crate::registrations::fixture_input_source(),
        factory: FactoryArm::Source,
        scope: FixtureLocal(&crate::registrations::INPUT_MANIFEST),
        adjudication: "fixture-local: engine Slice fixture source; not the published input actor",
        semantics: "input",
    },
    FixtureMap => {
        source: crate::registrations::fixture_map_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::MAP_MANIFEST),
        adjudication: "fixture-local: engine map hook remains distinct from the published product map registration",
        semantics: "map",
    },
    FixtureFilter => {
        source: crate::registrations::fixture_filter_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::FILTER_MANIFEST),
        adjudication: "fixture-local: engine filter hook remains distinct from the published product filter registration",
        semantics: "filter",
    },
    FixtureTap => {
        source: crate::registrations::fixture_tap_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::TAP_MANIFEST),
        adjudication: "fixture-local: engine Slice pass-through with FsRead/FsWrite effects remains distinct from the effect-free published tap registration",
        semantics: "tap",
    },
    FixtureProjectOutput => {
        source: crate::registrations::fixture_project_output_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::PROJECT_OUTPUT_MANIFEST),
        adjudication: "fixture-local: retired project_output spelling is isolated from the published output actor",
        semantics: "project_output",
    },
    EditableCounter => {
        source: crate::registrations::editable_counter_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::EDITABLE_COUNTER_MANIFEST),
        adjudication: "fixture-local: edited record/replay counter actor",
        semantics: "fixture/editable_counter",
    },
    EditableAux => {
        source: crate::registrations::editable_aux_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::EDITABLE_AUX_MANIFEST),
        adjudication: "fixture-local: edited record/replay auxiliary actor",
        semantics: "fixture/editable_aux",
    },
    EditableScopeProbe => {
        source: crate::registrations::editable_scope_probe_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::EDITABLE_SCOPE_PROBE_MANIFEST),
        adjudication: "fixture-local: edited nested-scope actor",
        semantics: "fixture/editable_scope_probe",
    },
    PipelineActor => {
        source: crate::registrations::pipeline_actor_source(),
        factory: FactoryArm::Actor,
        scope: Published(Structure),
        adjudication: "published structure: pipeline_actor ports are the daemon-derived fold of child input/output declarations and are published by authoring.actor-ports",
        semantics: "pipeline_actor",
    },
    Debounce => {
        source: crate::registrations::debounce_source(),
        factory: FactoryArm::Actor,
        issues_schedule: true,
        scope: Published(Control),
        adjudication: "published control: quiet-window pending replacement with the sibling arming correlation; the canonical TimerToken value and the InputRef cause stay outside the state schema",
        semantics: "debounce",
    },
    Alert => {
        source: crate::registrations::alert_source(),
        factory: FactoryArm::Actor,
        issues_schedule: true,
        scope: Published(Control),
        adjudication: "published pilot: alert catalog contract and semantics; realization choices are documented at the SpecSource",
        semantics: "alert",
    },
    Tap => {
        source: crate::registrations::tap_source(),
        factory: FactoryArm::Actor,
        scope: Published(Transform),
        adjudication: "published pilot: tap catalog contract and semantics; realization choices are documented at the SpecSource",
        semantics: "tap",
    },
    Input => {
        source: crate::registrations::input_source(),
        factory: FactoryArm::Actor,
        scope: Published(Structure),
        adjudication: "published structure: input is a pass-through boundary actor with exact label config, fixed Stream(Any), and protocol-derived boundary identity; parent wires and external injections arrive at that identity",
        semantics: "input",
    },
    Output => {
        source: crate::registrations::output_source(),
        factory: FactoryArm::Actor,
        scope: Published(Structure),
        adjudication: "published structure: output is a pass-through boundary actor with a label and optional primary flag, fixed Stream(Any), and protocol-derived boundary identity; it emits to parent wires from that identity",
        semantics: "output",
    },
    Replicator => {
        source: crate::registrations::replicator_source(),
        factory: FactoryArm::Actor,
        issues_schedule: true,
        scope: Published(Structure),
        adjudication: "published structure: runtime cell state is not expressible in ActorSpec; the selected minimal event inlet is documented at the SpecSource",
        semantics: "replicator",
    },
    Agent => {
        source: crate::registrations::agent_source(),
        factory: FactoryArm::Actor,
        issues_schedule: true,
        scope: Published(BoundarySink),
        adjudication: "published boundary sink: AgentHarness/AgentInvoke is explicit; port/config and dry-run policy choices are documented at the SpecSource",
        semantics: "agent",
    },
    Timer => {
        source: crate::registrations::timer_source(),
        factory: FactoryArm::Actor,
        issues_schedule: true,
        scope: Published(BoundarySource),
        adjudication: "published boundary source: daemon bang arms a process-local relative Schedule and each fire emits one sequenced tick before rearming",
        semantics: "timer",
    },
    ToolExecutor => {
        source: crate::registrations::tool_executor_source(),
        factory: FactoryArm::Actor,
        scope: Published(BoundarySink),
        adjudication: "published boundary sink: the current declaration conservatively exposes the configured tool effect vocabulary; per-tool refinement remains outside ConfigSchema",
        semantics: "tool_executor",
    },
    Notify => {
        source: crate::registrations::notify_source(),
        factory: FactoryArm::Actor,
        issues_schedule: true,
        scope: Published(BoundarySink),
        adjudication: "published boundary sink: UserNotify/Notify and durable retry ownership are explicit",
        semantics: "notify",
    },
    FixturePanic => {
        source: crate::registrations::fixture_panic_source(),
        factory: FactoryArm::Actor,
        scope: FixtureLocal(&crate::registrations::FIXTURE_PANIC_MANIFEST),
        adjudication: "fixture-local: the one deliberate failure — a hook that panics at an authored arrival",
        semantics: "fixture/fixture_panic",
    },
    Request => {
        source: crate::registrations::request_source(),
        factory: FactoryArm::Actor,
        scope: Published(BoundarySink),
        adjudication: "published boundary sink: config-described HttpFetch/Http requests project each event and return bounded response facts or explicit errors",
        semantics: "request",
    },
    File => {
        source: crate::registrations::file_source(),
        factory: FactoryArm::Actor,
        scope: Published(BoundarySink),
        adjudication: "published boundary sink/source: unified rw file handle and tail line subscription",
        semantics: "file",
    },
    Form => {
        source: crate::registrations::form_source(),
        factory: FactoryArm::Actor,
        scope: Published(BoundarySource),
        adjudication: "published boundary source: typed draft injection; the field schema is the published type-expression carrier and Mandatory gates standing, not authoring",
        semantics: "form",
    },
    Otlp => {
        source: crate::registrations::otlp_source(),
        factory: FactoryArm::Source,
        scope: Published(BoundarySource),
        adjudication: "published boundary source: OTLP/HTTP JSON logs and metrics; engine-owned loopback mount and durable ingress",
        semantics: "otlp",
    },
    Webhook => {
        source: crate::registrations::webhook_source(),
        factory: FactoryArm::Source,
        scope: Published(BoundarySource),
        adjudication: "published boundary source: loopback HTTP POST webhook receiver owned by the actor lifecycle",
        semantics: "webhook",
    },
    Text => {
        source: crate::registrations::text_source(),
        factory: FactoryArm::Actor,
        scope: Published(BoundarySource),
        adjudication: "published boundary source: text box driven by bang and set without startup fire",
        semantics: "text",
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_current_actor_type_reaches_one_complete_registration() {
        for actor_type in ActorType::ALL {
            let row = registration(actor_type);
            assert!(!row.adjudication().is_empty());
            assert!(!row.semantics_key().is_empty());
            assert_eq!(row.spec().is_source(), row.factory() == FactoryArm::Source);
        }

        let sources = ActorType::ALL
            .into_iter()
            .filter(|actor_type| registration(*actor_type).factory() == FactoryArm::Source)
            .collect::<Vec<_>>();
        assert_eq!(
            sources,
            vec![ActorType::FixtureInput, ActorType::Otlp, ActorType::Webhook,]
        );
    }

    #[test]
    fn graph_presentation_roles_are_an_explicit_closed_designation() {
        let with_role = |role| {
            ActorType::ALL
                .into_iter()
                .filter(|actor_type| registration(*actor_type).presentation() == role)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            with_role(GraphPresentationRole::SystemBoundary(
                BoundaryDirection::Source
            )),
            vec![
                ActorType::Input,
                ActorType::Timer,
                ActorType::Otlp,
                ActorType::Form,
                ActorType::Webhook,
                ActorType::Text,
            ]
        );
        assert_eq!(
            with_role(GraphPresentationRole::SystemBoundary(
                BoundaryDirection::Sink
            )),
            vec![ActorType::Output, ActorType::Notify]
        );
        assert_eq!(
            with_role(GraphPresentationRole::InlineOperation),
            vec![ActorType::Debounce, ActorType::Tap]
        );

        assert_eq!(registration(ActorType::Input).factory(), FactoryArm::Actor);
        assert_eq!(
            registration(ActorType::Input).presentation(),
            GraphPresentationRole::SystemBoundary(BoundaryDirection::Source)
        );
        assert_eq!(
            registration(ActorType::Request).presentation(),
            GraphPresentationRole::Instrument
        );
        assert_eq!(
            registration(ActorType::PipelineActor).presentation(),
            GraphPresentationRole::Container(ContainerCardinality::One)
        );
        assert_eq!(
            registration(ActorType::Replicator).presentation(),
            GraphPresentationRole::Container(ContainerCardinality::KeyedMany)
        );
    }

    #[test]
    fn registration_scopes_partition_the_current_actor_type_domain() {
        let published = ActorType::ALL
            .into_iter()
            .filter(|actor_type| {
                matches!(
                    registration(*actor_type).scope(),
                    RegistrationScope::Published
                )
            })
            .collect::<Vec<_>>();

        let fixture_local = ActorType::ALL
            .into_iter()
            .filter(|actor_type| {
                matches!(
                    registration(*actor_type).scope(),
                    RegistrationScope::FixtureLocal(_)
                )
            })
            .collect::<Vec<_>>();

        let deferred = ActorType::ALL
            .into_iter()
            .filter(|actor_type| {
                matches!(
                    registration(*actor_type).scope(),
                    RegistrationScope::Deferred(_)
                )
            })
            .collect::<Vec<_>>();

        assert!(deferred.is_empty());
        for actor_type in &deferred {
            let RegistrationScope::Deferred(deferral) = registration(*actor_type).scope() else {
                panic!("{actor_type:?} must carry deferral metadata");
            };
            assert!(!deferral.reason().is_empty(), "{actor_type:?}");
        }
        assert_eq!(
            published.len() + fixture_local.len() + deferred.len(),
            ActorType::COUNT
        );
        assert!(matches!(
            registration(ActorType::PipelineActor).scope(),
            RegistrationScope::Published
        ));
        assert!(published.iter().all(|actor_type| {
            let row = registration(*actor_type);
            row.spec().is_source() == (row.factory() == FactoryArm::Source)
                && row.semantics_key() == actor_type.as_str()
        }));
        assert_eq!(
            published
                .iter()
                .copied()
                .filter(|actor_type| registration(*actor_type).factory() == FactoryArm::Source)
                .collect::<Vec<_>>(),
            vec![ActorType::Otlp, ActorType::Webhook]
        );
    }

    #[test]
    fn immutable_lookup_uses_distinct_stable_cells() {
        let first = ActorType::ALL.map(get);
        let second = ActorType::ALL.map(get);
        assert!(
            first
                .iter()
                .zip(second.iter())
                .all(|(left, right)| std::ptr::eq(*left, *right))
        );
        for (index, spec) in first.iter().enumerate() {
            assert!(
                first[..index]
                    .iter()
                    .all(|other| !std::ptr::eq(*other, *spec))
            );
        }
    }

    #[test]
    fn lookup_equals_a_fresh_derivation_from_the_same_registration_row() {
        for actor_type in ActorType::ALL {
            assert_eq!(get(actor_type), &derive_registered_for_test(actor_type));
        }
    }
}

#[cfg(test)]
mod catalog_family_tests {
    use circular_core::ActorType;

    #[test]
    fn retired_mutation_cell_is_not_an_actor_or_published_registration() {
        assert_eq!(ActorType::from_tag(49), None);
        assert_eq!(ActorType::from_tag(50), None);
        assert_eq!(ActorType::from_tag(51), None);
        assert_eq!(ActorType::from_tag(54), None);
        assert_eq!(ActorType::from_tag(55), None);
        assert_eq!(ActorType::FixturePanic.tag(), 56);
        assert_eq!(ActorType::Request.tag(), 57);
        assert_eq!(ActorType::File.tag(), 58);
        assert_eq!(ActorType::from_tag(59), None);
        assert_eq!(ActorType::Form.tag(), 64);
        assert_eq!(ActorType::from_tag(65), None);
        assert_eq!(ActorType::Text.tag(), 67);
        assert_eq!(ActorType::from_tag(34), None);
        assert_eq!(
            ActorType::RETIRED,
            [
                11, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 30, 31, 32, 33, 34, 35, 36, 37,
                38, 40, 41, 43, 44, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 59, 62, 63, 65
            ]
        );
        for retired in ActorType::RETIRED {
            assert_eq!(ActorType::from_tag(retired), None, "{retired}");
        }
        assert_eq!(ActorType::from_str("apply_graph_mutation"), None);
    }
}
