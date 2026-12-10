//! Authored capability approval, actor-local filesystem roots, and process egress.
use crate::approval_config::APPROVAL_FIELD;
use crate::{ConfigPath, CreateInputAdmissionError};
use circular_core::{ActorType, ObjectValue, Value};
use circular_runtime::{Capability, EffectCtor, NormalizedPath, PathScope, PathScopes};

pub const FIELD: &str = "capabilities";
/// Each grantable capability: its config key, and the words a form heads its policy
/// with — published as the `group` of that policy's inputs, the group they are drawn under.
pub const NAMES: [(Capability, &str, &str); 6] = [
    (Capability::FsRead, "FsRead", "Read files"),
    (Capability::FsWrite, "FsWrite", "Write files"),
    (Capability::HttpFetch, "HttpFetch", "Send HTTP requests"),
    (Capability::ProcessSpawn, "ProcessSpawn", "Run programs"),
    (Capability::UserNotify, "UserNotify", "Send notifications"),
    (Capability::Edit, "Edit", "Edit its pipeline"),
];

pub fn name(capability: Capability) -> Option<&'static str> {
    NAMES
        .iter()
        .find_map(|(kind, name, _)| (*kind == capability).then_some(*name))
}

fn heading(capability: Capability) -> Option<&'static str> {
    NAMES
        .iter()
        .find_map(|(kind, _, heading)| (*kind == capability).then_some(*heading))
}

/// Policy inputs for the capabilities declared by this actor. These describe
/// each policy when needed; authored tools still determine actual demand.
pub fn create_inputs(
    actor_type: ActorType,
) -> Vec<(&'static str, Vec<(ConfigPath, crate::ConfigSlot)>)> {
    use crate::{BaseShape, ConfigSlot, ConfigSpace, Required, Shape};
    crate::registration(actor_type)
        .spec()
        .requires()
        .iter()
        .filter_map(|rule| {
            let capability = rule.capability();
            let name = name(capability)?;
            let heading = heading(capability)?;
            let approval = crate::approval_config::approval_space();
            let mandatory = |space| {
                ConfigSlot::try_new(space, Required::Mandatory, None)
                    .expect("mandatory policy inputs have no default")
            };
            let mut slots = vec![(
                approval_path(capability),
                mandatory(approval)
                    .with_text(
                        "Approval",
                        "Whether effects using this grant require approval.",
                    )
                    .in_group(heading),
            )];
            if let Some(field) = roots_field(capability) {
                slots.push((
                    path(capability, field),
                    mandatory(ConfigSpace::unconstrained(Shape::Array(Box::new(
                        Shape::Base(BaseShape::String),
                    ))))
                    .with_text(
                        "Allowed directories",
                        "Absolute paths to the allowed directories.",
                    )
                    .in_group(heading),
                ));
            }
            if let Some(field) = hosts_field(capability) {
                slots.push((
                    path(capability, field),
                    ConfigSlot::try_new(
                        ConfigSpace::unconstrained(Shape::Array(Box::new(Shape::Base(BaseShape::String)))),
                        Required::Omittable { absent: None },
                        None,
                    )
                    .expect("an omittable hosts list has no default")
                    .with_text(
                        "Allowed hosts",
                        "Allowed authorities (host, host:port, or host:*) when url comes from a reference.",
                    )
                    .in_group(heading),
                ));
            }
            if let Some(field) = egress_field(capability) {
                slots.push((
                    path(capability, field),
                    ConfigSlot::try_new(
                        ConfigSpace::unconstrained(Shape::Array(Box::new(Shape::Base(BaseShape::String)))),
                        Required::Optional { default: Value::array([]) },
                        None,
                    )
                    .expect("an empty egress list is valid")
                    .with_text("Allowed destinations", "Process proxy hosts (host[:port|:*]). Port defaults to 443. An empty list blocks network access.")
                    .in_group(heading),
                ));
            }
            Some((name, slots))
        })
        .collect()
}

/// The declaration's Edit grant and its approval policy come from its registration rule.
pub fn edit_grant((actor_type, config): (ActorType, &Value)) -> Option<bool> {
    let rule = crate::registration(actor_type)
        .spec()
        .requires()
        .iter()
        .find(|rule| rule.capability() == Capability::Edit)?;
    if !condition_holds(rule.condition(), config) {
        return None;
    }
    approval(config, Capability::Edit).ok()
}

