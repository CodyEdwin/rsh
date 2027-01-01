#!/usr/bin/env bash
# Bash-compatible indexed and associative arrays.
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

# --- indexed array literal assignment ---
check assign-literal 'a=(one two three); echo "${a[0]} ${a[2]}"' 'one three' 0
check assign-empty 'a=(); echo "[${a[@]}][${#a[@]}]"' '[][0]' 0
check assign-quoted 'a=("x y" z); echo "${#a[@]}"; printf "[%s]" "${a[@]}"' $'2\n[x y][z]' 0
check assign-append 'a=(one); a+=(two three); echo "${a[@]}"' 'one two three' 0
check assign-append-empty 'a=(); a+=(x); echo "${a[@]}"' 'x' 0
check assign-append-scalar 'a=one; a+=(two); echo "${a[@]}"' 'one two' 0
check assign-expand 'x=hi; a=($x "$x"); echo "${#a[@]}"' '2' 0
check assign-subscript 'a=(x y z); a[1]=Q; echo "${a[@]}"' 'x Q z' 0
check assign-past-end 'a=(x y); a[4]=z; echo "${!a[@]}|${#a[@]}"' '0 1 4|3' 0
check assign-negative 'a=(x y); a[-1]=Z; echo "${a[@]}"' 'x Z' 0
check assign-append-elem 'a=(x y); a[1]+=Z; echo "${a[@]}"' 'x yZ' 0
check assign-arith-index 'a=(x y z); i=1; a[i]=Q; echo "${a[@]}"' 'x Q z' 0
check assign-arithmetic-index 'a=(x y z); a[1+1]=Q; echo "${a[@]}"' 'x y Q' 0

# --- subscripted literal elements: a=([1]=x [3]=y) ---
check literal-subscript 'a=([1]=x [3]=y); echo "${!a[@]}|${a[@]}"' '1 3|x y' 0
check literal-subscript-mixed 'b=(p [2]=q r); echo "${!b[@]}|${b[@]}"' '0 2 3|p q r' 0
check literal-subscript-gap 'a=([5]=x p q); echo "${!a[@]}|${a[@]}"' '5 6 7|x p q' 0
check literal-subscript-replaces 'a=(p [0]=q r); echo "${!a[@]}|${a[@]}"' '0 1|q r' 0
check literal-subscript-append 'a=([1]=x); a+=([3]=z); echo "${!a[@]}|${a[@]}"' '1 3|x z' 0
check literal-subscript-append-plain 'a=([1]=x); a+=(p q); echo "${!a[@]}|${a[@]}"' '1 2 3|x p q' 0
check literal-subscript-quoted 'a=("[1]=x"); echo "${!a[@]}|${a[0]}"' '0|[1]=x' 0
check literal-subscript-arith 'n=2; a=([n]=x); echo "${!a[@]}|${a[2]}"' '2|x' 0
check literal-subscript-inner-append 'a=([1]=x [1]+=y); echo "${!a[@]}|${a[1]}"' '1|xy' 0
check literal-subscript-inner-append-replace 'a=([1]=x); a=([1]+=y); echo "${!a[@]}|${a[1]}"' '1|y' 0
check literal-subscript-empty-val 'a=([1]=); echo "${!a[@]}|[${a[1]}]"' '1|[]' 0
check literal-subscript-overwrite 'a=([1]=x [1]=y); echo "${#a[@]}|${a[1]}"' '1|y' 0
check literal-subscript-declare-a 'declare -a d=([2]=v); echo "${!d[@]}|${d[2]}"' '2|v' 0
check literal-subscript-empty-append 'a=([1]=x); a+=(); echo "${!a[@]}"' '1' 0
check literal-subscript-empty-replace 'a=([1]=x); a=(); echo "[${!a[@]}]|${#a[@]}"' '[]|0' 0
check literal-subscript-holes-skip 'a=([1]=x [3]=y); echo "${#a[@]}|${a[@]}"' '2|x y' 0

