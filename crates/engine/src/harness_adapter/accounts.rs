//! Account homes, provider observations and declared turn refusals are interpreted
//! from adapter declarations.
use super::{DeclarationError, Section, error};
use crate::harness_boundary::{BoundaryPlace, DeclaredPath, SharedHome, real_path};
use circular_core::Value;
use circular_protocol::{agent_harness_payload::HarnessPool, rejection_code::RejectionReason};
use circular_runtime::{HarnessSessionEvent, harness_session::AccountStatus};
use std::path::{Component, Path, PathBuf};

#[derive(Clone)]
pub struct AccountDeclaration {
    pub(crate) setting: String,
    pub(crate) environment: String,
    sessions: Vec<BoundaryPlace<PathBuf>>,
}
struct PlannedLink {
    target: PathBuf,
    parent: PathBuf,
    entry_name: PathBuf,
    parent_id: (nix::libc::dev_t, nix::libc::ino_t),
    parent_is_symlink: bool,
    replaceable: Option<((nix::libc::dev_t, nix::libc::ino_t), Vec<PathBuf>)>,
}
/// Ephemeral preparation work, consumed only after every account has been admitted.
pub(crate) struct AccountPreparation {
    directories: Vec<PathBuf>,
    links: Vec<PlannedLink>,
}
#[derive(Clone, Default)]
pub struct Signals {
    rules: Vec<Signal>,
    account: Option<String>,
    query: Option<String>,
}
#[derive(Clone)]
struct Signal {
    source: String,
    path: String,
    matcher: SignalMatch,
    status: AccountStatus,
    scope: String,
    reset_at: Option<String>,
}
#[derive(Clone)]
enum SignalMatch {
    Equals(serde_json::Value),
    Percent,
}
impl AccountDeclaration {
    pub(super) fn parse(
        item: &toml_edit::Item,
    ) -> Result<(Option<Self>, Signals), DeclarationError> {
        let section = Section::of(
            item,
            "accounts",
            &[
                "setting",
                "environment",
                "session_directories",
                "session_files",
                "signals",
                "query_method",
            ],
        )?;
        let mut sessions = Vec::new();
        for (key, place) in [
            ("session_directories", BoundaryPlace::Subtree(())),
            ("session_files", BoundaryPlace::FileFamily(())),
        ] {
            for name in section.strings(key)? {
                let mut components = Path::new(&name).components();
                match (components.next(), components.next()) {
                    (Some(Component::Normal(name)), None) => {
                        sessions.push(place.with(PathBuf::from(name)));
                    }
                    _ => return Err(error(format!("{key} must name direct children"))),
                }
            }
        }
        let mut signals = Vec::new();
        if let Some(items) = section.get("signals") {
            for item in items
                .as_array_of_tables()
                .ok_or_else(|| error("accounts.signals must be tables"))?
            {
                let item = toml_edit::Item::Table(item.clone());
                let s = Section::of(
                    &item,
                    "accounts.signals",
                    &[
                        "source", "path", "equals", "percent", "status", "scope", "reset_at",
                    ],
                )?;
                let status = AccountStatus::from_str(&s.string("status")?)
                    .ok_or_else(|| error("unknown account observation status"))?;
                let optional = |key| s.get(key).map(|_| s.string(key)).transpose();
                let equals = s
                    .get("equals")
                    .map(|item| {
                        item.as_str()
                            .map(serde_json::Value::from)
                            .or_else(|| item.as_integer().map(serde_json::Value::from))
                            .ok_or_else(|| {
                                error("accounts.signals.equals must be a string or integer")
                            })
                    })
                    .transpose()?;
                let percent = s
                    .get("percent")
                    .map(|item| {
                        item.as_bool()
                            .ok_or_else(|| error("accounts.signals.percent must be boolean"))
                    })
                    .transpose()?
                    .unwrap_or(false);
                if equals.is_some() == percent {
                    return Err(error("account signal needs equals or percent"));
                }
                signals.push(Signal {
                    source: s.string("source")?,
                    path: s.string("path")?,
                    matcher: if percent {
                        SignalMatch::Percent
                    } else {
                        SignalMatch::Equals(equals.unwrap())
                    },
                    status,
                    scope: s.string("scope")?,
                    reset_at: optional("reset_at")?,
                });
            }
        }
        let signals = Signals {
            rules: signals,
            account: None,
            query: section
                .get("query_method")
                .map(|_| section.string("query_method"))
                .transpose()?,
        };
        if section.get("signals").is_some() && section.table.iter().all(|(key, _)| key == "signals")
        {
            return Ok((None, signals));
        }
        let environment = section.string("environment")?;
        super::validate_environment_name("accounts.environment", &environment)?;
        Ok((
            Some(Self {
                setting: section.string("setting")?,
                environment,
                sessions,
            }),
            signals,
        ))
    }
    /// Resolve directory and link work without creating anything or opening authentication files.
    pub(crate) fn prepare(
        &self,
        home: &Path,
        shared: &Path,
    ) -> Result<AccountPreparation, RejectionReason> {
        self.prepare_rebased(home, shared, &[])
    }
    pub(crate) fn prepare_rebased(
        &self,
        home: &Path,
        shared: &Path,
        previous_shared: &[PathBuf],
    ) -> Result<AccountPreparation, RejectionReason> {
        let real_home = account_home_path(home)?;
        self.prepare_resolved_with_previous(home, &real_home, shared, previous_shared)
    }
    /// Binding supplies the home it already resolved for overlap checks.
    pub(crate) fn prepare_resolved(
        &self,
        home: &Path,
        real_home: &Path,
        shared: &Path,
    ) -> Result<AccountPreparation, RejectionReason> {
        self.prepare_resolved_with_previous(home, real_home, shared, &[])
    }
    fn prepare_resolved_with_previous(
        &self,
        home: &Path,
        real_home: &Path,
        shared: &Path,
        previous_shared: &[PathBuf],
    ) -> Result<AccountPreparation, RejectionReason> {
        let real_shared = directory_path(shared, RejectionReason::AccountHomeUnavailable)?;
        let parent_stat =
            nix::sys::stat::stat(real_home).map_err(|_| RejectionReason::AccountHomeUnavailable)?;
        let parent_lstat =
            nix::sys::stat::lstat(home).map_err(|_| RejectionReason::AccountHomeUnavailable)?;
        let parent_id = (parent_stat.st_dev, parent_stat.st_ino);
        let parent_is_symlink = (parent_lstat.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFLNK;
        let mut preparation = AccountPreparation {
            directories: vec![shared.to_path_buf()],
            links: Vec::new(),
        };
        for place in &self.sessions {
            let target = shared.join(place.path());
            match place {
                BoundaryPlace::Subtree(_) => {
                    directory_path(&target, RejectionReason::AccountSessionPathConflict)?;
                    preparation.directories.push(target.clone());
                }
                BoundaryPlace::FileFamily(_) => session_file_path(&target)?,
            }
            let link = home.join(place.path());
            if real_home == real_shared {
                continue;
            }
            match nix::sys::stat::lstat(&link) {
                Ok(lstat)
                    if (lstat.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFLNK
                        && links_to(&link, &target) => {}
                Ok(lstat) if (lstat.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFLNK => {
                    let old_targets: Vec<PathBuf> = previous_shared
                        .iter()
                        .map(|old| old.join(place.path()))
                        .filter(|old_target| links_to_previous(&link, old_target))
                        .collect();
                    if old_targets.is_empty() {
                        return Err(RejectionReason::AccountSessionPathConflict);
                    }
                    preparation.links.push(PlannedLink {
                        target,
                        parent: home.to_path_buf(),
                        entry_name: place.path().clone(),
                        parent_id,
                        parent_is_symlink,
                        replaceable: Some(((lstat.st_dev, lstat.st_ino), old_targets)),
                    });
                }
                Ok(_) => return Err(RejectionReason::AccountSessionPathConflict),
                Err(nix::errno::Errno::ENOENT) => {
                    preparation.links.push(PlannedLink {
                        target,
                        parent: home.to_path_buf(),
                        entry_name: place.path().clone(),
                        parent_id,
                        parent_is_symlink,
                        replaceable: None,
                    });
                }
                Err(_) => return Err(RejectionReason::AccountHomeUnavailable),
            }
        }
        Ok(preparation)
    }
    /// Preserve the shared source. The boundary resolver checks the one-way state
    /// rule and real shared-home ownership at admission and opening. Each write-denied
    /// place declared under the account home setting is paired, in the order given,
    /// with the same name in the shared home.
    pub(crate) fn shared_home(
        &self,
        shared: &Path,
        declared_write_denied: &[DeclaredPath],
        selected_write_denied: &[DeclaredPath],
    ) -> Result<SharedHome, String> {
        let sessions = self
            .sessions
            .iter()
            .map(|place| {
                DeclaredPath::materialize(&shared.join(place.path()), None)
                    .map(|path| place.with(path))
            })
            .collect::<Result<_, _>>()?;
        let authored = declared_write_denied
            .iter()
            .zip(selected_write_denied)
            .filter_map(|(declared, selected)| match declared {
                DeclaredPath::Setting(key, rest) if *key == self.setting => Some((selected, rest)),
                _ => None,
            })
            .map(|(selected, rest)| {
                DeclaredPath::materialize(&shared.join(rest), None)
                    .map(|same| (selected.clone(), same))
            })
            .collect::<Result<_, _>>()?;
        Ok(SharedHome {
            home: shared.to_path_buf(),
            sessions,
            authored,
        })
    }
}

fn links_to(link: &Path, target: &Path) -> bool {
    let resolved = || -> std::io::Result<bool> {
        let linked = std::fs::read_link(link)?;
        let linked = if linked.is_absolute() {
            linked
        } else {
            link.parent()
                .ok_or(std::io::ErrorKind::InvalidInput)?
                .join(linked)
        };
        Ok(real_path(&linked)? == real_path(target)?)
    };
    resolved().unwrap_or(false)
}

fn links_to_previous(link: &Path, old_target: &Path) -> bool {
    if links_to(link, old_target) {
        return true;
    }
    let Ok(linked) = std::fs::read_link(link) else {
        return false;
    };
    let resolved = if linked.is_absolute() {
        linked
    } else {
        match link.parent() {
            Some(parent) => parent.join(linked),
            None => return false,
        }
    };
    resolved == old_target
}

/// An account uses an existing login home; an existing ancestor is not enough.
pub(crate) fn account_home_path(path: &Path) -> Result<PathBuf, RejectionReason> {
    let reason = RejectionReason::AccountHomeUnavailable;
    let real = real_path(path).map_err(|_| reason)?;
    match std::fs::metadata(&real) {
        Ok(metadata) if metadata.is_dir() => Ok(real),
        _ => Err(reason),
    }
}

/// A shared session file is used where it is. Its real path must be a file or missing,
/// so a dangling link does not count as missing.
fn session_file_path(path: &Path) -> Result<(), RejectionReason> {
    let reason = RejectionReason::AccountSessionPathConflict;
    let real = real_path(path).map_err(|_| reason)?;
    match std::fs::metadata(&real) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => Err(reason),
    }
}

/// A recursive mkdir needs the place, or its longest existing ancestor, to be a
/// directory. Resolve links first so dangling links cannot count as missing places.
fn directory_path(path: &Path, reason: RejectionReason) -> Result<PathBuf, RejectionReason> {
    let real = real_path(path).map_err(|_| reason)?;
    for ancestor in real.ancestors() {
        match std::fs::metadata(ancestor) {
            Ok(metadata) if metadata.is_dir() => return Ok(real),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            _ => return Err(reason),
        }
    }
    Err(reason)
}

#[cfg(unix)]
use crate::atomic_rename::{rename_exclusive_at, swap_entries_at};

fn read_resolved_link_at(
    dir_fd: std::os::fd::BorrowedFd<'_>,
    entry_name: &Path,
    logical_parent: &Path,
) -> std::io::Result<PathBuf> {
    let linked = PathBuf::from(nix::fcntl::readlinkat(dir_fd, entry_name)?);
    Ok(if linked.is_absolute() {
        linked
    } else {
        logical_parent.join(linked)
    })
}

fn entry_links_to_at(
    dir_fd: std::os::fd::BorrowedFd<'_>,
    entry_name: &Path,
    logical_parent: &Path,
    target: &Path,
) -> bool {
    read_resolved_link_at(dir_fd, entry_name, logical_parent)
        .and_then(|resolved| Ok(real_path(&resolved)? == real_path(target)?))
        .unwrap_or(false)
}

fn entry_links_to_previous_at(
    dir_fd: std::os::fd::BorrowedFd<'_>,
    entry_name: &Path,
    logical_parent: &Path,
    old_target: &Path,
) -> bool {
    if entry_links_to_at(dir_fd, entry_name, logical_parent, old_target) {
        return true;
    }
    read_resolved_link_at(dir_fd, entry_name, logical_parent)
        .is_ok_and(|resolved| resolved == old_target)
}

impl AccountPreparation {
    /// Apply the admitted work without repeating session-place decisions.
    pub(crate) fn create(self, state: &Path) -> Result<(), RejectionReason> {
        use nix::errno::Errno;
        use nix::fcntl::AtFlags;
        use nix::sys::stat::{fstat, fstatat};
        use nix::unistd::{UnlinkatFlags, symlinkat, unlinkat};
        use std::io::Write as _;
        use std::os::fd::{AsFd, BorrowedFd};

        for path in self.directories {
            crate::harness_boundary::ensure_directory_0700(state, &path).map_err(|error| {
                if error.kind() == std::io::ErrorKind::InvalidInput {
                    RejectionReason::AccountSessionPathConflict
                } else {
                    RejectionReason::AccountHomeUnavailable
                }
            })?;
        }
        for planned in self.links {
            let parent_in_state = crate::harness_boundary::roots_in_state(&planned.parent, state);
            let parent_fd = if parent_in_state {
                crate::harness_boundary::open_existing_contained_directory(state, &planned.parent)
                    .map_err(|error| {
                    if error.kind() == std::io::ErrorKind::InvalidInput {
                        RejectionReason::AccountSessionPathConflict
                    } else {
                        RejectionReason::AccountHomeUnavailable
                    }
                })?
            } else {
                crate::harness_boundary::open_external_directory_0700(
                    Some(state),
                    &planned.parent,
                    planned.parent_is_symlink,
                    crate::harness_boundary::ExternalCreateMode::None,
                )
                .map_err(|error| match error.kind() {
                    std::io::ErrorKind::InvalidInput
                    | std::io::ErrorKind::AlreadyExists
                    | std::io::ErrorKind::NotADirectory => {
                        RejectionReason::AccountSessionPathConflict
                    }
                    _ => RejectionReason::AccountHomeUnavailable,
                })?
            };
            let parent_file = std::fs::File::from(parent_fd);
            parent_file
                .lock()
                .map_err(|_| RejectionReason::AccountHomeUnavailable)?;
            let cur_parent =
                fstat(&parent_file).map_err(|_| RejectionReason::AccountHomeUnavailable)?;
            if (cur_parent.st_mode & nix::libc::S_IFMT) != nix::libc::S_IFDIR
                || (cur_parent.st_dev, cur_parent.st_ino) != planned.parent_id
            {
                return Err(RejectionReason::AccountSessionPathConflict);
            }
            if let Some((admitted_link_id, old_targets)) = &planned.replaceable {
                match fstatat(
                    &parent_file,
                    &planned.entry_name,
                    AtFlags::AT_SYMLINK_NOFOLLOW,
                ) {
                    Ok(stat)
                        if (stat.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFLNK
                            && entry_links_to_at(
                                parent_file.as_fd(),
                                &planned.entry_name,
                                &planned.parent,
                                &planned.target,
                            ) =>
                    {
                        continue;
                    }
                    Ok(stat)
                        if (stat.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFLNK
                            && (stat.st_dev, stat.st_ino) == *admitted_link_id
                            && old_targets.iter().any(|old_target| {
                                entry_links_to_previous_at(
                                    parent_file.as_fd(),
                                    &planned.entry_name,
                                    &planned.parent,
                                    old_target,
                                )
                            }) =>
                    {
                        struct TempLinkGuard<'a> {
                            parent_fd: BorrowedFd<'a>,
                            full_path: PathBuf,
                            temp_name: PathBuf,
                            expected_id: Option<(nix::libc::dev_t, nix::libc::ino_t)>,
                        }
                        impl Drop for TempLinkGuard<'_> {
                            fn drop(&mut self) {
                                let Some(expected_id) = self.expected_id else {
                                    return;
                                };
                                match fstatat(
                                    self.parent_fd,
                                    &self.temp_name,
                                    AtFlags::AT_SYMLINK_NOFOLLOW,
                                ) {
                                    Ok(st) if (st.st_dev, st.st_ino) == expected_id => {
                                        if let Err(err) = unlinkat(
                                            self.parent_fd,
                                            &self.temp_name,
                                            UnlinkatFlags::NoRemoveDir,
                                        ) && err != Errno::ENOENT
                                        {
                                            let diagnostic = serde_json::json!({
                                                "operation": "cleanup",
                                                "code": "account_stage_cleanup_failed",
                                                "path": self.full_path.to_string_lossy(),
                                                "detail": err.to_string(),
                                            });
                                            let _ = writeln!(std::io::stderr(), "{diagnostic}");
                                        }
                                    }
                                    Ok(_) | Err(Errno::ENOENT) => {}
                                    Err(err) => {
                                        let diagnostic = serde_json::json!({
                                            "operation": "cleanup",
                                            "code": "account_stage_cleanup_failed",
                                            "path": self.full_path.to_string_lossy(),
                                            "detail": err.to_string(),
                                        });
                                        let _ = writeln!(std::io::stderr(), "{diagnostic}");
                                    }
                                }
                            }
                        }
                        static COUNTER: std::sync::atomic::AtomicU64 =
                            std::sync::atomic::AtomicU64::new(0);
                        let pid = std::process::id();
                        let mut staged: Option<(PathBuf, (nix::libc::dev_t, nix::libc::ino_t))> =
                            None;
                        for _ in 0..64 {
                            let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let temp_name = PathBuf::from(format!(".session-link-{pid}-{seq}"));
                            match symlinkat(&planned.target, &parent_file, &temp_name) {
                                Ok(()) => {
                                    let Ok(st) = fstatat(
                                        &parent_file,
                                        &temp_name,
                                        AtFlags::AT_SYMLINK_NOFOLLOW,
                                    ) else {
                                        let diagnostic = serde_json::json!({
                                            "operation": "cleanup",
                                            "code": "account_stage_cleanup_failed",
                                            "path": planned.parent.join(&temp_name).to_string_lossy(),
                                            "detail": "staged link could not be inspected",
                                        });
                                        let _ = writeln!(std::io::stderr(), "{diagnostic}");
                                        return Err(RejectionReason::AccountSessionPathConflict);
                                    };
                                    staged = Some((temp_name, (st.st_dev, st.st_ino)));
                                    break;
                                }
                                Err(Errno::EEXIST) => continue,
                                Err(_) => return Err(RejectionReason::AccountSessionPathConflict),
                            }
                        }
                        let (temp_name, our_id) =
                            staged.ok_or(RejectionReason::AccountSessionPathConflict)?;
                        let mut guard = TempLinkGuard {
                            parent_fd: parent_file.as_fd(),
                            full_path: planned.parent.join(&temp_name),
                            temp_name,
                            expected_id: Some(our_id),
                        };
                        match swap_entries_at(
                            parent_file.as_fd(),
                            &guard.temp_name,
                            parent_file.as_fd(),
                            &planned.entry_name,
                        ) {
                            Ok(()) => {
                                let valid_replaced = fstatat(
                                    &parent_file,
                                    &guard.temp_name,
                                    AtFlags::AT_SYMLINK_NOFOLLOW,
                                )
                                .ok()
                                .is_some_and(|replaced_stat| {
                                    (replaced_stat.st_mode & nix::libc::S_IFMT)
                                        == nix::libc::S_IFLNK
                                        && (replaced_stat.st_dev, replaced_stat.st_ino)
                                            == *admitted_link_id
                                });
                                if valid_replaced {
                                    guard.expected_id = Some(*admitted_link_id);
                                    continue;
                                }
                                if swap_entries_at(
                                    parent_file.as_fd(),
                                    &guard.temp_name,
                                    parent_file.as_fd(),
                                    &planned.entry_name,
                                )
                                .is_err()
                                {
                                    guard.expected_id = None;
                                    let diagnostic = serde_json::json!({
                                        "operation": "account_rebase_rollback",
                                        "code": "account_foreign_entry_preserved",
                                        "original": planned.parent.join(&planned.entry_name).to_string_lossy(),
                                        "preserved": guard.full_path.to_string_lossy(),
                                    });
                                    let _ = writeln!(std::io::stderr(), "{diagnostic}");
                                }
                                return Err(RejectionReason::AccountSessionPathConflict);
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                match rename_exclusive_at(
                                    parent_file.as_fd(),
                                    &guard.temp_name,
                                    parent_file.as_fd(),
                                    &planned.entry_name,
                                ) {
                                    Ok(()) => {
                                        guard.expected_id = None;
                                        continue;
                                    }
                                    Err(err) => {
                                        if err.kind() == std::io::ErrorKind::AlreadyExists
                                            && fstatat(
                                                &parent_file,
                                                &planned.entry_name,
                                                AtFlags::AT_SYMLINK_NOFOLLOW,
                                            )
                                            .is_ok_and(|s| {
                                                (s.st_mode & nix::libc::S_IFMT)
                                                    == nix::libc::S_IFLNK
                                                    && entry_links_to_at(
                                                        parent_file.as_fd(),
                                                        &planned.entry_name,
                                                        &planned.parent,
                                                        &planned.target,
                                                    )
                                            })
                                        {
                                            continue;
                                        }
                                        return Err(RejectionReason::AccountSessionPathConflict);
                                    }
                                }
                            }
                            Err(_) => {
                                return Err(RejectionReason::AccountSessionPathConflict);
                            }
                        }
                    }
                    Err(Errno::ENOENT) => {}
                    _ => return Err(RejectionReason::AccountSessionPathConflict),
                }
            }
            if let Err(err) = symlinkat(&planned.target, &parent_file, &planned.entry_name) {
                let matches_target = err == nix::errno::Errno::EEXIST
                    && fstatat(
                        &parent_file,
                        &planned.entry_name,
                        AtFlags::AT_SYMLINK_NOFOLLOW,
                    )
                    .is_ok_and(|s| {
                        (s.st_mode & nix::libc::S_IFMT) == nix::libc::S_IFLNK
                            && entry_links_to_at(
                                parent_file.as_fd(),
                                &planned.entry_name,
                                &planned.parent,
                                &planned.target,
                            )
                    });
                if !matches_target {
                    return Err(RejectionReason::AccountSessionPathConflict);
                }
            }
        }
        Ok(())
    }
}
impl Signals {
    pub(crate) fn enabled(&self) -> bool {
        self.account.is_some()
    }
    pub(crate) fn for_account(&self, account: Option<&str>) -> Self {
        let mut signals = self.clone();
        signals.account = account.map(str::to_owned);
        signals
    }
    pub(crate) fn query_method(&self) -> Option<&str> {
        self.account.as_ref()?;
        self.query.as_deref()
    }
    pub(crate) fn query_observations(
        &self,
        result: Option<serde_json::Value>,
    ) -> Vec<HarnessSessionEvent> {
        let observations = result
            .as_ref()
            .map(|v| self.observations(&serde_json::json!({"params":v})))
            .unwrap_or_default();
        if !observations.is_empty() {
            return observations;
        }
        let status = AccountStatus::QueryFailed;
        let mut fields = vec![
            ("kind", Value::string("account_observation")),
            (
                "source",
                Value::string(self.query.as_deref().unwrap_or("query")),
            ),
            ("scope", Value::string("account")),
            ("status", Value::string(status.as_str())),
            ("reset_at", Value::Null),
            ("used_percent", Value::Null),
        ];
        if let Some(account) = &self.account {
            fields.push(("account", Value::string(account)));
        }
        vec![HarnessSessionEvent::from_value(Value::object(fields).unwrap()).unwrap()]
    }

    /// Only refusal signals in this response explain its failure. Usage percentages
    /// and observations from earlier responses remain account state, not causation.
    /// The declared rules classify the response whether or not an account is pooled.
    pub(crate) fn failure_reason(&self, frame: &serde_json::Value) -> Option<AccountStatus> {
        self.matched(frame).find_map(|(_, status, used)| {
            (used == Value::Null && status.refusal().is_some()).then_some(status)
        })
    }

    /// Each declared rule this frame satisfies, with the status it reports and its usage
    /// percentage (`Null` for an equality rule).
    fn matched<'a>(
        &'a self,
        frame: &'a serde_json::Value,
    ) -> impl Iterator<Item = (&'a Signal, AccountStatus, Value)> + 'a {
        self.rules.iter().filter_map(move |signal| {
            let value = frame.pointer(&signal.path)?;
            if matches!(signal.matcher, SignalMatch::Percent) {
                let percent = value.as_f64().filter(|n| n.is_finite() && *n >= 0.0)?;
                let status = if percent >= 100.0 {
                    signal.status
                } else {
                    AccountStatus::Available
                };
                return Some((signal, status, Value::float(percent)));
            }
            matches!(&signal.matcher, SignalMatch::Equals(expected) if value == expected)
                .then_some((signal, signal.status, Value::Null))
        })
    }

    pub(crate) fn observations(&self, frame: &serde_json::Value) -> Vec<HarnessSessionEvent> {
        if self.account.is_none() {
            return Vec::new();
        }
        let mut observations: Vec<_> = self
            .matched(frame)
            .filter_map(|(signal, status, used)| {
                let reset = |path: &Option<String>| {
                    path.as_ref()
                        .and_then(|p| frame.pointer(p))
                        .and_then(serde_json::Value::as_u64)
                        .map_or(Value::Null, Value::UInt)
                };
                let mut fields = vec![
                    ("kind", Value::string("account_observation")),
                    ("status", Value::string(status.as_str())),
                    ("source", Value::string(&signal.source)),
                    ("scope", Value::string(&signal.scope)),
                    ("used_percent", used),
                    ("reset_at", reset(&signal.reset_at)),
                ];
                if let Some(account) = &self.account {
                    fields.push(("account", Value::string(account)));
                }
                HarnessSessionEvent::from_value(
                    Value::object(fields).expect("distinct observation fields"),
                )
            })
            .collect();
        let sources: std::collections::BTreeSet<_> = self
            .rules
            .iter()
            .filter(|r| matches!(r.matcher, SignalMatch::Percent))
            .map(|r| r.source.as_str())
            .collect();
        for source in sources {
            let expected = self
                .rules
                .iter()
                .filter(|r| matches!(r.matcher, SignalMatch::Percent) && r.source == source)
                .count();
            let fresh: Vec<_> = observations
                .iter()
                .filter(|e| e.text("source") == Some(source))
                .collect();
            if fresh.len() == expected
                && fresh
                    .iter()
                    .all(|e| e.account_status() == Some(AccountStatus::Available))
            {
                let mut fields = vec![
                    ("kind", Value::string("account_observation")),
                    ("source", Value::string(source)),
                    ("scope", Value::string("account")),
                    ("status", Value::string(AccountStatus::Available.as_str())),
                    ("used_percent", Value::Null),
                    ("reset_at", Value::Null),
                ];
                if let Some(account) = &self.account {
                    fields.push(("account", Value::string(account)));
                }
                observations
                    .push(HarnessSessionEvent::from_value(Value::object(fields).unwrap()).unwrap());
            }
        }
        observations
    }
}

pub fn validate(pool: &HarnessPool) -> Result<(), RejectionReason> {
    if pool.accounts.is_empty() {
        return Err(RejectionReason::EmptyAccountPool);
    }
    for (index, account) in pool.accounts.iter().enumerate() {
        if account.id.is_empty() || account.id.chars().any(char::is_control) {
            return Err(RejectionReason::InvalidAccountId);
        }
        let Some(DeclaredPath::Absolute(home)) = DeclaredPath::parse(&account.home) else {
            return Err(RejectionReason::InvalidAccountHome);
        };
        if home.parent().is_none() {
            return Err(RejectionReason::InvalidAccountHome);
        }
        for before in &pool.accounts[..index] {
            if before.id == account.id {
                return Err(RejectionReason::DuplicateAccount);
            }
        }
    }
    Ok(())
}
