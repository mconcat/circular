//! Canonical descriptor projection for every query the product daemon serves.
//!
//! This is discovery over the existing Query/QueryResult partition, not a new
//! protocol verb.  Descriptors publish enough argument, lifecycle, paging, and
//! current-availability facts for a generic client surface to render honest
//! controls without copying this daemon's query-name switch.

use crate::daemon::query::{QueryHandler, RecordQueryHandler, handlers};
use circular_core::Value;
use circular_protocol::approval_payload::RUNTIME_APPROVALS_QUERY;
use circular_protocol::declaration_payload::{
    PreprocessKind, Query, QueryPage, Rejected, Terminal,
};
use circular_protocol::rejection_code::RejectionReason::{self, Malformed, Unresolved};
use circular_protocol::timeline::{TIMELINE_AT_QUERY, TIMELINE_BINS_QUERY};

use crate::authoring_assembly::admission::AUTHORING_EDIT_ADMISSION_QUERY;
use crate::daemon::actor_access::AUTHORING_ACTOR_ACCESS_QUERY;
use crate::daemon::actor_catalog::{
    ACTOR_CATALOG_QUERY, ACTOR_CONFIGURATION_ADMISSION_QUERY, ACTOR_CREATE_ADMISSION_QUERY,
    ACTOR_CREATE_INPUTS_QUERY, AUTHORING_ACTOR_PORTS_QUERY,
};
use crate::daemon::daemon_health::DAEMON_HEALTH_QUERY;
pub(crate) const OBSERVATION_SCAN_QUERY: &str = "observation-scan";
pub(crate) const ACTOR_EVENTS_QUERY: &str = "actor.events";
pub(crate) const ACTOR_LATEST_EMISSIONS_QUERY: &str = "actor.latest-emissions";
pub(crate) const QUERY_CATALOG_QUERY: &str = "query.catalog";
pub(crate) const PIPELINE_HEALTH_QUERY: &str = "pipeline.health";
pub(crate) const DAEMON_HARNESSES_QUERY: &str = "daemon.harnesses";
pub(crate) const PIPELINE_ROOTS_QUERY: &str = "pipeline.roots";
pub(crate) const AGENT_HARNESSES_QUERY: &str = "agent.harnesses";
pub(crate) const AGENT_HARNESS_CANDIDATES_QUERY: &str = "agent.harness-candidates";
pub(crate) const AUTHORING_SNAPSHOT_QUERY: &str = "authoring-snapshot";
pub(crate) const PIPELINES_QUERY: &str = "pipelines";
pub(crate) const PRESENTATION_QUERY: &str = "structure.presentation";
pub(crate) const ARRIVAL_SCAN_QUERY: &str = "arrival.scan";
pub(crate) const DEAD_LETTERS_QUERY: &str = "dead.letters";
pub(crate) const TRANSITION_QUERY: &str = "instance.transitions";
pub(crate) const ROLLUP_QUERY: &str = "display.rollup";

/// Stable daemon query identity for discovery and diagnostics. The same
/// registration row owns its descriptor and executable handler.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueryId {
    AgentHarnesses,
    AgentTerminals,
    Catalog,
    AuthoringSnapshot,
    AuthoringActorAccess,
    AuthoringActorPorts,
    ActorCatalog,
    ActorConfigurationAdmission,
    ActorCreateAdmission,
    ActorCreateInputs,
    Pipelines,
    RuntimeApprovals,
    Presentation,
    ArrivalScan,
    DeadLetters,
    Transitions,
    Rollup,
    ObservationScan,
    ActorEvents,
    ActorLatestEmissions,
    Records,
    DaemonHealth,
    PipelineHealth,
    DaemonHarnesses,
    PipelineRoots,
    TimelineBins,
    TimelineAt,
    AgentHarnessCandidates,
    ArrivalPreprocess,
    ActorLatestReceived,
    AuthoringEditAdmission,
}

