#!/usr/bin/env python3
"""reichsh — the ReichArch shell. Language: rsh.

rsh is a small, structured shell language:
  * every command returns values (strings, numbers, lists, maps), not just text
  * pipelines transform lists; blocks are closures: { |x| ... }
  * `let` binds, `fn` defines, `if`/`for`/`while` use braces
  * external commands are ordinary pipeline stages; `^cmd` forces external
  * double-quoted strings interpolate: "hello {name}" or "$name"

Run a script:   rsh file.rsh      rsh -c 'print("hi")'
Interactive:    reichsh
"""
import argparse
import glob
import json
import os
import re
import shlex
import socket
import subprocess
import sys
import time

VERSION = "0.2.2"
INTERACTIVE = False
ALIASES = {"ls": "rls", "ll": "rls -l", "la": "rls -la", "lt": "rls --tree"}
PROMPT = {}
try:
    HOSTNAME = open("/etc/hostname", encoding="utf-8").read().strip() or socket.gethostname()
except Exception:
    HOSTNAME = socket.gethostname()
HISTORY_FILE = os.path.expanduser("~/.local/share/reichsh/history")
CONFIG_FILE = os.path.expanduser("~/.config/reichsh/config.toml")


# ===========================================================================
# Language: lexer
# ===========================================================================
class RaError(Exception):
    pass


class Tok:
    __slots__ = ("kind", "val", "pos")

    def __init__(self, kind, val, pos):
        self.kind = kind
        self.val = val
        self.pos = pos

    def __repr__(self):
        return "Tok(%s,%r)" % (self.kind, self.val)


TOKEN_RE = re.compile(r"""
    (?P<space>[ \t\r]+)
  | (?P<nl>\n)
  | (?P<comment>\#[^\n]*)
  | (?P<number>\d+(?:\.\d+)?)
  | (?P<string>"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')
  | (?P<var>\$[A-Za-z_][A-Za-z0-9_]*)
  | (?P<ident>[A-Za-z_][A-Za-z0-9_]*)
  | (?P<op>\*\*|==|!=|<=|>=|\.\.|&&|\|\||[+\-*/%<>=!|])
  | (?P<punct>[\[\]{}(),.:;])
""", re.X | re.S)


def tokenize(src):
    out = []
    i = 0
    while i < len(src):
        m = TOKEN_RE.match(src, i)
        if not m:
            raise RaError("unexpected character %r" % src[i])
        kind = m.lastgroup
        val = m.group()
        if kind not in ("space", "comment", "nl"):
            out.append(Tok(kind, val, i))
        elif kind == "nl":
            out.append(Tok("nl", "\n", i))
        i = m.end()
    out.append(Tok("eof", "", len(src)))
    return out


# ===========================================================================
# Language: parser (expressions + keyword statements)
# ===========================================================================
PREC = {"or": 1, "and": 2, "in": 3, "==": 3, "!=": 3, "<": 3, "<=": 3,
        ">": 3, ">=": 3, "..": 4, "+": 5, "-": 5, "*": 6, "/": 6, "%": 6,
        "**": 7}


