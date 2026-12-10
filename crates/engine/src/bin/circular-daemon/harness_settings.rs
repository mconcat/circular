//! Daemon configuration custody and each root's ordered application inbox.
//! Saving never borrows a root commit gate or waits for its System.
use super::environment::{self, AgentHarnessBinding, AgentTerminalBinding};
use circular_core::Value;
use circular_protocol::{
    Partition,
    agent_harness_payload::{
        HarnessBindingRequest, SetAgentHarness, set_agent_harness_accepted_value,
    },
    agent_terminal_payload::SetAgentTerminal,
    declaration_payload::{Accepted, CommandResult},
    rejection_code::{Reasoned, RejectionReason},
};
use engine::execution_profile::ProductExecutionProfile;
use engine::harness_adapter::HarnessRegistry;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Weak, mpsc},
};

type Saved = Result<environment::HarnessConfig<Result<AgentHarnessBinding, String>>, String>;
/// What opening a root's System answers: the System and its first step, or why it did not stand.
pub(crate) type Opened = Result<
    (
        Arc<super::ledger::SystemRuntime>,
        crate::kernel::system::FirstStep,
        Option<Arc<super::read_world::SharedWorld>>,
    ),
    super::ledger::SystemOpenError,
>;
type Open = Box<dyn FnOnce(ProductExecutionProfile) -> Opened + Send>;

enum Command {
    Register(Inlet, mpsc::Sender<()>),
    HarnessPath(String, mpsc::Sender<CommandResult>),
    Write(HarnessBindingRequest, u32, mpsc::Sender<CommandResult>),
    Terminal(SetAgentTerminal, mpsc::Sender<CommandResult>),
}

