//! Read-only projections of the daemon-owned actor registration table.
//!
//! The catalog and create-inputs share the sealed registration's authoring state.

use circular_actors::config::{
    ConfigConstraintArm, CreateInputRelationArm, MissingPaths, RequiredArm,
};
use circular_actors::{
    ActorType, AdmittedActorCreate, ClosedTags, ConfigConstraint, ConfigSlot,
    CreateInputAdmissionError, CreateInputRelation, GraphPresentationRole, IntegerMinimum,
    RateExpr, RegisteredCreateAdmissionError, RegistrationScope, Required, TextDomain,
    admit_registered_create_with_references, registered_create_draft, registered_create_inputs,
    registration,
};
use circular_core::spelling::Quoted;
use circular_core::{Boundary, Ceilings, Value, encode};
use circular_protocol::Partition;
use circular_protocol::authoring_snapshot::{current_revision_value, scope_identity_value};
use circular_protocol::boundary_port::{decode_boundary_actor_key, encode_boundary_actor_key};
use circular_protocol::declaration_payload::decode_scope_identity;
use circular_protocol::declaration_payload::{PlanActorKey, QueryPage, Rejected, Terminal};
use circular_protocol::port_type::{
    PortFlow, PortRate, PortShape, encode_port_flow, encode_port_shape,
};
use circular_protocol::rejection_code::RejectionReason;

use engine::authoring_assembly::admission::{
    admit_live_plan, assembly_rejection, config_admission_at, config_path_value,
};
use engine::authoring_assembly::fold::{
    AuthoringActorPortFact, AuthoringPortFact, AuthoringPortFlowFact, boundary_port_label,
};
use engine::authoring_assembly::ledger::AuthoringState;
use engine::authoring_assembly::verb::ContentVerb;
use engine::execution_profile::AuthoringBindings;
use engine::harness_adapter::HarnessRegistry;

pub(crate) const ACTOR_CATALOG_QUERY: &str = "actor.catalog";
pub(crate) const ACTOR_CONFIGURATION_ADMISSION_QUERY: &str = "actor.configure-admission";
pub(crate) const ACTOR_CREATE_ADMISSION_QUERY: &str = "actor.create-admission";
pub(crate) const ACTOR_CREATE_INPUTS_QUERY: &str = "actor.create-inputs";
pub(crate) const AUTHORING_ACTOR_PORTS_QUERY: &str = "authoring.actor-ports";

const DYNAMIC_PORT_STOP_LINE: &str =
    "Admission determines the full port list for this configuration.";

/// Admit one draft through the registry. The single request-anchored item carries
/// either the accepted config and ports or the paths of missing mandatory inputs.
/// Other refusals use the typed query rejection envelope.
pub(crate) fn create_admission_page(
    args: Value,
    authoring: &AuthoringState,
    execution: &AuthoringBindings,
) -> Result<QueryPage, Rejected> {
    let Value::Object(object) = args else {
        return Err(malformed(
            "Pass an object to the actor.create-admission query",
            None,
        ));
    };
    let mut fields = object.into_map();
    let actor_type = match fields.remove("actor_type") {
        Some(Value::String(actor_type)) if !actor_type.is_empty() => actor_type,
        Some(_) => {
            return Err(malformed(
                "actor_type in actor.create-admission must be a nonempty String",
                Some(Value::String("actor_type".to_owned())),
            ));
        }
        None => {
            return Err(malformed(
                "actor.create-admission has no actor_type",
                Some(Value::String("actor_type".to_owned())),
            ));
        }
    };
    let config = match fields.remove("config") {
        Some(config) => config,
        None => {
            return Err(malformed(
                "actor.create-admission has no config",
                Some(Value::String("config".to_owned())),
            ));
        }
    };
    let authored_actor = match fields.remove("authored_actor") {
        Some(Value::Null) | None => None,
        Some(value) => Some(decode_boundary_actor_key(value).map_err(|error| {
            malformed(
                format!("actor.create-admission authored_actor: {error}"),
                Some(Value::String("authored_actor".to_owned())),
            )
        })?),
    };
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(malformed(
            format!(
                "unknown field {} in actor.create-admission",
                Quoted(&unknown)
            ),
            Some(Value::String(unknown)),
        ));
    }

    let Some(kind) = ActorType::from_str(&actor_type) else {
        return Err(unresolved(
            format!("no registered actor type {}", Quoted(&actor_type)),
            Some("Refresh the daemon's actor catalog."),
            Some(Value::String(actor_type)),
        ));
    };
    let registration = registration(kind);
    if !matches!(registration.scope(), RegistrationScope::Published) {
        return Err(unresolved(
            format!(
                "actor type {} is not published in the product catalog",
                Quoted(&actor_type)
            ),
            Some("Choose a published actor type from the catalog."),
            Some(Value::String(actor_type)),
        ));
    }
    if engine::authoring_assembly::fold::binds_template(kind, &config) {
        return template_create_page(kind, config, authored_actor, authoring, execution);
    }
    if let Some(reason) = structural_create_requirement(kind) {
        return Err(unresolved(
            reason,
            Some("Declare the container and its scope together."),
            Some(Value::String(actor_type)),
        ));
    }

    let actor_name = authored_actor
        .as_ref()
        .map_or_else(|| "<not yet named>".to_owned(), ToString::to_string);
    let identity = authored_actor
        .as_ref()
        .map(|actor| (actor, authoring.current().actor_generation(actor)));
    let admission = admit_registered_create_with_references(kind, &config, &[], identity);
    let admitted = match admission {
        Ok(admitted) => admitted,
        Err(RegisteredCreateAdmissionError::Config(
            CreateInputAdmissionError::MissingMandatory(paths),
        )) => {
            return CreateAdmission::Missing(paths).page(kind, authored_actor.as_ref());
        }
        Err(error) => return Err(admission_rejection(error, &actor_name, &config)),
    };
    execution
        .admit_actor_config(
            &actor_name,
            admitted.folded_config(),
            &circular_actors::ResolvedInletShapes::default(),
            &[],
        )
        .map_err(|error| assembly_rejection(error, Partition::Query))?;
    admitted_create_page(admitted)
}

