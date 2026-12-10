use circular_core::{Stamp, Value};
#[cfg(test)]
use circular_protocol::declaration_payload::{QueryPage, Terminal};
use circular_store::{ObservationFact, Record, SqliteJournal};
use std::path::Path;

const VERSION: u64 = 1;

pub(crate) fn capture_snapshot(
    directory: &Path,
) -> Result<crate::daemon::ledger::projection::ProjectionSnapshot, String> {
    let journal = SqliteJournal::open_read_only_namespace(
        engine::state_journal::state_journal_path(directory),
        engine::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
    )
    .map_err(|error| format!("restart records unavailable: {error}"))?;
    journal
        .read_transaction(|journal| {
            let through = journal
                .last_commit_sequence()
                .map_err(|error| format!("restart records unavailable: {error}"))?;
            let selections = journal
                .selections_of_kind(
                    circular_core::BuiltinObservationName::Restart.tag(),
                    i64::MAX as u64,
                    through,
                )
                .map_err(|error| format!("restart records unavailable: {error}"))?;
            let records = crate::actor_records::read_selected_records(journal, selections)
                .map_err(|error| format!("restart records unavailable: {error}"))?;
            let mut items = Vec::new();
            let mut upto: Option<Stamp<circular_plan::ActorId>> = None;
            for (selection, record) in records {
                let Record::Observation(record) = record else {
                    return Err("selected restart is not an observation".into());
                };
                let ObservationFact::Restart(payload) = record.fact() else {
                    return Err("selected restart has an invalid fact".into());
                };
                let body = circular_store::ProductRestartBody::decode(payload)?;
                if body.previous_sequence >= selection.sequence {
                    return Err("restart previous sequence does not precede its commit".into());
                }
                let stamp = record.header().at();
                if upto.as_ref().is_none_or(|last| stamp > last) {
                    upto = Some(stamp.clone());
                }
                let witness = crate::daemon::ledger::record_witness(record.header())?;
                items.push(
                    crate::daemon::ledger::projection::ProjectionRecord::recorded(
                        witness,
                        Value::array([stamp_value(stamp)?, Value::bytes(payload.as_bytes())]),
                    ),
                );
            }
            Ok(
                crate::daemon::ledger::projection::ProjectionSnapshot::recorded(
                    Value::array([
                        Value::UInt(VERSION),
                        Value::UInt(u64::from(circular_store::SQLITE_FIXED_SCHEMA_VERSION)),
                        Value::UInt(through),
                        upto.as_ref()
                            .map(stamp_value)
                            .transpose()?
                            .unwrap_or(Value::Null),
                    ]),
                    items,
                    Vec::new(),
                ),
            )
        })
        .map_err(|error| format!("restart records unavailable: {error}"))?
}

#[cfg(test)]
pub(crate) fn capture(directory: &Path) -> Result<QueryPage, String> {
    let snapshot = capture_snapshot(directory)?;
    Ok(QueryPage {
        cut: None,
        folded_from: None,
        anchor: snapshot.anchor,
        items: snapshot
            .records
            .iter()
            .map(|row| row.value().map_err(|error| error.to_string()))
            .collect::<Result<_, _>>()?,
        terminal: Terminal::Complete,
        reached: None,
    })
}

pub(crate) fn stamp_value(stamp: &Stamp<circular_plan::ActorId>) -> Result<Value, String> {
    circular_store::record_stamp_value(stamp)
}

