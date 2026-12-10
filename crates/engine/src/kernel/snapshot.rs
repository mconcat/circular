//! An actor's disposable replay cache, outside the journal. The actor owns
//! the writer; assembly reads and checks it before handing a snapshot to that task.
//! No cache bytes are projected or authoritative. An unreadable/mismatched cache is
//! a miss, followed by full replay.

use circular_core::{
    ArrivalIndex, Boundary, Ceilings, Hlc, LogicalCounter, RecordedInstant, RevisionEpochId,
    Sequence, Stamp, Tick, Value,
};
use circular_plan::{ActorId, EdgeId, NamedActorId};
use circular_runtime::ActorState;
use circular_store::StreamId;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::inlet::LatestReceived;
use super::outlet::Sent;

/// Target replay tail: at most 1,023 arrivals between eligible successful writes;
/// busy/non-encodable actors or slow disk can require longer/full replay.
/// Internal cadence, not configuration; a clean stop also writes its last turn.
pub(crate) const EVERY: u64 = 1_024;

#[derive(Clone)]
pub(crate) struct StoppedArrival {
    pub(crate) index: ArrivalIndex,
    pub(crate) at: Stamp<ActorId>,
    pub(crate) observed_at: RecordedInstant,
    pub(crate) consumed: ArrivalIndex,
}

#[derive(Clone)]
pub(crate) struct Snapshot {
    pub(crate) last_emissions: Value,
    pub(crate) latest_received: LatestReceived,
    pub(crate) cell_activations: Vec<(ArrivalIndex, RevisionEpochId)>,
    pub(crate) life_start: ArrivalIndex,
    pub(crate) life_revision: RevisionEpochId,
    pub(crate) incarnation_start: ArrivalIndex,
    pub(crate) activated_outlets: Vec<(RevisionEpochId, u64)>,
    pub(crate) listener_positions: super::source::ListenerPositions,
    pub(crate) resumed_held_from: Option<ArrivalIndex>,
    pub(crate) resumed_spans: Vec<(ArrivalIndex, ArrivalIndex, RecordedInstant)>,
    pub(crate) applied_pause: Option<bool>,
    pub(crate) timers: Value,
    pub(crate) stopped: Option<StoppedArrival>,
    pub(crate) stream: StreamId,
    /// Exclusive end of the turns folded into this snapshot, never a consumption fact.
    pub(crate) index: ArrivalIndex,
    pub(crate) previous: Stamp<ActorId>,
    pub(crate) revision: RevisionEpochId,
    pub(crate) generation: u64,
    pub(crate) emitted: Option<Sequence>,
    pub(crate) emission_clock: Option<Hlc>,
    pub(crate) state: Option<ActorState<u16>>,
    pub(crate) sent: BTreeMap<EdgeId, Sent>,
}

impl Snapshot {
    pub(crate) fn resume_arrival_index(&self) -> ArrivalIndex {
        match &self.stopped {
            Some(stop) if stop.index == self.index => stop.index.next().unwrap_or(self.index),
            _ => self.index,
        }
    }

