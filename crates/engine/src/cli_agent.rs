
use crate::harness_boundary::{
    BoundaryDeclaration, EgressWindow, TurnBoundary, WINDOW_ENVIRONMENT, bounded_command, node_temp,
};
use crate::harness_event::{HarnessBoundaryKind, boundary_denied};
use circular_plan::{ActorId, LocalKey};
use circular_runtime::{
    AgentHarnessName, AgentPayload, AgentProgressRecord, AgentSessionId, AgentStepNext,
    AgentStepRequest, AgentStepResult, Effect, EffectFailure, EffectOutcome, Interpreter,
    InterpreterFault, OutcomePayload, SubmitError,
};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Weak};
use std::time::Duration;

const STDERR_DETAIL_LIMIT_BYTES: usize = 8 * 1024;

const NODE_FOLDER_NAME_LIMIT_BYTES: usize = 255;

pub(crate) const HARNESS_CHILD_ENVIRONMENT: [&str; 4] = ["HOME", "PATH", "USER", "LOGNAME"];

/// Each binding receives its root's latest settings message when assembling a child.
pub(crate) type HarnessPath = tokio::sync::watch::Receiver<Option<String>>;

pub(crate) fn harness_child_environment(
    command: &mut std::process::Command,
    remove: &[String],
    harness_path: Option<&HarnessPath>,
) {
    crate::direct_effect::inherit_child_environment(command, &HARNESS_CHILD_ENVIRONMENT);
    for name in remove {
        command.env_remove(name);
    }
    if let Some(path) = harness_path
        && let Some(path) = path.borrow().as_deref()
    {
        command.env("PATH", path);
    }
}

/// The capture limit of one harness child's stream: a turn's stdout and a login check's two
/// streams.
pub(crate) const HARNESS_OUTPUT_LIMIT_BYTES: usize = 1024 * 1024;

pub(crate) fn executor_owns_environment(name: &str) -> bool {
    HARNESS_CHILD_ENVIRONMENT.contains(&name)
        || WINDOW_ENVIRONMENT.contains(&name)
        || name == "TMPDIR"
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum EnvValue {
    NodeTemp,
    SocketFolder,
    Literal(String),
}
const STDERR_TRUNCATED_PREFIX: &str = "[showing only the end of stderr]\n";
const PROVIDER_OUTPUT_TRUNCATED_PREFIX: &str = "[showing only the end of provider output]\n";

pub struct CliInvocation {
    pub args: Vec<String>,
    pub stdin: Option<Vec<u8>>,
}

pub struct CliTurn {
    pub output: String,
    pub session: Option<String>,
}

pub trait CliHarnessAdapter: Send + Sync {
    fn name(&self) -> &str;

    fn invocation(&self, session: Option<&str>, prompt: &str) -> CliInvocation;

    fn parse(&self, stdout: &[u8]) -> Result<CliTurn, EffectFailure>;

    fn failure_detail(&self, stdout: &[u8]) -> Option<String> {
        provider_output_detail(stdout)
    }

    fn env_remove(&self) -> &[String] {
        &[]
    }

    fn env_set(&self) -> &[(String, EnvValue)] {
        &[]
    }

    fn boundary(&self) -> &BoundaryDeclaration {
        static EMPTY: BoundaryDeclaration = BoundaryDeclaration::EMPTY;
        &EMPTY
    }
}

fn invalid() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::InvalidInput)
}

#[must_use]
pub fn adapter_for(name: &str) -> Option<&'static dyn CliHarnessAdapter> {
    crate::harness_adapter::declared_adapters()
        .find(|adapter| adapter.name() == name)
        .map(|adapter| adapter as &'static dyn CliHarnessAdapter)
}

#[derive(Clone)]
pub struct CliHarnessSpec {
    pub(crate) harness_path: Option<HarnessPath>,
    pub(crate) version: Option<crate::harness_adapter::VersionDeclaration>,
    adapter: Arc<dyn CliHarnessAdapter>,
    pub(crate) home: PathBuf,
    settings: Option<crate::harness_adapter::HarnessSettings>,
    program: PathBuf,
    pub(crate) state: PathBuf,
    workspace: PathBuf,
    max_output_bytes: usize,
    deadline: Duration,
}

impl CliHarnessSpec {
    #[must_use]
    pub fn for_harness(
        name: &str,
        program: PathBuf,
        state: PathBuf,
        workspace: PathBuf,
        deadline: Duration,
    ) -> Option<Self> {
        let declared = crate::harness_adapter::declaration(name)?;
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let settings = declared
            .clause::<String>(|_| Ok(None))
            .ok()?
            .resolve(&home, &state)
            .ok()?;
        Self::for_declaration(
            declared, program, state, workspace, deadline, home, settings,
        )
    }

    pub(crate) fn for_declaration(
        declared: &crate::harness_adapter::DeclaredHarness,
        program: PathBuf,
        state: PathBuf,
        workspace: PathBuf,
        deadline: Duration,
        home: PathBuf,
        settings: crate::harness_adapter::HarnessSettings,
    ) -> Option<Self> {
        if !program.is_absolute() || !state.is_absolute() || !home.is_absolute() {
            return None;
        }
        Some(Self {
            harness_path: None,
            version: declared.version().cloned(),
            home,
            settings: Some(settings),
            adapter: declared.invoke.as_ref()?.clone(),
            program,
            state,
            workspace,
            max_output_bytes: HARNESS_OUTPUT_LIMIT_BYTES,
            deadline,
        })
    }

    pub fn set_state(&mut self, state: PathBuf) {
        if let Some(settings) = &mut self.settings {
            settings.rebase_state(&state);
        }
        self.state = state;
    }
}

pub(crate) fn metadata_is_executable(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = true;
    metadata.is_file() && executable
}

#[must_use]
pub fn program_is_executable(program: &std::path::Path) -> bool {
    std::fs::metadata(program).is_ok_and(|metadata| metadata_is_executable(&metadata))
}

