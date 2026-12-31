//! PTY harness for interactive integration tests. Spawns the real binary on a
//! pseudo-terminal with an isolated HOME and history file.

#![allow(dead_code)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nix::pty::{Winsize, openpty};

/// Strip ANSI CSI/OSC sequences, carriage returns and other control noise,
/// leaving readable terminal text for assertions.
pub fn clean_terminal(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                match chars.peek() {
                    Some('[') => {
                        chars.next();
                        // CSI: parameters/intermediates then a final byte.
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                    }
                    Some(']') => {
                        chars.next();
                        // OSC: terminated by BEL or ST (ESC \).
                        while let Some(c) = chars.next() {
                            if c == '\x07' {
                                break;
                            }
                            if c == '\x1b' && chars.peek() == Some(&'\\') {
                                chars.next();
                                break;
                            }
                        }
                    }
                    Some('(') | Some(')') | Some('7') | Some('8') | Some('=') | Some('>') => {
                        // Two-character escape (charset, DECSC/DECRC, keypad).
                        chars.next();
                    }
                    _ => {}
                }
            }
            '\r' => {}
            '\n' => out.push('\n'),
            '\x08' => {
                out.pop();
            }
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

pub struct PtyShell {
    pub child: Child,
    master: File,
    output: Arc<Mutex<Vec<u8>>>,
    reader: Option<JoinHandle<()>>,
    pub home: tempfile::TempDir,
    pub cwd: PathBuf,
    exited: Option<ExitStatus>,
}

impl PtyShell {
    /// Start the interactive shell in `repo_cwd` (or an empty temp dir when
    /// `repo_cwd` is None) with an isolated HOME and optional rc contents.
    pub fn spawn(repo_cwd: Option<&Path>, rc: Option<&str>, extra_env: &[(&str, &str)]) -> Self {
        Self::spawn_custom(repo_cwd, rc, extra_env, &[], &[])
    }

