
use circular_runtime::{Capability, EffectFailure, InterpreterFault};
use std::io::{Read as _, Write as _};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DeclaredPath {
    Home(PathBuf),
    Absolute(PathBuf),
    Setting(String, PathBuf),
}

impl DeclaredPath {
    /// Accept `~/…`, absolute paths, or `{settings.key}` with an optional suffix.
    /// Parent traversal is refused so the declaration names exactly the selected place.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        if let Some(reference) = text.strip_prefix("{settings.") {
            let (key, rest) = reference.split_once('}')?;
            if key.is_empty() {
                return None;
            }
            let rest = if rest.is_empty() {
                ""
            } else {
                rest.strip_prefix('/')?
            };
            let path = Path::new(rest);
            if path.is_absolute()
                || path
                    .components()
                    .any(|component| matches!(component, Component::ParentDir))
            {
                return None;
            }
            return Some(Self::Setting(key.to_owned(), path.to_path_buf()));
        }
        let (path, home) = match text.strip_prefix("~/") {
            Some(rest) => (Path::new(rest), true),
            None if text.starts_with('/') => (Path::new(text), false),
            None => return None,
        };
        if path.as_os_str().is_empty()
            || path
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return None;
        }
        Some(if home {
            Self::Home(path.to_path_buf())
        } else {
            Self::Absolute(path.to_path_buf())
        })
    }

    /// Materialized declarations retain the lexical path check and, when rooted in
    /// state, must name a strict child both before and after resolving symlinks.
    pub(crate) fn materialize(path: &Path, within: Option<&Path>) -> Result<Self, String> {
        let declared = path
            .to_str()
            .and_then(Self::parse)
            .filter(|path| matches!(path, Self::Absolute(_)))
            .ok_or_else(|| "invalid harness boundary path".to_owned())?;
        if let Some(root) = within {
            checked_real_path(path, Some(root)).map_err(|error| error.to_string())?;
        }
        Ok(declared)
    }

    /// Single-resolution materialization for boundary and setting paths relative to `state`.
    pub(crate) fn materialize_boundary(path: &Path, state: &Path) -> Result<Self, String> {
        let declared = path
            .to_str()
            .and_then(Self::parse)
            .filter(|path| matches!(path, Self::Absolute(_)))
            .ok_or_else(|| "invalid harness boundary path".to_owned())?;
        checked_boundary_path(path, state).map_err(|error| error.to_string())?;
        Ok(declared)
    }

    pub(crate) fn resolve(&self, home: &Path) -> std::io::Result<PathBuf> {
        match self {
            Self::Home(rest) => Ok(home.join(rest)),
            Self::Absolute(path) => Ok(path.clone()),
            Self::Setting(key, _) => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("settings.{key} requires a bound path"),
            )),
        }
    }
}

pub(crate) use circular_runtime::{EgressDenial, EgressEntry};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BoundaryDeclaration {
    pub(crate) egress: Vec<EgressEntry>,
    pub(crate) write: Vec<DeclaredPath>,
    pub(crate) write_denied: Vec<DeclaredPath>,
    pub(crate) login: Vec<DeclaredPath>,
}

impl BoundaryDeclaration {
    /// Binding judges the setting paths that `with_settings` substituted and returns
    /// exactly what it judged.
    /// Lexical substitution of bound settings without resolving filesystem paths, used when
    /// [`TurnBoundary::draw`] / [`resolve_boundary_paths`] will immediately resolve each path once.
    pub(crate) fn substitute_settings(
        &self,
        settings: &crate::harness_adapter::HarnessSettings,
    ) -> Result<Self, String> {
        let substituted = self.with_settings(settings);
        let declared = self
            .write
            .iter()
            .chain(&self.write_denied)
            .chain(&self.login);
        let paths = substituted
            .write
            .iter()
            .chain(&substituted.write_denied)
            .chain(&substituted.login);
        for (declared, path) in declared.zip(paths) {
            match path {
                DeclaredPath::Absolute(path) => {
                    if path
                        .to_str()
                        .and_then(DeclaredPath::parse)
                        .filter(|p| matches!(p, DeclaredPath::Absolute(_)))
                        .is_none()
                    {
                        return Err("invalid harness boundary path".to_owned());
                    }
                }
                DeclaredPath::Home(_) => {}
                DeclaredPath::Setting(_, _) => {
                    if let DeclaredPath::Setting(key, _) = declared {
                        return Err(format!("settings.{key} requires a bound path"));
                    }
                    return Err("invalid harness boundary path".to_owned());
                }
            }
        }
        Ok(substituted)
    }

    pub(crate) fn resolve_settings(
        &self,
        settings: &crate::harness_adapter::HarnessSettings,
    ) -> Result<Self, String> {
        let substituted = self.substitute_settings(settings)?;
        for path in substituted
            .write
            .iter()
            .chain(&substituted.write_denied)
            .chain(&substituted.login)
        {
            match path {
                DeclaredPath::Absolute(path) => settings.materialize_boundary(path)?,
                DeclaredPath::Home(_) => {
                    let resolved = path
                        .resolve(settings.home())
                        .map_err(|error| error.to_string())?;
                    settings.materialize_boundary(&resolved)?;
                }
                DeclaredPath::Setting(_, _) => {
                    return Err("invalid harness boundary path".to_owned());
                }
            }
        }
        Ok(substituted)
    }
    /// The one substitution of bound settings, shared by binding and opening. The
    /// boundary resolution judges each real path once, so a failure keeps its io kind
    /// and resolution order.
    pub(crate) fn with_settings(&self, settings: &crate::harness_adapter::HarnessSettings) -> Self {
        let substitute = |paths: &[DeclaredPath]| {
            paths
                .iter()
                .map(|path| match path {
                    DeclaredPath::Setting(key, rest) => settings.account_path(key).map_or_else(
                        || path.clone(),
                        |(_, base, _)| DeclaredPath::Absolute(base.join(rest)),
                    ),
                    path => path.clone(),
                })
                .collect()
        };
        Self {
            egress: self.egress.clone(),
            write: substitute(&self.write),
            write_denied: substitute(&self.write_denied),
            login: substitute(&self.login),
        }
    }
    pub(crate) const EMPTY: Self = Self {
        egress: Vec::new(),
        write: Vec::new(),
        write_denied: Vec::new(),
        login: Vec::new(),
    };
}

pub(crate) fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    let mut existing = path;
    let mut rest = Vec::new();
    loop {
        match std::fs::canonicalize(existing) {
            Ok(real) => return Ok(rest.iter().rev().fold(real, |acc, part| acc.join(part))),
            Err(error) => {
                if error.kind() != std::io::ErrorKind::NotFound
                    || std::fs::symlink_metadata(existing).is_ok()
                {
                    return Err(error);
                }
            }
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                existing = parent;
            }
            _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
        }
    }
}

pub(crate) fn roots_in_state(path: &Path, state: &Path) -> bool {
    path.starts_with(state)
        || real_path(state)
            .ok()
            .is_some_and(|root_real| path.starts_with(&root_real))
}

fn checked_real_path_against(
    path: &Path,
    real: PathBuf,
    root: &Path,
    root_real: &Path,
) -> std::io::Result<PathBuf> {
    let under_root = path.starts_with(root) || path.starts_with(root_real);
    if path == root
        || path == root_real
        || !under_root
        || real == root_real
        || !real.starts_with(root_real)
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the harness path must be inside the state directory and cannot be the directory itself",
        ));
    }
    #[cfg(unix)]
    {
        let rel = path
            .strip_prefix(root)
            .or_else(|_| path.strip_prefix(root_real))
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the harness path must be inside the state directory",
                )
            })?;
        let mut parts = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(seg) => parts.push(seg),
                _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
            }
        }
        if parts.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the harness path must be inside the state directory and cannot be the directory itself",
            ));
        }
        let mut cur = root_real.to_path_buf();
        let last_idx = parts.len() - 1;
        for (idx, seg) in parts.into_iter().enumerate() {
            cur.push(seg);
            match nix::sys::stat::lstat(&cur) {
                Ok(st) => {
                    let kind = st.st_mode & nix::libc::S_IFMT;
                    if kind == nix::libc::S_IFLNK {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "the harness path must be inside the state directory and cannot traverse a symlink",
                        ));
                    }
                    if idx < last_idx && kind != nix::libc::S_IFDIR {
                        return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory));
                    }
                }
                Err(nix::errno::Errno::ENOENT) => break,
                Err(err) => return Err(err.into()),
            }
        }
    }
    Ok(real)
}

/// Binding and opening use the same strict state-child check on the resolved path.
fn checked_real_path(path: &Path, within: Option<&Path>) -> std::io::Result<PathBuf> {
    let real = real_path(path)?;
    if let Some(root) = within {
        let root_real = real_path(root)?;
        return checked_real_path_against(path, real, root, &root_real);
    }
    Ok(real)
}

fn checked_boundary_path_with_real_state(
    path: &Path,
    state: &Path,
    root_real: &Path,
) -> std::io::Result<PathBuf> {
    let real = real_path(path)?;
    if path.starts_with(state) || path.starts_with(root_real) || real.starts_with(root_real) {
        return checked_real_path_against(path, real, state, root_real);
    }
    Ok(real)
}

/// Every boundary path belonging to state must be authored and resolve as a strict child of state,
/// decided and returned from a single `real_path` resolution.
pub(crate) fn checked_boundary_path(path: &Path, state: &Path) -> std::io::Result<PathBuf> {
    let root_real = real_path(state)?;
    checked_boundary_path_with_real_state(path, state, &root_real)
}

#[cfg(unix)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum ExternalCreateMode {
    None,
    DirectChildOnly,
    Recursive,
}

#[cfg(unix)]
#[derive(Default)]
pub(crate) struct CreatedDirectories {
    entries: Vec<(
        std::os::fd::OwnedFd,
        PathBuf,
        std::ffi::OsString,
        (nix::libc::dev_t, nix::libc::ino_t),
    )>,
}

#[cfg(unix)]
fn report_dir_cleanup_diagnostic(code: &str, path: &Path, detail: &str) {
    let diagnostic = serde_json::json!({
        "operation": "cleanup",
        "code": code,
        "entry": path.to_string_lossy(),
        "detail": detail,
    });
    let _ = writeln!(std::io::stderr(), "{diagnostic}");
}

#[cfg(unix)]
impl CreatedDirectories {
    pub(crate) fn rollback(&mut self) {
        use nix::errno::Errno;
        use nix::fcntl::AtFlags;
        use nix::sys::stat::fstatat;
        use nix::unistd::{UnlinkatFlags, unlinkat};
        while let Some((parent_fd, full_path, name, expected_id)) = self.entries.pop() {
            let entry = Path::new(&name);
            match fstatat(&parent_fd, entry, AtFlags::AT_SYMLINK_NOFOLLOW) {
                Ok(st) if (st.st_dev, st.st_ino) == expected_id => {
                    match unlinkat(&parent_fd, entry, UnlinkatFlags::RemoveDir) {
                        Ok(()) | Err(Errno::ENOENT | Errno::ENOTEMPTY | Errno::EEXIST) => {}
                        Err(err) => report_dir_cleanup_diagnostic(
                            "directory_rollback_failed",
                            &full_path,
                            &err.to_string(),
                        ),
                    }
                }
                Ok(_) | Err(Errno::ENOENT) => {}
                Err(err) => report_dir_cleanup_diagnostic(
                    "directory_rollback_failed",
                    &full_path,
                    &err.to_string(),
                ),
            }
        }
    }
}