fn template_create_page(
    kind: ActorType,
    config: Value,
    authored_actor: Option<circular_protocol::declaration_payload::PlanActorKey>,
    authoring: &AuthoringState,
    execution: &AuthoringBindings,
) -> Result<QueryPage, Rejected> {
    use circular_protocol::declaration_payload::ActorDeclaration;
    let actor = authored_actor.as_ref().ok_or_else(|| {
        unresolved(
            "template container admission requires authored_actor",
            None,
            None,
        )
    })?;
    let mut candidate = authoring.current().clone();
    candidate
        .apply(&ContentVerb::UpsertActor {
            actor: actor.clone(),
            declaration: ActorDeclaration {
                config_refs: Vec::new(),
                actor_type: kind.as_str().into(),
                config: config.clone(),
            },
        })
        .map_err(|error| config_rejected(&actor.to_string(), &config, error))?;
    let plan = candidate
        .assemble()
        .map_err(|error| config_rejected(&actor.to_string(), &config, error))?;
    let mut container_scope = actor.scope.clone();
    container_scope.push(circular_protocol::declaration_payload::ScopeSegment::Child(
        actor.local.as_str().to_owned(),
    ));
    if let Some(refused) = plan
        .refused()
        .values()
        .find(|refused| refused.key() == actor || refused.key().scope.starts_with(&container_scope))
    {
        return Err(config_rejected(
            &actor.to_string(),
            &config,
            refused.rejection().clone(),
        ));
    }
    let graph = crate::run_graph::flatten(&plan);
    let ports = crate::ResolvedRevisionPorts::resolve(
        &plan,
        graph.as_ref(),
        crate::actor_registry::RegistryProfile::Published,
    )
    .map_err(|error| {
        assembly_rejection(
            crate::authoring_assembly::rejection::FoldRejection::Registry(Box::new(error)),
            Partition::Query,
        )
    })?;
    admit_live_plan(authoring, &plan, &ports, execution)
        .map_err(|error| assembly_rejection(error, Partition::Query))?;
    let ports = candidate
        .actor_ports(&actor.scope)
        .map_err(|error| config_rejected(&actor.to_string(), &config, error))?
        .into_iter()
        .find(|fact| fact.actor == *actor)
        .ok_or_else(|| unresolved("template interface is unavailable", None, None))?;
    let port_rows = |facts: &[AuthoringPortFact]| {
        facts
            .iter()
            .map(|port| {
                port_value(
                    &port.id,
                    port.primary,
                    port.injectable,
                    port.label.as_deref(),
                )
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| unresolved(error, None, None))
    };
    let in_ports = port_rows(&ports.in_ports)?;
    let out_ports = port_rows(&ports.out_ports)?;
    CreateAdmission::Accepted {
        config,
        in_ports,
        out_ports,
    }
    .page(kind, Some(actor))
}

/// Admit an edited configuration for one exact existing authored actor and
/// prove the complete current graph still assembles with the resulting ports.
///
/// This query is read-only. The accepted item is a configure-specific receipt,
/// not a create template; mutation still requires a separately CAS-fenced
/// `UpsertActor` edit.
pub(crate) fn configuration_admission_page(
    args: Value,
    authoring: &AuthoringState,
    execution: &AuthoringBindings,
) -> Result<QueryPage, Rejected> {
    let Value::Object(object) = args else {
        return Err(malformed(
            "Pass an object to the actor.configure-admission query",
            None,
        ));
    };
    let mut fields = object.into_map();
    let config = fields.remove("config").ok_or_else(|| {
        malformed(
            "actor.configure-admission has no config",
            Some(Value::String("config".to_owned())),
        )
    })?;
    let expected_revision = fields.remove("expected_revision").ok_or_else(|| {
        malformed(
            "actor.configure-admission has no expected_revision",
            Some(Value::String("expected_revision".to_owned())),
        )
    })?;
    let actor = fields
        .remove("actor")
        .ok_or_else(|| {
            malformed(
                "actor.configure-admission has no actor",
                Some(Value::String("actor".to_owned())),
            )
        })
        .and_then(|value| {
            decode_boundary_actor_key(value).map_err(|error| {
                malformed(
                    format!("actor.configure-admission actor: {error}"),
                    Some(Value::String("actor".to_owned())),
                )
            })
        })?;
    let scope = fields
        .remove("scope")
        .ok_or_else(|| {
            malformed(
                "actor.configure-admission has no scope",
                Some(Value::String("scope".to_owned())),
            )
        })
        .and_then(|value| {
            decode_scope_identity(value).map_err(|error| {
                malformed(
                    format!("actor.configure-admission scope: {error}"),
                    Some(Value::String("scope".to_owned())),
                )
            })
        })?;
    if let Some((unknown, _)) = fields.into_iter().next() {
        return Err(malformed(
            format!(
                "unknown field {} in actor.configure-admission",
                Quoted(&unknown)
            ),
            Some(Value::String(unknown)),
        ));
    }
    if !actor.scope.starts_with(&scope) {
        return Err(unresolved(
            "actor.configure-admission target lies outside the requested authoring scope",
            Some("Refresh the authoring snapshot and the selected actor."),
            encode_boundary_actor_key(&actor).ok(),
        ));
    }
    let snapshot = authoring.snapshot(scope.clone()).map_err(|rejection| {
        unresolved(
            rejection.to_string(),
            Some("Wait for a committed authoring snapshot before editing configuration."),
            Some(Value::String("scope".to_owned())),
        )
    })?;
    let current_revision = current_revision_value(snapshot.authoring_revision.as_deref());
    if expected_revision != current_revision {
        return Err(unresolved(
            "actor.configure-admission authoring revision is stale",
            Some("Refresh the authored graph before saving this configuration."),
            Some(Value::String("expected_revision".to_owned())),
        ));
    }

    let (current_key, current_declaration) = authoring
        .current()
        .tables()
        .actors()
        .iter()
        .find(|(key, _)| key == &actor)
        .ok_or_else(|| {
            unresolved(
                format!("authored actor `{actor}` does not exist in this snapshot"),
                Some("Refresh the current selection."),
                encode_boundary_actor_key(&actor).ok(),
            )
        })?;
    let Some(kind) = ActorType::from_str(&current_declaration.actor_type) else {
        return Err(unresolved(
            format!(
                "authored actor `{actor}` has unknown type {}",
                Quoted(&current_declaration.actor_type)
            ),
            Some("Refresh the daemon's actor registry."),
            encode_boundary_actor_key(&actor).ok(),
        ));
    };
    let registration = registration(kind);
    if !matches!(registration.scope(), RegistrationScope::Published) {
        return Err(unresolved(
            format!(
                "actor type {} is not published for configuration",
                Quoted(&current_declaration.actor_type)
            ),
            None,
            encode_boundary_actor_key(&actor).ok(),
        ));
    }
    if registration.spec().config().is_empty() {
        return Err(unresolved(
            format!(
                "authored actor type {} has no configurable fields",
                Quoted(&current_declaration.actor_type)
            ),
            None,
            encode_boundary_actor_key(&actor).ok(),
        ));
    }

    let admitted = admit_registered_create_with_references(
        kind,
        &config,
        &circular_actors::config_reference_paths(&current_declaration.config_refs),
        Some((
            current_key,
            authoring.current().actor_generation(current_key),
        )),
    )
    .map_err(|error| admission_rejection(error, &current_key.to_string(), &config))?;
    if admitted.actor_type() != kind || admitted.authored_actor() != Some(current_key) {
        return Err(unresolved(
            "registry configuration admission changed the authored actor identity or type",
            Some("Refresh the daemon's registry and try again."),
            encode_boundary_actor_key(&actor).ok(),
        ));
    }

    let mut candidate = authoring.current().clone();
    candidate
        .apply(&ContentVerb::UpsertActor {
            actor: current_key.clone(),
            declaration: circular_protocol::declaration_payload::ActorDeclaration {
                config_refs: current_declaration.config_refs.clone(),
                actor_type: current_declaration.actor_type.clone(),
                config: admitted.config().clone(),
            },
        })
        .map_err(|error| {
            config_rejected(
                &actor.to_string(),
                &config,
                format!("configured authored graph is invalid: {error}"),
            )
        })?;
    let plan = candidate.assemble().map_err(|error| {
        config_rejected(
            &actor.to_string(),
            &config,
            format!("configured authored graph is invalid: {error}"),
        )
    })?;
    let graph = crate::run_graph::flatten(&plan);
    let ports = crate::ResolvedRevisionPorts::resolve(
        &plan,
        graph.as_ref(),
        crate::actor_registry::RegistryProfile::Published,
    )
    .map_err(|error| {
        assembly_rejection(
            crate::authoring_assembly::rejection::FoldRejection::Registry(Box::new(error)),
            Partition::Query,
        )
    })?;
    admit_live_plan(authoring, &plan, &ports, execution)
        .map_err(|error| assembly_rejection(error, Partition::Query))?;
    let (_, admitted_config, admitted_ports, _) = admitted.into_parts();

    admitted_configuration_page(
        current_key,
        kind,
        admitted_config,
        admitted_ports,
        current_revision,
    )
}

fn admitted_configuration_page(
    actor: &circular_protocol::declaration_payload::PlanActorKey,
    actor_type: ActorType,
    config: Value,
    ports: circular_actors::PortSet,
    admitted_revision: Value,
) -> Result<QueryPage, Rejected> {
    let (in_ports, out_ports) = admitted_ports(&ports, boundary_port_label(actor_type, &config))?;
    let actor_value = encode_boundary_actor_key(actor)
        .map_err(|error| unresolved(format!("configured actor identity: {error}"), None, None))?;
    let item = Value::object([
        ("admitted_revision", admitted_revision),
        ("config", config),
        ("in_ports", Value::Array(in_ports)),
        ("actor", actor_value.clone()),
        ("actor_type", Value::String(actor_type.as_str().to_owned())),
        ("out_ports", Value::Array(out_ports)),
    ])
    .map_err(|error| unresolved(format!("actor configuration item: {error}"), None, None))?;
    Ok(QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor: actor_value,
        items: vec![item],
        terminal: Terminal::Complete,
    })
}

