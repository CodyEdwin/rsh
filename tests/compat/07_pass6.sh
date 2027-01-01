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
# --- set options ---
check set-e-or2 'set -e; false || true; echo after' 'after' 0
check set-e-pipe-lastfail 'set -e; true | false; echo after' '' 1
check set-e-pipe-firstfail 'set -e; false | true; echo after' 'after' 0
check set-e-long 'set -o errexit; false; echo after' '' 1
check set-u-long 'set -o nounset; echo $UNSET_LONG; echo after' '' 1 'undefined'
check set-plus-e 'set +e; false; echo after' 'after' 0
check set-u-nocolon-default 'set -u; echo "${UNSET_LONG-unsetval}"' 'unsetval' 0
check set-u-colon-alt 'set -u; echo "[${UNSET_LONG:+alt}]"' '[]' 0
check set-u-empty-default 'set -u; x=; echo "${x:-empty}"' 'empty' 0
check pipefail-rightmost 'set -o pipefail; sh -c "exit 4" | sh -c "exit 5" | sh -c "exit 0"; echo $?' '5' 0
check pipefail-neg 'set -o pipefail; ! sh -c "exit 4" | sh -c "exit 0"; echo $?' '0' 0
check pipefail-value 'set -o pipefail; echo hi | grep -q hi; echo $?' '0' 0
check set-e-if-neg 'set -e; if ! true; then echo no; else echo yes; fi' 'yes' 0
check set-e-while-false 'set -e; while false; do :; done; echo ok' 'ok' 0
check set-double-dash-neg 'set -- -x y; echo "$1 $2"' '-x y' 0
# --- command / type ---
check command-v-keyword 'command -v if' 'if' 0
check command-v-for 'command -v for; echo $?' $'for\n0' 0
check command-V-alias 'alias q="echo q"; command -V q' "q is alias for 'echo q'" 0
check command-V-fn 'fn f() { echo x; }; command -V f' 'f is a shell function' 0
check command-builtin-env 'FOO=bar command env | grep "^FOO="' 'FOO=bar' 0
check command-unknown 'command nosuch-cmd; echo $?' '127' 0 'command not found'
check type-t-fn 'fn f() { echo x; }; type -t f' 'function' 0
check type-t-alias 'alias q="echo q"; type -t q' 'alias' 0
check type-t-missing 'type -t nosuch-cmd; echo $?' '1' 0
check type-noargs 'type; echo $?' '0' 0
check type-multiple2 'type -t echo read sh if' $'builtin\nbuiltin\nfile\nkeyword' 0
# --- eval / source ---
check eval-multiline 'eval "if true; then echo yes; fi"' 'yes' 0
check eval-sets-positional 'eval "set -- x y"; echo "$@"' 'x y' 0
check eval-empty 'eval ""; echo $?' '0' 0
check eval-quotes 'eval "echo '\''a b'\''"' 'a b' 0
check eval-exit 'eval "exit 4"; echo never' '' 4
check source-empty-status 'printf "" > empty.sh; false; . empty.sh; echo $?' '0' 0
check source-args 'printf "echo a=\$1\n" > s.sh; . s.sh hello' 'a=hello' 0
check source-multi 'printf "x=1\n" > a.sh; printf "y=2\n" > b.sh; . a.sh; . b.sh; echo "$x$y"' '12' 0
check source-missing '. nosuch-file.sh; echo $?' '1' 0 'source:'
# --- read ---
check read-prompt 'read -r -p "prompt" x <<< hi; echo $x' 'hi' 0
check read-three 'read x y z <<< "a b c d"; echo "$x|$y|$z"' 'a|b|c d' 0
check read-leading 'read x <<< "   lead"; echo "[$x]"' '[lead]' 0
check read-rs 'printf "a\\tb\\n" | read -rs x; echo "$x"' 'a	b' 0
check read-bad-opt 'read -z x' '' 1 'invalid option'
# --- test / [ / [[ ---
check test-tty 'test -t 0 </dev/null; echo $?' '1' 0
check test-nonzero-fd 'test -t 2; echo $?' '1' 0
check bracket-http '[[ -x /bin/sh && -r /etc/hosts && -w /tmp ]] && echo ok' 'ok' 0
check test-not-eq '[ a != b ] && echo ne' 'ne' 0
check test-int-neg '[ -3 -lt 2 ] && echo lt' 'lt' 0
check bracket-str-empty '[[ -z "" ]] && echo z; [[ -n "" ]] || echo nz' $'z\nnz' 0
check test-chained-or '[ 1 -eq 2 -o 3 -eq 3 ] && echo o' 'o' 0
check test-bang-group '[ ! \( 1 -eq 2 \) ] && echo g' 'g' 0
check bracket-paren-group '[[ ( 1 -eq 2 || 3 -eq 3 ) && -n x ]] && echo yes' 'yes' 0
# --- misc builtins ---
check shift-zero 'set -- a b; shift 0; echo "$@"' 'a b' 0
check export-multiple 'export A=1 B="two words"; sh -c "echo \$A \$B"' '1 two words' 0
check unset-nonexistent 'unset NOSUCH; echo $?' '0' 0
check cd-home 'cd; pwd' "$HOME" 0
check cd-error-msg 'cd /nonexistent-dir-xyz' '' 1 'cd:'
check colon-args ': a b c; echo $?' '0' 0
check trap-multiple "trap 'echo bye' EXIT INT; echo hi" $'hi\nbye' 0
check exit-in-loop 'for x in 1 2 3; do echo $x; [ $x = 2 ] && exit 3; done; echo after' $'1\n2' 3
check set-reset-two 'set -- a b; set -- c; echo "$# $1"' '1 c' 0
check alias-define 'alias a="echo one"; alias' "alias a='echo one'" 0
check unalias-define 'alias a="echo one"; unalias a; alias' '' 0
check help-builtin 'help | grep -c "rsh quick reference"' '1' 0
# --- CLI/script ---
check dash-c-zero 'echo $0' 'rsh' 0
printf 'echo one\nexit 3\necho two\n' > "$WORK/exit.rsh"
out=$(cd "$WORK" && "$R" exit.rsh </dev/null 2>"$WORK/.err"); rc=$?
if [ "$out" = "one" ] && [ "$rc" = 3 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' script-exit-mid "$rc" "$out" "$(cat "$WORK/.err")"; fi
printf '#!/usr/bin/env rsh\n# comment\n\necho ok\n' > "$WORK/she2.rsh"; chmod +x "$WORK/she2.rsh"
out=$("$WORK/she2.rsh" 2>"$WORK/.err"); rc=$?
if [ "$out" = "ok" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' shebang-comments "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$(printf 'echo via-stdin\n' | "$R" 2>"$WORK/.err"); rc=$?
if [ "$out" = "via-stdin" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' stdin-script "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$("$R" -c "" 2>"$WORK/.err"); rc=$?
if [ "$out" = "" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' empty-c "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$("$R" -c "false" 2>"$WORK/.err"); rc=$?
if [ "$out" = "" ] && [ "$rc" = 1 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' c-false "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$("$R" --version 2>"$WORK/.err"); rc=$?
# Compared against the repo's VERSION file so a version bump cannot break it.
want=$(cat "$root/VERSION" 2>/dev/null | tr -d '[:space:]')
if [[ "$out" == "rsh $want"* ]] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' version "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$("$R" --bogus 2>"$WORK/.err"); rc=$?
if [ "$rc" = 2 ] && grep -q "unknown option" "$WORK/.err"; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' bad-option "$rc" "$out" "$(cat "$WORK/.err")"; fi
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