#[cfg(unix)]
fn create_or_open_child_dir_0700(
    parent_fd: &std::os::fd::OwnedFd,
    parent_path: &Path,
    name: &Path,
    is_leaf: bool,
    raw_eexist_on_leaf_file: bool,
    symlink_msg: &'static str,
    tracker: &mut CreatedDirectories,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use nix::errno::Errno;
    use nix::fcntl::{OFlag, openat};
    use nix::sys::stat::{Mode, fchmod, fstat, mkdirat};

    let dir_flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let map_open_err = |err: Errno| -> std::io::Error {
        match err {
            Errno::ELOOP => std::io::Error::new(std::io::ErrorKind::InvalidInput, symlink_msg),
            Errno::ENOTDIR if is_leaf => {
                if raw_eexist_on_leaf_file {
                    std::io::Error::from_raw_os_error(nix::libc::EEXIST)
                } else {
                    std::io::Error::from(std::io::ErrorKind::AlreadyExists)
                }
            }
            other => other.into(),
        }
    };
    let created = match mkdirat(parent_fd, name, Mode::S_IRWXU) {
        Ok(()) => true,
        Err(Errno::EEXIST) => false,
        Err(err) => return Err(err.into()),
    };
    let full_path = parent_path.join(name);
    let fd = match openat(parent_fd, name, dir_flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(err) => {
            if created {
                report_dir_cleanup_diagnostic(
                    "directory_rollback_skipped_unverified",
                    &full_path,
                    &err.to_string(),
                );
            }
            return Err(map_open_err(err));
        }
    };
    if created {
        let euid = nix::unistd::geteuid().as_raw();
        let mut st = match fstat(&fd) {
            Ok(st) => st,
            Err(err) => {
                report_dir_cleanup_diagnostic(
                    "directory_rollback_skipped_unverified",
                    &full_path,
                    &err.to_string(),
                );
                return Err(err.into());
            }
        };
        if st.st_uid != euid {
            report_dir_cleanup_diagnostic(
                "directory_rollback_skipped_unverified",
                &full_path,
                "created directory owner mismatch",
            );
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "created directory owner mismatch",
            ));
        }
        if (st.st_mode & 0o777) != 0o700 {
            fchmod(&fd, Mode::S_IRWXU)?;
            st = fstat(&fd)?;
        }
        let parent_dup = parent_fd.try_clone()?;
        tracker.entries.push((
            parent_dup,
            full_path,
            name.as_os_str().to_os_string(),
            (st.st_dev, st.st_ino),
        ));
    }
    Ok(fd)
}

#[cfg(unix)]
struct ExternalDirectoryPlan {
    real_existing: PathBuf,
    missing: Vec<std::ffi::OsString>,
    expected_id: (nix::libc::dev_t, nix::libc::ino_t),
}

#[cfg(unix)]
fn resolve_external_directory_plan(
    state: Option<&Path>,
    target: &Path,
    allow_leaf_symlink: bool,
    create_mode: ExternalCreateMode,
    require_owner_writable: Option<u32>,
) -> std::io::Result<ExternalDirectoryPlan> {
    use nix::errno::Errno;
    use nix::sys::stat::{lstat, stat};
    use nix::unistd::{AccessFlags, access};

    if !target.is_absolute() {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    let real_state = match state {
        Some(state_root) => {
            if roots_in_state(target, state_root) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the harness path must not use external creation for a state path",
                ));
            }
            Some(real_path(state_root)?)
        }
        None => None,
    };
    let check_planned_not_state = |candidate_real: &Path| {
        if let Some(real_state) = &real_state
            && (candidate_real == real_state || candidate_real.starts_with(real_state))
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the harness path must be inside the state directory and cannot traverse an external symlink into state",
            ));
        }
        Ok(())
    };

    let mut existing = target;
    let mut missing = Vec::new();
    loop {
        match lstat(existing) {
            Ok(meta) => {
                let is_symlink = (meta.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFLNK;
                let is_dir = (meta.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFDIR;
                if missing.is_empty() && !allow_leaf_symlink && !is_dir {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "target directory cannot be a symlink or file",
                    ));
                }
                if !is_dir && !is_symlink {
                    return Err(if missing.is_empty() {
                        std::io::Error::from(std::io::ErrorKind::AlreadyExists)
                    } else {
                        std::io::Error::from(std::io::ErrorKind::NotADirectory)
                    });
                }
                let real_existing = match std::fs::canonicalize(existing) {
                    Ok(real) => real,
                    Err(_) if is_symlink && missing.is_empty() => {
                        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
                    }
                    Err(err) => return Err(err),
                };
                let target_meta = match stat(&real_existing) {
                    Ok(st) if (st.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFDIR => st,
                    _ => {
                        return Err(if missing.is_empty() {
                            std::io::Error::from(std::io::ErrorKind::AlreadyExists)
                        } else {
                            std::io::Error::from(std::io::ErrorKind::NotADirectory)
                        });
                    }
                };
                let planned_real = missing
                    .iter()
                    .rev()
                    .fold(real_existing.clone(), |acc, part| acc.join(part));
                check_planned_not_state(&real_existing)?;
                check_planned_not_state(&planned_real)?;
                if !missing.is_empty() {
                    match create_mode {
                        ExternalCreateMode::None => {
                            return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
                        }
                        ExternalCreateMode::DirectChildOnly if missing.len() > 1 => {
                            return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
                        }
                        ExternalCreateMode::DirectChildOnly | ExternalCreateMode::Recursive => {}
                    }
                }
                if let Some(euid) = require_owner_writable {
                    if missing.is_empty() && (meta.st_uid != euid || target_meta.st_uid != euid) {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "target directory owner mismatch",
                        ));
                    }
                    access(&real_existing, AccessFlags::W_OK | AccessFlags::X_OK)
                        .map_err(std::io::Error::from)?;
                }
                let expected_id = if is_symlink {
                    (target_meta.st_dev, target_meta.st_ino)
                } else {
                    (meta.st_dev, meta.st_ino)
                };
                return Ok(ExternalDirectoryPlan {
                    real_existing,
                    missing,
                    expected_id,
                });
            }
            Err(Errno::ENOENT) => match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    match Path::new(name).components().next() {
                        Some(Component::Normal(_)) => {}
                        _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
                    }
                    missing.push(name.to_os_string());
                    existing = parent;
                }
                _ => return Err(std::io::Error::from(std::io::ErrorKind::NotFound)),
            },
            Err(err) => return Err(err.into()),
        }
    }
}

#[cfg(unix)]
pub(crate) fn precheck_external_directory_0700(
    state: Option<&Path>,
    target: &Path,
    allow_leaf_symlink: bool,
    create_mode: ExternalCreateMode,
    euid: u32,
) -> std::io::Result<()> {
    resolve_external_directory_plan(state, target, allow_leaf_symlink, create_mode, Some(euid))
        .map(drop)
}

#[cfg(unix)]
pub(crate) fn precheck_contained_directory_0700(
    state: &Path,
    target: &Path,
    create_mode: ExternalCreateMode,
    euid: u32,
) -> std::io::Result<()> {
    use nix::errno::Errno;
    use nix::sys::stat::{lstat, stat};
    use nix::unistd::{AccessFlags, access};

    DeclaredPath::materialize(target, Some(state))
        .map_err(|detail| std::io::Error::new(std::io::ErrorKind::InvalidInput, detail))?;
    match lstat(target) {
        Ok(st) => {
            if (st.st_mode & nix::libc::S_IFMT) != nix::libc::S_IFDIR || st.st_uid != euid {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "contained target directory failed type or owner check",
                ));
            }
            access(target, AccessFlags::W_OK | AccessFlags::X_OK).map_err(std::io::Error::from)?;
            Ok(())
        }
        Err(Errno::ENOENT) => {
            if create_mode == ExternalCreateMode::DirectChildOnly {
                let parent_ready = target.parent().is_some_and(|parent| {
                    if parent == state || real_path(state).ok().as_deref() == Some(parent) {
                        stat(state).is_ok_and(|st| {
                            (st.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFDIR
                                && st.st_uid == euid
                        })
                    } else {
                        lstat(parent).is_ok_and(|st| {
                            (st.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFDIR
                                && st.st_uid == euid
                        })
                    }
                });
                if !parent_ready {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "contained directory requires an existing parent directory",
                    ));
                }
            }
            for anc in target.ancestors().skip(1) {
                match stat(anc) {
                    Ok(st) if (st.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFDIR => {
                        access(anc, AccessFlags::W_OK | AccessFlags::X_OK)
                            .map_err(std::io::Error::from)?;
                        return Ok(());
                    }
                    Ok(_) => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "contained directory ancestor is not a directory",
                        ));
                    }
                    Err(Errno::ENOENT) => continue,
                    Err(err) => return Err(err.into()),
                }
            }
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        }
        Err(err) => Err(err.into()),
    }
}

#[cfg(unix)]
pub(crate) fn open_external_directory_0700(
    state: Option<&Path>,
    target: &Path,
    allow_leaf_symlink: bool,
    create_mode: ExternalCreateMode,
) -> std::io::Result<std::os::fd::OwnedFd> {
    open_external_directory_0700_tracking(state, target, allow_leaf_symlink, create_mode, None)
}

#[cfg(unix)]
pub(crate) fn open_external_directory_0700_tracking(
    state: Option<&Path>,
    target: &Path,
    allow_leaf_symlink: bool,
    create_mode: ExternalCreateMode,
    created_dirs: Option<&mut CreatedDirectories>,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use nix::errno::Errno;
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::{Mode, fstat};

    let plan =
        resolve_external_directory_plan(state, target, allow_leaf_symlink, create_mode, None)?;
    let dir_flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut cur_fd = open(Path::new("/"), dir_flags, Mode::empty())?;
    for comp in plan.real_existing.components() {
        match comp {
            Component::RootDir => {}
            Component::Normal(seg) => {
                cur_fd = match openat(&cur_fd, Path::new(seg), dir_flags, Mode::empty()) {
                    Ok(fd) => fd,
                    Err(Errno::ELOOP) => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "external ancestor changed to symlink during open",
                        ));
                    }
                    Err(err) => return Err(err.into()),
                };
            }
            _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
        }
    }
    let opened_stat = fstat(&cur_fd)?;
    if (opened_stat.st_dev, opened_stat.st_ino) != plan.expected_id {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "target directory changed during open",
        ));
    }
    let mut cur_path = plan.real_existing;
    let mut local_tracker = CreatedDirectories::default();
    let has_outer_tracker = created_dirs.is_some();
    let tracker = created_dirs.unwrap_or(&mut local_tracker);
    let run = (|| -> std::io::Result<std::os::fd::OwnedFd> {
        let last_idx = plan.missing.len().saturating_sub(1);
        for (idx, part) in plan.missing.into_iter().rev().enumerate() {
            let name = Path::new(&part);
            let next_fd = create_or_open_child_dir_0700(
                &cur_fd,
                &cur_path,
                name,
                idx == last_idx,
                false,
                "target directory cannot traverse a newly placed symlink",
                tracker,
            )?;
            cur_path.push(name);
            cur_fd = next_fd;
        }
        Ok(cur_fd)
    })();
    if run.is_err() && !has_outer_tracker {
        local_tracker.rollback();
    }
    run
}

