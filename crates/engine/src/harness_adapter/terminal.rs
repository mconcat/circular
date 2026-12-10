
use super::{
    DeclarationKind, DeclarationVocabulary, ParsedDeclaration, parse_declaration,
    settings::DeclaredSetting,
};
use circular_runtime::EgressEntry;
use std::{collections::BTreeMap, sync::Arc};

const VOCABULARY: DeclarationVocabulary = DeclarationVocabulary {
    at: "terminal",
    root: &["name", "args", "settings", "boundary"],
    settings: &["text"],
    boundary: &["egress"],
    kind: DeclarationKind::Terminal,
};

#[derive(Debug)]
pub(super) struct ParsedTerminal {
    pub name: String,
    pub args: Vec<String>,
    pub settings: Vec<DeclaredSetting>,
    pub egress: Vec<DeclaredEgress>,
}

/// A binding owns the admitted source and its single parse.
#[derive(Clone, Debug)]
pub struct TerminalDeclaration {
    source: String,
    parsed: Arc<ParsedTerminal>,
}
impl PartialEq for TerminalDeclaration {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}
impl Eq for TerminalDeclaration {}

#[derive(Debug)]
pub enum SettingsRejection {
    Unknown { key: String },
    Declaration { reason: String },
}

impl TerminalDeclaration {
    pub fn binding_name(name: &str) -> Result<(), String> {
        if name == circular_runtime::AgentTerminalName::TTY {
            return Err(format!("terminal binding name {name:?} is reserved"));
        }
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains('/')
            || name.chars().any(char::is_control)
        {
            return Err(format!(
                "terminal binding name {name:?} must be a single nonempty folder name with no / or control characters"
            ));
        }
        Ok(())
    }
    pub fn parse(name: &str, source: String) -> Result<Self, String> {
        Self::binding_name(name)?;
        let ParsedDeclaration::Terminal(parsed) =
            parse_declaration(&source, false, &VOCABULARY).map_err(|e| e.to_string())?
        else {
            unreachable!("terminal vocabulary")
        };
        if parsed.name != name {
            return Err(format!(
                "declaration name {:?} does not match binding name {name:?}",
                parsed.name
            ));
        }
        if parsed
            .settings
            .iter()
            .any(|setting| setting.key == "declaration")
        {
            return Err("settings.declaration would shadow the terminal binding".into());
        }
        Ok(Self {
            source,
            parsed: Arc::new(parsed),
        })
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    /// Judge supplied keys, fill defaults, and resolve args and destinations once.
    pub fn resolve_settings(
        &self,
        authored: &BTreeMap<String, String>,
    ) -> Result<(Vec<String>, Vec<EgressEntry>), SettingsRejection> {
        for key in authored.keys() {
            if !self
                .parsed
                .settings
                .iter()
                .any(|setting| &setting.key == key)
            {
                return Err(SettingsRejection::Unknown { key: key.clone() });
            }
        }
        let settings: BTreeMap<_, _> = self
            .parsed
            .settings
            .iter()
            .map(|setting| {
                (
                    setting.key.as_str(),
                    authored
                        .get(&setting.key)
                        .unwrap_or(&setting.default)
                        .as_str(),
                )
            })
            .collect();
        let resolve = || -> Result<_, String> {
            let args = self
                .parsed
                .args
                .iter()
                .map(|arg| substitute(arg, &settings))
                .collect::<Result<_, _>>()?;
            let egress = self.parsed.egress.iter().map(|entry| match entry {
                DeclaredEgress::Literal(entry) => Ok(entry.clone()),
                DeclaredEgress::SettingPort { host, key } => {
                    let value = settings.get(key.as_str()).ok_or_else(|| format!("boundary.egress references settings.{key}, which is not a declared text setting"))?;
                    if value.parse::<u16>().ok().filter(|port| *port != 0).is_none() {
                        return Err(format!("boundary.egress {host}:{{settings.{key}}} resolves to an invalid port {value:?}. Use a port from 1 to 65535"));
                    }
                    EgressEntry::parse(&format!("{host}:{value}")).ok_or_else(|| format!("boundary.egress {host}:{value} is not a destination"))
                }
            }).collect::<Result<_, _>>()?;
            Ok((args, egress))
        };
        resolve().map_err(|reason| SettingsRejection::Declaration { reason })
    }
}

/// Declaration destinations retain a port reference until binding settings are judged.
#[derive(Debug)]
pub(super) enum DeclaredEgress {
    Literal(EgressEntry),
    SettingPort { host: String, key: String },
}
impl DeclaredEgress {
    pub(super) fn parse(text: &str) -> Result<Self, String> {
        let invalid = || {
            format!(
                "boundary.egress entry {text:?} must be host, host:port or host:{{settings.<key>}}, with port in 1-65535"
            )
        };
        if let Some((host, reference)) = text.split_once(":{settings.") {
            let key = reference
                .strip_suffix('}')
                .filter(|key| !key.is_empty() && !key.contains(['{', '}']))
                .ok_or_else(invalid)?;
            if host.contains(':') {
                return Err(invalid());
            }
            let literal = EgressEntry::parse(host).ok_or_else(invalid)?;
            let (host, _) = literal.as_str().rsplit_once(':').expect("canonical port");
            return Ok(Self::SettingPort {
                host: host.to_owned(),
                key: key.to_owned(),
            });
        }
        if let Some((_, port)) = text.rsplit_once(':') {
            if port.parse::<u16>().ok().filter(|port| *port != 0).is_none() {
                return Err(invalid());
            }
        }
        EgressEntry::parse(text)
            .map(Self::Literal)
            .ok_or_else(invalid)
    }
}

fn substitute(text: &str, settings: &BTreeMap<&str, &str>) -> Result<String, String> {
    let mut output = String::new();
    let mut remaining = text;
    while let Some((prefix, reference)) = remaining.split_once('{') {
        output.push_str(prefix);
        let (key, tail) = reference
            .split_once('}')
            .ok_or_else(|| format!("args contains an unclosed reference in {text:?}"))?;
        let value = key
            .strip_prefix("settings.")
            .and_then(|key| settings.get(key))
            .ok_or_else(|| {
                format!("args refers to {{{key}}}, which is not a declared text setting")
            })?;
        output.push_str(value);
        remaining = tail;
    }
    output.push_str(remaining);
    Ok(output)
}
