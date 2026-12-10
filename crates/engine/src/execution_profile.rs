
use crate::actor_capability::RangeError;
use crate::authoring_assembly::projection::AuthoredProjection;
use crate::authoring_assembly::projection::fold_projection;
use crate::authoring_assembly::projection_diff::{ActorChange, ScopeChange, diff};
use crate::authoring_assembly::rejection::FoldRejection;
use crate::direct_effect::{DirectEffectExecutorRegistry, DirectExecutorRegistrationError};
use crate::tap_pilot::ProductCapabilityGrant;
pub use crate::tap_pilot::ProductGrantCatalog;
use circular_actors::Condition;
use circular_plan::{ActorDecl, NamedActorId};
use circular_protocol::declaration_payload::{ConfigReference, PlanActorKey};
use circular_runtime::{
    AgentHarnessName, Capability, Ceiling, CpuTime, EditGrant, FsReadGrant, FsWriteGrant,
    HttpFetchGrant, HttpHosts, MemoryBytes, NormalizedPath, NotificationChannel,
    NotificationChannels, PeerAdapter, PeerAdapterName, ProcessCount, ProcessTargets,
    ResourceCeilings, UserNotifyGrant, WorkspaceProcessGrant,
};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

pub type AgentExecutorFactory = std::sync::Arc<
    dyn Fn(
            &ProductExecutionProfile,
        ) -> Box<dyn circular_runtime::Interpreter<circular_runtime::EffectId> + Send>
        + Send
        + Sync,
>;

#[derive(Clone, Default)]
pub struct HarnessBinding {
    pub session: Option<crate::harness_session::SessionBinding>,
    pub invoke: Option<AgentExecutorFactory>,
    pub(crate) invoke_checks_version: bool,
    pub endpoint: Option<PeerAdapterFactory>,
    pub program: Option<NormalizedPath>,
    pub version: Option<crate::harness_adapter::VersionDeclaration>,
    pub(crate) harness_path: Option<crate::cli_agent::HarnessPath>,
    pub state: Option<std::path::PathBuf>,
    pub home: Option<std::path::PathBuf>,
    pub settings: BTreeMap<String, String>,
}

struct VersionCheckedInvokeExecutor {
    inner: Box<dyn circular_runtime::Interpreter<circular_runtime::EffectId> + Send>,
    program: std::path::PathBuf,
    version: crate::harness_adapter::VersionDeclaration,
    harness_path: Option<crate::cli_agent::HarnessPath>,
    state: Option<std::path::PathBuf>,
    home: Option<std::path::PathBuf>,
    wake: crate::direct_effect::OutcomeWake,
    submitted: BTreeSet<circular_runtime::EffectId>,
    probing: BTreeMap<
        circular_runtime::EffectId,
        (
            circular_runtime::Effect,
            Arc<crate::direct_effect::SubprocessCancellation>,
        ),
    >,
    probe_tx: std::sync::mpsc::Sender<(
        circular_runtime::EffectId,
        Result<
            Result<
                Option<circular_runtime::SubmitError<circular_runtime::EffectId>>,
                circular_runtime::InterpreterFault,
            >,
            String,
        >,
    )>,
    probe_rx: std::sync::mpsc::Receiver<(
        circular_runtime::EffectId,
        Result<
            Result<
                Option<circular_runtime::SubmitError<circular_runtime::EffectId>>,
                circular_runtime::InterpreterFault,
            >,
            String,
        >,
    )>,
    deferred: std::collections::VecDeque<(
        circular_runtime::EffectId,
        circular_runtime::SubmitError<circular_runtime::EffectId>,
    )>,
    settled: std::collections::VecDeque<(
        circular_runtime::EffectOutcome<circular_runtime::EffectId>,
        Option<String>,
    )>,
    cancelled: bool,
}

impl VersionCheckedInvokeExecutor {
    fn new(
        inner: Box<dyn circular_runtime::Interpreter<circular_runtime::EffectId> + Send>,
        program: std::path::PathBuf,
        version: crate::harness_adapter::VersionDeclaration,
        harness_path: Option<crate::cli_agent::HarnessPath>,
        state: Option<std::path::PathBuf>,
        home: Option<std::path::PathBuf>,
    ) -> Self {
        let (probe_tx, probe_rx) = std::sync::mpsc::channel();
        Self {
            inner,
            program,
            version,
            harness_path,
            state,
            home,
            wake: crate::direct_effect::OutcomeWake::default(),
            submitted: BTreeSet::new(),
            probing: BTreeMap::new(),
            probe_tx,
            probe_rx,
            deferred: std::collections::VecDeque::new(),
            settled: std::collections::VecDeque::new(),
            cancelled: false,
        }
    }

    fn interrupt_probing(&mut self, cancel: bool) {
        let mut interrupted_any = false;
        while let Some((id, (_, cancellation))) = self.probing.pop_first() {
            if cancel {
                cancellation.cancel();
            } else {
                cancellation.interrupt();
            }
            self.settled.push_back((
                circular_runtime::EffectOutcome::new(
                    id,
                    Err(circular_runtime::EffectFailure::InterpreterFault(
                        circular_runtime::InterpreterFault::Interrupted,
                    )),
                ),
                None,
            ));
            interrupted_any = true;
        }
        if interrupted_any {
            self.wake.notify();
        }
    }

    fn drain_probes(&mut self) {
        while let Ok((id, probe_result)) = self.probe_rx.try_recv() {
            let Some((effect, cancellation)) = self.probing.remove(&id) else {
                continue;
            };
            if self.cancelled || cancellation.is_cancelled() {
                self.settled.push_back((
                    circular_runtime::EffectOutcome::new(
                        id,
                        Err(circular_runtime::EffectFailure::InterpreterFault(
                            circular_runtime::InterpreterFault::Interrupted,
                        )),
                    ),
                    None,
                ));
                continue;
            }
            let deferred_wait = match probe_result {
                Ok(Ok(deferred_wait)) => deferred_wait,
                Ok(Err(fault)) => {
                    self.settled.push_back((
                        circular_runtime::EffectOutcome::new(
                            id,
                            Err(circular_runtime::EffectFailure::InterpreterFault(fault)),
                        ),
                        None,
                    ));
                    continue;
                }
                Err(detail) => {
                    self.settled.push_back((
                        circular_runtime::EffectOutcome::new(
                            id,
                            Err(circular_runtime::EffectFailure::InterpreterFault(
                                circular_runtime::InterpreterFault::Other,
                            )),
                        ),
                        Some(detail),
                    ));
                    continue;
                }
            };
            if let Some(wait) = deferred_wait {
                self.submitted.remove(&id);
                self.deferred.push_back((id, wait));
                continue;
            }
            match self.inner.submit(id.clone(), &effect) {
                Ok(()) => {}
                Err(err) => {
                    self.submitted.remove(&id);
                    self.deferred.push_back((id, err));
                }
            }
        }
    }
}

