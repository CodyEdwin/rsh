# rsh

**rsh** is a fast, structured shell written in Rust. `rsh` is the language and
non-interactive runner; `reichsh` is the interactive front end (the same
binary, also installed as a `reichsh` symlink). It started as a rewrite of the
Python `rsh` 0.2.x shell: startup and typing are now measured in milliseconds,
external commands are executed natively, and there is no Python or bash in the
normal execution path.

```sh
rsh -c 'print("hello from rsh")'
rsh script.rsh
rsh                 # interactive reichsh
```

## Highlights

- **Structured language** — values (numbers, strings, lists, maps, closures),
  `let`, `fn`, `if`/`for`/`while`, closures, string interpolation, and pipelines
  over values as well as processes.
- **Bash/POSIX compatibility** — AI agents and shell scripts can use everyday
  bash idioms natively: `$(...)`, backticks, `$((...))`, `${NAME:-default}`,
  `2>&1` / `&>` / heredocs / here-strings, `VAR=val cmd`, `if ...; then ...
  fi`, `for ...; do ... done`, `while`/`until`, `[[ ... ]]`, `set -e`/
  `-u`/`-o pipefail`, `case ... esac`, `${v#pat}`/`${v%pat}`/`${v:off:len}`/
  `${v//pat/rep}` expansions, `trap ... EXIT`, `command -v`, `type`, `eval`,
  `.`/`source`, `read` and `while read ... < file`. rsh 1.5 added
  **fork-isolated subshells `( ... )`**, **brace groups `{ ...; }`**,
  **compound commands in pipelines and `&&`/`||` chains**, **bash-style shell
  functions** (`name() { ...; }`, `function name`, `local`, `return`,
  recursion), **process substitution `<( ... )`/`>( ... )`**, **`[[ str =~ regex ]]`**
  with `BASH_REMATCH`, and **`rsh -n`** syntax checking. rsh 1.6 adds
  **bash-compatible indexed and associative arrays** (`arr=(...)`, `arr+=(...)`,
  `arr[i]=value`, `unset 'arr[i]'`, `${arr[@]}`, `${#arr[@]}`, `${!arr[@]}`,
  `${arr[@]:off:len}`, `${arr[@]/pat/rep}`, `${arr[@]#pat}`, `${arr[@]%pat}`,
  `read -a`, `declare -a`/`-A`, `local -a`), **`PIPESTATUS`** for every pipeline
  shape, **introspection variables** (`LINENO` with accurate offsets in compound
  bodies and nested functions, `FUNCNAME`, `BASH_SOURCE`, `BASH_LINENO`, `$-`),
  **shell options** (`set -x`/`rsh -x` with `PS4`, `set -f`, `set -C` noclobber
  with `>|`, `set -o` reporting, combined short flags), and
  **`rsh --init-config`** (`--force`, `--print-paths`) to scaffold the
  startup files (`~/.rshrc`, `~/.rsh_env`, `~/.rsh_aliases`,
  `~/.rsh_functions`, `~/.rsh_profile`, `~/.rsh_logout`). Unsupported bash
  syntax still fails with an actionable hint instead of silently misbehaving.
- **Native execution** — external commands are resolved against `PATH` and
  spawned directly (`fork`/`exec`). Pure external pipelines are real OS
  pipelines with `O_CLOEXEC` pipes and process-group job control. Bash is not
  used to execute commands; it is only invoked explicitly, for `.sh` scripts,
  and by the login/interactive environment bridge that imports exported
  variables from existing bash/POSIX profile scripts.
