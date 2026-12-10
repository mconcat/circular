//! The OwnerLocal product daemon executable.
//!
//! Each actor declares its capability policy in its config. Activation derives
//! HTTP host grants from the request declaration. The owner-private daemon
//! configuration supplies deployment settings and operating limits.
//!
//! The daemon claims the state directory, opens its pipeline roots, and serves
//! local sessions. Live effects and webhook authentication resolve named
//! credentials from the owner's secrets directory.

mod actor_access;
use crate::actor_catalog;
mod approval;
mod approval_effect;
mod daemon_health;
mod harness_settings;
mod pipeline_roots;
#[cfg(test)]
pub(crate) use daemon_health::health_page;
mod ledger;
mod query_catalog;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod read_world;
mod record_rows;
mod restart_query;
mod root_execution;
mod run_control_store;
mod runtime_arrival_retention;
#[path = "../shared/shutdown.rs"]
mod shutdown;
mod subscription_catalog;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use query_catalog::wire_rows as query_wire_rows;
#[cfg(any(test, feature = "test-support"))]
pub(crate) use subscription_catalog::wire_rows as subscription_wire_rows;

use engine::authoring_assembly::ledger as authoring;

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod declaration;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod environment;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod injection;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod query;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod replay;
mod replay_clock;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod run_control;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod session;
mod session_policy;
#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod subscription;

const PROGRAM: &str = "circular-daemon";

fn usage() -> String {
    format!(
        "{}\nLaunchAgents: circular daemon <install|uninstall> --state <directory>\n",
        circular_transport::daemon_usage(PROGRAM, "Circular owner-local engine")
    )
}

