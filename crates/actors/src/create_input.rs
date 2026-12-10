//! Registry-owned admission for config-bearing actor creation.
//!
//! This layer joins the sealed [`ConfigSchema`](crate::ConfigSchema) subset to
//! the same [`ActorSpec`](crate::ActorSpec) that expands runtime ports.  Clients
//! may display projected metadata and edit a draft, but only this producer can
//! mint an [`AdmittedActorCreate`].

use std::error::Error;
use std::fmt;

use crate::ConfigPath;
use crate::config::{AdmissionPart, overlaps_reference};
use circular_core::{ActorType, Value};
use circular_protocol::boundary_port::{
    BoundaryActorGeneration, BoundaryPortId, BoundaryPortIdError,
};
use circular_protocol::declaration_payload::PlanActorKey;
use circular_runtime::FoldedConfig;

use crate::{
    CreateInputAdmissionError, CreateInputDraft, CreateInputSchema, CreateInputUnavailable,
    PortExpansionError, PortSet, registration,
};

/// Open the registration's draft with its starts, authored defaults, required
/// containers and declared policies. Admission still requires mandatory fields.
pub fn registered_create_draft(
    actor_type: ActorType,
) -> Result<CreateInputDraft, RegisteredCreateAdmissionError> {
    let spec = registration(actor_type).spec();
    let schema = spec
        .config()
        .create_inputs()
        .map_err(RegisteredCreateAdmissionError::Unavailable)?;
    Ok(schema.draft(spec.requires()))
}

/// Complete create-input contract for one registration. An incomplete
/// ConfigSchema remains unavailable with its exact producer stop line.
pub fn registered_create_inputs(
    actor_type: ActorType,
) -> Result<CreateInputSchema<'static>, RegisteredCreateAdmissionError> {
    registration(actor_type)
        .spec()
        .config()
        .create_inputs()
        .map_err(RegisteredCreateAdmissionError::Unavailable)
}

/// Admit config and derive the complete port identity set from the same
/// registration. Dynamic ports are never partially projected from a draft.
pub fn admit_registered_create(
    actor_type: ActorType,
    config: &Value,
) -> Result<AdmittedActorCreate, RegisteredCreateAdmissionError> {
    admit_registered_create_with_references(actor_type, config, &[], None)
}

/// Admit config against one exact prospective authored identity.
///
/// Ordinary registrations preserve the fence for the eventual placement.
/// Pipeline-boundary registrations additionally derive their reserved port id
/// from this key; they cannot be admitted through the identity-free entrypoint.
pub fn admit_registered_create_at(
    actor_type: ActorType,
    config: &Value,
    actor: &PlanActorKey,
    generation: BoundaryActorGeneration,
) -> Result<AdmittedActorCreate, RegisteredCreateAdmissionError> {
    admit_registered_create_with_references(actor_type, config, &[], Some((actor, generation)))
}

/// The registration reads just the destination paths, independent of the source actor identity.
pub fn config_reference_paths<A>(
    references: &[circular_protocol::declaration_payload::ConfigReference<A>],
) -> Vec<ConfigPath> {
    references
        .iter()
        .map(|reference| {
            reference
                .slot
                .segments()
                .iter()
                .fold(ConfigPath::root(), |path, key| path.join_key(key.clone()))
        })
        .collect()
}

/// Commit the known fields and check the literal declaration's prospective ports.
/// Referenced declarations already expand their structural fields in plan assembly.
pub fn admit_registered_config(
    actor_type: ActorType,
    config: &Value,
    references: &[ConfigPath],
    actor: Option<(&PlanActorKey, BoundaryActorGeneration)>,
) -> Result<(FoldedConfig, Option<PortSet>), RegisteredCreateAdmissionError> {
    let folded = admit_registered_part(actor_type, config, references, AdmissionPart::Commit)?;
    let ports = references
        .is_empty()
        .then(|| create_ports(&folded, actor))
        .transpose()?;
    Ok((folded, ports))
}

/// Judge just the facts deferred until the reference values arrived.
pub fn admit_referenced_values(
    folded: &FoldedConfig,
    references: &[ConfigPath],
) -> Result<(), RegisteredCreateAdmissionError> {
    admit_registered_part(
        folded.actor_type(),
        folded.value(),
        references,
        AdmissionPart::Activation,
    )
    .map(drop)
}