- **ble.sh-class line editor** — built on [reedline](https://github.com/nushell/reedline):
  syntax highlighting, inline history autosuggestions, an auto-popup completion
  menu that appears as you type (commands, builtins, keywords, aliases,
  functions, variables, git branches, paths),
  `Ctrl-R` incremental history search, parser-driven multiline editing,
  undo/redo, selection, clipboard, bracketed paste, auto-pairs and persistent
  file-backed history (Emacs keybindings by default).
- **powerlevel10k-style prompt** — themed rainbow / powerline / minimal / plain
  prompts, left and right sides, Nerd Font / Unicode / ASCII fallbacks, status,
  duration, user@host, smart path, git branch and change counts, battery, clock,
  jobs, SSH and virtualenv segments. Slow data (git, battery) is computed in a
  background worker and repainted in place; it never blocks typing.
- **Interactive job control** — `Ctrl-C`, `Ctrl-Z`, `jobs`, `fg`, `bg`, `wait`,
  `disown`, background `&` (including `sleep 1 & wait` on one line), and
  terminal ownership via `tcsetpgrp`.
- **One small binary** — about 2.2 MB stripped, no runtime interpreter.

Measured on the development machine (release build, see [Benchmarks](#benchmarks)):

| Metric | Result |
| --- | --- |
| `rsh -c exit` startup | median 1.25 ms, p95 1.70 ms |
| Interactive first prompt (empty dir, includes profile-env import) | median 10.82 ms, p95 11.21 ms |
| Interactive first prompt with aliases/rc/powerline config | median 10.80 ms, p95 11.06 ms |
| Slow `git` shim (1.5 s): first prompt | under 0.9 s (prompt paints before git returns) |
| Slow `git` shim: typing a command while git is blocked | under 0.8 s; branch appears via live repaint |
| Release binary | 2.2 MB, stripped |

## Installation

### From source

Requirements: Linux (Arch Linux is the primary target), Rust stable with Cargo
(edition 2024; developed with Rust 1.101), a C toolchain for the `libc`/`nix`
crates.

```sh
cargo build --release
./target/release/rsh --version
```

Install system-wide (default `PREFIX=/usr/local`; `DESTDIR` is honored):

```sh
./install.sh                 # builds if needed, installs rsh + reichsh symlink
PREFIX=$HOME/.local ./install.sh
```

### Arch Linux

```sh
makepkg -si                  # uses PKGBUILD in this repository
```

The package installs `/usr/bin/rsh` and the `/usr/bin/reichsh` symlink. It has
no Python dependency.

### Using rsh as a login/default shell

rsh accepts login-shell invocation styles (`argv[0]` starting with `-`, or
`-l` / `--login` / `-lc CODE`). Install it system-wide, add the path to
`/etc/shells`, and point your user account at it:

```sh
sudo ./install.sh
grep -qx /usr/local/bin/rsh /etc/shells || echo /usr/local/bin/rsh | sudo tee -a /etc/shells
sudo usermod -s /usr/local/bin/rsh "$USER"
```

**Your existing environment is preserved.** Login shells and interactive
sessions import the exported environment produced by the system bash's normal
login + interactive startup (`/etc/profile`, `~/.bash_profile`, `~/.bashrc`),
so `PATH`, `JAVA_HOME`, toolchain locations and locale variables keep working
even though rsh does not parse bash syntax itself. The helper runs detached
from the terminal with a 4-second timeout; if bash is missing, a profile fails,
or it times out, rsh silently keeps the inherited environment and continues.
Non-interactive `rsh -c` and script runs do not run the helper and stay around
1 ms. Nested rsh processes in the same session skip the import via an internal
marker variable.

rsh has its own startup files rather than reading bash syntax:
`~/.rshrc` (main interactive rc), `~/.rsh_env` (exports), `~/.rsh_aliases`
(aliases), `~/.rsh_functions` (helper functions), `~/.rsh_profile` (login
shells) and `~/.rsh_logout` (login shells, on exit), with `/etc/rsh/`
equivalents. See [Startup files](#startup-files-rshs-own-bashrc-family) for
the complete order. Bash aliases and functions are not imported. A broken or
unreadable rsh startup file is reported but never prevents the shell from
starting.

Changing your user shell does not affect system boot scripts or root's shell.
If a login ever misbehaves, recovery is simple from any TTY/root console:

```sh
sudo usermod -s /bin/bash reich      # switch back to bash
```

Bash stays installed and listed in `/etc/shells`. rsh relies on only `libc`,
`libm` and `libgcc_s` at runtime.

## Quick tour

```rsh
# Values and interpolation
let name = "rsh"
print("hello {name}, 1 + 2 = {1 + 2}")

# Functions and closures
fn fact(n) { if n <= 1 { return 1 }; n * fact(n - 1) }
let double = { |x| x * 2 }
print(fact(6), double(21))

# Control flow
for x in range(1, 5) { if x % 2 == 0 { print("even: {x}") } }

# Structured pipelines over values
ls("/etc") | where { |f| "release" in f } | each { |f| print(f) }

# External commands, pipes and redirections
ls -la /etc | where { |l| "os-release" in l } | each { |l| print(l) }
echo "a b c" | tr " " "\n" | sort -r
echo data > out.txt; cat out.txt; echo more >> out.txt

# Bash-style constructs (native, no bash backend)
(cd /tmp; pwd) | tr a-z A-Z              # subshell: isolated state and cwd
{ echo one; echo two; } > out.txt        # brace group: current shell
for i in 1 2 3; do echo $i; done | wc -l # compound as a pipeline stage
greet() { local who="$1"; echo "hi $who"; return 0; }
greet rsh
diff <(printf "a\nb\n") <(printf "a\nc\n") || true
[[ abc123 =~ ^([a-z]+)([0-9]+)$ ]] && echo "${BASH_REMATCH[1]}/${BASH_REMATCH[2]}"

# Bash-style arrays, PIPESTATUS, introspection and options (rsh 1.6)
arr=(one "two three"); arr+=(four); arr[1]=TWO
echo "${#arr[@]} ${arr[1]} ${arr[@]} ${!arr[@]}"
declare -A map; map[k]=v; map["a b"]=w; echo "${map[k]} ${#map[@]}"
false | true; echo "${PIPESTATUS[@]} $?"
f() { echo "$LINENO ${FUNCNAME[0]} $BASH_SOURCE"; }; f
set -x; echo traced; set +x                # xtrace honoring PS4
set -C; echo hi > file; echo forced >| file # noclobber + override
rsh --init-config --print-paths            # list managed startup files

# Conditionals, background jobs and exit statuses
definitely_not_a_command || echo "fallback runs"
sleep 1 & wait; echo done
```

`rsh -n -c 'code'`, `rsh -n script.rsh` and `... | rsh -n` check syntax
without executing anything (status 2 on syntax errors). `rsh -x` traces from
the first statement, and `rsh --init-config` creates the `~/.rsh*` startup
files (`--force` overwrites, `--print-paths` prints them without writing).

Try `help` inside the shell for a compact reference.

## Language reference

### Values

`nil`, `true`, `false`, integers (`42`), floats (`1.5`), strings (`"..."` or
`'...'`), lists (`[1, 2, 3]`), maps (`{name: "rsh", ok: true}`) and functions /
closures.

- Double-quoted strings interpolate: `"hello {name}"`, `"sum = {a + b}"`,
  `"home = $HOME"`, `"${HOME}/bin"`; escapes `\n \t \r \\ \" \{ \$`.
- Single-quoted strings are literal: `'no {interp} $here'`.
- Lists and maps are immutable values; `+` concatenates lists, strings and
  numbers. Maps preserve insertion order for display.
- Indexing: `xs[0]`, `xs[-1]`, `"héllo"[1]`, `m["key"]`; field access
  `m.key` returns `nil` when missing. Out-of-range or missing keys are runtime
  errors for indexing.
- Operators: arithmetic `+ - * / % **`, comparison `== != < <= > >=`,
  membership `in`, ranges `a..b` (inclusive), logic `and`/`or`/`not`,
  `&&`/`||`/`!` in expressions, string/list repetition with `*`.

### Statements

```rsh
let x = 1            # bind in the current scope
x = x + 1            # assign (updates the nearest existing binding, or defines)
fn add(a, b) { a + b }
if cond { ... } else if other { ... } else { ... }
for item in iterable { ... }
while cond { ... }
return value
break
continue
```

`if`/`for`/`while`/function bodies create child scopes. `return` inside a
function or closure returns its value; `break`/`continue` work in loops.
Iterables are lists, strings (characters), maps (keys) and `nil` (nothing).

### Commands and pipelines

A statement that is not a keyword, assignment or expression is a command line:

- words, `'single'` and `"double"` quotes, ANSI-C `$'...'` quoting, backslash
  escapes, `$NAME`, `${NAME}`, `${NAME:-default}`, `${NAME:=default}`,
  `${NAME:+alt}`, `${NAME:?message}`, `${#NAME}`, `${NAME#pat}`,
  `${NAME##pat}`, `${NAME%pat}`, `${NAME%%pat}`, `${NAME:off[:len]}`,
  `${NAME/pat/rep}`, `${NAME//pat/rep}`, `$?` (last exit status), `$$` (pid),
  `$!` (last background pid), `{expr}` inside double quotes
- command substitution with `$(...)` and backticks (quoted stays one argument,
  unquoted splits on whitespace) and integer arithmetic `$((...))`
- tilde expansion (`~`, `~/dir`), globbing of unquoted `*`, `?`, `[...]`
  (dotfiles require an explicit leading dot; no match keeps the pattern)
- variables are **not** word-split; each shell word stays one argument.
  Double quotes follow POSIX backslash rules (backslash only escapes `$`,
  `` ` ``, `"`, `\` and newline; other backslashes are preserved, so
  `grep "a\|b"` and Windows paths work). Inside `[[ ... ]]` operands expand
  without word splitting or pathname globbing (`[[ $x == a* ]]` tests the
  glob pattern)
- redirections: `>` `>>` `<` `2>` `2>>`, descriptor duplication `2>&1`,
  `>&2`, `1>&2`, `N>&M`, combined `&>` / `&>>`, here-strings `<<< word` and
  heredocs `<<EOF`, `<<'EOF'`, `<<-EOF` (heredoc bodies are delivered via an
  in-memory fd; no temporary files)
- prefix environment assignments `NAME=value cmd` (also visible to builtins,
  never leaking into the shell)
- bash compound commands `if ...; then ...; elif ...; else ...; fi`,
  `for x in ...; do ...; done`, `while ...; do ...; done`, `until ...; do
  ...; done`, `case WORD in pat|pat) ...;; *) ...;; esac`, including nesting
  and multiline layouts (each is parsed into native rsh AST nodes, not run
  through bash). They can also be used directly as pipeline stages and in
  `&&`/`||` chains: `if ...; fi | tr a-z A-Z`, `for x in a b; do ...; done |
  wc -l`, `done && echo ok`, `if ...; fi || fallback`
- **subshells** `( list )`: forked with the OS copy-on-write image, so
  variables, environment, functions, options, traps, working directory and
  positional parameters are isolated; `exit` in a subshell never exits the
  parent; statuses propagate; nesting, redirections, heredocs, `! ( ... )`,
  background `( ... ) &`, pure-process pipelines, mixed value pipelines and
  command substitution all work. In command position, `(true)`/`(false)`/
  `(pwd)`/`(cd /tmp && pwd)`/`(ls)`/`(if ...; fi)` are subshells; pure rsh
  expression grouping such as `(x)`, `(1 + 2)`, `(false || true)`,
  `(ls("/"))` remains an expression (and `(name)` runs a shell function when
  one exists, otherwise reads the variable)
- **brace groups** `{ list; }`: require `;` or a newline before `}` (maps and
  closures such as `{a: 1}` / `{ |x| x * 2 }` stay rsh expressions). Standalone
  they run in the current shell (variable/cwd changes persist); in a pipeline
  or background they run in a forked child so parent state stays isolated. A
  missing separator reports an actionable error
- **bash-style shell functions**: `name() { list; }`, `function name { ...; }`
  and `function name() { ...; }`. Calls temporarily set positional parameters
  (`$1`, `$@`, `$#`), `local NAME[=VALUE]` creates dynamically scoped locals
  (nested calls see caller locals; non-local assignments update/create globals
  and exported locals are restored on return), `return [N]` returns a status
  (also inside loops/`if`/`&&` chains), recursion works, functions are
  inherited by subshells and visible to `type -t` (`function`), `command -v`
  and `unset -f`. The rsh `fn name(params) { ... }` language remains unchanged
- **process substitution** `<(cmd)` and `>(cmd)`: creates a pipe and forked
  child, exposes `/dev/fd/N` as a shell word or redirection target (`diff
  <(a) <(b)`, `cat < <(echo hi)`, `while read l; do ...; done < <(cmd)`,
  `tee >(wc -l > count)`, `echo hi > >(tr a-z A-Z)`), keeps the descriptor
  inheritable across `exec`, and closes it after the command/pipeline (with
  non-blocking child reaping)
- `[ ... ]`, `[[ ... ]]` and `test` expressions with file predicates,
  string/integer comparisons (including `[[ a < b ]]` with `!`, `&&`, `||`
  and parentheses; `[[ ]]` adds glob pattern matching for `==`/`!=` and POSIX
  ERE matching for `=~`). `[[ str =~ regex ]]` sets `BASH_REMATCH` to the full
  match plus capture groups indexed `0..N` (`${BASH_REMATCH[0]}`,
  `${BASH_REMATCH[1]}`, `${#BASH_REMATCH[@]}`, `${BASH_REMATCH[@]}`); a quoted
  regex RHS is matched literally, unquoted backslash escapes like `a\+b` work,
  failed matches clear the list, and invalid regexes print a clean `rsh: [[:
  regex: ...` diagnostic with status 2
- compound commands accept trailing redirections (`for x in ...; done > out
  2>&1`, `if ...; fi &> log`); scripts take positional arguments (`rsh
  script.rsh a b`) expanded as `$0`..`$9`, `${10}`, `$#`, `$@`, `$*`,
  `$!` (last background PID), with `"$@"` expanding to one argument per
  positional; `wait PID` collects a background job's exit status. `$((...))`
  understands positional operands such as `$(( $1 - 1 ))`
- `|` pipelines, `&&` / `||` chains, pipeline negation `! cmd` (including
  `if ! cmd; then ...`), `;` and newline separators, trailing `&` for
  background jobs (`cmd1 & cmd2` works; each `&` backgrounds its pipeline)
- `^cmd` forces the external binary even when a builtin has the same name
  (e.g. `^sort -r`)

Remaining limitations: less common parameter expansions such as `${!var}`
(including on array elements), heredocs attached directly to a compound
statement, and signal traps that must fire *while* a long-running foreground
builtin is still running (traps are delivered between statements and at the
end of a program). In `[[ $x == $pattern ]]` the right-hand
side is always treated as a glob pattern (quoting the pattern does not force a
literal comparison). Unsupported forms report an error or an actionable hint
suggesting `bash -c '...'` instead of being passed through literally.

### Arrays (indexed and associative)

rsh 1.6 implements bash-style arrays natively:

```rsh
arr=(one two three)              # indexed array literal
arr+=("four five")               # append (each word is one element)
arr[1]=TWO                       # index assignment (negative indices allowed)
arr[3]+=X                        # append to one element
declare -A map                   # associative array (declare -a for indexed)
map[key]=value; map["a b"]=w     # keys may contain spaces and quotes
local -a list=(a b)              # inside functions
```

Expansion:

- `${arr[i]}` (integer arithmetic index, negative counts from the end),
  `${arr[@]}` / `${arr[*]}` for all elements, `${!arr[@]}` / `${!arr[*]}`
  for indices or associative keys, `${#arr[@]}` for the element count,
  `${#arr[i]}` for one element's length
- slicing `${arr[@]:offset[:length]}` (negative offsets/lengths allowed)
- per-element substitution `${arr[@]/pat/rep}`, `${arr[@]//pat/rep}` and
  pattern removal `${arr[@]#pat}`, `${arr[@]##pat}`, `${arr[@]%pat}`,
  `${arr[@]%%pat}`
- default/alternate forms `${arr[@]:-x}`, `${arr[@]:+x}` treat "unset or zero
  elements" as the empty case
- `"${arr[@]}"` expands to one word per element (embedded spaces survive);
  an empty array expands to zero words; `"${arr[*]}"` joins with the first
  `IFS` character
- `for e in "${arr[@]}"` iterates elements, `for k in "${!map[@]}"` iterates
  associative keys

Array builtins: `read -a NAME` (split the line into an indexed array),
`unset 'arr[i]'` / `unset 'map[key]'` (clear one element, leaving a hole that
`${#arr[@]}` excludes), `declare -a`/`declare -A` (with or without
`NAME=(...)` initializers and `-g`/`-p`), `local -a`/`local -A`, and
`typeset`. Scalar variables are unchanged: `x=plain` still behaves as a
scalar, `${x[0]}` reads it, and `x+=(y)` converts it to an indexed array.
Declaring `-A` before use is preferred: a subscripted assignment on an
undeclared variable creates an indexed array, so `m[k]=v` sets `m[0]`.

### `PIPESTATUS`, `LINENO` and introspection

- `PIPESTATUS` is an array of the per-stage exit statuses of the most recent
  pipeline (`false | true` → `1 0`), for pure external, mixed/value, builtin,
  subshell, brace-group and function pipelines. `$?` still holds the pipeline
  status, and with `set -o pipefail` the last non-zero stage wins. `! pipeline`
  inverts `$?` while `PIPESTATUS` keeps the underlying stage statuses. Any
  subsequent command (including `echo`) resets it, as in bash.
- `LINENO` is the current source line, accurate at top level, inside
  `if`/`for`/`while`/`case`/brace/subshell bodies, inside here-doc users,
  inside functions and for nested function definitions; assignments anchor at
  the line the statement starts. Command substitution and `eval` inherit the
  line of the enclosing statement.
- `FUNCNAME`, `BASH_SOURCE` and `BASH_LINENO` are arrays ordered innermost
  first, like bash. In script mode (`$0` is a file) the outermost frame is
  `main`; in `-c`/stdin/interactive there is no `main` frame and the arrays
  are empty at top level (matching bash). `source` pushes a frame that records
  the file and caller line.
- `$-` reports the enabled single-letter options in bash's canonical order:
  `e`, `f`, `i`, `u`, `x`, `C`.

### Shell options

Run `set -o` to print the current state of `errexit`, `nounset`, `pipefail`,
`xtrace`, `noglob` and `noclobber` (`on`/`off`). Options can be set either
way — `set -f`/`set +f` or `set -o noglob`/`set +o noglob`:

- `set -e` / `set +e` — errexit (non-interactive)
- `set -u` / `set +u` — nounset (fatal unset expansion)
- `set -o pipefail` / `set +o pipefail` — last non-zero pipeline stage status
- `set -x` / `set +x` (and `rsh -x` / `rsh -xc CODE`) — xtrace: each command
  is echoed to stderr prefixed by `PS4` (default `+ `), which is expanded
  (so `PS4='[$LINENO] '` works); assignments, pipelines and external commands
  are traced
- `set -f` / `set +f` (or `-o noglob`) — disable pathname expansion; `*`, `?`
  and `[` stay literal (`echo *` prints `*`)
- `set -C` / `set +C` (or `-o noclobber`) — refuse to overwrite an existing
  regular file with `>` (status 1 and a diagnostic, the file is untouched);
  `>|` overrides noclobber for one redirection, `>>` is unaffected
- combined short flags work: `set -fCu`, `set -eu`, `rsh -xc 'code'`

`rsh --init-config` scaffolds the startup files: it creates any missing
`~/.rshrc`, `~/.rsh_env`, `~/.rsh_aliases`, `~/.rsh_functions`,
`~/.rsh_profile` and `~/.rsh_logout`, reporting `created:` for new files,
`exists:` for ones left alone, and `updated:` when `--force` overwrites them.
`--print-paths` prints the managed paths (one per line) and writes nothing.
`--init-config` cannot be combined with `-c`, a script argument, stdin or `-n`.

Pipelines are either **pure external** (real OS pipes, direct terminal I/O,
job control) or **value pipelines** when any stage is a builtin or rsh
expression. In a value pipeline an external command's stdout becomes a list of
lines, and the final value is printed when it is not `nil`; builtins such as
`echo` feed their output to the next stage. The final value of each command
pipeline is printed, whether or not more statements follow.

Builtin commands and expression functions can both be used as stages:

```rsh
ls("/etc") | where { |f| "os-release" in f } | each { |f| print(f) }
range(1, 4) | map { |x| x * 2 } | each { |x| print(x) }
```

`sort` and `env` are hybrid names: with no arguments (or a `sort` block) they
are the rsh builtins over pipeline values; with arguments they are the external
tools (`sort -r file`, `env VAR=1 cmd`). Use `^sort` / `^env` to always mean the
external utility.

### Builtins

Command builtins: `.`, `[`, `[[`, `alias`, `bg`, `cd`, `command`, `declare`,
`disown`, `each`, `echo`, `env`, `eval`, `exit`, `export`, `fg`, `first`,
`help`, `jobs`, `json`, `last`, `len`, `local`, `map`, `open`, `print`,
`prompt`, `pwd`, `quit`, `read`, `return`, `save`, `set`, `shift`, `skip`,
`sort`, `source`, `take`, `test`, `trap`, `type`, `typeset`, `unalias`,
`unset`, `wait`, `where`.

POSIX-style builtins and options:

- `set -e` / `set +e` (errexit, non-interactive), `set -u` / `set +u`
  (nounset, fatal unset expansion), `set -o pipefail` / `set +o pipefail`
  (last non-zero pipeline status), `set -x`/`set -f`/`set -C` and the other
  1.6 options (see [Shell options](#shell-options)); `set -- a b` sets
  positional parameters
- `command -v NAME` / `command -V NAME` and `type [-t|-p] NAME` report
  aliases, keywords, builtins, functions and external paths; `command NAME
  args...` runs bypassing functions and propagates prefix env assignments.
- `eval CODE`, `. FILE [ARGS...]` / `source FILE [ARGS...]`,
  `read [-r] [-a ARRAY] VAR...`, `shift [N]`, `test -t FD`, the `:` no-op
  builtin and
  `trap [-lpP] [[ACTION] SIG...]` for signal traps: `trap 'CMD' SIG` runs CMD
  between statements (and at the end of a program) when SIG arrives,
  `trap '' SIG` ignores the signal, `trap - SIG` resets it, `trap -p` prints
  definitions in bash's `trap -- 'CMD' SIGNAME` form and `trap -l` lists
  signals; signal specs accept numbers, bare names, `SIG`-prefixed names and
  `SIGRTMIN`/`SIGRTMAX` spellings; `break`/`continue` also work as commands
  (`[ cond ] && break`) inside POSIX loops
- `test`, `[` and `[[` for file, string and integer expressions, including
  `[[ str =~ regex ]]` with `BASH_REMATCH`
- `local [NAME[=VALUE]]...` inside shell functions, `return [N]`, and
  `unset [-v|-f] NAME` (`-f` removes a shell function)
- Shell functions (`name() { ...; }`) take precedence over builtins/external
  commands in command position; `^name` and `command name` force the external
  binary (or builtin for `command name`), while `command -v name` and `type -t
  name` report `function`.

Bash-style `NAME=value` assignments (no spaces around `=`) use shell word
expansion (e.g. `ID=arch`, `GREETING="hello $USER"`); `NAME = expr` with
spaces remains an rsh language assignment. Bare `{}` is passed through as a
literal word so `xargs -I{}` and `find -exec ... {} \;` work.

Expression builtins: `print`, `len`, `str`, `int`, `float`, `range`, `ls`,
`cat`, `exists`, `env`, `read`, `join`, `split`, `trim`, `upper`, `lower`,
`keys`, `values`, `type`, `first`, `last`, `take`, `skip`, `map`, `where`,
`each`, `sort`, `json`, `open`, `save`.

Examples:

```rsh
print(join(map([1, 2, 3], { |x| x * 10 }), ","))   # 10,20,30
print(join(sort(["bbb", "a", "cc"], { |s| len(s) }), " "))  # a cc bbb
let saved = json({name: "rsh", ok: true})
save("data.json", saved)
```

`source FILE` evaluates another rsh file in the current environment. `export`
updates the process environment for children; `unset` removes it. `alias` /
`unalias` affect interactive command expansion (scripts use functions or plain
commands). `exit [CODE]` and `quit` stop the shell with the given status (or the
last status).

### Startup files (rsh's own `.bashrc` family)

rsh uses native rsh scripts with its own names instead of bash's startup
files. Interactive shells source, in order (a missing file is skipped):

1. `/etc/rsh/rsh_profile` (login shells only)
2. `/etc/rsh/rsh_env` — environment exports
3. `/etc/rsh/rsh_aliases` — aliases
4. `/etc/rsh/rsh_functions` — helper functions
5. `/etc/rsh/rshrc` — system rc
6. `~/.rsh_profile` (login shells only) — login environment
7. `~/.rsh_env` — environment exports
8. `~/.rsh_aliases` — aliases
9. `~/.rsh_functions` — helper functions
10. `~/.rshrc` — main interactive rc
11. legacy names: `/etc/rsh/rc.rsh`, `~/.config/rsh/rc.rsh`,
    `/etc/rsh/reichrc.rsh`, `~/.config/rsh/reichrc.rsh`, `~/.reichrc.rsh`
12. `~/.config/rsh/rc.d/*.rsh` (sorted)

Login interactive shells also run `/etc/rsh/rsh_logout` and then
`~/.rsh_logout` when they exit. These files are ordinary rsh scripts, so
`~/.rsh_aliases`, `~/.rsh_env` and the rest can use any rsh syntax:

```rsh
# ~/.rsh_env
export EDITOR=vim
export PAGER=less

# ~/.rsh_aliases
alias gs='git status'
alias ll='ls -l'

# ~/.rsh_functions
mkcd() { cd "$1"; }
greet() { local who="${1:-world}"; echo "hello $who"; }

# ~/.rshrc
alias gs='git status --short'
export EDITOR=vim
prompt segments status user path git duration
prompt rsegments time battery
prompt theme powerline
prompt glyphs nerd
prompt symbol '❯'
prompt transient on
```

A login shell is started with `rsh -l`/`rsh --login`, `rsh -il`, or an
`argv[0]` beginning with `-` (as login(1) does). `.rsh_profile` and
`.rsh_logout` are only read for login interactive shells; `rsh -c`, scripts
and stdin never load rsh rc files. Environment variables from bash's own
login/profile files are still imported as described above, but bash aliases
and functions are never read — define those in the rsh files.

The old `~/.config/reichsh/config.toml` is no longer read; migrate its
`[prompt]` settings to `prompt ...` lines in `~/.rshrc`.

Run `rsh --init-config` once after installing to create any missing startup
file (`~/.rshrc`, `~/.rsh_env`, `~/.rsh_aliases`, `~/.rsh_functions`,
`~/.rsh_profile`, `~/.rsh_logout`) with a commented starting template; existing
files are left alone unless `--force` is passed, and `--print-paths` just
lists the paths rsh manages.

### Job control and statuses

Interactive external pipelines run in their own process group with the terminal
handed over (`tcsetpgrp`), and the shell restores terminal attributes and
ownership when a job exits or stops. `Ctrl-C` interrupts the foreground job
(status `128 + SIGINT` = `130`); `Ctrl-Z` stops it and records a job. `jobs`
marks the current (`+`) and previous (`-`) jobs, `fg [%N]` resumes in the
foreground, `bg [%N]` continues in the background, `wait [job...]` waits and
collects statuses, and `disown [-a|job]` forgets jobs without killing them.
`$?` / the prompt status segment show the last command's status.

In scripts and `-c` mode there is no separate foreground process group; Ctrl-C
from a terminal signals the whole process group, as in other shells. A failing
command inside a script prints a diagnostic and sets the status, then execution
continues with the next statement (use `&&`, `||` or `exit` for control flow).

## Interactive usage

- **Completion popup** — as you type a word, a menu of candidates appears
  automatically below the prompt (commands at command position; paths, git
  branches and variables where relevant). It refreshes as you keep typing,
  closes at a word boundary (space, `|`, `;`, redirect, …), and never flashes a
  message when there are no matches. **Up/Down** move the highlight; **Tab**
  accepts the highlighted candidate (if no popup is showing, Tab opens it and a
  second Tab accepts). **Enter** always runs the line (or continues multiline
  input) rather than accepting a popup entry. Candidates cover builtins,
  keywords, aliases, user functions, `PATH` executables (with their directory
  as description), `$variables`, git subcommands/branches, and
  files/directories. Directories get a trailing `/` and no space; hidden files
  require an explicit `.` prefix. Commands are also completed after wrappers
  such as `sudo`, `doas`, `env`, `command`, `exec`, `nohup`, `nice`, `timeout`,
  `stdbuf`, `setsid`, `watch`, `xargs`, `pkexec`, `strace` and `run0` (external
  executables only — builtins, aliases and functions are not offered there);
  wrapper option values and the `timeout` duration are not treated as command
  positions, and git branch completion works through wrappers too
  (`sudo git checkout fe…`).
- **Inline history hint** — typing the start of a previous command shows the
  rest in grey; `Ctrl-F` / `Alt-F` accepts the hint (or a word).
- **Ctrl-R** — incremental history search with a `(reverse-search: …)` prompt.
- **Multiline editing** — Enter on an incomplete construct (`{`, `(`, quote,
  dangling `|`/`&&`, `if x`, …) continues on the next line with a continuation
  indicator; the closing token submits. `Alt-Enter` inserts a newline explicitly.
- **History** is stored at `~/.local/share/reichsh/history` (override with
  `RSH_HISTORY_FILE`); commands starting with a space are not recorded.
- **Editing** uses Emacs bindings, undo/redo, selections, bracketed paste,
  auto-pairs and abbreviations. reedline also ships Vi and Helix modes; they are
  not yet wired to rc settings in rsh.
- `:q`, `exit`, `quit` or `Ctrl-D` on an empty line leave the shell. `Ctrl-C`
  at an empty prompt sets status `130` without exiting.

## Prompt guide

The prompt is configured live with the `prompt` builtin (settings apply from
the next prompt; rc files can use the same syntax):

| Setting | Values | Notes |
| --- | --- | --- |
| `prompt` / `prompt show` | — | print the full JSON configuration |
| `prompt segments ...` | see below | left prompt, in order; no args prints current |
| `prompt rsegments ...` | see below | right prompt, in order |
| `prompt theme ...` | `rainbow` (default), `powerline`, `minimal`, `plain` | rainbow = coloured text, powerline = coloured blocks with arrows |
| `prompt glyphs ...` | `nerd`, `unicode` (default), `ascii` | icon set / fallback |
| `prompt symbol TEXT` | any string | prompt indicator, default `»` |
| `prompt time on\|off` | toggle | clock segment |
| `prompt battery on\|off` | toggle | battery segment |
| `prompt duration on\|off` | toggle | command duration segment |
| `prompt transient on\|off` | toggle | collapse previous prompts to just the symbol after submitting |
| `prompt instant on\|off` | toggle | accepted for config compatibility; prompts are always painted immediately and async facts fill in, so the toggle is informational |
| `prompt duration-min SECS` | number ≥ 0 | threshold for showing duration (default 0.4 s) |

Segments: `status` (only non-zero, e.g. `✘ 130`), `exit` (always shows status),
`duration` (auto-appended after `duration-min` if not listed), `user`
(`user@host`, or just the user when `host` is listed separately), `host`,
`path` (home as `~`, deep paths as `…/last/three`), `git` (branch/`HEAD@short`,
ahead/behind, staged `+N`, unstaged `!N`, untracked `?N`, conflicts, stash),
`time`, `battery` (capacity and charging state, low-battery colour), `jobs`
(when background/stopped jobs exist), `ssh`, `venv` (basename of
`$VIRTUAL_ENV`), and `exit` (always shows the status); `cmd` is reserved.
`prompt segments user@host` is accepted as shorthand for `user host`.

Colours use 256-colour ANSI sequences and are disabled when `NO_COLOR` is set
or `TERM=dumb`. Rainbow and Minimal colour each segment's foreground; Powerline
uses background blocks with `\ue0b0`/`▶`/`>` arrows depending on the glyph set.
`plain` never emits colour.

Git status is read with a single `git status --porcelain=v2 --branch
--show-stash --no-optional-locks` call (with a 2-second timeout) on a worker
thread. The prompt paints immediately with the previous snapshot (or no git
segment for a new directory), and the editor is repainted in place when the
result arrives (`RepaintSignal`). Changing directory hides the old repository's
git info immediately; results for a directory you already left are discarded.
Battery is read from `/sys/class/power_supply`. The clock repaints once per
minute while idle. Rendering itself is pure and unit-tested with synthetic
facts, so git/battery can be absent (containers, servers, tests).

## Benchmarks

The benchmark harness builds the release binary and runs timing tests plus the
slow-git PTY test:

```sh
./scripts/bench.sh
```

It covers:

- `rsh -c exit` startup, 60 runs — median/p95 printed and budgeted (< 20 ms);
  about 1 ms because non-interactive modes skip profile import
- interactive first prompt in an empty directory, 7 runs — median ~11 ms,
  p95 ~11 ms (budget < 100 ms)
- interactive first prompt with a typical rc (aliases, export, powerline
  config) — median ~11 ms, p95 ~11 ms (budget < 120 ms)
- a `git` shim that sleeps 1.5 s: the prompt must appear in under 0.9 s, typed
  commands must execute in under 0.8 s, and the branch must appear through an
  in-place repaint within 6 s

These budgets are enforced by `tests/perf.rs` (`#[ignore]`, run by
`scripts/bench.sh`) and `tests/interactive.rs`. Exact times depend on the
machine; the numbers above are from the release build on the development
machine (4 cores, Arch Linux, Rust 1.101).

## Testing and quality

```sh
cargo test                    # unit + CLI integration + PTY integration
cargo test --release          # release-mode suites
cargo fmt --check
cargo clippy --all-targets -- -D warnings
tests/compat/run.sh           # 17 bash compatibility matrices (1223 cases)
bash tests/compat/diffcheck.sh  # rsh-vs-bash differential + malformed corpus
bash tests/compat/fuzzcheck.sh  # prefix-truncation malformed-input fuzz
./scripts/bench.sh            # ignored performance suites + slow-git test
```

GitHub Actions (`.github/workflows/ci.yml`) runs all of the above on every
push and pull request, plus an install smoke test (`PREFIX=/usr DESTDIR=...
./install.sh`).

- Unit tests cover the lexer, parser (including adversarial token soup), command
  line parser, evaluator, builtins, expansion/globbing, job table, highlighter,
  prompt rendering, git parser, battery parser, rc loading, login profile-env
  parser, completer (including command-wrapper contexts) and prompt worker.
- `tests/cli.rs` drives the real binary for `-c`, script/stdin modes, README
  examples, native external execution, real OS pipelines (`yes | head`, 20k-line
  pipes), redirections, globs, background jobs, statuses and error handling.
- `tests/interactive.rs` drives the binary on a pseudo-terminal: initial
  prompt, rc aliases/settings, startup-file loading (`.rsh_env`/`.rsh_aliases`/
  `.rsh_functions`/`.rsh_profile`/`.rsh_logout`), auto-popup completion and Tab
  insertion, history hints, `Ctrl-R` search, multiline editing, `Ctrl-C`,
  `Ctrl-Z` → `jobs` → `bg` → `fg`, background `&`/`wait`, subshell
  isolation/background/Ctrl-C, process substitution, shell functions, and the
  slow-git async prompt/repaint test. The PTY harness answers cursor-position
  queries like a real terminal.
- `tests/compat/` holds 17 bash-driven compatibility matrices (1223 cases total)
  covering the 1.0–1.4 audit corpora plus subshells, process substitution,
  brace groups/compound pipelines, shell functions, regex, arrays,
  `PIPESTATUS`/introspection and shell options. `diffcheck.sh` compares rsh
  against bash over a curated supported-subset corpus and runs malformed-input
  checks; `fuzzcheck.sh` runs 860+ malformed/prefix-truncated inputs with a
  timeout, failing on panics, aborts or hangs.

## Architecture

```
src/
├─ main.rs            thin entry point
├─ cli.rs             argument parsing, -c/script/stdin/interactive dispatch,
│                     -n syntax check, -x xtrace, --init-config
├─ rc.rs              rsh-native startup/logout file loading + --init-config
├─ shell.rs           Shell state: env, aliases/functions, locals, jobs, prompt
├─ lang/
│  ├─ ast.rs          AST for expressions, statements and command lines
│  ├─ lexer.rs        expression lexer with byte spans
│  ├─ parser.rs       statement/expression parser, splitting, completeness
│  ├─ posix.rs        heredocs and bash compound-command parsing
│  ├─ arith.rs        integer arithmetic for $((...))
│  ├─ test.rs         test / [ / [[ expression evaluator
│  ├─ regex.rs        POSIX ERE regcomp/regexec wrapper for [[ =~ ]]
│  ├─ cmdline.rs      shell-word/redirection/pipeline/&&/||/& parser
│  ├─ value.rs        values, functions, lexical environments
│  ├─ arrays.rs       indexed/associative arrays: storage, assign, unset
│  ├─ eval.rs         evaluator (control flow, closures, operators)
│  └─ builtins.rs     native expression functions + command builtins
├─ exec/
│  ├─ mod.rs          expansion, planning, native exec, pipelines, redirs
│  ├─ expand.rs       quotes, variables, substitutions, tilde, globs, blocks
│  ├─ subshell.rs     fork/child setup for subshells/process substitution
│  ├─ functions.rs    shell-function call frames, locals, return, env backup
│  ├─ capture.rs      fd-level stdout capture for $(...)
│  └─ jobs.rs         job table, waits, tcsetpgrp/termios, jobs/fg/bg/wait
├─ prompt/
│  ├─ config.rs       PromptConfig + `prompt` settings language
│  ├─ info.rs         git porcelain v2 + battery parsers (worker-side)
│  ├─ render.rs       pure segment/theme renderer + indicators
│  └─ worker.rs       async prompt worker, shared snapshot, repaint wakeup
└─ ui/
   ├─ mod.rs          reedline setup, keybindings, REPL loop
   ├─ prompt.rs       reedline Prompt implementation (normal/transient)
   ├─ highlight.rs    error-tolerant highlighter
   └─ completer.rs    native completion (commands, vars, git, paths)
```

The language/execution layers do not depend on reedline; `rsh -c` and scripts
never start the editor or prompt worker. The parser's completeness checker is
shared by the multiline validator. `cargo build --release` produces a single
binary; `reichsh` is a symlink.

## Migrating from rsh 0.2.x (Python)

What carries over:

- `~/.rshrc` and the rc search order, `alias`/`unalias`, `export`/`unset`,
  `source`, `prompt segments/symbol/time/battery/duration`
- language basics: `let`, `fn`, closures, `if`/`else if`/`else`, `for`,
  `while`, lists/maps, string interpolation, `where`/`each`/`map`/`sort`
  pipelines, `ls()`/`cat()`/`exists()`/`range()`/`join` etc.
- history file, command history search and hints

Intentional changes in 1.0:

- No Python or prompt_toolkit; one Rust binary.
- External commands no longer run through bash. The executor handles quotes,
  expansion, globs, redirection, pipes, `&&`/`||`, `&` and job control itself.
  Explicit `bash`/`sh` remains available.
- Command failures (not found 127, permission denied 126, builtin errors) print
  a diagnostic and set the status instead of aborting the whole script.
  Language errors (undefined variable, type errors) still abort the current
  source.
- The final value of every command pipeline is printed when non-nil; top-level
  expression values echo in the REPL and in `-c` mode (scripts still do not echo
  a final expression value). This makes `echo hi | tr ...; next` behave like a
  shell.
- In command position, `true` and `false` run the commands (status semantics);
  `(true)` and `(false)` are now bash-style subshells as well, so use
  `print(true)` / `(1 == 1)` to see the value. Bare top-level variables like
  `x` are commands; use `print(x)` or `(x)` to echo a value (a single-word
  `(name)` invokes a shell function when one is defined).
- `sort`/`env` with arguments invoke the external utilities; with no arguments
  (or a sort block) they use the structured builtins. `^sort`/`^env` force the
  external binary.
- Aliases expand only in interactive shells; use functions in scripts.
- Default aliases (`ls`→`rls`, …) are gone; no aliases are predefined because
  they shadow real commands when `rls` is absent.
- `~/.config/reichsh/config.toml` is no longer read; put `prompt ...` commands
  in `~/.rshrc`.
- As a login/interactive shell, rsh imports exported variables from your bash
  login/profile scripts so PATH/JAVA_HOME and similar settings survive the
  switch. Bash aliases/functions are not imported; add those to `~/.rshrc`.
  Bash scripts run with `bash` explicitly, and `ssh host 'complex bash code'`
  is interpreted by rsh (use `bash -c '…'` for bash-only syntax).
- Command substitution `$(...)`/backticks, `$((...))`, heredocs, here-strings,
  fd duplication `2>&1`, `VAR=val cmd`, common bash compound commands,
  (new in 1.5) subshells, brace groups, compound pipelines/chains, process
  substitution, shell functions with `local`/`return`, and `[[ =~ ]]` regex,
  and (new in 1.6) indexed/associative arrays, `PIPESTATUS`, `LINENO`/
  `FUNCNAME`/`BASH_SOURCE`/`BASH_LINENO`/`$-`, `set -x`/`-f`/`-C`, `>|` and
  `rsh --init-config`, and (new in 1.7) signal traps (`trap`/`trap -p`/
  `trap -l`), `case` fallthrough `;&`/`;;&`, `${v^}`/`${v^^}`/`${v,,}`,
  `${v@Q}`/`${v@U}`/`${v@L}`/`${v@u}`/`${v@E}`/`${v@A}`/`${v@P}`/`${v@a}`,
  scalar `+=` and pathname expansion of globs that come from an expansion are
  supported natively (see Arrays, `PIPESTATUS`, introspection, Shell options
  and Signal traps). A few rarer constructs (`${!var}`, `${v@K}`) remain
  unsupported; run them via `bash -c '…'`.
- `Ctrl-Z` is fully supported for direct external pipelines and jobs, but not
  for a captured external command inside a mixed pipeline (an external command
  feeding a builtin filter such as `cat | where { ... }`); use `Ctrl-C` there.
- Additional builtins and expression forms: `jobs`, `fg`, `bg`, `wait`,
  `disown`, `exit`/`quit`, `first`/`last`/`take`/`skip`/`map`/`where`/`each`/
  `sort`/`json`/`open`/`save` as expression functions, and the `prompt`
  theme/glyphs/rsegments/transient/instant settings.

Bash scripts are not interpreted by rsh; run them with `bash script.sh` or
`bash -c '…'`.

## Non-goals for 1.0

Full bash/POSIX syntax compatibility (the long tail of parameter
expansions such as `${!var}`, bash-only builtins, job-control extras, sourcing
`.bashrc` directly), Windows-native support, plugin/package
management, an in-process bash-completion bridge, and terminal multiplexing. Linux is the target; the POSIX-oriented code may be
portable to macOS later.

## License

MIT — see [LICENSE](LICENSE).