fn admitted_create_page(admitted: AdmittedActorCreate) -> Result<QueryPage, Rejected> {
    let (actor_type, config, ports, authored_actor) = admitted.into_parts();
    let (in_ports, out_ports) = admitted_ports(&ports, boundary_port_label(actor_type, &config))?;
    CreateAdmission::Accepted {
        config,
        in_ports,
        out_ports,
    }
    .page(actor_type, authored_actor.as_ref())
}

circular_core::closed_table! {
    pub(crate) enum CreateAdmissionArm: i64 {
        Accepted = 1,
        Missing = 2,
    }
}

enum CreateAdmission {
    Accepted {
        config: Value,
        in_ports: Vec<Value>,
        out_ports: Vec<Value>,
    },
    Missing(MissingPaths),
}

impl CreateAdmission {
    fn page(self, kind: ActorType, actor: Option<&PlanActorKey>) -> Result<QueryPage, Rejected> {
        let actor = actor
            .map(encode_boundary_actor_key)
            .transpose()
            .map_err(|error| unresolved(format!("actor create identity: {error}"), None, None))?
            .unwrap_or(Value::Null);
        let mut fields = vec![
            ("actor_type", Value::string(kind.as_str())),
            ("authored_actor", actor),
        ];
        let arm = match self {
            Self::Accepted {
                config,
                in_ports,
                out_ports,
            } => {
                fields.extend([
                    ("config", config),
                    ("in_ports", Value::Array(in_ports)),
                    ("out_ports", Value::Array(out_ports)),
                ]);
                CreateAdmissionArm::Accepted
            }
            Self::Missing(paths) => {
                let missing = std::iter::once(&paths.first)
                    .chain(&paths.rest)
                    .map(config_path_value)
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| unresolved(error, None, None))?;
                fields.push(("missing", Value::Array(missing)));
                CreateAdmissionArm::Missing
            }
        };
        let item = Value::object(fields).map_err(|error| {
            unresolved(format!("actor create admission item: {error}"), None, None)
        })?;
        Ok(QueryPage {
            cut: None,
            folded_from: None,
            reached: None,
            anchor: Value::string(kind.as_str()),
            items: vec![Value::array([Value::Int(arm.tag()), item])],
            terminal: Terminal::Complete,
        })
    }
}

