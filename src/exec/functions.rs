//! Bash-style shell function calls, `local` frames and `return` status.

use crate::lang::eval::Flow;
use crate::lang::value::{Env, EnvRef, RshError, Value};
use crate::shell::Shell;

/// Extract an exit status from an rsh `return` value: numeric values become
/// statuses, bare `return` preserves the current status.
pub(crate) fn return_status(shell: &Shell, value: &Value) -> i32 {
    match value {
        Value::Nil => shell.last_status,
        Value::Int(i) => *i as i32,
        Value::Str(s) => s.trim().parse::<i32>().unwrap_or(shell.last_status),
        _ => shell.last_status,
    }
}

/// Record the previous process-environment value once per active function
/// frame so exports of locals (and prefix assignments) can be undone.
pub(crate) fn backup_process_env(shell: &mut Shell, name: &str) {
    let Some(backups) = shell.local_env_backups.last_mut() else {
        return;
    };
    if backups.iter().any(|(k, _)| k == name) {
        return;
    }
    backups.push((name.to_string(), std::env::var_os(name)));
}

/// Export a variable to child processes, backing up local/prefix values.
pub(crate) fn export_env_var(shell: &mut Shell, name: &str, value: &str) {
    let is_local = shell
        .local_frames
        .iter()
        .any(|frame| frame.borrow().has_local(name));
    let in_call = shell.function_depth > 0;
    if in_call && is_local {
        backup_process_env(shell, name);
    }
    // SAFETY: environment mutation happens on the shell thread.
    unsafe {
        std::env::set_var(name, value);
    }
}

fn restore_backups(backups: Vec<(String, Option<std::ffi::OsString>)>) {
    for (name, original) in backups.into_iter().rev() {
        // SAFETY: environment restoration happens on the shell thread.
        unsafe {
            match original {
                Some(value) => std::env::set_var(&name, value),
                None => std::env::remove_var(&name),
            }
        }
    }
}

/// Call a shell function in the current shell process (single-stage commands).
/// For pipeline/background stages the caller forks first and invokes this in
/// the child. Positional parameters and `local` frames are saved/restored.
pub fn call_shell_function(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    args: &[String],
    env_overrides: &[(String, String)],
) -> Result<i32, RshError> {
    let Some(function) = shell.functions.get(name).cloned() else {
        return Err(RshError::new(format!("{name}: shell function not found")));
    };
    if shell.function_depth >= 512 {
        return Err(RshError::new(format!(
            "{name}: maximum shell function recursion depth exceeded"
        )));
    }
    let saved_positional = std::mem::replace(&mut shell.positional, args.to_vec());
    let saved_line = shell.current_line;
    let call_line = shell.current_line;
    shell.frames.push(crate::shell::Frame {
        name: Some(name.to_string()),
        line: call_line,
        source: function.source.clone(),
    });
    shell.sync_introspection();
    let frame = Env::function_child(env);
    for (k, v) in env_overrides {
        frame.borrow_mut().define(k.clone(), Value::Str(v.clone()));
    }
    shell.local_frames.push(frame.clone());
    shell.function_depth += 1;
    shell.local_env_backups.push(Vec::new());
    for (k, v) in env_overrides {
        backup_process_env(shell, k);
        // SAFETY: environment mutation happens on the shell thread.
        unsafe {
            std::env::set_var(k, v);
        }
    }
    let result = (|| -> Result<i32, RshError> {
        let flow = shell.exec_program(&function.body, &frame)?;
        let code = match flow {
            Flow::Normal(_) => shell.last_status,
            Flow::Return(value) => return_status(shell, &value),
            Flow::Break => return Err(RshError::new("'break' outside a loop")),
            Flow::Continue => return Err(RshError::new("'continue' outside a loop")),
        };
        if let Some(exit_code) = shell.exit_requested {
            shell.last_status = exit_code;
            return Ok(exit_code);
        }
        shell.last_status = code;
        Ok(code)
    })();
    if let Some(backups) = shell.local_env_backups.pop() {
        restore_backups(backups);
    }
    shell.function_depth = shell.function_depth.saturating_sub(1);
    shell.local_frames.pop();
    shell.positional = saved_positional;
    shell.return_requested = None;
    shell.frames.pop();
    shell.sync_introspection();
    shell.current_line = saved_line;
    result
}

/// Run a shell function in a forked subshell with no arguments (`(f)`).
pub fn call_function_in_subshell(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
) -> Result<i32, RshError> {
    let io = crate::exec::StageIo::default();
    let task = crate::exec::subshell::ChildTask::Function {
        name,
        args: &[],
        env_overrides: &[],
    };
    let pid = crate::exec::subshell::spawn_task(shell, env, task, io, None)?;
    let mut code = 0i32;
    loop {
        match nix::sys::wait::waitpid(nix::unistd::Pid::from_raw(pid), None) {
            Ok(nix::sys::wait::WaitStatus::Exited(_, c)) => {
                code = c;
                break;
            }
            Ok(nix::sys::wait::WaitStatus::Signaled(_, sig, _)) => {
                code = 128 + sig as i32;
                break;
            }
            Ok(_) => continue,
            Err(nix::errno::Errno::EINTR) => continue,
            Err(_) => break,
        }
    }
    shell.last_status = code;
    Ok(code)
}
