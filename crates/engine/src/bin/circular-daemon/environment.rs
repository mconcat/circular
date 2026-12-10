
use crate::daemon::runtime_arrival_retention::RuntimeArrivalLimits;
use circular_runtime::{AgentHarnessName, NormalizedPath};
use circular_transport::StateDirectoryRejection;
use engine::execution_profile::ProductExecutionProfile;
use engine::harness_adapter::{DeclaredHarness, HarnessRegistry};
use engine::{ClaimedOwnerLocalDaemon, DaemonStartError};
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt};
use std::path::Path;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

const CONFIG_DOCUMENT_NAME: &str = "config.toml";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct OperatingDefault {
    table: &'static str,
    key: &'static str,
    value: u64,
}

impl OperatingDefault {
    fn path(&self) -> String {
        format!("{}.{}", self.table, self.key)
    }
}

impl std::fmt::Display for OperatingDefault {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}={}", self.path(), self.value)
    }
}

const PROCESS_DEADLINE_SECS: OperatingDefault = OperatingDefault {
    table: "process",
    key: "deadline_secs",
    value: 1_800,
};
const PROCESS_MAX_CONCURRENT: OperatingDefault = OperatingDefault {
    table: "process",
    key: "max_concurrent",
    value: 8,
};
const NOTIFY_HTTP_TIMEOUT_SECS: OperatingDefault = OperatingDefault {
    table: "notify",
    key: "http_timeout_secs",
    value: 20,
};
const ARRIVALS_MAX_MIB: OperatingDefault = OperatingDefault {
    table: "runtime_arrivals",
    key: "arrivals_max_mib",
    value: 256,
};
const ARRIVALS_MAX_RECORDS: OperatingDefault = OperatingDefault {
    table: "runtime_arrivals",
    key: "arrivals_max_records",
    value: 500_000,
};
const TOTAL_MAX_MIB: OperatingDefault = OperatingDefault {
    table: "runtime_arrivals",
    key: "total_max_mib",
    value: 2_048,
};

const REFERENCE_AGENT_HARNESS: &str = "reference";

const AGENT_CONTACT_LOG: &str = "agent-contacts.log";

fn append_agent_contact(path: &Path, detail: &str, diagnostics: &crate::diagnostics::Diagnostics) {
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        Ok(mut file) => {
            let _ = writeln!(file, "contact {detail}");
        }
        Err(error) => diagnostics.send(format!(
            "circular-daemon: agent contact log unavailable: {error}"
        )),
    }
}

pub(crate) struct DaemonConfig {
    secret_custody: SecretCustody,
    process_deadline: std::time::Duration,
    process_max_concurrent: std::num::NonZeroUsize,
    process_queue_capacity: Option<std::num::NonZeroUsize>,
    notification_http_timeout: std::time::Duration,
    pub(crate) runtime_arrival_limits: RuntimeArrivalLimits,
    pub(crate) defaults_used: Vec<OperatingDefault>,
    pub(crate) effect_retry: engine::effect_retry::RetrySchedule,
    pub(crate) effect_retry_defaulted: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SecretCustody {
    Automatic,
    FileVaultV0,
}

#[derive(Clone)]
pub(crate) struct AgentHarnessBinding {
    pub(crate) declaration: std::sync::Arc<DeclaredHarness>,
    program: NormalizedPath,
    settings: std::collections::BTreeMap<String, String>,
    authored: std::collections::BTreeMap<String, String>,
    pub(crate) pool: Option<circular_protocol::agent_harness_payload::HarnessPool>,
}

impl AgentHarnessBinding {
    pub(crate) fn login_targets(
        &self,
        directory: &Path,
        harness_path: &crate::cli_agent::HarnessPath,
    ) -> Vec<engine::harness_login::LoginTarget> {
        login_targets(
            &self.declaration,
            directory,
            harness_path,
            Some(self.program()),
            self.settings(),
            self.pool.as_ref(),
        )
    }

    pub(crate) fn settings(&self) -> &std::collections::BTreeMap<String, String> {
        &self.settings
    }
    pub(crate) fn authored_settings(&self) -> &std::collections::BTreeMap<String, String> {
        &self.authored
    }
    pub(crate) fn name(&self) -> &str {
        self.declaration.name()
    }

    pub(crate) fn program(&self) -> &Path {
        self.program.as_path()
    }
}

/// Admitted terminal source, authored settings, and their resolved execution values.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AgentTerminalBinding {
    pub(crate) name: circular_runtime::AgentTerminalName,
    pub(crate) program: NormalizedPath,
    pub(crate) declaration: engine::harness_adapter::terminal::TerminalDeclaration,
    pub(crate) settings: std::collections::BTreeMap<String, String>,
    args: Vec<String>,
    pub(crate) egress: Vec<circular_runtime::EgressEntry>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum AgentTerminalBindRejection {
    InvalidDeclaration { reason: String },
    InvalidProgramPath { program: String, reason: String },
    ProgramNotExecutable { program: String },
    InvalidSettings { reason: String },
    Unresolved { reason: String },
}
impl circular_protocol::rejection_code::Reasoned for AgentTerminalBindRejection {
    fn reason(&self) -> circular_protocol::rejection_code::RejectionReason {
        use circular_protocol::rejection_code::RejectionReason as R;
        match self {
            Self::InvalidDeclaration { .. } => R::TerminalDeclarationRefused,
            Self::InvalidProgramPath { .. } => R::InvalidProgramPath,
            Self::ProgramNotExecutable { .. } => R::ProgramNotExecutable,
            Self::InvalidSettings { .. } => R::Malformed,
            Self::Unresolved { .. } => R::Unresolved,
        }
    }
}
impl std::fmt::Display for AgentTerminalBindRejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidDeclaration { reason }
            | Self::InvalidSettings { reason }
            | Self::Unresolved { reason } => f.write_str(reason),
            Self::InvalidProgramPath { program, reason } => write!(
                f,
                "terminal program {program:?} is not an absolute normalized path: {reason}"
            ),
            Self::ProgramNotExecutable { program } => write!(
                f,
                "terminal program {program:?} is missing or not executable"
            ),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum AgentHarnessBindRejection {
    UnknownHarness {
        name: String,
        allowed: Vec<String>,
    },
    InvalidProgramPath {
        program: String,
        reason: String,
    },
    ProgramNotExecutable {
        program: String,
    },
    VersionUnsupported {
        name: String,
        program: String,
        installed: String,
        minimum: String,
        update: Option<String>,
    },
    InvalidSettings {
        reason: String,
    },
    Unresolved {
        reason: String,
    },
    Account(circular_protocol::rejection_code::RejectionReason),
}

impl circular_protocol::rejection_code::Reasoned for AgentHarnessBindRejection {
    fn reason(&self) -> circular_protocol::rejection_code::RejectionReason {
        use circular_protocol::rejection_code::RejectionReason as R;
        match self {
            Self::InvalidSettings { .. } => R::Malformed,
            Self::Unresolved { .. } => R::Unresolved,
            Self::Account(reason) => *reason,
            Self::UnknownHarness { .. } => R::UnknownHarness,
            Self::InvalidProgramPath { .. } => R::InvalidProgramPath,
            Self::ProgramNotExecutable { .. } => R::ProgramNotExecutable,
            Self::VersionUnsupported { .. } => R::HarnessVersionUnsupported,
        }
    }
}

impl std::fmt::Display for AgentHarnessBindRejection {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSettings { reason } | Self::Unresolved { reason } => {
                formatter.write_str(reason)
            }
            Self::Account(reason) => formatter.write_str(reason.message()),
            Self::UnknownHarness {
                name,
                allowed: names,
            } => {
                write!(
                    formatter,
                    "unknown agent harness {}; {}",
                    circular_core::spelling::Quoted(name),
                    circular_core::spelling::allowed(
                        names
                            .iter()
                            .map(|name| circular_core::spelling::Quoted(name))
                    )
                )
            }
            Self::InvalidProgramPath { program, reason } => {
                write!(
                    formatter,
                    "agent program path {} must be absolute and normalized: {reason}",
                    circular_core::spelling::Quoted(program)
                )
            }
            Self::ProgramNotExecutable { program } => write!(
                formatter,
                "agent program {} does not exist or is not an executable file",
                circular_core::spelling::Quoted(program)
            ),
            Self::VersionUnsupported {
                name,
                program,
                installed,
                minimum,
                update,
            } => {
                write!(
                    formatter,
                    "agent harness {} at {} is version {installed}; requires {minimum} or newer",
                    circular_core::spelling::Quoted(name),
                    circular_core::spelling::Quoted(program),
                )?;
                if let Some(command) = update {
                    write!(formatter, " (update: {command})")?;
                }
                Ok(())
            }
        }
    }
}

pub(crate) fn daemon_config_from_state(
    daemon: &ClaimedOwnerLocalDaemon,
) -> Result<DaemonConfig, String> {
    load_daemon_config(daemon.state_directory())
}

fn load_daemon_config(state_directory: &Path) -> Result<DaemonConfig, String> {
    let path = state_directory.join(CONFIG_DOCUMENT_NAME);
    let text = read_config_source(&path)?.unwrap_or_default();
    parse_daemon_config(&text)
        .map_err(|error| format!("ConfigRejected: daemon config {}: {error}", path.display()))
}

fn read_config_source(path: &Path) -> Result<Option<String>, String> {
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(error) => {
            return Err(format!(
                "failed to inspect daemon config {}: {error}",
                path.display()
            ));
        }
    };
    let mode = metadata.permissions().mode() & 0o7777;
    if mode & 0o077 != 0 {
        return Err(format!(
            "daemon config {} has mode {mode:04o}. Remove all group and other permissions.",
            path.display()
        ));
    }
    let source = std::fs::read_to_string(&path)
        .map_err(|error| format!("failed to read daemon config {}: {error}", path.display()))?;
    Ok(Some(source))
}

