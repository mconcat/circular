
use crate::cli_agent::{
    CliHarnessAdapter, CliInvocation, CliTurn, EnvValue, executor_owns_environment,
};
use crate::harness_boundary::{BoundaryDeclaration, DeclaredPath, EgressEntry};
use circular_actors::agent_actor::AgentTransport;
use circular_actors::approval_config::{APPROVAL_FIELD, agent_required, controlled};
use circular_runtime::{EffectFailure, FoldedConfig, InterpreterFault};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
#[path = "harness_adapter/registry.rs"]
mod registry;
pub use registry::HarnessRegistry;
use toml_edit::{DocumentMut, Item, TableLike};

#[path = "harness_adapter/endpoint.rs"]
mod endpoint;
use endpoint::EndpointConstructor;
pub use endpoint::EndpointDeclaration;
#[path = "harness_adapter/accounts.rs"]
pub mod accounts;
#[path = "harness_adapter/settings.rs"]
mod settings;
#[path = "harness_adapter/terminal.rs"]
pub mod terminal;
pub(crate) use settings::{AccountSetting, SettingReference};
pub use settings::{HarnessClause, HarnessSettings};

/// Boarded harness sources and their fixture visibility.
type Templates = &'static [(&'static str, &'static str)];
macro_rules! adapter {
    ($name:literal, $fixture:literal $(, $file:literal)*) => {
        (concat!($name, ".toml"), include_str!(concat!("../harness-adapters/", $name, ".toml")), $fixture,
            &[$(($file, include_str!(concat!("../harness-adapters/", $name, "/", $file)))),*])
    };
}
const DECLARATIONS: &[(&str, &str, bool, Templates)] = &[
    adapter!("claude", false),
    adapter!("codex", false),
    adapter!("pi", false, "extension.ts"),
    adapter!("agy", false, "hooks.json"),
    adapter!(
        "opencode",
        false,
        "circular.js",
        "opencode.json",
        "tui.json"
    ),
    adapter!("memory", true),
    adapter!("reference", true),
    adapter!("pty", true),
];

type ResumeFold = fn(&mut circular_runtime::BindResume, &circular_runtime::OutcomePayload);
pub(crate) type HookTrust = fn(
    std::process::Command,
    String,
    Vec<String>,
    crate::diagnostics::StderrCollector,
    crate::harness_session::SessionCancelGate,
) -> crate::harness_session::SessionFuture<Vec<(String, String)>>;

pub(crate) type DeferredPeerSend = Box<
    dyn FnOnce() -> Result<circular_runtime::SubmissionReceipt, circular_runtime::PeerFailure>
        + Send,
>;
pub(crate) type PeerSender = Box<
    dyn FnMut(
            circular_runtime::SendRequest,
        ) -> Result<DeferredPeerSend, circular_runtime::PeerFailure>
        + Send,
>;
type PeerSenderConstructor = fn(
    &circular_runtime::PeerBinding,
    &circular_runtime::BindResume,
    &crate::diagnostics::Diagnostics,
) -> Option<PeerSender>;

struct Protocol {
    peer_sender: Option<PeerSenderConstructor>,
    hook_trust: Option<HookTrust>,
    name: &'static str,
    endpoint: Option<(
        EndpointConstructor,
        ResumeFold,
        &'static [SettingReference<'static>],
    )>,
    sessions: &'static [(
        AgentTransport,
        crate::harness_session::SessionConstructor,
        SessionFeatures,
    )],
}

#[derive(Clone, Copy)]
pub(crate) struct SessionFeatures {
    tools: bool,
    approval: bool,
    result_schema: bool,
    model: bool,
}

const TOOLS_AND_RESULT_SCHEMA: SessionFeatures = SessionFeatures {
    tools: true,
    approval: true,
    result_schema: true,
    model: false,
};

const PROTOCOLS: &[Protocol] = &[
    Protocol {
        name: "claude",
        peer_sender: Some(crate::peer_bridges::claude::peer_sender),
        hook_trust: None,
        endpoint: Some((
            crate::peer_bridges::claude::declared_bridge,
            crate::peer_bridges::claude::fold_resume,
            crate::peer_bridges::claude::ENDPOINT_SETTINGS,
        )),
        sessions: &[(
            AgentTransport::Pipe,
            crate::peer_bridges::claude::declared_session,
            TOOLS_AND_RESULT_SCHEMA,
        )],
    },
    Protocol {
        name: "codex",
        peer_sender: None,
        hook_trust: Some(crate::peer_bridges::codex::hook_trust::ask),
        endpoint: Some((
            crate::peer_bridges::codex::declared_bridge,
            crate::peer_bridges::codex::fold_resume,
            &[],
        )),
        sessions: &[(
            AgentTransport::Pipe,
            crate::peer_bridges::codex::declared_session,
            TOOLS_AND_RESULT_SCHEMA,
        )],
    },
    Protocol {
        name: "acp",
        peer_sender: None,
        hook_trust: None,
        endpoint: Some((
            crate::peer_bridges::acp::declared_bridge,
            crate::peer_bridges::acp::fold_resume,
            &[],
        )),
        sessions: &[(
            AgentTransport::Pipe,
            crate::peer_bridges::acp::declared_session,
            SessionFeatures {
                tools: true,
                approval: true,
                result_schema: false,
                model: true,
            },
        )],
    },
    Protocol {
        name: "hooks",
        peer_sender: None,
        hook_trust: None,
        endpoint: None,
        sessions: &[(
            AgentTransport::Pty,
            crate::peer_bridges::hooks::declared_session,
            SessionFeatures {
                tools: false,
                approval: true,
                result_schema: false,
                model: false,
            },
        )],
    },
    Protocol {
        name: "memory",
        peer_sender: None,
        hook_trust: None,
        endpoint: Some((memory_bridge, circular_runtime::BindResume::recorded, &[])),
        sessions: &[],
    },
];

pub(crate) fn peer_sender(
    binding: &circular_runtime::PeerBinding,
    resume: &circular_runtime::BindResume,
    diagnostics: &crate::diagnostics::Diagnostics,
) -> Option<PeerSender> {
    PROTOCOLS
        .iter()
        .filter_map(|protocol| protocol.peer_sender)
        .find_map(|constructor| constructor(binding, resume, diagnostics))
}

fn protocol(name: &str) -> Option<&'static Protocol> {
    PROTOCOLS.iter().find(|protocol| protocol.name == name)
}

pub(crate) fn hook_trust(name: &str) -> Option<HookTrust> {
    protocol(name)?.hook_trust
}

fn memory_bridge(
    name: circular_runtime::PeerAdapterName,
    _: &HarnessSettings,
    _: Option<&crate::harness_session::SessionBinding>,
) -> Result<crate::execution_profile::PeerAdapterFactory, String> {
    Ok(std::sync::Arc::new(move |_, _, _| {
        Box::new(circular_runtime::MemoryPeerAdapter::new(name.clone()))
    }))
}

/// The executor serving one harness transport.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Runner {
    Session,
    Invoke,
}

pub struct DeclaredHarness {
    test_only: bool,
    name: String,
    pub(crate) invoke: Option<Arc<DeclaredAdapter>>,
    endpoint: Option<EndpointDeclaration>,
    settings: Vec<settings::DeclaredSetting>,
    pub(crate) sign_in: Option<Vec<String>>,
    pub(crate) version: Option<VersionDeclaration>,
    pub session: Option<crate::harness_session::SessionDeclaration>,
    candidates: Vec<DeclaredPath>,
}
impl DeclaredHarness {
    pub(crate) fn candidates(&self, home: &Path) -> std::io::Result<Vec<PathBuf>> {
        self.candidates
            .iter()
            .map(|path| path.resolve(home))
            .collect()
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn version(&self) -> Option<&VersionDeclaration> {
        self.version.as_ref()
    }
    pub(crate) fn probe_version(
        &self,
        program: &Path,
        harness_path: Option<&str>,
        state: &Path,
        home: &Path,
    ) -> Option<circular_protocol::agent_harness_payload::HarnessVersion> {
        self.version
            .as_ref()
            .map(|version| version.probe(program, harness_path, state, home))
    }
    /// Selects the executor serving this transport of the declaration.
    pub fn runner(&self, transport: AgentTransport) -> Option<Runner> {
        if self
            .session
            .as_ref()
            .is_some_and(|session| session.transport(transport).is_some())
        {
            Some(Runner::Session)
        } else if transport == AgentTransport::Pipe && self.invoke.is_some() {
            Some(Runner::Invoke)
        } else {
            None
        }
    }
    /// The transports and the keys of `SessionAsk::HARNESS_KEYS` this declaration takes: each asked
    /// alone of the session judgment commit uses (`judge_declaration`). The candidates answer carries
    /// these.
    pub fn transports(&self) -> impl Iterator<Item = AgentTransport> + '_ {
        AgentTransport::ALL.into_iter().filter(|&transport| {
            judge_declaration(Some(self), &SessionAsk::only(Some(transport), None)).is_ok()
        })
    }
    pub fn config_keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        SessionAsk::HARNESS_KEYS.into_iter().filter(|&key| {
            judge_declaration(Some(self), &SessionAsk::only(None, Some(key))).is_ok()
        })
    }
    pub fn supports_spawn(&self) -> bool {
        self.invoke.is_some() || self.session.is_some()
    }
    pub fn endpoint(&self) -> Option<&EndpointDeclaration> {
        self.endpoint.as_ref()
    }
}

