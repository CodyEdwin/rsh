//! Native completion engine: commands (builtins, keywords, aliases, user
//! functions, PATH executables), variables, git subcommands/branches and
//! filesystem paths. No shell subprocess is started for ordinary completion.

use std::collections::BTreeMap;
use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reedline::{Completer, CompletionResult, Span as ReedSpan, Suggestion};

use crate::lang::builtins::COMMAND_BUILTINS;
use crate::lang::value::{Callable, Value};
use crate::shell::Shell;

/// Shell state needed by completion, refreshed by the REPL before each prompt.
#[derive(Clone, Debug, Default)]
pub struct CompletionContext {
    pub aliases: BTreeMap<String, String>,
    pub functions: Vec<String>,
    pub variables: Vec<String>,
}

pub fn update_context(ctx: &Arc<Mutex<CompletionContext>>, shell: &Shell) {
    let mut aliases = shell.aliases.clone();
    aliases.remove("");
    let mut functions: Vec<String> = shell.functions.keys().cloned().collect();
    let mut variables = Vec::new();
    {
        let env = shell.env.borrow();
        for name in env.visible_names() {
            if let Some(value) = env.get(&name) {
                match value {
                    Value::Function(func) => {
                        if matches!(func.callable, Callable::User { .. }) {
                            functions.push(name);
                        }
                    }
                    _ => variables.push(name),
                }
            }
        }
    }
    functions.sort();
    functions.dedup();
    variables.sort();
    variables.dedup();
    if let Ok(mut guard) = ctx.lock() {
        guard.aliases = aliases;
        guard.functions = functions;
        guard.variables = variables;
    }
}

const KEYWORDS: &[&str] = &[
    "let", "fn", "if", "else", "for", "while", "return", "break", "continue", "case", "esac",
    "elif", "until", "then", "fi", "do", "done", "in",
];

const GIT_SUBCOMMANDS: &[&str] = &[
    "add",
    "branch",
    "checkout",
    "cherry-pick",
    "clone",
    "commit",
    "diff",
    "fetch",
    "log",
    "merge",
    "pull",
    "push",
    "rebase",
    "reset",
    "restore",
    "show",
    "stash",
    "status",
    "switch",
    "tag",
];

const GIT_BRANCH_COMMANDS: &[&str] = &[
    "checkout", "switch", "merge", "rebase", "branch", "reset", "diff", "log", "show", "push",
    "pull", "fetch",
];

pub struct RshCompleter {
    ctx: Arc<Mutex<CompletionContext>>,
    /// (PATH fingerprint, sorted [(name, directory-description)])
    commands: Option<(String, Vec<(String, String)>)>,
    git_cache: Option<(PathBuf, Instant, Vec<String>)>,
    /// Test/replay hook: use this directory instead of the process cwd.
    cwd_override: Option<PathBuf>,
}

impl RshCompleter {
    pub fn new(ctx: Arc<Mutex<CompletionContext>>) -> Self {
        Self {
            ctx,
            commands: None,
            git_cache: None,
            cwd_override: None,
        }
    }

    #[cfg(test)]
    pub fn with_commands(
        ctx: Arc<Mutex<CompletionContext>>,
        commands: Vec<(String, String)>,
    ) -> Self {
        Self {
            ctx,
            commands: Some((std::env::var("PATH").unwrap_or_default(), commands)),
            git_cache: None,
            cwd_override: None,
        }
    }

