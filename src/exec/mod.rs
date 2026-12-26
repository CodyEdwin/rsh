//! Command execution: native external programs, pipelines, redirections and
//! job control. No command is ever routed through bash.

pub mod expand;
pub mod jobs;

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;

use crate::exec::expand::{expand_target, expand_word_to_args, is_block_word, parse_block};
use crate::exec::jobs::{
    JobState, WaitOutcome, continue_group, reap_jobs, restore_termios, save_termios, tcset_pgrp,
    wait_foreground,
};
use crate::lang::ast::*;
use crate::lang::builtins;
use crate::lang::value::{EnvRef, RshError, Value};
use crate::shell::Shell;

pub use crate::lang::builtins::expand_tilde;

#[derive(Clone, Debug)]
pub enum ExecResolution {
    Found(PathBuf),
    NotFound,
    NotExecutable(PathBuf),
}

#[derive(Clone, Debug)]
pub struct PlannedExternal {
    /// Name as typed (becomes argv[0]).
    pub name: String,
    /// Full argument vector including argv[0].
    pub argv: Vec<String>,
    pub program: ExecResolution,
    pub redirs: Vec<(RedirKind, String)>,
}

#[derive(Clone, Debug)]
pub enum PlannedStage {
    Expr(Expr),
    Builtin {
        name: String,
        args: Vec<String>,
        blocks: Vec<Value>,
        redirs: Vec<(RedirKind, String)>,
    },
    External(PlannedExternal),
}

/// Resolve a command name against PATH and check execute permission.
pub fn resolve_executable(name: &str) -> ExecResolution {
    if name.is_empty() {
        return ExecResolution::NotFound;
    }
    if name.contains('/') {
        return check_executable(PathBuf::from(name));
    }
    let mut not_exec: Option<PathBuf> = None;
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let dir = if dir.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                dir
            };
            let candidate = dir.join(name);
            match check_executable(candidate.clone()) {
                ExecResolution::Found(p) => return ExecResolution::Found(p),
                ExecResolution::NotExecutable(p) => {
                    if not_exec.is_none() {
                        not_exec = Some(p);
                    }
                }
                ExecResolution::NotFound => {}
            }
        }
    }
    match not_exec {
        Some(p) => ExecResolution::NotExecutable(p),
        None => ExecResolution::NotFound,
    }
}

fn check_executable(path: PathBuf) -> ExecResolution {
    let Ok(meta) = std::fs::metadata(&path) else {
        return ExecResolution::NotFound;
    };
    if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
        ExecResolution::Found(path)
    } else if meta.is_file() || meta.is_dir() {
        ExecResolution::NotExecutable(path)
    } else {
        ExecResolution::NotFound
    }
}

fn plan_command_stage(
    shell: &mut Shell,
    env: &EnvRef,
    cmd: &CommandStage,
) -> Result<PlannedStage, RshError> {
    let mut words = cmd.words.clone();
    if words.is_empty() {
        return Err(RshError::new("empty command"));
    }

    // Interactive-style alias expansion, with a recursion guard.
    if shell.interactive {
        for _ in 0..16 {
            let raw = words[0].raw.trim();
            if raw.starts_with('^') {
                break;
            }
            let Some(value) = shell.aliases.get(raw).cloned() else {
                break;
            };
            let replacement = expand::alias_words(&value);
            if replacement.is_empty() {
                break;
            }
            let span = words[0].span;
            let mut next: Vec<Word> = replacement
                .into_iter()
                .map(|w| Word::new(w, span))
                .collect();
            next.extend(words[1..].iter().cloned());
            words = next;
        }
    }

    // `^cmd` forces the external binary even if a builtin has that name.
    let mut force_external = false;
    if words[0].raw.starts_with('^') {
        force_external = true;
        let raw = words[0].raw.clone();
        words[0] = Word::new(raw[1..].to_string(), words[0].span);
    }

    let mut args: Vec<String> = Vec::new();
    let mut blocks: Vec<Value> = Vec::new();
    for word in &words {
        if is_block_word(&word.raw) {
            if let Some(value) = parse_block(shell, env, &word.raw, word.span)? {
                blocks.push(value);
            }
            continue;
        }
        let expanded = expand_word_to_args(shell, env, &word.raw, word.span)?;
        args.extend(expanded);
    }
    if args.is_empty() {
        return Err(RshError::new("empty command"));
    }

    let mut redirs = Vec::with_capacity(cmd.redirs.len());
    for redir in &cmd.redirs {
        let target = expand_target(shell, env, &redir.target.raw, redir.target.span)?;
        redirs.push((redir.kind, target));
    }

    let name = args[0].clone();
    // `sort` and `env` double as common external programs. With command-line
    // arguments they mean the external tool (`sort -r file`, `env VAR=1 cmd`);
    // with no arguments (or a sort block) they are the rsh builtins. `^sort`
    // always forces the external binary.
    let builtin_shadowed_by_args = match name.as_str() {
        "sort" => blocks.is_empty() && args.len() > 1,
        "env" => args.len() > 1,
        _ => false,
    };
    if !force_external && !builtin_shadowed_by_args && builtins::is_command_builtin(&name) {
        return Ok(PlannedStage::Builtin {
            name,
            args: args[1..].to_vec(),
            blocks,
            redirs,
        });
    }
    let program = resolve_executable(&name);
    Ok(PlannedStage::External(PlannedExternal {
        name,
        argv: args,
        program,
        redirs,
    }))
}

