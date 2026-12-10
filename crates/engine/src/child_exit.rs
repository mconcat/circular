use std::io;

pub(crate) fn observe_exit(pid: u32) -> io::Result<()> {
    let mut info = std::mem::MaybeUninit::<nix::libc::siginfo_t>::uninit();
    loop {
        let status = unsafe {
            nix::libc::waitid(
                nix::libc::P_PID,
                pid,
                info.as_mut_ptr(),
                nix::libc::WEXITED | nix::libc::WNOWAIT,
            )
        };
        if status == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
