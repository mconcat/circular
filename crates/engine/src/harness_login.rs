
use crate::harness_adapter::{DeclarationError, DeclaredHarness, HarnessSettings, Section, error};
use crate::harness_session::SessionBinding;
use circular_protocol::agent_harness_payload::{
    HarnessLogin, HarnessLoginReason as Reason, HarnessLoginStatus, HarnessPool,
};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AuthCheck {
    args: Vec<String>,
    results: Vec<AuthRule>,
}

#[derive(Clone, Debug, PartialEq)]
struct AuthRule {
    exit_code: i32,
    reason: Reason,
    output: Option<OutputMatch>,
}

#[derive(Clone, Debug, PartialEq)]
enum OutputMatch {
    StdoutJson {
        pointer: String,
        equals: serde_json::Value,
    },
    StderrLine(String),
}

impl AuthCheck {
    pub(crate) fn parse(root: &Section<'_>) -> Result<Option<Self>, DeclarationError> {
        let Some(section) = root.section("auth_check", &["args", "results"])? else {
            return Ok(None);
        };
        if root.get("session").is_none() {
            return Err(error("auth_check requires a session"));
        }
        let args = section.strings("args")?;
        if args.is_empty() {
            return Err(error("auth_check.args must name the check"));
        }
        let tables = section
            .get("results")
            .and_then(toml_edit::Item::as_array_of_tables)
            .ok_or_else(|| error("auth_check.results must be tables"))?;
        let results = tables
            .iter()
            .map(|table| {
                let item = toml_edit::Item::Table(table.clone());
                let rule = Section::of(
                    &item,
                    "auth_check.results",
                    &["exit_code", "status", "stdout_json", "stderr_text"],
                )?;
                let exit_code = rule
                    .get("exit_code")
                    .and_then(toml_edit::Item::as_integer)
                    .and_then(|code| i32::try_from(code).ok())
                    .ok_or_else(|| error("auth_check.results.exit_code must be an exit code"))?;
                let reason = match HarnessLoginStatus::from_str(&rule.string("status")?) {
                    Some(HarnessLoginStatus::LoggedIn) => Reason::Confirmed,
                    Some(HarnessLoginStatus::NotLoggedIn) => Reason::AuthenticationRequired,
                    _ => {
                        return Err(error(
                            "auth_check.results.status must be logged_in or not_logged_in",
                        ));
                    }
                };
                let output = match (rule.get("stdout_json"), rule.get("stderr_text")) {
                    (None, None) => None,
                    (Some(item), None) => {
                        let json = Section::of(
                            item,
                            "auth_check.results.stdout_json",
                            &["pointer", "equals"],
                        )?;
                        let pointer = json.string("pointer")?;
                        if !pointer.starts_with('/') {
                            return Err(error("auth_check stdout_json.pointer must start with /"));
                        }
                        let equals = json
                            .get("equals")
                            .and_then(toml_edit::Item::as_value)
                            .and_then(json_value)
                            .ok_or_else(|| {
                                error("auth_check stdout_json.equals must be a string, boolean or integer")
                            })?;
                        Some(OutputMatch::StdoutJson { pointer, equals })
                    }
                    (None, Some(_)) => {
                        let text = rule.string("stderr_text")?;
                        if text.trim().is_empty() || text.trim() != text {
                            return Err(error("auth_check stderr_text must be one trimmed line"));
                        }
                        Some(OutputMatch::StderrLine(text))
                    }
                    (Some(_), Some(_)) => {
                        return Err(error(
                            "an auth_check result matches stdout_json or stderr_text, not both",
                        ));
                    }
                };
                Ok(AuthRule {
                    exit_code,
                    reason,
                    output,
                })
            })
            .collect::<Result<Vec<_>, DeclarationError>>()?;
        if results.is_empty() {
            return Err(error("auth_check.results must declare a rule"));
        }
        Ok(Some(Self { args, results }))
    }

