//! Command execution: native external programs, pipelines, redirections and
//! job control. No command is ever routed through bash.

pub mod capture;
pub mod expand;
pub mod functions;
pub mod jobs;
pub mod subshell;
pub mod traps;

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
    wait_foreground_detailed,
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
pub struct PlannedRedir {
    pub kind: RedirKind,
    /// Expanded path, or the source fd digit for `FdDup`.
    pub target: String,
    /// Stdin text for heredocs and here-strings.
    pub data: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PlannedExternal {
    /// Name as typed (becomes argv[0]).
    pub name: String,
    /// Full argument vector including argv[0].
    pub argv: Vec<String>,
    pub program: ExecResolution,
    pub redirs: Vec<PlannedRedir>,
    /// Prefix `NAME=value` assignments applied to the child environment.
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
/// One `NAME=value` / `NAME+=value` word in a bare-assignment stage: the name,
/// the raw (unexpanded) value text, and whether the operator was `+=`.
pub struct AssignPair {
    pub name: String,
    pub raw: String,
    pub append: bool,
}

#[derive(Clone, Debug)]
pub enum PlannedStage {
    Expr(Expr),
    Builtin {
        name: String,
        args: Vec<String>,
        blocks: Vec<Value>,
        redirs: Vec<PlannedRedir>,
        /// Prefix `NAME=value` assignments visible only to this builtin.
        env: Vec<(String, String)>,
    },
    External(PlannedExternal),
    /// Fork-isolated `( ... )` stage with parent-expanded redirections.
    Subshell {
        body: Program,
        redirs: Vec<PlannedRedir>,
    },
    /// Brace group `{ ...; }` stage.
    Brace {
        body: Program,
        redirs: Vec<PlannedRedir>,
    },
    /// POSIX compound statement used as a pipeline/chain stage.
    Compound(Box<Stmt>),
    /// Bash-style shell function call stage.
    Function {
        name: String,
        args: Vec<String>,
        redirs: Vec<PlannedRedir>,
        env: Vec<(String, String)>,
    },
    /// A command stage that is nothing but `NAME=value` words. Bash assigns
    /// these to the shell itself (`X=1 && ...`, `X=1 | cat`, `X=1 &`), unlike a
    /// true prefix assignment which needs a command word. Each pair carries the
    /// raw value, expanded when the stage actually runs, and whether the
    /// operator was `+=` (append) rather than `=`.
    Assign {
        pairs: Vec<AssignPair>,
        redirs: Vec<PlannedRedir>,
    },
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

/// Expand and validate redirections (shared by simple commands and compound
/// commands such as `for ...; done > file`).
pub fn plan_redirs(
    shell: &mut Shell,
    env: &EnvRef,
    cmd_redirs: &[Redir],
) -> Result<Vec<PlannedRedir>, RshError> {
    let mut redirs = Vec::with_capacity(cmd_redirs.len());
    for redir in cmd_redirs {
        match redir.kind {
            RedirKind::Heredoc => {
                let (body, quoted) = redir
                    .heredoc
                    .as_ref()
                    .map(|h| (h.text.as_str(), h.quoted))
                    .unwrap_or(("", true));
                let text = if quoted {
                    body.to_string()
                } else {
                    expand::expand_heredoc(shell, env, body, redir.span)?
                };
                redirs.push(PlannedRedir {
                    kind: redir.kind,
                    target: String::new(),
                    data: Some(text),
                });
            }
            RedirKind::HereString => {
                let word = expand_target(shell, env, &redir.target.raw, redir.target.span)?;
                redirs.push(PlannedRedir {
                    kind: redir.kind,
                    target: String::new(),
                    data: Some(format!("{word}\n")),
                });
            }
            RedirKind::FdDup(_) => {
                let fd = expand_target(shell, env, &redir.target.raw, redir.target.span)?;
                if fd.is_empty() || !fd.chars().all(|c| c.is_ascii_digit()) {
                    return Err(RshError::new(format!(
                        "invalid file descriptor '{fd}' in redirection"
                    )));
                }
                let numeric: u8 = fd.parse().unwrap_or(u8::MAX);
                if numeric > 2 {
                    return Err(RshError::new(format!(
                        "redirection to fd {numeric} is not supported (only 0, 1, 2)"
                    )));
                }
                redirs.push(PlannedRedir {
                    kind: redir.kind,
                    target: fd,
                    data: None,
                });
            }
            _ => {
                let target = expand_target(shell, env, &redir.target.raw, redir.target.span)?;
                if shell.noclobber
                    && matches!(redir.kind, RedirKind::Write | RedirKind::WriteBoth)
                    && std::path::Path::new(&target).exists()
                {
                    return Err(RshError::new(format!(
                        "{target}: cannot overwrite existing file (noclobber)"
                    )));
                }
                redirs.push(PlannedRedir {
                    kind: redir.kind,
                    target,
                    data: None,
                });
            }
        }
    }
    Ok(redirs)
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

    // Prefix environment assignments: `FOO=bar cmd args...`. They apply only
    // to this command (external env or a temporary lexical binding for
    // builtins), never to the shell itself.
    let mut env_overrides: Vec<(String, String)> = Vec::new();
    // Leading `NAME=value` words. When they are the *entire* stage (`X=1`,
    // `Y=$(cmd)` as a chain item, pipeline stage or background command) bash
    // assigns them to the shell itself, so they become an `Assign` stage with
    // values expanded when it runs. Otherwise they are prefix assignments that
    // apply only to this one command.
    let mut leading: Vec<AssignPair> = Vec::new();
    let mut idx = 0usize;
    while let Some((name, value_raw, append)) =
        words.get(idx).and_then(|w| split_env_assignment(&w.raw))
    {
        leading.push(AssignPair {
            name: name.to_string(),
            raw: value_raw.to_string(),
            append,
        });
        idx += 1;
    }
    let bare_assigns = if idx > 0 && idx == words.len() {
        // The whole stage is assignments: a shell assignment, not a prefix.
        words.clear();
        leading
    } else {
        for (i, pair) in leading.into_iter().enumerate() {
            let span = words[i].span;
            let expanded = expand::expand_word(shell, env, &pair.raw, span)?;
            // A prefix `NAME+=value cmd` is a prefix assignment only: bash
            // appends within the temporary environment, never to the shell.
            let text = if pair.append {
                let current = env.borrow().get(&pair.name).map(|v| v.to_text());
                match current {
                    Some(existing) => format!("{existing}{}", expanded.text),
                    None => expanded.text,
                }
            } else {
                expanded.text
            };
            env_overrides.push((pair.name, text));
        }
        words.drain(0..idx);
        Vec::new()
    };
    if words.is_empty() {
        // `NAME=value` (or several) with no command: a shell assignment stage.
        // Bash performs it in the current shell, except when the stage is piped
        // or backgrounded, where it runs in a child and the parent is unchanged.
        let redirs = plan_redirs(shell, env, &cmd.redirs)?;
        return Ok(PlannedStage::Assign {
            pairs: bare_assigns,
            redirs,
        });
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
    // `[[ ... ]]` operands undergo expansion but no word splitting or pathname
    // globbing, so `[[ $x == a* ]]` matches the pattern even if `a*` files exist.
    let double_bracket = words.first().is_some_and(|w| w.raw == "[[");
    // Declaration builtins (`export`, `local`, `declare`, `typeset`) expand
    // their arguments in assignment context: `NAME=value` keeps the expanded
    // value whole (no word splitting, no globbing), like bash does.
    let declaration_builtin = matches!(
        words.first().map(|w| w.raw.as_str()),
        Some("export" | "local" | "declare" | "typeset")
    );
    let mut previous_raw = String::new();
    for word in &words {
        if !double_bracket && is_block_word(&word.raw) && word.raw.trim() != "{}" {
            if let Some(value) = parse_block(shell, env, &word.raw, word.span)? {
                blocks.push(value);
            }
            previous_raw = word.raw.clone();
            continue;
        }
        let mut expanded = if double_bracket {
            let raw = if previous_raw == "=~"
                && !word.raw.contains(['\'', '"'])
                && word.raw.contains('\\')
            {
                // In `[[ x =~ a\+b ]]` the backslash is a regex escape, not a
                // shell quote escape; double it so word expansion preserves it.
                word.raw.replace('\\', "\\\\")
            } else {
                word.raw.clone()
            };
            vec![expand_target(shell, env, &raw, word.span)?]
        } else if declaration_builtin && split_env_assignment(&word.raw).is_some() {
            vec![expand_target(shell, env, &word.raw, word.span)?]
        } else {
            expand_word_to_args(shell, env, &word.raw, word.span)?
        };
        // Bash treats a completely quoted regex RHS as a literal string.
        if double_bracket && previous_raw == "=~" && word_is_quoted_literal(&word.raw) {
            for value in &mut expanded {
                *value = escape_ere_literal(value);
            }
        }
        previous_raw = word.raw.clone();
        args.extend(expanded);
    }
    if args.is_empty() {
        return Err(RshError::new("empty command"));
    }

    let redirs = plan_redirs(shell, env, &cmd.redirs)?;

    // Effective environment for this command: prefix assignments inherited
    // from an enclosing builtin (`FOO=bar eval '...'`) plus this command's own.
    let mut effective_env = shell.prefix_env.clone();
    for (k, v) in env_overrides {
        if let Some(slot) = effective_env.iter_mut().find(|(name, _)| *name == k) {
            slot.1 = v;
        } else {
            effective_env.push((k, v));
        }
    }
    let env_overrides = effective_env;

    let name = args[0].clone();
    // `sort` and `env` double as common external programs. With command-line
    // arguments they mean the external tool (`sort -r file`, `env VAR=1 cmd`);
    // with no arguments (or a sort block) they are the rsh builtins. `^sort`
    // always forces the external binary.
    let builtin_shadowed_by_args = match name.as_str() {
        "sort" => blocks.is_empty() && args.len() > 1,
        "env" => args.len() > 1 || !env_overrides.is_empty(),
        _ => false,
    };
    if !force_external && shell.functions.contains_key(&name) {
        return Ok(PlannedStage::Function {
            name,
            args: args[1..].to_vec(),
            redirs,
            env: env_overrides,
        });
    }
    if !force_external && !builtin_shadowed_by_args && builtins::is_command_builtin(&name) {
        return Ok(PlannedStage::Builtin {
            name,
            args: args[1..].to_vec(),
            blocks,
            redirs,
            env: env_overrides,
        });
    }
    let program = resolve_executable(&name);
    Ok(PlannedStage::External(PlannedExternal {
        name,
        argv: args,
        program,
        redirs,
        env: env_overrides,
    }))
}

/// True when the whole raw word is one single- or double-quoted string.
fn word_is_quoted_literal(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] {
        return false;
    }
    match bytes[0] {
        b'\'' => !raw[1..raw.len() - 1].contains('\''),
        b'"' => {
            let mut escape = false;
            for &b in &bytes[1..bytes.len() - 1] {
                if escape {
                    escape = false;
                } else if b == b'\\' {
                    escape = true;
                } else if b == b'"' {
                    return false;
                }
            }
            true
        }
        _ => false,
    }
}

/// Escape POSIX ERE metacharacters so a quoted RHS matches literally.
fn escape_ere_literal(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 2);
    for ch in value.chars() {
        if matches!(
            ch,
            '.' | '^' | '$' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Split `NAME=value...` / `NAME+=value...` into the name, the raw value text
/// and whether the operator was `+=`. Only a leading unquoted identifier
/// immediately followed by `=` or `+=` qualifies.
fn split_env_assignment(raw: &str) -> Option<(&str, &str, bool)> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return None;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'+') && bytes.get(i + 1) == Some(&b'=') {
        Some((&raw[..i], &raw[i + 2..], true))
    } else if bytes.get(i) == Some(&b'=') {
        Some((&raw[..i], &raw[i + 1..], false))
    } else {
        None
    }
}

/// Append `value` to a variable that may already exist, following bash's
/// `NAME+=value` rules: scalar concatenation for a plain variable, append to
/// element 0 for an indexed array, and key `0` for an associative array.
pub(crate) fn append_shell_value(existing: Option<Value>, value: String) -> Value {
    match existing {
        Some(Value::Array(rc)) => {
            // Bash appends a scalar RHS to *element 0* of an indexed array
            // (`a=(x y); a+=W` -> a[0]=xW), creating index 0 when the array is
            // empty or sparse.
            {
                let mut items = rc.borrow_mut();
                if items.is_empty() {
                    items.push(None);
                }
                let slot = items[0].get_or_insert_with(String::new);
                slot.push_str(&value);
            }
            Value::Array(rc)
        }
        Some(Value::Assoc(rc)) => {
            // Bash: `m+=W` sets key 0 on an associative array.
            {
                let mut pairs = rc.borrow_mut();
                match pairs.iter_mut().find(|(k, _)| k == "0") {
                    Some((_, v)) => v.push_str(&value),
                    None => pairs.push(("0".to_string(), value)),
                }
            }
            Value::Assoc(rc)
        }
        Some(other) => Value::Str(format!("{}{value}", other.to_text())),
        None => Value::Str(value),
    }
}

/// Perform a bare `NAME=value` stage (`X=1 && ...`, `X=1 | cmd`, `X=1 &`) in
/// the current shell. Each value expands at run time, left to right, so
/// `A=1 B=$A` sees `A`; the right-hand side is never split or globbed.
pub(crate) fn run_assign_stage(
    shell: &mut Shell,
    env: &EnvRef,
    pairs: &[AssignPair],
) -> Result<(), RshError> {
    // bash: a bare assignment's status is its last command substitution's, or
    // 0 when there is none (`false; X=1` is 0, `X=$(exit 3)` is 3).
    shell.last_subst_status = None;
    for pair in pairs {
        let value = crate::exec::expand::expand_target(shell, env, &pair.raw, Span::default())?;
        let resolved = if pair.append {
            let existing = env.borrow().get(&pair.name);
            append_shell_value(existing, value)
        } else {
            Value::Str(value)
        };
        shell.assign_shell_var(env, &pair.name, resolved);
    }
    shell.last_status = shell.last_subst_status.take().unwrap_or(0);
    Ok(())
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
            Stage::Subshell { body, redirs, .. } => {
                let planned_redirs = plan_redirs(shell, env, redirs)?;
                planned.push(PlannedStage::Subshell {
                    body: body.clone(),
                    redirs: planned_redirs,
                });
            }
            Stage::Brace { body, redirs, .. } => {
                let planned_redirs = plan_redirs(shell, env, redirs)?;
                planned.push(PlannedStage::Brace {
                    body: body.clone(),
                    redirs: planned_redirs,
                });
            }
            Stage::Compound { stmt, .. } => {
                planned.push(PlannedStage::Compound(stmt.clone()));
            }
        }
    }
    if planned.is_empty() {
        return Err(RshError::new("empty pipeline"));
    }
    Ok(planned)
}

/// Reconstruct a readable command string for `set -x` tracing.
fn trace_stage_text(stage: &PlannedStage) -> String {
    match stage {
        PlannedStage::External(ext) => display_argv(&ext.argv),
        PlannedStage::Builtin { name, args, .. } => {
            let mut words = vec![name.clone()];
            words.extend(args.iter().cloned());
            words.join(" ")
        }
        PlannedStage::Function { name, args, .. } => {
            let mut words = vec![name.clone()];
            words.extend(args.iter().cloned());
            words.join(" ")
        }
        PlannedStage::Subshell { .. } => "( ... )".to_string(),
        PlannedStage::Brace { .. } => "{ ...; }".to_string(),
        PlannedStage::Compound(_) => "(compound)".to_string(),
        PlannedStage::Assign { pairs, .. } => pairs
            .iter()
            .map(|p| {
                let op = if p.append { "+=" } else { "=" };
                format!("{}{op}{}", p.name, p.raw)
            })
            .collect::<Vec<_>>()
            .join(" "),
        PlannedStage::Expr(_) => "<expr>".to_string(),
    }
}

/// Emit one `set -x` trace line (with PS4 expansion) to stderr.
pub(crate) fn xtrace_line(shell: &mut Shell, text: &str) {
    if !shell.xtrace {
        return;
    }
    let raw_ps4 = shell
        .env
        .borrow()
        .get("PS4")
        .map(|v| v.to_text())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "+ ".to_string());
    let env = shell.env.clone();
    let ps4 = crate::exec::expand::expand_target(shell, &env, &raw_ps4, Span::default())
        .unwrap_or_else(|_| raw_ps4.clone());
    eprintln!("{ps4}{text}");
}