    #[cfg(test)]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd_override = Some(cwd.into());
        self
    }

    fn cwd(&self) -> PathBuf {
        self.cwd_override
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Lazily scan PATH; rescan if PATH changed since the last scan.
    fn path_commands(&mut self) -> &[(String, String)] {
        let path_var = std::env::var("PATH").unwrap_or_default();
        let stale = self
            .commands
            .as_ref()
            .is_none_or(|(fingerprint, _)| *fingerprint != path_var);
        if stale {
            let mut seen: HashSet<String> = HashSet::new();
            let mut entries: Vec<(String, String)> = Vec::new();
            for dir in std::env::split_paths(&path_var) {
                let dir = if dir.as_os_str().is_empty() {
                    PathBuf::from(".")
                } else {
                    dir
                };
                let Ok(read) = std::fs::read_dir(&dir) else {
                    continue;
                };
                for entry in read.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if seen.contains(&name) {
                        continue;
                    }
                    let Ok(meta) = entry.metadata() else {
                        continue;
                    };
                    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                        continue;
                    }
                    seen.insert(name.clone());
                    entries.push((name, dir.to_string_lossy().into_owned()));
                }
            }
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            self.commands = Some((path_var, entries));
        }
        &self.commands.as_ref().expect("just populated").1
    }

    fn git_branches(&mut self) -> Vec<String> {
        let cwd = self.cwd();
        if let Some((cached_cwd, at, branches)) = &self.git_cache {
            if *cached_cwd == cwd && at.elapsed() < Duration::from_secs(5) {
                return branches.clone();
            }
        }
        let output = std::process::Command::new("git")
            .arg("-C")
            .arg(&cwd)
            .args([
                "for-each-ref",
                "--format=%(refname:short)",
                "refs/heads",
                "refs/remotes",
                "refs/tags",
            ])
            .output();
        let mut branches: Vec<String> = Vec::new();
        if let Ok(out) = output {
            if out.status.success() {
                for line in String::from_utf8_lossy(&out.stdout).lines() {
                    let b = line.trim();
                    if !b.is_empty() && !b.ends_with("/HEAD") {
                        branches.push(b.to_string());
                    }
                }
            }
        }
        branches.sort();
        branches.dedup();
        self.git_cache = Some((cwd, Instant::now(), branches.clone()));
        branches
    }

    fn context_snapshot(&self) -> CompletionContext {
        self.ctx.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

/// Lower is better. 0 = case-insensitive prefix, 1 = subsequence, 2 = empty needle.
fn match_score(candidate: &str, needle: &str) -> Option<(u8, usize)> {
    if needle.is_empty() {
        return Some((2, 0));
    }
    let cl = candidate.to_lowercase();
    let nl = needle.to_lowercase();
    if cl.starts_with(&nl) {
        return Some((0, 0));
    }
    let mut iter = cl.char_indices();
    let mut first = None;
    let mut last_end = 0usize;
    for nc in nl.chars() {
        let mut found = false;
        for (idx, cc) in iter.by_ref() {
            if cc == nc {
                if first.is_none() {
                    first = Some(idx);
                }
                last_end = idx + cc.len_utf8();
                found = true;
                break;
            }
        }
        if !found {
            return None;
        }
    }
    let _ = last_end;
    Some((1, first.unwrap_or(0)))
}

fn needs_shell_quotes(s: &str) -> bool {
    s.is_empty()
        || s.chars()
            .any(|c| !(c.is_ascii_alphanumeric() || "._-/@%+:,=".contains(c)))
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Quote a completion value when inserting it unquoted would let the shell
/// interpret metacharacters (spaces, `;`, `$`, globs, …). A leading `~/` stays
/// outside the quotes so tilde expansion still happens.
fn shell_value(display: &str, inside_quote: bool) -> String {
    if inside_quote {
        return display.to_string();
    }
    if let Some(rest) = display.strip_prefix("~/") {
        if needs_shell_quotes(rest) {
            return format!("~/{}", shell_quote(rest));
        }
        return display.to_string();
    }
    if needs_shell_quotes(display) {
        shell_quote(display)
    } else {
        display.to_string()
    }
}

fn make_suggestion(
    value: String,
    description: Option<String>,
    start: usize,
    end: usize,
    append_whitespace: bool,
) -> Suggestion {
    Suggestion {
        value,
        display_override: None,
        description,
        style: None,
        extra: None,
        span: ReedSpan::new(start, end),
        append_whitespace,
        match_indices: None,
    }
}

/// True when the cursor sits where a command name is expected.
fn at_command_position(before: &str) -> bool {
    let t = before.trim_end();
    if t.is_empty() {
        return true;
    }
    t.ends_with('|') || t.ends_with('&') || t.ends_with(';') || t.ends_with('(') || t.ends_with('{')
}

/// Find the start of the word being completed.
fn word_start(line: &str, pos: usize) -> usize {
    let bytes = line.as_bytes();
    let mut start = pos;
    while start > 0 {
        let b = bytes[start - 1];
        if b.is_ascii_whitespace() || b"|&;<>()\"'".contains(&b) {
            break;
        }
        start -= 1;
    }
    start
}

/// What kind of word the cursor is currently completing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Slot<'a> {
    /// A command name is expected. After wrappers such as `sudo`, only
    /// external executables from PATH make sense (`external_only`).
    Command { external_only: bool },
    /// An argument of `command` is expected (used for git completion).
    Argument {
        command: &'a str,
        args: Vec<&'a str>,
    },
    /// An option argument or a wrapper positional (e.g. `timeout` duration)
    /// is being typed; command suggestions would be wrong here.
    None,
}

/// Options of a command wrapper that consume the following word.
struct WrapperSpec {
    opts_with_arg: &'static [&'static str],
    /// Positional arguments before the wrapped command (e.g. `timeout DURATION`).
    skip_positionals: usize,
}

