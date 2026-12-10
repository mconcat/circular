
use circular_core::{RecordedInstant, Stamp};
use circular_plan::ActorId;
use circular_runtime::{
    CrashDurablePeerOutcomeArrival, EffectFailure, EffectId, EffectOutcome, EffectTerm,
    InterpreterFault, OutcomePayload, PeerAdapter, PeerEffect, PeerEffectTerm, PeerEventEnvelope,
    PeerFailureKind, PeerOutcomeArrivalReceipt, PeerOutcomeArrivalStore,
};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::task::Poll;

use super::effect::HarnessWait;
use crate::direct_effect::OutcomeWake;
use crate::execution_profile::HarnessBinding;

type AdapterHandle = Arc<PeerWorker>;

struct PeerCheck {
    program: std::path::PathBuf,
    version: Option<(
        crate::harness_adapter::VersionDeclaration,
        Option<String>,
        std::path::PathBuf,
        std::path::PathBuf,
    )>,
}

#[derive(Clone, Copy)]
enum ProbeOutcome {
    Ready,
    Wait(HarnessWait),
    Fault(InterpreterFault),
}

enum Adapter {
    Probing(AdapterHandle, mpsc::Receiver<ProbeOutcome>),
    Ready(AdapterHandle),
    Waiting(HarnessWait),
}
impl Adapter {
    fn ready(&self) -> Option<&AdapterHandle> {
        match self {
            Self::Ready(worker) => Some(worker),
            _ => None,
        }
    }
}

struct PeerWorker {
    retired: Arc<AtomicBool>,
    force_paused: Arc<AtomicBool>,
    spawn_failed: AtomicBool,
    active_threads: Arc<std::sync::atomic::AtomicUsize>,
    probe_cancellation: Arc<crate::direct_effect::SubprocessCancellation>,
    jobs: mpsc::Sender<Job>,
}

struct WorkerThreadGuard {
    active_threads: Arc<std::sync::atomic::AtomicUsize>,
    wake: OutcomeWake,
}
impl Drop for WorkerThreadGuard {
    fn drop(&mut self) {
        self.active_threads.fetch_sub(1, Ordering::AcqRel);
        self.wake.notify();
    }
}

enum Job {
    Effect(EffectId, PeerEffect, circular_runtime::BindResume),
    Acknowledge(EffectId, circular_runtime::DurablyCommittedPeerEvent),
    InterruptReceives,
    Retire,
    Deactivate { close_now: bool },
    Pause(bool),
    Poll,
    Stop,
}

struct ReceiveWake(mpsc::Sender<Job>);
impl std::task::Wake for ReceiveWake {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(Job::Poll);
    }
}

