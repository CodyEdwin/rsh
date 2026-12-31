//! Job table, process-group waiting and terminal ownership.

use nix::sys::signal::{Signal, kill, killpg};
use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
use nix::unistd::Pid;

use crate::lang::value::{RshError, Value};
use crate::shell::Shell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobState {
    Running,
    Stopped,
}

impl JobState {
    pub fn as_str(self) -> &'static str {
        match self {
            JobState::Running => "Running",
            JobState::Stopped => "Stopped",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Job {
    pub id: usize,
    /// Process group id; also the pid of the first process for our jobs.
    pub pgid: i32,
    /// Pids that have not been reaped yet.
    pub pids: Vec<i32>,
    pub command: String,
    pub state: JobState,
    pub last_status: i32,
}

#[derive(Debug, Default)]
pub struct JobTable {
    pub jobs: Vec<Job>,
    next_id: usize,
}

impl JobTable {
    pub fn new() -> Self {
        Self {
            jobs: Vec::new(),
            next_id: 1,
        }
    }

    pub fn add(&mut self, pgid: i32, pids: Vec<i32>, command: String, state: JobState) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        self.jobs.push(Job {
            id,
            pgid,
            pids,
            command,
            state,
            last_status: 0,
        });
        id
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    /// Current job is the most recently added one; previous is the one before.
    pub fn current_index(&self) -> Option<usize> {
        self.jobs.len().checked_sub(1)
    }

    pub fn previous_index(&self) -> Option<usize> {
        self.jobs.len().checked_sub(2)
    }

    /// Resolve a job spec (`%1`, `1`, `%+`, `%%`, `%-`) or the current job.
    pub fn find_index(&self, spec: Option<&str>) -> Option<usize> {
        let Some(spec) = spec else {
            return self.current_index();
        };
        let s = spec.trim();
        match s {
            "%+" | "%%" | "+" => self.current_index(),
            "%-" | "-" => self.previous_index(),
            _ => {
                let digits = s.trim_start_matches('%');
                let id: usize = digits.parse().ok()?;
                self.jobs.iter().position(|j| j.id == id)
            }
        }
    }

    /// Human-readable job listing for `jobs`.
    pub fn format_listing(&self) -> String {
        let current = self.current_index();
        let previous = self.previous_index();
        let mut out = String::new();
        for (i, job) in self.jobs.iter().enumerate() {
            let mark = if Some(i) == current {
                '+'
            } else if Some(i) == previous {
                '-'
            } else {
                ' '
            };
            let suffix = if job.state == JobState::Running {
                " &"
            } else {
                ""
            };
            out.push_str(&format!(
                "[{}]{}  {:<8} {}{}\n",
                job.id,
                mark,
                job.state.as_str(),
                job.command,
                suffix
            ));
        }
        out
    }
}

/// Result of waiting for a foreground job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WaitOutcome {
    Exited(i32),
    Stopped { signal: i32, remaining: Vec<i32> },
}

/// Suspend our own process group (`Ctrl-Z` in a non-interactive context is
/// normally handled by the terminal; this helper is for completeness).
pub fn continue_group(pgid: i32) -> Result<(), String> {
    killpg(Pid::from_raw(pgid), Signal::SIGCONT).map_err(|e| e.to_string())
}

pub fn signal_group(pgid: i32, sig: i32) {
    let _ = killpg(
        Pid::from_raw(pgid),
        Signal::try_from(sig).unwrap_or(Signal::SIGTERM),
    );
}

/// Save the terminal attributes so the shell can restore them after a job.
pub fn save_termios() -> Option<libc::termios> {
    // SAFETY: tcgetattr writes into the provided termios.
    unsafe {
        let mut term: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(0, &mut term) == 0 {
            Some(term)
        } else {
            None
        }
    }
}

pub fn restore_termios(saved: Option<libc::termios>) {
    if let Some(term) = saved {
        // SAFETY: restoring a snapshot obtained from tcgetattr above.
        unsafe {
            let _ = libc::tcsetattr(0, libc::TCSADRAIN, &term);
        }
    }
}

/// Give the terminal's foreground group to `pgid` (0 is ignored).
pub fn tcset_pgrp(pgid: i32) {
    if pgid > 0 {
        // SAFETY: plain libc call; SIGTTOU is ignored while the shell owns the
        // terminal bookkeeping.
        unsafe {
            let _ = libc::tcsetpgrp(0, pgid);
        }
    }
}

fn resume_job(job: &Job) -> Result<(), String> {
    if job.pgid > 0 && continue_group(job.pgid).is_ok() {
        return Ok(());
    }
    // No job-control process group (or it no longer exists): signal each pid.
    let mut last_err = None;
    for pid in &job.pids {
        if let Err(e) = kill(Pid::from_raw(*pid), Signal::SIGCONT) {
            last_err = Some(e.to_string());
        }
    }
    match last_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

/// `jobs` builtin.
pub fn bi_jobs(shell: &mut Shell, _args: &[String]) -> Result<Value, RshError> {
    reap_jobs(shell);
    let listing = shell.jobs.format_listing();
    if !listing.is_empty() {
        shell.emit(&listing);
    }
    Ok(Value::Nil)
}

/// `bg [job]` builtin.
pub fn bi_bg(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    reap_jobs(shell);
    let spec = args.first().map(String::as_str);
    let Some(idx) = shell.jobs.find_index(spec) else {
        return Err(RshError::new("bg: no such job"));
    };
    let job = shell.jobs.jobs[idx].clone();
    resume_job(&job).map_err(|e| RshError::new(format!("bg: {e}")))?;
    if let Some(j) = shell.jobs.jobs.get_mut(idx) {
        j.state = JobState::Running;
    }
    shell.emit(&format!("[{}]+ {} &\n", job.id, job.command));
    Ok(Value::Nil)
}

/// `fg [job]` builtin. Resumes the job in the foreground, waits for it and
/// records a new stop if the user suspends it again.
pub fn bi_fg(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    reap_jobs(shell);
    let spec = args.first().map(String::as_str);
    let Some(idx) = shell.jobs.find_index(spec) else {
        return Err(RshError::new("fg: no such job"));
    };
    let job = shell.jobs.jobs.remove(idx);
    let job_control = shell.job_control_active();
    if job_control {
        tcset_pgrp(job.pgid);
    }
    resume_job(&job).map_err(|e| {
        shell.jobs.jobs.push(job.clone());
        RshError::new(format!("fg: {e}"))
    })?;
    let saved_term = if job_control { save_termios() } else { None };
    let last_pid = *job.pids.last().unwrap_or(&job.pgid);
    let outcome = wait_foreground(job.pgid, &job.pids, last_pid, job_control);
    if job_control {
        tcset_pgrp(shell.shell_pgid);
        restore_termios(saved_term);
    }
    match outcome {
        WaitOutcome::Exited(status) => {
            shell.last_status = status;
        }
        WaitOutcome::Stopped { signal, remaining } => {
            let mut stopped = job.clone();
            stopped.pids = remaining;
            stopped.state = JobState::Stopped;
            let id = stopped.id;
            let command = stopped.command.clone();
            shell.jobs.jobs.push(stopped);
            eprintln!();
            eprintln!("[{id}]+  Stopped                 {command}");
            shell.last_status = 128 + signal;
        }
    }
    Ok(Value::Nil)
}

/// `wait [job...]` builtin. With no arguments waits for every job in the table.
pub fn bi_wait(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    reap_jobs(shell);
    let targets: Vec<Job> = if args.is_empty() {
        shell.jobs.jobs.clone()
    } else {
        let mut jobs = Vec::new();
        for spec in args {
            let idx = if let Some(stripped) = spec.strip_prefix('%') {
                shell.jobs.find_index(Some(&format!("%{stripped}")))
            } else if let Ok(pid) = spec.parse::<i32>() {
                shell
                    .jobs
                    .jobs
                    .iter()
                    .position(|j| j.pids.contains(&pid))
                    .or_else(|| shell.jobs.find_index(Some(spec)))
            } else {
                shell.jobs.find_index(Some(spec))
            };
            let Some(idx) = idx else {
                return Err(RshError::new(format!("wait: no such job: {spec}")));
            };
            jobs.push(shell.jobs.jobs[idx].clone());
        }
        jobs
    };
    if targets.is_empty() {
        return Ok(Value::Nil);
    }
    let mut last = 0i32;
    for job in targets {
        if let Some(idx) = shell.jobs.jobs.iter().position(|j| j.id == job.id) {
            shell.jobs.jobs.remove(idx);
        }
        for pid in &job.pids {
            loop {
                match waitpid(Pid::from_raw(*pid), None) {
                    Ok(WaitStatus::Exited(_, code)) => {
                        last = code;
                        break;
                    }
                    Ok(WaitStatus::Signaled(_, sig, _)) => {
                        last = 128 + sig as i32;
                        break;
                    }
                    Ok(_) => break,
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(_) => break,
                }
            }
        }
    }
    shell.last_status = last;
    Ok(Value::Nil)
}

/// `disown [-a | job...]` builtin: forget jobs without killing them.
pub fn bi_disown(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    reap_jobs(shell);
    if args.iter().any(|a| a == "-a") {
        shell.jobs.jobs.clear();
        return Ok(Value::Nil);
    }
    if args.is_empty() {
        let Some(idx) = shell.jobs.current_index() else {
            return Err(RshError::new("disown: no current job"));
        };
        shell.jobs.jobs.remove(idx);
        return Ok(Value::Nil);
    }
    for spec in args {
        let Some(idx) = shell.jobs.find_index(Some(spec)) else {
            return Err(RshError::new(format!("disown: no such job: {spec}")));
        };
        shell.jobs.jobs.remove(idx);
    }
    Ok(Value::Nil)
}

/// Decode a wait status into a shell exit code (128 + signal for signalled).
pub fn status_from_wait(status: &WaitStatus) -> Option<i32> {
    match status {
        WaitStatus::Exited(_, code) => Some(*code),
        WaitStatus::Signaled(_, sig, _) => Some(128 + *sig as i32),
        _ => None,
    }
}

/// Wait for all processes in a foreground job. When `job_control` is true the
/// processes share process group `pgid`, the caller has already handed the
/// terminal to it, and a stop leaves the job alive in the table.
///
/// Returns the exit status of `last_pid` when the job exits, or a stop
/// outcome carrying the pids that are still alive.
pub fn wait_foreground(pgid: i32, pids: &[i32], last_pid: i32, job_control: bool) -> WaitOutcome {
    wait_foreground_detailed(pgid, pids, last_pid, job_control).0
}

/// Like `wait_foreground`, but also returns each stage's exit status in the
/// order of `pids` (for `set -o pipefail`).
pub fn wait_foreground_detailed(
    pgid: i32,
    pids: &[i32],
    last_pid: i32,
    job_control: bool,
) -> (WaitOutcome, Vec<i32>) {
    let mut statuses: Vec<i32> = vec![0; pids.len()];
    let record = |statuses: &mut Vec<i32>, pid: i32, status: i32| {
        if let Some(idx) = pids.iter().position(|p| *p == pid) {
            statuses[idx] = status;
        }
    };
    let mut last_status = 0i32;
    if !job_control {
        // No process groups of our own: wait for each child by pid.
        for &pid in pids {
            loop {
                match waitpid(Pid::from_raw(pid), None) {
                    Ok(status) => {
                        let st = status_from_wait(&status).unwrap_or(1);
                        record(&mut statuses, pid, st);
                        if pid == last_pid {
                            last_status = st;
                        }
                        break;
                    }
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(nix::errno::Errno::ECHILD) => break,
                    Err(_) => {
                        if pid == last_pid {
                            last_status = 1;
                        }
                        break;
                    }
                }
            }
        }
        return (WaitOutcome::Exited(last_status), statuses);
    }

    let mut remaining: Vec<i32> = pids.to_vec();
    while !remaining.is_empty() {
        match waitpid(Pid::from_raw(-pgid), Some(WaitPidFlag::WUNTRACED)) {
            Ok(WaitStatus::Stopped(_pid, sig)) => {
                return (
                    WaitOutcome::Stopped {
                        signal: sig as i32,
                        remaining,
                    },
                    statuses,
                );
            }
            Ok(WaitStatus::Exited(pid, code)) => {
                remaining.retain(|p| *p != pid.as_raw());
                record(&mut statuses, pid.as_raw(), code);
                if pid.as_raw() == last_pid {
                    last_status = code;
                }
            }
            Ok(WaitStatus::Signaled(pid, sig, _)) => {
                remaining.retain(|p| *p != pid.as_raw());
                let st = 128 + sig as i32;
                record(&mut statuses, pid.as_raw(), st);
                if pid.as_raw() == last_pid {
                    last_status = st;
                }
            }
            Ok(WaitStatus::Continued(_)) | Ok(WaitStatus::StillAlive) => {}
            Ok(_) => {}
            Err(nix::errno::Errno::EINTR) => continue,
            Err(nix::errno::Errno::ECHILD) => break,
            Err(_) => break,
        }
    }
    (WaitOutcome::Exited(last_status), statuses)
}

/// Reap finished/stopped background jobs without blocking. Called before each
/// prompt, from `jobs`, and from `wait`. Finished jobs are removed and (in
/// interactive shells) reported.
pub fn reap_jobs(shell: &mut Shell) {
    if !shell.interactive {
        // Non-interactive shells keep finished jobs in the table so
        // `wait $!`/`wait PID` can still collect their exit status.
        return;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < shell.jobs.jobs.len() {
        let mut job = shell.jobs.jobs[i].clone();
        let mut remaining = Vec::new();
        let mut changed_state: Option<JobState> = None;
        for pid in &job.pids {
            match waitpid(
                Pid::from_raw(*pid),
                Some(WaitPidFlag::WNOHANG | WaitPidFlag::WUNTRACED | WaitPidFlag::WCONTINUED),
            ) {
                Ok(WaitStatus::Exited(p, code)) => {
                    job.last_status = code;
                    let _ = p;
                }
                Ok(WaitStatus::Signaled(p, sig, _)) => {
                    job.last_status = 128 + sig as i32;
                    let _ = p;
                }
                Ok(WaitStatus::Stopped(_, _)) => {
                    changed_state = Some(JobState::Stopped);
                    remaining.push(*pid);
                }
                Ok(WaitStatus::Continued(_)) => {
                    changed_state = Some(JobState::Running);
                    remaining.push(*pid);
                }
                Ok(WaitStatus::StillAlive) => remaining.push(*pid),
                Ok(_) => remaining.push(*pid),
                Err(nix::errno::Errno::ECHILD) => {
                    // Already reaped elsewhere; drop it.
                }
                Err(nix::errno::Errno::EINTR) => remaining.push(*pid),
                Err(_) => remaining.push(*pid),
            }
        }
        job.pids = remaining;
        if let Some(state) = changed_state {
            job.state = state;
        }
        if job.pids.is_empty() {
            if shell.interactive {
                lines.push(format!(
                    "[{}]+  Done                    {}",
                    job.id, job.command
                ));
            }
            shell.jobs.jobs.remove(i);
        } else {
            shell.jobs.jobs[i] = job;
            i += 1;
        }
    }
    for line in lines {
        eprintln!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> JobTable {
        let mut t = JobTable::new();
        t.add(100, vec![100], "sleep 10".into(), JobState::Running);
        t.add(200, vec![200], "vim".into(), JobState::Stopped);
        t
    }

    #[test]
    fn job_specs_resolve() {
        let t = table();
        assert_eq!(t.find_index(None), Some(1));
        assert_eq!(t.find_index(Some("%+")), Some(1));
        assert_eq!(t.find_index(Some("%%")), Some(1));
        assert_eq!(t.find_index(Some("%-")), Some(0));
        assert_eq!(t.find_index(Some("%1")), Some(0));
        assert_eq!(t.find_index(Some("1")), Some(0));
        assert_eq!(t.find_index(Some("%9")), None);
        assert_eq!(t.find_index(Some("bogus")), None);
    }

    #[test]
    fn listing_marks_current_and_previous() {
        let t = table();
        let listing = t.format_listing();
        assert!(listing.contains("[1]-  Running  sleep 10 &"), "{listing}");
        assert!(listing.contains("[2]+  Stopped  vim"), "{listing}");
        let mut t2 = table();
        t2.add(300, vec![300], "make".into(), JobState::Running);
        let listing = t2.format_listing();
        assert!(listing.contains("[2]-  Stopped"), "{listing}");
        assert!(listing.contains("[3]+  Running"), "{listing}");
    }
}
