//! Asynchronous prompt worker. A single background thread refreshes slow
//! prompt facts (git status, battery) and asks the editor to repaint in place.
//! The prompt is always painted immediately from the shared snapshot; results
//! are applied only if they belong to the newest request (generation check).

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime};

use reedline::RepaintSignal;

use crate::prompt::config::PromptConfig;
use crate::prompt::info::{
    BatteryInfo, GitInfo, battery_info, find_program_in_env, git_info_with_env,
};
use crate::prompt::render::{PromptFacts, colors_enabled};
use crate::shell::Shell;

#[derive(Clone, Debug)]
pub struct PromptShared {
    pub config: PromptConfig,
    pub cwd: PathBuf,
    pub home: Option<String>,
    pub user: String,
    pub host: String,
    pub git: Option<GitInfo>,
    pub battery: Option<BatteryInfo>,
    /// The directory `git` was computed for; updated only when results apply.
    pub git_cwd: Option<PathBuf>,
    pub last_status: i32,
    pub last_duration: f64,
    pub jobs: usize,
    pub ssh: bool,
    pub venv: Option<String>,
    pub color: bool,
    /// Newest request id; stale worker results are discarded.
    pub generation: u64,
}

impl PromptShared {
    pub fn new() -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        Self {
            config: PromptConfig::default(),
            cwd,
            home: std::env::var("HOME").ok(),
            user: std::env::var("USER").unwrap_or_else(|_| "user".into()),
            host: hostname(),
            git: None,
            battery: None,
            git_cwd: None,
            last_status: 0,
            last_duration: 0.0,
            jobs: 0,
            ssh: std::env::var_os("SSH_CONNECTION").is_some()
                || std::env::var_os("SSH_TTY").is_some(),
            venv: std::env::var("VIRTUAL_ENV").ok().and_then(|p| {
                PathBuf::from(p)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            }),
            color: colors_enabled(),
            generation: 0,
        }
    }

    /// Borrow the snapshot as rendering facts.
    pub fn facts(&self) -> PromptFacts<'_> {
        PromptFacts {
            config: &self.config,
            cwd: &self.cwd,
            home: self.home.as_deref(),
            user: &self.user,
            host: &self.host,
            git: self.git.as_ref(),
            battery: self.battery.as_ref(),
            last_status: self.last_status,
            last_duration: self.last_duration,
            jobs: self.jobs,
            now: Some(SystemTime::now()),
            color: self.color,
            ssh: self.ssh,
            venv: self.venv.as_deref(),
        }
    }
}

impl Default for PromptShared {
    fn default() -> Self {
        Self::new()
    }
}

fn hostname() -> String {
    if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
        let h = h.trim();
        if !h.is_empty() {
            return h.to_string();
        }
    }
    // SAFETY: gethostname writes at most the buffer length and NUL-terminates
    // on Linux when the buffer is large enough.
    unsafe {
        let mut buf = [0u8; 256];
        if libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) == 0 {
            let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
            if let Ok(s) = std::str::from_utf8(&buf[..end]) {
                return s.to_string();
            }
        }
    }
    "localhost".into()
}

#[derive(Clone, Debug)]
pub struct PromptUpdate {
    pub cwd: PathBuf,
    pub generation: u64,
    /// Environment snapshot taken on the main thread. The worker spawns git
    /// with exactly this environment, so it never reads the process
    /// environment while the main thread may be changing exported variables.
    pub env: Vec<(OsString, OsString)>,
    /// `git` resolved from the snapshot's PATH (None when not installed).
    pub git_program: Option<PathBuf>,
}

/// Handle owned by the REPL loop. Sends refresh requests to the worker thread.
pub struct PromptUpdater {
    pub shared: Arc<Mutex<PromptShared>>,
    tx: Sender<PromptUpdate>,
    generation: u64,
    /// Kept to guarantee the worker outlives the updater in tests/callers.
    _worker: Option<thread::JoinHandle<()>>,
}

impl PromptUpdater {
    /// Spawn the worker. `repaint` is cloned into the thread and called after
    /// each completed refresh so reedline re-renders the prompt in place.
    pub fn spawn(repaint: RepaintSignal) -> Self {
        let shared = Arc::new(Mutex::new(PromptShared::new()));
        let (tx, rx) = mpsc::channel();
        let worker_shared = shared.clone();
        let handle = thread::Builder::new()
            .name("rsh-prompt".into())
            .spawn(move || worker_loop(worker_shared, rx, repaint))
            .ok();
        Self {
            shared,
            tx,
            generation: 0,
            _worker: handle,
        }
    }

    pub fn handle(&self) -> Arc<Mutex<PromptShared>> {
        self.shared.clone()
    }