impl PeerWorker {
    fn start(
        build: impl FnOnce() -> Box<dyn PeerAdapter + Send> + Send + 'static,
        check: Option<PeerCheck>,
        results: mpsc::Sender<EffectOutcome<EffectId>>,
        wake: OutcomeWake,
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> Adapter {
        let (jobs, requests) = mpsc::channel();
        let retired = Arc::new(AtomicBool::new(false));
        let send_retired = retired.clone();
        let worker_retired = retired.clone();
        let force_paused = Arc::new(AtomicBool::new(false));
        let worker_force_paused = force_paused.clone();
        let probe_cancellation = Arc::new(crate::direct_effect::SubprocessCancellation::default());
        let worker_probe_cancellation = probe_cancellation.clone();
        let receive_wake = Arc::new(ReceiveWake(jobs.clone())).into();
        let active_threads = Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let worker_active_threads = active_threads.clone();
        let main_guard = WorkerThreadGuard {
            active_threads: active_threads.clone(),
            wake: wake.clone(),
        };
        let wake_for_err = wake.clone();
        let (check, result) = match check {
            Some(check) => {
                let (report, result) = mpsc::channel();
                (Some((check, report)), Some(result))
            }
            None => (None, None),
        };
        let spawn_failed = std::thread::Builder::new()
            .spawn(move || {
                let _main_guard = main_guard;
                if let Some((check, report)) = check {
                    let probed = crate::direct_effect::caught_worker(|| {
                        if worker_probe_cancellation.is_cancelled() {
                            return None;
                        }
                        let check_result =
                            if !crate::cli_agent::program_is_executable(&check.program) {
                                Ok(Err(HarnessWait::ProgramNotExecutable))
                            } else if let Some((version, path, state, home)) = check.version {
                                match version.try_refresh_cancellable(
                                    &check.program,
                                    path.as_deref(),
                                    &state,
                                    &home,
                                    &worker_probe_cancellation,
                                ) {
                                    Ok(measured)
                                        if measured.status
                                            == circular_protocol::agent_harness_payload::HarnessVersionStatus::Unsupported =>
                                    {
                                        Ok(Err(HarnessWait::VersionUnsupported))
                                    }
                                    Ok(_) => Ok(Ok(())),
                                    Err(fault) => Err(fault),
                                }
                            } else {
                                Ok(Ok(()))
                            };
                        if worker_probe_cancellation.is_cancelled() {
                            return None;
                        }
                        Some(check_result)
                    });
                    match probed {
                        Ok(None) => return,
                        Ok(Some(Ok(Ok(())))) => {
                            if report.send(ProbeOutcome::Ready).is_err() {
                                return;
                            }
                            wake.notify();
                        }
                        Ok(Some(Ok(Err(wait)))) => {
                            let _ = report.send(ProbeOutcome::Wait(wait));
                            wake.notify();
                            return;
                        }
                        Ok(Some(Err(fault))) => {
                            let _ = report.send(ProbeOutcome::Fault(fault));
                            wake.notify();
                            return;
                        }
                        Err(_) => {
                            let _ = report.send(ProbeOutcome::Fault(InterpreterFault::Other));
                            wake.notify();
                            return;
                        }
                    }
                }
                let complete = |id, result| {
                    let _ = results.send(EffectOutcome::new(id, result));
                    wake.notify();
                };
                let Ok(mut adapter) = crate::direct_effect::caught_worker(|| {
                    let mut adapter = build();
                    adapter.set_receive_waker(receive_wake);
                    adapter
                }) else {
                    for job in requests {
                        match job {
                            Job::Effect(id, _, _) | Job::Acknowledge(id, _) => complete(
                                id,
                                Err(EffectFailure::InterpreterFault(InterpreterFault::Other)),
                            ),
                            Job::InterruptReceives
                            | Job::Retire
                            | Job::Deactivate { .. }
                            | Job::Pause(_)
                            | Job::Poll => {}
                            Job::Stop => break,
                        }
                    }
                    return;
                };
                let mut receiving = BTreeMap::new();
                let mut sender: Option<crate::harness_adapter::PeerSender> = None;
                let mut submissions = None;
                let mut paused = false;
                let mut retiring = false;
                let mut deactivated = false;
                let mut unacknowledged: usize = 0;
                for job in &requests {
                    match job {
                        Job::Effect(id, effect, resume) => {
                            if let PeerEffect::Receive { binding, after, .. } = effect {
                                if deactivated || worker_retired.load(Ordering::Acquire) {
                                    complete(
                                        id,
                                        Err(EffectFailure::InterpreterFault(
                                            InterpreterFault::Interrupted,
                                        )),
                                    );
                                } else {
                                    receiving.insert(id, (binding, after));
                                }
                            } else if deactivated
                                || worker_force_paused.load(Ordering::Acquire)
                                || worker_retired.load(Ordering::Acquire)
                            {
                                complete(
                                    id,
                                    Err(EffectFailure::InterpreterFault(
                                        InterpreterFault::Interrupted,
                                    )),
                                );
                            } else if let PeerEffect::Send { request, .. } = &effect
                                && let Some(active_sender) = &mut sender
                            {
                                let prepared = crate::direct_effect::caught_worker(|| {
                                    active_sender(request.clone())
                                });
                                match prepared {
                                    Ok(Ok(send)) => {
                                        if submissions.is_none() {
                                            match Self::submission_queue(
                                                results.clone(),
                                                wake.clone(),
                                                send_retired.clone(),
                                                worker_force_paused.clone(),
                                                worker_active_threads.clone(),
                                            ) {
                                                Ok(tx) => submissions = Some(tx),
                                                Err(_) => {
                                                    complete(
                                                        id,
                                                        Err(EffectFailure::InterpreterFault(
                                                            InterpreterFault::ResourceExhausted,
                                                        )),
                                                    );
                                                    continue;
                                                }
                                            }
                                        }
                                        if submissions
                                            .as_ref()
                                            .is_none_or(|tx| tx.send((id.clone(), send)).is_err())
                                        {
                                            submissions = None;
                                            complete(
                                                id,
                                                Err(EffectFailure::InterpreterFault(
                                                    InterpreterFault::Other,
                                                )),
                                            );
                                        }
                                    }
                                    Ok(Err(failure)) => {
                                        complete(id, Err(EffectFailure::Peer(failure.kind())))
                                    }
                                    Err(_) => {
                                        sender = None;
                                        complete(
                                            id,
                                            Err(EffectFailure::InterpreterFault(
                                                InterpreterFault::Other,
                                            )),
                                        );
                                    }
                                }
                            } else {
                                let result = crate::direct_effect::caught_worker(|| {
                                    PeerPort::execute(adapter.as_mut(), &effect, &resume)
                                })
                                .unwrap_or(Err(
                                    EffectFailure::InterpreterFault(InterpreterFault::Other),
                                ));
                                let mut closed_binding: Option<(
                                    circular_runtime::PeerBindingId,
                                    EffectFailure,
                                )> = None;
                                if let Ok(OutcomePayload::PeerBinding(binding)) = &result {
                                    sender = crate::direct_effect::caught_worker(|| {
                                        crate::harness_adapter::peer_sender(
                                            binding,
                                            &resume,
                                            &diagnostics,
                                        )
                                    })
                                    .ok()
                                    .flatten();
                                } else if let (
                                    PeerEffect::Unbind {
                                        binding: unbound, ..
                                    },
                                    outcome_res,
                                ) = (&effect, &result)
                                {
                                    match outcome_res {
                                        Ok(OutcomePayload::UnbindReceipt(_)) => {
                                            sender = None;
                                            closed_binding = Some((
                                                unbound.clone(),
                                                EffectFailure::Peer(
                                                    PeerFailureKind::BindingNotFound,
                                                ),
                                            ));
                                        }
                                        Err(EffectFailure::Peer(
                                            PeerFailureKind::AdapterUnavailable
                                            | PeerFailureKind::BindingStale
                                            | PeerFailureKind::BindingNotFound,
                                        )) => {
                                            sender = None;
                                            closed_binding = Some((
                                                unbound.clone(),
                                                EffectFailure::InterpreterFault(
                                                    InterpreterFault::Interrupted,
                                                ),
                                            ));
                                        }
                                        _ => {}
                                    }
                                }
                                complete(id, result);
                                if let Some((unbound, recv_failure)) = closed_binding {
                                    receiving.retain(|recv_id, (recv_binding, _)| {
                                        if recv_binding == &unbound {
                                            complete(recv_id.clone(), Err(recv_failure.clone()));
                                            false
                                        } else {
                                            true
                                        }
                                    });
                                }
                            }
                        }
                        Job::Acknowledge(id, committed) => {
                            let ack_result = crate::direct_effect::caught_worker(|| {
                                adapter
                                    .acknowledge_receive(committed)
                                    .map(|admitted| {
                                        OutcomePayload::PeerAcknowledged(admitted.into_envelope())
                                    })
                                    .map_err(|error| {
                                        EffectFailure::PeerAcknowledgement(error.reason().kind())
                                    })
                            })
                            .unwrap_or(Err(EffectFailure::InterpreterFault(
                                InterpreterFault::Other,
                            )));
                            complete(id, ack_result);
                            unacknowledged = unacknowledged.saturating_sub(1);
                            if (deactivated || retiring) && unacknowledged == 0 {
                                if deactivated {
                                    let _ = crate::direct_effect::caught_worker(|| {
                                        adapter.deactivate(true)
                                    });
                                }
                                while let Ok(rem) = requests.try_recv() {
                                    match rem {
                                        Job::Effect(rem_id, _, _) => complete(
                                            rem_id,
                                            Err(EffectFailure::InterpreterFault(
                                                InterpreterFault::Interrupted,
                                            )),
                                        ),
                                        Job::Acknowledge(rem_id, _) => complete(
                                            rem_id,
                                            Err(EffectFailure::PeerAcknowledgement(
                                                PeerFailureKind::BindingStale,
                                            )),
                                        ),
                                        _ => {}
                                    }
                                }
                                return;
                            }
                        }
                        Job::InterruptReceives => {
                            paused = true;
                            for (recv_id, _) in std::mem::take(&mut receiving) {
                                complete(
                                    recv_id,
                                    Err(EffectFailure::InterpreterFault(
                                        InterpreterFault::Interrupted,
                                    )),
                                );
                            }
                        }
                        Job::Retire => {
                            paused = true;
                            retiring = true;
                            for (recv_id, _) in std::mem::take(&mut receiving) {
                                complete(
                                    recv_id,
                                    Err(EffectFailure::InterpreterFault(
                                        InterpreterFault::Interrupted,
                                    )),
                                );
                            }
                            if unacknowledged == 0 {
                                while let Ok(rem) = requests.try_recv() {
                                    match rem {
                                        Job::Effect(rem_id, _, _) => complete(
                                            rem_id,
                                            Err(EffectFailure::InterpreterFault(
                                                InterpreterFault::Interrupted,
                                            )),
                                        ),
                                        Job::Acknowledge(rem_id, _) => complete(
                                            rem_id,
                                            Err(EffectFailure::PeerAcknowledgement(
                                                PeerFailureKind::BindingStale,
                                            )),
                                        ),
                                        _ => {}
                                    }
                                }
                                return;
                            }
                        }
                        Job::Deactivate { close_now } => {
                            paused = true;
                            deactivated = true;
                            for (recv_id, _) in std::mem::take(&mut receiving) {
                                complete(
                                    recv_id,
                                    Err(EffectFailure::InterpreterFault(
                                        InterpreterFault::Interrupted,
                                    )),
                                );
                            }
                            let close_now = close_now && unacknowledged == 0;
                            let _ =
                                crate::direct_effect::caught_worker(|| adapter.deactivate(close_now));
                            if close_now {
                                while let Ok(rem) = requests.try_recv() {
                                    match rem {
                                        Job::Effect(rem_id, _, _) => complete(
                                            rem_id,
                                            Err(EffectFailure::InterpreterFault(
                                                InterpreterFault::Interrupted,
                                            )),
                                        ),
                                        Job::Acknowledge(rem_id, _) => complete(
                                            rem_id,
                                            Err(EffectFailure::PeerAcknowledgement(
                                                PeerFailureKind::BindingStale,
                                            )),
                                        ),
                                        _ => {}
                                    }
                                }
                                return;
                            }
                        }
                        Job::Pause(value) => paused = value,
                        Job::Poll => {}
                        Job::Stop => {
                            if deactivated {
                                let _ =
                                    crate::direct_effect::caught_worker(|| adapter.deactivate(true));
                            }
                            while let Ok(rem) = requests.try_recv() {
                                match rem {
                                    Job::Effect(rem_id, _, _) => complete(
                                        rem_id,
                                        Err(EffectFailure::InterpreterFault(
                                            InterpreterFault::Interrupted,
                                        )),
                                    ),
                                    Job::Acknowledge(rem_id, _) => complete(
                                        rem_id,
                                        Err(EffectFailure::PeerAcknowledgement(
                                            PeerFailureKind::BindingStale,
                                        )),
                                    ),
                                    _ => {}
                                }
                            }
                            return;
                        }
                    }
                    if !paused {
                        receiving.retain(|id, (binding, after)| {
                            if worker_retired.load(Ordering::Acquire) {
                                complete(
                                    id.clone(),
                                    Err(EffectFailure::InterpreterFault(
                                        InterpreterFault::Interrupted,
                                    )),
                                );
                                return false;
                            }
                            if worker_force_paused.load(Ordering::Acquire) {
                                return true;
                            }
                            let polled = crate::direct_effect::caught_worker(|| {
                                adapter.receive(binding, *after)
                            });
                            let result = match polled {
                                Ok(Ok(stream)) => match stream.events().first() {
                                    None => return true,
                                    Some(envelope) if envelope.binding() != binding || after.is_some_and(|cursor| envelope.cursor() <= cursor) => {
                                        diagnostics.send(format!("circular-kernel: peer receive {id:?} got an envelope outside its request"));
                                        Err(EffectFailure::InterpreterFault(InterpreterFault::Other))
                                    }
                                    Some(envelope) => {
                                        unacknowledged = unacknowledged.saturating_add(1);
                                        Ok(OutcomePayload::PeerEnvelope(envelope.clone()))
                                    }
                                },
                                Ok(Err(failure)) => Err(EffectFailure::Peer(failure.kind())),
                                Err(_) => Err(EffectFailure::InterpreterFault(InterpreterFault::Other)),
                            };
                            complete(id.clone(), result);
                            false
                        });
                    }
                }
            })
            .is_err();
        let worker = Arc::new(Self {
            jobs,
            retired,
            force_paused,
            spawn_failed: AtomicBool::new(spawn_failed),
            active_threads,
            probe_cancellation,
        });
        if spawn_failed {
            wake_for_err.notify();
        }
        match result {
            Some(result) => Adapter::Probing(worker, result),
            None => Adapter::Ready(worker),
        }
    }

    fn submission_queue(
        results: mpsc::Sender<EffectOutcome<EffectId>>,
        wake: OutcomeWake,
        retired: Arc<AtomicBool>,
        force_paused: Arc<AtomicBool>,
        active_threads: Arc<std::sync::atomic::AtomicUsize>,
    ) -> std::io::Result<mpsc::Sender<(EffectId, crate::harness_adapter::DeferredPeerSend)>> {
        let (submissions, queue) =
            mpsc::channel::<(EffectId, crate::harness_adapter::DeferredPeerSend)>();
        active_threads.fetch_add(1, Ordering::AcqRel);
        let sub_guard = WorkerThreadGuard {
            active_threads,
            wake: wake.clone(),
        };
        std::thread::Builder::new().spawn(move || {
            let _sub_guard = sub_guard;
            for (id, send) in queue {
                let result =
                    if retired.load(Ordering::Acquire) || force_paused.load(Ordering::Acquire) {
                        Err(EffectFailure::InterpreterFault(
                            InterpreterFault::Interrupted,
                        ))
                    } else {
                        crate::direct_effect::caught_worker(|| {
                            send()
                                .map(OutcomePayload::SubmissionReceipt)
                                .map_err(|failure| EffectFailure::Peer(failure.kind()))
                        })
                        .unwrap_or(Err(EffectFailure::InterpreterFault(
                            InterpreterFault::Other,
                        )))
                    };
                let _ = results.send(EffectOutcome::new(id, result));
                wake.notify();
            }
        })?;
        Ok(submissions)
    }

    fn send(&self, job: Job) {
        let _ = self.jobs.send(job);
    }

    fn try_send(&self, job: Job) -> bool {
        self.jobs.send(job).is_ok()
    }
}

impl Drop for PeerWorker {
    fn drop(&mut self) {
        self.retired.store(true, Ordering::Release);
        self.probe_cancellation.cancel();
        let _ = self.jobs.send(Job::Stop);
    }
}

pub(crate) struct PeerPort {
    actor: ActorId,
    binding: Option<HarnessBinding>,
    diagnostics: crate::diagnostics::Diagnostics,
    adapter: Adapter,
    retired_on_probe: Option<AdapterHandle>,
    completed: mpsc::Sender<EffectOutcome<EffectId>>,
    results: mpsc::Receiver<EffectOutcome<EffectId>>,
    wake: OutcomeWake,
    pending: BTreeMap<EffectId, Pending>,
    settled: VecDeque<EffectOutcome<EffectId>>,
    handed: BTreeMap<EffectId, (PeerEventEnvelope, Option<AdapterHandle>, bool)>,
    paused: bool,
    force_paused: bool,
    probe_interrupted: bool,
    closing: bool,
    custody: Option<(EffectId, PeerEventEnvelope)>,
    resume: circular_runtime::BindResume,
    fold_resume: fn(&mut circular_runtime::BindResume, &OutcomePayload),
}

struct Pending {
    cause: Stamp<ActorId>,
    observed_at: RecordedInstant,
    effect: PeerEffect,
    state: State,
}

enum State {
    Counted,
    /// Live effect held by an unbound harness, not a replayed effect.
    Unsubmitted,
    Submitted(AdapterHandle),
    Answered,
}

struct RecordedOutcome;

impl PeerOutcomeArrivalStore for RecordedOutcome {
    type Error = std::convert::Infallible;

