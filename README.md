# rsh

The **rsh** language and `reichsh` — the ReichArch shell.

rsh is a small, structured shell language:

- values, not just text: numbers, strings, lists, maps, booleans
- `let`, `fn`, `if` / `for` / `while`, closures `{ |x| ... }`
- string interpolation: `"hello {name}"`
- pipelines over values: `ls("/etc") | where { |f| "os-release" in f }`
- external commands still work, with bash as the execution backend (v0)
- interactive `reichsh` built on prompt_toolkit: syntax highlighting, history
  suggestions, completion menu, status toolbar, and a custom prompt with
  status/user@host/path/git/duration plus a right prompt (clock, battery)

## Install

```sh
git clone https://github.com/CodyEdwin/rsh
cd rsh
sudo ./install.sh          # /usr/local
```

Arch Linux: `makepkg -si`.

Then:

```sh
rsh -c 'let x = 1 + 2; print("x={x}")'
rsh script.rsh
reichsh                    # interactive
```

## Examples

```rsh
let name = "reich"
print("hello {name}")

fn hi(who) { print("hi {who}") }
for f in ls("/etc") {
    if "release" in f { hi(f) }
}

ls("/etc") | where { |f| "os-release" in f } | each { |f| print(f) }

ls -la /etc | where { |l| "os-release" in l } | each { |l| print(l) }
```

Flags in external commands are passed through; `^cmd` forces the external
binary even if a same-named builtin exists.

## Configuration (rc files)

rsh reads, in order:

1. `/etc/rsh/rshrc`
2. `~/.rshrc`
3. `~/.config/rsh/rc.d/*.rsh` (sorted)

(`/etc/rsh/rc.rsh`, `~/.config/rsh/rc.rsh` and the short-lived
`reichrc.rsh` names are read as legacy fallbacks.)

They are normal rsh scripts:

```rsh
alias gs='git status'
alias ll='rls -l'
export EDITOR=vim
prompt segments status user path git
prompt battery off
prompt symbol 'λ'
```

`alias`/`unalias`, `export`/`unset`, `source FILE` and `prompt` are builtins.
Prompt changes apply live; rc files load only for interactive shells
(`rsh -c` and scripts stay clean).

## Architecture

```
bin/rsh          launcher (also works installed as /usr/bin/rsh)
rsh/lang.py      lexer, parser, evaluator, builtins, command execution
rsh/prompt.py    prompt segments, git/battery, highlighter, completion words
rsh/repl.py      prompt_toolkit REPL loop
rsh/cli.py       -c / script / interactive entry
tests/           unittest suite + smoke test
```

The language is deliberately split so the parser and evaluator can later be
replaced (v1: own executor + job control) without touching the prompt UI.

## Limitations (v0)

- External commands run through bash; shell-specific syntax inside rsh is not
  interpreted (`&&`, `||`, globbing are passed to the command if legal).
- No job control or process substitution yet.
- `rsh -c` does not echo the final value; use `print(...)`.

## License

MIT.
