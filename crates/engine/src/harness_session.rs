//! Actor-owned asynchronous harness bridge. Vendor wire spellings belong to constructors.
pub use crate::terminal_screen::{
    SignalEnd, SignalFragment, SignalReceiver, SignalSender, TerminalSize, signal_channel,
};
use circular_actors::agent_actor::AgentTransport;
use circular_core::Value;
use circular_protocol::rejection_code::RejectionReason;
use circular_runtime::EffectFailure;
pub use circular_runtime::{HarnessCommand, HarnessSessionEvent, SessionResume};
use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};
use tokio::sync::{mpsc, oneshot};

pub type SessionFuture<T> = Pin<Box<dyn Future<Output = Result<T, EffectFailure>> + Send>>;
pub(crate) type KeyReply = crate::wake::WakeReply<Result<(), RejectionReason>>;
pub type SessionEvents = mpsc::UnboundedReceiver<Result<HarnessSessionEvent, EffectFailure>>;

/// Mutex-synchronized cancellation gate shared by session bridges so no child process
/// can spawn after `cancel` or `pause` returns.
#[derive(Clone)]
pub struct SessionCancelGate {
    lock: Arc<std::sync::Mutex<(bool, bool)>>,
    watch: tokio::sync::watch::Sender<bool>,
}
impl Default for SessionCancelGate {
    fn default() -> Self {
        let (watch, _) = tokio::sync::watch::channel(false);
        Self {
            lock: Arc::new(std::sync::Mutex::new((false, false))),
            watch,
        }
    }
}
impl SessionCancelGate {
    pub fn cancel(&self) {
        let mut state = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.0 = true;
        let _ = self.watch.send_replace(true);
    }

    pub fn pause(&self) {
        let mut state = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.1 = true;
        let _ = self.watch.send_replace(true);
    }

    pub fn resume(&self) {
        let mut state = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.1 = false;
        let blocked = state.0;
        let _ = self.watch.send_replace(blocked);
    }

    pub fn is_closed(&self) -> bool {
        self.lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .0
    }

    pub fn is_cancelled(&self) -> bool {
        let state = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.0 || state.1
    }

    pub fn spawn_unless_cancelled<T, E>(
        &self,
        cancelled_err: impl FnOnce() -> E,
        spawn: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let state = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.0 || state.1 {
            return Err(cancelled_err());
        }
        spawn()
    }