fn wrapper_spec(name: &str) -> Option<WrapperSpec> {
    let (opts_with_arg, skip_positionals): (&'static [&'static str], usize) = match name {
        "sudo" | "run0" => (
            &[
                "-u",
                "--user",
                "-g",
                "--group",
                "-C",
                "--close-from",
                "-D",
                "--chdir",
                "-h",
                "--host",
                "-p",
                "--prompt",
                "-r",
                "--role",
                "-t",
                "--type",
                "-T",
                "--command-timeout",
                "-U",
                "--other-user",
                "-R",
                "--chroot",
                "--setenv",
                "--nice",
                "-a",
                "-c",
            ],
            0,
        ),
        "doas" => (&["-u", "-C"], 0),
        "env" => (
            &["-u", "--unset", "-C", "--chdir", "-S", "--split-string"],
            0,
        ),
        "pkexec" => (&["--user"], 0),
        "command" | "exec" => (&["-a"], 0),
        "nohup" | "setsid" => (&[], 0),
        "nice" => (&["-n", "--adjustment"], 0),
        "ionice" => (
            &[
                "-c",
                "--class",
                "-n",
                "--classdata",
                "-p",
                "--pid",
                "-P",
                "--pgid",
                "-u",
                "--uid",
            ],
            0,
        ),
        "time" => (&["-o", "--output", "-f", "--format"], 0),
        "timeout" => (&["-s", "--signal", "-k", "--kill-after"], 1),
        "stdbuf" => (&["-i", "--input", "-o", "--output", "-e", "--error"], 0),
        "watch" => (&["-n", "--interval"], 0),
        "xargs" => (
            &[
                "-a",
                "--arg-file",
                "-d",
                "--delimiter",
                "-E",
                "--eof",
                "-I",
                "--replace",
                "-L",
                "--max-lines",
                "-n",
                "--max-args",
                "-P",
                "--max-procs",
                "-s",
                "--max-chars",
            ],
            0,
        ),
        "strace" => (
            &[
                "-e", "-o", "-p", "-s", "-u", "-E", "-I", "-a", "-b", "-P", "-S", "-X",
            ],
            0,
        ),
        _ => return None,
    };
    Some(WrapperSpec {
        opts_with_arg,
        skip_positionals,
    })
}

fn base_name(token: &str) -> &str {
    token.rsplit('/').next().unwrap_or(token)
}

