//! Slow prompt facts: git repository state and battery. These are computed on
//! a worker thread so the prompt never blocks on them.

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Parsed `git status --porcelain=v2 --branch --show-stash` information.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GitInfo {
    pub branch: String,
    /// True when HEAD is detached; the renderer then shows the short oid.
    pub detached: bool,
    pub oid: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub conflicts: usize,
    pub stash: usize,
    pub upstream: Option<String>,
}

impl GitInfo {
    pub fn is_dirty(&self) -> bool {
        self.staged + self.unstaged + self.untracked + self.conflicts > 0
    }

    pub fn total_changes(&self) -> usize {
        self.staged + self.unstaged + self.untracked + self.conflicts
    }

    /// Short label for the branch (or `HEAD@<oid>` when detached).
    pub fn label(&self) -> String {
        if self.detached {
            match &self.oid {
                Some(oid) if oid.len() >= 7 => format!("HEAD@{}", &oid[..7]),
                _ => "HEAD".to_string(),
            }
        } else if self.branch.is_empty() {
            "HEAD".to_string()
        } else {
            self.branch.clone()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryInfo {
    /// 0..=100
    pub capacity: u8,
    /// sysfs status string: Charging, Discharging, Full, ...
    pub status: String,
    pub charging: bool,
}

struct GitOutput {
    success: bool,
    stdout: Vec<u8>,
}

const GIT_STATUS_ARGS: &[&str] = &[
    "--no-optional-locks",
    "status",
    "--porcelain=v2",
    "--branch",
    "--show-stash",
];

/// Find an executable named `program` using a PATH snapshot instead of the
/// process environment. Used by the prompt worker so it never calls `getenv`
/// while the main thread may be mutating exported variables.
pub fn find_program_in_env(program: &str, env: &[(OsString, OsString)]) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return is_executable_file(&path).then_some(path);
    }
    let path_var = env
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone())?;
    for dir in std::env::split_paths(&path_var) {
        let dir = if dir.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            dir
        };
        let candidate = dir.join(program);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn run_git_with(
    program: &Path,
    env: Option<&[(OsString, OsString)]>,
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
) -> Option<GitOutput> {
    let mut cmd = Command::new(program);
    if let Some(env) = env {
        // Explicit environment: no read of the parent's (possibly mutating)
        // environment is needed in this worker thread.
        cmd.env_clear();
        cmd.envs(env.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    cmd.arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Put git in its own process group so a timeout can kill the whole tree
    // (e.g. a hanging hook or wrapper script) and unblock the pipe reader.
    // SAFETY: setpgid is async-signal-safe and the closure performs nothing
    // else between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            let _ = libc::setpgid(0, 0);
            Ok(())
        });
    }
    let mut child = cmd.spawn().ok()?;
    let pid = child.id() as i32;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        buf
    });
    let kill_tree = |child: &mut std::process::Child| {
        // SAFETY: kill(-pid, SIGKILL) targets the group created above.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let out = reader.join().unwrap_or_default();
                return Some(GitOutput {
                    success: status.success(),
                    stdout: out,
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_tree(&mut child);
                    let _ = reader.join();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(_) => {
                kill_tree(&mut child);
                let _ = reader.join();
                return None;
            }
        }
    }
}

fn run_git(cwd: &Path, args: &[&str], timeout: Duration) -> Option<GitOutput> {
    run_git_with(Path::new("git"), None, cwd, args, timeout)
}

/// Query git for repository state on the calling thread. Returns `None` outside
/// a repository, when git is missing, or when it takes longer than the timeout.
pub fn git_info(cwd: &Path) -> Option<GitInfo> {
    git_info_with_timeout(cwd, Duration::from_millis(2000))
}

pub fn git_info_with_timeout(cwd: &Path, timeout: Duration) -> Option<GitInfo> {
    let out = run_git(cwd, GIT_STATUS_ARGS, timeout)?;
    if !out.success {
        return None;
    }
    parse_porcelain_v2(&String::from_utf8_lossy(&out.stdout))
}

