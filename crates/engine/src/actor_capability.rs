use circular_actors::{
    ConfigPath, CreateInputAdmissionError, RequireRule, capability_config, config_reference_paths,
    overlaps_reference,
};
use circular_core::{ActorType, Value};
use circular_plan::ActorDecl;
use circular_protocol::declaration_payload::{ConfigReference, PlanActorKey};
use circular_runtime::{Capability, FoldedConfig, FsReadGrant, FsWriteGrant, PathScopes};

pub(crate) fn config(declaration: &ActorDecl) -> Result<circular_runtime::FoldedConfig, String> {
    crate::fold_config(
        *declaration.domain().actor_type(),
        declaration.domain().config(),
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn required_folded(config: &FoldedConfig, capability: Capability) -> bool {
    circular_actors::capability_config::required_by_tools(
        config.actor_type(),
        capability,
        config.value(),
    )
}

pub(crate) use circular_actors::capability_config::condition_holds;

pub(crate) fn required_rules(
    actor_type: ActorType,
    config: &Value,
) -> impl Iterator<Item = &'static RequireRule> {
    circular_actors::registration(actor_type)
        .spec()
        .requires()
        .iter()
        .filter(move |rule| {
            capability_config::required_by_tools(actor_type, rule.capability(), config)
                && condition_holds(rule.condition(), config)
        })
}

#[derive(Debug)]
pub(crate) enum RangeError {
    FromConfigReference,
    Invalid(CreateInputAdmissionError),
}

impl std::fmt::Display for RangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FromConfigReference => f.write_str("a config reference supplies the range"),
            Self::Invalid(error) => std::fmt::Display::fmt(error, f),
        }
    }
}

pub(crate) fn literal_range(
    path: &ConfigPath,
    references: &[ConfigReference<PlanActorKey>],
) -> Result<(), RangeError> {
    if overlaps_reference(path, &config_reference_paths(references)) {
        return Err(RangeError::FromConfigReference);
    }
    Ok(())
}

pub(crate) fn roots(
    config: &circular_core::Value,
    capability: Capability,
    references: &[ConfigReference<PlanActorKey>],
) -> Result<PathScopes, RangeError> {
    literal_range(&capability_config::path(capability, "roots"), references)?;
    capability_config::roots(config, capability).map_err(RangeError::Invalid)
}

pub(crate) fn filesystem(config: &FoldedConfig) -> (FsReadGrant, FsWriteGrant) {
    let scope =
        |capability| roots(config.value(), capability, &[]).unwrap_or_else(|_| PathScopes::new([]));
    (
        FsReadGrant::fs_read(scope(Capability::FsRead)),
        FsWriteGrant::fs_write(scope(Capability::FsWrite)),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use circular_core::{ActorType, Boundary, Ceilings, Value, encode};
    use circular_plan::{Config, ConfigValue, Name};

    fn capability_names(actor_type: ActorType) -> Option<&'static [&'static str]> {
        Some(match actor_type {
            ActorType::ToolExecutor => &["FsRead", "FsWrite", "ProcessSpawn"],
            ActorType::File | ActorType::FixtureTap => &["FsRead", "FsWrite"],
            ActorType::Request => &["HttpFetch"],
            ActorType::Notify => &["UserNotify"],
            _ => return None,
        })
    }

    fn fixture_roots(actor_type: ActorType, config: &Value) -> Vec<String> {
        let parent = |path: &str| {
            std::path::Path::new(path)
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
                .map(|parent| parent.to_string_lossy().into_owned())
        };
        let object = config.as_object();
        let mut roots = Vec::new();
        if let Some(path) = object
            .and_then(|root| root.get("path"))
            .and_then(Value::as_str)
        {
            roots.extend(parent(path));
        }
        if let Some(tools) = object
            .and_then(|root| root.get("tools"))
            .and_then(Value::as_object)
        {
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
        if let Some(glob) = object
            .and_then(|root| root.get("source"))
            .and_then(Value::as_object)
            .and_then(|source| source.get("value"))
            .and_then(Value::as_object)
            .and_then(|value| value.get("glob"))
            .and_then(Value::as_str)
        {
            roots.extend(parent(glob));
        }
        roots.sort();
        roots.dedup();
        if roots.is_empty() {
            roots.push(format!("/test-only/{}", actor_type.as_str()));
        }
        roots
    }

    fn fixture_policies(actor_type: ActorType, config: &Value) -> Option<Value> {
        let names = capability_names(actor_type)?;
        let roots = fixture_roots(actor_type, config);
        Some(
            Value::object(names.iter().map(|name| {
                let mut fields = vec![("approval", Value::string("none"))];
                if matches!(*name, "FsRead" | "FsWrite") {
                    fields.push((
                        "roots",
                        Value::array(roots.iter().map(|root| Value::string(root.clone()))),
                    ));
                }
                (*name, Value::object(fields).unwrap())
            }))
            .unwrap(),
        )
    }

    pub(crate) fn fixture_value(actor_type: &str, config: Value) -> Value {
        let kind = ActorType::ALL
            .into_iter()
            .find(|kind| kind.as_str() == actor_type)
            .expect("fixture actor kind");
        let Some(policies) = fixture_policies(kind, &config) else {
            return config;
        };
        let mut entries = match config {
            Value::Object(object) => object.into_map(),
            Value::Null => Default::default(),
            _ => return config,
        };
        entries.entry("capabilities".into()).or_insert(policies);
        Value::object(entries).unwrap()
    }

    pub(crate) fn fixture_config(actor_type: ActorType, config: Config) -> Config {
        if capability_names(actor_type).is_none() {
            return config;
        }
        let mut entries = config.record().entries().to_vec();
        if entries
            .iter()
            .any(|(key, _)| key.as_str() == "capabilities")
        {
            return config;
        }
        let folded = crate::fold_config(actor_type, &config);
        let declared = folded
            .as_ref()
            .map_or(Value::Null, |folded| folded.value().clone());
        let policies = fixture_policies(actor_type, &declared).expect("fixture capability names");
        fn value(input: Value) -> ConfigValue {
            match input {
                Value::Object(object) => ConfigValue::Record(
                    circular_plan::ConfigRecord::try_new(
                        object
                            .into_map()
                            .into_iter()
                            .map(|(key, item)| (Name::from_normalized(key), value(item)))
                            .collect(),
                    )
                    .unwrap(),
                ),
                Value::Array(items) => ConfigValue::List(items.into_iter().map(value).collect()),
                scalar => ConfigValue::Scalar {
                    tag: Name::from_normalized(crate::activation_config::CANONICAL_VALUE_TAG),
                    bytes: encode(&scalar, Ceilings::for_boundary(Boundary::Config))
                        .unwrap()
                        .into_boxed_slice(),
                },
            }
        }
        entries.push((Name::from_normalized("capabilities"), value(policies)));
        Config::try_new(entries).unwrap()
    }
}
