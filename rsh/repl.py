"""Interactive replay loop on top of prompt_toolkit."""
import os
import sys
import time

from . import lang, prompt

def repl():
    try:
        from prompt_toolkit import PromptSession
        from prompt_toolkit.auto_suggest import AutoSuggestFromHistory
        from prompt_toolkit.completion import (PathCompleter, ThreadedCompleter,
                                               WordCompleter, merge_completers)
        from prompt_toolkit.history import FileHistory
    except ImportError:
        print("reichsh: python-prompt_toolkit is missing", file=sys.stderr)
        print("  sudo pacman -S python-prompt_toolkit", file=sys.stderr)
        return 2

    os.makedirs(os.path.dirname(lang.HISTORY_FILE), exist_ok=True)
    cfg = prompt.load_config()
    commands = prompt.collect_commands()
    completer = merge_completers([
        ThreadedCompleter(WordCompleter(list(commands), ignore_case=True,
                                        meta_dict=commands)),
        ThreadedCompleter(PathCompleter(expanduser=True)),
    ])
    session = PromptSession(
        message=lambda: prompt.build_prompt(cfg),
        rprompt=lambda: prompt.build_rprompt(cfg),
        bottom_toolbar=lambda: " rsh · Tab complete · Ctrl-R history · Ctrl-D exit ",
        lexer=prompt.RshLexer().lexer,
        completer=completer,
        auto_suggest=AutoSuggestFromHistory(),
        history=FileHistory(lang.HISTORY_FILE),
        style=prompt.make_style(),
        complete_while_typing=True,
    )

    lang.INTERACTIVE = True
    env = lang.make_global_env()
    lang.load_rc(env)
    cfg.update(lang.PROMPT)
    buffer = ""
    while True:
        try:
            line = session.prompt("... " if buffer else lambda: prompt.build_prompt(cfg))
        except EOFError:
            break
        except KeyboardInterrupt:
            buffer = ""
            continue
        buffer = (buffer + "\n" + line) if buffer else line
        if not balanced(buffer):
            continue
        if buffer.strip() in ("exit", "quit", ":q"):
            break
        start = time.monotonic()
        try:
            result = lang.run_source(buffer, env)
            if result is not None:
                print(lang.to_text(result))
        except lang.RaError as exc:
            print("rsh: %s" % exc, file=sys.stderr)
            lang.LAST_STATUS = 1
        except KeyboardInterrupt:
            print()
        except Exception as exc:
            print("rsh: %s: %s" % (type(exc).__name__, exc), file=sys.stderr)
            lang.LAST_STATUS = 1
        finally:
            lang.LAST_DURATION = time.monotonic() - start
            if lang.LAST_STATUS is None:
                lang.LAST_STATUS = 0
        buffer = ""
    return 0
