#!/usr/bin/env bash
# Subshell `( ... )` compatibility matrix.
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

# --- basic execution and state isolation ---
check basic '(echo hi)' 'hi' 0
check multi '(echo a; echo b)' $'a\nb' 0
check status-propagates '(exit 3); echo $?' '3' 0
check status-external '(sh -c "exit 4"); echo $?' '4' 0
check status-false '(false); echo $?' '1' 0
check status-true '(true); echo $?' '0' 0
check exit-does-not-exit-parent '(exit 9); echo still-here' 'still-here' 0
check var-isolated 'x=outer; (x=inner; echo $x); echo $x' $'inner\nouter' 0
check var-export-isolated '(export ONLY_SUB=x; echo "[$ONLY_SUB]"); echo "[$ONLY_SUB]"' $'[x]\n[]' 0
check env-prefix-isolated '(FOO=bar env | grep ^FOO=); echo "[$FOO]"' $'FOO=bar\n[]' 0
check cwd-isolated 'cd /tmp; (cd /; pwd); pwd' $'/\n/tmp' 0
check cwd-chain '(cd /tmp && pwd); pwd' $'/tmp\n'"$WORK" 0
check positional-isolated 'set -- a b; (set -- c d; echo "$@"); echo "$@"' $'c d\na b' 0
check options-isolated 'set -e; (set +e; false; echo inner-ok); echo outer-ok' $'inner-ok\nouter-ok' 0
check errexit-child '(set -e; false; echo nope); echo after' 'after' 0
check errexit-parent 'set -e; (false); echo no' '' 1
check nounset-child 'set -u; (set +u; echo "[$UNSET_X]"); echo after' $'[]\nafter' 0
check pipefail-child '(set -o pipefail; false | true; echo $?); echo $?' $'1\n0' 0
check pipefail-inherited 'set -o pipefail; (false | true); echo $?' '1' 0
check nested-isolation 'x=1; (x=2; (x=3; echo $x); echo $x); echo $x' $'3\n2\n1' 0
check nested-multi '( ( (echo deep) ) )' 'deep' 0

# --- conditions, loops, scripts ---
check if-condition 'if (exit 0); then echo yes; else echo no; fi' 'yes' 0
check if-condition-false 'if (exit 1); then echo yes; else echo no; fi' 'no' 0
check while-condition 'i=0; while (exit 0); do echo loop; i=$((i+1)); [ $i -ge 2 ] && break; done; echo done' $'loop\nloop\ndone' 0
check while-false 'while (false); do echo no; done; echo done' 'done' 0
check for-body 'for i in 1 2; do (echo "sub$i"); done' $'sub1\nsub2' 0
check for-status 'for i in 1 2; do (exit $i); echo "s=$?"; done' $'s=1\ns=2' 0
check case-body 'case foo in f*) (echo matched);; esac' 'matched' 0
check nested-case '(case x in a) echo A;; x) case y in y) echo nested;; esac;; esac)' 'nested' 0
check case-inside-pipe '(case x in a) echo a;; x) echo X;; *) echo other;; esac) | tr a-z A-Z' 'X' 0
check heredoc-in-subshell '(cat <<EOF | tr a-z A-Z
hi
EOF
)' 'HI' 0
check heredoc-body-paren '(cat <<EOF
)
EOF
)' ')' 0
check comment-paren '(echo a # ) not close
echo b)' $'a\nb' 0
check empty-comment-fails '( # only comment
)' '' 1
check paren-in-quotes '(echo "hi ) there")' 'hi ) there' 0
check brace-param-paren '(echo ${UNSET:-)})' ')' 0
check cmdsub-case '(echo $(case x in x) echo inner;; esac))' 'inner' 0

# --- redirections ---
check redir-out '(echo one; echo two) > out.txt; cat out.txt' $'one\ntwo' 0
check redir-append '(echo a) > out.txt; (echo b) >> out.txt; cat out.txt' $'a\nb' 0
check redir-both '(echo out; echo err >&2) > both.txt 2>&1; cat both.txt' $'out\nerr' 0
check redir-stderr-only '(echo out; echo err >&2) 2>/dev/null' 'out' 0
check redir-stdin '(cat) < out.txt' $'a\nb' 0
check redir-herestring '(read a b <<< "1 2 3"; echo "$a|$b")' '1|2 3' 0
check redir-heredoc '(cat) <<EOF
hello
EOF' 'hello' 0
check redir-multiple '(echo x) > out2.txt 2>&1; cat out2.txt' 'x' 0
check redir-fd-order '((echo a >&2) 2>&1) | cat' 'a' 0
check redir-builtin '(export X=1) > /dev/null; echo "[$X]"' '[]' 0
check redir-error-keeps-parent '(echo hi) > /nonexistent-dir-xyz/file; echo $?' '1' 0