class Parser:
    def __init__(self, src):
        self.toks = tokenize(src)
        self.i = 0

    def peek(self, k=0):
        j = self.i + k
        return self.toks[j] if j < len(self.toks) else Tok("eof", "", -1)

    def next(self):
        t = self.peek()
        self.i += 1
        return t

    def accept(self, val):
        if self.peek().val == val:
            self.i += 1
            return True
        return False

    def expect(self, kind=None, val=None):
        t = self.next()
        if kind and t.kind != kind:
            raise RaError("expected %s, got %r" % (kind, t.val))
        if val is not None and t.val != val:
            raise RaError("expected %r, got %r" % (val, t.val))
        return t

    def skip_seps(self):
        while self.peek().kind == "nl" or self.peek().val == ";":
            self.i += 1

    def program(self):
        stmts = []
        self.skip_seps()
        while self.peek().kind != "eof":
            stmts.append(self.stmt())
            self.skip_seps()
        return stmts

    def body(self):
        self.expect(val="{")
        stmts = []
        self.skip_seps()
        while self.peek().val != "}":
            if self.peek().kind == "eof":
                raise RaError("unclosed block")
            stmts.append(self.stmt())
            self.skip_seps()
        self.expect(val="}")
        return stmts

    def stmt(self):
        t = self.peek()
        if t.kind == "ident":
            if t.val == "let":
                self.next()
                name = self.expect("ident").val
                self.expect(val="=")
                return ("let", name, self.expr())
            if t.val == "fn":
                self.next()
                name = self.expect("ident").val
                self.expect(val="(")
                params = []
                while not self.accept(")"):
                    params.append(self.expect("ident").val)
                    self.accept(",")
                return ("fn", name, params, self.body())
            if t.val == "if":
                self.next()
                cond = self.expr()
                then = self.body()
                other = None
                if self.peek().kind == "ident" and self.peek().val == "else":
                    self.next()
                    if self.peek().kind == "ident" and self.peek().val == "if":
                        other = [self.stmt()]
                    else:
                        other = self.body()
                return ("if", cond, then, other)
            if t.val == "for":
                self.next()
                name = self.expect("ident").val
                self.expect("ident")  # in
                seq = self.expr()
                return ("for", name, seq, self.body())
            if t.val == "while":
                self.next()
                cond = self.expr()
                return ("while", cond, self.body())
            if t.val == "return":
                self.next()
                if self.peek().kind in ("nl", "eof") or self.peek().val == "}":
                    return ("return", ("lit", None))
                return ("return", self.expr())
            # bare single-token assignment: x = expr
            if (self.peek(1).kind == "op" and self.peek(1).val == "="
                    and self.peek(2).kind != "op"):
                name = self.next().val
                self.next()
                return ("assign", name, self.expr())
        return ("expr", self.expr())

    def expr(self, min_prec=0):
        left = self.unary()
        while True:
            t = self.peek()
            op = None
            if t.kind == "op" and t.val in PREC:
                op = t.val
            elif t.kind == "ident" and t.val in PREC:
                op = t.val
            if op is None or PREC[op] < min_prec:
                break
            self.next()
            nxt = PREC[op] + (0 if op == "**" else 1)
            right = self.expr(nxt)
            left = ("binary", op, left, right)
        return left

    def unary(self):
        t = self.peek()
        if (t.kind == "op" and t.val in ("-", "!")) or (t.kind == "ident" and t.val == "not"):
            self.next()
            return ("unary", t.val, self.unary())
        return self.postfix(self.primary())

    def postfix(self, e):
        while True:
            if self.accept("("):
                args = []
                self.skip_seps()
                if not self.accept(")"):
                    while True:
                        args.append(self.expr())
                        self.skip_seps()
                        if self.accept(","):
                            self.skip_seps()
                            continue
                        break
                self.expect(val=")")
                e = ("call", e, args)
            elif self.accept("["):
                idx = self.expr()
                self.expect(val="]")
                e = ("index", e, idx)
            elif self.accept("."):
                e = ("field", e, self.expect("ident").val)
            else:
                break
        return e

    def primary(self):
        t = self.next()
        if t.kind == "number":
            return ("lit", float(t.val) if "." in t.val else int(t.val))
        if t.kind == "string":
            return ("str", t.val)
        if t.kind == "var":
            return ("var", t.val[1:])
        if t.kind == "ident":
            if t.val in ("true", "false", "nil"):
                return ("lit", {"true": True, "false": False, "nil": None}[t.val])
            return ("var", t.val)
        if t.val == "(":
            e = self.expr()
            self.expect(val=")")
            return e
        if t.val == "[":
            items = []
            self.skip_seps()
            if not self.accept("]"):
                while True:
                    items.append(self.expr())
                    self.skip_seps()
                    if self.accept(","):
                        self.skip_seps()
                        continue
                    break
            self.expect(val="]")
            return ("list", items)
        if t.val == "{":
            self.skip_seps()
            if self.peek().val == "|":
                self.next()
                params = []
                while self.peek().val != "|":
                    params.append(self.expect("ident").val)
                    self.accept(",")
                self.expect(val="|")
                stmts = []
                self.skip_seps()
                while self.peek().val != "}":
                    if self.peek().kind == "eof":
                        raise RaError("unclosed closure")
                    stmts.append(self.stmt())
                    self.skip_seps()
                self.expect(val="}")
                return ("closure", params, stmts)
            pairs = []
            while self.peek().val != "}":
                k = self.next()
                if k.kind not in ("ident", "string"):
                    raise RaError("bad map key")
                key = k.val[1:-1] if k.kind == "string" else k.val
                self.expect(val=":")
                pairs.append((key, self.expr()))
                if not self.accept(","):
                    break
            self.expect(val="}")
            return ("map", pairs)
        raise RaError("unexpected token %r" % t.val)


