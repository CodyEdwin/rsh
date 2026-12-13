# Changelog — rsh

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