pub fn declaration(name: &str) -> Option<&'static DeclaredHarness> {
    #[cfg(feature = "test-support")]
    if let Some(fixture) = test_declaration(name).filter(|fixture| fixture.session.is_some()) {
        return Some(fixture);
    }
    declared_harnesses().find(|harness| harness.name() == name)
}

/// Resolves the harness runner. A name with no declaration, or whose declaration declares no
/// spawned executor, takes the pipe executor its binding supplies (`supports_spawn` in
/// execution_profile.rs reads the same binding).
pub(crate) fn declared_runner(
    declaration: Option<&DeclaredHarness>,
    transport: AgentTransport,
) -> Option<Runner> {
    match declaration.filter(|declared| declared.supports_spawn()) {
        Some(declared) => declared.runner(transport),
        None => (transport == AgentTransport::Pipe).then_some(Runner::Invoke),
    }
}

/// The transport an agent of `harness` opens: the one it wrote, else its harness
/// declaration's `[session] default`, else a pipe. Admission, assembly, activation and
/// create-inputs arm 4 read this one rule.
pub(crate) fn declared_transport(
    declared: Option<&DeclaredHarness>,
    written: Option<AgentTransport>,
) -> AgentTransport {
    written
        .or_else(|| {
            declared
                .and_then(|declaration| declaration.session.as_ref())
                .and_then(|session| session.default)
        })
        .unwrap_or(AgentTransport::Pipe)
}

/// The facts a session judgment reads from one agent config. References supply presence
/// at commit; their transport, tools and approval values become known at activation.
pub(crate) struct SessionAsk {
    /// Resolved transport and whether the agent omitted it.
    transport: Option<(AgentTransport, bool)>,
    tools: Option<bool>,
    approval: bool,
    result_schema: bool,
    instructions: bool,
    model: bool,
    working_folder: bool,
    terminal: bool,
    /// `capabilities` holds `Edit`.
    edit: bool,
}

impl SessionAsk {
    pub(crate) fn for_declaration(
        declaration: Option<&DeclaredHarness>,
        config: &FoldedConfig,
        refs: &[&str],
    ) -> Result<Self, circular_actors::AgentFactoryError> {
        let fields = config.value().as_object();
        let approval = fields.and_then(|fields| fields.get(APPROVAL_FIELD));
        let present =
            |key| refs.contains(&key) || fields.is_some_and(|fields| fields.get(key).is_some());
        Ok(Self {
            transport: if refs.contains(&"transport") {
                None
            } else {
                let written = circular_actors::agent_actor::declared_transport(config)?;
                Some((declared_transport(declaration, written), written.is_none()))
            },
            tools: if refs.contains(&"tools") {
                None
            } else {
                Some(
                    fields
                        .and_then(|fields| fields.get("tools"))
                        .and_then(circular_core::Value::as_array)
                        .is_some_and(|tools| !tools.is_empty()),
                )
            },
            approval: !refs.contains(&APPROVAL_FIELD)
                && (controlled(approval) || agent_required(approval).unwrap_or(false)),
            result_schema: present("result_schema"),
            instructions: present("instructions"),
            model: present("model"),
            working_folder: present("working_folder"),
            terminal: present("terminal"),
            edit: Self::edit(config),
        })
    }

    pub(crate) fn edit(config: &FoldedConfig) -> bool {
        config
            .value()
            .as_object()
            .and_then(|fields| fields.get(circular_actors::capability_config::FIELD))
            .and_then(circular_core::Value::as_object)
            .is_some_and(|capabilities| {
                circular_actors::capability_config::name(circular_runtime::Capability::Edit)
                    .is_some_and(|edit| capabilities.get(edit).is_some())
            })
    }

    /// The agent config keys a harness declaration decides apart from a transport: the slots of
    /// `SessionRefusal::HarnessKey`, in the order the session judgment refuses them.
    pub(crate) const HARNESS_KEYS: [&'static str; 3] =
        ["instructions", "model", "capabilities.Edit"];

    /// An ask that holds only a written `transport` or only `key` of `HARNESS_KEYS`, so the session
    /// judgment answers whether the declaration takes it (`DeclaredHarness::transports`,
    /// `DeclaredHarness::config_keys`).
    fn only(transport: Option<AgentTransport>, key: Option<&str>) -> Self {
        Self {
            transport: transport.map(|transport| (transport, false)),
            tools: None,
            approval: false,
            result_schema: false,
            instructions: key == Some("instructions"),
            model: key == Some("model"),
            working_folder: false,
            terminal: false,
            edit: key == Some("capabilities.Edit"),
        }
    }
}

/// A config field refused by the resolved session transport.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UnsupportedTransportKey {
    pub(crate) key: &'static str,
    transport: AgentTransport,
    omitted: bool,
    any_transport: bool,
}

impl fmt::Display for UnsupportedTransportKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.any_transport {
            write!(
                f,
                "config.{} is not supported by transport {}",
                self.key,
                self.transport.as_str()
            )?;
        } else {
            write!(
                f,
                "config.{} is not supported on any transport of this harness (selected transport {})",
                self.key,
                self.transport.as_str()
            )?;
        }
        if self.omitted {
            f.write_str(" (omitted, default)")?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) enum SessionRefusal {
    Transport,
    TransportKey(UnsupportedTransportKey),
    HarnessKey(&'static str),
}

impl SessionRefusal {
    pub(crate) fn slot(&self) -> &'static str {
        match self {
            Self::Transport => "transport",
            Self::TransportKey(unsupported) => unsupported.key,
            Self::HarnessKey(key) => key,
        }
    }
}

impl fmt::Display for SessionRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TransportKey(unsupported) => unsupported.fmt(formatter),
            _ => write!(
                formatter,
                "harness declaration does not support config.{}",
                self.slot()
            ),
        }
    }
}