fn node_folder_name(owner: &ActorId) -> Option<String> {
    fn encode(text: &str, out: &mut String) {
        for c in text.chars() {
            let kept = c.is_ascii_lowercase()
                || c.is_ascii_digit()
                || matches!(c, '_' | '-')
                || matches!(c, '\u{AC00}'..='\u{d7a3}' | '\u{3400}'..='\u{4DBF}'
                    | '\u{4E00}'..='\u{9FFF}' | '\u{3041}'..='\u{3096}' | '\u{30A1}'..='\u{30FA}');
            if kept {
                out.push(c);
            } else {
                for byte in c.encode_utf8(&mut [0; 4]).bytes() {
                    out.push_str(&format!("%{byte:02X}"));
                }
            }
        }
    }
    let ActorId::Scoped { scope, local } = owner else {
        return None;
    };
    let mut name = String::new();
    if scope.depth() > 0 {
        encode(&scope.to_string(), &mut name);
        name.push('.');
    }
    match local {
        LocalKey::Named(local) => encode(local.as_str(), &mut name),
        LocalKey::Ephemeral(uuid) => {
            name.push('~');
            for byte in uuid.as_bytes() {
                name.push_str(&format!("{byte:02x}"));
            }
        }
    }
    Some(name)
}

pub(crate) fn node_folders(workspace: &std::path::Path) -> PathBuf {
    workspace.join("agents")
}

