use super::acp;
use crate::harness_adapter::{HookTrust, Section};
use crate::harness_boundary::DeclaredPath;
use crate::peer_bridges::pty::settings_file::{self, FilePolicy, Owner, Unwritten};
use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use toml_edit::{Item, TableLike};

pub(super) enum Ready {
    Title,
    AuthIdle,
    SessionStart,
}
pub(super) enum SessionCreator {
    Acp {
        pipe_args: Vec<String>,
        resume_refused: Vec<acp::ResumeRefusal>,
    },
    Start {
        resume_args: Vec<String>,
        refused: Vec<String>,
    },
    Mint {
        args: Vec<String>,
        resume_args: Vec<String>,
        refused: Vec<String>,
    },
}
pub(super) struct Rule {
    pub kind: String,
    pub session: Option<String>,
    pub when: Option<(String, serde_json::Value)>,
    pub prompt: Option<String>,
    pub message: Option<String>,
    pub answer: Option<String>,
    pub tool: Option<String>,
    pub phase: Option<String>,
    pub item: Option<String>,
    pub request: Option<String>,
    pub summary: Option<String>,
    pub summary_fallback: Option<String>,
    pub turn: Option<String>,
    pub reason: Option<String>,
    pub questions: Vec<String>,
    pub entry: Option<serde_json::Value>,
    pub status: Option<String>,
    pub statuses: BTreeMap<String, String>,
    pub fallback: String,
    pub reported_end: bool,
    pub ask_mapped: bool,
    pub callback: bool,
}
pub(super) struct Transcript {
    pub hint: String,
    pub root: DeclaredPath,
    pub file: String,
    pub kind: String,
    pub user: String,
    pub assistant: String,
    pub text: String,
}
pub(super) struct Trust {
    pub ask: HookTrust,
    pub args: Vec<String>,
    pub setting: String,
    file: PathBuf,
    path: Vec<String>,
    create_missing: bool,
}

impl Trust {
    fn parse(item: &Item) -> Result<Self, String> {
        let fields = section(
            item,
            "trust",
            &["bridge", "args", "file", "path", "missing"],
        )?;
        let ask = crate::harness_adapter::hook_trust(&word(&fields, "bridge")?)
            .ok_or("unknown hook trust bridge")?;
        let Some(DeclaredPath::Setting(setting, file)) =
            DeclaredPath::parse(&word(&fields, "file")?)
        else {
            return Err("trust file requires a selected home".into());
        };
        if !relative(&file) || file.components().count() != 1 {
            return Err("trust file must name a file in the selected home".into());
        }
        let path = fields.strings("path").map_err(|e| e.to_string())?;
        if path.iter().any(String::is_empty) || path.iter().filter(|p| *p == "{key}").count() != 1 {
            return Err("trust path requires one key placeholder".into());
        }
        let create_missing = match fields.get("missing") {
            None => false,
            Some(item) if item.as_str() == Some("create") => true,
            Some(_) => return Err("unknown missing trust file policy".into()),
        };
        Ok(Self {
            ask,
            args: fields.strings("args").map_err(|e| e.to_string())?,
            setting,
            file,
            path,
            create_missing,
        })
    }

