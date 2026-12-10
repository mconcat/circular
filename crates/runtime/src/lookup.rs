
use crate::EffectOutcome;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum DivergenceKind {
    KeyMiss,
    TermMismatch,
    ContentMiss,
}

use circular_core::ArrivalIndex;
use circular_plan::ActorId;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LookupKey {
    Strict,
    Content,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LoggedOutcome<I, T> {
    term: T,
    outcome: EffectOutcome<I>,
}

impl<I, T> LoggedOutcome<I, T> {
    #[must_use]
    pub const fn new(term: T, outcome: EffectOutcome<I>) -> Self {
        Self { term, outcome }
    }

    #[must_use]
    pub const fn term(&self) -> &T {
        &self.term
    }

    #[must_use]
    pub const fn outcome(&self) -> &EffectOutcome<I> {
        &self.outcome
    }
}

#[derive(Debug, Eq, PartialEq)]
pub enum LookupResult<'log, I> {
    Found {
        at: ArrivalIndex,
        outcome: &'log EffectOutcome<I>,
    },
    Diverged(DivergenceKind),
}

impl<I> Clone for LookupResult<'_, I> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<I> Copy for LookupResult<'_, I> {}

impl<'log, I> LookupResult<'log, I> {
    #[must_use]
    pub const fn is_found(&self) -> bool {
        matches!(self, Self::Found { .. })
    }

    #[must_use]
    pub const fn at(&self) -> Option<ArrivalIndex> {
        match self {
            Self::Found { at, .. } => Some(*at),
            Self::Diverged(_) => None,
        }
    }

    #[must_use]
    pub const fn outcome(&self) -> Option<&'log EffectOutcome<I>> {
        match self {
            Self::Found { outcome, .. } => Some(outcome),
            Self::Diverged(_) => None,
        }
    }

    #[must_use]
    pub const fn divergence(&self) -> Option<DivergenceKind> {
        match self {
            Self::Found { .. } => None,
            Self::Diverged(kind) => Some(*kind),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ConsumedSet {
    refs: BTreeSet<ArrivalIndex>,
}

impl ConsumedSet {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            refs: BTreeSet::new(),
        }
    }

    #[must_use]
    pub fn contains(&self, at: ArrivalIndex) -> bool {
        self.refs.contains(&at)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.refs.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.refs.is_empty()
    }

    pub fn refs(&self) -> impl Iterator<Item = ArrivalIndex> + '_ {
        self.refs.iter().copied()
    }

    fn mark(&mut self, at: ArrivalIndex) -> bool {
        self.refs.insert(at)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutcomeLogBuildError<I> {
    DuplicateArrivalIndex(ArrivalIndex),
    DuplicateCorrelation(I),
}

impl<I: fmt::Debug> fmt::Display for OutcomeLogBuildError<I> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateArrivalIndex(at) => {
                write!(formatter, "duplicate arrival ordinal {}", at.get())
            }
            Self::DuplicateCorrelation(key) => {
                write!(formatter, "correlation key {key:?} received two outcomes")
            }
        }
    }
}

impl<I: fmt::Debug> std::error::Error for OutcomeLogBuildError<I> {}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutcomeLog<I, T> {
    actor: ActorId,
    records: BTreeMap<ArrivalIndex, LoggedOutcome<I, T>>,
    by_key: BTreeMap<I, ArrivalIndex>,
}

impl<I: Clone + Ord, T> OutcomeLog<I, T> {
    pub fn try_new(
        actor: ActorId,
        records: impl IntoIterator<Item = (ArrivalIndex, LoggedOutcome<I, T>)>,
    ) -> Result<Self, OutcomeLogBuildError<I>> {
        let mut by_index = BTreeMap::new();
        let mut by_key = BTreeMap::new();
        for (at, record) in records {
            let key = record.outcome.correlation().clone();
            if by_key.insert(key.clone(), at).is_some() {
                return Err(OutcomeLogBuildError::DuplicateCorrelation(key));
            }
            if by_index.insert(at, record).is_some() {
                return Err(OutcomeLogBuildError::DuplicateArrivalIndex(at));
            }
        }
        Ok(Self {
            actor,
            records: by_index,
            by_key,
        })
    }

    #[must_use]
    pub const fn actor(&self) -> &ActorId {
        &self.actor
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    #[must_use]
    pub fn get(&self, at: ArrivalIndex) -> Option<&LoggedOutcome<I, T>> {
        self.records.get(&at)
    }

    pub fn refs(&self) -> impl Iterator<Item = ArrivalIndex> + '_ {
        self.records.keys().copied()
    }