# ===========================================================================
# Language: values, environment, evaluation
# ===========================================================================
class RaFunction:
    def __init__(self, params, body, env):
        self.params = params
        self.body = body
        self.env = env


class ReturnSignal(Exception):
    def __init__(self, value):
        self.value = value


class Env:
    def __init__(self, parent=None):
        self.vars = {}
        self.parent = parent


    def let(self, name, value):
        self.vars[name] = value

    def get(self, name):
        e = self
        while e:
            if name in e.vars:
                return e.vars[name]
            e = e.parent
        if name in os.environ:
            return os.environ[name]
        raise RaError("undefined variable: %s" % name)

    def set(self, name, value):
        e = self
        while e:
            if name in e.vars:
                e.vars[name] = value
                return
            e = e.parent
        self.vars[name] = value


def make_global_env():
    """Expression-level functions available in blocks and scripts."""
    env = Env()
    env.let("print", lambda *a: print(" ".join(to_text(x) for x in a)) or None)
    env.let("len", lambda x: len(x))
    env.let("str", lambda x: to_text(x))
    env.let("int", lambda x: int(float(x)))
    env.let("float", lambda x: float(x))

    def _range(a, b=None):
        if b is None:
            return list(range(int(a)))
        return list(range(int(a), int(b) + 1))

    env.let("range", _range)
    env.let("ls", lambda path=".": sorted(os.listdir(os.path.expanduser(str(path)))))
    env.let("cat", lambda path: open(os.path.expanduser(str(path)),
                                     encoding="utf-8", errors="replace").read().splitlines())
    env.let("exists", lambda path: os.path.exists(os.path.expanduser(str(path))))
    env.let("env", lambda name: os.environ.get(str(name), ""))
    env.let("read", lambda prompt="": input(prompt))
    return env


def truthy(v):
    return bool(v) if v is not None else False


def to_text(v):
    if v is None:
        return ""
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, float):
        return ("%g" % v)
    if isinstance(v, list):
        return "\n".join(to_text(x) for x in v)
    if isinstance(v, dict):
        return json.dumps(v, ensure_ascii=False)
    return str(v)


