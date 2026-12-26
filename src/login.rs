//! Login-shell environment bridge.
//!
//! On Arch and most Linux systems, `/etc/profile`, `~/.bash_profile` and
//! `~/.bashrc` are written for bash/POSIX shells. They commonly set `PATH`,
//! `JAVA_HOME`, toolchain locations and locale variables. When `rsh` is used
//! as a login shell it cannot parse those files itself, so it asks the system
//! bash (if installed) to run its normal login+interactive startup once,
//! captures the resulting exported environment, and imports it before any
//! rsh rc file or command runs.
//!
//! This runs for login shells (`argv[0]` starting with `-`, or `-l` /
//! `--login`) and for interactive shells (many graphical terminals start a
//! non-login shell, which would otherwise miss `~/.bashrc` PATH/JAVA_HOME
//! additions), on the main thread before the editor/worker threads exist. It
//! is skipped in non-interactive `-c`/script modes to keep them fast. If bash
//! is missing, the profile fails, or startup takes too long, the inherited
//! environment is kept unchanged and rsh continues normally.

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const MARKER: &str = "__RSH_LOGIN_ENV__";
const IMPORTED_MARKER: &str = "__RSH_PROFILE_ENV_IMPORTED";
const PROFILE_TIMEOUT: Duration = Duration::from_millis(4000);

/// Import the environment produced by the system bash login profiles.
/// Called once at startup for login and interactive shells; silently keeps
/// the inherited environment if anything goes wrong. A marker variable stops
/// nested rsh processes in the same session from running the helper again.
pub fn import_profile_environment() {
    if std::env::var_os(IMPORTED_MARKER).is_some() {
        return;
    }
    if let Some(vars) = capture_profile_environment() {
        apply_environment(vars);
        // SAFETY: main thread during startup, before editor/worker threads.
        unsafe {
            std::env::set_var(IMPORTED_MARKER, "1");
        }
    }
}

fn find_bash() -> Option<&'static str> {
    ["/bin/bash", "/usr/bin/bash"]
        .into_iter()
        .find(|path| Path::new(path).is_file())
}

fn env_command() -> &'static str {
    if Path::new("/usr/bin/env").is_file() {
        "/usr/bin/env"
    } else {
        "env"
    }
}

fn capture_profile_environment() -> Option<Vec<(OsString, OsString)>> {
    let bash = find_bash()?;
    let script = format!("builtin printf '{MARKER}'; {} -0", env_command());
    let mut cmd = Command::new(bash);
    cmd.args(["--login", "-i", "-c", &script])
        // Let profile scripts that invoke "$SHELL" run bash, not this rsh
        // helper again. SHELL itself is not imported back (see below).
        .env("SHELL", bash)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and nothing else runs between fork
    // and exec. It detaches the helper from the controlling terminal (so an
    // interactive bash never tries to grab the tty or stop on SIGTTIN/SIGTTOU
    // while rsh owns it) and puts it in its own session/process group, so a
    // timeout can kill the whole startup tree.
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setsid();
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    let pid = child.id() as i32;
    let mut stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    // Reader thread sends the captured bytes instead of joining it directly:
    // a background process spawned by a profile could keep the pipe open
    // after bash exits, and startup must never block on that.
    let _reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = tx.send(buf);
    });

    let kill_tree = |child: &mut std::process::Child| {
        // SAFETY: negative pid targets the process group created above.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    };

    let deadline = Instant::now() + PROFILE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = rx.recv_timeout(Duration::from_millis(500)).ok()?;
                if !status.success() && !out.windows(MARKER.len()).any(|w| w == MARKER.as_bytes()) {
                    return None;
                }
                return parse_profile_environment(&out);
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_tree(&mut child);
                    return None;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                kill_tree(&mut child);
                return None;
            }
        }
    }
}

/// Parse `marker` followed by NUL-separated `KEY=VALUE` entries (the output of
/// `env -0`). Text before the last marker is ignored because profile scripts
/// may print greetings.
fn parse_profile_environment(out: &[u8]) -> Option<Vec<(OsString, OsString)>> {
    let marker = MARKER.as_bytes();
    let index = out.windows(marker.len()).rposition(|w| w == marker)?;
    let data = &out[index + marker.len()..];
    let mut vars: Vec<(OsString, OsString)> = Vec::new();
    for entry in data.split(|b| *b == 0) {
        if entry.is_empty() {
            continue;
        }
        let Some(eq) = entry.iter().position(|b| *b == b'=') else {
            continue;
        };
        if eq == 0 {
            continue;
        }
        let key = OsString::from_vec(entry[..eq].to_vec());
        let value = OsString::from_vec(entry[eq + 1..].to_vec());
        vars.push((key, value));
    }
    if vars.is_empty() { None } else { Some(vars) }
}

fn apply_environment(vars: Vec<(OsString, OsString)>) {
    for (key, value) in vars {
        // SHLVL belongs to the helper shell; '_' is the helper's last command;
        // SHELL is kept from the real login environment (set to rsh by
        // login(1)/sshd, or left as inherited) instead of the helper's bash.
        if key == "SHLVL" || key == "_" || key == "SHELL" {
            continue;
        }
        // SAFETY: called on the main thread during startup, before the
        // interactive editor or prompt worker threads are created, so no
        // other thread is reading the process environment.
        unsafe {
            std::env::set_var(key, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(vars: &[(OsString, OsString)]) -> Vec<(String, String)> {
        vars.iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.to_string_lossy().into_owned(),
                )
            })
            .collect()
    }

    #[test]
    fn parses_env_after_marker_ignoring_profile_banner() {
        let raw = b"welcome banner\nstill banner\n__RSH_LOGIN_ENV__PATH=/usr/bin:/bin\0JAVA_HOME=/opt/jdk\0EQ=a=b=c\0SHLVL=2\0\0";
        let vars = pairs(&parse_profile_environment(raw).unwrap());
        assert_eq!(
            vars,
            vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("JAVA_HOME".into(), "/opt/jdk".into()),
                ("EQ".into(), "a=b=c".into()),
                ("SHLVL".into(), "2".into()),
            ]
        );
    }

    #[test]
    fn last_marker_wins_and_bad_entries_are_skipped() {
        let raw = b"__RSH_LOGIN_ENV__OLD=1\0__RSH_LOGIN_ENV__=bad\0NOEQUALS\0GOOD=yes\0\0";
        let vars = pairs(&parse_profile_environment(raw).unwrap());
        assert_eq!(vars, vec![("GOOD".into(), "yes".into())]);
    }

    #[test]
    fn missing_marker_or_empty_env_returns_none() {
        assert!(parse_profile_environment(b"PATH=/bin\0").is_none());
        assert!(parse_profile_environment(b"__RSH_LOGIN_ENV__").is_none());
        assert!(parse_profile_environment(b"__RSH_LOGIN_ENV__\0\0").is_none());
    }

    #[test]
    fn bash_is_available_on_linux_test_hosts() {
        // Not a hard requirement at runtime (rsh falls back to the inherited
        // environment), but the login bridge needs bash.
        assert!(find_bash().is_some());
    }
}
