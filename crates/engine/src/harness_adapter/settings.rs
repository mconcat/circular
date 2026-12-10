//! One declared setting vocabulary for every harness bridge.
use super::{
    DeclarationError, DeclarationKind, DeclarationVocabulary, DeclaredHarness, Section, error,
};
use crate::harness_boundary::DeclaredPath;
use circular_core::spelling::{Quoted, allowed};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
enum SettingKind {
    Path,
    Text,
    Choice(Vec<(String, SettingValue)>),
}
#[derive(Debug, Eq, PartialEq)]
pub(super) struct DeclaredSetting {
    pub(super) key: String,
    kind: SettingKind,
    pub(super) default: String,
}

pub(super) fn parse(
    item: Option<&toml_edit::Item>,
    env: Option<&toml_edit::Item>,
    vocabulary: &DeclarationVocabulary,
) -> Result<Vec<DeclaredSetting>, DeclarationError> {
    let Some(item) = item else {
        return Ok(Vec::new());
    };
    let settings = item
        .as_table_like()
        .ok_or_else(|| error("settings must be a table"))?
        .iter()
        .map(|(key, item)| setting(key, item, vocabulary))
        .collect::<Result<Vec<_>, _>>()?;
    let env = env
        .map(|item| Section::of(item, "env", &["remove", "set"]))
        .transpose()?;
    let removed = env
        .as_ref()
        .map(|env| env.strings("remove"))
        .transpose()?
        .unwrap_or_default();
    let set = env
        .as_ref()
        .map(super::env_set)
        .transpose()?
        .unwrap_or_default();
    for setting in &settings {
        if let SettingKind::Choice(choices) = &setting.kind {
            for (_, value) in choices {
                if let SettingValue::Path {
                    env: Some(name), ..
                } = value
                {
                    if removed.contains(name) || set.iter().any(|(key, _)| key == name) {
                        return Err(error(format!(
                            "settings.{} uses {name}, which env also sets or removes",
                            setting.key
                        )));
                    }
                }
            }
        }
    }
    Ok(settings)
}
fn setting(
    key: &str,
    item: &toml_edit::Item,
    vocabulary: &DeclarationVocabulary,
) -> Result<DeclaredSetting, DeclarationError> {
    if ["name", "program"].contains(&key)
        || (key == "pool" && matches!(vocabulary.kind, DeclarationKind::Harness))
    {
        return Err(error("setting would shadow the harness binding"));
    }
    let entry = Section::of(item, format!("settings.{key}"), vocabulary.settings)?;
    let (kind, default) = match (
        entry.get("path"),
        entry.get("text"),
        entry.get("choice"),
        entry.get("default"),
    ) {
        (Some(_), None, None, None) => (SettingKind::Path, entry.string("path")?),
        (None, Some(_), None, None) => (SettingKind::Text, entry.string("text")?),
        (None, None, Some(choices), Some(_)) => {
            let choices = choices
                .as_table_like()
                .ok_or_else(|| error("choice must be a table"))?
                .iter()
                .map(|(name, value)| {
                    let value = Section::of(
                        value,
                        format!("settings.{key}.choice.{name}"),
                        &["path", "text", "env"],
                    )?;
                    let env = value.get("env").map(|_| value.string("env")).transpose()?;
                    if env.is_some() && value.get("path").is_none() {
                        return Err(error(format!(
                            "settings.{key}.choice.{name}.env requires path"
                        )));
                    }
                    if let Some(env) = &env {
                        super::validate_environment_name(
                            &format!("settings.{key}.choice.{name}.env"),
                            env,
                        )?;
                    }
                    let value = match (value.get("path"), value.get("text")) {
                        (Some(_), None) => SettingValue::Path {
                            path: PathBuf::from(value.string("path")?),
                            env,
                            state_relative: None,
                        },
                        (None, Some(_)) => SettingValue::Text(value.string("text")?),
                        _ => {
                            return Err(error(
                                "each choice must contain exactly one of path or text",
                            ));
                        }
                    };
                    Ok((name.to_owned(), value))
                })
                .collect::<Result<Vec<_>, _>>()?;
            let default = entry.string("default")?;
            if !choices.iter().any(|(name, _)| name == &default) {
                return Err(error(format!(
                    "settings.{key}.default must name a declared choice"
                )));
            }
            (SettingKind::Choice(choices), default)
        }
        _ => {
            return Err(error(format!(
                "settings.{key} must hold path, text, or choice with default"
            )));
        }
    };
    Ok(DeclaredSetting {
        key: key.to_owned(),
        kind,
        default,
    })
}

