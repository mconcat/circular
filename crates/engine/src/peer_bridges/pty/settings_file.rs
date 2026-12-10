//! Edit a settings document under its home directory's lock. The caller owns its format.
use nix::{
    errno::Errno,
    fcntl::{AtFlags, OFlag, open, openat, renameat},
    sys::stat::{Mode, SFlag, fstatat},
    unistd::{UnlinkatFlags, linkat, unlinkat},
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::Path,
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Owner {
    Circular,
    User,
}

#[derive(Clone, Copy)]
pub(crate) struct FilePolicy {
    /// A private home always permits creation. This governs a user's existing home.
    pub create_missing: bool,
}

#[derive(Debug)]
pub(crate) enum Unwritten {
    Missing,
    Unexpected,
    Changed,
    Io(io::Error),
}
impl From<io::Error> for Unwritten {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<io::ErrorKind> for Unwritten {
    fn from(kind: io::ErrorKind) -> Self {
        Self::Io(kind.into())
    }
}
impl From<Errno> for Unwritten {
    fn from(error: Errno) -> Self {
        Self::Io(error.into())
    }
}
impl Unwritten {
    pub(crate) fn cause(&self) -> &'static str {
        match self {
            Self::Missing => "file_missing",
            Self::Unexpected => "file_unexpected",
            Self::Changed => "file_changed",
            Self::Io(_) => "file_unusable",
        }
    }
    pub(crate) fn into_io(self) -> io::Error {
        match self {
            Self::Io(error) => error,
            Self::Missing => io::ErrorKind::NotFound.into(),
            Self::Unexpected | Self::Changed => io::ErrorKind::InvalidData.into(),
        }
    }
}

pub(crate) fn replace<T>(
    home: &Path,
    name: &Path,
    owner: Owner,
    policy: FilePolicy,
    edit: impl FnOnce(Option<&[u8]>) -> Result<Option<(Vec<u8>, T)>, Unwritten>,
) -> Result<Option<T>, Unwritten> {
    if owner == Owner::Circular {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(home)?;
    }
    let mut flags = OFlag::O_DIRECTORY | OFlag::O_CLOEXEC;
    if owner == Owner::User && policy.create_missing {
        match fs::symlink_metadata(home) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Err(Unwritten::Unexpected),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Unwritten::Missing),
            Err(e) => return Err(e.into()),
        }
        flags |= OFlag::O_NOFOLLOW;
    }
    let follow_file_link = owner == Owner::Circular;
    let directory = File::from(open(home, flags, Mode::empty())?);
    directory.lock()?;
    let read = || -> Result<Option<(Vec<u8>, u32)>, Unwritten> {
        let mut flags = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NONBLOCK;
        if !follow_file_link {
            match fstatat(&directory, name, AtFlags::AT_SYMLINK_NOFOLLOW) {
                Ok(stat)
                    if SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT
                        == SFlag::S_IFREG => {}
                Ok(_) => return Err(Unwritten::Unexpected),
                Err(Errno::ENOENT) => return Ok(None),
                Err(e) => return Err(e.into()),
            }
            flags |= OFlag::O_NOFOLLOW;
        }
        let mut file = match openat(&directory, name, flags, Mode::empty()) {
            Ok(fd) => File::from(fd),
            Err(Errno::ENOENT) => return Ok(None),
            Err(Errno::ELOOP) => return Err(Unwritten::Unexpected),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(Unwritten::Unexpected);
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Some((bytes, meta.permissions().mode() & 0o777)))
    };
    let before = read()?;
    if before.is_none() && owner == Owner::User && !policy.create_missing {
        return Err(Unwritten::Missing);
    }
    let Some((bytes, change)) = edit(before.as_ref().map(|(bytes, _)| bytes.as_slice()))? else {
        return Ok(None);
    };
    let mode = match (&before, owner) {
        (Some((_, mode)), Owner::User) => *mode,
        _ => 0o600,
    };
    let temporary =
        super::uuid().map_err(|_| io::Error::other("home temporary name unavailable"))?;
    let temporary = Path::new(&temporary);
    let mut file = File::from(openat(
        &directory,
        temporary,
        OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL | OFlag::O_CLOEXEC,
        Mode::S_IRUSR | Mode::S_IWUSR,
    )?);
    let result = (|| {
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        if owner == Owner::User && read()? != before {
            return Err(Unwritten::Changed);
        }
        if before.is_none() && !follow_file_link {
            linkat(&directory, temporary, &directory, name, AtFlags::empty()).map_err(|e| {
                if e == Errno::EEXIST {
                    Unwritten::Changed
                } else {
                    e.into()
                }
            })?;
            unlinkat(&directory, temporary, UnlinkatFlags::NoRemoveDir)?;
        } else {
            renameat(&directory, temporary, &directory, name)?;
        }
        Ok(Some(change))
    })();
    if result.is_err() {
        let _ = unlinkat(&directory, temporary, UnlinkatFlags::NoRemoveDir);
    }
    result
}