    fn encode(&self) -> Option<Vec<u8>> {
        let optional = |value: Option<u64>| value.map_or(Value::Null, Value::UInt);
        let (schema, bytes) = self
            .state
            .as_ref()
            .map_or((Value::Null, Value::Null), |state| {
                (
                    Value::UInt(u64::from(*state.schema())),
                    Value::bytes(state.bytes().to_vec()),
                )
            });
        let mut previous = Vec::new();
        circular_store::push_stamp(&mut previous, &self.previous).ok()?;
        let sent = self
            .sent
            .iter()
            .map(|(edge, sent)| {
                Some(Value::array([
                    circular_store::edge_value(edge).ok()?,
                    Value::UInt(sent.max.get()),
                    Value::UInt(sent.count),
                ]))
            })
            .collect::<Option<Vec<_>>>()?;
        let stopped = match &self.stopped {
            None => Value::Null,
            Some(stop) => {
                let mut stop_at = Vec::new();
                circular_store::push_stamp(&mut stop_at, &stop.at).ok()?;
                Value::array([
                    Value::UInt(stop.index.get()),
                    Value::bytes(stop_at),
                    Value::UInt(stop.observed_at.millis()),
                    Value::UInt(stop.consumed.get()),
                ])
            }
        };
        let body = Value::array([
            Value::UInt(self.stream.get()),
            Value::UInt(self.index.get()),
            Value::bytes(previous),
            Value::UInt(self.revision.get()),
            Value::UInt(self.generation),
            optional(self.emitted.map(Sequence::get)),
            optional(self.emission_clock.map(|clock| clock.l().get())),
            optional(self.emission_clock.map(|clock| clock.c().get())),
            schema,
            bytes,
            Value::object([("outlet_counts", Value::Array(sent))]).ok()?,
            self.last_emissions.clone(),
            optional(self.latest_received.passed.map(ArrivalIndex::get)),
            self.latest_received.edge_arrivals_value(),
            Value::Array(
                self.cell_activations
                    .iter()
                    .map(|(index, revision)| {
                        Value::array([Value::UInt(index.get()), Value::UInt(revision.get())])
                    })
                    .collect(),
            ),
            Value::UInt(self.life_start.get()),
            Value::UInt(self.life_revision.get()),
            Value::UInt(self.incarnation_start.get()),
            Value::Array(
                self.activated_outlets
                    .iter()
                    .map(|(revision, sequence)| {
                        Value::array([Value::UInt(revision.get()), Value::UInt(*sequence)])
                    })
                    .collect(),
            ),
            self.listener_positions.to_value(),
            optional(self.resumed_held_from.map(ArrivalIndex::get)),
            Value::Array(
                self.resumed_spans
                    .iter()
                    .map(|(from, resume, at)| {
                        Value::array([
                            Value::UInt(from.get()),
                            Value::UInt(resume.get()),
                            Value::UInt(at.millis()),
                        ])
                    })
                    .collect(),
            ),
            self.applied_pause.map_or(Value::Null, Value::Bool),
            self.timers.clone(),
            stopped,
        ]);
        let body = circular_core::encode(&body, Ceilings::for_boundary(Boundary::Journal)).ok()?;
        let mut file = Sha256::digest(&body).to_vec();
        file.extend(body);
        Some(file)
    }

