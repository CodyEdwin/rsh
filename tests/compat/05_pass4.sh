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
# --- quoting ---
check sq-spaces "printf '[%s]' 'a  b'" '[a  b]' 0
check dq-spaces "printf '[%s]' \"a  b\"" '[a  b]' 0
check esc-space 'printf "[%s]" a\ b' '[a b]' 0
check esc-backslash 'printf "%s" a\\b' 'a\b' 0
check dq-esc-both 'echo "a\"b\\c"' 'a"b\c' 0
check sq-escape-concat "echo 'it'\\''s'" "it's" 0
check dq-var-punct 'x=world; echo "hello $x!"' 'hello world!' 0
check dq-digit-var 'echo "price: $5"' 'price: ' 0
check sq-no-expand "echo '\$5'" '$5' 0
check dq-esc-dollar 'echo "\$x"' '$x' 0
check dq-cmdsub-spaces 'echo "$(echo "a b")"' 'a b' 0
check dq-multiline $'echo "multi\nline"' $'multi\nline' 0
check ansi-tab "printf '%s\\n' \$'a\\tb'" $'a\tb' 0
check ansi-backslash "printf '[%s]' \$'\\\\'" '[\]' 0
check dq-ending-backslash 'echo "ending\\"' 'ending\' 0
check quote-mixed-concat 'echo "a b"c"d e"' 'a bcd e' 0
check dq-empty-var 'x=; echo "a${x}b"' 'ab' 0
check backtick-split 'printf "[%s]" `echo "a b"`' '[a][b]' 0
check quoted-empty-cmdsub 'printf "[%s]" "$(true)"' '[]' 0
check quoted-preserve-spaces 'echo "$(printf "  ") |"' '   |' 0
check dollar-end 'echo foo$' 'foo$' 0
check ansi-unicode "echo \$'\\u00e9'" 'é' 0
check ansi-hex2 "echo \$'\\x7a'" 'z' 0
check dq-escaped-newline $'echo "a\\\nb"' 'ab' 0
check sq-multiline $'printf "[%s]" \'a\nb\'' $'[a\nb]' 0
# --- parameter expansion ---
check param-default-spaces 'echo ${UNSET:-a b}' 'a b' 0
check param-plus-colon 'x=set; echo "${x:+yes}|${x:+}"; x=; echo "${x:+yes}|${x-yes}|${UNSET-yes}"' $'yes|\n||yes' 0
check param-assign-persist 'echo "${UNSET:=v}" "$UNSET"' 'v v' 0
check param-assign-nocolon 'x=; echo "${x=v}|${x}"' '|' 0
check param-question 'echo ${UNSET:?oops}' '' 1 'oops'
check param-len-empty 'x=; echo ${#x}' '0' 0
check param-nested 'echo ${UNSET:-${OTHER:-fallback}}' 'fallback' 0
check param-nested-set 'OTHER=inner; echo ${UNSET:-${OTHER:-fallback}}' 'inner' 0
check param-nested-quoted 'OTHER=inner; echo "${UNSET:-"x ${OTHER}"}"' 'x inner' 0
check param-remove 'x=foobar; echo "${x#foo}|${x%bar}|${x##*o}|${x%%o*}"' 'bar|foo|bar|f' 0
check param-bad-indirect 'echo ${!x}' '' 1 'invalid'
check param-slice 'x=abcdef; echo "${x:2:3}|${x: -2}|${x:1:-1}"' 'cde|ef|bcde' 0
check param-dollar-brace-literals 'x=abc; echo "${x}def"' 'abcdef' 0
check param-unclosed 'echo ${x' '' 1 'unclosed'
# --- arithmetic ---
check arith-nested-arith 'echo $((1 + $((2 * 3))))' '7' 0
check arith-brace-var 'x=2; echo $(( ${x} + 1 ))' '3' 0
check arith-cond 'echo $((5 > 3)) $((2 == 2)) $((3 != 4))' '1 1 1' 0
check arith-logical 'echo $((1 && 0)) $((0 || 3))' '0 1' 0
check arith-unsigned-like 'echo $(( 0xFF )) $(( 077 ))' '255 63' 0
check arith-nested-cmdsub 'echo $(( $(echo 2) * $(echo 3) ))' '6' 0
check arith-mod 'echo $((17 % 5))' '2' 0
check arith-parens-deep 'echo $(( ((((1+2)))) ))' '3' 0
check arith-cmdsub-empty 'echo $(( $(true) + 1 ))' '1' 0
# --- globs / tilde ---
check glob-sorted 'touch b.txt a.txt c.txt; echo *.txt' 'a.txt b.txt c.txt' 0
check glob-qmark 'touch a1.txt b2.txt; echo ?1.txt' 'a1.txt' 0
check glob-class2 'touch ax.txt bx.txt cx.txt; echo [ab]x.txt' 'ax.txt bx.txt' 0
check glob-escaped 'touch a.txt; echo \*.txt' '*.txt' 0
check glob-nomatch 'echo nomatch-*.zzz' 'nomatch-*.zzz' 0
check tilde-quoted "echo '~' \"~\"" '~ ~' 0
check tilde-path 'PATH=~/bin:$PATH; echo "$PATH" | grep -q "^$HOME/bin:" && echo yes' 'yes' 0
check tilde-in-heredoc $'cat <<EOF\n~/x\nEOF' '~/x' 0
# --- heredoc expansion ---
check heredoc-backslash-n $'cat <<EOF\na\\nb\nEOF' 'a\nb' 0
check heredoc-blank-lines $'cat <<EOF\n\nx\n\nEOF' $'\nx' 0
check heredoc-escapes $'cat <<EOF\n\\$x \\`hi\\` \\\\\nEOF' '$x `hi` \' 0
check heredoc-quoted-marker $'cat <<\'EOF\'\n$x $(echo y) $((1+1))\nEOF' '$x $(echo y) $((1+1))' 0
check herestring-backslash "cat <<< 'a\\nb'" 'a\nb' 0
check cmdsub-pipeline 'echo "$(printf "a\\nb\\n" | tr a-z A-Z)"' $'A\nB' 0
check cmdsub-triple 'echo $(echo $(echo $(echo deep)))' 'deep' 0
check cmdsub-status 'sh -c "exit 2"; x=$(true); echo "$? $x"' '0 ' 0
check cmdsub-quotes 'echo "$(echo "a\"b")"' 'a"b' 0
echo "PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
