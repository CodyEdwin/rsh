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
# --- heredoc / substitution interactions ---
check hd-backslash-delim $'cat <<\\EOF\n$x $(echo no)\nEOF' '$x $(echo no)' 0
check hd-dquote-delim $'x=1; cat <<"EOF"\n$x\nEOF' '$x' 0
check hd-dash-quoted $'cat <<-\'EOF\'\n\t$x\n\tEOF' '$x' 0
check hd-cmdsub-multiline $'cat <<EOF\n$(printf "a\\nb")\nEOF' $'a\nb' 0
check hd-escaped $'cat <<EOF\n\\$HOME \\$(echo no) \\`echo no\\`\nEOF' '$HOME $(echo no) `echo no`' 0
check hd-inside-cmdsub $'x=$(cat <<EOF\nhi\nEOF\n); echo "[$x]"' '[hi]' 0
check hd-multiple-pipe $'cat <<A | tr a-z A-Z\nhello\nA' 'HELLO' 0
check hd-empty-body $'cat <<EOF\nEOF\necho after' 'after' 0
check hd-trailing-ws $'cat <<EOF\nbad EOF \nEOF' 'bad EOF ' 0
check sub-trailing-newlines 'x=$(printf "a\n\n\n"); printf "[%s]" "$x"' '[a]' 0
check sub-multiline-semicolon 'echo $(echo a; echo b)' 'a b' 0
check sub-status-assign 'x=$(false); echo $?' '1' 0
check sub-status-if 'if x=$(false); then echo yes; else echo no; fi' 'no' 0
check sub-exit-isolation 'x=$(exit 5); echo "$? [$x]"' '5 []' 0
check sub-stderr-not-captured 'x=$(sh -c "echo out; echo err >&2"); echo "[$x]"' '[out]' 0 'err'
check sub-backtick-escaped 'echo `echo \`echo hi\``' 'hi' 0
check arith-cmdsub 'echo $(( $(echo 2) + 3 ))' '5' 0
# --- redirection edge cases ---
check redir-two-out 'echo a > f1 > f2; echo "f1=$(cat f1) f2=$(cat f2)"' 'f1= f2=a' 0
check redir-quoted-space-target 'f="a b"; echo hi > "$f"; cat "a b"' 'hi' 0
check redir-missing-input 'cat < /nonexistent-xyz; echo $?' '1' 0
check redir-bad-dir 'echo hi > /nonexistent-dir-xyz/f; echo $?' '1' 0
check redir-builtin-dup 'echo hi > f 2>&1; cat f' 'hi' 0
check redir-builtin-stderr-file 'type no-such-cmd 2>/dev/null; echo after' 'after' 0
check redir-builtin-stderr-append 'printf "" > e; type no-such-cmd 2>> e; wc -l < e' '1' 0
check redir-test-status 'test -f /etc/hosts > /dev/null; echo $?' '0' 0
check redir-read-file 'printf "hello\\n" > f; read x < f; echo "[$x]"' '[hello]' 0
# --- builtins / options ---
check eval-status-false 'eval "false"; echo $?' '1' 0
check source-status-false 'printf "false\\n" > s.sh; . s.sh; echo $?' '1' 0
check eval-pipe-status 'eval "echo hi | grep -q hi"; echo $?; eval "echo hi | grep -q zz"; echo $?' $'0\n1' 0
check set-e-eval 'set -e; eval "false"; echo after' '' 1
check read-eof-devnull 'read x < /dev/null; echo $?' '1' 0
check read-eof-empty-pipe 'printf "" | read x; echo $?' '1' 0
check set-u-positional 'set -u; echo $1; echo after' '' 1 'undefined'
check set-u-at-empty 'set -u; echo "[$@][$*]"' '[][]' 0
check set-u-positional-default 'set -u; echo ${1:-none}' 'none' 0
check pipefail-errexit 'set -euo pipefail; false | true; echo after' '' 1
check set-e-cmdsub 'set -e; x=$(false || echo ok); echo "$x"' 'ok' 0
check cmd-v-multiple 'command -v sh echo; echo $?' $'/usr/bin/sh\necho\n0' 0
check cmd-v-multiple-missing 'command -v sh notfoundxyz echo; echo $?' $'/usr/bin/sh\necho\n1' 0
check command-V-contains 'command -V echo' 'echo is a shell builtin' 0
check type-multiple 'type -t echo sh if' $'builtin\nfile\nkeyword' 0
check export-unset 'export FOO=bar; sh -c "echo \$FOO"; unset FOO; sh -c "echo \"[\$FOO]\""' $'bar\n[]' 0
check export-var 'x=1; export x; sh -c "echo \$x"' '1' 0
# --- compound scoping / status ---
check for-var-persists 'x=outer; for x in a b; do :; done; echo $x' 'b' 0
check for-body-var-persists 'for i in 1 2 3; do last=$i; done; echo $last' '3' 0
check for-nested-var 'for i in 1 2; do for j in a b; do echo $i$j; done; done' $'1a\n1b\n2a\n2b' 0
check while-body-persist 'i=0; while [ $i -lt 3 ]; do last=$i; i=$((i+1)); done; echo "$last $i"' '2 3' 0
check if-body-persist 'if true; then x=5; fi; echo $x' '5' 0
check for-empty-persist 'x=keep; for x in ; do :; done; echo "$x"' 'keep' 0
check compound-redir-truncate 'echo old > f; if true; then echo new; fi > f; cat f' 'new' 0
check compound-redir-restore 'for x in 1; do echo a; done > f; echo after; cat f' $'after\na' 0
check compound-redir-status 'for x in a b; do echo $x; done > f; echo $?' '0' 0
check if-cond-quoted-semicolon 'if [ "$(printf "a;b")" = "a;b" ]; then echo ok; fi' 'ok' 0
check for-words-quoted 'for x in a\ b '\''c d'\'' "e f"; do echo "[$x]"; done' $'[a b]\n[c d]\n[e f]' 0
check while-pipeline-and 'i=0; while echo x | grep -q x && [ $i -lt 2 ]; do echo $i; i=$((i+1)); done' $'0\n1' 0
check nested-if-loop-status 'for x in 1 2; do if [ $x = 2 ]; then false; fi; done; echo $?' '1' 0
check if-neg-status 'if ! echo hi | grep -q x; then echo yes; fi; echo $?' $'yes\n0' 0
# --- misc expansions ---
check glob-for-spaces 'touch "a b.txt" c.txt; for f in *.txt; do echo "[$f]"; done' $'[a b.txt]\n[c.txt]' 0
check dollar-brace-len-unicode 'x=héllo; echo ${#x}' '5' 0
check arith-neg-div 'echo $(( -7 / 2 )) $(( -7 % 2 ))' '-3 -1' 0
check printf-pipe-status 'printf "a\\nb\\n" | grep -q b; echo $?' '0' 0
check set-double-dash 'set -- a b; echo "$# $1 $2"; set --; echo "[$#]"' $'2 a b\n[0]' 0
check shift-builtin 'set -- a b c; shift; echo "$# $@"; shift 2; echo "[$#]"' $'2 b c\n[0]' 0
check shift-too-many 'set -- a; shift 2; echo "$? [$1]"' '1 [a]' 0
check here-string-cmdsub 'cat <<< "$(echo hi)"' 'hi' 0
check empty-var-split 'x="a b"; printf "[%s]" $x' '[a b]' 0
check dollar-at-set 'set -- "a b" c; for x in "$@"; do echo "[$x]"; done' $'[a b]\n[c]' 0
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