pub(crate) struct HarnessConfig<Row> {
    pub(crate) harness_path: Option<String>,
    pub(crate) rows: Vec<Row>,
}

pub(crate) fn saved_agent_harnesses(
    registry: &HarnessRegistry,
    state_directory: &Path,
) -> Result<HarnessConfig<Result<AgentHarnessBinding, String>>, String> {
    let path = state_directory.join(CONFIG_DOCUMENT_NAME);
    let rejected =
        |error: String| format!("ConfigRejected: daemon config {}: {error}", path.display());
    let source = read_config_source(&path)?.unwrap_or_default();
    let config = agent_harness_lines(registry, &source).map_err(rejected)?;
    Ok(HarnessConfig {
        harness_path: config.harness_path,
        rows: config
            .rows
            .into_iter()
            .map(|line| line.map_err(rejected))
            .collect(),
    })
}

pub(crate) fn configured_agent_harnesses(
    registry: &HarnessRegistry,
    state_directory: &Path,
) -> Result<HarnessConfig<AgentHarnessBinding>, String> {
    let config = saved_agent_harnesses(registry, state_directory)?;
    let mut refused = Vec::new();
    let mut bindings = Vec::new();
    for line in config.rows {
        match line {
            Ok(binding) => bindings.push(binding),
            Err(reason) => refused.push(reason),
        }
    }
    if refused.is_empty() {
        Ok(HarnessConfig {
            rows: bindings,
            harness_path: config.harness_path,
        })
    } else {
        Err(refused.join("; "))
    }
}

fn agent_harness_lines(
    registry: &HarnessRegistry,
    source: &str,
) -> Result<HarnessConfig<Result<AgentHarnessBinding, String>>, String> {
    let document = parse_config_document(source)?;
    let agent = document.get("agent").map(agent_table).transpose()?;
    Ok(HarnessConfig {
        harness_path: harness_path(agent)?,
        rows: agent
            .map(|table| parse_agent(registry, table))
            .transpose()?
            .unwrap_or_default(),
    })
}

fn parse_config_document(source: &str) -> Result<DocumentMut, String> {
    source
        .parse::<DocumentMut>()
        .map_err(|error| format!("invalid TOML: {error}"))
}

fn harness_path(agent: Option<&Table>) -> Result<Option<String>, String> {
    agent
        .and_then(|table| table.get("harness_path"))
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "agent.harness_path must be a string".to_owned())
        })
        .transpose()
}

pub(crate) fn saved_agent_terminals(
    state_directory: &Path,
) -> Result<Vec<Result<AgentTerminalBinding, String>>, String> {
    let path = state_directory.join(CONFIG_DOCUMENT_NAME);
    let Some(source) = read_config_source(&path)? else {
        return Ok(Vec::new());
    };
    let rejected =
        |error: String| format!("ConfigRejected: daemon config {}: {error}", path.display());
    Ok(agent_terminal_lines(&source)
        .map_err(rejected)?
        .into_iter()
        .map(|line| line.map_err(rejected))
        .collect())
}
pub(crate) fn configured_agent_terminals(
    state_directory: &Path,
) -> Result<Vec<AgentTerminalBinding>, String> {
    let mut bindings = Vec::new();
    let mut refused = Vec::new();
    for line in saved_agent_terminals(state_directory)? {
        match line {
            Ok(binding) => bindings.push(binding),
            Err(error) => refused.push(error),
        }
    }
    if refused.is_empty() {
        Ok(bindings)
    } else {
        Err(refused.join("; "))
    }
}
fn agent_terminal_lines(source: &str) -> Result<Vec<Result<AgentTerminalBinding, String>>, String> {
    let document = parse_config_document(source)?;
    let Some(agent) = document.get("agent") else {
        return Ok(Vec::new());
    };
    let table = agent_table(agent)?;
    let Some(terminals) = table.get("terminals") else {
        return Ok(Vec::new());
    };
    let terminals = terminals
        .as_array()
        .ok_or_else(|| "agent.terminals must be an array".to_owned())?;
    Ok(terminals
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let path = format!("agent.terminals[{index}]");
            let row = value.as_inline_table().ok_or_else(|| {
                format!("{path} must be an inline table {{ name, program, declaration }}")
            })?;
            let name = required_inline_string(row, "name", &format!("{path}.name"))?;
            let program = required_inline_string(row, "program", &format!("{path}.program"))?;
            let declaration =
                required_inline_string(row, "declaration", &format!("{path}.declaration"))?;
            let settings = row
                .iter()
                .filter(|(key, _)| !["name", "program", "declaration"].contains(key))
                .map(|(key, value)| {
                    value
                        .as_str()
                        .map(|value| (key.to_owned(), value.to_owned()))
                        .ok_or_else(|| format!("{path}.{key} must be a string"))
                })
                .collect::<Result<_, _>>()?;
            terminal_binding(
                name.to_owned(),
                Some(program.to_owned()),
                Some(declaration.to_owned()),
                settings,
            )
            .map(|binding| binding.expect("saved terminal has a program"))
            .map_err(|error| format!("{path}: {error}"))
        })
        .collect())
}
/// Saved rows and commands share declaration, name, path and settings admission.
fn terminal_binding(
    name: String,
    program: Option<String>,
    declaration: Option<String>,
    settings: std::collections::BTreeMap<String, String>,
) -> Result<Option<AgentTerminalBinding>, AgentTerminalBindRejection> {
    use AgentTerminalBindRejection as R;
    use engine::harness_adapter::terminal::{SettingsRejection, TerminalDeclaration};
    TerminalDeclaration::binding_name(&name).map_err(|reason| R::InvalidDeclaration { reason })?;
    let Some(program) = program else {
        return Ok(None);
    };
    let source = declaration.ok_or_else(|| R::InvalidDeclaration {
        reason: format!("terminal binding {name:?} requires a declaration"),
    })?;
    let declaration = TerminalDeclaration::parse(&name, source)
        .map_err(|reason| R::InvalidDeclaration { reason })?;
    let (args, egress) = declaration
        .resolve_settings(&settings)
        .map_err(|error| match error {
            SettingsRejection::Unknown { key } => R::InvalidSettings {
                reason: format!("unknown terminal setting {name}.{key}"),
            },
            SettingsRejection::Declaration { reason } => R::InvalidDeclaration { reason },
        })?;
    let normalized = NormalizedPath::new(&program).map_err(|error| R::InvalidProgramPath {
        program: program.clone(),
        reason: error.to_string(),
    })?;
    if normalized.as_path().as_os_str() != std::ffi::OsStr::new(&program) {
        return Err(R::InvalidProgramPath {
            program,
            reason: "path is not normalized".into(),
        });
    }
    Ok(Some(AgentTerminalBinding {
        name: circular_runtime::AgentTerminalName::try_from_normalized(name)
            .expect("admitted name"),
        program: normalized,
        declaration,
        settings,
        args,
        egress,
    }))
}
pub(crate) fn admit_agent_terminal(
    name: String,
    program: Option<String>,
    declaration: Option<String>,
    settings: std::collections::BTreeMap<String, String>,
) -> Result<Option<AgentTerminalBinding>, AgentTerminalBindRejection> {
    let binding = terminal_binding(name, program, declaration, settings)?;
    if let Some(binding) = &binding {
        if !engine::cli_program_is_executable(binding.program.as_path()) {
            return Err(AgentTerminalBindRejection::ProgramNotExecutable {
                program: binding.program.as_path().display().to_string(),
            });
        }
    }
    Ok(binding)
}
fn terminal_folder(directory: &Path, name: &str) -> std::path::PathBuf {
    directory.join("terminals").join(name)
}
pub(crate) fn create_terminal_folder(
    directory: &Path,
    binding: &AgentTerminalBinding,
) -> Result<(), AgentTerminalBindRejection> {
    let folder = terminal_folder(directory, binding.name.as_str());
    engine::harness_session::TerminalBinding::ensure_folder(directory, &folder).map_err(|error| {
        if error.kind() == std::io::ErrorKind::InvalidInput {
            AgentTerminalBindRejection::InvalidSettings {
                reason: error.to_string(),
            }
        } else {
            AgentTerminalBindRejection::Unresolved {
                reason: format!(
                    "failed to create terminal folder {}: {error}",
                    folder.display()
                ),
            }
        }
    })
}
pub(crate) fn terminal_binding_material(
    directory: &Path,
    binding: &AgentTerminalBinding,
) -> Result<engine::harness_session::TerminalBinding, AgentTerminalBindRejection> {
    create_terminal_folder(directory, binding)?;
    let home =
        binding_home().map_err(|reason| AgentTerminalBindRejection::Unresolved { reason })?;
    Ok(engine::harness_session::TerminalBinding {
        name: binding.name.clone(),
        program: binding.program.as_path().to_path_buf(),
        args: binding.args.clone(),
        egress: binding.egress.clone(),
        folder: terminal_folder(directory, binding.name.as_str()),
        state: directory.to_path_buf(),
        home,
    })
}

/// Binding and detection use the same executable path judgment.
fn harness_program(program: &str) -> Result<NormalizedPath, AgentHarnessBindRejection> {
    let program = NormalizedPath::new(program).map_err(|error| {
        AgentHarnessBindRejection::InvalidProgramPath {
            program: program.to_owned(),
            reason: error.to_string(),
        }
    })?;
    if !engine::cli_program_is_executable(program.as_path()) {
        return Err(AgentHarnessBindRejection::ProgramNotExecutable {
            program: program.as_path().display().to_string(),
        });
    }

    Ok(program)
}