/// Commit, creation queries and activation judge the same session facts. Only rules
/// reading an unresolved value wait for activation. A resolved session returns its transport
/// for assembly. An invoke or an unresolved transport has no selected session.
pub(crate) fn judge_declaration(
    declared: Option<&DeclaredHarness>,
    ask: &SessionAsk,
) -> Result<Option<AgentTransport>, SessionRefusal> {
    let session = declared.and_then(|declaration| declaration.session.as_ref());
    let model = session.and_then(|session| session.model.as_ref());
    let (serves_session, supports_model, session_transport) =
        if let Some((transport, omitted)) = ask.transport {
            let unsupported = |key, any_transport| {
                SessionRefusal::TransportKey(UnsupportedTransportKey {
                    key,
                    transport,
                    omitted,
                    any_transport,
                })
            };
            let runner = declared_runner(declared, transport).ok_or(SessionRefusal::Transport)?;
            let features = match runner {
                Runner::Session => {
                    session
                        .and_then(|session| session.transport(transport))
                        .expect("the runner selected a declared session transport")
                        .features
                }
                Runner::Invoke => TOOLS_AND_RESULT_SCHEMA,
            };
            if transport != AgentTransport::Pty && ask.terminal {
                let any = session.is_some_and(|s| s.transport(AgentTransport::Pty).is_some());
                return Err(unsupported("terminal", any));
            }
            if !features.result_schema && ask.result_schema {
                let any = declared.is_some_and(|d| d.invoke.is_some())
                    || session.is_some_and(|s| {
                        AgentTransport::ALL
                            .into_iter()
                            .any(|t| s.transport(t).is_some_and(|tr| tr.features.result_schema))
                    });
                return Err(unsupported("result_schema", any));
            }
            if !features.tools && ask.tools == Some(true) {
                let any = declared.is_some_and(|d| d.invoke.is_some())
                    || session.is_some_and(|s| {
                        AgentTransport::ALL
                            .into_iter()
                            .any(|t| s.transport(t).is_some_and(|tr| tr.features.tools))
                    });
                return Err(unsupported("tools", any));
            }
            if !features.approval && ask.approval {
                let any = session.is_some_and(|s| {
                    AgentTransport::ALL
                        .into_iter()
                        .any(|t| s.transport(t).is_some_and(|tr| tr.features.approval))
                });
                return Err(unsupported(APPROVAL_FIELD, any));
            }
            let serves_session = runner == Runner::Session;
            if ask.working_folder
                && !(serves_session
                    && session.is_some_and(|session| session.working_folder.contains(&transport)))
            {
                let any = session.is_some_and(|s| !s.working_folder.is_empty());
                return Err(unsupported("working_folder", any));
            }
            (
                serves_session,
                serves_session
                    && (features.model || model.is_some_and(|model| model.takes_args(transport))),
                serves_session.then_some(transport),
            )
        } else {
            let has_session_transport = declared.is_some_and(|declared| {
                AgentTransport::ALL
                    .into_iter()
                    .any(|transport| declared.runner(transport) == Some(Runner::Session))
            });
            (has_session_transport, model.is_some(), None)
        };
    if ask.instructions
        && !(serves_session && session.is_some_and(|session| session.instructions.is_some()))
    {
        return Err(SessionRefusal::HarnessKey("instructions"));
    }
    if ask.model && !supports_model {
        return Err(SessionRefusal::HarnessKey("model"));
    }
    if ask.edit && !serves_session {
        return Err(SessionRefusal::HarnessKey("capabilities.Edit"));
    }
    Ok(session_transport)
}

pub fn declared_harnesses() -> impl Iterator<Item = &'static DeclaredHarness> {
    all_declarations()
        .iter()
        .filter(|harness| !harness.test_only)
        .map(Arc::as_ref)
}

pub fn test_declaration(name: &str) -> Option<&'static DeclaredHarness> {
    all_declarations()
        .iter()
        .find(|harness| harness.test_only && harness.name() == name)
        .map(Arc::as_ref)
}

fn all_declarations() -> &'static [Arc<DeclaredHarness>] {
    static DECLARED: OnceLock<Vec<Arc<DeclaredHarness>>> = OnceLock::new();
    DECLARED.get_or_init(|| {
        let mut names = std::collections::BTreeSet::new();
        DECLARATIONS
            .iter()
            .map(|(file, source, test_only, files)| {
                let ParsedDeclaration::Harness(harness) =
                    parse_source(source, *test_only, &BUILT_IN, |name| {
                        files
                            .iter()
                            .find(|(file, _)| *file == name)
                            .map(|(_, text)| text.to_string())
                            .ok_or_else(|| error(format!("unknown session template {name:?}")))
                    })
                    .unwrap_or_else(|e| panic!("harness declaration {file}: {e}"))
                else {
                    unreachable!("built-in vocabulary")
                };
                assert!(
                    names.insert(harness.name.clone()),
                    "duplicate harness declaration: {}",
                    harness.name
                );
                Arc::new(harness)
            })
            .collect()
    })
}

enum DeclarationKind {
    Harness,
    Terminal,
}
struct DeclarationVocabulary {
    at: &'static str,
    root: &'static [&'static str],
    settings: &'static [&'static str],
    boundary: &'static [&'static str],
    kind: DeclarationKind,
}
const BUILT_IN: DeclarationVocabulary = DeclarationVocabulary {
    at: "harness",
    root: &[
        "name",
        "invoke",
        "env",
        "output",
        "boundary",
        "detect",
        "endpoint",
        "session",
        "settings",
        "instructions",
        "model",
        "skills",
        "working_folder",
        "accounts",
        "auth_check",
        "sign_in",
        "version",
    ],
    settings: &["path", "text", "choice", "default"],
    boundary: &[
        "egress",
        "write",
        "write_denied",
        "login",
        "loopback",
        "pseudo_terminals",
    ],
    kind: DeclarationKind::Harness,
};
enum ParsedDeclaration {
    Harness(DeclaredHarness),
    Terminal(terminal::ParsedTerminal),
}
fn parse_declaration(
    source: &str,
    test_only: bool,
    vocabulary: &DeclarationVocabulary,
) -> Result<ParsedDeclaration, DeclarationError> {
    parse_source(source, test_only, vocabulary, |name| {
        Err(error(format!("unknown session template {name:?}")))
    })
}
fn parse_source(
    source: &str,
    test_only: bool,
    vocabulary: &DeclarationVocabulary,
    template: impl Fn(&str) -> Result<String, DeclarationError>,
) -> Result<ParsedDeclaration, DeclarationError> {
    let document = source
        .parse::<DocumentMut>()
        .map_err(|e| error(e.to_string()))?;
    let root = Section::of(document.as_item(), vocabulary.at, vocabulary.root)?;
    let name = root.string("name")?;
    let args = root.strings("args")?;
    let settings = settings::parse(root.get("settings"), root.get("env"), vocabulary)?;
    if let DeclarationKind::Terminal = vocabulary.kind {
        let egress = root
            .section("boundary", vocabulary.boundary)?
            .map(|boundary| boundary.strings("egress"))
            .transpose()?
            .unwrap_or_default()
            .into_iter()
            .map(|text| terminal::DeclaredEgress::parse(&text).map_err(error))
            .collect::<Result<_, _>>()?;
        return Ok(ParsedDeclaration::Terminal(terminal::ParsedTerminal {
            name,
            args,
            settings,
            egress,
        }));
    }
    let instructions = InstructionsDeclaration::parse(&root)?;
    let model = ModelDeclaration::parse(&root)?;
    let skills = SkillsDeclaration::parse(&root)?;
    let working_folder = working_folder_transports(&root)?;
    let auth_check = crate::harness_login::AuthCheck::parse(&root)?;
    let version = VersionDeclaration::parse(&root)?;
    let sign_in = root
        .section("sign_in", &["args"])?
        .map(|section| {
            let args = section.strings("args")?;
            if args.is_empty() {
                return Err(error("sign_in.args must name the command"));
            }
            Ok(args)
        })
        .transpose()?;
    let candidates = root
        .section("detect", &["candidates"])?
        .map(|detect| paths(&detect, "candidates"))
        .transpose()?
        .unwrap_or_default();
    let invoke = root
        .get("invoke")
        .map(|_| DeclaredAdapter::from_section(&root).map(Arc::new))
        .transpose()?;
    let endpoint = root
        .get("endpoint")
        .map(|item| EndpointDeclaration::parse(&name, item, &settings))
        .transpose()?;
    let session = root
        .get("session")
        .map(|item| {
            let clause = item
                .as_table_like()
                .ok_or_else(|| error("session must be a table"))?;
            let mut default = None;
            let mut transports = std::collections::HashMap::new();
            for (key, settings) in clause.iter() {
                if key == "default" {
                    default = Some(
                        settings
                            .as_str()
                            .and_then(circular_actors::agent_actor::AgentTransport::from_str)
                            .filter(|transport| {
                                clause
                                    .get(transport.as_str())
                                    .is_some_and(Item::is_table_like)
                            })
                            .ok_or_else(|| {
                                error("session.default is not a declared session transport")
                            })?,
                    );
                    continue;
                }
                let transport = circular_actors::agent_actor::AgentTransport::from_str(key)
                    .ok_or_else(|| error("unknown session transport"))?;
                let &(_, constructor, features) = settings
                    .get("bridge")
                    .and_then(Item::as_str)
                    .and_then(protocol)
                    .and_then(|protocol| {
                        protocol
                            .sessions
                            .iter()
                            .find(|(kind, _, _)| *kind == transport)
                    })
                    .ok_or_else(|| error("session bridge does not match its constructor"))?;
                let mut settings = settings.clone();
                if let Some(slots) = settings.get_mut("files").and_then(Item::as_table_like_mut) {
                    for (_, slot) in slots.iter_mut() {
                        let file = slot
                            .as_str()
                            .ok_or_else(|| error("session template must name a file"))?;
                        *slot = toml_edit::value(template(file)?);
                    }
                }
                let factory =
                    constructor(transport, &settings, clause).map_err(|message| error(&message))?;
                let session = factory();
                let features = SessionFeatures {
                    tools: features.tools || session.template_tools(),
                    approval: features.approval && session.takes_approval(),
                    ..features
                };
                transports.insert(
                    transport,
                    crate::harness_session::SessionProtocol {
                        factory,
                        features,
                        settings,
                    },
                );
            }
            if transports.is_empty() {
                return Err(error("session must declare a transport"));
            }
            let boundary_section =
                Section::of(root.required("boundary")?, "boundary", vocabulary.boundary)?;
            let loopback = boundary_section
                .get("loopback")
                .map(|item| match item.as_str() {
                    Some("listen") => Ok(crate::harness_boundary::Loopback::Listen),
                    Some("own_port") => Ok(crate::harness_boundary::Loopback::OwnPort),
                    _ => Err(error("boundary.loopback must be listen or own_port")),
                })
                .transpose()?;
            let (accounts, signals) = root
                .get("accounts")
                .map(accounts::AccountDeclaration::parse)
                .transpose()?
                .unwrap_or_default();
            Ok(crate::harness_session::SessionDeclaration {
                default,
                accounts: accounts.map(std::sync::Arc::new),
                signals,
                instructions: instructions.clone(),
                model,
                skills: skills.clone(),
                working_folder: working_folder.clone(),
                auth_check: auth_check.clone(),
                version: version.clone(),
                transports,
                env_remove: root
                    .section("env", &["remove", "set"])?
                    .as_ref()
                    .map(|env| env.strings("remove"))
                    .transpose()?
                    .unwrap_or_default(),
                env_set: root
                    .section("env", &["remove", "set"])?
                    .as_ref()
                    .map(env_set)
                    .transpose()?
                    .unwrap_or_default(),
                boundary: boundary(&boundary_section)?,
                loopback,
                pseudo_terminals: boundary_section
                    .get("pseudo_terminals")
                    .map(|item| {
                        item.as_bool()
                            .ok_or_else(|| error("boundary.pseudo_terminals must be boolean"))
                    })
                    .transpose()?
                    .unwrap_or(false),
            })
        })
        .transpose()?;
    if invoke.is_none() && endpoint.is_none() && session.is_none() {
        return Err(error("harness has no session implementation"));
    }
    let harness = DeclaredHarness {
        test_only,
        name,
        invoke,
        endpoint,
        settings,
        session,
        candidates,
        sign_in,
        version,
    };
    harness.validate_setting_references()?;
    Ok(ParsedDeclaration::Harness(harness))
}

