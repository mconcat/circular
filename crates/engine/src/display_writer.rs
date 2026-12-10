
use circular_core::{
    BuiltinObservationName, EncodedPayload, NonZeroMillis, PayloadVersionTag, RecordedInstant,
    Stamp,
};
use circular_plan::{ActorId, NamedActorId};
use circular_store::{DisplayRecord, Record, RecordOrigin, StoreSchema};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DisplayCoordinate {
    name: BuiltinObservationName,
    subject: NamedActorId,
    bucket: NonZeroMillis,
    window: u64,
}

type DisplayAxis = (BuiltinObservationName, NamedActorId, NonZeroMillis);

fn display_axis(coordinate: &DisplayCoordinate) -> DisplayAxis {
    (
        coordinate.name(),
        coordinate.subject().clone(),
        coordinate.bucket(),
    )
}

impl DisplayCoordinate {
    #[must_use]
    pub fn at(
        name: BuiltinObservationName,
        subject: NamedActorId,
        bucket: NonZeroMillis,
        observed_at: RecordedInstant,
    ) -> Self {
        let width = bucket.get().get();
        Self {
            name,
            subject,
            bucket,
            window: observed_at.millis() / width,
        }
    }

    #[must_use]
    pub const fn window(&self) -> u64 {
        self.window
    }

    #[must_use]
    pub const fn name(&self) -> BuiltinObservationName {
        self.name
    }

    #[must_use]
    pub const fn bucket(&self) -> NonZeroMillis {
        self.bucket
    }

    #[must_use]
    pub const fn subject(&self) -> &NamedActorId {
        &self.subject
    }
}

pub struct DisplayCatalog<K> {
    minted: BTreeMap<DisplayAxis, K>,
    mint: Box<dyn FnMut(&DisplayCoordinate) -> K + Send>,
}

impl<K> core::fmt::Debug for DisplayCatalog<K> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("DisplayCatalog")
            .field("minted", &self.minted.len())
            .finish_non_exhaustive()
    }
}

impl<K: Clone> DisplayCatalog<K> {
    pub fn deriving(mint: impl FnMut(&DisplayCoordinate) -> K + Send + 'static) -> Self {
        Self {
            minted: BTreeMap::new(),
            mint: Box::new(mint),
        }
    }

    pub fn key_for(&mut self, coordinate: &DisplayCoordinate) -> K {
        let axis = display_axis(coordinate);
        if let Some(existing) = self.minted.get(&axis) {
            return existing.clone();
        }
        let issued = (self.mint)(coordinate);
        self.minted.insert(axis, issued.clone());
        issued
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.minted.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.minted.is_empty()
    }
}

pub fn project_display<S, V>(
    at: Stamp<ActorId>,
    key: S::DisplayKey,
    value: &V,
    encode: impl FnOnce(&V) -> Vec<u8>,
) -> Record<S>
where
    S: StoreSchema<Producer = ActorId, DisplayPayload = EncodedPayload>,
{
    Record::Display(DisplayRecord::new(
        at,
        RecordOrigin::Stream,
        key,
        EncodedPayload::new(PayloadVersionTag::FIRST, &encode(value)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_plan::{Name, ScopeId};

    fn coordinate(subject: &str, bucket_ms: u64, observed_at_ms: u64) -> DisplayCoordinate {
        DisplayCoordinate::at(
            BuiltinObservationName::Tally,
            NamedActorId::new(ScopeId::root(), Name::from_normalized(subject)),
            NonZeroMillis::new(bucket_ms).expect("positive bucket"),
            RecordedInstant::from_millis(observed_at_ms),
        )
    }

    #[test]
    fn catalog_reuses_one_key_across_windows_of_the_same_axis() {
        let mut catalog = DisplayCatalog::deriving(DisplayCoordinate::window);
        let first_window = coordinate("counter", 1_000, 100);
        let next_window = coordinate("counter", 1_000, 1_100);
        assert_ne!(first_window.window(), next_window.window());

        assert_eq!(catalog.key_for(&first_window), 0);
        assert_eq!(catalog.key_for(&next_window), 0);
        assert_eq!(catalog.len(), 1);
    }
}