pub(crate) fn admit_agent_harness(
    registry: &HarnessRegistry,
    name: String,
    program: Option<String>,
    settings: std::collections::BTreeMap<String, String>,
    harness_path: Option<&str>,
    state: &Path,
) -> Result<Option<AgentHarnessBinding>, AgentHarnessBindRejection> {
    let declaration =
        registry
            .get(&name)
            .ok_or_else(|| AgentHarnessBindRejection::UnknownHarness {
                name,
                allowed: registry
                    .accepted_agent_harnesses()
                    .map(|h| h.name().to_owned())
                    .collect(),
            })?;
    match program {
        Some(program) => {
            let program = harness_program(&program)?;
            check_harness_version(declaration, program.as_path(), harness_path, state)?;
            Ok(Some(AgentHarnessBinding {
                declaration: declaration.clone(),
                program,
                settings: harness_settings(declaration, &settings)
                    .map_err(|reason| AgentHarnessBindRejection::InvalidSettings { reason })?,
                authored: settings,
                pool: None,
            }))
        }
        None if !settings.is_empty() => Err(AgentHarnessBindRejection::InvalidSettings {
            reason: "cannot change settings while unbinding a harness".to_owned(),
        }),
        None => Ok(None),
    }
}

pub(crate) fn write_agent_harness(
    registry: &HarnessRegistry,
    state_directory: &Path,
    name: &str,
    binding: Option<&AgentHarnessBinding>,
) -> Result<bool, String> {
    let row = binding.map(|binding| {
        let mut row = InlineTable::new();
        row.insert("name", Value::from(binding.name()));
        row.insert(
            "program",
            Value::from(binding.program().to_string_lossy().into_owned()),
        );
        if let Some(pool) = &binding.pool {
            row.insert("pool", pool_toml(pool));
        }
        for (key, value) in binding.authored_settings() {
            row.insert(key, Value::from(value.as_str()));
        }
        row
    });
    write_agent_binding(registry, state_directory, "harnesses", name, row)
}

/// Terminal deletion only removes the settings row; its folder remains user data.
pub(crate) fn write_agent_terminal(
    registry: &HarnessRegistry,
    state_directory: &Path,
    name: &str,
    binding: Option<&AgentTerminalBinding>,
) -> Result<bool, String> {
    let row = binding.map(|binding| {
        let mut row = InlineTable::new();
        row.insert("name", Value::from(binding.name.as_str()));
        row.insert(
            "program",
            Value::from(binding.program.as_path().to_string_lossy().into_owned()),
        );
        row.insert("declaration", Value::from(binding.declaration.source()));
        for (key, value) in &binding.settings {
            row.insert(key, Value::from(value.as_str()));
        }
        row
    });
    write_agent_binding(registry, state_directory, "terminals", name, row)
}

/// Both binding axes publish through the same document edit, preserving unrelated text.
fn write_agent_binding(
    registry: &HarnessRegistry,
    state_directory: &Path,
    field: &str,
    name: &str,
    row: Option<InlineTable>,
) -> Result<bool, String> {
    write_agent_config(registry, state_directory, |document| {
        edit_agent_binding(document, field, name, row)
    })
}

pub(crate) fn write_harness_path(
    registry: &HarnessRegistry,
    state_directory: &Path,
    path: &str,
) -> Result<bool, String> {
    write_agent_config(registry, state_directory, |document| {
        let agent = editable_agent_table(document)?;
        if agent.get("harness_path").and_then(Item::as_str) == Some(path) {
            return Ok(false);
        }
        let mut value = Value::from(path);
        if let Some(previous) = agent.get("harness_path").and_then(Item::as_value) {
            *value.decor_mut() = previous.decor().clone();
        }
        agent.insert("harness_path", Item::Value(value));
        Ok(true)
    })
}

fn write_agent_config(
    registry: &HarnessRegistry,
    state_directory: &Path,
    edit: impl FnOnce(&mut DocumentMut) -> Result<bool, String>,
) -> Result<bool, String> {
    let path = state_directory.join(CONFIG_DOCUMENT_NAME);
    let source = read_config_source(&path)?;
    let mode = match &source {
        Some(_) => std::fs::metadata(&path)
            .map(|metadata| metadata.permissions().mode() & 0o7777)
            .map_err(|error| {
                format!(
                    "failed to inspect daemon config {}: {error}",
                    path.display()
                )
            })?,
        None => 0o600,
    };
    let source = source.unwrap_or_default();
    let invalid = |what: &str, error: String| {
        format!(
            "ConfigRejected: {what} daemon config {}: {error}",
            path.display()
        )
    };
    let mut document = source
        .parse::<DocumentMut>()
        .map_err(|error| invalid("the", format!("invalid TOML: {error}")))?;
    let changed = edit(&mut document).map_err(|error| invalid("the", error))?;
    let rendered = document.to_string();
    agent_harness_lines(registry, &rendered).map_err(|error| invalid("the rewritten", error))?;
    agent_terminal_lines(&rendered).map_err(|error| invalid("the rewritten", error))?;
    if rendered != source {
        publish_config(&path, rendered.as_bytes(), mode)?;
    }
    Ok(changed)
}

fn editable_agent_table(document: &mut DocumentMut) -> Result<&mut Table, String> {
    if document.get("agent").is_none() {
        document.insert("agent", Item::Table(Table::new()));
    }
    document
        .get_mut("agent")
        .and_then(Item::as_table_mut)
        .ok_or_else(|| "agent must be a table".to_owned())
}

/// Replace or append this name's row, or remove it; retain other rows and their comments.
fn edit_agent_binding(
    document: &mut DocumentMut,
    field: &str,
    name: &str,
    row: Option<InlineTable>,
) -> Result<bool, String> {
    if row.is_none()
        && document
            .get("agent")
            .and_then(Item::as_table)
            .is_none_or(|agent| agent.get(field).is_none())
    {
        return Ok(false);
    }
    let agent = editable_agent_table(document)?;
    if agent.get(field).is_none() {
        agent.insert(field, Item::Value(Value::Array(Array::new())));
    }
    let rows = agent
        .get_mut(field)
        .and_then(Item::as_array_mut)
        .ok_or_else(|| format!("agent.{field} must be an array"))?;
    let matching = rows
        .iter()
        .enumerate()
        .filter_map(|(index, value)| {
            value
                .as_inline_table()
                .and_then(|row| row.get("name"))
                .and_then(Value::as_str)
                .filter(|existing| *existing == name)
                .map(|_| index)
        })
        .collect::<Vec<_>>();
    let mut matching = matching.into_iter();
    let changed = match row {
        Some(row) => match matching.next() {
            Some(first) => {
                let row = Value::InlineTable(row);
                let changed =
                    !same_binding_value(rows.get(first).expect("matching binding row"), &row);
                rows.replace(first, row);
                changed
            }
            None => {
                rows.push(row);
                true
            }
        },
        None => false,
    };
    let removed = matching.len() != 0;
    for index in matching.rev() {
        rows.remove(index);
    }
    Ok(changed || removed)
}

/// Binding rows contain strings, ordered arrays and keyed inline tables.
fn same_binding_value(saved: &Value, requested: &Value) -> bool {
    match (saved, requested) {
        (Value::String(a), Value::String(b)) => a.value() == b.value(),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(a, b)| same_binding_value(a, b))
        }
        (Value::InlineTable(a), Value::InlineTable(b)) => {
            a.len() == b.len()
                && b.iter().all(|(key, value)| {
                    a.get(key)
                        .is_some_and(|saved| same_binding_value(saved, value))
                })
        }
        _ => false,
    }
}

pub(crate) fn admitted_binding_settings(
    config_directory: &Path,
    binding: &AgentHarnessBinding,
) -> Result<(engine::harness_adapter::HarnessSettings, std::path::PathBuf), AgentHarnessBindRejection>
{
    resolved_settings(
        &binding.declaration,
        config_directory,
        &binding.settings,
        binding.pool.is_some(),
    )
}

pub(crate) fn binding_home() -> Result<std::path::PathBuf, String> {
    std::env::var_os("HOME")
        .map(std::path::PathBuf::from)
        .ok_or_else(|| "the environment does not specify the user's home directory".to_owned())
}

fn resolved_settings(
    declaration: &DeclaredHarness,
    config_directory: &Path,
    values: &std::collections::BTreeMap<String, String>,
    pooled: bool,
) -> Result<(engine::harness_adapter::HarnessSettings, std::path::PathBuf), AgentHarnessBindRejection>
{
    let invalid = |reason| AgentHarnessBindRejection::InvalidSettings { reason };
    let unresolved = |reason| AgentHarnessBindRejection::Unresolved { reason };
    if pooled && declaration.session.is_none() {
        return Err(AgentHarnessBindRejection::Account(
            circular_protocol::rejection_code::RejectionReason::AccountPoolUnsupported,
        ));
    }
    let home = binding_home().map_err(unresolved)?;
    let settings = declaration
        .clause::<String>(|key| Ok(values.get(key).map(|value| value.as_str().into())))
        .map_err(invalid)?
        .resolve(&home, config_directory)
        .map_err(unresolved)?;
    settings.validate_state_paths().map_err(invalid)?;
    if let Some(invoke) = &declaration.invoke {
        use crate::cli_agent::CliHarnessAdapter;
        invoke
            .boundary()
            .resolve_settings(&settings)
            .map_err(invalid)?;
    }
    if let Some(session) = declaration.session.as_ref() {
        session.admit_settings(&settings).map_err(unresolved)?;
    }
    Ok((settings, home))
}