# --- negation / chaining ---
check negate-true '! (exit 1); echo $?' '0' 0
check negate-false '! (exit 0); echo $?' '1' 0
check negate-pipeline '! (echo a | grep -q z); echo $?' '0' 0
check and-or '(false) || echo fallback' 'fallback' 0
check and-success '(true) && echo yes' 'yes' 0
check chain-status '(exit 5) || (exit 6); echo $?' '6' 0
check chain-both '(echo a) && (echo b) || (echo c)' $'a\nb' 0

# --- pipelines ---
check pipe-external '(echo a; echo b) | tr a-z A-Z' $'A\nB' 0
check pipe-to-subshell 'echo hi | (read x; echo "got:$x")' 'got:hi' 0
check pipe-mixed 'echo hi | (cat) | tr a-z A-Z' 'HI' 0
check pipe-two-subs '(echo a; echo b) | (tr a-z A-Z)' $'A\nB' 0
check pipe-last-status '(exit 5) | cat; echo $?' '0' 0
check pipe-pipefail 'set -o pipefail; (exit 5) | cat; echo $?' '5' 0
check pipe-sub-status '(exit 5) | (exit 6); echo $?' '6' 0
check pipe-false-true '(false) | true; echo $?' '0' 0
check pipe-head '(printf "a\nb\n") | head -1' 'a' 0
check pipe-yes-head 'yes | (head -2) | wc -l' '2' 0
check pipe-expression 'range(1, 3) | (cat) | wc -l' '3' 0
check pipe-builtin-value 'range(1, 3) | (wc -l)' '3' 0
check pipe-cmdsub 'echo "$( (echo a; echo b) | tr a-z A-Z)"' $'A\nB' 0
check pipe-empty-output 'x=$( (true) ); echo "[$x]"' '[]' 0

# --- command substitution and nesting ---
check cmdsub-status 'x=$( (exit 3) ); echo $?' '3' 0
check cmdsub-output 'x=$( (echo a; echo b) ); printf "[%s]" "$x"' '[a
b]' 0
check cmdsub-nested 'echo "$( (echo nested) )"' 'nested' 0
check nested-cmdsub '(echo $(echo $(echo deep)))' 'deep' 0

# --- background jobs / traps / pid vars ---
check bg-wait '(sleep 0.02; echo bg) & wait; echo after' $'bg\nafter' 0
check bg-wait-status '(exit 4) & p=$!; wait $p; echo $?' '4' 0
check bg-pid-var '(sleep 0.02) & [ "$!" -gt 0 ] && echo pid; wait' $'pid' 0
check exit-trap-parent 'trap "echo parent" EXIT; (echo child); echo body' $'child\nbody\nparent' 0
check exit-trap-child 'trap "echo parent" EXIT; (trap "echo child" EXIT; echo body); echo after' $'body\nchild\nafter\nparent' 0
check exit-trap-cleared 'trap "echo parent" EXIT; (trap - EXIT; echo body); echo after' $'body\nafter\nparent' 0
check pid-preserved 'a=$$; b=$( (echo $$) ); [ "$a" = "$b" ] && echo same' 'same' 0
check bashpid-differs 'a=$BASHPID; b=$( (echo $BASHPID) ); [ "$a" != "$b" ] && echo diff' 'diff' 0

# --- malformed input ---
check_fail bad-unclosed '(echo hi'
check_fail bad-unclosed-nested '(echo (hi)'
check_fail bad-unclosed-case '(case x in a) echo a;; esac'
check_fail bad-empty '()'
check_fail bad-empty-space '( )'
check_fail bad-trailing '(echo hi) extra'
check_fail bad-heredoc $'(cat) <<EOF\nno end'

echo "subshell: pass=$pass fail=$fail"
[ "$fail" = 0 ]