impl circular_runtime::Interpreter<circular_runtime::EffectId> for VersionCheckedInvokeExecutor {
    fn submit(
        &mut self,
        correlation: circular_runtime::EffectId,
        effect: &circular_runtime::Effect,
    ) -> Result<(), circular_runtime::SubmitError<circular_runtime::EffectId>> {
        self.drain_probes();
        if !self.program.is_absolute() {
            return Err(circular_runtime::SubmitError::ProgramNotExecutable);
        }
        let Some(state) = self.state.as_deref().filter(|dir| dir.is_absolute()) else {
            return Err(circular_runtime::SubmitError::HarnessVersionUnsupported);
        };
        let Some(home) = self.home.as_deref().filter(|dir| dir.is_absolute()) else {
            return Err(circular_runtime::SubmitError::HarnessVersionUnsupported);
        };
        if !self.submitted.insert(correlation.clone()) {
            return Err(circular_runtime::SubmitError::DuplicateEffectId(
                correlation,
            ));
        }
        if self.cancelled {
            self.settled.push_back((
                circular_runtime::EffectOutcome::new(
                    correlation,
                    Err(circular_runtime::EffectFailure::InterpreterFault(
                        circular_runtime::InterpreterFault::Interrupted,
                    )),
                ),
                None,
            ));
            self.wake.notify();
            return Ok(());
        }
        let path = self
            .harness_path
            .as_ref()
            .and_then(|rx| rx.borrow().clone());
        let cancellation = Arc::new(crate::direct_effect::SubprocessCancellation::default());
        let worker_cancellation = Arc::clone(&cancellation);
        self.probing
            .insert(correlation.clone(), (effect.clone(), cancellation));
        let version = self.version.clone();
        let program = self.program.clone();
        let state_buf = state.to_path_buf();
        let home_buf = home.to_path_buf();
        let tx = self.probe_tx.clone();
        let wake = self.wake.clone();
        let key = correlation.clone();
        if std::thread::Builder::new()
            .spawn(move || {
                let result = crate::direct_effect::caught_worker(|| {
                    if worker_cancellation.is_cancelled() {
                        return Ok(None);
                    }
                    if !crate::cli_agent::program_is_executable(&program) {
                        return Ok((!worker_cancellation.is_cancelled())
                            .then_some(circular_runtime::SubmitError::ProgramNotExecutable));
                    }
                    let unsupported = version.try_is_unsupported_cancellable(
                        &program,
                        path.as_deref(),
                        &state_buf,
                        &home_buf,
                        &worker_cancellation,
                    )?;
                    if unsupported && !worker_cancellation.is_cancelled() {
                        return Ok(Some(
                            circular_runtime::SubmitError::HarnessVersionUnsupported,
                        ));
                    }
                    Ok(None)
                });
                let _ = tx.send((key, result));
                wake.notify();
            })
            .is_err()
        {
            self.probing.remove(&correlation);
            self.settled.push_back((
                circular_runtime::EffectOutcome::new(
                    correlation,
                    Err(circular_runtime::EffectFailure::InterpreterFault(
                        circular_runtime::InterpreterFault::ResourceExhausted,
                    )),
                ),
                None,
            ));
            self.wake.notify();
        }
        Ok(())
    }

    fn submit_peer(
        &mut self,
        correlation: circular_runtime::EffectId,
        effect: &circular_runtime::PeerEffect,
    ) -> Result<(), circular_runtime::SubmitError<circular_runtime::EffectId>> {
        self.inner.submit_peer(correlation, effect)
    }

    fn next_outcome_with_detail(
        &mut self,
    ) -> Option<(
        circular_runtime::EffectOutcome<circular_runtime::EffectId>,
        Option<String>,
    )> {
        self.drain_probes();
        if let Some((outcome, detail)) = self.settled.pop_front() {
            self.submitted.remove(outcome.correlation());
            return Some((outcome, detail));
        }
        let next = self.inner.next_outcome_with_detail()?;
        self.submitted.remove(next.0.correlation());
        Some(next)
    }

    fn take_deferred_wait(
        &mut self,
    ) -> Option<(
        circular_runtime::EffectId,
        circular_runtime::SubmitError<circular_runtime::EffectId>,
    )> {
        self.drain_probes();
        if let Some(wait) = self.deferred.pop_front() {
            return Some(wait);
        }
        let wait = self.inner.take_deferred_wait()?;
        self.submitted.remove(&wait.0);
        Some(wait)
    }

    fn set_outcome_waker(&mut self, waker: std::task::Waker) {
        self.wake.bind(waker.clone());
        self.inner.set_outcome_waker(waker);
    }

    fn begin_cancel(&mut self) {
        self.cancelled = true;
        self.interrupt_probing(true);
        self.inner.begin_cancel();
    }

    fn pending_process_outcomes(&self) -> usize {
        self.probing.len() + self.inner.pending_process_outcomes()
    }

    fn pause(&mut self, force: bool) {
        if force {
            self.interrupt_probing(false);
        }
        self.inner.pause(force);
    }

    fn resume(&mut self) {
        self.inner.resume();
    }
}

impl Drop for VersionCheckedInvokeExecutor {
    fn drop(&mut self) {
        circular_runtime::Interpreter::begin_cancel(self);
    }
}

impl HarnessBinding {
    pub fn spawn(factory: AgentExecutorFactory) -> Self {
        Self {
            invoke: Some(factory),
            ..Default::default()
        }
    }

    pub(crate) fn invoke_executor(
        &self,
        execution: &ProductExecutionProfile,
    ) -> Option<Box<dyn circular_runtime::Interpreter<circular_runtime::EffectId> + Send>> {
        let factory = self.invoke.as_ref()?;
        let inner = factory(execution);
        if self.invoke_checks_version {
            return Some(inner);
        }
        let (Some(version), Some(program)) = (&self.version, &self.program) else {
            return Some(inner);
        };
        let state = execution
            .state_directory()
            .map(std::path::Path::to_path_buf)
            .or_else(|| self.state.clone())
            .or_else(|| self.session.as_ref().map(|s| s.config_directory.clone()));
        let home = self
            .home
            .clone()
            .or_else(|| self.session.as_ref().map(|s| s.home().to_path_buf()));
        Some(Box::new(VersionCheckedInvokeExecutor::new(
            inner,
            program.as_path().to_path_buf(),
            version.clone(),
            self.harness_path.clone(),
            state,
            home,
        )))
    }
}

pub type PeerAdapterFactory = std::sync::Arc<
    dyn Fn(
            &HarnessBinding,
            &circular_plan::ActorId,
            crate::diagnostics::Diagnostics,
        ) -> Box<dyn PeerAdapter + Send>
        + Send
        + Sync,
>;

pub const BUILT_IN_PEER_ADAPTER: &str = "memory";

#[derive(Clone, Default)]
pub(crate) struct AuthoringBindings {
    pub(crate) harnesses: crate::harness_adapter::HarnessRegistry,
    agents: BTreeMap<circular_runtime::AgentHarnessName, HarnessBinding>,
}

#[derive(Clone)]
pub struct ProductExecutionProfile {
    http_executor: Option<HttpExecutorProfile>,
    secret_vault: Option<std::sync::Arc<crate::SecretVault>>,
    secrets_root: Option<std::path::PathBuf>,
    process_executor: Option<ProcessExecutorProfile>,
    notify_http_timeout: Duration,
    notifier_root: Option<(std::path::PathBuf, std::path::PathBuf)>,
    notifications: BTreeMap<NotificationChannel, crate::NotificationEndpoint>,
    authoring_bindings: AuthoringBindings,
    terminals:
        BTreeMap<circular_runtime::AgentTerminalName, crate::harness_session::TerminalBinding>,
    agent_deadline: Option<Duration>,
    publication_wake: Arc<dyn Fn() + Send + Sync>,
    diagnostics: crate::diagnostics::Diagnostics,
    config_defaults: Arc<[(Box<str>, u64)]>,
    effect_retry: crate::effect_retry::RetrySchedule,
    /// This assembly's boot identity is shared by stream-start and restart records.
    boot_id: [u8; 16],
}