/// Call `Condition::holds` on the actor's folded config without an evaluation budget.
pub fn condition_holds(condition: &crate::Condition, config: &circular_core::Value) -> bool {
    condition
        .holds(config, None)
        .expect("unbudgeted equality cannot exhaust")
}

fn roots_field(capability: Capability) -> Option<&'static str> {
    matches!(capability, Capability::FsRead | Capability::FsWrite).then_some("roots")
}

fn hosts_field(capability: Capability) -> Option<&'static str> {
    (capability == Capability::HttpFetch).then_some("hosts")
}

fn egress_field(capability: Capability) -> Option<&'static str> {
    (capability == Capability::ProcessSpawn).then_some("egress")
}

pub fn for_effect(effect: EffectCtor) -> Option<Capability> {
    match effect {
        EffectCtor::FileRead => Some(Capability::FsRead),
        EffectCtor::FileWrite => Some(Capability::FsWrite),
        EffectCtor::Http => Some(Capability::HttpFetch),
        EffectCtor::Listen => Some(Capability::NetworkListen),
        EffectCtor::Spawn => Some(Capability::ProcessSpawn),
        EffectCtor::Notify => Some(Capability::UserNotify),
        EffectCtor::Edit => Some(Capability::Edit),
        _ => None,
    }
}

/// What makes a declared grant's policy part of an authored config. A registration
/// declares it once, as the requirement of its `capabilities` slot (`registrations.rs`
/// `capabilities_slot`). `actor.create-inputs` publishes that slot as it stands, and acceptance
/// reads it back through [`demand`] — so a form filled with what the answer marks required is a
/// config that acceptance takes, and no second place knows which actors demand their grants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PolicyDemand {
    /// Every declared policy, whatever else the config holds. The slot is mandatory.
    EveryDeclared,
    /// Only the policies whose effect an authored tool performs (`tool_executor`). The slot is
    /// optional: with `tools: {}` no grant is needed.
    AuthoredTools,
}

impl PolicyDemand {
    /// The requirement the `capabilities` slot carries for this demand. [`demand`] reads it back.
    pub(crate) fn requirement(self) -> crate::Required {
        match self {
            Self::EveryDeclared => crate::Required::Mandatory,
            Self::AuthoredTools => crate::Required::Optional {
                default: Value::object([] as [(&str, Value); 0])
                    .expect("the empty policy object has no keys"),
            },
        }
    }
}

/// The demand `actor_type`'s registration declares on its `capabilities` slot; `None` when it
/// has no such slot.
#[must_use]
pub fn demand(actor_type: ActorType) -> Option<PolicyDemand> {
    schema_demand(crate::registration(actor_type).spec().config())
}

fn schema_demand(schema: &crate::ConfigSchema) -> Option<PolicyDemand> {
    Some(match schema.top_level_slot(FIELD)?.required() {
        crate::Required::Mandatory => PolicyDemand::EveryDeclared,
        _ => PolicyDemand::AuthoredTools,
    })
}

fn declared_capabilities(
    requirements: &[crate::RequireRule],
) -> impl Iterator<Item = (Capability, &'static str)> + Clone {
    NAMES.iter().filter_map(move |&(capability, key, _)| {
        requirements
            .iter()
            .any(|rule| rule.capability() == capability)
            .then_some((capability, key))
    })
}

pub(crate) fn draft_policies(
    schema: &crate::ConfigSchema,
    requirements: &[crate::RequireRule],
    missing: &mut Vec<ConfigPath>,
) -> Option<Value> {
    if schema_demand(schema) != Some(PolicyDemand::EveryDeclared) {
        return None;
    }
    let policies = declared_capabilities(requirements)
        .filter(|(cap, _)| {
            requirements
                .iter()
                .any(|rule| rule.capability() == *cap && !optional_policy(rule))
        })
        .map(|(capability, key)| {
            let policy = ObjectValue::default();
            validate_inputs(Some(&policy), capability, missing)
                .expect("an empty policy has only missing inputs");
            (key, Value::Object(policy))
        });
    Some(Value::object(policies).expect("declared grant names are unique"))
}