def eval_expr(e, env):
    k = e[0]
    if k == "lit":
        return e[1]
    if k == "str":
        return interpolate(e[1], env)
    if k == "var":
        return env.get(e[1])
    if k == "list":
        return [eval_expr(x, env) for x in e[1]]
    if k == "map":
        return {k2: eval_expr(v, env) for k2, v in e[1]}
    if k == "closure":
        return RaFunction(e[1], e[2], env)
    if k == "unary":
        v = eval_expr(e[2], env)
        if e[1] in ("-",):
            return -v
        return not truthy(v)
    if k == "binary":
        op = e[1]
        if op == "and":
            return truthy(eval_expr(e[2], env)) and truthy(eval_expr(e[3], env))
        if op == "or":
            return truthy(eval_expr(e[2], env)) or truthy(eval_expr(e[3], env))
        a, b = eval_expr(e[2], env), eval_expr(e[3], env)
        if op == "==": return a == b
        if op == "!=": return a != b
        if op == "<": return a < b
        if op == "<=": return a <= b
        if op == ">": return a > b
        if op == ">=": return a >= b
        if op == "in": return a in b
        if op == "..": return list(range(int(a), int(b) + 1))
        if op == "+": return a + b
        if op == "-": return a - b
        if op == "*": return a * b
        if op == "/": return a / b
        if op == "%": return a % b
        if op == "**": return a ** b
        raise RaError("unknown operator %s" % op)
    if k == "index":
        return eval_expr(e[1], env)[eval_expr(e[2], env)]
    if k == "field":
        obj = eval_expr(e[1], env)
        if isinstance(obj, dict):
            return obj.get(e[2])
        return getattr(obj, e[2])
    if k == "call":
        fn = eval_expr(e[1], env)
        args = [eval_expr(a, env) for a in e[2]]
        return call_value(fn, args)
    raise RaError("bad expression")


def call_value(fn, args):
    if not isinstance(fn, RaFunction):
        if callable(fn):
            return fn(*args)
        raise RaError("not a function")
    env = Env(fn.env)
    for i, p in enumerate(fn.params):
        env.let(p, args[i] if i < len(args) else None)
    try:
        return exec_stmts(fn.body, env)
    except ReturnSignal as r:
        return r.value


def exec_stmts(stmts, env):
    result = None
    for s in stmts:
        result = exec_stmt(s, env)
    return result


def exec_stmt(s, env):
    k = s[0]
    if k == "let":
        env.let(s[1], eval_expr(s[2], env))
        return None
    if k == "assign":
        env.set(s[1], eval_expr(s[2], env))
        return None
    if k == "expr":
        return eval_expr(s[1], env)
    if k == "fn":
        env.let(s[1], RaFunction(s[2], s[3], env))
        return None
    if k == "return":
        raise ReturnSignal(eval_expr(s[1], env))
    if k == "if":
        if truthy(eval_expr(s[1], env)):
            return exec_stmts(s[2], Env(env))
        if s[3] is not None:
            return exec_stmts(s[3], Env(env))
        return None
    if k == "for":
        seq = eval_expr(s[2], env)
        if isinstance(seq, dict):
            seq = list(seq.keys())
        if isinstance(seq, (str, int)):
            seq = [seq]
        result = None
        for item in seq:
            child = Env(env)
            child.let(s[1], item)
            try:
                result = exec_stmts(s[3], child)
            except ReturnSignal:
                raise
        return result
    if k == "while":
        result = None
        guard = 0
        while truthy(eval_expr(s[1], env)):
            try:
                result = exec_stmts(s[2], Env(env))
            except ReturnSignal:
                raise
            guard += 1
            if guard > 1000000:
                raise RaError("while loop exceeded 1,000,000 iterations")
        return result
    raise RaError("bad statement")


# ===========================================================================
# Language: interpolation, command lines, builtins
# ===========================================================================
def interpolate(raw, env):
    if raw[:1] == "'":
        return raw[1:-1]
    body = raw[1:-1]
    out = []
    i = 0
    escapes = {"n": "\n", "t": "\t", "r": "\r", "\\": "\\", '"': '"', "{": "{"}
    while i < len(body):
        ch = body[i]
        if ch == "\\" and i + 1 < len(body):
            out.append(escapes.get(body[i + 1], body[i + 1]))
            i += 2
            continue
        if ch == "{":
            depth = 1
            j = i + 1
            while j < len(body) and depth:
                if body[j] == "{":
                    depth += 1
                elif body[j] == "}":
                    depth -= 1
                j += 1
            if depth:
                raise RaError("unclosed interpolation")
            src = body[i + 1:j - 1]
            out.append(to_text(eval_expr(Parser(src).expr(), env)))
            i = j
            continue
        if ch == "$":
            m = re.match(r"\$([A-Za-z_][A-Za-z0-9_]*)", body[i:])
            if m:
                out.append(to_text(env.get(m.group(1))))
                i += m.end()
                continue
        out.append(ch)
        i += 1
    return "".join(out)