# --- reading elements ---
check read-index 'a=(one two); echo "${a[1]}"' 'two' 0
check read-negative-index 'a=(1 2 3); echo "${a[-1]}"' '3' 0
check read-all-at 'a=(1 2 3); echo "${a[@]}"' '1 2 3' 0
check read-all-star 'a=(1 2 3); echo "${a[*]}"' '1 2 3' 0
check read-star-ifs 'IFS=,; a=(1 2 3); echo "${a[*]}"' '1,2,3' 0
check read-at-ifs 'IFS=,; a=(1 2 3); echo "${a[@]}"' '1 2 3' 0
check read-keys 'a=(x y z); echo "${!a[@]}"' '0 1 2' 0
check read-keys-star 'a=(x y); echo "${!a[*]}"' '0 1' 0
check read-keys-holes 'a=(x y z); unset "a[1]"; echo "${!a[@]}|${#a[@]}|${a[@]}"' '0 2|2|x z' 0
check read-length-elem 'a=(abc de); echo "${#a[0]} ${#a[1]}"' '3 2' 0
check read-unset-index 'a=(x y); echo "[${a[9]}]"' '[]' 0
check read-missing-var 'echo "[${nosuch[@]}]"' '[]' 0
check read-count-unset 'echo "[${#nosuch[@]}]"' '[0]' 0
check read-multiword-element 'a=("x  y"); printf "[%s]" "${a[0]}"' '[x  y]' 0
check read-holes-skip 'a=(x y z); unset "a[0]"; printf "[%s]" "${a[@]}"' '[y][z]' 0

# --- quoted vs unquoted multiword expansion ---
check quoted-at-multiword 'a=("p q" r); for e in "${a[@]}"; do echo "[$e]"; done' $'[p q]\n[r]' 0
check quoted-at-count 'a=("p q" r); printf "[%s]" "${a[@]}"' '[p q][r]' 0
check quoted-at-concat 'a=(x y); printf "[%s]" "pre${a[@]}post"' '[prex][ypost]' 0
check quoted-at-empty-literal 'a=(); printf "[%s]" "${a[@]}"' '[]' 0
check quoted-at-inside-text 'a=(); printf "[%s]" "x${a[@]}y"' '[xy]' 0
check unquoted-at-element-marks 'a=(x y); set -- "${a[@]}"; echo $#' '2' 0
check quoted-star-one-word 'a=("p q" r); set -- "${a[*]}"; echo $#; echo "$1"' $'1\np q r' 0

# --- unset ---
check unset-element 'a=(x y z); unset "a[1]"; echo "${a[@]}|${#a[@]}"' 'x z|2' 0
check unset-negative 'a=(x y z); unset "a[-1]"; echo "${a[@]}"' 'x y' 0
check unset-whole 'a=(x y); unset a; echo "[${a[@]}][${#a[@]}]"' '[][0]' 0
check unset-missing-index 'a=(x); unset "a[7]"; echo "${a[@]}"' 'x' 0

# --- slicing ---
check slice-from 'a=(a b c d); echo "${a[@]:1}"' 'b c d' 0
check slice-range 'a=(a b c d); echo "${a[@]:1:2}"' 'b c' 0
check slice-negative 'a=(1 2 3); echo "${a[@]: -2}"' '2 3' 0
check slice-beyond 'a=(a b); echo "[${a[@]:5}]"' '[]' 0
check slice-zero-len 'a=(a b); echo "[${a[@]:0:0}]"' '[]' 0
check slice-single 'a=(abc def); echo "${a[@]:1:1}"' 'def' 0
check slice-sparse-by-index 'a=([1]=x [3]=y); echo "${a[*]:1}|${a[*]:2}|${a[*]:3}|${a[*]:4}"' 'x y|y|y|' 0
check slice-sparse-len 'a=([1]=x [3]=y); echo "${a[*]:1:1}|${a[*]:2:1}"' 'x|y' 0
check slice-sparse-negative 'a=([1]=x [3]=y); echo "${a[*]: -1}"' 'y' 0
check slice-hole-by-index 'a=(p q r); unset "a[1]"; echo "${a[*]:0}|${a[*]:1}|${a[*]:2}"' 'p r|r|r' 0

