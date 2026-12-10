use super::{
    platform::RootLifetime,
    root_execution::{Execution, Failure, Retirement},
};
use crate::kernel::system::SystemFold;
use circular_core::Value;
use circular_plan::NamedActorId;
use circular_protocol::rejection_code::RejectionReason;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, Weak};

/// A site that did not open. `project` is its identity when it has one; a site whose identity
/// was never read shows its directory name, its element's `name`, instead.
pub(crate) struct Unopened {
    pub(crate) project: Option<[u8; 32]>,
    pub(crate) failure: Failure,
}

/// What a site's opening settled to.
pub(crate) enum Site {
    Open(Arc<RootLifetime>),
    Unopened(Arc<Unopened>),
}

/// One site's opening result hand (J3). Its own thread settles it once; a Hello naming the
/// site waits on it. The bundle closing ends that wait: the daemon is ending.
pub(crate) struct Slot {
    state: Mutex<SlotState>,
    settled: Condvar,
}

enum SlotState {
    /// The site is opening. `project` is its identity once J1 read it, or once its creation
    /// was recorded. `closed` is the bundle's closing, which ends every wait on this slot.
    Opening {
        project: Option<[u8; 32]>,
        closed: bool,
    },
    Settled {
        site: Site,
        /// This root's output drain hand. A site without an identity owns none.
        output: Option<Arc<crate::diagnostics::DiagnosticOutput>>,
    },
    /// A settled root that left the bundle's hands: the daemon ended it.
    Taken,
}

/// What a closed bundle hands back to the thread that settled or appended a slot: the
/// daemon is ending, and that thread ends what it opened.
pub(crate) struct Returned {
    pub(crate) site: Option<Site>,
    pub(crate) output: Option<Arc<crate::diagnostics::DiagnosticOutput>>,
}

impl Slot {
    /// A site whose opening has begun. A discovered site's identity is unread; a creation
    /// knows its ProjectId before its site is made.
    pub(crate) fn opening(project: Option<[u8; 32]>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SlotState::Opening {
                project,
                closed: false,
            }),
            settled: Condvar::new(),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, SlotState> {
        self.state.lock().expect("site slot poisoned")
    }

    /// Wait until this site settles or the bundle closes. A pipeline Hello waits here on its
    /// session's own thread, holding no bundle lock.
    pub(crate) fn wait(&self) -> Resolved {
        let mut state = self.state();
        loop {
            match &*state {
                SlotState::Opening { closed: false, .. } => {
                    state = self.settled.wait(state).expect("site slot poisoned");
                }
                SlotState::Settled { site, .. } => return site.resolved(),
                SlotState::Opening { closed: true, .. } | SlotState::Taken => {
                    return Resolved::Refused(RejectionReason::PipelineUnavailable);
                }
            }
        }
    }

    /// The daemon is ending: every wait on this slot, still opening, ends.
    pub(crate) fn close(&self) {
        if let SlotState::Opening { closed, .. } = &mut *self.state() {
            *closed = true;
        }
        self.settled.notify_all();
    }

    /// Takes a settled slot's hands for its own thread to end. A slot still opening keeps
    /// opening; its own thread ends it when it settles.
    fn take(&self) -> Returned {
        let mut state = self.state();
        if !matches!(&*state, SlotState::Settled { .. }) {
            return Returned {
                site: None,
                output: None,
            };
        }
        let SlotState::Settled { site, output } = std::mem::replace(&mut *state, SlotState::Taken)
        else {
            unreachable!("matched above")
        };
        Returned {
            site: Some(site),
            output,
        }
    }
}

impl Site {
    fn resolved(&self) -> Resolved {
        match self {
            Site::Open(root) => Resolved::Open(root.clone()),
            Site::Unopened(unopened) => Resolved::Refused(unopened.failure.reason()),
        }
    }
}

struct Element {
    /// The site's directory name, `<ProjectId as 64 lowercase hex>`.
    name: String,
    slot: Arc<Slot>,
}

#[derive(Default)]
struct Inner {
    elements: Vec<Element>,
    closed: bool,
    /// List readers' wakes. A reader that ended leaves a dead hand, removed when a reader
    /// registers or a site is added.
    wakes: Vec<Weak<engine::wake::Wake>>,
}

impl Inner {
    /// The live list readers' wakes; dead hands leave.
    fn live_wakes(&mut self) -> Vec<Arc<engine::wake::Wake>> {
        self.wakes.retain(|wake| wake.strong_count() > 0);
        self.wakes.iter().filter_map(Weak::upgrade).collect()
    }
}

#[derive(Clone)]
pub(crate) struct Roots(Arc<Mutex<Inner>>);

/// What a Hello target names in the bundle.
pub(crate) enum Resolved {
    Open(Arc<RootLifetime>),
    /// The site is opening; the Hello waits on its slot.
    Opening(Arc<Slot>),
    Refused(RejectionReason),
    Unresolved,
}

