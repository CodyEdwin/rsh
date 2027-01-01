#!/usr/bin/env bash
root=$(cd "$(dirname "$0")/../.." && pwd); cd "$root" || exit 1
R=${RSH:-$root/target/debug/rsh}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
pass=0; fail=0
check() {
  local name="$1" code="$2" exp_out="$3" exp_rc="$4" exp_err="${5:-}"
  local out rc err
  out=$(cd "$WORK" && "$R" -c "$code" </dev/null 2>"$WORK/.err"); rc=$?
  err=$(cat "$WORK/.err")
  if [ "$out" != "$exp_out" ] || [ "$rc" != "$exp_rc" ] || { [ -n "$exp_err" ] && [[ "$err" != *"$exp_err"* ]]; }; then
    fail=$((fail+1))
    printf 'FAIL %-38s rc=%s(want %s) out=[%s](want [%s]) err=[%s]\n' "$name" "$rc" "$exp_rc" "$out" "$exp_out" "$err"
  else
    pass=$((pass+1))
  fi
}
# --- control flow ---
check if-deep 'x=2; if [ $x -gt 3 ]; then echo a; else if [ $x -eq 2 ]; then echo b; else echo c; fi; fi' 'b' 0
check if-cmdsub-arith 'if [ "$((2+2))" = 4 ]; then echo y; fi' 'y' 0
check if-empty-body-status 'if true; then :; fi; echo $?' '0' 0
check if-elif-chain 'x=3; if [ $x -eq 1 ]; then echo 1; elif [ $x -eq 2 ]; then echo 2; elif [ $x -eq 3 ]; then echo 3; else echo other; fi' '3' 0
check if-elif-true 'if false; then echo a; elif true; then echo b; else echo c; fi' 'b' 0
check if-else-status 'if false; then :; else false; fi; echo $?' '1' 0
check for-newline-split 'for x in $(printf "a\\nb\\n"); do echo "[$x]"; done' $'[a]\n[b]' 0
check for-quoted-newline 'x="a
b"; for y in "$x"; do printf "[%s]" "$y"; done' $'[a\nb]' 0
check for-body-changes-var 'for i in 1 2 3; do i=$((i*10)); echo $i; done' $'10\n20\n30' 0
check while-changes-var 'i=0; while [ $i -lt 3 ]; do i=$((i+2)); done; echo $i' '4' 0
check while-body-status 'i=0; while [ $i -lt 2 ]; do i=$((i+1)); false; done; echo $?' '1' 0
check until-body-status 'i=0; until [ $i -ge 1 ]; do i=$((i+1)); false; done; echo $?' '1' 0
check until-immediate 'until true; do echo no; done; echo $?' '0' 0
check while-break-status 'while true; do break; done; echo $?' '0' 0
check for-break-status 'for x in 1 2; do break; done; echo $?' '0' 0
check continue-in-while 'i=0; while [ $i -lt 3 ]; do i=$((i+1)); [ $i = 2 ] && continue; echo $i; done' $'1\n3' 0
check nested-continue 'for x in 1 2; do for y in a b; do [ $y = a ] && continue; echo $x$y; done; done' $'1b\n2b' 0
check if-cond-neg-pipe 'if ! sh -c "exit 0"; then echo bad; else echo ok; fi' 'ok' 0
check if-cond-and-or 'if true && false || true; then echo y; fi' 'y' 0
check if-cond-neg-bracket 'if ! [ -f /nope ]; then echo y; fi' 'y' 0
check if-test-cmdsub 'if [ -n "$(echo x)" ]; then echo y; fi' 'y' 0
check multiline-elif $'x=2\nif [ $x = 1 ]\nthen\n  echo one\nelif [ $x = 2 ]\nthen\n  echo two\nelse\n  echo other\nfi' 'two' 0
check heredoc-read 'read x <<EOF
hello
EOF
echo "[$x]"' '[hello]' 0
check heredoc-in-until $'i=0; until [ $i -ge 2 ]; do cat <<EOF\nn=$i\nEOF\ni=$((i+1)); done' $'n=0\nn=1' 0
check heredoc-neg-cond $'if ! cat <<EOF | grep -q z\nabc\nEOF\nthen echo no-z; fi' 'no-z' 0
check heredoc-in-cmdsub-loop $'for x in a b; do y=$(cat <<EOF\nsub=$x\nEOF\n); echo "$y"; done' $'sub=a\nsub=b' 0
check herestring-in-if 'if grep -q b <<< "abc"; then echo y; fi' 'y' 0
# --- compound redirections ---
check while-redir 'i=0; while [ $i -lt 3 ]; do echo $i; i=$((i+1)); done > f; cat f' $'0\n1\n2' 0
check until-redir 'i=0; until [ $i -ge 2 ]; do echo $i; i=$((i+1)); done > f; cat f' $'0\n1' 0
check if-redir-stderr 'if true; then sh -c "echo e >&2"; fi 2> e; cat e' 'e' 0
check if-redir-dup 'if true; then sh -c "echo o; echo e >&2"; fi > f 2>&1; grep -c . f' '2' 0
check nested-compound-redir 'for x in 1 2; do echo a; if true; then echo b > inner; fi; echo c; done > outer; echo "outer=$(cat outer) inner=$(cat inner)"' $'outer=a\nc\na\nc inner=b' 0
check loop-compound-truncate 'for i in 1 2; do if true; then echo $i; fi > f; cat f; done' $'1\n2' 0
check compound-redir-cmdsub 'for x in a; do echo hi; done > $(echo f); cat f' 'hi' 0
check compound-redir-placeholder 'rm -f fa; i=0; while [ $i -lt 2 ]; do echo $i; i=$((i+1)); done >> fa; i=0; while [ $i -lt 2 ]; do echo $i; i=$((i+1)); done >> fa; wc -l < fa' '4' 0
# --- scoping ---
check loop-prefix-no-leak 'for x in 1; do FOO=bar sh -c "echo \$FOO"; done; echo "[$FOO]"' $'bar\n[]' 0
check loop-set-positional 'set -- a; for x in 1; do set -- b c; done; echo "$# $@"' '2 b c' 0
check loop-shift 'set -- a b c; for x in 1; do shift; done; echo "$@"' 'b c' 0
check if-sets-var 'if false; then x=no; else x=yes; fi; echo $x' 'yes' 0
check nested-same-var 'for i in 1 2; do for i in a b; do :; done; echo $i; done' $'b\nb' 0
check while-cond-assign 'x=3; while [ $x -gt 0 ]; do x=$((x-1)); done; echo $x' '0' 0
# bash: the export attribute survives the assignment, so the child sees the
# updated value (rsh 1.6.0 and earlier kept the stale exported copy -> 1).
check compound-local-env 'export A=1; if true; then A=2; fi; sh -c "echo \$A"' '2' 0
# --- rsh language interop ---
check lang-mixed 'let x = 2; if [ $x -eq 2 ]; then print("shell"); fi; print("lang")' $'shell\nlang' 0
check lang-fn-in-cmdsub 'fn double(n) { n * 2 }; x=$(print(double(21))); echo $x' '42' 0
check lang-pipe-cmdsub 'echo $(range(1, 3) | map { |x| x * 2 } | each { |x| print(x) })' '2 4 6' 0
check lang-expr-arith 'let a = 3; echo $((a + 1))' '4' 0
check lang-fn-return-status 'fn f() { print("x") }; f()' 'x' 0
check lang-if-else-rsh 'let x = 1; if x == 1 { print("one") } else { print("other") }' 'one' 0
check lang-assign-spaced 'x = 5; print(x + 1)' '6' 0
check lang-heredoc-print 'print("a\nb")' $'a\nb' 0
check lang-single-string "print('a\\nb')" 'a\nb' 0
check lang-closure-map 'let m = { |x| x + 1 }; print(m(4))' '5' 0
check lang-nested-fn 'fn outer(n) { fn inner(m) { m * 2 }; return inner(n) + 1 }; print(outer(3))' '7' 0
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
