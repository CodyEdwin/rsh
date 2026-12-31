#!/usr/bin/env bash
# Brace groups `{ list; }` and compound statements in pipelines/chains.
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

# --- brace groups standalone (current shell) ---
check brace-basic '{ echo hi; }' 'hi' 0
check brace-var-persist 'x=1; { x=2; echo "in=$x"; }; echo "out=$x"' $'in=2\nout=2' 0
check brace-cwd-persist 'cd /tmp; { cd /; pwd; }; pwd' $'/\n/' 0
check brace-multiline $'{ echo a\necho b\n}' $'a\nb' 0
check brace-nested '{ { echo deep; }; }' 'deep' 0
check brace-cmdsub '{ echo $(echo sub); }' 'sub' 0
check brace-redir '{ echo a; echo b; } > out.txt; cat out.txt' $'a\nb' 0
check brace-redir-persist 'x=0; { x=5; } >/dev/null; echo $x' '5' 0
check brace-heredoc $'{ cat <<EOF\n}\nEOF\n}' '}' 0
check brace-heredoc-in '{ cat <<EOF
hd
EOF
}' 'hd' 0
check brace-herestring '{ cat; } <<EOF
hs
EOF' 'hs' 0
check brace-cond 'if { false; }; then echo no; else echo yes; fi' 'yes' 0
check brace-cond-persist 'if { x=9; true; }; then echo $x; fi' '9' 0
check brace-exit-status '{ false; }; echo $?' '1' 0
check brace-double-semi '{ echo a; }; echo b' $'a\nb' 0

# --- brace groups as pipeline / background stages (forked) ---
check brace-pipe '{ echo a; echo b; } | tr a-z A-Z' $'A\nB' 0
check brace-pipe-isolated 'x=1; { x=2; echo $x; } | cat; echo $x' $'2\n1' 0
check brace-pipe-chain '{ echo one; } | { tr a-z A-Z; }' 'ONE' 0
check brace-pipe-multi '{ echo hi; } | cat | cat' 'hi' 0
check brace-pipe-read 'echo hi | { read l; echo "brace:$l"; }' 'brace:hi' 0
check brace-bg '{ sleep 0.02; echo bg; } & wait; echo after' $'bg\nafter' 0
check brace-bg-isolated 'x=1; { x=2; } & wait; echo $x' '1' 0
check brace-negate '! { false; }; echo $?; ! { true; }; echo $?' $'0\n1' 0
check brace-chain 'x=0; { x=1; true; } && echo x=$x' 'x=1' 0
check brace-heredoc-pipe '{ cat <<EOF
hi
EOF
} | tr a-z A-Z' 'HI' 0

# --- compound statements as pipelines ---
check if-pipe 'if true; then echo yes; fi | tr a-z A-Z' 'YES' 0
check if-else-pipe 'if false; then echo no; else echo yes; fi | tr a-z A-Z' 'YES' 0
check for-pipe 'for i in 1 2 3; do echo $i; done | wc -l' '3' 0
check while-pipe 'while false; do echo no; done | wc -l' '0' 0
check while-pipe-loop 'i=0; while [ $i -lt 2 ]; do echo $i; i=$((i+1)); done | wc -l' '2' 0
check until-pipe 'until true; do echo no; done | wc -l' '0' 0
check case-pipe 'case x in x) echo X;; *) echo O;; esac | tr a-z A-Z' 'X' 0
check for-subshell-pipe 'for i in 1 2; do echo $i; done | (wc -l)' '2' 0
check for-for-pipe 'for i in 1 2; do echo $i; done | while read l; do echo "L$l"; done' $'L1\nL2' 0
check nested-compound-pipe 'if true; then for i in 1 2; do echo $i; done; fi | tr 1-2 A-B' $'A\nB' 0
check compound-heredoc-pipe $'if true; then cat <<EOF\ninside\nEOF\nfi | tr a-z A-Z' 'INSIDE' 0
check compound-redir-pipe 'for i in 1 2; do echo $i; done > f.txt | cat; cat f.txt' $'1\n2' 0
check pipefail-compound 'set -o pipefail; for i in 1; do false; done | true; echo $?' '1' 0
check for-pipe-status 'for i in 1 2; do echo $i; done || echo no; echo $?' $'1\n2\n0' 0
check compound-value-pipe 'if true; then echo hi; fi | each { |l| print(l) }' 'hi' 0

# --- compound statements in &&/|| chains (single stage -> current shell) ---
check for-and 'for i in 1 2; do echo $i; done && echo done' $'1\n2\ndone' 0
check if-or 'if false; then echo a; fi || echo fallback' '' 0
check if-or2 'if true; then false; fi || echo fallback' 'fallback' 0
check true-and-if 'true && if true; then echo yes; fi' 'yes' 0
check false-or-for 'false || for i in 1 2; do echo $i; done' $'1\n2' 0
check true-and-brace 'true && { echo yes; }' 'yes' 0
check compound-negate '! if true; then false; fi; echo $?; ! if false; then true; fi; echo $?' $'0\n1' 0
check nested-cond 'if for i in 1; do false; done; then echo no; else echo yes; fi' 'yes' 0
check compound-chain-brace 'if true; then echo a; fi && { echo b; }' $'a\nb' 0
check compound-persist 'for i in 1 2; do x=$i; done; echo $x' '2' 0
check if-persist 'if true; then x=5; fi; echo $x' '5' 0

# --- standalone compounds preserve existing persistence/redirs ---
check for-standalone-redir 'if true; then echo hi; fi > f2.txt; cat f2.txt' 'hi' 0
check for-standalone-bg 'if true; then echo yes; fi & wait; echo done' $'yes\ndone' 0
check for-bg-isolated 'x=1; for i in 1; do x=2; done & wait; echo $x' '1' 0
check while-file 'printf "a\\nb\\n" > lines; while read -r l; do echo "got:$l"; done < lines' $'got:a\ngot:b' 0

# --- malformed / syntax errors ---
check_fail bad-brace-no-semi '{ echo hi }' "requires ';'"
check_fail bad-brace-empty '{ ; }'
check_fail bad-brace-unclosed '{ echo hi;'
check_fail bad-brace-extra '{ echo hi; } extra'
check_fail bad-compound-unclosed 'if true; then echo hi'
check_fail bad-compound-pipe-unclosed 'if true; then echo hi | cat'

echo "groups: pass=$pass fail=$fail"
[ "$fail" = 0 ]