def expand_arg(word, env):
    if len(word) >= 2 and word[0] == word[-1] and word[0] in "'\"":
        return interpolate(word, env), False
    m = re.fullmatch(r"\$([A-Za-z_][A-Za-z0-9_]*)", word)
    if m:
        return to_text(env.get(m.group(1))), False
    return word, False


def split_semicolons(s):
    parts, buf = [], []
    quote = None
    escape = False
    depth = 0
    for ch in s:
        if quote:
            buf.append(ch)
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == quote:
                quote = None
            continue
        if ch in "'\"":
            quote = ch
            buf.append(ch)
        elif ch in "{[(":
            depth += 1
            buf.append(ch)
        elif ch in "}])":
            depth = max(0, depth - 1)
            buf.append(ch)
        elif ch == ";" and depth == 0:
            parts.append("".join(buf))
            buf = []
        else:
            buf.append(ch)
    parts.append("".join(buf))
    return [p.strip() for p in parts if p.strip()]


def split_pipes(s):
    parts, buf = [], []
    quote = None
    escape = False
    depth = 0
    for ch in s:
        if quote:
            buf.append(ch)
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == quote:
                quote = None
            continue
        if ch in "'\"":
            quote = ch
            buf.append(ch)
        elif ch == "{":
            depth += 1
            buf.append(ch)
        elif ch == "}":
            depth = max(0, depth - 1)
            buf.append(ch)
        elif ch == "|" and depth == 0:
            parts.append("".join(buf))
            buf = []
        else:
            buf.append(ch)
    parts.append("".join(buf))
    return [p.strip() for p in parts]


def extract_blocks(seg):
    blocks, out = [], []
    i = 0
    quote = None
    while i < len(seg):
        ch = seg[i]
        if quote:
            out.append(ch)
            if ch == "\\" and quote == '"' and i + 1 < len(seg):
                out.append(seg[i + 1])
                i += 2
                continue
            if ch == quote:
                quote = None
            i += 1
            continue
        if ch in "'\"":
            quote = ch
            out.append(ch)
            i += 1
            continue
        if ch == "{":
            depth, j, q = 1, i + 1, None
            while j < len(seg) and depth:
                c = seg[j]
                if q:
                    if c == "\\" and q == '"':
                        j += 2
                        continue
                    if c == q:
                        q = None
                elif c in "'\"":
                    q = c
                elif c == "{":
                    depth += 1
                elif c == "}":
                    depth -= 1
                j += 1
            blocks.append(seg[i + 1:j - 1])
            out.append("@@BLOCK%d@@" % (len(blocks) - 1))
            i = j
            continue
        out.append(ch)
        i += 1
    return "".join(out), blocks


def make_block(content, env):
    try:
        e = Parser("{ " + content + " }").expr()
    except RaError as exc:
        raise RaError("bad block: %s" % exc)
    return eval_expr(e, env)


def bi_print(args, blocks, inp, env):
    if args:
        print(" ".join(str(a) for a in args))
    elif inp is not None:
        print(to_text(inp))
    return None


def bi_cd(args, blocks, inp, env):
    target = str(args[0]) if args else os.environ.get("HOME", "/")
    if target == "-":
        target = os.environ.get("OLDPWD", os.getcwd())
    target = os.path.expanduser(target)
    try:
        old = os.getcwd()
        os.chdir(target)
        os.environ["OLDPWD"] = old
    except OSError as exc:
        raise RaError("cd: %s" % exc)
    return None


def bi_pwd(args, blocks, inp, env):
    return os.getcwd()


def bi_env(args, blocks, inp, env):
    return dict(os.environ)


def bi_len(args, blocks, inp, env):
    v = args[0] if args else inp
    return len(v) if v is not None else 0


def bi_first(args, blocks, inp, env):
    v = args[0] if args else inp
    return v[0] if v else None


def bi_last(args, blocks, inp, env):
    v = args[0] if args else inp
    return v[-1] if v else None