fn is_assignment(token: &str) -> bool {
    let Some(eq) = token.find('=') else {
        return false;
    };
    if eq == 0 {
        return false;
    }
    let name = &token[..eq];
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_option(token: &str) -> bool {
    token.starts_with('-') && token.len() > 1
}

fn option_needs_next_arg(spec: &WrapperSpec, token: &str) -> bool {
    if token.starts_with("--") && token.contains('=') {
        return false;
    }
    spec.opts_with_arg.contains(&token)
}

/// Return the part of the line after the last top-level command separator
/// (`|`, `;`, `&`, newline). Quotes and bracket groups are skipped.
fn current_segment(before: &str) -> &str {
    let bytes = before.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut depth = 0i32;
    let mut last = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => i += 2,
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
            }
            b'{' | b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b')' | b']' => {
                depth -= 1;
                i += 1;
            }
            b'|' | b';' | b'&' | b'\n' if depth <= 0 => {
                last = i + 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    &before[last..]
}

/// Resolve whether the current word starts a command (possibly after
/// wrappers such as `sudo`, `doas`, `env`, `command`, `nohup`, `nice`,
/// `timeout`, `xargs`, …), or is an argument of an already-resolved command.
fn resolve_slot<'a>(tokens: &[&'a str]) -> Slot<'a> {
    let mut i = 0usize;
    let mut external_only = false;
    loop {
        while i < tokens.len() && is_assignment(tokens[i]) {
            i += 1;
        }
        if i >= tokens.len() {
            return Slot::Command { external_only };
        }
        let base = base_name(tokens[i]);
        let Some(spec) = wrapper_spec(base) else {
            return Slot::Argument {
                command: base,
                args: tokens[i + 1..].to_vec(),
            };
        };
        external_only = true;
        i += 1;
        let mut options_open = true;
        let mut skip_positionals = spec.skip_positionals;
        while i < tokens.len() {
            let token = tokens[i];
            if is_assignment(token) {
                i += 1;
                continue;
            }
            if options_open {
                if token == "--" {
                    options_open = false;
                    i += 1;
                    continue;
                }
                if is_option(token) {
                    if option_needs_next_arg(&spec, token) {
                        if i + 1 >= tokens.len() {
                            // The word being typed is this option's argument.
                            return Slot::None;
                        }
                        i += 2;
                    } else {
                        i += 1;
                    }
                    continue;
                }
                options_open = false;
            }
            if skip_positionals > 0 {
                skip_positionals -= 1;
                i += 1;
                continue;
            }
            // tokens[i] is the wrapped command; resolve it on the next loop.
            break;
        }
        if i >= tokens.len() {
            if skip_positionals > 0 {
                // e.g. `timeout <TAB>`: the word is the duration, not a command.
                return Slot::None;
            }
            return Slot::Command { external_only };
        }
    }
}

impl Completer for RshCompleter {
    fn complete(&mut self, line: &str, pos: usize) -> CompletionResult {
        let mut pos = pos.min(line.len());
        while pos > 0 && !line.is_char_boundary(pos) {
            pos -= 1;
        }
        let start = word_start(line, pos);
        let word = &line[start..pos];
        let before = &line[..start];

        let suggestions = if word.starts_with('$') {
            self.complete_variable(word, start, pos)
        } else {
            let slot = if at_command_position(before) {
                Slot::Command {
                    external_only: false,
                }
            } else {
                let segment = current_segment(before);
                let tokens: Vec<&str> = segment.split_whitespace().collect();
                if tokens.is_empty() {
                    Slot::Command {
                        external_only: false,
                    }
                } else {
                    resolve_slot(&tokens)
                }
            };
            match slot {
                Slot::Command { external_only } => {
                    if word.contains('/') || word.starts_with('.') || word.starts_with('~') {
                        self.complete_path(word, start, pos, line, start)
                    } else if word.starts_with('-') {
                        Vec::new()
                    } else {
                        self.complete_command(word, start, pos, !external_only)
                    }
                }
                Slot::Argument { command, args } => {
                    if word.starts_with('-') {
                        Vec::new()
                    } else if let Some(s) = self.complete_git_for(command, &args, word, start, pos)
                    {
                        s
                    } else {
                        self.complete_path(word, start, pos, line, start)
                    }
                }
                Slot::None => Vec::new(),
            }
        };
        CompletionResult::fresh(Arc::from(suggestions.into_boxed_slice()))
    }
}

impl RshCompleter {
    fn complete_variable(&self, word: &str, start: usize, pos: usize) -> Vec<Suggestion> {
        let needle = word.trim_start_matches('$');
        let ctx = self.context_snapshot();
        let mut names: Vec<String> = std::env::vars().map(|(k, _)| k).collect();
        names.extend(ctx.variables);
        names.sort();
        names.dedup();
        let mut ranked: Vec<((u8, usize), String)> = Vec::new();
        for name in names {
            if let Some(score) = match_score(&name, needle) {
                ranked.push((score, name));
            }
        }
        ranked.sort();
        ranked
            .into_iter()
            .take(200)
            .map(|(_, name)| {
                make_suggestion(
                    format!("${name}"),
                    Some("variable".into()),
                    start,
                    pos,
                    false,
                )
            })
            .collect()
    }

