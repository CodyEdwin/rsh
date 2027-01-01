#!/usr/bin/env bash
# Malformed-input / prefix-truncation fuzz: every input must terminate quickly
# with a normal exit (no panic, abort or hang).
set -u
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
RSH=${RSH:-$root/target/debug/rsh}
case "$RSH" in
    /*) ;;
    *) RSH="$(cd "$(dirname "$RSH")" && pwd)/$(basename "$RSH")" ;;
esac
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

# Explicit malformed constructs, including new 1.5 syntax.
bad=(
    '' ' ' ';' ';;' '&' '|' '||' '&&'
    'echo "unterminated' "echo 'unterminated" 'echo $'"'"'unterminated'
    'echo $(echo' 'echo ${x' 'echo $((1+2' 'echo `echo'
    'if true; then echo' 'if true; then echo; fi; fi'
    'for x in a; do echo $x' 'while true; do break'
    'case x in a) echo a' 'case x in a) echo a;;'
    'cat <<EOF' 'cat <<EOF
body'
    'echo hi |' 'echo hi &&' 'echo hi ||' 'echo hi >' 'echo hi 3> f'
    '(echo hi' '(echo hi))' '()' '( )' '((echo hi)' '((1+2)'
    '{ echo hi }' '{ echo hi;' '{ ; }' '{ }' '}'
    'f() { echo hi }' 'f() { echo hi;' 'f() {' 'function' 'function f' 'function f {'
    'local x=1' 'return' 'return 1 2' 'unset -f'
    '[[ a =~ ( ]]' '[[ a =~ ]]' '[[ a =~ * ]]' '[[ a =~ [ ]]'
    'cat <()' 'cat <(echo hi' 'echo hi > >(cat'
    'if true; then echo hi |' 'for i in 1; do (echo) |'
    'echo "a $(echo "b)"' 'echo $((1/0))'
    'a=(' 'a=(1 2' 'declare -A m; m[' 'declare -A m; m[k' 'a[1]=' 'a[-]=x'
    'echo "${a[@]"' 'echo "${!a[@]' 'echo "${a[' 'echo "${a[@]:' 'echo "${a[@]/'
    'read -a' 'read -a x <<<' 'local -a' 'declare -A' 'unset "a['
    'set -o' 'set -o bogus' 'set -Z' 'set -x; set -' 'set -fCu'
    'PS4=' 'PS4="${' '2>| f' 'echo hi >|' 'echo hi 3>|' 'rsh --init-config x'
)
fail=0
runs=0
check_one() {
    local code="$1"
    local out rc
    out=$(cd "$WORK" && timeout 2 "$RSH" -c "$code" </dev/null 2>&1); rc=$?
    runs=$((runs + 1))
    if [ "$rc" = 124 ] || [ "$rc" -ge 128 ] || [[ "$out" == *panicked* ]] || [[ "$out" == *"fatal runtime error"* ]]; then
        fail=$((fail + 1))
        printf 'FUZZ FAIL rc=%s code=%q out=[%s]\n' "$rc" "$code" "${out:0:300}"
    fi
}
for code in "${bad[@]}"; do
    check_one "$code"
done

# Prefix truncations of valid feature-rich snippets must also terminate cleanly.
seeds=(
    '(echo one; echo two) | tr a-z A-Z'
    '{ x=1; echo "$x"; } > out; cat out'
    'for i in 1 2; do if [ $i = 2 ]; then echo two; fi; done | wc -l'
    'case x in x) echo matched;; *) echo other;; esac'
    'f() { local x="$1"; return 3; }; f arg || echo failed'
    'if true; then cat <<EOF
hello
EOF
fi'
    'diff <(echo a) <(echo b)'
    '[[ abc =~ ^(a)(b) ]] && echo "${BASH_REMATCH[1]}"'
    'echo "$(cat <(echo nested))" | { read l; echo "$l"; }'
    'while read -r l; do echo "L:$l"; done < <(printf "a\nb\n")'
    'a=(one two three); a+=(four); echo "${#a[@]} ${a[1]} ${a[@]}"'
    'declare -A m; m["k k"]=v; for k in "${!m[@]}"; do echo "$k=${m[$k]}"; done'
    'for e in "${a[@]:1:2}"; do echo "${e//x/X}"; done'
    'printf "p q r\n" | { read -a xs; echo "${#xs[@]}"; }'
    'false | true | false; echo "${PIPESTATUS[@]} $?"'
    'set -x; PS4="[\$LINENO] "; set -f; set -C; echo "$-"; set +x'
    # 1.7: traps, case fallthrough, parameter transforms, append assignment.
    "trap 'echo hi' USR1; trap -p USR1; trap - USR1"
    "trap '' INT; trap -l | head -1; trap -p"
    "trap 'echo at=\$?' EXIT; echo body"
    "trap 'echo hi' BOGUS; trap -p BOGUS"
    'case x in x) echo one;& y) echo two;;& z*) echo three;; esac'
    'v=abc; echo "${v^^} ${v^^[b]} ${v,,} ${v^} ${v,}"'
    'v="a b"; echo "${v@Q} ${v@U} ${v@L} ${v@u} ${v@A}"'
    'X=a; X+=b; echo "$X"; unset N; N+=c; echo "$N"'
)
for seed in "${seeds[@]}"; do
    # Every proper prefix (the full seed is already covered by diffcheck).
    for ((i = 1; i < ${#seed}; i++)); do
        check_one "${seed:0:i}"
    done
done

echo "FUZZ RUNS=$runs FAIL=$fail"
[ "$fail" = 0 ]