def bi_take(args, blocks, inp, env):
    n = int(args[0]) if args else 10
    return list(inp or [])[:n]


def bi_skip(args, blocks, inp, env):
    n = int(args[0]) if args else 0
    return list(inp or [])[n:]


def bi_where(args, blocks, inp, env):
    if not blocks:
        raise RaError("where needs a block: where { |x| ... }")
    fn = make_block(blocks[0], env)
    return [x for x in (inp or []) if truthy(call_value(fn, [x]))]


def bi_each(args, blocks, inp, env):
    if not blocks:
        raise RaError("each needs a block: each { |x| ... }")
    fn = make_block(blocks[0], env)
    out = []
    for x in (inp or []):
        v = call_value(fn, [x])
        if v is not None:
            out.append(v)
    return out


def bi_map(args, blocks, inp, env):
    if not blocks:
        raise RaError("map needs a block: map { |x| ... }")
    fn = make_block(blocks[0], env)
    return [call_value(fn, [x]) for x in (inp or [])]


def bi_sort(args, blocks, inp, env):
    items = list(inp or [])
    if blocks:
        fn = make_block(blocks[0], env)
        return sorted(items, key=lambda x: call_value(fn, [x]))
    return sorted(items, key=lambda x: to_text(x))


def bi_json(args, blocks, inp, env):
    v = args[0] if args else inp
    return json.dumps(v, indent=2, ensure_ascii=False)


def bi_open(args, blocks, inp, env):
    if not args:
        raise RaError("open needs a path")
    with open(os.path.expanduser(str(args[0])), encoding="utf-8", errors="replace") as f:
        return f.read()


def bi_save(args, blocks, inp, env):
    if not args:
        raise RaError("save needs a path")
    data = args[1] if len(args) > 1 else inp
    with open(os.path.expanduser(str(args[0])), "w", encoding="utf-8") as f:
        f.write(to_text(data))
    return None


def bi_help(args, blocks, inp, env):
    print(HELP_TEXT)
    return None



def bi_alias(args, blocks, inp, env):
    """alias name='command' — define an interactive alias."""
    if not args:
        for k in sorted(ALIASES):
            print("alias %s='%s'" % (k, ALIASES[k]))
        return None
    for item in args:
        if "=" not in item:
            continue
        name, value = item.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
            value = value[1:-1]
        ALIASES[name.strip()] = value
    return None


def bi_unalias(args, blocks, inp, env):
    for name in args:
        ALIASES.pop(name, None)
    return None


def bi_export(args, blocks, inp, env):
    """export NAME=value — persist in the process environment."""
    for item in args:
        if "=" not in item:
            continue
        name, value = item.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
            value = value[1:-1]
        os.environ[name.strip()] = value
        env.let(name.strip(), value)
    return None


def bi_unset(args, blocks, inp, env):
    for name in args:
        os.environ.pop(name, None)
        env.vars.pop(name, None)
    return None


def bi_source(args, blocks, inp, env):
    """source FILE — evaluate another rsh file in the current environment."""
    for name in args:
        path = os.path.expanduser(name)
        try:
            with open(path, encoding="utf-8") as f:
                run_source(f.read(), env)
        except OSError as exc:
            raise RaError("source: %s" % exc)
    return None


def bi_prompt(args, blocks, inp, env):
    """prompt [show|segments ...|time on|off|battery on|off|duration on|off|symbol TEXT]"""
    if not args or args[0] == "show":
        print(json.dumps(PROMPT, indent=2))
        return None
    what = args[0]
    if what == "segments":
        if len(args) > 1:
            PROMPT["segments"] = list(args[1:])
        else:
            print(" ".join(PROMPT.get("segments", [])))
    elif what in ("time", "battery", "duration"):
        key = "show_" + what
        if len(args) > 1:
            PROMPT[key] = args[1].lower() not in ("0", "off", "false", "no")
        else:
            print("%s: %s" % (what, "on" if PROMPT.get(key, True) else "off"))
    elif what == "symbol":
        if len(args) > 1:
            PROMPT["symbol"] = " ".join(args[1:])
        else:
            print(PROMPT.get("symbol", "\u00bb"))
    else:
        raise RaError("prompt: unknown setting %r" % what)
    return None

