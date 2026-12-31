#!/usr/bin/env bash
root=$(cd "$(dirname "$0")/../.." && pwd); cd "$root" || exit 1
root=$(cd "$(dirname "$0")/../.." && pwd); R=${RSH:-$root/target/debug/rsh}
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
# --- command substitution / arithmetic ---
check sub-basic 'echo $(echo hi)' 'hi' 0
check sub-split 'printf "[%s]" $(printf "a b")' '[a][b]' 0
check sub-quoted 'printf "[%s]" "$(printf "a b")"' '[a b]' 0
check sub-newline-quoted 'echo "$(printf "a\nb")"' $'a\nb' 0
check sub-split-newline 'echo $(printf "a\nb")' 'a b' 0
check sub-nested 'echo $(echo $(echo x))' 'x' 0
check sub-inner-quotes 'echo "outer $(echo "in q")"' 'outer in q' 0
check sub-backtick 'echo `echo back`' 'back' 0
check sub-assign-newline 'x=$(printf "a\nb"); printf "[%s]" "$x"' $'[a\nb]' 0
check sub-empty 'echo $(true)' '' 0
check arith-basic 'echo $((2 + 3 * 4))' '14' 0
check arith-div 'echo $((10/3)) $((10%3)) $((-2+5))' '3 1 3' 0
check arith-cmp 'echo $((1<2 && 3>2)) $((1<<4))' '1 16' 0
check arith-var 'i=5; echo $((i+1)) $(( $i * 2 ))' '6 10' 0
check arith-hex 'echo $((0x10 + 010))' '24' 0
check arith-pow 'echo $((2**10))' '1024' 0
check arith-unary 'echo $((!0)) $((!5)) $((~0))' '1 0 -1' 0
check arith-error-div0 'echo $((1/0))' '' 1 'division'
# --- redirections / heredocs / here-strings ---
check redir-dup 'echo hi 2>&1' 'hi' 0
check redir-dup-ext 'sh -c "echo out; echo err >&2" 2>&1' $'out\nerr' 0
check redir-dup-pipe 'sh -c "echo e >&2" 2>&1 | tr a-z A-Z' 'E' 0
check redir-both 'sh -c "echo o; echo e >&2" &> f; cat f' $'o\ne' 0
check redir-both-append 'sh -c "echo o; echo e >&2" &> f; sh -c "echo p; echo q >&2" &>> f; cat f' $'o\ne\np\nq' 0
check redir-file 'echo x > f; cat f' 'x' 0
check redir-append 'echo a > f; echo b >> f; cat f' $'a\nb' 0
check redir-cmdsub-target 'echo hi > $(echo f); cat f' 'hi' 0
check redir-stdin-file 'printf "%s\n" 1 2 3 > f; wc -l < f' '3' 0
check redir-devnull 'head -c 3 /dev/zero >/dev/null 2>&1; echo $?' '0' 0
check redir-2append 'sh -c "echo e1 >&2" 2>> e; sh -c "echo e2 >&2" 2>> e; cat e' $'e1\ne2' 0
check heredoc-basic $'cat <<EOF\nhello\nEOF' 'hello' 0
check heredoc-expand $'x=42; cat <<EOF\nv=$x $(echo sub) $((1+2)) ${x:-d}\nEOF' 'v=42 sub 3 42' 0
check heredoc-quoted $'x=42; cat <<\'EOF\'\nv=$x $(echo no)\nEOF' 'v=$x $(echo no)' 0
check heredoc-tabs $'cat <<-EOF\n\ttabbed\n\tEOF' 'tabbed' 0
check heredoc-pipe $'cat <<EOF | tr a-z A-Z\nhi\nEOF' 'HI' 0
check heredoc-then-cmd $'cat <<EOF\none\nEOF\necho after' $'one\nafter' 0
check heredoc-json $'cat <<EOF\n{"a": 1} \\{x}\nEOF' '{"a": 1} \{x}' 0
check here-string 'tr a-z A-Z <<< "hi there"' 'HI THERE' 0
check here-string-var 'x=abc; cat <<< "$x"' 'abc' 0
check heredoc-missing-term $'cat <<EOF\nunterminated' '' 1 'heredoc'
check redir-bare '> f' '' 1
# --- prefix env / assignments ---
check env-prefix 'FOO=bar sh -c "echo \$FOO"' 'bar' 0
check env-prefix-multi 'FOO=1 BAR=2 sh -c "echo \$FOO\$BAR"' '12' 0
check env-prefix-env 'FOO=bar env | grep "^FOO="' 'FOO=bar' 0
check env-prefix-quoted 'FOO="a b" sh -c "echo \"\$FOO\""' 'a b' 0
check env-prefix-cmdsub 'FOO=$(echo hi) sh -c "echo \$FOO"' 'hi' 0
check env-prefix-noleak 'FOO=bar sh -c :; echo "[$FOO]"' '[]' 0
check env-prefix-eval 'FOO=bar eval "echo \$FOO"' 'bar' 0
check env-prefix-command 'FOO=bar command sh -c "echo \$FOO"' 'bar' 0
check assign-space $'x=$(printf "a\\nb"); echo "$x"' $'a\nb' 0
check assign-noglob 'x=*.toml; echo "$x"' '*.toml' 0
check assign-quoted 'x="hello world"; echo "$x"' 'hello world' 0
# --- builtins / options ---
check set-e-fail 'set -e; false; echo after' '' 1
check set-e-or 'set -e; false || echo recovered; echo after' $'recovered\nafter' 0
check set-e-and 'set -e; true && false; echo after' '' 1
check set-e-if 'set -e; if false; then :; fi; echo ok' 'ok' 0
check set-e-sub 'set -e; x=$(false); echo after' '' 1
check set-u 'set -u; echo $UNSET_XYZ; echo after' '' 1 'undefined variable'
check set-u-ok 'set -u; x=1; echo $x' '1' 0
check set-u-default 'set -u; echo ${UNSET_XYZ:-fallback}' 'fallback' 0
check pipefail-off 'false | true; echo $?' '0' 0
check pipefail-on 'set -o pipefail; false | true; echo $?' '1' 0
check pipefail-rightmost 'set -o pipefail; sh -c "exit 2" | sh -c "exit 3"; echo $?' '3' 0
check pipefail-mixed 'set -o pipefail; echo hi | grep hi; echo $?' $'hi\n0' 0
check pipefail-builtins 'set -o pipefail; false | echo hi; echo $?' $'hi\n1' 0
check cmd-v-found 'command -v sh; echo $?' $'/usr/bin/sh\n0' 0
check cmd-v-missing 'command -v notfoundxyz; echo $?' '1' 0
check cmd-v-builtin 'command -v echo' 'echo' 0
check cmd-v-alias 'alias hi="echo x"; command -v hi' 'hi' 0
check type-builtin 'type echo' 'echo is a shell builtin' 0
check type-external 'type sh' 'sh is /usr/bin/sh' 0
check type-missing 'type notfoundxyz; echo $?' '1' 0 'not found'
check command-run 'command echo hi' 'hi' 0
check command-pipe 'command printf hi | tr a-z A-Z' 'HI' 0
check eval-basic 'eval "echo hi"' 'hi' 0
check eval-multi 'eval "x=5; echo \$x"' '5' 0
check eval-pipe 'eval "echo hi | tr a-z A-Z"' 'HI' 0
check eval-redir 'eval "printf hi > f"; cat f' 'hi' 0
check source-dot $'printf "ID=arch\\nGREETING=hello\\n" > vars.sh\n. vars.sh; echo "$ID $GREETING"' 'arch hello' 0
check source-builtin 'printf "echo sourced\n" > s.sh; source s.sh' 'sourced' 0
check read-pipe 'echo hi | read x; echo "x=$x"' 'x=hi' 0
check read-multi 'read a b <<< "one two three"; echo "$a|$b"' 'one|two three' 0
check read-raw 'printf "a\\\\nb\\n" | read -r x; echo "$x"' 'a\nb' 0
check read-noraw 'printf "a\\\\nb\\n" | read x; echo "$x"' 'anb' 0
check read-default 'printf "hello\\n" | read; echo "$REPLY"' 'hello' 0
check trap 'trap "echo bye" EXIT; echo hi' $'hi\nbye' 0
check test-file 'test -f /etc/hosts && echo y; [ -d /tmp ] && echo t' $'y\nt' 0
check test-str '[[ abc == a* ]] && echo p; [[ a != b ]] && echo n' $'p\nn' 0
check test-int '[[ 3 -gt 2 && 2 -le 2 ]] && echo i; [ 1 -eq 2 ]; echo $?' $'i\n1' 0
check test-not '[[ ! -f /nope ]] && echo n; [ -z "" ] && echo z; [ -n "x" ] && echo s' $'n\nz\ns' 0
check test-empty '[ ]; echo $?' '1' 0
check test-string-nonempty '[ x ]; echo $?; [ "" ]; echo $?' $'0\n1' 0
check test-lex '[[ a < b ]]; echo $?; [[ b < a ]]; echo $?' $'0\n1' 0
check test-regex '[[ abc =~ ^a ]]; echo $?' '2' 0 'unexpected argument'
# --- compound commands ---
check if-basic 'if [ -f /etc/hosts ]; then echo yes; else echo no; fi' 'yes' 0
check if-elif 'x=3; if [ "$x" -gt 3 ]; then echo big; elif [ "$x" -eq 3 ]; then echo three; else echo small; fi' 'three' 0
check if-status-none 'if false; then :; fi; echo $?' '0' 0
check if-status-body 'if true; then false; fi; echo $?' '1' 0
check if-pipeline-cond 'if echo hi | grep -q hi; then echo ok; fi' 'ok' 0
check if-and-or-cond 'if false || true; then echo ok; fi; if true && false; then echo bad; else echo no; fi' $'ok\nno' 0
check if-neg-cond 'if ! false; then echo ok; fi' 'ok' 0
check if-nested 'x=2; if true; then if [ "$x" = 2 ]; then echo inner; fi; fi' 'inner' 0
check for-list 'for x in a b c; do echo "x=$x"; done' $'x=a\nx=b\nx=c' 0
check for-empty 'for x in ; do echo no; done; echo $?' '0' 0
check for-quoted-sub 'for x in "$(printf "a b")"; do echo "$x"; done' 'a b' 0
check for-split-sub 'for x in $(printf "a b"); do echo "[$x]"; done' $'[a]\n[b]' 0
check for-glob 'touch a.txt b.txt c.md; for f in *.txt; do echo "$f"; done' $'a.txt\nb.txt' 0
check for-status 'for x in a; do false; done; echo $?' '1' 0
check while-basic 'i=0; while [ "$i" -lt 3 ]; do echo $i; i=$((i+1)); done' $'0\n1\n2' 0
check while-status 'while false; do :; done; echo $?' '0' 0
check until-basic 'i=0; until [ "$i" -ge 2 ]; do echo $i; i=$((i+1)); done' $'0\n1' 0
check while-neg 'i=0; while ! [ "$i" -ge 2 ]; do echo $i; i=$((i+1)); done' $'0\n1' 0
check break-continue 'for x in 1 2 3 4; do if [ "$x" = 2 ]; then continue; fi; if [ "$x" = 4 ]; then break; fi; echo $x; done' $'1\n3' 0
check nested-break 'for x in a b; do for y in 1 2; do echo $x$y; break; done; done' $'a1\nb1' 0
check multiline-if $'if [ -f /etc/hosts ]\nthen\n  echo yes\nfi' 'yes' 0
check multiline-for $'for x in a b\ndo\n  echo "$x"\ndone' $'a\nb' 0
check compound-redir 'if true; then echo inside; fi > out; cat out' 'inside' 0
check for-redir 'for x in a b; do echo $x; done > out; cat out' $'a\nb' 0
check heredoc-if $'if cat <<EOF | grep -q hi\nhi\nEOF\nthen echo found; fi' 'found' 0
check if-unterminated 'if true; then echo hi' '' 1 'unterminated'
check case-basic 'case x in a) echo a;; x) echo x;; *) echo other;; esac' 'x' 0
check select-hint 'select x in a; do echo a; done' '' 1 'not supported'
check function-hint 'function f { echo hi; }' '' 1 'not supported'
check stray-fi 'fi' '' 1 'unexpected'
# --- expansions ---
check param-default 'echo ${UNSET:-fallback} ${UNSET:-$HOME}' "fallback $HOME" 0
check param-default-cmd 'echo ${UNSET:-$(echo dyn)}' 'dyn' 0
check param-assign 'echo ${UNSET:=assigned}; echo $UNSET' $'assigned\nassigned' 0
check param-alt 'x=set; echo ${x:+alt} "[${UNSET:+alt}]"' 'alt []' 0
check param-error 'echo ${UNSET:?must be set}' '' 1 'must be set'
check param-len 'x=abc; echo ${#x}' '3' 0
check param-empty-vs-unset 'x=""; echo "[${x-default}][${x:-default}]"' '[][default]' 0
check param-unsupported 'echo ${x^}' '' 1 'unsupported'
check ansi-n 'echo $'"'"'a\nb\tc'"'"'' $'a\nb\tc' 0
check ansi-hex 'echo $'"'"'\x41\x42'"'"'' 'AB' 0
check ansi-octal 'echo $'"'"'\101\102'"'"'' 'AB' 0
check ansi-esc 'printf "%s" $'"'"'\e'"'"' | od -An -tx1 | tr -d " "' '1b' 0
check tilde 'echo ~ ~/x' "$HOME $HOME/x" 0
check dollar-q 'echo $?; true; echo $?' $'0\n0' 0
check dollar-status 'sh -c "exit 3"; echo $?' '3' 0
check glob-quote 'echo "*.toml"' '*.toml' 0
check glob-unmatched 'echo no-such-*.zzz' 'no-such-*.zzz' 0
# --- scripts / positional / CLI ---
printf 'echo "arg1=$1 count=$# all=$@"\n' > "$WORK/args.sh"
out=$("$R" "$WORK/args.sh" one two 2>"$WORK/.err"); rc=$?
if [ "$out" = "arg1=one count=2 all=one two" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' positional "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$(printf 'set -- a b c\necho "1=$1 2=$2 #=$# @=$@"\n' > "$WORK/pos.sh"; "$R" "$WORK/pos.sh" 2>"$WORK/.err"); rc=$?
if [ "$out" = "1=a 2=b #=3 @=a b c" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' set-positional "$rc" "$out" "$(cat "$WORK/.err")"; fi
out=$(printf 'echo stdin-script\n' | "$R" 2>"$WORK/.err"); rc=$?
if [ "$out" = "stdin-script" ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] err=[%s]\n' stdin-mode "$rc" "$out" "$(cat "$WORK/.err")"; fi
check exit-status 'exit 7' '' 7
check notfound-status 'notacommand-xyz; echo $?' '127' 0 'command not found'
check syntax-error 'echo $(echo' '' 1 'unclosed'
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