    fn complete_command(
        &mut self,
        word: &str,
        start: usize,
        pos: usize,
        include_shell_names: bool,
    ) -> Vec<Suggestion> {
        let ctx = self.context_snapshot();
        // (group priority, name, description)
        let mut all: Vec<(u8, String, String)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        // Shell builtins, keywords, aliases and functions only make sense at
        // the top level; wrappers such as `sudo`, `env` or `xargs` execute
        // external programs, so only PATH commands are offered for them.
        if include_shell_names {
            for b in COMMAND_BUILTINS {
                if seen.insert((*b).to_string()) {
                    all.push((0, (*b).to_string(), "builtin".into()));
                }
            }
            for k in KEYWORDS {
                if seen.insert((*k).to_string()) {
                    all.push((0, (*k).to_string(), "keyword".into()));
                }
            }
            for (name, value) in &ctx.aliases {
                if seen.insert(name.clone()) {
                    all.push((0, name.clone(), format!("alias → {value}")));
                }
            }
            for f in &ctx.functions {
                if seen.insert(f.clone()) {
                    all.push((0, f.clone(), "function".into()));
                }
            }
        }
        for (name, dir) in self.path_commands() {
            if seen.insert(name.clone()) {
                all.push((1, name.clone(), dir.clone()));
            }
        }
        type RankedCommand = ((u8, u8, usize, usize), String, String);
        let mut ranked: Vec<RankedCommand> = Vec::new();
        for (group, name, desc) in all {
            if let Some((kind, at)) = match_score(&name, word) {
                ranked.push(((group, kind, at, name.len()), name, desc));
            }
        }
        ranked.sort();
        ranked
            .into_iter()
            .take(300)
            .map(|(_, name, desc)| {
                let value = shell_value(&name, false);
                make_suggestion(value, Some(desc), start, pos, true)
            })
            .collect()
    }

    fn complete_git_for(
        &mut self,
        command: &str,
        args: &[&str],
        word: &str,
        start: usize,
        pos: usize,
    ) -> Option<Vec<Suggestion>> {
        if command != "git" {
            return None;
        }
        if args.is_empty() {
            // Completing the git subcommand.
            let mut ranked: Vec<((u8, usize), &str)> = GIT_SUBCOMMANDS
                .iter()
                .filter_map(|s| match_score(s, word).map(|score| (score, *s)))
                .collect();
            ranked.sort();
            return Some(
                ranked
                    .into_iter()
                    .map(|(_, s)| {
                        make_suggestion(shell_value(s, false), Some("git".into()), start, pos, true)
                    })
                    .collect(),
            );
        }
        let sub = args.first().copied().unwrap_or("");
        if !GIT_BRANCH_COMMANDS.contains(&sub) || word.starts_with('-') {
            return None;
        }
        let mut ranked: Vec<((u8, usize), String)> = self
            .git_branches()
            .into_iter()
            .filter_map(|b| match_score(&b, word).map(|score| (score, b)))
            .collect();
        ranked.sort();
        Some(
            ranked
                .into_iter()
                .take(200)
                .map(|(_, b)| {
                    make_suggestion(
                        shell_value(&b, false),
                        Some("branch".into()),
                        start,
                        pos,
                        true,
                    )
                })
                .collect(),
        )
    }