#[cfg(unix)]
pub(crate) fn ensure_directory_0700(state: &Path, target: &Path) -> std::io::Result<()> {
    if roots_in_state(target, state) {
        return create_contained_directory_0700(state, target);
    }
    open_external_directory_0700(Some(state), target, true, ExternalCreateMode::Recursive).map(drop)
}

/// Create `target` (mode `0700`) strictly inside `state` component-by-component using
/// `mkdirat` + `openat(O_DIRECTORY | O_NOFOLLOW)`, preventing any intermediate symlink
/// swap from creating or traversing a directory outside `state`.
#[cfg(unix)]
pub(crate) fn create_contained_directory_0700(state: &Path, target: &Path) -> std::io::Result<()> {
    open_contained_directory_0700(state, target).map(drop)
}

#[cfg(unix)]
pub(crate) fn open_contained_directory_0700(
    state: &Path,
    target: &Path,
) -> std::io::Result<std::os::fd::OwnedFd> {
    open_contained_directory_0700_tracking(state, target, None)
}

#[cfg(unix)]
pub(crate) fn open_contained_directory_0700_tracking(
    state: &Path,
    target: &Path,
    created_dirs: Option<&mut CreatedDirectories>,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use nix::errno::Errno;
    use nix::fcntl::{OFlag, open};
    use nix::sys::stat::Mode;

    DeclaredPath::materialize(target, Some(state))
        .map_err(|detail| std::io::Error::new(std::io::ErrorKind::InvalidInput, detail))?;
    let mut local_tracker = CreatedDirectories::default();
    let has_outer_tracker = created_dirs.is_some();
    let tracker = created_dirs.unwrap_or(&mut local_tracker);
    let run = (|| -> std::io::Result<std::os::fd::OwnedFd> {
        if !state.exists() {
            open_external_directory_0700_tracking(
                None,
                state,
                true,
                ExternalCreateMode::Recursive,
                Some(tracker),
            )
            .map(drop)?;
        }
        let real_state = real_path(state)?;
        let rel = target
            .strip_prefix(state)
            .or_else(|_| target.strip_prefix(&real_state))
            .map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the harness path must be inside the state directory",
                )
            })?;
        let mut components = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(name) => components.push(Path::new(name)),
                _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
            }
        }
        if components.is_empty() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the harness path must be inside the state directory and cannot be the directory itself",
            ));
        }

        let dir_flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        let mut dir = match open(&real_state, dir_flags, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::ELOOP) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "state directory cannot be a symlink",
                ));
            }
            Err(err) => return Err(err.into()),
        };
        let mut cur_path = real_state;
        let last_idx = components.len() - 1;
        for (idx, name) in components.into_iter().enumerate() {
            dir = create_or_open_child_dir_0700(
                &dir,
                &cur_path,
                name,
                idx == last_idx,
                true,
                "the harness path must be inside the state directory and cannot traverse a symlink",
                tracker,
            )?;
            cur_path.push(name);
        }
        Ok(dir)
    })();
    if run.is_err() && !has_outer_tracker {
        local_tracker.rollback();
    }
    run
}

#[cfg(unix)]
pub(crate) fn open_existing_contained_directory(
    state: &Path,
    target: &Path,
) -> std::io::Result<std::os::fd::OwnedFd> {
    use nix::errno::Errno;
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::Mode;
    use std::path::Component;

    DeclaredPath::materialize(target, Some(state))
        .map_err(|detail| std::io::Error::new(std::io::ErrorKind::InvalidInput, detail))?;
    let real_state = real_path(state)?;
    let rel = target
        .strip_prefix(state)
        .or_else(|_| target.strip_prefix(&real_state))
        .map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "the harness path must be inside the state directory",
            )
        })?;
    let mut components = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(name) => components.push(Path::new(name)),
            _ => return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput)),
        }
    }
    if components.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the harness path must be inside the state directory and cannot be the directory itself",
        ));
    }

    let dir_flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let mut dir = match open(&real_state, dir_flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::ELOOP) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "state directory cannot be a symlink",
            ));
        }
        Err(err) => return Err(err.into()),
    };
    for name in components {
        dir = match openat(&dir, name, dir_flags, Mode::empty()) {
            Ok(fd) => fd,
            Err(Errno::ELOOP | Errno::ENOTDIR) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "the harness path must be inside the state directory and cannot traverse a symlink",
                ));
            }
            Err(err) => return Err(err.into()),
        };
    }
    Ok(dir)
}

fn quoted(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        if matches!(character, '"' | '\\') {
            out.push('\\');
        }
        out.push(character);
    }
    out.push('"');
    out
}

pub(crate) fn allow_socket_connect(profile: &mut String, socket: &Path) {
    profile.push_str(&format!(
        "\n(allow network-outbound (literal {}))\n",
        quoted(socket)
    ));
}