    /// On a write, the returned flag records whether a previous value was replaced.
    pub fn write(
        &self,
        home: &Path,
        owner: Owner,
        pending: &[(String, String)],
    ) -> Result<Option<bool>, Unwritten> {
        let policy = FilePolicy {
            create_missing: self.create_missing,
        };
        settings_file::replace(home, &self.file, owner, policy, |before| {
            let mut doc: toml_edit::DocumentMut = std::str::from_utf8(before.unwrap_or_default())
                .map_err(|_| Unwritten::Unexpected)?
                .parse()
                .map_err(|_| Unwritten::Unexpected)?;
            let mut changed = false;
            let mut replaced = false;
            for (key, hash) in pending {
                let mut item = doc.as_item_mut();
                let mut path = self
                    .path
                    .iter()
                    .map(|part| if part == "{key}" { key } else { part });
                let leaf = path.next_back().ok_or(Unwritten::Unexpected)?;
                for part in path {
                    let inline = item.is_inline_table();
                    let table = item.as_table_like_mut().ok_or(Unwritten::Unexpected)?;
                    let dotted = table.is_dotted();
                    item = table.entry(part).or_insert_with(|| {
                        if inline {
                            toml_edit::value(toml_edit::InlineTable::new())
                        } else {
                            let mut child = toml_edit::Table::new();
                            child.set_implicit(true);
                            child.set_dotted(dotted);
                            Item::Table(child)
                        }
                    });
                }
                let table = item.as_table_like_mut().ok_or(Unwritten::Unexpected)?;
                let slot = table.entry(leaf).or_insert(Item::None);
                if slot.as_str() == Some(hash.as_str()) {
                    continue;
                }
                let mut value = toml_edit::Value::from(hash.as_str());
                if !slot.is_none() {
                    *value.decor_mut() = slot
                        .as_value()
                        .ok_or(Unwritten::Unexpected)?
                        .decor()
                        .clone();
                    replaced = true;
                }
                *slot = Item::Value(value);
                changed = true;
            }
            Ok(changed.then(|| (doc.to_string().into_bytes(), replaced)))
        })
    }
}

pub(super) struct InlineJson {
    pub argument: String,
    pub base: serde_json::Map<String, serde_json::Value>,
    pub event_key: String,
    pub entry: serde_json::Value,
    pub account: serde_json::Map<String, serde_json::Value>,
}

fn json_field(s: &Section<'_>, field: &str) -> Result<serde_json::Value, String> {
    serde_json::from_str(&word(s, field)?).map_err(|e| format!("invalid JSON in {field}: {e}"))
}

impl InlineJson {
    fn parse(item: &Item) -> Result<Self, String> {
        let fields = section(
            item,
            "inline_json",
            &["argument", "base", "event_key", "entry", "account"],
        )?;
        Ok(Self {
            argument: word(&fields, "argument")?,
            base: serde_json::from_str(&word(&fields, "base")?).map_err(|e| e.to_string())?,
            event_key: word(&fields, "event_key")?,
            entry: json_field(&fields, "entry")?,
            account: fields
                .get("account")
                .map(|_| {
                    serde_json::from_value(json_field(&fields, "account")?)
                        .map_err(|e| e.to_string())
                })
                .transpose()?
                .unwrap_or_default(),
        })
    }
}

