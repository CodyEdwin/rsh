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
# --- real-world tool idioms ---
check find-exec 'find /etc -maxdepth 1 -name hosts -exec echo FOUND {} \;' 'FOUND /etc/hosts' 0
check find-exec-plus 'find /etc -maxdepth 1 -name hosts -exec echo FOUND {} +' 'FOUND /etc/hosts' 0
check xargs-echo 'printf "a\\nb\\n" | xargs echo' 'a b' 0
check xargs-n1 'printf "a\\nb\\n" | xargs -n1 echo x' $'x a\nx b' 0
check grep-bre-dq 'printf "foo\\nbar\\n" | grep "foo\\|bar" | wc -l' '2' 0
check grep-bre-sq "printf 'foo\\nbar\\n' | grep 'foo\\|bar' | wc -l" '2' 0
check grep-ere 'printf "foo\\nbar\\nbaz\\n" | grep -E "foo|baz"' $'foo\nbaz' 0
check grep-q-status 'printf "abc\\n" | grep -q x; echo $?' '1' 0
check sed-sub 'echo foo | sed "s/foo/bar/"' 'bar' 0
check sed-two 'echo abc | sed "s/a/x/; s/c/y/"' 'xby' 0
check sed-inplace 'printf "a\\nb\\n" > f; sed -i "s/a/A/" f; cat f' $'A\nb' 0
check awk-field "printf 'a b\\n' | awk '{print \$2}'" 'b' 0
check awk-fs "awk -F: '{print \$1}' /etc/passwd | head -1" 'root' 0
check sort-u 'printf "b\\na\\nb\\n" | sort -u' $'a\nb' 0
check sort-r 'printf "a\\nb\\n" | sort -r' $'b\na' 0
check uniq-c 'printf "a\\na\\nb\\n" | sort | uniq -c | wc -l' '2' 0
check cut-range 'echo abcdef | cut -c 1-3' 'abc' 0
check tr-tail 'echo "a b c" | tr " " "\\n" | tail -1' 'c' 0
check printf-fmt 'printf "%s=%s\\n" a 1 b 2' $'a=1\nb=2' 0
check printf-d 'printf "%d\\n" 42' '42' 0
check command-v-check 'if ! command -v git >/dev/null 2>&1; then echo missing; else echo have; fi' 'have' 0
check command-v-check2 'if command -v git >/dev/null 2>&1; then echo yes; fi' 'yes' 0
check mktemp-workflow 'd=$(mktemp -d); echo hi > "$d/f"; cat "$d/f"; rm -rf "$d"' 'hi' 0
check mkdir-guard 'd="sub dir"; [ -d "$d" ] || mkdir -p "$d"; [ -d "$d" ] && echo ok' 'ok' 0
check space-filename 'mkdir -p "a b"; echo x > "a b/c d"; cat "a b/c d"' 'x' 0
check env-ext 'env FOO=bar sh -c "echo \$FOO"' 'bar' 0
check env-clean 'env -i PATH=/usr/bin:/bin sh -c "echo \$PATH"' '/usr/bin:/bin' 0
check timeout-tool 'timeout 1 sleep 0.01; echo $?' '0' 0
check bash-explicit 'bash -c "exit 3"; echo $?' '3' 0
check sh-args 'sh -c "echo \$0 \$1" sh arg' 'sh arg' 0
check pid-var '[ "$$" -gt 0 ] && echo pid' 'pid' 0
check status-seq 'true; false; echo $?; false; true; echo $?' $'1\n0' 0
check status-pipe 'true | false; echo $?; false | true; echo $?' $'1\n0' 0
check comments-semicolon 'echo hi # comment
echo bye' $'hi\nbye' 0
check comment-quoted 'echo "a # b"' 'a # b' 0
check many-stages 'echo abc | tr a-z A-Z | rev | tr A-Z a-z | rev | tr a-z A-Z' 'ABC' 0
check unicode-io 'x="héllo wörld"; echo "$x" | wc -c' '14' 0
check long-pipeline 'seq 1 1000 | grep -E "^(1|2|3)" | wc -l' '334' 0
# --- background / wait / $! ---
check bg-pid 'sleep 0.05 & printf "%s" "$!" | grep -Eq "^[0-9]+$" && echo ok' 'ok' 0
check bg-wait-pid 'sh -c "exit 3" & p=$!; wait $p; echo $?' '3' 0
check bg-wait-all 'sleep 0.02 & sleep 0.02 & wait; echo $?' '0' 0
check bg-two-pids 'sleep 0.02 & a=$!; sleep 0.02 & b=$!; [ "$a" != "$b" ] && echo diff; wait' $'diff' 0
# --- malformed input: must error quickly, never panic/hang ---
check_fail bad-unterminated-dq 'echo "unterminated'
check_fail bad-unterminated-sq "echo 'unterminated"
check_fail bad-cmdsub 'echo $(echo'
check_fail bad-brace-param 'echo ${x'
check_fail bad-if 'if true; then echo'
check_fail bad-for 'for x in a; do echo $x'
check_fail bad-while 'while true; do break'
check_fail bad-heredoc $'cat <<EOF\nno end'
check_fail bad-redir-target 'echo hi >'
check_fail bad-pipe 'echo hi |'
check_fail bad-and 'echo hi &&'
check_fail bad-backtick 'echo `echo'
check_fail bad-case 'case x in'
check_fail bad-function 'f() { echo hi; }' 'bash -c'
check_fail bad-arith 'echo $((1/0))' 'division'
check_fail bad-arith-open 'echo $((1+2'
check_fail bad-arith-syntax 'echo $((1+))'
check_fail bad-param-remove 'echo ${x^}'
check_fail bad-regex '[[ abc =~ b ]]' 'unexpected argument'
check_fail bad-procsub 'diff <(echo a) <(echo b)' 'process substitution'
check_fail bad-fd 'echo hi 3> f' 'not supported'
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