#[derive(Clone)]
pub(crate) struct Settings {
    pub(crate) harnesses: HarnessRegistry,
    commands: mpsc::Sender<Command>,
    directory: Arc<PathBuf>,
}
impl Settings {
    pub(crate) fn start(directory: &Path) -> Result<Self, String> {
        let harnesses = HarnessRegistry::load(directory)?;
        let registry = harnesses.clone();
        let directory = Arc::new(directory.to_path_buf());
        let path = directory.clone();
        let (commands, inbox) = mpsc::channel();
        std::thread::Builder::new().name("daemon-harness-settings".into()).spawn(move || {
            let mut roots: Vec<Inlet> = Vec::new();
            while let Ok(command) = inbox.recv() {
                match command {
                    Command::Register(root, reply) => {
                        if root.0.send(Input::Initial(environment::saved_agent_harnesses(&registry, &path), environment::saved_agent_terminals(&path))).is_ok() {
                            roots.push(root);
                        }
                        let _ = reply.send(());
                    }
                    Command::HarnessPath(value, reply) => {
                        let result = match environment::write_harness_path(&registry, &path, &value) {
                            Ok(changed) => {
                                roots.retain(|root| root.0.send(Input::HarnessPath(value.clone())).is_ok());
                                CommandResult::Accepted(Accepted::Transition(set_agent_harness_accepted_value(changed)))
                            }
                            Err(error) => CommandResult::Rejected(RejectionReason::Unresolved.reject(Partition::LedgerTransition, error)),
                        };
                        let _ = reply.send(result);
                    }
                    Command::Terminal(request, reply) => {
                        let name = request.name.clone();
                        let refused = |error: environment::AgentTerminalBindRejection| error.reason().reject(Partition::LedgerTransition, error.to_string());
                        let declaration = if request.declaration.is_some() || request.program.is_none() {
                            Ok(request.declaration)
                        } else {
                            environment::saved_agent_terminals(&path)
                                .map_err(|error| RejectionReason::Unresolved.reject(Partition::LedgerTransition, error))
                                .map(|rows| rows.into_iter().flatten().find(|binding| binding.name.as_str() == name)
                                    .map(|binding| binding.declaration.source().to_owned()))
                        };
                        let result = declaration.and_then(|declaration| environment::admit_agent_terminal(request.name, request.program, declaration, request.settings).map_err(refused))
                            .and_then(|binding| {
                                if let Some(binding) = &binding { environment::create_terminal_folder(&path, binding).map_err(refused)?; }
                                let changed = environment::write_agent_terminal(&registry, &path, &name, binding.as_ref())
                                    .map_err(|error| RejectionReason::Unresolved.reject(Partition::LedgerTransition, error))?;
                                roots.retain(|root| root.0.send(Input::Terminal(name.clone(), binding.clone())).is_ok());
                                Ok(Accepted::Transition(circular_protocol::agent_harness_payload::set_agent_harness_accepted_value(changed)))
                            });
                        let _ = reply.send(match result { Ok(accepted) => CommandResult::Accepted(accepted), Err(error) => CommandResult::Rejected(error) });
                    }
                    Command::Write(request, correlation, reply) => {
                        let name = request.name.clone();
                        let pool = request.pool;
                        let refused = |error: environment::AgentHarnessBindRejection| error.reason().reject(Partition::LedgerTransition, error.to_string());
                        let saved_path = environment::saved_agent_harnesses(&registry, &path)
                            .ok()
                            .and_then(|config| config.harness_path);
                        let result = environment::admit_agent_harness(
                            &registry,
                            request.name,
                            request.program,
                            request.settings,
                            saved_path.as_deref(),
                            &path,
                        )
                            .map_err(refused)
                            .and_then(|mut binding| {
                                if let Some(binding) = binding.as_mut() {
                                    binding.pool = pool;
                                    environment::admit_binding(&path, binding)
                                        .map_err(refused)?
                                        .create_environment_homes()
                                        .map_err(|error| RejectionReason::Unresolved.reject(Partition::LedgerTransition, error.to_string()))?;
                                }
                                let changed = environment::write_agent_harness(&registry, &path, &name, binding.as_ref())
                                    .map_err(|error| RejectionReason::Unresolved.reject(Partition::LedgerTransition, error))?;
                                let requested = saved_request(correlation, binding.as_ref());
                                roots.retain(|root| root.0.send(Input::Change(name.clone(), binding.clone(), requested.clone())).is_ok());
                                Ok(Accepted::Transition(circular_protocol::agent_harness_payload::set_agent_harness_accepted_value(changed)))
                            });
                        let _ = reply.send(match result { Ok(accepted) => CommandResult::Accepted(accepted), Err(error) => CommandResult::Rejected(error) });
                    }
                }
            }
        }).map_err(|e| e.to_string())?;
        Ok(Self {
            commands,
            harnesses,
            directory,
        })
    }
    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }
    pub(crate) fn write(&self, request: SetAgentHarness, correlation: u32) -> CommandResult {
        let (reply, answer) = mpsc::channel();
        let command = match request {
            SetAgentHarness::Binding(binding) => Command::Write(binding, correlation, reply),
            SetAgentHarness::HarnessPath { budget_ms } => {
                let Some(deadline) = std::time::Instant::now()
                    .checked_add(std::time::Duration::from_millis(budget_ms.get()))
                else {
                    return CommandResult::Rejected(RejectionReason::Malformed.reject(
                        Partition::LedgerTransition,
                        "login shell budget exceeds the clock range",
                    ));
                };
                match read_login_path(deadline) {
                    Ok(path) => Command::HarnessPath(path, reply),
                    Err(reason) => {
                        return CommandResult::Rejected(
                            RejectionReason::HarnessPathReadFailed
                                .reject(Partition::LedgerTransition, reason),
                        );
                    }
                }
            }
        };
        if self.commands.send(command).is_ok()
            && let Ok(result) = answer.recv()
        {
            return result;
        }
        CommandResult::Rejected(RejectionReason::Unresolved.reject(
            Partition::LedgerTransition,
            "the thread that manages the daemon configuration has stopped",
        ))
    }
    pub(crate) fn write_terminal(&self, request: SetAgentTerminal) -> CommandResult {
        let (reply, answer) = mpsc::channel();
        if self
            .commands
            .send(Command::Terminal(request, reply))
            .is_ok()
            && let Ok(result) = answer.recv()
        {
            return result;
        }
        CommandResult::Rejected(RejectionReason::Unresolved.reject(
            Partition::LedgerTransition,
            "the thread that manages the daemon configuration has stopped",
        ))
    }
    pub(crate) fn register(&self, root: &RootSettings) -> Result<(), String> {
        let (reply, answer) = mpsc::channel();
        self.commands
            .send(Command::Register(root.inlet.clone(), reply))
            .map_err(|_| "the thread that manages the daemon configuration has stopped")?;
        answer
            .recv()
            .map_err(|_| "the thread that manages the daemon configuration has stopped".into())
    }
}