/// Whether `config` must carry `capability`'s policy. Under [`PolicyDemand::AuthoredTools`] the
/// tool registry describes possible effects and only authored tools require authority.
fn optional_policy(rule: &crate::RequireRule) -> bool {
    name(rule.capability()).is_some_and(|key| matches!(rule.condition(), crate::Condition::ConfigPresent(at) if at == &ConfigPath::root().join_key(FIELD).join_key(key)))
}

pub fn required_by_tools(actor_type: ActorType, capability: Capability, config: &Value) -> bool {
    if demand(actor_type) != Some(PolicyDemand::AuthoredTools) {
        return crate::registration(actor_type)
            .spec()
            .requires()
            .iter()
            .filter(|rule| rule.capability() == capability && optional_policy(rule))
            .all(|rule| condition_holds(rule.condition(), config));
    }
    let effect = match capability {
        Capability::Edit => return edit_grant((actor_type, config)).is_some(),
        Capability::FsRead => "file_read",
        Capability::FsWrite => "file_write",
        Capability::ProcessSpawn => "spawn",
        _ => return true,
    };
    config
        .as_object()
        .and_then(|root| root.get("tools"))
        .and_then(Value::as_object)
        .is_some_and(|tools| {
            tools.iter().any(|(_, tool)| {
                tool.as_object()
                    .and_then(|tool| tool.get("effect"))
                    .and_then(Value::as_str)
                    == Some(effect)
            })
        })
}

/// The config path of a field in a grantable capability's policy.
pub fn path(capability: Capability, key: &str) -> ConfigPath {
    ConfigPath::root()
        .join_key(FIELD)
        .join_key(name(capability).expect("every capability has a registered config name"))
        .join_key(key)
}

/// The config path of the approval setting for a grantable capability.
pub fn approval_path(capability: Capability) -> ConfigPath {
    path(capability, APPROVAL_FIELD)
}

fn policy(config: &Value, capability: Capability) -> Option<&circular_core::ObjectValue> {
    config
        .as_object()?
        .get(FIELD)?
        .as_object()?
        .get(name(capability)?)?
        .as_object()
}

pub fn approval(config: &Value, capability: Capability) -> Result<bool, CreateInputAdmissionError> {
    let path = approval_path(capability);
    read_approval(crate::config::config_at(config, path.segments()), path)
}

fn read_approval(
    value: Option<&Value>,
    path: ConfigPath,
) -> Result<bool, CreateInputAdmissionError> {
    let Some(value) = value else {
        return Err(CreateInputAdmissionError::MissingMandatory(path.into()));
    };
    crate::approval_config::required(Some(value)).map_err(|_| {
        CreateInputAdmissionError::OutsideSpace {
            path,
            space: Some(crate::approval_config::approval_space()),
        }
    })
}

pub fn roots(
    config: &Value,
    capability: Capability,
) -> Result<PathScopes, CreateInputAdmissionError> {
    read_roots(policy(config, capability), capability)
}