# --- replacement and pattern removal ---
check replace-first 'a=(one two); echo "${a[@]/o/O}"' 'One twO' 0
check replace-all 'a=(one one); echo "${a[@]//o/O}"' 'One One' 0
check prefix-strip 'a=(aa ab); echo "${a[@]#a}"' 'a b' 0
check prefix-strip-long 'b=(/path/to/x /other/y); echo "${b[@]##*/}"' 'x y' 0
check suffix-strip 'a=(aa ab); echo "${a[@]%b}"' 'aa a' 0
check default-nonempty 'a=(x y); echo "${a[@]:-none}"' 'x y' 0
check default-empty 'a=(); echo "${a[@]:-none}"' 'none' 0
check default-unset 'echo "${nosuch[@]:-none}"' 'none' 0
check alt-nonempty 'a=(x y); echo "${a[@]:+alt}"' 'alt' 0
check alt-empty 'a=(); echo "[${a[@]:+alt}]"' '[]' 0

# --- declare / local ---
check declare-a 'declare -a d=(1 2); echo "${d[@]}"' '1 2' 0
check declare-a-append 'declare -a d; d+=(1 2); echo "${d[@]}"' '1 2' 0
check declare-p 'a=(1 2); declare -p a >/dev/null && echo has' 'has' 0
check local-array 'f() { local -a l=(m n); echo "${l[@]}"; }; f' 'm n' 0
check local-array-isolated 'f() { local -a l=(m n); }; f; echo "[${l[@]}]"' '[]' 0
check local-array-shadows 'a=(g1); f() { local -a a=(l1 l2); echo "${a[@]}"; }; f; echo "${a[@]}"' $'l1 l2\ng1' 0
check local-append 'f() { local -a a=(1); a+=(2 3); echo "${a[@]}"; }; f' '1 2 3' 0
check array-in-subshell 'a=(x y); (a[0]=Z; echo "${a[@]}"); echo "${a[@]}"' $'Z y\nx y' 0
check array-cmdsub 'a=(x y); echo "$(echo "${a[1]}")"' 'y' 0
check array-func-arg 'f() { echo "$1"; }; a=(x y); f "${a[@]}"' 'x' 0
check array-func-arg-all 'f() { echo "$#"; }; a=(x y z); f "${a[@]}"' '3' 0
check array-return 'f() { a=(1 2); }; f; echo "${a[@]}"' '1 2' 0

# --- read -a ---
check read-a 'printf "p q r\n" | { read -a xs; echo "${#xs[@]} ${xs[1]}"; }' '3 q' 0
check read-a-two 'printf "a b c d\n" | { read -a xs; echo "${#xs[@]} ${xs[0]} ${xs[3]}"; }' '4 a d' 0
check read-a-rest 'printf "one two three\n" | { read -a xs; echo "${#xs[@]}"; }' '3' 0
check read-a-empty-line 'printf "\n" | { read -a xs; echo "${#xs[@]}"; }' '0' 0
check read-a-preserves 'x=(keep); printf "a\n" | { read -a x; echo "${x[@]}"; }' 'a' 0

# --- iteration ---
check for-at 'a=(1 2 3); for e in "${a[@]}"; do echo "e=$e"; done' $'e=1\ne=2\ne=3' 0
check for-at-empty 'a=(); for e in "${a[@]}"; do echo no; done; echo done' 'done' 0
check for-keys 'declare -A m; m[a]=1; m[b]=2; for k in "${!m[@]}"; do echo "$k"; done | sort' $'a\nb' 0
# rsh does not word-split variable expansions (documented): `${a[*]}` yields
# one word joined by IFS.
check for-star 'a=(x y); for e in ${a[*]}; do echo "$e"; done' 'x y' 0
check while-index 'a=(p q); i=0; while [ $i -lt ${#a[@]} ]; do echo "${a[$i]}"; i=$((i+1)); done' $'p\nq' 0

