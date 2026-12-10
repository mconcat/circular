use super::declaration::{Declaration, Transcript, relative};
use crate::peer_bridges::pty::{fault, hook, invalid};
use crate::peer_bridges::transcript::{FileTail, Glob, TailDiagnostic, TailedLine};
use circular_runtime::{EffectFailure, NormalizedPath, PathScope, PathScopes};
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, open, openat, readlinkat, renameat},
    sys::stat::{Mode, SFlag, fchmod, fstatat, mkdirat},
    unistd::{UnlinkatFlags, linkat, symlinkat, unlinkat},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
};

fn parent(root: &Path, path: &Path) -> io::Result<(File, std::ffi::OsString)> {
    if !relative(path) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let flags = OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut dir = File::from(open(root, flags, Mode::empty())?);
    for name in path.parent().unwrap().components() {
        match mkdirat(&dir, name.as_os_str(), Mode::S_IRWXU) {
            Ok(()) | Err(Errno::EEXIST) => {}
            Err(e) => return Err(e.into()),
        }
        dir = File::from(openat(&dir, name.as_os_str(), flags, Mode::empty())?);
    }
    Ok((dir, path.file_name().unwrap().to_owned()))
}

/// A later pipe in this node must not discover a relay for a closed terminal.
/// A replacement terminal publishes a fresh inode for each template.
pub(super) struct MountedFile {
    directory: File,
    name: OsString,
    installed: Stamp,
    receipt: Receipt,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    modified: (i64, i64),
    mode: nix::libc::mode_t,
    size: i64,
    changed: (i64, i64),
}

type LinkStamp = (u64, u64, nix::libc::mode_t, i64, (i64, i64));

impl Stamp {
    fn link_stamp(self) -> LinkStamp {
        (self.device, self.inode, self.mode, self.size, self.modified)
    }

    fn matches_after_link_change(self, before: Self) -> bool {
        self.link_stamp() == before.link_stamp()
    }

    fn read(directory: &File, name: &OsStr) -> nix::Result<Self> {
        let stat = fstatat(directory, name, AtFlags::AT_SYMLINK_NOFOLLOW)?;
        Ok(Self {
            device: stat.st_dev as u64,
            inode: stat.st_ino,
            modified: (stat.st_mtime as i64, stat.st_mtime_nsec as i64),
            mode: stat.st_mode,
            size: stat.st_size,
            changed: (stat.st_ctime as i64, stat.st_ctime_nsec as i64),
        })
    }
}

const SAVED_PREFIX: &str = ".circular-hook-saved-";

fn saved_name() -> nix::Result<String> {
    let id = crate::peer_bridges::pty::uuid().map_err(|_| Errno::EIO)?;
    Ok(format!("{SAVED_PREFIX}{id}"))
}

fn extend_unique(target: &mut Vec<Replacement>, items: impl IntoIterator<Item = Replacement>) {
    for item in items {
        if !target.contains(&item) {
            target.push(item);
        }
    }
}

/// Move the public entry out of reach of atomic saves before judging its stamp.
/// Linking the receipt metadata file reserves a regular file so a directory placed
/// at the hook name cannot be moved. Both publication and restoration claim a vacant name exclusively.
fn change_owned<T>(
    directory: &File,
    name: &OsStr,
    expected: Stamp,
    saved: &str,
    meta_from: Option<&File>,
    publish: impl FnOnce() -> nix::Result<T>,
) -> nix::Result<T> {
    mkdirat(directory, saved, Mode::S_IRWXU)?;
    let change = || {
        let private = File::from(openat(directory, saved, DIRECTORY_FLAGS, Mode::empty())?);
        if let Some(receipt_dir) = meta_from {
            linkat(receipt_dir, META, &private, name, AtFlags::empty())?;
        } else {
            let _reservation = openat(
                &private,
                name,
                OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_CLOEXEC,
                Mode::S_IRUSR | Mode::S_IWUSR,
            )?;
        }
        let moved = Stamp::read(directory, name).and_then(|stamp| {
            if stamp != expected {
                return Err(Errno::ESTALE);
            }
            renameat(directory, name, &private, name)
        });
        if let Err(error) = moved {
            unlinkat(&private, name, UnlinkatFlags::NoRemoveDir)?;
            return Err(error);
        }
        let result = Stamp::read(&private, name).and_then(|actual| {
            if actual.matches_after_link_change(expected) {
                publish()
            } else {
                Err(Errno::ESTALE)
            }
        });
        if let Err(error) = result {
            match linkat(&private, name, directory, name, AtFlags::empty()) {
                Ok(()) => {
                    let _ = unlinkat(&private, name, UnlinkatFlags::NoRemoveDir);
                }
                Err(Errno::EEXIST) => return Err(error),
                Err(link_error) => return Err(link_error),
            }
            return Err(error);
        }
        unlinkat(&private, name, UnlinkatFlags::NoRemoveDir)?;
        result
    };
    let result = change();
    let cleanup = unlinkat(directory, saved, UnlinkatFlags::RemoveDir);
    let value = result?;
    cleanup?;
    Ok(value)
}

