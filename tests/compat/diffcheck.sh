#!/usr/bin/env bash
# Differential + corpus + malformed-input checks.
# Compares rsh against bash for a curated set of commands over the supported
# subset, and verifies malformed inputs fail quickly without panics/hangs.
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
RSH=${RSH:-$root/target/debug/rsh}
case "$RSH" in
    /*) ;;
    *) RSH="$(cd "$(dirname "$RSH")" && pwd)/$(basename "$RSH")" ;;
esac
pass=0
fail=0

diff_case() {
    local code="$1"
    local d1 d2 out1 out2 rc1 rc2
    d1=$(mktemp -d)
    d2=$(mktemp -d)
    out1=$(cd "$d1" && bash -c "$code" </dev/null 2>/dev/null)
    rc1=$?
    out2=$(cd "$d2" && "$RSH" -c "$code" </dev/null 2>/dev/null)
    rc2=$?
    rm -rf "$d1" "$d2"
    if [ "$out1" != "$out2" ] || [ "$rc1" != "$rc2" ]; then
        fail=$((fail + 1))
        printf 'DIFF FAIL rc=%s/%s code=%q\n  bash=[%s]\n  rsh =[%s]\n' \
            "$rc1" "$rc2" "$code" "$out1" "$out2"
    else
        pass=$((pass + 1))
    fi
}

# --- Curated differential corpus (must match bash) ---
diff_case 'echo hello world'
diff_case 'printf "%s=%s\n" a 1 b 2'
diff_case 'x=5; echo $((x * 2 + 1))'
diff_case 'echo "a  b" | wc -w'
diff_case 'echo "$(printf "x\ny\n" | sort -r)"'
diff_case 'echo "a\nb"'
diff_case 'echo "a\$b"'
diff_case 'x=hello; case $x in h*) echo H;; *) echo other;; esac'
diff_case 'for x in 1 2 3; do if [ $x = 2 ]; then continue; fi; echo $x; done'
diff_case 'i=0; while [ $i -lt 3 ]; do echo $i; i=$((i+1)); done'
diff_case 'case b in a|b) echo ab;; esac'
diff_case 'v=file.tar.gz; echo "${v%.gz} ${v%%.*} ${v#*.} ${v##*.}"'
diff_case 'v=abcdef; echo "${v:2:3} ${v: -2}"'
diff_case 'v="foo bar foo"; echo "${v/foo/X} ${v//foo/X}"'
diff_case 'x=; echo "[${x:-default}]"'
diff_case 'printf "a\nb\nc\n" | grep -v b | head -1'
diff_case 'printf "b\na\nb\n" | sort | uniq -c | wc -l'
diff_case 'if echo hi | grep -q hi; then echo found; fi'
diff_case '! false; echo $?'
diff_case 'set -o pipefail; false | true; echo $?'
diff_case 'false | true; echo $?'
diff_case 'cat <<EOF
line $((1+2))
EOF'
diff_case 'tr a-z A-Z <<< "hi there"'
diff_case 'read a b <<< "one two three"; echo "$a|$b"'
diff_case 'type -t sh echo'
diff_case 'command -v sh >/dev/null && echo have'
diff_case 'printf "x" > f; printf "y" >> f; cat f'
diff_case 'sh -c "echo o; echo e >&2" > f 2>&1; sort f'
diff_case 'sh -c "echo o; echo e >&2" 2>/dev/null'
diff_case 'for f in *.txt; do echo "$f"; done'
diff_case 'grep "foo\|bar" <<< "foo"'
diff_case 'eval "x=3; echo \$x"'
diff_case 'set -- a b c; shift; echo "$# $@"'
diff_case 'true && echo y || echo n'

# --- Malformed inputs: must fail quickly, never panic/hang ---
bad=(
    'echo "unterminated'
    "echo 'unterminated"
    'echo $(echo'
    'echo ${x'
    'echo $((1+2'
    'echo `echo'
    'if true; then echo'
    'for x in a; do echo $x'
    'while true; do break'
    'case x in a) echo a'
    'cat <<EOF'
    'echo hi |'
    'echo hi &&'
    'echo hi >'
    'echo hi 3> f'
    '[[ a =~ ( ]]'
    'select x in a; do echo a; done'
)
for code in "${bad[@]}"; do
    out=$(timeout 5 "$RSH" -c "$code" </dev/null 2>&1)
    rc=$?
    if [ "$rc" = 0 ] || [ "$rc" = 124 ] || [[ "$out" == *panicked* ]]; then
        fail=$((fail + 1))
        printf 'MALFORMED FAIL rc=%s code=%q out=[%s]\n' "$rc" "$code" "$out"
    else
        pass=$((pass + 1))
    fi
done

echo "DIFF PASS=$pass FAIL=$fail"
[ "$fail" = 0 ]