fn admitted_ports(
    ports: &circular_actors::PortSet,
    label: Option<&str>,
) -> Result<(Vec<Value>, Vec<Value>), Rejected> {
    let in_ports = ports
        .inlets()
        .iter()
        .map(|port| port_value(port.id().as_str(), port.primary(), port.injectable(), label))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|message| unresolved(message, None, None))?;
    let out_ports = ports
        .outlets()
        .iter()
        .map(|port| port_value(port.id().as_str(), port.primary(), false, label))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|message| unresolved(message, None, None))?;
    Ok((in_ports, out_ports))
}

fn config_rejected(actor: &str, config: &Value, reason: impl std::fmt::Display) -> Rejected {
    RejectionReason::Malformed
        .reject(
            Partition::Query,
            circular_actors::config::config_rejection(actor, "config", Some(config), reason),
        )
        .hint("Fix the configuration and submit it again.".to_owned())
}

fn admission_rejection(
    error: RegisteredCreateAdmissionError,
    actor: &str,
    config: &Value,
) -> Rejected {
    match error {
        RegisteredCreateAdmissionError::Config(error) => {
            let at = config_admission_at(&error);
            Rejected {
                at,
                ..RejectionReason::Malformed
                    .reject(Partition::Query, error.rejection_message(actor, config))
                    .hint("Fix the configuration at the reported location and submit it again.")
            }
        }
        RegisteredCreateAdmissionError::Unavailable(error) => unresolved(
            error.to_string(),
            Some("Choose an actor type with an actor.create-inputs state of Authoring."),
            None,
        ),
        RegisteredCreateAdmissionError::Ports(error) => RejectionReason::Malformed
            .reject(
                Partition::Query,
                circular_actors::config::config_rejection(actor, "config", Some(config), error),
            )
            .hint("Fix the configuration and submit it again.".to_owned()),
        RegisteredCreateAdmissionError::BoundaryIdentityRequired => unresolved(
            "creating a boundary actor requires the exact identity of the actor to be declared",
            Some(
                "Use the current authoring snapshot to specify the exact identity of the actor to be declared.",
            ),
            Some(Value::String("authored_actor".to_owned())),
        ),
        RegisteredCreateAdmissionError::BoundaryIdentity(error) => unresolved(
            error.to_string(),
            Some(
                "Refresh the authoring snapshot and derive a new identity for the actor to be declared.",
            ),
            Some(Value::String("authored_actor".to_owned())),
        ),
    }
}

fn malformed(message: impl Into<String>, at: Option<Value>) -> Rejected {
    Rejected {
        hint: None,
        at: at,
        ..RejectionReason::Malformed.reject(Partition::Query, message.into())
    }
}

