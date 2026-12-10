//! The small OS boundary needed to start a child on its own controlling terminal.
use std::{
    fs::File,
    io,
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, Command, Stdio},
};

pub(crate) struct PtyChild(Option<Child>);
impl Drop for PtyChild {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            let _ = nix::sys::signal::killpg(
                nix::unistd::Pid::from_raw(child.id() as i32),
                nix::sys::signal::Signal::SIGKILL,
            );
            let _ = child.wait();
        }
    }
}

/// Called only on the transport worker, for close and replacement alike. It is the
/// existing process termination policy with HUP as its request: closing the master asks
/// the group to end, the same grace follows, and the group is then killed as
/// `ProcessGroupTermination` escalates. The grace is one wait, not a polling or retry
/// interval. The leader stays unreaped until the kill, so its group id cannot be reused.
/// A terminal that ignores HUP or exceeds the grace can leave a remote terminal behind;
/// so can one that ignores daemon-death HUP or stays alive after its remote command ends.
pub(crate) fn close((mut owned, master): (PtyChild, File)) -> io::Result<()> {
    drop(master);
    std::thread::sleep(crate::direct_effect::SUBPROCESS_TERMINATION_GRACE);
    let child = owned.0.as_mut().expect("owned PTY child");
    match crate::direct_effect::signal_process_group(child.id(), true) {
        Err(error)
            if error.kind() == io::ErrorKind::PermissionDenied && child.try_wait()?.is_some() => {}
        result => result?,
    }
    child.wait()?;
    owned.0.take();
    Ok(())
}

fn winsize(size: crate::harness_session::TerminalSize) -> nix::pty::Winsize {
    nix::pty::Winsize {
        ws_row: size.rows.get(),
        ws_col: size.cols.get(),
        ws_xpixel: 0,
        ws_ypixel: 0,
    }
}

pub(crate) fn resize(master: &File, size: crate::harness_session::TerminalSize) -> io::Result<()> {
    if unsafe { nix::libc::ioctl(master.as_raw_fd(), nix::libc::TIOCSWINSZ, &winsize(size)) } == -1
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn spawn_gated(
    mut command: Command,
    size: crate::harness_session::TerminalSize,
    cancel_gate: Option<&crate::harness_session::SessionCancelGate>,
) -> Result<(PtyChild, File), Option<io::Error>> {
    let pty = nix::pty::openpty(Some(&winsize(size)), None)
        .map_err(io::Error::from)
        .map_err(Some)?;
    for descriptor in [&pty.master, &pty.slave] {
        nix::fcntl::fcntl(
            descriptor,
            nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::FD_CLOEXEC),
        )
        .map_err(io::Error::from)
        .map_err(Some)?;
    }
    let slave = File::from(pty.slave);
    command
        .stdin(Stdio::from(slave.try_clone().map_err(Some)?))
        .stdout(Stdio::from(slave.try_clone().map_err(Some)?))
        .stderr(Stdio::from(slave));
    unsafe {
        command.pre_exec(|| {
            if nix::libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            if nix::libc::ioctl(0, nix::libc::TIOCSCTTY as _, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let master = File::from(pty.master);
    nix::fcntl::fcntl(
        &master,
        nix::fcntl::FcntlArg::F_SETFL(nix::fcntl::OFlag::O_NONBLOCK),
    )
    .map_err(io::Error::from)
    .map_err(Some)?;
    let mut spawn_child = || command.spawn().map_err(Some);
    let spawned = match cancel_gate {
        Some(gate) => gate.spawn_unless_cancelled(|| None, spawn_child)?,
        None => spawn_child()?,
    };
    Ok((PtyChild(Some(spawned)), master))
}