fn plan_pipeline(
    shell: &mut Shell,
    env: &EnvRef,
    pipeline: &Pipeline,
) -> Result<Vec<PlannedStage>, RshError> {
    let mut planned = Vec::with_capacity(pipeline.stages.len());
    for stage in &pipeline.stages {
        match stage {
            Stage::Expr(expr) => planned.push(PlannedStage::Expr(expr.clone())),
            Stage::Command(cmd) => planned.push(plan_command_stage(shell, env, cmd)?),
        }
    }
    if planned.is_empty() {
        return Err(RshError::new("empty pipeline"));
    }
    Ok(planned)
}

/// Execute a parsed command line (a chain of pipelines joined by `&&`/`||`,
/// possibly backgrounded). Command failures are reported and recorded in
/// `shell.last_status`; they do not abort the surrounding script.
pub fn execute_command_line(
    shell: &mut Shell,
    env: &EnvRef,
    line: &CommandLine,
) -> Result<Value, RshError> {
    if line.items.is_empty() {
        return Ok(Value::Nil);
    }

    let mut last_value = Value::Nil;
    for item in &line.items {
        let should_run = match item.connector {
            Connector::Always => true,
            Connector::And => shell.last_status == 0,
            Connector::Or => shell.last_status != 0,
        };
        if !should_run {
            continue;
        }
        let planned = match plan_pipeline(shell, env, &item.pipeline) {
            Ok(p) => p,
            Err(e) => {
                report_command_error(e);
                shell.last_status = 1;
                last_value = Value::Nil;
                continue;
            }
        };
        let all_external = planned
            .iter()
            .all(|s| matches!(s, PlannedStage::External(_)));
        if item.background {
            if !all_external {
                eprintln!("rsh: background '&' is only supported for external commands");
                shell.last_status = 1;
                last_value = Value::Nil;
                continue;
            }
            match run_external_pipeline(shell, planned, true) {
                Ok(v) => last_value = v,
                Err(e) => {
                    report_command_error(e);
                    shell.last_status = 1;
                    last_value = Value::Nil;
                }
            }
            if shell.exit_requested.is_some() {
                break;
            }
            continue;
        }
        let result = if all_external {
            run_external_pipeline(shell, planned, false)
        } else {
            run_value_pipeline(shell, env, planned)
        };
        match result {
            Ok(v) => {
                // A foreground command pipeline's final value is its output,
                // just like stdout of an external pipeline. Emitting it here
                // means `echo hi | tr ...; next` prints even when more
                // statements follow, in scripts and in `-c` mode too.
                if !v.is_nil() {
                    shell.emit(&format!("{}\n", v.to_text()));
                    last_value = Value::Nil;
                } else {
                    last_value = v;
                }
            }
            Err(e) => {
                report_command_error(e);
                shell.last_status = 1;
                last_value = Value::Nil;
            }
        }
        if shell.exit_requested.is_some() {
            break;
        }
    }
    Ok(last_value)
}

fn report_command_error(e: impl std::fmt::Display) {
    eprintln!("rsh: {e}");
}