/// Emit a `set -x` trace line for a planned pipeline to stderr.
fn trace_pipeline(shell: &mut Shell, planned: &[PlannedStage]) {
    if !shell.xtrace {
        return;
    }
    let text = planned
        .iter()
        .map(trace_stage_text)
        .collect::<Vec<_>>()
        .join(" | ");
    xtrace_line(shell, &text);
}

/// Store the per-stage pipeline statuses in the `PIPESTATUS` shell array.
fn set_pipestatus(shell: &mut Shell, statuses: &[i32]) {
    shell.last_pipestatus = statuses.to_vec();
    let value = Value::array(statuses.iter().map(|s| s.to_string()).collect());
    shell.env.borrow_mut().define_global("PIPESTATUS", value);
}

fn sync_pipestatus(shell: &mut Shell) {
    let statuses = if shell.last_pipestatus.is_empty() {
        vec![shell.last_status]
    } else {
        shell.last_pipestatus.clone()
    };
    set_pipestatus(shell, &statuses);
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
    shell.last_errexit_exempt = false;
    for item in &line.items {
        let should_run = match item.connector {
            Connector::Always => true,
            Connector::And => shell.last_status == 0,
            Connector::Or => shell.last_status != 0,
        };
        if !should_run {
            shell.last_errexit_exempt = matches!(item.connector, Connector::And | Connector::Or);
            continue;
        }
        shell.last_errexit_exempt = false;
        let mut planned = match plan_pipeline(shell, env, &item.pipeline) {
            Ok(p) => p,
            Err(e) => {
                shell.cleanup_process_substitutions();
                report_and_status(shell, e);
                set_pipestatus(shell, &[shell.last_status]);
                last_value = Value::Nil;
                continue;
            }
        };
        trace_pipeline(shell, &planned);
        // A brace group or compound used alone (not piped/backgrounded) runs
        // in the current shell so variables, cwd and loop/return state persist.
        let mut direct_result: Option<Result<Value, RshError>> = None;
        if !item.background
            && planned.len() == 1
            && matches!(
                planned[0],
                PlannedStage::Brace { .. }
                    | PlannedStage::Compound(_)
                    | PlannedStage::Function { .. }
                    | PlannedStage::Assign { .. }
            )
        {
            let stage = planned.remove(0);
            direct_result = Some(match stage {
                PlannedStage::Brace { body, redirs } => {
                    with_planned_redirected_std(shell, &redirs, |shell| {
                        match shell.exec_program(&body, env)? {
                            crate::lang::eval::Flow::Normal(v) => Ok(v),
                            other => {
                                shell.deferred_flow = Some(other);
                                Ok(Value::Nil)
                            }
                        }
                    })
                }
                PlannedStage::Compound(stmt) => match shell.exec_stmt(&stmt, env) {
                    Ok(crate::lang::eval::Flow::Normal(v)) => Ok(v),
                    Ok(other) => {
                        shell.deferred_flow = Some(other);
                        Ok(Value::Nil)
                    }
                    Err(e) => Err(e),
                },
                PlannedStage::Function {
                    name,
                    args,
                    redirs,
                    env: overrides,
                } => with_planned_redirected_std(shell, &redirs, |shell| {
                    crate::exec::functions::call_shell_function(
                        shell, env, &name, &args, &overrides,
                    )?;
                    Ok(Value::Nil)
                }),
                PlannedStage::Assign { pairs, redirs } => {
                    with_planned_redirected_std(shell, &redirs, |shell| {
                        run_assign_stage(shell, env, &pairs)?;
                        Ok(Value::Nil)
                    })
                }
                _ => unreachable!("checked above"),
            });
            shell.cleanup_process_substitutions();
            shell.last_pipestatus = vec![shell.last_status];
        }
        let all_process = planned.iter().all(|s| {
            matches!(
                s,
                PlannedStage::External(_)
                    | PlannedStage::Subshell { .. }
                    | PlannedStage::Brace { .. }
                    | PlannedStage::Compound(_)
                    | PlannedStage::Function { .. }
                    | PlannedStage::Assign { .. }
            )
        });
        if item.background {
            if !all_process {
                shell.cleanup_process_substitutions();
                eprintln!(
                    "rsh: background '&' is only supported for external commands and subshells"
                );
                shell.last_status = 1;
                set_pipestatus(shell, &[1]);
                last_value = Value::Nil;
                continue;
            }
            match run_external_pipeline(shell, env, planned, true) {
                Ok(v) => last_value = v,
                Err(e) => {
                    report_command_error(e);
                    shell.last_status = 1;
                    last_value = Value::Nil;
                }
            }
            shell.cleanup_process_substitutions();
            if shell.last_pipestatus.is_empty() {
                shell.last_pipestatus = vec![shell.last_status];
            }
            sync_pipestatus(shell);
            if shell.exit_requested.is_some() {
                break;
            }
            continue;
        }
        let had_direct = direct_result.is_some();
        let result = if let Some(r) = direct_result {
            r
        } else if all_process {
            run_external_pipeline(shell, env, planned, false)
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
                report_and_status(shell, e);
                if shell.last_pipestatus.is_empty() {
                    shell.last_pipestatus = vec![shell.last_status];
                }
                last_value = Value::Nil;
            }
        }
        if had_direct {
            shell.last_pipestatus = vec![shell.last_status];
        }
        if shell.last_pipestatus.is_empty() {
            shell.last_pipestatus = vec![shell.last_status];
        }
        // `! cmd`: invert the pipeline's exit status (bash semantics); the
        // PIPESTATUS array keeps the underlying pipeline's statuses.
        if item.pipeline.negated && shell.exit_requested.is_none() {
            shell.last_status = i32::from(shell.last_status == 0);
        }
        sync_pipestatus(shell);
        shell.cleanup_process_substitutions();
        if shell.exit_requested.is_some()
            || shell.loop_action.is_some()
            || shell.deferred_flow.is_some()
        {
            break;
        }
    }
    Ok(last_value)
}

