# AGENTS — rsh

Binding instructions for any human or AI working on `rsh` / `reichsh`.

## Overview

`rsh` is the language; `reichsh` is the interactive front-end. It is vendored
into [ReichArch](https://github.com/CodyEdwin/ReichArch) and is the intended
default Shell tab.

## Rules

- **Modular by default.** `lang.py` must not import `prompt.py`/`repl.py`;
  UI concerns stay in `prompt.py`. New builtins go in `lang.py` (or a future
  `builtins.py`) with a short docstring comment.
- **No silent behaviour changes.** Update `CHANGELOG.md` for anything a user
  can notice, and `README.md` for syntax/flag changes.
- **Tests before release:** `python3 -m unittest discover -s tests` and
  `sh tests/smoke.sh` must pass.
- **Keep the installed layout working:** `bin/rsh` resolves the package from
  the repo and from `$prefix/lib`; `install.sh` and `PKGBUILD` must match.
- **Python 3 stdlib only** for the language; `prompt_toolkit` is required only
  for the interactive REPL (import lazily inside `repl.py`).

## Structure

- `rsh/lang.py` — lexer, parser, evaluator, builtins, pipelines, redirections.
- `rsh/prompt.py` — prompt segments, git/battery, highlighter, completion list.
- `rsh/repl.py` — prompt_toolkit session loop.
- `rsh/cli.py` — argument handling and modes.
- `bin/rsh` — launcher; `bin/reichsh` symlink at install time.
- `tests/` — unittest + smoke.

## History

- 0.1.0 — extracted from ReichArch's monolith into this package; `let`/`fn`/
  `if`/`for`/`while`, closures, interpolation, structured pipelines, prompt UI,
  highlighting, suggestions, completion, status toolbar.
- 0.2.2 — canonical rc is `~/.rshrc` (system `/etc/rsh/rshrc`, then
  `~/.config/rsh/rc.d/*.rsh`); older names remain legacy fallbacks.
- 0.2.0 — rc system (`/etc/rsh/rc.rsh`, `~/.config/rsh/rc.rsh`, `rc.d/*.rsh`),
  `alias`/`unalias`, `export`/`unset`, `source`, live `prompt` settings, ANSI
  palette prompt so themes recolor it.

## Roadmap

1. v1: own parser/executor (no bash backend), job control, `&&`/`||`, globbing.
   Also: project-local `.rshrc`, prompt themes/config in rsh itself.
2. Split `lang.py` into `lexer.py`, `parser.py`, `interp.py`, `builtins.py`.
3. ble.sh-class extras: region ops, selection menus, transient prompt, themes.
4. Make `reichsh` the default Shell tab in ReichArch and port `rls` aliases.

## Release

Bump `VERSION` in `rsh/lang.py`, add a CHANGELOG entry, tag `vX.Y.Z`, and sync
`app/src/main/assets/bootstrap/reichsh` in ReichArch.

## Language policy

- **JVM/Android code: Java only. Never Kotlin.**