pub(crate) fn login_targets(
    harness: &DeclaredHarness,
    config_directory: &Path,
    harness_path: &crate::cli_agent::HarnessPath,
    program: Option<&Path>,
    settings: &std::collections::BTreeMap<String, String>,
    pool: Option<&circular_protocol::agent_harness_payload::HarnessPool>,
) -> Vec<engine::harness_login::LoginTarget> {
    let resolved = resolved_settings(harness, config_directory, settings, pool.is_some()).ok();
    engine::harness_login::LoginTarget::of(
        harness,
        harness_path,
        program,
        resolved
            .as_ref()
            .map(|(settings, home)| (settings, home.as_path())),
        config_directory,
        pool,
    )
}

pub(crate) fn default_settings(
    declaration: &DeclaredHarness,
) -> std::collections::BTreeMap<String, String> {
    harness_settings(declaration, &std::collections::BTreeMap::new()).unwrap_or_default()
}

pub(crate) fn admit_binding(
    config_directory: &Path,
    binding: &AgentHarnessBinding,
) -> Result<engine::harness_adapter::HarnessSettings, AgentHarnessBindRejection> {
    let (settings, home) = admitted_binding_settings(config_directory, binding)?;
    if let Some(pool) = &binding.pool
        && let Some(session) = binding.declaration.session.as_ref()
    {
        session
            .admit_pool(binding.program(), config_directory, &home, &settings, pool)
            .map_err(AgentHarnessBindRejection::Account)?;
    }
    Ok(settings)
}

pub(crate) fn agent_binding_material(
    config_directory: &Path,
    runtime_directory: &Path,
    deadline: std::time::Duration,
    binding: &AgentHarnessBinding,
    harness_path: &crate::cli_agent::HarnessPath,
) -> Result<(AgentHarnessName, engine::execution_profile::HarnessBinding), AgentHarnessBindRejection>
{
    let unresolved = |reason| AgentHarnessBindRejection::Unresolved { reason };
    let name = AgentHarnessName::try_from_normalized(binding.name())
        .map_err(|e| unresolved(e.to_string()))?;
    let declaration = &binding.declaration;
    let (settings, home) = admitted_binding_settings(config_directory, binding)?;
    let invoke = if circular_actors::agent_actor::AgentTransport::ALL
        .into_iter()
        .any(|transport| {
            declaration.runner(transport) == Some(engine::harness_adapter::Runner::Invoke)
        }) {
        let mut spec = engine::CliHarnessSpec::for_declaration(
            declaration,
            binding.program.as_path().to_path_buf(),
            config_directory.to_path_buf(),
            runtime_directory.join("workspace"),
            deadline,
            home.clone(),
            settings.clone(),
        )
        .ok_or_else(|| unresolved(format!("agent harness {:?} has no adapter", binding.name())))?;
        spec.harness_path = Some(harness_path.clone());
        let contact_log = runtime_directory.join(AGENT_CONTACT_LOG);
        let factory: engine::execution_profile::AgentExecutorFactory =
            std::sync::Arc::new(move |execution| {
                let diagnostics = execution.diagnostics();
                let contact_log = contact_log.clone();
                let mut bound_spec = spec.clone();
                if let Some(profile_state) = execution.state_directory() {
                    bound_spec.set_state(profile_state.to_path_buf());
                }
                Box::new(
                    engine::CliAgentExecutor::new(bound_spec).with_contact_witness(
                        move |has_provider_session| {
                            append_agent_contact(
                                &contact_log,
                                if has_provider_session {
                                    "session=yes"
                                } else {
                                    "session=no"
                                },
                                &diagnostics,
                            );
                        },
                    ),
                )
                    as Box<dyn circular_runtime::Interpreter<circular_runtime::EffectId> + Send>
            });
        Some(factory)
    } else {
        None
    };
    let session = declaration
        .session
        .as_ref()
        .map(|d| {
            let mut session = engine::harness_session::SessionBinding::new(
                d,
                binding.program.as_path().to_path_buf(),
                config_directory.to_path_buf(),
                runtime_directory.to_path_buf(),
                home.clone(),
                settings.clone(),
                deadline,
            )
            .map_err(unresolved)?;
            session.harness_path = Some(harness_path.clone());
            session
                .with_pool(binding.pool.clone())
                .map_err(AgentHarnessBindRejection::Account)
        })
        .transpose()?;
    let endpoint = declaration
        .endpoint()
        .map(|endpoint| endpoint.factory(&settings, session.as_ref()))
        .transpose()
        .map_err(unresolved)?;
    let invoke_checks_version = invoke.is_some();
    Ok((
        name,
        engine::execution_profile::HarnessBinding {
            session,
            invoke,
            invoke_checks_version,
            endpoint,
            program: Some(binding.program.clone()),
            version: declaration.version.clone(),
            harness_path: Some(harness_path.clone()),
            state: Some(config_directory.to_path_buf()),
            home: Some(home),
            settings: binding.settings.clone(),
        },
    ))
}

pub(crate) fn check_harness_version(
    declaration: &DeclaredHarness,
    program: &Path,
    harness_path: Option<&str>,
    state: &Path,
) -> Result<(), AgentHarnessBindRejection> {
    use circular_protocol::agent_harness_payload::HarnessVersionStatus;
    let home = binding_home().map_err(|reason| AgentHarnessBindRejection::Unresolved { reason })?;
    if let Some(probed) = declaration
        .version()
        .map(|v| v.refresh(program, harness_path, state, &home))
        && probed.status == HarnessVersionStatus::Unsupported
    {
        return Err(AgentHarnessBindRejection::VersionUnsupported {
            name: declaration.name().to_owned(),
            program: program.display().to_string(),
            installed: probed.installed.unwrap_or_default(),
            minimum: probed.minimum.unwrap_or_default(),
            update: probed.update,
        });
    }
    Ok(())
}

pub(crate) struct DetectedHarness {
    pub(crate) declaration: std::sync::Arc<DeclaredHarness>,
    pub(crate) program: Option<std::path::PathBuf>,
    pub(crate) version: Option<circular_protocol::agent_harness_payload::HarnessVersion>,
    pub(crate) settings: circular_core::Value,
}

pub(crate) fn detected_agent_harnesses(
    registry: &HarnessRegistry,
    directory: &Path,
) -> Result<HarnessConfig<DetectedHarness>, String> {
    detected_agent_harnesses_for(registry.accepted_agent_harnesses(), directory)
}

fn detected_agent_harnesses_for<'a>(
    declarations: impl IntoIterator<Item = &'a std::sync::Arc<DeclaredHarness>>,
    directory: &Path,
) -> Result<HarnessConfig<DetectedHarness>, String> {
    use circular_protocol::agent_harness_payload::HarnessVersionStatus;

    let path = directory.join(CONFIG_DOCUMENT_NAME);
    let source = read_config_source(&path)?.unwrap_or_default();
    let document = parse_config_document(&source)?;
    let harness_path = harness_path(document.get("agent").map(agent_table).transpose()?)?;
    let home = binding_home()?;
    let mut path_dirs = Vec::new();
    let mut seen_dirs = std::collections::BTreeSet::new();
    for dir in harness_path.iter().flat_map(std::env::split_paths) {
        if dir.is_absolute() && seen_dirs.insert(dir.clone()) {
            path_dirs.push(dir);
        }
    }
    if let Some(ambient) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&ambient) {
            if dir.is_absolute() && dir.is_dir() && seen_dirs.insert(dir.clone()) {
                path_dirs.push(dir);
            }
        }
    }
    let declarations: Vec<_> = declarations.into_iter().collect();
    let detect_one =
        |declaration: &std::sync::Arc<DeclaredHarness>| -> Result<DetectedHarness, String> {
            let candidates = declaration
                .candidates(&home)
                .map_err(|error| error.to_string())?;
            let mut binary_names = Vec::new();
            for name in candidates
                .iter()
                .filter_map(|candidate| candidate.file_name())
            {
                if !binary_names.iter().any(|existing| existing == name) {
                    binary_names.push(name.to_os_string());
                }
            }
            if binary_names.is_empty() {
                binary_names.push(std::ffi::OsString::from(declaration.name()));
            }
            let searched = path_dirs
                .iter()
                .flat_map(|dir| binary_names.iter().map(move |name| dir.join(name)));
            let mut seen_programs = std::collections::BTreeSet::new();
            let mut chosen = None;
            let mut unknown_fallback = None;
            let mut unsupported_fallback = None;
            for candidate in candidates.into_iter().chain(searched) {
                let Some(text) = candidate.to_str() else {
                    continue;
                };
                let Ok(normalized) = harness_program(text) else {
                    continue;
                };
                let program_path = normalized.as_path().to_owned();
                if !seen_programs.insert(program_path.clone()) {
                    continue;
                }
                let version = declaration
                    .version()
                    .map(|v| v.probe(&program_path, harness_path.as_deref(), directory, &home));
                match version.as_ref().map(|v| v.status) {
                    Some(HarnessVersionStatus::Unknown) => {
                        unknown_fallback.get_or_insert((program_path, version));
                    }
                    Some(HarnessVersionStatus::Unsupported) => {
                        unsupported_fallback.get_or_insert((program_path, version));
                    }
                    Some(HarnessVersionStatus::Compatible) | None => {
                        chosen = Some((program_path, version));
                        break;
                    }
                }
            }
            let (program, version) = match chosen.or(unknown_fallback).or(unsupported_fallback) {
                Some((program, version)) => (Some(program), version),
                None => (None, None),
            };
            Ok(DetectedHarness {
                declaration: declaration.clone(),
                program,
                version,
                settings: declaration.choice_settings_value(&home, directory)?,
            })
        };
    let rows = std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(declarations.len());
        let mut inline_results = Vec::new();
        for (idx, &declaration) in declarations.iter().enumerate() {
            match std::thread::Builder::new()
                .spawn_scoped(scope, move || (idx, detect_one(declaration)))
            {
                Ok(handle) => handles.push(handle),
                Err(_) => inline_results.push((idx, detect_one(declaration))),
            }
        }
        for handle in handles {
            match handle.join() {
                Ok(res) => inline_results.push(res),
                Err(_) => return Err("harness candidate probe worker panicked".to_owned()),
            }
        }
        inline_results.sort_by_key(|(idx, _)| *idx);
        inline_results
            .into_iter()
            .map(|(_, res)| res)
            .collect::<Result<Vec<_>, String>>()
    })?;
    Ok(HarnessConfig { harness_path, rows })
}