    fn judge(&self, exit: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Reason {
        let mut parsed = None;
        for rule in &self.results {
            if exit != Some(rule.exit_code) {
                continue;
            }
            let matched = match &rule.output {
                None => true,
                Some(OutputMatch::StdoutJson { pointer, equals }) => {
                    parsed
                        .get_or_insert_with(|| {
                            serde_json::from_slice::<serde_json::Value>(stdout).ok()
                        })
                        .as_ref()
                        .and_then(|json| json.pointer(pointer))
                        == Some(equals)
                }
                Some(OutputMatch::StderrLine(text)) => std::str::from_utf8(stderr)
                    .is_ok_and(|stderr| stderr.lines().any(|line| line.trim() == text)),
            };
            if matched {
                return rule.reason;
            }
        }
        Reason::CheckFailed
    }
}

fn json_value(value: &toml_edit::Value) -> Option<serde_json::Value> {
    match value {
        toml_edit::Value::String(text) => Some(serde_json::Value::from(text.value().as_str())),
        toml_edit::Value::Boolean(flag) => Some(serde_json::Value::from(*flag.value())),
        toml_edit::Value::Integer(number) => Some(serde_json::Value::from(*number.value())),
        _ => None,
    }
}

pub struct LoginTarget {
    account: Option<String>,
    home: Option<PathBuf>,
    sign_in: Option<String>,
    probe: Result<(SessionBinding, AuthCheck), Reason>,
    identity: (String, Option<PathBuf>, Option<HarnessSettings>),
}

impl LoginTarget {
    #[must_use]
    pub(crate) fn of(
        harness: &DeclaredHarness,
        harness_path: &crate::cli_agent::HarnessPath,
        program: Option<&Path>,
        resolved: Option<(&HarnessSettings, &Path)>,
        config_directory: &Path,
        pool: Option<&HarnessPool>,
    ) -> Vec<Self> {
        let identity = (
            harness.name().to_owned(),
            program.map(Path::to_path_buf),
            resolved.map(|(settings, _)| settings.clone()),
        );
        let accounts = pool.map_or(vec![None], |pool| pool.accounts.iter().map(Some).collect());
        let session = harness.session.as_ref();
        let binding = match (session, resolved) {
            (None, _) => Err(Reason::CheckNotDeclared),
            (Some(_), None) => Err(Reason::HomeUnavailable),
            (Some(session), Some((settings, home))) => session
                .unapplied(
                    program.unwrap_or(Path::new("")),
                    config_directory,
                    home,
                    settings,
                    pool,
                )
                .map(|mut binding| {
                    binding.harness_path = Some(harness_path.clone());
                    binding
                })
                .map_err(|reason| match reason {
                    circular_protocol::rejection_code::RejectionReason::AccountHomeUnavailable => {
                        Reason::HomeUnavailable
                    }
                    _ => Reason::BoundaryUnavailable,
                }),
        };
        accounts
            .into_iter()
            .map(|account| {
                let selected = match (&binding, account) {
                    (Err(reason), _) => Err(*reason),
                    (Ok(binding), None) => Ok(binding.clone()),
                    (Ok(binding), Some(account)) => binding
                        .for_account(&account.id)
                        .map_err(|_| Reason::BoundaryUnavailable),
                };
                let auth_home = match &selected {
                    Ok(binding) => binding.authentication_home(),
                    Err(_) => account.map(|account| {
                        let env = session
                            .and_then(|s| s.accounts.as_ref())
                            .map(|d| d.environment.as_str());
                        (Path::new(&account.home), env)
                    }),
                };
                let home = auth_home.map(|(path, _)| path.to_path_buf());
                let sign_in =
                    program
                        .zip(harness.sign_in.as_deref())
                        .and_then(|(program, args)| {
                            if session.is_some() && selected.is_err() && auth_home.is_none() {
                                return None;
                            }
                            Some(sign_in_command(program, args, auth_home))
                        });
                let check = session.and_then(|session| session.auth_check.clone());
                let probe = match (program, check, selected) {
                    (None, _, _) => Err(Reason::ProgramUnavailable),
                    (_, None, _) => Err(Reason::CheckNotDeclared),
                    (_, _, Err(reason)) => Err(reason),
                    (Some(_), Some(check), Ok(binding)) => Ok((binding, check)),
                };
                Self {
                    account: account.map(|account| account.id.clone()),
                    home,
                    sign_in,
                    probe,
                    identity: identity.clone(),
                }
            })
            .collect()
    }

    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.identity == other.identity && self.account == other.account && self.home == other.home
    }

