//! Journal usage and ceiling transitions owned by the group-commit writer.

use circular_core::Value;
use circular_core::{RecordedInstant, RevisionEpochId};
use circular_plan::NamedActorId;
use circular_protocol::actor_events::{
    ActorHealthReason, ActorHealthReasonCode, ActorHealthState, ActorHealthTransition,
};
#[cfg(test)]
use circular_store::JournalView;
use circular_store::{
    BoundaryFact, ClassKey, ObservationFact, ObservationKey, ProductStore, Record,
};
use tokio::sync::mpsc;

const MIB: u64 = 1024 * 1024;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RuntimeArrivalLimits {
    pub(crate) arrivals_max_bytes: u64,
    pub(crate) arrivals_max_records: u64,
    pub(crate) total_max_bytes: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct JournalMeasure {
    pub(crate) bytes: u64,
    pub(crate) records: u64,
    pub(crate) file_bytes: u64,
    pub(crate) limits: RuntimeArrivalLimits,
}

impl JournalMeasure {
    pub(crate) fn of(
        journal: &engine::ProductDurableArrivalJournal,
        limits: RuntimeArrivalLimits,
    ) -> Result<Self, String> {
        let usage = journal.usage();
        Ok(Self {
            bytes: usage.bytes,
            records: usage.records,
            file_bytes: journal.file_bytes()?,
            limits,
        })
    }

    pub(crate) const fn exceeded(&self) -> Option<circular_actors::FailureDetail> {
        engine::activation_detail::journal::exceeded(
            self.bytes > self.limits.arrivals_max_bytes,
            self.records > self.limits.arrivals_max_records,
            self.file_bytes > self.limits.total_max_bytes,
        )
    }

    pub(crate) fn message(&self) -> String {
        format!(
            "arrival journal: {} bytes (arrivals_max_bytes {}), {} records (arrivals_max_records {}). Journal files: {} bytes (total_max {}). Input is still accepted and recorded. The full journal is retained",
            self.bytes,
            self.limits.arrivals_max_bytes,
            self.records,
            self.limits.arrivals_max_records,
            self.file_bytes,
            self.limits.total_max_bytes,
        )
    }

    pub(crate) fn value(&self) -> Result<Value, String> {
        Value::object([
            ("bytes", Value::UInt(self.bytes)),
            ("file_bytes", Value::UInt(self.file_bytes)),
            ("records", Value::UInt(self.records)),
            (
                "arrivals_max_bytes",
                Value::UInt(self.limits.arrivals_max_bytes),
            ),
            (
                "arrivals_max_records",
                Value::UInt(self.limits.arrivals_max_records),
            ),
            ("total_max_bytes", Value::UInt(self.limits.total_max_bytes)),
        ])
        .map_err(|error| format!("journal usage: {error:?}"))
    }
}

impl RuntimeArrivalLimits {
    pub(crate) fn from_mib(
        arrivals_max_mib: u64,
        arrivals_max_records: u64,
        total_max_mib: u64,
    ) -> Result<Self, String> {
        let arrivals_max_bytes = arrivals_max_mib.checked_mul(MIB).ok_or_else(|| {
            "runtime_arrivals.arrivals_max_mib exceeds the byte domain".to_owned()
        })?;
        let total_max_bytes = total_max_mib
            .checked_mul(MIB)
            .ok_or_else(|| "runtime_arrivals.total_max_mib exceeds the byte domain".to_owned())?;
        Ok(Self {
            arrivals_max_bytes,
            arrivals_max_records,
            total_max_bytes,
        })
    }
}

/// One changed combination, sent to System in commit order. Every change is a fact to record;
/// the channel does not coalesce them. Changes are bounded: three axes, and a combination only
/// changes when an axis crosses.
#[derive(Clone)]
pub(crate) struct JournalCeilingChange {
    pub(crate) revision: RevisionEpochId,
    pub(crate) actor: NamedActorId,
    pub(crate) exceeded: Option<circular_actors::FailureDetail>,
    pub(crate) since: RecordedInstant,
}

impl JournalCeilingChange {
    pub(crate) fn fact(self) -> crate::kernel::system::DaemonFact {
        let (state, reason) = match self.exceeded {
            Some(detail) => (
                ActorHealthState::Backpressure,
                Some(ActorHealthReason {
                    code: ActorHealthReasonCode::Capacity,
                    detail: detail.to_value(),
                }),
            ),
            None => (ActorHealthState::Running, None),
        };
        crate::kernel::system::DaemonFact::Health {
            actor: self.actor,
            state,
            reason,
            since: self.since,
        }
    }
}

pub(crate) fn ceiling_code(transition: &ActorHealthTransition) -> Option<&str> {
    if transition.state != ActorHealthState::Backpressure {
        return None;
    }
    let reason = transition.reason.as_ref()?;
    if reason.code != ActorHealthReasonCode::Capacity {
        return None;
    }
    match reason.detail.as_object()?.get("code")? {
        Value::String(code) => Some(code.as_str()),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) fn recorded_journal_ceiling(
    records: &JournalView,
    actor: &NamedActorId,
) -> Result<Option<String>, String> {
    Ok(fold_journal_ceiling(records, actor)?.code)
}

pub(crate) struct JournalCeilingPrefix {
    owner: circular_protocol::declaration_payload::PlanActorKey,
    code: Option<String>,
    instant: Option<(RecordedInstant, RevisionEpochId)>,
}

/// Fold the recorded ceiling and latest display instant in one pass over the prefix.
#[cfg(test)]
fn fold_journal_ceiling(
    records: &JournalView,
    actor: &NamedActorId,
) -> Result<JournalCeilingPrefix, String> {
    let mut recorded = JournalCeilingPrefix::new(actor)?;
    for row in records.all_rows()? {
        recorded.retain(&row?.record())?;
    }
    Ok(recorded)
}

impl JournalCeilingPrefix {
    pub(crate) fn new(actor: &NamedActorId) -> Result<Self, String> {
        let owner = circular_protocol::declaration_payload::decode_plan_actor_key(
            circular_store::named_actor_value(actor).map_err(|error| format!("{error:?}"))?,
        )
        .map_err(|error| format!("{error:?}"))?;
        Ok(Self {
            owner,
            code: None,
            instant: None,
        })
    }

    pub(crate) fn restore(
        actor: &NamedActorId,
        code: Option<String>,
        instant: Option<(RecordedInstant, RevisionEpochId)>,
    ) -> Result<Self, String> {
        let mut prefix = Self::new(actor)?;
        prefix.code = code;
        prefix.instant = instant;
        Ok(prefix)
    }

    pub(crate) fn retain(&mut self, record: &Record<ProductStore>) -> Result<(), String> {
        retain_instant(&mut self.instant, record);
        let Record::Observation(observation) = record else {
            return Ok(());
        };
        let ClassKey::Observation(ObservationKey::StreamItem(_, _, item)) =
            observation.header().key()
        else {
            return Ok(());
        };
        if item.kind() != &circular_core::BuiltinObservationName::DiagnosticOccurrence {
            return Ok(());
        }
        let ObservationFact::Diagnostic(payload) = observation.fact() else {
            return Ok(());
        };
        let body = circular_core::decode(
            payload.body(),
            circular_core::Ceilings::for_boundary(circular_core::Boundary::Journal),
        )
        .map_err(|error| format!("journal health diagnostic: {error:?}"))?;
        if !matches!(body.as_object().and_then(|fields| fields.get("kind")), Some(Value::String(kind)) if kind == crate::ACTOR_HEALTH_TRANSITION_KIND)
        {
            return Ok(());
        }
        let transition = circular_protocol::actor_events::decode_actor_health_transition(body)
            .map_err(|error| format!("journal health transition: {error:?}"))?
            .ok_or("recorded diagnostic is not a health transition")?;
        if transition.actor == self.owner {
            self.code = ceiling_code(&transition).map(str::to_owned);
        }
        Ok(())
    }
}

fn retain_instant(
    instant: &mut Option<(RecordedInstant, RevisionEpochId)>,
    record: &Record<ProductStore>,
) {
    let at = record.header().at();
    let since = match record {
        Record::Boundary(boundary) => match boundary.fact() {
            BoundaryFact::Arrival { observed_at, .. }
            | BoundaryFact::Admission { observed_at, .. } => *observed_at,
            _ => RecordedInstant::from_millis(at.physical_time().get()),
        },
        _ => match record.header().key() {
            ClassKey::Observation(ObservationKey::StreamItem(_, bucket, _)) => {
                RecordedInstant::from_millis(bucket.millis())
            }
            _ => RecordedInstant::from_millis(at.physical_time().get()),
        },
    };
    let since = instant.map_or(since, |(previous, _)| previous.max(since));
    *instant = Some((since, at.revision()));
}

/// The writer owns the comparison, its immutable limits, and a send-only hand to System.
/// Every commit uses the greatest display instant recorded so far, including commits without record rows.
pub(super) struct JournalCeiling {
    limits: RuntimeArrivalLimits,
    actor: NamedActorId,
    sent_last: Option<String>,
    committed_last: JournalCeilingPrefix,
    changes: mpsc::UnboundedSender<JournalCeilingChange>,
    diagnostics: crate::diagnostics::Diagnostics,
}

impl JournalCeiling {
    pub(super) fn new(
        limits: RuntimeArrivalLimits,
        actor: NamedActorId,
        recorded: JournalCeilingPrefix,
        changes: mpsc::UnboundedSender<JournalCeilingChange>,
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> Self {
        Self {
            limits,
            actor,
            sent_last: recorded.code.clone(),
            committed_last: recorded,
            changes,
            diagnostics,
        }
    }

    /// The display instant comes from committed records, never a clock read.
    pub(super) fn retain(&mut self, record: &Record<ProductStore>) -> Result<(), String> {
        self.committed_last.retain(record)
    }

    pub(super) fn snapshot(&self) -> (Option<String>, Option<(RecordedInstant, RevisionEpochId)>) {
        (
            self.committed_last.code.clone(),
            self.committed_last.instant,
        )
    }

    pub(super) fn measure(
        &mut self,
        usage: super::ProductArrivalJournalUsage,
        path: &std::path::Path,
    ) {
        let Some((since, revision)) = self.committed_last.instant else {
            return;
        };
        let file_bytes = match crate::state_journal::state_journal_file_bytes(path) {
            Ok(bytes) => bytes,
            Err(error) => {
                self.diagnostics.send(format!(
                    "circular: journal ceiling could not be measured: {error}"
                ));
                return;
            }
        };
        let measure = JournalMeasure {
            bytes: usage.bytes,
            records: usage.records,
            file_bytes,
            limits: self.limits,
        };
        let exceeded = measure.exceeded();
        if self.sent_last.as_deref() == exceeded.map(circular_actors::FailureDetail::code) {
            return;
        }
        self.sent_last = exceeded.map(|detail| detail.code().to_owned());
        let _ = self.changes.send(JournalCeilingChange {
            revision,
            actor: self.actor.clone(),
            exceeded,
            since,
        });
        match exceeded {
            Some(detail) => self.diagnostics.send(format!(
                "circular: journal ceiling exceeded ({}): {}",
                detail.code(),
                measure.message()
            )),
            None => self.diagnostics.send(format!(
                "circular: journal is back under its ceilings: {}",
                measure.message()
            )),
        }
    }
}