    pub async fn cancelled(&self) {
        let mut rx = self.watch.subscribe();
        loop {
            if *rx.borrow_and_update() || self.is_cancelled() {
                return;
            }
            if rx.changed().await.is_err() {
                return;
            }
        }
    }
}
/// One connection owns both its reply waiters and the end of reply registration.
pub(crate) struct Responses<T, E> {
    next: u64,
    terminal: Option<E>,
    pending: BTreeMap<u64, oneshot::Sender<Result<T, E>>>,
}
impl<T, E: Clone> Responses<T, E> {
    pub(crate) fn new(first: u64) -> Self {
        Self {
            next: first,
            terminal: None,
            pending: BTreeMap::new(),
        }
    }
    pub(crate) fn register(&mut self) -> (Option<u64>, oneshot::Receiver<Result<T, E>>) {
        let (reply, answer) = oneshot::channel();
        if let Some(failure) = &self.terminal {
            let _ = reply.send(Err(failure.clone()));
            return (None, answer);
        }
        let id = self.next;
        self.next += 1;
        self.pending.insert(id, reply);
        (Some(id), answer)
    }
    pub(crate) fn take(&mut self, id: u64) -> Option<oneshot::Sender<Result<T, E>>> {
        self.pending.remove(&id)
    }
    pub(crate) fn ended(&self) -> bool {
        self.terminal.is_some()
    }
    pub(crate) fn end(&mut self, failure: E) {
        self.terminal.get_or_insert(failure.clone());
        for (_, reply) in std::mem::take(&mut self.pending) {
            let _ = reply.send(Err(failure.clone()));
        }
    }
}
/// `open` receives only a command already wrapped in the actor's OS boundary.
/// The returned receiver is the asynchronous event half. Handshake replies travel there;
/// `resume_refused` records lost history before a replacement conversation is opened.
/// `session_opened` must precede every turn event. `open` returns once the child and reader
/// exist, without awaiting server input. Sends may be pending concurrently.
/// A bridge appends its declared arguments to the bounded command before spawning it.
/// Pipe protocols carry the command's `ref` in turn events. Interactive hooks carry
/// prompt_submitted/turn_stopped; the actor attaches its own SessionTurn reference.
pub trait HarnessSession: Send + Sync {
    fn template_tools(&self) -> bool {
        false
    }
    fn takes_approval(&self) -> bool {
        true
    }
    fn account_signals(&self, _signals: crate::harness_adapter::accounts::Signals) {}
    fn refresh_account(self: Arc<Self>) -> SessionFuture<()> {
        Box::pin(async { Err(EffectFailure::HarnessRefused) })
    }
    /// Prepare this transport's side channel in the child's starting folder.
    fn prepare_socket(
        &self,
        _binding: &SessionBinding,
        _folder: &std::path::Path,
        _node_folder: &std::path::Path,
        _has_tools: bool,
        _port: Option<u16>,
    ) -> Result<Option<std::path::PathBuf>, EffectFailure> {
        Ok(None)
    }
    fn mounted_paths(&self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    /// Whether the bridge supplies model arguments separately to each child.
    fn per_child_model_arguments(&self) -> bool {
        false
    }
    /// Arguments which must be resolved inside this opening's boundary.
    fn launch_arguments(&self) -> &[String] {
        &[]
    }
    /// Start this effect's children inside a bound terminal program instead of the PTY
    /// itself. Only a PTY session can; the shared harness judgment at commit and activation
    /// refuses a terminal for any other transport, so reaching this default is a fault.
    fn host_on(&self, _terminal: std::process::Command) -> Result<(), EffectFailure> {
        Err(EffectFailure::HarnessRefused)
    }
    fn subscribe(&self, subscriber: SignalSender) {
        drop(subscriber);
    }
    fn resize(&self, _size: TerminalSize) {}
    /// `stderr` collects the provider child's stderr into the root output. A transport
    /// whose child writes stderr elsewhere (a terminal) does not use it.
    fn open(
        self: Arc<Self>,
        command: std::process::Command,
        session: Option<SessionResume>,
        tools: Value,
        result_schema: Option<Value>,
        stderr: crate::diagnostics::StderrCollector,
        cancel_gate: SessionCancelGate,
    ) -> SessionFuture<SessionEvents>;
    /// Enqueue in call order; the returned future waits only for the peer acknowledgement.
    /// `interrupt` asks the provider to stop its running turn. An adapter that tracks that
    /// turn decides from its own state alone: when that state holds no submitted or running
    /// turn, including before the session has opened, there is nothing to stop, and the
    /// interrupt is answered `Ok` without anything being written. It is not refused.
    /// A refusal reply is `HarnessRefused`; a broken transport or EOF is `TransportTerminal`.
    fn send(self: Arc<Self>, command: HarnessCommand) -> SessionFuture<()>;
    fn type_keys(self: Arc<Self>, _bytes: Vec<u8>) -> Option<SessionFuture<()>> {
        None
    }
    fn close(self: Arc<Self>) -> SessionFuture<()>;
}

pub type SessionFactory = Arc<dyn Fn() -> Arc<dyn HarnessSession> + Send + Sync>;
pub type SessionConstructor = fn(
    AgentTransport,
    &toml_edit::Item,
    &dyn toml_edit::TableLike,
) -> Result<SessionFactory, String>;
#[derive(Clone)]
pub(crate) struct SessionProtocol {
    pub(crate) factory: SessionFactory,
    pub(crate) features: crate::harness_adapter::SessionFeatures,
    pub(crate) settings: toml_edit::Item,
}

#[derive(Clone)]
pub struct SessionDeclaration {
    /// `[session] default`: the declared transport an agent opens when it does not write
    /// `transport`. Absent, that agent opens a pipe (`harness_adapter::declared_transport`).
    pub(crate) default: Option<circular_actors::agent_actor::AgentTransport>,
    pub(crate) loopback: Option<crate::harness_boundary::Loopback>,
    pub(crate) pseudo_terminals: bool,
    pub(crate) signals: crate::harness_adapter::accounts::Signals,
    pub(crate) accounts: Option<Arc<crate::harness_adapter::accounts::AccountDeclaration>>,
    pub(crate) auth_check: Option<crate::harness_login::AuthCheck>,
    pub(crate) version: Option<crate::harness_adapter::VersionDeclaration>,
    pub(crate) instructions: Option<crate::harness_adapter::InstructionsDeclaration>,
    pub(crate) model: Option<crate::harness_adapter::ModelDeclaration>,
    pub(crate) skills: Option<crate::harness_adapter::SkillsDeclaration>,
    /// The transports whose child starts in the agent's working folder.
    pub(crate) working_folder: Vec<circular_actors::agent_actor::AgentTransport>,
    pub(crate) transports: std::collections::HashMap<AgentTransport, SessionProtocol>,
    pub(crate) env_remove: Vec<String>,
    pub(crate) env_set: Vec<(String, crate::cli_agent::EnvValue)>,
    pub(crate) boundary: crate::harness_boundary::BoundaryDeclaration,
}
impl SessionDeclaration {
    pub(crate) fn transport(&self, transport: AgentTransport) -> Option<&SessionProtocol> {
        self.transports.get(&transport)
    }

