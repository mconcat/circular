//! Declarative webhook source config and pass-through source actor.
use crate::{ActorType, ProductPayload};
use circular_core::Value;
use circular_runtime::{
    ActorContext, ActorEffect, ActorEffects, ActorInput, ActorTypes, EditableActor, EmittingActor,
    EmittingActorFactory, FoldedConfig,
};
use std::{fmt, marker::PhantomData, net::SocketAddr};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WebhookConfig {
    listen: SocketAddr,
    path: Box<str>,
    bearer_secret: Option<Box<str>>,
}

impl WebhookConfig {
    pub const DEFAULT_PATH: &'static str = "/";

    pub fn from_folded(config: &FoldedConfig) -> Result<Self, WebhookConfigError> {
        let value = config
            .for_type(ActorType::Webhook)
            .map_err(|_| WebhookConfigError {
                slot: None,
                message: "config belongs to a different actor type (expected webhook)",
            })?;
        Self::from_value(value)
    }

    pub fn from_value(value: &Value) -> Result<Self, WebhookConfigError> {
        let schema = crate::registration(ActorType::Webhook).spec().config();
        let mut fields = schema.open(value).map_err(|rejection| WebhookConfigError {
            slot: rejection.slot(),
            message: "webhook config contains an invalid or unknown field",
        })?;
        let listen = schema
            .raw(&mut fields, "listen")
            .map_err(|_| WebhookConfigError {
                slot: Some("listen"),
                message: "webhook config.listen is required",
            })?;
        let invalid_listen = WebhookConfigError {
            slot: Some("listen"),
            message: "webhook config.listen must be a numeric loopback address with a nonzero port",
        };
        let listen = listen
            .as_str()
            .ok_or(invalid_listen)?
            .parse::<SocketAddr>()
            .map_err(|_| invalid_listen)?;
        if !listen.ip().is_loopback() || listen.port() == 0 {
            return Err(invalid_listen);
        }

        let object = value.as_object().expect("schema.open validated object");
        let path = match object.get("path") {
            None => Self::DEFAULT_PATH.into(),
            Some(raw) => {
                let invalid_path = WebhookConfigError {
                    slot: Some("path"),
                    message: "webhook config.path must start with '/' and contain no query, fragment, or whitespace",
                };
                let text = raw.as_str().ok_or(invalid_path)?;
                if !is_valid_route_path(text) {
                    return Err(invalid_path);
                }
                text.into()
            }
        };

        let bearer_secret = match object.get("bearer_secret") {
            None => None,
            Some(raw) => {
                let invalid_secret = WebhookConfigError {
                    slot: Some("bearer_secret"),
                    message: "webhook config.bearer_secret must be a valid secret file name",
                };
                let text = raw.as_str().ok_or(invalid_secret)?;
                if !is_valid_secret_name(text) {
                    return Err(invalid_secret);
                }
                Some(text.into())
            }
        };

        Ok(Self {
            listen,
            path,
            bearer_secret,
        })
    }

    #[must_use]
    pub const fn listen(&self) -> SocketAddr {
        self.listen
    }

    /// Return the granted socket address after checking the declaration at activation.
    pub fn granted_listen(
        &self,
        grant: Option<&circular_runtime::NetworkListenGrant>,
    ) -> Result<SocketAddr, WebhookConfigError> {
        grant
            .map(|grant| *grant.parameters())
            .filter(|address| address == &self.listen)
            .ok_or(WebhookConfigError {
                slot: Some("listen"),
                message: "webhook listen address requires a matching network listen grant",
            })
    }

    #[must_use]
    pub fn path(&self) -> &str {
        &self.path
    }

    #[must_use]
    pub fn bearer_secret(&self) -> Option<&str> {
        self.bearer_secret.as_deref()
    }
}

#[must_use]
pub(crate) fn is_valid_route_path(path: &str) -> bool {
    path.starts_with('/')
        && path.is_ascii()
        && !path
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'?' || b == b'#')
}

#[must_use]
pub(crate) fn is_valid_secret_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|ch| ch.is_control() || ch.is_whitespace() || ch == '/' || ch == '\\')
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WebhookConfigError {
    pub(crate) slot: Option<&'static str>,
    message: &'static str,
}

impl fmt::Display for WebhookConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for WebhookConfigError {}

pub struct WebhookActor<V, I> {
    config: WebhookConfig,
    marker: PhantomData<fn() -> (V, I)>,
}

impl<V, I> WebhookActor<V, I> {
    pub fn config(&self) -> &WebhookConfig {
        &self.config
    }
}

impl<V: Clone, I: Clone + Ord> EditableActor for WebhookActor<V, I> {
    type StateVersion = V;
    type EffectId = I;
}