const HOST: &str = include_str!("../harness-adapters/host.toml");

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct DeclarationError(String);

impl std::fmt::Display for DeclarationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

pub(crate) fn error(message: impl Into<String>) -> DeclarationError {
    DeclarationError(message.into())
}

fn invalid() -> EffectFailure {
    EffectFailure::InterpreterFault(InterpreterFault::InvalidInput)
}

/// Spawn adapters are a projection of the single harness declaration table.
pub(crate) fn declared_adapters() -> impl Iterator<Item = &'static DeclaredAdapter> {
    declared_harnesses().filter_map(|harness| harness.invoke.as_deref())
}

pub(crate) fn host_secrets() -> &'static [DeclaredPath] {
    static SECRETS: OnceLock<Vec<DeclaredPath>> = OnceLock::new();
    SECRETS.get_or_init(|| {
        parse_host(HOST).unwrap_or_else(|error| panic!("harness host declaration: {error}"))
    })
}

fn parse_host(source: &str) -> Result<Vec<DeclaredPath>, DeclarationError> {
    let document = source
        .parse::<DocumentMut>()
        .map_err(|error| DeclarationError(format!("not TOML: {error}")))?;
    let root = Section::of(document.as_item(), "host", &["secrets"])?;
    root.required("secrets")?;
    paths(&root, "secrets")
}

fn paths(section: &Section<'_>, key: &str) -> Result<Vec<DeclaredPath>, DeclarationError> {
    section
        .strings(key)?
        .iter()
        .map(|text| {
            DeclaredPath::parse(text).ok_or_else(|| {
                error(format!(
                    "invalid path in {}.{key}: {text:?}. Use an absolute path, a path starting with ~/, or a settings reference with an optional subpath. Do not use ..",
                    section.at
                ))
            })
        })
        .collect()
}

fn boundary(section: &Section<'_>) -> Result<BoundaryDeclaration, DeclarationError> {
    let egress = section
        .strings("egress")?
        .iter()
        .map(|text| {
            EgressEntry::parse(text).ok_or_else(|| {
                error(format!(
                    "{}.egress entry {text:?} must use host, host:port or host:*",
                    section.at
                ))
            })
        })
        .collect::<Result<_, _>>()?;
    Ok(BoundaryDeclaration {
        egress,
        write: paths(section, "write")?,
        write_denied: paths(section, "write_denied")?,
        login: paths(section, "login")?,
    })
}

fn validate_environment_name(at: &str, name: &str) -> Result<(), DeclarationError> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err(error(format!("{at} is not an environment name")));
    }
    if executor_owns_environment(name) {
        return Err(error(format!("{at} is owned by the executor")));
    }
    Ok(())
}

