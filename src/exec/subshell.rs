//! Fork-isolated subshell execution and shared child setup helpers.
//!
//! A subshell runs in a forked copy of the shell process: variables, functions,
//! options, working directory, traps and exit state are isolated by the OS
//! copy-on-write image, and `exit` in the child never terminates the parent.

use std::io::Write;
use std::os::fd::AsRawFd;

use crate::exec::StageIo;
use crate::lang::ast::Program;
use crate::lang::value::{EnvRef, RshError};
use crate::shell::Shell;

/// Work executed in a forked child process.
pub(crate) enum ChildTask<'a> {
    Program(&'a Program),
    Function {
        name: &'a str,
        args: &'a [String],
        env_overrides: &'a [(String, String)],
    },
    /// A pipeline/background stage that is nothing but `NAME=value` words.
    /// Bash performs those in the child only, so the parent shell is
    /// unchanged (`V=1 | cat` leaves `$V` empty afterwards).
    Assign {
        pairs: &'a [crate::exec::AssignPair],
    },
}

/// Restore default signal dispositions in a forked child.
fn reset_signals() {
    // SAFETY: plain libc signal() calls on the forked child.
    unsafe {
        for sig in [
            libc::SIGINT,
            libc::SIGQUIT,
            libc::SIGTSTP,
            libc::SIGTTIN,
            libc::SIGTTOU,
            libc::SIGPIPE,
        ] {
            libc::signal(sig, libc::SIG_DFL);
        }
    }
}

fn install_stdio(io: StageIo) {
    let fds = [
        (0i32, io.stdin.as_ref()),
        (1, io.stdout.as_ref()),
        (2, io.stderr.as_ref()),
    ];
    for (target, fd) in fds {
        if let Some(fd) = fd {
            // SAFETY: dup2 installs an inherited descriptor on stdio.
            unsafe {
                libc::dup2(fd.as_raw_fd(), target);
            }
        }
    }
    // Drop our source descriptors so they don't leak into the body.
    drop(io);
    // Close every other inherited descriptor (sibling pipe ends, script
    // files, ...) so pipelines see EOF and no parent fds leak.
    // SAFETY: closing fds in a freshly forked child before running the body.
    unsafe {
        let max = libc::sysconf(libc::_SC_OPEN_MAX);
        let cap = if max > 3 { max.min(65536) as i32 } else { 1024 };
        for fd in 3..cap {
            libc::close(fd);
        }
    }
}

fn run_child(
    shell: &mut Shell,
    env: &EnvRef,
    task: ChildTask<'_>,
    io: StageIo,
    pgid: Option<i32>,
) -> ! {
    // Parent process-substitution descriptors are not part of the child's
    // command (any needed /dev/fd path was already opened into `io`). Drop
    // them before install_stdio closes arbitrary inherited fds.
    shell.proc_substs.clear();
    shell.proc_subst_pids.clear();
    install_stdio(io);
    reset_signals();
    if let Some(pg) = pgid {
        // SAFETY: plain libc call; pg==0 makes the child its own group leader.
        unsafe {
            let _ = libc::setpgid(0, pg);
        }
    }
    // Subshell state: fresh trap/exit/loop/output state, non-interactive.
    shell.interactive = false;
    shell.exit_trap = None;
    // bash/POSIX: a subshell keeps the trap *strings* (so `trap -p` still
    // reports them) but resets caught traps to their default disposition;
    // ignored signals (`trap '' SIG`) stay ignored.
    for (sig, cmd) in &shell.signal_traps {
        if cmd.is_empty() {
            crate::exec::traps::ignore_signal(*sig);
        } else {
            crate::exec::traps::reset_signal(*sig);
        }
    }
    shell.exit_requested = None;
    shell.loop_action = None;
    shell.return_requested = None;
    shell.deferred_flow = None;
    shell.output_capture = None;
    shell.jobs = crate::exec::jobs::JobTable::new();

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match task {
        ChildTask::Program(body) => match shell.exec_program(body, env) {
            Ok(crate::lang::eval::Flow::Normal(_)) => Ok(shell.last_status),
            Ok(crate::lang::eval::Flow::Return(value)) => {
                if shell.function_depth > 0 {
                    Ok(crate::exec::functions::return_status(shell, &value))
                } else {
                    eprintln!("rsh: return: can only `return' from a function or sourced script");
                    Ok(2)
                }
            }
            Ok(crate::lang::eval::Flow::Break) => Err(RshError::new("'break' outside a loop")),
            Ok(crate::lang::eval::Flow::Continue) => {
                Err(RshError::new("'continue' outside a loop"))
            }
            Err(e) => Err(e),
        },
        ChildTask::Function {
            name,
            args,
            env_overrides,
        } => crate::exec::functions::call_shell_function(shell, env, name, args, env_overrides),
        ChildTask::Assign { pairs } => match crate::exec::run_assign_stage(shell, env, pairs) {
            Ok(()) => Ok(0),
            Err(e) => Err(e),
        },
    }));
    let status = match outcome {
        Ok(Ok(code)) => shell.exit_requested.unwrap_or(code),
        Ok(Err(e)) => {
            eprintln!("rsh: {}", e.message);
            shell.exit_requested.unwrap_or(1)
        }
        Err(_) => 2,
    };
    // Traps set inside the subshell run when the subshell exits; the parent's
    // EXIT trap was cleared above so it is not run twice.
    let status = shell.run_exit_trap(status);
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // SAFETY: _exit avoids running parent destructors/atexit twice.
    unsafe { libc::_exit(status & 0xff) }
}

/// Fork a child that runs `task` with the supplied stdio. Job-control
/// process groups are set up like external commands (`pgid == Some(0)` means
/// the child leads a new group).
pub(crate) fn spawn_task(
    shell: &mut Shell,
    env: &EnvRef,
    task: ChildTask<'_>,
    io: StageIo,
    pgid: Option<i32>,
) -> Result<i32, RshError> {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    // SAFETY: fork before running shell code; glibc's atfork handlers keep the
    // allocator consistent in the child.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(RshError::new(format!(
            "subshell fork: {}",
            std::io::Error::last_os_error()
        )));
    }
    if pid == 0 {
        run_child(shell, env, task, io, pgid);
    }
    if let Some(pg) = pgid {
        let target = if pg == 0 { pid } else { pg };
        // SAFETY: parent-side setpgid closes the race with the child.
        unsafe {
            let _ = libc::setpgid(pid, target);
        }
    }
    Ok(pid)
}

/// Fork a subshell child that runs a program with the supplied stdio.
pub(crate) fn spawn_subshell(
    shell: &mut Shell,
    env: &EnvRef,
    body: &Program,
    io: StageIo,
    pgid: Option<i32>,
) -> Result<i32, RshError> {
    spawn_task(shell, env, ChildTask::Program(body), io, pgid)
}
