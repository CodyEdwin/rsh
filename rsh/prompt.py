"""Prompt UI: segments, git/battery, lexer, completions."""
import os
import re
import subprocess
import time

from . import lang

def load_config():
    cfg = {"segments": ["status", "user", "path", "git"],
           "show_time": True, "show_battery": True, "show_duration": True,
           "symbol": "»", "editing_mode": "emacs"}
    try:
        import tomllib
        with open(lang.CONFIG_FILE, "rb") as f:
            data = tomllib.load(f).get("prompt", {})
        cfg.update({k: v for k, v in data.items() if k in cfg or k == "segments"})
        cfg.update(lang.PROMPT)
    except Exception:
        pass
    return cfg


def git_info(cwd):
    key = os.getcwd()
    now = time.time()
    cached = globals().get("_git_cache", {})
    if key in cached and now - cached[key][0] < 1.5:
        return cached[key][1]
    info = None
    try:
        r = subprocess.run(["git", "-C", cwd, "status", "--porcelain=v1", "--branch"],
                           capture_output=True, text=True, timeout=1.5)
        if r.returncode == 0:
            lines = r.stdout.splitlines()
            branch = "?"
            dirty = 0
            for ln in lines:
                if ln.startswith("## "):
                    branch = ln[3:].split("...")[0].split(" ")[0]
                elif ln.strip():
                    dirty += 1
            info = (branch, dirty)
    except Exception:
        info = None
    cached[key] = (now, info)
    globals()["_git_cache"] = cached
    return info


def battery_info():
    try:
        base = "/sys/class/power_supply"
        for name in os.listdir(base):
            d = os.path.join(base, name)
            try:
                typ = open(os.path.join(d, "type")).read().strip()
                if typ != "Battery":
                    continue
                cap = int(open(os.path.join(d, "capacity")).read().strip())
                status = open(os.path.join(d, "status")).read().strip()
                return cap, status
            except Exception:
                continue
    except Exception:
        pass
    return None


def short_path(p):
    home = os.path.expanduser("~")
    if p == home:
        return "~"
    if p.startswith(home + "/"):
        p = "~" + p[len(home):]
    parts = p.split("/")
    if len(parts) > 4:
        p = "/".join(parts[:1] + ["…"] + parts[-2:])
    return p


def build_prompt(cfg):
    from prompt_toolkit.formatted_text import FormattedText
    cfg = dict(cfg); cfg.update(lang.PROMPT)
    parts = []
    st = lang.LAST_STATUS
    if "status" in cfg["segments"] and st not in (0, None):
        parts.append(("class:err", "✘ %d  " % st))
    if "user" in cfg["segments"]:
        parts.append(("class:user", os.environ.get("USER", "reich")))
        parts.append(("class:host", "@" + lang.HOSTNAME))
        parts.append(("class:sep", "  "))
    if "path" in cfg["segments"]:
        parts.append(("class:path", short_path(os.getcwd())))
        parts.append(("class:sep", "  "))
    if "git" in cfg["segments"]:
        gi = git_info(os.getcwd())
        if gi:
            branch, dirty = gi
            style = "class:git-dirty" if dirty else "class:git-clean"
            mark = "*" if dirty else ""
            parts.append((style, " %s%s" % (branch, mark)))
            parts.append(("class:sep", "  "))
    if cfg.get("show_duration") and lang.LAST_DURATION > 0.4:
        parts.append(("class:dur", "%.2fs  " % lang.LAST_DURATION))
    parts.append(("class:prompt", " " + cfg.get("symbol", "»") + " "))
    return FormattedText(parts)


def build_rprompt(cfg):
    from prompt_toolkit.formatted_text import FormattedText
    cfg = dict(cfg); cfg.update(lang.PROMPT)
    parts = []
    if cfg.get("show_time"):
        parts.append(("class:time", time.strftime("%H:%M")))
    if cfg.get("show_battery"):
        b = battery_info()
        if b:
            cap, status = b
            icon = "\uf240" if cap > 75 else "\uf241" if cap > 40 else "\uf242" if cap > 15 else "\uf244"
            style = "class:battery-low" if cap <= 15 else "class:battery"
            parts.append(("class:sep", "  "))
            parts.append((style, "%s %d%%" % (icon, cap)))
    return FormattedText(parts)


def make_style():
    from prompt_toolkit.styles import Style
    # ANSI palette indexes: the prompt follows the terminal theme, including
    # every base16 scheme selected in the ReichArch app.
    return Style.from_dict({
        "user": "bold ansibrightblue", "host": "ansibrightblack",
        "path": "bold ansigreen", "git-clean": "ansigreen",
        "git-dirty": "ansiyellow", "err": "bold ansired", "dur": "ansimagenta",
        "time": "ansibrightblack", "battery": "ansigreen",
        "battery-low": "bold ansired", "sep": "ansibrightblack",
        "prompt": "bold ansimagenta", "toolbar": "ansibrightblack",
        "bottom-toolbar": "noreverse ansibrightblack",
        "command": "bold ansiblue", "keyword": "bold ansimagenta",
        "string": "ansigreen", "number": "ansiyellow",
        "comment": "ansibrightblack", "var": "ansicyan", "op": "ansicyan",
    })


class RshLexer:
    """Minimal highlighter: keywords, strings, numbers, variables, comments."""

    def __init__(self):
        from prompt_toolkit.lexers import Lexer

        lexer_cls = Lexer

        class _Lexer(lexer_cls):
            def lex_document(self, document):
                def get_line(lineno):
                    text = document.lines[lineno]
                    return self.tokens(text)
                return get_line

            def tokens(self, text):
                out = []
                i = 0
                first = True
                while i < len(text):
                    ch = text[i]
                    if ch in " \t":
                        j = i
                        while j < len(text) and text[j] in " \t":
                            j += 1
                        out.append(("", text[i:j]))
                        i = j
                        continue
                    if ch == "#":
                        out.append(("class:comment", text[i:]))
                        break
                    m = re.match(r'''(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')''', text[i:])
                    if m:
                        out.append(("class:string", m.group()))
                        i += m.end()
                        first = False
                        continue
                    m = re.match(r"\d+(?:\.\d+)?", text[i:])
                    if m:
                        out.append(("class:number", m.group()))
                        i += m.end()
                        first = False
                        continue
                    m = re.match(r"\$[A-Za-z_][A-Za-z0-9_]*", text[i:])
                    if m:
                        out.append(("class:var", m.group()))
                        i += m.end()
                        first = False
                        continue
                    m = re.match(r"[A-Za-z_][A-Za-z0-9_]*", text[i:])
                    if m:
                        w = m.group()
                        if w in lang.KEYWORDS:
                            style = "class:keyword"
                        elif first:
                            style = "class:command"
                        else:
                            style = ""
                        out.append((style, w))
                        i += m.end()
                        first = False
                        continue
                    out.append(("class:op", ch))
                    i += 1
                return out

        self.lexer = _Lexer()


def collect_commands():
    names = {}
    for b in lang.BUILTINS:
        names[b] = "builtin"
    for kw in ("let", "fn", "if", "for", "while", "return"):
        names[kw] = "keyword"
    for d in os.environ.get("PATH", "").split(":"):
        try:
            for f in os.listdir(d):
                p = os.path.join(d, f)
                if f not in names and os.access(p, os.X_OK) and os.path.isfile(p):
                    names[f] = d
        except OSError:
            continue
    return names
