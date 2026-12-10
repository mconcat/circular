
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InjectionLookup {
    Started,
    Awaiting,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InjectionLedger<M, K> {
    in_flight: BTreeSet<(M, K)>,
}

impl<M, K> InjectionLedger<M, K>
where
    M: Clone + Ord,
    K: Clone + Ord,
{
    #[must_use]
    pub const fn new() -> Self {
        Self {
            in_flight: BTreeSet::new(),
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.in_flight.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.in_flight.is_empty()
    }

    pub fn begin(&mut self, mount: M, key: K) -> InjectionLookup {
        if self.in_flight.insert((mount, key)) {
            InjectionLookup::Started
        } else {
            InjectionLookup::Awaiting
        }
    }

    pub fn finish(&mut self, mount: &M, key: &K) -> bool {
        self.in_flight.remove(&(mount.clone(), key.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        EventInjectionVerb, FeatureSet, KindRegistration, Partition, SessionRole, SessionRoles,
        TransportTrust, accepts,
    };

    #[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
    struct Scope;

    impl crate::ScopeCoverage for Scope {
        fn covers(&self, _target: &Self) -> bool {
            true
        }
    }

    fn features() -> FeatureSet<u8> {
        FeatureSet::try_new([
            (Partition::SessionMechanics, 0),
            (Partition::Declaration, 0),
            (Partition::Query, 0),
            (Partition::Subscription, 0),
            (Partition::EventInjection, 0),
            (Partition::LedgerTransition, 0),
            (Partition::ReplayControl, 0),
            (Partition::Experimental, 0),
        ])
        .expect("a complete capability set without duplicates")
    }

    #[test]
    fn role_rejection_happens_before_the_injection_table_changes() {
        let registration =
            KindRegistration::<_, Scope, ()>::event_injection(EventInjectionVerb::Inject, 0_u8)
                .expect("request verb");
        let reader = SessionRoles::<Scope>::reader_only();
        let mut table = InjectionLedger::<&str, &str>::new();

        if accepts(
            &registration,
            &reader,
            TransportTrust::LocalOwner,
            &features(),
        ) {
            table.begin("mount", "key");
        }
        assert!(table.is_empty());

        let operator = reader.with_role(SessionRole::Operator);
        assert!(accepts(
            &registration,
            &operator,
            TransportTrust::Remote,
            &features(),
        ));
        assert_eq!(table.begin("mount", "key"), InjectionLookup::Started);
    }

    #[test]
    fn a_finished_injection_leaves_no_in_flight_entry() {
        let mut table = InjectionLedger::new();
        table.begin("mount", "bad");
        assert!(table.finish(&"mount", &"bad"));
        assert!(table.is_empty());
        assert_eq!(table.begin("mount", "bad"), InjectionLookup::Started);
    }
}