BUILTINS = {
    "print": bi_print, "echo": bi_print, "cd": bi_cd, "pwd": bi_pwd,
    "env": bi_env, "len": bi_len, "first": bi_first, "last": bi_last,
    "take": bi_take, "skip": bi_skip, "where": bi_where, "each": bi_each,
    "map": bi_map, "sort": bi_sort, "json": bi_json, "open": bi_open,
    "save": bi_save, "help": bi_help, "alias": bi_alias, "unalias": bi_unalias,
    "export": bi_export, "unset": bi_unset, "source": bi_source,
    "prompt": bi_prompt,
}

HELP_TEXT = """rsh quick reference
  let x = 1 + 2                bind a value
  fn hi(name) { print("hi {name}") }
  if x > 1 { ... } else { ... }
  for f in ls("/etc") { print(f) }
  ls | where { |f| f == "etc" } | sort
  cat file | each { |line| print(line) }
  "interpolate {x} and $HOME"
  ^command   force external      > file / >> file / < file
Builtins: """ + ", ".join(sorted(BUILTINS))


def parse_segment(seg):
    seg, blocks = extract_blocks(seg)
    try:
        first = seg.strip().split(None, 1)[0] if seg.strip() else ""
        # alias/export values may contain spaces inside quotes; let shlex group
        # and unquote them. Other commands keep quotes for interpolation.
        words = shlex.split(seg, posix=(first in ("alias", "export")))
    except ValueError as exc:
        raise RaError("parse error: %s" % exc)
    redir = {}
    argv = []
    i = 0
    while i < len(words):
        w = words[i]
        if w in (">", ">>"):
            if i + 1 >= len(words):
                raise RaError("redirection needs a file")
            redir["out"] = (words[i + 1], w == ">>")
            i += 2
            continue
        if w == "2>":
            if i + 1 >= len(words):
                raise RaError("redirection needs a file")
            redir["err"] = words[i + 1]
            i += 2
            continue
        if w == "<":
            if i + 1 >= len(words):
                raise RaError("redirection needs a file")
            redir["in"] = words[i + 1]
            i += 2
            continue
        argv.append(w)
        i += 1
    return argv, blocks, redir


def run_external(argv, stdin_text, capture):
    env = dict(os.environ)
    try:
        if capture:
            r = subprocess.run(argv, input=stdin_text, text=True,
                               capture_output=True, cwd=os.getcwd(), env=env)
            if r.stderr:
                sys.stderr.write(r.stderr)
            globals()["LAST_STATUS"] = r.returncode
            return r.stdout.splitlines()
        r = subprocess.run(argv, cwd=os.getcwd(), env=env)
        globals()["LAST_STATUS"] = r.returncode
        return None
    except FileNotFoundError:
        globals()["LAST_STATUS"] = 127
        raise RaError("command not found: %s" % argv[0])
    except KeyboardInterrupt:
        globals()["LAST_STATUS"] = 130
        return None