/// One element's published state, without its row. Two marks that are the same build the same
/// row, so a reader whose mark did not move builds nothing.
#[derive(Clone)]
pub(crate) struct Mark {
    name: String,
    state: MarkState,
}

#[derive(Clone)]
enum MarkState {
    Opening {
        project: Option<[u8; 32]>,
    },
    Root {
        project: [u8; 32],
        name: Option<String>,
        execution: Execution,
        lifecycle: Option<Arc<SystemFold>>,
        unstood: Option<Arc<[NamedActorId]>>,
        word: &'static str,
        failure: Option<Failure>,
    },
    Unopened(Arc<Unopened>),
}

impl Mark {
    pub(crate) fn same(&self, other: &Self) -> bool {
        match (&self.state, &other.state) {
            (MarkState::Opening { project: a }, MarkState::Opening { project: b }) => a == b,
            (
                MarkState::Root {
                    name: na,
                    execution: a,
                    lifecycle: la,
                    unstood: ua,
                    word: wa,
                    failure: fa,
                    ..
                },
                MarkState::Root {
                    name: nb,
                    execution: b,
                    lifecycle: lb,
                    unstood: ub,
                    word: wb,
                    failure: fb,
                    ..
                },
            ) => {
                a.same(b)
                    && na == nb
                    && wa == wb
                    && fa == fb
                    && ua == ub
                    && match (la, lb) {
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        (None, None) => true,
                        _ => false,
                    }
            }
            (MarkState::Unopened(a), MarkState::Unopened(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// The row this mark builds.
    pub(crate) fn row(&self) -> Result<Value, String> {
        let identity = |project: Option<&[u8; 32]>| match project {
            Some(project) => (Value::Bytes(project.to_vec()), Value::Null),
            None => (Value::Null, Value::string(self.name.as_str())),
        };
        let ((project, site), name, fold, unstood, execution, failure) = match &self.state {
            MarkState::Opening { project } => (
                identity(project.as_ref()),
                Value::Null,
                None,
                None,
                Value::string("opening"),
                None,
            ),
            MarkState::Root {
                project,
                name,
                lifecycle,
                unstood,
                word,
                failure,
                ..
            } => (
                identity(Some(project)),
                name.as_deref().map_or(Value::Null, Value::string),
                lifecycle.as_deref(),
                unstood.as_deref(),
                Value::string(*word),
                failure.clone(),
            ),
            MarkState::Unopened(unopened) => (
                identity(unopened.project.as_ref()),
                Value::Null,
                None,
                None,
                Value::string("failed"),
                Some(unopened.failure.clone()),
            ),
        };
        let unstood = match unstood {
            None => Value::Null,
            Some(actors) => Value::array(
                actors
                    .iter()
                    .map(|actor| {
                        circular_protocol::boundary_port::encode_boundary_actor_key(
                            &circular_runtime::product_identity::wire_named_actor(actor),
                        )
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| format!("pipeline root observation {}: {e:?}", self.name))?,
            ),
        };
        let lifecycle = fold.map_or(Value::Null, |fold| {
            Value::string(super::daemon_health::lifecycle_word(fold).as_str())
        });
        let pause = super::daemon_health::pause_value(fold)
            .map_err(|e| format!("pipeline root observation {}: {e}", self.name))?;
        Value::object([
            ("project", project),
            ("site", site),
            ("name", name),
            ("lifecycle", lifecycle),
            ("pause", pause),
            ("execution", execution),
            ("unstood", unstood),
            (
                "failure",
                failure.as_ref().map_or(Value::Null, |f| {
                    Value::UInt(f.reason().recorded_code().into())
                }),
            ),
            (
                "failure_detail",
                failure.map_or(Value::Null, |f| f.detail().to_value()),
            ),
        ])
        .map_err(|e| format!("pipeline root observation {}: {e:?}", self.name))
    }
}

impl Roots {
    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().expect("daemon root bundle poisoned")
    }

    /// The boot's bundle: one element per discovered site, each slot opening, in the order the
    /// sites were found. A pipeline created later joins it through [`Self::add`].
    pub(crate) fn discovered(sites: &[(String, Arc<Slot>)]) -> Self {
        Self(Arc::new(Mutex::new(Inner {
            elements: sites
                .iter()
                .map(|(name, slot)| Element {
                    name: name.clone(),
                    slot: slot.clone(),
                })
                .collect(),
            ..Inner::default()
        })))
    }

    /// Append one site's slot. A closed bundle hands back what that slot already settled to:
    /// the daemon is ending, and the caller ends it. A slot still opening is ended by its own
    /// thread when it settles.
    pub(crate) fn add(&self, name: String, slot: Arc<Slot>) -> Result<(), Returned> {
        let mut inner = self.inner();
        if inner.closed {
            return Err(slot.take());
        }
        let wakes = inner.live_wakes();
        if let SlotState::Settled {
            site: Site::Open(root),
            ..
        } = &*slot.state()
        {
            for wake in &wakes {
                root.world.register_publication_wake(wake);
            }
        }
        inner.elements.push(Element { name, slot });
        drop(inner);
        for wake in wakes {
            wake.notify();
        }
        Ok(())
    }

    /// A discovered site's identity, read by J1 on its own thread: its row turns from the
    /// site's name to its ProjectId.
    pub(crate) fn identify(&self, slot: &Slot, identity: [u8; 32]) {
        let mut inner = self.inner();
        if let SlotState::Opening { project, .. } = &mut *slot.state() {
            *project = Some(identity);
        }
        let wakes = inner.live_wakes();
        drop(inner);
        for wake in wakes {
            wake.notify();
        }
    }

    /// One site's opening settles, on its own thread. Waiting Hellos and list readers see it;
    /// an opened root's publications wake the list readers from now on. A closed bundle hands
    /// it all back: the daemon is ending, and the settling thread ends it.
    pub(crate) fn settle(
        &self,
        slot: &Slot,
        site: Site,
        output: Option<Arc<crate::diagnostics::DiagnosticOutput>>,
    ) -> Result<(), Returned> {
        Self::settle_held(self.inner(), slot, site, output)
    }

    pub(crate) fn settle_if_opening(&self, slot: &Slot, failure: Failure) -> Result<(), Returned> {
        let inner = self.inner();
        let project = match &*slot.state() {
            SlotState::Opening { project, .. } => *project,
            SlotState::Settled { .. } | SlotState::Taken => return Ok(()),
        };
        let site = Site::Unopened(Arc::new(Unopened { project, failure }));
        Self::settle_held(inner, slot, site, None)
    }

    /// [`Self::settle`] under the bundle lock its caller holds.
    fn settle_held(
        mut inner: std::sync::MutexGuard<'_, Inner>,
        slot: &Slot,
        site: Site,
        output: Option<Arc<crate::diagnostics::DiagnosticOutput>>,
    ) -> Result<(), Returned> {
        if inner.closed {
            slot.close();
            return Err(Returned {
                site: Some(site),
                output,
            });
        }
        let wakes = inner.live_wakes();
        if let Site::Open(root) = &site {
            for wake in &wakes {
                root.world.register_publication_wake(wake);
            }
        }
        *slot.state() = SlotState::Settled { site, output };
        slot.settled.notify_all();
        drop(inner);
        for wake in wakes {
            wake.notify();
        }
        Ok(())
    }

    /// The root a Hello names, found once by its site name.
    pub(crate) fn resolve(&self, project: &[u8; 32]) -> Resolved {
        let name = super::environment::project_text(project);
        let inner = self.inner();
        let Some(element) = inner.elements.iter().find(|element| element.name == name) else {
            return Resolved::Unresolved;
        };
        let state = element.slot.state();
        match &*state {
            SlotState::Settled { site, .. } => site.resolved(),
            SlotState::Opening { .. } => Resolved::Opening(element.slot.clone()),
            SlotState::Taken => Resolved::Refused(RejectionReason::PipelineUnavailable),
        }
    }

    /// A list reader's wake: every opened root's publication, every site that settles, and
    /// every element added later.
    pub(crate) fn register(&self, wake: &Arc<engine::wake::Wake>) {
        let mut inner = self.inner();
        inner.wakes.retain(|wake| wake.strong_count() > 0);
        inner.wakes.push(Arc::downgrade(wake));
        for element in &inner.elements {
            if let SlotState::Settled {
                site: Site::Open(root),
                ..
            } = &*element.slot.state()
            {
                root.world.register_publication_wake(wake);
            }
        }
    }

    /// Each element's current mark, in the order the sites were added.
    pub(crate) fn marks(&self) -> Vec<Mark> {
        let slots = self
            .inner()
            .elements
            .iter()
            .map(|element| (element.name.clone(), element.slot.clone()))
            .collect::<Vec<_>>();
        slots
            .into_iter()
            .map(|(name, slot)| {
                let site = match &*slot.state() {
                    SlotState::Opening { project, .. } => Err(*project),
                    SlotState::Settled {
                        site: Site::Open(root),
                        ..
                    } => Ok(Ok(root.clone())),
                    SlotState::Settled {
                        site: Site::Unopened(unopened),
                        ..
                    } => Ok(Err(unopened.clone())),
                    SlotState::Taken => Err(None),
                };
                Mark {
                    state: match site {
                        Err(project) => MarkState::Opening { project },
                        Ok(Ok(root)) => {
                            let execution = root.world.execution();
                            let failure = execution.failure();
                            let (lifecycle, unstood) = match &execution {
                                Execution::Standing(owner) => {
                                    let published = owner.pipeline.publication();
                                    let unstood = if failure.is_some()
                                        || owner.pipeline.fatal_end().completed_shutdown()
                                    {
                                        None
                                    } else {
                                        published.unstood.clone()
                                    };
                                    (Some(published.state.clone()), unstood)
                                }
                                Execution::Failed(_) => (execution.lifecycle(), None),
                            };
                            MarkState::Root {
                                project: root.world.read().authoring.creation().project,
                                name: root.world.read().authoring.name().map(str::to_owned),
                                lifecycle,
                                unstood,
                                word: execution_word(&execution, failure.is_some()),
                                failure,
                                execution,
                            }
                        }
                        Ok(Err(unopened)) => MarkState::Unopened(unopened),
                    },
                    name,
                }
            })
            .collect()
    }

    pub(crate) fn rows(&self) -> Result<Vec<Value>, String> {
        self.marks().iter().map(Mark::row).collect()
    }

    /// The opened roots, in site order.
    pub(crate) fn open_roots(&self) -> Vec<Arc<RootLifetime>> {
        self.inner()
            .elements
            .iter()
            .filter_map(|element| match &*element.slot.state() {
                SlotState::Settled {
                    site: Site::Open(root),
                    ..
                } => Some(root.clone()),
                _ => None,
            })
            .collect()
    }

    /// Daemon shutdown closes the bundle: no creation adds a root after this, and every wait
    /// on a site still opening ends. It returns the opened roots to end, every output to
    /// drain, and the webhook input owners, which the first close hands out.
    pub(crate) fn close(&self) -> Closed {
        let mut inner = self.inner();
        inner.closed = true;
        let mut closed = Closed::default();
        for element in &inner.elements {
            let mut state = element.slot.state();
            match &mut *state {
                SlotState::Opening { closed, .. } => {
                    *closed = true;
                    element.slot.settled.notify_all();
                }
                SlotState::Settled { site, output } => {
                    if let Site::Open(root) = site {
                        closed.roots.push(root.clone());
                    }
                    closed.outputs.extend(output.clone());
                }
                SlotState::Taken => {}
            }
        }
        closed
    }
}

/// What closing the bundle hands the daemon.
#[derive(Default)]
pub(crate) struct Closed {
    pub(crate) roots: Vec<Arc<RootLifetime>>,
    pub(crate) outputs: Vec<Arc<crate::diagnostics::DiagnosticOutput>>,
}

pub(crate) fn execution_value(execution: &Execution) -> Value {
    Value::string(execution_word(execution, execution.failure().is_some()))
}

fn execution_word(execution: &Execution, failed: bool) -> &'static str {
    match execution.retirement() {
        Some(Retirement::Retiring) => return "retiring",
        Some(Retirement::Retired) => return "retired",
        None => {}
    }
    if failed {
        return "failed";
    }
    match execution {
        Execution::Standing(_) => "standing",
        Execution::Failed(_) => "failed",
    }
}

pub(crate) fn site_identity(site: &Path) -> Result<[u8; 32], (Failure, String)> {
    use circular_store::SqliteJournalError as E;
    let path = engine::state_journal::state_journal_path(site);
    let read = |error: E| {
        let failure = match &error {
            E::Missing(_) => Failure::SiteCreationMissing,
            E::UnsupportedSchema { .. }
            | E::UnsupportedJournalFormat { .. }
            | E::UnsupportedRecordFormat { .. } => Failure::SiteUnsupportedFormat,
            _ => Failure::SiteUnreadable,
        };
        (failure, format!("{}: {error}", path.display()))
    };
    let missing = || {
        (
            Failure::SiteCreationMissing,
            format!("{} has no creation record", path.display()),
        )
    };
    let journal = circular_store::SqliteJournal::open_read_only_namespace(
        &path,
        engine::state_journal::ARRIVAL_JOURNAL_NAMESPACE,
    )
    .map_err(read)?;
    let first = journal
        .namespace_first_commit()
        .map_err(read)?
        .ok_or_else(missing)?;
    let (_, payload) = journal.namespace_payload_at(first).map_err(read)?;
    let manifest = engine::state_manifest::manifest_payloads(std::iter::once(payload.as_slice()))
        .map_err(|error| {
            (
                Failure::SiteUnsupportedFormat,
                format!("{}: {error}", path.display()),
            )
        })?
        .ok_or_else(missing)?;
    let project = manifest.groups().revision().creation().project;
    let recorded = super::environment::project_text(&project);
    let name = site
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    if recorded != name {
        return Err((
            Failure::SiteIdentityMismatch,
            format!("its creation record names pipeline {recorded}"),
        ));
    }
    Ok(project)
}