pub(crate) fn node_folder(
    workspace: &std::path::Path,
    state: &std::path::Path,
    owner: &ActorId,
) -> Result<PathBuf, EffectFailure> {
    let name = node_folder_name(owner).ok_or(EffectFailure::ParameterDenied {
        capability: circular_runtime::Capability::AgentHarness,
    })?;
    if name.len() > NODE_FOLDER_NAME_LIMIT_BYTES {
        return Err(invalid());
    }
    let folder = node_folders(workspace).join(name);
    #[cfg(unix)]
    {
        crate::harness_boundary::ensure_directory_0700(state, &folder).map_err(|error| {
            EffectFailure::InterpreterFault(InterpreterFault::from(error.kind()))
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        std::fs::DirBuilder::new()
            .recursive(true)
            .create(&folder)
            .map_err(|error| {
                EffectFailure::InterpreterFault(InterpreterFault::from(error.kind()))
            })?;
    }
    Ok(folder)
}

fn stderr_detail(stderr: &[u8], capture_truncated: bool) -> String {
    let decoded = String::from_utf8_lossy(stderr);
    if !capture_truncated && decoded.len() <= STDERR_DETAIL_LIMIT_BYTES {
        return decoded.into_owned();
    }

    let tail_bytes = STDERR_DETAIL_LIMIT_BYTES - STDERR_TRUNCATED_PREFIX.len();
    let mut start = decoded.len().saturating_sub(tail_bytes);
    while !decoded.is_char_boundary(start) {
        start += 1;
    }
    let mut detail = String::with_capacity(STDERR_DETAIL_LIMIT_BYTES);
    detail.push_str(STDERR_TRUNCATED_PREFIX);
    detail.push_str(&decoded[start..]);
    detail
}

pub(crate) fn bounded_provider_detail(detail: &str) -> String {
    if detail.len() <= STDERR_DETAIL_LIMIT_BYTES {
        return detail.to_owned();
    }

    let tail_bytes = STDERR_DETAIL_LIMIT_BYTES - PROVIDER_OUTPUT_TRUNCATED_PREFIX.len();
    let mut start = detail.len().saturating_sub(tail_bytes);
    while !detail.is_char_boundary(start) {
        start += 1;
    }
    let mut bounded = String::with_capacity(STDERR_DETAIL_LIMIT_BYTES);
    bounded.push_str(PROVIDER_OUTPUT_TRUNCATED_PREFIX);
    bounded.push_str(&detail[start..]);
    bounded
}

pub(crate) fn provider_output_detail(stdout: &[u8]) -> Option<String> {
    let decoded = String::from_utf8_lossy(stdout);
    (!decoded.is_empty()).then(|| bounded_provider_detail(&decoded))
}

fn exit_failure_detail(
    adapter: &dyn CliHarnessAdapter,
    stdout: &[u8],
    stderr: &[u8],
    stderr_truncated: bool,
) -> Option<String> {
    let provider = adapter.failure_detail(stdout);
    let stderr = (!stderr.is_empty()).then(|| stderr_detail(stderr, stderr_truncated));
    match (provider, stderr) {
        (Some(provider), Some(stderr)) => Some(format!("{provider}\n{stderr}")),
        (provider, stderr) => provider.or(stderr),
    }
}

type TurnSettlement = (
    Result<OutcomePayload, EffectFailure>,
    Vec<AgentProgressRecord>,
    Option<String>,
    Option<bool>,
);

fn run_turn(
    spec: &CliHarnessSpec,
    owner: &ActorId,
    harness: &AgentHarnessName,
    session: Option<&AgentSessionId>,
    request: &AgentStepRequest,
    cancellation: &crate::direct_effect::SubprocessCancellation,
) -> TurnSettlement {
    if cancellation.is_cancelled() {
        return (
            Err(EffectFailure::InterpreterFault(
                InterpreterFault::Interrupted,
            )),
            Vec::new(),
            None,
            None,
        );
    }
    let mut attempted = false;
    let mut window = None;
    let driven = (|| {
        let bare = |failure| (failure, None);
        let AgentStepRequest::UserTurn(payload) = request else {
            return Err(bare(invalid()));
        };
        let prompt = std::str::from_utf8(payload.as_bytes()).map_err(|_| bare(invalid()))?;
        let session = session
            .map(|session| {
                std::str::from_utf8(session.opaque())
                    .map(str::to_owned)
                    .map_err(|_| bare(invalid()))
            })
            .transpose()?;
        let CliInvocation { args, stdin } = spec.adapter.invocation(session.as_deref(), prompt);
        let folder = node_folder(&spec.workspace, &spec.state, owner).map_err(bare)?;
        let temp = node_temp(&folder, &spec.state).map_err(bare)?;
        let bound_boundary;
        let declared = if let Some(settings) = &spec.settings {
            settings.create_environment_homes().map_err(|error| {
                if error.kind() == std::io::ErrorKind::InvalidInput {
                    (invalid(), Some(error.to_string()))
                } else {
                    bare(EffectFailure::InterpreterFault(error.kind().into()))
                }
            })?;
            bound_boundary = spec
                .adapter
                .boundary()
                .substitute_settings(settings)
                .map_err(|detail| (invalid(), Some(detail)))?;
            &bound_boundary
        } else {
            spec.adapter.boundary()
        };
        let boundary = TurnBoundary::draw(
            declared,
            crate::harness_adapter::host_secrets(),
            &folder,
            &spec.state,
            &spec.home,
        )
        .map_err(bare)?;
        let opened = EgressWindow::open(&declared.egress).map_err(|error| {
            bare(EffectFailure::InterpreterFault(InterpreterFault::from(
                error.kind(),
            )))
        })?;
        let proxy = format!("http://127.0.0.1:{}", opened.port());
        let profile = boundary.profile(opened.port());
        window = Some(opened);

        let mut command = bounded_command(
            &spec.program,
            &args,
            || Ok(profile),
            circular_runtime::Capability::AgentHarness,
        )
        .map_err(|(failure, detail)| (failure, Some(detail)))?;
        command.current_dir(&folder).env("TMPDIR", &temp);
        harness_child_environment(
            &mut command,
            spec.adapter.env_remove(),
            spec.harness_path.as_ref(),
        );
        if !spec.adapter.env_remove().iter().any(|name| name == "HOME") {
            command.env("HOME", &spec.home);
        }
        for (name, value) in spec.adapter.env_set() {
            match value {
                EnvValue::NodeTemp => command.env(name, &temp),
                EnvValue::SocketFolder => &mut command,
                EnvValue::Literal(value) => command.env(name, value),
            };
        }
        if let Some(settings) = &spec.settings {
            settings.apply_environment(&mut command);
        }
        for name in WINDOW_ENVIRONMENT {
            command.env(name, &proxy);
        }
        crate::direct_effect::drive_cancellable_subprocess(
            &mut command,
            stdin.as_deref(),
            spec.max_output_bytes,
            Some(spec.deadline),
            true,
            cancellation,
            &mut attempted,
        )
        .map_err(bare)
    })();
    let progress = window
        .as_mut()
        .map(EgressWindow::close)
        .unwrap_or_default()
        .iter()
        .map(|denial| boundary_denied(HarnessBoundaryKind::Egress, &denial.at, denial.count))
        .collect::<Vec<_>>();
    let driven = match driven {
        Ok(driven) => driven,
        Err((failure, detail)) => {
            return (Err(failure), progress, detail, attempted.then_some(false));
        }
    };
    if !driven.status.success() {
        return (
            Err(if driven.status.code().is_some() {
                EffectFailure::HarnessRefused
            } else {
                EffectFailure::TransportTerminal
            }),
            progress,
            exit_failure_detail(
                spec.adapter.as_ref(),
                &driven.stdout,
                &driven.stderr,
                driven.stderr_truncated,
            ),
            Some(false),
        );
    }

    if driven.stdout_truncated {
        return (
            Err(invalid()),
            progress,
            Some("Standard output exceeded the capture limit.".into()),
            Some(false),
        );
    }

    let result = (|| {
        let turn = spec.adapter.parse(&driven.stdout)?;
        if turn.output.trim().is_empty() {
            return Err(invalid());
        }
        let provider_session = turn.session.is_some();
        let session = AgentSessionId::new(
            harness.clone(),
            turn.session.map_or_else(
                || b"cli-session".to_vec(),
                String::into_bytes,
            ),
        );
        let result = AgentStepResult::try_new(
            harness,
            session,
            progress.clone(),
            AgentStepNext::Final {
                output: AgentPayload::new(turn.output.into_bytes()),
                metadata: AgentPayload::default(),
            },
        )
        .map(OutcomePayload::AgentStepResult)
        .map_err(|_| invalid());
        Ok((result?, provider_session))
    })();
    match result {
        Ok((result, provider_session)) => (Ok(result), Vec::new(), None, Some(provider_session)),
        Err(failure) => (
            Err(failure),
            progress,
            spec.adapter.failure_detail(&driven.stdout),
            Some(false),
        ),
    }
}

pub struct CliAgentExecutor {
    outcome_wake: crate::direct_effect::OutcomeWake,
    spec: Arc<CliHarnessSpec>,
    submitted: BTreeSet<circular_runtime::EffectId>,
    pending: BTreeSet<circular_runtime::EffectId>,
    deferred_waits: Arc<
        std::sync::Mutex<
            std::collections::VecDeque<(
                circular_runtime::EffectId,
                SubmitError<circular_runtime::EffectId>,
            )>,
        >,
    >,
    results: Receiver<(EffectOutcome<circular_runtime::EffectId>, Option<String>)>,
    sender: Sender<(EffectOutcome<circular_runtime::EffectId>, Option<String>)>,
    contact_witness: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    cancellation: crate::direct_effect::SubprocessCancellation,
    calls: Vec<Weak<crate::direct_effect::SubprocessCancellation>>,
    workers: Vec<crate::direct_effect::EffectWorker<circular_runtime::EffectId>>,
}

impl CliAgentExecutor {
    #[must_use]
    pub fn new(spec: CliHarnessSpec) -> Self {
        let (sender, results) = channel();
        Self {
            outcome_wake: crate::direct_effect::OutcomeWake::default(),
            spec: Arc::new(spec),
            submitted: BTreeSet::new(),
            pending: BTreeSet::new(),
            deferred_waits: Arc::new(std::sync::Mutex::new(std::collections::VecDeque::new())),
            results,
            sender,
            contact_witness: None,
            cancellation: Default::default(),
            calls: Vec::new(),
            workers: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_contact_witness(mut self, witness: impl Fn(bool) + Send + Sync + 'static) -> Self {
        self.contact_witness = Some(Arc::new(witness));
        self
    }

    fn reap_finished_workers(&mut self) {
        let lost = crate::direct_effect::reap_effect_workers(&mut self.workers);
        self.settle_lost_workers(lost);
    }

    fn cancel_and_join(&mut self) {
        self.begin_cancel();
        let mut lost = Vec::new();
        for worker in self.workers.drain(..) {
            if let Some(fact) = worker.reap() {
                lost.push(fact);
            }
        }
        self.settle_lost_workers(lost);
    }

    fn cancel_calls(&mut self) {
        for call in self.calls.drain(..).filter_map(|call| call.upgrade()) {
            call.cancel();
        }
    }

    fn settle_lost_workers(&mut self, lost: Vec<(circular_runtime::EffectId, String)>) {
        for (correlation, detail) in lost {
            let _ = self.sender.send((
                EffectOutcome::new(
                    correlation,
                    Err(EffectFailure::InterpreterFault(InterpreterFault::Other)),
                ),
                Some(detail),
            ));
            self.outcome_wake.notify();
        }
    }
}

impl Drop for CliAgentExecutor {
    fn drop(&mut self) {
        self.cancel_and_join();
    }
}

impl Interpreter<circular_runtime::EffectId> for CliAgentExecutor {
    fn set_outcome_waker(&mut self, waker: std::task::Waker) {
        self.outcome_wake.bind(waker);
    }

    fn submit(
        &mut self,
        correlation: circular_runtime::EffectId,
        effect: &Effect,
    ) -> Result<(), SubmitError<circular_runtime::EffectId>> {
        self.reap_finished_workers();
        if !self.spec.program.is_absolute() {
            return Err(SubmitError::ProgramNotExecutable);
        }
        if self.spec.version.is_some()
            && (!self.spec.state.is_absolute() || !self.spec.home.is_absolute())
        {
            return Err(SubmitError::HarnessVersionUnsupported);
        }
        let harness_path = self
            .spec
            .harness_path
            .as_ref()
            .and_then(|rx| rx.borrow().clone());
        let probe_in_worker = self.spec.version.is_some();
        if !self.submitted.insert(correlation.clone()) {
            return Err(SubmitError::DuplicateEffectId(correlation));
        }
        self.pending.insert(correlation.clone());
        let Effect::AgentInvoke { invoke, .. } = effect else {
            let _ = self.sender.send((
                EffectOutcome::new(
                    correlation,
                    Err(EffectFailure::InterpreterFault(InterpreterFault::Other)),
                ),
                None,
            ));
            return Ok(());
        };
        if self.cancellation.is_cancelled() {
            let _ = self.sender.send((
                EffectOutcome::new(
                    correlation,
                    Err(EffectFailure::InterpreterFault(
                        InterpreterFault::Interrupted,
                    )),
                ),
                None,
            ));
            return Ok(());
        }
        let spec = Arc::clone(&self.spec);
        let check_spec = Arc::clone(&self.spec);
        let owner = correlation.actor().clone();
        let harness = invoke.harness().clone();
        let session = invoke.session().cloned();
        let request = invoke.request().clone();
        let contact_witness = self.contact_witness.clone();
        let call_cancellation = Arc::new(crate::direct_effect::SubprocessCancellation::default());
        self.calls.retain(|call| call.strong_count() != 0);
        self.calls.push(Arc::downgrade(&call_cancellation));
        let probe_cancellation = Arc::clone(&call_cancellation);
        let failed = correlation.clone();
        match crate::direct_effect::spawn_effect_worker_checked(
            None,
            correlation,
            self.sender.clone(),
            Arc::clone(&self.deferred_waits),
            self.outcome_wake.clone(),
            move || {
                if probe_cancellation.is_cancelled() {
                    return Ok(None);
                }
                if !program_is_executable(&check_spec.program) {
                    return Ok((!probe_cancellation.is_cancelled())
                        .then_some(SubmitError::ProgramNotExecutable));
                }
                if probe_in_worker
                    && !probe_cancellation.is_cancelled()
                    && let Some(version) = &check_spec.version
                {
                    let unsupported = version.try_is_unsupported_cancellable(
                        &check_spec.program,
                        harness_path.as_deref(),
                        &check_spec.state,
                        &check_spec.home,
                        &probe_cancellation,
                    )?;
                    if unsupported && !probe_cancellation.is_cancelled() {
                        return Ok(Some(SubmitError::HarnessVersionUnsupported));
                    }
                }
                Ok(None)
            },
            move || {
                let (result, failure_progress, detail, provider_session) = run_turn(
                    &spec,
                    &owner,
                    &harness,
                    session.as_ref(),
                    &request,
                    &call_cancellation,
                );
                if let (Some(witness), Some(provider_session)) = (contact_witness, provider_session)
                {
                    witness(provider_session);
                }
                (result, failure_progress, detail)
            },
        ) {
            Ok(worker) => self.workers.push(worker),
            Err(_) => {
                let _ = self.sender.send((
                    EffectOutcome::new(
                        failed,
                        Err(EffectFailure::InterpreterFault(
                            InterpreterFault::ResourceExhausted,
                        )),
                    ),
                    None,
                ));
                self.outcome_wake.notify();
            }
        }
        Ok(())
    }

    fn submit_peer(
        &mut self,
        correlation: circular_runtime::EffectId,
        _effect: &circular_runtime::PeerEffect,
    ) -> Result<(), SubmitError<circular_runtime::EffectId>> {
        if !self.submitted.insert(correlation.clone()) {
            return Err(SubmitError::DuplicateEffectId(correlation));
        }
        self.pending.insert(correlation.clone());
        let _ = self.sender.send((
            EffectOutcome::new(correlation, Err(EffectFailure::EndpointGone)),
            None,
        ));
        Ok(())
    }

    fn next_outcome_with_detail(
        &mut self,
    ) -> Option<(EffectOutcome<circular_runtime::EffectId>, Option<String>)> {
        self.reap_finished_workers();
        let result = self.results.try_recv().ok()?;
        self.pending.remove(result.0.correlation());
        Some(result)
    }

    fn take_deferred_wait(
        &mut self,
    ) -> Option<(
        circular_runtime::EffectId,
        SubmitError<circular_runtime::EffectId>,
    )> {
        self.reap_finished_workers();
        let (id, err) = self
            .deferred_waits
            .lock()
            .expect("deferred waits")
            .pop_front()?;
        self.pending.remove(&id);
        self.submitted.remove(&id);
        Some((id, err))
    }

    fn pending_process_outcomes(&self) -> usize {
        self.pending.len()
    }

    fn pause(&mut self, force: bool) {
        if force {
            self.cancellation.interrupt();
            self.cancel_calls();
        }
    }

    fn resume(&mut self) {
        self.cancellation.resume();
    }

    fn begin_cancel(&mut self) {
        self.cancellation.cancel();
        self.cancel_calls();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::time::Instant;

    struct SleepingAdapter;

    impl CliHarnessAdapter for SleepingAdapter {
        fn name(&self) -> &str {
            "sleep-fixture"
        }

        fn invocation(&self, _session: Option<&str>, _prompt: &str) -> CliInvocation {
            CliInvocation {
                args: vec!["60".to_owned()],
                stdin: None,
            }
        }

        fn parse(&self, _stdout: &[u8]) -> Result<CliTurn, EffectFailure> {
            panic!("the sleeping fixture must be interrupted before parsing")
        }
    }

    struct PanickingParseAdapter;

    impl CliHarnessAdapter for PanickingParseAdapter {
        fn name(&self) -> &str {
            "panic-fixture"
        }

        fn invocation(&self, _session: Option<&str>, _prompt: &str) -> CliInvocation {
            CliInvocation {
                args: Vec::new(),
                stdin: None,
            }
        }

        fn parse(&self, _stdout: &[u8]) -> Result<CliTurn, EffectFailure> {
            panic!("cli parse panicked")
        }
    }

    struct ChannelWake(std::sync::mpsc::Sender<()>);

    impl std::task::Wake for ChannelWake {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }

        fn wake_by_ref(self: &Arc<Self>) {
            let _ = self.0.send(());
        }
    }

    fn wake_owner(executor: &mut CliAgentExecutor) -> std::sync::mpsc::Receiver<()> {
        let (sender, woken) = std::sync::mpsc::channel();
        executor.set_outcome_waker(std::task::Waker::from(Arc::new(ChannelWake(sender))));
        woken
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn cli_turn_worker_panic_settles_the_effect_and_wakes_the_owner() {
        let directory = fixture_directory("worker-panic");
        let program = script(&directory, "cli", "printf 'anything'\n");
        let mut executor = CliAgentExecutor::new(CliHarnessSpec {
            harness_path: None,
            version: None,
            home: PathBuf::from(std::env::var_os("HOME").unwrap()),
            settings: None,
            adapter: Arc::new(PanickingParseAdapter),
            program,
            state: fixture_state(&directory),
            workspace: fixture_workspace(&directory),
            max_output_bytes: 64,
            deadline: Duration::from_secs(30),
        });
        let woken = wake_owner(&mut executor);

        let effect = crate::test_effect(202);
        executor
            .submit(effect.clone(), &invoke_effect(&harness("pi"), None, b"hi"))
            .expect("submission is accepted");

        woken.recv().expect("settlement owner is woken");
        let (outcome, detail) = executor
            .next_outcome_with_detail()
            .expect("panicking worker still settles its effect");
        assert_eq!(outcome.correlation(), &effect);
        assert_eq!(
            outcome.result(),
            &Err(EffectFailure::InterpreterFault(InterpreterFault::Other)),
            "worker panic settles through InterpreterFault::Other"
        );
        let detail = detail.expect("panic message is preserved alongside settlement");
        assert!(
            detail.starts_with(crate::direct_effect::EFFECT_WORKER_PANIC),
            "{detail}"
        );
        assert!(detail.contains("cli parse panicked"), "{detail}");
        assert_eq!(
            executor.pending_process_outcomes(),
            0,
            "settled effect leaves pending set"
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn cli_reap_settles_a_worker_that_vanished_without_settling() {
        let directory = fixture_directory("lost-worker");
        let program = script(&directory, "cli", "printf 'anything'\n");
        let mut executor = CliAgentExecutor::new(spec("pi", program, directory.clone()));
        let woken = wake_owner(&mut executor);

        let effect = crate::test_effect(203);
        executor.submitted.insert(effect.clone());
        executor.pending.insert(effect.clone());
        executor
            .workers
            .push(crate::direct_effect::lost_effect_worker(
                effect.clone(),
                "cli settlement path panicked",
            ));

        let (outcome, detail) = loop {
            if let Some(settled) = executor.next_outcome_with_detail() {
                break settled;
            }
        };
        assert_eq!(outcome.correlation(), &effect);
        assert_eq!(
            outcome.result(),
            &Err(EffectFailure::InterpreterFault(InterpreterFault::Other))
        );
        let detail = detail.expect("panic message");
        assert!(detail.contains("cli settlement path panicked"), "{detail}");
        assert_eq!(executor.pending_process_outcomes(), 0);
        woken
            .recv()
            .expect("reaped settlement also wakes the owner");
        std::fs::remove_dir_all(directory).unwrap();
    }

    fn fixture_directory(label: &str) -> PathBuf {
        let path = crate::unique_temp_dir::unique_temp_path(&format!("circular-cli-agent-{label}"));
        std::fs::create_dir_all(&path).expect("fixture directory");
        path
    }

    fn fixture_state(directory: &std::path::Path) -> PathBuf {
        directory.join("state")
    }

    fn fixture_workspace(directory: &std::path::Path) -> PathBuf {
        fixture_state(directory).join("workspace")
    }

    fn test_effect_node(directory: &std::path::Path) -> PathBuf {
        fixture_workspace(directory)
            .join("agents")
            .join("test-effect")
    }

    fn script(directory: &std::path::Path, name: &str, body: &str) -> PathBuf {
        let path = directory.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).expect("write fixture CLI");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("make fixture CLI executable");
        path
    }

    /// Wait for the fixture PID while its provider invocation is still running.
    fn wait_for_pid(path: &std::path::Path, executor: &mut CliAgentExecutor) -> u32 {
        loop {
            if let Ok(pid) = std::fs::read_to_string(path)
                && let Ok(pid) = pid.trim().parse()
            {
                return pid;
            }
            assert!(
                executor.pending_process_outcomes() > 0,
                "provider already settled before publishing {}",
                path.display()
            );
            if let Some((outcome, _)) = executor.next_outcome_with_detail() {
                return std::fs::read_to_string(path)
                    .ok()
                    .and_then(|pid| pid.trim().parse().ok())
                    .unwrap_or_else(|| {
                        panic!(
                            "provider settled before publishing {}: {outcome:?}",
                            path.display()
                        )
                    });
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn process_exists(pid: u32) -> bool {
        use nix::errno::Errno;
        use nix::sys::signal::kill;
        use nix::unistd::Pid;

        let pid = i32::try_from(pid).expect("fixture pid fits i32");
        match kill(Pid::from_raw(pid), None) {
            Ok(()) | Err(Errno::EPERM) => true,
            Err(Errno::ESRCH) => false,
            Err(error) => panic!("could not inspect fixture pid {pid}: {error}"),
        }
    }

    fn assert_process_gone(pid: u32) {
        while process_exists(pid) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn harness(name: &str) -> AgentHarnessName {
        AgentHarnessName::try_from_normalized(name).expect("nonempty harness name")
    }

    fn spec(name: &str, program: PathBuf, directory: PathBuf) -> CliHarnessSpec {
        CliHarnessSpec::for_harness(
            name,
            program,
            fixture_state(&directory),
            fixture_workspace(&directory),
            Duration::from_secs(30),
        )
        .expect("boarded harness name")
    }

    fn sleeping_spec(program: PathBuf, directory: PathBuf) -> CliHarnessSpec {
        CliHarnessSpec {
            harness_path: None,
            version: None,
            home: PathBuf::from(std::env::var_os("HOME").unwrap()),
            settings: None,
            adapter: Arc::new(SleepingAdapter),
            program,
            state: fixture_state(&directory),
            workspace: fixture_workspace(&directory),
            max_output_bytes: 64,
            deadline: Duration::from_secs(30),
        }
    }

    fn invoke_effect(
        harness: &AgentHarnessName,
        session: Option<AgentSessionId>,
        turn: &[u8],
    ) -> Effect {
        let grant = circular_runtime::AgentHarnessGrant::agent_harness([harness.clone()]);
        let invoke = circular_runtime::AgentInvokeSpec::try_new(
            harness.clone(),
            session,
            AgentStepRequest::user_turn(AgentPayload::new(turn.to_vec())),
        )
        .expect("user turns carry no call identity");
        Effect::agent_invoke(
            circular_runtime::GrantIssuer::new().issue(&grant),
            None,
            invoke,
        )
    }

    fn settled(
        executor: &mut CliAgentExecutor,
        correlation: circular_runtime::EffectId,
        effect: &Effect,
    ) -> EffectOutcome<circular_runtime::EffectId> {
        executor
            .submit(correlation, effect)
            .expect("submission is accepted");
        loop {
            if let Some((outcome, _)) = executor.next_outcome_with_detail() {
                return outcome;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn settled_with_detail(
        executor: &mut CliAgentExecutor,
        correlation: circular_runtime::EffectId,
        effect: &Effect,
    ) -> (EffectOutcome<circular_runtime::EffectId>, Option<String>) {
        executor
            .submit(correlation, effect)
            .expect("submission is accepted");
        loop {
            if let Some(completion) = executor.next_outcome_with_detail() {
                return completion;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn step_result(outcome: &EffectOutcome<circular_runtime::EffectId>) -> &AgentStepResult {
        match outcome.result() {
            Ok(OutcomePayload::AgentStepResult(result)) => result,
            other => panic!("a CLI turn settles as a step result, got {other:?}"),
        }
    }

    #[test]
    fn the_adapter_table_is_the_only_vocabulary() {
        assert!(
            adapter_for("memory").is_none(),
            "endpoint-only harnesses have no turn invoker"
        );
        assert!(adapter_for("opencode").is_none());
        for name in ["codex", "claude"] {
            assert!(
                adapter_for(name).is_none(),
                "session harnesses have no turn invoker"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_submission_returns_before_the_turn_finishes() {
        let directory = fixture_directory("async");
        let program = script(&directory, "pi", "sleep 0.4\nprintf 'slow'\n");
        let mut executor = CliAgentExecutor::new(spec("pi", program, directory.clone()));
        let name = harness("pi");
        let started = Instant::now();
        executor
            .submit(crate::test_effect(1), &invoke_effect(&name, None, b"hello"))
            .expect("submission is accepted");
        assert!(
            started.elapsed() < Duration::from_millis(200),
            "submit must not block on the subprocess"
        );
        assert!(
            executor.next_outcome_with_detail().is_none(),
            "the outcome is not ready yet"
        );
        let outcome = loop {
            if let Some((outcome, _)) = executor.next_outcome_with_detail() {
                break outcome;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let result = step_result(&outcome);
        assert!(matches!(
            result.next(),
            AgentStepNext::Final { output, .. } if output.as_bytes() == b"slow"
        ));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn wall_clock_deadline_fails_a_sleeping_cli_and_settles() {
        let directory = fixture_directory("deadline");
        let spec = CliHarnessSpec {
            harness_path: None,
            version: None,
            home: PathBuf::from(std::env::var_os("HOME").unwrap()),
            settings: None,
            adapter: Arc::new(SleepingAdapter),
            program: PathBuf::from("/bin/sleep"),
            state: fixture_state(&directory),
            workspace: fixture_workspace(&directory),
            max_output_bytes: 64,
            deadline: Duration::from_millis(100),
        };
        let mut executor = CliAgentExecutor::new(spec);
        let name = harness("sleep-fixture");
        let started = Instant::now();
        let outcome = settled(
            &mut executor,
            crate::test_effect(1),
            &invoke_effect(&name, None, b"hang"),
        );

        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a sleeping CLI must settle at its wall-clock deadline"
        );
        assert_eq!(outcome.result(), &Err(EffectFailure::TransportTerminal));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn cancellation_before_submission_prevents_provider_spawn() {
        let directory = fixture_directory("cancel-before-spawn");
        let marker = test_effect_node(&directory).join("spawned");
        let program = script(
            &directory,
            "provider",
            "printf spawned > spawned\nsleep 60\n",
        );
        let mut executor = CliAgentExecutor::new(sleeping_spec(program, directory.clone()));
        let name = harness("sleep-fixture");

        executor.begin_cancel();
        let outcome = settled(
            &mut executor,
            crate::test_effect(1),
            &invoke_effect(&name, None, b"never starts"),
        );

        assert_eq!(
            outcome.result(),
            &Err(EffectFailure::InterpreterFault(
                InterpreterFault::Interrupted
            ))
        );
        assert!(!marker.exists(), "cancellation must win before spawn");
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn a_node_folder_name_is_one_injective_component_per_actor() {
        use circular_plan::{Name, ScopeId, ScopeSeg, SystemActor, Uuid};
        let named = |scope: ScopeId, name: &str| ActorId::Scoped {
            scope,
            local: LocalKey::Named(Name::from_normalized(name)),
        };
        let team = ScopeId::from_segments(vec![ScopeSeg::Child(Name::from_normalized("team"))])
            .expect("one child scope");
        let cases = [
            (named(ScopeId::root(), "triage"), "triage"),
            (named(ScopeId::root(), "Triage"), "%54riage"),
            (named(ScopeId::root(), "a.b"), "a%2Eb"),
            (named(ScopeId::root(), "%2E"), "%252%45"),
            (named(team.clone(), "x"), "%2Fc4%3Ateam.x"),
            (
                ActorId::Scoped {
                    scope: ScopeId::root(),
                    local: LocalKey::Ephemeral(Uuid::from_bytes([0xab; 16])),
                },
                "~abababababababababababababababab",
            ),
        ];
        for (actor, expected) in &cases {
            assert_eq!(node_folder_name(actor).as_deref(), Some(*expected));
        }
        assert_eq!(
            node_folder_name(&ActorId::System(SystemActor::Stream)),
            None
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn each_agent_node_turns_in_its_own_folder_so_continuation_stays_its_own() {
        use circular_plan::{Name, NamedActorId, ScopeId, ScopeSeg};
        let directory = fixture_directory("node-folders");
        let program = script(
            &directory,
            "pi",
            "pwd -P >> cwd.log\nprintf '%s ' \"$@\" >> argv.log\nprintf '\\n' >> argv.log\n\
             cat >> stdin.log\nprintf '\\n' >> stdin.log\nprintf 'answer'\n",
        );
        let mut executor = CliAgentExecutor::new(spec("pi", program, directory.clone()));
        let name = harness("pi");
        let alpha = NamedActorId::new(ScopeId::root(), Name::from_normalized("alpha"));
        let team = ScopeId::from_segments(vec![ScopeSeg::Child(Name::from_normalized("team"))])
            .expect("one child scope");
        let beta = NamedActorId::new(team, Name::from_normalized("Beta"));
        let effect = |actor: &NamedActorId, index: u64| {
            let depth = actor.scope().depth();
            circular_runtime::EffectId::from_components(
                actor.clone().into(),
                vec![circular_plan::Generation::new(0); depth + 1],
                circular_runtime::EffectOccasion::Poll(circular_core::Tick::new(5), 0),
                index,
            )
            .expect("one generation per scope level")
        };

        let first = settled(
            &mut executor,
            effect(&alpha, 1),
            &invoke_effect(&name, None, b"alpha first"),
        );
        let alpha_session = step_result(&first).session().clone();
        let _ = step_result(&settled(
            &mut executor,
            effect(&beta, 1),
            &invoke_effect(&name, None, b"beta first"),
        ));
        let _ = step_result(&settled(
            &mut executor,
            effect(&alpha, 2),
            &invoke_effect(&name, Some(alpha_session), b"alpha again"),
        ));

        let agents = fixture_workspace(&directory).join("agents");
        let alpha_folder = agents.join("alpha");
        let beta_folder = agents.join("%2Fc4%3Ateam.%42eta");
        let lines = |folder: &std::path::Path, file: &str| {
            std::fs::read_to_string(folder.join(file))
                .unwrap_or_else(|error| panic!("{file} in {}: {error}", folder.display()))
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let real = |folder: &std::path::Path| {
            std::fs::canonicalize(folder)
                .expect("node folder exists")
                .display()
                .to_string()
        };
        assert_eq!(
            lines(&alpha_folder, "cwd.log"),
            [real(&alpha_folder), real(&alpha_folder)]
        );
        assert_eq!(lines(&beta_folder, "cwd.log"), [real(&beta_folder)]);
        assert_eq!(
            lines(&alpha_folder, "argv.log"),
            [
                "-p --no-extensions --no-skills --no-prompt-templates --no-context-files \
                 --session-dir .pi-sessions ",
                "-p --no-extensions --no-skills --no-prompt-templates --no-context-files \
                 --session-dir .pi-sessions --continue "
            ]
        );
        assert_eq!(
            lines(&beta_folder, "argv.log"),
            [
                "-p --no-extensions --no-skills --no-prompt-templates --no-context-files \
                 --session-dir .pi-sessions "
            ]
        );
        assert_eq!(
            lines(&alpha_folder, "stdin.log"),
            ["alpha first", "alpha again"],
            "each turn's prompt reaches the CLI on stdin, not in argv"
        );
        assert_eq!(lines(&beta_folder, "stdin.log"), ["beta first"]);
        assert!(
            !fixture_workspace(&directory).join("cwd.log").exists(),
            "no turn runs in the shared workspace"
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_nonzero_exit_and_a_malformed_answer_are_distinct_failures() {
        let directory = fixture_directory("failure");
        let failing = script(&directory, "pi-fails", "exit 3\n");
        let mut executor = CliAgentExecutor::new(spec("pi", failing, directory.clone()));
        let name = harness("pi");
        let outcome = settled(
            &mut executor,
            crate::test_effect(1),
            &invoke_effect(&name, None, b"turn"),
        );
        assert_eq!(outcome.result(), &Err(EffectFailure::HarnessRefused));

        let pi = adapter_for("pi").expect("boarded");
        assert!(matches!(
            pi.parse(b"\xff"),
            Err(EffectFailure::InterpreterFault(
                InterpreterFault::InvalidInput
            ))
        ));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn malformed_provider_output_carries_human_detail_beside_the_fault_tag() {
        let directory = fixture_directory("malformed-provider-detail");
        let failing = script(&directory, "pi-malformed", "printf '\\377'\n");
        let mut executor = CliAgentExecutor::new(spec("pi", failing, directory.clone()));
        let name = harness("pi");
        let (outcome, detail) = settled_with_detail(
            &mut executor,
            crate::test_effect(1),
            &invoke_effect(&name, None, b"turn"),
        );

        assert_eq!(
            outcome.result(),
            &Err(EffectFailure::InterpreterFault(
                InterpreterFault::InvalidInput
            ))
        );
        assert_eq!(detail.as_deref(), Some("�"));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_nonzero_exit_carries_its_stderr_tail_as_detail() {
        let directory = fixture_directory("stderr-detail");
        let failing = script(
            &directory,
            "pi-fails",
            "printf 'not logged in: run provider login\\n' >&2\nexit 3\n",
        );
        let mut executor = CliAgentExecutor::new(spec("pi", failing, directory.clone()));
        let name = harness("pi");
        let (outcome, detail) = settled_with_detail(
            &mut executor,
            crate::test_effect(1),
            &invoke_effect(&name, None, b"turn"),
        );

        assert_eq!(outcome.result(), &Err(EffectFailure::HarnessRefused));
        assert_eq!(
            detail.as_deref(),
            Some("not logged in: run provider login\n")
        );
        let _ = std::fs::remove_dir_all(directory);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_nonzero_exit_carries_the_provider_body_and_the_stderr_tail() {
        for (label, script_body, expected) in [
            (
                "stdout-only",
                "printf 'Not logged in - Please run /login'\nexit 1\n",
                "Not logged in - Please run /login",
            ),
            (
                "stdout-and-stderr",
                "printf 'quota exhausted'\nprintf 'retry later\\n' >&2\nexit 1\n",
                "quota exhausted\nretry later\n",
            ),
        ] {
            let directory = fixture_directory(&format!("exit-body-{label}"));
            let failing = script(&directory, "pi-exit-body", script_body);
            let mut executor = CliAgentExecutor::new(spec("pi", failing, directory.clone()));
            let name = harness("pi");
            let (outcome, detail) = settled_with_detail(
                &mut executor,
                crate::test_effect(1),
                &invoke_effect(&name, None, b"turn"),
            );

            assert_eq!(
                outcome.result(),
                &Err(EffectFailure::HarnessRefused),
                "{label}"
            );
            assert_eq!(detail.as_deref(), Some(expected), "{label}");
            let _ = std::fs::remove_dir_all(directory);
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_oversized_stderr_detail_is_a_marked_bounded_tail() {
        let directory = fixture_directory("stderr-detail-limit");
        let stderr = format!("{}TAIL-SENTINEL", "x".repeat(STDERR_DETAIL_LIMIT_BYTES * 2));
        let failing = script(
            &directory,
            "pi-fails-large",
            &format!("printf '{stderr}' >&2\nexit 4\n"),
        );
        let mut harness_spec = spec("pi", failing, directory.clone());
        harness_spec.max_output_bytes = STDERR_DETAIL_LIMIT_BYTES + 1024;
        let mut executor = CliAgentExecutor::new(harness_spec);
        let name = harness("pi");
        let (outcome, detail) = settled_with_detail(
            &mut executor,
            crate::test_effect(1),
            &invoke_effect(&name, None, b"turn"),
        );

        assert_eq!(outcome.result(), &Err(EffectFailure::HarnessRefused));
        let detail = detail.expect("a failed CLI carries bounded stderr detail");
        assert!(detail.len() <= STDERR_DETAIL_LIMIT_BYTES);
        assert!(detail.starts_with(STDERR_TRUNCATED_PREFIX));
        assert!(detail.ends_with("TAIL-SENTINEL"));
        let _ = std::fs::remove_dir_all(directory);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_successful_cli_does_not_carry_stderr_detail() {
        let directory = fixture_directory("successful-stderr");
        let successful = script(
            &directory,
            "pi-warns",
            concat!("printf 'a harmless warning\\n' >&2\n", "printf 'done'\n",),
        );
        let mut executor = CliAgentExecutor::new(spec("pi", successful, directory.clone()));
        let name = harness("pi");
        let (outcome, detail) = settled_with_detail(
            &mut executor,
            crate::test_effect(1),
            &invoke_effect(&name, None, b"turn"),
        );

        let result = step_result(&outcome);
        assert!(matches!(
            result.next(),
            AgentStepNext::Final { output, .. } if output.as_bytes() == b"done"
        ));
        assert_eq!(detail, None);
        let _ = std::fs::remove_dir_all(directory);
    }

    fn recorded_rc(node: &std::path::Path, name: &str) -> String {
        std::fs::read_to_string(node.join(name))
            .unwrap_or_else(|error| panic!("{name} was not recorded: {error}"))
    }
}
