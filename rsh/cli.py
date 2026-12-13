"""Command line entry point: scripts, -c, and the REPL."""
import argparse
import os
import sys

from . import lang, repl

def main(argv):
    ap = argparse.ArgumentParser(prog=os.path.basename(argv[0]),
                                 description="ReichArch shell / rsh language")
    ap.add_argument("-c", "--command", help="evaluate a string")
    ap.add_argument("--version", action="store_true")
    ap.add_argument("script", nargs="?")
    a = ap.parse_args(argv[1:])
    if a.version:
        print("reichsh %s (rsh)" % lang.VERSION)
        return 0
    if a.command is not None:
        env = lang.make_global_env()
        try:
            lang.run_source(a.command, env)
            return 0
        except lang.RaError as exc:
            print("rsh: %s" % exc, file=sys.stderr)
            return 1
    if a.script:
        env = lang.make_global_env()
        try:
            with open(a.script, encoding="utf-8") as f:
                lang.run_source(f.read(), env)
            return 0
        except OSError as exc:
            print("rsh: %s" % exc, file=sys.stderr)
            return 1
        except lang.RaError as exc:
            print("rsh: %s" % exc, file=sys.stderr)
            return 1
    return repl.repl()


if __name__ == "__main__":
    sys.exit(main(sys.argv))
