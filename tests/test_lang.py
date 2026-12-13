import contextlib
import io
import unittest

from rsh import lang


class LanguageTests(unittest.TestCase):
    def run_code(self, code):
        env = lang.make_global_env()
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            lang.run_source(code, env)
        return out.getvalue()

    def test_let_and_interpolation(self):
        self.assertEqual(self.run_code('let x = 1 + 2\nprint("x={x}")'), "x=3\n")

    def test_function(self):
        out = self.run_code('fn hi(n) { print("hi {n}") }\nhi("rsh")')
        self.assertEqual(out, "hi rsh\n")

    def test_for_if(self):
        out = self.run_code('for x in [1, 2, 3] { if x > 1 { print(x) } }')
        self.assertEqual(out, "2\n3\n")

    def test_builtin_pipeline(self):
        out = self.run_code(
            'ls("/etc") | where { |f| "os-release" in f } | each { |f| print(f) }')
        self.assertIn("os-release", out)
        self.assertNotIn("passwd", out)

    def test_semicolons(self):
        self.assertEqual(self.run_code('print("a"); print("b")'), "a\nb\n")

    def test_quoted_semicolon(self):
        self.assertEqual(self.run_code('echo "a;b"'), "a;b\n")

    def test_rc_files(self):
        import os
        import tempfile
        old_home = os.environ.get("HOME")
        old_aliases = dict(lang.ALIASES)
        old_prompt = dict(lang.PROMPT)
        old_rc = lang.RC_LOADED
        try:
            with tempfile.TemporaryDirectory() as d:
                os.makedirs(os.path.join(d, ".config/rsh/rc.d"))
                with open(os.path.join(d, ".config/rsh/reichrc.rsh"), "w") as f:
                    f.write("alias gs='git status'\n")
                    f.write("export RSH_TEST=ok\n")
                    f.write("prompt symbol '>>'\n")
                with open(os.path.join(d, ".config/rsh/rc.d/10-more.rsh"), "w") as f:
                    f.write("alias gd='git diff'\n")
                os.environ["HOME"] = d
                lang.RC_LOADED = False
                env = lang.make_global_env()
                lang.load_rc(env)
                self.assertEqual(lang.ALIASES.get("gs"), "git status")
                self.assertEqual(lang.ALIASES.get("gd"), "git diff")
                self.assertEqual(os.environ.get("RSH_TEST"), "ok")
                self.assertEqual(lang.PROMPT.get("symbol"), ">>")
        finally:
            if old_home is None:
                os.environ.pop("HOME", None)
            else:
                os.environ["HOME"] = old_home
            lang.ALIASES.clear(); lang.ALIASES.update(old_aliases)
            lang.PROMPT.clear(); lang.PROMPT.update(old_prompt)
            lang.RC_LOADED = old_rc


if __name__ == "__main__":
    unittest.main()