fn admit_registered_part(
    actor_type: ActorType,
    config: &Value,
    references: &[ConfigPath],
    part: AdmissionPart,
) -> Result<FoldedConfig, RegisteredCreateAdmissionError> {
    let mut missing = Vec::new();
    let schema = registered_create_inputs(actor_type)?;
    let admitted = schema
        .admit_collecting(config, references, part, &mut missing)
        .map_err(RegisteredCreateAdmissionError::Config)?;
    crate::approval_config::admit_beyond_schema(actor_type, &admitted, references, part)
        .map_err(RegisteredCreateAdmissionError::Config)?;
    if actor_type == ActorType::Agent
        && (part == AdmissionPart::Activation || references.is_empty())
    {
        crate::agent_actor::judge(
            &FoldedConfig::minted(actor_type, admitted.clone()),
            &crate::ResolvedInletShapes::default(),
        )
        .map_err(|error| RegisteredCreateAdmissionError::Config(error.create_rejection()))?;
    }
    if part == AdmissionPart::Commit
        && !overlaps_reference(
            &ConfigPath::root().join_key(crate::capability_config::FIELD),
            references,
        )
    {
        crate::capability_config::validate_collecting(
            actor_type,
            &admitted,
            references,
            &mut missing,
        )
        .map_err(RegisteredCreateAdmissionError::Config)?;
        if actor_type == ActorType::Request {
            let url_path = ConfigPath::root().join_key("url");
            let url_from_reference = overlaps_reference(&url_path, references);
            match crate::capability_config::hosts(&admitted)
                .map_err(RegisteredCreateAdmissionError::Config)?
            {
                Some(declared_hosts) => {
                    if !url_from_reference
                        && let Some(raw_url) = admitted
                            .as_object()
                            .and_then(|root| root.get("url"))
                            .and_then(Value::as_str)
                        && let Ok(parsed_url) = circular_runtime::HttpUrl::try_new(raw_url)
                        && !declared_hosts.allows(parsed_url.host())
                    {
                        return Err(RegisteredCreateAdmissionError::Config(
                            CreateInputAdmissionError::outside_space(url_path),
                        ));
                    }
                }
                None if url_from_reference => {
                    missing.push(crate::capability_config::path(
                        circular_runtime::Capability::HttpFetch,
                        "hosts",
                    ));
                }
                None => {}
            }
        }
    }
    CreateInputAdmissionError::finish_missing(missing)
        .map_err(RegisteredCreateAdmissionError::Config)?;
    Ok(FoldedConfig::minted(actor_type, admitted))
}

/// A creation or configuration query also needs the complete ports for its reply.
pub fn admit_registered_create_with_references(
    actor_type: ActorType,
    config: &Value,
    references: &[ConfigPath],
    actor: Option<(&PlanActorKey, BoundaryActorGeneration)>,
) -> Result<AdmittedActorCreate, RegisteredCreateAdmissionError> {
    let (config, ports) = admit_registered_config(actor_type, config, references, actor)?;
    let ports = match ports {
        Some(ports) => ports,
        None => create_ports(&config, actor)?,
    };
    Ok(AdmittedActorCreate {
        config,
        ports,
        authored_actor: actor.map(|(actor, _)| actor.clone()),
    })
}

fn create_ports(
    config: &FoldedConfig,
    actor: Option<(&PlanActorKey, BoundaryActorGeneration)>,
) -> Result<PortSet, RegisteredCreateAdmissionError> {
    let spec = registration(config.actor_type()).spec();
    match spec.boundary() {
        Some(boundary) => {
            let (actor, generation) =
                actor.ok_or(RegisteredCreateAdmissionError::BoundaryIdentityRequired)?;
            let id = BoundaryPortId::derive(boundary.direction(), actor, generation)
                .map_err(RegisteredCreateAdmissionError::BoundaryIdentity)?;
            spec.expand_ports_at(config, Some(id.into_port_id()))
                .map_err(RegisteredCreateAdmissionError::Ports)
        }
        None => spec
            .expand_ports(config)
            .map_err(RegisteredCreateAdmissionError::Ports),
    }
}