#[derive(Clone, Copy)]
enum ArgumentSpec {
    Null(RejectionReason),
    /// The specialized client supplies the carrier. Discovery has no generic input control.
    Specialized,
    Text {
        label: &'static str,
        nonempty: bool,
    },
    ScopeObject,
    RecordsObject,
    Fields(&'static [ArgumentField]),
    NullOrFields(&'static [ArgumentField]),
}

#[derive(Clone, Copy)]
struct ArgumentField {
    name: &'static str,
    label: &'static str,
    kind: FieldKind,
    required: bool,
}

#[derive(Clone, Copy)]
enum FieldKind {
    UInt,
    ActorIdentity,
    ScopeIdentity,
    Object(&'static [ArgumentField]),
}

const fn field(
    name: &'static str,
    label: &'static str,
    kind: FieldKind,
    required: bool,
) -> ArgumentField {
    ArgumentField {
        name,
        label,
        kind,
        required,
    }
}

const TIMELINE_BINS_FIELDS: &[ArgumentField] = &[
    field("from_ms", "From (ms)", FieldKind::UInt, true),
    field("to_ms", "To (ms)", FieldKind::UInt, true),
    field("bins", "Bins", FieldKind::UInt, true),
    field("actor", "Actor", FieldKind::ActorIdentity, false),
];

const LOGIN_CHECK_FIELDS: &[ArgumentField] = &[field(
    "login",
    "Sign-in check",
    FieldKind::Object(&[field("budget_ms", "Budget (ms)", FieldKind::UInt, true)]),
    true,
)];

const TIMELINE_AT_FIELDS: &[ArgumentField] = &[field("at_ms", "At (ms)", FieldKind::UInt, true)];

const ARRIVAL_PREPROCESS_FIELDS: &[ArgumentField] = &[
    field("actor", "Actor", FieldKind::ActorIdentity, true),
    field("index", "Arrival index", FieldKind::UInt, true),
];

const AUTHORING_FIELDS: &[ArgumentField] = &[
    field("scope", "Scope", FieldKind::ScopeIdentity, true),
    field(
        "declaration_revision",
        "Declaration revision",
        FieldKind::UInt,
        false,
    ),
];

#[derive(Clone, Copy)]
enum LifecycleRequirement {
    None,
    StandingPipeline,
}

#[derive(Clone, Copy, Debug)]
enum PagingSpec {
    None,
    OptionalRetainedCursor,
    OptionalImmutableCursor,
}

#[derive(Clone, Copy)]
enum AvailabilityDependency {
    None,
    StandingPipeline,
    SpecializedActorConfigurator,
    AuthoringClient,
}

#[derive(Clone, Copy)]
struct DescriptorSpec {
    id: QueryId,
    target: circular_protocol::TargetRequirement,
    name: &'static str,
    label: &'static str,
    argument: ArgumentSpec,
    lifecycle_requirement: LifecycleRequirement,
    paging: PagingSpec,
    availability: AvailabilityDependency,
    handler: QueryHandler,
    accepts_since: bool,
}

impl DescriptorSpec {
    fn admit_query(&self, query: &Query) -> Result<(), Rejected> {
        let no_page = matches!(self.paging, PagingSpec::None);
        if let ArgumentSpec::Null(reason) = self.argument
            && (query.args != Value::Null || (no_page && query.page.is_some()))
        {
            let suffix = if no_page { " and no page cursor" } else { "" };
            return Err(reason.reject(
                circular_protocol::Partition::Query,
                format!("{} takes Null args{suffix}", self.name),
            ));
        }
        if no_page && query.page.is_some() {
            return Err(Malformed.reject(
                circular_protocol::Partition::Query,
                format!("{} does not take a page cursor", self.name),
            ));
        }
        Ok(())
    }
}

macro_rules! registrations {
    ($($id:ident => $kind:ident $(($($body:ident),+))? { $($fields:tt)* }),+ $(,)?) => {
        &[$({
            const ROW: DescriptorSpec = DescriptorSpec {
                id: QueryId::$id,
                handler: registrations!(@handler ROW $kind $(($($body),+))?),
                lifecycle_requirement: registrations!(@lifecycle $kind),
                $($fields)*
            };
            ROW
        }),+]
    };
    (@lifecycle Standing) => { LifecycleRequirement::StandingPipeline };
    (@lifecycle $kind:ident) => { LifecycleRequirement::None };
    (@handler $row:ident Catalog) => { QueryHandler::Catalog };
    (@handler $row:ident Records($capture:ident $(, $admit:ident)?)) => {
        QueryHandler::Records(RecordQueryHandler {
            admit: |query| {
                $row.admit_query(query)?;
                $(handlers::$admit(query)?;)?
                Ok(())
            },
            capture: handlers::$capture,
        })
    };
    (@handler $row:ident Retained($body:ident)) => {
        QueryHandler::Retained(|correlation, query, sources, open| match $row.admit_query(&query) {
            Ok(()) => handlers::$body(correlation, query, sources, open),
            Err(rejection) => circular_protocol::declaration_payload::QueryResult::Rejected(rejection),
        })
    };
    (@handler $row:ident Standing($body:ident)) => {
        QueryHandler::Immediate(|query, sources| {
            let standing = handlers::standing(sources)?;
            $row.admit_query(&query)?;
            handlers::$body(query, sources, standing)
        })
    };
    (@handler $row:ident $kind:ident($body:ident)) => {
        QueryHandler::$kind(|query, sources| {
            $row.admit_query(&query)?;
            handlers::$body(query, sources)
        })
    };
}

const DESCRIPTORS: &[DescriptorSpec] = registrations![
    ActorCatalog => Immediate(actor_catalog) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: ACTOR_CATALOG_QUERY,
        label: "Actor catalog",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    ActorConfigurationAdmission => Immediate(actor_configuration_admission) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: ACTOR_CONFIGURATION_ADMISSION_QUERY,
        label: "Actor configuration check",
        argument: ArgumentSpec::Specialized,
        paging: PagingSpec::None,
        availability: AvailabilityDependency::SpecializedActorConfigurator,
    },
    ActorCreateAdmission => Immediate(actor_create_admission) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: ACTOR_CREATE_ADMISSION_QUERY,
        label: "Actor creation check",
        argument: ArgumentSpec::Specialized,
        paging: PagingSpec::None,
        availability: AvailabilityDependency::SpecializedActorConfigurator,
    },
    ActorCreateInputs => Immediate(actor_create_inputs) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: ACTOR_CREATE_INPUTS_QUERY,
        label: "Inputs for actor creation",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    ActorEvents => Projection(actor_events) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: true,
        name: ACTOR_EVENTS_QUERY,
        label: "Actor events",
        argument: ArgumentSpec::Null(Unresolved),
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    ActorLatestEmissions => Projection(actor_latest_emissions) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: ACTOR_LATEST_EMISSIONS_QUERY,
        label: "Latest actor emissions",
        argument: ArgumentSpec::Null(Unresolved),
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    ActorLatestReceived => ImmediateCheck(actor_latest_received) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: "actor.latest-received",
        label: "Latest received value",
        argument: ArgumentSpec::Fields(&[field("actor", "Actor", FieldKind::ActorIdentity, true)]),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    AgentHarnessCandidates => DaemonCheck(agent_harness_candidates) {
        target: circular_protocol::TargetRequirement::Daemon,
        accepts_since: false,
        name: AGENT_HARNESS_CANDIDATES_QUERY,
        label: "Agent harness candidates",
        argument: ArgumentSpec::NullOrFields(LOGIN_CHECK_FIELDS),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    AgentHarnesses => ImmediateCheck(agent_harnesses) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: AGENT_HARNESSES_QUERY,
        label: "Agent harnesses",
        argument: ArgumentSpec::NullOrFields(LOGIN_CHECK_FIELDS),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    AgentTerminals => Daemon(agent_terminals) {
        target: circular_protocol::TargetRequirement::Daemon,
        accepts_since: false,
        name: circular_protocol::agent_terminal_payload::AGENT_TERMINALS_QUERY,
        label: "Agent terminals",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    ArrivalPreprocess => ImmediateCheck(arrival_preprocess) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: "arrival.preprocess",
        label: "Arrival preprocessing",
        argument: ArgumentSpec::Fields(ARRIVAL_PREPROCESS_FIELDS),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    ArrivalScan => Projection(arrival_scan) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: true,
        name: ARRIVAL_SCAN_QUERY,
        label: "Arrival scan",
        argument: ArgumentSpec::Text {
            label: "Mount",
            nonempty: true,
        },
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    AuthoringSnapshot => Retained(authoring_snapshot) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: AUTHORING_SNAPSHOT_QUERY,
        label: "Authoring snapshot",
        argument: ArgumentSpec::Fields(AUTHORING_FIELDS),
        paging: PagingSpec::OptionalRetainedCursor,
        availability: AvailabilityDependency::None,
    },
    AuthoringActorAccess => Immediate(authoring_actor_access) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: AUTHORING_ACTOR_ACCESS_QUERY,
        label: "Authored actor access",
        argument: ArgumentSpec::ScopeObject,
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    AuthoringActorPorts => Immediate(authoring_actor_ports) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: AUTHORING_ACTOR_PORTS_QUERY,
        label: "Authored actor ports",
        argument: ArgumentSpec::Fields(AUTHORING_FIELDS),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    AuthoringEditAdmission => Immediate(authoring_edit_admission) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: AUTHORING_EDIT_ADMISSION_QUERY,
        label: "Edit admission",
        argument: ArgumentSpec::Specialized,
        paging: PagingSpec::None,
        availability: AvailabilityDependency::AuthoringClient,
    },
    DaemonHarnesses => DaemonCheck(daemon_harnesses) {
        target: circular_protocol::TargetRequirement::Daemon,
        accepts_since: false,
        name: DAEMON_HARNESSES_QUERY,
        label: "Daemon harnesses",
        argument: ArgumentSpec::NullOrFields(LOGIN_CHECK_FIELDS),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    DaemonHealth => Daemon(daemon_health) {
        target: circular_protocol::TargetRequirement::Daemon,
        accepts_since: false,
        name: DAEMON_HEALTH_QUERY,
        label: "Daemon health",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    DeadLetters => Projection(dead_letters) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: DEAD_LETTERS_QUERY,
        label: "Rejected inputs",
        argument: ArgumentSpec::Null(Unresolved),
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    Rollup => Standing(rollup) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: true,
        name: ROLLUP_QUERY,
        label: "Display rollup",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::StandingPipeline,
    },
    Transitions => Projection(transitions) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: TRANSITION_QUERY,
        label: "Instance transitions",
        argument: ArgumentSpec::Null(Unresolved),
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    ObservationScan => Records(read_observations) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: OBSERVATION_SCAN_QUERY,
        label: "Restart records",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    PipelineHealth => Immediate(pipeline_health) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: PIPELINE_HEALTH_QUERY,
        label: "Pipeline health",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    PipelineRoots => Daemon(pipeline_roots) {
        target: circular_protocol::TargetRequirement::Daemon,
        accepts_since: false,
        name: PIPELINE_ROOTS_QUERY,
        label: "Pipeline roots",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    Pipelines => Standing(pipelines) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: PIPELINES_QUERY,
        label: "Standing pipelines",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::StandingPipeline,
    },
    Catalog => Catalog {
        target: circular_protocol::TargetRequirement::Either,
        accepts_since: false,
        name: QUERY_CATALOG_QUERY,
        label: "Query catalog",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    Records => Records(read_records, admit_records) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: crate::daemon::subscription_catalog::RECORDS_TARGET,
        label: "Records",
        argument: ArgumentSpec::RecordsObject,
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    RuntimeApprovals => Projection(runtime_approvals) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: RUNTIME_APPROVALS_QUERY,
        label: "Runtime approvals",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::OptionalImmutableCursor,
        availability: AvailabilityDependency::None,
    },
    Presentation => Standing(presentation) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: PRESENTATION_QUERY,
        label: "Structure presentation",
        argument: ArgumentSpec::Null(Malformed),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::StandingPipeline,
    },
    TimelineAt => Immediate(timeline_at) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: TIMELINE_AT_QUERY,
        label: "Timeline position at a given time",
        argument: ArgumentSpec::Fields(TIMELINE_AT_FIELDS),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
    TimelineBins => Immediate(timeline_bins) {
        target: circular_protocol::TargetRequirement::Pipeline,
        accepts_since: false,
        name: TIMELINE_BINS_QUERY,
        label: "Timeline bins",
        argument: ArgumentSpec::Fields(TIMELINE_BINS_FIELDS),
        paging: PagingSpec::None,
        availability: AvailabilityDependency::None,
    },
];

#[derive(Clone, Copy)]
pub(crate) struct QueryCatalogState {
    pub(crate) target: circular_protocol::SessionTarget,
    pub(crate) pipeline_available: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct QueryRegistration(&'static DescriptorSpec);

impl QueryRegistration {
    pub(crate) fn target(self) -> circular_protocol::TargetRequirement {
        self.0.target
    }
    pub(crate) fn id(self) -> QueryId {
        self.0.id
    }
    pub(crate) fn handler(self) -> QueryHandler {
        self.0.handler
    }
    pub(crate) fn accepts_since(self) -> bool {
        self.0.accepts_since
    }
    pub(crate) fn uses_immutable_pager(self) -> bool {
        matches!(self.0.paging, PagingSpec::OptionalImmutableCursor)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn wire_rows() -> impl Iterator<Item = (String, &'static str, String)> {
    DESCRIPTORS.iter().map(|descriptor| {
        (
            format!("{:?}", descriptor.id),
            descriptor.name,
            format!("{:?}", descriptor.paging),
        )
    })
}

pub(crate) fn registration(name: &str) -> Option<QueryRegistration> {
    DESCRIPTORS
        .iter()
        .find(|descriptor| descriptor.name == name)
        .map(QueryRegistration)
}

pub(crate) fn resolve(name: &str) -> Option<QueryId> {
    registration(name).map(QueryRegistration::id)
}

fn descriptor(id: QueryId) -> &'static DescriptorSpec {
    DESCRIPTORS
        .iter()
        .find(|descriptor| descriptor.id == id)
        .expect("one descriptor per registration identity")
}

pub(crate) fn uses_immutable_pager(id: QueryId) -> bool {
    matches!(descriptor(id).paging, PagingSpec::OptionalImmutableCursor)
}

#[cfg(test)]
pub(crate) fn is_immutable_record_reader(id: QueryId) -> bool {
    let descriptor = descriptor(id);
    matches!(descriptor.paging, PagingSpec::OptionalImmutableCursor)
        && descriptor.handler.record_reader().is_some()
}

pub(crate) fn admit_catalog(query: &Query) -> Result<(), Rejected> {
    descriptor(QueryId::Catalog).admit_query(query)
}

pub(crate) fn catalog_page(
    state: QueryCatalogState,
    harnesses: &crate::harness_adapter::HarnessRegistry,
) -> Result<QueryPage, String> {
    validate_descriptor_order(DESCRIPTORS)?;
    let items = DESCRIPTORS
        .iter()
        .filter(|descriptor| descriptor.target.allows(state.target))
        .map(|descriptor| descriptor_value(*descriptor, state))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor: Value::object([
            ("preprocess", preprocess_value(harnesses)?),
            (
                "queries",
                Value::Array(
                    DESCRIPTORS
                        .iter()
                        .filter(|descriptor| descriptor.target.allows(state.target))
                        .map(|descriptor| Value::String(descriptor.name.to_owned()))
                        .collect(),
                ),
            ),
        ])
        .map_err(|error| format!("query catalog anchor: {error:?}"))?,
        items,
        terminal: Terminal::Complete,
    })
}

fn preprocess_value(harnesses: &crate::harness_adapter::HarnessRegistry) -> Result<Value, String> {
    PreprocessKind::ALL
        .into_iter()
        .map(|kind| {
            let mut slots = circular_actors::preprocess_schema::config_slots(kind);
            slots.sort_by(|(left, _), (right, _)| left.cmp(right));
            let draft = circular_actors::preprocess_schema::draft(&slots);
            let slots = slots
                .iter()
                .map(|(path, slot)| {
                    crate::daemon::actor_catalog::create_input_slot_value(path, slot, harnesses)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Value::object([
                ("kind", Value::String(kind.as_str().to_owned())),
                ("slots", Value::Array(slots)),
                ("draft", draft),
            ])
            .map_err(|error| format!("preprocess kind {:?}: {error:?}", kind.as_str()))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

fn validate_descriptor_order(descriptors: &[DescriptorSpec]) -> Result<(), String> {
    for pair in descriptors.windows(2) {
        if pair[0].name >= pair[1].name {
            return Err(format!(
                "query descriptors are duplicated or out of canonical order at {:?}, {:?}",
                pair[0].name, pair[1].name
            ));
        }
    }
    Ok(())
}

fn descriptor_value(descriptor: DescriptorSpec, state: QueryCatalogState) -> Result<Value, String> {
    Value::object([
        ("argument", argument_value(descriptor.argument)?),
        (
            "availability",
            availability_value(descriptor.availability, state)?,
        ),
        ("label", Value::String(descriptor.label.to_owned())),
        ("name", Value::String(descriptor.name.to_owned())),
        ("paging", paging_value(descriptor.paging)?),
        (
            "lifecycle_requirement",
            Value::String(
                match descriptor.lifecycle_requirement {
                    LifecycleRequirement::None => "none",
                    LifecycleRequirement::StandingPipeline => "standing_pipeline",
                }
                .to_owned(),
            ),
        ),
    ])
    .map_err(|error| format!("query descriptor {:?}: {error:?}", descriptor.name))
}

fn argument_value(argument: ArgumentSpec) -> Result<Value, String> {
    match argument {
        ArgumentSpec::Null(_) | ArgumentSpec::Specialized => {
            Value::object([("kind", Value::String("null".to_owned()))])
        }
        ArgumentSpec::Text { label, nonempty } => Value::object([
            ("kind", Value::String("text".to_owned())),
            ("label", Value::String(label.to_owned())),
            ("nonempty", Value::Bool(nonempty)),
        ]),
        ArgumentSpec::ScopeObject | ArgumentSpec::RecordsObject => {
            let field = Value::object([
                ("kind", Value::String("scope_identity".to_owned())),
                ("label", Value::String("Scope".to_owned())),
                ("name", Value::String("scope".to_owned())),
                ("required", Value::Bool(true)),
            ])
            .map_err(|error| format!("scope argument field: {error:?}"))?;
            let mut fields = vec![field];
            if matches!(argument, ArgumentSpec::RecordsObject) {
                fields.push(
                    Value::object([
                        ("kind", Value::string("cursor")),
                        ("label", Value::string("Since")),
                        ("name", Value::string("since")),
                        ("required", Value::Bool(false)),
                    ])
                    .map_err(|error| format!("cursor argument field: {error:?}"))?,
                );
            }
            Value::object([
                ("additional_fields", Value::Bool(false)),
                ("fields", Value::Array(fields)),
                ("kind", Value::String("object".to_owned())),
            ])
        }
        ArgumentSpec::Fields(fields) => Value::object([
            ("additional_fields", Value::Bool(false)),
            ("fields", fields_value(fields)?),
            ("kind", Value::String("object".to_owned())),
        ]),
        ArgumentSpec::NullOrFields(fields) => Value::object([
            ("additional_fields", Value::Bool(false)),
            ("fields", fields_value(fields)?),
            ("kind", Value::String("null_or_object".to_owned())),
        ]),
    }
    .map_err(|error| format!("query argument contract: {error:?}"))
}

fn fields_value(fields: &[ArgumentField]) -> Result<Value, String> {
    fields
        .iter()
        .map(|field| {
            let mut entries = vec![
                ("kind", Value::string(field_kind(field.kind))),
                ("label", Value::string(field.label)),
                ("name", Value::string(field.name)),
                ("required", Value::Bool(field.required)),
            ];
            if let FieldKind::Object(nested) = field.kind {
                entries.push(("additional_fields", Value::Bool(false)));
                entries.push(("fields", fields_value(nested)?));
            }
            Value::object(entries).map_err(|error| format!("query argument field: {error:?}"))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

const fn field_kind(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::UInt => "uint",
        FieldKind::ActorIdentity => "actor_identity",
        FieldKind::ScopeIdentity => "scope_identity",
        FieldKind::Object(_) => "object",
    }
}

fn paging_value(paging: PagingSpec) -> Result<Value, String> {
    match paging {
        PagingSpec::None => Value::object([("kind", Value::String("none".to_owned()))]),
        PagingSpec::OptionalRetainedCursor | PagingSpec::OptionalImmutableCursor => {
            Value::object([
                (
                    "cursor",
                    Value::string(if matches!(paging, PagingSpec::OptionalImmutableCursor) {
                        "opaque_record"
                    } else {
                        "non_negative_int"
                    }),
                ),
                ("kind", Value::String("optional_retained_cursor".to_owned())),
                ("limit", Value::String("positive_int".to_owned())),
            ])
        }
    }
    .map_err(|error| format!("query paging contract: {error:?}"))
}

fn availability_value(
    dependency: AvailabilityDependency,
    state: QueryCatalogState,
) -> Result<Value, String> {
    let unavailable = match dependency {
        AvailabilityDependency::None => None,
        AvailabilityDependency::StandingPipeline if !state.pipeline_available => {
            Some(("no_standing_pipeline", "No pipeline is standing."))
        }
        AvailabilityDependency::SpecializedActorConfigurator => Some((
            "specialized_actor_configurator_required",
            "The query editor cannot supply the encoded actor configuration this query requires.",
        )),
        AvailabilityDependency::AuthoringClient => Some((
            "authoring_client_required",
            "This query accepts encoded declaration commands and is available only through an authoring client.",
        )),
        AvailabilityDependency::StandingPipeline => None,
    };
    match unavailable {
        None => Value::object([("kind", Value::String("available".to_owned()))]),
        Some((code, reason)) => Value::object([
            ("code", Value::String(code.to_owned())),
            ("kind", Value::String("unavailable".to_owned())),
            ("reason", Value::String(reason.to_owned())),
        ]),
    }
    .map_err(|error| format!("query availability: {error:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(value: &Value) -> &circular_core::ObjectValue {
        let Value::Object(fields) = value else {
            panic!("descriptor is an object")
        };
        fields
    }

    fn anchor_fields(page: &QueryPage) -> &circular_core::ObjectValue {
        let Value::Object(fields) = &page.anchor else {
            panic!("catalog anchor is an object")
        };
        fields
    }

    fn full_page() -> QueryPage {
        catalog_page(
            QueryCatalogState {
                target: circular_protocol::SessionTarget::Pipeline([1; 32]),
                pipeline_available: true,
            },
            &Default::default(),
        )
        .expect("catalog")
    }

    #[test]
    fn the_preprocess_section_is_the_protocol_enumeration_itself() {
        let page = full_page();
        let Some(Value::Array(kinds)) = anchor_fields(&page).get("preprocess") else {
            panic!("catalog anchor carries a preprocess section")
        };
        let published = kinds
            .iter()
            .map(|kind| {
                let Value::Object(fields) = kind else {
                    panic!("preprocess kind is an object")
                };
                let Some(Value::String(name)) = fields.get("kind") else {
                    panic!("preprocess kind carries its wire spelling")
                };
                name.clone()
            })
            .collect::<Vec<_>>();
        assert_eq!(
            published,
            PreprocessKind::ALL
                .iter()
                .map(|kind| kind.as_str().to_owned())
                .collect::<Vec<_>>(),
        );
    }

    #[test]
    fn every_published_slot_comes_from_the_acceptor_that_owns_it() {
        let page = full_page();
        let Some(Value::Array(kinds)) = anchor_fields(&page).get("preprocess") else {
            panic!("catalog anchor carries a preprocess section")
        };
        for (value, kind) in kinds.iter().zip(PreprocessKind::ALL) {
            let Value::Object(fields) = value else {
                panic!("preprocess kind is an object")
            };
            let Some(Value::Array(slots)) = fields.get("slots") else {
                panic!("preprocess kind carries its slots")
            };
            let mut owned = circular_actors::preprocess_schema::config_slots(kind);
            owned.sort_by(|(left, _), (right, _)| left.cmp(right));
            assert_eq!(slots.len(), owned.len(), "{kind:?}");
            for (published, (path, slot)) in slots.iter().zip(&owned) {
                assert_eq!(
                    published,
                    &crate::daemon::actor_catalog::create_input_slot_value(
                        path,
                        slot,
                        &Default::default()
                    )
                    .expect("slot"),
                    "{kind:?}"
                );
            }
        }
    }

    #[test]
    fn the_query_name_list_still_anchors_the_descriptor_items() {
        let page = full_page();
        let Some(Value::Array(names)) = anchor_fields(&page).get("queries") else {
            panic!("catalog anchor carries the query name list")
        };
        assert_eq!(names.len(), page.items.len());
        assert_eq!(anchor_fields(&page).len(), 2);
        let catalog = page
            .items
            .iter()
            .find(|item| fields(item).get("name") == Some(&Value::String("query.catalog".into())))
            .expect("the catalog describes itself");
        assert_eq!(
            fields(catalog)
                .get("paging")
                .and_then(|paging| paging.as_object())
                .and_then(|paging| paging.get("kind")),
            Some(&Value::String("none".into()))
        );
    }

    #[test]
    fn projection_descriptors_publish_the_existing_retained_cursor_contract() {
        let page = catalog_page(
            QueryCatalogState {
                target: circular_protocol::SessionTarget::Pipeline([1; 32]),
                pipeline_available: true,
            },
            &Default::default(),
        )
        .unwrap();
        let expected = Value::object([
            ("cursor", Value::String("opaque_record".into())),
            ("kind", Value::String("optional_retained_cursor".into())),
            ("limit", Value::String("positive_int".into())),
        ])
        .unwrap();
        for name in [
            "arrival.scan",
            "actor.events",
            "dead.letters",
            "instance.transitions",
            "observation-scan",
            "records",
            "runtime.approvals",
        ] {
            let descriptor = page
                .items
                .iter()
                .find(|item| fields(item).get("name") == Some(&Value::String(name.into())))
                .unwrap();
            assert_eq!(fields(descriptor).get("paging"), Some(&expected));
        }
    }

    #[test]
    fn create_admission_is_discoverable_but_never_claims_a_generic_editor() {
        let page = catalog_page(
            QueryCatalogState {
                target: circular_protocol::SessionTarget::Pipeline([1; 32]),
                pipeline_available: true,
            },
            &Default::default(),
        )
        .expect("catalog");
        let descriptor = page
            .items
            .iter()
            .find(|item| {
                fields(item).get("name")
                    == Some(&Value::String(ACTOR_CREATE_ADMISSION_QUERY.to_owned()))
            })
            .expect("create admission descriptor");
        assert_eq!(
            fields(descriptor)
                .get("availability")
                .and_then(|value| match value {
                    Value::Object(object) => object.get("code"),
                    _ => None,
                }),
            Some(&Value::String(
                "specialized_actor_configurator_required".to_owned()
            ))
        );
        assert_eq!(
            fields(descriptor)
                .get("argument")
                .and_then(|value| match value {
                    Value::Object(object) => object.get("kind"),
                    _ => None,
                }),
            Some(&Value::String("null".to_owned())),
            "the generic surface gets no invented editable config fields"
        );
    }

    #[test]
    fn duplicate_or_unsorted_registry_rows_are_rejected() {
        let row = DESCRIPTORS[0];
        assert!(validate_descriptor_order(&[row, row]).is_err());
        assert!(validate_descriptor_order(&[DESCRIPTORS[1], DESCRIPTORS[0]]).is_err());
    }
}