    pub(crate) fn bridge(
        &self,
        transport: AgentTransport,
    ) -> Result<Arc<dyn HarnessSession>, String> {
        let protocol = self
            .transport(transport)
            .ok_or("undeclared session transport")?;
        Ok((protocol.factory)())
    }

    /// Admits the declared boundary with its setting paths resolved, as `SessionBinding::new`
    /// does. It reads only the settings, never a pipeline's runtime directory, so the daemon's
    /// settings owner admits a binding with the same check before saving it.
    pub fn admit_settings(
        &self,
        settings: &crate::harness_adapter::HarnessSettings,
    ) -> Result<(), String> {
        self.boundary.resolve_settings(settings).map(drop)
    }
    /// Admits an account pool with the checks of `SessionBinding::with_pool`, in its order,
    /// except the node folders: they are the applying pipeline's own, so that pipeline checks
    /// them when it applies the binding. It reads no pipeline's runtime directory and creates
    /// nothing, so the daemon's settings owner refuses a pool before saving it.
    pub fn admit_pool(
        &self,
        program: &std::path::Path,
        config_directory: &std::path::Path,
        home: &std::path::Path,
        settings: &crate::harness_adapter::HarnessSettings,
        pool: &circular_protocol::agent_harness_payload::HarnessPool,
    ) -> Result<(), RejectionReason> {
        self.unapplied(program, config_directory, home, settings, Some(pool))
            .map(drop)
    }
    /// The binding a pipeline would apply, with its pool selected and nothing created: no
    /// node folder, account directory or shared link. Admission refuses with it, and a login
    /// check draws its boundary from it.
    pub(crate) fn unapplied(
        &self,
        program: &std::path::Path,
        config_directory: &std::path::Path,
        home: &std::path::Path,
        settings: &crate::harness_adapter::HarnessSettings,
        pool: Option<&circular_protocol::agent_harness_payload::HarnessPool>,
    ) -> Result<SessionBinding, RejectionReason> {
        let binding = SessionBinding {
            harness_path: None,
            accounts: AccountHomes::Single,
            model: None,
            declaration: self.clone(),
            program: program.to_path_buf(),
            config_directory: config_directory.to_path_buf(),
            home: home.to_path_buf(),
            workspace: std::path::PathBuf::new(),
            settings: settings.clone(),
            deadline: std::time::Duration::ZERO,
        };
        match pool {
            None => Ok(binding),
            Some(pool) => binding.select_pool(pool, None).map(|(binding, _)| binding),
        }
    }
}
#[derive(Clone)]
enum AccountHomes {
    Single,
    Pool {
        pool: circular_protocol::agent_harness_payload::HarnessPool,
        shared: std::path::PathBuf,
        previous_shared: Vec<std::path::PathBuf>,
        declaration: Arc<crate::harness_adapter::accounts::AccountDeclaration>,
        setting: crate::harness_adapter::AccountSetting,
    },
}
#[derive(Clone)]
pub struct SessionBinding {
    pub(crate) model: Option<String>,
    accounts: AccountHomes,
    pub declaration: SessionDeclaration,
    pub program: std::path::PathBuf,
    /// Daemon configuration and the full state protected at the OS boundary.
    pub config_directory: std::path::PathBuf,
    home: std::path::PathBuf,
    pub workspace: std::path::PathBuf,
    pub settings: crate::harness_adapter::HarnessSettings,
    pub deadline: std::time::Duration,
    pub(crate) harness_path: Option<crate::cli_agent::HarnessPath>,
}
impl SessionBinding {
    pub(crate) fn set_state(&mut self, state: std::path::PathBuf) {
        self.settings.rebase_state(&state);
        self.config_directory = state;
        if let AccountHomes::Pool {
            shared,
            previous_shared,
            declaration,
            ..
        } = &mut self.accounts
            && let Some((_, path, _)) = self.settings.account_path(&declaration.setting)
        {
            if *shared != path && !previous_shared.contains(shared) {
                previous_shared.push(shared.clone());
            }
            *shared = path.to_path_buf();
        }
    }

