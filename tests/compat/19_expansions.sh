#!/usr/bin/env bash
# Case fallthrough (`;&`, `;;&`) and bash parameter transformations
# (`${v^}` `${v^^}` `${v,}` `${v,,}`, `${v@Q}` `${v@U}` `${v@L}` `${v@u}`
# `${v@E}` `${v@A}` — every expectation below was taken from bash).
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

# --- case arm terminators (`;;`, `;&`, `;;&`) ---
check case-break-basic 'case a in a) echo one;; b) echo two;; esac' 'one' 0
check case-break-nomatch 'case z in a) echo one;; esac; echo st=$?' 'st=0' 0
# `;&` runs the *next* arm body without testing its pattern.
check case-fallthrough 'case a in a) echo one;& b) echo two;; esac' $'one\ntwo' 0
check case-fallthrough-nomatch 'case a in a) echo one;& z) echo two;; esac' $'one\ntwo' 0
check case-fallthrough-chain 'case a in a) echo 1;& b) echo 2;& c) echo 3;; esac' $'1\n2\n3' 0
check case-fallthrough-to-default 'case a in a) echo one;& *) echo def;; esac' $'one\ndef' 0
# `;&` on the last arm has nothing left to fall into; a missing `esac` is a
# syntax error (rsh reports status 1 for that, `rsh -n` uses 2).
check case-fallthrough-missing-esac 'case a in a) echo one;&' '' 1
check case-fallthrough-last-arm 'case a in a) echo one;;& b) echo two;; esac' 'one' 0
# `;;&` keeps testing later patterns instead of falling through blindly.
check case-retest-match 'case a in a) echo one;;& a*) echo two;; esac' $'one\ntwo' 0
check case-retest-nomatch 'case a in a) echo one;;& z*) echo two;; esac' 'one' 0
check case-retest-default 'case a in a) echo one;;& *) echo def;; esac' $'one\ndef' 0
check case-retest-chain 'case ab in a*) echo 1;;& *b) echo 2;;& ab) echo 3;; esac' $'1\n2\n3' 0
check case-retest-skips-untested 'case x in x) echo one;;& y) echo two;;& x) echo three;; esac' $'one\nthree' 0
# The arm body decides the status; a missing match is 0.
check case-status-body 'case a in a) false;; esac; echo st=$?' 'st=1' 0
check case-status-fallthrough 'case a in a) false;& b) true;; esac; echo st=$?' 'st=0' 0
check case-status-retest 'case a in a) false;;& z) echo z;; esac; echo st=$?' 'st=1' 0
# Fallthrough inside a loop and a function still works.
check case-fallthrough-in-loop 'for x in a b; do case $x in a) echo A;& *) echo end;; esac; done' $'A\nend\nend' 0
check case-fallthrough-in-fn 'f() { case $1 in a) echo A;& *) echo end;; esac; }; f a' $'A\nend' 0
# Nested case with fallthrough in the inner arm only.
check case-nested-fallthrough 'case a in a) case b in b) echo in;& *) echo out;; esac;; esac' $'in\nout' 0

# --- case modification: ${v^} ${v^^} ${v,} ${v,,} ---
check case-upper-first 'v=abc; echo ${v^}' 'Abc' 0
check case-upper-all 'v=abc; echo ${v^^}' 'ABC' 0
check case-lower-first 'v=ABC; echo ${v,}' 'aBC' 0
check case-lower-all 'v=ABC; echo ${v,,}' 'abc' 0
check case-upper-mixed 'v=aBcD; echo ${v^^}' 'ABCD' 0
check case-lower-mixed 'v=aBcD; echo ${v,,}' 'abcd' 0
check case-upper-first-already 'v=Abc; echo ${v^}' 'Abc' 0
check case-lower-first-already 'v=aBC; echo ${v,}' 'aBC' 0
check case-upper-unset 'echo "[${u^^}]"' '[]' 0
check case-lower-unset 'echo "[${u,,}]"' '[]' 0
check case-upper-empty 'v=; echo "[${v^^}]"' '[]' 0
check case-upper-digits 'v=a1b2; echo ${v^^}' 'A1B2' 0
check case-upper-punct 'v="a-b c"; echo "${v^^}"' 'A-B C' 0
check case-upper-quoted 'v=abc; echo "pre-${v^^}-post"' 'pre-ABC-post' 0
# A character-set pattern restricts which characters change.
check case-upper-set 'v=abc; echo ${v^^[b]}' 'aBc' 0
check case-upper-set-two 'v=abc; echo ${v^^[bc]}' 'aBC' 0
check case-upper-set-space 'v="a b c"; echo "${v^^[a ]}"' 'A b c' 0
check case-lower-set 'v=ABC; echo ${v,,[AB]}' 'abC' 0
# A non-matching pattern leaves the value alone.
check case-upper-nomatch 'v=abc; echo ${v^^z}' 'abc' 0
# In a parameter for-loop / array element the transform applies per element.
check case-upper-array 'a=(ab cd); for e in "${a[@]}"; do echo "${e^^}"; done' $'AB\nCD' 0

# --- parameter transformations: ${v@Q} ${v@U} ${v@L} ${v@u} ${v@E} ${v@A} ---
check at-q-plain 'v=ab; echo ${v@Q}' "'ab'" 0
check at-q-space 'v="a b"; echo "${v@Q}"' "'a b'" 0
check at-q-apostrophe "v=\"it's\"; echo \"\${v@Q}\"" "'it'\\''s'" 0
check at-q-empty 'v=; echo "[${v@Q}]"' "['']" 0
check at-q-unset 'echo "[${u@Q}]"' "['']" 0
check at-u 'v="a b"; echo "${v@U}"' 'A B' 0
check at-u-mixed 'v=aBc; echo "${v@U}"' 'ABC' 0
check at-l 'v="A B"; echo "${v@L}"' 'a b' 0
check at-l-mixed 'v=aBc; echo "${v@L}"' 'abc' 0
check at-cap 'v="a b"; echo "${v@u}"' 'A b' 0
check at-a 'v=ab; echo ${v@A}' "v='ab'" 0
check at-a-space 'v="a b"; echo "${v@A}"' "v='a b'" 0
check at-e-tabs "v=\$(printf 'a\\\\tb'); echo \"\${v@E}\"" 'a	b' 0
check at-nested 'v=ab; echo "x${v@U}y"' 'xABy' 0
# An unsupported @ operator teaches rather than passing text through.
check at-unsupported 'v=ab; echo ${v@Z}' '' 1 'unsupported parameter transformation'
check at-unsupported-hint 'v=ab; echo ${v@Z}' '' 1 'bash -c'
# The attribute operator reports the export flag.
check at-a-attr-export 'export v=1; echo "[${v@a}]"' '[x]' 0
check at-a-attr-plain 'v=1; echo "[${v@a}]"' '[]' 0

echo "expansions: pass=$pass fail=$fail"
[ "$fail" = 0 ]