# --- associative arrays ---
check assoc-assign 'declare -A m; m[k]=v; echo "${m[k]}"' 'v' 0
check assoc-literal 'declare -A m=([a]=1 [b]=2); echo "${#m[@]} ${m[a]} ${m[b]}"' '2 1 2' 0
check assoc-count 'declare -A m; m[a]=1; m[b]=2; echo "${#m[@]}"' '2' 0
check assoc-keys 'declare -A m; m[a]=1; echo "${!m[@]}"' 'a' 0
check assoc-space-key 'declare -A m; m["a b"]=2; echo "${m[a b]}"' '2' 0
check assoc-space-key-at 'declare -A m; m["a b"]=2; printf "[%s]" "${m[a b]}"' '[2]' 0
check assoc-unset 'declare -A m; m[k]=v; unset "m[k]"; echo "[${m[k]}][${#m[@]}]"' '[][0]' 0
check assoc-missing 'declare -A m; echo "[${m[nope]}][${#m[@]}]"' '[][0]' 0
check assoc-overwrite 'declare -A m; m[k]=1; m[k]=2; echo "${#m[@]} ${m[k]}"' '1 2' 0
check assoc-iter-values 'declare -A m; m[a]=1; for k in "${!m[@]}"; do echo "$k=${m[$k]}"; done' 'a=1' 0
check assoc-empty-value 'declare -A m; m[k]=; echo "[${m[k]}][${#m[@]}]"' '[][1]' 0
check assoc-in-function 'f() { declare -A m; m[k]=v; echo "${m[k]}"; }; f' 'v' 0
check assoc-expand-value 'declare -A m; v=hi; m[k]=$v; echo "${m[k]}"' 'hi' 0
check assoc-index-string 'declare -A m; k=foo; m[$k]=1; echo "${m[foo]}"' '1' 0
check assoc-literal-assign 'declare -A m; m=([k]=v [j]=w); echo "$(echo "${!m[@]}" | tr " " "\n" | sort | tr "\n" ,)|${m[k]} ${m[j]}"' 'j,k,|v w' 0
check assoc-literal-append 'declare -A m; m=([k]=v); m+=([z]=q); echo "${#m[@]}|${m[k]}|${m[z]}"' '2|v|q' 0
check assoc-literal-overwrite 'declare -A m; m=([k]=v); m=([k]=q); echo "${#m[@]}|${m[k]}"' '1|q' 0
check assoc-literal-inner-append 'declare -A m; m=([k]=v); m=([k]+=q); echo "${m[k]}"' 'vq' 0
check assoc-literal-quoted-key 'declare -A m; m=(["a b"]=x); echo "${#m[@]}|${m[a b]}"' '1|x' 0
check assoc-literal-empty-value 'declare -A m; m=([k]=); echo "${#m[@]}|[${m[k]}]"' '1|[]' 0
check assoc-literal-pairs 'declare -A m; m=(k v); echo "${#m[@]}|${m[k]}"' '1|v' 0
check assoc-literal-clears 'declare -A m; m=([k]=v); m=([j]=w); echo "${#m[@]}|[${m[k]}]|${m[j]}"' '1|[]|w' 0
check assoc-literal-on-declared 'declare -A m; m=([k]=v [j]=w); m+=([k]=q); echo "${#m[@]}|${m[k]}|${m[j]}"' '2|q|w' 0
check_fail assoc-literal-mixed 'declare -A m; m=([k]=v plain)' 'must use subscript'