fn unresolved(message: impl Into<String>, hint: Option<&str>, at: Option<Value>) -> Rejected {
    Rejected {
        hint: hint.map(str::to_owned),
        at: at,
        ..RejectionReason::Unresolved.reject(Partition::Query, message.into())
    }
}

pub(crate) fn catalog_anchor() -> Value {
    Value::Array(
        ActorType::ALL
            .into_iter()
            .filter(|actor_type| {
                matches!(
                    registration(*actor_type).scope(),
                    RegistrationScope::Published
                )
            })
            .map(|actor_type| Value::String(actor_type.as_str().to_owned()))
            .collect(),
    )
}

pub(crate) fn catalog_items(harnesses: &HarnessRegistry) -> Result<Vec<Value>, String> {
    ActorType::ALL
        .into_iter()
        .filter(|actor_type| {
            matches!(
                registration(*actor_type).scope(),
                RegistrationScope::Published
            )
        })
        .map(|actor_type| catalog_item(actor_type, harnesses))
        .collect()
}

pub(crate) fn create_input_anchor() -> Value {
    catalog_anchor()
}

/// Lossless create-input facts for every published registration.
pub(crate) fn create_input_items(harnesses: &HarnessRegistry) -> Result<Vec<Value>, String> {
    ActorType::ALL
        .into_iter()
        .filter(|actor_type| {
            matches!(
                registration(*actor_type).scope(),
                RegistrationScope::Published
            )
        })
        .map(|actor_type| create_input_item(actor_type, harnesses))
        .collect()
}

fn create_input_item(actor_type: ActorType, harnesses: &HarnessRegistry) -> Result<Value, String> {
    Value::object([
        ("actor_type", Value::String(actor_type.as_str().to_owned())),
        ("state", create_input_state(actor_type, harnesses)?),
    ])
    .map_err(|error| format!("actor create-input item: {error}"))
}

circular_core::closed_table! {
    pub(crate) enum CreateInputState: i64 {
        NotRequired = 1,
        Authoring = 2,
    }
}

fn create_input_state(actor_type: ActorType, harnesses: &HarnessRegistry) -> Result<Value, String> {
    if registration(actor_type).spec().config().is_empty() {
        return Ok(Value::Int(CreateInputState::NotRequired.tag()));
    }
    let schema = registered_create_inputs(actor_type).map_err(|error| error.to_string())?;
    let draft = registered_create_draft(actor_type).map_err(|error| error.to_string())?;
    Ok(Value::array([
        Value::Int(CreateInputState::Authoring.tag()),
        create_input_schema_value(actor_type, schema, harnesses)?,
        draft.config().clone(),
        Value::Array(
            draft
                .missing()
                .iter()
                .map(config_path_value)
                .collect::<Result<Vec<_>, _>>()?,
        ),
    ]))
}

