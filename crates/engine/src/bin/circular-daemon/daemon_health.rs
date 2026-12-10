
use std::{collections::BTreeMap, path::Path};

use crate::actor_records::{SelectedRecord, read_selected_records};
use circular_core::{Boundary, Ceilings, Stamp, Value};
use circular_protocol::actor_events::ActorHealthTransition;
use circular_protocol::declaration_payload::{QueryPage, Terminal};
use circular_store::{ObservationFact, Record, SqliteJournal};

/// Process-owned configuration observations, independent of root execution.
pub(crate) fn daemon_page(defaults: &[(Box<str>, u64)]) -> QueryPage {
    let defaults = defaults
        .iter()
        .map(|(key, value)| {
            Value::object([
                ("key", Value::string(key.as_ref())),
                ("value", Value::UInt(*value)),
            ])
            .unwrap()
        })
        .collect();
    QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor: Value::object([
            ("config_defaults", Value::Array(defaults)),
            ("version", Value::UInt(1)),
        ])
        .unwrap(),
        items: Vec::new(),
        terminal: circular_protocol::declaration_payload::Terminal::Complete,
    }
}

pub(crate) const DAEMON_HEALTH_QUERY: &str = "daemon.health";

/// Anchor body version. One number, so a reader never guesses which fields a
/// daemon of another vintage published.
const VERSION: u64 = 1;

use crate::kernel::system::{SystemBody, SystemFold};
use circular_protocol::lifecycle::LifecycleWord;

/// Facts this fold reads out of the arrival journal for one standing run.
#[derive(Default)]
struct RecordedHealth {
    /// Latest recorded transition per actor, keyed by the canonical encoding of
    /// its published identity so the answer's row order is deterministic.
    latest: BTreeMap<Vec<u8>, (Value, ActorHealthTransition, u64)>,
    dead_letter: Option<Stamp<circular_plan::ActorId>>,
    journal: Option<(ActorHealthTransition, u64)>,
}

/// The journal owner's identity as a health transition names it — the run's
/// health producer (`ledger::actor_health_producer`).
fn journal_owner() -> Result<circular_protocol::scope_identity::PlanActorKey, String> {
    let value = circular_store::named_actor_value(&crate::daemon::ledger::actor_health_producer())
        .map_err(|error| format!("journal owner identity: {error:?}"))?;
    circular_protocol::declaration_payload::decode_plan_actor_key(value)
        .map_err(|error| format!("journal owner identity: {error:?}"))
}

use crate::product_arrival_journal::ceiling_code;

#[cfg(test)]
fn recorded_journal_ceiling(
    records: &circular_store::JournalView,
) -> Result<Option<String>, String> {
    crate::product_arrival_journal::recorded_journal_ceiling(
        records,
        &crate::daemon::ledger::actor_health_producer(),
    )
}