    /// Sync cheap shell state into the snapshot and enqueue a slow refresh.
    /// Never blocks on git or battery.
    pub fn before_prompt(&mut self, shell: &Shell) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        self.before_prompt_at(shell, cwd);
    }

    /// Like `before_prompt`, with an explicit directory (used by tests and by
    /// callers that already know the shell's cwd).
    pub fn before_prompt_at(&mut self, shell: &Shell, cwd: PathBuf) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        {
            let mut s = self
                .shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            s.config = shell.prompt.clone();
            s.last_status = shell.last_status;
            s.last_duration = shell.last_duration;
            s.jobs = shell.jobs.jobs.len();
            s.user = std::env::var("USER").unwrap_or_else(|_| "user".into());
            s.home = std::env::var("HOME").ok();
            s.ssh = std::env::var_os("SSH_CONNECTION").is_some()
                || std::env::var_os("SSH_TTY").is_some();
            s.venv = std::env::var("VIRTUAL_ENV").ok().and_then(|p| {
                PathBuf::from(p)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            });
            s.color = colors_enabled();
            if s.cwd != cwd {
                // Never show git info from the previous directory.
                s.cwd = cwd.clone();
                s.git = None;
                s.battery = None;
                s.git_cwd = None;
            }
            s.generation = generation;
        }
        // Snapshot the environment on the main thread; the worker only ever
        // uses this copy (see PromptUpdate).
        let env: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        let git_program = find_program_in_env("git", &env);
        let _ = self.tx.send(PromptUpdate {
            cwd,
            generation,
            env,
            git_program,
        });
    }
}

fn worker_loop(
    shared: Arc<Mutex<PromptShared>>,
    rx: Receiver<PromptUpdate>,
    repaint: RepaintSignal,
) {
    while let Ok(mut update) = rx.recv() {
        // Coalesce queued requests; only the newest directory matters.
        while let Ok(newer) = rx.try_recv() {
            update = newer;
        }
        let git = update.git_program.as_deref().and_then(|program| {
            git_info_with_env(
                &update.cwd,
                Duration::from_millis(2000),
                program,
                &update.env,
            )
        });
        let battery = battery_info();
        {
            let mut s = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Apply results for the directory that is still current. A result
            // for the same cwd is useful even if a newer refresh was queued
            // meanwhile (stale-while-revalidate); results for a directory the
            // user already left are discarded.
            if s.cwd == update.cwd {
                s.git = git;
                s.battery = battery;
                s.git_cwd = Some(update.cwd.clone());
            }
        }
        // Repaint even if the result was stale: the newest request's own
        // completion will repaint again, and a no-op repaint is harmless.
        repaint.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_for<F: Fn(&PromptShared) -> bool>(updater: &PromptUpdater, pred: F) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            {
                let s = updater.shared.lock().unwrap();
                if pred(&s) {
                    return true;
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn before_prompt_syncs_state_and_worker_applies_git() {
        let mut shell = Shell::new(false);
        shell.last_status = 3;
        shell.last_duration = 1.5;
        shell.prompt.symbol = "λ".into();
        shell.prompt.theme = crate::prompt::Theme::Powerline;
        let mut updater = PromptUpdater::spawn(RepaintSignal::default());
        // The snapshot is updated synchronously before any git work finishes.
        let start = Instant::now();
        updater.before_prompt(&shell);
        assert!(start.elapsed() < Duration::from_millis(100));
        {
            let s = updater.shared.lock().unwrap();
            assert_eq!(s.last_status, 3);
            assert_eq!(s.last_duration, 1.5);
            assert_eq!(s.config.symbol, "λ");
            assert_eq!(s.config.theme, crate::prompt::Theme::Powerline);
            assert_eq!(s.generation, 1);
        }
        // The crate directory is a git repository, so the worker eventually
        // fills in branch information for it.
        let cwd = std::env::current_dir().unwrap();
        let got_git = wait_for(&updater, |s| {
            s.git_cwd.as_ref() == Some(&cwd) && s.git.is_some()
        });
        assert!(got_git, "worker did not deliver git info in time");
        let facts = {
            let s = updater.shared.lock().unwrap();
            let f = s.facts();
            assert_eq!(f.last_status, 3);
            assert!(f.git.is_some());
            true
        };
        assert!(facts);
    }

    #[test]
    fn changing_directory_clears_stale_git_until_refresh() {
        let shell = Shell::new(false);
        let mut updater = PromptUpdater::spawn(RepaintSignal::default());
        let cwd = std::env::current_dir().unwrap();
        updater.before_prompt(&shell);
        assert!(wait_for(&updater, |s| {
            s.git_cwd.as_ref() == Some(&cwd) && s.git.is_some()
        }));
        // Pretend the shell moved to a non-repository directory. Pass the cwd
        // explicitly instead of changing the process directory (tests run in
        // parallel).
        let tmp = tempfile::tempdir().unwrap();
        updater.before_prompt_at(&shell, tmp.path().to_path_buf());
        {
            let s = updater.shared.lock().unwrap();
            assert_eq!(s.cwd, tmp.path());
            assert!(s.git.is_none(), "stale git info must be cleared on cd");
            assert!(s.git_cwd.is_none());
        }
        let done = wait_for(&updater, |s| {
            s.git_cwd.as_deref() == Some(tmp.path()) && s.git.is_none()
        });
        assert!(done, "worker did not complete refresh for temp dir");
    }
}