fn report_command_error(e: impl std::fmt::Display) {
    eprintln!("rsh: {e}");
}

/// Format the "command not found" diagnostic (plus an actionable hint for
/// bash-only builtins).
pub fn command_not_found_text(name: &str) -> String {
    let mut text = format!("rsh: command not found: {name}\n");
    let hint = match name {
        "readonly" | "shopt" | "let" | "mapfile" | "readarray" | "pushd" | "popd" | "dirs"
        | "caller" | "enable" | "complete" | "compgen" | "coproc" | "builtin" | "hash"
        | "umask" | "ulimit" | "suspend" | "logout" | "time" => Some(format!(
            "'{name}' is a bash builtin/keyword that rsh does not implement; use the rsh equivalent or run it via: bash -c '...'"
        )),
        _ => None,
    };
    if let Some(hint) = hint {
        text.push_str(&format!("rsh: hint: {hint}\n"));
    }
    text
}

/// Print "command not found" plus an actionable hint for well-known bash
/// builtins and keywords that rsh does not implement.
pub fn command_not_found(name: &str) {
    eprint!("{}", command_not_found_text(name));
}

/// Honor a command's stderr redirections when the shell itself reports a
/// spawn-time diagnostic (command not found / permission denied).
fn emit_ext_stderr(ext: &PlannedExternal, text: &str) {
    let mut file_target: Option<(String, bool)> = None;
    let mut to_stdout = false;
    for r in &ext.redirs {
        match r.kind {
            RedirKind::StderrWrite => {
                file_target = Some((r.target.clone(), false));
                to_stdout = false;
            }
            RedirKind::StderrAppend => {
                file_target = Some((r.target.clone(), true));
                to_stdout = false;
            }
            RedirKind::WriteBoth => {
                file_target = Some((r.target.clone(), false));
                to_stdout = false;
            }
            RedirKind::AppendBoth => {
                file_target = Some((r.target.clone(), true));
                to_stdout = false;
            }
            RedirKind::FdDup(2) => match r.target.as_str() {
                "1" => {
                    file_target = None;
                    to_stdout = true;
                }
                "2" => {
                    file_target = None;
                    to_stdout = false;
                }
                _ => {}
            },
            _ => {}
        }
    }
    if let Some((path, append)) = file_target {
        if let Ok(mut f) = open_write_redir(&path, append) {
            let _ = f.write_all(text.as_bytes());
        }
    } else if to_stdout {
        print!("{text}");
        let _ = std::io::stdout().flush();
    } else {
        eprint!("{text}");
    }
}