circular_core::closed_table! {
    /// Closed owner of one capability decision exposed by product diagnostics.
    ///
    /// The registry remains the requirement source. This enum names the component
    /// that made the allow/deny decision; clients must not infer policy from a
    /// capability spelling or an actor type.
    pub enum ProductCapabilityAuthority: i64 {
        ProductExecutionProfile = 1,
    }
}

circular_core::closed_table! {
    /// Closed shape of the registry requirement. Config bodies and paths do not
    /// cross this projection boundary.
    pub enum ProductCapabilityCondition: i64 {
        Always = 1,
        ConfigPresent = 2,
        ConfigEquals = 3,
        ConfigAbsent = 4,
    }
}

circular_core::closed_table! {
    /// Tags of [`ProductCapabilitySubject`]; exported under the data sum's name.
    pub enum ProductCapabilitySubjectArm: i64 {
        AgentHarness = 1,
    }
}

/// Exact typed subject needed by a capability decision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProductCapabilitySubject {
    AgentHarness(AgentHarnessName),
}

impl ProductCapabilitySubject {
    #[must_use]
    pub const fn arm(&self) -> ProductCapabilitySubjectArm {
        match self {
            Self::AgentHarness(_) => ProductCapabilitySubjectArm::AgentHarness,
        }
    }
}

circular_core::closed_table! {
    /// Tags of [`ProductCapabilityDecision`]; exported under the data sum's name.
    pub enum ProductCapabilityDecisionArm: i64 {
        Allowed = 1,
        Denied = 2,
    }
}

/// Product-profile result for one registry-owned requirement row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProductCapabilityDecision {
    Allowed,
    Denied { reason: String },
}

impl ProductCapabilityDecision {
    #[must_use]
    pub const fn arm(&self) -> ProductCapabilityDecisionArm {
        match self {
            Self::Allowed => ProductCapabilityDecisionArm::Allowed,
            Self::Denied { .. } => ProductCapabilityDecisionArm::Denied,
        }
    }
}

/// Actor-local inputs for one diagnostic or grant assembly. Folding and policy
/// validation are distinct: an agent/peer diagnostic must not acquire the
/// binding path's earlier capability-config rejection.
struct CapabilityInputs<'a> {
    config: &'a circular_runtime::FoldedConfig,
    validation: Result<(), circular_actors::CreateInputAdmissionError>,
}

impl<'a> CapabilityInputs<'a> {
    fn new(config: &'a circular_runtime::FoldedConfig) -> Self {
        let validation =
            circular_actors::capability_config::validate(config.actor_type(), config.value());
        Self { config, validation }
    }
}

struct CapabilityRejection {
    reason: String,
    subject: Option<ProductCapabilitySubject>,
}

impl CapabilityRejection {
    fn without_subject(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            subject: None,
        }
    }
}

/// Diagnostics are a one-way projection. Issuance consumes the typed grant,
/// never an `Allowed` flag paired with optional reconstruction data.
fn capability_diagnostic(
    result: Result<ProductCapabilityGrant, CapabilityRejection>,
) -> (ProductCapabilityDecision, Option<ProductCapabilitySubject>) {
    match result {
        Ok(grant) => {
            let subject = match grant {
                ProductCapabilityGrant::AgentHarness(grant) => grant
                    .parameters()
                    .iter()
                    .next()
                    .cloned()
                    .map(ProductCapabilitySubject::AgentHarness),
                _ => None,
            };
            (ProductCapabilityDecision::Allowed, subject)
        }
        Err(CapabilityRejection { reason, subject }) => {
            (ProductCapabilityDecision::Denied { reason }, subject)
        }
    }
}

/// One lossless `ActorSpec::requires()` row and its product decision.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductCapabilityAccess {
    pub rule_index: u64,
    pub capability: Capability,
    pub condition: ProductCapabilityCondition,
    pub decision: ProductCapabilityDecision,
    pub authority: ProductCapabilityAuthority,
    pub subject: Option<ProductCapabilitySubject>,
}

/// Access facts for one exact authored plan identity. Actors with no
/// requirements deliberately remain present with an empty `requirements`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProductActorAccess {
    pub actor: NamedActorId,
    pub requirements: Vec<ProductCapabilityAccess>,
}

pub const UNSUPPORTED_PROFILE_CAPABILITY_REASON: &str = "this daemon does not issue grants for this capability because its grant rules are not implemented";
pub const MISSING_AGENT_HARNESS_REASON: &str =
    "agent config does not declare a canonical harness name";

impl fmt::Debug for ProductExecutionProfile {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ProductExecutionProfile")
            .field("http_executor", &self.http_executor)
            .field(
                "secret_vault_entries",
                &self.secret_vault.as_ref().map_or(0, |vault| vault.len()),
            )
            .field("secrets_root", &self.secrets_root)
            .field("process_executor", &self.process_executor)
            .field("notify_http_timeout", &self.notify_http_timeout)
            .field("notification_channels", &self.notifications.len())
            .field(
                "agents",
                &self
                    .authoring_bindings
                    .agents
                    .keys()
                    .map(|name| name.as_str())
                    .collect::<Vec<_>>(),
            )
            .finish()
    }
}

/// Immutable daemon settings. Each root applies these limits to its own process queue.
#[derive(Clone, Debug)]
pub struct ProcessExecutorConfig {
    pub max_concurrent: NonZeroUsize,
    pub queue_capacity: Option<NonZeroUsize>,
    pub max_output_bytes: usize,
    pub deadline: Duration,
}

#[derive(Clone, Debug)]
struct ProcessExecutorProfile {
    slots: Arc<crate::process_slots::ProcessSlots>,
    workspace: NormalizedPath,
    state: std::path::PathBuf,
    max_output_bytes: usize,
    deadline: Duration,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct HttpExecutorProfile {
    max_body_bytes: usize,
    timeout: Duration,
}

/// HTTP response body ceiling carried over from the measured v1 executor.
pub const HTTP_MAX_BODY_BYTES: usize = 1024 * 1024;

/// HTTP request deadline carried over from the measured v1 executor.
pub const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(test)]
impl Default for ProductExecutionProfile {
    fn default() -> Self {
        Self::new()
    }
}

impl ProductExecutionProfile {
    pub(crate) fn process_slots(&self) -> Option<Arc<crate::process_slots::ProcessSlots>> {
        self.process_executor
            .as_ref()
            .map(|process| process.slots.clone())
    }

    pub(crate) fn effect_retry(&self) -> &crate::effect_retry::RetrySchedule {
        &self.effect_retry
    }

    #[must_use]
    pub fn with_effect_retry(mut self, schedule: crate::effect_retry::RetrySchedule) -> Self {
        self.effect_retry = schedule;
        self
    }

    pub fn with_config_defaults(
        mut self,
        defaults: impl IntoIterator<Item = (String, u64)>,
    ) -> Self {
        self.config_defaults = defaults
            .into_iter()
            .map(|(key, value)| (key.into_boxed_str(), value))
            .collect();
        self
    }

    pub fn config_defaults(&self) -> &[(Box<str>, u64)] {
        &self.config_defaults
    }

    pub(crate) fn set_publication_wake(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.publication_wake = wake;
    }

    pub fn publication_wake(&self) -> Arc<dyn Fn() + Send + Sync> {
        self.publication_wake.clone()
    }