fn publish_config(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let temporary = path.with_file_name(format!(
        ".{CONFIG_DOCUMENT_NAME}.{}.tmp",
        std::process::id()
    ));
    let published = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)
            .map_err(|error| {
                format!(
                    "failed to create temporary daemon config {}: {error}",
                    temporary.display()
                )
            })?;
        file.write_all(bytes).map_err(|error| {
            format!(
                "failed to write temporary daemon config {}: {error}",
                temporary.display()
            )
        })?;
        file.sync_all().map_err(|error| {
            format!(
                "failed to sync temporary daemon config {}: {error}",
                temporary.display()
            )
        })?;
        std::fs::rename(&temporary, path).map_err(|error| {
            format!(
                "failed to publish daemon config {}: {error}",
                path.display()
            )
        })
    })();
    if published.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    published
}

fn parse_daemon_config(source: &str) -> Result<DaemonConfig, String> {
    let document = source
        .parse::<DocumentMut>()
        .map_err(|error| format!("invalid TOML: {error}"))?;
    reject_unknown_table(
        document.as_table(),
        "root",
        &[
            "agent",
            "process",
            "notify",
            "runtime_arrivals",
            "journal",
            "secrets",
            "effects",
        ],
    )?;

    if let Some(item) = document.get("journal") {
        let table = required_table(item, "journal")?;
        reject_unknown_table(table, "journal", &[])?;
    }

    let mut defaults_used = Vec::new();
    let (process_deadline, process_max_concurrent, process_queue_capacity) =
        parse_process(document.get("process"), &mut defaults_used)?;
    let notification_http_timeout = parse_notify(document.get("notify"), &mut defaults_used)?;
    let runtime_arrival_limits =
        parse_runtime_arrivals(document.get("runtime_arrivals"), &mut defaults_used)?;
    let (effect_retry, effect_retry_defaulted) = parse_effects(document.get("effects"))?;
    let secret_custody = document
        .get("secrets")
        .map(parse_secrets)
        .transpose()?
        .unwrap_or(SecretCustody::Automatic);

    Ok(DaemonConfig {
        secret_custody,
        process_deadline,
        process_max_concurrent,
        process_queue_capacity,
        notification_http_timeout,
        runtime_arrival_limits,
        defaults_used,
        effect_retry,
        effect_retry_defaulted,
    })
}

fn parse_effects(
    item: Option<&Item>,
) -> Result<(engine::effect_retry::RetrySchedule, bool), String> {
    let key = circular_actors::retry_config::RETRY_FIELD;
    let Some(item) = item else {
        return Ok((engine::effect_retry::RetrySchedule::creator_default(), true));
    };
    let table = required_table(item, "effects")?;
    reject_unknown_table(table, "effects", &[key])?;
    let Some(value) = table.get(key) else {
        return Ok((engine::effect_retry::RetrySchedule::creator_default(), true));
    };
    let refused = || {
        format!(
            "effects.{key}: ConfigRejected (expected an array of whole milliseconds, each at least 1)"
        )
    };
    let items = value.as_array().ok_or_else(refused)?;
    let value = circular_core::Value::array(items.iter().map(|item| match item.as_integer() {
        Some(ms) => circular_core::Value::Int(ms),
        None => circular_core::Value::Null,
    }));
    let waits = circular_actors::retry_config::schedule(&value).map_err(|_| refused())?;
    Ok((
        engine::effect_retry::RetrySchedule::from_checked_ms(waits),
        false,
    ))
}

fn parse_runtime_arrivals(
    item: Option<&Item>,
    defaults_used: &mut Vec<OperatingDefault>,
) -> Result<RuntimeArrivalLimits, String> {
    let table = item
        .map(|item| required_table(item, "runtime_arrivals"))
        .transpose()?;
    if let Some(table) = table {
        reject_unknown_table(
            table,
            "runtime_arrivals",
            &[
                ARRIVALS_MAX_MIB.key,
                ARRIVALS_MAX_RECORDS.key,
                TOTAL_MAX_MIB.key,
            ],
        )?;
    }
    let arrivals_max_mib = operating_value(table, ARRIVALS_MAX_MIB, defaults_used)?;
    let arrivals_max_records = operating_value(table, ARRIVALS_MAX_RECORDS, defaults_used)?;
    let total_max_mib = operating_value(table, TOTAL_MAX_MIB, defaults_used)?;
    RuntimeArrivalLimits::from_mib(arrivals_max_mib, arrivals_max_records, total_max_mib)
}

fn agent_table(item: &Item) -> Result<&Table, String> {
    let table = required_table(item, "agent")?;
    reject_unknown_table(table, "agent", &["harnesses", "terminals", "harness_path"])?;
    Ok(table)
}

fn parse_agent(
    registry: &HarnessRegistry,
    table: &Table,
) -> Result<Vec<Result<AgentHarnessBinding, String>>, String> {
    let Some(harnesses) = table.get("harnesses") else {
        return Ok(Vec::new());
    };
    let harnesses = harnesses
        .as_array()
        .ok_or_else(|| "agent.harnesses must be an array".to_owned())?;
    Ok(harnesses
        .iter()
        .enumerate()
        .map(|(index, value)| parse_agent_harness(registry, index, value))
        .collect())
}

fn harness_settings(
    declaration: &DeclaredHarness,
    authored: &std::collections::BTreeMap<String, String>,
) -> Result<std::collections::BTreeMap<String, String>, String> {
    let name = declaration.name();
    for key in authored.keys() {
        if !declaration.setting_keys().any(|declared| declared == key) {
            let keys = declaration
                .setting_keys()
                .map(circular_core::spelling::Quoted)
                .collect::<Vec<_>>();
            return Err(format!(
                "unknown harness setting {name}.{key} ({})",
                circular_core::spelling::allowed(&keys)
            ));
        }
    }
    Ok(declaration
        .clause::<String>(|key| Ok(authored.get(key).map(|value| value.as_str().into())))?
        .values()
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect())
}

fn parse_agent_harness(
    registry: &HarnessRegistry,
    index: usize,
    value: &Value,
) -> Result<AgentHarnessBinding, String> {
    let path = format!("agent.harnesses[{index}]");
    let harness = value
        .as_inline_table()
        .ok_or_else(|| format!("{path} must be an inline table {{ name, program }}"))?;

    let name = required_inline_string(harness, "name", &format!("{path}.name"))?;
    let Some(declaration) = registry.get(name) else {
        return Err(format!(
            "unknown agent harness in {path}.name (allowed: {}): {name}",
            registry
                .accepted_agent_harnesses()
                .map(|h| h.name())
                .collect::<Vec<_>>()
                .join("·")
        ));
    };
    let authored = harness
        .iter()
        .filter(|(key, _)| !["name", "program", "pool"].contains(key))
        .map(|(key, value)| {
            let value = value
                .as_str()
                .ok_or_else(|| format!("{path}.{key} must be a string"))?;
            Ok((key.to_owned(), value.to_owned()))
        })
        .collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
    let settings = harness_settings(declaration, &authored)?;
    let program = normalized_path(
        required_inline_string(harness, "program", &format!("{path}.program"))?,
        &format!("{path}.program"),
    )?;
    Ok(AgentHarnessBinding {
        declaration: declaration.clone(),
        program,
        settings,
        authored,
        pool: harness.get("pool").map(parse_pool).transpose()?,
    })
}

fn parse_pool(
    value: &Value,
) -> Result<circular_protocol::agent_harness_payload::HarnessPool, String> {
    use circular_protocol::agent_harness_payload::{HarnessAccount, HarnessPool, HarnessRotation};
    let table = value
        .as_inline_table()
        .ok_or("pool must be an inline table")?;
    if table
        .iter()
        .any(|(k, _)| !["accounts", "policy"].contains(&k))
    {
        return Err("unknown pool setting".into());
    }
    let named = match table.get("policy") {
        None => None,
        Some(value) => Some(value.as_str().ok_or("invalid pool policy")?),
    };
    let policy = HarnessRotation::from_input(named).ok_or("invalid pool policy")?;
    let accounts = table
        .get("accounts")
        .and_then(Value::as_array)
        .ok_or("pool.accounts must be an array")?
        .iter()
        .map(|v| {
            let row = v
                .as_inline_table()
                .ok_or("account must be an inline table")?;
            if row.iter().any(|(k, _)| !["id", "home"].contains(&k)) {
                return Err("unknown account setting".to_owned());
            }
            Ok(HarnessAccount {
                id: required_inline_string(row, "id", "pool.accounts.id")?.into(),
                home: required_inline_string(row, "home", "pool.accounts.home")?.into(),
            })
        })
        .collect::<Result<_, String>>()?;
    let pool = HarnessPool { accounts, policy };
    engine::harness_adapter::accounts::validate(&pool)
        .map_err(|reason| reason.message().to_owned())?;
    Ok(pool)
}
fn pool_toml(pool: &circular_protocol::agent_harness_payload::HarnessPool) -> Value {
    let mut table = toml_edit::InlineTable::new();
    table.insert("policy", Value::from(pool.policy.as_str()));
    let mut accounts = toml_edit::Array::new();
    for account in &pool.accounts {
        let mut row = toml_edit::InlineTable::new();
        row.insert("id", Value::from(account.id.as_str()));
        row.insert("home", Value::from(account.home.as_str()));
        accounts.push(row);
    }
    table.insert("accounts", Value::Array(accounts));
    Value::InlineTable(table)
}