    fn outcome_arrival_receipt(
        &mut self,
        event: &PeerEventEnvelope,
    ) -> Result<PeerOutcomeArrivalReceipt, Self::Error> {
        Ok(PeerOutcomeArrivalReceipt::new(
            event.binding().clone(),
            event.cursor(),
        ))
    }
}

impl CrashDurablePeerOutcomeArrival for RecordedOutcome {}

impl PeerPort {
    pub(crate) fn idle(&self) -> bool {
        self.pending.is_empty()
            && self.settled.is_empty()
            && self.handed.is_empty()
            && self.custody.is_none()
    }

    pub(crate) fn from_binding(
        actor: ActorId,
        binding: Option<&crate::execution_profile::HarnessBinding>,
        diagnostics: crate::diagnostics::Diagnostics,
    ) -> Self {
        let (completed, results) = mpsc::channel();
        let wake = OutcomeWake::default();
        Self {
            adapter: Adapter::Waiting(HarnessWait::Unbound),
            retired_on_probe: None,
            binding: binding.cloned(),
            actor,
            diagnostics,
            completed,
            results,
            wake,
            pending: BTreeMap::new(),
            settled: VecDeque::new(),
            handed: BTreeMap::new(),
            paused: false,
            force_paused: false,
            probe_interrupted: false,
            closing: false,
            custody: None,
            resume: Default::default(),
            fold_resume: circular_runtime::BindResume::recorded,
        }
    }

