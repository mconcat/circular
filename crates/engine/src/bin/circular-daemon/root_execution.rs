//! A root's failure closes entry immediately; its lifetime thread reclaims execution.
//! Published reads retain the final journal hand after that one ownership transfer.
use crate::daemon::ledger::SystemRuntime;
use crate::daemon::subscription::records::ReadFailure;
use circular_protocol::{
    Partition, declaration_payload::Rejected, rejection_code::RejectionReason,
};
use engine::arrival_commit::ArrivalCommitError;
use std::sync::Arc;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Failure {
    Recorder(ArrivalCommitError),
    RecorderOpen,
    SystemOpen,
    SystemStopped,
    EditStopped,
    /// The site has no journal, or its journal has no creation record.
    SiteCreationMissing,
    /// The site's first authoring entry is not a creation record, or this build does not read
    /// its schema or format.
    SiteUnsupportedFormat,
    /// The site's first authoring entry could not be read.
    SiteUnreadable,
    /// The site's creation record names another ProjectId than the site's name.
    SiteIdentityMismatch,
    /// The site's creation record may or may not have been recorded.
    SiteCreationUnknown,
    DiagnosticsOpen,
    WorkspaceOpen,
    SettingsOpen,
    AuthoringUnsupportedFormat,
    AuthoringCorrupt,
    RunHistoryRetired,
    RunHistoryUnreadable,
    TimeStart,
    SupervisorStart,
    /// The site's opening panicked before its slot settled.
    SiteOpeningPanicked,
    Retired,
}

impl Failure {
    pub(crate) fn authoring_journal(error: &circular_store::SqliteJournalError) -> Self {
        use circular_store::SqliteJournalError as E;
        match error {
            E::UnsupportedSchema { .. }
            | E::UnsupportedJournalFormat { .. }
            | E::UnsupportedRecordFormat { .. } => Self::AuthoringUnsupportedFormat,
            _ => Self::AuthoringCorrupt,
        }
    }

    pub(crate) fn reason(&self) -> RejectionReason {
        match self {
            Self::Recorder(_) => RejectionReason::ArrivalRecorderStopped,
            Self::SiteUnsupportedFormat
            | Self::AuthoringUnsupportedFormat
            | Self::RunHistoryRetired => RejectionReason::JournalFormatRejected,
            Self::SiteCreationUnknown => RejectionReason::CreationOutcomeUnknown,
            _ => RejectionReason::PipelineUnavailable,
        }
    }

    pub(crate) fn detail(&self) -> circular_actors::FailureDetail {
        let code = match self {
            Self::Recorder(error) => return error.detail(),
            Self::RecorderOpen => "recorder.open_failed",
            Self::SystemOpen => "system.open_failed",
            Self::SystemStopped => "system.stopped",
            Self::EditStopped => "edit.stopped",
            Self::SiteCreationMissing => "site.creation_missing",
            Self::SiteUnsupportedFormat => "site.unsupported_format",
            Self::SiteUnreadable => "site.unreadable",
            Self::SiteIdentityMismatch => "site.identity_mismatch",
            Self::SiteCreationUnknown => "site.creation_unknown",
            Self::DiagnosticsOpen => "diagnostics.open_failed",
            Self::WorkspaceOpen => "workspace.open_failed",
            Self::SettingsOpen => "settings.open_failed",
            Self::AuthoringUnsupportedFormat => "authoring.unsupported_format",
            Self::AuthoringCorrupt => "authoring.corrupt",
            Self::RunHistoryRetired => "run_history.retired_records",
            Self::RunHistoryUnreadable => "run_history.unreadable",
            Self::TimeStart => "time.start_failed",
            Self::SupervisorStart => "supervisor.start_failed",
            Self::SiteOpeningPanicked => "site.opening_panicked",
            Self::Retired => "pipeline.retired",
        };
        circular_actors::FailureDetail::new(code, None)
    }

    pub(crate) fn reject(&self, partition: Partition) -> Rejected {
        let reason = if partition == Partition::Lifecycle {
            RejectionReason::PipelineUnavailable
        } else {
            self.reason()
        };
        reason.reject(partition, self.detail().code().to_owned())
    }
}

