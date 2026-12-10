//! Outbound HTTP host authority derived from the actor's causal declaration.
use crate::actor_capability::{RangeError, literal_range};
use circular_actors::{
    ActorType, ConfigPath, CreateInputAdmissionError, capability_config, config_reference_paths,
    overlaps_reference,
};
use circular_protocol::declaration_payload::{ConfigReference, PlanActorKey};
use circular_runtime::{Capability, HttpHosts, HttpUrl};

pub(crate) fn declared_hosts_folded(
    actor_type: ActorType,
    config: &circular_core::Value,
    references: &[ConfigReference<PlanActorKey>],
) -> Result<HttpHosts, RangeError> {
    if actor_type != ActorType::Request {
        return Ok(HttpHosts::default());
    }
    literal_range(
        &capability_config::path(Capability::HttpFetch, "hosts"),
        references,
    )?;
    let explicit = capability_config::hosts(config).map_err(RangeError::Invalid)?;
    let url_path = ConfigPath::root().join_key("url");
    let url_from_reference = overlaps_reference(&url_path, &config_reference_paths(references));
    let literal_url = if url_from_reference {
        None
    } else {
        match config
            .as_object()
            .and_then(|root| root.get("url"))
            .and_then(circular_core::Value::as_str)
        {
            Some(raw) => Some(HttpUrl::try_new(raw).map_err(|_| {
                RangeError::Invalid(CreateInputAdmissionError::OutsideSpace {
                    path: url_path.clone(),
                    space: None,
                })
            })?),
            None => None,
        }
    };

    match explicit {
        Some(hosts) => Ok(hosts),
        None => {
            if url_from_reference {
                return Err(RangeError::FromConfigReference);
            }
            match literal_url {
                Some(url) => Ok(HttpHosts::exact([url.host()])),
                None => Ok(HttpHosts::default()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_core::Value;

    #[test]
    fn derives_host_directly_from_literal_request_url_or_explicit_hosts() {
        let config = Value::object([
            ("method", Value::string("post")),
            ("url", Value::string("https://api.example.test:8443/v1")),
            ("headers", Value::array([])),
        ])
        .unwrap();
        let hosts = declared_hosts_folded(ActorType::Request, &config, &[]).unwrap();
        assert!(hosts.allows("api.example.test:8443"));
        assert!(!hosts.allows("other.example.test"));

        let scoped = Value::object([
            ("method", Value::string("get")),
            ("url", Value::string("https://api.example.test/v1")),
            ("headers", Value::array([])),
            (
                "capabilities",
                Value::object([(
                    "HttpFetch",
                    Value::object([
                        ("approval", Value::string("none")),
                        (
                            "hosts",
                            Value::array([
                                Value::string("api.example.test"),
                                Value::string("backup.example.test:*"),
                            ]),
                        ),
                    ])
                    .unwrap(),
                )])
                .unwrap(),
            ),
        ])
        .unwrap();
        let hosts = declared_hosts_folded(ActorType::Request, &scoped, &[]).unwrap();
        assert!(hosts.allows("api.example.test"));
        assert!(hosts.allows("backup.example.test:9443"));

        let dynamic = Value::object([
            ("method", Value::string("get")),
            ("url", Value::string("https://outside.example.test/v1")),
            ("headers", Value::array([])),
            (
                "capabilities",
                Value::object([(
                    "HttpFetch",
                    Value::object([
                        ("approval", Value::string("none")),
                        ("hosts", Value::array([Value::string("api.example.test")])),
                    ])
                    .unwrap(),
                )])
                .unwrap(),
            ),
        ])
        .unwrap();
        let hosts = declared_hosts_folded(ActorType::Request, &dynamic, &[]).unwrap();
        assert!(hosts.allows("api.example.test"));
        assert!(!hosts.allows("outside.example.test"));
    }
}
