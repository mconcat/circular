
use circular_core::{Ceilings, Value, encode};
use std::collections::BTreeMap;

use crate::wire_value::{
    PayloadRejection, bool_of, exhausted, object, object_fields, optional, take, text_of,
};

pub const AGENT_HARNESSES_QUERY: &str = "agent.harnesses";

/// Set a named binding (null program removes it), or read the login shell PATH.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SetAgentHarness {
    Binding(HarnessBindingRequest),
    HarnessPath { budget_ms: std::num::NonZeroU64 },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HarnessBindingRequest {
    pub name: String,
    pub program: Option<String>,
    pub settings: BTreeMap<String, String>,
    pub pool: Option<HarnessPool>,
}

/// Execution environment configuration; authentication remains in each account home.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HarnessAccount {
    pub id: String,
    pub home: String,
}
circular_core::closed_table! {
    pub enum HarnessRotation {
        OnLimit => "on_limit",
        RoundRobin => "round_robin",
    }
}
impl HarnessRotation {
    pub fn from_input(named: Option<&str>) -> Option<Self> {
        named.map_or(Some(Self::OnLimit), Self::from_str)
    }
}
circular_core::closed_table! {
    pub enum HarnessLoginStatus {
        LoggedIn => "logged_in",
        NotLoggedIn => "not_logged_in",
        Unknown => "unknown",
    }
}
circular_core::closed_table! {
    pub enum HarnessLoginReason {
        Confirmed => "confirmed",
        AuthenticationRequired => "authentication_required",
        NotChecked => "not_checked",
        CheckNotDeclared => "check_not_declared",
        ProgramUnavailable => "program_unavailable",
        HomeUnavailable => "home_unavailable",
        BoundaryUnavailable => "boundary_unavailable",
        OutputIncomplete => "output_incomplete",
        CheckFailed => "check_failed",
        DeadlineExceeded => "deadline_exceeded",
        Interrupted => "interrupted",
    }
}
impl HarnessLoginReason {
    /// The one status this reason pairs with.
    #[must_use]
    pub const fn status(self) -> HarnessLoginStatus {
        match self {
            Self::Confirmed => HarnessLoginStatus::LoggedIn,
            Self::AuthenticationRequired => HarnessLoginStatus::NotLoggedIn,
            _ => HarnessLoginStatus::Unknown,
        }
    }
}
circular_core::closed_table! {
    pub enum HarnessVersionStatus {
        Compatible => "compatible",
        Unsupported => "unsupported",
        Unknown => "unknown",
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HarnessVersion {
    pub status: HarnessVersionStatus,
    pub installed: Option<String>,
    pub minimum: Option<String>,
    pub update: Option<String>,
}

impl HarnessVersion {
    #[must_use]
    pub fn value(&self) -> Value {
        let mut entries = vec![("status", Value::string(self.status.as_str()))];
        if let Some(installed) = &self.installed {
            entries.push(("installed", Value::string(installed)));
        }
        if let Some(minimum) = &self.minimum {
            entries.push(("minimum", Value::string(minimum)));
        }
        if let Some(update) = &self.update {
            entries.push(("update", Value::string(update)));
        }
        Value::object(entries).expect("distinct version keys")
    }

    pub fn from_value(value: Value) -> Result<Self, PayloadRejection> {
        let mut body = object_fields(value, "version")?;
        let status =
            HarnessVersionStatus::from_str(&text_of(take(&mut body, "status")?, "status")?)
                .ok_or(PayloadRejection::WrongCarrier { key: "status" })?;
        let installed = optional(&mut body, "installed")
            .map(|v| text_of(v, "installed"))
            .transpose()?;
        let minimum = optional(&mut body, "minimum")
            .map(|v| text_of(v, "minimum"))
            .transpose()?;
        let update = optional(&mut body, "update")
            .map(|v| text_of(v, "update"))
            .transpose()?;
        if installed.as_deref().is_some_and(str::is_empty) {
            return Err(PayloadRejection::WrongCarrier { key: "installed" });
        }
        if minimum.as_deref().is_some_and(str::is_empty) {
            return Err(PayloadRejection::WrongCarrier { key: "minimum" });
        }
        if update.as_deref().is_some_and(str::is_empty) {
            return Err(PayloadRejection::WrongCarrier { key: "update" });
        }
        exhausted(body)?;
        Ok(Self {
            status,
            installed,
            minimum,
            update,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HarnessLogin {
    pub account: Option<String>,
    pub home: Option<String>,
    pub reason: HarnessLoginReason,
    pub sign_in: Option<String>,
}
impl HarnessLogin {
    #[must_use]
    pub fn value(&self) -> Value {
        fields([
            ("account", nullable(self.account.as_deref())),
            ("home", nullable(self.home.as_deref())),
            ("status", Value::string(self.reason.status().as_str())),
            ("reason", Value::string(self.reason.as_str())),
            ("sign_in", nullable(self.sign_in.as_deref())),
        ])
    }
    pub fn from_value(value: Value) -> Result<Self, PayloadRejection> {
        let mut row = object_fields(value, "login")?;
        let account = text_or_null(take(&mut row, "account")?, "account")?;
        let home = text_or_null(take(&mut row, "home")?, "home")?;
        let sign_in = text_or_null(take(&mut row, "sign_in")?, "sign_in")?;
        let status = HarnessLoginStatus::from_str(&text_of(take(&mut row, "status")?, "status")?)
            .ok_or(PayloadRejection::WrongCarrier { key: "status" })?;
        let reason = HarnessLoginReason::from_str(&text_of(take(&mut row, "reason")?, "reason")?)
            .ok_or(PayloadRejection::WrongCarrier { key: "reason" })?;
        if reason.status() != status {
            return Err(PayloadRejection::WrongCarrier { key: "status" });
        }
        exhausted(row)?;
        Ok(Self {
            account,
            home,
            sign_in,
            reason,
        })
    }
}
#[must_use]
pub fn harness_logins_value(rows: &[HarnessLogin]) -> Value {
    Value::array(rows.iter().map(HarnessLogin::value))
}
fn logins_value(rows: &Option<Vec<HarnessLogin>>) -> Value {
    rows.as_deref().map_or(Value::Null, harness_logins_value)
}
fn read_logins(value: Value) -> Result<Option<Vec<HarnessLogin>>, PayloadRejection> {
    match value {
        Value::Null => Ok(None),
        Value::Array(rows) => rows
            .into_iter()
            .map(HarnessLogin::from_value)
            .collect::<Result<_, _>>()
            .map(Some),
        _ => Err(PayloadRejection::WrongCarrier { key: "login" }),
    }
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HarnessPool {
    pub accounts: Vec<HarnessAccount>,
    pub policy: HarnessRotation,
}
impl HarnessPool {
    pub fn value(&self) -> Value {
        fields([
            ("policy", Value::string(self.policy.as_str())),
            (
                "accounts",
                Value::array(self.accounts.iter().map(|a| {
                    fields([
                        ("id", Value::string(&a.id)),
                        ("home", Value::string(&a.home)),
                    ])
                })),
            ),
        ])
    }
    pub fn from_value(value: Value, allow_policy_omission: bool) -> Result<Self, PayloadRejection> {
        let mut body = object_fields(value, "pool")?;
        let named = match optional(&mut body, "policy") {
            None if allow_policy_omission => None,
            None => return Err(PayloadRejection::MissingKey("policy")),
            Some(value) => Some(text_of(value, "policy")?),
        };
        let policy = HarnessRotation::from_input(named.as_deref())
            .ok_or(PayloadRejection::WrongCarrier { key: "policy" })?;
        let Value::Array(accounts) = take(&mut body, "accounts")? else {
            return Err(PayloadRejection::WrongCarrier { key: "accounts" });
        };
        let accounts = accounts
            .into_iter()
            .map(|value| {
                let mut row = object_fields(value, "account")?;
                let id = text_of(take(&mut row, "id")?, "id")?;
                let home = text_of(take(&mut row, "home")?, "home")?;
                exhausted(row)?;
                Ok(HarnessAccount { id, home })
            })
            .collect::<Result<_, PayloadRejection>>()?;
        exhausted(body)?;
        Ok(Self { accounts, policy })
    }
}
fn pool_value(pool: &Option<HarnessPool>) -> Value {
    pool.as_ref().map_or(Value::Null, HarnessPool::value)
}
fn read_pool(value: Value) -> Result<Option<HarnessPool>, PayloadRejection> {
    if value == Value::Null {
        Ok(None)
    } else {
        HarnessPool::from_value(value, false).map(Some)
    }
}

pub(crate) fn settings_value(settings: &BTreeMap<String, String>) -> Value {
    Value::object(
        settings
            .iter()
            .map(|(key, value)| (key.as_str(), Value::string(value))),
    )
    .expect("distinct settings")
}
pub(crate) fn read_settings(value: Value) -> Result<BTreeMap<String, String>, PayloadRejection> {
    object_fields(value, "settings")?
        .into_iter()
        .map(|(key, value)| Ok((key, text_of(value, "settings")?)))
        .collect()
}

pub(crate) fn text_or_null(
    value: Value,
    key: &'static str,
) -> Result<Option<String>, PayloadRejection> {
    match value {
        Value::Null => Ok(None),
        value => text_of(value, key).map(Some),
    }
}

pub(crate) fn nullable(text: Option<&str>) -> Value {
    text.map_or(Value::Null, Value::string)
}

pub(crate) fn fields<const N: usize>(entries: [(&'static str, Value); N]) -> Value {
    Value::object(entries).expect("the published keys are distinct")
}

pub fn encode_set_agent_harness(
    request: &SetAgentHarness,
    ceilings: Ceilings,
) -> Result<Vec<u8>, PayloadRejection> {
    let request = match request {
        SetAgentHarness::Binding(binding) => binding,
        SetAgentHarness::HarnessPath { budget_ms } => {
            return encode(
                &fields([(
                    "harness_path",
                    fields([("budget_ms", Value::UInt(budget_ms.get()))]),
                )]),
                ceilings,
            )
            .map_err(PayloadRejection::Codec);
        }
    };
    let mut entries = vec![
        ("name", Value::string(&request.name)),
        ("program", nullable(request.program.as_deref())),
    ];
    if request.program.is_none() && !request.settings.is_empty() {
        return Err(PayloadRejection::WrongCarrier { key: "settings" });
    }
    if let Some(pool) = &request.pool {
        if request.program.is_none() {
            return Err(PayloadRejection::WrongCarrier { key: "pool" });
        }
        entries.push(("pool", pool.value()));
    }
    if !request.settings.is_empty() {
        entries.push(("settings", settings_value(&request.settings)));
    }
    encode(
        &Value::object(entries).expect("distinct request keys"),
        ceilings,
    )
    .map_err(PayloadRejection::Codec)
}

pub fn decode_set_agent_harness(
    bytes: &[u8],
    ceilings: Ceilings,
) -> Result<SetAgentHarness, PayloadRejection> {
    let mut fields = object(bytes, ceilings)?;
    if let Some(path) = optional(&mut fields, "harness_path") {
        exhausted(fields)?;
        let mut path = object_fields(path, "harness_path")?;
        let Value::UInt(budget) = take(&mut path, "budget_ms")? else {
            return Err(PayloadRejection::WrongCarrier { key: "budget_ms" });
        };
        exhausted(path)?;
        let budget_ms = std::num::NonZeroU64::new(budget)
            .ok_or(PayloadRejection::WrongCarrier { key: "budget_ms" })?;
        return Ok(SetAgentHarness::HarnessPath { budget_ms });
    }
    let name = text_of(take(&mut fields, "name")?, "name")?;
    let program = text_or_null(take(&mut fields, "program")?, "program")?;
    let settings = optional(&mut fields, "settings");
    if program.is_none() && settings.is_some() {
        return Err(PayloadRejection::WrongCarrier { key: "settings" });
    }
    let settings = settings.map(read_settings).transpose()?.unwrap_or_default();
    let pool = optional(&mut fields, "pool")
        .map(|value| HarnessPool::from_value(value, true))
        .transpose()?;
    if pool.is_some() && program.is_none() {
        return Err(PayloadRejection::WrongCarrier { key: "pool" });
    }
    exhausted(fields)?;
    Ok(SetAgentHarness::Binding(HarnessBindingRequest {
        name,
        program,
        settings,
        pool,
    }))
}

#[must_use]
pub fn set_agent_harness_accepted_value(changed: bool) -> Value {
    fields([("at", Value::Null), ("changed", Value::Bool(changed))])
}

pub fn decode_set_agent_harness_accepted(value: Value) -> Result<bool, PayloadRejection> {
    let mut fields = object_fields(value, "accepted")?;
    match take(&mut fields, "at")? {
        Value::Null => {}
        _ => return Err(PayloadRejection::WrongCarrier { key: "at" }),
    }
    let changed = bool_of(take(&mut fields, "changed")?, "changed")?;
    exhausted(fields)?;
    Ok(changed)
}

#[derive(Clone, Debug, PartialEq)]
pub struct AgentHarnessRow {
    pub application: Value,
    pub name: String,
    pub program: Option<String>,
    pub saved: Option<String>,
    pub settings: BTreeMap<String, String>,
    pub saved_settings: BTreeMap<String, String>,
    pub pool: Option<HarnessPool>,
    pub saved_pool: Option<HarnessPool>,
    pub login: Option<Vec<HarnessLogin>>,
    pub saved_login: Option<Vec<HarnessLogin>>,
    pub version: Option<HarnessVersion>,
}

#[must_use]
pub fn agent_harness_row_value(row: &AgentHarnessRow) -> Value {
    let mut entries = vec![
        ("application", row.application.clone()),
        ("name", Value::string(&row.name)),
        ("program", nullable(row.program.as_deref())),
        ("saved", nullable(row.saved.as_deref())),
        ("settings", settings_value(&row.settings)),
        ("saved_settings", settings_value(&row.saved_settings)),
        ("pool", pool_value(&row.pool)),
        ("saved_pool", pool_value(&row.saved_pool)),
        ("login", logins_value(&row.login)),
        ("saved_login", logins_value(&row.saved_login)),
    ];
    if let Some(version) = &row.version {
        entries.push(("version", version.value()));
    }
    Value::object(entries).expect("distinct harness row keys")
}

pub fn decode_agent_harness_row(value: Value) -> Result<AgentHarnessRow, PayloadRejection> {
    let mut fields = object_fields(value, "row")?;
    let application = take(&mut fields, "application")?;
    let name = text_of(take(&mut fields, "name")?, "name")?;
    let program = text_or_null(take(&mut fields, "program")?, "program")?;
    let saved = text_or_null(take(&mut fields, "saved")?, "saved")?;
    let settings = read_settings(take(&mut fields, "settings")?)?;
    let saved_settings = read_settings(take(&mut fields, "saved_settings")?)?;
    let pool = read_pool(take(&mut fields, "pool")?)?;
    let saved_pool = read_pool(take(&mut fields, "saved_pool")?)?;
    let login = read_logins(take(&mut fields, "login")?)?;
    let saved_login = read_logins(take(&mut fields, "saved_login")?)?;
    let version = optional(&mut fields, "version")
        .map(HarnessVersion::from_value)
        .transpose()?;
    exhausted(fields)?;
    Ok(AgentHarnessRow {
        application,
        name,
        program,
        saved,
        settings,
        saved_settings,
        pool,
        saved_pool,
        login,
        saved_login,
        version,
    })
}