fn create_input_schema_value(
    actor_type: ActorType,
    schema: circular_actors::CreateInputSchema<'_>,
    harnesses: &HarnessRegistry,
) -> Result<Value, String> {
    let mut slots = schema
        .slots()
        .map(|(path, slot)| {
            Ok((
                path.clone(),
                create_input_slot_value(path, slot, harnesses)?,
            ))
        })
        .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
    let policy_inputs = circular_actors::capability_config::create_inputs(actor_type);
    if !policy_inputs.is_empty() {
        let path =
            circular_actors::ConfigPath::root().join_key(circular_actors::capability_config::FIELD);
        let slot = slots
            .get_mut(&path)
            .ok_or("declared capabilities have no config slot")?;
        let policies = policy_inputs
            .into_iter()
            .map(|(name, inputs)| {
                let inputs = inputs
                    .iter()
                    .map(|(path, slot)| create_input_slot_value(path, slot, harnesses))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((name, Value::Array(inputs)))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut fields = slot
            .as_object()
            .expect("projected slot is an object")
            .clone()
            .into_map();
        fields.insert(
            "policies".into(),
            Value::object(policies).map_err(|e| format!("policy inputs: {e}"))?,
        );
        *slot = Value::object(fields).map_err(|e| format!("capability slot: {e}"))?;
    }
    let relations = schema
        .relations()
        .iter()
        .map(|relation| match relation {
            CreateInputRelation::UniqueObjectValues { at } => Ok(Value::array([
                Value::Int(CreateInputRelationArm::UniqueObjectValues.tag()),
                config_path_value(at)?,
            ])),
            CreateInputRelation::ForbiddenWhenPresent { at, present } => Ok(Value::array([
                Value::Int(CreateInputRelationArm::ForbiddenWhenPresent.tag()),
                config_path_value(at)?,
                config_path_value(present)?,
            ])),
            CreateInputRelation::RequiresValue { at, other, value } => Ok(Value::array([
                Value::Int(CreateInputRelationArm::RequiresValue.tag()),
                config_path_value(at)?,
                config_path_value(other)?,
                Value::string(*value),
            ])),
            CreateInputRelation::StartsWhen { at, when } => {
                let start = schema
                    .slots()
                    .find(|(path, _)| *path == at)
                    .and_then(|(_, slot)| slot.start())
                    .ok_or_else(|| {
                        format!("create-input start relation target {at} has no starting value")
                    })?;
                let values = match schema
                    .slots()
                    .find(|(path, _)| *path == when)
                    .and_then(|(_, slot)| slot.space().constraint())
                {
                    Some(ConfigConstraint::CanonicalText(TextDomain::AgentHarnessName)) => {
                        let transport = start
                            .as_str()
                            .and_then(circular_actors::agent_actor::AgentTransport::from_str)
                            .ok_or_else(|| {
                                format!(
                                    "create-input start relation at {at} needs a recognized agent transport string"
                                )
                            })?;
                        harnesses.accepted_agent_harnesses()
                            .filter(|h| engine::harness_adapter::declared_transport(Some(h), None) == transport)
                            .map(|h| h.name())
                            .collect::<std::collections::BTreeSet<_>>()
                            .into_iter()
                            .map(|name| Value::String(name.to_owned()))
                            .collect()
                    }
                    _ => {
                        return Err(format!(
                            "create-input start relation condition {when} has no supported deployment value domain"
                        ));
                    }
                };
                let projected = slots.get_mut(at).ok_or_else(|| {
                    format!("create-input start relation target {at} has no projected slot")
                })?;
                let mut fields = projected
                    .as_object()
                    .ok_or_else(|| {
                        format!("create-input start relation target {at} is not a slot object")
                    })?
                    .clone()
                    .into_map();
                fields.remove("start");
                *projected = Value::object(fields)
                    .map_err(|error| format!("create-input start relation slot at {at}: {error}"))?;
                Ok(Value::array([
                    Value::Int(CreateInputRelationArm::StartsWhen.tag()),
                    config_path_value(at)?,
                    start.clone(),
                    config_path_value(when)?,
                    Value::Array(values),
                ]))
            }
        })
        .collect::<Result<Vec<_>, String>>()?;
    Value::object([
        ("relations", Value::Array(relations)),
        ("slots", Value::Array(slots.into_values().collect())),
    ])
    .map_err(|error| format!("actor create-input schema: {error}"))
}

pub(crate) fn create_input_slot_value(
    path: &circular_actors::ConfigPath,
    slot: &ConfigSlot,
    harnesses: &HarnessRegistry,
) -> Result<Value, String> {
    let requirement = match slot.required() {
        Required::Mandatory => Value::array([Value::Int(RequiredArm::Mandatory.tag())]),
        Required::Optional { default } => {
            Value::array([Value::Int(RequiredArm::Optional.tag()), default.clone()])
        }
        Required::Omittable { absent } => Value::array([
            Value::Int(RequiredArm::Omittable.tag()),
            match absent {
                Some(flow) => encode_port_flow(&port_flow(flow))
                    .map_err(|error| format!("create-input omittable Flow: {error}"))?,
                None => Value::Null,
            },
        ]),
    };
    let snippet = match slot.snippet() {
        None => Value::Null,
        Some(snippet) => Value::object([
            (
                "inlets",
                Value::Array(
                    snippet
                        .inlets()
                        .iter()
                        .map(|inlet| Value::String(inlet.as_str().to_owned()))
                        .collect(),
                ),
            ),
            ("mode", Value::String(snippet.mode().as_str().to_owned())),
        ])
        .map_err(|error| format!("actor create-input snippet: {error}"))?,
    };
    Value::object(
        [
            (
                "constraint",
                constraint_value(slot.space().constraint(), harnesses)?,
            ),
            (
                "label",
                slot.label.clone().map_or(Value::Null, Value::String),
            ),
            (
                "description",
                slot.description.clone().map_or(Value::Null, Value::String),
            ),
            (
                "group",
                slot.group.clone().map_or(Value::Null, Value::String),
            ),
            ("path", config_path_value(path)?),
            ("requirement", requirement),
            ("shape", shape_value(slot.space().shape())?),
            ("snippet", snippet),
        ]
        .into_iter()
        .chain(slot.start().map(|start| ("start", start.clone()))),
    )
    .map_err(|error| format!("actor create-input slot: {error}"))
}

fn shape_value(shape: &circular_actors::Shape) -> Result<Value, String> {
    let shape = PortShape::from_core(&circular_actors::types::to_unnamed_shape(shape));
    encode_port_shape(&shape).map_err(|error| format!("port shape projection: {error}"))
}

fn constraint_value(
    constraint: Option<&ConfigConstraint>,
    harnesses: &HarnessRegistry,
) -> Result<Value, String> {
    let Some(constraint) = constraint else {
        return Ok(Value::Null);
    };
    Ok(match constraint {
        ConfigConstraint::Interval(domain) => Value::array([
            Value::Int(ConfigConstraintArm::Interval.tag()),
            Value::string(domain.as_str()),
        ]),
        ConfigConstraint::IntervalList(domain) => Value::array([
            Value::Int(ConfigConstraintArm::IntervalList.tag()),
            Value::string(domain.as_str()),
        ]),
        ConfigConstraint::IntegerCount(count) => Value::array([
            Value::Int(ConfigConstraintArm::IntegerCount.tag()),
            Value::Int(match count.minimum() {
                IntegerMinimum::Zero => 0,
                IntegerMinimum::One => 1,
            }),
            count
                .maximum()
                .map_or(Value::Null, |maximum| Value::Int(maximum.get())),
        ]),
        ConfigConstraint::FiniteNumber => {
            Value::array([Value::Int(ConfigConstraintArm::FiniteNumber.tag())])
        }
        ConfigConstraint::ClosedUnitInterval => {
            Value::array([Value::Int(ConfigConstraintArm::ClosedUnitInterval.tag())])
        }
        ConfigConstraint::ClosedTags(tags) => closed_tags_value(tags),
        ConfigConstraint::CanonicalText(domain) => text_domain_value(*domain, harnesses)?,
        ConfigConstraint::CanonicalTypeExpr => {
            Value::array([Value::Int(ConfigConstraintArm::CanonicalTypeExpr.tag())])
        }
        ConfigConstraint::ExactPayloadPath => {
            Value::array([Value::Int(ConfigConstraintArm::ExactPayloadPath.tag())])
        }
        ConfigConstraint::CanonicalBaseStream => {
            Value::array([Value::Int(ConfigConstraintArm::CanonicalBaseStream.tag())])
        }
    })
}

fn closed_tags_value(tags: &ClosedTags) -> Value {
    Value::array([
        Value::Int(ConfigConstraintArm::ClosedTags.tag()),
        Value::Array(
            tags.iter()
                .map(|member| Value::String(member.to_owned()))
                .collect(),
        ),
    ])
}

/// A canonical text domain as the catalog publishes it.
///
/// Harness names come from the unified declaration registry and use ClosedTags (5).
/// Binding availability is an execution wait, not a second name domain.
/// Terminal names are open text with the known tty value (11); other domains use their name (6).
fn text_domain_value(domain: TextDomain, harnesses: &HarnessRegistry) -> Result<Value, String> {
    match domain {
        TextDomain::AgentHarnessName => {
            let declared = harnesses.accepted_agent_harnesses().map(|h| h.name());
            let tags = ClosedTags::try_from_members(declared).map_err(|error| {
                format!("declared adapter names for {}: {error}", domain.noun())
            })?;
            Ok(closed_tags_value(&tags))
        }
        TextDomain::AgentTerminalName => Ok(Value::array([
            Value::Int(ConfigConstraintArm::TextWithSuggestions.tag()),
            Value::array([Value::string(circular_runtime::AgentTerminalName::TTY)]),
        ])),
        _ => domain
            .catalog_name()
            .map(text_domain_name)
            .ok_or_else(|| format!("text domain {} has no catalog name", domain.noun())),
    }
}

fn text_domain_name(name: &str) -> Value {
    Value::array([
        Value::Int(ConfigConstraintArm::CanonicalText.tag()),
        Value::String(name.to_owned()),
    ])
}

pub(crate) fn authoring_port_items(
    facts: Vec<AuthoringActorPortFact>,
) -> Result<Vec<Value>, String> {
    let items = facts
        .into_iter()
        .map(|fact| {
            let actor = Value::object([
                ("local", Value::String(fact.actor.local.as_str().to_owned())),
                ("scope", scope_identity_value(&fact.actor.scope)),
            ])
            .map_err(|error| format!("authoring actor port identity: {error}"))?;
            Value::object([
                ("in_ports", authoring_ports_value(fact.in_ports)?),
                ("actor", Value::array([Value::Int(1), actor])),
                ("out_ports", authoring_ports_value(fact.out_ports)?),
            ])
            .map_err(|error| format!("authoring actor port item: {error}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut encoded_items = items
        .into_iter()
        .map(|item| {
            let encoded = encode(&item, Ceilings::for_boundary(Boundary::Wire))
                .map_err(|error| format!("projected port item does not encode: {error}"))?;
            Ok((encoded, item))
        })
        .collect::<Result<Vec<_>, String>>()?;
    encoded_items.sort_by(|(left, _), (right, _)| left.cmp(right));
    Ok(encoded_items.into_iter().map(|(_, item)| item).collect())
}

pub(crate) fn authoring_template_port_items(
    candidate: &engine::authoring_assembly::fold::EditCandidate,
) -> Result<Vec<Value>, String> {
    use circular_protocol::scope_identity::{AddressRef, plan_actor_key_value};

    let sorted = |items: Vec<Value>| -> Result<Vec<Value>, String> {
        let mut keyed = Vec::with_capacity(items.len());
        for item in items {
            let bytes = encode(&item, Ceilings::for_boundary(Boundary::Wire))
                .map_err(|error| format!("template port item does not encode: {error}"))?;
            keyed.push((bytes, item));
        }
        keyed.sort_by(|(left, _), (right, _)| left.cmp(right));
        Ok(keyed.into_iter().map(|(_, item)| item).collect())
    };
    let mut items = Vec::new();
    for (name, result) in candidate.template_ports() {
        let field = match result {
            Ok(facts) => {
                let mut rows = Vec::with_capacity(facts.len());
                for fact in facts {
                    let actor =
                        AddressRef::Relative(fact.actor).to_value_with(plan_actor_key_value);
                    let row = Value::object([
                        ("actor", actor),
                        ("in_ports", authoring_ports_value(fact.in_ports)?),
                        ("out_ports", authoring_ports_value(fact.out_ports)?),
                    ])
                    .map_err(|error| format!("template actor port item: {error}"))?;
                    rows.push(row);
                }
                ("ports", Value::Array(sorted(rows)?))
            }
            Err(error) => {
                let rejected = assembly_rejection(error, Partition::Query);
                let value = Rejected {
                    at: None,
                    hint: None,
                    ..rejected
                };
                ("rejected", value.to_value())
            }
        };
        let item = Value::object([("template", Value::string(name)), field])
            .map_err(|error| format!("template port item: {error}"))?;
        items.push(item);
    }
    sorted(items)
}

fn authoring_ports_value(ports: Vec<AuthoringPortFact>) -> Result<Value, String> {
    let ports = ports
        .into_iter()
        .map(|port| {
            let AuthoringPortFlowFact::Known(flow) = port.flow;
            let flow = Value::array([
                Value::Int(1),
                encode_port_flow(&port_flow(&flow))
                    .map_err(|error| format!("authoring port Flow: {error}"))?,
            ]);
            let label = port.label.map_or(Value::Null, Value::String);
            let mut fields = vec![
                ("flow", flow),
                ("id", Value::String(port.id)),
                ("label", label),
                ("primary", Value::Bool(port.primary)),
            ];
            if let Some(label) = port.display_label {
                fields.push(("display_label", Value::String(label)));
            }
            if port.injectable {
                fields.push(("injectable", Value::Bool(true)));
            }
            Value::object(fields).map_err(|error| format!("authoring port fact: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Value::Array(ports))
}

fn port_flow(flow: &circular_actors::Flow) -> PortFlow {
    let shape = |shape: &circular_actors::Shape| {
        PortShape::from_core(&circular_actors::types::to_unnamed_shape(shape))
    };
    match flow {
        circular_actors::Flow::Stream(item) => PortFlow::Stream(shape(item)),
        circular_actors::Flow::Signal { item, rate } => PortFlow::Signal {
            item: shape(item),
            rate: match rate {
                RateExpr::Period(period) => PortRate::Period(*period),
                RateExpr::RateVar(name) => PortRate::Variable(name.as_str().to_owned()),
            },
        },
    }
}

fn structural_create_requirement(actor_type: ActorType) -> Option<&'static str> {
    (actor_type == ActorType::PipelineActor)
        .then_some("declare a pipeline_actor together with its scope")
}

fn catalog_item(actor_type: ActorType, harnesses: &HarnessRegistry) -> Result<Value, String> {
    let row = registration(actor_type);
    let spec = row.spec();
    let config_typed_boundary = spec
        .boundary()
        .is_some_and(|boundary| !matches!(boundary.ty(), circular_actors::TypeRule::Fixed(_)));
    let static_ports = spec.ports().dynamic().is_empty()
        && spec.ports().branches().is_empty()
        && !config_typed_boundary;
    let port_reason = (!static_ports).then_some(DYNAMIC_PORT_STOP_LINE);
    let unavailable_reason = structural_create_requirement(actor_type).or(port_reason);
    let fixed = spec.ports().fixed();
    let in_ports = fixed
        .inlets()
        .iter()
        .map(|port| port_value(port.id().as_str(), port.primary(), port.injectable(), None))
        .collect::<Result<Vec<_>, _>>()?;
    let out_ports = spec
        .ports()
        .catalog_outlets(spec.config())
        .into_iter()
        .map(|(id, primary)| port_value(id.as_str(), primary, false, None))
        .collect::<Result<Vec<_>, _>>()?;
    let mut fields = vec![
        ("actor_type", Value::String(actor_type.as_str().to_owned())),
        (
            "label",
            Value::String(spec.display().label().as_str().to_owned()),
        ),
        (
            "description",
            Value::String(spec.display().description().as_str().to_owned()),
        ),
        (
            "presentation_role",
            presentation_role_value(row.presentation()),
        ),
        ("source", Value::Bool(spec.is_source())),
        (
            "view_config",
            spec.view_config().cloned().unwrap_or(Value::Null),
        ),
        ("config_schema", create_input_state(actor_type, harnesses)?),
        ("creatable", Value::Bool(unavailable_reason.is_none())),
        ("template_config", Value::Null),
        ("in_ports", Value::Array(in_ports)),
        ("out_ports", Value::Array(out_ports)),
        (
            "ports_unavailable_reason",
            port_reason.map_or(Value::Null, Value::string),
        ),
        (
            "unavailable_reason",
            unavailable_reason.map_or(Value::Null, Value::string),
        ),
    ];
    if spec.is_writable_boundary() {
        fields.push(("writable_boundary", Value::Bool(true)));
    }
    Value::object(fields).map_err(|error| format!("actor catalog item: {error}"))
}

/// Closed value sum for the canonical graph-presentation family.
///
/// 1 = Instrument, 2 = InlineOperation, 3 = SystemBoundary(direction),
/// 4 = Container(cardinality).  The app decoder rejects unknown tags, arity,
/// directions, and cardinalities rather than silently treating them as a body.
fn presentation_role_value(role: GraphPresentationRole) -> Value {
    let mut parts = vec![Value::Int(role.tag())];
    if let Some(argument) = role.argument() {
        parts.push(Value::string(argument));
    }
    Value::array(parts)
}

fn port_value(
    id: &str,
    primary: bool,
    injectable: bool,
    label: Option<&str>,
) -> Result<Value, String> {
    let mut fields = vec![
        ("id", Value::String(id.to_owned())),
        ("primary", Value::Bool(primary)),
    ];
    if let Some(label) = label {
        fields.push(("label", Value::string(label)));
    }
    if injectable {
        fields.push(("injectable", Value::Bool(true)));
    }
    Value::object(fields).map_err(|error| format!("actor catalog port: {error}"))
}