fn env_set(env: &Section<'_>) -> Result<Vec<(String, EnvValue)>, DeclarationError> {
    let Some(item) = env.get("set") else {
        return Ok(Vec::new());
    };
    let table = item
        .as_table_like()
        .ok_or_else(|| error(format!("{}.set must be a table", env.at)))?;
    table
        .iter()
        .map(|(name, value)| {
            let at = format!("{}.set.{name}", env.at);
            validate_environment_name(&at, name)?;
            let value = value
                .as_str()
                .ok_or_else(|| error(format!("{at} must be a string")))?;
            let value = match value {
                "{tmp}" => EnvValue::NodeTemp,
                "{socket_folder}" => EnvValue::SocketFolder,
                _ => EnvValue::Literal(value.to_owned()),
            };
            Ok((name.to_owned(), value))
        })
        .collect()
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Arg {
    Literal(String),
    Prompt,
}

circular_core::closed_table! {
    enum PromptPlacement {
        Stdin => "stdin",
        Argument => "argument",
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DeclaredAdapter {
    name: String,
    new: Vec<Arg>,
    resume: Vec<Arg>,
    prompt: PromptPlacement,
    env_remove: Vec<String>,
    env_set: Vec<(String, EnvValue)>,
    output_session: Option<String>,
    boundary: BoundaryDeclaration,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl SemVer {
    pub fn parse_strict(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let major = parts.next()?.parse::<u64>().ok()?;
        let minor = parts.next()?.parse::<u64>().ok()?;
        let patch = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
        })
    }

    /// Extracts the first `MAJOR.MINOR.PATCH` integer triple in generic CLI version output.
    pub fn extract_first(output: &str) -> Option<Self> {
        let bytes = output.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if !bytes[index].is_ascii_digit() {
                index += 1;
                continue;
            }
            if index > 0 && bytes[index - 1] == b'.' {
                while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.')
                {
                    index += 1;
                }
                continue;
            }
            let read_digits = |from: usize| -> Option<(u64, usize)> {
                let mut end = from;
                while end < bytes.len() && bytes[end].is_ascii_digit() {
                    end += 1;
                }
                if end == from {
                    return None;
                }
                let value = std::str::from_utf8(&bytes[from..end])
                    .ok()?
                    .parse::<u64>()
                    .ok()?;
                Some((value, end))
            };
            if let Some((major, after_major)) = read_digits(index)
                && bytes.get(after_major) == Some(&b'.')
                && let Some((minor, after_minor)) = read_digits(after_major + 1)
                && bytes.get(after_minor) == Some(&b'.')
                && let Some((patch, after_patch)) = read_digits(after_minor + 1)
            {
                if bytes.get(after_patch) == Some(&b'.')
                    && bytes.get(after_patch + 1).is_some_and(u8::is_ascii_digit)
                {
                    index = after_patch + 1;
                    while index < bytes.len()
                        && (bytes[index].is_ascii_digit() || bytes[index] == b'.')
                    {
                        index += 1;
                    }
                    continue;
                }
                return Some(Self {
                    major,
                    minor,
                    patch,
                });
            }
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
        }
        None
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VersionDeclaration {
    pub args: Vec<String>,
    pub minimum: SemVer,
    pub update: Option<String>,
}

type VersionCacheKey = crate::harness_boundary::VersionProbeCacheKey;

fn version_cache()
-> &'static std::sync::Mutex<std::collections::HashMap<VersionCacheKey, Option<SemVer>>> {
    static CACHE: OnceLock<
        std::sync::Mutex<std::collections::HashMap<VersionCacheKey, Option<SemVer>>>,
    > = OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

const VERSION_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
const VERSION_PROBE_MAX_BYTES: usize = 64 * 1024;

impl VersionDeclaration {
    fn parse(root: &Section<'_>) -> Result<Option<Self>, DeclarationError> {
        let Some(section) = root.section("version", &["args", "minimum", "update"])? else {
            return Ok(None);
        };
        section.required("args")?;
        let args = section.strings("args")?;
        if args.is_empty() {
            return Err(error("version.args must name at least one argument"));
        }
        let minimum_text = section.string("minimum")?;
        let minimum = SemVer::parse_strict(&minimum_text)
            .ok_or_else(|| error("version.minimum must be MAJOR.MINOR.PATCH"))?;
        let update = match section.get("update") {
            Some(_) => {
                let text = section.string("update")?;
                if text.is_empty() {
                    return Err(error("version.update must not be empty"));
                }
                Some(text)
            }
            None => None,
        };
        Ok(Some(Self {
            args,
            minimum,
            update,
        }))
    }

    pub(crate) fn unknown(&self) -> circular_protocol::agent_harness_payload::HarnessVersion {
        use circular_protocol::agent_harness_payload::{HarnessVersion, HarnessVersionStatus};
        HarnessVersion {
            status: HarnessVersionStatus::Unknown,
            installed: None,
            minimum: Some(self.minimum.to_string()),
            update: self.update.clone(),
        }
    }

    pub(crate) fn probe(
        &self,
        program: &Path,
        harness_path: Option<&str>,
        state: &Path,
        home: &Path,
    ) -> circular_protocol::agent_harness_payload::HarnessVersion {
        self.measure(program, harness_path, state, home, false, None)
            .unwrap_or_else(|_| self.unknown())
    }

    pub(crate) fn refresh(
        &self,
        program: &Path,
        harness_path: Option<&str>,
        state: &Path,
        home: &Path,
    ) -> circular_protocol::agent_harness_payload::HarnessVersion {
        self.measure(program, harness_path, state, home, true, None)
            .unwrap_or_else(|_| self.unknown())
    }

    pub(crate) fn try_refresh_cancellable(
        &self,
        program: &Path,
        harness_path: Option<&str>,
        state: &Path,
        home: &Path,
        cancellation: &crate::direct_effect::SubprocessCancellation,
    ) -> Result<
        circular_protocol::agent_harness_payload::HarnessVersion,
        circular_runtime::InterpreterFault,
    > {
        self.measure(program, harness_path, state, home, true, Some(cancellation))
    }

    fn measure(
        &self,
        program: &Path,
        harness_path: Option<&str>,
        state: &Path,
        home: &Path,
        refresh: bool,
        cancellation: Option<&crate::direct_effect::SubprocessCancellation>,
    ) -> Result<
        circular_protocol::agent_harness_payload::HarnessVersion,
        circular_runtime::InterpreterFault,
    > {
        use circular_protocol::agent_harness_payload::{HarnessVersion, HarnessVersionStatus};

        let minimum = Some(self.minimum.to_string());
        let update = self.update.clone();
        let Some(ctx) = crate::harness_boundary::VersionProbeContext::resolve(program, state, home)
        else {
            return Ok(HarnessVersion {
                status: HarnessVersionStatus::Unknown,
                installed: None,
                minimum,
                update,
            });
        };
        let path = version_probe_path(program, ctx.real_program(), harness_path);
        let key = ctx.cache_key(&self.args, &path);
        let cached = if refresh {
            None
        } else {
            version_cache()
                .lock()
                .expect("version cache")
                .get(&key)
                .copied()
        };
        let extracted = match cached {
            Some(cached) => cached,
            None => {
                let (probed, cacheable) =
                    probe_program_semver(&ctx, &self.args, &path, cancellation)?;
                if cacheable {
                    version_cache()
                        .lock()
                        .expect("version cache")
                        .insert(key, probed);
                    probed
                } else {
                    None
                }
            }
        };
        let Some(installed) = extracted else {
            return Ok(HarnessVersion {
                status: HarnessVersionStatus::Unknown,
                installed: None,
                minimum,
                update,
            });
        };
        let status = if installed >= self.minimum {
            HarnessVersionStatus::Compatible
        } else {
            HarnessVersionStatus::Unsupported
        };
        Ok(HarnessVersion {
            status,
            installed: Some(installed.to_string()),
            minimum,
            update,
        })
    }

    #[cfg(test)]
    pub(crate) fn cached_status(
        &self,
        program: &Path,
        harness_path: Option<&str>,
        state: &Path,
        home: &Path,
    ) -> Option<circular_protocol::agent_harness_payload::HarnessVersionStatus> {
        use circular_protocol::agent_harness_payload::HarnessVersionStatus;
        let ctx = crate::harness_boundary::VersionProbeContext::resolve(program, state, home)?;
        let path = version_probe_path(program, ctx.real_program(), harness_path);
        let key = ctx.cache_key(&self.args, &path);
        let cached = *version_cache().lock().expect("version cache").get(&key)?;
        Some(match cached {
            None => HarnessVersionStatus::Unknown,
            Some(installed) if installed >= self.minimum => HarnessVersionStatus::Compatible,
            Some(_) => HarnessVersionStatus::Unsupported,
        })
    }

    pub(crate) fn try_is_unsupported_cancellable(
        &self,
        program: &Path,
        harness_path: Option<&str>,
        state: &Path,
        home: &Path,
        cancellation: &crate::direct_effect::SubprocessCancellation,
    ) -> Result<bool, circular_runtime::InterpreterFault> {
        Ok(self
            .measure(
                program,
                harness_path,
                state,
                home,
                false,
                Some(cancellation),
            )?
            .status
            == circular_protocol::agent_harness_payload::HarnessVersionStatus::Unsupported)
    }
}

fn version_probe_path(
    program: &Path,
    real_program: &Path,
    harness_path: Option<&str>,
) -> std::ffi::OsString {
    let mut dirs = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut push_dir = |dir: PathBuf| {
        if dir.is_absolute() && seen.insert(dir.clone()) {
            dirs.push(dir);
        }
    };
    if let Some(parent) = program.parent() {
        push_dir(parent.to_path_buf());
    }
    if let Some(parent) = real_program.parent() {
        push_dir(parent.to_path_buf());
    }
    if let Some(saved) = harness_path {
        for dir in std::env::split_paths(saved) {
            push_dir(dir);
        }
    }
    if let Some(ambient) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&ambient) {
            push_dir(dir);
        }
    }
    for standard in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
        push_dir(PathBuf::from(standard));
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

fn probe_program_semver(
    ctx: &crate::harness_boundary::VersionProbeContext,
    args: &[String],
    path: &std::ffi::OsStr,
    cancellation: Option<&crate::direct_effect::SubprocessCancellation>,
) -> Result<(Option<SemVer>, bool), circular_runtime::InterpreterFault> {
    use crate::direct_effect::{DeadlineRun, drive_until, explicit_child_environment};
    use circular_runtime::{EffectFailure, InterpreterFault};
    let owned_cancellation;
    let cancellation = match cancellation {
        Some(provided) => provided,
        None => {
            owned_cancellation = crate::direct_effect::SubprocessCancellation::default();
            &owned_cancellation
        }
    };
    if cancellation.is_cancelled() {
        return Ok((None, false));
    }
    let Ok(temp) = crate::unique_temp_dir::UniqueTempDir::try_new("circular-version-probe") else {
        return Ok((None, false));
    };
    let work = temp.path().join("work");
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    if builder.create(&work).is_err() {
        return Ok((None, false));
    }
    let Ok(real_work) = crate::harness_boundary::real_path(&work) else {
        return Ok((None, false));
    };
    let Ok((boundary, launch)) =
        crate::harness_boundary::TurnBoundary::for_version_probe(ctx, &real_work)
    else {
        return Ok((None, false));
    };
    let profile = boundary.offline_profile();
    let Ok(mut command) = crate::harness_boundary::bounded_command(
        launch,
        args,
        || Ok(profile),
        circular_runtime::Capability::AgentHarness,
    ) else {
        return Ok((None, false));
    };
    explicit_child_environment(&mut command);
    command
        .current_dir(&real_work)
        .env("TMPDIR", &real_work)
        .env("PATH", path);
    match ctx.real_home() {
        Some(home) => {
            command.env("HOME", home);
        }
        None => {
            command.env_remove("HOME");
        }
    }
    if !ctx.still_matches() {
        return Ok((None, false));
    }
    let deadline = std::time::Instant::now() + VERSION_PROBE_TIMEOUT;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let run = drive_until(&mut command, deadline, cancellation, |stream, bytes| {
        let target = if stream == 0 {
            &mut stdout
        } else {
            &mut stderr
        };
        let room = VERSION_PROBE_MAX_BYTES.saturating_sub(target.len());
        if room > 0 {
            target.extend_from_slice(&bytes[..bytes.len().min(room)]);
        }
    });
    if !ctx.still_matches() {
        return Ok((None, false));
    }
    let run = match run {
        Ok(run) => run,
        Err(EffectFailure::InterpreterFault(InterpreterFault::ResourceExhausted)) => {
            return Err(InterpreterFault::ResourceExhausted);
        }
        Err(_) => return Ok((None, false)),
    };
    let DeadlineRun::Exited(status) = run else {
        return Ok((None, false));
    };
    let parsed = if status.success() {
        let out_text = String::from_utf8_lossy(&stdout);
        SemVer::extract_first(&out_text).or_else(|| {
            let err_text = String::from_utf8_lossy(&stderr);
            SemVer::extract_first(&err_text)
        })
    } else {
        None
    };
    Ok((parsed, true))
}

/// The harness-owned filename and argument spelling for an agent's config text.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct InstructionsDeclaration {
    file: String,
    args: Vec<String>,
}

impl InstructionsDeclaration {
    fn parse(root: &Section<'_>) -> Result<Option<Self>, DeclarationError> {
        let declaration = root
            .section("instructions", &["file", "args"])?
            .map(|section| {
                let file = section.string("file")?;
                if file.is_empty()
                    || file == "."
                    || file == ".."
                    || file.contains(['/', '\\', '\0'])
                {
                    return Err(error(
                        "instructions.file must be a file name inside the node folder",
                    ));
                }
                Ok(Self {
                    file,
                    args: section.strings("args")?,
                })
            })
            .transpose()?;
        if declaration.is_some() && root.get("session").is_none() {
            return Err(error("using instructions requires a session"));
        }
        Ok(declaration)
    }
}

#[derive(Clone)]
pub(crate) struct ModelDeclaration {
    args: Vec<String>,
    transports: Option<Vec<AgentTransport>>,
}

impl ModelDeclaration {
    fn takes_args(&self, transport: AgentTransport) -> bool {
        self.transports
            .as_ref()
            .is_none_or(|list| list.contains(&transport))
    }

    pub(crate) fn arguments(&self, transport: AgentTransport, model: &str) -> Vec<String> {
        if self.takes_args(transport) {
            self.args
                .iter()
                .map(|arg| arg.replace("{model}", model))
                .collect()
        } else {
            Vec::new()
        }
    }

    fn parse(root: &Section<'_>) -> Result<Option<Self>, DeclarationError> {
        let Some(section) = root.section("model", &["args", "transports"])? else {
            return Ok(None);
        };
        if root.get("session").is_none() {
            return Err(error("using model requires a session"));
        }
        section.required("args")?;
        Ok(Some(Self {
            args: section.strings("args")?,
            transports: section
                .get("transports")
                .map(|_| declared_transports(root, &section))
                .transpose()?,
        }))
    }
}

/// The harness-owned root and argument spelling for the installed public skill.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SkillsDeclaration {
    pub(crate) root: String,
    pub(crate) args: Vec<String>,
}