/// Report a command failure and apply fatal `set -u` expansion errors.
fn report_and_status(shell: &mut Shell, e: impl std::fmt::Display) {
    let msg = e.to_string();
    eprintln!("rsh: {msg}");
    shell.last_status = 1;
    if shell.nounset && msg.contains("undefined variable") {
        shell.exit_requested = Some(1);
    }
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
    let append = matches!(
        kind,
        RedirKind::Append | RedirKind::StderrAppend | RedirKind::AppendBoth
    );
    let mut file =
        open_write_redir(path, append).map_err(|e| RshError::new(format!("{path}: {e}")))?;
    file.write_all(content.as_bytes())
        .map_err(|e| RshError::new(format!("{path}: {e}")))
}

/// File descriptors owned by a pipeline stage before spawn. Defaults are the
/// adjacent pipe ends so `2>&1` in the middle of a pipeline duplicates the
/// pipe exactly like redirections are applied left to right.
#[derive(Default)]
pub(crate) struct StageIo {
    pub(crate) stdin: Option<OwnedFd>,
    pub(crate) stdout: Option<OwnedFd>,
    pub(crate) stderr: Option<OwnedFd>,
}

fn memfd_with_data(data: &str) -> Result<OwnedFd, RshError> {
    let name = std::ffi::CString::new("rsh-stdin").expect("static name");
    // SAFETY: plain libc call with a valid C string.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(RshError::new(format!(
            "cannot create stdin buffer: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: memfd_create returned a fresh owned descriptor.
    let mut file = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    file.write_all(data.as_bytes())
        .map_err(|e| RshError::new(format!("stdin buffer: {e}")))?;
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))
        .map_err(|e| RshError::new(format!("stdin buffer: {e}")))?;
    Ok(file.into())
}

fn io_slot(io: &StageIo, fd: u8) -> Option<&OwnedFd> {
    match fd {
        0 => io.stdin.as_ref(),
        1 => io.stdout.as_ref(),
        2 => io.stderr.as_ref(),
        _ => None,
    }
}

fn set_io_slot(io: &mut StageIo, fd: u8, value: Option<OwnedFd>) -> Result<(), RshError> {
    match fd {
        0 => io.stdin = value,
        1 => io.stdout = value,
        2 => io.stderr = value,
        other => {
            return Err(RshError::new(format!(
                "redirection to fd {other} is not supported"
            )));
        }
    }
    Ok(())
}