    #[cfg(test)]
    pub(crate) fn set_diagnostics(&mut self, diagnostics: crate::diagnostics::Diagnostics) {
        self.diagnostics = diagnostics;
    }

    pub(crate) fn diagnostics(&self) -> crate::diagnostics::Diagnostics {
        self.diagnostics.clone()
    }

    /// Explicit test registration, shared with the daemon's reference-harness switch.
    #[must_use]
    pub fn with_memory_peer_adapter(mut self) -> Self {
        let memory =
            PeerAdapterName::try_new(BUILT_IN_PEER_ADAPTER).expect("fixed peer adapter name");
        let declaration = crate::harness_adapter::test_declaration(memory.as_str())
            .expect("test harness declaration");
        let settings = declaration
            .clause::<String>(|_| Ok(None))
            .unwrap()
            .resolve(std::path::Path::new("/"), std::path::Path::new("/"))
            .expect("test declaration settings");
        let factory = declaration
            .endpoint()
            .expect("test endpoint declaration")
            .factory(&settings, None)
            .expect("in-memory endpoint has no external settings");
        self.authoring_bindings.agents.insert(
            AgentHarnessName::try_from_normalized(memory.as_str()).expect("test harness name"),
            HarnessBinding {
                endpoint: Some(factory),
                ..Default::default()
            },
        );
        self
    }

    #[cfg(test)]
    pub fn new() -> Self {
        Self::with_diagnostics(Default::default())
    }

    /// Configure executor adapters with the assembly's diagnostic hand.
    /// Filesystem, HTTP host, process program, and notify sink authority belong to actor config.
    pub(crate) fn with_diagnostics(diagnostics: crate::diagnostics::Diagnostics) -> Self {
        Self {
            http_executor: Some(HttpExecutorProfile {
                max_body_bytes: HTTP_MAX_BODY_BYTES,
                timeout: HTTP_TIMEOUT,
            }),
            secret_vault: None,
            secrets_root: None,
            process_executor: None,
            notify_http_timeout: HTTP_TIMEOUT,
            notifier_root: None,
            notifications: BTreeMap::new(),
            authoring_bindings: AuthoringBindings::default(),
            terminals: BTreeMap::new(),
            agent_deadline: None,
            publication_wake: Arc::new(|| {}),
            diagnostics,
            config_defaults: Arc::from([]),
            effect_retry: crate::effect_retry::RetrySchedule::creator_default(),
            boot_id: {
                let mut boot_id = [0; 16];
                getrandom::fill(&mut boot_id).expect("OS entropy for this assembly's boot id");
                boot_id
            },
        }
    }

    /// The boot identity used by this assembly's stream-start and restart records.
    pub fn boot_id(&self) -> [u8; 16] {
        self.boot_id
    }

    #[must_use]
    pub(crate) fn with_boot_id(mut self, boot_id: [u8; 16]) -> Self {
        self.boot_id = boot_id;
        self
    }

    /// Configure HTTP response ceiling, timeout, and optional preloaded vault.
    #[must_use]
    pub fn with_http_fetch(
        mut self,
        _hosts: HttpHosts,
        max_body_bytes: usize,
        timeout: Duration,
        vault: Option<std::sync::Arc<crate::SecretVault>>,
    ) -> Self {
        self.http_executor = Some(HttpExecutorProfile {
            max_body_bytes,
            timeout,
        });
        self.secret_vault = vault;
        self
    }

    /// All concrete executor outcomes share the same non-recording vault boundary.
    #[must_use]
    pub fn with_secret_vault(mut self, vault: Option<std::sync::Arc<crate::SecretVault>>) -> Self {
        self.secret_vault = vault;
        self
    }

    #[must_use]
    pub fn with_secrets_root(mut self, secrets_root: std::path::PathBuf) -> Self {
        self.secrets_root = Some(secrets_root);
        self
    }

    #[must_use]
    pub fn with_notify_http_timeout(mut self, timeout: Duration) -> Self {
        self.notify_http_timeout = timeout;
        self
    }

    pub(crate) fn secret_source(&self) -> crate::webhook_ingress::SecretSource {
        if let Some(root) = &self.secrets_root {
            crate::webhook_ingress::SecretSource::SecretsRoot(root.clone())
        } else if let Some(vault) = &self.secret_vault {
            crate::webhook_ingress::SecretSource::Preloaded(Arc::clone(vault))
        } else {
            crate::webhook_ingress::SecretSource::None
        }
    }

    #[must_use]
    pub fn with_notification_endpoint(
        mut self,
        channel: NotificationChannel,
        endpoint: crate::NotificationEndpoint,
    ) -> Self {
        self.notifications.insert(channel, endpoint);
        self
    }

    #[must_use]
    pub fn with_notifier_root(
        mut self,
        workspace: &std::path::Path,
        state: &std::path::Path,
    ) -> Self {
        self.notifier_root = Some((workspace.to_path_buf(), state.to_path_buf()));
        for endpoint in self.notifications.values_mut() {
            if let crate::NotificationEndpoint::NotifierProgram { root, .. } = endpoint {
                *root = Some((workspace.to_path_buf(), state.to_path_buf()));
            }
        }
        self
    }

    #[must_use]
    pub fn with_process_executor(
        mut self,
        config: &ProcessExecutorConfig,
        workspace: NormalizedPath,
        state: std::path::PathBuf,
    ) -> Self {
        if self.notifier_root.is_none() {
            self.notifier_root = Some((workspace.as_path().to_path_buf(), state.clone()));
        }
        self.process_executor = Some(ProcessExecutorProfile {
            slots: crate::process_slots::ProcessSlots::new(
                config.max_concurrent,
                config.queue_capacity,
            ),
            workspace,
            state,
            max_output_bytes: config.max_output_bytes,
            deadline: config.deadline,
        });
        self
    }

    pub fn with_agent_executor(
        mut self,
        harness: circular_runtime::AgentHarnessName,
        factory: AgentExecutorFactory,
    ) -> Result<Self, ProductExecutionProfileError> {
        if self.authoring_bindings.agents.contains_key(&harness) {
            return Err(ProductExecutionProfileError::DuplicateAgentHarness(harness));
        }
        self.authoring_bindings
            .agents
            .insert(harness, HarnessBinding::spawn(factory));
        Ok(self)
    }

    pub fn with_agent_session(
        mut self,
        name: AgentHarnessName,
        session: crate::harness_session::SessionBinding,
    ) -> Self {
        let state = Some(session.config_directory.clone());
        let home = Some(session.home().to_path_buf());
        self.authoring_bindings.agents.insert(
            name,
            HarnessBinding {
                session: Some(session),
                state,
                home,
                ..Default::default()
            },
        );
        self
    }
    pub fn with_terminal_binding(
        mut self,
        name: circular_runtime::AgentTerminalName,
        binding: Option<crate::harness_session::TerminalBinding>,
    ) -> Self {
        if let Some(binding) = binding {
            self.terminals.insert(name, binding);
        } else {
            self.terminals.remove(&name);
        }
        self
    }
    pub(crate) fn terminal_binding(
        &self,
        name: &circular_runtime::AgentTerminalName,
    ) -> Option<crate::harness_session::TerminalBinding> {
        let mut binding = self.terminals.get(name).cloned()?;
        if let Some(state) = self.state_directory() {
            binding.set_state(state.to_path_buf());
        }
        Some(binding)
    }