impl SkillsDeclaration {
    fn parse(root: &Section<'_>) -> Result<Option<Self>, DeclarationError> {
        let declaration = root
            .section("skills", &["root", "args"])?
            .map(|section| {
                let root = section.string("root")?;
                if root.is_empty()
                    || root.contains('\0')
                    || Path::new(&root).is_absolute()
                    || Path::new(&root)
                        .components()
                        .any(|part| matches!(part, std::path::Component::ParentDir))
                {
                    return Err(error(
                        "skills.root must be a nonempty relative path inside the node folder without ..",
                    ));
                }
                Ok(Self {
                    root,
                    args: section.strings("args")?,
                })
            })
            .transpose()?;
        if declaration.is_some() && root.get("session").is_none() {
            return Err(error("using skills requires a session"));
        }
        Ok(declaration)
    }
}

/// `[working_folder] transports`: the declared session transports whose child takes the
/// agent's working folder as its starting folder.
fn working_folder_transports(
    root: &Section<'_>,
) -> Result<Vec<circular_actors::agent_actor::AgentTransport>, DeclarationError> {
    let Some(section) = root.section("working_folder", &["transports"])? else {
        return Ok(Vec::new());
    };
    declared_transports(root, &section)
}

fn declared_transports(
    root: &Section<'_>,
    section: &Section<'_>,
) -> Result<Vec<AgentTransport>, DeclarationError> {
    let session = root.get("session").and_then(Item::as_table_like);
    section
        .strings("transports")?
        .iter()
        .map(|text| {
            circular_actors::agent_actor::AgentTransport::from_str(text)
                .filter(|_| session.is_some_and(|session| session.contains_key(text)))
                .ok_or_else(|| {
                    error(format!(
                        "{}.transports entry is not a declared session transport",
                        section.at
                    ))
                })
        })
        .collect()
}

/// The file is derived from config at opening, never read back as configuration.
/// Each `{node_folder}` in the file's text expands to the agent's absolute node folder path.
pub(crate) fn mount_instructions(
    declaration: Option<&InstructionsDeclaration>,
    instructions: Option<&str>,
    folder: &Path,
) -> Result<Vec<String>, EffectFailure> {
    use std::io::{Read, Seek, Write};
    use std::os::unix::fs::OpenOptionsExt;

    let Some(declaration) = declaration else {
        return if instructions.is_some() {
            Err(invalid())
        } else {
            Ok(Vec::new())
        };
    };
    let io = |error: std::io::Error| {
        if matches!(
            error.raw_os_error(),
            Some(nix::libc::ELOOP | nix::libc::EISDIR)
        ) {
            invalid()
        } else {
            EffectFailure::InterpreterFault(error.kind().into())
        }
    };
    let file = folder.join(&declaration.file);
    let Some(instructions) = instructions else {
        match std::fs::remove_file(file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io(error)),
        }
        return Ok(Vec::new());
    };
    let instructions = instructions.replace("{node_folder}", folder.to_str().ok_or_else(invalid)?);
    let mut opened = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(&file)
        .map_err(io)?;
    if !opened.metadata().map_err(io)?.is_file() {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    opened.read_to_end(&mut bytes).map_err(io)?;
    if bytes != instructions.as_bytes() {
        opened.rewind().map_err(io)?;
        opened.write_all(instructions.as_bytes()).map_err(io)?;
        opened.set_len(instructions.len() as u64).map_err(io)?;
    }
    let file = file.to_str().ok_or_else(invalid)?;
    Ok(declaration
        .args
        .iter()
        .map(|arg| arg.replace("{instructions}", file))
        .collect())
}

pub(crate) struct Section<'a> {
    at: String,
    table: &'a dyn TableLike,
}