fn journal_value(
    recorded: Option<&(ActorHealthTransition, u64)>,
    usage: Option<&crate::daemon::runtime_arrival_retention::JournalMeasure>,
) -> Result<Value, String> {
    let ceiling = match recorded {
        Some((transition, ordinal)) => match ceiling_code(transition) {
            Some(code) => Value::object([
                ("code", Value::string(code)),
                ("record", Value::UInt(*ordinal)),
                ("since_ms", Value::UInt(transition.since_ms)),
            ])
            .map_err(|error| format!("journal ceiling: {error:?}"))?,
            None => Value::Null,
        },
        None => Value::Null,
    };
    Value::object([
        ("ceiling", ceiling),
        (
            "usage",
            usage
                .map(crate::daemon::runtime_arrival_retention::JournalMeasure::value)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
    ])
    .map_err(|error| format!("journal: {error:?}"))
}

/// Read the latest record of each System kind within the published ordinal bound.
/// A live read takes the fold the standing System published instead.
pub(crate) fn system_fold(journal_path: &Path, through: u64) -> Result<SystemFold, String> {
    let journal = SqliteJournal::open_read_only_namespace(
        journal_path,
        engine::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
    )
    .map_err(|error| error.to_string())?;
    journal
        .read_transaction(|journal| {
            let mut selections = Vec::new();
            select_system(journal, through, &mut selections)?;
            fold_system_records(&read_selected_records(journal, selections)?)
        })
        .map_err(|error| error.to_string())?
}

fn select_system(
    journal: &SqliteJournal,
    through: u64,
    selections: &mut Vec<circular_store::SelectionAddress>,
) -> Result<(), String> {
    use circular_core::BuiltinObservationName as Kind;
    for kind in [
        Kind::SystemActivationOutcome,
        Kind::SystemRevisionAdoptionOutcome,
        Kind::SystemRecoveryOutcome,
        Kind::SystemPauseAccepted,
        Kind::SystemResumeAccepted,
    ] {
        selections.extend(
            journal
                .latest_selection(kind.tag(), 0, through)
                .map_err(|error| error.to_string())?,
        );
    }
    Ok(())
}

fn fold_system_records(records: &[SelectedRecord]) -> Result<SystemFold, String> {
    let mut fold = SystemFold::default();
    for (selection, record) in records {
        if (41..=45).contains(&selection.kind) {
            let body = SystemBody::read(record)?.ok_or("selected System record is unreadable")?;
            fold.apply(record.header().at(), &body);
        }
    }
    Ok(fold)
}

pub(crate) fn lifecycle_word(fold: &SystemFold) -> LifecycleWord {
    let receipts = [
        (&fold.last_activation, LifecycleWord::ActivationFailed),
        (
            &fold.last_revision_adoption,
            LifecycleWord::RevisionAdoptionFailed,
        ),
        (&fold.last_recovery, LifecycleWord::RecoveryFailed),
    ]
    .map(|(receipt, failed)| {
        receipt
            .as_ref()
            .map(|(at, result)| (at, result.is_ok(), failed))
    });
    let [activation, _, recovery] = receipts;
    if let Some((_, false, failed)) = [activation, recovery]
        .into_iter()
        .flatten()
        .max_by_key(|(at, _, _)| at.sequence())
    {
        return failed;
    }
    let covered = |failure: &Stamp<circular_plan::ActorId>| {
        receipts.iter().flatten().any(|(success, ok, _)| {
            *ok && success.sequence() > failure.sequence()
                && success.revision() >= failure.revision()
        })
    };
    let uncovered = receipts
        .iter()
        .flatten()
        .filter(|(at, ok, _)| !ok && !covered(at))
        .max_by_key(|(at, _, _)| at.sequence())
        .map(|(_, _, failed)| *failed);
    match uncovered {
        Some(failed) => failed,
        None => LifecycleWord::Standing,
    }
}

#[cfg(test)]
pub(crate) fn health_page(
    journal_path: &Path,
    records: &circular_store::JournalView,
    stream: Option<circular_store::StreamId>,
    storage: Option<engine::ArrivalRecorderStop>,
) -> Result<QueryPage, String> {
    health_page_within(
        journal_path,
        Some(records),
        stream,
        None,
        storage.map(|stop| crate::daemon::root_execution::Failure::Recorder(stop.reason().clone())),
        None,
        None,
    )
}

pub(crate) fn pause_value(system: Option<&SystemFold>) -> Result<Value, String> {
    system
        .and_then(|system| system.pause)
        .map_or(Ok(Value::Null), |force| {
            Value::object([("force", Value::Bool(force))])
                .map_err(|error| format!("pause value: {error:?}"))
        })
}

pub(crate) fn health_page_within(
    journal_path: &Path,
    records: Option<&circular_store::JournalView>,
    stream: Option<circular_store::StreamId>,
    live: Option<(&SystemFold, Option<circular_core::RevisionEpochId>)>,
    storage: Option<crate::daemon::root_execution::Failure>,
    bound: Option<&crate::daemon::ledger::ReadBound>,
    journal_usage: Option<crate::daemon::runtime_arrival_retention::JournalMeasure>,
) -> Result<QueryPage, String> {
    let system = live.map(|(fold, _)| fold);
    let selected = if let Some(records) = records {
        let through = bound.map_or(records.end(), |bound| records.end().min(bound.end())) as u64;
        let journal = SqliteJournal::open_read_only_namespace(
            journal_path,
            engine::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
        )
        .map_err(|error| error.to_string())?;
        journal
            .read_transaction(|journal| {
                let mut selections = Vec::new();
                for (subject, _) in journal
                    .selection_subjects()
                    .map_err(|error| error.to_string())?
                {
                    for kind in [
                        circular_core::BuiltinObservationName::DiagnosticOccurrence,
                        circular_core::BuiltinObservationName::DeadLetterEntry,
                    ] {
                        selections.extend(
                            journal
                                .latest_selection(kind.tag(), subject, through)
                                .map_err(|error| error.to_string())?,
                        );
                    }
                }
                for kind in [
                    circular_core::BuiltinObservationName::StreamStart,
                    circular_core::BuiltinObservationName::Restart,
                ] {
                    selections.extend(
                        journal
                            .selections_of_kind(kind.tag(), through, i64::MAX as u64)
                            .map_err(|error| error.to_string())?,
                    );
                }
                if system.is_none() {
                    select_system(journal, through, &mut selections)?;
                }
                read_selected_records(journal, selections)
            })
            .map_err(|error| error.to_string())??
    } else {
        Vec::new()
    };
    let folded = if system.is_none() {
        Some(fold_system_records(&selected)?)
    } else {
        None
    };
    let system = stream.and(system.or(folded.as_ref()));
    let word = system.map(lifecycle_word);
    let pause = pause_value(system)?;
    let observed = fold_records(&selected)?;
    let anchor = Value::object([
        (
            "dead_letter",
            observed
                .dead_letter
                .as_ref()
                .map(crate::daemon::restart_query::stamp_value)
                .transpose()?
                .unwrap_or(Value::Null),
        ),
        (
            "journal",
            journal_value(observed.journal.as_ref(), journal_usage.as_ref())?,
        ),
        (
            "lifecycle",
            word.map_or(Value::Null, |word| Value::string(word.as_str())),
        ),
        ("pause", pause),
        (
            "plan_revision",
            live.and_then(|(_, revision)| revision)
                .map_or(Value::Null, |revision| Value::UInt(revision.get())),
        ),
        (
            "storage",
            storage.as_ref().map_or(Value::Null, |stop| {
                Value::UInt(u64::from(stop.reason().recorded_code()))
            }),
        ),
        (
            "storage_detail",
            storage
                .as_ref()
                .map_or(Value::Null, |stop| stop.detail().to_value()),
        ),
        ("version", Value::UInt(VERSION)),
        ("wall_clocks", wall_clocks(&selected)?),
    ])
    .map_err(|error| format!("pipeline health anchor: {error:?}"))?;
    let items = observed
        .latest
        .into_values()
        .map(|(actor, transition, ordinal)| {
            let detail = transition
                .reason
                .as_ref()
                .map_or(Ok(Value::Null), |reason| row_detail(&reason.detail))?;
            let mut fields = vec![
                ("actor", actor),
                ("detail", detail),
                ("record", Value::UInt(ordinal)),
                (
                    "reason",
                    transition
                        .reason
                        .as_ref()
                        .map_or(Value::Null, |reason| Value::string(reason.code.as_str())),
                ),
                ("since_ms", Value::UInt(transition.since_ms)),
                ("state", Value::string(transition.state.as_str())),
            ];
            if let Some(samples) = transition.mailbox_depths {
                fields.push((
                    "mailbox_depths",
                    Value::array(samples.into_iter().map(|sample| {
                        Value::object([("edge", sample.edge), ("depth", Value::UInt(sample.depth))])
                            .expect("distinct mailbox sample fields")
                    })),
                ));
            }
            Value::object(fields).map_err(|error| format!("pipeline health row: {error:?}"))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(QueryPage {
        cut: None,
        folded_from: None,
        reached: None,
        anchor,
        items,
        terminal: Terminal::Complete,
    })
}

fn row_detail(detail: &Value) -> Result<Value, String> {
    let Some(fields) = detail.as_object() else {
        return Ok(Value::Null);
    };
    let shaped = fields.len() == 2
        && matches!(fields.get("code"), Some(Value::String(_)))
        && matches!(fields.get("slot"), Some(Value::String(_) | Value::Null));
    if shaped {
        Ok(detail.clone())
    } else {
        Err("pipeline health reason detail is an object but not {code, slot}".to_owned())
    }
}

fn fold_records(records: &[SelectedRecord]) -> Result<RecordedHealth, String> {
    let mut observed = RecordedHealth::default();
    let owner = journal_owner()?;
    for (selection, slot) in records {
        if selection.kind != circular_core::BuiltinObservationName::DiagnosticOccurrence.tag()
            && selection.kind != circular_core::BuiltinObservationName::DeadLetterEntry.tag()
        {
            continue;
        }
        let ordinal = selection.ordinal;
        let Record::Observation(record) = slot else {
            return Err("selected health record is not an observation".into());
        };
        match record.fact() {
            ObservationFact::DeadLetter(_) => {
                let at = record.header().at();
                if observed.dead_letter.as_ref().is_none_or(|last| at > last) {
                    observed.dead_letter = Some(at.clone());
                }
            }
            ObservationFact::Diagnostic(payload) => {
                let body = circular_core::decode(
                    payload.body(),
                    Ceilings::for_boundary(Boundary::Journal),
                )
                .map_err(|error| format!("pipeline health diagnostic body: {error:?}"))?;
                if !matches!(
                    body.as_object().and_then(|fields| fields.get("kind")),
                    Some(Value::String(kind)) if kind == engine::ACTOR_HEALTH_TRANSITION_KIND
                ) {
                    return Err("selected diagnostic is not a health transition".into());
                }
                let transition =
                    circular_protocol::actor_events::decode_actor_health_transition(body)
                        .map_err(|error| format!("pipeline health transition: {error:?}"))?
                        .ok_or("recorded diagnostic is not a health transition")?;
                if transition.actor == owner {
                    observed.journal = Some((transition, ordinal));
                    continue;
                }
                let actor =
                    circular_protocol::boundary_port::encode_boundary_actor_key(&transition.actor)
                        .map_err(|error| format!("pipeline health actor: {error:?}"))?;
                let key = circular_core::encode(&actor, Ceilings::for_boundary(Boundary::Identity))
                    .map_err(|error| format!("pipeline health actor identity: {error:?}"))?;
                observed.latest.insert(key, (actor, transition, ordinal));
            }
            _ => return Err("selected health record has an invalid fact".into()),
        }
    }
    Ok(observed)
}

fn wall_clocks(records: &[SelectedRecord]) -> Result<Value, String> {
    let mut pairs = Vec::new();
    for (selection, record) in records {
        if selection.kind != circular_core::BuiltinObservationName::StreamStart.tag()
            && selection.kind != circular_core::BuiltinObservationName::Restart.tag()
        {
            continue;
        }
        let pair = crate::daemon::subscription::records::wall_clock(record)
            .map_err(|error| format!("pipeline health {error}"))?
            .ok_or("selected lifecycle record has no wall clock")?;
        pairs.push(pair);
    }
    Ok(Value::array(pairs))
}