/// A fresh delimiter identifies printenv's bytes even when startup or logout writes to stdout.
fn read_login_path(deadline: std::time::Instant) -> Result<String, String> {
    use crate::direct_effect::{DeadlineRun, SubprocessCancellation, drive_until};
    use nix::unistd::{Uid, User};

    let user = User::from_uid(Uid::current())
        .map_err(|e| format!("could not look up the login shell: {e}"))?
        .ok_or_else(|| "no login shell is registered for the current user".to_owned())?;
    let nonce =
        getrandom::u64().map_err(|e| format!("could not delimit the login shell PATH: {e}"))?;
    let marker = format!("circular-{nonce:016x}");
    let delimiter = format!("/usr/bin/printf '\\000{marker}\\000'");
    let mut command = std::process::Command::new(user.shell);
    command.args([
        "-l",
        "-i",
        "-c",
        &format!("{delimiter}; /usr/bin/printenv PATH; {delimiter}"),
    ]);
    let timeout = "the login shell exceeded the requested time budget";
    if std::time::Instant::now() >= deadline {
        return Err(timeout.into());
    }
    let frame = format!("\0{marker}\0");
    let mut pending = Vec::new();
    let mut started = false;
    let mut complete = false;
    let run = drive_until(
        &mut command,
        deadline,
        &SubprocessCancellation::default(),
        |stream, bytes| {
            if stream != 0 || complete {
                return;
            }
            let previous = pending.len();
            pending.extend_from_slice(bytes);
            let overlap = frame.len() - 1;
            let mut scan = previous.saturating_sub(overlap);
            while let Some(offset) = pending[scan..]
                .windows(frame.len())
                .position(|part| part == frame.as_bytes())
            {
                let at = scan + offset;
                if started {
                    pending.truncate(at);
                    complete = true;
                    return;
                }
                pending.drain(..at + frame.len());
                started = true;
                scan = 0;
            }
            if !started {
                pending.drain(..pending.len().saturating_sub(overlap));
            }
        },
    )
    .map_err(|error| format!("could not run the login shell: {error:?}"))?;
    match run {
        DeadlineRun::DeadlineExceeded => Err(timeout.into()),
        DeadlineRun::Interrupted => Err("the login shell was interrupted".into()),
        DeadlineRun::Exited(status) if !status.success() => {
            Err(format!("the login shell failed ({status})"))
        }
        DeadlineRun::Exited(_) => pending
            .strip_suffix(b"\n")
            .and_then(|path| std::str::from_utf8(path).ok())
            .filter(|path| complete && !path.is_empty() && !path.contains('\0'))
            .map(str::to_owned)
            .ok_or_else(|| {
                "the login shell did not return a nonempty UTF-8 PATH between the markers".into()
            }),
    }
}

/// The request an application is of, as it was saved: the program, settings and pool
/// `agent.harnesses` reads back as `saved`, `saved_settings` and `saved_pool` (`program`
/// and `pool` null for an unbind), with the correlation of the daemon session envelope
/// that sent it. The save is answered before any root observes the request, so a reader
/// tells which saved request an application is of by its program, settings and pool.
fn saved_request(correlation: u32, binding: Option<&AgentHarnessBinding>) -> Value {
    Value::object([
        ("correlation", Value::UInt(correlation.into())),
        (
            "program",
            binding.map_or(Value::Null, |binding| {
                Value::String(binding.program().to_string_lossy().into_owned())
            }),
        ),
        (
            "settings",
            Value::object(binding.into_iter().flat_map(|binding| {
                binding
                    .authored_settings()
                    .iter()
                    .map(|(key, value)| (key.clone(), Value::String(value.clone())))
            }))
            .unwrap(),
        ),
        (
            "pool",
            binding
                .and_then(|binding| binding.pool.as_ref())
                .map_or(Value::Null, |pool| pool.value()),
        ),
    ])
    .unwrap()
}