impl<T> EmittingActor<T, ProductPayload> for WebhookActor<T::StateVersion, T::EffectId>
where
    T: ActorTypes<Payload = ProductPayload>,
{
    fn on_event(
        &mut self,
        input: &ActorInput<T::Event>,
        _context: &ActorContext<'_, T::Stream, T::Grants>,
    ) -> ActorEffects<ProductPayload> {
        ActorEffects::singleton(ActorEffect::Emit {
            port: input.inlet().clone(),
            payload: input.payload::<T>().clone(),
            key: None,
            result: input.result().clone(),
        })
    }
}

pub struct WebhookFactory<T>(PhantomData<fn() -> T>);

impl<T> EmittingActorFactory<ProductPayload> for WebhookFactory<T>
where
    T: ActorTypes<Payload = ProductPayload>,
{
    const TYPE: ActorType = ActorType::Webhook;
    const DISPOSITION: circular_runtime::EditDisposition =
        circular_runtime::EditDisposition::Restarts;
    const CHECKPOINTS: bool = false;
    type Grants = T::Grants;
    type Types = T;
    type Instance = WebhookActor<T::StateVersion, T::EffectId>;
    type Error = WebhookConfigError;

    fn create(
        config: &FoldedConfig,
        _grants: &Self::Grants,
    ) -> Result<Self::Instance, Self::Error> {
        Ok(WebhookActor {
            config: WebhookConfig::from_folded(config)?,
            marker: PhantomData,
        })
    }
}

pub(crate) fn judge(
    config: &FoldedConfig,
    _inlets: &crate::inlet_shapes::ResolvedInletShapes,
) -> Result<(), WebhookConfigError> {
    WebhookConfig::from_folded(config).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn webhook_binding_requires_the_exact_granted_address() {
        let config = WebhookConfig::from_value(
            &Value::object([("listen", Value::string("127.0.0.1:32180"))]).unwrap(),
        )
        .unwrap();
        let grant = circular_runtime::NetworkListenGrant::network_listen(
            "127.0.0.1:32181".parse().unwrap(),
        );
        assert!(config.granted_listen(None).is_err());
        assert!(config.granted_listen(Some(&grant)).is_err());
        let grant = circular_runtime::NetworkListenGrant::network_listen(config.listen());
        assert_eq!(
            config.granted_listen(Some(&grant)).unwrap(),
            *grant.parameters()
        );
    }

    #[test]
    fn webhook_config_validates_loopback_listen_optional_path_and_bearer_secret() {
        let minimal = Value::object([("listen", Value::string("127.0.0.1:32180"))]).unwrap();
        let parsed = WebhookConfig::from_value(&minimal).unwrap();
        assert_eq!(
            parsed.listen(),
            SocketAddr::from((Ipv4Addr::LOCALHOST, 32180))
        );
        assert_eq!(parsed.path(), "/");
        assert_eq!(parsed.bearer_secret(), None);

        let full = Value::object([
            ("listen", Value::string("[::1]:32181")),
            ("path", Value::string("/alerts/grafana")),
            ("bearer_secret", Value::string("webhook.bearer")),
        ])
        .unwrap();
        let parsed = WebhookConfig::from_value(&full).unwrap();
        assert_eq!(
            parsed.listen(),
            SocketAddr::from((Ipv6Addr::LOCALHOST, 32181))
        );
        assert_eq!(parsed.path(), "/alerts/grafana");
        assert_eq!(parsed.bearer_secret(), Some("webhook.bearer"));

        for bad_listen in ["0.0.0.0:32180", "[::]:32180", "127.0.0.1:0", "localhost:80"] {
            let value = Value::object([("listen", Value::string(bad_listen))]).unwrap();
            assert_eq!(
                WebhookConfig::from_value(&value).unwrap_err().slot,
                Some("listen"),
                "{bad_listen}"
            );
        }

        for bad_path in ["", "alerts", "/alerts?x=1", "/alerts#frag", "/a b"] {
            let value = Value::object([
                ("listen", Value::string("127.0.0.1:32180")),
                ("path", Value::string(bad_path)),
            ])
            .unwrap();
            assert_eq!(
                WebhookConfig::from_value(&value).unwrap_err().slot,
                Some("path"),
                "{bad_path}"
            );
        }

        for bad_secret in ["", ".", "..", "nested/secret", "space name"] {
            let value = Value::object([
                ("listen", Value::string("127.0.0.1:32180")),
                ("bearer_secret", Value::string(bad_secret)),
            ])
            .unwrap();
            assert_eq!(
                WebhookConfig::from_value(&value).unwrap_err().slot,
                Some("bearer_secret"),
                "{bad_secret}"
            );
        }
    }
}