/// The setting kind a declaration or bridge needs. Every branch of a choice
/// must provide that kind, including branches other than the default.
pub(crate) enum SettingReference<'a> {
    Path(&'a str),
    Text(&'a str),
}

impl SettingReference<'_> {
    pub(super) fn validate(
        &self,
        settings: &[DeclaredSetting],
        field: &str,
    ) -> Result<(), DeclarationError> {
        let (key, kind) = match self {
            Self::Path(key) => (*key, "path"),
            Self::Text(key) => (*key, "text"),
        };
        let matches = |value: &SettingValue| {
            matches!(
                (self, value),
                (Self::Path(_), SettingValue::Path { .. }) | (Self::Text(_), SettingValue::Text(_))
            )
        };
        let valid = settings
            .iter()
            .find(|s| s.key == key)
            .is_some_and(|s| match &s.kind {
                SettingKind::Path => matches!(self, Self::Path(_)),
                SettingKind::Text => matches!(self, Self::Text(_)),
                SettingKind::Choice(choices) => choices.iter().all(|(_, v)| matches(v)),
            });
        if valid {
            Ok(())
        } else {
            Err(error(format!(
                "{field} requires settings.{key} to be a declared {kind} setting"
            )))
        }
    }
}

impl DeclaredHarness {
    pub(super) fn validate_setting_references(&self) -> Result<(), DeclarationError> {
        if self
            .candidates
            .iter()
            .any(|p| matches!(p, DeclaredPath::Setting(..)))
        {
            return Err(error("detect.candidates cannot reference binding settings"));
        }
        let path =
            |key: &str, field: &str| SettingReference::Path(key).validate(&self.settings, field);
        let boundary = |boundary: &super::BoundaryDeclaration| {
            for (field, paths) in [
                ("boundary.write", &boundary.write),
                ("boundary.write_denied", &boundary.write_denied),
                ("boundary.login", &boundary.login),
            ] {
                for declared in paths {
                    if let DeclaredPath::Setting(key, _) = declared {
                        path(key, field)?;
                    }
                }
            }
            Ok::<_, DeclarationError>(())
        };
        if let Some(invoke) = &self.invoke {
            boundary(&invoke.boundary)?;
        } else if let Some(session) = &self.session {
            boundary(&session.boundary)?;
        }
        if let Some(session) = &self.session {
            if let Some(accounts) = &session.accounts {
                path(&accounts.setting, "accounts.setting")?;
            }
            for protocol in session.transports.values() {
                if let Some(key) = protocol
                    .settings
                    .get("folder_trust")
                    .and_then(|trust| trust.get("setting"))
                    .and_then(toml_edit::Item::as_str)
                {
                    path(key, "folder_trust.setting")?;
                }
                if let Some(DeclaredPath::Setting(key, _)) = protocol
                    .settings
                    .get("trust")
                    .and_then(|trust| trust.get("file"))
                    .and_then(toml_edit::Item::as_str)
                    .and_then(DeclaredPath::parse)
                {
                    path(&key, "trust.file")?;
                }
            }
        }
        Ok(())
    }
    pub fn setting_keys(&self) -> impl Iterator<Item = &str> {
        self.settings.iter().map(|setting| setting.key.as_str())
    }
    /// Setup offers the declared choices in declaration order, resolved as for a binding.
    pub fn choice_settings_value(
        &self,
        home: &Path,
        state: &Path,
    ) -> Result<circular_core::Value, String> {
        use circular_core::Value;
        let mut settings = Vec::new();
        for setting in &self.settings {
            let SettingKind::Choice(choices) = &setting.kind else {
                continue;
            };
            let mut values = Vec::new();
            for (name, choice) in choices {
                let path = match choice {
                    SettingValue::Text(_) => Value::Null,
                    SettingValue::Path { path, .. } => Value::string(
                        expand_path(path.to_str().expect("declared UTF-8 path"), home, state)?
                            .0
                            .to_string_lossy(),
                    ),
                };
                values.push(
                    Value::object([("value", Value::string(name)), ("path", path)])
                        .expect("distinct choice keys"),
                );
            }
            settings.push(
                Value::object([
                    ("name", Value::string(&setting.key)),
                    ("default", Value::string(&setting.default)),
                    ("choices", Value::Array(values)),
                ])
                .expect("distinct setting keys"),
            );
        }
        Ok(Value::Array(settings))
    }