    pub(crate) fn try_version_is_unsupported_cancellable(
        &self,
        cancellation: &crate::direct_effect::SubprocessCancellation,
    ) -> Result<bool, circular_runtime::InterpreterFault> {
        let Some(version) = &self.declaration.version else {
            return Ok(false);
        };
        if !self.config_directory.is_absolute() || !self.home.is_absolute() {
            return Ok(true);
        }
        let harness_path = self
            .harness_path
            .as_ref()
            .and_then(|rx| rx.borrow().clone());
        version.try_is_unsupported_cancellable(
            &self.program,
            harness_path.as_deref(),
            &self.config_directory,
            &self.home,
            cancellation,
        )
    }

    pub(crate) fn model_arguments(&self, transport: AgentTransport) -> Vec<String> {
        match (&self.declaration.model, &self.model) {
            (Some(declaration), Some(model)) => declaration.arguments(transport, model),
            _ => Vec::new(),
        }
    }

    pub fn with_pool(
        self,
        pool: Option<circular_protocol::agent_harness_payload::HarnessPool>,
    ) -> Result<Self, RejectionReason> {
        let Some(pool) = pool else {
            let mut binding = self;
            binding.accounts = AccountHomes::Single;
            return Ok(binding);
        };
        let nodes = crate::cli_agent::node_folders(&self.workspace);
        let (binding, preparations) = self.select_pool(&pool, Some(&nodes))?;
        for preparation in preparations {
            preparation.create(&binding.config_directory)?;
        }
        Ok(binding)
    }
    /// Selects the pool's accounts and checks every home and boundary before anything is
    /// created. `nodes` is the applying pipeline's node folders; admission has none.
    fn select_pool(
        mut self,
        pool: &circular_protocol::agent_harness_payload::HarnessPool,
        nodes: Option<&std::path::Path>,
    ) -> Result<
        (
            Self,
            Vec<crate::harness_adapter::accounts::AccountPreparation>,
        ),
        RejectionReason,
    > {
        {
            crate::harness_adapter::accounts::validate(pool)?;
            let declaration = self
                .declaration
                .accounts
                .as_ref()
                .ok_or(RejectionReason::AccountPoolUnsupported)?;
            let (setting, shared, _) = self
                .settings
                .account_path(&declaration.setting)
                .ok_or(RejectionReason::AccountHomeSettingMissing)?;
            let shared = shared.to_path_buf();
            self.accounts = AccountHomes::Pool {
                pool: pool.clone(),
                shared: shared.clone(),
                previous_shared: Vec::new(),
                declaration: declaration.clone(),
                setting,
            };
            let homes = pool
                .accounts
                .iter()
                .map(|account| {
                    crate::harness_adapter::accounts::account_home_path(std::path::Path::new(
                        &account.home,
                    ))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let real_shared = crate::harness_boundary::real_path(&shared)
                .map_err(|_| RejectionReason::AccountHomeUnavailable)?;
            let node_root = nodes
                .map(crate::harness_boundary::real_path)
                .transpose()
                .map_err(|_| RejectionReason::InvalidAccountHome)?;
            for (index, real) in homes.iter().enumerate() {
                if node_root
                    .as_ref()
                    .is_some_and(|nodes| real.starts_with(nodes) || nodes.starts_with(real))
                {
                    return Err(RejectionReason::InvalidAccountHome);
                }
                if *real != real_shared
                    && (real.starts_with(&real_shared) || real_shared.starts_with(real))
                {
                    return Err(RejectionReason::InvalidAccountHome);
                }
                if homes[..index]
                    .iter()
                    .any(|p| real.starts_with(p) || p.starts_with(real))
                {
                    return Err(RejectionReason::DuplicateAccount);
                }
            }
            let preparations = pool
                .accounts
                .iter()
                .zip(&homes)
                .map(|(account, real)| {
                    declaration.prepare_resolved(std::path::Path::new(&account.home), real, &shared)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let program = crate::harness_boundary::real_path(&self.program).ok();
            for (account, real) in pool.accounts.iter().zip(&homes) {
                let selected = self
                    .for_account(&account.id)
                    .map_err(|_| RejectionReason::InvalidAccountHome)?;
                let paths = selected
                    .resolve_boundary_paths()
                    .map_err(|(reason, _)| reason)?;
                if !paths.admits_account(real, program.as_deref()) {
                    return Err(RejectionReason::InvalidAccountHome);
                }
            }
            Ok((self, preparations))
        }
    }
    pub fn pool(&self) -> Option<&circular_protocol::agent_harness_payload::HarnessPool> {
        match &self.accounts {
            AccountHomes::Single => None,
            AccountHomes::Pool { pool, .. } => Some(pool),
        }
    }
    pub(crate) fn for_account(&self, id: &str) -> Result<Self, String> {
        let AccountHomes::Pool {
            pool,
            declaration,
            setting,
            ..
        } = &self.accounts
        else {
            return Err("account_removed".into());
        };
        let account = pool
            .accounts
            .iter()
            .find(|a| a.id == id)
            .ok_or("account_removed")?;
        let mut selected = self.clone();
        selected.settings.account_home(
            setting,
            account.home.clone().into(),
            declaration.environment.clone(),
        );
        Ok(selected)
    }
    pub(crate) fn prepare_accounts(&self) -> Result<(), String> {
        self.settings.validate_state_paths()?;
        if let AccountHomes::Pool {
            shared,
            previous_shared,
            declaration,
            ..
        } = &self.accounts
        {
            declaration
                .prepare_rebased(
                    self.settings.path(&declaration.setting),
                    shared,
                    previous_shared,
                )
                .and_then(|preparation| preparation.create(&self.config_directory))
                .map_err(|reason| reason.message().to_owned())?;
        }
        Ok(())
    }
    /// Assemble the same user HOME, account exclusions and shared ownership for
    /// admission and opening. Shared writes retain their source.
    fn boundary_materials(
        &self,
    ) -> Result<
        (
            crate::harness_boundary::BoundaryDeclaration,
            Vec<crate::harness_boundary::DeclaredPath>,
            Option<crate::harness_boundary::SharedHome>,
        ),
        (RejectionReason, EffectFailure),
    > {
        use crate::harness_boundary::{DeclaredPath, real_path};
        let invalid = |error: std::io::Error| {
            (
                RejectionReason::InvalidAccountHome,
                EffectFailure::InterpreterFault(error.kind().into()),
            )
        };
        let invalid_setting = || {
            (
                RejectionReason::InvalidAccountHome,
                EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::InvalidInput),
            )
        };
        self.settings
            .validate_state_paths()
            .map_err(|_| invalid_setting())?;
        let boundary = self
            .declaration
            .boundary
            .substitute_settings(&self.settings)
            .map_err(|_| invalid_setting())?;
        let mut closed = Vec::new();
        let mut sharing = None;
        if let AccountHomes::Pool {
            pool,
            shared,
            declaration: accounts,
            ..
        } = &self.accounts
        {
            let selected = real_path(self.settings.path(&accounts.setting)).map_err(invalid)?;
            let real_shared = real_path(shared).map_err(invalid)?;
            if selected != real_shared
                && (selected.starts_with(&real_shared) || real_shared.starts_with(&selected))
            {
                return Err(invalid_setting());
            }
            for account in &pool.accounts {
                let path = std::path::Path::new(&account.home);
                let real = real_path(path).map_err(invalid)?;
                if real != real_shared
                    && (real.starts_with(&real_shared) || real_shared.starts_with(&real))
                {
                    return Err(invalid_setting());
                }
                if real != selected {
                    closed.push(DeclaredPath::Absolute(path.to_path_buf()));
                }
            }
            let shared_home = accounts
                .shared_home(
                    shared,
                    &self.declaration.boundary.write_denied,
                    &boundary.write_denied,
                )
                .map_err(|_| {
                    (
                        RejectionReason::AccountSessionPathConflict,
                        EffectFailure::InterpreterFault(
                            circular_runtime::InterpreterFault::InvalidInput,
                        ),
                    )
                })?;
            sharing = Some(shared_home);
        }
        Ok((boundary, closed, sharing))
    }
    fn resolve_boundary_paths(
        &self,
    ) -> Result<crate::harness_boundary::ResolvedBoundaryPaths, (RejectionReason, EffectFailure)>
    {
        let (boundary, closed, shared) = self.boundary_materials()?;
        crate::harness_boundary::resolve_boundary_paths(
            &boundary,
            crate::harness_adapter::host_secrets(),
            &closed,
            shared.as_ref(),
            None,
            &self.config_directory,
            &self.home,
        )
    }
    pub(crate) fn pool_boundary(
        &self,
        node: &std::path::Path,
    ) -> Result<Option<crate::harness_boundary::TurnBoundary>, EffectFailure> {
        if self.pool().is_none() {
            return Ok(None);
        }
        self.resolve_boundary_paths()
            .map_err(|(_, failure)| failure)?
            .draw(node, &crate::cli_agent::node_folders(&self.workspace))
            .map(Some)
    }
    /// A login check's boundary around its request folder: the turn's, with a pool's other
    /// accounts closed, but no pipeline node folder.
    pub(crate) fn detached_boundary(
        &self,
        folder: &std::path::Path,
    ) -> Result<crate::harness_boundary::TurnBoundary, EffectFailure> {
        if self.pool().is_none() {
            return self.boundary(folder);
        }
        self.resolve_boundary_paths()
            .map_err(|(_, failure)| failure)?
            .draw_detached(folder)
    }
    /// The authentication home a child of this binding uses: the setting the account
    /// declaration names, which a pool account has replaced with its own home.
    pub(crate) fn authentication_home(&self) -> Option<(&std::path::Path, Option<&str>)> {
        let accounts = self.declaration.accounts.as_ref()?;
        self.settings
            .account_path(&accounts.setting)
            .map(|(_, path, env)| (path, env))
    }
    /// The user's home, as the daemon names it.
    pub(crate) fn home(&self) -> &std::path::Path {
        &self.home
    }
    pub(crate) fn boundary(
        &self,
        node: &std::path::Path,
    ) -> Result<crate::harness_boundary::TurnBoundary, EffectFailure> {
        self.settings.validate_state_paths().map_err(|_| {
            EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::InvalidInput)
        })?;
        let boundary = self
            .declaration
            .boundary
            .substitute_settings(&self.settings)
            .map_err(|_| {
                EffectFailure::InterpreterFault(circular_runtime::InterpreterFault::InvalidInput)
            })?;
        crate::harness_boundary::TurnBoundary::draw(
            &boundary,
            crate::harness_adapter::host_secrets(),
            node,
            &self.config_directory,
            &self.home,
        )
    }
    pub fn new(
        declaration: &SessionDeclaration,
        program: std::path::PathBuf,
        config_directory: std::path::PathBuf,
        runtime_directory: std::path::PathBuf,
        home: std::path::PathBuf,
        settings: crate::harness_adapter::HarnessSettings,
        deadline: std::time::Duration,
    ) -> Result<Self, String> {
        settings.validate_state_paths()?;
        declaration.boundary.resolve_settings(&settings)?;
        let declaration = declaration.clone();
        Ok(Self {
            harness_path: None,
            accounts: AccountHomes::Single,
            model: None,
            declaration,
            program,
            workspace: runtime_directory.join("workspace"),
            config_directory,
            home,
            settings,
            deadline,
        })
    }
}
/// An account preparation failure carries its reason for the session's notice.
pub(crate) type PrepareFailure = (EffectFailure, Option<String>);
pub(crate) fn prepare_command(
    binding: &SessionBinding,
    actor: &circular_plan::ActorId,
    work: Option<&std::path::Path>,
    arguments: impl FnOnce(
        &std::path::Path,
        &mut crate::harness_boundary::TurnBoundary,
    ) -> Result<Vec<String>, EffectFailure>,
    hook_socket: impl FnOnce(
        (&std::path::Path, &std::path::Path, Option<u16>),
    ) -> Result<Option<std::path::PathBuf>, EffectFailure>,
) -> Result<
    (
        std::process::Command,
        crate::harness_boundary::TurnBoundary,
        crate::harness_boundary::EgressWindow,
    ),
    PrepareFailure,
> {
    let fault = |failure| (failure, None);
    let folder =
        crate::cli_agent::node_folder(&binding.workspace, &binding.config_directory, actor)
            .map_err(fault)?;
    let (work, drawn) = prepare_boundary(binding, &folder, work)?;
    binding
        .prepare_accounts()
        .map_err(|reason| (EffectFailure::HarnessRefused, Some(reason)))?;
    bounded_harness_command(binding, folder, work, drawn, arguments, hook_socket).map_err(fault)
}
pub(crate) fn prepare_boundary(
    binding: &SessionBinding,
    folder: &std::path::Path,
    work: Option<&std::path::Path>,
) -> Result<
    (
        Option<std::path::PathBuf>,
        crate::harness_boundary::TurnBoundary,
    ),
    PrepareFailure,
> {
    let fault = |failure| (failure, None);
    let refused = |reason: &str| (EffectFailure::HarnessRefused, Some(reason.to_owned()));
    let work = work
        .map(resolve_working_folder)
        .transpose()
        .map_err(refused)?;
    let mut drawn = binding.pool_boundary(folder).map_err(fault)?;
    if let Some(work) = work.clone() {
        let mut boundary = match drawn.take() {
            Some(boundary) => boundary,
            None => binding.boundary(folder).map_err(fault)?,
        };
        if !boundary
            .allows_working_folder(&work, &binding.workspace)
            .map_err(|error| fault(EffectFailure::InterpreterFault(error.kind().into())))?
        {
            return Err(refused(WORKING_FOLDER_PROTECTED));
        }
        boundary.open_working_folder(work);
        drawn = Some(boundary);
    }
    let boundary = match drawn {
        Some(boundary) => boundary,
        None => binding.boundary(folder).map_err(fault)?,
    };
    Ok((work, boundary))
}
pub(crate) fn resolve_working_folder(
    path: &std::path::Path,
) -> Result<std::path::PathBuf, &'static str> {
    match std::fs::metadata(path) {
        Ok(found) if found.is_dir() => {
            std::fs::canonicalize(path).map_err(|_| WORKING_FOLDER_MISSING)
        }
        Ok(_) => Err(WORKING_FOLDER_NOT_DIRECTORY),
        Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => {
            Err(WORKING_FOLDER_NOT_DIRECTORY)
        }
        Err(_) => Err(WORKING_FOLDER_MISSING),
    }
}

/// Session notice reasons for a declared working folder the opening session refuses.
const WORKING_FOLDER_MISSING: &str = "working_folder_missing";
const WORKING_FOLDER_NOT_DIRECTORY: &str = "working_folder_not_directory";
pub(crate) const WORKING_FOLDER_PROTECTED: &str = "working_folder_protected";
fn bounded_harness_command(
    binding: &SessionBinding,
    folder: std::path::PathBuf,
    work: Option<std::path::PathBuf>,
    mut boundary: crate::harness_boundary::TurnBoundary,
    arguments: impl FnOnce(
        &std::path::Path,
        &mut crate::harness_boundary::TurnBoundary,
    ) -> Result<Vec<String>, EffectFailure>,
    hook_socket: impl FnOnce(
        (&std::path::Path, &std::path::Path, Option<u16>),
    ) -> Result<Option<std::path::PathBuf>, EffectFailure>,
) -> Result<
    (
        std::process::Command,
        crate::harness_boundary::TurnBoundary,
        crate::harness_boundary::EgressWindow,
    ),
    EffectFailure,
> {
    use crate::harness_boundary::*;
    boundary.open_loopback(binding.declaration.loopback)?;
    boundary.pseudo_terminals = binding.declaration.pseudo_terminals;
    let args = arguments(&folder, &mut boundary)?;
    let temp = node_temp(&folder, &binding.config_directory)?;
    let start = work.as_deref().unwrap_or(&folder);
    boundary.hook_socket(hook_socket((start, &folder, boundary.own_port()))?);
    binding
        .settings
        .create_environment_homes()
        .map_err(|error| EffectFailure::InterpreterFault(error.kind().into()))?;
    let (command, window) = binding.bounded_child(&args, start, &temp, &boundary)?;
    Ok((command, boundary, window))
}
/// The terminal's own execution share, passed to its agent at activation or rebinding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TerminalBinding {
    pub name: circular_runtime::AgentTerminalName,
    pub program: std::path::PathBuf,
    pub args: Vec<String>,
    pub egress: Vec<circular_runtime::EgressEntry>,
    pub folder: std::path::PathBuf,
    pub state: std::path::PathBuf,
    pub home: std::path::PathBuf,
}
impl TerminalBinding {
    pub fn ensure_folder(
        state: &std::path::Path,
        folder: &std::path::Path,
    ) -> Result<(), std::io::Error> {
        crate::harness_boundary::create_contained_directory_0700(state, folder)
    }