    pub(crate) fn session_binding(
        &self,
        name: &AgentHarnessName,
    ) -> Option<crate::harness_session::SessionBinding> {
        self.resolved_agent_binding(name).and_then(|b| b.session)
    }

    /// The configured CLI deadline that saved harness bindings run under.
    pub fn with_agent_deadline(mut self, deadline: Duration) -> Self {
        self.agent_deadline = Some(deadline);
        self
    }

    pub fn agent_deadline(&self) -> Option<Duration> {
        self.agent_deadline
    }

    pub(crate) fn state_directory(&self) -> Option<&std::path::Path> {
        self.process_executor
            .as_ref()
            .map(|p| p.state.as_path())
            .or_else(|| {
                self.notifier_root
                    .as_ref()
                    .map(|(_, state)| state.as_path())
            })
    }

    #[must_use]
    pub fn with_agent_binding(
        mut self,
        harness: AgentHarnessName,
        binding: Option<HarnessBinding>,
    ) -> Self {
        match binding {
            Some(binding) => {
                self.authoring_bindings.agents.insert(harness, binding);
            }
            None => {
                self.authoring_bindings.agents.remove(&harness);
            }
        }
        self
    }

    pub fn bound_harnesses(&self) -> impl Iterator<Item = (&AgentHarnessName, &HarnessBinding)> {
        self.authoring_bindings
            .agents
            .iter()
            .filter(|(_, binding)| binding.program.is_some())
    }

    pub(crate) fn apply_profile_state(&self, mut binding: HarnessBinding) -> HarnessBinding {
        if let Some(state) = self.state_directory() {
            binding.state = Some(state.to_path_buf());
            if let Some(session) = &mut binding.session {
                session.set_state(state.to_path_buf());
            }
        }
        binding
    }

    pub(crate) fn resolved_agent_binding(&self, name: &AgentHarnessName) -> Option<HarnessBinding> {
        self.authoring_bindings
            .agents
            .get(name)
            .cloned()
            .map(|binding| self.apply_profile_state(binding))
    }

    pub(crate) fn authoring_bindings(&self) -> &AuthoringBindings {
        &self.authoring_bindings
    }

    pub fn admit_standing_actors(
        &self,
        plan: &AuthoredProjection,
        inlets: &BTreeMap<NamedActorId, circular_actors::ResolvedInletShapes>,
        targets: Option<(&BTreeSet<NamedActorId>, &BTreeSet<NamedActorId>)>,
        previous: impl FnOnce() -> Result<AuthoredProjection, FoldRejection>,
    ) -> Result<(), FoldRejection> {
        self.authoring_bindings()
            .admit_standing_actors(plan, inlets, targets, previous)
    }
}

impl AuthoringBindings {
    pub fn admit_standing_actors(
        &self,
        plan: &AuthoredProjection,
        inlets: &BTreeMap<NamedActorId, circular_actors::ResolvedInletShapes>,
        targets: Option<(&BTreeSet<NamedActorId>, &BTreeSet<NamedActorId>)>,
        previous: impl FnOnce() -> Result<AuthoredProjection, FoldRejection>,
    ) -> Result<(), FoldRejection> {
        let unresolved = circular_actors::ResolvedInletShapes::default();
        let admit = |actor: &NamedActorId, declaration: &ActorDecl| -> Result<(), FoldRejection> {
            let Ok(folded) = crate::activation_config::fold_config(
                *declaration.domain().actor_type(),
                declaration.domain().config(),
            ) else {
                return Ok(());
            };
            let refs: Vec<&str> = declaration
                .config_refs()
                .iter()
                .filter_map(|reference| reference.slot.segments().first().map(String::as_str))
                .collect();
            let folded =
                if folded.actor_type() != circular_plan::ActorType::Agent && !refs.is_empty() {
                    let actor_type = folded.actor_type();
                    let mut value = folded.into_value();
                    if let circular_core::Value::Object(fields) = value {
                        let mut literals = fields.into_map();
                        for slot in &refs {
                            literals.remove(*slot);
                        }
                        value = circular_core::Value::Object(literals.into());
                    }
                    circular_runtime::FoldedConfig::minted(actor_type, value)
                } else {
                    folded
                };
            if folded.actor_type() == circular_plan::ActorType::Agent
                && crate::harness_adapter::SessionAsk::edit(&folded)
                && under_template(plan, actor)
            {
                return Err(agent_config_rejection(
                    actor,
                    &folded,
                    "capabilities.Edit",
                    "an agent declared in a template cannot use config.capabilities.Edit"
                        .to_owned(),
                ));
            }
            self.admit_actor_config(
                actor,
                &folded,
                inlets.get(actor).unwrap_or(&unresolved),
                &refs,
            )
        };
        let first = match targets {
            Some((selected, _)) => admit_selected(plan, selected, &admit),
            None => admit_every(plan, &admit),
        };
        if first.is_ok() {
            return Ok(());
        }
        let previous = previous()?;
        let compared;
        let reshaped = match targets {
            Some((_, reshaped)) => reshaped,
            None => {
                let graph = crate::run_graph::flatten(&previous);
                let previous_inlets = crate::ResolvedRevisionPorts::resolve(
                    &previous,
                    graph.as_ref(),
                    crate::actor_registry::RegistryProfile::Published,
                )
                .map_err(|error| FoldRejection::Registry(Box::new(error)))?
                .inlets();
                compared = crate::kernel::share::reshaped(&previous_inlets, inlets);
                &compared
            }
        };
        let patch = diff(&previous, plan);
        let mut pending = vec![(&patch, plan)];
        while let Some((patch, after)) = pending.pop() {
            for (actor, change) in patch.actors() {
                let declaration = match change {
                    ActorChange::Added(declaration) | ActorChange::Replaced(declaration) => {
                        declaration
                    }
                    ActorChange::ConfigTransition { .. } => &after.graph().actors()[actor],
                    ActorChange::Removed | ActorChange::FlagsUpdated { .. } => continue,
                };
                admit(actor, declaration)?;
            }
            for (segment, change) in patch.scopes() {
                match change {
                    ScopeChange::Added(scope) => admit_every(scope, &admit)?,
                    ScopeChange::Changed(child) => {
                        pending.push((child, &after.graph.scopes[segment]))
                    }
                    ScopeChange::Removed => {}
                }
            }
        }
        admit_selected(plan, reshaped, &admit)
    }

    pub(crate) fn admit_actor_config(
        &self,
        actor: impl fmt::Display,
        folded: &circular_runtime::FoldedConfig,
        inlets: &circular_actors::ResolvedInletShapes,
        refs: &[&str],
    ) -> Result<(), FoldRejection> {
        if (refs.is_empty() || folded.actor_type() != circular_plan::ActorType::Agent)
            && let Err(error) =
                crate::activation_config::admit_folded_config(&actor, folded, inlets)
        {
            let slot = error
                .config_slot()
                .and_then(|path| path.segments().first()?.as_key());
            let notify_sink_from_ref = folded.actor_type() == circular_plan::ActorType::Notify
                && refs
                    .iter()
                    .any(|key| matches!(*key, "program" | "webhook_url" | "webhook_secret"));
            if refs.is_empty()
                || slot.is_some_and(|key| !refs.contains(&key))
                || (folded.actor_type() == circular_plan::ActorType::Notify
                    && slot.is_none()
                    && !notify_sink_from_ref)
            {
                return Err(error);
            }
        }
        self.admit_agent_config(&actor, folded, refs)
    }