impl<'a> Section<'a> {
    pub(crate) fn of(
        item: &'a Item,
        at: impl Into<String>,
        keys: &[&str],
    ) -> Result<Self, DeclarationError> {
        let at = at.into();
        let table = item
            .as_table_like()
            .ok_or_else(|| error(format!("{at} must be a table")))?;
        if let Some((unknown, _)) = table.iter().find(|(key, _)| !keys.contains(key)) {
            return Err(error(format!("{at}.{unknown} is not a declaration key")));
        }
        Ok(Self { at, table })
    }

    pub(crate) fn get(&self, key: &str) -> Option<&'a Item> {
        self.table.get(key)
    }

    fn required(&self, key: &str) -> Result<&'a Item, DeclarationError> {
        self.get(key)
            .ok_or_else(|| error(format!("{}.{key} is required", self.at)))
    }

    pub(crate) fn string(&self, key: &str) -> Result<String, DeclarationError> {
        self.required(key)?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| error(format!("{}.{key} must be a string", self.at)))
    }

    pub(crate) fn strings(&self, key: &str) -> Result<Vec<String>, DeclarationError> {
        let Some(item) = self.get(key) else {
            return Ok(Vec::new());
        };
        let array = item
            .as_array()
            .ok_or_else(|| error(format!("{}.{key} must be an array", self.at)))?;
        array
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| error(format!("{}.{key} must contain only strings", self.at)))
            })
            .collect()
    }

    pub(crate) fn section(
        &self,
        key: &str,
        keys: &[&str],
    ) -> Result<Option<Section<'a>>, DeclarationError> {
        self.get(key)
            .map(|item| Section::of(item, format!("{}.{key}", self.at), keys))
            .transpose()
    }
}

fn template(section: &Section<'_>, key: &str) -> Result<Vec<Arg>, DeclarationError> {
    section.required(key)?;
    section
        .strings(key)?
        .into_iter()
        .map(|arg| match arg.as_str() {
            "{prompt}" => Ok(Arg::Prompt),
            "{session}" => Err(error(
                "session identifier interpolation is not a turn invocation format",
            )),
            _ => Ok(Arg::Literal(arg)),
        })
        .collect()
}

impl DeclaredAdapter {
    #[cfg(test)]
    pub(crate) fn parse(source: &str) -> Result<Self, DeclarationError> {
        let document = source
            .parse::<DocumentMut>()
            .map_err(|e| error(e.to_string()))?;
        let root = Section::of(document.as_item(), "declaration", BUILT_IN.root)?;
        InstructionsDeclaration::parse(&root)?;
        ModelDeclaration::parse(&root)?;
        SkillsDeclaration::parse(&root)?;
        Self::from_section(&root)
    }

    fn from_section(root: &Section<'_>) -> Result<Self, DeclarationError> {
        let name = root.string("name")?;
        if name.is_empty() {
            return Err(error("name is empty"));
        }

        let invoke = root
            .section("invoke", &["new", "resume", "prompt"])?
            .ok_or_else(|| error("invoke is required"))?;
        let new = template(&invoke, "new")?;
        let resume = template(&invoke, "resume")?;
        let prompt = invoke.string("prompt")?;
        let prompt = PromptPlacement::from_str(&prompt).ok_or_else(|| {
            let choices = PromptPlacement::ALL
                .map(|placement| format!("{:?}", placement.as_str()))
                .join(" nor ");
            error(format!("invoke.prompt {prompt:?} is neither {choices}"))
        })?;
        let count = |args: &[Arg], wanted: &Arg| args.iter().filter(|arg| *arg == wanted).count();
        let prompts = usize::from(prompt == PromptPlacement::Argument);
        if count(&new, &Arg::Prompt) != prompts || count(&resume, &Arg::Prompt) != prompts {
            return Err(error(format!(
                "required number of {{prompt}} placeholders in each of invoke.new and invoke.resume: {prompts}"
            )));
        }
        let env = root.section("env", &["remove", "set"])?;
        let env_remove = env
            .as_ref()
            .map(|env| env.strings("remove"))
            .transpose()?
            .unwrap_or_default();
        let env_set = env.as_ref().map(env_set).transpose()?.unwrap_or_default();
        let boundary = boundary(
            &root
                .section("boundary", &["egress", "write", "write_denied", "login"])?
                .ok_or_else(|| error("boundary is required"))?,
        )?;

        let output = root
            .section("output", &["format", "session"])?
            .ok_or_else(|| error("output is required"))?;
        if output.string("format")? != "text" {
            return Err(error("output.format must be text"));
        }
        let output_session = output
            .section("session", &["constant"])?
            .map(|session| session.string("constant"))
            .transpose()?;

        Ok(Self {
            name,
            new,
            resume,
            prompt,
            env_remove,
            env_set,
            output_session,
            boundary,
        })
    }
}

impl CliHarnessAdapter for DeclaredAdapter {
    fn name(&self) -> &str {
        &self.name
    }

    fn invocation(&self, session: Option<&str>, prompt: &str) -> CliInvocation {
        let template = if session.is_some() {
            &self.resume
        } else {
            &self.new
        };
        let args = template
            .iter()
            .map(|arg| match arg {
                Arg::Literal(literal) => literal.clone(),
                Arg::Prompt => prompt.to_owned(),
            })
            .collect();
        CliInvocation {
            args,
            stdin: (self.prompt == PromptPlacement::Stdin).then(|| prompt.as_bytes().to_vec()),
        }
    }

    fn parse(&self, stdout: &[u8]) -> Result<CliTurn, EffectFailure> {
        let text = std::str::from_utf8(stdout).map_err(|_| invalid())?;
        Ok(CliTurn {
            output: text.trim().to_owned(),
            session: self.output_session.clone(),
        })
    }

    fn env_remove(&self) -> &[String] {
        &self.env_remove
    }

    fn env_set(&self) -> &[(String, EnvValue)] {
        &self.env_set
    }

    fn boundary(&self) -> &BoundaryDeclaration {
        &self.boundary
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instructions_declaration_accepts_a_file_and_optional_arguments() {
        for (source, expected_file, expected_args) in [
            ("[instructions]\nfile = 'AGENTS.md'", "AGENTS.md", vec![]),
            (
                "[instructions]\nfile = 'instructions.md'\nargs = ['--append', '{instructions}']",
                "instructions.md",
                vec!["--append", "{instructions}"],
            ),
        ] {
            let document = format!("{source}\n[session.pipe]")
                .parse::<DocumentMut>()
                .unwrap();
            let root =
                Section::of(document.as_item(), "harness", &["instructions", "session"]).unwrap();
            let declaration = InstructionsDeclaration::parse(&root).unwrap().unwrap();
            assert_eq!(declaration.args, expected_args);
            assert_eq!(declaration.file, expected_file);
        }
    }

    #[test]
    fn instructions_declaration_refuses_invalid_files_fields_and_arguments() {
        for source in [
            "[instructions]",
            "[instructions]\nfile = ''",
            "[instructions]\nfile = '.'",
            "[instructions]\nfile = '..'",
            "[instructions]\nfile = '/outside.md'",
            "[instructions]\nfile = '../outside.md'",
            "[instructions]\nfile = 'nested/file.md'",
            "[instructions]\nfile = 'nested\\file.md'",
            "[instructions]\nfile = 3",
            "[instructions]\nfile = 'text.md'\nargs = 'argument'",
            "[instructions]\nfile = 'text.md'\nargs = [3]",
            "[instructions]\nfile = 'text.md'\nunknown = true",
            "instructions = 'text.md'",
        ] {
            let document = format!("{source}\n[session.pipe]")
                .parse::<DocumentMut>()
                .unwrap();
            let root =
                Section::of(document.as_item(), "harness", &["instructions", "session"]).unwrap();
            assert!(InstructionsDeclaration::parse(&root).is_err(), "{source}");
        }
    }

    fn adapter(name: &str) -> &'static DeclaredAdapter {
        declared_adapters()
            .find(|adapter| adapter.name == name)
            .expect("boarded declaration")
    }