def run_pipeline(line, env):
    segs = split_pipes(line)
    value = None
    last_redir = {}
    for idx, seg in enumerate(segs):
        if not seg:
            continue
        if idx == 0 and len(segs) > 1 and CALL_RE.match(seg):
            value = eval_expr(Parser(seg).expr(), env)
            continue
        argv, blocks, redir = parse_segment(seg)
        if INTERACTIVE and argv and argv[0] in ALIASES:
            argv = ALIASES[argv[0]].split() + argv[1:]
        if not argv:
            continue
        last_redir = redir
        if "in" in redir:
            with open(os.path.expanduser(redir["in"]), encoding="utf-8", errors="replace") as f:
                value = f.read().splitlines()
        name = argv[0]
        if name in BUILTINS:
            args = [expand_arg(a, env)[0] for a in argv[1:]
                    if not a.startswith("@@BLOCK")]
            bl = blocks
            value = BUILTINS[name](args, bl, value, env)
        else:
            if name.startswith("^"):
                argv[0] = name[1:]
            args = []
            for a in argv:
                if a.startswith("@@BLOCK"):
                    args.append(a)
                    continue
                args.append(expand_arg(a, env)[0])
            capture = value is not None or idx < len(segs) - 1
            stdin_text = to_text(value) + ("\n" if value is not None and not str(value).endswith("\n") else "")
            value = run_external(args, stdin_text if capture else None, capture)
    if "out" in last_redir and value is not None:
        path, append = last_redir["out"]
        with open(os.path.expanduser(path), "a" if append else "w", encoding="utf-8") as f:
            f.write(to_text(value) + "\n")
        return None
    return value


KEYWORDS = ("let", "fn", "if", "else", "for", "while", "return", "in",
            "true", "false", "nil", "and", "or", "not")
ASSIGN_RE = re.compile(r"^\s*([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(\S+)\s*$")
CALL_RE = re.compile(r"^\s*[A-Za-z_][A-Za-z0-9_]*\s*\(")


def balanced(src):
    depth = 0
    quote = None
    esc = False
    for ch in src:
        if quote:
            if esc:
                esc = False
            elif ch == "\\":
                esc = True
            elif ch == quote:
                quote = None
            continue
        if ch in "'\"":
            quote = ch
        elif ch in "{[(":
            depth += 1
        elif ch in "}])":
            depth -= 1
    return depth <= 0



# ---- rc system ---------------------------------------------------------
RC_LOADED = False


def load_rc(env):
    """Source the rsh rc files once, in bash-like order."""
    global RC_LOADED
    if RC_LOADED:
        return
    RC_LOADED = True
    home = os.path.expanduser("~")
    files = [
        "/etc/rsh/rshrc",
        os.path.join(home, ".rshrc"),
        # legacy names
        "/etc/rsh/rc.rsh",
        os.path.join(home, ".config/rsh/rc.rsh"),
        "/etc/rsh/reichrc.rsh",
        os.path.join(home, ".config/rsh/reichrc.rsh"),
        os.path.join(home, ".reichrc.rsh"),
    ]
    files += sorted(glob.glob(os.path.join(home, ".config/rsh/rc.d", "*.rsh")))
    for path in files:
        if not os.path.isfile(path):
            continue
        try:
            with open(path, encoding="utf-8") as f:
                run_source(f.read(), env)
        except (OSError, RaError) as exc:
            print("rsh: %s: %s" % (path, exc), file=sys.stderr)

def run_source(src, env):
    result = None
    lines = src.splitlines()
    i = 0
    while i < len(lines):
        raw = lines[i]
        stripped = raw.strip()
        i += 1
        if not stripped or stripped.startswith("#"):
            continue
        first = stripped.split(None, 1)[0]
        if first in KEYWORDS or first in ("let", "fn", "if", "for", "while"):
            block = [raw]
            while not balanced("\n".join(block)) and i < len(lines):
                block.append(lines[i])
                i += 1
            stmts = Parser("\n".join(block)).program()
            result = exec_stmts(stmts, env)
            continue
        if ASSIGN_RE.match(stripped):
            result = exec_stmts(Parser(stripped).program(), env)
            continue
        if len(split_pipes(stripped)) > 1:
            result = run_pipeline(stripped, env)
            continue
        parts = split_semicolons(stripped)
        if len(parts) > 1:
            for part in parts:
                if CALL_RE.match(part):
                    result = eval_expr(Parser(part).expr(), env)
                else:
                    result = run_pipeline(part, env)
            continue
        if CALL_RE.match(stripped):
            result = eval_expr(Parser(stripped).expr(), env)
            continue
        result = run_pipeline(stripped, env)
    return result


# ===========================================================================
# Interactive shell (prompt_toolkit)
# ===========================================================================