/// Like `git_info`, but runs an explicitly resolved `git` binary with an
/// explicit environment snapshot. This is the variant used by the prompt
/// worker thread.
pub fn git_info_with_env(
    cwd: &Path,
    timeout: Duration,
    git_program: &Path,
    env: &[(OsString, OsString)],
) -> Option<GitInfo> {
    let out = run_git_with(git_program, Some(env), cwd, GIT_STATUS_ARGS, timeout)?;
    if !out.success {
        return None;
    }
    parse_porcelain_v2(&String::from_utf8_lossy(&out.stdout))
}

/// Parse porcelain v2 output with `--branch --show-stash`.
pub fn parse_porcelain_v2(text: &str) -> Option<GitInfo> {
    let mut info = GitInfo::default();
    let mut saw_header = false;
    for line in text.lines() {
        // Record headers (they are the only lines with a leading '# ').
        if let Some(rest) = line.strip_prefix("# ") {
            saw_header = true;
            if let Some(v) = rest.strip_prefix("branch.oid ") {
                let v = v.trim();
                if v != "(initial)" {
                    info.oid = Some(v.to_string());
                }
            } else if let Some(v) = rest.strip_prefix("branch.head ") {
                let v = v.trim();
                if v == "(detached)" {
                    info.detached = true;
                    info.branch = "HEAD".into();
                } else {
                    info.detached = false;
                    info.branch = v.to_string();
                }
            } else if let Some(v) = rest.strip_prefix("branch.upstream ") {
                info.upstream = Some(v.trim().to_string());
            } else if let Some(v) = rest.strip_prefix("branch.ab ") {
                for token in v.split_whitespace() {
                    if let Some(n) = token.strip_prefix('+') {
                        info.ahead = n.parse().unwrap_or(0);
                    } else if let Some(n) = token.strip_prefix('-') {
                        info.behind = n.parse().unwrap_or(0);
                    }
                }
            } else if let Some(v) = rest.strip_prefix("stash ") {
                info.stash = v.trim().parse().unwrap_or(0);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("1 ") {
            // 1 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <path>
            if let Some(xy) = rest.split_whitespace().next() {
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                if x != '.' {
                    info.staged += 1;
                }
                if y != '.' {
                    info.unstaged += 1;
                }
            }
        } else if let Some(rest) = line.strip_prefix("2 ") {
            // 2 <XY> <sub> <mH> <mI> <mW> <hH> <hI> <X><score> <path>
            if let Some(xy) = rest.split_whitespace().next() {
                let mut chars = xy.chars();
                let x = chars.next().unwrap_or('.');
                let y = chars.next().unwrap_or('.');
                if x != '.' {
                    info.staged += 1;
                }
                if y != '.' {
                    info.unstaged += 1;
                }
            }
        } else if line.starts_with("u ") {
            info.conflicts += 1;
        } else if line.starts_with("? ") {
            info.untracked += 1;
        }
        // "! " ignored files are not counted.
    }
    if !saw_header {
        return None;
    }
    if info.branch.is_empty() {
        info.branch = "HEAD".into();
    }
    Some(info)
}

/// Read the first battery from sysfs. Cheap enough to refresh on every prompt
/// request, but still done on the worker thread.
pub fn battery_info() -> Option<BatteryInfo> {
    battery_info_from(Path::new("/sys/class/power_supply"))
}

pub fn battery_info_from(base: &Path) -> Option<BatteryInfo> {
    let entries = std::fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        let Ok(kind) = std::fs::read_to_string(dir.join("type")) else {
            continue;
        };
        if kind.trim() != "Battery" {
            continue;
        }
        let Ok(cap) = std::fs::read_to_string(dir.join("capacity")) else {
            continue;
        };
        let Ok(capacity) = cap.trim().parse::<u8>() else {
            continue;
        };
        let status = std::fs::read_to_string(dir.join("status"))
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let charging = status.eq_ignore_ascii_case("Charging");
        return Some(BatteryInfo {
            capacity: capacity.min(100),
            status,
            charging,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_clean_branch_with_ahead_behind() {
        let text = "\
# branch.oid de2f065cf856a12a1487a624aba7b3aea0d15ee4
# branch.head main
# branch.upstream origin/main
# branch.ab +2 -1
";
        let g = parse_porcelain_v2(text).unwrap();
        assert_eq!(g.branch, "main");
        assert!(!g.detached);
        assert_eq!(g.ahead, 2);
        assert_eq!(g.behind, 1);
        assert!(!g.is_dirty());
        assert_eq!(g.label(), "main");
        assert_eq!(g.upstream.as_deref(), Some("origin/main"));
    }

    #[test]
    fn parses_worktree_changes_and_stash() {
        let text = "\
# branch.oid abcdef1234567890
# branch.head feature/x
# branch.ab +0 -0
# stash 3
1 M. N... 100644 100644 100644 aaa bbb staged.rs
1 .M N... 100644 100644 100644 aaa bbb unstaged.rs
1 MM N... 100644 100644 100644 aaa bbb both.rs
2 R. N... 100644 100644 100644 aaa bbb R100 new.rs\told.rs
u UU N... 100644 100644 100644 100644 aaa bbb ccc conflict.rs
? untracked.txt
! ignored.log
";
        let g = parse_porcelain_v2(text).unwrap();
        assert_eq!(g.branch, "feature/x");
        assert_eq!(g.staged, 3);
        assert_eq!(g.unstaged, 2);
        assert_eq!(g.conflicts, 1);
        assert_eq!(g.untracked, 1);
        assert_eq!(g.stash, 3);
        assert!(g.is_dirty());
        assert_eq!(g.total_changes(), 7);
    }

    #[test]
    fn parses_detached_head_and_initial_repo() {
        let g = parse_porcelain_v2(
            "# branch.oid (initial)\n# branch.head (detached)\n# branch.ab +0 -0\n",
        )
        .unwrap();
        assert!(g.detached);
        assert_eq!(g.label(), "HEAD");
        let g = parse_porcelain_v2("# branch.oid 0123456789abcdef\n# branch.head (detached)\n")
            .unwrap();
        assert_eq!(g.label(), "HEAD@0123456");
        assert!(parse_porcelain_v2("not git output").is_none());
    }

    #[test]
    fn detects_real_repo_state() {
        // The crate repository itself is a git repo; this should succeed and
        // report a branch unless detached.
        let cwd = std::env::current_dir().unwrap();
        let g = git_info_with_timeout(&cwd, Duration::from_secs(3)).unwrap();
        assert!(!g.branch.is_empty());
        // Outside a repo (tempdir) returns None.
        let dir = tempfile::tempdir().unwrap();
        assert!(git_info(dir.path()).is_none());
    }

    #[test]
    fn fake_battery_directory_parses() {
        let dir = tempfile::tempdir().unwrap();
        let bat = dir.path().join("BAT0");
        std::fs::create_dir(&bat).unwrap();
        std::fs::write(bat.join("type"), "Battery\n").unwrap();
        std::fs::write(bat.join("capacity"), "87\n").unwrap();
        std::fs::write(bat.join("status"), "Charging\n").unwrap();
        let b = battery_info_from(dir.path()).unwrap();
        assert_eq!(b.capacity, 87);
        assert!(b.charging);
        // AC adapters only -> None.
        let dir2 = tempfile::tempdir().unwrap();
        let ac = dir2.path().join("AC");
        std::fs::create_dir(&ac).unwrap();
        std::fs::write(ac.join("type"), "Mains\n").unwrap();
        assert!(battery_info_from(dir2.path()).is_none());
        assert!(battery_info_from(Path::new("/definitely/not/here")).is_none());
    }
}