    pub(crate) fn harness_declaration(
        &self,
        harness: &AgentHarnessName,
    ) -> Option<&crate::harness_adapter::DeclaredHarness> {
        self.harnesses.get(harness.as_str()).map(Arc::as_ref)
    }

    fn supports_spawn(&self, harness: &AgentHarnessName) -> bool {
        self.harness_declaration(harness).map_or_else(
            || {
                self.agents
                    .get(harness)
                    .is_some_and(|binding| binding.invoke.is_some() || binding.session.is_some())
            },
            crate::harness_adapter::DeclaredHarness::supports_spawn,
        )
    }

    fn admit_agent_config(
        &self,
        actor: &dyn fmt::Display,
        config: &circular_runtime::FoldedConfig,
        refs: &[&str],
    ) -> Result<(), FoldRejection> {
        if config.actor_type() != circular_plan::ActorType::Agent {
            return Ok(());
        }
        let Some(harness) = circular_actors::agent_actor::declared_harness(config) else {
            return if refs.contains(&"harness") {
                Ok(())
            } else {
                Err(agent_config_rejection(
                    actor,
                    config,
                    "harness",
                    "missing or invalid harness identifier".to_owned(),
                ))
            };
        };
        let supported = self.supports_spawn(&harness);
        if supported {
            use crate::harness_adapter::{SessionAsk, SessionRefusal, judge_declaration};
            let declared = self.harness_declaration(&harness);
            let ask = SessionAsk::for_declaration(declared, config, refs).map_err(|error| {
                let slot = circular_actors::ProductFactoryError::Agent(error.clone())
                    .detail()
                    .slot()
                    .unwrap_or("");
                agent_config_rejection(actor, config, slot, error.to_string())
            })?;
            judge_declaration(declared, &ask).map_err(|refusal| match refusal {
                SessionRefusal::Transport => FoldRejection::HarnessTransportUnsupported {
                    actor: actor.to_string(),
                },
                SessionRefusal::TransportKey(unsupported) => {
                    FoldRejection::HarnessConfigUnsupported {
                        actor: actor.to_string(),
                        unsupported,
                    }
                }
                SessionRefusal::HarnessKey(key) => {
                    agent_config_rejection(actor, config, key, refusal.to_string())
                }
            })?;
            Ok(())
        } else {
            Err(agent_config_rejection(
                actor,
                config,
                "harness",
                "harness does not support spawned turns".to_owned(),
            ))
        }
    }
}

impl ProductExecutionProfile {
    pub fn with_harness_registry(
        mut self,
        harnesses: crate::harness_adapter::HarnessRegistry,
    ) -> Self {
        self.authoring_bindings.harnesses = harnesses;
        self
    }

    pub(crate) fn peer_port(
        &self,
        _actor: &circular_plan::ActorId,
        _config: &circular_runtime::FoldedConfig,
    ) -> Result<Option<crate::kernel::peer::PeerPort>, crate::activation_detail::RegistrationFailure>
    {
        Ok(None)
    }

    pub(crate) fn agent_harness_from_config(
        folded: Result<&circular_runtime::FoldedConfig, &String>,
    ) -> Result<AgentHarnessName, String> {
        let folded = folded
            .map_err(|error| format!("cannot convert agent config to canonical form: {error}"))?;
        circular_actors::agent_actor::declared_harness(folded)
            .ok_or_else(|| MISSING_AGENT_HARNESS_REASON.to_owned())
    }

    /// Programs and network egress belong directly to the actor's declaration.
    pub(crate) fn process_range(
        &self,
        actor_type: circular_core::ActorType,
        config: &circular_core::Value,
        references: &[ConfigReference<PlanActorKey>],
    ) -> Result<(ProcessTargets, Vec<circular_runtime::EgressEntry>), RangeError> {
        let targets =
            crate::actor_process::declared_targets_folded(actor_type, config, references)?;
        crate::actor_capability::literal_range(
            &circular_actors::capability_config::path(Capability::ProcessSpawn, "egress"),
            references,
        )?;
        let egress =
            circular_actors::capability_config::egress(config).map_err(RangeError::Invalid)?;
        Ok((targets, egress))
    }

    fn declared_capability_grant(
        &self,
        actor: &NamedActorId,
        declaration: &ActorDecl,
        inputs: Result<&CapabilityInputs<'_>, &String>,
        capability: Capability,
    ) -> Result<ProductCapabilityGrant, CapabilityRejection> {
        use ProductCapabilityGrant as Grant;
        let rejected = |reason: String| {
            CapabilityRejection::without_subject(format!(
                "ConfigRejected: actor `{actor}`; config.capabilities: {reason}"
            ))
        };
        let policy = || {
            let inputs = inputs.map_err(|reason| rejected(reason.clone()))?;
            inputs
                .validation
                .as_ref()
                .map_err(|error| rejected(error.to_string()))?;
            if !crate::actor_capability::required_folded(inputs.config, capability) {
                return Err(CapabilityRejection::without_subject(
                    "authored tools do not require this capability",
                ));
            }
            Ok(inputs.config)
        };
        let references: Vec<_> = declaration
            .config_refs()
            .iter()
            .map(|reference| ConfigReference {
                slot: reference.slot.clone(),
                from: (
                    circular_runtime::product_identity::wire_named_actor(&reference.from.0),
                    reference.from.1.clone(),
                ),
            })
            .collect();
        let range_rejected = |error: RangeError| rejected(error.to_string());
        Ok(match capability {
            Capability::Edit => {
                policy()?;
                Grant::Edit(EditGrant::edit())
            }
            Capability::FsRead => Grant::FsRead(FsReadGrant::fs_read(
                crate::actor_capability::roots(policy()?.value(), capability, &references)
                    .map_err(range_rejected)?,
            )),
            Capability::FsWrite => Grant::FsWrite(FsWriteGrant::fs_write(
                crate::actor_capability::roots(policy()?.value(), capability, &references)
                    .map_err(range_rejected)?,
            )),
            Capability::HttpFetch => {
                let folded = policy()?;
                let hosts = crate::actor_http::declared_hosts_folded(
                    folded.actor_type(),
                    folded.value(),
                    &references,
                )
                .map_err(range_rejected)?;
                Grant::HttpFetch(HttpFetchGrant::http_fetch(hosts))
            }
            Capability::NetworkListen => {
                let folded = policy()?;
                let webhook = circular_actors::webhook::WebhookConfig::from_folded(folded)
                    .map_err(|error| rejected(error.to_string()))?;
                Grant::NetworkListen(circular_runtime::NetworkListenGrant::network_listen(
                    webhook.listen(),
                ))
            }
            Capability::ProcessSpawn => {
                let folded = policy()?;
                let (targets, egress) = self
                    .process_range(folded.actor_type(), folded.value(), &references)
                    .map_err(range_rejected)?;
                Grant::ProcessSpawn(WorkspaceProcessGrant::workspace_process(
                    targets,
                    crate::actor_capability::roots(
                        folded.value(),
                        Capability::FsWrite,
                        &references,
                    )
                    .unwrap_or_else(|_| circular_runtime::PathScopes::new([])),
                    egress,
                    default_process_resource_ceilings(),
                ))
            }
            Capability::UserNotify => {
                let folded = policy()?;
                let channels = match circular_actors::notify_actor::declared_sink(folded) {
                    Ok(sink) => NotificationChannels::exact([sink.channel()]),
                    Err(_) => NotificationChannels::default(),
                };
                Grant::UserNotify(UserNotifyGrant::user_notify(channels))
            }
            Capability::AgentHarness => {
                let harness = Self::agent_harness_from_config(inputs.map(|inputs| inputs.config))
                    .map_err(CapabilityRejection::without_subject)?;
                if !self.authoring_bindings.supports_spawn(&harness) {
                    return Err(CapabilityRejection {
                        reason: format!(
                            "ProductExecutionProfile has no executor for agent harness {:?}",
                            harness.as_str()
                        ),
                        subject: Some(ProductCapabilitySubject::AgentHarness(harness)),
                    });
                }
                Grant::AgentHarness(circular_runtime::AgentHarnessGrant::agent_harness([
                    harness,
                ]))
            }
            _ => {
                return Err(CapabilityRejection::without_subject(
                    UNSUPPORTED_PROFILE_CAPABILITY_REASON,
                ));
            }
        })
    }