    fn decode(file: &[u8]) -> Option<Self> {
        let (digest, body) = file.split_at_checked(32)?;
        if Sha256::digest(body).as_slice() != digest {
            return None;
        }
        let Value::Array(fields) =
            circular_core::decode(body, Ceilings::for_boundary(Boundary::Journal)).ok()?
        else {
            return None;
        };
        let uint = |value: &Value| match value {
            Value::UInt(value) => Some(*value),
            _ => None,
        };
        let optional = |value: &Value| match value {
            Value::Null => Some(None),
            Value::UInt(value) => Some(Some(*value)),
            _ => None,
        };
        let [
            stream,
            index,
            previous,
            revision,
            generation,
            emitted,
            l,
            c,
            schema,
            bytes,
            sent,
            last_emissions,
            latest_received,
            edge_arrivals,
            cell_activations,
            life_start,
            life_revision,
            incarnation_start,
            activated_outlets,
            listener_positions,
            resumed_held_from,
            resumed_spans,
            applied_pause,
            timers,
            stopped,
        ] = fields.as_slice()
        else {
            return None;
        };
        let Value::Object(sent) = sent else {
            return None;
        };
        if sent.len() != 1 {
            return None;
        }
        let Value::Array(sent) = sent.get("outlet_counts")? else {
            return None;
        };
        let sent = sent
            .iter()
            .map(|pair| {
                let Value::Array(pair) = pair else {
                    return None;
                };
                let [edge, max, count] = pair.as_slice() else {
                    return None;
                };
                let max = Sequence::new(uint(max)?).ok()?;
                let count = uint(count)?;
                if count == 0 || count > max.get() + 1 {
                    return None;
                }
                Some((
                    circular_runtime::product_identity::edge_from_value(edge).ok()?,
                    Sent { max, count },
                ))
            })
            .collect::<Option<BTreeMap<_, _>>>()?;
        let Value::Bytes(previous) = previous else {
            return None;
        };
        let mut cursor = 0;
        let stamp = circular_store::take_stamp(previous, &mut cursor)?;
        if cursor != previous.len() {
            return None;
        }
        let emission_clock = match (optional(l)?, optional(c)?) {
            (Some(l), Some(c)) => Some(Hlc::new(Tick::new(l), LogicalCounter::new(c))),
            (None, None) => None,
            _ => return None,
        };
        let emitted = optional(emitted)?.map(Sequence::new).transpose().ok()?;
        if emitted.is_some() != emission_clock.is_some() {
            return None;
        }
        let state = match (schema, bytes) {
            (Value::Null, Value::Null) => None,
            (Value::UInt(schema), Value::Bytes(bytes)) => {
                Some(ActorState::new(u16::try_from(*schema).ok()?, bytes.clone()))
            }
            _ => return None,
        };
        let cell_activations = cell_activations
            .as_array()?
            .iter()
            .map(|entry| {
                let [index, revision] = entry.as_array()? else {
                    return None;
                };
                Some((
                    ArrivalIndex::new(uint(index)?),
                    RevisionEpochId::new(uint(revision)?),
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        let activated_outlets = activated_outlets
            .as_array()?
            .iter()
            .map(|entry| {
                let [revision, sequence] = entry.as_array()? else {
                    return None;
                };
                Some((RevisionEpochId::new(uint(revision)?), uint(sequence)?))
            })
            .collect::<Option<Vec<_>>>()?;
        let listener_positions = super::source::ListenerPositions::from_value(listener_positions)?;
        let resumed_held_from = optional(resumed_held_from)?.map(ArrivalIndex::new);
        let resumed_spans = resumed_spans
            .as_array()?
            .iter()
            .map(|entry| {
                let [from, resume, at] = entry.as_array()? else {
                    return None;
                };
                Some((
                    ArrivalIndex::new(uint(from)?),
                    ArrivalIndex::new(uint(resume)?),
                    RecordedInstant::from_millis(uint(at)?),
                ))
            })
            .collect::<Option<Vec<_>>>()?;
        let applied_pause = match applied_pause {
            Value::Null => None,
            Value::Bool(force) => Some(*force),
            _ => return None,
        };
        super::effect::Timers::from_value(timers)?;
        let stopped = match stopped {
            Value::Null => None,
            Value::Array(items) => {
                let [
                    stop_index,
                    Value::Bytes(stop_at),
                    stop_observed,
                    stop_consumed,
                ] = items.as_slice()
                else {
                    return None;
                };
                let mut stop_cursor = 0;
                let at = circular_store::take_stamp(stop_at, &mut stop_cursor)?;
                if stop_cursor != stop_at.len() {
                    return None;
                }
                Some(StoppedArrival {
                    index: ArrivalIndex::new(uint(stop_index)?),
                    at,
                    observed_at: RecordedInstant::from_millis(uint(stop_observed)?),
                    consumed: ArrivalIndex::new(uint(stop_consumed)?),
                })
            }
            _ => return None,
        };
        Some(Self {
            last_emissions: last_emissions.clone(),
            latest_received: LatestReceived {
                passed: optional(latest_received)?.map(ArrivalIndex::new),
                edge_arrivals: edge_arrivals
                    .as_array()?
                    .iter()
                    .map(|entry| {
                        let [edge, index] = entry.as_array()? else {
                            return None;
                        };
                        Some((
                            circular_runtime::product_identity::edge_from_value(edge).ok()?,
                            ArrivalIndex::new(uint(index)?),
                        ))
                    })
                    .collect::<Option<Vec<_>>>()?,
            },
            cell_activations,
            life_start: ArrivalIndex::new(uint(life_start)?),
            life_revision: RevisionEpochId::new(uint(life_revision)?),
            incarnation_start: ArrivalIndex::new(uint(incarnation_start)?),
            activated_outlets,
            listener_positions,
            resumed_held_from,
            resumed_spans,
            applied_pause,
            timers: timers.clone(),
            stopped,
            stream: StreamId::new(uint(stream)?),
            index: ArrivalIndex::new(uint(index)?),
            previous: stamp,
            revision: RevisionEpochId::new(uint(revision)?),
            generation: uint(generation)?,
            emitted,
            emission_clock,
            state,
            sent,
        })
    }
}

/// One actor's file, handed out at spawn; no directory scan or shared cache table.
/// Encoding failures are diagnosed here; callers skip this actor's disposable cache.
pub(crate) fn path(
    root: &Path,
    stream: StreamId,
    actor: &NamedActorId,
    diagnostics: &crate::diagnostics::Diagnostics,
) -> Result<PathBuf, circular_core::CodecError> {
    let identity = circular_protocol::scope_identity::plan_actor_key_value(
        &circular_runtime::product_identity::wire_named_actor(actor),
    );
    let bytes = circular_core::encode(&identity, Ceilings::for_boundary(Boundary::Journal))
        .inspect_err(|_| miss(diagnostics, actor, "encode_failed"))?;
    Ok(root
        .join("cache")
        .join("actors")
        .join(stream.get().to_string())
        .join(format!("{:x}.ckpt", Sha256::digest(bytes))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_path_does_not_panic_when_identity_exceeds_boundary() {
        let actor = NamedActorId::new(
            circular_plan::ScopeId::root(),
            circular_plan::Name::from_normalized(
                "x".repeat(Ceilings::for_boundary(Boundary::Journal).max_bytes()),
            ),
        );
        let result = std::panic::catch_unwind(|| {
            path(
                Path::new("unused"),
                StreamId::new(1),
                &actor,
                &Default::default(),
            )
        });
        assert!(
            result.is_ok(),
            "an unencodable cache identity must not panic"
        );
        assert_eq!(
            result.unwrap(),
            Err(circular_core::CodecError::CeilingExceeded(
                circular_core::Ceiling::Bytes
            ))
        );
    }
}

pub(crate) fn miss(
    diagnostics: &crate::diagnostics::Diagnostics,
    actor: &NamedActorId,
    reason: &str,
) {
    diagnostics.send(format!(
        "circular-kernel: actor={actor:?} checkpoint_cache_miss reason={reason}"
    ));
}

/// Silent pre-check reader for boot planning; diagnostics remain on `read` / `Lives::cache`.
pub(crate) fn read_sync(path: &Path) -> Option<Snapshot> {
    let bytes = std::fs::read(path).ok()?;
    Snapshot::decode(&bytes)
}

/// Called only by restoration assembly. Absence and damage are cache misses.
pub(crate) async fn read(
    path: PathBuf,
    actor: &NamedActorId,
    diagnostics: &crate::diagnostics::Diagnostics,
) -> Option<Snapshot> {
    let result = tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(path).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "absent"
            } else {
                "read_failed"
            }
        })?;
        Snapshot::decode(&bytes).ok_or("invalid_bytes")
    })
    .await;
    match result {
        Ok(Ok(snapshot)) => Some(snapshot),
        Ok(Err(reason)) => {
            miss(diagnostics, actor, reason);
            None
        }
        Err(_) => {
            miss(diagnostics, actor, "reader_failed");
            None
        }
    }
}

#[derive(Default)]
struct Candidates {
    latest: Option<Snapshot>,
    running: bool,
}

pub(crate) struct Writer {
    diagnostics: crate::diagnostics::Diagnostics,
    path: PathBuf,
    candidates: std::sync::Arc<std::sync::Mutex<Candidates>>,
    pending: Option<tokio::task::JoinHandle<()>>,
}

impl Writer {
    pub(crate) fn new(path: PathBuf, diagnostics: crate::diagnostics::Diagnostics) -> Self {
        Self {
            diagnostics,
            path,
            candidates: Default::default(),
            pending: None,
        }
    }

