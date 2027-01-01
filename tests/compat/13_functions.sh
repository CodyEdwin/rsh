#!/usr/bin/env bash
# Bash-style shell functions: name() { ...; }, local, return, recursion.
root=$(cd "$(dirname "$0")/../.." && pwd); cd "$root" || exit 1
R=${RSH:-$root/target/debug/rsh}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
pass=0; fail=0
check() {
  local name="$1" code="$2" exp_out="$3" exp_rc="$4" exp_err="${5:-}"
  local out rc err
  out=$(cd "$WORK" && timeout 5 "$R" -c "$code" </dev/null 2>"$WORK/.err"); rc=$?
  err=$(cat "$WORK/.err")
  if [ "$out" != "$exp_out" ] || [ "$rc" != "$exp_rc" ] || { [ -n "$exp_err" ] && [[ "$err" != *"$exp_err"* ]]; }; then
    fail=$((fail+1))
    printf 'FAIL %-38s rc=%s(want %s) out=[%s](want [%s]) err=[%s]\n' "$name" "$rc" "$exp_rc" "$out" "$exp_out" "$err"
  else
    pass=$((pass+1))
  fi
}
check_fail() {
  local name="$1" code="$2" exp_err="${3:-}"
  local out err rc
  out=$(cd "$WORK" && timeout 5 "$R" -c "$code" </dev/null 2>"$WORK/.err"); rc=$?
  err=$(cat "$WORK/.err")
  if [ "$rc" = 0 ] || [ "$rc" = 124 ] || [[ "$err" == *panicked* ]] || { [ -n "$exp_err" ] && [[ "$err" != *"$exp_err"* ]]; }; then
    fail=$((fail+1))
    printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' "$name" "$rc" "$out" "$err"
  else
    pass=$((pass+1))
  fi
}

# --- definitions, calls, positional parameters ---
check define-call 'f() { echo hi; }; f' 'hi' 0
check define-whitespace 'f () { echo hi; }; f' 'hi' 0
check keyword-form 'function f { echo fnkw; }; f' 'fnkw' 0
check keyword-parens 'function f() { echo fnpar; }; f' 'fnpar' 0
check args 'f() { echo "a:$1 b:$2 n:$#"; }; f x y' 'a:x b:y n:2' 0
check args-all 'f() { echo "all:$@"; }; f a "b c"' 'all:a b c' 0
check args-loop 'f() { for a in "$@"; do echo "[$a]"; done; }; f a "b c"' $'[a]\n[b c]' 0
check shift-args 'f() { echo "$#"; shift; echo "$1"; }; f a b' $'2\nb' 0
check set-restores 'f() { set -- q; echo "$1"; }; set -- x y; f a; echo "$@"' $'q\nx y' 0
check empty-args 'f() { echo "$#"; }; f' '0' 0
check call-inside-if 'f() { echo yes; }; if f | grep -q yes; then echo ok; fi' 'ok' 0
check call-chain-status 'f() { false; }; f && echo no; echo after=$?' 'after=1' 0
check call-or 'f() { return 2; }; f || echo failed' 'failed' 0
check call-and 'f() { true; }; f && echo yes' 'yes' 0
check nested-calls 'f() { echo hi; }; g() { f; f; }; g' $'hi\nhi' 0
check redefinition 'f() { echo one; }; f() { echo replaced; }; f' 'replaced' 0
check rsh-expr-in-body 'f() { print("hi"); }; f' 'hi' 0

# --- local variables and dynamic scope ---
check local-hides-global 'f() { local x=inner; echo $x; }; x=outer; f; echo $x' $'inner\nouter' 0
check local-unset-then-assign 'f() { local x; echo "[$x]"; x=5; echo $x; }; f; echo "[$x]"' $'[]\n5\n[]' 0
check local-multiple 'f() { local a=1 b=2; echo "$a$b"; }; f' '12' 0
check local-spaced-value 'f() { local x="a b"; echo "[$x]"; }; f' '[a b]' 0
check assignment-creates-global 'f() { y=5; }; f; echo "[$y]"' '[5]' 0
check assignment-updates-global 'f() { x=5; }; x=1; f; echo $x' '5' 0
check nested-sees-caller-local 'f() { local x=1; g() { echo "g=$x"; x=2; }; g; echo "f=$x"; }; x=0; f; echo "out=$x"' $'g=1\nf=2\nout=0' 0
check nested-local-shadows 'f() { local x=1; g() { local x=2; echo "g=$x"; }; g; echo "f=$x"; }; f' $'g=2\nf=1' 0
check local-in-subshell 'f() { local x=1; (local x=2; echo "sub=$x"); echo "fn=$x"; }; f; echo "[${x:-unset}]"' $'sub=2\nfn=1\n[unset]' 0
check local-does-not-leak 'f() { local x=1; }; f; echo "[$x]"' '[]' 0
check local-no-value 'f() { local x; echo "[$x]"; }; f; echo "[$x]"' $'[]\n[]' 0
check local-read 'f() { local x; read -r x; echo "x=$x"; }; echo hi | f' 'x=hi' 0
check local-read-multiple 'f() { local a b; read -r a b; echo "$a/$b"; }; echo "one two" | f' 'one/two' 0
check local-export-child 'export FOO=global; f() { local FOO=local; sh -c "echo child=\$FOO"; }; f; sh -c "echo after=\$FOO"' $'child=local\nafter=global' 0
check local-export-restored 'export FOO=global; f() { local FOO=local; export FOO; sh -c "echo child=\$FOO"; }; f; sh -c "echo after=\$FOO"' $'child=local\nafter=global' 0
check prefix-env-global 'f() { echo "$FOO"; }; FOO=bar f; echo "[$FOO]"' $'bar\n[]' 0
check local-in-rsh-block 'f() { if true { local x=9 }; echo $x; }; f; echo "[${x:-unset}]"' $'9\n[unset]' 0