    #[must_use]
    pub fn unchecked(&self) -> HarnessLogin {
        self.row(Reason::NotChecked)
    }

    fn row(&self, reason: Reason) -> HarnessLogin {
        HarnessLogin {
            account: self.account.clone(),
            home: self
                .home
                .as_ref()
                .map(|home| home.to_string_lossy().into_owned()),
            reason,
            sign_in: self.sign_in.clone(),
        }
    }

    fn measure(
        &self,
        deadline: Instant,
        cancellation: &crate::direct_effect::SubprocessCancellation,
    ) -> HarnessLogin {
        let reason = match &self.probe {
            Err(reason) => *reason,
            Ok((binding, check)) => {
                check_once(binding, check, self.home.as_deref(), deadline, cancellation)
            }
        };
        self.row(reason)
    }
}

fn sign_in_command(program: &Path, args: &[String], home: Option<(&Path, Option<&str>)>) -> String {
    let quote = |word: &str| {
        if !word.is_empty()
            && word
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/._-+,:@%".contains(&b))
        {
            word.to_owned()
        } else {
            format!("'{}'", word.replace('\'', "'\\''"))
        }
    };
    let mut words = Vec::new();
    if let Some((path, Some(name))) = home {
        words.push(format!("{name}={}", quote(&path.to_string_lossy())));
    }
    words.push(quote(&program.to_string_lossy()));
    words.extend(args.iter().map(|arg| quote(arg)));
    words.join(" ")
}

fn check_once(
    binding: &SessionBinding,
    check: &AuthCheck,
    home: Option<&Path>,
    deadline: Instant,
    cancellation: &crate::direct_effect::SubprocessCancellation,
) -> Reason {
    use crate::direct_effect::DeadlineRun;
    if !home.is_some_and(|home| std::fs::metadata(home).is_ok_and(|meta| meta.is_dir())) {
        return Reason::HomeUnavailable;
    }
    if !crate::cli_agent::program_is_executable(&binding.program) {
        return Reason::ProgramUnavailable;
    }
    if cancellation.is_cancelled() {
        return Reason::Interrupted;
    }
    if Instant::now() >= deadline {
        return Reason::DeadlineExceeded;
    }
    let Ok(folder) = crate::unique_temp_dir::UniqueTempDir::try_new("circular-login") else {
        return Reason::BoundaryUnavailable;
    };
    let Ok(boundary) = binding.detached_boundary(folder.path()) else {
        return Reason::BoundaryUnavailable;
    };
    let Ok((mut command, window)) =
        binding.bounded_child(&check.args, folder.path(), folder.path(), &boundary)
    else {
        return Reason::BoundaryUnavailable;
    };
    let mut streams = [Vec::new(), Vec::new()];
    let mut overflowed = false;
    let run =
        crate::direct_effect::drive_until(&mut command, deadline, cancellation, |index, chunk| {
            let stream = &mut streams[index];
            let room = crate::cli_agent::HARNESS_OUTPUT_LIMIT_BYTES.saturating_sub(stream.len());
            overflowed |= chunk.len() > room;
            stream.extend_from_slice(&chunk[..chunk.len().min(room)]);
        });
    drop(window);
    match run {
        Err(_) => Reason::CheckFailed,
        Ok(DeadlineRun::Interrupted) => Reason::Interrupted,
        Ok(DeadlineRun::DeadlineExceeded) => Reason::DeadlineExceeded,
        Ok(DeadlineRun::Exited(_)) if overflowed => Reason::OutputIncomplete,
        Ok(DeadlineRun::Exited(status)) => check.judge(status.code(), &streams[0], &streams[1]),
    }
}

#[derive(Clone, Default)]
pub struct LoginCancellation(Arc<crate::direct_effect::SubprocessCancellation>);

impl LoginCancellation {
    pub fn cancel(&self) {
        self.0.cancel();
    }
}

#[must_use]
pub fn measure(
    targets: &[LoginTarget],
    deadline: Instant,
    cancellation: &LoginCancellation,
) -> Vec<HarnessLogin> {
    targets
        .iter()
        .map(|target| target.measure(deadline, &cancellation.0))
        .collect()
}