fn read_roots(
    policy: Option<&ObjectValue>,
    capability: Capability,
) -> Result<PathScopes, CreateInputAdmissionError> {
    let value = policy
        .and_then(|policy| policy.get("roots"))
        .ok_or_else(|| {
            CreateInputAdmissionError::MissingMandatory(path(capability, "roots").into())
        })?;
    let fail = || CreateInputAdmissionError::outside_space(path(capability, "roots"));
    let Value::Array(values) = value else {
        return Err(fail());
    };
    let paths = values
        .iter()
        .map(|value| {
            let text = value.as_str().ok_or_else(fail)?;
            if !std::path::Path::new(text).is_absolute() {
                return Err(fail());
            }
            NormalizedPath::new(text)
                .map(PathScope::new)
                .map_err(|_| fail())
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(PathScopes::new(paths))
}

pub fn hosts(
    config: &Value,
) -> Result<Option<circular_runtime::HttpHosts>, CreateInputAdmissionError> {
    let capability = Capability::HttpFetch;
    let Some(value) = policy(config, capability).and_then(|policy| policy.get("hosts")) else {
        return Ok(None);
    };
    let fail = || CreateInputAdmissionError::outside_space(path(capability, "hosts"));
    let Value::Array(entries) = value else {
        return Err(fail());
    };
    if entries.is_empty() {
        return Err(fail());
    }
    let mut parsed: Vec<Box<str>> = Vec::with_capacity(entries.len());
    for entry in entries {
        let host = entry.as_str().ok_or_else(fail)?;
        if host.is_empty()
            || host.trim() != host
            || !circular_runtime::authority_entry_is_valid(host)
            || parsed.iter().any(|seen| seen.as_ref() == host)
        {
            return Err(fail());
        }
        parsed.push(host.into());
    }
    Ok(Some(circular_runtime::HttpHosts::exact(parsed)))
}

pub fn egress(
    config: &Value,
) -> Result<Vec<circular_runtime::EgressEntry>, CreateInputAdmissionError> {
    let capability = Capability::ProcessSpawn;
    let Some(value) = policy(config, capability).and_then(|policy| policy.get("egress")) else {
        return Ok(Vec::new());
    };
    let fail = || CreateInputAdmissionError::outside_space(path(capability, "egress"));
    let Value::Array(entries) = value else {
        return Err(fail());
    };
    entries
        .iter()
        .map(|entry| {
            entry
                .as_str()
                .and_then(circular_runtime::EgressEntry::parse)
                .ok_or_else(fail)
        })
        .collect()
}

pub fn validate(actor_type: ActorType, config: &Value) -> Result<(), CreateInputAdmissionError> {
    let mut missing = Vec::new();
    validate_collecting(actor_type, config, &[], &mut missing)?;
    CreateInputAdmissionError::finish_missing(missing)
}

fn validate_inputs(
    policy: Option<&ObjectValue>,
    capability: Capability,
    missing: &mut Vec<ConfigPath>,
) -> Result<(), CreateInputAdmissionError> {
    if let Err(error) = read_approval(
        policy.and_then(|fields| fields.get(APPROVAL_FIELD)),
        approval_path(capability),
    ) {
        error.collect_missing(missing)?;
    }
    if roots_field(capability).is_some()
        && let Err(error) = read_roots(policy, capability)
    {
        error.collect_missing(missing)?;
    }
    Ok(())
}

pub(crate) fn validate_collecting(
    actor_type: ActorType,
    config: &Value,
    references: &[ConfigPath],
    missing: &mut Vec<ConfigPath>,
) -> Result<(), CreateInputAdmissionError> {
    let requirements = crate::registration(actor_type).spec().requires();
    if let Some(value) = config.as_object().and_then(|root| root.get(FIELD)) {
        let Some(policies) = value.as_object() else {
            return Err(CreateInputAdmissionError::outside_space(
                ConfigPath::root().join_key(FIELD),
            ));
        };
        let capabilities = declared_capabilities(requirements);
        for (key, value) in policies.iter() {
            let Some((capability, _)) = capabilities.clone().find(|(_, name)| *name == key) else {
                return Err(CreateInputAdmissionError::UnknownField {
                    key: format!("{FIELD}.{key}"),
                    registered: capabilities.map(|(_, name)| name.to_owned()).collect(),
                });
            };
            let Some(policy) = value.as_object() else {
                return Err(CreateInputAdmissionError::outside_space(
                    ConfigPath::root().join_key(FIELD).join_key(key),
                ));
            };
            let roots_key = roots_field(capability);
            let hosts_key = hosts_field(capability);
            let egress_key = egress_field(capability);
            let fields = std::iter::once(APPROVAL_FIELD)
                .chain(roots_key)
                .chain(hosts_key)
                .chain(egress_key);
            for (field, _) in policy.iter() {
                if !fields.clone().any(|name| name == field) {
                    return Err(CreateInputAdmissionError::UnknownField {
                        key: format!("{FIELD}.{key}.{field}"),
                        registered: fields.map(str::to_owned).collect(),
                    });
                }
            }
            validate_inputs(Some(policy), capability, missing)?;
            if hosts_key.is_some() {
                hosts(config)?;
            }
            if egress_key.is_some() {
                egress(config)?;
            }
        }
    }
    if actor_type == ActorType::ToolExecutor
        && crate::config::overlaps_reference(&ConfigPath::root().join_key("tools"), references)
    {
        return Ok(());
    }
    for rule in requirements {
        let capability = rule.capability();
        if name(capability).is_some()
            && policy(config, capability).is_none()
            && required_by_tools(actor_type, capability, config)
        {
            validate_inputs(None, capability, missing)?;
        }
    }
    Ok(())
}

