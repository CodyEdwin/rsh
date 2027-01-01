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

# --- 1.6: arrays, introspection, options ---
diff_case 'a=(1 2 3); echo "${#a[@]} ${a[1]} ${a[@]} ${a[*]}"'
diff_case 'a=(x y); a+=(z); a[1]=Q; echo "${a[@]}"'
diff_case 'a=(x y z); unset "a[1]"; echo "${a[@]}|${!a[@]}|${#a[@]}"'
diff_case 'a=("p q" r); for e in "${a[@]}"; do echo "[$e]"; done'
diff_case 'a=(a b c d); echo "${a[@]:1:2}"'
diff_case 'a=(one two); echo "${a[@]/o/O}"'
diff_case 'a=(aa ab); echo "${a[@]#a} ${a[@]%b}"'
diff_case 'a=(); echo "[${a[@]}][${#a[@]}]"'
diff_case 'a=(1 2 3); echo "${a[-1]}"'
diff_case 'a=(x y); a[4]=z; echo "${!a[@]}|${#a[@]}"'
diff_case 'declare -A m; m[k]=v; m["a b"]=w; echo "${#m[@]} ${m[k]} ${m[a b]}"'
diff_case 'declare -A m; m[k]=v; unset "m[k]"; echo "[${m[k]}][${#m[@]}]"'
diff_case 'declare -A m; m[a]=1; m[b]=2; for k in "${!m[@]}"; do echo "$k=${m[$k]}"; done | sort'
diff_case 'printf "p q r\n" | { read -a xs; echo "${#xs[@]} ${xs[2]}"; }'
diff_case 'f() { local -a l=(m n); echo "${l[@]}"; }; f'
diff_case 'a=([1]=x [3]=y); echo "${!a[@]}|${a[@]}"'
diff_case 'b=(p [2]=q r); echo "${!b[@]}|${b[@]}"'
diff_case 'a=([5]=x p q); echo "${!a[@]}|${a[@]}"'
diff_case 'a=(p [0]=q r); echo "${!a[@]}|${a[@]}"'
diff_case 'a=([1]=x); a+=([3]=z); echo "${!a[@]}|${a[@]}"'
diff_case 'a=([1]=x); a+=(p q); echo "${!a[@]}|${a[@]}"'
diff_case 'a=("[1]=x"); echo "${!a[@]}|${a[0]}"'
diff_case 'n=2; a=([n]=x); echo "${!a[@]}|${a[2]}"'
diff_case 'a=([1]=x [1]+=y); echo "${!a[@]}|${a[1]}"'
diff_case 'a=([1]=x [3]=y); echo "${a[*]:1}|${a[*]:2}|${a[*]:3}|${a[*]:4}"'
diff_case 'a=([1]=x [3]=y); echo "${a[*]:1:1}|${a[*]:2:1}"'
diff_case 'a=([1]=x [3]=y); echo "${a[*]: -1}"'
diff_case 'a=(p q r); unset "a[1]"; echo "${a[*]:0}|${a[*]:1}|${a[*]:2}"'
diff_case 'declare -A m; m=([k]=v [j]=w); echo "${#m[@]} ${m[k]} ${m[j]}"'
diff_case 'declare -A m; m=([k]=v); m+=([z]=q); echo "${#m[@]} ${m[k]} ${m[z]}"'
diff_case 'declare -A m; m=([k]=v); m=([k]=q); echo "${#m[@]} ${m[k]}"'
diff_case 'declare -A m; m=([k]=v); m=([k]+=q); echo "${m[k]}"'
diff_case 'declare -A m; m=([k]=v); m+=([k]+=q); echo "${m[k]}"'
diff_case 'declare -A m; m=(["a b"]=x); echo "${#m[@]} ${m[a b]}"'
diff_case 'declare -A m; m=([k]=); echo "${#m[@]} [${m[k]}]"'
diff_case 'declare -A m; m=(k v); echo "${#m[@]} ${m[k]}"'
diff_case 'declare -a d=([2]=v); echo "${!d[@]}|${d[2]}"'
diff_case 'false | true; echo "${PIPESTATUS[@]} $?"'
diff_case 'echo hi | grep -q nope; echo "${PIPESTATUS[@]}"'
diff_case 'set -o pipefail; false | true; echo "${PIPESTATUS[@]} $?"'
diff_case '! false; echo "${PIPESTATUS[@]} $?"'
diff_case 'echo 1
echo $LINENO'
diff_case 'echo top $LINENO
if true; then
  echo body $LINENO
fi'
diff_case 'for i in 1; do
  echo $LINENO
done'
diff_case 'f() {
  echo $LINENO
}
f'
diff_case 'f() { echo "${FUNCNAME[0]}"; }; f'
diff_case 'set -f; case $- in *f*) echo has-f;; *) echo no-f;; esac; set +f; case $- in *f*) echo still;; *) echo cleared;; esac'
diff_case 'set -C; case $- in *C*) echo has-C;; *) echo no-C;; esac; set +C; case $- in *C*) echo still;; *) echo cleared;; esac'
diff_case 'echo a; echo b > /dev/null'
diff_case 'set -f; case a* in "a*") echo literal;; esac'

# --- 1.7: traps, case fallthrough, bash parameter transforms ---
diff_case 'X=a; X+=b; echo $X'
diff_case 'unset N; N+=v; echo $N'
diff_case 'v=abc; echo "${v^^} ${v^}"'
diff_case 'v=ABC; echo "${v,,} ${v,}"'
diff_case 'v=abc; echo "${v^^[b]}"'
diff_case 'v="a b"; echo "${v@Q}"'
diff_case 'v="a b"; echo "${v@U} ${v@L} ${v@u}"'
diff_case 'v=ab; echo "${v@A}"'
diff_case "v='a\\tb'; echo \"\${v@E}\""
diff_case 'case a in a) echo one;; b) echo two;; esac'
diff_case 'case a in a) echo one;& b) echo two;; esac'
diff_case 'case a in a) echo one;& z) echo two;; esac'
diff_case 'case a in a) echo one;;& a*) echo two;; esac'
diff_case 'case a in a) echo one;;& z*) echo two;; esac'
diff_case 'case a in a) echo 1;& b) echo 2;& c) echo 3;; esac'
diff_case 'case a in a) false;; esac; echo $?'
diff_case 'case a in z) false;; esac; echo $?'
diff_case "trap '' USR1; trap -p USR1"
diff_case "trap 'echo hi' USR1; trap -p USR1"
diff_case "trap 'echo x' USR1; trap 'echo y' USR1; trap -p USR1"
diff_case "trap '' INT; trap -p INT"
diff_case "trap 'echo hi' BOGUS; echo \$?"
diff_case "trap -p BOGUS; echo \$?"
diff_case 'false; trap -p USR1; echo $?'
diff_case "trap 'echo bye' EXIT; echo main"
diff_case "trap 'echo at=\$?' EXIT; exit 3"
diff_case "trap 'echo hi' usr1; trap -p usr1"
diff_case "trap 'echo hi' 10; trap -p 10"
diff_case 'trap -l'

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
