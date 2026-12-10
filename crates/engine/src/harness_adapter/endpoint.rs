//! Endpoint construction from the harness's already resolved settings.
use super::{DeclarationError, HarnessSettings, Section, error};
use crate::execution_profile::PeerAdapterFactory;
use crate::harness_session::SessionBinding;
use circular_runtime::PeerAdapterName;
pub(super) type EndpointConstructor = fn(
    PeerAdapterName,
    &HarnessSettings,
    Option<&SessionBinding>,
) -> Result<PeerAdapterFactory, String>;

pub struct EndpointDeclaration {
    name: PeerAdapterName,
    bridge: EndpointConstructor,
    pub(crate) resume: super::ResumeFold,
}
impl EndpointDeclaration {
    pub(super) fn parse(
        name: &str,
        item: &toml_edit::Item,
        settings: &[super::settings::DeclaredSetting],
    ) -> Result<Self, DeclarationError> {
        let root = Section::of(item, "endpoint", &["bridge"])?;
        let (bridge, resume, references) = super::protocol(&root.string("bridge")?)
            .and_then(|protocol| protocol.endpoint)
            .ok_or_else(|| error("endpoint bridge does not match its registered constructor"))?;
        for reference in references {
            reference.validate(settings, "endpoint.bridge")?;
        }
        Ok(Self {
            name: PeerAdapterName::try_new(name).map_err(|failure| error(failure.to_string()))?,
            bridge,
            resume,
        })
    }
    pub fn name(&self) -> &str {
        self.name.as_str()
    }
    pub fn factory(
        &self,
        settings: &HarnessSettings,
        session: Option<&SessionBinding>,
    ) -> Result<PeerAdapterFactory, String> {
        (self.bridge)(self.name.clone(), settings, session)
    }
}