#[derive(Clone)]
pub(crate) enum Execution {
    Standing(Arc<SystemRuntime>),
    Failed(Arc<Failed>),
}

pub(crate) struct Failed {
    pub(crate) reason: Failure,
    stream: Option<circular_store::StreamId>,
    records: Option<Records>,
    approvals: Option<engine::RuntimeApprovalQueue>,
    end: Option<Arc<crate::kernel::system::FatalEnd>>,
    /// The System column fold this root last published: System's own projection
    /// when it stood, or the selected System fold within the frozen view of a root that never opened.
    lifecycle: Option<Arc<crate::kernel::system::SystemFold>>,
    /// One handoff to this root's lifetime thread. Taking it detaches execution
    /// from every earlier read, without making the publishing session reclaim it.
    reclaim: std::sync::Mutex<Option<Execution>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Retirement {
    Retiring,
    Retired,
}

impl Failed {
    fn failure(&self) -> Failure {
        if self.reason != Failure::Retired {
            return self.reason.clone();
        }
        let stop = match &self.records {
            Some(Records::Publication(reader)) => reader.recorder_stop(),
            _ => None,
        };
        if let Some(stop) = stop {
            return Failure::Recorder(stop.reason().clone());
        }
        match self.end.as_deref() {
            Some(end) => match end.reason() {
                Some(crate::kernel::system::Fatal::RecordOwnerFailed(reason)) => {
                    Failure::Recorder(reason.clone())
                }
                None if end.unexpected() => Failure::SystemStopped,
                None => Failure::Retired,
            },
            None => Failure::Retired,
        }
    }
}

enum Records {
    Publication(crate::product_arrival_journal::ArrivalReadPrefix),
    Frozen(circular_store::JournalView),
    Unreadable(ReadFailure),
}

impl Execution {
    pub(crate) fn unopened(
        journal_path: &std::path::Path,
        execution: &engine::execution_profile::ProductExecutionProfile,
        reason: Failure,
        stream: circular_store::StreamId,
        records: Result<circular_store::JournalView, ReadFailure>,
    ) -> Self {
        let lifecycle = records
            .as_ref()
            .ok()
            .and_then(|view| {
                crate::daemon::daemon_health::system_fold(journal_path, view.end() as u64).ok()
            })
            .map(Arc::new);
        Self::Failed(Arc::new(Failed {
            reason,
            stream: Some(stream),
            approvals: Some(engine::RuntimeApprovalQueue::recorded(
                journal_path,
                execution,
            )),
            records: Some(match records {
                Ok(view) => Records::Frozen(view),
                Err(error) => Records::Unreadable(error),
            }),
            lifecycle,
            end: None,
            reclaim: std::sync::Mutex::new(None),
        }))
    }

    pub(crate) fn retired(&self) -> bool {
        matches!(self, Self::Failed(failed) if failed.reason == Failure::Retired)
    }

    /// A retired root's reclamation: `Retiring` until its writer's final publication, then
    /// `Retired`. A custody without publication records has nothing left to publish.
    pub(crate) fn retirement(&self) -> Option<Retirement> {
        let Self::Failed(failed) = self else {
            return None;
        };
        if failed.reason != Failure::Retired {
            return None;
        }
        Some(match &failed.records {
            Some(Records::Publication(reader)) if !reader.finished() => Retirement::Retiring,
            _ => Retirement::Retired,
        })
    }

    /// The System fold this root published, never a journal fold made for the reader.
    /// A failed root whose selected System records do not fold has none.
    pub(crate) fn lifecycle(&self) -> Option<Arc<crate::kernel::system::SystemFold>> {
        match self {
            Self::Standing(owner) => Some(owner.pipeline.publication().state.clone()),
            Self::Failed(failed) => failed.lifecycle.clone(),
        }
    }

    pub(crate) fn standing(&self) -> Option<&Arc<SystemRuntime>> {
        match self {
            Self::Standing(owner) => Some(owner),
            _ => None,
        }
    }