fn display_argv(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if a.is_empty() {
                "''".to_string()
            } else if a
                .chars()
                .any(|c| c.is_whitespace() || "'\"\\|&;<>()$`".contains(c))
            {
                format!("'{}'", a.replace('\'', "'\\''"))
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn external_display(exts: &[PlannedExternal]) -> String {
    exts.iter()
        .map(|e| display_argv(&e.argv))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Configure signal dispositions and process group for a child.
fn configure_child(cmd: &mut Command, pgid: Option<i32>) {
    // SAFETY: the closure runs between fork and exec and only calls
    // async-signal-safe libc functions.
    unsafe {
        cmd.pre_exec(move || {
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
            if let Some(pg) = pgid {
                let _ = libc::setpgid(0, pg);
            }
            Ok(())
        });
    }
}

fn open_read(path: &str) -> std::io::Result<File> {
    File::open(path)
}

fn open_write_redir(path: &str, append: bool) -> std::io::Result<File> {
    if append {
        OpenOptions::new().create(true).append(true).open(path)
    } else {
        OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(path)
    }
}

fn write_redirect(kind: RedirKind, path: &str, content: &str) -> Result<(), RshError> {
    let append = kind == RedirKind::Append;
    let mut file =
        open_write_redir(path, append).map_err(|e| RshError::new(format!("{path}: {e}")))?;
    file.write_all(content.as_bytes())
        .map_err(|e| RshError::new(format!("{path}: {e}")))
}

#[derive(Default)]
struct StageIo {
    stdin: Option<Stdio>,
    stdout: Option<Stdio>,
    stderr: Option<Stdio>,
}

/// Open every redirection of a stage in order, later ones replacing earlier
/// ones for the same fd.
fn build_stage_io(redirs: &[(RedirKind, String)]) -> Result<StageIo, RshError> {
    let mut io = StageIo::default();
    for (kind, path) in redirs {
        match kind {
            RedirKind::Read => {
                let f = open_read(path).map_err(|e| RshError::new(format!("{path}: {e}")))?;
                io.stdin = Some(Stdio::from(f));
            }
            RedirKind::Write => {
                let f = open_write_redir(path, false)
                    .map_err(|e| RshError::new(format!("{path}: {e}")))?;
                io.stdout = Some(Stdio::from(f));
            }
            RedirKind::Append => {
                let f = open_write_redir(path, true)
                    .map_err(|e| RshError::new(format!("{path}: {e}")))?;
                io.stdout = Some(Stdio::from(f));
            }
            RedirKind::StderrWrite => {
                let f = open_write_redir(path, false)
                    .map_err(|e| RshError::new(format!("{path}: {e}")))?;
                io.stderr = Some(Stdio::from(f));
            }
            RedirKind::StderrAppend => {
                let f = open_write_redir(path, true)
                    .map_err(|e| RshError::new(format!("{path}: {e}")))?;
                io.stderr = Some(Stdio::from(f));
            }
        }
    }
    Ok(io)
}

fn last_read_redir(redirs: &[(RedirKind, String)]) -> Option<String> {
    redirs
        .iter()
        .rev()
        .find(|(k, _)| *k == RedirKind::Read)
        .map(|(_, p)| p.clone())
}

fn last_out_redir(redirs: &[(RedirKind, String)]) -> Option<(RedirKind, String)> {
    redirs
        .iter()
        .rev()
        .find(|(k, _)| matches!(k, RedirKind::Write | RedirKind::Append))
        .cloned()
}

// ---------------------------------------------------------------------------
// Pure external pipelines (including a single external command)
// ---------------------------------------------------------------------------

fn run_external_pipeline(
    shell: &mut Shell,
    planned: Vec<PlannedStage>,
    background: bool,
) -> Result<Value, RshError> {
    let exts: Vec<PlannedExternal> = planned
        .into_iter()
        .map(|s| match s {
            PlannedStage::External(e) => e,
            _ => unreachable!("checked by caller"),
        })
        .collect();
    let display = external_display(&exts);
    let last_pid_status = 0;

    // Fail before spawning anything if a program cannot be executed.
    for ext in &exts {
        match &ext.program {
            ExecResolution::NotFound => {
                eprintln!("rsh: command not found: {}", ext.name);
                shell.last_status = 127;
                return Ok(Value::Nil);
            }
            ExecResolution::NotExecutable(path) => {
                eprintln!("rsh: permission denied: {}", path.display());
                shell.last_status = 126;
                return Ok(Value::Nil);
            }
            ExecResolution::Found(_) => {}
        }
    }

    // Open all redirections up front so errors don't leave half a pipeline.
    let mut ios: Vec<StageIo> = Vec::with_capacity(exts.len());
    for ext in &exts {
        match build_stage_io(&ext.redirs) {
            Ok(io) => ios.push(io),
            Err(e) => {
                report_command_error(e);
                shell.last_status = 1;
                return Ok(Value::Nil);
            }
        }
    }

    let n = exts.len();
    let mut read_ends: Vec<Option<OwnedFd>> = Vec::with_capacity(n.saturating_sub(1));
    let mut write_ends: Vec<Option<OwnedFd>> = Vec::with_capacity(n.saturating_sub(1));
    for _ in 0..n.saturating_sub(1) {
        // O_CLOEXEC is essential: without it, sibling stages inherit each
        // other's pipe ends and readers never see EOF (e.g. `yes | head`).
        let (r, w) = nix::unistd::pipe2(nix::fcntl::OFlag::O_CLOEXEC)
            .map_err(|e| RshError::new(format!("pipe: {e}")))?;
        read_ends.push(Some(r));
        write_ends.push(Some(w));
    }

    let job_control = shell.job_control_active();
    let mut children: Vec<Child> = Vec::with_capacity(n);
    let mut pids: Vec<i32> = Vec::with_capacity(n);
    let mut pid_failure: Option<i32> = None;
    let mut failed_spawn: Option<String> = None;

    for (i, ext) in exts.iter().enumerate() {
        let ExecResolution::Found(program) = &ext.program else {
            unreachable!("checked above");
        };
        let mut cmd = Command::new(program);
        cmd.arg0(&ext.name);
        if ext.argv.len() > 1 {
            cmd.args(&ext.argv[1..]);
        }

        if let Some(stdio) = ios[i].stdin.take() {
            cmd.stdin(stdio);
        } else if i > 0 {
            // stdin from the previous stage's pipe
            if let Some(fd) = read_ends[i - 1].take() {
                cmd.stdin(Stdio::from(fd));
            }
        }

        if let Some(stdio) = ios[i].stdout.take() {
            cmd.stdout(stdio);
        } else if i + 1 < n {
            if let Some(fd) = write_ends[i].take() {
                cmd.stdout(Stdio::from(fd));
            }
        }

        if let Some(stdio) = ios[i].stderr.take() {
            cmd.stderr(stdio);
        }

        let child_pgid = if job_control {
            if i == 0 { Some(0) } else { Some(pids[0]) }
        } else {
            None
        };
        configure_child(&mut cmd, child_pgid);

        match cmd.spawn() {
            Ok(child) => {
                let pid = child.id() as i32;
                if job_control {
                    let pgid = if i == 0 { pid } else { pids[0] };
                    // Parent-side setpgid closes the race with the child.
                    // SAFETY: plain libc call; failure means the child already
                    // set the group or exited, which the wait path handles.
                    unsafe {
                        let _ = libc::setpgid(pid, pgid);
                    }
                }
                pids.push(pid);
                children.push(child);
            }
            Err(e) => {
                let status = if e.kind() == std::io::ErrorKind::NotFound {
                    127
                } else {
                    126
                };
                failed_spawn = Some(format!("{}: {e}", ext.name));
                pid_failure = Some(status);
                break;
            }
        }
    }

    // Close every pipe end still held by the parent so readers see EOF.
    drop(read_ends);
    drop(write_ends);
    drop(ios);

    if let Some(status) = pid_failure {
        // Clean up any stages already started.
        for child in &mut children {
            let _ = child.kill();
        }
        for pid in &pids {
            let _ = nix::sys::wait::waitpid(nix::unistd::Pid::from_raw(*pid), None);
        }
        if let Some(msg) = failed_spawn {
            eprintln!("rsh: {msg}");
        }
        shell.last_status = status;
        return Ok(Value::Nil);
    }

    if pids.is_empty() {
        shell.last_status = 0;
        return Ok(Value::Nil);
    }

    let last_pid = *pids.last().unwrap_or(&last_pid_status);

    if background {
        // Without job control the children stay in the shell's process group;
        // record no pgid (0) so `bg`/`fg` only signal the individual pids
        // instead of calling killpg with a pid that is not a group id.
        let job_pgid = if job_control { pids[0] } else { 0 };
        let id = shell
            .jobs
            .add(job_pgid, pids.clone(), display.clone(), JobState::Running);
        if shell.interactive {
            shell.emit(&format!("[{id}] {}\n", pids[0]));
        }
        shell.last_status = 0;
        let _ = last_pid;
        return Ok(Value::Nil);
    }

    if job_control {
        let saved_term = save_termios();
        tcset_pgrp(pids[0]);
        let outcome = wait_foreground(pids[0], &pids, last_pid, true);
        tcset_pgrp(shell.shell_pgid);
        restore_termios(saved_term);
        drop(children);
        match outcome {
            WaitOutcome::Exited(status) => {
                shell.last_status = status;
            }
            WaitOutcome::Stopped { signal, remaining } => {
                let id = shell
                    .jobs
                    .add(pids[0], remaining, display.clone(), JobState::Stopped);
                eprintln!();
                eprintln!("[{id}]+  Stopped                 {display}");
                shell.last_status = 128 + signal;
            }
        }
    } else {
        let outcome = wait_foreground(0, &pids, last_pid, false);
        drop(children);
        match outcome {
            WaitOutcome::Exited(status) => shell.last_status = status,
            WaitOutcome::Stopped { signal, .. } => shell.last_status = 128 + signal,
        }
    }
    Ok(Value::Nil)
}

// ---------------------------------------------------------------------------
// Value pipelines (expressions, builtins and captured external commands)
// ---------------------------------------------------------------------------

fn run_value_pipeline(
    shell: &mut Shell,
    env: &EnvRef,
    stages: Vec<PlannedStage>,
) -> Result<Value, RshError> {
    let mut input: Option<Value> = None;
    let mut last_status = 0i32;
    let stage_count = stages.len();

    for (stage_index, stage) in stages.into_iter().enumerate() {
        let is_last = stage_index + 1 == stage_count;
        match stage {
            PlannedStage::Expr(expr) => {
                let value = shell.eval_expr(&expr, env)?;
                input = Some(value);
                last_status = 0;
            }
            PlannedStage::Builtin {
                name,
                args,
                blocks,
                redirs,
            } => {
                // `< file` feeds a file's lines into the builtin.
                if let Some(path) = last_read_redir(&redirs) {
                    let bytes =
                        std::fs::read(&path).map_err(|e| RshError::new(format!("{path}: {e}")))?;
                    let text = String::from_utf8_lossy(&bytes);
                    input = Some(Value::list(
                        text.lines().map(|l| Value::Str(l.to_string())).collect(),
                    ));
                }

                let out_redir = last_out_redir(&redirs);
                // Builtins always write into a buffer first. That lets their
                // stdout be redirected, piped to the next stage, or emitted
                // once the pipeline finishes, whichever the context needs.
                let previous_capture = shell.output_capture.replace(String::new());
                let result =
                    builtins::run_builtin(shell, env, &name, &args, &blocks, input.clone());
                let captured_text = shell.output_capture.take().unwrap_or_default();
                shell.output_capture = previous_capture;
                let value = match result {
                    Ok(v) => v,
                    Err(e) => {
                        if !captured_text.is_empty() {
                            shell.emit(&captured_text);
                        }
                        return Err(e);
                    }
                };

                if let Some((kind, path)) = out_redir {
                    let mut content = captured_text;
                    if !value.is_nil() {
                        content.push_str(&value.to_text());
                        content.push('\n');
                    }
                    write_redirect(kind, &path, &content)?;
                    input = Some(Value::Nil);
                    last_status = 0;
                } else if !captured_text.is_empty() {
                    if is_last {
                        shell.emit(&captured_text);
                        input = Some(Value::Nil);
                    } else {
                        input = Some(Value::list(
                            captured_text
                                .lines()
                                .map(|l| Value::Str(l.to_string()))
                                .collect(),
                        ));
                    }
                    let preserve = matches!(name.as_str(), "fg" | "wait");
                    last_status = if preserve { shell.last_status } else { 0 };
                } else {
                    input = Some(value);
                    let preserve = matches!(name.as_str(), "fg" | "wait");
                    last_status = if preserve { shell.last_status } else { 0 };
                }
                if shell.exit_requested.is_some() {
                    break;
                }
            }
            PlannedStage::External(ext) => {
                let (status, value) = run_captured_external(shell, &ext, input.as_ref())?;
                last_status = status;
                input = Some(value);
                if shell.exit_requested.is_some() {
                    break;
                }
            }
        }
    }

    shell.last_status = last_status;
    Ok(input.unwrap_or(Value::Nil))
}

fn input_to_stdin(value: &Value) -> String {
    let mut text = value.to_text();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Run one external command in a captured pipeline. Its stdout becomes a list
/// of lines (unless redirected to a file). Returns the exit status and value.
fn run_captured_external(
    shell: &mut Shell,
    ext: &PlannedExternal,
    input: Option<&Value>,
) -> Result<(i32, Value), RshError> {
    let program = match &ext.program {
        ExecResolution::Found(p) => p.clone(),
        ExecResolution::NotFound => {
            eprintln!("rsh: command not found: {}", ext.name);
            return Ok((127, Value::list(Vec::new())));
        }
        ExecResolution::NotExecutable(p) => {
            eprintln!("rsh: permission denied: {}", p.display());
            return Ok((126, Value::list(Vec::new())));
        }
    };
    let io = build_stage_io(&ext.redirs)?;
    let capture_stdout = io.stdout.is_none();

    let mut cmd = Command::new(&program);
    cmd.arg0(&ext.name);
    if ext.argv.len() > 1 {
        cmd.args(&ext.argv[1..]);
    }

    let mut pipe_stdin: Option<Stdio> = None;
    if let Some(stdio) = io.stdin {
        cmd.stdin(stdio);
    } else if input.is_some() {
        cmd.stdin(Stdio::piped());
        pipe_stdin = Some(Stdio::piped());
    }
    if let Some(stdio) = io.stdout {
        cmd.stdout(stdio);
    } else {
        cmd.stdout(Stdio::piped());
    }
    if let Some(stdio) = io.stderr {
        cmd.stderr(stdio);
    }

    let job_control = shell.job_control_active();
    configure_child(&mut cmd, if job_control { Some(0) } else { None });

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rsh: {}: {e}", ext.name);
            let status = if e.kind() == std::io::ErrorKind::NotFound {
                127
            } else {
                126
            };
            return Ok((status, Value::list(Vec::new())));
        }
    };
    let pid = child.id() as i32;
    if job_control {
        // SAFETY: plain libc call; errors are harmless here.
        unsafe {
            let _ = libc::setpgid(pid, pid);
        }
        tcset_pgrp(pid);
    }
    let saved_term = if job_control { save_termios() } else { None };

    // Feed pipeline input from a helper thread so a child that writes a lot
    // before reading stdin cannot deadlock us.
    let writer = if pipe_stdin.is_some() {
        if let (Some(mut stdin), Some(value)) = (child.stdin.take(), input) {
            let data = input_to_stdin(value);
            Some(thread::spawn(move || {
                let _ = stdin.write_all(data.as_bytes());
                let _ = stdin.flush();
            }))
        } else {
            None
        }
    } else {
        None
    };

    let output = child
        .wait_with_output()
        .map_err(|e| RshError::new(format!("{}: {e}", ext.name)))?;
    if let Some(handle) = writer {
        let _ = handle.join();
    }
    if job_control {
        tcset_pgrp(shell.shell_pgid);
        restore_termios(saved_term);
    }

    let status = match output.status.code() {
        Some(code) => code,
        None => 128 + output.status.signal().unwrap_or(0),
    };
    let value = if capture_stdout {
        let text = String::from_utf8_lossy(&output.stdout);
        Value::list(text.lines().map(|l| Value::Str(l.to_string())).collect())
    } else {
        Value::list(Vec::new())
    };
    Ok((status, value))
}

/// Re-exported for builtins that need to reap background jobs before acting.
pub fn reap_background(shell: &mut Shell) {
    reap_jobs(shell);
}

/// Re-exported continuation helper for job builtins.
pub fn resume_job_group(pgid: i32) -> Result<(), String> {
    continue_group(pgid)
}