    /// Missing authored values use the declaration's default; choice values are admitted here.
    pub fn clause<E: From<String>>(
        &self,
        mut authored: impl FnMut(&str) -> Result<Option<Box<str>>, E>,
    ) -> Result<HarnessClause<'_>, E> {
        let values = self
            .settings
            .iter()
            .map(|setting| {
                let value =
                    authored(&setting.key)?.unwrap_or_else(|| setting.default.as_str().into());
                if let SettingKind::Choice(choices) = &setting.kind {
                    if !choices.iter().any(|(name, _)| name == value.as_ref()) {
                        let choices = allowed(choices.iter().map(|(name, _)| Quoted(name)));
                        return Err(format!(
                            "unknown harness setting choice {}.{}={value} ({choices})",
                            self.name(),
                            setting.key
                        )
                        .into());
                    }
                }
                Ok((setting, value))
            })
            .collect::<Result<_, E>>()?;
        Ok(HarnessClause { values })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HarnessClause<'a> {
    values: Vec<(&'a DeclaredSetting, Box<str>)>,
}
impl HarnessClause<'_> {
    pub fn values(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values
            .iter()
            .map(|(setting, value)| (setting.key.as_str(), value.as_ref()))
    }
    pub fn resolve(&self, home: &Path, state: &Path) -> Result<HarnessSettings, String> {
        Ok(HarnessSettings {
            home: home.to_path_buf(),
            state: state.to_path_buf(),
            values: self
                .values
                .iter()
                .map(|(setting, value)| {
                    let value = match &setting.kind {
                        SettingKind::Path => {
                            let (path, state_relative) = expand_path(value, home, state)?;
                            SettingValue::Path {
                                path,
                                env: None,
                                state_relative,
                            }
                        }
                        SettingKind::Text => SettingValue::Text(value.to_string()),
                        SettingKind::Choice(choices) => match &choices
                            .iter()
                            .find(|(name, _)| name == value.as_ref())
                            .expect("admitted choice")
                            .1
                        {
                            SettingValue::Path { path, env, .. } => {
                                let (path, state_relative) = expand_path(
                                    path.to_str().expect("declared UTF-8 path"),
                                    home,
                                    state,
                                )?;
                                SettingValue::Path {
                                    path,
                                    env: env.clone(),
                                    state_relative,
                                }
                            }
                            SettingValue::Text(text) => SettingValue::Text(text.clone()),
                        },
                    };
                    Ok((setting.key.clone(), value))
                })
                .collect::<Result<_, String>>()?,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HarnessSettings {
    values: Vec<(String, SettingValue)>,
    home: PathBuf,
    state: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum SettingValue {
    Path {
        path: PathBuf,
        env: Option<String>,
        state_relative: Option<PathBuf>,
    },
    Text(String),
}

/// A path slot admitted by `account_path`; settings clones preserve slot order and kind.
#[derive(Clone)]
pub(crate) struct AccountSetting(usize);

impl HarnessSettings {
    pub(crate) fn home(&self) -> &Path {
        &self.home
    }

    pub(crate) fn state(&self) -> &Path {
        &self.state
    }

    pub(crate) fn rebase_state(&mut self, state: &Path) {
        if self.state == state {
            return;
        }
        self.state = state.to_path_buf();
        for (_, value) in &mut self.values {
            if let SettingValue::Path {
                path,
                state_relative: Some(relative),
                ..
            } = value
            {
                *path = if relative.as_os_str().is_empty() {
                    state.to_path_buf()
                } else {
                    state.join(relative)
                };
            }
        }
    }

    pub(crate) fn account_path(&self, key: &str) -> Option<(AccountSetting, &Path, Option<&str>)> {
        self.values
            .iter()
            .enumerate()
            .find_map(|(index, (name, value))| match value {
                SettingValue::Path { path, env, .. } if name == key => {
                    Some((AccountSetting(index), path.as_path(), env.as_deref()))
                }
                _ => None,
            })
    }

    pub(crate) fn account_home(
        &mut self,
        setting: &AccountSetting,
        path: PathBuf,
        environment: String,
    ) {
        self.values[setting.0].1 = SettingValue::Path {
            path,
            env: Some(environment),
            state_relative: None,
        };
    }

    /// Only a selected path choice with `env` asks the child to use an explicit home.
    /// Outside a pool, choices without `env` leave home discovery and directory creation
    /// to the harness. This writes nothing. Saving a binding creates its selected
    /// `circular` home with [`Self::create_environment_homes`], and a turn calls that
    /// again, creating every home these settings name that is missing. In a pool a
    /// turn's settings name the selected account's home, which must already exist; the
    /// turn's account preparation creates the missing shared home, session directories
    /// and session links. A login check creates no home.
    pub(crate) fn apply_environment(&self, command: &mut std::process::Command) {
        for (path, name) in self.environment_homes() {
            command.env(name, path);
        }
    }

    /// Create, in declaration order, every home that [`Self::apply_environment`] names.
    pub fn create_environment_homes(&self) -> std::io::Result<()> {
        self.validate_state_paths()
            .map_err(|detail| std::io::Error::new(std::io::ErrorKind::InvalidInput, detail))?;
        for (_, value) in &self.values {
            let SettingValue::Path {
                path,
                env: Some(_),
                state_relative,
            } = value
            else {
                continue;
            };
            let result = if state_relative.is_some() {
                crate::harness_boundary::create_contained_directory_0700(&self.state, path)
            } else {
                crate::harness_boundary::ensure_directory_0700(&self.state, path)
            };
            result.map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!("failed to create harness home {}: {error}", path.display()),
                )
            })?;
        }
        Ok(())
    }

    pub(crate) fn validate_state_paths(&self) -> Result<(), String> {
        for (_, value) in &self.values {
            if let SettingValue::Path {
                path,
                state_relative,
                ..
            } = value
            {
                if state_relative.is_some() {
                    DeclaredPath::materialize(path, Some(&self.state))?;
                } else if path.is_absolute() {
                    self.materialize_boundary(path)?;
                }
            }
        }
        Ok(())
    }

    fn environment_homes(&self) -> impl Iterator<Item = (&Path, &str)> {
        self.values.iter().filter_map(|(_, value)| match value {
            SettingValue::Path {
                path,
                env: Some(name),
                ..
            } => Some((path.as_path(), name.as_str())),
            _ => None,
        })
    }

    /// A substituted setting path belonging to state must stay a strict child of state.
    pub(crate) fn materialize_boundary(&self, path: &Path) -> Result<(), String> {
        DeclaredPath::materialize_boundary(path, &self.state).map(drop)
    }

    pub(crate) fn try_path(&self, key: &str) -> Result<&Path, String> {
        self.account_path(key)
            .map(|(_, path, _)| path)
            .ok_or_else(|| format!("settings.{key} must be a declared path setting"))
    }

    /// An account path already admitted by pool selection.
    #[must_use]
    pub fn path(&self, key: &str) -> &Path {
        self.try_path(key).expect("admitted account path")
    }

    pub fn text(&self, key: &str) -> Result<&str, String> {
        self.values
            .iter()
            .find_map(|(name, value)| match value {
                SettingValue::Text(text) if name == key => Some(text.as_str()),
                _ => None,
            })
            .ok_or_else(|| format!("settings.{key} must be a declared text setting"))
    }
}

impl std::fmt::Display for HarnessSettings {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (index, (key, value)) in self.values.iter().enumerate() {
            if index > 0 {
                formatter.write_str(", ")?;
            }
            match value {
                SettingValue::Path { path, .. } => write!(formatter, "{key}={}", path.display())?,
                SettingValue::Text(text) => write!(formatter, "{key}={text}")?,
            }
        }
        Ok(())
    }
}

/// The first path component `~` denotes the user's home and `{state}` denotes this daemon's
/// state directory. Other path components and text settings are left as authored.
fn expand_path(
    value: &str,
    home: &Path,
    state: &Path,
) -> Result<(PathBuf, Option<PathBuf>), String> {
    if value == "{state}" || value.starts_with("{state}/") {
        let relative = value
            .strip_prefix("{state}/")
            .map_or_else(PathBuf::new, PathBuf::from);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| !matches!(component, std::path::Component::Normal(_)))
        {
            return Err("invalid harness boundary path".to_owned());
        }
        let path = if relative.as_os_str().is_empty() {
            state.to_path_buf()
        } else {
            state.join(&relative)
        };
        DeclaredPath::materialize(&path, Some(state))?;
        return Ok((path, Some(relative)));
    }
    let path = match value.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if value == "~" => home.to_path_buf(),
        None => PathBuf::from(value),
    };
    Ok((path, None))
}