fn parse_process(
    item: Option<&Item>,
    defaults_used: &mut Vec<OperatingDefault>,
) -> Result<
    (
        std::time::Duration,
        std::num::NonZeroUsize,
        Option<std::num::NonZeroUsize>,
    ),
    String,
> {
    let table = item
        .map(|item| required_table(item, "process"))
        .transpose()?;
    if let Some(table) = table {
        reject_unknown_table(
            table,
            "process",
            &[
                PROCESS_DEADLINE_SECS.key,
                PROCESS_MAX_CONCURRENT.key,
                "queue_capacity",
            ],
        )?;
    }
    let deadline = std::time::Duration::from_secs(operating_value(
        table,
        PROCESS_DEADLINE_SECS,
        defaults_used,
    )?);
    let max_concurrent_raw = operating_value(table, PROCESS_MAX_CONCURRENT, defaults_used)?;
    let max_concurrent = usize::try_from(max_concurrent_raw)
        .ok()
        .and_then(std::num::NonZeroUsize::new)
        .ok_or_else(|| "process.max_concurrent must be a positive integer".to_owned())?;
    let queue_capacity = table
        .and_then(|table| table.get("queue_capacity"))
        .map(|value| {
            value
                .as_integer()
                .and_then(|value| usize::try_from(value).ok())
                .and_then(std::num::NonZeroUsize::new)
                .ok_or_else(|| "process.queue_capacity must be a positive integer".to_owned())
        })
        .transpose()?;
    Ok((deadline, max_concurrent, queue_capacity))
}

fn parse_notify(
    item: Option<&Item>,
    defaults_used: &mut Vec<OperatingDefault>,
) -> Result<std::time::Duration, String> {
    let table = item
        .map(|item| required_table(item, "notify"))
        .transpose()?;
    if let Some(table) = table {
        reject_unknown_table(table, "notify", &[NOTIFY_HTTP_TIMEOUT_SECS.key])?;
    }
    let timeout = std::time::Duration::from_secs(operating_value(
        table,
        NOTIFY_HTTP_TIMEOUT_SECS,
        defaults_used,
    )?);
    Ok(timeout)
}

pub(crate) fn project_text(project: &[u8; 32]) -> String {
    project.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn parse_secrets(item: &Item) -> Result<SecretCustody, String> {
    let table = required_table(item, "secrets")?;
    reject_unknown_table(table, "secrets", &["custody"])?;
    let custody = table
        .get("custody")
        .and_then(Item::as_inline_table)
        .ok_or_else(|| "secrets.custody must be an inline table".to_owned())?;
    reject_unknown_inline(
        custody,
        "secrets.custody",
        &["keychain", "kek_file", "file_vault_v0"],
    )?;
    match (
        custody.get("keychain"),
        custody.get("kek_file"),
        custody.get("file_vault_v0"),
    ) {
        (Some(keychain), None, None) => {
            let keychain = keychain
                .as_inline_table()
                .ok_or_else(|| "secrets.custody.keychain must be an inline table".to_owned())?;
            reject_unknown_inline(keychain, "secrets.custody.keychain", &["account"])?;
            let account =
                required_inline_string(keychain, "account", "secrets.custody.keychain.account")?;
            if account.is_empty() {
                return Err("secrets.custody.keychain.account must not be empty".to_owned());
            }
            Err(
                "secrets.custody.keychain cannot resolve daemon credentials. Persistent daemon authorization and evidence of background operation are missing. File vault fallback is disabled."
                    .to_owned(),
            )
        }
        (None, Some(kek_file), None) => {
            let kek_file = kek_file
                .as_inline_table()
                .ok_or_else(|| "secrets.custody.kek_file must be an inline table".to_owned())?;
            reject_unknown_inline(kek_file, "secrets.custody.kek_file", &["path", "mode"])?;
            normalized_path(
                required_inline_string(kek_file, "path", "secrets.custody.kek_file.path")?,
                "secrets.custody.kek_file.path",
            )?;
            let mode = required_inline_string(kek_file, "mode", "secrets.custody.kek_file.mode")?;
            if mode != "0600" {
                return Err("secrets.custody.kek_file.mode must be \"0600\"".to_owned());
            }
            Err(
                "secrets.custody.kek_file cannot resolve daemon credentials. It lacks a source of sealed encrypted envelopes, an authenticated codec and a way to open keys under OS protection. File vault fallback is disabled."
                    .to_owned(),
            )
        }
        (None, None, Some(compatibility)) => {
            let compatibility = compatibility.as_inline_table().ok_or_else(|| {
                "secrets.custody.file_vault_v0 must be an empty inline table".to_owned()
            })?;
            reject_unknown_inline(compatibility, "secrets.custody.file_vault_v0", &[])?;
            Ok(SecretCustody::FileVaultV0)
        }
        (None, None, None) => Err("secrets.custody must specify a custody method".to_owned()),
        _ => Err(
            "secrets.custody must select exactly one of keychain, kek_file, and file_vault_v0"
                .to_owned(),
        ),
    }
}

fn normalized_path(raw: &str, path: &str) -> Result<NormalizedPath, String> {
    NormalizedPath::new(raw)
        .map_err(|error| format!("failed to normalize program path {raw:?} in {path}: {error}"))
}

fn required_table<'a>(item: &'a Item, path: &str) -> Result<&'a Table, String> {
    item.as_table()
        .ok_or_else(|| format!("{path} must be a table"))
}

fn required_inline_string<'a>(
    table: &'a InlineTable,
    key: &str,
    path: &str,
) -> Result<&'a str, String> {
    table
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{path} must be a string"))
}

fn operating_value(
    table: Option<&Table>,
    default: OperatingDefault,
    defaults_used: &mut Vec<OperatingDefault>,
) -> Result<u64, String> {
    let Some(value) = table.and_then(|table| table.get(default.key)) else {
        defaults_used.push(default);
        return Ok(default.value);
    };
    let path = default.path();
    let value = value
        .as_integer()
        .ok_or_else(|| format!("{path} must be a positive integer"))?;
    u64::try_from(value)
        .ok()
        .filter(|value| *value != 0)
        .ok_or_else(|| format!("{path} must be an integer greater than zero"))
}

fn reject_unknown_table(table: &Table, path: &str, allowed: &[&str]) -> Result<(), String> {
    for (key, _) in table.iter() {
        if !allowed.contains(&key) {
            return Err(format!("unknown config key {path}.{key}"));
        }
    }
    Ok(())
}

fn reject_unknown_inline(table: &InlineTable, path: &str, allowed: &[&str]) -> Result<(), String> {
    for (key, _) in table.iter() {
        if !allowed.contains(&key) {
            return Err(format!("unknown config key {path}.{key}"));
        }
    }
    Ok(())
}

pub(crate) fn stand_root_workspace(runtime_directory: &Path) -> Result<NormalizedPath, String> {
    let workspace = runtime_directory.join("workspace");
    match std::fs::symlink_metadata(&workspace) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(
                DaemonStartError::StateDirectory(StateDirectoryRejection::NotADirectory {
                    path: workspace.clone(),
                })
                .to_string(),
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&workspace).map_err(|error| {
                format!(
                    "failed to create filesystem executor workspace {}: {error}",
                    workspace.display()
                )
            })?;
        }
        Err(error) => {
            return Err(
                DaemonStartError::StateDirectory(StateDirectoryRejection::Unreadable {
                    path: workspace.clone(),
                    source: error.to_string(),
                })
                .to_string(),
            );
        }
    }
    NormalizedPath::new(&workspace).map_err(|error| {
        format!(
            "failed to normalize filesystem executor workspace {}: {error}",
            workspace.display()
        )
    })
}

#[derive(Clone)]
pub(crate) struct ExecutionMaterials {
    effect_retry: engine::effect_retry::RetrySchedule,
    process_deadline: std::time::Duration,
    notification_http_timeout: std::time::Duration,
    config_defaults: Vec<(String, u64)>,
    secret_vault: Option<std::sync::Arc<engine::SecretVault>>,
    secrets_root: Option<std::path::PathBuf>,
    process: engine::execution_profile::ProcessExecutorConfig,
    reference_agent_harness: Option<AgentHarnessName>,
    boot_id: [u8; 16],
}