/// Value and complete ports that passed the registration's sealed admission.
#[derive(Clone, Debug, PartialEq)]
pub struct AdmittedActorCreate {
    config: FoldedConfig,
    ports: PortSet,
    authored_actor: Option<PlanActorKey>,
}

impl AdmittedActorCreate {
    #[must_use]
    pub const fn actor_type(&self) -> ActorType {
        self.config.actor_type()
    }

    #[must_use]
    pub const fn config(&self) -> &Value {
        self.config.value()
    }

    /// The same actor-typed value used to derive these ports. Activation still
    /// needs its own grants and resolved inlets; authoring admission does not
    /// prove that those later inputs are valid.
    #[must_use]
    pub const fn folded_config(&self) -> &FoldedConfig {
        &self.config
    }

    #[must_use]
    pub const fn ports(&self) -> &PortSet {
        &self.ports
    }

    #[must_use]
    pub const fn authored_actor(&self) -> Option<&PlanActorKey> {
        self.authored_actor.as_ref()
    }

    #[must_use]
    pub fn into_parts(self) -> (ActorType, Value, PortSet, Option<PlanActorKey>) {
        (
            self.config.actor_type(),
            self.config.into_value(),
            self.ports,
            self.authored_actor,
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RegisteredCreateAdmissionError {
    Unavailable(CreateInputUnavailable),
    Config(CreateInputAdmissionError),
    Ports(PortExpansionError),
    BoundaryIdentityRequired,
    BoundaryIdentity(BoundaryPortIdError),
}

impl fmt::Display for RegisteredCreateAdmissionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(error) => error.fmt(formatter),
            Self::Config(error) => error.fmt(formatter),
            Self::Ports(error) => error.fmt(formatter),
            Self::BoundaryIdentityRequired => formatter.write_str(
                "creating a boundary actor requires the exact identity of the actor to be created",
            ),
            Self::BoundaryIdentity(error) => error.fmt(formatter),
        }
    }
}