fn regex_escaped(path: &Path) -> String {
    let mut out = String::new();
    for character in path.to_string_lossy().chars() {
        if "\\^$.|?*+()[]{}\"".contains(character) {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

fn subpath(path: &Path) -> String {
    format!("(subpath {})", quoted(path))
}

fn subpaths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| subpath(path))
        .collect::<Vec<_>>()
        .join(" ")
}

/// A file and its atomic-replacement side names: the path followed by `.`, `-` or `_`.
fn file_family(path: &Path) -> String {
    format!("(regex #\"^{}(\\..*|-.*|_.*)?$\")", regex_escaped(path))
}

fn places(places: &[BoundaryPlace<PathBuf>]) -> String {
    places
        .iter()
        .map(|place| match place {
            BoundaryPlace::Subtree(path) => subpath(path),
            BoundaryPlace::FileFamily(path) => file_family(path),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// One declared place and the shape the boundary draws for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum BoundaryPlace<P> {
    /// The place and every path under it.
    Subtree(P),
    /// The place and its side names, as [`file_family`] draws them.
    FileFamily(P),
}

impl<P> BoundaryPlace<P> {
    pub(crate) fn path(&self) -> &P {
        match self {
            Self::Subtree(path) | Self::FileFamily(path) => path,
        }
    }
    pub(crate) fn with<Q>(&self, path: Q) -> BoundaryPlace<Q> {
        match self {
            Self::Subtree(_) => BoundaryPlace::Subtree(path),
            Self::FileFamily(_) => BoundaryPlace::FileFamily(path),
        }
    }
}

impl BoundaryPlace<PathBuf> {
    /// The drawn range: `subpath` for a subtree, the side-name regex for a file family.
    pub(crate) fn holds(&self, path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt as _;
        match self {
            Self::Subtree(place) => path.starts_with(place),
            Self::FileFamily(file) => path
                .as_os_str()
                .as_bytes()
                .strip_prefix(file.as_os_str().as_bytes())
                .is_some_and(|rest| rest.first().is_none_or(|b| b"._-".contains(b))),
        }
    }
}

/// The shared home of one binding's pool, read for one boundary resolution.
pub(crate) struct SharedHome {
    pub(crate) home: PathBuf,
    /// Session places in the shared home.
    pub(crate) sessions: Vec<BoundaryPlace<DeclaredPath>>,
    /// Write-denied places in the selected home paired with the same names in the shared home.
    pub(crate) authored: Vec<(DeclaredPath, DeclaredPath)>,
}

/// Paths resolved from one binding's boundary materials.
#[derive(Debug)]
pub(crate) struct ResolvedBoundaryPaths {
    node: Option<PathBuf>,
    write: Vec<PathBuf>,
    reopen_write: Vec<BoundaryPlace<PathBuf>>,
    write_denied: Vec<PathBuf>,
    closed: Vec<PathBuf>,
    login: Vec<PathBuf>,
    closed_accounts: Vec<PathBuf>,
    shared_in_closed_accounts: Vec<BoundaryPlace<PathBuf>>,
    /// Authored places of a closed shared home that the selected home links to, and the
    /// shared home's entries it reaches them through.
    reopen_read: Vec<PathBuf>,
}

/// Pool admission and opening use the same user HOME, state and shared ownership.
pub(crate) fn resolve_boundary_paths(
    declared: &BoundaryDeclaration,
    secrets: &[DeclaredPath],
    closed_accounts: &[DeclaredPath],
    shared: Option<&SharedHome>,
    node: Option<&Path>,
    state: &Path,
    home: &Path,
) -> Result<
    ResolvedBoundaryPaths,
    (
        circular_protocol::rejection_code::RejectionReason,
        EffectFailure,
    ),
> {
    use circular_protocol::rejection_code::RejectionReason;
    let invalid = |error: std::io::Error| {
        (
            RejectionReason::InvalidAccountHome,
            EffectFailure::InterpreterFault(error.kind().into()),
        )
    };
    let conflict = |error: std::io::Error| {
        (
            RejectionReason::AccountSessionPathConflict,
            EffectFailure::InterpreterFault(error.kind().into()),
        )
    };
    let raw_state = state;
    let state = real_path(raw_state).map_err(invalid)?;
    let resolve_path = |path: &DeclaredPath| {
        checked_boundary_path_with_real_state(&path.resolve(home)?, raw_state, &state)
    };
    let resolve = |paths: &[DeclaredPath]| {
        paths
            .iter()
            .map(resolve_path)
            .collect::<std::io::Result<Vec<_>>>()
    };
    let secrets = secrets
        .iter()
        .map(|secret| secret.resolve(home).and_then(|path| real_path(&path)))
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(invalid)?;
    let closed_accounts = resolve(closed_accounts).map_err(invalid)?;
    let mut write = Vec::with_capacity(declared.write.len());
    let mut reopen_write = Vec::new();
    for declared_write in &declared.write {
        let authored = declared_write.resolve(home).map_err(invalid)?;
        let authored_in_state = authored.starts_with(raw_state) || authored.starts_with(&state);
        let resolved =
            checked_boundary_path_with_real_state(&authored, raw_state, &state).map_err(invalid)?;
        if authored_in_state && resolved != state && resolved.starts_with(&state) {
            reopen_write.push(BoundaryPlace::Subtree(resolved.clone()));
        }
        write.push(resolved);
    }
    let mut closed = secrets.clone();
    closed.extend(closed_accounts.iter().cloned());
    closed.push(state.clone());
    let mut paths = ResolvedBoundaryPaths {
        node: node.map(real_path).transpose().map_err(invalid)?,
        write,
        reopen_write,
        write_denied: resolve(&declared.write_denied).map_err(invalid)?,
        closed,
        login: resolve(&declared.login).map_err(invalid)?,
        closed_accounts,
        shared_in_closed_accounts: Vec::new(),
        reopen_read: Vec::new(),
    };
    if let Some(shared) = shared {
        let shared_home = real_path(&shared.home).map_err(conflict)?;
        let in_closed_account = |path: &Path| {
            paths
                .closed_accounts
                .iter()
                .any(|closed| path.starts_with(closed))
        };
        let places = shared
            .sessions
            .iter()
            .map(|place| resolve_path(place.path()).map(|path| place.with(path)))
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(conflict)?;
        for place in places {
            if !admits_shared(&place, &shared_home, &paths.closed, &secrets, &state) {
                return Err(conflict(std::io::ErrorKind::InvalidInput.into()));
            }
            if in_closed_account(place.path()) {
                paths.shared_in_closed_accounts.push(place.clone());
            }
            paths.reopen_write.push(place);
        }
        if in_closed_account(&shared_home) {
            for (selected, same) in &shared.authored {
                let real = resolve_path(selected).map_err(conflict)?;
                if real != resolve_path(same).map_err(conflict)? {
                    continue;
                }
                let entry = entry_path(&same.resolve(home).map_err(conflict)?).map_err(conflict)?;
                for path in [real, entry] {
                    if !in_closed_account(&path) || paths.reopen_read.contains(&path) {
                        continue;
                    }
                    let place = BoundaryPlace::Subtree(path);
                    if !admits_shared(&place, &shared_home, &paths.closed, &secrets, &state) {
                        return Err(conflict(std::io::ErrorKind::InvalidInput.into()));
                    }
                    paths.reopen_read.push(place.path().clone());
                }
            }
        }
    }
    Ok(paths)
}

/// The entry itself, without following a final link: its parent's real path and its name.
fn entry_path(path: &Path) -> std::io::Result<PathBuf> {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => Ok(real_path(parent)?.join(name)),
        _ => Err(std::io::ErrorKind::InvalidInput.into()),
    }
}

/// A place reopened from a closed account must be a strict child of the real shared
/// home and hold no closed place. Inside a closed place it stays only when the shared
/// home is too, and inside a secret path only as a strict child of the state inside it.
fn admits_shared(
    place: &BoundaryPlace<PathBuf>,
    shared_home: &Path,
    closed: &[PathBuf],
    secrets: &[PathBuf],
    state: &Path,
) -> bool {
    let path = place.path();
    !(path == shared_home
        || !path.starts_with(shared_home)
        || closed.iter().any(|closed| {
            place.holds(closed) || (path.starts_with(closed) && !shared_home.starts_with(closed))
        })
        || secrets.iter().any(|secret| {
            path.starts_with(secret)
                && (!state.starts_with(secret) || path == state || !path.starts_with(state))
        }))
}

impl ResolvedBoundaryPaths {
    /// A selected session's required paths must survive the final account denial.
    /// Binding passes the real paths it already resolved. A program whose real path
    /// could not be resolved is left to the executable check.
    pub(crate) fn admits_account(&self, home: &Path, program: Option<&Path>) -> bool {
        let in_account = |path: &Path| {
            self.closed_accounts
                .iter()
                .any(|root| path.starts_with(root))
        };
        let home_closed = self.closed.iter().any(|root| home.starts_with(root))
            && !self.write.iter().any(|write| {
                self.reopen_write
                    .contains(&BoundaryPlace::Subtree(write.clone()))
                    && home.starts_with(write)
            });
        !home_closed
            && !self
                .write
                .iter()
                .chain(&self.login)
                .any(|path| in_account(path))
            && !program.is_some_and(in_account)
    }

    /// Opening checks the freshly resolved node before any file inside it is changed.
    pub(crate) fn draw(self, node: &Path, node_root: &Path) -> Result<TurnBoundary, EffectFailure> {
        let invalid = |error: std::io::Error| EffectFailure::InterpreterFault(error.kind().into());
        let node = real_path(node).map_err(invalid)?;
        let root = real_path(node_root).map_err(invalid)?;
        if node == root || !node.starts_with(&root) {
            return Err(invalid(std::io::ErrorKind::InvalidInput.into()));
        }
        self.draw_at(node)
    }

    /// A folder that is no pipeline node — a login check's request folder — keeps only the
    /// check that it overlaps no closed account.
    pub(crate) fn draw_detached(self, folder: &Path) -> Result<TurnBoundary, EffectFailure> {
        let node = real_path(folder)
            .map_err(|error| EffectFailure::InterpreterFault(error.kind().into()))?;
        self.draw_at(node)
    }

    fn draw_at(self, node: PathBuf) -> Result<TurnBoundary, EffectFailure> {
        if self
            .closed_accounts
            .iter()
            .any(|home| node.starts_with(home) || home.starts_with(&node))
        {
            return Err(EffectFailure::InterpreterFault(InterpreterFault::from(
                std::io::ErrorKind::InvalidInput,
            )));
        }
        Ok(TurnBoundary {
            loopback: None,
            pseudo_terminals: false,
            hook_socket: None,
            node,
            work: None,
            paths: self,
            closed_in_node: Vec::new(),
            reopen_read_files: Vec::new(),
            protected_files: Vec::new(),
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Loopback {
    Listen,
    OwnPort,
}

#[derive(Debug)]
enum OpenLoopback {
    Listen,
    Port(u16),
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct VersionProbeFileIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
    modified: Option<std::time::SystemTime>,
    len: u64,
}

impl VersionProbeFileIdentity {
    fn of(metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        Self {
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(unix)]
            ctime: metadata.ctime(),
            #[cfg(unix)]
            ctime_nsec: metadata.ctime_nsec(),
            modified: metadata.modified().ok(),
            len: metadata.len(),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct VersionProbeDirIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl VersionProbeDirIdentity {
    fn of(metadata: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;
        #[cfg(not(unix))]
        let _ = metadata;
        Self {
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            ino: metadata.ino(),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct VersionProbeCacheKey {
    program: PathBuf,
    program_entry: Option<PathBuf>,
    real_program: PathBuf,
    args: Vec<String>,
    path: std::ffi::OsString,
    state: PathBuf,
    state_entry: Option<PathBuf>,
    real_state: PathBuf,
    home: Option<PathBuf>,
    real_home: Option<PathBuf>,
    secret_places: Vec<PathBuf>,
    entry_identity: VersionProbeFileIdentity,
    file_identity: VersionProbeFileIdentity,
    ancestor_identities: Vec<(PathBuf, VersionProbeDirIdentity)>,
}

#[derive(Clone, Debug)]
pub(crate) struct VersionProbeContext {
    program: PathBuf,
    program_entry: Option<PathBuf>,
    real_program: PathBuf,
    state: PathBuf,
    state_entry: Option<PathBuf>,
    real_state: PathBuf,
    home: Option<PathBuf>,
    real_home: Option<PathBuf>,
    secret_places: Vec<PathBuf>,
    entry_identity: VersionProbeFileIdentity,
    file_identity: VersionProbeFileIdentity,
    ancestor_identities: Vec<(PathBuf, VersionProbeDirIdentity)>,
}

fn is_exact_utf8_path(path: &Path) -> bool {
    path.to_str().is_some_and(|text| !text.contains('\0'))
}

#[cfg(target_os = "macos")]
fn resolve_version_probe_secrets(effective_home: &Path, real_home: &Path) -> Option<Vec<PathBuf>> {
    let mut bases = Vec::new();
    let mut push_base = |dir: PathBuf| -> Option<()> {
        if !dir.is_absolute() || !is_exact_utf8_path(&dir) {
            return None;
        }
        if !bases.contains(&dir) {
            bases.push(dir);
        }
        Some(())
    };
    push_base(effective_home.to_path_buf())?;
    push_base(real_home.to_path_buf())?;

    let mut secret_places = Vec::new();
    let mut push_secret = |place: PathBuf| -> Option<()> {
        if !is_exact_utf8_path(&place) {
            return None;
        }
        if !secret_places.contains(&place) {
            secret_places.push(place);
        }
        Some(())
    };
    for secret in crate::harness_adapter::host_secrets() {
        for base in &bases {
            let lexical = secret.resolve(base).ok()?;
            push_secret(real_path(&lexical).ok()?)?;
            push_secret(entry_path(&lexical).ok()?)?;
            push_secret(lexical)?;
        }
    }
    Some(secret_places)
}

impl VersionProbeContext {
    pub(crate) fn resolve(program: &Path, state: &Path, home: &Path) -> Option<Self> {
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (program, state, home);
            return None;
        }
        #[cfg(target_os = "macos")]
        {
            if !program.is_absolute()
                || !state.is_absolute()
                || !home.is_absolute()
                || !is_exact_utf8_path(program)
                || !is_exact_utf8_path(state)
                || !is_exact_utf8_path(home)
            {
                return None;
            }
            let effective_home = Some(home.to_path_buf());
            let real_home = {
                let resolved = real_path(home).ok()?;
                if !is_exact_utf8_path(&resolved) {
                    return None;
                }
                Some(resolved)
            };
            let state_entry = match entry_path(state).ok() {
                Some(entry) => {
                    if !is_exact_utf8_path(&entry) {
                        return None;
                    }
                    Some(entry)
                }
                None => None,
            };
            let real_state = real_path(state).ok()?;
            let entry_path_val = entry_path(program).ok()?;
            if !is_exact_utf8_path(&entry_path_val) {
                return None;
            }
            let entry_metadata = std::fs::symlink_metadata(&entry_path_val).ok()?;
            let program_entry = Some(entry_path_val);
            let real_program = real_path(program).ok()?;
            if !is_exact_utf8_path(&real_state) || !is_exact_utf8_path(&real_program) {
                return None;
            }
            let metadata = std::fs::symlink_metadata(&real_program).ok()?;
            if !crate::cli_agent::metadata_is_executable(&metadata) {
                return None;
            }
            let mut ancestor_identities = Vec::new();
            for anc in real_program.ancestors().skip(1) {
                let anc_meta = std::fs::symlink_metadata(anc).ok()?;
                if !anc_meta.is_dir() {
                    return None;
                }
                ancestor_identities
                    .push((anc.to_path_buf(), VersionProbeDirIdentity::of(&anc_meta)));
            }
            let secret_places =
                resolve_version_probe_secrets(effective_home.as_deref()?, real_home.as_deref()?)?;
            Some(Self {
                program: program.to_path_buf(),
                program_entry,
                real_program,
                state: state.to_path_buf(),
                state_entry,
                real_state,
                home: effective_home,
                real_home,
                secret_places,
                entry_identity: VersionProbeFileIdentity::of(&entry_metadata),
                file_identity: VersionProbeFileIdentity::of(&metadata),
                ancestor_identities,
            })
        }
    }

    pub(crate) fn real_program(&self) -> &Path {
        &self.real_program
    }

    pub(crate) fn real_home(&self) -> Option<&Path> {
        self.real_home.as_deref()
    }

    fn launch_program(&self) -> Option<&Path> {
        let entry = self.program_entry.as_deref()?;
        if self
            .secret_places
            .iter()
            .any(|secret| self.real_program.starts_with(secret))
        {
            return None;
        }
        let in_state = |candidate: &Path| {
            candidate.starts_with(&self.real_state)
                || candidate.starts_with(&self.state)
                || self
                    .state_entry
                    .as_deref()
                    .is_some_and(|se| candidate.starts_with(se))
        };
        if (in_state(&self.program) || in_state(entry) || in_state(&self.real_program))
            && (entry != self.real_program || self.real_program == self.real_state)
        {
            return None;
        }
        Some(&self.real_program)
    }

    pub(crate) fn cache_key(
        &self,
        args: &[String],
        path: &std::ffi::OsStr,
    ) -> VersionProbeCacheKey {
        VersionProbeCacheKey {
            program: self.program.clone(),
            program_entry: self.program_entry.clone(),
            real_program: self.real_program.clone(),
            args: args.to_vec(),
            path: path.to_os_string(),
            state: self.state.clone(),
            state_entry: self.state_entry.clone(),
            real_state: self.real_state.clone(),
            home: self.home.clone(),
            real_home: self.real_home.clone(),
            secret_places: self.secret_places.clone(),
            entry_identity: self.entry_identity.clone(),
            file_identity: self.file_identity.clone(),
            ancestor_identities: self.ancestor_identities.clone(),
        }
    }

    pub(crate) fn still_matches(&self) -> bool {
        let Some(entry) = self.program_entry.as_deref() else {
            return false;
        };
        if entry_path(&self.program).ok().as_deref() != Some(entry) {
            return false;
        }
        let entry_matches = std::fs::symlink_metadata(entry)
            .ok()
            .is_some_and(|meta| VersionProbeFileIdentity::of(&meta) == self.entry_identity);
        if !entry_matches {
            return false;
        }
        if real_path(&self.program).ok().as_ref() != Some(&self.real_program) {
            return false;
        }
        if entry_path(&self.state).ok() != self.state_entry {
            return false;
        }
        if real_path(&self.state).ok().as_ref() != Some(&self.real_state) {
            return false;
        }
        let home_matches = match (&self.home, &self.real_home) {
            (Some(home), Some(real_home)) => real_path(home).ok().as_ref() == Some(real_home),
            (None, None) => true,
            _ => false,
        };
        if !home_matches {
            return false;
        }
        let file_matches = std::fs::symlink_metadata(&self.real_program)
            .ok()
            .is_some_and(|metadata| {
                crate::cli_agent::metadata_is_executable(&metadata)
                    && VersionProbeFileIdentity::of(&metadata) == self.file_identity
            });
        if !file_matches {
            return false;
        }
        for (anc, expected_id) in &self.ancestor_identities {
            let anc_matches = std::fs::symlink_metadata(anc).ok().is_some_and(|meta| {
                meta.is_dir() && &VersionProbeDirIdentity::of(&meta) == expected_id
            });
            if !anc_matches {
                return false;
            }
        }
        #[cfg(target_os = "macos")]
        {
            let (Some(effective_home), Some(real_home)) =
                (self.home.as_deref(), self.real_home.as_deref())
            else {
                return false;
            };
            if resolve_version_probe_secrets(effective_home, real_home).as_ref()
                != Some(&self.secret_places)
            {
                return false;
            }
        }
        true
    }
}
#[derive(Debug)]
pub(crate) struct TurnBoundary {
    loopback: Option<OpenLoopback>,
    pub(crate) pseudo_terminals: bool,
    hook_socket: Option<PathBuf>,
    node: PathBuf,
    /// The agent's declared working folder: one more writable subtree.
    work: Option<PathBuf>,
    paths: ResolvedBoundaryPaths,
    closed_in_node: Vec<PathBuf>,
    reopen_read_files: Vec<PathBuf>,
    protected_files: Vec<PathBuf>,
}

impl TurnBoundary {
    /// The unpooled path keeps one resolution and failure order, including node
    /// resolution before write_denied and login. Pool openings attach their own result.
    pub(crate) fn draw(
        declared: &BoundaryDeclaration,
        secrets: &[DeclaredPath],
        node: &Path,
        state: &Path,
        home: &Path,
    ) -> Result<Self, EffectFailure> {
        let mut paths =
            resolve_boundary_paths(declared, secrets, &[], None, Some(node), state, home)
                .map_err(|(_, failure)| failure)?;
        Ok(Self {
            loopback: None,
            pseudo_terminals: false,
            hook_socket: None,
            node: paths.node.take().expect("draw supplied the node"),
            work: None,
            paths,
            closed_in_node: Vec::new(),
            reopen_read_files: Vec::new(),
            protected_files: Vec::new(),
        })
    }

    pub(crate) fn for_version_probe<'a>(
        ctx: &'a VersionProbeContext,
        work: &Path,
    ) -> Result<(Self, &'a Path), EffectFailure> {
        let invalid = |error: std::io::Error| EffectFailure::InterpreterFault(error.kind().into());
        if !work.is_absolute() || !is_exact_utf8_path(work) {
            return Err(invalid(std::io::ErrorKind::InvalidInput.into()));
        }
        let real_work = real_path(work).map_err(invalid)?;
        if !is_exact_utf8_path(&real_work) {
            return Err(invalid(std::io::ErrorKind::InvalidInput.into()));
        }
        let mut closed = ctx.secret_places.clone();
        for state_place in [
            Some(ctx.real_state.clone()),
            ctx.state_entry.clone(),
            Some(ctx.state.clone()),
        ]
        .into_iter()
        .flatten()
        {
            if !closed.contains(&state_place) {
                closed.push(state_place);
            }
        }
        if closed
            .iter()
            .any(|place| real_work.starts_with(place) || place.starts_with(&real_work))
        {
            return Err(invalid(std::io::ErrorKind::InvalidInput.into()));
        }
        let launch = ctx.launch_program().ok_or(EffectFailure::ParameterDenied {
            capability: Capability::AgentHarness,
        })?;
        let mut reopen_read_files = Vec::new();
        if ctx.real_program != ctx.real_state && ctx.real_program.starts_with(&ctx.real_state) {
            reopen_read_files.push(ctx.real_program.clone());
        }
        Ok((
            Self {
                loopback: None,
                pseudo_terminals: false,
                hook_socket: None,
                node: real_work,
                work: None,
                paths: ResolvedBoundaryPaths {
                    node: None,
                    write: Vec::new(),
                    reopen_write: Vec::new(),
                    write_denied: Vec::new(),
                    closed,
                    login: Vec::new(),
                    closed_accounts: Vec::new(),
                    shared_in_closed_accounts: Vec::new(),
                    reopen_read: Vec::new(),
                },
                closed_in_node: Vec::new(),
                reopen_read_files,
                protected_files: Vec::new(),
            },
            launch,
        ))
    }

    pub(crate) fn for_spawn(
        workspace: &Path,
        write: &circular_runtime::FsWriteGrant,
        state: &Path,
        home: &Path,
    ) -> Result<Self, EffectFailure> {
        let mut boundary = Self::draw(
            &BoundaryDeclaration::EMPTY,
            crate::harness_adapter::host_secrets(),
            workspace,
            state,
            home,
        )?;
        boundary.paths.write = write
            .parameters()
            .iter()
            .map(|scope| {
                real_path(scope.root().as_path())
                    .map_err(|e| EffectFailure::InterpreterFault(e.kind().into()))
            })
            .collect::<Result<_, _>>()?;
        boundary.closed_in_node = boundary
            .paths
            .closed
            .iter()
            .filter(|path| path.starts_with(&boundary.node))
            .cloned()
            .collect();
        boundary.closed_in_node.push(
            real_path(&crate::cli_agent::node_folders(workspace))
                .map_err(|e| EffectFailure::InterpreterFault(e.kind().into()))?,
        );
        Ok(boundary)
    }

    pub(crate) fn open_loopback(
        &mut self,
        declared: Option<Loopback>,
    ) -> Result<(), EffectFailure> {
        self.loopback = match declared {
            None => None,
            Some(Loopback::Listen) => Some(OpenLoopback::Listen),
            Some(Loopback::OwnPort) => {
                let address = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
                    .and_then(|listener| listener.local_addr())
                    .map_err(|error| EffectFailure::InterpreterFault(error.kind().into()))?;
                Some(OpenLoopback::Port(address.port()))
            }
        };
        Ok(())
    }

    pub(crate) fn own_port(&self) -> Option<u16> {
        match self.loopback {
            Some(OpenLoopback::Port(port)) => Some(port),
            _ => None,
        }
    }

    pub(crate) fn profile(&self, window_port: u16) -> String {
        self.render_profile(Some(window_port))
    }

    pub(crate) fn offline_profile(&self) -> String {
        self.render_profile(None)
    }

    fn render_profile(&self, window_port: Option<u16>) -> String {
        let mut rules = vec!["(version 1)".to_owned(), "(allow default)".to_owned()];
        rules.push("(deny network*)".to_owned());
        if let Some(window_port) = window_port {
            rules.push(format!(
                "(allow network-outbound (remote ip \"localhost:{window_port}\"))"
            ));
        }
        if let Some(loopback) = &self.loopback {
            let port = match loopback {
                OpenLoopback::Listen => "*".to_owned(),
                OpenLoopback::Port(port) => {
                    rules.push(format!(
                        r#"(allow network-outbound (remote ip "localhost:{port}"))"#
                    ));
                    port.to_string()
                }
            };
            for operation in ["network-bind", "network-inbound"] {
                rules.push(format!(
                    r#"(allow {operation} (local ip "localhost:{port}"))"#
                ));
            }
        }
        let ptmx = if self.pseudo_terminals {
            r#" (literal "/dev/ptmx")"#
        } else {
            ""
        };
        rules.push("(deny file-write*)".to_owned());
        if window_port.is_some() {
            rules.push(format!(
                "(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\") \
                 (regex #\"^/dev/tty\") (regex #\"^/dev/fd/\"){ptmx})"
            ));
        } else {
            rules.push(
                "(allow file-write* (literal \"/dev/null\") (literal \"/dev/zero\"))".to_owned(),
            );
        }
        let mut writable = vec![self.node.clone()];
        writable.extend(self.work.iter().cloned());
        writable.extend(self.paths.write.iter().cloned());
        rules.push(format!("(allow file-write* {})", subpaths(&writable)));
        if self.paths.reopen_write.is_empty() && !self.paths.write_denied.is_empty() {
            rules.push(format!(
                "(deny file-write* {})",
                subpaths(&self.paths.write_denied)
            ));
        }
        rules.push(format!(
            "(deny file-read* file-write* {})",
            subpaths(&self.paths.closed)
        ));
        rules.push(format!(
            "(allow file-read* file-write* {})",
            subpaths(std::slice::from_ref(&self.node))
        ));
        if !self.paths.reopen_write.is_empty() {
            rules.push(format!(
                "(allow file-read* file-write* {})",
                places(&self.paths.reopen_write)
            ));
            if !self.paths.write_denied.is_empty() {
                rules.push(format!(
                    "(deny file-write* {})",
                    subpaths(&self.paths.write_denied)
                ));
            }
        }
        for login in &self.paths.login {
            rules.push(format!(
                "(allow file-read* file-write* {})",
                file_family(login)
            ));
        }
        if !self.closed_in_node.is_empty() {
            rules.push(format!(
                "(deny file-read* file-write* {})",
                subpaths(&self.closed_in_node)
            ));
        }
        if !self.paths.closed_accounts.is_empty() {
            rules.push(format!(
                "(deny file-read* file-write* {})",
                subpaths(&self.paths.closed_accounts)
            ));
        }
        if !self.paths.shared_in_closed_accounts.is_empty() {
            rules.push(format!(
                "(allow file-read* file-write* {})",
                places(&self.paths.shared_in_closed_accounts)
            ));
            let mut denied = Vec::new();
            for shared in &self.paths.shared_in_closed_accounts {
                for write_denied in &self.paths.write_denied {
                    if shared.holds(write_denied) {
                        denied.push(BoundaryPlace::Subtree(write_denied.clone()));
                    } else if shared.path().starts_with(write_denied) {
                        denied.push(shared.clone());
                    }
                }
            }
            if !denied.is_empty() {
                rules.push(format!("(deny file-write* {})", places(&denied)));
            }
        }
        if !self.paths.reopen_read.is_empty() {
            rules.push(format!(
                "(allow file-read* {})",
                subpaths(&self.paths.reopen_read)
            ));
        }
        if !self.reopen_read_files.is_empty() {
            let literals = self
                .reopen_read_files
                .iter()
                .map(|path| format!("(literal {})", quoted(path)))
                .collect::<Vec<_>>()
                .join(" ");
            rules.push(format!("(allow file-read* {literals})"));
        }
        let mut ancestors = std::iter::once(&self.node)
            .chain(self.paths.reopen_write.iter().map(BoundaryPlace::path))
            .chain(&self.paths.reopen_read)
            .chain(&self.reopen_read_files)
            .chain(self.paths.login.iter())
            .flat_map(|path| path.ancestors().skip(1))
            .filter(|ancestor| {
                self.paths
                    .closed
                    .iter()
                    .any(|closed| ancestor.starts_with(closed))
            })
            .collect::<Vec<_>>();
        ancestors.sort();
        ancestors.dedup();
        if !ancestors.is_empty() {
            let literals = ancestors
                .iter()
                .map(|path| format!("(literal {})", quoted(path)))
                .collect::<Vec<_>>()
                .join(" ");
            rules.push(format!("(allow file-read-metadata {literals})"));
        }
        rules.push(format!(
            "(deny network-outbound {})",
            subpaths(&self.paths.closed)
        ));
        if let Some(socket) = &self.hook_socket {
            rules.push(format!(
                "(allow network-outbound (literal {}))",
                quoted(socket)
            ));
            if let Some(folder) = socket.parent() {
                rules.push(format!("(allow file-write* {})", subpath(folder)));
                rules.push(format!("(deny file-write* (literal {}))", quoted(socket)));
                rules.push(format!(
                    "(allow network-bind (local unix-socket {}))",
                    subpath(folder)
                ));
                rules.push(format!("(allow network-outbound {})", subpath(folder)));
            }
        }
        for file in &self.protected_files {
            let path = self.node.join(file);
            rules.push(format!("(deny file-write* (literal {}))", quoted(&path)));
            for dir in path
                .ancestors()
                .skip(1)
                .take_while(|dir| dir.starts_with(&self.node))
            {
                rules.push(format!(
                    "(deny file-write-unlink (literal {}))",
                    quoted(dir)
                ));
            }
        }
        rules.join("\n")
    }

    pub(crate) fn protect_node_files(&mut self, files: Vec<PathBuf>) {
        self.protected_files = files;
    }
    pub(crate) fn hook_socket(&mut self, path: Option<PathBuf>) {
        self.hook_socket = path;
    }

    /// The folder holding this effect's hook socket, when it has one.
    pub(crate) fn socket_folder(&self) -> Option<&Path> {
        self.hook_socket.as_deref().and_then(Path::parent)
    }

    /// Check the canonical cwd against the runtime tree and every area owned by
    /// this boundary, including ancestors which would contain a protected place.
    pub(crate) fn allows_working_folder(
        &self,
        work: &Path,
        workspace: &Path,
    ) -> std::io::Result<bool> {
        let runtime = workspace.parent().map(real_path).transpose()?;
        let paths = &self.paths;
        let mut named = runtime
            .iter()
            .chain(std::iter::once(&self.node))
            .chain(&paths.write)
            .chain(&paths.write_denied)
            .chain(&paths.closed)
            .chain(&paths.login)
            .chain(&paths.closed_accounts)
            .chain(paths.reopen_write.iter().map(BoundaryPlace::path))
            .chain(
                paths
                    .shared_in_closed_accounts
                    .iter()
                    .map(BoundaryPlace::path),
            )
            .chain(&paths.reopen_read)
            .chain(&self.reopen_read_files);
        Ok(!named.any(|place| work.starts_with(place) || place.starts_with(work)))
    }

    pub(crate) fn open_working_folder(&mut self, work: PathBuf) {
        self.work = Some(work);
    }
}

pub(crate) fn bounded_command(
    program: &Path,
    args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>,
    profile: impl FnOnce() -> Result<String, EffectFailure>,
    capability: Capability,
) -> Result<std::process::Command, (EffectFailure, String)> {
    #[cfg(target_os = "macos")]
    {
        let _ = capability;
        let profile = profile().map_err(|failure| {
            (
                failure,
                "could not set up the child process boundary".to_owned(),
            )
        })?;
        let mut command = std::process::Command::new("/usr/bin/sandbox-exec");
        command.arg("-p").arg(profile).arg(program).args(args);
        Ok(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (program, args, profile);
        Err((
            EffectFailure::ParameterDenied { capability },
            "this platform draws no OS boundary for child processes".to_owned(),
        ))
    }
}

pub(crate) fn no_home(capability: Capability) -> (EffectFailure, String) {
    (
        EffectFailure::ParameterDenied { capability },
        "cannot set up the child process boundary because HOME is not set".to_owned(),
    )
}

#[derive(Default)]
struct WindowState {
    closed: bool,
    streams: Vec<(u64, TcpStream)>,
    next: u64,
    deciding: usize,
    denied: Vec<EgressDenial>,
}

struct WindowShared {
    allowed: Vec<EgressEntry>,
    state: Mutex<WindowState>,
    decided: Condvar,
}

struct Deciding(Arc<WindowShared>);

impl Drop for Deciding {
    fn drop(&mut self) {
        self.0.decided();
    }
}

impl WindowShared {
    fn state(&self) -> MutexGuard<'_, WindowState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deny(&self, at: String) {
        let mut state = self.state();
        match state.denied.iter_mut().find(|denial| denial.at == at) {
            Some(denial) => denial.count += 1,
            None => state.denied.push(EgressDenial { at, count: 1 }),
        }
    }

    fn decided(&self) {
        let mut state = self.state();
        state.deciding -= 1;
        self.decided.notify_all();
    }

    fn deciding(self: &Arc<Self>) -> Option<Deciding> {
        let mut state = self.state();
        if state.closed {
            return None;
        }
        state.deciding += 1;
        Some(Deciding(Arc::clone(self)))
    }

    fn register(
        self: &Arc<Self>,
        state: &mut WindowState,
        stream: &TcpStream,
    ) -> Option<(u64, Deciding)> {
        let clone = stream.try_clone().ok().filter(|_| !state.closed);
        let Some(clone) = clone else {
            let _ = stream.shutdown(Shutdown::Both);
            return None;
        };
        let id = state.next;
        state.next += 1;
        state.streams.push((id, clone));
        state.deciding += 1;
        Some((id, Deciding(Arc::clone(self))))
    }

    fn forget(&self, ids: &[u64]) {
        let mut state = self.state();
        state.streams.retain(|(id, stream)| {
            let done = ids.contains(id);
            if done {
                let _ = stream.shutdown(Shutdown::Both);
            }
            !done
        });
    }
}

pub(crate) struct EgressWindow {
    port: u16,
    shared: Arc<WindowShared>,
    acceptor: Option<JoinHandle<()>>,
}

const HEAD_LIMIT_BYTES: usize = 16 * 1024;

const BAD_GATEWAY: &[u8] =
    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

const BAD_REQUEST: &[u8] =
    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

fn finish_response(client: &mut TcpStream, response: &[u8]) {
    if client.set_nonblocking(true).is_err()
        || !matches!(client.write(response), Ok(written) if written == response.len())
    {
        let _ = client.shutdown(Shutdown::Both);
    }
}

impl EgressWindow {
    pub(crate) fn open(allowed: &[EgressEntry]) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(WindowShared {
            allowed: allowed.to_vec(),
            state: Mutex::new(WindowState::default()),
            decided: Condvar::new(),
        });
        let acceptor = {
            let shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("harness-egress-window".to_owned())
                .spawn(move || accept(&listener, &shared))?
        };
        Ok(Self {
            port,
            shared,
            acceptor: Some(acceptor),
        })
    }

    #[must_use]
    pub(crate) const fn port(&self) -> u16 {
        self.port
    }

    pub(crate) fn close(&mut self) -> Vec<EgressDenial> {
        let Some(acceptor) = self.acceptor.take() else {
            return Vec::new();
        };
        {
            let mut state = self.shared.state();
            state.closed = true;
            for (_, stream) in state.streams.drain(..) {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        let _ = acceptor.join();
        let mut state = self.shared.state();
        while state.deciding > 0 {
            state = self
                .shared
                .decided
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        std::mem::take(&mut state.denied)
    }
}

impl Drop for EgressWindow {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

fn accept(listener: &TcpListener, shared: &Arc<WindowShared>) {
    for incoming in listener.incoming() {
        let Ok(stream) = incoming else {
            continue;
        };
        let (id, deciding) = {
            let mut state = shared.state();
            if state.closed {
                return;
            }
            let Some(registered) = shared.register(&mut state, &stream) else {
                continue;
            };
            registered
        };
        let handler = Arc::clone(shared);
        if std::thread::Builder::new()
            .name("harness-egress-connection".to_owned())
            .spawn(move || {
                serve(stream, &handler, deciding);
                handler.forget(&[id]);
            })
            .is_err()
        {
            shared.forget(&[id]);
        }
    }
}

struct Request {
    connect: bool,
    host: String,
    port: u16,
    origin: Vec<u8>,
    authority: Vec<u8>,
    at: String,
}

enum Head {
    Read(Vec<u8>, usize),
    Oversized(Vec<u8>),
    Gone(Vec<u8>),
}

fn read_head<R: std::io::Read>(stream: &mut R, mut buffer: Vec<u8>) -> Head {
    let mut chunk = [0_u8; 4096];
    loop {
        let framed = &buffer[..buffer.len().min(HEAD_LIMIT_BYTES)];
        if let Some(end) = framed.windows(4).position(|window| window == b"\r\n\r\n") {
            return Head::Read(buffer, end + 4);
        }
        if buffer.len() >= HEAD_LIMIT_BYTES {
            return Head::Oversized(buffer);
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return Head::Gone(buffer),
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
    }
}

fn first_line(head: &[u8]) -> &[u8] {
    head.split(|byte| *byte == b'\n')
        .next()
        .unwrap_or_default()
        .trim_ascii_end()
}

fn parse_request(head: &[u8]) -> Result<Request, String> {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let line = first_line(head);
    let mut parts = line.split(|byte| *byte == b' ');
    let (Some(method), Some(target)) = (parts.next(), parts.next()) else {
        return Err(text(line));
    };
    let authority_port = |authority: &[u8], default: u16| -> Option<(String, u16)> {
        let authority = text(authority);
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (host.to_owned(), port.parse().ok()?),
            None => (authority, default),
        };
        (!host.is_empty()).then_some((host, port))
    };
    if method.eq_ignore_ascii_case(b"CONNECT") {
        let (host, port) = authority_port(target, 443).ok_or_else(|| text(target))?;
        return Ok(Request {
            connect: true,
            origin: Vec::new(),
            authority: Vec::new(),
            at: format!("{host}:{port}"),
            host,
            port,
        });
    }
    let Some(rest) = target.strip_prefix(b"http://") else {
        return Err(text(target));
    };
    let split = rest
        .iter()
        .position(|byte| matches!(byte, b'/' | b'?'))
        .unwrap_or(rest.len());
    let (authority, path) = rest.split_at(split);
    let (host, port) = authority_port(authority, 80).ok_or_else(|| text(target))?;
    Ok(Request {
        connect: false,
        origin: if path.starts_with(b"/") {
            path.to_vec()
        } else {
            [&b"/"[..], path].concat()
        },
        authority: authority.to_vec(),
        at: format!("{host}:{port}"),
        host,
        port,
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Body {
    None,
    Length(u64),
    Chunked,
    Close,
}

struct Framing {
    body: Body,
    length: Option<u64>,
    http11: bool,
    close: bool,
}

fn malformed() -> std::io::Error {
    std::io::Error::from(std::io::ErrorKind::InvalidData)
}

fn token_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn ows(input: &mut &[u8]) {
    let end = input
        .iter()
        .position(|byte| !matches!(byte, b' ' | b'\t'))
        .unwrap_or(input.len());
    *input = &input[end..];
}

fn token<'a>(input: &mut &'a [u8]) -> std::io::Result<&'a [u8]> {
    let end = input
        .iter()
        .position(|byte| !token_byte(*byte))
        .unwrap_or(input.len());
    if end == 0 {
        return Err(malformed());
    }
    let name = &input[..end];
    *input = &input[end..];
    Ok(name)
}

fn parameter_value(input: &mut &[u8]) -> std::io::Result<()> {
    if !input.starts_with(b"\"") {
        token(input)?;
        return Ok(());
    }
    *input = &input[1..];
    while let Some((&byte, rest)) = input.split_first() {
        *input = rest;
        match byte {
            b'"' => return Ok(()),
            b'\\' => {
                let Some((&escaped, rest)) = input.split_first() else {
                    return Err(malformed());
                };
                if !matches!(escaped, b'\t' | b' '..=b'~' | 0x80..=0xff) {
                    return Err(malformed());
                }
                *input = rest;
            }
            b'\t' | b' ' | b'!' | b'#'..=b'[' | b']'..=b'~' | 0x80..=0xff => {}
            _ => return Err(malformed()),
        }
    }
    Err(malformed())
}

fn parameters(input: &mut &[u8], value_required: bool) -> std::io::Result<()> {
    loop {
        ows(input);
        if !input.starts_with(b";") {
            return Ok(());
        }
        *input = &input[1..];
        ows(input);
        token(input)?;
        ows(input);
        if input.starts_with(b"=") {
            *input = &input[1..];
            ows(input);
            parameter_value(input)?;
        } else if value_required {
            return Err(malformed());
        }
    }
}

fn transfer_codings(mut input: &[u8]) -> std::io::Result<Vec<&[u8]>> {
    let mut codings = Vec::new();
    loop {
        ows(&mut input);
        codings.push(token(&mut input)?);
        parameters(&mut input, true)?;
        if input.is_empty() {
            return Ok(codings);
        }
        if !input.starts_with(b",") {
            return Err(malformed());
        }
        input = &input[1..];
    }
}

fn fields(head: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    head.split(|byte| *byte == b'\n')
        .skip(1)
        .filter_map(|line| {
            let at = line.iter().position(|byte| *byte == b':')?;
            Some((line[..at].trim_ascii(), line[at + 1..].trim_ascii()))
        })
}

fn framing(head: &[u8], version: &[u8]) -> std::io::Result<Framing> {
    let mut length = None;
    let mut transfer = None::<Vec<u8>>;
    let mut close = false;
    for (name, value) in fields(head) {
        if name.eq_ignore_ascii_case(b"content-length") {
            for value in value.split(|byte| *byte == b',') {
                let value = value.trim_ascii();
                if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
                    return Err(malformed());
                }
                let number = value
                    .iter()
                    .try_fold(0_u64, |n, byte| {
                        n.checked_mul(10)?.checked_add(u64::from(byte - b'0'))
                    })
                    .ok_or_else(malformed)?;
                if length.is_some_and(|before| before != number) {
                    return Err(malformed());
                }
                length = Some(number);
            }
        } else if name.eq_ignore_ascii_case(b"transfer-encoding") {
            let joined = transfer.get_or_insert_with(Vec::new);
            if !joined.is_empty() {
                joined.push(b',');
            }
            if value.is_empty() {
                return Err(malformed());
            }
            joined.extend_from_slice(value);
        } else if name.eq_ignore_ascii_case(b"connection") {
            close |= value
                .split(|byte| *byte == b',')
                .any(|v| v.trim_ascii().eq_ignore_ascii_case(b"close"));
        }
    }
    let body = if let Some(transfer) = transfer {
        if version == b"HTTP/1.0" || length.is_some() {
            return Err(malformed());
        }
        let codings = transfer_codings(&transfer)?;
        if codings
            .iter()
            .filter(|coding| coding.eq_ignore_ascii_case(b"chunked"))
            .count()
            > 1
        {
            return Err(malformed());
        }
        if codings
            .last()
            .is_some_and(|coding| coding.eq_ignore_ascii_case(b"chunked"))
        {
            Body::Chunked
        } else {
            Body::Close
        }
    } else {
        length.map_or(Body::None, Body::Length)
    };
    Ok(Framing {
        body,
        length,
        http11: version == b"HTTP/1.1",
        close,
    })
}

fn request_body(head: &[u8]) -> std::io::Result<Framing> {
    let version = first_line(head)
        .split(|byte| *byte == b' ')
        .nth(2)
        .unwrap_or_default();
    let frame = framing(head, version)?;
    if frame.body == Body::Close {
        return Err(malformed());
    }
    Ok(frame)
}

fn response_body(head: &[u8], method: &[u8], status: u16) -> std::io::Result<Framing> {
    let version = first_line(head)
        .split(|byte| *byte == b' ')
        .next()
        .unwrap_or_default();
    let mut frame = framing(head, version)?;
    if method == b"HEAD" || status == 204 || status == 304 {
        frame.body = Body::None;
    } else if frame.body == Body::None {
        frame.body = Body::Close;
    }
    Ok(frame)
}

fn copy_length<R: std::io::Read, W: std::io::Write>(
    reader: &mut R,
    writer: &mut W,
    mut length: u64,
    boundary: impl FnOnce(),
) -> std::io::Result<()> {
    let mut boundary = Some(boundary);
    let mut buffer = [0_u8; 4096];
    if length == 0 {
        boundary.take().unwrap()();
    }
    while length != 0 {
        let limit = length.min(buffer.len() as u64) as usize;
        let read = reader.read(&mut buffer[..limit])?;
        if read == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        length -= read as u64;
        if length == 0 {
            boundary.take().unwrap()();
        }
        writer.write_all(&buffer[..read])?;
    }
    Ok(())
}

fn body_line<R: std::io::Read>(reader: &mut R, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut line = Vec::new();
    while line.len() < limit {
        let mut byte = [0];
        reader.read_exact(&mut byte)?;
        line.push(byte[0]);
        if byte[0] == b'\n' {
            return if line.ends_with(b"\r\n") {
                Ok(line)
            } else {
                Err(malformed())
            };
        }
    }
    Err(malformed())
}

fn chunk_size(line: &[u8]) -> std::io::Result<u64> {
    let line = &line[..line.len() - 2];
    let end = line
        .iter()
        .position(|byte| !byte.is_ascii_hexdigit())
        .unwrap_or(line.len());
    if end == 0 {
        return Err(malformed());
    }
    let size = line[..end]
        .iter()
        .try_fold(0_u64, |n, byte| {
            n.checked_mul(16)?.checked_add(u64::from(match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                _ => byte - b'A' + 10,
            }))
        })
        .ok_or_else(malformed)?;
    let mut rest = &line[end..];
    if rest.last().is_some_and(|byte| matches!(byte, b' ' | b'\t')) {
        return Err(malformed());
    }
    parameters(&mut rest, false)?;
    if !rest.is_empty() {
        return Err(malformed());
    }
    Ok(size)
}

fn copy_body<R: std::io::Read, W: std::io::Write>(
    reader: &mut R,
    writer: &mut W,
    body: Body,
    pending: Vec<u8>,
    boundary: impl FnOnce(),
) -> std::io::Result<Vec<u8>> {
    let mut input = std::io::Cursor::new(pending).chain(reader);
    match body {
        Body::None => boundary(),
        Body::Length(length) => copy_length(&mut input, writer, length, boundary)?,
        Body::Close => {
            std::io::copy(&mut input, writer)?;
            boundary();
        }
        Body::Chunked => {
            loop {
                let line = body_line(&mut input, HEAD_LIMIT_BYTES)?;
                let size = chunk_size(&line)?;
                writer.write_all(&line)?;
                if size == 0 {
                    break;
                }
                copy_length(&mut input, writer, size, || {})?;
                let mut ending = [0; 2];
                input.read_exact(&mut ending)?;
                if ending != *b"\r\n" {
                    return Err(malformed());
                }
                writer.write_all(&ending)?;
            }
            let mut remaining = HEAD_LIMIT_BYTES;
            loop {
                let line = body_line(&mut input, remaining)?;
                remaining -= line.len();
                if line == b"\r\n" {
                    boundary();
                    writer.write_all(&line)?;
                    break;
                }
                let Some(colon) = line.iter().position(|byte| *byte == b':') else {
                    return Err(malformed());
                };
                if colon == 0
                    || !line[..colon].iter().all(|byte| token_byte(*byte))
                    || !line[colon + 1..line.len() - 2]
                        .iter()
                        .all(|byte| matches!(byte, b'\t' | b' '..=b'~' | 0x80..=0xff))
                {
                    return Err(malformed());
                }
                writer.write_all(&line)?;
            }
        }
    }
    let (cursor, _) = input.into_inner();
    let consumed = cursor.position() as usize;
    Ok(cursor.into_inner().split_off(consumed))
}

fn closing(
    head: &[u8],
    first: &[u8],
    host: Option<&[u8]>,
    length: Option<u64>,
    close: bool,
) -> Vec<u8> {
    const HOP: [&[u8]; 3] = [b"connection", b"proxy-connection", b"keep-alive"];
    let mut closed = [first, &b"\r\n"[..]].concat();
    if let Some(host) = host {
        closed.extend_from_slice(&[&b"Host: "[..], host, b"\r\n"].concat());
    }
    for line in head.split(|byte| *byte == b'\n').skip(1) {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let name = line
            .split(|byte| *byte == b':')
            .next()
            .unwrap_or_default()
            .trim_ascii();
        let dropped = HOP.iter().any(|hop| name.eq_ignore_ascii_case(hop))
            || (host.is_some() && name.eq_ignore_ascii_case(b"host"))
            || (length.is_some() && name.eq_ignore_ascii_case(b"content-length"));
        if !line.is_empty() && !dropped {
            closed.extend_from_slice(line);
            closed.extend_from_slice(b"\r\n");
        }
    }
    if let Some(length) = length {
        closed.extend_from_slice(format!("Content-Length: {length}\r\n").as_bytes());
    }
    if close {
        closed.extend_from_slice(b"Connection: close\r\n");
    }
    closed.extend_from_slice(b"\r\n");
    closed
}

struct Response {
    reuse: bool,
    tunnel: Option<Vec<u8>>,
}

const RESPONSE_OPEN: u8 = 0;
const REQUEST_BODY_INVALID: u8 = 1;
const RESPONSE_STARTED: u8 = 2;

fn start_response(progress: &AtomicU8) -> std::io::Result<()> {
    progress
        .compare_exchange(
            RESPONSE_OPEN,
            RESPONSE_STARTED,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .map(|_| ())
        .map_err(|_| malformed())
}

fn relay_response(
    mut upstream: &TcpStream,
    mut client: &TcpStream,
    method: &[u8],
    request: &Framing,
    reached: &AtomicBool,
    progress: &AtomicU8,
) -> std::io::Result<Response> {
    let mut pending = Vec::new();
    loop {
        let (head, end) = match read_head(&mut upstream, pending) {
            Head::Read(head, end) => (head, end),
            Head::Oversized(_) => return Err(malformed()),
            Head::Gone(read) => {
                if progress.load(Ordering::Acquire) == REQUEST_BODY_INVALID {
                    return Err(malformed());
                }
                if !read.is_empty() {
                    start_response(progress)?;
                    client.write_all(&read)?;
                }
                return Ok(Response {
                    reuse: false,
                    tunnel: None,
                });
            }
        };
        let line = first_line(&head);
        let status = line
            .split(|byte| *byte == b' ')
            .nth(1)
            .ok_or_else(malformed)?;
        if status.len() != 3 || !status.iter().all(u8::is_ascii_digit) {
            return Err(malformed());
        }
        let status = status
            .iter()
            .fold(0_u16, |n, byte| n * 10 + u16::from(byte - b'0'));
        if progress.load(Ordering::Acquire) == REQUEST_BODY_INVALID {
            return Err(malformed());
        }
        if (100..200).contains(&status) && status != 101 {
            start_response(progress)?;
            client.write_all(&head[..end])?;
            progress
                .compare_exchange(
                    RESPONSE_STARTED,
                    RESPONSE_OPEN,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .map_err(|_| malformed())?;
            pending = head[end..].to_vec();
            continue;
        }
        let complete = reached.load(Ordering::Acquire);
        if status == 101 {
            start_response(progress)?;
            client.write_all(&closing(&head[..end], line, None, None, true))?;
            return Ok(Response {
                reuse: false,
                tunnel: complete.then(|| head[end..].to_vec()),
            });
        }
        let frame = response_body(&head[..end], method, status)?;
        let reuse = request.http11
            && frame.http11
            && !request.close
            && frame.body != Body::Close
            && complete;
        start_response(progress)?;
        client.write_all(&closing(&head[..end], line, None, frame.length, !reuse))?;
        copy_body(
            &mut upstream,
            &mut client,
            frame.body,
            head[end..].to_vec(),
            || {},
        )?;
        return Ok(Response {
            reuse,
            tunnel: None,
        });
    }
}

fn relay_request(
    client: &mut TcpStream,
    upstream: &mut TcpStream,
    head: &[u8],
    end: usize,
    request: &Request,
    frame: &Framing,
    shared: &WindowShared,
) -> Option<Vec<u8>> {
    let mut parts = first_line(head).splitn(3, |byte| *byte == b' ');
    let method = parts.next().unwrap_or_default();
    let version = parts.nth(1).unwrap_or_default();
    let first = [method, b" ", request.origin.as_slice(), b" ", version].concat();
    upstream
        .write_all(&closing(
            &head[..end],
            &first,
            Some(&request.authority),
            frame.length,
            true,
        ))
        .ok()?;
    let empty = matches!(frame.body, Body::None | Body::Length(0));
    let reached = AtomicBool::new(empty);
    let progress = AtomicU8::new(RESPONSE_OPEN);
    let (answer, body) = std::thread::scope(|scope| {
        let mut pending = head[end..].to_vec();
        let outbound = if empty {
            None
        } else {
            let mut client_reader = &*client;
            let mut upstream_writer = &*upstream;
            let reached = &reached;
            let progress = &progress;
            let pending = std::mem::take(&mut pending);
            Some(scope.spawn(move || {
                let result = copy_body(
                    &mut client_reader,
                    &mut upstream_writer,
                    frame.body,
                    pending,
                    || reached.store(true, Ordering::Release),
                );
                if let Err(error) = &result {
                    if error.kind() == std::io::ErrorKind::InvalidData {
                        shared.deny(request.at.clone());
                        if progress.fetch_or(REQUEST_BODY_INVALID, Ordering::AcqRel)
                            & RESPONSE_STARTED
                            != 0
                        {
                            let _ = client_reader.shutdown(Shutdown::Both);
                        }
                    }
                    let _ = upstream_writer.shutdown(Shutdown::Both);
                }
                result
            }))
        };
        let answer = relay_response(upstream, client, method, frame, &reached, &progress);
        let switching = answer.as_ref().is_ok_and(|answer| answer.tunnel.is_some());
        if !switching {
            let _ = upstream.shutdown(Shutdown::Both);
            if !reached.load(Ordering::Acquire) {
                let _ = client.shutdown(Shutdown::Read);
            }
        }
        let body = match outbound {
            Some(outbound) => outbound
                .join()
                .unwrap_or_else(|_| Err(std::io::Error::other("request body thread panicked"))),
            None => Ok(pending),
        };
        (answer, body)
    });
    let progress = progress.load(Ordering::Acquire);
    if progress == REQUEST_BODY_INVALID {
        finish_response(client, BAD_REQUEST);
        return None;
    }
    if progress == RESPONSE_OPEN
        && answer
            .as_ref()
            .is_err_and(|error| body.is_ok() || error.kind() == std::io::ErrorKind::InvalidData)
    {
        finish_response(client, BAD_GATEWAY);
        return None;
    }
    let (Ok(answer), Ok(pending)) = (answer, body) else {
        return None;
    };
    if let Some(response_pending) = answer.tunnel {
        relay_tunnel(client, upstream, &pending, &response_pending);
        None
    } else {
        answer.reuse.then_some(pending)
    }
}

fn serve(mut client: TcpStream, shared: &Arc<WindowShared>, mut deciding: Deciding) {
    let mut pending = Vec::new();
    loop {
        let (head, end) = match read_head(&mut client, pending) {
            Head::Read(head, end) => (head, end),
            Head::Oversized(head) => {
                shared.deny(parse_request(&head).map_or_else(|at| at, |request| request.at));
                finish_response(
                    &mut client,
                    b"HTTP/1.1 431 Request Header Fields Too Large\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                return;
            }
            Head::Gone(_) => return,
        };
        let request = match parse_request(&head[..end]) {
            Ok(request) => request,
            Err(at) => {
                shared.deny(at);
                finish_response(&mut client, BAD_REQUEST);
                return;
            }
        };
        if !shared
            .allowed
            .iter()
            .any(|entry| entry.admits(&request.host, request.port))
        {
            shared.deny(request.at);
            finish_response(
                &mut client,
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            return;
        }
        let frame = if request.connect {
            None
        } else {
            match request_body(&head[..end]) {
                Ok(frame) => Some(frame),
                Err(_) => {
                    shared.deny(request.at);
                    finish_response(&mut client, BAD_REQUEST);
                    return;
                }
            }
        };
        drop(deciding);
        let Ok(mut upstream) = TcpStream::connect((request.host.as_str(), request.port)) else {
            let Some(_deciding) = shared.deciding() else {
                return;
            };
            finish_response(&mut client, BAD_GATEWAY);
            return;
        };
        let Some((id, resumed)) = shared.register(&mut shared.state(), &upstream) else {
            return;
        };
        deciding = resumed;
        let next = if let Some(frame) = frame {
            relay_request(
                &mut client,
                &mut upstream,
                &head,
                end,
                &request,
                &frame,
                shared,
            )
        } else {
            if client
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                .is_ok()
            {
                relay_tunnel(&mut client, &mut upstream, &head[end..], &[]);
            }
            None
        };
        shared.forget(&[id]);
        let Some(next) = next else {
            return;
        };
        pending = next;
    }
}

fn relay_tunnel(client: &mut TcpStream, upstream: &mut TcpStream, pending: &[u8], response: &[u8]) {
    std::thread::scope(|scope| {
        let mut client_reader = &*client;
        let mut upstream_writer = &*upstream;
        let outbound = scope.spawn(move || {
            if upstream_writer.write_all(pending).is_ok() {
                let _ = std::io::copy(&mut client_reader, &mut upstream_writer);
            }
            let _ = upstream_writer.shutdown(Shutdown::Write);
        });
        let mut upstream_reader = &*upstream;
        let mut client_writer = &*client;
        if client_writer.write_all(response).is_ok() {
            let _ = std::io::copy(&mut upstream_reader, &mut client_writer);
        }
        let _ = client.shutdown(Shutdown::Write);
        let _ = outbound.join();
    });
}

pub(crate) const WINDOW_ENVIRONMENT: [&str; 4] =
    ["HTTPS_PROXY", "HTTP_PROXY", "https_proxy", "http_proxy"];

pub(crate) const NODE_TEMP_FOLDER: &str = ".tmp";

pub(crate) fn node_temp(node: &Path, state: &Path) -> Result<PathBuf, EffectFailure> {
    let temp = node.join(NODE_TEMP_FOLDER);
    #[cfg(unix)]
    {
        ensure_directory_0700(state, &temp).map_err(|error| {
            EffectFailure::InterpreterFault(InterpreterFault::from(error.kind()))
        })?;
    }
    #[cfg(not(unix))]
    {
        let _ = state;
        std::fs::DirBuilder::new()
            .recursive(true)
            .create(&temp)
            .map_err(|error| {
                EffectFailure::InterpreterFault(InterpreterFault::from(error.kind()))
            })?;
    }
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_paths_are_home_or_absolute_and_never_climb() {
        assert_eq!(
            DeclaredPath::parse("~/.claude/projects"),
            Some(DeclaredPath::Home(PathBuf::from(".claude/projects")))
        );
        assert_eq!(
            DeclaredPath::parse("/opt/x"),
            Some(DeclaredPath::Absolute(PathBuf::from("/opt/x")))
        );
        for refused in ["relative", "~", "~/", "~/../x", "/a/../b", ""] {
            assert_eq!(DeclaredPath::parse(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn an_egress_entry_is_a_host_and_a_port_that_defaults_to_443() {
        let entry = EgressEntry::parse("API.Example.com").unwrap();
        assert!(entry.admits("api.example.com", 443));
        assert!(!entry.admits("api.example.com", 80));
        assert!(
            EgressEntry::parse("example.com:80")
                .unwrap()
                .admits("example.com", 80)
        );
        let every_port = EgressEntry::parse("example.com:*").unwrap();
        assert!(every_port.admits("Example.com", 80));
        assert!(every_port.admits("example.com", 8443));
        assert!(!every_port.admits("api.example.com", 443));
        for refused in ["", "a b", "x:notaport", "https://x", "*.example.com", ":*"] {
            assert_eq!(EgressEntry::parse(refused), None, "{refused:?}");
        }
    }

    fn send(port: u16, request: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        let _ = stream.read_to_string(&mut answer);
        answer
    }
}