pub(crate) fn execution_materials(
    state_directory: &Path,
    config: &DaemonConfig,
    secret_vault: Option<std::sync::Arc<engine::SecretVault>>,
    reference_agent_harness: bool,
) -> Result<ExecutionMaterials, String> {
    let process_deadline = config.process_deadline;
    let process = engine::execution_profile::ProcessExecutorConfig {
        max_output_bytes: 64 * 1024,
        deadline: process_deadline,
        max_concurrent: config.process_max_concurrent,
        queue_capacity: config.process_queue_capacity,
    };
    let reference_agent_harness = reference_agent_harness
        .then(|| {
            AgentHarnessName::try_from_normalized(REFERENCE_AGENT_HARNESS)
                .map_err(|error| format!("invalid reference harness name: {error}"))
        })
        .transpose()?;
    let mut boot_id = [0; 16];
    getrandom::fill(&mut boot_id)
        .map_err(|_| "could not get randomness from the operating system for the daemon boot ID")?;
    Ok(ExecutionMaterials {
        effect_retry: config.effect_retry.clone(),
        process_deadline,
        notification_http_timeout: config.notification_http_timeout,
        config_defaults: config
            .defaults_used
            .iter()
            .map(|default| (default.path(), default.value))
            .collect(),
        secret_vault,
        secrets_root: Some(state_directory.join("secrets")),
        process,
        reference_agent_harness,
        boot_id,
    })
}

impl ExecutionMaterials {
    /// Test assemblies' materials: the empty document, no vault, no reference harness.
    #[cfg(test)]
    pub(crate) fn for_test() -> Self {
        let mut materials = execution_materials(
            Path::new("/"),
            &parse_daemon_config("").expect("the empty document"),
            None,
            false,
        )
        .expect("test materials");
        materials.secrets_root = None;
        materials
    }

    pub(crate) fn config_defaults(&self) -> Vec<(Box<str>, u64)> {
        self.config_defaults
            .iter()
            .map(|(key, value)| (key.clone().into_boxed_str(), *value))
            .collect()
    }

    pub(crate) fn process(&self) -> Option<&engine::execution_profile::ProcessExecutorConfig> {
        Some(&self.process)
    }

    pub(crate) fn root_profile(
        &self,
        diagnostics: crate::diagnostics::Diagnostics,
        site: &Path,
    ) -> ProductExecutionProfile {
        let mut execution = ProductExecutionProfile::with_diagnostics(diagnostics.clone())
            .with_boot_id(self.boot_id)
            .with_effect_retry(self.effect_retry.clone())
            .with_agent_deadline(self.process_deadline)
            .with_notify_http_timeout(self.notification_http_timeout)
            .with_config_defaults(self.config_defaults.iter().cloned())
            .with_secret_vault(self.secret_vault.clone());
        if let Some(secrets_root) = &self.secrets_root {
            execution = execution.with_secrets_root(secrets_root.clone());
        }
        if let Some(harness) = &self.reference_agent_harness {
            let contact_log = site.join(AGENT_CONTACT_LOG);
            execution = execution.with_memory_peer_adapter();
            diagnostics.send(format!(
                "circular-daemon: agent harness {REFERENCE_AGENT_HARNESS:?} — explicitly enabled \
                 deterministic reference executor, not an actual provider — contacts at {}",
                contact_log.display()
            ));
            execution = execution
                .with_agent_executor(
                    harness.clone(),
                    std::sync::Arc::new(move |execution| {
                        let diagnostics = execution.diagnostics();
                        let contact_log = contact_log.clone();
                        Box::new(
                            engine::ReferenceAgentExecutor::new(
                                engine::ReferenceAgentContacts::new(),
                            )
                            .with_witness(move |ordinal| {
                                append_agent_contact(
                                    &contact_log,
                                    &ordinal.to_string(),
                                    &diagnostics,
                                );
                            }),
                        )
                            as Box<
                                dyn circular_runtime::Interpreter<circular_runtime::EffectId>
                                    + Send,
                            >
                    }),
                )
                .expect("a fresh root profile holds no other agent harness");
        }
        execution
    }
}

pub(crate) fn secret_vault_from_state(
    daemon: &ClaimedOwnerLocalDaemon,
    config: &DaemonConfig,
) -> Result<Option<std::sync::Arc<engine::SecretVault>>, String> {
    load_secret_vault(daemon.state_directory(), config.secret_custody)
}