/// One request's application as this root observed it.
#[derive(Clone)]
struct Application {
    request: Value,
    state: &'static str,
    reason: Option<RejectionReason>,
    detail: Value,
}
impl Application {
    fn value(&self, unavailable: bool) -> Value {
        Value::object([
            (
                "state",
                Value::string(if unavailable && self.state != "failed" {
                    "unavailable"
                } else {
                    self.state
                }),
            ),
            (
                "reason",
                self.reason
                    .map_or(Value::Null, |r| Value::UInt(r.recorded_code().into())),
            ),
            ("detail", self.detail.clone()),
            ("request", self.request.clone()),
        ])
        .unwrap()
    }
}

/// What the root's settings receiver published: its applications, and whether
/// the receiver itself has ended. Only the receiver writes it.
#[derive(Clone, Default)]
struct Observed {
    applications: BTreeMap<String, Application>,
    ended: bool,
}
type Published = Arc<arc_swap::ArcSwap<Observed>>;

/// The receiver's own table. It publishes after every change, and once more when
/// the receiver ends, unwinding included, so a reader sees that no owner is left.
struct Table {
    observed: Observed,
    published: Published,
}
impl Table {
    fn publish(&self) {
        self.published.store(Arc::new(self.observed.clone()));
    }
    fn pending(&mut self, name: &str, request: Value) {
        self.observed.applications.insert(
            name.to_owned(),
            Application {
                request,
                state: "pending",
                reason: None,
                detail: Value::Null,
            },
        );
        self.publish();
    }
    fn finish(
        &mut self,
        name: &str,
        result: Result<(), ApplyFailure>,
        diagnostics: crate::diagnostics::Diagnostics,
    ) {
        let (state, reason, detail) = match result {
            Ok(()) => ("applied", None, Value::Null),
            Err(ApplyFailure::Material(error)) => {
                diagnostics.send(format!(
                    "circular-daemon: could not apply harness settings to the root: {error}"
                ));
                ("failed", Some(error.reason()), Value::Null)
            }
            Err(ApplyFailure::Stopped) => (
                "failed",
                Some(RejectionReason::PipelineUnavailable),
                circular_actors::FailureDetail::new("system.stopped", None).to_value(),
            ),
        };
        if let Some(application) = self.observed.applications.get_mut(name) {
            application.state = state;
            application.reason = reason;
            application.detail = detail;
        }
        self.publish();
    }
}
impl Drop for Table {
    fn drop(&mut self) {
        self.observed.ended = true;
        self.publish();
    }
}

enum Input {
    Initial(
        Saved,
        Result<Vec<Result<AgentTerminalBinding, String>>, String>,
    ),
    HarnessPath(String),
    Terminal(String, Option<AgentTerminalBinding>),
    Change(String, Option<AgentHarnessBinding>, Value),
    Open(ProductExecutionProfile, PathBuf, Open, mpsc::Sender<Opened>),
}
/// A root's settings inlet. Sending is all its holders do.
#[derive(Clone)]
struct Inlet(mpsc::Sender<Input>);

