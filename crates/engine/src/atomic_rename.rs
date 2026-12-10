use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};

fn single_entry_cstr(name: &Path) -> io::Result<CString> {
    let mut comps = name.components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(entry)), None) => {
            CString::new(entry.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
        }
        _ => Err(io::Error::from(io::ErrorKind::InvalidInput)),
    }
}

pub(crate) fn swap_entries_at(
    dir_a: BorrowedFd<'_>,
    name_a: &Path,
    dir_b: BorrowedFd<'_>,
    name_b: &Path,
) -> io::Result<()> {
    let ca = single_entry_cstr(name_a)?;
    let cb = single_entry_cstr(name_b)?;
    #[cfg(target_os = "macos")]
    let rc = unsafe {
        nix::libc::renameatx_np(
            dir_a.as_raw_fd(),
            ca.as_ptr(),
            dir_b.as_raw_fd(),
            cb.as_ptr(),
            nix::libc::RENAME_SWAP,
        )
    };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        nix::libc::syscall(
            nix::libc::SYS_renameat2,
            dir_a.as_raw_fd(),
            ca.as_ptr(),
            dir_b.as_raw_fd(),
            cb.as_ptr(),
            nix::libc::RENAME_EXCHANGE,
        ) as nix::libc::c_int
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let rc = {
        let _ = (dir_a, dir_b, &ca, &cb);
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn rename_exclusive_at(
    dir_from: BorrowedFd<'_>,
    name_from: &Path,
    dir_to: BorrowedFd<'_>,
    name_to: &Path,
) -> io::Result<()> {
    let c_from = single_entry_cstr(name_from)?;
    let c_to = single_entry_cstr(name_to)?;
    #[cfg(target_os = "macos")]
    let rc = unsafe {
        nix::libc::renameatx_np(
            dir_from.as_raw_fd(),
            c_from.as_ptr(),
            dir_to.as_raw_fd(),
            c_to.as_ptr(),
            nix::libc::RENAME_EXCL,
        )
    };
    #[cfg(target_os = "linux")]
    let rc = unsafe {
        nix::libc::syscall(
            nix::libc::SYS_renameat2,
            dir_from.as_raw_fd(),
            c_from.as_ptr(),
            dir_to.as_raw_fd(),
            c_to.as_ptr(),
            nix::libc::RENAME_NOREPLACE,
        ) as nix::libc::c_int
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let rc = {
        let _ = (dir_from, dir_to, &c_from, &c_to);
        return Err(io::Error::from(io::ErrorKind::Unsupported));
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}