    #[must_use]
    pub fn actor_capability_access(&self, plan: &AuthoredProjection) -> Vec<ProductActorAccess> {
        fold_projection(plan, |layer| {
            let local = layer
                .actors()
                .iter()
                .map(|(actor, declaration)| {
                    let actor_type = *declaration.domain().actor_type();
                    let config = crate::actor_capability::config(declaration);
                    let inputs = config.as_ref().map(CapabilityInputs::new);
                    let requirements = circular_actors::registration(actor_type)
                        .spec()
                        .requires()
                        .iter()
                        .enumerate()
                        .map(|(rule_index, rule)| {
                            let condition = match rule.condition() {
                                Condition::Always => ProductCapabilityCondition::Always,
                                Condition::ConfigPresent(_) => {
                                    ProductCapabilityCondition::ConfigPresent
                                }
                                Condition::ConfigEquals { .. } => {
                                    ProductCapabilityCondition::ConfigEquals
                                }
                                Condition::ConfigAbsent(_) => {
                                    ProductCapabilityCondition::ConfigAbsent
                                }
                            };
                            let (decision, subject) = if inputs.as_ref().is_ok_and(|inputs| {
                                !crate::actor_capability::condition_holds(
                                    rule.condition(),
                                    inputs.config.value(),
                                )
                            }) {
                                (
                                    ProductCapabilityDecision::Denied {
                                        reason: "actor config does not require this capability"
                                            .to_owned(),
                                    },
                                    None,
                                )
                            } else {
                                capability_diagnostic(self.declared_capability_grant(
                                    actor,
                                    declaration,
                                    inputs.as_ref().map_err(|error| *error),
                                    rule.capability(),
                                ))
                            };
                            let authority = ProductCapabilityAuthority::ProductExecutionProfile;
                            ProductCapabilityAccess {
                                rule_index: u64::try_from(rule_index)
                                    .expect("registry requirement count fits u64"),
                                capability: rule.capability(),
                                condition,
                                decision,
                                authority,
                                subject,
                            }
                        })
                        .collect();
                    ProductActorAccess {
                        actor: actor.clone(),
                        requirements,
                    }
                })
                .collect::<Vec<_>>();
            let mut actors = layer
                .into_scopes()
                .into_values()
                .flatten()
                .collect::<Vec<_>>();
            actors.extend(local);
            actors.sort_by(|left, right| left.actor.cmp(&right.actor));
            actors
        })
    }

    pub(crate) fn effect_registry(
        &self,
        filesystem: &(
            circular_runtime::FsReadGrant,
            circular_runtime::FsWriteGrant,
        ),
        egress: &[circular_runtime::EgressEntry],
        harness: Option<&AgentHarnessName>,
        worker: Option<crate::kernel::worker::Mailbox>,
        notify_sink: Option<&circular_actors::notify_actor::NotifySink>,
        uses: impl Fn(circular_runtime::EffectCtor) -> bool,
    ) -> Result<DirectEffectExecutorRegistry, ProductExecutionProfileError> {
        use circular_runtime::EffectCtor;
        let mut registry = if uses(EffectCtor::FileRead) || uses(EffectCtor::FileWrite) {
            DirectEffectExecutorRegistry::live_filesystem(&filesystem.0, &filesystem.1)
                .map_err(ProductExecutionProfileError::Executor)?
        } else {
            DirectEffectExecutorRegistry::new()
        };
        let secrets = self.secret_source();
        registry.bind_secret_source(secrets.clone());
        if uses(EffectCtor::Http)
            && let Some(http) = &self.http_executor
        {
            registry
                .register_http_with_secrets(http.max_body_bytes, http.timeout, secrets.clone())
                .map_err(ProductExecutionProfileError::Executor)?;
        }
        if uses(EffectCtor::Spawn)
            && let Some(process) = &self.process_executor
        {
            registry.with_process_leases();
            registry
                .register_process_with_worker(
                    process.workspace.clone(),
                    &process.state,
                    &filesystem.1,
                    egress,
                    process.max_output_bytes,
                    process.deadline,
                    worker,
                )
                .map_err(ProductExecutionProfileError::Executor)?;
        }
        if uses(EffectCtor::Notify) {
            let mut endpoints = self.notifications.clone();
            if let Some(sink) = notify_sink {
                let channel = sink.channel();
                let endpoint = match sink {
                    circular_actors::notify_actor::NotifySink::Program(program) => {
                        let deadline = self
                            .process_executor
                            .as_ref()
                            .map_or(Duration::from_secs(1800), |process| process.deadline);
                        crate::NotificationEndpoint::NotifierProgram {
                            program: program.as_path().to_string_lossy().into_owned().into(),
                            deadline,
                            root: self.notifier_root.clone(),
                        }
                    }
                    circular_actors::notify_actor::NotifySink::WebhookUrl(url) => {
                        crate::NotificationEndpoint::SlackIncomingWebhookUrl {
                            url: url.clone(),
                            timeout: self.notify_http_timeout,
                        }
                    }
                    circular_actors::notify_actor::NotifySink::WebhookSecret(resource) => {
                        crate::NotificationEndpoint::SlackIncomingWebhook {
                            secrets: secrets.clone(),
                            resource: resource.clone(),
                            timeout: self.notify_http_timeout,
                        }
                    }
                };
                endpoints.insert(channel, endpoint);
            }
            let grant = UserNotifyGrant::user_notify(NotificationChannels::exact(
                endpoints.keys().cloned(),
            ));
            registry
                .register_notifications(&grant, endpoints)
                .map_err(ProductExecutionProfileError::Executor)?;
        }
        if uses(EffectCtor::AgentInvoke)
            && let Some(harness) = harness
            && let Some(interpreter) = self
                .resolved_agent_binding(harness)
                .and_then(|binding| binding.invoke_executor(self))
        {
            registry
                .register_boxed(
                    [crate::DirectExecutorSelector::AgentHarness(harness.clone())],
                    interpreter,
                )
                .map_err(ProductExecutionProfileError::Executor)?;
        }
        Ok(registry)
    }

    pub(crate) fn capability_grants_for<'a>(
        &self,
        actors: impl IntoIterator<Item = (&'a NamedActorId, &'a ActorDecl)>,
    ) -> ProductGrantCatalog {
        let mut grants = ProductGrantCatalog::new();
        for (actor, declaration) in actors {
            let config = crate::actor_capability::config(declaration);
            let Ok(inputs) = admitted_capability_config(actor, config.as_ref()) else {
                continue;
            };
            for rule in crate::actor_capability::required_rules(
                inputs.config.actor_type(),
                inputs.config.value(),
            ) {
                if let Ok(grant) = self.declared_capability_grant(
                    actor,
                    declaration,
                    Ok(&inputs),
                    rule.capability(),
                ) {
                    grants = grant.insert(grants, actor.clone());
                    if rule.capability() == Capability::HttpFetch {
                        let names =
                            circular_actors::request_actor::declared_secret_names(inputs.config)
                                .collect();
                        grants = grants.with_http_secrets(actor.clone(), names);
                    }
                }
            }
        }
        grants
    }
}

