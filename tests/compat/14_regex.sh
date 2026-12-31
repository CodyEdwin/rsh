#!/usr/bin/env bash
# `[[ str =~ regex ]]` POSIX ERE and BASH_REMATCH.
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

# --- matching ---
check basic-match '[[ abc =~ b ]] && echo match || echo no' 'match' 0
check basic-nomatch '[[ abc =~ z ]] && echo match || echo no' 'no' 0
check status-match '[[ abc =~ b ]]; echo $?' '0' 0
check status-nomatch '[[ abc =~ z ]]; echo $?' '1' 0
check anchored '[[ abc =~ ^a.c$ ]] && echo match' 'match' 0
check anchored-fail '[[ abd =~ ^a.c$ ]] || echo no' 'no' 0
check alternation '[[ bar42 =~ ^(foo|bar)[0-9]+$ ]] && echo yes' 'yes' 0
check class '[[ 5 =~ [0-9] ]] && echo digit' 'digit' 0
check class-negative '[[ a =~ [^a] ]] || echo no' 'no' 0
check empty-pattern '[[ "" =~ ^$ ]] && echo empty' 'empty' 0
check substring '[[ abcdef =~ bcd ]] && echo mid' 'mid' 0
check variable-rhs 'p="^a.c$"; [[ abc =~ $p ]] && echo var' 'var' 0
check variable-lhs 'x=abc; [[ $x =~ ^(a)(b) ]] && echo "${BASH_REMATCH[1]}${BASH_REMATCH[2]}"' 'ab' 0
check escaped-plus '[[ "a+b" =~ a\+b ]] && echo literal' 'literal' 0
check escaped-dot '[[ "axb" =~ a\.b ]] || echo no; [[ "a.b" =~ a\.b ]] && echo yes' $'no\nyes' 0
check negation '[[ ! abc =~ z ]] && echo neg' 'neg' 0
check in-if 'if [[ abc =~ ^a ]]; then echo ifok; fi' 'ifok' 0
check in-while 'i=0; while [[ $i -lt 1 ]]; do echo once; i=1; done' 'once' 0
check with-other-and '[[ abc =~ b && abc =~ c ]] && echo both' 'both' 0
check with-other-or '[[ abc =~ z || abc =~ c ]] && echo or' 'or' 0
check bracket-regex '[[ abc =~ [a-c]+ ]] && echo range' 'range' 0
check brace-regex '[[ aaab =~ ^a{3}b$ ]] && echo brace' 'brace' 0
check quoted-rhs-literal '[[ "axb" =~ "a.b" ]] || echo no; [[ "a.b" =~ "a.b" ]] && echo yes' $'no\nyes' 0
check quoted-space-regex '[[ "foo bar" =~ "foo bar" ]] && echo space' 'space' 0
check quoted-bracket-literal '[[ abc =~ "[" ]]; echo $?' '1' 0
check single-quoted-rhs "[[ 'a.b' =~ 'a.b' ]] && echo lit; [[ axb =~ 'a.b' ]] || echo no" $'lit\nno' 0

# --- BASH_REMATCH ---
check rematch-full '[[ abc =~ ^(a)(b)(c)$ ]]; echo "${BASH_REMATCH[0]}"' 'abc' 0
check rematch-groups '[[ abc =~ ^(a)(b)(c)$ ]]; echo "${BASH_REMATCH[1]}|${BASH_REMATCH[2]}|${BASH_REMATCH[3]}"' 'a|b|c' 0
check rematch-count '[[ abc =~ ^(a)(b)(c)$ ]]; echo "${#BASH_REMATCH[@]}"' '4' 0
check rematch-group-len '[[ abc =~ ^(ab)(c)$ ]]; echo "${#BASH_REMATCH[1]}"' '2' 0
check rematch-unmatched-group '[[ abc =~ (x)?(b) ]]; echo "0=[${BASH_REMATCH[0]}] 1=[${BASH_REMATCH[1]}] 2=[${BASH_REMATCH[2]}] n=${#BASH_REMATCH[@]}"' '0=[b] 1=[] 2=[b] n=3' 0
check rematch-alternation '[[ abc =~ (a)|(z) ]]; echo "1=[${BASH_REMATCH[1]}] 2=[${BASH_REMATCH[2]}]"' '1=[a] 2=[]' 0
check rematch-cleared-on-nomatch '[[ abc =~ (b) ]]; echo "n=${#BASH_REMATCH[@]} 0=${BASH_REMATCH[0]}"; [[ abc =~ z ]]; echo "n=${#BASH_REMATCH[@]} 0=[${BASH_REMATCH[0]}]"' $'n=2 0=b\nn=0 0=[]' 0
check rematch-at '[[ abc =~ (a)(b) ]]; echo "${BASH_REMATCH[@]}"' 'ab a b' 0
check rematch-last-evaluated '[[ abc =~ b && abc =~ c ]]; echo "${BASH_REMATCH[0]}"' 'c' 0
check rematch-or '[[ abc =~ z || abc =~ c ]]; echo "${BASH_REMATCH[0]}"' 'c' 0
check rematch-function 'f() { [[ abc =~ (b) ]]; echo "${BASH_REMATCH[1]}"; }; f; echo "${BASH_REMATCH[1]}"' $'b\nb' 0
check rematch-subshell '[[ abc =~ (b) ]]; (echo "${BASH_REMATCH[1]}"; [[ xyz =~ (y) ]]; echo "${BASH_REMATCH[1]}"); echo "${BASH_REMATCH[1]}"' $'b\ny\nb' 0
check rematch-not-matched-by-other-test '[[ abc =~ (b) ]]; [[ -n abc ]]; echo "${BASH_REMATCH[1]}"' 'b' 0
check rematch-after-regular-glob '[[ abc == a* ]]; if [ -z "${BASH_REMATCH[0]}" ]; then echo none; fi' 'none' 0

# --- invalid regex / missing operands ---
check_fail bad-unmatched '[[ abc =~ ( ]]' 'regex'
check_fail bad-unmatched-bracket '[[ abc =~ [ ]]' 'regex'
check_fail bad-badrpt '[[ abc =~ * ]]' 'regex'
check_fail bad-missing-rhs '[[ abc =~ ]]' 'right operand'
check_fail bad-single-bracket '[ abc =~ b ]' 'unknown operator'

echo "regex: pass=$pass fail=$fail"
[ "$fail" = 0 ]