# --- type interactions / scalars ---
check scalar-unaffected 's=plain; echo "$s ${#s}"; a=(1 2); echo "$s"' $'plain 5\nplain' 0
check scalar-index-zero 's=plain; echo "${s[0]}"' 'plain' 0
check scalar-to-array 's=one; s+=(two); echo "${s[@]}"' 'one two' 0
check array-export-unaffected 'a=(1 2); export x=1; echo "${a[@]} $x"' '1 2 1' 0
check array-not-split-literal 'a=(a b); set -- "${a[@]}"; echo $#' '2' 0
check array-in-if 'a=(x); if [ "${a[0]}" = x ]; then echo yes; fi' 'yes' 0
check array-in-case 'a=(xy); case "${a[0]}" in x*) echo match;; esac' 'match' 0
check array-in-double-bracket 'a=(hello); [[ "${a[0]}" == h* ]] && echo ok' 'ok' 0
check array-elem-test 'a=(""); if [ -z "${a[0]}" ]; then echo empty; fi' 'empty' 0

# --- errors / malformed ---
check_fail assign-missing-paren 'a=(1 2' 'unclosed'
check_fail bad-subscript 'a=(x); echo "${a[1+]}"' 'arithmetic'
check_fail negative-out-of-range 'a=(x y); echo "${a[-5]}"' 'bad array subscript'
check bad-subscript-after 'a=(x y); echo "${a[-5]}" 2>/dev/null; echo next' 'next' 0
check assoc-undeclared-string-key 'm[k]=v; echo "[${m[k]}][${m[0]}]"' '[v][v]' 0

# --- scalar append (`NAME+=value`) ---
check scalar-append 'X=a; X+=b; echo "[$X]"' '[ab]' 0
check scalar-append-unset 'unset N; N+=5; echo "[$N]"' '[5]' 0
check scalar-append-space 'S=f; S+=" o"; echo "[$S]"' '[f o]' 0
check scalar-append-self 'Q=q; Q+="$Q"; echo "[$Q]"' '[qq]' 0
check scalar-append-space 'S=f; S+=" o"; echo "[$S]"' '[f o]' 0
check scalar-append-chain 'X=a; X+=b && echo "chain=$X"' 'chain=ab' 0
check scalar-append-pipe 'Y=a; Y+=b | cat; echo "piped=[$Y]"' 'piped=[a]' 0
check scalar-append-bg 'Z=c; Z+=d & wait; echo "bg=[$Z]"' 'bg=[c]' 0
check scalar-append-dollar 'X=a; X+=$PWD; case "$X" in a/*) echo ok;; esac' 'ok' 0
check scalar-append-empty-rhs 'X=ab; X+=; echo "[$X]"' '[ab]' 0
check scalar-append-quoted-glob 'G=abc; G+="*"; echo "[$G]"' '[abc*]' 0
check array-scalar-append-elem0 'a=(x y); a+=W; echo "${a[@]}"' 'xW y' 0
check array-elem-append 'b=(p q); b[0]+=Z; echo "${b[@]}"' 'pZ q' 0
check assoc-scalar-append-key0 'declare -A m; m[k]=v; m+=W; echo "${m[k]}|${m[0]}"' 'v|W' 0
check scalar-append-not-a-command 'X=a; X+=b; echo "$X"' 'ab' 0

# --- export attribute survives later assignments ---
check export-then-assign 'X=a; export X; X=b; sh -c "echo \$X"' 'b' 0
check export-inherited-reassign 'FOO=orig; export FOO; FOO=new; sh -c "echo \$FOO"' 'new' 0
check export-append 'export E=1; E+=2; sh -c "echo \$E"' '12' 0
check export-in-compound 'export A=1; if true; then A=2; fi; sh -c "echo \$A"' '2' 0
check unset-drops-export 'export Y=1; unset Y; Y=2; sh -c "echo [\${Y-unset}]"' '[unset]' 0
check export-prefix-only 'P=1; P+=2 true; echo "[$P]"' '[1]' 0
check export-prefix-child 'X=a; X+=b sh -c "echo \$X"; echo "[$X]"' $'ab\n[a]' 0
check export-local-no-leak 'f() { local Z=1; export Z; Z=2; sh -c "echo \$Z"; }; f; sh -c "echo [\${Z-unset}]"' $'2\n[unset]' 0

echo "arrays: pass=$pass fail=$fail"
[ "$fail" = 0 ]