    pub(crate) fn with_resume_fold(
        mut self,
        fold: fn(&mut circular_runtime::BindResume, &OutcomePayload),
    ) -> Self {
        self.fold_resume = fold;
        self
    }

    /// Only settled acknowledgements advance the cursor presented at reattachment.
    pub(crate) fn resumes_binding(outcome: &OutcomePayload) -> bool {
        matches!(
            outcome,
            OutcomePayload::PeerBinding(_)
                | OutcomePayload::SubmissionReceipt(_)
                | OutcomePayload::PeerAcknowledged(_)
                | OutcomePayload::UnbindReceipt(_)
        )
    }

    pub(crate) fn recorded_result(&mut self, outcome: &OutcomePayload) {
        if Self::resumes_binding(outcome) {
            (self.fold_resume)(&mut self.resume, outcome);
        }
    }

    fn start_worker(&self) -> Result<Adapter, HarnessWait> {
        let binding = self.binding.as_ref().ok_or(HarnessWait::Unbound)?;
        let factory = binding.endpoint.as_ref().ok_or(HarnessWait::Unbound)?;
        let effective_program = binding
            .program
            .as_ref()
            .map(|p| p.as_path().to_owned())
            .or_else(|| {
                binding
                    .session
                    .as_ref()
                    .filter(|s| s.declaration.version.is_some())
                    .map(|s| s.program.clone())
            });
        let check = if let Some(program) = effective_program {
            if !program.is_absolute() {
                return Err(HarnessWait::ProgramNotExecutable);
            }
            let version_decl = binding.version.as_ref().or_else(|| {
                binding
                    .session
                    .as_ref()
                    .and_then(|s| s.declaration.version.as_ref())
            });
            let version = if let Some(version) = version_decl {
                let state = binding
                    .state
                    .clone()
                    .or_else(|| binding.session.as_ref().map(|s| s.config_directory.clone()))
                    .filter(|dir| dir.is_absolute())
                    .ok_or(HarnessWait::VersionUnsupported)?;
                let home = binding
                    .home
                    .clone()
                    .or_else(|| binding.session.as_ref().map(|s| s.home().to_path_buf()))
                    .filter(|dir| dir.is_absolute())
                    .ok_or(HarnessWait::VersionUnsupported)?;
                let harness_path = binding
                    .harness_path
                    .as_ref()
                    .or_else(|| {
                        binding
                            .session
                            .as_ref()
                            .and_then(|s| s.harness_path.as_ref())
                    })
                    .and_then(|rx| rx.borrow().clone());
                Some((version.clone(), harness_path, state, home))
            } else {
                None
            };
            Some(PeerCheck { program, version })
        } else {
            None
        };
        let binding_for_factory = binding.clone();
        let factory = factory.clone();
        let actor = self.actor.clone();
        let diagnostics = self.diagnostics.clone();
        Ok(PeerWorker::start(
            move || factory(&binding_for_factory, &actor, diagnostics),
            check,
            self.completed.clone(),
            self.wake.clone(),
            self.diagnostics.clone(),
        ))
    }