    /// A failed root retains its journal reader even when no System stood.
    pub(crate) fn approval_reader(&self) -> Option<&engine::RuntimeApprovalQueue> {
        match self {
            Self::Standing(owner) => Some(owner.approval_reader()),
            Self::Failed(failed) => failed.approvals.as_ref(),
        }
    }

    pub(crate) fn stream(&self) -> Option<circular_store::StreamId> {
        match self {
            Self::Standing(owner) => Some(owner.stream),
            Self::Failed(failed) => failed.stream,
        }
    }

    pub(crate) fn read_view(&self) -> Result<Option<circular_store::JournalView>, ReadFailure> {
        match self {
            Self::Standing(owner) => Ok(Some(owner.read_view())),
            Self::Failed(failed) => failed
                .records
                .as_ref()
                .map(|records| match records {
                    Records::Publication(reader) => Ok(reader.read_view()),
                    Records::Frozen(view) => Ok(view.clone()),
                    Records::Unreadable(error) => Err(error.clone()),
                })
                .transpose(),
        }
    }

    pub(crate) fn failure(&self) -> Option<Failure> {
        self.serving().err()
    }

    /// The System that serves this root, or the failure this root publishes instead. A
    /// standing System whose recorder stopped, or whose loop ended unexpectedly or on a
    /// record failure, gives that failure instead. A System that recorded its Shutdown and
    /// ended is not a failure; a read in the shutdown window takes its last publication.
    pub(crate) fn serving(&self) -> Result<&Arc<SystemRuntime>, Failure> {
        match self {
            Self::Failed(failed) => Err(failed.failure()),
            Self::Standing(owner) => {
                let failure = owner
                    .journal
                    .recorder_stop()
                    .map(|stop| Failure::Recorder(stop.reason().clone()))
                    .or_else(|| {
                        owner
                            .pipeline
                            .fatal_end()
                            .reason()
                            .map(|fatal| match fatal {
                                crate::kernel::system::Fatal::RecordOwnerFailed(reason) => {
                                    Failure::Recorder(reason.clone())
                                }
                            })
                    })
                    .or_else(|| {
                        owner
                            .pipeline
                            .fatal_end()
                            .unexpected()
                            .then_some(Failure::SystemStopped)
                    })
                    .or_else(|| match owner.edit_end.outcome() {
                        Some(crate::kernel::edit::End::Recording(reason)) => {
                            Some(Failure::Recorder(reason.clone()))
                        }
                        Some(crate::kernel::edit::End::Unexpected) => Some(Failure::EditStopped),
                        Some(crate::kernel::edit::End::Retired) => Some(Failure::Retired),
                        Some(crate::kernel::edit::End::Drained) | None => None,
                    });
                failure.map_or(Ok(owner), Err)
            }
        }
    }

    /// A records ending is available only after the writer's final publication.
    /// Call before reading the prefix so the acquire orders that read after it.
    pub(crate) fn terminal_failure(&self) -> Result<Option<Failure>, ReadFailure> {
        let Self::Failed(failed) = self else {
            return Ok(None);
        };
        let finished = match &failed.records {
            Some(Records::Publication(reader)) => reader.finished(),
            Some(Records::Frozen(_)) | None => true,
            Some(Records::Unreadable(error)) => return Err(error.clone()),
        };
        Ok(finished.then(|| failed.failure()))
    }

    /// Publish the failure without closing a recorder or dropping a runtime.
    pub(crate) fn fail(&mut self, reason: Failure) {
        if matches!(self, Self::Failed(_)) {
            return;
        }
        let records = match self {
            Self::Standing(owner) => Some(owner.journal.reader()),
            Self::Failed(_) => unreachable!(),
        };
        let failed = Arc::new(Failed {
            reason,
            stream: self.stream(),
            records: records.map(Records::Publication),
            approvals: self
                .standing()
                .and_then(|owner| owner.run.frozen().approval_reader().cloned()),
            lifecycle: self.lifecycle(),
            end: self.standing().map(|owner| owner.pipeline.fatal_end()),
            reclaim: std::sync::Mutex::new(None),
        });
        let previous = std::mem::replace(self, Self::Failed(failed.clone()));
        *failed.reclaim.lock().expect("root reclamation handoff") = Some(previous);
    }