    fn complete_path(
        &self,
        word: &str,
        _start: usize,
        pos: usize,
        line: &str,
        raw_start: usize,
    ) -> Vec<Suggestion> {
        // Strip a leading quote if the word is quoted.
        let quoted = word.starts_with('\'') || word.starts_with('"');
        let (core, start) = if quoted {
            (&word[1..], raw_start + 1)
        } else {
            (word, raw_start)
        };
        if core.starts_with('-') {
            return Vec::new();
        }
        let (dir_display, base) = match core.rfind('/') {
            Some(idx) => (&core[..=idx], &core[idx + 1..]),
            None => ("", core),
        };
        let lookup_dir: PathBuf = if let Some(rest) = dir_display.strip_prefix("~/") {
            match std::env::var("HOME") {
                Ok(home) => PathBuf::from(home).join(rest),
                Err(_) => return Vec::new(),
            }
        } else if dir_display.is_empty() {
            self.cwd()
        } else {
            PathBuf::from(dir_display)
        };
        let Ok(read) = std::fs::read_dir(&lookup_dir) else {
            return Vec::new();
        };
        let mut entries: Vec<(String, bool)> = Vec::new();
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with(base) {
                continue;
            }
            if name.starts_with('.') && !base.starts_with('.') {
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            entries.push((name, is_dir));
        }
        entries.sort_by(|a, b| {
            b.1.cmp(&a.1) // directories first
                .then_with(|| a.0.cmp(&b.0))
        });
        let line_clean_end = pos.min(line.len());
        entries
            .into_iter()
            .take(500)
            .map(|(name, is_dir)| {
                let mut display = format!("{dir_display}{name}");
                if is_dir {
                    display.push('/');
                }
                // Quote metacharacters so selecting a hostile filename can
                // never inject shell syntax into the buffer.
                let value = shell_value(&display, quoted);
                make_suggestion(
                    value,
                    Some(if is_dir { "directory" } else { "file" }.into()),
                    start,
                    line_clean_end,
                    !is_dir,
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_with(aliases: &[(&str, &str)], functions: &[&str]) -> Arc<Mutex<CompletionContext>> {
        Arc::new(Mutex::new(CompletionContext {
            aliases: aliases
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            functions: functions.iter().map(|s| s.to_string()).collect(),
            variables: vec!["MY_VAR".into()],
        }))
    }

    fn completer(aliases: &[(&str, &str)], functions: &[&str]) -> RshCompleter {
        RshCompleter::with_commands(
            ctx_with(aliases, functions),
            vec![
                ("cargo".into(), "/usr/bin".into()),
                ("git".into(), "/usr/bin".into()),
                ("grep".into(), "/usr/bin".into()),
                ("pacman".into(), "/usr/bin".into()),
                ("weird;cmd".into(), "/bin".into()),
            ],
        )
    }

    fn values(result: CompletionResult) -> Vec<String> {
        result
            .suggestions()
            .iter()
            .map(|s| s.value.clone())
            .collect()
    }

    #[test]
    fn completes_builtins_keywords_aliases_functions_and_commands() {
        let mut c = completer(&[("gs", "git status")], &["greet"]);
        let r = c.complete("pri", 3);
        let vals = r
            .suggestions()
            .iter()
            .map(|s| s.value.clone())
            .collect::<Vec<_>>();
        assert!(vals.contains(&"print".to_string()), "{vals:?}");
        let s = &r.suggestions()[0];
        assert_eq!(s.span.start, 0);
        assert_eq!(s.span.end, 3);
        assert!(s.append_whitespace);

        assert!(values(c.complete("whi", 3)).contains(&"while".to_string()));
        assert!(values(c.complete("gs", 2)).contains(&"gs".to_string()));
        assert!(values(c.complete("gre", 3)).contains(&"greet".to_string()));
        assert!(values(c.complete("car", 3)).contains(&"cargo".to_string()));
        // Commands are also offered after a pipe or &&.
        assert!(values(c.complete("echo hi | gr", 12)).contains(&"grep".to_string()));
        assert!(values(c.complete("false && car", 12)).contains(&"cargo".to_string()));
        // Descriptions identify the source.
        let r = c.complete("pri", 3);
        let s = r.suggestions().iter().find(|s| s.value == "print").unwrap();
        assert_eq!(s.description.as_deref(), Some("builtin"));
        let r = c.complete("gs", 2);
        let s = r.suggestions().iter().find(|s| s.value == "gs").unwrap();
        assert!(s.description.as_deref().unwrap().contains("alias"));
        // A path entry with shell metacharacters is quoted when inserted.
        let vals = values(c.complete("weird", 5));
        assert!(vals.contains(&"'weird;cmd'".to_string()), "{vals:?}");
    }

    #[test]
    fn path_completion_quotes_hostile_filenames() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display().to_string();
        for name in ["semi;colon", "space name", "dollar$var", "safe-name.txt"] {
            std::fs::write(dir.path().join(name), "x").unwrap();
        }
        let mut c = completer(&[], &[]);
        let line = format!("cat {root}/");
        let vals = values(c.complete(&line, line.len()));
        assert!(vals.contains(&format!("'{root}/semi;colon'")), "{vals:?}");
        assert!(vals.contains(&format!("'{root}/space name'")), "{vals:?}");
        assert!(vals.contains(&format!("'{root}/dollar$var'")), "{vals:?}");
        assert!(vals.contains(&format!("{root}/safe-name.txt")), "{vals:?}");
        // Every value with special characters must be quoted as a whole.
        for v in &vals {
            assert!(
                v.starts_with('\'') || !v.contains([';', ' ', '$']),
                "unquoted metacharacter completion: {v:?}"
            );
        }
    }

    #[test]
    fn completes_commands_after_sudo_and_other_wrappers() {
        let mut c = completer(&[("gs", "git status")], &["greet"]);
        // `sudo pac<Tab>` offers pacman, including through sudo options,
        // assignments, options-with-values and nested wrappers.
        for line in [
            "sudo pac",
            "sudo -E pac",
            "sudo -u root pac",
            "sudo --user root pac",
            "sudo --user=root pac",
            "sudo -n -E pac",
            "sudo FOO=bar pac",
            "sudo -- pac",
            "doas pac",
            "doas -u root pac",
            "env pac",
            "env FOO=bar pac",
            "env -u FOO pac",
            "command pac",
            "exec pac",
            "nohup pac",
            "nice pac",
            "nice -n 5 pac",
            "timeout 5 pac",
            "timeout -s KILL 5 pac",
            "stdbuf -oL pac",
            "setsid pac",
            "watch -n 1 pac",
            "xargs -n 1 pac",
            "pkexec pac",
            "sudo -E env FOO=1 pac",
        ] {
            let vals = values(c.complete(line, line.len()));
            assert!(
                vals.contains(&"pacman".to_string()),
                "missing pacman after {line:?}: {vals:?}"
            );
        }

        // Shell-only names (builtins, aliases, functions) are not valid after
        // wrappers that execute external programs.
        let plain = values(c.complete("ec", 2));
        assert!(plain.contains(&"echo".to_string()), "{plain:?}");
        for line in ["sudo ec", "env ec", "command ec", "xargs ec"] {
            let vals = values(c.complete(line, line.len()));
            assert!(
                !vals.contains(&"echo".to_string()),
                "builtin offered after wrapper in {line:?}: {vals:?}"
            );
        }

        // Option values and the timeout duration are not command positions.
        for line in ["sudo -u ro", "sudo --user ro", "timeout 5", "nice -n"] {
            let vals = values(c.complete(line, line.len()));
            assert!(
                vals.is_empty(),
                "unexpected suggestions for {line:?}: {vals:?}"
            );
        }

        // A command after a pipe is still a normal command position, even
        // after a preceding wrapper.
        let line = "echo hi | sudo pac";
        let vals = values(c.complete(line, line.len()));
        assert!(vals.contains(&"pacman".to_string()), "{vals:?}");
    }

    #[test]
    fn fuzzy_matching_and_longer_prefix_span() {
        let mut c = completer(&[], &[]);
        // Subsequence match: "prnt" finds "print".
        let vals = values(c.complete("prnt", 4));
        assert!(vals.contains(&"print".to_string()), "{vals:?}");
        // Completing a command after a pipe replaces only the command word.
        let line = "echo hi | gr";
        let r = c.complete(line, line.len());
        let s = r.suggestions().iter().find(|s| s.value == "grep").unwrap();
        assert_eq!((s.span.start, s.span.end), (10, 12));
        // At a path-like argument, commands are not offered.
        let vals = values(c.complete("/usr/bi", 7));
        assert!(vals.iter().all(|v| v.starts_with('/')), "{vals:?}");
    }

    #[test]
    fn completes_variables() {
        let mut c = completer(&[], &["myfunc"]);
        let vals = values(c.complete("echo $MY", 8));
        assert!(vals.contains(&"$MY_VAR".to_string()), "{vals:?}");
        let vals = values(c.complete("echo $PA", 8));
        assert!(vals.contains(&"$PATH".to_string()), "{vals:?}");
        let r = c.complete("echo $MY", 8);
        let s = r
            .suggestions()
            .iter()
            .find(|s| s.value == "$MY_VAR")
            .unwrap();
        assert_eq!((s.span.start, s.span.end), (5, 8));
        assert!(!s.append_whitespace);
    }

    #[test]
    fn completes_paths_and_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display().to_string();
        std::fs::write(dir.path().join("alpha.txt"), "x").unwrap();
        std::fs::write(dir.path().join("alpine.md"), "x").unwrap();
        std::fs::write(dir.path().join(".hidden"), "x").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::create_dir(dir.path().join("sub dir")).unwrap();
        let mut c = completer(&[], &[]);

        let line = format!("cat {root}/al");
        let pos = line.len();
        let r = c.complete(&line, pos);
        let vals = values(r);
        assert_eq!(
            vals,
            vec![format!("{root}/alpha.txt"), format!("{root}/alpine.md")]
        );
        let s = c.complete(&line, pos).suggestions()[0].clone();
        assert_eq!(s.span.start, 4);
        assert_eq!(s.span.end, pos);
        assert!(s.append_whitespace);

        let line = format!("cat {root}/su");
        let vals = values(c.complete(&line, line.len()));
        assert_eq!(
            vals,
            vec![format!("{root}/sub/"), format!("'{root}/sub dir/'")]
        );
        let r = c.complete(&line, line.len());
        let s = r
            .suggestions()
            .iter()
            .find(|s| s.value == format!("{root}/sub/"))
            .unwrap();
        assert!(!s.append_whitespace);
        let s = r
            .suggestions()
            .iter()
            .find(|s| s.value == format!("'{root}/sub dir/'"))
            .unwrap();
        assert!(!s.append_whitespace);
    }

    #[test]
    fn hidden_files_match_only_dot_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().display().to_string();
        std::fs::write(dir.path().join(".hidden"), "x").unwrap();
        std::fs::write(dir.path().join("shown"), "x").unwrap();
        let mut c = completer(&[], &[]);
        let line = format!("ls {root}/");
        let vals = values(c.complete(&line, line.len()));
        assert_eq!(vals, vec![format!("{root}/shown")]);
        let line = format!("ls {root}/.h");
        let vals = values(c.complete(&line, line.len()));
        assert_eq!(vals, vec![format!("{root}/.hidden")]);
    }

    #[test]
    fn git_subcommands_and_branches_complete() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "init"]);
        git(&["branch", "feature-one"]);
        git(&["branch", "feature-two"]);
        let mut c = RshCompleter::with_commands(ctx_with(&[], &[]), vec![])
            .with_cwd(dir.path().to_path_buf());
        let line = "git ch";
        let vals = values(c.complete(line, line.len()));
        assert!(vals.contains(&"checkout".to_string()), "{vals:?}");
        let line = "git checkout feature-";
        let vals = values(c.complete(line, line.len()));
        assert_eq!(vals, vec!["feature-one", "feature-two"]);
        let line = "git checkout feature-t";
        let vals = values(c.complete(line, line.len()));
        assert_eq!(vals, vec!["feature-two"]);
        // Branch completion also works through command wrappers.
        let line = "sudo -E git checkout feature-";
        let vals = values(c.complete(line, line.len()));
        assert_eq!(vals, vec!["feature-one", "feature-two"]);
        let line = "sudo -u root git checkout feature-t";
        let vals = values(c.complete(line, line.len()));
        assert_eq!(vals, vec!["feature-two"]);
    }

    #[test]
    fn context_refresh_picks_up_aliases_and_functions() {
        let mut shell = Shell::new(false);
        shell.aliases.insert("ll".into(), "ls -l".into());
        let ctx = Arc::new(Mutex::new(CompletionContext::default()));
        update_context(&ctx, &shell);
        let mut c = RshCompleter::with_commands(ctx.clone(), vec![]);
        assert!(values(c.complete("ll", 2)).contains(&"ll".to_string()));
        shell.aliases.clear();
        update_context(&ctx, &shell);
        assert!(!values(c.complete("ll", 2)).contains(&"ll".to_string()));
    }
}