    pub fn records(&self) -> impl Iterator<Item = (ArrivalIndex, &LoggedOutcome<I, T>)> + '_ {
        self.records.iter().map(|(at, record)| (*at, record))
    }

    pub fn residual<'a>(
        &'a self,
        consumed: &'a ConsumedSet,
    ) -> impl Iterator<Item = (ArrivalIndex, &'a LoggedOutcome<I, T>)> + 'a {
        self.records()
            .filter(move |(at, _)| !consumed.contains(*at))
    }
}

impl<I: Ord, T: Eq> OutcomeLog<I, T> {
    pub fn strict(&self, key: &I, term: &T) -> LookupResult<'_, I> {
        let Some(at) = self.by_key.get(key).copied() else {
            return LookupResult::Diverged(DivergenceKind::KeyMiss);
        };
        let record = self.records.get(&at).expect(
            "the correlation key index and the sequence index come from the same record set",
        );
        if record.term == *term {
            LookupResult::Found {
                at,
                outcome: &record.outcome,
            }
        } else {
            LookupResult::Diverged(DivergenceKind::TermMismatch)
        }
    }

    pub fn content(&self, term: &T, consumed: &mut ConsumedSet) -> LookupResult<'_, I> {
        for (at, record) in &self.records {
            if consumed.contains(*at) || record.term != *term {
                continue;
            }
            consumed.mark(*at);
            return LookupResult::Found {
                at: *at,
                outcome: &record.outcome,
            };
        }
        LookupResult::Diverged(DivergenceKind::ContentMiss)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EffectFailure, OutcomePayload};
    use circular_plan::{Name, NamedActorId, ScopeId};

    fn actor(name: &str) -> ActorId {
        NamedActorId::new(ScopeId::root(), Name::from_normalized(name)).as_actor_id()
    }

    fn at(index: u64) -> ArrivalIndex {
        ArrivalIndex::new(index)
    }

    fn ok(correlation: u64, written: u64) -> EffectOutcome<u64> {
        EffectOutcome::new(correlation, Ok(OutcomePayload::WrittenLength(written)))
    }

    fn record(correlation: u64, term: &str, written: u64) -> LoggedOutcome<u64, String> {
        LoggedOutcome::new(term.to_owned(), ok(correlation, written))
    }

    fn log(
        entries: impl IntoIterator<Item = (u64, u64, &'static str, u64)>,
    ) -> OutcomeLog<u64, String> {
        OutcomeLog::try_new(
            actor("a"),
            entries
                .into_iter()
                .map(|(index, correlation, term, written)| {
                    (at(index), record(correlation, term, written))
                }),
        )
        .expect("unique sequence and unique correlation key")
    }

    #[test]
    fn strict_requires_both_the_key_and_the_term() {
        let log = log([(0, 7, "write", 5)]);

        let found = log.strict(&7, &"write".to_owned());
        assert_eq!(found.at(), Some(at(0)));
        assert_eq!(found.outcome().expect("success payload"), &ok(7, 5));

        assert_eq!(
            log.strict(&7, &"changed".to_owned()).divergence(),
            Some(DivergenceKind::TermMismatch),
            "a matching key with a different term must yield a term mismatch"
        );
        assert_eq!(
            log.strict(&9, &"write".to_owned()).divergence(),
            Some(DivergenceKind::KeyMiss),
            "the original log has no entry for this key"
        );
    }

    #[test]
    fn content_takes_the_lowest_unconsumed_arrival_index() {
        let log = log([(0, 1, "write", 5), (3, 2, "write", 6), (7, 3, "read", 0)]);
        let mut consumed = ConsumedSet::new();

        assert_eq!(
            log.content(&"write".to_owned(), &mut consumed).at(),
            Some(at(0))
        );
        assert_eq!(
            log.content(&"write".to_owned(), &mut consumed).at(),
            Some(at(3)),
            "after the first match is consumed, the next lowest arrival index wins"
        );
        assert_eq!(
            log.content(&"write".to_owned(), &mut consumed).divergence(),
            Some(DivergenceKind::ContentMiss),
            "no matching term remains unconsumed"
        );
    }

    #[test]
    fn a_record_is_consumed_at_most_once() {
        let log = log([(0, 1, "write", 5)]);
        let mut consumed = ConsumedSet::new();

        assert!(log.content(&"write".to_owned(), &mut consumed).is_found());
        assert_eq!(consumed.len(), 1);
        assert!(!log.content(&"write".to_owned(), &mut consumed).is_found());
        assert_eq!(consumed.len(), 1, "divergence consumes nothing");
    }

    #[test]
    fn the_consumed_set_stays_within_the_log() {
        let log = log([(0, 1, "write", 5), (1, 2, "write", 6), (2, 3, "read", 0)]);
        let mut consumed = ConsumedSet::new();
        let refs: BTreeSet<_> = log.refs().collect();

        for term in ["write", "write", "write", "read", "read"] {
            let _ = log.content(&term.to_owned(), &mut consumed);
            assert!(
                consumed.refs().all(|at| refs.contains(&at)),
                "every consumed reference must occur in the log"
            );
            assert!(consumed.len() <= log.len());
        }
        assert_eq!(consumed.len(), 3, "only three hits marked records");
    }

    #[test]
    fn strict_never_touches_the_consumed_set() {
        let log = log([(0, 1, "write", 5)]);
        let mut consumed = ConsumedSet::new();

        assert!(log.content(&"write".to_owned(), &mut consumed).is_found());
        assert_eq!(
            log.strict(&1, &"write".to_owned()).at(),
            Some(at(0)),
            "a strict lookup still yields an already consumed record; the key makes it unique"
        );
    }

    #[test]
    fn lookups_are_deterministic_under_the_same_consumed_state() {
        let log = log([(0, 1, "write", 5), (1, 2, "write", 6)]);
        let mut left = ConsumedSet::new();
        let mut right = ConsumedSet::new();

        assert_eq!(
            log.content(&"write".to_owned(), &mut left).at(),
            log.content(&"write".to_owned(), &mut right).at()
        );
        assert_eq!(left, right);
    }

    #[test]
    fn content_lookup_is_independent_of_supplied_enumeration() {
        let ascending = log([(0, 1, "write", 5), (1, 2, "write", 6), (2, 3, "write", 7)]);
        let shuffled = log([(2, 3, "write", 7), (0, 1, "write", 5), (1, 2, "write", 6)]);

        let mut left = ConsumedSet::new();
        let mut right = ConsumedSet::new();
        for _ in 0..3 {
            let a = ascending.content(&"write".to_owned(), &mut left);
            let b = shuffled.content(&"write".to_owned(), &mut right);
            assert_eq!(a.at(), b.at());
            assert_eq!(a.outcome(), b.outcome());
        }
    }

    #[test]
    fn neither_key_splits_success_from_failure() {
        let failed = LoggedOutcome::new(
            "write".to_owned(),
            EffectOutcome::new(1_u64, Err(EffectFailure::EndpointGone)),
        );
        let log = OutcomeLog::try_new(actor("a"), [(at(0), failed)]).expect("one record");
        let mut consumed = ConsumedSet::new();

        assert!(
            log.strict(&1, &"write".to_owned()).is_found(),
            "the answer to a term whose original failed is also in the record, and the lookup yields it unchanged"
        );
        assert!(log.content(&"write".to_owned(), &mut consumed).is_found());
    }

    #[test]
    fn the_residual_is_the_log_minus_the_consumed_set() {
        let log = log([(0, 1, "write", 5), (1, 2, "read", 0), (2, 3, "write", 6)]);
        let mut consumed = ConsumedSet::new();

        let successes: Vec<_> = ["write", "read"]
            .into_iter()
            .filter_map(|term| log.content(&term.to_owned(), &mut consumed).at())
            .collect();
        assert_eq!(successes, vec![at(0), at(1)]);
        assert_eq!(
            consumed.refs().collect::<Vec<_>>(),
            successes,
            "the consumed multiset must match the multiset of successful lookups"
        );
        assert_eq!(
            log.residual(&consumed)
                .map(|(at, _)| at)
                .collect::<Vec<_>>(),
            vec![at(2)],
            "every unconsumed record must appear in the residual"
        );
    }

    #[test]
    fn the_residual_is_ordered_by_arrival_index() {
        let log = log([(5, 3, "c", 0), (1, 1, "a", 0), (3, 2, "b", 0)]);
        let consumed = ConsumedSet::new();
        assert_eq!(
            log.residual(&consumed)
                .map(|(at, _)| at)
                .collect::<Vec<_>>(),
            vec![at(1), at(3), at(5)]
        );
    }

    #[test]
    fn a_duplicated_correlation_key_is_rejected() {
        let error = OutcomeLog::try_new(
            actor("a"),
            [
                (at(0), record(7, "write", 5)),
                (at(1), record(7, "write", 6)),
            ],
        )
        .expect_err("duplicate correlation keys must be rejected");
        assert_eq!(error, OutcomeLogBuildError::DuplicateCorrelation(7));
    }

    #[test]
    fn a_duplicated_arrival_index_is_rejected() {
        let error = OutcomeLog::try_new(
            actor("a"),
            [
                (at(0), record(1, "write", 5)),
                (at(0), record(2, "write", 6)),
            ],
        )
        .expect_err("duplicate arrival indices must be rejected");
        assert_eq!(error, OutcomeLogBuildError::DuplicateArrivalIndex(at(0)));
    }
}