struct Receipt {
    root: File,
    name: OsString,
    directory: File,
}

const PIN: &str = "inode";
const META: &str = "meta";
type Replacement = (String, String, Option<String>);
type PendingMeta = (String, LinkStamp, [u8; 32], Vec<Replacement>);

const PENDING_PREFIX: &str = ".circular-hook-pending-";
const DIRECTORY_FLAGS: OFlag = OFlag::O_DIRECTORY
    .union(OFlag::O_NOFOLLOW)
    .union(OFlag::O_CLOEXEC);

fn receipt_owner(parent: &std::fs::Metadata, name: &OsStr) -> String {
    format!(
        ".circular-hook-{:x}-{:x}-{:x}",
        parent.dev(),
        parent.ino(),
        Sha256::digest(name.as_encoded_bytes())
    )
}

impl Receipt {
    fn open(root: &File, name: OsString) -> io::Result<Self> {
        let directory = File::from(openat(
            root,
            name.as_os_str(),
            DIRECTORY_FLAGS,
            Mode::empty(),
        )?);
        Ok(Self {
            root: root.try_clone()?,
            name,
            directory,
        })
    }

    fn stamp(&self) -> nix::Result<Stamp> {
        Stamp::read(&self.directory, OsStr::new(PIN))
    }

    fn digest(&self, source: Stamp) -> io::Result<[u8; 32]> {
        let mut digest = Sha256::new();
        if source.mode & SFlag::S_IFMT.bits() == SFlag::S_IFLNK.bits() {
            digest.update(readlinkat(&self.directory, PIN)?.as_encoded_bytes());
        } else if source.mode == (SFlag::S_IFREG.bits() | Mode::S_IRUSR.bits()) {
            let mut pin = File::from(openat(
                &self.directory,
                PIN,
                OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
                Mode::empty(),
            )?);
            io::copy(&mut pin, &mut digest)?;
        } else {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(digest.finalize().into())
    }

    fn write_meta(
        &self,
        owner: &str,
        source: Stamp,
        replacements: &[Replacement],
    ) -> io::Result<()> {
        let mut file = File::from(openat(
            &self.directory,
            META,
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_CLOEXEC,
            Mode::S_IRUSR,
        )?);
        let metadata = (
            owner,
            source.link_stamp(),
            self.digest(source)?,
            replacements,
        );
        file.write_all(&serde_json::to_vec(&metadata)?)?;
        fchmod(&file, Mode::S_IRUSR)?;
        Ok(())
    }

    fn find_pending(
        root: &File,
        parent: &Path,
        owner: &str,
        existing: Stamp,
    ) -> io::Result<(Self, Vec<Replacement>)> {
        for entry in std::fs::read_dir(parent)? {
            let name = entry?.file_name();
            if name
                .as_encoded_bytes()
                .starts_with(PENDING_PREFIX.as_bytes())
                && let Ok(receipt) = Self::open(root, name)
                && receipt.stamp() == Ok(existing)
            {
                let replacements = receipt.verify_pending(owner, existing)?;
                return Ok((receipt, replacements));
            }
        }
        Err(io::ErrorKind::InvalidInput.into())
    }

    fn read_meta(&self) -> io::Result<PendingMeta> {
        let file = File::from(
            openat(
                &self.directory,
                META,
                OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK,
                Mode::empty(),
            )
            .map_err(|_| io::ErrorKind::InvalidInput)?,
        );
        let stat = file.metadata()?;
        if !stat.is_file() || stat.mode() & 0o7777 != 0o400 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        serde_json::from_reader(io::BufReader::new(file))
            .map_err(|_| io::ErrorKind::InvalidInput.into())
    }

    fn valid_replacements(&self, owner: &str, replacements: &[Replacement]) -> bool {
        let owned_prefix = format!("{owner}-");
        replacements.iter().all(|(old, saved, holder)| {
            OsStr::new(old) != self.name.as_os_str()
                && holder
                    .as_deref()
                    .is_none_or(|h| valid_artifact(h, PENDING_PREFIX))
                && ((valid_artifact(old, &owned_prefix) && valid_artifact(saved, SAVED_PREFIX))
                    || (valid_artifact(old, PENDING_PREFIX)
                        && (saved.is_empty() || valid_artifact(saved, SAVED_PREFIX))))
        })
    }

    fn verify_pending(&self, owner: &str, existing: Stamp) -> io::Result<Vec<Replacement>> {
        let (recorded_owner, source, digest, replacements) = self.read_meta()?;
        if recorded_owner != owner
            || source != existing.link_stamp()
            || self.digest(existing)? != digest
            || !self.valid_replacements(owner, &replacements)
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(replacements)
    }

    fn abandoned_replacements(
        root: &File,
        parent: &Path,
        directory: &File,
        hook_name: &OsStr,
        owner: &str,
        skip: &[&OsStr],
    ) -> io::Result<Vec<Replacement>> {
        let mut collected = Vec::new();
        for entry in std::fs::read_dir(parent)? {
            let name = entry?.file_name();
            if skip.contains(&name.as_os_str())
                || !name
                    .as_encoded_bytes()
                    .starts_with(PENDING_PREFIX.as_bytes())
            {
                continue;
            }
            let Ok(receipt) = Self::open(root, name.clone()) else {
                continue;
            };
            let Ok((recorded_owner, _, _, replacements)) = receipt.read_meta() else {
                continue;
            };
            if recorded_owner == owner && receipt.valid_replacements(owner, &replacements) {
                let Ok(pending_name) = name.into_string() else {
                    continue;
                };
                for replacement in &replacements {
                    check_saved_ownership(root, directory, hook_name, replacement)?;
                }
                extend_unique(&mut collected, replacements);
                extend_unique(&mut collected, [(pending_name, String::new(), None)]);
            }
        }
        Ok(collected)
    }

    fn remove(&self) -> nix::Result<()> {
        for entry in [PIN, META] {
            unlink_if_present(
                &self.directory,
                OsStr::new(entry),
                UnlinkatFlags::NoRemoveDir,
            )?;
        }
        unlink_if_present(&self.root, &self.name, UnlinkatFlags::RemoveDir)
    }
}

fn unlink_if_present(directory: &File, name: &OsStr, flags: UnlinkatFlags) -> nix::Result<()> {
    match unlinkat(directory, name, flags) {
        Err(Errno::ENOENT) => Ok(()),
        result => result,
    }
}

fn valid_artifact(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
    })
}

