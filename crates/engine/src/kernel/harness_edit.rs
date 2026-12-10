use super::super::capability::{Capability, Edit};
use crate::direct_effect::SubprocessCancellation;
use crate::harness_session::SessionBinding;
use base64::{Engine, engine::general_purpose::STANDARD};
use circular_core::{Boundary, Ceilings};
use circular_runtime::{EffectFailure, EffectId, InterpreterFault, OutcomePayload};
use nix::fcntl::{AtFlags, OFlag, open, openat};
use nix::sys::stat::{Mode, fstatat, mkdirat};
use nix::unistd::{UnlinkatFlags, unlinkat};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::os::unix::{fs::MetadataExt, process::CommandExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};

fn fault(error: std::io::Error) -> EffectFailure {
    EffectFailure::InterpreterFault(error.kind().into())
}
pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
pub(super) struct Capture {
    node: File,
    edits: File,
    source: File,
    copy: File,
    bytes: Vec<u8>,
    name: String,
    accepted: bool,
}
impl Capture {
    pub(super) fn take(
        folder: &Path,
        id: &EffectId,
        ordinal: u64,
    ) -> Result<Option<Self>, &'static str> {
        let node = File::from(
            open(
                folder,
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| "io")?,
        );
        let source = match openat(
            &node,
            "edit.ts",
            OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) {
            Ok(file) => file,
            Err(nix::errno::Errno::ENOENT) => return Ok(None),
            Err(nix::errno::Errno::ELOOP) => return Err("not_file"),
            Err(_) => return Err("io"),
        };
        let mut source = File::from(source);
        if !source.metadata().map_err(|_| "io")?.is_file() {
            return Err("not_file");
        }
        let mut bytes = Vec::new();
        source.read_to_end(&mut bytes).map_err(|_| "io")?;
        match mkdirat(&node, "edits", Mode::S_IRWXU) {
            Ok(()) | Err(nix::errno::Errno::EEXIST) => {}
            Err(_) => return Err("io"),
        }
        let edits = File::from(
            openat(
                &node,
                "edits",
                OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| "io")?,
        );
        let digest = Sha256::digest(id.encode().map_err(|_| "io")?);
        let name = format!("{}-{ordinal}.ts", hex(&digest[..16]));
        let copy = openat(
            &edits,
            name.as_str(),
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )
        .map_err(|error| {
            if error == nix::errno::Errno::EEXIST {
                "exists"
            } else {
                "io"
            }
        })?;
        let mut captured = Self {
            node,
            edits,
            source,
            copy: File::from(copy),
            bytes,
            name,
            accepted: false,
        };
        if captured
            .copy
            .write_all(&captured.bytes)
            .and_then(|()| captured.copy.sync_all())
            .is_err()
        {
            return Err("io");
        }
        Ok(Some(captured))
    }
    pub(super) fn program(&self) -> String {
        format!("edits/{}", self.name)
    }
    fn same(directory: &File, name: &str, file: &File) -> bool {
        match (
            fstatat(directory, name, AtFlags::AT_SYMLINK_NOFOLLOW),
            file.metadata(),
        ) {
            (Ok(at), Ok(opened)) => {
                u64::try_from(at.st_dev).ok() == Some(opened.dev()) && at.st_ino == opened.ino()
            }
            _ => false,
        }
    }
    fn remove_copy(&self) {
        if Self::same(&self.edits, &self.name, &self.copy) {
            let _ = unlinkat(&self.edits, self.name.as_str(), UnlinkatFlags::NoRemoveDir);
        }
    }
    pub(super) fn finish(mut self, accepted: bool) {
        if !accepted {
            return;
        }
        self.accepted = true;
        let mut now = Vec::new();
        if self
            .source
            .rewind()
            .and_then(|()| self.source.read_to_end(&mut now))
            .is_ok()
            && now == self.bytes
            && Self::same(&self.node, "edit.ts", &self.source)
        {
            let _ = unlinkat(&self.node, "edit.ts", UnlinkatFlags::NoRemoveDir);
        }
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        if !self.accepted {
            self.remove_copy();
        }
    }
}
fn command(
    binding: &SessionBinding,
    folder: &Path,
    boundary: &crate::harness_boundary::TurnBoundary,
    args: &[String],
) -> Result<(Command, crate::harness_boundary::EgressWindow), EffectFailure> {
    let launcher = std::env::current_exe()
        .map_err(fault)?
        .parent()
        .ok_or(EffectFailure::InterpreterFault(
            InterpreterFault::InvalidInput,
        ))?
        .join("circular");
    if !crate::cli_agent::program_is_executable(&launcher) {
        return Err(EffectFailure::EndpointGone);
    }
    let temp = crate::harness_boundary::node_temp(folder, &binding.config_directory)?;
    let (mut command, window) =
        binding.bounded_child_program(&launcher, args, folder, &temp, boundary)?;
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0);
    Ok((command, window))
}
struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = crate::direct_effect::signal_process_group(self.0.id(), true);
        let _ = self.0.wait();
    }
}
pub(super) fn reference(
    binding: &SessionBinding,
    folder: &Path,
    boundary: &crate::harness_boundary::TurnBoundary,
    editing: bool,
    skills: Option<&Path>,
    cancellation: &SubprocessCancellation,
) -> Result<(), EffectFailure> {
    let mut args = vec![
        "__edit-evaluate".into(),
        "--reference".into(),
        folder.to_string_lossy().into_owned(),
    ];
    if editing {
        args.push("--editing".into());
    }
    if let Some(skills) = skills {
        args.extend(["--skills".into(), skills.to_string_lossy().into_owned()]);
    }
    let (mut command, _window) = command(binding, folder, boundary, &args)?;
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let Some((child, registration)) = cancellation.spawn(&mut command, &mut false)? else {
        return Err(EffectFailure::InterpreterFault(
            InterpreterFault::Interrupted,
        ));
    };
    let mut owned = OwnedChild(child);
    let status = owned.0.wait().map_err(fault)?;
    if registration.interrupted() {
        return Err(EffectFailure::InterpreterFault(
            InterpreterFault::Interrupted,
        ));
    }
    if status.success() {
        Ok(())
    } else {
        Err(EffectFailure::HarnessRefused)
    }
}
/// Runs `circular __edit-evaluate <args> --scope <b64>` with cwd at this agent's node folder,
/// inside the session boundary, and answers its reads through this agent's Edit hand until its
/// final line. The scope is the hand's own (`Capability::<Edit>::scope`).
/// On success, returns the object keyed by `last`. An incomplete transcript is invalid input.
/// A closed edit door gives the same failure for reads and submission.
fn relayed(
    binding: &SessionBinding,
    folder: &Path,
    work: Option<&Path>,
    args: &[String],
    last: &str,
    edit: &Capability<Edit>,
    cancellation: &SubprocessCancellation,
) -> Result<serde_json::Value, EffectFailure> {
    let invalid = || EffectFailure::InterpreterFault(InterpreterFault::InvalidInput);
    let scope =
        circular_runtime::product_identity::scope_value(edit.scope()).map_err(|_| invalid())?;
    let scope = circular_core::encode(&scope, Ceilings::for_boundary(Boundary::Wire))
        .map_err(|_| invalid())?;
    let args = [args, &["--scope".into(), STANDARD.encode(scope)]].concat();
    let (_, boundary) = crate::harness_session::prepare_boundary(binding, folder, work)
        .map_err(|(failure, _)| failure)?;
    let (mut command, _window) = command(binding, folder, &boundary, &args)?;
    let Some((child, registration)) = cancellation.spawn(&mut command, &mut false)? else {
        return Err(EffectFailure::InterpreterFault(
            InterpreterFault::Interrupted,
        ));
    };
    let mut owned = OwnedChild(child);
    let child = &mut owned.0;
    let mut input = child.stdin.take();
    let output = BufReader::new(child.stdout.take().unwrap());
    let finished = (|| {
        let mut end = None;
        for line in output.lines() {
            let line = line.map_err(fault)?;
            if end.is_some() {
                return Err(invalid());
            }
            let value: serde_json::Value = serde_json::from_str(&line).map_err(|_| invalid())?;
            let object = value
                .as_object()
                .filter(|object| object.len() == 1)
                .ok_or_else(invalid)?;
            if let Some(read) = object.get("read") {
                let read = read
                    .as_object()
                    .filter(|object| object.len() == 2)
                    .ok_or_else(invalid)?;
                let name = read
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(invalid)?;
                let args = read
                    .get("args")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(invalid)?;
                let args = STANDARD.decode(args).map_err(|_| invalid())?;
                let args = circular_core::decode(&args, Ceilings::for_boundary(Boundary::Wire))
                    .map_err(|_| invalid())?;
                let (key, value) = match edit
                    .read(name, args)
                    .blocking_recv()
                    .map_err(|_| EffectFailure::EndpointGone)?
                {
                    Ok(value) => ("answer", value),
                    Err(rejected) => ("rejected", rejected.to_value()),
                };
                let encoded = circular_core::encode(&value, Ceilings::for_boundary(Boundary::Wire))
                    .map_err(|_| invalid())?;
                let input = input.as_mut().ok_or_else(invalid)?;
                writeln!(
                    input,
                    "{}",
                    serde_json::json!({key: STANDARD.encode(encoded)})
                )
                .map_err(fault)?;
                input.flush().map_err(fault)?;
            } else if object.contains_key(last) {
                end = Some(Ok(value.clone()));
                input.take();
            } else if object.get("failed") == Some(&serde_json::Value::Bool(true)) {
                end = Some(Err(EffectFailure::EditProgram));
                input.take();
            } else if let Some(errno) = object.get("fault") {
                let errno = errno
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or_else(invalid)?;
                end = Some(Err(fault(std::io::Error::from_raw_os_error(errno))));
                input.take();
            } else {
                return Err(invalid());
            }
        }
        end.unwrap_or_else(|| Err(invalid()))
    })();
    drop(input);
    let end = match finished {
        Ok(end) => end,
        Err(failure) => {
            drop(owned);
            return Err(if registration.interrupted() {
                EffectFailure::InterpreterFault(InterpreterFault::Interrupted)
            } else {
                failure
            });
        }
    };
    let status = owned.0.wait().map_err(fault)?;
    if registration.interrupted() {
        return Err(EffectFailure::InterpreterFault(
            InterpreterFault::Interrupted,
        ));
    }
    if !status.success() {
        return Err(invalid());
    }
    Ok(end)
}
/// Writes the node folder's `current.ts` through `__edit-evaluate --current <node folder>`:
/// the program standing now in the scope of this agent's Edit hand, read through that hand.
/// On a read or reconstruction error, the evaluator tries to remove the current copy.
/// Returns `EditProgram` if the evaluator saves `current.diagnostics.json` and `InterpreterFault` if it cannot.
pub(super) fn current(
    binding: &SessionBinding,
    actor: &circular_plan::ActorId,
    work: Option<&Path>,
    edit: &Capability<Edit>,
    cancellation: &SubprocessCancellation,
) -> Result<(), EffectFailure> {
    let folder =
        crate::cli_agent::node_folder(&binding.workspace, &binding.config_directory, actor)?;
    let end = relayed(
        binding,
        &folder,
        work,
        &[
            "__edit-evaluate".into(),
            "--current".into(),
            folder.to_string_lossy().into_owned(),
        ],
        "current",
        edit,
        cancellation,
    )?;
    if end["current"] == serde_json::Value::Bool(true) {
        Ok(())
    } else {
        Err(EffectFailure::InterpreterFault(
            InterpreterFault::InvalidInput,
        ))
    }
}
pub(super) fn evaluate(
    binding: &SessionBinding,
    id: &EffectId,
    program: &str,
    work: Option<&Path>,
    edit: &Capability<Edit>,
    cancellation: &SubprocessCancellation,
) -> Result<OutcomePayload, EffectFailure> {
    let invalid = || EffectFailure::InterpreterFault(InterpreterFault::InvalidInput);
    let question = id.question().map_err(|_| invalid())?;
    let folder =
        crate::cli_agent::node_folder(&binding.workspace, &binding.config_directory, id.actor())?;
    let diagnostics = format!(
        "{}.diagnostics.json",
        program.strip_suffix(".ts").unwrap_or(program)
    );
    let end = relayed(
        binding,
        &folder,
        work,
        &[
            "__edit-evaluate".into(),
            program.into(),
            "--commit-id".into(),
            hex(&question),
            "--diagnostics".into(),
            diagnostics,
        ],
        "edit",
        edit,
        cancellation,
    )?;
    let submitted = end["edit"]
        .as_str()
        .and_then(|body| STANDARD.decode(body).ok())
        .ok_or_else(invalid)?;
    edit.send_member(submitted, question.clone())
        .map_err(
            |rejected| match circular_protocol::rejection_code::RejectionReason::from_code(
                circular_protocol::Partition::Declaration,
                rejected.code,
            ) {
                Some(circular_protocol::rejection_code::RejectionReason::MalformedPayload) => {
                    invalid()
                }
                _ => EffectFailure::EndpointGone,
            },
        )?;
    Ok(OutcomePayload::EditSubmitted { question })
}
