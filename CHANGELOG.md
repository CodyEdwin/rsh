# Changelog — rsh

All notable user-visible changes are recorded here. Versions follow
[Semantic Versioning](https://semver.org/).

## 1.7.0 — 2027-01-01

Bash compatibility completion release: signal traps, `case` fallthrough,
bash parameter transformations, `+=` on scalars, and pathname expansion of
globs that come from an expansion.

- **Signal traps.** `trap 'cmd' SIG`, `trap '' SIG` (ignore), `trap - SIG`
  (reset), `trap -p [SIG...]`, `trap -P SIG...` (action text only) and
  `trap -l` (signal table) with bash's operand grammar: bare `trap`/`trap --`
  print every trap, a single operand resets that signal (an unknown one is a
  usage error, status 2), bare `trap -` is a usage error that leaves the
  table untouched, and `trap 'cmd' SIG1 BOGUS` applies `SIG1` and then
  reports the bad spec with status 1. Signal specs accept numbers, bare
  names (`USR1`), `SIG`-prefixed names and the realtime spellings
  (`SIGRTMIN`, `SIGRTMIN+n`, `SIGRTMAX-n`, `SIGRTMAX`). Trap actions run
  between statements and at the end of a program, so a signal that arrives
  during the last command still runs its handler; a trap's own exit status
  never replaces the interrupted command's. `$?` inside an `EXIT` trap is the
  shell's exit status, `exit N` inside it overrides the status, subshells
  keep the trap strings (`trap -p` still reports them) but reset caught traps
  to their default disposition, and a signal ignored when the shell started
  cannot be trapped or reset (POSIX). `trap -p` and `trap -l` output matches
  bash byte for byte.
- **`case` fallthrough.** `;&` runs the next arm's body without testing its
  pattern and `;;&` keeps testing later patterns, alongside `;;`. A matching
  arm's body decides the `case` status; no match is 0.
- **Parameter transformations.** `${v^}`, `${v^^}`, `${v,}`, `${v,,}` (all
  with an optional character-set pattern such as `${v^^[bc]}`), plus
  `${v@Q}` (single-quoted), `${v@U}`, `${v@L}`, `${v@u}`, `${v@E}` (expand
  backslash escapes), `${v@A}`, `${v@P}` and `${v@a}`. Unsupported `@`
  operators still fail with a teaching error naming the supported ones.
- **`+=` on scalars.** `NAME+=value` appends to a scalar (and still extends
  arrays and associative entries), creating the variable when it is unset,
  writing through to the process environment when the name is exported
  (`export X; X+=b`), and honouring `unset` dropping the attribute.
- **Globs from expansions.** Pathname expansion now applies to glob
  metacharacters produced by an unquoted expansion: with `G='*.txt'`, `$G`
  globs while `"$G"` and `\*` stay literal. `set -f` still disables it and a
  pattern that matches nothing stays literal.

## 1.6.0 — 2027-01-01

Bash data and diagnostics release: indexed and associative arrays,
`PIPESTATUS`, introspection variables, shell options and `--init-config`.

- **Indexed arrays:** `arr=(one two)` literals, `arr+=(...)` append,
  `arr[i]=value` / `arr[i]+=value` (integer arithmetic indices, negative
  indices from the end, `arr[4]=x` past the end), `unset 'arr[i]'` (leaves a
  hole that `${#arr[@]}` and `${!arr[@]}` exclude), `${arr[i]}`,
  `${arr[@]}` / `${arr[*]}`, quoted `"${arr[@]}"` expanding one word per
  element (an empty array expands to zero words), `${#arr[@]}`,
  `${#arr[i]}`, `${!arr[@]}`/`${!arr[*]}`, slicing `${arr[@]:off[:len]}`
  (by index, so sparse arrays keep their gaps; negative offsets/lengths), `${arr[@]/pat/rep}` / `${arr[@]//pat/rep}`,
  pattern removal `${arr[@]#pat}` / `##` / `%` / `%%`, and the
  `${arr[@]:-x}` / `:+x` empty-array forms. `read -a NAME` fills an array
  from a line, `local -a`, `declare -a`, `typeset`, `declare -p` and
  `for e in "${arr[@]}"` work; scalar variables are unchanged. Array literals
  accept explicit subscripts: `a=([1]=x [3]=y)`, `b=(p [2]=q r)` and
  `a+=([2]=z)`, with plain words continuing after the highest index used so
  far, plus inner `+=` elements (`a=([1]+=x)`).
- **Associative arrays:** `declare -A map` (also `-g`, `-A map=([k]=v ...)`,
  `local -A`), `map[key]=value` with keys containing spaces/quotes,
  `${map[key]}`, `${#map[@]}`, `${!map[@]}` key iteration,
  `unset 'map[key]'`, and empty values (`map[k]=`). Subscripted literals on an
  already-declared associative array (`declare -A m; m=([k]=v [j]=w)`,
  `m+=([z]=q)`) fill keys rather than positional elements, including quoted
  keys (`m=(["a b"]=x)`) and bash's alternating key/value literal form. A
  subscripted assignment to an undeclared variable creates an indexed array,
  matching bash.
- **`PIPESTATUS`:** per-stage exit statuses for pure external, mixed/value,
  builtin, subshell, brace-group and function pipelines; updated for
  background pipelines and `! cmd` (which inverts `$?` while `PIPESTATUS`
  keeps the real stage statuses). `${PIPESTATUS[@]}`, `${PIPESTATUS[i]}` and
  `${#PIPESTATUS[@]}` are ordinary array accesses; any following command
  resets it, as in bash.
- **Introspection variables:** `LINENO` with accurate offsets at top level,
  in `if`/`for`/`while`/`case`/brace/subshell bodies, inside functions and
  for nested functions, with assignments anchored at the statement line, and
  inherited by `$(...)`, backticks and `eval`. `FUNCNAME`, `BASH_SOURCE` and
  `BASH_LINENO` are innermost-first arrays; script mode (`$0` names a file)
  records a `main` frame and the file name, while `-c`/stdin/interactive keep
  no `main` frame and empty arrays at top level, matching bash. `source`
  pushes a frame (file, caller line). `$-` reports enabled options in bash's
  canonical order (`e`, `f`, `i`, `u`, `x`, `C`).
- **Shell options:** `set -x` / `set +x` command tracing to stderr with an
  expanded `PS4` (default `+ `), including assignments and pipelines;
  `rsh -x` / `rsh -xc CODE` enable tracing from the first statement.
  `set -f` / `set +f` / `set -o noglob` disable pathname expansion.
  `set -C` / `set +C` / `set -o noclobber` refuse to overwrite an existing
  regular file with `>` (status 1, file untouched, `>>` unaffected), and
  `>|` overrides noclobber for one redirection. `set -o` prints
  `errexit`/`nounset`/`pipefail`/`xtrace`/`noglob`/`noclobber` on or off, and
  combined short flags (`set -fCu`, `set -eu`) work.
- **`rsh --init-config`:** creates any missing `~/.rshrc`, `~/.rsh_env`,
  `~/.rsh_aliases`, `~/.rsh_functions`, `~/.rsh_profile` and `~/.rsh_logout`
  from commented templates, printing `created:` / `exists:` / `updated:`
  per file; `--force` overwrites, `--print-paths` prints the managed paths
  without writing anything. It refuses to combine with `-c`, a script
  argument, stdin or `-n`.
- **Fixes:** declaration builtins (`export`, `local`, `declare`, `typeset`)
  expand `NAME=value` arguments in assignment context without word splitting;
  empty `m[k]=` array element assignments are accepted; value-pipeline
  expression stages record their status for `PIPESTATUS`.
- **Tests and docs:** new matrices `15_arrays.sh` (135 cases),
  `16_introspection.sh` (75) and `17_options.sh` (61) — 17 matrices, 1223
  cases total; `diffcheck.sh` covers arrays/introspection/options (101 cases)
  and `fuzzcheck.sh` runs 860+ malformed/prefix-truncated inputs. New Rust
  CLI tests for arrays, `PIPESTATUS`, introspection, options and
  `--init-config`. README documents arrays, introspection, options and
  `--init-config`.
- **Deferred to 1.7.0:** signal-trap dispatch, `case` fallthrough (`;&`/`;;&`),
  and the remaining parameter expansions (`${v^^}`, `${v,,}`, `${var@Q}`,
  `${!var}`, including on array elements).

## 1.5.0 — 2026-12-31

Major compatibility and AI-ergonomics release: subshells, groups, functions,
regex, process substitution, native startup files, CI and differential/fuzz
testing.

- **Fork-isolated subshells `( ... )`:** variables, environment, functions,
  cwd, options, traps and positional parameters are isolated by `fork`;
  `exit` never exits the parent, statuses propagate, and nesting, redirections
  (including heredocs), `! ( ... )`, background `&`, mixed value pipelines,
  compound bodies, conditions/loops and command substitution work. `$$` stays
  the parent pid while `$BASHPID` changes in the child; EXIT traps set in a
  child run on child exit without re-running the parent trap. Ambiguity with
  rsh expression grouping is resolved by command-word detection: `(x)`,
  `(1 + 2)`, `(false || true)` and `(ls("/"))` stay expressions, while
  `(true)`, `(false)`, `(pwd)`, `(cd /tmp && pwd)`, `(ls)` and compound
  groups are subshells.
- **Process substitution `<( ... )` / `>( ... )`:** pipe + forked child with
  `/dev/fd/N` paths as arguments or redirection targets; descriptors are
  marked inheritable for external children and closed after the
  command/pipeline, with non-blocking child reaping. Works nested, in
  heredocs, pipelines, backgrounds and command substitution.
- **Brace groups and compound pipelines/chains:** `{ list; }` runs in the
  current shell standalone and forks as a pipeline/background stage; `;` or a
  newline is required before `}` so rsh map/closure literals still parse as
  expressions. `if`/`for`/`while`/`until`/`case` compounds work as pipeline
  stages and in `&&`/`||` chains (`if ...; fi | tr`, `done && echo`,
  `! { false; }`, nested conditions including compound/brace conditions).
  Flow control (`break`/`continue`/`return`) propagates through chained
  compound stages.
- **Bash-style shell functions:** `name() { ...; }`, `function name { ...; }`
  and `function name() { ...; }` with positional parameters, dynamically
  scoped `local NAME[=VALUE]` (including exported-local inheritance/restore),
  `return [N]` (including `return $?` and returns inside chains/loops),
  recursion, temporary prefix environment assignments, pipelines/background/
  subshell inheritance, `unset -f`, and `type -t`/`command -v` reporting
  `function`. The rsh `fn name(params)` language remains supported.
- **`[[ str =~ regex ]]`:** POSIX ERE via libc `regcomp`/`regexec` with
  `BASH_REMATCH` full match/groups/count/index expansion
  (`${BASH_REMATCH[0]}`, `${BASH_REMATCH[1]}`, `${#BASH_REMATCH[@]}`),
  quoted RHS treated literally, unquoted regex escapes preserved, failed
  matches clearing the list, and invalid regexes producing a clean
  `rsh: [[: regex: ...` diagnostic with status 2.
- **`rsh -n` / `--noexec` syntax checking:** validates `-c` code, script files
  and stdin without executing (status 2 on syntax errors, 127 on missing
  files); also accepted in combined flags (`-nc`). Help, quick reference and
  completions updated (new builtins, shell functions, keywords).
- **rsh-native startup files:** `/etc/rsh/rsh_profile|rsh_env|rsh_aliases|
  rsh_functions|rshrc` and `~/.rsh_profile` (login only), `~/.rsh_env`,
  `~/.rsh_aliases`, `~/.rsh_functions`, `~/.rshrc`, plus login-only
  `~/.rsh_logout`; legacy locations and `~/.config/rsh/rc.d/*.rsh` are still
  loaded. Bash aliases/functions are never read.
- **CI and testing:** `.github/workflows/ci.yml` runs fmt, clippy, debug and
  release tests, all compatibility matrices, the differential/malformed
  harness and an install smoke test on push/PR. `tests/compat/diffcheck.sh`
  compares rsh vs bash on a supported-subset corpus and checks malformed
  inputs; `tests/compat/fuzzcheck.sh` runs 500+ malformed and prefix-truncated
  inputs against a timeout. New matrices: `10_subshell.sh` (88 cases),
  `11_procsubst.sh` (33), `12_groups.sh` (61), `13_functions.sh` (77),
  `14_regex.sh` (45) — 952 compatibility cases total, all passing.
- **Fixes surfaced by the new features:** positional operands in
  `$(( $1 - 1 ))`; builtin redirects preserve status for `type`/`command`/
  `test`/etc. (`type -t missing >/dev/null` is still status 1); quoted RHS
  regex literal handling; ANSI-C `$'...'` skipping in parser/regex scanning;
  `[[ ... ]]` treated opaquely by splitters/matchers so regex parentheses and
  `]]` in quotes are safe; `>|` noclobber remains unsupported; function
  definitions, `local` and `return` removed from unsupported hints.

## 1.4.0 — 2026-12-31

- **`case ... esac`:** bash-style case statements with glob patterns,
  `pat|pat)` alternatives, `*)` defaults, nesting inside loops/ifs and other
  cases, trailing redirections, and optional final `;;`. Fallthrough
  operators (`;&`, `;;&`) report a clear unsupported error.
- **Parameter expansion operators:** `${v#pat}`, `${v##pat}`, `${v%pat}`,
  `${v%%pat}` prefix/suffix removal, `${v:offset}` / `${v:offset:length}`
  substring (with arithmetic offsets, negatives), and `${v/pat/rep}`,
  `${v//pat/rep}`, `${v/#pat/rep}`, `${v/%pat/rep}` replacement with glob
  patterns.
- **EXIT trap dispatch:** `trap 'cmd' EXIT` runs at exit of `-c`, scripts and
  stdin shells, preserving the original status unless the trap calls `exit`;
  `trap - EXIT` clears it; signal traps remain accepted no-ops.
- **Streaming `while read ... < file` loops** now work because compound
  commands support stdin redirection at the fd level.
- **Compatibility matrices preserved:** all 9 bash audit matrices (650+
  cases) live in `tests/compat/` with `run.sh` and a README; portability fixes
  for `$HOME`-dependent expectations.


- **Pipeline negation `!`:** `! command`, `! cmd1 | cmd2` and `if ! pgrep -f
  'x' >/dev/null; then ...; fi` now work natively and invert the pipeline's
  exit status (external commands, pipelines and builtins; `!true`/`!x`
  without a space remain the rsh logical-not expression). Command
  substitution results in assignments and redirection targets keep their
  newlines intact instead of being word-split.
- **Audit fixes (passes 4–8):** nested `${A:-${B:-default}}`
  and quoted defaults expand correctly; arithmetic supports nested
  `$((1 + $((2*3))))`, `${var}` operands and command substitution; `$!`
  expands to the last background PID and `wait PID` collects its status
  (finished jobs are no longer reaped before `wait` in non-interactive
  shells); a single `&` ends a statement so `cmd & p=$!` works; `break` and
  `continue` work as commands in `&&`/`||` chains inside POSIX loops; here
  strings (`<<<`) work in `if`/`while` conditions; `source`/`.` accepts
  positional arguments temporarily, returns 0 for empty files and preserves
  status; `test -t FD` checks a tty; `1>` and `0<` attached redirections work
  while fd>2 redirects (`3>file`, `>&3`) fail loudly; spawn-time
  "command not found"/"permission denied" diagnostics honor
  `2>/dev/null`, `2>file` and `2>&1`; `bash` `name() { ... }` functions get
  an actionable hint.
- **Audit fixes (passes 2–3):** shell double quotes now follow POSIX backslash
  rules (backslash only escapes `$`, `` ` ``, `"`, `\` and newline, so
  `grep "foo\|bar"` and Windows paths stay intact); `$(( $(cmd) + 1 ))`
  command substitutions work in arithmetic; `eval`/`source`/`.` and `shift`
  preserve exit status; builtin stderr honors `2>`, `2>>`, `2>&1` and combined
  redirects; `read` treats empty pipeline/redirection input as EOF instead of
  reading process stdin; `set -u` checks positional parameters and
  `${1:-default}`/`${10}` work; POSIX `for` loop variables and body assignments
  persist after the loop like bash; `:` no-op and `shift [N]` builtins added;
  `command env`/`command sort` with arguments/prefix env run the external
  binaries; `[[ ... ]]` operands are no longer globbed/word-split so
  `[[ $x == a* ]]` works with matching files present; expression pipelines can
  start with literals (`1..4 | map { ... }`).
- **Audit fixes:** `$((...))` gained `**` exponentiation and no longer
  confuses `<<` shifts with heredocs; ANSI-C `$'\xHH'` / `$'\NNN'` /
  `$'\uHHHH'` escapes decode correctly; prefix env assignments now propagate
  through builtins that spawn commands (`FOO=bar command ...`, `eval`,
  `source`); `[[ a < b ]]` comparisons no longer parse as redirections;
  empty captured external output no longer prints a blank line; compound
  commands accept trailing redirections (`for ...; done > out 2>&1`,
  `if ...; fi &> log`); nested quotes inside `"${VAR:-"default"}"` work and
  defaults strip shell quotes; script arguments are supported (`rsh script
  a b`, `$1`..`$9`, `${10}`, `$#`, `$@`, `$*`, `$0`, and `"$@"` expanding to
  one argument per positional); `type -t` / `type -p` and keyword reporting
  implemented; process substitution now reports a clear unsupported hint.

## 1.3.0 — 2026-12-30

AI-friendly shell compatibility release.

- **Command substitution and arithmetic:** `$(...)` and backticks now run
  natively (in-process output capture via a memory fd; external commands and
  builtins both captured, subshell-like isolation for `exit`/status); unquoted
  substitutions word-split while quoted ones stay one argument. `$((...))`
  evaluates integer arithmetic (variables, parentheses, C-like operators).
  Malformed forms are hard errors instead of being passed through as literal
  text.
- **Redirections:** descriptor duplication `2>&1`, `1>&2`, `>&2`, `N>&M`,
  combined `&>` / `&>>`, here-strings `<<< word` and heredocs `<<EOF`,
  `<<'EOF'`, `<<-EOF` (bodies delivered through an in-memory stdin fd, with
  variable/command expansion for unquoted delimiters). Redirections are applied
  left-to-right with correct pipe/file ordering.
- **Bash-style assignments and expansion:** `NAME=value cmd` prefix
  assignments for external commands and builtins (no shell leakage);
  `NAME=value` without spaces uses shell word expansion; `${NAME:-default}`,
  `${NAME:=default}`, `${NAME:+alt}`, `${NAME:?msg}`, `${#NAME}` and ANSI-C
  `$'...'` quoting. Unsupported parameter expansions fail with a hint.
- **POSIX builtins and options:** `set -e` / `-u` / `-o pipefail` (and `+`
  variants), `command -v/-V`, `type`, `eval`, `.` as `source`, `read`
  (`-r`, multiple variables, heredoc/pipe input), `trap` (accepted no-op), and
  `test` / `[` / `[[` with file, string, integer predicates, `!`/`&&`/`||`,
  parentheses and `[[ ]]` glob pattern matching. Non-interactive `errexit`
  and `nounset` abort with the right status; `pipefail` reports the last
  failing stage of external and value pipelines.
- **Bash compound syntax parsed into native AST:** `if ...; then ...; elif ...
  else ...; fi`, `for x in words; do ...; done`, `while ...; do ...; done`,
  `until ...; do ...; done`, including nesting, multiline headers/keywords and
  heredocs in conditions. Statement splitting understands bash blocks,
  heredocs and line continuations.
- **Literal `{}` and teaching errors:** bare `{}` is a normal argument, so
  `xargs -I{}` and `find -exec ... {} \;` work. `case`/`select`/`function`
  and common bash-only builtins report a hint to use the rsh equivalent or
  `bash -c '...'`.
- Tests: unit tests for `arith`, `test`, `posix` heredoc splitting, expansion
  capture; CLI integration tests covering every area above (23 tests total).

## 1.2.0 — 2026-12-26

- **Completion after command wrappers:** typing a command after `sudo` now
  shows the completion popup with matching external commands (e.g.
  `sudo pac…` → `pacman`). The same works through `doas`, `env`,
  `command`, `exec`, `nohup`, `nice`, `ionice`, `time`, `timeout`,
  `stdbuf`, `setsid`, `watch`, `xargs`, `pkexec`, `strace`, `run0`, and
  nested combinations such as `sudo -E env FOO=1 git checkout fe…`. Wrapper
  option values and the `timeout` duration are not treated as command
  positions, shell builtins/aliases/functions are not offered after
  external-only wrappers, and git branch completion follows resolved commands.
- **Login/interactive environment preservation:** when started as a login
  shell (`argv[0]` `-rsh`, `-l`/`--login`, `-lc`) or as any interactive shell,
  rsh runs the system bash's normal login + interactive profile startup once
  (detached helper with a 4 s timeout), captures the exported environment, and
  imports variables such as `PATH` and `JAVA_HOME` from `/etc/profile`,
  `~/.bash_profile` and `~/.bashrc` before loading rsh rc files. This keeps a
  desktop/GUI terminal (often a non-login shell) and TTY/SSH logins working
  after switching the default shell, without rsh having to parse bash syntax.
  If bash is missing, a profile exits/fails, or startup times out, rsh silently
  keeps the inherited environment and continues. A marker variable prevents
  nested rsh processes from running the helper again. Non-interactive `-c` and
  script runs do not run the helper and stay around 1 ms. Interactive first
  prompt latency is now ~21 ms (including the profile import).
- README updated with default/login-shell setup, environment-preservation
  behaviour and recovery instructions; unit, CLI and PTY tests added for
  wrapper completion and profile import (including failure fallback).

## 1.1.0 — 2026-12-25

- **Complete while typing:** a completion popup now appears automatically while
  you type a word, like the original prompt_toolkit reichsh. Commands, builtins,
  keywords, aliases, user functions, `PATH` executables, `$variables`, git
  subcommands/branches and paths are offered as relevant. The popup refreshes
  on each keystroke, dismisses at word boundaries (space, `|`, `;`, redirects,
  quotes), and hides itself without a "NO RECORDS FOUND" flash (or suppressing
  history hints) when there are no candidates.
- Popup keys: **Up/Down** choose a candidate; **Tab** accepts the highlighted
  candidate (or opens the popup when it is not already showing, with a second
  Tab accepting); **Enter** always submits the line (or inserts a continuation
  newline for incomplete input) instead of accepting a popup entry.
- README updated for the auto-popup behaviour; unit tests cover the trigger
  rules and PTY tests cover auto-popup display, Tab insertion and Enter/word
  boundary handling.

## 1.0.1 — 2026-12-25

- CLI accepts login-shell flags: `-l` / `--login` and combined short flags
  such as `-lc CODE`, `-il`, and `-ilc CODE`. This lets `rsh` be used directly
  as a login/default shell with terminals and tools that pass those flags.
  `--help` lists `-l, --login`.

## 1.0.0 — 2026-12-25

Complete native rewrite in Rust. `rsh` is now a single compiled binary; Python
and prompt_toolkit are no longer required. `reichsh` is the interactive front
end of the same binary (installed as an `rsh` symlink).

### Added

- Native language runtime: values (nil, bool, int, float, string, list, map,
  function/closure), lexical environments, `let`, assignment, `fn`, closures,
  `if`/`else if`/`else`, `for`, `while`, `return`, `break`, `continue`,
  operators, indexing/field access, interpolation (`{expr}`, `$NAME`, `${NAME}`,
  `$?`, `$$`) and an error-tolerant lexer/parser with shared completeness
  checking.
- Native command execution with **no bash in the command path**: PATH lookup,
  direct `fork`/`exec`, exit statuses (127 not found, 126 permission denied),
  real OS pipelines with close-on-exec pipes, `&&`/`||` chains, per-pipeline
  background `&`, and value/mixed pipelines where external stdout becomes a
  list of lines.
- Redirections `>`, `>>`, `<`, `2>`, `2>>` for external commands and builtins
  (including builtin stdout capture); tilde expansion and globbing of unquoted
  `*`, `?`, `[...]` with dotfile rules; `^cmd` to force an external binary.
- Builtins: `alias`, `bg`, `cd`, `disown`, `each`, `echo`, `env`, `exit`,
  `export`, `fg`, `first`, `help`, `jobs`, `json`, `last`, `len`, `map`, `open`,
  `print`, `prompt`, `pwd`, `quit`, `save`, `skip`, `sort`, `source`, `take`,
  `unalias`, `unset`, `wait`, `where`, plus expression functions `print`, `len`,
  `str`, `int`, `float`, `range`, `ls`, `cat`, `exists`, `env`, `read`, `join`,
  `split`, `trim`, `upper`, `lower`, `keys`, `values`, `type`, `first`, `last`,
  `take`, `skip`, `map`, `where`, `each`, `sort`, `json`, `open`, `save`.
- Interactive job control: process groups, `tcsetpgrp` handoff, terminal
  attribute save/restore, `Ctrl-C`, `Ctrl-Z`, `jobs`, `fg`, `bg`, `wait`,
  `disown`, and non-blocking job reaping before each prompt.
- reedline-based interactive editor: rsh syntax highlighting, history
  autosuggestions, Tab completion menu (builtins, keywords, aliases, user
  functions, PATH executables with directories, variables, git
  subcommands/branches, paths), `Ctrl-R` incremental history search, parser
  multiline validation, Alt+Enter newline, file-backed history, history
  exclusion for leading-space commands, Emacs keybindings, undo/redo,
  selections, bracketed paste and auto-pairs.
- powerlevel10k-style prompt engine: `rainbow`, `powerline`, `minimal` and
  `plain` themes; `nerd`/`unicode`/`ascii` glyph sets; 256-colour ANSI with
  `NO_COLOR`/`TERM=dumb` handling; left and right prompt; segments `status`,
  `exit`, `duration`, `user`, `host`, `path`, `git`, `time`, `battery`, `jobs`,
  `ssh`, `venv`; transient prompt, continuation and history-search indicators.
- Asynchronous prompt facts: git (`status --porcelain=v2 --branch --show-stash
  --no-optional-locks`, 2 s timeout) and battery run in a worker thread; the
  prompt paints immediately and is repainted in place through reedline's
  `RepaintSignal` when results arrive. The clock repaints once per minute while
  idle.
- `prompt` settings: `show`, `segments`, `rsegments`, `theme`, `glyphs`,
  `symbol`, `time`, `battery`, `duration`, `transient`, `instant`,
  `duration-min`, plus `user@host` shorthand.
- CLI: `rsh -c`, script files, stdin scripts, interactive REPL, `-i`,
  `--version`, `--help`, proper exit statuses; `-c` echoes a final non-nil
  expression value like the REPL.
- Packaging and documentation: `install.sh` (with `PREFIX`/`DESTDIR`),
  rewritten `PKGBUILD` (no Python dependency), README, AGENTS.md, VERSION,
  benchmark script, unit tests, CLI integration tests, PTY interactive tests,
  slow-git responsiveness test and ignored performance tests.

### Changed

- Command failures now print a diagnostic and set the status instead of
  aborting the whole script (shell semantics). Language errors still abort the
  current source.
- The final value of every command pipeline is printed when non-nil; top-level
  expression values echo in the REPL and in `-c` mode (scripts still do not
  echo a final expression value).
- In command position `true`/`false` run the commands so `$?`, `&&` and `||`
  behave like a shell; wrap in parentheses or use `print(...)` to echo a value.
- `sort` and `env` with command-line arguments invoke the external utilities;
  with no arguments (or a `sort` block) they remain the structured builtins.
  Use `^sort` / `^env` to always force the external binary.
- Aliases expand only in interactive shells. Scripts should use functions.
- No default aliases are predefined (`ls`→`rls` etc. removed).
- `~/.config/reichsh/config.toml` is no longer read; prompt configuration lives
  in `~/.rshrc` as `prompt ...` commands.
- Interactive prompts use the same rc file order as 0.2.x; legacy filenames
  remain fallbacks.
- The interactive history file is created (and, if needed, tightened) with
  `0600` permissions, because command history can contain secrets.

### Removed

- Python implementation (`rsh/`, `bin/rsh`, Python tests), prompt_toolkit
  dependency and the bash execution backend.
- v0 limitations that no longer apply: synchronous git lookup in the prompt,
  no job control, no `&&`/`||`/globbing/background support.

### Known limitations (1.0)

- No command substitution `$(...)`, subshells `( ... )`, process substitution
  or fd duplication `2>&1` syntax yet.
- `Ctrl-Z` is not supported for a captured external command inside a mixed
  pipeline (`cat | where { ... }`); direct external pipelines support it fully.
- No bash/POSIX syntax compatibility; run bash scripts with `bash`.
- Vi/Helix edit modes exist in reedline but are not yet selectable from rsh
  configuration.
- Linux is the supported platform for 1.0.

## 0.2.2 — 2026-12-13

- Canonical rc file is **`~/.rshrc`**, with system defaults in
  `/etc/rsh/rshrc` and drop-ins in `~/.config/rsh/rc.d/*.rsh`. Older names
  (`rc.rsh`, `reichrc.rsh`) still work as fallbacks.

## 0.2.1 — 2026-12-13

- Canonical rc file is **`reichrc.rsh`**: `/etc/rsh/reichrc.rsh`,
  `~/.config/rsh/reichrc.rsh`, `~/.reichrc.rsh`. `rc.rsh` and `~/.rshrc` keep
  working as legacy fallbacks.

## 0.2.0 — 2026-12-13

- rc system: `/etc/rsh/rc.rsh`, `~/.config/rsh/rc.rsh`, `~/.rshrc`,
  `~/.config/rsh/rc.d/*.rsh` (interactive shells only).
- Builtins: `alias`, `unalias`, `export`, `unset`, `source`, `prompt`.
- `prompt` supports segments, time/battery/duration toggles and a custom
  symbol; changes apply live.
- Alias values with spaces are parsed correctly (`alias gs='git status'`).
- Prompt styles use ANSI palette indexes so the prompt follows the terminal
  theme (including base16).

## 0.1.0 — 2026-12-13

- Extracted the ReichArch shell monolith into a modular package.
- rsh language v0: `let`, `fn`, `if`/`for`/`while`, lists/maps, closures,
  interpolation, structured and external pipelines, redirections, `;`.
- Builtins: print/echo, cd, pwd, env, len, first/last, take/skip, where, each,
  map, sort, json, open, save, help, plus expression helpers (ls/cat/range/…).
- `reichsh` interactive shell: prompt segments (status/user@host/path/git/
  duration), right prompt (clock/battery), syntax highlighting, history
  suggestions, completion menu, status toolbar.
- `install.sh`, `PKGBUILD`, unittest suite, smoke test.