    #[test]
    fn an_unknown_key_is_refused_rather_than_ignored() {
        let source = "name = \"x\"\n[invoke]\nnew = [\"{prompt}\"]\nresume = [\"{prompt}\"]\nprompt = \"argument\"\nretries = 3\n[output]\nformat = \"text\"\n";
        assert_eq!(
            DeclaredAdapter::parse(source),
            Err(DeclarationError(
                "declaration.invoke.retries is not a declaration key".to_owned()
            ))
        );
        let source = "name = \"x\"\nsandbox = true\n[invoke]\nnew = []\nresume = []\nprompt = \"stdin\"\n[output]\nformat = \"text\"\n";
        assert_eq!(
            DeclaredAdapter::parse(source),
            Err(DeclarationError(
                "declaration.sandbox is not a declaration key".to_owned()
            ))
        );
    }

    #[test]
    fn a_prompt_argument_must_have_exactly_one_place() {
        let source = "name = \"x\"\n[invoke]\nnew = [\"-p\"]\nresume = [\"{prompt}\"]\nprompt = \"argument\"\n[output]\nformat = \"text\"\n";
        assert!(DeclaredAdapter::parse(source).is_err());
        let source = "name = \"x\"\n[invoke]\nnew = [\"{session}\"]\nresume = []\nprompt = \"stdin\"\n[output]\nformat = \"text\"\n";
        assert!(DeclaredAdapter::parse(source).is_err());
    }

    #[test]
    fn the_host_closes_credential_stores_browser_profiles_and_the_default_state() {
        let secrets = host_secrets();
        for expected in [
            "~/.ssh",
            "~/.aws",
            "~/Library/Keychains",
            "~/Library/Cookies",
            "~/Library/Application Support/Circular",
        ] {
            assert!(
                secrets.contains(&DeclaredPath::parse(expected).unwrap()),
                "{expected}"
            );
        }
    }

    #[test]
    fn a_declaration_without_a_boundary_table_is_refused() {
        let source = "name = \"x\"\n[invoke]\nnew = []\nresume = []\nprompt = \"stdin\"\n[output]\nformat = \"text\"\n";
        assert_eq!(
            DeclaredAdapter::parse(source),
            Err(DeclarationError("boundary is required".to_owned()))
        );
        let bad_path = format!("{source}[boundary]\nwrite = [\"relative/x\"]\n");
        assert!(DeclaredAdapter::parse(&bad_path).is_err());
        let bad_host = format!("{source}[boundary]\negress = [\"https://x\"]\n");
        assert!(DeclaredAdapter::parse(&bad_host).is_err());
        let unknown = format!("{source}[boundary]\nread = []\n");
        assert_eq!(
            DeclaredAdapter::parse(&unknown),
            Err(DeclarationError(
                "declaration.boundary.read is not a declaration key".to_owned()
            ))
        );
        assert!(DeclaredAdapter::parse(&format!("{source}[boundary]\n")).is_ok());
    }

    #[test]
    fn a_declaration_cannot_set_an_executor_owned_environment_name() {
        for owned in ["HOME", "TMPDIR", "HTTPS_PROXY", "http_proxy", "PATH"] {
            let source = format!(
                "name = \"x\"\n[invoke]\nnew = []\nresume = []\nprompt = \"stdin\"\n[env]\nset = {{ {owned} = \"v\" }}\n[output]\nformat = \"text\"\n[boundary]\n"
            );
            assert_eq!(
                DeclaredAdapter::parse(&source),
                Err(DeclarationError(format!(
                    "declaration.env.set.{owned} is owned by the executor"
                ))),
            );
        }
    }

    #[test]
    fn a_setting_env_requires_a_path_choice() {
        for (setting, reason) in [
            (
                r#"home = { default = "user", choice = { user = { text = "plain", env = "HARNESS_HOME" } } }"#,
                "settings.home.choice.user.env requires path",
            ),
            (
                r#"home = { path = "/home/example", env = "HARNESS_HOME" }"#,
                "settings.home.env is not a declaration key",
            ),
        ] {
            let source = format!("[settings]\n{setting}\n");
            let document = source.parse::<DocumentMut>().unwrap();
            assert_eq!(
                settings::parse(document.get("settings"), None, &BUILT_IN),
                Err(error(reason))
            );
        }
    }

    #[test]
    fn a_setting_env_cannot_also_be_owned_by_the_env_table() {
        for env in [
            r#"remove = ["HARNESS_HOME"]"#,
            r#"set = { HARNESS_HOME = "/another" }"#,
        ] {
            let source = format!(
                r#"[settings]
home = {{ default = "user", choice = {{ user = {{ path = "~/user" }}, circular = {{ path = "{{state}}/owned", env = "HARNESS_HOME" }} }} }}
[env]
{env}
"#
            );
            let document = source.parse::<DocumentMut>().unwrap();
            assert_eq!(
                settings::parse(document.get("settings"), document.get("env"), &BUILT_IN),
                Err(error(
                    "settings.home uses HARNESS_HOME, which env also sets or removes"
                ))
            );
        }
    }

    #[test]
    fn pi_stdout_is_the_final_text_and_continuation_is_folder_scoped() {
        let pi = adapter("pi");
        let turn = pi.parse(b"  the answer\n").expect("plain stdout parses");
        assert_eq!(turn.output, "the answer");
        let first = pi.invocation(None, "p");
        assert_eq!(
            first.args,
            [
                "-p",
                "--no-extensions",
                "--no-skills",
                "--no-prompt-templates",
                "--no-context-files",
                "--session-dir",
                ".pi-sessions",
            ]
        );
        assert_eq!(
            first.stdin,
            Some(b"p".to_vec()),
            "the prompt goes on stdin, so a prompt starting with \"-\" is not read as an option"
        );
        let next = pi.invocation(turn.session.as_deref(), "p");
        assert_eq!(
            next.args,
            [
                "-p",
                "--no-extensions",
                "--no-skills",
                "--no-prompt-templates",
                "--no-context-files",
                "--session-dir",
                ".pi-sessions",
                "--continue",
            ],
            "an answered turn continues the session kept in the node folder, \
             without the user's extensions, skills, templates or context files"
        );
        assert_eq!(next.stdin, Some(b"p".to_vec()));
    }

    #[test]
    fn semver_extraction_parses_cli_banners_and_skips_dotted_quads() {
        assert_eq!(
            SemVer::extract_first("2.1.326 (Claude Code)"),
            Some(SemVer {
                major: 2,
                minor: 1,
                patch: 326
            })
        );
        assert_eq!(
            SemVer::extract_first("codex-cli 0.171.0\n"),
            Some(SemVer {
                major: 0,
                minor: 171,
                patch: 0
            })
        );
        assert_eq!(
            SemVer::extract_first("opencode v1.19.6-beta.1+build.4"),
            Some(SemVer {
                major: 1,
                minor: 19,
                patch: 6
            })
        );
        assert_eq!(
            SemVer::extract_first("server 127.0.0.1 running agent 1.5.18"),
            Some(SemVer {
                major: 1,
                minor: 5,
                patch: 18
            })
        );
        assert_eq!(SemVer::extract_first("custom-wrapper no-semver"), None);
    }

    #[test]
    fn working_folder_refusal_distinguishes_transport_specific_from_harness_wide_absence() {
        for (harness, transport) in [
            ("claude", AgentTransport::Pty),
            ("claude", AgentTransport::Pipe),
            ("codex", AgentTransport::Pty),
            ("codex", AgentTransport::Pipe),
            ("agy", AgentTransport::Pipe),
            ("opencode", AgentTransport::Pipe),
        ] {
            let mut ask = SessionAsk::only(Some(transport), None);
            ask.working_folder = true;
            assert!(
                judge_declaration(declaration(harness), &ask).is_ok(),
                "{harness} {} should accept working_folder",
                transport.as_str()
            );
        }

        for harness in ["agy", "opencode"] {
            let mut pty_ask = SessionAsk::only(Some(AgentTransport::Pty), None);
            pty_ask.working_folder = true;
            let err = judge_declaration(declaration(harness), &pty_ask).unwrap_err();
            assert_eq!(
                err.to_string(),
                "config.working_folder is not supported by transport pty"
            );
        }

        let mut pi_ask = SessionAsk::only(Some(AgentTransport::Pty), None);
        pi_ask.working_folder = true;
        let err = judge_declaration(declaration("pi"), &pi_ask).unwrap_err();
        assert_eq!(
            err.to_string(),
            "config.working_folder is not supported on any transport of this harness (selected transport pty)"
        );
    }
}
