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
  `cargo clippy --all-targets -- -D warnings`, `cargo test` and
  `./scripts/bench.sh` (needs `git` and `/usr/bin/git` for some tests) must
  pass. Run `cargo test --release` when touching timing-sensitive code.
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
  login-shell flags (`-l`, `-lc`, argv[0] `-rsh`).
- `src/login.rs` — one-time import of exported environment from bash login +
  interactive profiles for login/interactive shells (detached helper, timeout,
  marker to skip nested shells; silently keeps inherited env on failure).
- `src/rc.rs` — interactive rc loading (`/etc/rsh/rshrc`, `~/.rshrc`, legacy
  names, `~/.config/rsh/rc.d/*.rsh`).
- `src/shell.rs` — `Shell` state: environment, aliases, status, jobs, prompt
  config, output capture.
- `src/lang/` — `ast`, `lexer`, `parser` (completeness shared with the editor),
  `posix` (heredoc extraction and bash compound-command parsing into native
  AST nodes, statement splitting), `arith` (`$((...))` integer arithmetic),
  `test` (`test`/`[`/`[[` evaluator), `cmdline` (shell words, redirections,
  pipelines, `&&`/`||`/`&`), `value` (values, functions, lexical
  environments), `eval`, `builtins`.
- `src/exec/` — `mod` (planning, external spawn, pure external and value
  pipelines, redirections, OwnedFd-based fd duplication), `expand` (quotes,
  variables, `$(...)`/backticks/arithmetic, heredoc bodies, tilde, `{expr}`,
  globs, blocks, `$'...'`), `capture` (fd-level stdout capture for command
  substitution), `jobs` (job table, waits, `wait_foreground_detailed` for
  pipefail, `tcsetpgrp`/termios, `jobs`/`fg`/`bg`/`wait`/`disown`).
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
- `true`/`false` in command position are commands. Bare identifiers at top
  level are commands; use `print(x)` or `(x)` for values.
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
  `posix::split_statements` groups heredocs and bash keyword blocks (while
  still honoring rsh line continuations); `posix::parse_compound` produces
  `Stmt::PosixIf` / `PosixFor` / `PosixWhile`. Bare `NAME=value` without
  spaces is `Stmt::ShellAssign` (shell word expansion), while `NAME = expr`
  remains an rsh expression assignment. Conditions of POSIX compounds run with
  `errexit` temporarily disabled; `last_status` follows bash semantics for
  loops/branches. Command substitution executes in-process under
  `exec::capture::capture_stdout` and isolates `exit_requested`.
- Errors must teach: unsupported bash constructs (`case`, `function`,
  bash-only builtins, unsupported `${...}` forms) return a message/hint
  pointing at the rsh equivalent or `bash -c '...'`; never silently pass
  unexpanded `$(...)`/`${...}` text through to commands.

## Release

1. Update `CHANGELOG.md` and bump the version in `Cargo.toml`, `VERSION` and
   `PKGBUILD` (`pkgver`).
2. Run `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
   `cargo test`, `./scripts/bench.sh` and the install smoke test
   (`PREFIX=$(mktemp -d) ./install.sh`).
3. Commit, tag `vX.Y.Z`, and push only when credentials are available (never
   invent a publish target). Build and checksum the release binary, and sync
   `app/src/main/assets/bootstrap/reichsh` in ReichArch when asked.

## Language policy

- **JVM/Android code (ReichArch): Java only. Never Kotlin.**
- rsh itself is Rust only; no Python fallback scripts.
