//! Shell state: environment, aliases, status, prompt configuration, jobs and
//! terminal ownership.

use std::collections::BTreeMap;
use std::io::Write;
use std::time::Instant;

use crate::exec::jobs::JobTable;
use crate::lang::builtins;
use crate::lang::value::{Env, EnvRef, RshError, Value};
use crate::prompt::PromptConfig;

/// Loop control requested by the `break`/`continue` builtins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopAction {
    Break,
    Continue,
}

pub struct Shell {
    pub interactive: bool,
    /// Global lexical environment.
    pub env: EnvRef,
    pub aliases: BTreeMap<String, String>,
    /// Exit status of the last command/pipeline.
    pub last_status: i32,
    /// Wall-clock seconds of the last executed source (for the prompt).
    pub last_duration: f64,
    pub prompt: PromptConfig,
    /// `set -e`: abort the current source when a command fails.
    pub errexit: bool,
    /// `set -u`: expanding an unset variable is an error.
    pub nounset: bool,
    /// `set -o pipefail`: a pipeline's status is its last non-zero stage.
    pub pipefail: bool,
    /// Positional parameters (`set -- a b` or script arguments).
    pub positional: Vec<String>,
    /// Name used for `$0`.
    pub arg0: String,
    /// Prefix `NAME=value` assignments active for the builtin currently
    /// running; propagated to commands spawned by `command`/`eval`/`source`.
    pub prefix_env: Vec<(String, String)>,
    /// True when the last command chain ended in a skipped &&/|| branch, which
    /// bash exempts from `errexit`.
    pub last_errexit_exempt: bool,
    /// Set by the `exit` builtin; callers stop executing when present.
    pub exit_requested: Option<i32>,
    /// Set by the `break`/`continue` builtins when used as commands in an
    /// `&&` chain or condition; the nearest POSIX loop consumes it.
    pub loop_action: Option<LoopAction>,
    /// PID of the most recent background job, expanded by `$!`.
    pub last_bg_pid: Option<i32>,
    /// Command registered with `trap '...' EXIT` (run at noninteractive exit).
    pub exit_trap: Option<String>,
    /// True once interactive rc files have been sourced.
    pub rc_loaded: bool,
    pub start_time: Instant,
    /// Background and stopped jobs.
    pub jobs: JobTable,
    /// Process group that owns the terminal while the prompt is active.
    pub shell_pgid: i32,
    /// When set, builtin output is captured here instead of printed (used to
    /// implement `echo hi > file` for builtins).
    pub output_capture: Option<String>,
}

impl Shell {
    pub fn new(interactive: bool) -> Self {
        let env = Env::root();
        let mut shell = Self {
            interactive,
            env,
            aliases: BTreeMap::new(),
            last_status: 0,
            last_duration: 0.0,
            prompt: PromptConfig::default(),
            errexit: false,
            nounset: false,
            pipefail: false,
            positional: Vec::new(),
            arg0: "rsh".to_string(),
            prefix_env: Vec::new(),
            last_errexit_exempt: false,
            exit_requested: None,
            loop_action: None,
            last_bg_pid: None,
            exit_trap: None,
            rc_loaded: false,
            start_time: Instant::now(),
            jobs: JobTable::new(),
            shell_pgid: 0,
            output_capture: None,
        };
        builtins::install_native_functions(&mut shell);
        shell
    }

    /// Prepare the shell to own the terminal: become a process-group leader,
    /// ignore job-control stop signals and take the foreground group.
    pub fn init_job_control(&mut self) {
        if !self.interactive || !is_tty(0) {
            return;
        }
        // SAFETY: plain libc calls on the main thread during startup.
        unsafe {
            libc::signal(libc::SIGTTOU, libc::SIG_IGN);
            libc::signal(libc::SIGTTIN, libc::SIG_IGN);
            let pid = libc::getpid();
            // Make the shell its own process-group leader while keeping the
            // terminal's current foreground group where possible.
            let _ = libc::setpgid(0, 0);
            let pgid = libc::getpgrp();
            self.shell_pgid = if pgid > 0 { pgid } else { pid };
            let _ = libc::tcsetpgrp(0, self.shell_pgid);
        }
    }

    /// True when job control (process groups and terminal handoff) is active.
    pub fn job_control_active(&self) -> bool {
        self.interactive && self.shell_pgid > 0 && is_tty(0)
    }

    /// Emit text through the current output sink (captured for redirections or
    /// written to stdout). Flushes so builtin and child output stay ordered.
    pub fn emit(&mut self, text: &str) {
        if let Some(buf) = &mut self.output_capture {
            buf.push_str(text);
        } else {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(text.as_bytes());
            let _ = out.flush();
        }
    }

    /// Look up a variable: lexical scopes first, then the process environment.
    pub fn get_var(&self, name: &str) -> Option<String> {
        if let Some(v) = self.env.borrow().get(name) {
            return Some(v.to_text());
        }
        std::env::var(name).ok()
    }

    /// Does the variable exist lexically or in the process environment?
    pub fn has_var(&self, name: &str) -> bool {
        self.env.borrow().get(name).is_some() || std::env::var_os(name).is_some()
    }

    /// Run the EXIT trap (if any) and return the final process status. If the
    /// trap calls `exit N`, that overrides the status; otherwise the original
    /// status is preserved even if the trap's last command failed.
    pub fn run_exit_trap(&mut self, status: i32) -> i32 {
        let Some(src) = self.exit_trap.take() else {
            return status;
        };
        let saved_exit = self.exit_requested.take();
        let saved_status = self.last_status;
        match crate::lang::parser::parse_program(&src) {
            Ok(program) => {
                let env = self.env.clone();
                if let Err(e) = self.run_program_result(&program, &env) {
                    eprintln!("rsh: trap: {}", e.message);
                }
            }
            Err(e) => eprintln!("rsh: trap: {}", e.message),
        }
        if let Some(code) = self.exit_requested.take() {
            return code;
        }
        self.exit_requested = saved_exit;
        self.last_status = saved_status;
        status
    }

    /// Assign through the lexical chain.
    pub fn set_var(&mut self, name: &str, value: Value) {
        self.env.borrow_mut().assign(name, value);
    }
}

/// True when `fd` refers to a terminal.
pub fn is_tty(fd: i32) -> bool {
    // SAFETY: isatty has no memory-safety preconditions.
    unsafe { libc::isatty(fd) == 1 }
}

/// Convenience used by builtins that need to report an error through `?`.
pub type ShellResult<T> = Result<T, RshError>;