impl Error for RegisteredCreateAdmissionError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ConfigPath;

    fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Value {
        Value::object(entries).expect("unique test fields")
    }

    fn with_capabilities(kind: ActorType, config: Value) -> Value {
        let fields = config.as_object().unwrap().clone().into_map();
        let names: &[&str] = match kind {
            ActorType::ToolExecutor => &["FsRead", "FsWrite", "ProcessSpawn"],
            ActorType::File => {
                if fields.get("mode").and_then(Value::as_str) == Some("tail") {
                    &["FsRead"]
                } else {
                    &["FsRead", "FsWrite"]
                }
            }
            ActorType::Request => &["HttpFetch"],
            ActorType::Notify => &["UserNotify"],
            _ => return config,
        };
        let parent = |path: &str| {
            std::path::Path::new(path)
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(|parent| parent.to_string_lossy().into_owned())
        };
        let mut roots = Vec::new();
        if let Some(path) = fields.get("path").and_then(Value::as_str) {
            roots.extend(parent(path));
        }
        if let Some(tools) = fields.get("tools").and_then(Value::as_object) {
            for (_, tool) in tools.iter() {
                if let Some(path) = tool
                    .as_object()
                    .and_then(|tool| tool.get("path"))
                    .and_then(Value::as_str)
                {
                    roots.extend(parent(path));
                }
            }
        }
        roots.sort();
        roots.dedup();
        if roots.is_empty() {
            roots.push(format!("/test-only/{}", kind.as_str()));
        }
        let mut fields = fields;
        fields.insert(
            "capabilities".into(),
            Value::object(names.iter().map(|name| {
                let mut policy = vec![("approval", Value::string("none"))];
                if matches!(*name, "FsRead" | "FsWrite") {
                    policy.push((
                        "roots",
                        Value::array(roots.iter().map(|root| Value::string(root.clone()))),
                    ));
                }
                (*name, object(policy))
            }))
            .unwrap(),
        );
        Value::object(fields).unwrap()
    }

    fn actor_key(local: &str) -> PlanActorKey {
        PlanActorKey {
            scope: Vec::new(),
            local: circular_protocol::declaration_payload::AuthoredLocal::try_new(local)
                .expect("test actor local is authored")
                .into(),
        }
    }

    #[test]
    fn route_relation_and_dynamic_port_naming_are_producer_admitted() {
        let route = admit_registered_create(
            ActorType::Route,
            &object([
                ("at", Value::Array(Vec::new())),
                (
                    "cases",
                    object([
                        ("accepted", Value::String("ok".to_owned())),
                        ("rejected", Value::String("no".to_owned())),
                    ]),
                ),
            ]),
        )
        .expect("route contract");
        let outputs = route
            .ports()
            .outlets()
            .iter()
            .map(|port| port.id().as_str())
            .collect::<Vec<_>>();
        assert_eq!(outputs, ["unmatched", "route_accepted", "route_rejected"]);

        let duplicate = object([
            ("at", Value::Array(Vec::new())),
            (
                "cases",
                object([
                    ("one", Value::String("same".to_owned())),
                    ("two", Value::String("same".to_owned())),
                ]),
            ),
        ]);
        assert!(matches!(
            admit_registered_create(ActorType::Route, &duplicate),
            Err(RegisteredCreateAdmissionError::Config(
                CreateInputAdmissionError::DuplicateObjectValue { .. }
            ))
        ));
    }

    #[test]
    fn boundary_create_requires_exact_identity_and_uses_stream_any() {
        let draft = registered_create_draft(ActorType::Input).expect("sealed input contract");
        assert_eq!(
            draft.missing(),
            &[circular_expr::ConfigPath::root().join_key("label")]
        );
        let config = object([("label", Value::String("Request".to_owned()))]);
        assert!(matches!(
            admit_registered_create(ActorType::Input, &config),
            Err(RegisteredCreateAdmissionError::BoundaryIdentityRequired)
        ));
        let actor = actor_key("request-input");
        let admitted = admit_registered_create_at(
            ActorType::Input,
            &config,
            &actor,
            BoundaryActorGeneration::initial(),
        )
        .expect("exact boundary admission");
        assert_eq!(admitted.authored_actor(), Some(&actor));
        assert!(admitted.ports().inlets().is_empty());
        let [outlet] = admitted.ports().outlets() else {
            panic!("input boundary has one local outlet")
        };
        assert!(outlet.id().as_str().starts_with("_bi1_"));
        assert_eq!(outlet.ty(), &crate::Flow::Stream(crate::Shape::Any));
        assert_eq!(admitted.config(), &config);

        let output = admit_registered_create_at(
            ActorType::Output,
            &config,
            &actor_key("result-output"),
            BoundaryActorGeneration::initial(),
        )
        .expect("exact output admission");
        assert_eq!(output.ports().inlets().len(), 1);
        assert!(
            output.ports().inlets()[0]
                .id()
                .as_str()
                .starts_with("_bo1_")
        );
        assert!(output.ports().outlets().is_empty());
    }

    #[test]
    fn file_create_requires_path_and_its_grants_and_derives_both_directions() {
        let draft = registered_create_draft(ActorType::File).expect("file contract");
        let grants = ConfigPath::root().join_key("capabilities");
        let inputs = [
            grants.clone().join_key("FsRead").join_key("approval"),
            grants.clone().join_key("FsRead").join_key("roots"),
        ];
        let path = ConfigPath::root().join_key("path");
        assert_eq!(
            draft.missing(),
            [
                std::slice::from_ref(&grants),
                &inputs,
                std::slice::from_ref(&path)
            ]
            .concat()
        );
        assert_eq!(
            draft.config(),
            &object([("capabilities", object([("FsRead", object([]))]))])
        );
        assert!(admit_registered_create(ActorType::File, &object([])).is_err());
        assert!(
            admit_registered_create(ActorType::File, &object([("path", Value::Int(1))])).is_err()
        );
        assert_eq!(
            admit_registered_create(
                ActorType::File,
                &object([("path", Value::String("/tmp/file".into()))])
            )
            .unwrap_err(),
            RegisteredCreateAdmissionError::Config(CreateInputAdmissionError::MissingMandatory(
                crate::config::MissingPaths {
                    first: grants,
                    rest: inputs.to_vec()
                }
            ))
        );
        let config = object([("path", Value::String("/tmp/file".into()))]);
        let config = with_capabilities(ActorType::File, config);
        let admitted = admit_registered_create(ActorType::File, &config).expect("file admission");
        assert_eq!(admitted.config(), &config);
        assert_eq!(
            admitted
                .ports()
                .inlets()
                .iter()
                .map(|port| port.id().as_str())
                .collect::<Vec<_>>(),
            vec!["write", "read"]
        );
        assert_eq!(
            admitted
                .ports()
                .outlets()
                .iter()
                .map(|port| port.id().as_str())
                .collect::<Vec<_>>(),
            vec!["content"]
        );
        for key in ["encoding", "mode", "max_bytes", "flush_period"] {
            assert!(
                admit_registered_create(
                    ActorType::File,
                    &object([
                        ("path", Value::String("/tmp/file".into())),
                        (key, Value::Int(1))
                    ])
                )
                .is_err()
            );
        }
    }

    #[test]
    fn file_tail_mode_switches_ports_requires_only_fs_read_and_validates_poll() {
        let tail = with_capabilities(
            ActorType::File,
            object([
                ("mode", Value::string("tail")),
                ("path", Value::string("/tmp/transcripts/*.jsonl")),
                ("poll", Value::int(500)),
            ]),
        );
        let admitted = admit_registered_create(ActorType::File, &tail)
            .expect("tail mode admits with FsRead alone");
        assert_eq!(
            admitted
                .ports()
                .inlets()
                .iter()
                .map(|port| port.id().as_str())
                .collect::<Vec<_>>(),
            ["control"]
        );
        assert_eq!(
            admitted
                .ports()
                .outlets()
                .iter()
                .map(|port| port.id().as_str())
                .collect::<Vec<_>>(),
            ["line"]
        );

        for poll in [0, -1] {
            let bad = with_capabilities(
                ActorType::File,
                object([
                    ("mode", Value::string("tail")),
                    ("path", Value::string("/tmp/transcripts/*.jsonl")),
                    ("poll", Value::int(poll)),
                ]),
            );
            let Err(RegisteredCreateAdmissionError::Config(
                CreateInputAdmissionError::OutsideSpace { path, .. },
            )) = admit_registered_create(ActorType::File, &bad)
            else {
                panic!("{poll}: expected poll slot to reject non-positive interval");
            };
            assert_eq!(path, crate::ConfigPath::root().join_key("poll"));
        }
    }

    #[test]
    fn shipped_request_empty_headers_config_passes_create_admission() {
        let config = object([
            ("method", Value::String("get".to_owned())),
            ("url", Value::String("https://example.test/x".to_owned())),
            ("headers", Value::Array(vec![])),
        ]);
        let config = with_capabilities(ActorType::Request, config);
        let admitted = admit_registered_create(ActorType::Request, &config)
            .expect("shipped request empty headers pass slot admission");
        assert_eq!(admitted.config(), &config);
    }

    #[test]
    fn shipped_tool_executor_config_passes_create_admission() {
        let config = object([(
            "tools",
            object([(
                "remediate",
                object([
                    ("effect", Value::String("spawn".to_owned())),
                    ("program", Value::String("/tmp/remediate".to_owned())),
                    ("arguments", Value::Array(vec![])),
                ]),
            )]),
        )]);
        let config = with_capabilities(ActorType::ToolExecutor, config);
        let admitted = admit_registered_create(ActorType::ToolExecutor, &config)
            .expect("shipped nested spawn tool config passes slot admission");
        assert_eq!(admitted.config(), &config);
    }

    #[test]
    fn registrations_preserve_their_existing_producer_unary_facts() {
        let constraint = |actor_type, key: &'static str| {
            registration(actor_type)
                .spec()
                .config()
                .get(&crate::ConfigPath::root().join_key(key))
                .unwrap_or_else(|| panic!("{actor_type:?} omitted {key:?}"))
                .space()
                .constraint()
        };

        for (actor_type, key, expected) in [
            (ActorType::File, "mode", ["rw", "tail"]),
            (ActorType::Text, "format", ["json", "text"]),
        ] {
            let Some(crate::ConfigConstraint::ClosedTags(tags)) = constraint(actor_type, key)
            else {
                panic!("{actor_type:?}.{key} must preserve its closed tag set")
            };
            assert_eq!(tags.iter().collect::<Vec<_>>(), expected);
        }

        assert!(matches!(
            constraint(ActorType::Route, "at"),
            Some(crate::ConfigConstraint::ExactPayloadPath)
        ));
    }

    fn outside_space(actor_type: ActorType, config: Value) {
        assert!(matches!(
            admit_registered_create(actor_type, &config),
            Err(RegisteredCreateAdmissionError::Config(
                CreateInputAdmissionError::OutsideSpace { .. }
            ))
        ));
    }

    #[test]
    fn agent_create_checks_harness_shape_and_requires_its_name() {
        for harness in [Value::String(String::new()), Value::Null] {
            assert!(matches!(
                admit_registered_create(ActorType::Agent, &object([
                    ("harness", harness),
                    ("result", Value::string("bytes")),
                ])),
                Err(RegisteredCreateAdmissionError::Config(
                    CreateInputAdmissionError::OutsideSpace { path, .. }
                )) if path == crate::ConfigPath::root().join_key("harness")
            ));
        }
        for (harness, valid) in [
            ("local-cli_2", true),
            ("2cli", false),
            ("CLI", false),
            ("a/b", false),
            ("-cli", false),
        ] {
            let config = object([
                ("harness", Value::string(harness)),
                ("result", Value::string("bytes")),
            ]);
            assert_eq!(
                admit_registered_create(ActorType::Agent, &config).is_ok(),
                valid,
                "{harness}"
            );
        }
        assert_eq!(
            admit_registered_create(
                ActorType::Agent,
                &object([("result", Value::string("bytes")),])
            ),
            Err(RegisteredCreateAdmissionError::Config(
                CreateInputAdmissionError::MissingMandatory(
                    crate::ConfigPath::root().join_key("harness").into()
                )
            ))
        );
    }

    /// Admission uses the factory's tools reader. The retired fallback key is refused too.
    #[test]
    fn agent_create_uses_factory_tools_validation_and_refuses_fallback() {
        let base = |extra: Vec<(&'static str, Value)>| {
            let mut entries = vec![
                ("harness", Value::String("unregistered-harness".into())),
                ("result", Value::String("json".into())),
            ];
            entries.extend(extra);
            object(entries)
        };
        for value in [
            Value::Null,
            Value::Bool(true),
            Value::Int(7),
            Value::String("deferred".into()),
            object([]),
            Value::array([object([])]),
            Value::array([object([("name", Value::Int(1))])]),
            Value::Array(vec![
                Value::Null,
                Value::Int(3),
                Value::String("not a tool object".into()),
            ]),
        ] {
            let config = base(vec![("tools", value)]);
            assert_eq!(
                admit_registered_create(ActorType::Agent, &config),
                Err(RegisteredCreateAdmissionError::Config(
                    CreateInputAdmissionError::outside_space(
                        crate::ConfigPath::root().join_key("tools")
                    )
                ))
            );
        }
        assert_eq!(
            admit_registered_create(ActorType::Agent, &base(vec![("fallback", Value::Null)]))
                .map(drop),
            Err(RegisteredCreateAdmissionError::Config(
                CreateInputAdmissionError::UnknownField {
                    key: "fallback".into(),
                    registered: [
                        "approval",
                        "capabilities",
                        "harness",
                        "instructions",
                        "model",
                        "result",
                        "result_schema",
                        "terminal",
                        "tools",
                        "transport",
                        "working_folder",
                    ]
                    .map(str::to_owned)
                    .into(),
                }
            ))
        );
    }

    #[test]
    fn alert_delays_reject_zero_at_registered_admission() {
        for (firing, recovery) in [(0, 1), (1, 0)] {
            outside_space(
                ActorType::Alert,
                object([
                    ("predicate", Value::String("true".to_owned())),
                    ("firing_delay", Value::Int(firing)),
                    ("recovery_delay", Value::Int(recovery)),
                ]),
            );
        }
    }

    #[test]
    fn control_and_selection_contracts_execute_unary_constraints_and_snippet_admission() {
        admit_registered_create(
            ActorType::Debounce,
            &object([("quiet_window", Value::Int(0))]),
        )
        .expect("zero debounce interval is the immediate canonical boundary");
        outside_space(
            ActorType::Debounce,
            object([("quiet_window", Value::Int(-1))]),
        );

        admit_registered_create(
            ActorType::Alert,
            &object([
                ("predicate", Value::String("true".to_owned())),
                ("firing_delay", Value::Int(1)),
                ("recovery_delay", Value::Int(1)),
            ]),
        )
        .expect("predicate and two millisecond intervals are complete");
        assert!(matches!(
            admit_registered_create(
                ActorType::Alert,
                &object([
                    ("predicate", Value::String("(".to_owned())),
                    ("firing_delay", Value::Int(1)),
                    ("recovery_delay", Value::Int(1)),
                ]),
            ),
            Err(RegisteredCreateAdmissionError::Config(
                CreateInputAdmissionError::Snippet { .. }
            ))
        ));
    }

    #[test]
    fn accumulator_structure_and_timer_contracts_match_exact_decoders_and_port_expansion() {
        let replicator = admit_registered_create(
            ActorType::Replicator,
            &object([
                ("at", Value::Array(Vec::new())),
                ("ttl", Value::Int(1)),
                ("capacity", Value::Int(1)),
            ]),
        )
        .expect("replicator exact path, nonzero millisecond TTL and positive capacity");
        crate::replicator_actor::ReplicatorConfig::from_value(replicator.config())
            .expect("admission output is accepted unchanged by the runtime decoder");

        admit_registered_create(ActorType::Timer, &object([("every", Value::Int(1))]))
            .expect("timer canonical authored interval matches its runtime decoder");
        outside_space(ActorType::Timer, object([("every", Value::Int(0))]));
    }

    #[test]
    fn timer_registration_keeps_bang_and_tick_ports_and_interval_literal() {
        let admitted =
            admit_registered_create(ActorType::Timer, &object([("every", Value::Int(100))]))
                .expect("sealed timer config");
        assert_eq!(admitted.config(), &object([("every", Value::Int(100))]));
        let [bang] = admitted.ports().inlets() else {
            panic!("one authored inlet")
        };
        assert_eq!(bang.id().as_str(), "bang");
        assert_eq!(bang.ty(), &crate::Flow::Stream(crate::Shape::Any));
        assert_eq!(bang.presence(), &crate::Presence::Optional);
        assert!(bang.primary());
        let [tick] = admitted.ports().outlets() else {
            panic!("one authored outlet")
        };
        assert_eq!(tick.id().as_str(), "tick");
        assert_eq!(
            tick.ty(),
            &crate::Flow::Stream(crate::Shape::Object {
                fields: crate::FieldMap::try_new(vec![(
                    crate::Name::from_static("sequence"),
                    crate::Shape::Base(crate::BaseShape::UInt)
                )])
                .expect("one field"),
                open: false,
            })
        );
        assert!(tick.primary());
        for config in [
            object([]),
            object([("every", Value::Int(0))]),
            object([("every", Value::Int(100)), ("phase", Value::Int(1))]),
        ] {
            assert!(admit_registered_create(ActorType::Timer, &config).is_err());
        }
    }

    #[test]
    fn text_supports_text_and_json_formats_and_emit_on_start() {
        assert!(admit_registered_create(ActorType::Text, &Value::Null).is_err());
        assert!(admit_registered_create(ActorType::Text, &object([])).is_err());
        let plain =
            admit_registered_create(ActorType::Text, &object([("text", Value::string("hello"))]))
                .expect("defaults to format=text and emit_on_start=false");
        assert_eq!(
            plain.ports().outlets()[0].ty(),
            &crate::Flow::Stream(crate::Shape::Base(crate::BaseShape::String))
        );
        let json_mode = admit_registered_create(
            ActorType::Text,
            &object([
                ("format", Value::string("json")),
                ("text", Value::string("{\"ok\":true}")),
                ("emit_on_start", Value::Bool(true)),
            ]),
        )
        .expect("json mode parses literal and widens outlet to Any");
        assert_eq!(
            json_mode
                .ports()
                .inlets()
                .iter()
                .map(|port| port.id().as_str())
                .collect::<Vec<_>>(),
            ["bang", "set"]
        );
        assert_eq!(json_mode.ports().outlets()[0].id().as_str(), "text");
        assert_eq!(
            json_mode.ports().outlets()[0].ty(),
            &crate::Flow::Stream(crate::Shape::Any)
        );
    }
}