    /// A live turn replaces only the waiting candidate. The single worker drains
    /// the latest candidate after its current write; no task/copy chain accumulates.
    pub(crate) async fn write(&mut self, snapshot: Snapshot, clean: bool) {
        let (start, skipped) = {
            let mut candidates = self.candidates.lock().expect("candidate transfer");
            let skipped = candidates.latest.replace(snapshot);
            let start = !candidates.running;
            candidates.running = true;
            (start, skipped)
        };
        if let Some(skipped) = skipped {
            self.diagnostics.send(format!(
                "circular-kernel: actor={:?} checkpoint_cache_write reason=superseded index={}",
                skipped.previous.producer(),
                skipped.index.get()
            ));
        }
        if start {
            let candidates = self.candidates.clone();
            let path = self.path.clone();
            let diagnostics = self.diagnostics.clone();
            self.pending = Some(tokio::task::spawn_blocking(move || {
                loop {
                    let snapshot = {
                        let mut candidates = candidates.lock().expect("candidate transfer");
                        match candidates.latest.take() {
                            Some(snapshot) => snapshot,
                            None => {
                                candidates.running = false;
                                return;
                            }
                        }
                    };
                    write_file(&path, snapshot, &diagnostics);
                }
            }));
        }
        if clean {
            self.finish().await;
        }
    }

    pub(crate) async fn finish(&mut self) {
        if let Some(write) = self.pending.take()
            && write.await.is_err()
        {
            self.diagnostics.send(format!(
                "circular-kernel: checkpoint_cache_write reason=writer_failed"
            ));
        }
    }
}

fn write_file(path: &Path, snapshot: Snapshot, diagnostics: &crate::diagnostics::Diagnostics) {
    let Some(bytes) = snapshot.encode() else {
        diagnostics.send(format!(
            "circular-kernel: checkpoint_cache_write reason=encode_failed"
        ));
        return;
    };
    let Ok(nonce) = getrandom::u64() else {
        diagnostics.send(format!(
            "circular-kernel: checkpoint_cache_write reason=temporary_unavailable"
        ));
        return;
    };
    let temporary = path.with_extension(format!("{nonce:016x}.tmp"));
    let result = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().expect("cache parent"))?;
        std::fs::write(&temporary, &bytes)?;
        std::fs::rename(&temporary, path)
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temporary);
        diagnostics.send(format!(
            "circular-kernel: checkpoint_cache_write reason=io_failed kind={:?}",
            error.kind()
        ));
    }
}
