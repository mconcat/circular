pub(crate) use crate::product_arrival_journal::{JournalMeasure, RuntimeArrivalLimits};
use std::path::Path;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Inventory {
    orphan_arrivals: bool,
    missing_arrivals: bool,
}

pub(crate) fn startup_warnings(state_directory: &Path) -> Result<Option<String>, String> {
    let inventory = inventory(state_directory)?;
    if inventory.orphan_arrivals || inventory.missing_arrivals {
        return Ok(Some(format!(
            "circular-daemon: runtime arrival inventory differs from the stream lifecycle (orphan arrivals: {}, missing arrivals: {})",
            inventory.orphan_arrivals, inventory.missing_arrivals
        )));
    }
    Ok(None)
}

fn inventory(state_directory: &Path) -> Result<Inventory, String> {
    let path = engine::state_journal::state_journal_path(state_directory);
    let bytes = match circular_store::SqliteJournal::namespace_payload_bytes(
        &path,
        engine::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
    ) {
        Ok(bytes) => bytes,
        Err(circular_store::SqliteJournalError::Missing(_)) => None,
        Err(error) => return Err(format!("cannot inventory runtime arrival journal: {error}")),
    };
    let known = engine::state_manifest::read_state_manifest(&path)?.is_some();
    Ok(Inventory {
        orphan_arrivals: bytes.is_some() && !known,
        missing_arrivals: bytes.is_none() && known,
    })
}
