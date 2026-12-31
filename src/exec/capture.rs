//! Process-level stdout capture used by `$(...)` substitution.
//!
//! Redirection is done at the file-descriptor level so both builtins (which
//! write via `Shell::emit`) and external children are captured. A memfd is
//! used instead of a pipe so a command that writes more than the pipe buffer
//! never deadlocks the in-process evaluator.

use std::ffi::CString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use crate::lang::value::RshError;
use crate::shell::Shell;

fn create_memfd() -> Result<File, RshError> {
    let name = CString::new("rsh-capture").expect("static name has no nul");
    // SAFETY: plain libc call with a valid C string.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(RshError::new(format!(
            "cannot create capture buffer: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: memfd_create returned a fresh owned descriptor.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn dup_fd(fd: i32) -> Result<OwnedFd, RshError> {
    // SAFETY: fcntl duplicates an existing descriptor; we own the result.
    let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if dup < 0 {
        return Err(RshError::new(format!(
            "cannot save fd {fd}: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: fcntl returned a fresh owned descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(dup) })
}

/// Restores stdout when dropped, including on error returns.
struct StdoutGuard {
    saved: OwnedFd,
}

impl Drop for StdoutGuard {
    fn drop(&mut self) {
        let _ = std::io::stdout().flush();
        // SAFETY: dup2 restores the saved descriptor; both fds are valid.
        unsafe {
            libc::dup2(self.saved.as_raw_fd(), libc::STDOUT_FILENO);
        }
    }
}

/// Run `f` with process stdout redirected into a memory buffer and return
/// `(f's result, captured text)`. Trailing newlines are preserved; callers
/// strip them according to shell semantics.
pub fn capture_stdout<T>(
    shell: &mut Shell,
    f: impl FnOnce(&mut Shell) -> Result<T, RshError>,
) -> Result<(T, String), RshError> {
    let _ = std::io::stdout().flush();
    let saved = dup_fd(libc::STDOUT_FILENO)?;
    let mut mem = create_memfd()?;
    // SAFETY: redirect fd 1 to the memfd for the duration of the guard.
    if unsafe { libc::dup2(mem.as_raw_fd(), libc::STDOUT_FILENO) } < 0 {
        return Err(RshError::new(format!(
            "cannot redirect stdout: {}",
            std::io::Error::last_os_error()
        )));
    }
    let guard = StdoutGuard { saved };

    // Builtins write to `output_capture` when it is set (we may be nested
    // inside another builtin's redirection). Capture them in the fd instead.
    let previous_capture = shell.output_capture.take();
    let result = f(shell);
    let _ = std::io::stdout().flush();
    drop(guard);
    shell.output_capture = previous_capture;

    mem.seek(SeekFrom::Start(0))
        .map_err(|e| RshError::new(format!("capture seek: {e}")))?;
    let mut text = String::new();
    let mut bytes = Vec::new();
    mem.read_to_end(&mut bytes)
        .map_err(|e| RshError::new(format!("capture read: {e}")))?;
    text.push_str(&String::from_utf8_lossy(&bytes));
    let value = result?;
    Ok((value, text))
}

/// Restores stderr when dropped, including on error returns.
struct StderrGuard {
    saved: OwnedFd,
}

impl Drop for StderrGuard {
    fn drop(&mut self) {
        let _ = std::io::stderr().flush();
        // SAFETY: dup2 restores the saved descriptor; both fds are valid.
        unsafe {
            libc::dup2(self.saved.as_raw_fd(), libc::STDERR_FILENO);
        }
    }
}

/// Capture process stderr while running `f` (used to honor `2>`/`2>&1` on
/// builtins, whose diagnostics are written with eprintln!).
pub fn capture_stderr<T>(f: impl FnOnce() -> T) -> Result<(T, String), RshError> {
    let _ = std::io::stderr().flush();
    let saved = dup_fd(libc::STDERR_FILENO)?;
    let mut mem = create_memfd()?;
    // SAFETY: redirect fd 2 to the memfd for the duration of the guard.
    if unsafe { libc::dup2(mem.as_raw_fd(), libc::STDERR_FILENO) } < 0 {
        return Err(RshError::new(format!(
            "cannot redirect stderr: {}",
            std::io::Error::last_os_error()
        )));
    }
    let guard = StderrGuard { saved };
    let result = f();
    let _ = std::io::stderr().flush();
    drop(guard);

    mem.seek(SeekFrom::Start(0))
        .map_err(|e| RshError::new(format!("capture seek: {e}")))?;
    let mut bytes = Vec::new();
    mem.read_to_end(&mut bytes)
        .map_err(|e| RshError::new(format!("capture read: {e}")))?;
    Ok((result, String::from_utf8_lossy(&bytes).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_builtin_and_restores_stdout() {
        let mut shell = Shell::new(false);
        let (_, text) = capture_stdout(&mut shell, |shell| {
            shell.emit("hello\n");
            Ok(())
        })
        .unwrap();
        assert!(text.contains("hello"));
        let (_, empty) = capture_stdout(&mut shell, |shell| {
            let _ = shell;
            Ok(())
        })
        .unwrap();
        assert!(!empty.contains("hello"));
    }
}