#[derive(Clone)]
pub(crate) struct RootSettings {
    inlet: Inlet,
    published: Published,
    directory: Arc<PathBuf>,
}
impl RootSettings {
    pub(crate) fn stand(config_directory: &Path) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let published = Published::default();
        let table = Table {
            observed: Observed::default(),
            published: published.clone(),
        };
        let directory = Arc::new(config_directory.to_path_buf());
        let config_directory = config_directory.to_path_buf();
        std::thread::Builder::new()
            .name("root-harness-settings".into())
            .spawn(move || receive_settings(receiver, config_directory, table))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            inlet: Inlet(sender),
            published,
            directory,
        })
    }
    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }
    pub(crate) fn open(
        &self,
        base: &ProductExecutionProfile,
        runtime: &Path,
        open: impl FnOnce(ProductExecutionProfile) -> Opened + Send + 'static,
    ) -> Opened {
        let stopped = || {
            super::ledger::SystemOpenError::Open(
                "the thread that manages settings for this root has stopped".into(),
            )
        };
        let (reply, answer) = mpsc::channel();
        self.inlet
            .0
            .send(Input::Open(
                base.clone(),
                runtime.to_path_buf(),
                Box::new(open),
                reply,
            ))
            .map_err(|_| stopped())?;
        answer.recv().map_err(|_| stopped())?
    }
    /// The receiver's published applications. With no execution owner (`unavailable`,
    /// or a receiver that ended) a request not already failed is `unavailable`.
    pub(crate) fn applications(&self, unavailable: bool) -> BTreeMap<String, Value> {
        let observed = self.published.load();
        observed
            .applications
            .iter()
            .map(|(name, app)| (name.clone(), app.value(unavailable || observed.ended)))
            .collect()
    }
}
fn receive_settings(receiver: mpsc::Receiver<Input>, config_directory: PathBuf, mut table: Table) {
    let (path_changes, harness_path) = tokio::sync::watch::channel(None);
    let mut desired: BTreeMap<String, Option<AgentHarnessBinding>> = BTreeMap::new();
    let mut terminals: BTreeMap<String, Option<AgentTerminalBinding>> = BTreeMap::new();
    let mut refused_initial = Vec::new();
    let mut system: Weak<super::ledger::SystemRuntime> = Weak::new();
    let mut execution: Option<(ProductExecutionProfile, PathBuf)> = None;
    let bind = |table: &mut Table,
                system: &Weak<super::ledger::SystemRuntime>,
                execution: &Option<(ProductExecutionProfile, PathBuf)>,
                name: &str,
                binding: Option<&AgentHarnessBinding>| {
        let Some(owner) = system.upgrade() else {
            return;
        };
        let (base, runtime) = execution.as_ref().expect("opened root material");
        let state_dir = base.state_directory().unwrap_or(&config_directory);
        let result = material(base, state_dir, runtime, binding, &harness_path)
            .map_err(ApplyFailure::Material)
            .and_then(|binding| {
                owner
                    .pipeline
                    .bind_harness(
                        circular_runtime::AgentHarnessName::try_from_normalized(name.to_owned())
                            .expect("admitted harness"),
                        binding,
                    )
                    .map_err(|_| ApplyFailure::Stopped)
            });
        table.finish(name, result, base.diagnostics());
    };
    let bind_terminal = |system: &Weak<super::ledger::SystemRuntime>,
                         execution: &Option<(ProductExecutionProfile, PathBuf)>,
                         name: &str,
                         binding: Option<&AgentTerminalBinding>| {
        let Some(owner) = system.upgrade() else {
            return;
        };
        let (base, _) = execution.as_ref().expect("opened root material");
        let state_dir = base.state_directory().unwrap_or(&config_directory);
        let material = match binding
            .map(|binding| environment::terminal_binding_material(state_dir, binding))
            .transpose()
        {
            Ok(material) => material,
            Err(error) => {
                base.diagnostics().send(format!(
                    "circular-daemon: could not apply terminal settings to the root: {error}"
                ));
                None
            }
        };
        if owner
            .pipeline
            .bind_terminal(
                circular_runtime::AgentTerminalName::try_from_normalized(name.to_owned())
                    .expect("admitted terminal"),
                material,
            )
            .is_err()
        {
            base.diagnostics().send(
                "circular-daemon: could not apply terminal settings to the root because the system stopped".to_owned(),
            );
        }
    };
    while let Ok(input) = receiver.recv() {
        match input {
            Input::Initial(saved, saved_terminals) => {
                let lines = match saved {
                    Ok(config) => {
                        path_changes.send_replace(config.harness_path);
                        config.rows
                    }
                    Err(error) => vec![Err(error)],
                };
                for line in lines {
                    match line {
                        Ok(line) => {
                            let name = line.name().to_owned();
                            table.pending(&name, Value::Null);
                            bind(&mut table, &system, &execution, &name, Some(&line));
                            desired.insert(name, Some(line));
                        }
                        Err(error) => match &execution {
                            Some((base, _)) => base.diagnostics().send(format!(
                                "circular-daemon: saved binding material refused: {error}"
                            )),
                            None => refused_initial.push(error),
                        },
                    }
                }
                let lines = saved_terminals.unwrap_or_else(|error| vec![Err(error)]);
                for line in lines {
                    match line {
                        Ok(binding) => {
                            let name = binding.name.as_str().to_owned();
                            bind_terminal(&system, &execution, &name, Some(&binding));
                            terminals.insert(name, Some(binding));
                        }
                        Err(error) => match &execution {
                            Some((base, _)) => base.diagnostics().send(format!(
                                "circular-daemon: saved terminal material refused: {error}"
                            )),
                            None => refused_initial.push(error),
                        },
                    }
                }
            }
            Input::HarnessPath(value) => {
                path_changes.send_replace(Some(value));
                if let Some(owner) = system.upgrade() {
                    let _ = owner.pipeline.release_harness_waits();
                }
            }
            Input::Terminal(name, binding) => {
                bind_terminal(&system, &execution, &name, binding.as_ref());
                terminals.insert(name, binding);
            }
            Input::Change(name, binding, request) => {
                table.pending(&name, request);
                desired.insert(name.clone(), binding.clone());
                bind(&mut table, &system, &execution, &name, binding.as_ref());
            }
            Input::Open(base, runtime, open, reply) => {
                for error in refused_initial.drain(..) {
                    base.diagnostics().send(format!(
                        "circular-daemon: saved binding material refused: {error}"
                    ));
                }
                let mut initial = base.clone();
                let state_dir = base.state_directory().unwrap_or(&config_directory);
                let mut applied = Vec::new();
                for (name, binding) in &desired {
                    match material(&base, state_dir, &runtime, binding.as_ref(), &harness_path) {
                        Ok(binding) => {
                            initial = initial.with_agent_binding(
                                circular_runtime::AgentHarnessName::try_from_normalized(
                                    name.clone(),
                                )
                                .expect("saved harness"),
                                binding,
                            );
                            applied.push(name.clone());
                        }
                        Err(error) => table.finish(
                            name,
                            Err(ApplyFailure::Material(error)),
                            base.diagnostics(),
                        ),
                    }
                }
                for (name, binding) in &terminals {
                    match binding
                        .as_ref()
                        .map(|binding| {
                            environment::terminal_binding_material(state_dir, binding)
                        })
                        .transpose()
                    {
                        Ok(material) => {
                            initial = initial.with_terminal_binding(
                                circular_runtime::AgentTerminalName::try_from_normalized(
                                    name.clone(),
                                )
                                .expect("saved terminal"),
                                material,
                            )
                        }
                        Err(error) => base.diagnostics().send(format!(
                            "circular-daemon: could not apply terminal settings to the root: {error}"
                        )),
                    }
                }
                let result = open(initial);
                if let Ok((owner, _, _)) = &result {
                    system = Arc::downgrade(owner);
                    for name in applied {
                        table.finish(&name, Ok(()), base.diagnostics());
                    }
                    execution = Some((base, runtime));
                }
                let _ = reply.send(result);
            }
        }
    }
}

fn material(
    base: &ProductExecutionProfile,
    config: &Path,
    runtime: &Path,
    binding: Option<&AgentHarnessBinding>,
    harness_path: &crate::cli_agent::HarnessPath,
) -> Result<Option<engine::execution_profile::HarnessBinding>, environment::AgentHarnessBindRejection>
{
    binding
        .map(|binding| {
            environment::agent_binding_material(
                config,
                runtime,
                base.agent_deadline().ok_or_else(|| {
                    environment::AgentHarnessBindRejection::Unresolved {
                        reason: "the execution profile has no process deadline".to_owned(),
                    }
                })?,
                binding,
                harness_path,
            )
            .map(|(_, material)| material)
        })
        .transpose()
}
enum ApplyFailure {
    Material(environment::AgentHarnessBindRejection),
    Stopped,
}