pub(super) struct Declaration {
    pub trust: Option<Arc<Trust>>,
    pub folder_trust: Option<super::folder_trust::Declaration>,
    pub inline: Option<InlineJson>,
    pub user_answers: Vec<String>,
    pub interrupt_ends_turn: bool,
    pub late_prompt_exit: i32,
    pub args: Vec<String>,
    pub hook_args: Vec<String>,
    pub hook_socket: Option<PathBuf>,
    pub prefix: String,
    pub suffix: String,
    pub submit: String,
    pub interrupt: String,
    pub ready: Ready,
    pub idle: bool,
    pub error: bool,
    pub creator: SessionCreator,
    pub event: String,
    pub rules: BTreeMap<String, Rule>,
    pub files: BTreeMap<PathBuf, String>,
    pub tools: BTreeMap<String, String>,
    pub approval: bool,
    pub allow: String,
    pub deny: String,
    pub pass: String,
    pub transcript: Option<Arc<Transcript>>,
}
fn pairs(table: &dyn TableLike) -> Result<BTreeMap<String, String>, String> {
    table
        .iter()
        .map(|(key, value)| {
            Ok((
                key.to_owned(),
                value.as_str().ok_or("expected a string")?.to_owned(),
            ))
        })
        .collect()
}
fn table<'a>(section: &Section<'a>, key: &str) -> Result<&'a dyn TableLike, String> {
    section
        .get(key)
        .and_then(Item::as_table_like)
        .ok_or_else(|| format!("missing table {key}"))
}
fn section<'a>(item: &'a Item, key: &str, keys: &[&str]) -> Result<Section<'a>, String> {
    Section::of(item, key, keys).map_err(|e| e.to_string())
}
fn word(section: &Section<'_>, key: &str) -> Result<String, String> {
    section.string(key).map_err(|e| e.to_string())
}
pub(super) fn relative(path: &Path) -> bool {
    !path.as_os_str().is_empty() && path.components().all(|c| matches!(c, Component::Normal(_)))
}
impl Declaration {
    pub fn parse(item: &Item, session: &dyn TableLike) -> Result<Self, String> {
        let fields = section(
            item,
            "session.pty",
            &[
                "bridge",
                "args",
                "hook_args",
                "hook_socket",
                "trust",
                "folder_trust",
                "inline_json",
                "interrupt_ends_turn",
                "late_prompt_exit",
                "paste_prefix",
                "paste_suffix",
                "submit",
                "interrupt",
                "ready",
                "idle",
                "error",
                "new",
                "event",
                "session",
                "events",
                "permissions",
                "transcript",
                "files",
            ],
        )?;
        let string = |key| word(&fields, key);
        let new = fields.get("new").ok_or("missing session creator")?;
        let args = fields.strings("args").map_err(|e| e.to_string())?;
        let hook_args = fields.strings("hook_args").map_err(|e| e.to_string())?;
        let hook_socket = fields
            .get("hook_socket")
            .map(|_| string("hook_socket").map(PathBuf::from))
            .transpose()?;
        if hook_socket.as_ref().is_some_and(|path| !relative(path)) {
            return Err("invalid hook socket path".into());
        }
        let session_arg = |args: &[String]| args.iter().any(|arg| arg == "{session}");
        let resume_fields = |new: &Section<'_>| -> Result<_, String> {
            let args = new.strings("resume_args").map_err(|e| e.to_string())?;
            let refused = match new.get("refused").and_then(Item::as_str) {
                Some(text) => vec![text.to_owned()],
                None => new.strings("refused").map_err(|e| e.to_string())?,
            };
            if refused.is_empty() {
                return Err("missing resume refusal text".into());
            }
            if !session_arg(&args) || refused.iter().any(|text| !text.contains("{session}")) {
                return Err("missing session placeholder in session creator".into());
            }
            Ok((args, refused))
        };
        let creator = if new.get("start").is_some() {
            let new = section(new, "new", &["start", "resume_args", "refused"])?;
            if word(&new, "start")? != "hook" {
                return Err("unknown session start".into());
            }
            if args
                .iter()
                .chain(&hook_args)
                .any(|arg| arg.contains("{session}"))
            {
                return Err("session argument requires an identifier at startup".into());
            }
            if fields.get("transcript").is_some() {
                return Err("transcript requires an identifier at startup".into());
            }
            let (resume_args, refused) = resume_fields(&new)?;
            SessionCreator::Start {
                resume_args,
                refused,
            }
        } else if new.get("mint").is_some() {
            let new = section(new, "new", &["mint", "args", "resume_args", "refused"])?;
            if word(&new, "mint")? != "uuid" {
                return Err("unknown session mint".into());
            }
            let args = new.strings("args").map_err(|e| e.to_string())?;
            let (resume_args, refused) = resume_fields(&new)?;
            if !session_arg(&args) {
                return Err("missing session placeholder in session creator".into());
            }
            SessionCreator::Mint {
                args,
                resume_args,
                refused,
            }
        } else {
            let new = section(new, "new", &["bridge", "resume"])?;
            let bridge = word(&new, "bridge")?;
            let pipe = session.get("pipe").ok_or("missing session.pipe")?;
            if bridge != "acp" || pipe.get("bridge").and_then(Item::as_str) != Some(&bridge) {
                return Err("unsupported session creator".into());
            }
            if word(&new, "resume")? != "load" {
                return Err("unknown resume check".into());
            }
            if !session_arg(&args) {
                return Err("missing session argument".into());
            }
            let (pipe_args, resume_refused) = acp::arguments(pipe)?;
            SessionCreator::Acp {
                pipe_args,
                resume_refused,
            }
        };
        let ready = match string("ready")?.as_str() {
            "title" => Ready::Title,
            "auth_idle" => Ready::AuthIdle,
            "session_started" => Ready::SessionStart,
            _ => return Err("unknown OSC readiness".into()),
        };
        let program_state = |key| match fields.get(key).map(|_| string(key)).transpose()?.as_deref()
        {
            None => Ok(false),
            Some("program_state") => Ok(true),
            Some(_) => Err(format!("unknown OSC {key} report")),
        };
        let files = pairs(table(&fields, "files")?)?
            .into_iter()
            .map(|(path, text)| {
                if !relative(Path::new(&path)) {
                    return Err("invalid template path");
                }
                Ok((PathBuf::from(path), text))
            })
            .collect::<Result<_, _>>()?;
        let mut rules = BTreeMap::new();
        for (name, item) in table(&fields, "events")?.iter() {
            let rule = section(
                item,
                name,
                &[
                    "kind",
                    "session",
                    "when",
                    "equals",
                    "prompt",
                    "message",
                    "answer",
                    "tool",
                    "phase",
                    "item",
                    "request",
                    "summary",
                    "summary_fallback",
                    "turn",
                    "reason",
                    "questions",
                    "entry",
                    "status",
                    "statuses",
                    "fallback",
                    "reported_end",
                    "ask_mapped",
                    "callback",
                ],
            )?;
            let optional = |key| rule.get(key).map(|_| word(&rule, key)).transpose();
            let boolean = |key| {
                rule.get(key)
                    .map(|v| v.as_bool().ok_or("expected boolean"))
                    .transpose()
                    .map(Option::unwrap_or_default)
            };
            let when = optional("when")?
                .map(|path| {
                    let value = rule.get("equals").ok_or("missing condition value")?;
                    let equals = if let Some(text) = value.as_str() {
                        text.into()
                    } else {
                        serde_json::json!(value.as_integer().ok_or("invalid condition value")?)
                    };
                    Ok::<_, String>((path, equals))
                })
                .transpose()?;
            let kind = word(&rule, "kind")?;
            if !matches!(
                kind.as_str(),
                "observe"
                    | "notification"
                    | "session_started"
                    | "prompt_submitted"
                    | "progress"
                    | "permission"
                    | "withdraw"
                    | "turn_stopped"
            ) {
                return Err("unknown hook translation".into());
            }
            rules.insert(
                name.to_owned(),
                Rule {
                    kind,
                    session: optional("session")?.or(fields
                        .get("session")
                        .map(|_| string("session"))
                        .transpose()?),
                    when,
                    prompt: optional("prompt")?,
                    message: optional("message")?,
                    answer: optional("answer")?,
                    tool: optional("tool")?,
                    phase: optional("phase")?,
                    item: optional("item")?,
                    request: optional("request")?,
                    summary: optional("summary")?,
                    summary_fallback: optional("summary_fallback")?,
                    turn: optional("turn")?,
                    reason: optional("reason")?,
                    questions: rule.strings("questions").map_err(|e| e.to_string())?,
                    entry: rule
                        .get("entry")
                        .map(|_| json_field(&rule, "entry"))
                        .transpose()?,
                    status: optional("status")?,
                    statuses: rule
                        .get("statuses")
                        .map(|_| pairs(table(&rule, "statuses")?))
                        .transpose()?
                        .unwrap_or_default(),
                    fallback: optional("fallback")?.unwrap_or_else(|| "completed".into()),
                    reported_end: boolean("reported_end")?,
                    ask_mapped: boolean("ask_mapped")?,
                    callback: boolean("callback")?,
                },
            );
        }
        let permissions = section(
            fields.get("permissions").ok_or("missing permissions")?,
            "permissions",
            &["tools", "approval", "allow", "deny", "pass", "user_answers"],
        )?;
        let transcript = fields
            .get("transcript")
            .map(|item| {
                let t = section(
                    item,
                    "transcript",
                    &["root", "file", "hint", "kind", "user", "assistant", "text"],
                )?;
                let root = DeclaredPath::parse(&word(&t, "root")?)
                    .filter(|r| !matches!(r, DeclaredPath::Setting(..)))
                    .ok_or("invalid transcript root")?;
                let file = word(&t, "file")?;
                if !relative(Path::new(&file)) {
                    return Err("invalid transcript file".into());
                }
                Ok::<_, String>(Transcript {
                    root,
                    file,
                    hint: word(&t, "hint")?,
                    kind: word(&t, "kind")?,
                    user: word(&t, "user")?,
                    assistant: word(&t, "assistant")?,
                    text: word(&t, "text")?,
                })
            })
            .transpose()?;
        let submit = string("submit")?;
        if submit.is_empty() {
            return Err("missing submit".into());
        }
        Ok(Self {
            inline: fields
                .get("inline_json")
                .map(InlineJson::parse)
                .transpose()?,
            folder_trust: fields
                .get("folder_trust")
                .map(super::folder_trust::Declaration::parse)
                .transpose()?,
            interrupt_ends_turn: fields
                .get("interrupt_ends_turn")
                .map(|v| v.as_bool().ok_or("expected boolean interrupt_ends_turn"))
                .transpose()?
                .unwrap_or(false),
            late_prompt_exit: fields
                .get("late_prompt_exit")
                .map(|v| {
                    v.as_integer()
                        .and_then(|n| u8::try_from(n).ok())
                        .ok_or("invalid late_prompt_exit")
                })
                .transpose()?
                .unwrap_or(0)
                .into(),
            user_answers: permissions
                .strings("user_answers")
                .map_err(|e| e.to_string())?,
            trust: fields
                .get("trust")
                .map(Trust::parse)
                .transpose()?
                .map(Arc::new),
            args,
            hook_args,
            hook_socket,
            submit,
            prefix: string("paste_prefix")?,
            suffix: string("paste_suffix")?,
            interrupt: string("interrupt")?,
            ready,
            idle: program_state("idle")?,
            error: program_state("error")?,
            creator,
            event: string("event")?,
            rules,
            files,
            tools: pairs(table(&permissions, "tools")?)?,
            approval: permissions
                .get("approval")
                .map(|item| {
                    item.as_bool()
                        .ok_or("permissions.approval must be a boolean")
                })
                .transpose()?
                .unwrap_or(true),
            allow: word(&permissions, "allow")?,
            deny: word(&permissions, "deny")?,
            pass: word(&permissions, "pass")?,
            transcript: transcript.map(Arc::new),
        })
    }
    /// The declaration may name a shared prompt identity on its tool/permission events.
    /// Use it when the start and stop hooks also carry that identity.
    pub fn prompt_id<'a>(&self, frame: &'a serde_json::Value) -> Option<&'a str> {
        self.rules
            .values()
            .filter_map(|rule| rule.turn.as_deref())
            .find_map(|path| frame.pointer(path)?.as_str())
    }

    pub fn mcp(&self) -> bool {
        self.files
            .values()
            .chain(&self.args)
            .chain(&self.hook_args)
            .chain(self.creator.arguments(false))
            .chain(self.creator.arguments(true))
            .any(|text| {
                super::files::MCP_FIELDS
                    .iter()
                    .any(|field| text.contains(*field))
            })
    }
}

impl SessionCreator {
    pub fn arguments(&self, resuming: bool) -> &[String] {
        match self {
            Self::Mint { resume_args, .. } | Self::Start { resume_args, .. } if resuming => {
                resume_args
            }
            Self::Mint { args, .. } => args,
            Self::Start { .. } | Self::Acp { .. } => &[],
        }
    }
}
