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
# --- shell quoting / escapes ---
check dq-backslash-n 'echo "a\nb"' 'a\nb' 0
check dq-backslash-t 'printf "%s" "C:\temp"' 'C:\temp' 0
check dq-escaped-quote 'echo "a\"b"' 'a"b' 0
check dq-backslash-backslash 'printf "%s" "a\\b"' 'a\b' 0
check dq-escaped-dollar 'echo "a\$b"' 'a$b' 0
check dq-escaped-backtick 'echo "a\`b"' 'a`b' 0
check sq-escape-concat "echo 'a'\\''b'" "a'b" 0
check quote-concat 'echo a"b c"d' 'ab cd' 0
check empty-arg 'printf "[%s]" ""' '[]' 0
check concat-empty 'printf "[%s]" a""b' '[ab]' 0
check single-quote-dollar "echo '\$HOME'" '$HOME' 0
check double-quote-var 'x=hi; echo "a${x}b"' 'ahib' 0
check backslash-newline $'echo a\\\nb' 'ab' 0
check ansi-single-quote "echo \$'it\\'s'" "it's" 0
# --- arithmetic ---
check arith-unset-var 'echo $((u + 1))' '1' 0
check arith-bitwise 'echo $((5 & 3)) $((5 | 2)) $((5 ^ 1))' '1 7 4' 0
check arith-mod-neg 'echo $((-7 % 3)) $((7 % -3))' '-1 1' 0
check arith-nested 'echo $(( ((2+3) * (4-1)) ** 2 ))' '225' 0
check arith-spaces 'echo $((  1  +  2  ))' '3' 0
check arith-cmdsub2 'echo $(( $(printf 6) * 7 ))' '42' 0
check arith-neg-var 'x=-3; echo $(( -x ))' '3' 0
check arith-shr 'echo $((16 >> 2))' '4' 0
# --- globs / tilde / paths ---
check tilde-assign 'p=~/x; echo "$p"' "$HOME/x" 0
check glob-class 'touch a.txt b.txt c.md; echo [ab].txt' 'a.txt b.txt' 0
check glob-quoted-star 'echo "*.txt"' '*.txt' 0
check cd-dash 'cd /tmp; cd - >/dev/null; pwd' "$WORK" 0
check cd-fail 'cd /nonexistent-dir-xyz; echo $?' '1' 0
check cd-quoted-space 'mkdir "d d"; cd "d d"; pwd' "$WORK/d d" 0
check pwd-builtin 'cd /tmp; pwd' '/tmp' 0
# --- test / [[ ]] edge ---
check test-symlink 'ln -s /etc/hosts lnk; [ -L lnk ] && echo y; [ -h lnk ] && echo h' $'y\nh' 0
check test-size 'printf "" > empty; printf x > one; [ -s empty ]; echo $?; [ -s one ]; echo $?' $'1\n0' 0
check test-perm 'test -r /etc/hosts && echo r; test -w /etc/hosts && echo w || echo nw' $'r\nnw' 0
check test-spaces-eq 'a="a b"; b="a b"; [ "$a" = "$b" ] && echo eq' 'eq' 0
check bracket-spaces '[[ "a b" == "a b" ]] && echo eq' 'eq' 0
check bracket-paren '[[ ( -f /etc/hosts ) ]] && echo p' 'p' 0
check test-a-o '[ 1 -eq 1 -a 2 -eq 2 ] && echo a; [ 1 -eq 2 -o 2 -eq 2 ] && echo o' $'a\no' 0
check test-legacy-paren '\[ 1 -eq 1 \] && echo legacy' 'legacy' 0
check test-not-z '[ ! -z "x" ] && echo nz' 'nz' 0
check bracket-nested 'x=abc; [[ -n "$x" && ( "$x" == a* || "$x" == z* ) ]] && echo m' 'm' 0
# --- builtins ---
check export-space 'export FOO="a b"; sh -c '\''echo "$FOO"'\''' 'a b' 0
check export-path 'export PATH="$PATH:/tmp/xx"; sh -c '\''echo "$PATH"'\'' | grep -c /tmp/xx' '1' 0
check command-env 'FOO=bar command env | grep "^FOO="' 'FOO=bar' 0
check command-sort 'printf "b\\na\\n" | command sort' $'a\nb' 0
check command-v-fn 'fn f() { echo x; }; command -v f' 'f' 0
check type-alias 'alias q="echo q"; type q; command -v q' "q is alias for 'echo q'"$'\nq' 0
check read-two-lines 'read a <<< one; read b <<< two; echo "$a-$b"' 'one-two' 0
check read-noeol 'printf "abc" | read x; echo "[$x]"' '[abc]' 0
check read-r-keep 'printf "a b\\n" | read -r x; echo "[$x]"' '[a b]' 0
check exit-last-status 'sh -c "exit 4"; exit' '' 4
check exit-bad 'exit abc' '' 1 'not a number'
check colon-status ':; echo $?' '0' 0
check shift-many 'set -- a b; shift 5; echo $?' '1' 0
# --- compound / status interactions ---
check set-e-loop-body 'set -e; i=0; while [ $i -lt 3 ]; do i=$((i+1)); false; echo never; done; echo after' '' 1
check set-e-if-body 'set -e; if true; then false; fi; echo after' '' 1
check set-e-for-body 'set -e; for x in a b; do echo $x; false; done; echo after' 'a' 1
check while-cond-var 'i=0; while [ $i -lt 2 ]; do i=$((i+1)); done; echo $i' '2' 0
check nested-loop-break-continue 'for i in 1 2 3; do for j in a b; do if [ "$j" = a ]; then continue; fi; echo $i$j; done; done' $'1b\n2b\n3b' 0
check until-neg-body 'i=0; until [ $i -eq 2 ]; do i=$((i+1)); if [ $i -eq 1 ]; then continue; fi; echo $i; done' '2' 0
check if-cmdsub-cond 'if [ "$(echo ok)" = ok ]; then echo y; fi' 'y' 0
check heredoc-in-while $'i=0; while [ $i -lt 2 ]; do cat <<EOF\nline=$i\nEOF\ni=$((i+1)); done' $'line=0\nline=1' 0
check compound-redir-double 'for x in a b; do echo $x; done > f1; cat f1 > f2; cat f2' $'a\nb' 0
check compound-redir-nested 'if true; then for x in 1 2; do echo $x; done > f; fi; cat f' $'1\n2' 0
check neg-in-loop 'for x in 1 2; do if ! [ $x = 1 ]; then echo "not1:$x"; fi; done' 'not1:2' 0
# --- rsh language still works ---
check lang-fn 'fn greet(name) { print("hi {name}") }; greet("rsh")' 'hi rsh' 0
check lang-list-pipe '1..4 | map { |x| x * 2 } | each { |x| print(x) }' $'2\n4\n6\n8' 0
check lang-if 'let x = 3; if x > 2 { print("big") } else { print("small") }' 'big' 0
check lang-getenv 'print(env("HOME"))' "$HOME" 0
check lang-json-open 'let d = json({a: 1}); print(d)' $'{\n  "a": 1\n}' 0
check lang-assign 'x = 1 + 2; print(x)' '3' 0
check lang-closure 'let f = { |a, b| a + b }; print(f(2, 3))' '5' 0
check lang-return 'fn f(n) { if n <= 0 { return 0 }; return n + f(n-1) }; print(f(4))' '10' 0
# --- scripts / CLI ---
printf 'sh -c "exit 3"\n' > "$WORK/status.rsh"
out=$(cd "$WORK" && "$R" status.rsh </dev/null 2>"$WORK/.err"); rc=$?
if [ "$out" = "" ] && [ "$rc" = 3 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' script-last-status "$rc" "$out" "$(cat "$WORK/.err")"; fi
printf '#!/usr/bin/env rsh\necho shebang-ok "$1"\n' > "$WORK/she.rsh"; chmod +x "$WORK/she.rsh"
out=$("$WORK/she.rsh" arg 2>"$WORK/.err"); rc=$?
if [ "$out" = "shebang-ok arg" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' shebang "$rc" "$out" "$(cat "$WORK/.err")"; fi
printf 'echo "a=$1 b=$2"\n' > "$WORK/args2.rsh"
out=$("$R" -- "$WORK/args2.rsh" -x y 2>"$WORK/.err"); rc=$?
if [ "$out" = "a=-x b=y" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' dash-args "$rc" "$out" "$(cat "$WORK/.err")"; fi
printf 'set -e\nfalse\necho after\n' > "$WORK/errexit.rsh"
out=$("$R" "$WORK/errexit.rsh" </dev/null 2>"$WORK/.err"); rc=$?
if [ "$out" = "" ] && [ "$rc" = 1 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' script-errexit "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$(printf 'echo from-stdin\n' | "$R" 2>"$WORK/.err"); rc=$?
if [ "$out" = "from-stdin" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' stdin-mode "$rc" "$out" "$(cat "$WORK/.err")"; fi
check raw-string-dq 'printf "%s" "back\slash"' 'back\slash' 0
check regex-bash '[[ abc =~ ^a(b) ]]; echo "$? ${BASH_REMATCH[1]}"' '0 b' 0
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