fn admitted_capability_config<'a>(
    actor: &NamedActorId,
    config: Result<&'a circular_runtime::FoldedConfig, &String>,
) -> Result<CapabilityInputs<'a>, crate::activation_detail::RegistrationFailure> {
    use crate::activation_detail::{RegistrationFailure, activation};
    let inputs = config
        .map(CapabilityInputs::new)
        .map_err(|reason| RegistrationFailure::new(activation::CONFIG_FOLD, reason.clone()))?;
    if let Err(error) = &inputs.validation {
        return Err(RegistrationFailure::new(
            activation::CAPABILITIES_ADMISSION,
            error.rejection_message(actor.name().as_str(), inputs.config.value()),
        ));
    }
    Ok(inputs)
}

pub(crate) fn refused_capability_config(
    actor: &NamedActorId,
    config: &circular_runtime::FoldedConfig,
) -> Option<crate::activation_detail::RegistrationFailure> {
    admitted_capability_config(actor, Ok(config)).err()
}

pub(crate) const fn default_process_resource_ceilings() -> ResourceCeilings {
    ResourceCeilings::new(
        Ceiling::AtMost(CpuTime::from_millis(30_000)),
        Ceiling::AtMost(MemoryBytes::from_bytes(512 * 1024 * 1024)),
        Ceiling::AtMost(ProcessCount::new(8)),
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ProductExecutionProfileError {
    Executor(DirectExecutorRegistrationError),
    DuplicateAgentHarness(circular_runtime::AgentHarnessName),
    AgentConfigRejected { actor: NamedActorId, reason: String },
}

impl fmt::Display for ProductExecutionProfileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateAgentHarness(harness) => write!(
                formatter,
                "executor for agent harness {:?} is already registered",
                harness.as_str()
            ),
            Self::AgentConfigRejected { reason, .. } => formatter.write_str(reason),
            Self::Executor(error) => write!(formatter, "effect executor: {error}"),
        }
    }
}

impl std::error::Error for ProductExecutionProfileError {}

pub(crate) fn standing_targets(
    delta: &crate::authoring_assembly::tables::Delta,
    chosen: &crate::kernel::share::TargetSet,
    reshaped: &BTreeSet<NamedActorId>,
    declarations: &crate::RevisionDeclarations,
) -> BTreeSet<NamedActorId> {
    let (graph, standing, _) = declarations.parts();
    let mut selected = chosen.actors.clone();
    selected.extend(reshaped.iter().cloned());
    selected.extend(delta.actors().rows().iter().filter_map(|(key, _)| {
        circular_runtime::product_identity::named_actor_from_wire(key).ok()
    }));
    selected.retain(|actor| standing.contains(actor));
    let mut swept = chosen.swept.clone();
    swept.extend(chosen.actors.iter().filter_map(|actor| {
        graph
            .admitted_template(actor)
            .map(|template| template.declared())
    }));
    for scope in swept {
        selected.extend(standing.actors_under(&scope).cloned());
    }
    selected
}

fn admit_selected(
    plan: &AuthoredProjection,
    selected: &BTreeSet<NamedActorId>,
    admit: &dyn Fn(&NamedActorId, &ActorDecl) -> Result<(), FoldRejection>,
) -> Result<(), FoldRejection> {
    fn layer(
        plan: &AuthoredProjection,
        depth: usize,
        actors: &[&NamedActorId],
        admit: &dyn Fn(&NamedActorId, &ActorDecl) -> Result<(), FoldRejection>,
    ) -> Result<(), FoldRejection> {
        let (own, nested) =
            actors.split_at(actors.partition_point(|actor| actor.scope().depth() == depth));

        let mut children = Ok(());
        for group in
            nested.chunk_by(|a, b| a.scope().segments()[depth] == b.scope().segments()[depth])
        {
            if let circular_plan::ScopeSeg::Child(name) = &group[0].scope().segments()[depth]
                && let Some(child) = plan
                    .graph
                    .scopes
                    .get(&circular_plan::DeclaredScopeSeg::child(name.clone()))
            {
                children = children.and(layer(child, depth + 1, group, admit));
            }
        }
        let declarations = own
            .iter()
            .filter_map(|&actor| plan.graph().actors().get(actor).map(|decl| (actor, decl)));
        admit_layer(declarations, children, admit)
    }
    layer(plan, 0, &selected.iter().collect::<Vec<_>>(), admit)
}

fn admit_every(
    plan: &AuthoredProjection,
    admit: &dyn Fn(&NamedActorId, &ActorDecl) -> Result<(), FoldRejection>,
) -> Result<(), FoldRejection> {
    fold_projection::<Result<(), FoldRejection>>(plan, |layer| {
        let actors = layer.actors();
        admit_layer(
            actors.iter(),
            layer.into_scopes().into_values().collect(),
            admit,
        )
    })
}

fn admit_layer<'a>(
    mut actors: impl Iterator<Item = (&'a NamedActorId, &'a ActorDecl)>,
    children: Result<(), FoldRejection>,
    admit: &dyn Fn(&NamedActorId, &ActorDecl) -> Result<(), FoldRejection>,
) -> Result<(), FoldRejection> {
    actors
        .try_for_each(|(actor, declaration)| admit(actor, declaration))
        .and(children)
}

fn under_template(plan: &AuthoredProjection, actor: &NamedActorId) -> bool {
    let mut layer = plan;
    let mut at = circular_plan::ScopeId::root();
    for segment in actor.scope().segments() {
        let circular_plan::ScopeSeg::Child(name) = segment else {
            return false;
        };
        let container = NamedActorId::new(at.clone(), name.clone());
        if layer
            .graph()
            .actors()
            .get(&container)
            .is_some_and(|declaration| {
                declaration
                    .domain()
                    .config()
                    .to_wire_value()
                    .is_ok_and(|config| {
                        crate::authoring_assembly::fold::binds_template(
                            *declaration.domain().actor_type(),
                            &config,
                        )
                    })
            })
        {
            return true;
        }
        let Some(child) = layer
            .graph
            .scopes
            .get(&circular_plan::DeclaredScopeSeg::child(name.clone()))
        else {
            return false;
        };
        let Ok(next) = at.append_segment(segment.clone()) else {
            return false;
        };
        at = next;
        layer = child;
    }
    false
}

fn agent_config_rejection(
    actor: &dyn fmt::Display,
    config: &circular_runtime::FoldedConfig,
    slot: &str,
    detail: String,
) -> FoldRejection {
    let slot = slot
        .split('.')
        .filter(|part| !part.is_empty())
        .fold(circular_actors::ConfigPath::root(), |path, part| {
            path.join_key(part)
        });
    FoldRejection::Registry(Box::new(
        crate::actor_registry::PlanRegistryError::ConfigFold {
            actor_type: circular_plan::ActorType::Agent,
            detail: circular_actors::config::slot_rejection(actor, &slot, config.value(), detail),
            admission: None,
            slot: Some(slot),
        },
    ))
}
