#!/usr/bin/env bash
root=$(cd "$(dirname "$0")/../.." && pwd); cd "$root" || exit 1
R=${RSH:-$root/target/debug/rsh}
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
pass=0; fail=0
check() {
  local name="$1" code="$2" exp_out="$3" exp_rc="$4" exp_err="${5:-}"
  local out rc err
  out=$(cd "$WORK" && "$R" -c "$code" 2>"$WORK/.err"); rc=$?
  err=$(cat "$WORK/.err")
  if [ "$out" != "$exp_out" ] || [ "$rc" != "$exp_rc" ] || { [ -n "$exp_err" ] && [[ "$err" != *"$exp_err"* ]]; }; then
    fail=$((fail+1))
    printf 'FAIL %-38s rc=%s(want %s) out=[%s](want [%s]) err=[%s]\n' "$name" "$rc" "$exp_rc" "$out" "$exp_out" "$err"
  else
    pass=$((pass+1))
  fi
}
check neg-pipe-cond 'if ! echo hi | grep -q x; then echo yes; fi' 'yes' 0
check neg-if-false-pipe 'if ! false | grep -q x; then echo yes; fi' 'yes' 0
check neg-pipefail 'set -o pipefail; ! false | true; echo $?' '0' 0
check neg-errexit 'set -e; ! true; echo after' '' 1
check neg-envprefix '! FOO=bar sh -c "exit 0"; echo $?' '1' 0
check neg-redir '! sh -c "exit 0" >/dev/null 2>&1; echo $?' '1' 0
check bracket-gt '[[ b > a ]]; echo $?; [[ a > b ]]; echo $?' $'0\n1' 0
check bracket-and-file '[[ -f /etc/hosts && -d /tmp ]] && echo both' 'both' 0
check bracket-var 'x="a b"; [[ "$x" == "a b" ]] && echo eq; [[ -n "$x" ]] && echo nn' $'eq\nnn' 0
check bracket-not-test '[ ! -f /nope ] && echo y; [ -f /etc/hosts -a -d /tmp ] && echo a' $'y\na' 0
check param-alt-cmd 'echo ${UNSET:+$(echo alt)} ${UNSET:-$(echo dyn)}' ' dyn' 0
check param-assign-space 'echo ${UNSET:="a b"}; echo "[$UNSET]"' $'a b\n[a b]' 0
check param-empty-colon 'echo "[${UNSET:-}][${UNSET:-d}]"' '[][d]' 0
check param-q 'echo ${UNSET:?}' '' 1 'parameter null'
check param-nested-default 'a=; echo "${a:-"quoted"}"' 'quoted' 0
check arith-parens 'echo $(((1+2)*(3+4)))' '21' 0
check arith-pow2 'echo $((2 ** 3 ** 2)) $((-2 ** 2))' '512 -4' 0
check arith-chain 'echo $((1<2 && 2<3 || 0))' '1' 0
check heredoc-cmdsub $'cat <<EOF\n$(echo inner)\nEOF' 'inner' 0
check heredoc-two $'cat <<A <<B\nfirst\nA\nsecond\nB' 'second' 0
check heredoc-loop $'for x in a b; do cat <<EOF\nitem=$x\nEOF\ndone' $'item=a\nitem=b' 0
check here-string-empty 'cat <<< ""; echo done' $'\ndone' 0
check assign-inline-cmdsub 'echo hi > $(printf "f%s" 1); cat f1' 'hi' 0
check command-function-v 'fn f() { echo x; }; command -v f' 'f' 0
check command-builtin-type 'type echo test read' $'echo is a shell builtin\ntest is a shell builtin\nread is a shell builtin' 0
check type-t 'type -t echo' 'builtin' 0
check type-t-file 'type -t sh' 'file' 0
check eval-nested 'eval "for x in a b; do echo \$x; done"' $'a\nb' 0
check eval-errexit 'set -e; eval "false"; echo after' '' 1
check source-var 'printf "VAL=fromsrc\\n" > s.sh; source s.sh; echo "$VAL"' 'fromsrc' 0
check export-shellvar 'x=1; export x; sh -c "echo $x"' '1' 0
check unset-var 'x=1; unset x; echo "[$x]"' '[]' 0
check read-tab 'printf "a\\tb\\n" | read x y; echo "$x|$y"' 'a|b' 0
check read-lead 'printf "   hi   \\n" | read x; echo "[$x]"' '[hi]' 0
check read-heredoc 'read line <<< "hello world"; echo "[$line]"' '[hello world]' 0
check nested-fn-if 'if true; then for x in 1 2; do if [ "$x" = 2 ]; then echo two; fi; done; fi' 'two' 0
check until-neg 'i=0; until ! [ "$i" -lt 2 ]; do echo $i; i=$((i+1)); done' $'0\n1' 0
check loop-continue-status 'for x in 1 2; do continue; done; echo $?' '0' 0
check while-break-status 'while true; do break; done; echo $?' '0' 0
check if-elif-none 'if false; then echo a; elif false; then echo b; fi; echo $?' '0' 0
check compound-redir-append 'if true; then echo one; fi > out; if true; then echo two; fi >> out; cat out' $'one\ntwo' 0
check compound-redir-2only 'for x in 1; do sh -c "echo o; echo e >&2"; done > out 2> err; cat out; cat err' $'o\ne' 0
check compound-redir-both 'if true; then sh -c "echo o; echo e >&2"; fi &> out; cat out' $'o\ne' 0
check for-redir-file 'for x in a b; do echo $x; done > out; cat out' $'a\nb' 0
check for-redir-2>&1 'for x in 1; do sh -c "echo x; echo y >&2"; done > out 2>&1; grep -c . out' '2' 0
# scripts and positional params
printf 'echo "arg1=$1 count=$# all=$@ star=$* zero=$0"\n' > "$WORK/args.sh"
out=$("$R" "$WORK/args.sh" one "two three" 2>"$WORK/.err"); rc=$?
if [ "$out" = "arg1=one count=2 all=one two three star=one two three zero=$WORK/args.sh" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' script-args "$rc" "$out" "$(cat "$WORK/.err")"; fi
printf 'for x in "$@"; do echo "[$x]"; done\n' > "$WORK/at.sh"
out=$("$R" "$WORK/at.sh" "a b" c 2>"$WORK/.err"); rc=$?
if [ "$out" = $'[a b]\n[c]' ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' quoted-at "$rc" "$out" "$(cat "$WORK/.err")"; fi
printf 'echo "${1} ${10} ${#}"\n' > "$WORK/pos.sh"
out=$("$R" "$WORK/pos.sh" a b c d e f g h i j 2>"$WORK/.err"); rc=$?
if [ "$out" = "a j 10" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' brace-positional "$rc" "$out" "$(cat "$WORK/.err")"; fi
printf 'printf "x\\\\ny\\\\n"\n' > "$WORK/script.sh"
check bash-script 'bash script.sh' $'x\ny' 0
check stdin-args 'echo ok' 'ok' 0
check process-subst 'diff <(echo a) <(echo b); echo $?' $'1c1\n< a\n---\n> b\n1' 0
check arith-for 'for ((i=0; i<2; i++)); do echo $i; done' '' 1
check func-bash 'f() { echo hi; }; f' 'hi' 0
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
