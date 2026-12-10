//! Selection reads only the account arrivals folded for this agent.
use circular_protocol::agent_harness_payload::{HarnessPool, HarnessRotation};
use circular_runtime::harness_session::AccountState;

pub(super) fn choose(
    state: &AccountState,
    pool: &HarnessPool,
    opening: bool,
) -> Result<String, &'static str> {
    let start = state
        .current
        .as_ref()
        .and_then(|id| pool.accounts.iter().position(|a| a.id == *id));
    let offset =
        usize::from(start.is_some() && opening && pool.policy == HarnessRotation::RoundRobin);
    let count = pool.accounts.len();
    (0..count)
        .map(|i| &pool.accounts[(start.unwrap_or(0) + offset + i) % count])
        .find(|account| state.reason(&account.id).is_none())
        .map(|account| account.id.clone())
        .ok_or("no_available_account")
}
