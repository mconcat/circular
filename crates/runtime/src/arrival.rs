//! Recorded arrival origins and actor-vector replay cuts.

use circular_core::{ArrivalIndex, ProducerIdentity, RevisionEpochId, Stamp};
use circular_plan::{ActorId, EdgeId, ScopeId, SystemActor};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum ArrivalOrigin<P, C, T>
where
    P: ProducerIdentity,
{
    EdgeDelivery { edge: EdgeId, stamp: Stamp<P> },
    TimerFire { timer: T },
    EffectOutcome { correlation: C },
    ExternalInject { origin: ExternalOrigin },
    Capability {
        sender: CapabilitySender,
        life: (),
        question: CapabilityQuestion,
        right: CapabilityRight,
        correlation: Option<ArrivalIndex>,
    },
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CapabilitySender {
    Session {
        writer_scope: ScopeId,
    },
    System(SystemActor),
    Actor(ActorId),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CapabilityQuestion {
    Request(Box<[u8]>),
    Revision(RevisionEpochId),
    Arrival(ArrivalIndex),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum CapabilityRight {
    Edit { scope: ScopeId },
    Accepted,
    Answer,
}

impl CapabilityRight {
    #[must_use]
    pub const fn is_answer(&self) -> bool {
        matches!(self, Self::Answer)
    }
}

impl<P, C, T> ArrivalOrigin<P, C, T>
where
    P: ProducerIdentity,
{
    #[must_use]
    pub const fn producer_stamp(&self) -> Option<&Stamp<P>> {
        match self {
            Self::EdgeDelivery { stamp, .. } => Some(stamp),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ExternalOrigin(Box<[u8]>);

impl ExternalOrigin {
    pub fn try_new(bytes: impl Into<Box<[u8]>>) -> Result<Self, EmptyExternalOrigin> {
        let bytes = bytes.into();
        if bytes.is_empty() {
            Err(EmptyExternalOrigin)
        } else {
            Ok(Self(bytes))
        }
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EmptyExternalOrigin;

impl fmt::Display for EmptyExternalOrigin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("external injection target cannot be empty")
    }
}

impl std::error::Error for EmptyExternalOrigin {}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LogCut {
    components: BTreeMap<ActorId, ArrivalIndex>,
}

impl LogCut {
    #[must_use]
    pub fn new(components: impl IntoIterator<Item = (ActorId, ArrivalIndex)>) -> Self {
        Self {
            components: components.into_iter().collect(),
        }
    }

    #[must_use]
    pub fn empty() -> Self {
        Self {
            components: BTreeMap::new(),
        }
    }

    #[must_use]
    pub fn get(&self, actor: &ActorId) -> Option<ArrivalIndex> {
        self.components.get(actor).copied()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.components.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
    }

    pub fn components(&self) -> impl Iterator<Item = (&ActorId, ArrivalIndex)> {
        self.components.iter().map(|(actor, index)| (actor, *index))
    }

    #[must_use]
    pub fn precedes(&self, other: &Self) -> Option<bool> {
        if self.components.len() != other.components.len() {
            return None;
        }
        let mut all_le = true;
        for (actor, index) in &self.components {
            let their = other.components.get(actor)?;
            if index > their {
                all_le = false;
            }
        }
        Some(all_le)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_core::RecordedInstant;
    use circular_plan::{ActorId, Name, NamedActorId, ScopeId};

    fn actor(name: &str) -> ActorId {
        NamedActorId::new(ScopeId::root(), Name::from_normalized(name)).as_actor_id()
    }

    fn timer(id: u64) -> ArrivalOrigin<ActorId, u64, u64> {
        ArrivalOrigin::TimerFire { timer: id }
    }

    #[test]
    fn only_edge_delivery_carries_a_producer_stamp() {
        let fire: ArrivalOrigin<ActorId, u64, u64> = timer(1);
        assert!(fire.producer_stamp().is_none());

        let outcome: ArrivalOrigin<ActorId, u64, u64> =
            ArrivalOrigin::EffectOutcome { correlation: 7 };
        assert!(outcome.producer_stamp().is_none());

        let injected: ArrivalOrigin<ActorId, u64, u64> = ArrivalOrigin::ExternalInject {
            origin: ExternalOrigin::try_new(vec![1u8]).expect("origin"),
        };
        assert!(injected.producer_stamp().is_none());
    }

    #[test]
    fn external_origin_rejects_empty_designation() {
        assert_eq!(
            ExternalOrigin::try_new(Vec::new()),
            Err(EmptyExternalOrigin)
        );
    }

    #[test]
    fn log_cut_compares_component_wise() {
        let early = LogCut::new([
            (actor("a"), ArrivalIndex::new(1)),
            (actor("b"), ArrivalIndex::new(3)),
        ]);
        let late = LogCut::new([
            (actor("a"), ArrivalIndex::new(2)),
            (actor("b"), ArrivalIndex::new(5)),
        ]);
        assert_eq!(early.precedes(&late), Some(true));
        assert_eq!(late.precedes(&early), Some(false));

        let crossed = LogCut::new([
            (actor("a"), ArrivalIndex::new(4)),
            (actor("b"), ArrivalIndex::new(0)),
        ]);
        assert_eq!(early.precedes(&crossed), Some(false));
        assert_eq!(crossed.precedes(&early), Some(false));

        let narrower = LogCut::new([(actor("a"), ArrivalIndex::new(1))]);
        assert_eq!(
            early.precedes(&narrower),
            None,
            "with different actor sets, the comparison is undefined"
        );
    }

    #[test]
    fn absent_component_is_not_read_as_first() {
        let cut = LogCut::new([(actor("a"), ArrivalIndex::new(2))]);
        assert_eq!(cut.get(&actor("a")), Some(ArrivalIndex::new(2)));
        assert_eq!(cut.get(&actor("b")), None);
    }

    #[test]
    fn reversed_instants_do_not_silently_fold_to_zero() {
        let later = RecordedInstant::from_millis(10);
        let earlier = RecordedInstant::from_millis(40);
        assert_eq!(later.interval_since(earlier), None);
    }
}