pub(super) fn run() -> std::process::ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(exit) = engine::peer_bridges::claude::helper::dispatch(&arguments) {
        return exit;
    }
    if arguments.first().is_some_and(|arg| arg == "__harness-mcp") {
        let [_, socket] = arguments.as_slice() else {
            return std::process::ExitCode::FAILURE;
        };
        return match engine::peer_bridges::mcp::relay(socket) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("harness mcp: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if arguments.first().is_some_and(|arg| arg == "__harness-hook") {
        let (path, statusline) = match arguments.as_slice() {
            [_, path] => (path, false),
            [_, path, flag] if flag == "--statusline" => (path, true),
            _ => return std::process::ExitCode::FAILURE,
        };
        return match engine::peer_bridges::pty::hook::relay(path, statusline) {
            Ok(code) => std::process::ExitCode::from(u8::try_from(code).unwrap_or(1)),
            Err(error) => {
                eprintln!("harness hook: {error}");
                std::process::ExitCode::FAILURE
            }
        };
    }
    if matches!(
        arguments.first().and_then(|arg| arg.to_str()),
        Some("install" | "uninstall")
    ) {
        return circular_cli::daemon_registration::run(arguments);
    }
    match circular_transport::OwnerLocalInvocation::parse(arguments) {
        circular_transport::OwnerLocalInvocation::Help => {
            print!("{}", usage());
            std::process::ExitCode::SUCCESS
        }
        circular_transport::OwnerLocalInvocation::Version => {
            print!("{}", circular_transport::owner_local_version(PROGRAM));
            std::process::ExitCode::SUCCESS
        }
        circular_transport::OwnerLocalInvocation::Arguments(arguments) => platform::run(arguments),
    }
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod platform {
    use crate::daemon::environment::{
        ExecutionMaterials, daemon_config_from_state, execution_materials, secret_vault_from_state,
    };
    use crate::daemon::ledger;
    use crate::daemon::pipeline_roots::{Returned, Roots, Site, Slot, Unopened};
    use crate::daemon::root_execution::Failure;
    use crate::daemon::session::serve_session;
    use crate::daemon::shutdown::Shutdown;
    use circular_transport::{
        DaemonArguments, DaemonArgumentsError, Exit, OwnerLocalSocketError,
        StateDirectoryRejection, current_effective_user,
    };
    use engine::authoring_assembly::ledger as authoring;
    use engine::execution_profile::ProductExecutionProfile;
    use engine::{ClaimedOwnerLocalDaemon, DaemonStartError};
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::Arc;

    pub fn run(raw_arguments: Vec<std::ffi::OsString>) -> ExitCode {
        let arguments = match DaemonArguments::parse(raw_arguments) {
            Ok(arguments) => arguments,
            Err(error) => return fail(Exit::FixRequest, &argument_diagnostic(&error)),
        };

        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return fail(
                Exit::ChooseLocation,
                "HOME is not set. Cannot validate the state directory without your home directory.",
            );
        };

        let shutdown = match Shutdown::install() {
            Ok(shutdown) => shutdown,
            Err(error) => return fail(Exit::ChooseLocation, &error),
        };

        let daemon =
            match ClaimedOwnerLocalDaemon::claim(&arguments, &home, current_effective_user()) {
                Ok(daemon) => daemon,
                Err(error) => return fail(start_exit_code(&error), &error.to_string()),
            };

        eprintln!(
            "circular-daemon: build {}",
            circular_transport::build_identity(crate::daemon::PROGRAM)
        );
        eprintln!(
            "circular-daemon: claimed {} at {}",
            daemon.state_directory().display(),
            daemon.socket_path().display()
        );

        let layout = match Layout::read(daemon.state_directory()) {
            Ok(layout) => layout,
            Err(error) => {
                daemon.release();
                return fail(Exit::ChooseLocation, &error);
            }
        };
        let config = match daemon_config_from_state(&daemon) {
            Ok(config) => config,
            Err(error) => {
                daemon.release();
                return fail(Exit::ChooseLocation, &error);
            }
        };
        for default in &config.defaults_used {
            eprintln!("circular-daemon: config default used: {default}");
        }
        if config.effect_retry_defaulted {
            eprintln!(
                "circular-daemon: config default used: effects.retry_delays={:?}",
                config.effect_retry.ms()
            );
        }
        let secret_vault = match secret_vault_from_state(&daemon, &config) {
            Ok(secret_vault) => secret_vault,
            Err(error) => {
                daemon.release();
                return fail(Exit::ChooseLocation, &error);
            }
        };
        let result = (|| {
            let materials = execution_materials(
                daemon.state_directory(),
                &config,
                secret_vault,
                arguments.reference_agent(),
            )?;
            serve(
                daemon,
                layout,
                materials,
                config.runtime_arrival_limits,
                shutdown,
            )
        })();
        match result {
            Ok(()) => ExitCode::from(Exit::None.tag()),
            Err(error) => fail(Exit::ChooseLocation, &error),
        }
    }

    pub(crate) enum Layout {
        /// Neither `pipelines/` nor an earlier layout's journal: this start creates the first root.
        New,
        /// The site names under `pipelines/`, in name order.
        Sites(Vec<String>),
    }

    impl Layout {
        fn read(state: &Path) -> Result<Self, String> {
            let earlier = engine::state_journal::state_journal_path(state);
            match std::fs::symlink_metadata(&earlier) {
                Ok(_) => {
                    return Err(format!(
                        "journal format rejected code={}: {} contains a journal from an earlier state layout. This build leaves the file unchanged and reads only pipelines under {}",
                        circular_protocol::rejection_code::RejectionReason::JournalFormatRejected
                            .recorded_code(),
                        earlier.display(),
                        state
                            .join(engine::state_journal::PIPELINES_DIRECTORY)
                            .display()
                    ));
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(format!("failed to inspect {}: {error}", earlier.display()));
                }
            }
            let pipelines = state.join(engine::state_journal::PIPELINES_DIRECTORY);
            let entries = match std::fs::read_dir(&pipelines) {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    return Ok(Self::New);
                }
                Err(error) => {
                    return Err(format!("failed to read {}: {error}", pipelines.display()));
                }
            };
            let mut sites = Vec::new();
            for entry in entries {
                let entry = entry
                    .map_err(|error| format!("failed to read {}: {error}", pipelines.display()))?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
                if directory && is_site_name(&name) {
                    sites.push(name);
                } else {
                    eprintln!(
                        "circular-daemon: skipping {} because it is not a pipeline site",
                        pipelines.join(&name).display()
                    );
                }
            }
            sites.sort();
            Ok(Self::Sites(sites))
        }
    }

    fn is_site_name(name: &str) -> bool {
        name.len() == 64
            && name
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }

    pub(crate) struct World {
        pub(crate) settings: crate::daemon::harness_settings::RootSettings,
        pub(crate) system: crate::daemon::root_execution::Execution,
        pub(crate) edit_door: Option<crate::kernel::capability::EditDoor>,
        pub(crate) state_directory: PathBuf,
    }

    pub(crate) struct Opener {
        pipelines: PathBuf,
        materials: ExecutionMaterials,
        settings: crate::daemon::harness_settings::Settings,
        limits: crate::daemon::runtime_arrival_retention::RuntimeArrivalLimits,
        roots: Roots,
        /// The site threads. Daemon shutdown closes this and waits for each one: a root that
        /// settles after the bundle closed ends itself on its thread.
        threads: std::sync::Mutex<SiteThreads>,
    }

    #[derive(Default)]
    struct SiteThreads {
        closed: bool,
        handles: Vec<std::thread::JoinHandle<Result<(), String>>>,
        /// Summaries of openings that ran on the thread that asked for them.
        failures: Vec<String>,
    }

    /// A creation's outcome (J2): its site thread sends it, and the creation answers its caller
    /// with it. The opening goes on after a recorded one. A recorded or unknown creation's slot
    /// is in the bundle by the time its caller has the answer.
    enum Created {
        Recorded { project: [u8; 32], at: u64 },
        NotRecorded(NotCreated),
        Unknown { name: String },
    }

    /// One opening's result for its own thread. A result's `Err` is the daemon summary line
    /// of a root whose end failed on that thread.
    enum Opened {
        Settled(Result<(), String>),
        /// A creation recorded nothing; no site remains.
        NotCreated(NotCreated),
        /// A creation's outcome is unknown; its slot settled as the site's failure row.
        CreationUnknown(Result<(), String>),
    }

    impl Opener {
        /// Boot: the bundle was built with every discovered site's slot opening
        /// ([`Roots::discovered`]); each site opens on its own thread (J1, then its recovery).
        fn discover(self: &Arc<Self>, sites: Vec<(String, Arc<Slot>)>) {
            for (name, slot) in sites {
                let opener = self.clone();
                let site = name.clone();
                let opening = slot.clone();
                self.spawn(&name, slot, move || opener.reopen(site, &opening));
            }
        }

        /// Runs one opening on its own thread; an opening whose thread cannot start runs on
        /// this one. Either way the opening ends in [`opening_ended`], which settles `slot` when
        /// the opening panicked before settling it. False when the daemon is ending: nothing
        /// ran.
        fn spawn(
            &self,
            name: &str,
            slot: Arc<Slot>,
            opening: impl FnOnce() -> Result<(), String> + Send + 'static,
        ) -> bool {
            let mut threads = self.threads.lock().expect("site threads poisoned");
            if threads.closed {
                return false;
            }
            let opening = Arc::new(std::sync::Mutex::new(Some(opening)));
            let run = {
                let opening = opening.clone();
                let roots = self.roots.clone();
                let name = name.to_owned();
                let slot = slot.clone();
                move || {
                    let opening = opening.lock().expect("site opening poisoned").take();
                    opening.map_or(Ok(()), |opening| {
                        opening_ended(&roots, &name, &slot, opening)
                    })
                }
            };
            match std::thread::Builder::new()
                .name("circular-root-open".into())
                .spawn(run)
            {
                Ok(handle) => threads.handles.push(handle),
                Err(error) => {
                    drop(threads);
                    eprintln!(
                        "circular-daemon: site {name}: could not start a thread to open the site ({error}). Opening it on the current thread."
                    );
                    let opening = opening.lock().expect("site opening poisoned").take();
                    if let Some(Err(summary)) =
                        opening.map(|opening| opening_ended(&self.roots, name, &slot, opening))
                    {
                        self.threads
                            .lock()
                            .expect("site threads poisoned")
                            .failures
                            .push(summary);
                    }
                }
            }
            true
        }

        /// Daemon shutdown: no opening starts after this. Waits for every site thread and
        /// returns the summary of the roots whose end failed on them.
        fn join(&self) -> Result<(), String> {
            let (handles, mut failures) = {
                let mut threads = self.threads.lock().expect("site threads poisoned");
                threads.closed = true;
                (
                    std::mem::take(&mut threads.handles),
                    std::mem::take(&mut threads.failures),
                )
            };
            for handle in handles {
                match handle.join() {
                    Ok(Ok(())) => {}
                    Ok(Err(summary)) => failures.push(summary),
                    Err(_) => failures.push("a pipeline's opening thread panicked".to_owned()),
                }
            }
            if failures.is_empty() {
                Ok(())
            } else {
                Err(failures.join("; "))
            }
        }

        /// A discovered site on its own thread: its identity first (J1), then its recovery.
        fn reopen(&self, name: String, slot: &Slot) -> Result<(), String> {
            let site = self.pipelines.join(&name);
            let project = match crate::daemon::pipeline_roots::site_identity(&site) {
                Ok(project) => project,
                Err((failure, detail)) => {
                    eprintln!("circular-daemon: site {name}: {detail}");
                    return self.settle(slot, unopened(None, failure), None);
                }
            };
            self.roots.identify(slot, project);
            match self.open(&name, slot, RootOpening::Reopen { project }) {
                Opened::Settled(result) => result,
                Opened::NotCreated(_) | Opened::CreationUnknown(_) => {
                    unreachable!("a discovered site is not created")
                }
            }
        }

        /// A new root on its own thread. This returns once its creation record's outcome is
        /// known (J2); its opening goes on after a recorded one.
        fn create(self: &Arc<Self>) -> Created {
            let project = match engine::state_manifest::issue_project_identity() {
                Ok(project) => project,
                Err(error) => {
                    return Created::NotRecorded(NotCreated::Unmade(format!(
                        "could not issue a ProjectId: {error}"
                    )));
                }
            };
            let name = crate::daemon::environment::project_text(&project);
            let slot = Slot::opening(Some(project));
            let (sender, received) = std::sync::mpsc::sync_channel(1);
            let started = self.spawn(&name, slot.clone(), {
                let opener = self.clone();
                let slot = slot.clone();
                let name = name.clone();
                let recorded = sender.clone();
                move || {
                    let recorded: Box<dyn FnOnce(u64) + Send> = Box::new(move |at| {
                        let _ = recorded.send(Created::Recorded { project, at });
                    });
                    let opening = RootOpening::Create { project, recorded };
                    match opener.open(&name, &slot, opening) {
                        Opened::Settled(result) => result,
                        Opened::NotCreated(reason) => {
                            let _ = sender.send(Created::NotRecorded(reason));
                            Ok(())
                        }
                        Opened::CreationUnknown(result) => {
                            let _ = sender.send(Created::Unknown { name });
                            result
                        }
                    }
                }
            });
            if !started {
                return Created::NotRecorded(NotCreated::Unmade("the daemon is ending".to_owned()));
            }
            let created = received
                .recv()
                .unwrap_or_else(|_| Created::Unknown { name: name.clone() });
            if let Created::NotRecorded(_) = created {
                return created;
            }
            if let Err(returned) = self.roots.add(name, slot) {
                if let Err(summary) = end_returned(returned) {
                    eprintln!("circular-daemon: {summary}");
                }
            }
            created
        }

        /// Settles one slot. A closed bundle hands it back and this thread ends it.
        fn settle(
            &self,
            slot: &Slot,
            site: Site,
            output: Option<Arc<crate::diagnostics::DiagnosticOutput>>,
        ) -> Result<(), String> {
            self.roots.settle(slot, site, output).or_else(end_returned)
        }

        fn open(&self, name: &str, slot: &Slot, opening: RootOpening) -> Opened {
            let site = self.pipelines.join(name);
            let project = opening.project();
            let output = match crate::diagnostics::DiagnosticOutput::start() {
                Ok(output) => Arc::new(output),
                Err(error) => {
                    let detail = format!("could not start the root's output: {error}");
                    return match opening {
                        RootOpening::Create { .. } => {
                            Opened::NotCreated(NotCreated::Unmade(detail))
                        }
                        RootOpening::Reopen { .. } => {
                            eprintln!("circular-daemon: pipeline {name}: {detail}");
                            Opened::Settled(self.settle(
                                slot,
                                unopened(Some(project), Failure::DiagnosticsOpen),
                                None,
                            ))
                        }
                    };
                }
            };
            let base = self
                .materials
                .root_profile(output.sender(), &site)
                .with_harness_registry(self.settings.harnesses.clone());
            let outcome = RootLifetime::recover(
                &site,
                opening,
                &self.settings,
                &base,
                self.materials.process(),
                crate::daemon::shutdown::requested,
                self.limits,
            );
            match outcome {
                BootOutcome::Stood { root } => {
                    Opened::Settled(self.settle(slot, Site::Open(Arc::new(root)), Some(output)))
                }
                BootOutcome::Unopened { failure, summary } => {
                    eprintln!("circular-daemon: {summary}");
                    Opened::Settled(self.settle(
                        slot,
                        unopened(Some(project), failure),
                        Some(output),
                    ))
                }
                BootOutcome::Interrupted {
                    system,
                    output: root,
                } => {
                    eprintln!(
                        "circular-daemon: pipeline {name}: shutdown signal observed during recovery"
                    );
                    let ended = Shutdown
                        .persist_system(&system)
                        .map_err(|detail| root.fail(detail));
                    drop(system);
                    slot.close();
                    Opened::Settled(drained(ended, &[output]))
                }
                BootOutcome::NotCreated(reason) => {
                    drained(Ok(()), &[output]).unwrap_or_else(|error| {
                        eprintln!("circular-daemon: {error}");
                    });
                    Opened::NotCreated(reason)
                }
                BootOutcome::CreationUnknown(detail) => {
                    eprintln!("circular-daemon: site {name}: {detail}");
                    Opened::CreationUnknown(self.settle(
                        slot,
                        unopened(None, Failure::SiteCreationUnknown),
                        Some(output),
                    ))
                }
            }
        }

        pub(crate) fn create_pipeline(
            self: &Arc<Self>,
        ) -> circular_protocol::declaration_payload::CommandResult {
            use circular_core::Value;
            use circular_protocol::declaration_payload::{Accepted, CommandResult};
            use circular_protocol::rejection_code::RejectionReason;
            let partition = circular_protocol::Partition::LedgerTransition;
            match self.create() {
                Created::NotRecorded(not) => {
                    let (reason, detail) = not.parts();
                    eprintln!("circular-daemon: CreatePipeline recorded nothing: {detail}");
                    CommandResult::Rejected(
                        RejectionReason::PipelineNotCreated
                            .reject(partition, format!("the pipeline was not created: {reason}")),
                    )
                }
                Created::Recorded { project, at } => CommandResult::Accepted(Accepted::Transition(
                    Value::object([
                        ("project", Value::Bytes(project.to_vec())),
                        ("at", Value::UInt(at)),
                    ])
                    .expect("distinct fields"),
                )),
                Created::Unknown { name } => CommandResult::Rejected(
                    RejectionReason::CreationOutcomeUnknown
                        .reject(
                            partition,
                            format!(
                                "the pipeline may have been created. Check pipeline.roots for site {name} before sending again"
                            ),
                        )
                        .at(Value::string(name.as_str())),
                ),
            }
        }
    }

    /// A site that did not open.
    fn unopened(project: Option<[u8; 32]>, failure: Failure) -> Site {
        Site::Unopened(Arc::new(Unopened { project, failure }))
    }

    fn opening_ended(
        roots: &Roots,
        name: &str,
        slot: &Slot,
        opening: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(opening)).unwrap_or_else(|_| {
            let failure = Failure::SiteOpeningPanicked;
            eprintln!(
                "circular-daemon: site {name}: panic while opening the site ({})",
                failure.detail().code()
            );
            roots.settle_if_opening(slot, failure).or_else(end_returned)
        })
    }

    /// Ends what a closed bundle handed back, on this thread: the daemon is ending.
    fn end_returned(returned: Returned) -> Result<(), String> {
        let Returned { site, output } = returned;
        let ended = match &site {
            Some(Site::Open(root)) => {
                let ended = end_root(root);
                root.stop_supervisor();
                ended
            }
            Some(Site::Unopened(_)) | None => Ok(()),
        };
        drained(ended, output.as_slice())
    }

    fn serve(
        daemon: ClaimedOwnerLocalDaemon,
        layout: Layout,
        materials: ExecutionMaterials,
        runtime_arrival_limits: crate::daemon::runtime_arrival_retention::RuntimeArrivalLimits,
        shutdown: Shutdown,
    ) -> Result<(), String> {
        let settings = crate::daemon::harness_settings::Settings::start(daemon.state_directory())?;
        let pipelines = daemon
            .state_directory()
            .join(engine::state_journal::PIPELINES_DIRECTORY);
        let sites = match &layout {
            Layout::New => Vec::new(),
            Layout::Sites(sites) => sites.clone(),
        };
        let slots = sites
            .into_iter()
            .map(|name| (name, Slot::opening(None)))
            .collect::<Vec<_>>();
        let roots = Roots::discovered(&slots);
        let opener = Arc::new(Opener {
            pipelines: pipelines.clone(),
            materials,
            settings: settings.clone(),
            limits: runtime_arrival_limits,
            roots: roots.clone(),
            threads: Default::default(),
        });
        match layout {
            Layout::New => {
                create_private_directory(&pipelines)
                    .map_err(|error| format!("could not make {}: {error}", pipelines.display()))?;
                if let Created::NotRecorded(not) = opener.create() {
                    if let Err(error) = std::fs::remove_dir_all(&pipelines) {
                        eprintln!(
                            "circular-daemon: could not remove {}: {error}",
                            pipelines.display()
                        );
                    }
                    let (_, detail) = not.parts();
                    return Err(format!("the first pipeline was not created: {detail}"));
                }
            }
            Layout::Sites(_) => opener.discover(slots),
        }
        let result = if shutdown.requested() {
            eprintln!("circular-daemon: received a shutdown signal before opening the socket");
            end_roots(&roots)
        } else {
            match SessionOwners::new(roots.clone(), settings, opener.clone()) {
                Ok(owners) => serve_roots(daemon, &owners, shutdown),
                Err(error) => end_roots(&roots).and(Err(error)),
            }
        };
        let result = match (result, opener.join()) {
            (Ok(()), joined) => joined,
            (Err(reason), Ok(())) => Err(reason),
            (Err(reason), Err(joined)) => Err(format!("{reason}; {joined}")),
        };
        let closed = roots.close();
        drained(result, &closed.outputs)
    }

    /// `pipelines/` and each site are owner-only.
    fn create_private_directory(path: &Path) -> std::io::Result<()> {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }

    fn end_roots(roots: &Roots) -> Result<(), String> {
        let crate::daemon::pipeline_roots::Closed { roots: opened, .. } = roots.close();
        for root in &opened {
            close_edit(&root.world);
        }
        let ends = opened
            .into_iter()
            .map(|root| {
                let thread = std::thread::Builder::new()
                    .name("circular-root-shutdown".into())
                    .spawn({
                        let root = root.clone();
                        move || end_root(&root)
                    });
                (root, thread)
            })
            .collect::<Vec<_>>();
        let mut failures = Vec::new();
        for (root, thread) in ends {
            let ended = match thread {
                Ok(thread) => thread.join().unwrap_or_else(|_| {
                    Err(root
                        .output
                        .fail("the shutdown thread for this root panicked".to_owned()))
                }),
                Err(error) => {
                    root.execution.diagnostics().send(format!(
                        "circular-daemon: could not start this root's shutdown thread: {error}. Shutdown will run on the daemon thread"
                    ));
                    end_root(&root)
                }
            };
            if let Err(summary) = ended {
                failures.push(summary);
            }
            root.stop_supervisor();
        }
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("; "))
        }
    }

    /// One root's shutdown record. A failure's detail goes to the root's file; the returned
    /// line is the daemon summary's.
    fn end_root(root: &RootLifetime) -> Result<(), String> {
        persist_standing_run(&root.world, Shutdown, &root.execution.diagnostics())
            .map_err(|detail| root.output.fail(detail))
    }

    /// A root whose World was built but that will not stand reclaims System once on this
    /// thread: no lifetime thread will.
    fn reclaim_unstood(
        world: &crate::daemon::read_world::SharedWorld,
        failure: crate::daemon::root_execution::Failure,
    ) {
        world.fail(failure);
        if let Some(previous) = world.take_failed_execution() {
            previous.reclaim();
        }
    }

    fn drained(
        result: Result<(), String>,
        outputs: &[Arc<crate::diagnostics::DiagnosticOutput>],
    ) -> Result<(), String> {
        let mut failures = Vec::new();
        for output in outputs {
            if let Err(error) = output.drain() {
                failures.push(format!("diagnostic output failed: {error}"));
            }
        }
        match (result, failures.is_empty()) {
            (result, true) => result,
            (Ok(()), false) => Err(failures.join("; ")),
            (Err(reason), false) => Err(format!("{reason}; {}", failures.join("; "))),
        }
    }

    fn serve_roots(
        daemon: ClaimedOwnerLocalDaemon,
        owners: &SessionOwners,
        shutdown: Shutdown,
    ) -> Result<(), String> {
        let mut daemon = match daemon.open_endpoint() {
            Ok(daemon) => daemon,
            Err(error) => {
                return end_roots(&owners.roots).and(Err(format!(
                    "could not open the endpoint after recovery: {error}"
                )));
            }
        };

        daemon.set_nonblocking(true).map_err(|error| {
            format!("could not set the listening socket to nonblocking mode: {error}")
        })?;
        let wake = owners.descriptors_returned.clone();
        shutdown.wake_on_request(&wake);

        eprintln!("circular-daemon: serving");
        loop {
            wake.drain();
            if shutdown.requested() {
                break;
            }
            let mut notices = vec![wake.as_fd()];
            match accept_once(&daemon, owners) {
                AcceptStep::Handed | AcceptStep::Refused => {}
                AcceptStep::NoPeer => {
                    use std::os::fd::AsFd;
                    notices.push(daemon.as_fd());
                    if let Err(error) = engine::wake::wait_readable(&notices) {
                        return Err(format!("accept wait failed: {error}"));
                    }
                }
                AcceptStep::Exhausted(reason) => {
                    eprintln!(
                        "circular-daemon: waiting for file descriptors to become available before accepting connections: {reason}"
                    );
                    if let Err(error) = engine::wake::wait_readable(&notices) {
                        return Err(format!("accept wait failed: {error}"));
                    }
                }
                AcceptStep::EndpointStopped(reason) => {
                    return Err(match daemon.close() {
                        Ok(()) => format!("endpoint stopped accepting: {reason}"),
                        Err(close) => format!(
                            "endpoint stopped accepting: {reason}; endpoint cleanup failed: {close}"
                        ),
                    });
                }
            }
        }

        eprintln!("circular-daemon: shutdown signal observed by accept loop");
        daemon.stop_accepting();
        for root in owners.roots.open_roots() {
            close_edit(&root.world);
        }
        owners.session_shutdown.send_replace(true);
        let ended = end_roots(&owners.roots);
        daemon
            .close()
            .map_err(|error| format!("endpoint cleanup failed during shutdown: {error}"))
            .and(ended)
    }

    fn close_edit(world: &crate::daemon::read_world::SharedWorld) {
        world.close_edit();
    }

    pub(crate) fn persist_standing_run(
        world: &crate::daemon::read_world::SharedWorld,
        shutdown: Shutdown,
        diagnostics: &crate::diagnostics::Diagnostics,
    ) -> Result<(), String> {
        close_edit(world);
        let execution = world.execution();
        let Some(system) = execution.standing() else {
            return Ok(());
        };
        if system.edit_end.outcome().is_none() {
            engine::wake::wait_readable(&[system.edit_end.as_fd()]).map_err(|e| e.to_string())?;
        }
        if !matches!(
            system.edit_end.outcome(),
            Some(crate::kernel::edit::End::Drained)
        ) {
            return Ok(());
        }
        let door = world.take_edit_door();
        if let Some(door) = door {
            let drained = door.blocking_drained().map_err(|e| e.to_string())?;
            diagnostics.send(format!(
                "circular-daemon: edit queue drained. Unanswered revisions: ({}, {}]",
                drained.answered.get(),
                drained.declared.get()
            ));
            shutdown.persist_system(system)?;
        }
        Ok(())
    }

    pub(crate) struct RootLifetime {
        pub(crate) _supervisor: Option<crate::daemon::root_execution::Supervisor>,
        pub(crate) world: std::sync::Arc<crate::daemon::read_world::SharedWorld>,
        pub(crate) settings: crate::daemon::harness_settings::RootSettings,
        /// Read lifetime: execution reclamation never closes a Reader lens clock.
        pub(crate) time: std::sync::Arc<crate::daemon::replay_clock::SystemTime>,
        pub(crate) execution: std::sync::Arc<ProductExecutionProfile>,
        pub(crate) output: RootOutput,
    }

    #[derive(Clone)]
    pub(crate) struct RootOutput {
        diagnostics: crate::diagnostics::Diagnostics,
        pipeline: String,
        log: std::path::PathBuf,
    }

    impl RootOutput {
        pub(crate) fn fail(&self, detail: String) -> String {
            self.diagnostics.send(format!("circular-daemon: {detail}"));
            format!(
                "pipeline {}: failed; the reason is in {}",
                self.pipeline,
                self.log.display()
            )
        }
    }

    pub(crate) enum RootOpening {
        /// A discovered site whose identity J1 read.
        Reopen { project: [u8; 32] },
        /// A new root: recovery makes its site, opens its recorder and records its creation
        /// (J2) before it opens like a discovered one. `recorded` receives a recorded creation's
        /// commit at once; the caller answers while the opening goes on.
        Create {
            project: [u8; 32],
            recorded: Box<dyn FnOnce(u64) + Send>,
        },
    }

    impl RootOpening {
        fn project(&self) -> [u8; 32] {
            match self {
                Self::Reopen { project } | Self::Create { project, .. } => *project,
            }
        }
    }

    pub(crate) enum NotCreated {
        Refused { failure: Failure, detail: String },
        Unmade(String),
    }

    impl NotCreated {
        fn parts(self) -> (String, String) {
            match self {
                Self::Refused { failure, detail } => (failure.detail().code().to_owned(), detail),
                Self::Unmade(reason) => (reason.clone(), reason),
            }
        }
    }

    pub(crate) enum BootOutcome {
        Stood {
            root: RootLifetime,
        },
        Interrupted {
            system: std::sync::Arc<ledger::SystemRuntime>,
            output: RootOutput,
        },
        Unopened {
            failure: crate::daemon::root_execution::Failure,
            summary: String,
        },
        NotCreated(NotCreated),
        CreationUnknown(String),
    }

    impl RootLifetime {
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn recover(
            site: &Path,
            opening: RootOpening,
            config: &crate::daemon::harness_settings::Settings,
            base: &ProductExecutionProfile,
            process: Option<&engine::execution_profile::ProcessExecutorConfig>,
            interrupted: fn() -> bool,
            limits: crate::daemon::runtime_arrival_retention::RuntimeArrivalLimits,
        ) -> BootOutcome {
            use crate::daemon::root_execution::{Execution, Failure};

            let project = opening.project();
            let path = engine::state_journal::state_journal_path(site);
            if let RootOpening::Create { recorded, .. } = opening {
                if let Err(error) = create_private_directory(site) {
                    return BootOutcome::NotCreated(NotCreated::Unmade(format!(
                        "could not make {}: {error}",
                        site.display()
                    )));
                }
                let opened = engine::ProductDurableArrivalJournal::open_for_boot(
                    &path,
                    circular_store::StreamId::new(1),
                    Some((limits, crate::daemon::ledger::actor_health_producer())),
                    &mut |_| {},
                    base.diagnostics(),
                );
                return match opened {
                    Ok((journal, boot)) => Self::create(
                        site, project, journal, boot, recorded, config, base, process, limits,
                    ),
                    Err(error) => {
                        remove_site(site);
                        BootOutcome::NotCreated(NotCreated::Refused {
                            failure: Failure::RecorderOpen,
                            detail: format!("could not open its recorder: {error}"),
                        })
                    }
                };
            }
            let output = match stand_output(site, project, base) {
                Ok(output) => output,
                Err(outcome) => return outcome,
            };
            let unopened = |failure: Failure, detail: String| BootOutcome::Unopened {
                failure,
                summary: output.fail(detail),
            };
            match circular_store::SqliteJournal::namespace_payload_bytes(
                &path,
                engine::state_journal::AUTHORING_JOURNAL_NAMESPACE,
            ) {
                Ok(Some(_)) => {
                    return unopened(
                        Failure::AuthoringUnsupportedFormat,
                        "the authoring namespace is no longer supported".into(),
                    );
                }
                Ok(None) => {}
                Err(error) => {
                    return unopened(Failure::authoring_journal(&error), error.to_string());
                }
            }
            let mut inputs = ledger::InputRows::default();
            let ceiling = Some((limits, crate::daemon::ledger::actor_health_producer()));
            let fold = match engine::ProductDurableArrivalJournal::read_for_boot(
                &path,
                ceiling.as_ref(),
                &mut |record| inputs.retain(record),
            ) {
                Ok(fold) => fold,
                Err(error) => {
                    return unopened(Failure::authoring_journal(&error), error.to_string());
                }
            };
            let authoring = match fold.authoring() {
                Ok(authoring) => (**authoring).clone(),
                Err(detail) => return unopened(Failure::AuthoringCorrupt, detail),
            };
            if authoring.retired() {
                return Self::stand_retired(site, config, base, output, fold);
            }
            let workspace = match crate::daemon::environment::stand_root_workspace(site) {
                Ok(workspace) => workspace,
                Err(detail) => return unopened(Failure::WorkspaceOpen, detail),
            };
            let settings =
                match crate::daemon::harness_settings::RootSettings::stand(config.directory())
                    .and_then(|settings| config.register(&settings).map(|()| settings))
                {
                    Ok(settings) => settings,
                    Err(detail) => return unopened(Failure::SettingsOpen, detail),
                };
            let mut boot_diagnostics = Vec::new();
            let (sessions, execution) = root_execution_profile(base, process, workspace, config);
            let manifest = engine::state_manifest::read_state_manifest(&path);
            let stream = match &manifest {
                Ok(Some(manifest)) => *manifest.stream(),
                Ok(None) => {
                    return unopened(
                        Failure::SystemOpen,
                        "the state directory has no manifest".into(),
                    );
                }
                Err(detail) => return unopened(Failure::SystemOpen, detail.clone()),
            };
            let recorder = engine::ProductDurableArrivalJournal::open_after_boot(
                &path,
                stream,
                Some((limits, crate::daemon::ledger::actor_health_producer())),
                &mut |record| inputs.retain(record),
                Some(execution.diagnostics()),
                fold,
            )
            .map_err(|error| (Failure::RecorderOpen, error));
            let causes = |failure: &str| {
                for cause in manifest.as_ref().err().into_iter().chain(
                    recorder
                        .as_ref()
                        .err()
                        .map(|(_, cause)| cause)
                        .filter(|cause| Some(*cause) != manifest.as_ref().err()),
                ) {
                    if cause != failure {
                        execution
                            .diagnostics()
                            .send(format!("circular-daemon: {cause}"));
                    }
                }
            };
            let close = || {
                if let Ok((journal, _)) = &recorder {
                    let _ = journal.close();
                }
            };
            let refused = |failure: Failure, detail: String| {
                causes(&detail);
                close();
                unopened(failure, detail)
            };
            match circular_store::SqliteJournal::namespace_payload_bytes(
                &path,
                engine::state_journal::RUN_HISTORY_JOURNAL_NAMESPACE,
            ) {
                Ok(None) => {}
                Ok(Some(_)) => {
                    return refused(
                        Failure::RunHistoryRetired,
                        "this state directory contains records in a run-history format this build cannot read"
                            .into(),
                    );
                }
                Err(error) => return refused(Failure::RunHistoryUnreadable, error.to_string()),
            }
            let time = match crate::daemon::replay_clock::SystemTime::stand(base) {
                Ok(time) => time,
                Err(error) => {
                    return refused(
                        Failure::TimeStart,
                        format!("could not stand the root lens time actor: {error}"),
                    );
                }
            };
            boot_diagnostics.push("circular-daemon: restored committed authoring state".to_owned());
            let mut opened_world = None;
            let mut system = match recorder {
                Err((failure, error)) => {
                    boot_diagnostics.push(format!("circular-daemon: {error}"));
                    Execution::unopened(
                        &path,
                        &execution,
                        failure,
                        stream,
                        engine::ProductDurableArrivalJournal::open_read_view(&path),
                    )
                }
                Ok((journal, boot)) => {
                    let opened = match &manifest {
                        Ok(Some(_)) => {
                            let engine::product_arrival_journal::ArrivalBoot {
                                edit,
                                restart,
                                origin,
                                system,
                                approvals,
                                pre_cut,
                            } = boot;
                            inputs.attach_pre_cut(pre_cut, &system);
                            ledger::SystemRuntime::open(
                                site,
                                stream,
                                project,
                                journal.clone(),
                                system,
                                edit,
                                inputs,
                                ledger::RecoveryInterrupt::new(interrupted),
                                limits,
                                approvals,
                                origin,
                                ledger::FirstRecord::Reopened(restart),
                                &execution,
                                &settings,
                            )
                        }
                        Ok(None) => Err(ledger::SystemOpenError::Open(
                            "the state directory has no manifest".to_owned(),
                        )),
                        Err(detail) => Err(ledger::SystemOpenError::Open(detail.clone())),
                    };
                    match opened {
                        Ok((owner, _, slot)) => {
                            if slot.is_none() {
                                for line in boot_diagnostics {
                                    execution.diagnostics().send(line);
                                }
                                return BootOutcome::Interrupted {
                                    system: owner,
                                    output,
                                };
                            }
                            opened_world = slot;
                            Execution::Standing(owner)
                        }
                        Err(error) => {
                            let failure =
                                journal.recorder_stop().map_or(Failure::SystemOpen, |stop| {
                                    Failure::Recorder(stop.reason().clone())
                                });
                            let _ = journal.close();
                            if manifest.is_ok() {
                                boot_diagnostics.push(format!("circular-daemon: {error}"));
                            }
                            Execution::unopened(
                                &path,
                                &execution,
                                failure,
                                stream,
                                engine::ProductDurableArrivalJournal::open_read_view(&path),
                            )
                        }
                    }
                }
            };
            if let Err(error) = manifest {
                boot_diagnostics.push(format!("circular-daemon: {error}"));
            }
            if let Some(failure) = system.failure() {
                system.fail(failure);
            }
            match crate::daemon::runtime_arrival_retention::startup_warnings(site) {
                Ok(Some(warning)) => boot_diagnostics.push(warning),
                Ok(None) => {}
                Err(error) => boot_diagnostics.push(format!(
                    "circular-daemon: runtime arrival inventory warning failed: {error}"
                )),
            }
            stand_root(
                site,
                OpenedRoot {
                    world: opened_world,
                    settings,
                    authoring,
                    system,
                    sessions,
                    execution,
                    boot_diagnostics,
                    time,
                    output,
                },
            )
        }

        #[allow(clippy::too_many_arguments)]
        pub(crate) fn create(
            site: &Path,
            project: [u8; 32],
            journal: engine::ProductDurableArrivalJournal,
            boot: engine::product_arrival_journal::ArrivalBoot,
            recorded: Box<dyn FnOnce(u64) + Send>,
            config: &crate::daemon::harness_settings::Settings,
            base: &ProductExecutionProfile,
            process: Option<&engine::execution_profile::ProcessExecutorConfig>,
            limits: crate::daemon::runtime_arrival_retention::RuntimeArrivalLimits,
        ) -> BootOutcome {
            use crate::daemon::root_execution::{Execution, Failure};
            let refused = |failure: Failure, detail: String| {
                let _ = journal.close();
                remove_site(site);
                BootOutcome::NotCreated(NotCreated::Refused { failure, detail })
            };
            let workspace = match crate::daemon::environment::stand_root_workspace(site) {
                Ok(workspace) => workspace,
                Err(detail) => return refused(Failure::WorkspaceOpen, detail),
            };
            let (sessions, execution) = root_execution_profile(base, process, workspace, config);
            let settings =
                match crate::daemon::harness_settings::RootSettings::stand(config.directory()) {
                    Ok(settings) => settings,
                    Err(detail) => return refused(Failure::SettingsOpen, detail),
                };
            let stream = circular_store::StreamId::new(1);
            let engine::product_arrival_journal::ArrivalBoot {
                origin,
                system,
                edit,
                approvals,
                ..
            } = boot;
            let (system, opened_world) = match ledger::SystemRuntime::open(
                site,
                stream,
                project,
                journal.clone(),
                system,
                edit,
                ledger::InputRows::default(),
                ledger::RecoveryInterrupt::process(),
                limits,
                approvals,
                origin,
                ledger::FirstRecord::created(stream, project),
                &execution,
                &settings,
            ) {
                Ok((system, crate::kernel::system::FirstStep { at }, slot)) => {
                    recorded(at);
                    (system, slot)
                }
                Err(ledger::SystemOpenError::Open(detail)) => {
                    return refused(Failure::SystemOpen, detail);
                }
                Err(ledger::SystemOpenError::NotRecorded(error)) => {
                    let detail = error.to_string();
                    return refused(Failure::Recorder(error), detail);
                }
                Err(ledger::SystemOpenError::Unknown(error)) => {
                    let _ = journal.close();
                    return BootOutcome::CreationUnknown(format!(
                        "creation commit outcome unknown: {error}"
                    ));
                }
            };
            let failed = |system: Arc<ledger::SystemRuntime>, failure: Failure| {
                let mut execution = Execution::Standing(system);
                execution.fail(failure);
                if let Some(previous) = execution.take_reclaim() {
                    previous.reclaim();
                }
            };
            let pipeline = crate::daemon::environment::project_text(&project);
            if let Err(detail) = config.register(&settings) {
                failed(system, Failure::SettingsOpen);
                return BootOutcome::Unopened {
                    failure: Failure::SettingsOpen,
                    summary: format!("pipeline {pipeline}: {detail}"),
                };
            }
            let output = match stand_output(site, project, base) {
                Ok(output) => output,
                Err(outcome) => {
                    failed(system, Failure::DiagnosticsOpen);
                    return outcome;
                }
            };
            if opened_world.is_none() {
                return BootOutcome::Interrupted { system, output };
            }
            let unopened = |system, failure: Failure, detail: String| {
                failed(system, failure.clone());
                BootOutcome::Unopened {
                    failure,
                    summary: output.fail(detail),
                }
            };
            let time = match crate::daemon::replay_clock::SystemTime::stand(base) {
                Ok(time) => time,
                Err(error) => {
                    return unopened(
                        system,
                        Failure::TimeStart,
                        format!("could not stand the root lens time actor: {error}"),
                    );
                }
            };
            let authoring = system
                .authoring
                .load()
                .expect("edit first publication")
                .as_ref()
                .clone();
            let boot_diagnostics = Vec::new();
            stand_root(
                site,
                OpenedRoot {
                    world: opened_world,
                    settings,
                    authoring,
                    system: Execution::Standing(system),
                    sessions,
                    execution,
                    boot_diagnostics,
                    time,
                    output,
                },
            )
        }
    }

    /// What an opened root holds when its World stands.
    struct OpenedRoot {
        world: Option<Arc<crate::daemon::read_world::SharedWorld>>,
        settings: crate::daemon::harness_settings::RootSettings,
        authoring: authoring::AuthoringState,
        system: crate::daemon::root_execution::Execution,
        sessions: Arc<std::sync::OnceLock<std::sync::Weak<crate::daemon::read_world::SharedWorld>>>,
        execution: ProductExecutionProfile,
        boot_diagnostics: Vec<String>,
        time: Arc<crate::daemon::replay_clock::SystemTime>,
        output: RootOutput,
    }

    /// The World of an opened root and its lifetime supervisor.
    fn stand_root(site: &Path, opened: OpenedRoot) -> BootOutcome {
        use crate::daemon::read_world::SharedWorld;
        use crate::daemon::root_execution::Failure;
        let OpenedRoot {
            world,
            settings,
            authoring,
            system,
            sessions,
            execution,
            boot_diagnostics,
            time,
            output,
        } = opened;
        let world = world.unwrap_or_else(|| {
            Arc::new(SharedWorld::new(
                World {
                    settings: settings.clone(),
                    system,
                    edit_door: None,
                    state_directory: site.to_path_buf(),
                },
                Arc::new(authoring),
            ))
        });
        if let Some(failure) = world.execution().failure() {
            world.fail(failure);
        }
        sessions
            .set(Arc::downgrade(&world))
            .expect("root publication owner is installed once");
        for line in boot_diagnostics {
            execution.diagnostics().send(line);
        }
        let supervisor = match crate::daemon::root_execution::Supervisor::start(&world) {
            Ok(supervisor) => supervisor,
            Err(error) => {
                reclaim_unstood(&world, Failure::SupervisorStart);
                return BootOutcome::Unopened {
                    failure: Failure::SupervisorStart,
                    summary: output.fail(format!(
                        "could not start the root lifetime supervisor: {error}"
                    )),
                };
            }
        };
        BootOutcome::Stood {
            root: RootLifetime {
                settings,
                _supervisor: Some(supervisor),
                world,
                time,
                execution: std::sync::Arc::new(execution),
                output,
            },
        }
    }

    /// This root's output: its diagnostics file under its site. A file that does not open leaves
    /// the root unopened, its lines on the daemon's stderr under the same `pipeline <hex>: ` head.
    fn stand_output(
        site: &Path,
        project: [u8; 32],
        base: &ProductExecutionProfile,
    ) -> Result<RootOutput, BootOutcome> {
        let pipeline = crate::daemon::environment::project_text(&project);
        let log = site.join(crate::diagnostics::DIAGNOSTICS_LOG);
        if let Err(error) = base.diagnostics().stand(site, &pipeline) {
            return Err(BootOutcome::Unopened {
                failure: crate::daemon::root_execution::Failure::DiagnosticsOpen,
                summary: format!(
                    "pipeline {pipeline}: could not open {}: {error}",
                    log.display()
                ),
            });
        }
        Ok(RootOutput {
            diagnostics: base.diagnostics(),
            pipeline,
            log,
        })
    }

    fn root_execution_profile(
        base: &ProductExecutionProfile,
        process: Option<&engine::execution_profile::ProcessExecutorConfig>,
        workspace: circular_runtime::NormalizedPath,
        config: &crate::daemon::harness_settings::Settings,
    ) -> (
        Arc<std::sync::OnceLock<std::sync::Weak<crate::daemon::read_world::SharedWorld>>>,
        ProductExecutionProfile,
    ) {
        use std::sync::{OnceLock, Weak};
        let sessions = Arc::new(OnceLock::<Weak<crate::daemon::read_world::SharedWorld>>::new());
        let observer = sessions.clone();
        let mut execution = base
            .clone()
            .with_notifier_root(workspace.as_path(), config.directory());
        if let Some(process) = process {
            execution = execution.with_process_executor(
                process,
                workspace,
                config.directory().to_path_buf(),
            );
        }
        execution.set_publication_wake(Arc::new(move || {
            if let Some(world) = observer.get().and_then(Weak::upgrade) {
                world.wake_sessions();
            }
        }));
        (sessions, execution)
    }

    /// A creation that recorded nothing removes the site it made.
    fn remove_site(site: &Path) {
        if let Err(error) = std::fs::remove_dir_all(site) {
            eprintln!(
                "circular-daemon: could not remove {}: {error}",
                site.display()
            );
        }
    }

    impl RootLifetime {
        fn stand_retired(
            site: &Path,
            config: &crate::daemon::harness_settings::Settings,
            base: &ProductExecutionProfile,
            output: RootOutput,
            fold: engine::product_arrival_journal::ArrivalBootFold,
        ) -> BootOutcome {
            use crate::daemon::root_execution::Failure;
            let unopened = |failure: Failure, detail: String| BootOutcome::Unopened {
                failure,
                summary: output.fail(detail),
            };
            let path = engine::state_journal::state_journal_path(site);
            let stream = match engine::state_manifest::read_state_manifest(&path) {
                Ok(Some(manifest)) => *manifest.stream(),
                Ok(None) => {
                    return unopened(
                        Failure::SystemOpen,
                        "the retired pipeline has no state manifest".into(),
                    );
                }
                Err(detail) => return unopened(Failure::SystemOpen, detail),
            };
            let settings =
                match crate::daemon::harness_settings::RootSettings::stand(config.directory()) {
                    Ok(settings) => settings,
                    Err(detail) => return unopened(Failure::SettingsOpen, detail),
                };
            let authoring = match fold.authoring() {
                Ok(authoring) => authoring.clone(),
                Err(detail) => return unopened(Failure::AuthoringCorrupt, detail),
            };
            let view = fold.read_view();
            let time = match crate::daemon::replay_clock::SystemTime::stand(base) {
                Ok(time) => time,
                Err(error) => {
                    return unopened(
                        Failure::TimeStart,
                        format!("could not stand the root lens time actor: {error}"),
                    );
                }
            };
            base.diagnostics()
                .send("circular-daemon: the retired pipeline is read-only".to_owned());
            let system = crate::daemon::root_execution::Execution::unopened(
                &path,
                base,
                Failure::Retired,
                stream,
                Ok(view),
            );
            let world = Arc::new(crate::daemon::read_world::SharedWorld::new(
                World {
                    settings: settings.clone(),
                    system,
                    edit_door: None,
                    state_directory: site.to_path_buf(),
                },
                authoring,
            ));
            BootOutcome::Stood {
                root: Self {
                    settings,
                    _supervisor: None,
                    world,
                    time,
                    execution: std::sync::Arc::new(base.clone()),
                    output,
                },
            }
        }

        /// Stops this root's lifetime supervisor, when it has one.
        pub(crate) fn stop_supervisor(&self) {
            if let Some(supervisor) = &self._supervisor {
                supervisor.stop();
            }
        }
    }

    #[derive(Clone)]
    pub(crate) struct SessionOwners {
        pub(crate) session_shutdown: tokio::sync::watch::Sender<bool>,
        pub(crate) descriptors_returned: std::sync::Arc<engine::wake::Wake>,
        pub(crate) roots: Roots,
        pub(crate) daemon: crate::daemon::session::DaemonHands,
        pub(crate) session_registry:
            std::sync::Arc<std::sync::Mutex<crate::daemon::session_policy::DaemonSessionRegistry>>,
    }

    impl SessionOwners {
        pub(crate) fn new(
            roots: Roots,
            settings: crate::daemon::harness_settings::Settings,
            opener: Arc<Opener>,
        ) -> Result<Self, String> {
            let descriptors_returned = std::sync::Arc::new(
                engine::wake::Wake::new()
                    .map_err(|error| format!("could not open the accept wake: {error}"))?,
            );
            Ok(Self {
                session_shutdown: tokio::sync::watch::Sender::new(false),
                descriptors_returned,
                daemon: crate::daemon::session::DaemonHands {
                    roots: roots.clone(),
                    config_defaults: opener.materials.config_defaults(),
                    settings,
                    opener,
                },
                roots,
                session_registry: std::sync::Arc::new(std::sync::Mutex::new(
                    crate::daemon::session_policy::DaemonSessionRegistry::default(),
                )),
            })
        }

        /// The one opened root of a test assembly.
        #[cfg(test)]
        pub(crate) fn sole_root(&self) -> Arc<RootLifetime> {
            self.roots
                .open_roots()
                .into_iter()
                .next()
                .expect("a test assembly opened one root")
        }
    }

    pub(crate) enum AcceptStep {
        Handed,
        NoPeer,
        Refused,
        Exhausted(String),
        EndpointStopped(String),
    }

    fn accept_is_transient(source: &std::io::Error) -> bool {
        matches!(
            source.kind(),
            std::io::ErrorKind::Interrupted | std::io::ErrorKind::ConnectionAborted
        ) || matches!(
            source.raw_os_error(),
            Some(nix::libc::EMFILE | nix::libc::ENFILE | nix::libc::ENOBUFS)
        )
    }

    pub(crate) fn accept_once(
        daemon: &circular_transport::OwnerLocalListener,
        owners: &SessionOwners,
    ) -> AcceptStep {
        match daemon.accept() {
            Ok(stream) => {
                if let Err(error) = stream.set_nonblocking(false) {
                    eprintln!("circular-daemon: could not restore blocking reads: {error}");
                    return AcceptStep::Refused;
                }
                let owners = owners.clone();
                let shutdown = owners.session_shutdown.subscribe();
                match std::thread::Builder::new()
                    .name("owner-session".to_owned())
                    .spawn(move || {
                        let mut stream = stream;
                        let output = crate::daemon::session::Output::default();
                        serve_session(&mut stream, &owners, shutdown, output.clone());
                        drop(stream);
                        owners.descriptors_returned.notify();
                        output.send("circular-daemon: closed an owner connection".into());
                    }) {
                    Ok(_) => AcceptStep::Handed,
                    Err(error) => AcceptStep::Exhausted(format!("session thread: {error}")),
                }
            }
            Err(OwnerLocalSocketError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::WouldBlock =>
            {
                AcceptStep::NoPeer
            }
            Err(OwnerLocalSocketError::PeerOwnerMismatch { expected, actual }) => {
                eprintln!("circular-daemon: refused a peer owned by uid {actual}, not {expected}");
                AcceptStep::Refused
            }
            Err(OwnerLocalSocketError::Io { step, source }) if accept_is_transient(&source) => {
                AcceptStep::Exhausted(format!("{step}: {source}"))
            }
            Err(error) => AcceptStep::EndpointStopped(error.to_string()),
        }
    }

    fn start_exit_code(error: &DaemonStartError) -> Exit {
        match error {
            DaemonStartError::StateDirectory(
                StateDirectoryRejection::Unreadable { .. }
                | StateDirectoryRejection::OutsideHome { .. }
                | StateDirectoryRejection::NotADirectory { .. }
                | StateDirectoryRejection::ForeignOwner { .. }
                | StateDirectoryRejection::NotOwnerOnly { .. },
            ) => Exit::ChooseLocation,
            DaemonStartError::Endpoint(
                OwnerLocalSocketError::ClaimAlreadyHeld
                | OwnerLocalSocketError::LiveSocketAlreadyPresent,
            ) => Exit::Wait,
            DaemonStartError::Endpoint(_) => Exit::ChooseLocation,
        }
    }

    fn argument_diagnostic(error: &DaemonArgumentsError) -> String {
        error.to_string()
    }

    fn fail(code: Exit, message: &str) -> ExitCode {
        eprintln!("circular-daemon: {message}");
        ExitCode::from(code.tag())
    }
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
mod platform {
    use circular_transport::Exit;
    use std::process::ExitCode;

    /// The OwnerLocal endpoint has one supported realization today.  Refusing
    /// here keeps the unsupported build from looking like a daemon that merely
    /// failed to start.
    pub fn run(_arguments: Vec<std::ffi::OsString>) -> ExitCode {
        eprintln!(
            "circular-daemon: OwnerLocal endpoints are unavailable on this platform. The supported target is Apple Silicon macOS."
        );
        ExitCode::from(Exit::ChooseLocation.tag())
    }
}