fn load_secret_vault(
    state_directory: &Path,
    custody: SecretCustody,
) -> Result<Option<std::sync::Arc<engine::SecretVault>>, String> {
    let root = state_directory.join("secrets");
    match engine::SecretVault::load(&root) {
        Ok(vault) => {
            eprintln!(
                "circular-daemon: file_vault_v0 custody active, {} secret vault resources",
                vault.len()
            );
            Ok(Some(std::sync::Arc::new(vault)))
        }
        Err(engine_secrets::SecretVaultError::RootMissing) => match custody {
            SecretCustody::Automatic => Ok(None),
            SecretCustody::FileVaultV0 => {
                Err("secrets.custody.file_vault_v0 requires the secret vault directory".to_owned())
            }
        },
        Err(error) => Err(format!("failed to load secret vault: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct FixtureDirectory(PathBuf);

    impl FixtureDirectory {
        fn new() -> Self {
            let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "circular-daemon-config-{}-{sequence}",
                std::process::id()
            ));
            std::fs::create_dir(&path).expect("config fixture root");
            Self(path)
        }

        fn config(&self, source: &str, mode: u32) {
            let path = self.0.join(CONFIG_DOCUMENT_NAME);
            std::fs::write(&path, source).expect("config fixture document");
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                .expect("config fixture mode");
        }
    }

    impl Drop for FixtureDirectory {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn harness_endpoint_settings_are_shared_by_file_and_command() {
        let source = "[agent]\nharnesses = [{ name = \"claude\", program = \"/bin/sh\", socket_dir = \"{state}/custom-sockets\" }]";
        let bindings = agent_section(source).unwrap();
        let authored = std::collections::BTreeMap::from([(
            "socket_dir".to_owned(),
            "{state}/custom-sockets".to_owned(),
        )]);
        let fixture_state = FixtureDirectory::new();
        let command = admit_agent_harness(
            &HarnessRegistry::default(),
            "claude".to_owned(),
            Some("/bin/sh".to_owned()),
            authored,
            None,
            &fixture_state.0,
        )
        .unwrap()
        .unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &bindings[0].declaration,
            &command.declaration
        ));
        assert_eq!(bindings[0].program(), command.program());
        assert_eq!(bindings[0].settings(), command.settings());
        assert_eq!(bindings[0].authored_settings(), command.authored_settings());
        assert_eq!(bindings[0].pool, command.pool);
        assert_eq!(command.settings()["sessions_dir"], "~/.claude/sessions");
        assert_eq!(command.settings()["socket_dir"], "{state}/custom-sockets");
        assert_eq!(command.settings()["display_name"], "circular");
        assert_eq!(command.settings()["from_mode"], "prompting");
        let declaration = engine::harness_adapter::declaration("claude").unwrap();
        let clause = declaration
            .clause::<String>(|key| {
                Ok(command
                    .settings()
                    .get(key)
                    .map(|value| value.as_str().into()))
            })
            .unwrap();
        let resolved = clause
            .resolve(Path::new("/home/example"), Path::new("/state"))
            .unwrap();
        assert_eq!(
            resolved.path("socket_dir"),
            Path::new("/state/custom-sockets")
        );
        assert_eq!(
            resolved.path("sessions_dir"),
            Path::new("/home/example/.claude/sessions")
        );
        for binding in [&bindings[0], &command] {
            let (_, material) = agent_binding_material(
                Path::new("/daemon-config"),
                Path::new("/pipeline-runtime"),
                std::time::Duration::from_secs(1),
                binding,
                &tokio::sync::watch::channel(None).1,
            )
            .unwrap();
            let session = material.session.unwrap();
            assert_eq!(session.config_directory, Path::new("/daemon-config"));
            assert_eq!(session.workspace, Path::new("/pipeline-runtime/workspace"));
            assert_eq!(
                session.settings.path("socket_dir"),
                Path::new("/daemon-config/custom-sockets")
            );
        }
    }

    #[test]
    fn harness_endpoint_path_expansion_preserves_home_and_text_boundaries() {
        let source = "[agent]\nharnesses = [{ name = \"claude\", program = \"/bin/sh\", sessions_dir = \"~\", socket_dir = \"~backup/x\", display_name = \"~\" }]";
        let bindings = agent_section(source).unwrap();
        let declaration = engine::harness_adapter::declaration("claude").unwrap();
        let clause = declaration
            .clause::<String>(|key| {
                Ok(bindings[0]
                    .settings()
                    .get(key)
                    .map(|value| value.as_str().into()))
            })
            .unwrap();
        let resolved = clause
            .resolve(Path::new("/home/example"), Path::new("/state"))
            .unwrap();
        assert_eq!(resolved.path("sessions_dir"), Path::new("/home/example"));
        assert_eq!(resolved.path("socket_dir"), Path::new("~backup/x"));
        assert_eq!(resolved.text("display_name").unwrap(), "~");
    }

    #[test]
    fn harness_settings_reject_retired_tables_and_undeclared_settings() {
        assert!(parse_daemon_config("[[peer.adapter]]\nname = \"claude\"").is_err());
        for row in [
            "{ name = \"codex\", program = \"/bin/sh\", socket_dir = \"/tmp\" }",
            "{ name = \"claude\", program = \"/bin/sh\", sessions_dir = 1 }",
            "{ name = \"claude\", program = \"/bin/sh\", unknown = \"x\" }",
        ] {
            assert!(
                agent_section(&format!("[agent]\nharnesses = [{row}]")).is_err(),
                "{row}"
            );
        }
        let fixture_state = FixtureDirectory::new();
        assert!(
            admit_agent_harness(
                &HarnessRegistry::default(),
                "codex".to_owned(),
                Some("/bin/sh".to_owned()),
                std::collections::BTreeMap::from([("socket_dir".to_owned(), "/tmp".to_owned())]),
                None,
                &fixture_state.0,
            )
            .is_err()
        );
    }

    #[test]
    fn daemon_approval_configuration_is_rejected_without_a_compatibility_path() {
        assert!(parse_daemon_config("").is_ok());
        for source in [
            "[approval]",
            "[approval]\nrequired = []",
            "[approval]\nrequired = [\"spawn\"]",
        ] {
            let error = parse_daemon_config(source)
                .err()
                .expect("old approval table must be rejected");
            assert!(error.contains("approval"), "{error}");
        }
    }

    fn agent_section(source: &str) -> Result<Vec<AgentHarnessBinding>, String> {
        agent_harness_lines(&HarnessRegistry::default(), source)?
            .rows
            .into_iter()
            .collect()
    }

    fn refusal(source: &str) -> Option<String> {
        parse_daemon_config(source)
            .err()
            .or_else(|| agent_section(source).err())
    }

    #[test]
    fn reference_harness_is_not_a_config_key() {
        let absent = agent_section("[agent]\n").expect("an empty agent table is valid");
        assert!(absent.is_empty());
        for value in ["true", "false", "\"true\""] {
            let error = agent_section(&format!("[agent]\nreference = {value}\n"))
                .err()
                .expect("reference is an unknown config key regardless of value");
            assert!(error.contains("agent.reference"), "{error}");
            assert!(error.contains("unknown"), "{error}");
        }

        let error = agent_section("[agent]\nharnesses = [{ name = \"codex\" }]\n")
            .err()
            .expect("a missing program refuses instead of becoming reference");
        assert!(error.contains("agent.harnesses[0].program"), "{error}");
    }

    #[test]
    fn document_rejects_group_or_other_permission_bits() {
        let state = FixtureDirectory::new();
        state.config("", 0o640);
        let error = load_daemon_config(&state.0)
            .err()
            .expect("open mode refuses");
        assert!(error.contains("group and other permissions"));
    }

    #[test]
    fn process_max_concurrent_defaults_to_eight_and_rejects_non_positive_integers() {
        for (value, msg) in [
            ("0", "greater than zero"),
            ("-1", "greater than zero"),
            ("1.5", "positive integer"),
            ("\"2\"", "positive integer"),
        ] {
            let source = format!("[process]\nmax_concurrent = {value}");
            let error = parse_daemon_config(&source).err().unwrap();
            assert!(error.contains(msg), "{source}: {error}");
        }
        let configured = parse_daemon_config("[process]\nmax_concurrent = 2").unwrap();
        assert_eq!(configured.process_max_concurrent.get(), 2);
        assert_eq!(
            parse_daemon_config("")
                .unwrap()
                .process_max_concurrent
                .get(),
            8
        );
        assert_eq!(
            parse_daemon_config("[process]\ndeadline_secs = 10")
                .unwrap()
                .process_max_concurrent
                .get(),
            8
        );
    }

    #[test]
    fn approved_full_schema_preserves_the_migrated_configuration_values() {
        let source = r#"
[agent]
harnesses = [{ name = "codex", program = "/opt/agent/../bin/codex" }]

[process]
max_concurrent = 2
queue_capacity = 7
deadline_secs = 7200

[notify]
http_timeout_secs = 45

[runtime_arrivals]
arrivals_max_mib = 384
arrivals_max_records = 750000
total_max_mib = 3072

[secrets]
custody = { file_vault_v0 = {} }
"#;
        let config = parse_daemon_config(source).expect("the approved schema parses");
        let harnesses = agent_section(source).expect("the approved agent section parses");

        assert_eq!(config.process_max_concurrent.get(), 2);
        assert_eq!(config.process_queue_capacity.unwrap().get(), 7);
        assert_eq!(config.secret_custody, SecretCustody::FileVaultV0);
        assert_eq!(harnesses.len(), 1);
        assert_eq!(harnesses[0].name(), "codex");
        assert_eq!(harnesses[0].program.as_path(), Path::new("/opt/bin/codex"));
        assert_eq!(
            config.process_deadline,
            std::time::Duration::from_secs(7_200)
        );
        assert_eq!(
            config.notification_http_timeout,
            std::time::Duration::from_secs(45)
        );
        assert_eq!(
            config.runtime_arrival_limits,
            RuntimeArrivalLimits::from_mib(384, 750_000, 3_072).expect("limits")
        );
    }

    #[test]
    fn unwired_custody_is_rejected_without_echoing_selectors() {
        for (selection, backend, selector) in [
            (
                r#"keychain = { account = "private-account-selector" }"#,
                "keychain",
                "private-account-selector",
            ),
            (
                r#"kek_file = { path = "/private/key-selector", mode = "0600" }"#,
                "kek_file",
                "/private/key-selector",
            ),
        ] {
            let error = parse_daemon_config(&format!("[secrets]\ncustody = {{ {selection} }}"))
                .err()
                .expect("unwired custody must refuse startup");
            assert!(error.contains(&format!(
                "secrets.custody.{backend} cannot resolve daemon credentials"
            )));
            assert!(error.contains("File vault fallback is disabled."));
            assert!(!error.contains(selector));
        }
    }

    #[test]
    fn custody_validation_remains_closed_before_backend_refusal() {
        for (selection, expected) in [
            (r#"keychain = { account = "" }"#, "must not be empty"),
            (
                r#"kek_file = { path = "/private/key", mode = "0644" }"#,
                "mode must be",
            ),
            ("file_vault_v0 = true", "empty inline table"),
            (
                "file_vault_v0 = { path = \"/var/x\" }",
                "unknown config key",
            ),
            ("", "must specify"),
            ("keychain = {}, kek_file = {}", "exactly one"),
            ("keychain = {}, file_vault_v0 = {}", "exactly one"),
            ("kek_file = {}, file_vault_v0 = {}", "exactly one"),
            (
                "keychain = {}, kek_file = {}, file_vault_v0 = {}",
                "exactly one",
            ),
        ] {
            let error = parse_daemon_config(&format!("[secrets]\ncustody = {{ {selection} }}"))
                .err()
                .expect("invalid custody refuses");
            assert!(error.contains(expected), "{selection}: {error}");
        }
    }

    #[test]
    fn retired_capability_tables_and_unknown_keys_are_rejected_at_every_depth() {
        for source in [
            "surprise = true",
            "[http]\nhosts = [\"localhost:*\"]",
            "[process]\nallowlist = [\"/usr/bin/true\"]",
            "[[webhook]]\npipeline = \"7777777777777777777777777777777777777777777777777777777777777777\"\nbind = \"127.0.0.1:8787\"",
            "[[notify.channel]]\nname = \"ops\"",
            "[secrets]\ncustody = { keychain = { account = \"daemon\", typo = true } }",
            "[process]\ndeadline_seconds = 30",
            "[notify]\nhttp_timeout_seconds = 20",
            "[runtime_arrivals]\nrun_limit_mib = 1",
            "[runtime_arrivals]\nrun_max_mib = 256",
            "[runtime_arrivals]\nrun_max_records = 500000",
            "[agent]\nreference_executor = true",
        ] {
            let error = refusal(source).expect("unknown or retired key refuses");
            assert!(error.contains("unknown config key"), "{source}: {error}");
        }
    }

    #[test]
    fn every_configured_path_must_be_absolute_and_is_normalized() {
        for source in [
            "[agent]\nharnesses = [{ name = \"codex\", program = \"relative\" }]",
            "[secrets]\ncustody = { kek_file = { path = \"relative\", mode = \"0600\" } }",
        ] {
            let error = refusal(source).expect("relative path refuses");
            assert!(error.contains("not absolute"), "{error}");
        }
        let error = parse_daemon_config(
            "[secrets]\ncustody = { kek_file = { path = \"/var/keys/../circular.kek\", mode = \"0600\" } }",
        )
        .err()
        .expect("normalized absolute kek_file path still refuses unwired custody");
        assert!(
            error.contains("secrets.custody.kek_file cannot resolve daemon credentials"),
            "{error}"
        );
    }

    #[test]
    fn effect_deadline_config_admits_authored_values_and_rejects_invalid_values() {
        let configured = parse_daemon_config(
            "[process]\ndeadline_secs = 7200\n[notify]\nhttp_timeout_secs = 45",
        )
        .expect("positive integer seconds are admitted");
        assert_eq!(
            configured.process_deadline,
            std::time::Duration::from_secs(7_200)
        );
        assert_eq!(
            configured.notification_http_timeout,
            std::time::Duration::from_secs(45)
        );

        for source in [
            "[process]\ndeadline_secs = 0",
            "[process]\ndeadline_secs = -1",
            "[process]\ndeadline_secs = \"later\"",
            "[notify]\nhttp_timeout_secs = 0",
            "[notify]\nhttp_timeout_secs = 1.5",
        ] {
            assert!(parse_daemon_config(source).is_err(), "{source}");
        }
    }

    #[test]
    fn runtime_arrival_limits_admit_authored_positive_integers_and_reject_the_rest() {
        let configured = parse_daemon_config(
            "[runtime_arrivals]\narrivals_max_mib = 1\narrivals_max_records = 2\ntotal_max_mib = 3",
        )
        .expect("positive runtime arrival limits");
        assert_eq!(
            configured.runtime_arrival_limits,
            RuntimeArrivalLimits::from_mib(1, 2, 3).expect("small limits")
        );

        for source in [
            "[runtime_arrivals]\narrivals_max_mib = 0",
            "[runtime_arrivals]\narrivals_max_records = -1",
            "[runtime_arrivals]\ntotal_max_mib = 1.5",
        ] {
            assert!(parse_daemon_config(source).is_err(), "{source}");
        }
    }
}
