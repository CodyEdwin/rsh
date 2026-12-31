#!/usr/bin/env bash
# Process substitution `<(...)` / `>(...)` compatibility matrix.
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

# --- input process substitution `<(...)` ---
check input-cat 'cat <(echo hi)' 'hi' 0
check input-lines 'cat <(printf "a\nb\n")' $'a\nb' 0
check input-diff 'diff <(printf "a\nb\n") <(printf "a\nc\n"); echo rc=$?' $'2c2\n< b\n---\n> c\nrc=1' 0
check input-paste 'paste <(printf "a\nb\n") <(printf "1\n2\n")' $'a\t1\nb\t2' 0
check input-two-streams 'cat <(echo a) <(echo b) <(echo c)' $'a\nb\nc' 0
check input-large 'cat <(seq 1 500) | wc -l' '500' 0
check input-empty 'cat <(true); echo done' 'done' 0
check input-nested 'cat <(echo $(cat <(echo nested)))' 'nested' 0
check input-multiline 'cat <(printf "%s\n" one two)' $'one\ntwo' 0
check input-case 'cat <(case x in x) echo ok;; esac)' 'ok' 0
check input-subshell 'cat <( (echo sub) )' 'sub' 0
check input-redir 'cat < <(echo hi)' 'hi' 0
check input-redir-read 'read x < <(echo hi); echo "$x"' 'hi' 0
check input-while 'while read -r l; do echo "L:$l"; done < <(printf "x\ny\n")' $'L:x\nL:y' 0
check input-diff-same 'diff <(echo same) <(echo same); echo $?' '0' 0
check input-in-pipe 'cat <(printf "b\na\n") | sort' $'a\nb' 0
check input-fd-path 'echo "$(cat <(echo /dev/fd/value))" | grep -q /dev/fd && echo path' 'path' 0
check input-single-quote-arg 'cat <(printf "%s" "x y")' 'x y' 0

# --- output process substitution `>(...)` ---
check output-file '(echo a; echo b) > >(tr a-z A-Z > up.txt); sleep 0.3; cat up.txt' $'A\nB' 0
check output-echo 'echo hi > >(tr a-z A-Z > up2.txt); sleep 0.3; cat up2.txt' 'HI' 0
check output-tee 'printf "a\nb\n" | tee >(wc -l > count.txt) >/dev/null; sleep 0.3; cat count.txt' '2' 0
check output-two 'printf "a\nb\n" | tee >(sed s/a/A/ > o1.txt) >(sed s/b/B/ > o2.txt) >/dev/null; sleep 0.3; cat o1.txt o2.txt' $'A\nb\na\nB' 0
check output-target-arg 'echo hi | tee >(cat > tee.txt) >/dev/null; sleep 0.3; cat tee.txt' 'hi' 0

# --- lifecycle / cleanup ---
check cleanup-assignment 'p=<(echo hi); true; [ -e "$p" ] && echo leaked || echo clean' 'clean' 0
check cleanup-after-use 'p=<(echo hi); cat "$p"; true; [ -e "$p" ] && echo leaked || echo clean' $'hi\nclean' 0
check cleanup-background 'cat <(sleep 0.05; echo bg) & wait; echo done' $'bg\ndone' 0
check procsubst-cmdsub 'echo "$(cat <(echo inside))"' 'inside' 0
check procsubst-in-heredoc 'cat <<EOF
$(cat <(echo hd))
EOF' 'hd' 0
check procsubst-conditional 'if cat <(echo yes) | grep -q yes; then echo ok; fi' 'ok' 0

# --- errors ---
check_fail bad-empty 'cat <()'
check_fail bad-unclosed 'cat <(echo hi'
check_fail bad-unclosed-out 'echo hi > >(cat'
check_fail bad-parse 'cat <(if true; then echo x)'

echo "procsubst: pass=$pass fail=$fail"
[ "$fail" = 0 ]