# --- return ---
check return-status 'f() { return 3; echo no; }; f; echo $?' '3' 0
check return-zero 'f() { return 0; }; f; echo $?' '0' 0
check return-bare-false 'f() { false; return; }; f; echo $?' '1' 0
check return-bare-true 'f() { true; return; }; f; echo $?' '0' 0
check return-last-status 'f() { false; return $?; }; f; echo $?' '1' 0
check return-variable 'f() { x=3; return $x; }; f; echo $?' '3' 0
check return-in-and 'f() { true && return 4; echo no; }; f; echo $?' '4' 0
check return-in-or 'f() { false || return 8; echo no; }; f; echo $?' '8' 0
check return-in-if 'f() { if true; then return 5; fi; echo no; }; f; echo $?' '5' 0
check return-in-for 'f() { for i in 1 2; do if [ $i = 2 ]; then return 6; fi; done; echo no; }; f; echo $?' '6' 0
check return-in-subshell 'f() { (return 5); echo "in=$?"; }; f; echo out=$?' $'in=5\nout=0' 0
check return-in-if-chain 'f() { if true; then return 5; fi && echo no; }; f; echo $?' '5' 0
check return-in-brace-chain 'f() { { return 6; } && echo no; }; f; echo $?' '6' 0
check return-cmdsub 'f() { return 4; }; x=$(f); echo "$?[$x]"' '4[]' 0
check return-after-call 'f() { echo "$1"; return 1; }; f a; f b || echo fail' $'a\nb\nfail' 0

# --- recursion ---
check fact-command 'fact() { if [ $1 -le 1 ]; then echo 1; else echo $(( $1 * $(fact $(( $1 - 1 )) ) )); fi; }; fact 6' '720' 0
check recursion-local 'f() { local n=$1; if [ $n -le 0 ]; then echo done; return; fi; f $((n-1)); }; f 3' 'done' 0
check recursion-print 'f() { local x=$1; if [ $x -gt 0 ]; then echo $x; f $((x-1)); fi; }; f 3' $'3\n2\n1' 0

# --- type / command / unset ---
check type-t-function 'f() { echo hi; }; type -t f' 'function' 0
check command-v-function 'f() { echo hi; }; command -v f' 'f' 0
check type-desc 'f() { echo hi; }; type f | grep -q function && echo ok' 'ok' 0
check unset-f 'f() { echo hi; }; unset -f f; type -t f; echo status=$?' $'status=1' 0
check unset-plain-ish 'f() { echo hi; }; unset -f f; f 2>/dev/null || echo gone' 'gone' 0
check command-bypasses-function 'f() { echo fn; }; command f 2>/dev/null || echo bypassed' 'bypassed' 0

# --- pipeline, background, redirections, subshells ---
check fn-pipe 'f() { echo one; echo two; }; f | tr a-z A-Z' $'ONE\nTWO' 0
check fn-pipe-isolated 'f() { x=2; echo $x; }; x=1; f | cat; echo $x' $'2\n1' 0
check fn-pipe-status 'f() { echo one; return 3; }; set -o pipefail; f | cat; echo $?' $'one\n3' 0
check fn-bg 'f() { echo bg; }; f & wait; echo done' $'bg\ndone' 0
check fn-redir 'f() { local x=1; echo $x; }; f > fnout; cat fnout' '1' 0
check fn-stdin 'f() { read -r l; echo "got:$l"; }; printf "hi\\n" | f' 'got:hi' 0
check fn-cmdsub 'f() { echo hi; }; x=$(f); echo "$x"' 'hi' 0
check fn-subshell-defined 'f() { echo orig; }; (f() { echo new; }; f); f' $'new\norig' 0
check fn-def-in-subshell-no-leak '(g() { echo g; }; g); type -t g >/dev/null || echo none' $'g\nnone' 0
check fn-paren-single 'f() { echo hi; }; (f); f' $'hi\nhi' 0
check fn-paren-single-status 'f() { return 7; }; (f); echo $?' '7' 0
check fn-inherited-subshell 'f() { echo inherited; }; (f)' 'inherited' 0
check fn-exit-in-subshell 'f() { exit 3; echo no; }; (f); echo "rc=$?"' $'rc=3' 0

# --- errors / malformed ---
check_fail local-outside 'local x=1' 'local: can only be used in a function'
check local-array 'f() { local -a x=(a b); echo "${x[@]}"; }; f' 'a b' 0
check_fail fn-missing-semicolon 'f() { echo hi }' "requires ';'"
check_fail fn-empty-body 'f() { ; }' 'empty body'
check_fail fn-unclosed 'f() { echo hi;' 'unclosed'
check_fail fn-bad-name 'function { echo hi; }' 'function name'

echo "functions: pass=$pass fail=$fail"
[ "$fail" = 0 ]
