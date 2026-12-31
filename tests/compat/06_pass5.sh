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
# --- redirection ordering ---
check redir-out-err 'sh -c "echo o; echo e >&2" > out 2> err; echo "out=$(cat out)"; echo "err=$(cat err)"' $'out=o\nerr=e' 0
check redir-err-out 'sh -c "echo o; echo e >&2" 2> err > out; echo "out=$(cat out)"; echo "err=$(cat err)"' $'out=o\nerr=e' 0
check redir-out-dup 'sh -c "echo o; echo e >&2" > out 2>&1; cat out' $'o\ne' 0
check redir-dup-before-out 'sh -c "echo o; echo e >&2" 2>&1 > out | tr a-z A-Z' 'E' 0
check redir-builtin-order1 'echo out 2>/dev/null 1>&2; echo done' 'done' 0
check redir-builtin-order2 'echo err 1>&2 2>/dev/null' '' 0
check redir-append-truncate 'echo old > f; echo new > f; echo more >> f; cat f' $'new\nmore' 0
check redir-truncate-err 'sh -c "echo e1 >&2" 2> e; sh -c "echo e2 >&2" 2> e; cat e' 'e2' 0
check redir-devnull-status 'sh -c "exit 3" 2>/dev/null; echo $?' '3' 0
check redir-nonzero-fd 'echo hi 3> f; echo $?' '' 1
check redir-bad-fd 'echo hi >&3; echo $?' '1' 0 'not supported'
check redir-read-write 'cat <> f; echo $?' '' 1
# --- pipelines external/builtin/mixed ---
check pipe-head 'printf "a\\nb\\n" | head -1' 'a' 0
check pipe-yes-head 'yes | head -n 3 | wc -l' '3' 0
check pipe-large 'seq 1 20000 | wc -l' '20000' 0
check capture-large 'x=$(seq 1 20000 | tail -1); echo $x' '20000' 0
check capture-large-chars 'x=$(head -c 200000 /dev/zero | tr "\\0" a); echo ${#x}' '200000' 0
check capture-large-echo 'echo $(head -c 200000 /dev/zero | tr "\\0" a) | wc -c' $'200001' 0
check pipe-builtin-to-ext 'echo hi | tr a-z A-Z' 'HI' 0
check pipe-builtin-to-builtin 'echo hi | read x; echo $x' 'hi' 0
check pipe-expr-builtin-ext 'range(1, 3) | each { |x| print(x) } | wc -l' '3' 0
check pipe-external-middle 'echo hi | cat | tr a-z A-Z' 'HI' 0
check pipe-external-redir 'echo hi | cat > out; cat out' 'hi' 0
check pipe-ext-dup 'echo hi | cat 2>&1 | cat' 'hi' 0
check pipe-external-no-newline 'printf "x" | cat | wc -c' '1' 0
check pipe-external-chain 'printf "a\\nb\\n" | grep b | wc -l' '1' 0
check pipe-notfound 'nosuchcmd-xyz 2>/dev/null; echo $?' '127' 0
check pipe-notfound-file 'nosuchcmd-xyz 2> err.log; grep -c "not found" err.log' '1' 0
check redir-one-gt 'echo hi 1> f; cat f' 'hi' 0
check redir-zero-lt 'printf x > f; cat 0< f' 'x' 0
check pipe-notfound-err 'nosuchcmd-xyz; echo $?' '127' 0 'command not found'
check herestring-pipe 'tr a-z A-Z <<< hi | rev' 'IH' 0
check heredoc-pipeline $'cat <<EOF | tr a-z A-Z | rev\nabc\nEOF' 'CBA' 0
check herestring-cmdsub2 'cat <<< $(echo hi)' 'hi' 0
check herestring-wc 'cat <<< "a b" | wc -w' '2' 0
check heredoc-in-if-pipe $'if cat <<EOF | grep -q b\na\nb\nEOF\nthen echo found; fi' 'found' 0
# --- background / wait ---
check bg-wait-status 'sh -c "exit 5" & wait; echo $?' '5' 0
check bg-wait-ok 'sleep 0.05 & wait; echo $?' '0' 0
check bg-redir 'sleep 0.02 > /dev/null 2>&1 & wait; echo done' 'done' 0
check bg-sequential 'sleep 0.02 & sleep 0.02 & wait; echo $?' '0' 0
# --- redirection of compound / builtins ---
check builtin-out-file 'pwd > p; cat p' "$WORK" 0
check builtin-command-v-file 'command -v sh > cv; grep -c "/sh" cv' '1' 0
check test-redir-status 'test -f /etc/hosts > out; echo $? $(wc -c < out)' '0 0' 0
check read-redir-file2 'printf "line1\\nline2\\n" > f; read x < f; echo $x' 'line1' 0
check stderr-builtin-dup 'type nosuch-cmd 2>&1 | wc -l' '1' 0
check stderr-builtin-file-trunc 'echo old > e; type nosuch-cmd 2> e; grep -c "not found" e' '1' 0
check stderr-builtin-append2 'printf "" > e; type nosuch-cmd 2>> e; type nosuch-cmd2 2>> e; wc -l < e' '2' 0
# --- more redirection targets ---
check redir-target-var 'f=out.txt; echo hi > "$f"; cat out.txt' 'hi' 0
check redir-target-tilde 'echo hi > ~/rsh_redir_test_tmp; cat ~/rsh_redir_test_tmp; rm -f ~/rsh_redir_test_tmp' 'hi' 0
check redir-target-cmdsub2 'echo hi > $(printf "f%s" 2); cat f2' 'hi' 0
check stdout-append-multi 'printf "a" > f; printf "b" >> f; cat f' 'ab' 0
check redir-input-missing-err 'cat < /nonexistent-xyz; echo $?' '1' 0 'No such file'
check redir-output-error-dir 'echo hi > /nonexistent-dir-xyz/f; echo $?' '1' 0 'No such file'
check redir-builtin-err-order 'echo hi 1>&2 2>/dev/null | cat' '' 0
check echo-stderr-pipe 'echo hi >&2 2>&1 | cat' '' 0
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
