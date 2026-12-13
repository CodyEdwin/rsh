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


if __name__ == "__main__":
    unittest.main()