    pub(crate) fn take_reclaim(&self) -> Option<Self> {
        match self {
            Self::Failed(failed) => failed
                .reclaim
                .lock()
                .expect("root reclamation handoff")
                .take(),
            _ => None,
        }
    }

    /// Only the root lifetime thread calls this, outside all commit/publication locks
    /// and outside Tokio. Runtime drop may wait for this root's blocking work. A root whose
    /// supervisor could not start is reclaimed once by its boot thread instead.
    pub(crate) fn reclaim(self) {
        let journal = match self {
            Self::Standing(owner) => {
                owner.pipeline.reclaim();
                owner.journal.clone()
            }
            Self::Failed(_) => unreachable!("failed custody is not an executor"),
        };
        let _ = journal.close();
    }

    pub(crate) fn retire(self) {
        if let Self::Standing(owner) = &self {
            let _ = owner
                .pipeline
                .shutdown(circular_store::ProductShutdownBody {
                    reason: circular_store::RestartReason::Normal,
                });
            let end = owner.pipeline.fatal_end();
            while !end.ended() {
                engine::wake::wait_readable(&[end.as_fd()]).expect("root lifetime descriptors");
            }
        }
        self.reclaim();
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Standing(a), Self::Standing(b)) => Arc::ptr_eq(a, b),
            (Self::Failed(a), Self::Failed(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

/// One root's supervisor. It waits for publications and actual System task ends;
/// it neither runs actor steps nor borrows the daemon accept loop.
pub(crate) struct Supervisor {
    wake: Arc<engine::wake::Wake>,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl Supervisor {
    pub(crate) fn start(
        world: &Arc<crate::daemon::read_world::SharedWorld>,
    ) -> Result<Self, String> {
        use std::sync::atomic::{AtomicBool, Ordering};
        let wake = Arc::new(engine::wake::Wake::new().map_err(|e| e.to_string())?);
        world.register_publication_wake(&wake);
        let stopping = Arc::new(AtomicBool::new(false));
        let observer = Arc::downgrade(world);
        let notice = wake.clone();
        let stopped = stopping.clone();
        let thread = std::thread::Builder::new()
            .name("circular-root-lifetime".into())
            .spawn(move || {
                loop {
                    notice.drain();
                    let Some(world) = observer.upgrade() else {
                        return;
                    };
                    if let Some(previous) = world.take_failed_execution() {
                        if world.execution().retired() {
                            previous.retire();
                        } else {
                            previous.reclaim();
                        }
                        world.wake_sessions();
                        return;
                    }
                    let end = world.system_end();
                    let edit_end = world.edit_end();
                    if stopped.load(Ordering::Acquire)
                        || end.as_ref().is_some_and(|end| end.completed_shutdown())
                    {
                        return;
                    }
                    drop(world);
                    let mut fds = vec![notice.as_fd()];
                    if let Some(end) = &end {
                        fds.push(end.as_fd());
                    }
                    if let Some(end) = &edit_end {
                        if !matches!(end.outcome(), Some(crate::kernel::edit::End::Drained)) {
                            fds.push(end.as_fd());
                        }
                    }
                    engine::wake::wait_readable(&fds).expect("root lifetime descriptors");
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            wake,
            stopping,
            thread: std::sync::Mutex::new(Some(thread)),
        })
    }

    #[cfg(test)]
    pub(crate) fn join(&self) {
        if let Some(thread) = self.thread.lock().unwrap().take() {
            thread.join().expect("root lifetime thread");
        }
    }

    pub(crate) fn stop(&self) {
        self.stopping
            .store(true, std::sync::atomic::Ordering::Release);
        self.wake.notify();
        if let Some(thread) = self.thread.lock().unwrap().take() {
            thread.join().expect("root lifetime thread");
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
    }
}