    /// Like `spawn`, but also writes `extra_files` into HOME, sets `rc` if
    /// given, and passes command-line `args` to the shell (e.g. `-l`).
    pub fn spawn_custom(
        repo_cwd: Option<&Path>,
        rc: Option<&str>,
        extra_env: &[(&str, &str)],
        args: &[&str],
        extra_files: &[(&str, &str)],
    ) -> Self {
        let home = tempfile::tempdir().expect("temp home");
        for (name, contents) in extra_files {
            let path = home.path().join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(path, contents).expect("write extra rc file");
        }
        if let Some(rc) = rc {
            std::fs::write(home.path().join(".rshrc"), rc).expect("write rc");
        }
        let cwd = match repo_cwd {
            Some(p) => p.to_path_buf(),
            None => {
                let d = tempfile::tempdir().expect("temp cwd");
                // Keep the directory alive for the test lifetime via home? Use
                // a separate TempDir leaked into a path inside home.
                let path = home.path().join("work");
                std::fs::create_dir_all(&path).unwrap();
                drop(d);
                path
            }
        };
        if !cwd.exists() {
            std::fs::create_dir_all(&cwd).unwrap();
        }
        let history = home.path().join("history/history");
        let ws = Winsize {
            ws_row: 30,
            ws_col: 120,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let pty = openpty(Some(&ws), None).expect("openpty");
        let master = File::from(pty.master);
        let slave = pty.slave;
        let slave_fd: RawFd = slave.as_raw_fd();
        let master_fd: RawFd = master.as_raw_fd();

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rsh"));
        cmd.args(args)
            .current_dir(&cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env("HOME", home.path())
            .env("RSH_HISTORY_FILE", &history)
            .env("TERM", "xterm-256color")
            .env("NO_COLOR", "1")
            .env_remove("COLORTERM")
            .env_remove("SSH_CONNECTION")
            .env_remove("SSH_TTY")
            .env_remove("VIRTUAL_ENV");
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        // SAFETY: the closure runs between fork and exec and only uses
        // async-signal-safe syscalls.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::ioctl(slave_fd, libc::TIOCSCTTY as libc::c_ulong, 0) == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::dup2(slave_fd, 0) == -1
                    || libc::dup2(slave_fd, 1) == -1
                    || libc::dup2(slave_fd, 2) == -1
                {
                    return Err(std::io::Error::last_os_error());
                }
                if slave_fd > 2 {
                    libc::close(slave_fd);
                }
                if master_fd > 2 {
                    libc::close(master_fd);
                }
                for sig in [
                    libc::SIGPIPE,
                    libc::SIGINT,
                    libc::SIGQUIT,
                    libc::SIGTSTP,
                    libc::SIGTTIN,
                    libc::SIGTTOU,
                ] {
                    libc::signal(sig, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let child = cmd.spawn().expect("spawn rsh in pty");
        drop(slave); // parent no longer needs the slave side

        let output = Arc::new(Mutex::new(Vec::new()));
        let read_fd = master.try_clone().expect("clone master");
        let mut responder = master.try_clone().expect("clone master for responses");
        let output_reader = output.clone();
        let reader = thread::spawn(move || {
            let mut file = read_fd;
            let mut buf = [0u8; 4096];
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        output_reader
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .extend_from_slice(&buf[..n]);
                        // Act like a terminal and answer cursor-position
                        // queries (DSR) so reedline's startup paint does not
                        // wait for a timeout.
                        if buf[..n].windows(4).any(|w| w == b"\x1b[6n") {
                            let _ = responder.write_all(b"\x1b[1;1R");
                            let _ = responder.flush();
                        }
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            child,
            master,
            output,
            reader: Some(reader),
            home,
            cwd,
            exited: None,
        }
    }

    pub fn home_path(&self) -> &Path {
        self.home.path()
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.master.write_all(bytes).expect("write to pty");
        self.master.flush().expect("flush pty");
    }

    pub fn send(&mut self, text: &str) {
        self.write_bytes(text.as_bytes());
    }

    pub fn send_line(&mut self, text: &str) {
        self.send(text);
        self.write_bytes(b"\r");
    }

    pub fn ctrl_c(&mut self) {
        self.write_bytes(&[0x03]);
    }

    pub fn ctrl_z(&mut self) {
        self.write_bytes(&[0x1a]);
    }

    pub fn tab(&mut self) {
        self.write_bytes(b"\t");
    }

    pub fn enter(&mut self) {
        self.write_bytes(b"\r");
    }

    pub fn esc(&mut self) {
        self.write_bytes(&[0x1b]);
    }

    fn raw_bytes(&self) -> Vec<u8> {
        self.output
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    pub fn raw(&self) -> String {
        String::from_utf8_lossy(&self.raw_bytes()).into_owned()
    }

    /// Cleaned terminal text accumulated so far.
    pub fn text(&self) -> String {
        clean_terminal(&self.raw())
    }

    /// Byte offset into the raw output stream, used to inspect only output
    /// produced after this point without being affected by redraws earlier on.
    pub fn mark(&self) -> usize {
        self.output.lock().unwrap_or_else(|p| p.into_inner()).len()
    }

    pub fn wait_until<F: Fn(&str) -> bool>(&self, pred: F, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if pred(&self.text()) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Wait until `needle` appears in output produced after `mark`.
    pub fn wait_for_after(&self, mark: usize, needle: &str, timeout: Duration) -> bool {
        self.wait_until(|_| self.since(mark).contains(needle), timeout)
    }

    pub fn wait_for<F: Fn(&str) -> bool>(&self, mark: usize, pred: F, timeout: Duration) -> bool {
        self.wait_until(
            |_| {
                let s = self.since(mark);
                !s.is_empty() && pred(&s)
            },
            timeout,
        )
    }

    /// Wait for the default prompt indicator after a mark. Note that a redraw
    /// of the line being typed also includes the prompt, so this is only a
    /// reliable "command finished" signal when no input was typed meanwhile.
    pub fn wait_prompt_after(&self, mark: usize, timeout: Duration) -> bool {
        self.wait_for_after(mark, "» ", timeout)
    }

    pub fn wait_initial_prompt(&self, timeout: Duration) -> bool {
        self.wait_until(|t| t.contains("» "), timeout)
    }

    /// Cleaned text produced after a raw byte offset.
    pub fn since(&self, mark: usize) -> String {
        let raw = self.raw_bytes();
        let slice = if mark <= raw.len() {
            &raw[mark..]
        } else {
            &raw[..]
        };
        clean_terminal(&String::from_utf8_lossy(slice))
    }

    pub fn try_exit(&mut self, timeout: Duration) -> Option<ExitStatus> {
        if let Some(status) = self.exited {
            return Some(status);
        }
        let deadline = Instant::now() + timeout;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.exited = Some(status);
                    if let Some(h) = self.reader.take() {
                        let _ = h.join();
                    }
                    return Some(status);
                }
                Ok(None) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                Err(_) => return None,
            }
        }
    }

    /// Exit the interactive shell cleanly and return the exit status.
    pub fn finish(mut self) -> ExitStatus {
        if self.exited.is_none() {
            self.send_line("exit 0");
            if let Some(status) = self.try_exit(Duration::from_secs(3)) {
                return status;
            }
            let _ = self.child.kill();
        }
        self.child.wait().unwrap_or_else(|_| {
            self.exited.unwrap_or_else(|| {
                // Should be unreachable; fabricate nothing, just wait.
                std::process::Command::new("true").status().unwrap()
            })
        })
    }

    pub fn kill(&mut self) {
        if self.exited.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for PtyShell {
    fn drop(&mut self) {
        if self.exited.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        if let Some(h) = self.reader.take() {
            let _ = h.join();
        }
    }
}
