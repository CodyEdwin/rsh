# Changelog — rsh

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
