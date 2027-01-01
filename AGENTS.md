# AGENTS — rsh

Binding instructions for any human or AI working on `rsh` / `reichsh`.

## Overview

`rsh` is the language and non-interactive runner; `reichsh` is the interactive
front end (the same binary, also installed as an `rsh` symlink). Version 1.0 is
a native Rust rewrite. It is vendored into ReichArch and is the intended
default Shell tab. There is no Python runtime and bash is never used as an
execution backend for ordinary commands.

## Rules

- **Rust, edition 2024.** Keep the crate building on stable Rust; `Cargo.lock`
  is committed for the binary.
- **Before release:** `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, `cargo test`,
  `cargo test --release`, `tests/compat/run.sh`,
  `tests/compat/diffcheck.sh`, `tests/compat/fuzzcheck.sh`, the install smoke
  test and `./scripts/bench.sh` (needs `git` and `/usr/bin/git` for some
  tests) must pass. CI runs the same gates on push/PR.
- **No silent behaviour changes.** Update `CHANGELOG.md` for anything a user
  can notice and `README.md` for syntax, flags, prompt settings or builtins.
- **No Python and no bash in the command path.** Tests and tooling scripts are
  POSIX sh or Rust. External commands are resolved and spawned directly. Bash
  may only be invoked when explicitly requested, for `.sh` scripts, or by the
  startup-only environment bridge in `src/login.rs` (login/interactive shells;
  detached helper with a timeout, never used to execute user commands).
- **Keep layers separate.** `src/lang/` (syntax tree, lexer, parser, values,
  evaluator, builtins) and `src/exec/` (expansion, processes, jobs) must not
  import `src/ui/` or reedline. `src/prompt/render.rs` stays pure (inputs come
  from `PromptFacts`); slow facts belong in `src/prompt/info.rs` and run on the
  worker in `src/prompt/worker.rs`. UI concerns live in `src/ui/`.
- **The prompt must never block.** Never run git, filesystem walks of unknown
  size, or sleeps synchronously while rendering. Add slow segments to the
  worker; test additions with the slow-git PTY test or a similar shim.
- **Terminal ownership.** Any code that changes terminal modes, process groups
  or foreground ownership must restore them on normal exit, stops and
  unwinding, and needs coverage in `tests/interactive.rs` (or a unit test for
  the job-table logic).
- **Tests alongside code.** Unit tests live next to their modules. CLI
  behaviour goes in `tests/cli.rs`; PTY/editor/job-control behaviour in
  `tests/interactive.rs` using `tests/common/mod.rs`. Performance budgets live
  in ignored tests in `tests/perf.rs` and are run by `scripts/bench.sh`.
  Broad bash/POSIX compatibility matrices live in `tests/compat/` (bash test
  harnesses invoked explicitly by `tests/compat/run.sh`; rsh never invokes bash
  to run user commands).
- **Install layout must keep working:** `install.sh` (with `PREFIX` and
  `DESTDIR`), `PKGBUILD` and `README.md` must agree on binary name, symlink,
  version and dependency list.

## Structure

- `src/main.rs` — thin entry point.
- `src/cli.rs` — argument parsing and `-c` / script / stdin / interactive modes,
  login-shell flags (`-l`, `-lc`, argv[0] `-rsh`), and `-n`/`--noexec` syntax
  checking (status 2 on syntax errors, no execution).
- `src/login.rs` — one-time import of exported environment from bash login +
  interactive profiles for login/interactive shells (detached helper, timeout,
  marker to skip nested shells; silently keeps inherited env on failure).
- `src/rc.rs` — rsh-native startup/logout loading: `/etc/rsh/rsh_profile`
  (login), `rsh_env`, `rsh_aliases`, `rsh_functions`, `rshrc`; `~/.rsh_profile`
  (login), `~/.rsh_env`, `~/.rsh_aliases`, `~/.rsh_functions`, `~/.rshrc`,
  legacy names, `~/.config/rsh/rc.d/*.rsh`; login-only `rsh_logout`. Also
  owns the `--init-config` templates (create/`--force`/`--print-paths`).
- `src/shell.rs` — `Shell` state: environment, arrays, aliases, shell
  functions, function/local frames, status, `PIPESTATUS`, introspection stacks
  (`FUNCNAME`/`BASH_SOURCE`/`BASH_LINENO`), options (`errexit`, `nounset`,
  `pipefail`, `xtrace`, `noglob`, `noclobber`), jobs, prompt config, output
  capture, process-substitution descriptors, return/deferred flow.
- `src/lang/` — `ast`, `lexer`, `parser` (completeness shared with the editor),
  `posix` (heredoc extraction and bash compound-command parsing into native
  AST nodes, statement splitting with base-line propagation for `LINENO`),
  `arith` (`$((...))` integer arithmetic),
  `test` (`test`/`[`/`[[` evaluator incl. `=~`), `regex` (POSIX ERE FFI via
  `regcomp`/`regexec`), `cmdline` (shell words, redirections incl. `>|`,
  pipelines, `&&`/`||`/`&`, subshell/brace/compound stage parsing),
  `value` (`Value::Array`/`Value::Assoc`, functions, lexical environments with
  function-frame dynamic assignment), `arrays` (indexed/associative array
  storage, assign, unset, slicing and subscript resolution), `eval`,
  `builtins`.
- `src/exec/` — `mod` (planning, external spawn, pure external and value
  pipelines, subshell/brace/compound/function stages, redirections,
  OwnedFd-based fd duplication), `expand` (quotes, variables,
  `$(...)`/backticks/arithmetic, heredoc bodies, tilde, `{expr}`, globs,
  blocks, `$'...'`, process substitution), `subshell` (fork/child fd setup,
  signal reset, `ChildTask` for programs/functions), `functions` (shell
  function call frames, positional restore, dynamic locals, return status,
  env export backup/restore), `capture` (fd-level stdout capture for command
  substitution), `traps` (signal table + realtime names, async-signal-safe
  pending bitmask, `SIG_IGN`/default dispositions, startup
  `inherited_ignored` scan), `jobs` (job table, waits,
  `wait_foreground_detailed` for pipefail, `tcsetpgrp`/termios,
  `jobs`/`fg`/`bg`/`wait`/`disown`).
- `src/prompt/` — `config` (`prompt` settings), `info` (git porcelain v2,
  battery), `render` (pure segment/theme rendering, indicators), `worker`
  (async facts, shared snapshot, repaint wakeup).
- `src/ui/` — `mod` (reedline setup, keybindings, REPL loop), `prompt`
  (reedline `Prompt`), `highlight`, `completer`.
- `tests/cli.rs`, `tests/interactive.rs`, `tests/perf.rs`, `tests/common/mod.rs`.
- `scripts/bench.sh`, `install.sh`, `PKGBUILD`, `VERSION`, `README.md`,
  `CHANGELOG.md`.

## Semantics worth remembering

- Command pipeline failures print a diagnostic and set `last_status`; they do
  not abort a script. Language/evaluator errors abort the current source.
- The final value of every command pipeline is printed when non-nil; top-level
  expressions echo in the REPL and `-c` (not in scripts).
- `true`/`false` in command position are commands; `(true)`/`(false)` are
  now subshells (bash status semantics), so use `print(true)` to display the
  value. Bare identifiers at top level are commands; use `print(x)` or `(x)`
  for values. A single-word `(name)` runs shell function `name` in a subshell
  when one is defined, otherwise evaluates the variable. `(1 + 2)`,
  `(false || true)` and `(ls("/"))` remain rsh expressions.
- `sort`/`env` with arguments mean the external tools; with no arguments (or a
  `sort` block) they are the structured builtins. `^name` always forces an
  external binary. Aliases expand only in interactive shells.
- Blocks (`if`/`for`/`while`/`fn`/closures) parse expressions first and fall
  back to commands; top-level statements parse commands first and only treat
  unambiguous expression syntax (`name(...)`, literals with operators, `[1,
  2]`, `{`, quotes, `!`, `-`, digits) as expressions. `[ -f x ]` / `[[ ... ]]`
  are commands, not list literals. Keep this classification in sync with the
  highlighter/completer expectations.
- Bash compatibility lives in native code, never a bash backend:
  `posix::split_statements` groups heredocs, `[[ ... ]]` tests and bash
  keyword blocks (while still honoring rsh line continuations);
  `posix::parse_compound` produces `Stmt::PosixIf` / `PosixFor` /
  `PosixWhile` / `Case`. Standalone `Brace`/`Compound`/`Function` command-line
  stages run in the current shell; piped or backgrounded stages fork through
  `exec::subshell`. Subshells and process substitution use real `fork` with
  `_exit`; child setup closes inherited fds, resets signals and drops
  process-substitution bookkeeping. Command substitution executes in-process
  under `exec::capture::capture_stdout` and isolates `exit_requested`.
- Shell functions (`shell.functions`) have separate call frames: positional
  parameters are saved/restored, `local` defines in the innermost function
  frame (`shell.local_frames`), normal shell assignments use
  `Env::assign_shell` (update nearest local/global, else create global), and
  exported locals/prefix assignments back up and restore process env on
  return. `return` uses `Flow::Return` or `shell.return_requested`;
  flow escaping direct compound/brace stages uses `shell.deferred_flow`,
  consumed by `exec_program`.
- Bare `NAME=value` without spaces is `Stmt::ShellAssign` (shell word
  expansion), while `NAME = expr` remains an rsh expression assignment.
  Conditions of POSIX compounds run with `errexit` temporarily disabled;
  `last_status` follows bash semantics for loops/branches.
- Arrays live in `src/lang/arrays.rs` as `Value::Array` (indexed, possibly
  sparse) and `Value::Assoc`. Assignments to an undeclared subscripted name
  create an indexed array; `declare -A` makes it associative. Quoted
  `"${arr[@]}"` expands one word per element and an empty array expands to
  zero words; unquoted `"${arr[@]}"`/`${arr[*]}` joining follows bash. Lazily
  materialized `PIPESTATUS` is an ordinary array, reset by the next command.
- `LINENO` offsets come from base lines threaded through
  `parse_program_commands_at`/`posix::parse_compound_at`/`cmdline::parse_stage`
  and `Parser::with_base`; `FUNCNAME`/`BASH_SOURCE`/`BASH_LINENO` are pushed by
  `Shell::enter_script_frame`/function calls/`source`, innermost first. `$-`
  derives from `Shell::option_flags()` in bash's canonical order.
- Shell options (`xtrace`, `noglob`, `noclobber`, `errexit`, `nounset`,
  `pipefail`) live on `Shell`; tracing goes through `xtrace_line` with a
  `PS4`-expanded prefix. `>|` is `RedirKind::Clobber` and bypasses
  noclobber for one redirection, and `cmdline`'s splitter must not treat the
  `|` in `>|` as a pipeline separator.
- `[[ ... ]]` parsing is opaque to splitters/case/paren/brace matchers
  (`cmdline::skip_double_bracket`) so regex parentheses, `|`, `&&` and quoted
  `]]` do not confuse shell parsing. Quoted regex RHS is escaped to a literal
  ERE; unquoted `\+`/`\.` escapes are preserved for regex; captures are
  stored as a list in `BASH_REMATCH` and indexed via `${BASH_REMATCH[N]}`.
- Arrays live in `shell` as `Value::Array` (sparse `Vec<Option<String>>`) and
  `Value::Assoc` (ordered key/value pairs) behind `Rc<RefCell<..>>`, so
  expansion and assignment share one copy. Subscript assignment to an
  undeclared name creates an indexed array; `unset 'a[i]'` leaves a hole that
  `${#a[@]}`/`${!a[@]}` skip; quoted `"${a[@]}"` expands one word per element
  and an empty array expands to zero words. `PIPESTATUS` is set by
  `exec::set_pipestatus`/`sync_pipestatus` for every pipeline shape and cleared
  by the next command. `LINENO` comes from a base-line offset threaded through
  `parse_program_commands_at`/`posix::parse_compound_at`/`Parser::with_base`,
  and assignment statements anchor at the statement's end line (bash
  behaviour). Introspection frames push `main` only in script mode.
- Errors must teach: unsupported bash constructs (`shopt`, `${!var}`,
  the long tail of `${v@X}` transformations) return a message/hint pointing
  at the rsh equivalent or `bash -c '...'`; never silently pass unexpanded
  `$(...)`/`${...}` text through to commands.
- Traps live in `src/exec/traps.rs` (`Shell::signal_traps: BTreeMap<i32,
  String>` plus `Shell::inherited_ignored`). A trapped signal only sets a
  bit in an async-signal-safe `AtomicU64`; the action runs later at a safe
  point — the top of `eval::exec_program`'s statement loop *and* after the
  loop, so a signal arriving during the last statement still fires. A trap's
  own status never replaces the interrupted command's, `$?` inside an `EXIT`
  trap is the exit status, subshells keep the trap strings but reset caught
  traps to default, and a signal ignored at startup is immutable (POSIX).
  `SIGPIPE` is excluded from that scan because Rust's runtime sets `SIG_IGN`
  on it before `main`.
- `case` arms carry a `CaseTerminator` (`;;` break, `;&` fall through to the
  next body untested, `;;&` keep testing later patterns); `;;&` must be
  checked before `;;` when scanning for an arm boundary.
- Parameter transforms (`${v^}`/`${v^^}`/`${v,}`/`${v,,}`,
  `${v@Q|U|L|u|E|A|P|a}`) return the index just past the closing `}` — a
  wrong index makes the expander rescan and loop forever.

## Release

1. Update `CHANGELOG.md`, `release/RELEASE_NOTES.md` and bump the version in
   `Cargo.toml`, `Cargo.lock`, `VERSION` and `PKGBUILD` (`pkgver`).
2. Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
   `cargo test`, `cargo test --release`, `tests/compat/run.sh`,
   `tests/compat/diffcheck.sh`, `tests/compat/fuzzcheck.sh`,
   `./scripts/bench.sh` and the install smoke test
   (`PREFIX=$(mktemp -d) ./install.sh`).
3. Commit, tag `vX.Y.Z`, and push only when credentials are available (never
   invent a publish target). Build and checksum the release binary, and sync
   `app/src/main/assets/bootstrap/reichsh` in ReichArch when asked.

## Language policy

- **JVM/Android code (ReichArch): Java only. Never Kotlin.**
- rsh itself is Rust only; no Python fallback scripts.