/// Duplicate the current target of `fd`, falling back to the shell's own
/// inherited descriptor when no redirection or pipe has claimed it yet.
fn dup_current_io(io: &StageIo, fd: u8) -> Result<OwnedFd, RshError> {
    if let Some(current) = io_slot(io, fd) {
        return current
            .try_clone()
            .map_err(|e| RshError::new(format!("dup fd {fd}: {e}")));
    }
    // SAFETY: fcntl duplicates an existing descriptor; we own the result.
    let dup = unsafe { libc::fcntl(fd as i32, libc::F_DUPFD_CLOEXEC, 3) };
    if dup < 0 {
        return Err(RshError::new(format!(
            "bad file descriptor {fd}: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: fcntl returned a fresh owned descriptor.
    Ok(unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(dup) })
}

/// Open every redirection of a stage in order, applying fd duplication
/// against the descriptor state at that point.
fn build_stage_io(
    redirs: &[PlannedRedir],
    default_in: Option<OwnedFd>,
    default_out: Option<OwnedFd>,
) -> Result<StageIo, RshError> {
    let mut io = StageIo {
        stdin: default_in,
        stdout: default_out,
        stderr: None,
    };
    for r in redirs {
        match r.kind {
            RedirKind::Read => {
                let f = open_read(&r.target)
                    .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                io.stdin = Some(f.into());
            }
            RedirKind::Write | RedirKind::Clobber => {
                let f = open_write_redir(&r.target, false)
                    .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                io.stdout = Some(f.into());
            }
            RedirKind::Append => {
                let f = open_write_redir(&r.target, true)
                    .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                io.stdout = Some(f.into());
            }
            RedirKind::StderrWrite => {
                let f = open_write_redir(&r.target, false)
                    .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                io.stderr = Some(f.into());
            }
            RedirKind::StderrAppend => {
                let f = open_write_redir(&r.target, true)
                    .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                io.stderr = Some(f.into());
            }
            RedirKind::WriteBoth | RedirKind::AppendBoth => {
                let append = r.kind == RedirKind::AppendBoth;
                let f = open_write_redir(&r.target, append)
                    .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                let dup = f
                    .try_clone()
                    .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                io.stdout = Some(f.into());
                io.stderr = Some(dup.into());
            }
            RedirKind::FdDup(src_fd) => {
                let dst: u8 = r.target.parse().map_err(|_| {
                    RshError::new(format!("invalid file descriptor '{}'", r.target))
                })?;
                let new_fd = dup_current_io(&io, dst)?;
                set_io_slot(&mut io, src_fd, Some(new_fd))?;
            }
            RedirKind::Heredoc | RedirKind::HereString => {
                let data = r.data.as_deref().unwrap_or("");
                io.stdin = Some(memfd_with_data(data)?);
            }
        }
    }
    Ok(io)
}

fn last_stdin_redir(redirs: &[PlannedRedir]) -> Option<&PlannedRedir> {
    redirs.iter().rev().find(|r| {
        matches!(
            r.kind,
            RedirKind::Read | RedirKind::Heredoc | RedirKind::HereString
        )
    })
}

fn last_out_redir(redirs: &[PlannedRedir]) -> Option<&PlannedRedir> {
    redirs.iter().rev().find(|r| {
        matches!(
            r.kind,
            RedirKind::Write
                | RedirKind::Clobber
                | RedirKind::Append
                | RedirKind::WriteBoth
                | RedirKind::AppendBoth
                | RedirKind::FdDup(1)
        )
    })
}

// ---------------------------------------------------------------------------
// Pure external pipelines (including a single external command)
// ---------------------------------------------------------------------------

fn run_external_pipeline(
    shell: &mut Shell,
    env: &EnvRef,
    planned: Vec<PlannedStage>,
    background: bool,
) -> Result<Value, RshError> {
    enum Proc {
        Ext(PlannedExternal),
        Sub {
            body: Program,
            redirs: Vec<PlannedRedir>,
        },
        Function {
            name: String,
            args: Vec<String>,
            redirs: Vec<PlannedRedir>,
            env: Vec<(String, String)>,
        },
        Assign {
            pairs: Vec<AssignPair>,
            redirs: Vec<PlannedRedir>,
        },
    }
    let procs: Vec<Proc> = planned
        .into_iter()
        .map(|s| match s {
            PlannedStage::External(e) => Proc::Ext(e),
            PlannedStage::Subshell { body, redirs } | PlannedStage::Brace { body, redirs } => {
                Proc::Sub { body, redirs }
            }
            PlannedStage::Compound(stmt) => Proc::Sub {
                body: Program {
                    stmts: vec![*stmt],
                    lines: Vec::new(),
                },
                redirs: Vec::new(),
            },
            PlannedStage::Function {
                name,
                args,
                redirs,
                env,
            } => Proc::Function {
                name,
                args,
                redirs,
                env,
            },
            PlannedStage::Assign { pairs, redirs } => Proc::Assign { pairs, redirs },
            _ => unreachable!("checked by caller"),
        })
        .collect();
    let display = procs
        .iter()
        .map(|p| match p {
            Proc::Ext(e) => display_argv(&e.argv),
            Proc::Sub { .. } => "( ... )".to_string(),
            Proc::Function { name, args, .. } => {
                let mut words = vec![name.clone()];
                words.extend(args.iter().cloned());
                display_argv(&words)
            }
            Proc::Assign { pairs, .. } => pairs
                .iter()
                .map(|p| {
                    let op = if p.append { "+=" } else { "=" };
                    format!("{}{op}{}", p.name, p.raw)
                })
                .collect::<Vec<_>>()
                .join(" "),
        })
        .collect::<Vec<_>>()
        .join(" | ");
    let last_pid_status = 0;

    // Fail before spawning anything if a program cannot be executed.
    for p in &procs {
        if let Proc::Ext(ext) = p {
            match &ext.program {
                ExecResolution::NotFound => {
                    emit_ext_stderr(ext, &command_not_found_text(&ext.name));
                    shell.last_status = 127;
                    set_pipestatus(shell, &[127]);
                    return Ok(Value::Nil);
                }
                ExecResolution::NotExecutable(path) => {
                    emit_ext_stderr(
                        ext,
                        &format!("rsh: permission denied: {}\n", path.display()),
                    );
                    shell.last_status = 126;
                    set_pipestatus(shell, &[126]);
                    return Ok(Value::Nil);
                }
                ExecResolution::Found(_) => {}
            }
        }
    }

    let n = procs.len();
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

    // Open all redirections up front so errors don't leave half a pipeline.
    // Pipe ends are folded in as the default fds so `2>&1` duplicates them.
    let mut ios: Vec<StageIo> = Vec::with_capacity(n);
    for (i, proc) in procs.iter().enumerate() {
        let default_in = if i > 0 { read_ends[i - 1].take() } else { None };
        let default_out = if i + 1 < n {
            write_ends[i].take()
        } else {
            None
        };
        let redirs = match proc {
            Proc::Ext(ext) => &ext.redirs,
            Proc::Sub { redirs, .. } => redirs,
            Proc::Function { redirs, .. } => redirs,
            Proc::Assign { redirs, .. } => redirs,
        };
        match build_stage_io(redirs, default_in, default_out) {
            Ok(io) => ios.push(io),
            Err(e) => {
                report_command_error(e);
                shell.last_status = 1;
                set_pipestatus(shell, &[1]);
                return Ok(Value::Nil);
            }
        }
    }

    let job_control = shell.job_control_active();
    let mut children: Vec<Child> = Vec::with_capacity(n);
    let mut pids: Vec<i32> = Vec::with_capacity(n);
    let mut pid_failure: Option<i32> = None;
    let mut failed_spawn: Option<String> = None;

    for (i, proc) in procs.iter().enumerate() {
        let child_pgid = if job_control {
            if i == 0 { Some(0) } else { Some(pids[0]) }
        } else {
            None
        };
        match proc {
            Proc::Ext(ext) => {
                let ExecResolution::Found(program) = &ext.program else {
                    unreachable!("checked above");
                };
                let mut cmd = Command::new(program);
                cmd.arg0(&ext.name);
                if ext.argv.len() > 1 {
                    cmd.args(&ext.argv[1..]);
                }
                for (k, v) in &ext.env {
                    cmd.env(k, v);
                }
                if let Some(fd) = ios[i].stdin.take() {
                    cmd.stdin(Stdio::from(fd));
                }
                if let Some(fd) = ios[i].stdout.take() {
                    cmd.stdout(Stdio::from(fd));
                }
                if let Some(fd) = ios[i].stderr.take() {
                    cmd.stderr(Stdio::from(fd));
                }
                configure_child(&mut cmd, child_pgid);
                match cmd.spawn() {
                    Ok(child) => {
                        let pid = child.id() as i32;
                        if job_control {
                            let pgid = if i == 0 { pid } else { pids[0] };
                            // SAFETY: parent-side setpgid closes the race.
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
            Proc::Sub { body, .. } => {
                let io = std::mem::take(&mut ios[i]);
                match crate::exec::subshell::spawn_subshell(shell, env, body, io, child_pgid) {
                    Ok(pid) => pids.push(pid),
                    Err(e) => {
                        failed_spawn = Some(e.message);
                        pid_failure = Some(1);
                        break;
                    }
                }
            }
            Proc::Function {
                name,
                args,
                env: env_overrides,
                ..
            } => {
                let io = std::mem::take(&mut ios[i]);
                let task = crate::exec::subshell::ChildTask::Function {
                    name,
                    args,
                    env_overrides,
                };
                match crate::exec::subshell::spawn_task(shell, env, task, io, child_pgid) {
                    Ok(pid) => pids.push(pid),
                    Err(e) => {
                        failed_spawn = Some(e.message);
                        pid_failure = Some(1);
                        break;
                    }
                }
            }
            Proc::Assign { pairs, .. } => {
                // `V=1 | cat` / `W=1 &` assign in the forked child only, so the
                // parent shell is unchanged — matching bash.
                let io = std::mem::take(&mut ios[i]);
                let task = crate::exec::subshell::ChildTask::Assign { pairs };
                match crate::exec::subshell::spawn_task(shell, env, task, io, child_pgid) {
                    Ok(pid) => pids.push(pid),
                    Err(e) => {
                        failed_spawn = Some(e.message);
                        pid_failure = Some(1);
                        break;
                    }
                }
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
            // SAFETY: kill any forked subshell still running before reaping.
            unsafe {
                libc::kill(*pid, libc::SIGKILL);
            }
            let _ = nix::sys::wait::waitpid(nix::unistd::Pid::from_raw(*pid), None);
        }
        if let Some(msg) = failed_spawn {
            eprintln!("rsh: {msg}");
        }
        shell.last_status = status;
        set_pipestatus(shell, &[status]);
        return Ok(Value::Nil);
    }

    if pids.is_empty() {
        shell.last_status = 0;
        set_pipestatus(shell, &[0]);
        return Ok(Value::Nil);
    }

    let last_pid = *pids.last().unwrap_or(&last_pid_status);

    if background {
        let job_pgid = if job_control { pids[0] } else { 0 };
        let id = shell
            .jobs
            .add(job_pgid, pids.clone(), display.clone(), JobState::Running);
        shell.last_bg_pid = Some(pids[0]);
        if shell.interactive {
            shell.emit(&format!("[{id}] {}\n", pids[0]));
        }
        shell.last_status = 0;
        set_pipestatus(shell, &[0]);
        let _ = last_pid;
        return Ok(Value::Nil);
    }

    if job_control {
        let saved_term = save_termios();
        tcset_pgrp(pids[0]);
        let (outcome, statuses) = wait_foreground_detailed(pids[0], &pids, last_pid, true);
        shell.last_pipestatus = statuses.clone();
        tcset_pgrp(shell.shell_pgid);
        restore_termios(saved_term);
        drop(children);
        match outcome {
            WaitOutcome::Exited(status) => {
                shell.last_status = if shell.pipefail {
                    statuses
                        .iter()
                        .rev()
                        .find(|s| **s != 0)
                        .copied()
                        .unwrap_or(0)
                } else {
                    status
                };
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
        let (outcome, statuses) = wait_foreground_detailed(0, &pids, last_pid, false);
        shell.last_pipestatus = statuses.clone();
        drop(children);
        match outcome {
            WaitOutcome::Exited(status) => {
                shell.last_status = if shell.pipefail {
                    statuses
                        .iter()
                        .rev()
                        .find(|s| **s != 0)
                        .copied()
                        .unwrap_or(0)
                } else {
                    status
                };
            }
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
    let mut stage_statuses: Vec<i32> = Vec::new();
    let stage_count = stages.len();

    for (stage_index, stage) in stages.into_iter().enumerate() {
        let is_last = stage_index + 1 == stage_count;
        match stage {
            PlannedStage::Expr(expr) => {
                let value = shell.eval_expr(&expr, env)?;
                input = Some(value);
                last_status = 0;
                stage_statuses.push(last_status);
            }
            PlannedStage::Builtin {
                name,
                args,
                blocks,
                redirs,
                env: env_overrides,
            } => {
                // `< file`, heredocs and here-strings feed stdin into the
                // builtin as a list of lines.
                if let Some(r) = last_stdin_redir(&redirs).cloned() {
                    let text = match r.kind {
                        RedirKind::Read => {
                            let bytes = std::fs::read(&r.target)
                                .map_err(|e| RshError::new(format!("{}: {e}", r.target)))?;
                            String::from_utf8_lossy(&bytes).into_owned()
                        }
                        _ => r.data.unwrap_or_default(),
                    };
                    input = Some(Value::list(
                        text.lines().map(|l| Value::Str(l.to_string())).collect(),
                    ));
                }

                let out_redir = last_out_redir(&redirs).cloned();
                // Where do builtin diagnostics (eprintln!) go? Honor `2>`,
                // `2>>`, `2>&1` and combined redirects at the fd level.
                let mut err_route = BuiltinErrRoute::Inherit;
                for r in &redirs {
                    match r.kind {
                        RedirKind::StderrWrite | RedirKind::StderrAppend => {
                            err_route = BuiltinErrRoute::File(r.kind, r.target.clone());
                        }
                        RedirKind::WriteBoth | RedirKind::AppendBoth => {
                            err_route = BuiltinErrRoute::MergeStdout;
                        }
                        RedirKind::FdDup(2) => {
                            if r.target == "1" {
                                err_route = BuiltinErrRoute::MergeStdout;
                            } else if r.target == "2" {
                                err_route = BuiltinErrRoute::Inherit;
                            }
                        }
                        _ => {}
                    }
                }
                // Builtins always write into a buffer first. That lets their
                // stdout be redirected, piped to the next stage, or emitted
                // once the pipeline finishes, whichever the context needs.
                // Prefix assignments are visible to this builtin only.
                let saved_bindings: Vec<(String, Option<Value>)> = env_overrides
                    .iter()
                    .map(|(k, _)| (k.clone(), env.borrow().get(k)))
                    .collect();
                let saved_prefix = shell.prefix_env.clone();
                for (k, v) in &env_overrides {
                    shell
                        .env
                        .borrow_mut()
                        .define(k.clone(), Value::Str(v.clone()));
                    if let Some(slot) = shell.prefix_env.iter_mut().find(|(name, _)| name == k) {
                        slot.1 = v.clone();
                    } else {
                        shell.prefix_env.push((k.clone(), v.clone()));
                    }
                }
                let previous_capture = shell.output_capture.replace(String::new());
                let (result, stderr_text) = if matches!(err_route, BuiltinErrRoute::Inherit) {
                    (
                        builtins::run_builtin(shell, env, &name, &args, &blocks, input.clone()),
                        None,
                    )
                } else {
                    match crate::exec::capture::capture_stderr(|| {
                        builtins::run_builtin(shell, env, &name, &args, &blocks, input.clone())
                    }) {
                        Ok((res, text)) => (res, Some(text)),
                        Err(e) => (Err(e), None),
                    }
                };
                let mut captured_text = shell.output_capture.take().unwrap_or_default();
                shell.output_capture = previous_capture;
                let builtin_status = shell.last_status;
                for (k, old) in saved_bindings {
                    let mut scope = shell.env.borrow_mut();
                    match old {
                        Some(v) => scope.define(k, v),
                        None => {
                            scope.remove_local(&k);
                        }
                    }
                }
                shell.prefix_env = saved_prefix;
                if let Some(text) = stderr_text {
                    if !text.is_empty() {
                        match &err_route {
                            BuiltinErrRoute::File(kind, path) => {
                                write_redirect(*kind, path, &text)?;
                            }
                            BuiltinErrRoute::MergeStdout => captured_text.push_str(&text),
                            BuiltinErrRoute::Inherit => {}
                        }
                    }
                }
                let value = match result {
                    Ok(v) => v,
                    Err(e) => {
                        if !captured_text.is_empty() {
                            let to_stderr = out_redir.as_ref().is_some_and(|r| {
                                matches!(r.kind, RedirKind::FdDup(_)) && r.target == "2"
                            });
                            if to_stderr {
                                eprint!("{captured_text}");
                            } else {
                                shell.emit(&captured_text);
                            }
                        }
                        return Err(e);
                    }
                };

                let redirected_status = if preserves_status(&name) {
                    builtin_status
                } else {
                    0
                };
                if let Some(r) = out_redir {
                    match r.kind {
                        RedirKind::FdDup(_) => {
                            // `1>&2`: builtin stdout goes to stderr. A `2>&1`
                            // on a builtin only matters for errors, which are
                            // already reported on stderr by the caller.
                            if r.target == "2" {
                                eprint!("{captured_text}");
                                input = Some(Value::Nil);
                                last_status = redirected_status;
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
                                last_status = redirected_status;
                            } else {
                                input = Some(value);
                                last_status = redirected_status;
                            }
                        }
                        kind => {
                            let mut content = captured_text;
                            if !value.is_nil() {
                                content.push_str(&value.to_text());
                                content.push('\n');
                            }
                            write_redirect(kind, &r.target, &content)?;
                            input = Some(Value::Nil);
                            last_status = redirected_status;
                        }
                    }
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
                    last_status = if preserves_status(&name) {
                        shell.last_status
                    } else {
                        0
                    };
                } else {
                    input = Some(value);
                    last_status = if preserves_status(&name) {
                        shell.last_status
                    } else {
                        0
                    };
                }
                stage_statuses.push(last_status);
                if shell.exit_requested.is_some() {
                    break;
                }
            }
            PlannedStage::Subshell { body, redirs } | PlannedStage::Brace { body, redirs } => {
                let (status, value) =
                    run_captured_subshell(shell, env, &body, &redirs, input.as_ref())?;
                last_status = status;
                stage_statuses.push(last_status);
                input = Some(value);
                if shell.exit_requested.is_some() {
                    break;
                }
            }
            PlannedStage::Compound(stmt) => {
                let body = Program {
                    stmts: vec![*stmt],
                    lines: Vec::new(),
                };
                let (status, value) =
                    run_captured_subshell(shell, env, &body, &[], input.as_ref())?;
                last_status = status;
                stage_statuses.push(last_status);
                input = Some(value);
                if shell.exit_requested.is_some() {
                    break;
                }
            }
            PlannedStage::Function {
                name,
                args,
                redirs,
                env: env_overrides,
            } => {
                let (status, value) =
                    run_captured_child(shell, env, &redirs, input.as_ref(), |shell, env, io| {
                        let task = crate::exec::subshell::ChildTask::Function {
                            name: &name,
                            args: &args,
                            env_overrides: &env_overrides,
                        };
                        crate::exec::subshell::spawn_task(shell, env, task, io, None)
                    })?;
                last_status = status;
                stage_statuses.push(last_status);
                input = Some(value);
                if shell.exit_requested.is_some() {
                    break;
                }
            }
            PlannedStage::Assign { pairs, redirs } => {
                // A bare assignment stage inside a value pipeline still runs
                // in a forked child (bash: the parent shell is unchanged).
                let (status, value) =
                    run_captured_child(shell, env, &redirs, input.as_ref(), |shell, env, io| {
                        let task = crate::exec::subshell::ChildTask::Assign { pairs: &pairs };
                        crate::exec::subshell::spawn_task(shell, env, task, io, None)
                    })?;
                last_status = status;
                stage_statuses.push(last_status);
                input = Some(value);
                if shell.exit_requested.is_some() {
                    break;
                }
            }
            PlannedStage::External(ext) => {
                let (status, value) = run_captured_external(shell, &ext, input.as_ref())?;
                last_status = status;
                stage_statuses.push(last_status);
                input = Some(value);
                if shell.exit_requested.is_some() {
                    break;
                }
            }
        }
    }

    shell.last_pipestatus = stage_statuses.clone();
    shell.last_status = if shell.pipefail {
        stage_statuses
            .iter()
            .rev()
            .find(|s| **s != 0)
            .copied()
            .unwrap_or(last_status)
    } else {
        last_status
    };
    Ok(input.unwrap_or(Value::Nil))
}

/// Where a builtin's stderr diagnostics should be routed.
enum BuiltinErrRoute {
    Inherit,
    File(RedirKind, String),
    MergeStdout,
}

/// Builtins that manage their own `last_status` instead of implicitly
/// succeeding when they produce output.
fn preserves_status(name: &str) -> bool {
    matches!(
        name,
        "fg" | "wait"
            | "test"
            | "["
            | "[["
            | "command"
            | "type"
            | "read"
            | "eval"
            | "source"
            | "."
            | "shift"
            | "local"
            | "return"
            | "trap"
    )
}

fn memfd_file(data: &str) -> Result<File, RshError> {
    let name = std::ffi::CString::new("rsh-buffer").expect("static name");
    // SAFETY: plain libc call with a valid C string.
    let fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if fd < 0 {
        return Err(RshError::new(format!(
            "cannot create buffer: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: memfd_create returned a fresh owned descriptor.
    let mut file = unsafe { <File as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    file.write_all(data.as_bytes())
        .map_err(|e| RshError::new(format!("buffer: {e}")))?;
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))
        .map_err(|e| RshError::new(format!("buffer: {e}")))?;
    Ok(file)
}

/// Run a subshell stage inside a mixed value pipeline, capturing its stdout
/// and feeding it pipeline input through memory fds.
fn run_captured_subshell(
    shell: &mut Shell,
    env: &EnvRef,
    body: &Program,
    redirs: &[PlannedRedir],
    input: Option<&Value>,
) -> Result<(i32, Value), RshError> {
    run_captured_child(shell, env, redirs, input, |shell, env, io| {
        crate::exec::subshell::spawn_subshell(shell, env, body, io, None)
    })
}

fn run_captured_child<F>(
    shell: &mut Shell,
    env: &EnvRef,
    redirs: &[PlannedRedir],
    input: Option<&Value>,
    spawn: F,
) -> Result<(i32, Value), RshError>
where
    F: FnOnce(&mut Shell, &EnvRef, StageIo) -> Result<i32, RshError>,
{
    let explicit_out = redirs.iter().any(|r| {
        matches!(
            r.kind,
            RedirKind::Write
                | RedirKind::Clobber
                | RedirKind::Append
                | RedirKind::WriteBoth
                | RedirKind::AppendBoth
                | RedirKind::FdDup(1)
        )
    });
    let capture = if explicit_out {
        None
    } else {
        Some(memfd_file("")?)
    };
    let capture_write: Option<OwnedFd> = match &capture {
        Some(file) => Some(
            file.try_clone()
                .map_err(|e| RshError::new(e.to_string()))?
                .into(),
        ),
        None => None,
    };
    let input_fd: Option<OwnedFd> = match input {
        Some(value) => Some(memfd_with_data(&input_to_stdin(value))?),
        None => None,
    };
    let io = build_stage_io(redirs, input_fd, capture_write)?;
    let pid = spawn(shell, env, io)?;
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
    let value = match capture {
        Some(mut file) => {
            use std::io::{Read, Seek, SeekFrom};
            file.seek(SeekFrom::Start(0))
                .map_err(|e| RshError::new(format!("subshell capture: {e}")))?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)
                .map_err(|e| RshError::new(format!("subshell capture: {e}")))?;
            let text = String::from_utf8_lossy(&bytes);
            if text.is_empty() {
                Value::Nil
            } else {
                Value::list(text.lines().map(|l| Value::Str(l.to_string())).collect())
            }
        }
        None => Value::Nil,
    };
    Ok((code, value))
}

fn input_to_stdin(value: &Value) -> String {
    let mut text = value.to_text();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text
}

fn dup_process_fd(fd: i32) -> Result<OwnedFd, RshError> {
    // SAFETY: fcntl duplicates an existing descriptor; we own the result.
    let dup = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
    if dup < 0 {
        return Err(RshError::new(format!(
            "cannot save fd {fd}: {}",
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: fcntl returned a fresh owned descriptor.
    Ok(unsafe { <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(dup) })
}

struct StdRestore {
    saved: [OwnedFd; 3],
}

impl Drop for StdRestore {
    fn drop(&mut self) {
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        // SAFETY: restoring the saved standard descriptors; values are valid.
        unsafe {
            for (fd, saved) in self.saved.iter().enumerate() {
                libc::dup2(
                    <OwnedFd as std::os::fd::AsRawFd>::as_raw_fd(saved),
                    fd as i32,
                );
            }
        }
    }
}

/// Run `f` with the compound command's redirections applied to process
/// descriptors 0/1/2, restoring them afterwards (including on error).
pub fn with_redirected_std<T>(
    shell: &mut Shell,
    env: &EnvRef,
    redirs: &[Redir],
    f: impl FnOnce(&mut Shell) -> Result<T, RshError>,
) -> Result<T, RshError> {
    let planned = plan_redirs(shell, env, redirs)?;
    with_planned_redirected_std(shell, &planned, f)
}

/// Like `with_redirected_std`, but takes already-expanded redirections.
fn with_planned_redirected_std<T>(
    shell: &mut Shell,
    planned: &[PlannedRedir],
    f: impl FnOnce(&mut Shell) -> Result<T, RshError>,
) -> Result<T, RshError> {
    let io = build_stage_io(planned, None, None)?;
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    let guard = StdRestore {
        saved: [dup_process_fd(0)?, dup_process_fd(1)?, dup_process_fd(2)?],
    };
    for (fd, target) in [
        (0i32, io.stdin.as_ref()),
        (1, io.stdout.as_ref()),
        (2, io.stderr.as_ref()),
    ] {
        if let Some(target) = target {
            // SAFETY: dup2 installs the opened redirection target on a
            // standard descriptor; the guard restores it on drop.
            if unsafe { libc::dup2(<OwnedFd as std::os::fd::AsRawFd>::as_raw_fd(target), fd) } < 0 {
                return Err(RshError::new(format!(
                    "redirection dup2 to fd {fd}: {}",
                    std::io::Error::last_os_error()
                )));
            }
        }
    }
    // Builtins normally write into `output_capture` when set (e.g. inside
    // eval). Clear it while the compound body runs so its output goes to the
    // redirected descriptors, then restore.
    let saved_capture = shell.output_capture.take();
    let result = f(shell);
    let _ = std::io::stdout().flush();
    drop(guard);
    shell.output_capture = saved_capture;
    result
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
            emit_ext_stderr(ext, &command_not_found_text(&ext.name));
            return Ok((127, Value::list(Vec::new())));
        }
        ExecResolution::NotExecutable(p) => {
            emit_ext_stderr(ext, &format!("rsh: permission denied: {}\n", p.display()));
            return Ok((126, Value::list(Vec::new())));
        }
    };
    let io = build_stage_io(&ext.redirs, None, None)?;
    let capture_stdout = io.stdout.is_none();

    let mut cmd = Command::new(&program);
    cmd.arg0(&ext.name);
    if ext.argv.len() > 1 {
        cmd.args(&ext.argv[1..]);
    }
    for (k, v) in &ext.env {
        cmd.env(k, v);
    }

    let mut pipe_stdin: Option<Stdio> = None;
    if let Some(fd) = io.stdin {
        cmd.stdin(Stdio::from(fd));
    } else if input.is_some() {
        cmd.stdin(Stdio::piped());
        pipe_stdin = Some(Stdio::piped());
    }
    if let Some(fd) = io.stdout {
        cmd.stdout(Stdio::from(fd));
    } else {
        cmd.stdout(Stdio::piped());
    }
    if let Some(fd) = io.stderr {
        cmd.stderr(Stdio::from(fd));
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
        if text.is_empty() {
            Value::Nil
        } else {
            Value::list(text.lines().map(|l| Value::Str(l.to_string())).collect())
        }
    } else {
        Value::Nil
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