fn check_saved_ownership(
    root: &File,
    directory: &File,
    name: &OsStr,
    (old, saved, holder): &Replacement,
) -> io::Result<()> {
    if saved.is_empty() {
        return Ok(());
    }
    let old_id = Receipt::open(root, OsString::from(old.as_str()))
        .ok()
        .and_then(|pin| pin.stamp().ok())
        .map(|s| (s.device, s.inode));
    let reserved_id = holder
        .as_deref()
        .and_then(|h| Receipt::open(root, OsString::from(h)).ok())
        .and_then(|pin| Stamp::read(&pin.directory, OsStr::new(META)).ok())
        .map(|s| (s.device, s.inode));
    let private = match openat(directory, saved.as_str(), DIRECTORY_FLAGS, Mode::empty()) {
        Ok(private) => File::from(private),
        Err(Errno::ENOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let found = match Stamp::read(&private, name) {
        Ok(found) => (found.device, found.inode),
        Err(Errno::ENOENT) => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    if Some(found) == old_id || Some(found) == reserved_id {
        return Ok(());
    }
    if linkat(&private, name, directory, name, AtFlags::empty()).is_ok() {
        let _ = unlink_if_present(&private, name, UnlinkatFlags::NoRemoveDir);
        let _ = unlink_if_present(directory, OsStr::new(saved), UnlinkatFlags::RemoveDir);
        if let Ok(pin) = Receipt::open(root, OsString::from(old.as_str())) {
            let _ = pin.remove();
        }
    }
    Err(io::ErrorKind::InvalidInput.into())
}

fn map_stale<T>(result: nix::Result<T>) -> io::Result<T> {
    match result {
        Ok(value) => Ok(value),
        Err(Errno::ESTALE) => Err(io::ErrorKind::InvalidInput.into()),
        Err(error) => Err(error.into()),
    }
}

fn finish_replacements(
    root: &File,
    directory: &File,
    name: &OsStr,
    replacements: &[Replacement],
) -> io::Result<()> {
    for replacement in replacements {
        check_saved_ownership(root, directory, name, replacement)?;
    }
    for (_, saved, _) in replacements {
        if !saved.is_empty() {
            match openat(directory, saved.as_str(), DIRECTORY_FLAGS, Mode::empty()) {
                Ok(private) => {
                    unlink_if_present(&File::from(private), name, UnlinkatFlags::NoRemoveDir)?;
                    unlink_if_present(directory, OsStr::new(saved), UnlinkatFlags::RemoveDir)?;
                }
                Err(Errno::ENOENT) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    for (old, _, _) in replacements {
        match Receipt::open(root, OsString::from(old.as_str())) {
            Ok(pin) => pin.remove()?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

impl Drop for MountedFile {
    fn drop(&mut self) {
        if self.directory.lock().is_err() {
            return;
        }
        if self.receipt.stamp() == Ok(self.installed)
            && let Ok(saved) = saved_name()
        {
            let _ = change_owned(
                &self.directory,
                &self.name,
                self.installed,
                &saved,
                None,
                || Ok(()),
            );
        }
        let _ = self.receipt.remove();
    }
}

fn install(node: &Path, path: &Path, text: &str) -> Result<MountedFile, EffectFailure> {
    MountedFile::publish(node, path, |directory| {
        let mut opened = File::from(openat(
            directory,
            PIN,
            OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::S_IRUSR,
        )?);
        opened.write_all(text.as_bytes())?;
        fchmod(&opened, Mode::S_IRUSR)?;
        drop(opened);
        Ok(())
    })
}

fn install_link(node: &Path, path: &Path, target: &Path) -> Result<MountedFile, EffectFailure> {
    MountedFile::publish(node, path, |directory| {
        Ok(symlinkat(target, directory, PIN)?)
    })
}

impl MountedFile {
    fn publish(
        node: &Path,
        path: &Path,
        create: impl FnOnce(&File) -> io::Result<()>,
    ) -> Result<Self, EffectFailure> {
        let (directory, name) = parent(node, path).map_err(fault)?;
        let receipt_parent = node.parent().ok_or_else(invalid)?;
        let receipts = File::from(
            open(receipt_parent, DIRECTORY_FLAGS, Mode::empty()).map_err(|e| fault(e.into()))?,
        );
        let temporary = OsString::from(format!(
            "{PENDING_PREFIX}{}",
            crate::peer_bridges::pty::uuid()?
        ));
        mkdirat(&receipts, temporary.as_os_str(), Mode::S_IRWXU).map_err(|e| fault(e.into()))?;
        let mut receipt = match Receipt::open(&receipts, temporary.clone()) {
            Ok(receipt) => receipt,
            Err(error) => {
                let _ = unlinkat(&receipts, temporary.as_os_str(), UnlinkatFlags::RemoveDir);
                return Err(fault(error));
            }
        };
        let mut published = false;
        let mut retained_saved = false;
        let install = || -> io::Result<Stamp> {
            create(&receipt.directory)?;
            let source = receipt.stamp()?;
            directory.lock()?;
            let parent = directory.metadata()?;
            let owner = receipt_owner(&parent, &name);
            let receipt_name = |stamp: Stamp| {
                OsString::from(format!(
                    "{owner}-{:x}-{:x}-{:x}-{:x}-{:x}-{:x}-{:x}-{:x}",
                    stamp.device,
                    stamp.inode,
                    stamp.mode,
                    stamp.size,
                    stamp.modified.0,
                    stamp.modified.1,
                    stamp.changed.0,
                    stamp.changed.1,
                ))
            };
            let (old, replacements) = match Stamp::read(&directory, &name) {
                Ok(existing) => {
                    let (pin, mut replacements) =
                        match Receipt::open(&receipts, receipt_name(existing)) {
                            Ok(pin) => (pin, Vec::new()),
                            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                                Receipt::find_pending(&receipts, receipt_parent, &owner, existing)?
                            }
                            Err(_) => return Err(io::ErrorKind::InvalidInput.into()),
                        };
                    if (existing.mode & SFlag::S_IFMT.bits())
                        != (source.mode & SFlag::S_IFMT.bits())
                        || pin.stamp().ok() != Some(existing)
                    {
                        return Err(io::ErrorKind::InvalidInput.into());
                    }
                    for replacement in &replacements {
                        check_saved_ownership(&receipts, &directory, &name, replacement)?;
                    }
                    extend_unique(
                        &mut replacements,
                        Receipt::abandoned_replacements(
                            &receipts,
                            receipt_parent,
                            &directory,
                            &name,
                            &owner,
                            &[receipt.name.as_os_str(), pin.name.as_os_str()],
                        )?,
                    );
                    let saved = saved_name()?;
                    let holder = receipt
                        .name
                        .to_str()
                        .ok_or(io::ErrorKind::InvalidInput)?
                        .to_owned();
                    extend_unique(
                        &mut replacements,
                        [(
                            pin.name
                                .into_string()
                                .map_err(|_| io::ErrorKind::InvalidInput)?,
                            saved.clone(),
                            Some(holder),
                        )],
                    );
                    (Some((existing, saved)), replacements)
                }
                Err(Errno::ENOENT) => (
                    None,
                    Receipt::abandoned_replacements(
                        &receipts,
                        receipt_parent,
                        &directory,
                        &name,
                        &owner,
                        &[receipt.name.as_os_str()],
                    )?,
                ),
                Err(error) => return Err(error.into()),
            };
            receipt.write_meta(&owner, source, &replacements)?;
            let mut publish = || {
                linkat(
                    &receipt.directory,
                    PIN,
                    &directory,
                    name.as_os_str(),
                    AtFlags::empty(),
                )?;
                published = true;
                let installed = receipt.stamp()?;
                if !installed.matches_after_link_change(source) {
                    return Err(Errno::ESTALE);
                }
                Ok(installed)
            };
            let installed = if let Some((expected, saved)) = old {
                let changed = change_owned(
                    &directory,
                    &name,
                    expected,
                    &saved,
                    Some(&receipt.directory),
                    publish,
                );
                if changed.is_err()
                    && fstatat(&directory, OsStr::new(&saved), AtFlags::AT_SYMLINK_NOFOLLOW).is_ok()
                {
                    retained_saved = true;
                }
                map_stale(changed)?
            } else {
                map_stale(publish())?
            };
            finish_replacements(&receipts, &directory, &name, &replacements)?;
            let sealed = receipt_name(installed);
            renameat(
                &receipt.root,
                receipt.name.as_os_str(),
                &receipt.root,
                sealed.as_os_str(),
            )?;
            receipt.name = sealed;
            Ok(installed)
        };
        let installed = match install() {
            Ok(installed) => installed,
            Err(error) => {
                if !published && !retained_saved {
                    let _ = receipt.remove();
                }
                return Err(fault(error));
            }
        };
        let mounted = Self {
            directory,
            name,
            installed,
            receipt,
        };
        mounted.directory.unlock().map_err(fault)?;
        Ok(mounted)
    }
}

const MCP: &str = "{mcp}";
const MCP_COMMAND: &str = "{mcp_command}";
const MCP_ARGS: &str = "{mcp_args}";
pub(super) const MCP_FIELDS: [&str; 3] = [MCP, MCP_COMMAND, MCP_ARGS];

pub(super) struct Placeholders {
    deadline: std::time::Duration,
    pub account: bool,
    exe: String,
    node: String,
    hook: String,
    mcp: Option<[String; 3]>,
}
impl Placeholders {
    pub fn new(
        node: &Path,
        hook: &Path,
        mcp: Option<&Path>,
        deadline: std::time::Duration,
        account: bool,
    ) -> Result<Self, EffectFailure> {
        let text = |path: &Path| path.to_str().map(str::to_owned).ok_or_else(invalid);
        let exe = text(&std::env::current_exe().map_err(fault)?)?;
        let mcp = mcp
            .map(text)
            .transpose()?
            .map(|socket| [exe.clone(), "__harness-mcp".into(), socket]);
        Ok(Self {
            deadline,
            account,
            exe,
            node: text(node)?,
            hook: text(hook)?,
            mcp,
        })
    }

    pub fn json(&self, value: &Value) -> Result<Value, EffectFailure> {
        Ok(match value {
            Value::String(s) if matches!(s.as_str(), "{hook}" | "{timeout}" | "{account_hook}") => {
                serde_json::from_str(&self.fill(s, None)?).map_err(|_| invalid())?
            }
            Value::Object(fields) => Value::Object(
                fields
                    .iter()
                    .map(|(k, v)| Ok((k.clone(), self.json(v)?)))
                    .collect::<Result<_, EffectFailure>>()?,
            ),
            Value::Array(items) => Value::Array(
                items
                    .iter()
                    .map(|v| self.json(v))
                    .collect::<Result<_, _>>()?,
            ),
            value => value.clone(),
        })
    }

    pub fn fill(&self, template: &str, session: Option<&str>) -> Result<String, EffectFailure> {
        let mut filled = String::with_capacity(template.len());
        let mcp = || self.mcp.as_ref().ok_or_else(invalid);
        for piece in template.split_inclusive('}') {
            let Some(start) = piece.rfind('{') else {
                filled.push_str(piece);
                continue;
            };
            let (prefix, field) = piece.split_at(start);
            filled.push_str(prefix);
            match field {
                "{hook}" => {
                    filled.push_str(&json!(hook::shell_command(&self.exe, &self.hook)?).to_string())
                }
                "{timeout}" => filled.push_str(&self.deadline.as_secs().to_string()),
                "{account_hook}" => {
                    let command = shlex::try_join([
                        self.exe.as_str(),
                        "__harness-hook",
                        self.hook.as_str(),
                        "--statusline",
                    ])
                    .map_err(|_| invalid())?;
                    filled.push_str(&json!(command).to_string());
                }
                "{hook_argv}" => {
                    filled.push_str(&json!([self.exe, "__harness-hook", self.hook]).to_string())
                }
                MCP => filled.push_str(&json!(mcp()?).to_string()),
                MCP_COMMAND => filled.push_str(&json!(mcp()?[0]).to_string()),
                MCP_ARGS => filled.push_str(&json!(&mcp()?[1..]).to_string()),
                "{node_folder}" => filled.push_str(&self.node),
                "{node_folder_json}" => filled.push_str(&json!(self.node).to_string()),
                "{session}" => filled.push_str(session.ok_or_else(invalid)?),
                _ => filled.push_str(field),
            }
        }
        Ok(filled)
    }
}

pub(super) fn mount(
    decl: &Declaration,
    socket: &hook::Socket,
    placeholders: &Placeholders,
) -> Result<Vec<MountedFile>, EffectFailure> {
    let node = Path::new(&placeholders.node);
    let names = |filter: fn(&super::declaration::Rule) -> bool| {
        json!(
            decl.rules
                .iter()
                .filter(|(_, r)| filter(r))
                .map(|(k, _)| k)
                .collect::<Vec<_>>()
        )
        .to_string()
    };
    let mut mounted = Vec::new();
    if let Some(path) = &decl.hook_socket {
        mounted.push(install_link(node, path, &socket.path)?);
    }
    for (file, template) in &decl.files {
        let text = template
            .replace("{events}", &names(|r| !r.callback))
            .replace("{callbacks}", &names(|r| r.callback))
            .replace("{answers}", &names(|r| r.answer.is_some()))
            .replace("{withdrawals}", &names(|r| r.kind == "withdraw"))
            .replace("{permissions}", &names(|r| r.kind == "permission"));
        let text = placeholders.fill(&text, None)?;
        mounted.push(install(node, file, &text)?);
    }
    Ok(mounted)
}

impl Transcript {
    fn file_path(&self, session: &str) -> Result<PathBuf, EffectFailure> {
        if !relative(Path::new(session)) || Path::new(session).components().count() != 1 {
            return Err(invalid());
        }
        Ok(self.file.replace("{session}", session).into())
    }
}

pub(super) struct TranscriptTail {
    declaration: Arc<Transcript>,
    path: NormalizedPath,
    tail: FileTail,
}

impl Declaration {
    pub fn follow_transcript(
        &self,
        home: &Path,
        session: &str,
    ) -> Result<Option<TranscriptTail>, EffectFailure> {
        self.transcript
            .as_ref()
            .map(|decl| {
                let root = NormalizedPath::new(decl.root.resolve(home).map_err(fault)?)
                    .map_err(|_| invalid())?;
                let path = NormalizedPath::new(root.as_path().join(decl.file_path(session)?))
                    .map_err(|_| invalid())?;
                let glob = Glob::literal(&path).ok_or_else(invalid)?;
                let mut reader = TranscriptTail {
                    declaration: decl.clone(),
                    path,
                    tail: FileTail::new(glob, PathScopes::new([PathScope::new(root)])),
                };
                reader.lines()?;
                Ok(reader)
            })
            .transpose()
    }
}

impl TranscriptTail {
    fn lines(&mut self) -> Result<Vec<TailedLine>, EffectFailure> {
        let lines = self.tail.poll();
        for diagnostic in self.tail.take_diagnostics() {
            match diagnostic {
                TailDiagnostic::RootUnreadable { root } => match root.metadata() {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Ok(file) if file.is_file() => {}
                    Err(e) => return Err(fault(e)),
                    Ok(_) => return Err(invalid()),
                },
                TailDiagnostic::FileUnreadable { .. } | TailDiagnostic::NotUtf8 { .. } => {
                    return Err(invalid());
                }
            }
        }
        Ok(lines)
    }

    pub fn answer(&mut self, frame: &Value) -> Result<Option<String>, EffectFailure> {
        let hint = frame
            .pointer(&self.declaration.hint)
            .and_then(Value::as_str)
            .ok_or_else(invalid)?;
        if Path::new(hint).parent() != self.path.as_path().parent() {
            return Err(invalid());
        }
        let mut user = false;
        let mut answer = None;
        for row in self.lines()? {
            let value: Value = serde_json::from_str(&row.line).map_err(|_| invalid())?;
            let decl = &self.declaration;
            let kind = value.pointer(&decl.kind).and_then(Value::as_str);
            if kind == Some(&decl.user) {
                user = true;
                answer = None;
            } else if user
                && kind == Some(&decl.assistant)
                && let Some(text) = value.pointer(&decl.text).and_then(Value::as_str)
            {
                answer = Some(text.to_owned());
            }
        }
        Ok(answer.filter(|s| !s.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn pending_hook(node: &Path, name: &Path, replacing: Option<&MountedFile>) -> PathBuf {
        let root = node.parent().unwrap();
        let pending = root.join(format!(
            "{PENDING_PREFIX}{}",
            crate::peer_bridges::pty::uuid().unwrap()
        ));
        fs::create_dir(&pending).unwrap();
        let receipt = Receipt::open(
            &File::open(root).unwrap(),
            pending.file_name().unwrap().into(),
        )
        .unwrap();
        let pin = pending.join(PIN);
        fs::write(&pin, b"old").unwrap();
        let file = File::options().write(true).open(&pin).unwrap();
        file.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(100))
            .unwrap();
        file.set_permissions(fs::Permissions::from_mode(0o400))
            .unwrap();
        let replacements: Vec<_> = replacing
            .map(|old| {
                (
                    old.receipt.name.to_str().unwrap().to_owned(),
                    saved_name().unwrap(),
                    None,
                )
            })
            .into_iter()
            .collect();
        receipt
            .write_meta(
                &receipt_owner(&node.metadata().unwrap(), name.as_os_str()),
                receipt.stamp().unwrap(),
                &replacements,
            )
            .unwrap();
        if let Some((_, saved, _)) = replacements.first() {
            let saved = node.join(saved);
            fs::create_dir(&saved).unwrap();
            fs::rename(node.join(name), saved.join(name)).unwrap();
        }
        fs::hard_link(pin, node.join(name)).unwrap();
        pending
    }

    #[test]
    fn mount_replaces_a_published_hook_with_an_unsealed_receipt() {
        let root = circular_testkit::temp::StateDir::new("pending-hook-receipt");
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let name = Path::new("hook");
        let hook = node.join(name);
        let pending = pending_hook(&node, name, None);
        let meta = pending.join(META);
        let held = pending.join("held");
        fs::rename(&meta, &held).unwrap();
        assert!(matches!(install(&node, name, "new"), Err(error) if error == invalid()));
        assert_eq!(fs::read(&hook).unwrap(), b"old");
        fs::rename(held, meta).unwrap();
        let old_inode = hook.metadata().unwrap().ino();
        fs::remove_file(&hook).unwrap();
        fs::write(&hook, "old").unwrap();
        assert!(matches!(install(&node, name, "new"), Err(error) if error == invalid()));
        assert_eq!(fs::read(&hook).unwrap(), b"old");
        fs::remove_file(&hook).unwrap();
        fs::hard_link(pending.join(PIN), &hook).unwrap();
        let mounted = install(&node, name, "new").unwrap();
        assert_eq!(fs::read(&hook).unwrap(), b"new");
        assert_ne!(hook.metadata().unwrap().ino(), old_inode);
        assert!(!pending.exists());
        drop(mounted);
        assert!(!hook.exists());
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn pending_socket_link_is_recovered_from_its_target_bytes() {
        let root = circular_testkit::temp::StateDir::new("pending-hook-link");
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let name = Path::new("socket");
        let target = Path::new("missing-socket");
        let original = install_link(&node, name, target).unwrap();
        let pending = root.path().join(format!(
            "{PENDING_PREFIX}{}",
            crate::peer_bridges::pty::uuid().unwrap()
        ));
        fs::rename(root.path().join(&original.receipt.name), &pending).unwrap();
        let mounted = install_link(&node, name, Path::new("next")).unwrap();
        assert_eq!(fs::read_link(node.join(name)).unwrap(), Path::new("next"));
        assert!(!pending.exists());
        drop(original);
        drop(mounted);
        assert_eq!(fs::read_dir(&node).unwrap().count(), 0);
    }

    #[test]
    fn pending_hook_preserves_in_place_edits_even_with_restored_mode_and_mtime() {
        let root = circular_testkit::temp::StateDir::new("edited-pending-hook");
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let name = Path::new("hook");
        let hook = node.join(name);
        let pending = pending_hook(&node, name, None);
        let parent = File::open(&node).unwrap();
        let before = Stamp::read(&parent, name.as_os_str()).unwrap();
        let modified = hook.metadata().unwrap().modified().unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o600)).unwrap();
        fs::write(&hook, b"own").unwrap();
        assert!(matches!(install(&node, name, "new"), Err(error) if error == invalid()));
        assert_eq!(fs::read(&hook).unwrap(), b"own");
        let edited = File::options().write(true).open(&hook).unwrap();
        edited.set_modified(modified).unwrap();
        edited
            .set_permissions(fs::Permissions::from_mode(0o400))
            .unwrap();
        let after = Stamp::read(&parent, name.as_os_str()).unwrap();
        assert_eq!(after.link_stamp(), before.link_stamp());
        assert!(matches!(install(&node, name, "new"), Err(error) if error == invalid()));
        assert_eq!(fs::read(&hook).unwrap(), b"own");
        assert!(pending.join(META).exists());
    }

    #[test]
    fn remount_finishes_the_interrupted_replacements_cleanup() {
        let root = circular_testkit::temp::StateDir::new("pending-replacement");
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let name = Path::new("hook");
        let original = install(&node, name, "first").unwrap();
        let old_pin = root.path().join(&original.receipt.name);
        let pending = pending_hook(&node, name, Some(&original));
        assert!(old_pin.join(PIN).is_file());
        assert_eq!(fs::read_dir(&node).unwrap().count(), 2);
        let mounted = install(&node, name, "next").unwrap();
        assert_eq!(fs::read(node.join(name)).unwrap(), b"next");
        assert!(!old_pin.exists());
        assert!(!pending.exists());
        assert_eq!(fs::read_dir(&node).unwrap().count(), 1);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
        drop(original);
        drop(mounted);
        assert_eq!(fs::read_dir(&node).unwrap().count(), 0);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn remount_cleans_up_replacement_abandoned_before_relinking_public_name() {
        let root = circular_testkit::temp::StateDir::new("abandoned-before-link");
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let name = Path::new("hook");
        let original = install(&node, name, "first").unwrap();
        let old_pin = root.path().join(&original.receipt.name);
        let pending = pending_hook(&node, name, Some(&original));
        fs::remove_file(node.join(name)).unwrap();
        assert!(old_pin.join(PIN).is_file());
        assert_eq!(fs::read_dir(&node).unwrap().count(), 1);
        let mounted = install(&node, name, "next").unwrap();
        assert_eq!(fs::read(node.join(name)).unwrap(), b"next");
        assert!(!old_pin.exists());
        assert!(!pending.exists());
        assert_eq!(fs::read_dir(&node).unwrap().count(), 1);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 2);
        drop(original);
        drop(mounted);
        assert_eq!(fs::read_dir(&node).unwrap().count(), 0);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn remount_restores_user_file_displaced_into_saved_dir_before_crash() {
        let root = circular_testkit::temp::StateDir::new("displaced-user-file");
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let name = Path::new("hook");
        let original = install(&node, name, "first").unwrap();
        let pending = pending_hook(&node, name, Some(&original));
        fs::remove_file(node.join(name)).unwrap();
        let saved_dir = fs::read_dir(&node)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(SAVED_PREFIX)
            })
            .unwrap();
        fs::remove_file(saved_dir.join(name)).unwrap();
        fs::write(saved_dir.join(name), b"user-saved").unwrap();
        assert!(matches!(install(&node, name, "next"), Err(error) if error == invalid()));
        assert_eq!(fs::read(node.join(name)).unwrap(), b"user-saved");
        let _ = fs::remove_dir_all(&pending);
    }

    #[test]
    fn live_replacement_mismatch_maps_stale_to_invalid_input_and_cleans_reserved_crash() {
        let root = circular_testkit::temp::StateDir::new("live-stale-and-reserved");
        let node = root.path().join("node");
        fs::create_dir(&node).unwrap();
        let name = Path::new("hook");
        let original = install(&node, name, "first").unwrap();
        let owner = receipt_owner(&node.metadata().unwrap(), name.as_os_str());
        let dir_fd = File::open(&node).unwrap();
        let mut altered = original.installed;
        altered.size += 1;
        let saved = saved_name().unwrap();
        let pending = root.path().join(format!(
            "{PENDING_PREFIX}{}",
            crate::peer_bridges::pty::uuid().unwrap()
        ));
        fs::create_dir(&pending).unwrap();
        let receipt = Receipt::open(
            &File::open(root.path()).unwrap(),
            pending.file_name().unwrap().into(),
        )
        .unwrap();
        fs::write(pending.join(PIN), b"aborted").unwrap();
        fs::set_permissions(pending.join(PIN), fs::Permissions::from_mode(0o400)).unwrap();
        let crash_saved = saved_name().unwrap();
        let pending_name = receipt.name.to_str().unwrap().to_owned();
        receipt
            .write_meta(
                &owner,
                receipt.stamp().unwrap(),
                &[(
                    original.receipt.name.to_str().unwrap().to_owned(),
                    crash_saved.clone(),
                    Some(pending_name.clone()),
                )],
            )
            .unwrap();
        let pre_move_err = fault(
            map_stale(change_owned(
                &dir_fd,
                name.as_os_str(),
                altered,
                &saved,
                Some(&receipt.directory),
                || Ok(()),
            ))
            .unwrap_err(),
        );
        assert_eq!(pre_move_err, invalid());
        let user_name = Path::new("user-hook");
        fs::write(node.join(user_name), b"user-live").unwrap();
        let user_stamp = Stamp::read(&dir_fd, user_name.as_os_str()).unwrap();
        let post_move_err = fault(
            map_stale::<()>(change_owned(
                &dir_fd,
                user_name.as_os_str(),
                user_stamp,
                &saved,
                Some(&receipt.directory),
                || Err(Errno::ESTALE),
            ))
            .unwrap_err(),
        );
        assert_eq!(post_move_err, invalid());
        assert_eq!(fs::read(node.join(user_name)).unwrap(), b"user-live");
        let user_stamp = Stamp::read(&dir_fd, user_name.as_os_str()).unwrap();
        let occupied_saved = saved_name().unwrap();
        let occupied_err = fault(
            map_stale::<()>(change_owned(
                &dir_fd,
                user_name.as_os_str(),
                user_stamp,
                &occupied_saved,
                Some(&receipt.directory),
                || {
                    fs::write(node.join(user_name), b"winner").unwrap();
                    Err(Errno::ESTALE)
                },
            ))
            .unwrap_err(),
        );
        assert_eq!(occupied_err, invalid());
        assert_eq!(fs::read(node.join(user_name)).unwrap(), b"winner");
        assert_eq!(
            fs::read(node.join(&occupied_saved).join(user_name)).unwrap(),
            b"user-live"
        );
        fs::remove_file(node.join(user_name)).unwrap();
        fs::remove_dir_all(node.join(&occupied_saved)).unwrap();

        fs::create_dir(node.join(&crash_saved)).unwrap();
        fs::hard_link(pending.join(META), node.join(&crash_saved).join(name)).unwrap();
        let pending2 = root.path().join(format!(
            "{PENDING_PREFIX}{}",
            crate::peer_bridges::pty::uuid().unwrap()
        ));
        fs::create_dir(&pending2).unwrap();
        let receipt2 = Receipt::open(
            &File::open(root.path()).unwrap(),
            pending2.file_name().unwrap().into(),
        )
        .unwrap();
        fs::write(pending2.join(PIN), b"aborted2").unwrap();
        fs::set_permissions(pending2.join(PIN), fs::Permissions::from_mode(0o400)).unwrap();
        let inherited = Receipt::abandoned_replacements(
            &File::open(root.path()).unwrap(),
            root.path(),
            &dir_fd,
            name.as_os_str(),
            &owner,
            &[receipt2.name.as_os_str()],
        )
        .unwrap();
        receipt2
            .write_meta(&owner, receipt2.stamp().unwrap(), &inherited)
            .unwrap();
        let deduped = Receipt::abandoned_replacements(
            &File::open(root.path()).unwrap(),
            root.path(),
            &dir_fd,
            name.as_os_str(),
            &owner,
            &[],
        )
        .unwrap();
        assert_eq!(deduped.len(), 3);

        let mounted = install(&node, name, "next").unwrap();
        assert_eq!(fs::read(node.join(name)).unwrap(), b"next");
        assert!(!node.join(&crash_saved).exists());
        assert!(!pending.exists());
        assert!(!pending2.exists());
        drop(original);
        drop(mounted);
        assert_eq!(fs::read_dir(&node).unwrap().count(), 0);
    }
}
