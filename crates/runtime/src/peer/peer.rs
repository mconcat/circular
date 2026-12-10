use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use super::ids::*;

/// Provider-owned fields retained for round trips and diagnostics but not interpreted by Core.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OpaqueProviderFields(BTreeMap<Box<str>, Box<[u8]>>);

impl OpaqueProviderFields {
    #[must_use]
    pub const fn empty() -> Self {
        Self(BTreeMap::new())
    }

    pub fn try_new<I, K, V>(entries: I) -> Result<Self, ProviderFieldsError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<Box<str>>,
        V: Into<Box<[u8]>>,
    {
        let mut fields = BTreeMap::new();
        for (key, value) in entries {
            let key = key.into();
            validate_label(&key).map_err(ProviderFieldsError::InvalidKey)?;
            if fields.insert(key.clone(), value.into()).is_some() {
                return Err(ProviderFieldsError::DuplicateKey(key));
            }
        }
        Ok(Self(fields))
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &[u8])> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_ref(), value.as_ref()))
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProviderFieldsError {
    InvalidKey(PeerTextError),
    DuplicateKey(Box<str>),
}

impl fmt::Display for ProviderFieldsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKey(error) => write!(formatter, "invalid provider field key: {error}"),
            Self::DuplicateKey(key) => write!(formatter, "duplicate provider field key {key:?}"),
        }
    }
}

impl Error for ProviderFieldsError {}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PeerAddress {
    adapter: PeerAdapterName,
    realm: PeerRealmId,
    peer: PeerId,
}

impl PeerAddress {
    #[must_use]
    pub const fn new(adapter: PeerAdapterName, realm: PeerRealmId, peer: PeerId) -> Self {
        Self {
            adapter,
            realm,
            peer,
        }
    }

    #[must_use]
    pub const fn adapter(&self) -> &PeerAdapterName {
        &self.adapter
    }

    #[must_use]
    pub const fn realm(&self) -> &PeerRealmId {
        &self.realm
    }

    #[must_use]
    pub const fn peer(&self) -> &PeerId {
        &self.peer
    }
}