    pub(crate) fn set_state(&mut self, state: std::path::PathBuf) {
        self.folder = match self.folder.strip_prefix(&self.state) {
            Ok(rel) if !rel.as_os_str().is_empty() => state.join(rel),
            _ => state.join("terminals").join(self.name.as_str()),
        };
        self.state = state;
    }

    pub(crate) fn bounded_child(
        &self,
    ) -> Result<(std::process::Command, crate::harness_boundary::EgressWindow), EffectFailure> {
        use crate::harness_boundary::*;
        Self::ensure_folder(&self.state, &self.folder)
            .map_err(|error| EffectFailure::InterpreterFault(error.kind().into()))?;
        let declared = BoundaryDeclaration {
            egress: self.egress.clone(),
            ..BoundaryDeclaration::EMPTY
        };
        let boundary = TurnBoundary::draw(
            &declared,
            crate::harness_adapter::host_secrets(),
            &self.folder,
            &self.state,
            &self.home,
        )?;
        let window = EgressWindow::open(&self.egress)
            .map_err(|error| EffectFailure::InterpreterFault(error.kind().into()))?;
        let mut command = bounded_command(
            &self.program,
            &self.args,
            || Ok(boundary.profile(window.port())),
            circular_runtime::Capability::AgentHarness,
        )
        .map_err(|(failure, _)| failure)?;
        command
            .env_clear()
            .env("TERM", "xterm-256color")
            .current_dir(&self.folder);
        for name in WINDOW_ENVIRONMENT {
            command.env(name, format!("http://127.0.0.1:{}", window.port()));
        }
        Ok((command, window))
    }
}

impl SessionBinding {
    /// The harness child inside `boundary`: the turn's inherited environment, the adapter's
    /// `env`, the selected homes' variables and the egress window. It writes nothing. Turns,
    /// peer endpoints and login checks assemble their child here.
    pub(crate) fn bounded_child(
        &self,
        args: &[String],
        cwd: &std::path::Path,
        temp: &std::path::Path,
        boundary: &crate::harness_boundary::TurnBoundary,
    ) -> Result<(std::process::Command, crate::harness_boundary::EgressWindow), EffectFailure> {
        self.bounded_child_program(&self.program, args, cwd, temp, boundary)
    }
    pub(crate) fn bounded_child_program(
        &self,
        program: &std::path::Path,
        args: &[String],
        cwd: &std::path::Path,
        temp: &std::path::Path,
        boundary: &crate::harness_boundary::TurnBoundary,
    ) -> Result<(std::process::Command, crate::harness_boundary::EgressWindow), EffectFailure> {
        use crate::harness_boundary::*;
        let window = EgressWindow::open(&self.declaration.boundary.egress)
            .map_err(|e| EffectFailure::InterpreterFault(e.kind().into()))?;
        let mut command = bounded_command(
            program,
            args,
            || Ok(boundary.profile(window.port())),
            circular_runtime::Capability::AgentHarness,
        )
        .map_err(|(e, _)| e)?;
        command.current_dir(cwd).env("TMPDIR", temp);
        crate::cli_agent::harness_child_environment(
            &mut command,
            &self.declaration.env_remove,
            self.harness_path.as_ref(),
        );
        for (name, value) in &self.declaration.env_set {
            match value {
                crate::cli_agent::EnvValue::NodeTemp => command.env(name, temp),
                crate::cli_agent::EnvValue::SocketFolder => match boundary.socket_folder() {
                    Some(folder) => command.env(name, folder),
                    None => &mut command,
                },
                crate::cli_agent::EnvValue::Literal(value) => command.env(name, value),
            };
        }
        self.settings.apply_environment(&mut command);
        for name in WINDOW_ENVIRONMENT {
            command.env(name, format!("http://127.0.0.1:{}", window.port()));
        }
        if boundary.own_port().is_some() {
            command
                .env("NO_PROXY", "127.0.0.1,localhost")
                .env("no_proxy", "127.0.0.1,localhost");
        }
        Ok((command, window))
    }
}
pub(crate) fn port_arguments(
    args: &[String],
    port: Option<u16>,
) -> Result<Vec<String>, EffectFailure> {
    args.iter()
        .map(|arg| {
            if arg == "{port}" {
                port.map(|p| p.to_string())
                    .ok_or(EffectFailure::InterpreterFault(
                        circular_runtime::InterpreterFault::InvalidInput,
                    ))
            } else {
                Ok(arg.clone())
            }
        })
        .collect()
}
/// Protocol JSON represents Bytes as arrays; model-facing tool text decodes UTF-8 Bytes.
pub(crate) fn json(value: &Value) -> serde_json::Value {
    json_with_bytes(value, |bytes| serde_json::json!(bytes))
}

pub(crate) fn tool_result_text(value: &Value) -> String {
    match json_with_bytes(value, |bytes| match std::str::from_utf8(bytes) {
        Ok(text) => text.into(),
        Err(_) => serde_json::json!(bytes),
    }) {
        serde_json::Value::String(text) => text,
        value => value.to_string(),
    }
}

fn json_with_bytes(value: &Value, bytes: fn(&[u8]) -> serde_json::Value) -> serde_json::Value {
    match value {
        Value::Null => serde_json::Value::Null,
        Value::Bool(v) => (*v).into(),
        Value::String(v) => v.clone().into(),
        Value::Int(v) => (*v).into(),
        Value::UInt(v) => (*v).into(),
        Value::Bytes(v) => bytes(v),
        Value::Array(v) => {
            serde_json::Value::Array(v.iter().map(|v| json_with_bytes(v, bytes)).collect())
        }
        Value::Object(v) => serde_json::Value::Object(
            v.iter()
                .map(|(k, v)| (k.to_owned(), json_with_bytes(v, bytes)))
                .collect(),
        ),
        Value::Float(v) => serde_json::json!(v.get()),
    }
}
