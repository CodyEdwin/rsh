//! Shell state: environment, aliases, status, prompt configuration, jobs and
//! terminal ownership.

use std::collections::BTreeMap;
use std::io::Write;
use std::rc::Rc;
use std::time::Instant;

use crate::exec::jobs::JobTable;
use crate::lang::ast::Program;
use crate::lang::builtins;
use crate::lang::value::{Env, EnvRef, RshError, Value};
use crate::prompt::PromptConfig;

/// Loop control requested by the `break`/`continue` builtins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopAction {
    Break,
    Continue,
}

/// One entry on the bash introspection call chain (innermost last here;
/// rendered innermost first by `sync_introspection`). `name` is `None` for
/// the top-level script frame, `Some("source")` for a sourced file inside a
/// function, or the function name for a call.
#[derive(Clone, Debug)]
pub struct Frame {
    pub name: Option<String>,
    /// Caller line at the point this frame was entered (`0` for `main`).
    pub line: usize,
    /// Source file this frame belongs to (`""` for `-c`/stdin at top level).
    pub source: String,
}

/// A bash-style shell function defined with `name() { ...; }`.
#[derive(Clone, Debug)]
pub struct ShellFunction {
    pub body: Rc<Program>,
    /// Source file the function was defined in, for `BASH_SOURCE`.
    pub source: String,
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
    /// Status of the most recent `$(...)`/backtick substitution in the current
    /// expansion, so an enclosing assignment can set `$?` from it (bash:
    /// `X=$(false)` is 1, but `false; X=1` is 0) instead of inheriting whatever
    /// the in-process substitution run left behind in `last_status`.
    pub last_subst_status: Option<i32>,
    /// PID of the top-level shell, expanded by `$$` (stays the parent PID in
    /// forked subshells, matching bash).
    pub shell_pid: u32,
    /// Command registered with `trap '...' EXIT` (run at noninteractive exit).
    pub exit_trap: Option<String>,
    /// Signal traps: signal number -> command. An empty command string means
    /// the signal is ignored (`trap '' SIG`, installed as `SIG_IGN`).
    pub signal_traps: BTreeMap<i32, String>,
    /// Signals that were already ignored when the shell started. POSIX: a
    /// non-interactive shell can neither trap nor reset them, and `trap -p`
    /// reports them as `trap -- '' SIGNAME` (same as bash).
    pub inherited_ignored: Vec<i32>,
    /// True for a login interactive shell (`-l`/`--login` or leading `-` in
    /// argv[0]); enables the login-only profile/logout startup files.
    pub login: bool,
    /// True once interactive rc files have been sourced.
    pub rc_loaded: bool,
    /// True once login logout files have run.
    pub logout_loaded: bool,
    pub start_time: Instant,
    /// Background and stopped jobs.
    pub jobs: JobTable,
    /// Process group that owns the terminal while the prompt is active.
    pub shell_pgid: i32,
    /// When set, builtin output is captured here instead of printed (used to
    /// implement `echo hi > file` for builtins).
    pub output_capture: Option<String>,
    /// `/dev/fd/N` descriptors exposed by process substitution for the
    /// currently executing pipeline; closed after the command finishes.
    pub proc_substs: Vec<std::os::fd::OwnedFd>,
    /// PIDs of process-substitution children, reaped opportunistically.
    pub proc_subst_pids: Vec<i32>,
    /// Bash-style shell functions (`name() { ...; }`), inherited by subshells.
    pub functions: BTreeMap<String, ShellFunction>,
    /// Active shell-function call depth (`return`/`local` validation).
    pub function_depth: usize,
    /// Stack of function call-frame environments for `local`.
    pub local_frames: Vec<EnvRef>,
    /// Set by the `return` command builtin; consumed by `exec_program`.
    pub return_requested: Option<i32>,
    /// Saved process-environment values for locals that were exported inside a
    /// function call, restored when the call returns.
    pub local_env_backups: Vec<Vec<(String, Option<std::ffi::OsString>)>>,
    /// Flow control that escaped a direct compound/brace command-line stage
    /// (e.g. `if ...; then return 3; fi && echo`), consumed by exec_program.
    pub deferred_flow: Option<crate::lang::eval::Flow>,
    /// Per-stage statuses of the most recently executed pipeline.
    pub last_pipestatus: Vec<i32>,
    /// Current source line for `$LINENO`.
    pub current_line: usize,
    /// Active introspection frames, outermost first (`main`, functions and
    /// `source`); `sync_introspection` publishes them as FUNCNAME,
    /// BASH_LINENO and BASH_SOURCE.
    pub frames: Vec<Frame>,
    /// Script mode: `$0` names a script file, so bash keeps a `main` frame in
    /// FUNCNAME and records the file in BASH_SOURCE.
    pub script_mode: bool,
    /// Current source file for `BASH_SOURCE` and function-definition
    /// tracking (`$0` for scripts, the shell name otherwise).
    pub source_name: String,
    /// `set -x` command tracing.
    pub xtrace: bool,
    /// `set -f` / `set -o noglob`.
    pub noglob: bool,
    /// `set -C` / `set -o noclobber`.
    pub noclobber: bool,
    /// Names carrying the bash export attribute (`export NAME`, inherited
    /// exported variables, and `export NAME=value`). Shell assignments to an
    /// exported name are written through to the process environment so child
    /// processes see the updated value, matching bash.
    pub exported: std::collections::BTreeSet<String>,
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
            last_subst_status: None,
            exit_trap: None,
            signal_traps: BTreeMap::new(),
            inherited_ignored: crate::exec::traps::inherited_ignored(),
            shell_pid: std::process::id(),
            login: false,
            rc_loaded: false,
            logout_loaded: false,
            start_time: Instant::now(),
            jobs: JobTable::new(),
            shell_pgid: 0,
            output_capture: None,
            proc_substs: Vec::new(),
            proc_subst_pids: Vec::new(),
            functions: BTreeMap::new(),
            function_depth: 0,
            local_frames: Vec::new(),
            return_requested: None,
            local_env_backups: Vec::new(),
            deferred_flow: None,
            last_pipestatus: Vec::new(),
            current_line: 1,
            frames: Vec::new(),
            script_mode: false,
            source_name: "rsh".to_string(),
            xtrace: false,
            noglob: false,
            noclobber: false,
            // Every variable inherited from the process environment is
            // exported by definition; track them so later assignments write
            // through to the process env the way bash does.
            exported: std::env::vars_os()
                .filter_map(|(k, _)| k.into_string().ok())
                .collect(),
        };
        builtins::install_native_functions(&mut shell);
        {
            let mut env = shell.env.borrow_mut();
            env.define("PIPESTATUS", Value::array(vec!["0".to_string()]));
            env.define("FUNCNAME", Value::array(Vec::new()));
            // Empty until a frame exists: bash reports no BASH_LINENO at the top
            // level of `-c`/stdin, but records `0` for a script's main frame.
            env.define("BASH_LINENO", Value::array(Vec::new()));
            env.define("BASH_SOURCE", Value::array(Vec::new()));
        }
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
        // bash exposes the shell's exit status as `$?` inside the EXIT trap.
        self.last_status = status;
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

    /// Run pending signal traps at a safe point (between statements). A trap
    /// command runs like a bash trap: its status does not disturb the script's
    /// status, and `exit` inside it is honoured.
    pub fn run_pending_traps(&mut self, env: &EnvRef) {
        for sig in crate::exec::traps::take_pending() {
            // A trap removed while pending does nothing.
            let Some(cmd) = self.signal_traps.get(&sig).cloned() else {
                continue;
            };
            if cmd.is_empty() {
                continue;
            }
            let saved_status = self.last_status;
            match crate::lang::parser::parse_program(&cmd) {
                Ok(program) => {
                    if let Err(e) = self.run_program_result(&program, env) {
                        eprintln!("rsh: trap: {}", e.message);
                    }
                }
                Err(e) => eprintln!("rsh: trap: {}", e.message),
            }
            // bash: the trap's own exit status does not replace the status of
            // the interrupted command.
            self.last_status = saved_status;
            if self.exit_requested.is_some() {
                return;
            }
        }
    }

    /// Close process-substitution descriptors after a command/pipeline and
    /// reap any children that have already exited.
    pub fn cleanup_process_substitutions(&mut self) {
        self.proc_substs.clear();
        self.reap_process_substitutions();
    }

    /// Non-blocking reap of process-substitution children; still-running
    /// children stay tracked for a later cleanup.
    pub fn reap_process_substitutions(&mut self) {
        if self.proc_subst_pids.is_empty() {
            return;
        }
        let pids = std::mem::take(&mut self.proc_subst_pids);
        for pid in pids {
            loop {
                match nix::sys::wait::waitpid(
                    nix::unistd::Pid::from_raw(pid),
                    Some(nix::sys::wait::WaitPidFlag::WNOHANG),
                ) {
                    Ok(nix::sys::wait::WaitStatus::StillAlive) => {
                        self.proc_subst_pids.push(pid);
                        break;
                    }
                    Ok(_) => break,
                    Err(nix::errno::Errno::EINTR) => continue,
                    Err(_) => break,
                }
            }
        }
    }

    /// Rebuild FUNCNAME / BASH_LINENO / BASH_SOURCE from the frame stack,
    /// innermost first (bash ordering). Frames without a name (the script's
    /// `main` frame and a top-level `source`) contribute to BASH_LINENO and
    /// BASH_SOURCE but not FUNCNAME, matching bash.
    pub fn sync_introspection(&mut self) {
        // bash publishes FUNCNAME only while a function is executing; inside a
        // sourced file at top level the arrays still record the source frame.
        let has_function = self
            .frames
            .iter()
            .any(|f| matches!(&f.name, Some(name) if name != "source"));
        let mut names: Vec<String> = Vec::new();
        let mut lines: Vec<String> = Vec::new();
        let mut sources: Vec<String> = Vec::new();
        for frame in self.frames.iter().rev() {
            if has_function {
                names.push(frame.name.clone().unwrap_or_else(|| "main".to_string()));
            }
            lines.push(frame.line.to_string());
            sources.push(frame.source.clone());
        }
        let mut env = self.env.borrow_mut();
        env.define_global("FUNCNAME", Value::array(names));
        env.define_global("BASH_LINENO", Value::array(lines));
        env.define_global("BASH_SOURCE", Value::array(sources));
    }

    /// Enter a script's top-level `main` frame. Bash only publishes `main` in
    /// `FUNCNAME` (and a matching `BASH_SOURCE`/`BASH_LINENO` entry) when `$0`
    /// names a script file, not for `-c`, stdin or the interactive shell.
    pub fn enter_script_frame(&mut self, path: &str) {
        self.script_mode = true;
        self.source_name = path.to_string();
        self.frames.push(Frame {
            name: None,
            line: 0,
            source: path.to_string(),
        });
        self.sync_introspection();
    }

    pub fn frame_source(&self) -> String {
        self.frames
            .last()
            .map(|frame| frame.source.clone())
            .unwrap_or_else(|| self.source_name.clone())
    }

    /// Push the top-level frame for a script file (`main`) or interactive
    /// shell (`main` with an empty source name), so BASH_SOURCE/FUNCNAME mirror
    /// bash without special-casing every lookup. `-c` and stdin keep an empty
    /// stack (bash reports `bash` for BASH_SOURCE inside functions there).
    pub fn push_main_frame(&mut self, source: Option<&str>) {
        match source {
            Some(path) => {
                self.script_mode = true;
                self.source_name = path.to_string();
                self.frames.push(Frame {
                    name: None,
                    line: 0,
                    source: path.to_string(),
                });
            }
            None if self.interactive => {
                self.frames.push(Frame {
                    name: None,
                    line: 0,
                    source: String::new(),
                });
            }
            None => {}
        }
        self.sync_introspection();
    }

    /// Pop the top-level frame pushed by `push_main_frame`.
    pub fn pop_main_frame(&mut self) {
        self.frames.pop();
        self.script_mode = false;
        self.sync_introspection();
    }

    /// Push a `source` frame for a file being sourced and return the previous
    /// `source_name` to restore afterwards.
    pub fn push_source_frame(&mut self, path: &str) -> String {
        let saved = std::mem::replace(&mut self.source_name, path.to_string());
        self.frames.push(Frame {
            name: Some("source".to_string()),
            line: self.current_line,
            source: path.to_string(),
        });
        self.sync_introspection();
        saved
    }

    /// Pop a `source` frame and restore the previous source file name.
    pub fn pop_source_frame(&mut self, saved_source: String) {
        self.frames.pop();
        self.source_name = saved_source;
        self.sync_introspection();
    }

    /// `$-`: the enabled single-letter options in bash's canonical order
    /// (`e`, `f`, `i`, `u`, `x`, `C`) so scripts that string-match on `$-`
    /// behave the same under rsh and bash.
    pub fn option_flags(&self) -> String {
        let mut out = String::new();
        if self.errexit {
            out.push('e');
        }
        if self.noglob {
            out.push('f');
        }
        if self.interactive {
            out.push('i');
        }
        if self.nounset {
            out.push('u');
        }
        if self.xtrace {
            out.push('x');
        }
        if self.noclobber {
            out.push('C');
        }
        out
    }

    /// Assign through the lexical chain.
    pub fn set_var(&mut self, name: &str, value: Value) {
        self.env.borrow_mut().assign(name, value);
    }

    /// True when `name` carries the bash export attribute.
    pub fn is_exported(&self, name: &str) -> bool {
        self.exported.contains(name)
    }

    /// Bind `name` as a shell variable and, when it carries the export
    /// attribute, write the new value through to the process environment so
    /// child processes see it (bash behaviour for `export X; X=new` and for
    /// reassigning an inherited exported variable).
    pub fn assign_shell_var(&mut self, env: &EnvRef, name: &str, value: Value) {
        let exported = self.exported.contains(name);
        let text = value.to_text();
        {
            let mut scope = env.borrow_mut();
            if scope.in_function_scope() {
                scope.assign_shell(name, value);
            } else {
                scope.assign(name, value);
            }
        }
        if exported {
            crate::exec::functions::export_env_var(self, name, &text);
        }
    }
}

/// True when `fd` refers to a terminal.
pub fn is_tty(fd: i32) -> bool {
    // SAFETY: isatty has no memory-safety preconditions.
    unsafe { libc::isatty(fd) == 1 }
}

/// Convenience used by builtins that need to report an error through `?`.
pub type ShellResult<T> = Result<T, RshError>;