    pub(crate) fn set_outcome_waker(&self, waker: std::task::Waker) {
        self.wake.bind(waker);
    }

    pub(crate) fn drain_version_wait(&mut self) -> bool {
        let Adapter::Probing(worker, result) = &self.adapter else {
            return false;
        };
        let outcome = match result.try_recv() {
            Ok(outcome) => outcome,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => {
                if worker.spawn_failed.load(Ordering::Acquire) {
                    ProbeOutcome::Fault(InterpreterFault::ResourceExhausted)
                } else {
                    ProbeOutcome::Fault(InterpreterFault::Other)
                }
            }
        };
        let retired = self.retired_on_probe.take();
        match outcome {
            ProbeOutcome::Ready => {
                if let Some(old) = retired {
                    old.send(Job::Retire);
                }
                if self.force_paused {
                    worker.force_paused.store(true, Ordering::Release);
                }
                if self.paused {
                    worker.send(Job::Pause(true));
                }
                self.adapter = Adapter::Ready(worker.clone());
                if self.force_paused && self.closing {
                    self.detach_for_force_paused_close();
                    self.settle_unreachable_closing();
                } else {
                    self.release();
                }
            }
            ProbeOutcome::Wait(wait) => {
                if let Some(old) = retired {
                    old.send(Job::Deactivate {
                        close_now: self.handed.is_empty(),
                    });
                }
                self.adapter = Adapter::Waiting(wait);
                self.settle_unreachable_closing();
            }
            ProbeOutcome::Fault(worker_fault) => {
                if let Some(old) = retired {
                    old.send(Job::Deactivate {
                        close_now: self.handed.is_empty(),
                    });
                }
                self.adapter = Adapter::Waiting(HarnessWait::Unbound);
                for (id, pending) in &mut self.pending {
                    if matches!(pending.state, State::Unsubmitted) {
                        let failure = if matches!(pending.effect, PeerEffect::Acknowledge { .. }) {
                            EffectFailure::PeerAcknowledgement(PeerFailureKind::BindingStale)
                        } else {
                            EffectFailure::InterpreterFault(worker_fault)
                        };
                        pending.state = State::Answered;
                        self.settled
                            .push_back(EffectOutcome::new(id.clone(), Err(failure)));
                    }
                }
            }
        }
        true
    }

    pub(crate) fn harness_wait(&self) -> Option<(super::effect::HarnessWait, RecordedInstant)> {
        let Adapter::Waiting(wait) = self.adapter else {
            return None;
        };
        self.pending.values().find_map(|pending| {
            matches!(pending.state, State::Unsubmitted).then_some((wait, pending.observed_at))
        })
    }

    /// Re-evaluate an unbound/unusable/unsupported harness binding (for example after an
    /// in-place binary upgrade or `PATH` refresh) without disturbing an already active adapter.
    pub(crate) fn release_if_waiting(
        &mut self,
        binding: Option<&crate::execution_profile::HarnessBinding>,
    ) -> bool {
        self.binding = binding.cloned();
        if self.adapter.ready().is_none() {
            self.replace_worker();
        }
        !matches!(self.adapter, Adapter::Waiting(_))
    }

    pub(crate) fn rebind(&mut self, binding: Option<&HarnessBinding>) {
        self.binding = binding.cloned();
        self.replace_worker();
    }

    fn replace_worker(&mut self) {
        let old_adapter = self.adapter.ready().cloned();
        let was_bound = old_adapter.is_some();
        if let Some(adapter) = &old_adapter {
            adapter.retired.store(true, Ordering::Release);
            adapter.send(Job::Pause(true));
        }
        self.collect_outcomes();
        if let Adapter::Probing(worker, _) = &self.adapter {
            worker.probe_cancellation.interrupt();
        }
        if self.force_paused {
            self.probe_interrupted = true;
            let wait = match (&self.binding, &self.adapter) {
                (Some(b), Adapter::Waiting(existing)) if b.endpoint.is_some() => *existing,
                _ => HarnessWait::Unbound,
            };
            self.adapter = Adapter::Waiting(wait);
        } else {
            self.probe_interrupted = false;
            self.adapter = self.start_worker().unwrap_or_else(Adapter::Waiting);
        }
        if let Some(old) = old_adapter.or_else(|| self.retired_on_probe.take()) {
            match self.adapter {
                Adapter::Probing(..) => {
                    if old.try_send(Job::InterruptReceives) {
                        self.retired_on_probe = Some(old);
                    }
                }
                Adapter::Waiting(_) => {
                    old.send(Job::Deactivate {
                        close_now: self.handed.is_empty(),
                    });
                }
                Adapter::Ready(_) => {
                    old.send(Job::Retire);
                }
            }
        }
        self.collect_outcomes();
        if self.paused
            && let Some(adapter) = self.adapter.ready()
        {
            adapter.send(Job::Pause(true));
        }
        if was_bound {
            for pending in self.pending.values_mut() {
                if matches!(pending.state, State::Unsubmitted) {
                    pending.state = State::Counted;
                }
            }
            let interrupted = self.interrupted();
            self.settled.extend(interrupted);
        } else {
            self.release();
        }
        self.settle_unreachable_closing();
    }

    fn release(&mut self) {
        let ids: Vec<_> = self
            .pending
            .iter()
            .filter(|(id, p)| {
                matches!(p.state, State::Unsubmitted)
                    && (!self.paused
                        || matches!(p.effect, PeerEffect::Acknowledge { .. })
                        || (!self.force_paused
                            && (matches!(p.effect, PeerEffect::Unbind { .. })
                                || self.custody.as_ref().is_some_and(|(owner, _)| owner == *id))))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let mut pending = self.pending.remove(&id).expect("local pending effect");
            self.try_submit(&id, &mut pending);
            self.pending.insert(id, pending);
        }
    }

    pub(crate) fn begin(
        &mut self,
        id: EffectId,
        effect: PeerEffect,
        cause: Stamp<ActorId>,
        observed_at: RecordedInstant,
        live: bool,
    ) {
        if !live && let PeerEffect::Acknowledge { envelope, .. } = &effect {
            self.custody = Some((id.clone(), envelope.clone()));
        } else if matches!(effect, PeerEffect::Bind { .. })
            && let Some((owner, _)) = &mut self.custody
        {
            *owner = id.clone();
        }
        let pending = Pending {
            cause,
            observed_at,
            effect,
            state: if live {
                State::Unsubmitted
            } else {
                State::Counted
            },
        };
        if live {
            self.submit(id, pending);
        } else {
            self.pending.insert(id, pending);
        }
    }

    fn submit(&mut self, id: EffectId, mut pending: Pending) {
        if matches!(self.adapter, Adapter::Waiting(_))
            && !matches!(pending.effect, PeerEffect::Acknowledge { .. })
            && (matches!(pending.effect, PeerEffect::Bind { .. }) || self.pending.is_empty())
        {
            self.replace_worker();
        }
        self.try_submit(&id, &mut pending);
        self.pending.insert(id, pending);
        self.settle_unreachable_closing();
    }

    fn try_submit(&mut self, id: &EffectId, pending: &mut Pending) {
        if self.force_paused && !matches!(pending.effect, PeerEffect::Acknowledge { .. }) {
            return;
        }
        if self.adapter.ready().is_none()
            && !matches!(pending.effect, PeerEffect::Acknowledge { .. })
        {
            return;
        }
        if matches!(pending.effect, PeerEffect::Unbind { .. }) {
            self.paused = false;
            self.adapter
                .ready()
                .expect("bound harness")
                .send(Job::Pause(false));
        }
        let (adapter, job) = if let PeerEffect::Acknowledge { envelope, .. } = &pending.effect {
            let received = self.handed.iter().find_map(|(id, (handed, _, recorded))| {
                (*recorded && handed == envelope).then(|| id.clone())
            });
            let adapter = if let Some(received) = received {
                let (_, original, _) = self.handed.remove(&received).expect("recorded receive");
                original.or_else(|| self.adapter.ready().cloned())
            } else if self
                .custody
                .as_ref()
                .is_some_and(|(_, held)| held == envelope)
            {
                self.adapter.ready().cloned()
            } else {
                pending.state = State::Answered;
                self.settled.push_back(EffectOutcome::new(
                    id.clone(),
                    Err(EffectFailure::PeerAcknowledgement(
                        PeerFailureKind::NoPendingEvent,
                    )),
                ));
                return;
            };
            self.custody = Some((id.clone(), envelope.clone()));
            let Some(adapter) = adapter else {
                pending.state = State::Answered;
                self.settled.push_back(EffectOutcome::new(
                    id.clone(),
                    Err(EffectFailure::PeerAcknowledgement(
                        PeerFailureKind::BindingNotFound,
                    )),
                ));
                return;
            };
            let committed =
                circular_runtime::commit_peer_event(&mut RecordedOutcome, envelope.clone())
                    .expect("recorded arrival receipt matches its envelope");
            (adapter, Job::Acknowledge(id.clone(), committed))
        } else {
            let resume = if matches!(pending.effect, PeerEffect::Bind { .. }) {
                self.resume.clone()
            } else {
                Default::default()
            };
            (
                self.adapter.ready().expect("bound harness").clone(),
                Job::Effect(id.clone(), pending.effect.clone(), resume),
            )
        };
        if adapter.try_send(job) {
            pending.state = State::Submitted(adapter);
        } else {
            let spawn_failed = adapter.spawn_failed.load(Ordering::Acquire);
            if spawn_failed
                && self
                    .adapter
                    .ready()
                    .is_some_and(|current| Arc::ptr_eq(current, &adapter))
            {
                self.adapter = Adapter::Waiting(HarnessWait::Unbound);
            }
            let failure = if matches!(pending.effect, PeerEffect::Acknowledge { .. }) {
                EffectFailure::PeerAcknowledgement(PeerFailureKind::BindingStale)
            } else if spawn_failed {
                EffectFailure::InterpreterFault(InterpreterFault::ResourceExhausted)
            } else {
                EffectFailure::InterpreterFault(InterpreterFault::Interrupted)
            };
            pending.state = State::Answered;
            self.settled
                .push_back(EffectOutcome::new(id.clone(), Err(failure)));
        }
    }

    fn execute(
        adapter: &mut dyn PeerAdapter,
        effect: &PeerEffect,
        resume: &circular_runtime::BindResume,
    ) -> Result<OutcomePayload, EffectFailure> {
        let named = match effect {
            PeerEffect::Bind { request, .. } => Some(request.adapter()),
            PeerEffect::Send { request, .. } => Some(request.target().adapter()),
            PeerEffect::Unbind { .. }
            | PeerEffect::Receive { .. }
            | PeerEffect::Acknowledge { .. } => None,
        };
        if named.is_some_and(|name| name != adapter.name()) {
            return Err(EffectFailure::Peer(PeerFailureKind::WrongAdapter));
        }
        match effect {
            PeerEffect::Bind { request, .. } => adapter
                .bind(request.clone(), resume)
                .map(OutcomePayload::PeerBinding),
            PeerEffect::Send { request, .. } => adapter
                .send(request.clone())
                .map(OutcomePayload::SubmissionReceipt),
            PeerEffect::Unbind { binding, .. } => {
                adapter.unbind(binding).map(OutcomePayload::UnbindReceipt)
            }
            PeerEffect::Receive { .. } => unreachable!("a receive waits for its envelope"),
            PeerEffect::Acknowledge { .. } => unreachable!("acknowledgement handled above"),
        }
        .map_err(|failure| EffectFailure::Peer(failure.kind()))
    }

    pub(crate) fn recorded(&self, id: &EffectId) -> Option<(Stamp<ActorId>, Option<EffectTerm>)> {
        self.pending.get(id).map(|pending| {
            (
                pending.cause.clone(),
                Some(EffectTerm::Peer(PeerEffectTerm::from(&pending.effect))),
            )
        })
    }

    pub(crate) fn answered(&mut self, outcome: &EffectOutcome<EffectId>) {
        let id = outcome.correlation();
        if let Some(pending) = self.pending.get_mut(id) {
            pending.state = State::Answered;
            if let Ok(OutcomePayload::PeerEnvelope(envelope)) = outcome.result() {
                self.handed
                    .insert(id.clone(), (envelope.clone(), None, true));
            }
        }
    }

    pub(crate) fn settle(&mut self, outcome: &EffectOutcome<EffectId>, closing: bool) {
        let id = outcome.correlation();
        let pending = self.pending.remove(id);
        let retry_bind = !closing
            && outcome.result().is_err()
            && pending.is_some_and(|p| matches!(p.effect, PeerEffect::Bind { .. }));
        if let Some((owner, _)) = &self.custody {
            let released = matches!(outcome.result(), Ok(OutcomePayload::UnbindReceipt(_)))
                && !self.pending.contains_key(owner);
            if released || (owner == id && !retry_bind) {
                self.custody = None;
            }
        }
        self.handed.remove(id);
    }

    /// The receive arrival is durable. Its hook can now issue a separate acknowledgement.
    pub(crate) fn recorded_receive(&mut self, id: &EffectId) {
        if let Some((_, _, recorded)) = self.handed.get_mut(id) {
            *recorded = true;
        }
    }

    pub(crate) fn awaiting(&self) -> bool {
        matches!(self.adapter, Adapter::Probing(..))
            || !self.settled.is_empty()
            || self
                .pending
                .values()
                .any(|pending| matches!(pending.state, State::Submitted(_)))
    }

    fn drain_results_once(&mut self) {
        for outcome in self.results.try_iter() {
            let Some(pending) = self.pending.get_mut(outcome.correlation()) else {
                continue;
            };
            let State::Submitted(adapter) = &pending.state else {
                continue;
            };
            let lost = matches!(
                (&pending.effect, outcome.result()),
                (PeerEffect::Bind { .. }, Err(_))
                    | (
                        PeerEffect::Unbind { .. },
                        Ok(OutcomePayload::UnbindReceipt(_))
                            | Err(EffectFailure::Peer(
                                PeerFailureKind::AdapterUnavailable
                                    | PeerFailureKind::BindingStale
                                    | PeerFailureKind::BindingNotFound
                            ))
                    )
                    | (
                        PeerEffect::Receive { .. },
                        Err(EffectFailure::Peer(
                            PeerFailureKind::AdapterUnavailable
                                | PeerFailureKind::BindingStale
                                | PeerFailureKind::BindingNotFound
                        ))
                    )
                    | (
                        PeerEffect::Acknowledge { .. },
                        Err(EffectFailure::PeerAcknowledgement(
                            PeerFailureKind::BindingStale | PeerFailureKind::BindingNotFound
                        ))
                    )
            );
            if lost
                && self
                    .adapter
                    .ready()
                    .is_some_and(|current| Arc::ptr_eq(current, adapter))
            {
                adapter.retired.store(true, Ordering::Release);
                let close_now = !matches!(outcome.result(), Ok(OutcomePayload::PeerEnvelope(_)))
                    && self.handed.is_empty();
                adapter.send(Job::Deactivate { close_now });
                self.adapter = Adapter::Waiting(HarnessWait::Unbound);
            }
            if let Ok(OutcomePayload::PeerEnvelope(envelope)) = outcome.result() {
                self.handed.insert(
                    outcome.correlation().clone(),
                    (envelope.clone(), Some(adapter.clone()), false),
                );
            }
            pending.state = State::Answered;
            self.settled.push_back(outcome);
        }
    }

    fn collect_outcomes(&mut self) {
        self.drain_results_once();
        let mut known_dead: Vec<AdapterHandle> = Vec::new();
        for pending in self.pending.values() {
            if let State::Submitted(sub) = &pending.state
                && sub.active_threads.load(Ordering::Acquire) == 0
                && !known_dead.iter().any(|d| Arc::ptr_eq(d, sub))
            {
                known_dead.push(sub.clone());
            }
        }
        if !known_dead.is_empty() {
            self.drain_results_once();
            for (id, pending) in &mut self.pending {
                if let State::Submitted(sub) = &pending.state
                    && known_dead.iter().any(|d| Arc::ptr_eq(d, sub))
                {
                    let failure = if matches!(pending.effect, PeerEffect::Acknowledge { .. }) {
                        EffectFailure::PeerAcknowledgement(PeerFailureKind::BindingStale)
                    } else {
                        EffectFailure::InterpreterFault(InterpreterFault::Other)
                    };
                    pending.state = State::Answered;
                    self.settled
                        .push_back(EffectOutcome::new(id.clone(), Err(failure)));
                }
            }
        }
        self.settle_unreachable_closing();
    }

    /// Take the next completed peer effect.
    pub(crate) fn poll(&mut self) -> Poll<EffectOutcome<EffectId>> {
        self.collect_outcomes();
        self.settled.pop_front().map_or(Poll::Pending, Poll::Ready)
    }

    pub(crate) fn pause(&mut self, force: bool) {
        self.paused = true;
        self.force_paused |= force;
        if self.force_paused && self.closing {
            self.detach_for_force_paused_close();
            self.settle_unreachable_closing();
        } else if let Some(adapter) = self.adapter.ready() {
            if self.force_paused {
                adapter.force_paused.store(true, Ordering::Release);
            }
            adapter.send(Job::Pause(true));
        } else if force && let Adapter::Probing(worker, _) = &self.adapter {
            worker.probe_cancellation.interrupt();
            if let Some(old) = self.retired_on_probe.take() {
                old.force_paused.store(true, Ordering::Release);
                old.send(Job::Deactivate {
                    close_now: self.handed.is_empty(),
                });
            }
            self.probe_interrupted = true;
            self.adapter = Adapter::Waiting(HarnessWait::Unbound);
            self.settle_unreachable_closing();
        }
    }

    fn detach_for_force_paused_close(&mut self) {
        self.collect_outcomes();
        if let Some(adapter) = self.adapter.ready().cloned() {
            adapter.force_paused.store(true, Ordering::Release);
            adapter.retired.store(true, Ordering::Release);
            adapter.send(Job::Deactivate {
                close_now: self.handed.is_empty(),
            });
            self.adapter = Adapter::Waiting(HarnessWait::Unbound);
        } else if let Adapter::Probing(worker, _) = &self.adapter {
            worker.probe_cancellation.interrupt();
            if let Some(old) = self.retired_on_probe.take() {
                old.force_paused.store(true, Ordering::Release);
                old.send(Job::Deactivate {
                    close_now: self.handed.is_empty(),
                });
            }
            self.probe_interrupted = true;
            self.adapter = Adapter::Waiting(HarnessWait::Unbound);
        }
    }

    /// Record effects that can no longer reach a worker during close.
    pub(crate) fn closing(&mut self) {
        self.closing = true;
        if self.force_paused {
            self.detach_for_force_paused_close();
        }
        self.settle_unreachable_closing();
    }

    fn settle_unreachable_closing(&mut self) {
        if !self.closing {
            return;
        }
        let can_submit =
            !self.force_paused && matches!(self.adapter, Adapter::Ready(_) | Adapter::Probing(..));
        let custody = self.custody.as_ref().map(|(owner, _)| owner);
        for (id, pending) in &mut self.pending {
            if matches!(pending.state, State::Unsubmitted)
                && (!can_submit
                    || (matches!(pending.effect, PeerEffect::Bind { .. }) && custody != Some(id)))
            {
                pending.state = State::Answered;
                self.settled.push_back(EffectOutcome::new(
                    id.clone(),
                    Err(EffectFailure::TransportUnreached),
                ));
            }
        }
    }

    pub(crate) fn resume(&mut self) {
        self.paused = false;
        self.force_paused = false;
        if std::mem::take(&mut self.probe_interrupted) {
            self.replace_worker();
            return;
        }
        if let Some(adapter) = self.adapter.ready() {
            adapter.force_paused.store(false, Ordering::Release);
            adapter.send(Job::Pause(false));
        }
        self.release();
    }

    pub(crate) fn interrupted(&mut self) -> Vec<EffectOutcome<EffectId>> {
        let mut interrupted = Vec::new();
        for (id, pending) in &mut self.pending {
            if matches!(pending.state, State::Counted) {
                pending.state = State::Answered;
                interrupted.push(EffectOutcome::new(
                    id.clone(),
                    Err(EffectFailure::InterpreterFault(
                        InterpreterFault::Interrupted,
                    )),
                ));
            }
        }
        interrupted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use circular_runtime::{GrantIssuer, PeerBindingId, PeerReceiveGrant};

    #[test]
    fn resume_and_binding_updates_do_not_submit_a_replayed_receive() {
        for paused in [false, true] {
            let actor = circular_plan::NamedActorId::new(
                circular_plan::ScopeId::root(),
                circular_plan::Name::from_normalized("endpoint"),
            );
            let mut port = PeerPort::from_binding(actor.as_actor_id(), None, Default::default());
            let id = crate::test_effect_for(actor.clone(), 1);
            let cause = Stamp::from_event_producer(
                circular_core::Tick::ZERO,
                actor,
                circular_core::Sequence::FIRST,
                circular_core::RevisionEpochId::new(1),
            );
            port.begin(
                id.clone(),
                PeerEffect::Receive {
                    grant: GrantIssuer::new().issue(&PeerReceiveGrant::peer_receive([])),
                    binding: PeerBindingId::try_new(b"previous-process".as_slice()).unwrap(),
                    after: None,
                },
                cause,
                RecordedInstant::from_millis(0),
                false,
            );
            if paused {
                port.pause(false);
            }
            port.resume();
            port.rebind(Some(&crate::execution_profile::HarnessBinding {
                endpoint: Some(Arc::new(|_, _, _| {
                    Box::new(circular_runtime::MemoryPeerAdapter::new(
                        circular_runtime::PeerAdapterName::try_new("memory").unwrap(),
                    ))
                })),
                ..Default::default()
            }));
            assert_eq!(
                port.interrupted(),
                vec![EffectOutcome::new(
                    id,
                    Err(EffectFailure::InterpreterFault(
                        InterpreterFault::Interrupted
                    ))
                )]
            );
            assert!(
                !port.awaiting(),
                "the new adapter was never given the old receive"
            );
        }
    }
}
