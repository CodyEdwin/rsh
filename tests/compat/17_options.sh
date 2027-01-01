#!/usr/bin/env bash
# Shell options (`set -x`/PS4, `set -f`, `set -C`/`>|`, `set -o`, combined
# short flags, `$-`) and `rsh --init-config`.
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
# Like check, but also asserts a substring on stderr (trace output etc.).
check_trace() {
  local name="$1" code="$2" exp_out="$3" exp_rc="$4" exp_err="$5"
  local out rc err
  out=$(cd "$WORK" && timeout 5 "$R" -c "$code" </dev/null 2>"$WORK/.err"); rc=$?
  err=$(cat "$WORK/.err")
  if [ "$out" != "$exp_out" ] || [ "$rc" != "$exp_rc" ] || [[ "$err" != *"$exp_err"* ]]; then
    fail=$((fail+1))
    printf 'FAIL %-38s rc=%s(want %s) out=[%s](want [%s]) err=[%s](want [%s])\n' \
      "$name" "$rc" "$exp_rc" "$out" "$exp_out" "$err" "$exp_err"
  else
    pass=$((pass+1))
  fi
}

# --- set -x tracing and PS4 ---
check_trace xtrace-echo 'set -x; echo hi' 'hi' 0 '+ echo hi'
check_trace xtrace-off 'set -x; echo a; set +x; echo b' $'a\nb' 0 '+ echo a'
# After `set +x` no further trace lines are produced.
out=$(cd "$WORK" && timeout 5 "$R" -c 'set -x; echo a; set +x; echo b' </dev/null 2>&1)
if [[ "$out" != *"+ echo b"* ]]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s out=[%s]\n' xtrace-no-echo-after "$out"; fi
check_trace ps4-default 'set -x; true' '' 0 '+ true'
check_trace ps4-custom 'PS4="T: "; set -x; echo hi' 'hi' 0 'T: echo hi'
check_trace ps4-expand "PS4='[\$LINENO] '; set -x; echo hi" 'hi' 0 '[1] echo hi'
check_trace xtrace-assign 'set -x; x=5' '' 0 '+ x=5'
check_trace xtrace-external 'set -x; sh -c "echo out"' 'out' 0 '+ sh -c'
check xtrace-to-stderr 'set -x; echo hi 2>/dev/null' 'hi' 0
# The CLI `-x` flag enables tracing before the first statement.
out=$(cd "$WORK" && timeout 5 "$R" -x -c 'echo hi' </dev/null 2>&1)
if [[ "$out" == *"+ echo hi"* ]] && [[ "$out" == *"hi"* ]]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s out=[%s]\n' xtrace-exec-flag "$out"; fi
check xtrace-preserves-stdout 'set -x; echo one; echo two' $'one\ntwo' 0
check xtrace-status 'set -x; false; echo $?' '1' 0
check xtrace-pipeline 'set -x; echo a | cat' 'a' 0

# --- set -f (noglob) ---
mkdir -p "$WORK/globdir"
: > "$WORK/globdir/a.txt"
: > "$WORK/globdir/b.txt"
check noglob-star "cd '$WORK/globdir' && set -f && echo *" '*' 0
check glob-star "cd '$WORK/globdir' && echo *.txt" 'a.txt b.txt' 0
check noglob-then-glob "cd '$WORK/globdir'; set -f; echo a*; set +f; echo a*" $'a*\na.txt' 0
check noglob-filename-arg "cd '$WORK/globdir'; set -f; case a* in 'a*') echo literal;; esac" 'literal' 0
check noglob-option-name 'set -o noglob; echo "$-"' 'f' 0
check noglob-plus-o 'set -o noglob; set +o noglob; echo "[$-]"' '[]' 0
check noglob-question "cd '$WORK/globdir'; set -f; echo ?.txt" '?.txt' 0
check noglob-command-still-runs 'set -f; echo hi' 'hi' 0

# --- glob metacharacters produced by expansion ---
check glob-from-var "cd '$WORK/globdir'; G='*.txt'; echo \$G" 'a.txt b.txt' 0
check glob-from-var-quoted "cd '$WORK/globdir'; G='*.txt'; echo \"\$G\"" '*.txt' 0
check glob-from-var-partial "cd '$WORK/globdir'; G='a*'; echo \$G" 'a.txt' 0
check glob-from-cmdsubst "cd '$WORK/globdir'; echo \$(echo '*.txt')" 'a.txt b.txt' 0
check glob-from-cmdsubst-quoted "cd '$WORK/globdir'; echo \"\$(echo '*.txt')\"" '*.txt' 0
check glob-from-backtick "cd '$WORK/globdir'; echo \`echo '*.txt'\`" 'a.txt b.txt' 0
check glob-from-var-noglob "cd '$WORK/globdir'; G='*.txt'; set -f; echo \$G" '*.txt' 0
check glob-from-var-noglob-restored "cd '$WORK/globdir'; G='*.txt'; set -f; echo \$G; set +f; echo \$G" $'*.txt\na.txt b.txt' 0
check glob-from-var-question "cd '$WORK/globdir'; G='?.txt'; echo \$G" 'a.txt b.txt' 0
check glob-from-var-bracket "cd '$WORK/globdir'; G='[ab].txt'; echo \$G" 'a.txt b.txt' 0
check glob-from-exported "cd '$WORK/globdir'; export G='*.txt'; echo \$G" 'a.txt b.txt' 0
check glob-from-assign-append "cd '$WORK/globdir'; G='a'; G+='*'; echo \$G" 'a.txt' 0
check glob-quoted-part-literal "cd '$WORK/globdir'; A=a; echo \$A'*.txt'" 'a*.txt' 0
check glob-from-var-no-match "cd '$WORK/globdir'; G='*.none'; echo \$G" '*.none' 0
check glob-from-var-escaped "cd '$WORK/globdir'; echo \\*.txt" '*.txt' 0
check glob-from-positional "cd '$WORK/globdir'; set -- '*.txt'; echo \$1" 'a.txt b.txt' 0

# --- set -C (noclobber) and `>|` ---
check noclobber-ok "rm -f '$WORK/nc1'; set -C; echo new > '$WORK/nc1'; cat '$WORK/nc1'" 'new' 0
check noclobber-refuses "rm -f '$WORK/nc2'; echo old > '$WORK/nc2'; set -C; echo new > '$WORK/nc2'; echo rc=\$?" 'rc=1' 0
printf 'old\n' > "$WORK/nc3"
out=$(cd "$WORK" && timeout 5 "$R" -c "set -C; echo new > '$WORK/nc3'" 2>&1); rc=$?
if [ "$(cat "$WORK/nc3")" = old ] && [ -n "$out" ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s file=[%s] err=[%s]\n' noclobber-keeps-file "$rc" "$(cat "$WORK/nc3")" "$out"; fi
check noclobber-clobber-override "rm -f '$WORK/nc4'; echo old > '$WORK/nc4'; set -C; echo forced >| '$WORK/nc4'; cat '$WORK/nc4'" 'forced' 0
check noclobber-append-allowed "rm -f '$WORK/nc5'; echo one > '$WORK/nc5'; set -C; echo two >> '$WORK/nc5'; cat '$WORK/nc5'" $'one\ntwo' 0
check noclobber-dev-null 'set -C; echo hi > /dev/null; echo ok' 'ok' 0
check noclobber-option-name 'set -o noclobber; echo "$-"' 'C' 0

# --- set -o reporting and flag combinations ---
out=$(cd "$WORK" && timeout 5 "$R" -c 'set -o' 2>&1)
for opt in errexit nounset pipefail xtrace noglob noclobber; do
  if [[ "$out" == *"$opt"* ]]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL set-o-lists-%-29s missing %s in [%s]\n' "$opt" "$opt" "$out"; fi
done
check set-o-on 'set -f; set -o | grep -c "noglob *on"' '1' 0
check set-o-off 'set -o | grep -c "noglob *off"' '1' 0
check set-o-pipefail-query 'set -o pipefail; set -o | grep -c "pipefail *on"' '1' 0
check set-e-flags 'set -e; echo "$-"' 'e' 0
check set-u-flags 'set -u; echo "$-"' 'u' 0
check set-x-flags 'set -x; echo "$-" 2>/dev/null' 'x' 0
check set-combined-fC 'set -fC; echo "$-"' 'fC' 0
check set-combined-fCu 'set -fCu; echo "$-"' 'fuC' 0
check set-plus-restores 'set -e; set +e; echo "[$-]"' '[]' 0
check set-o-named-pipefail 'set -o pipefail; false | true; echo $?' '1' 0
check set-plus-o-pipefail 'set -o pipefail; set +o pipefail; false | true; echo $?' '0' 0
check set-no-args-status 'set -f; set; echo "$-"' 'f' 0

# --- errexit/nounset interaction still intact ---
check errexit-aborts 'set -e; false; echo no' '' 1
check errexit-off-continues 'set +e; false; echo yes' 'yes' 0
check nounset-errors 'set -u; echo "${undefined_var}"' '' 1
check pipefail-combined 'set -o pipefail; true | false | true; echo $?' '1' 0

# --- `$-` in the CLI ---
out=$(cd /tmp && timeout 5 "$R" -x -c 'echo hi' </dev/null 2>&1)
if [[ "$out" == *"+ echo hi"* ]] && [[ "$out" == *"hi"* ]]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s out=[%s]\n' cli-x-flag "$out"; fi
out=$(cd /tmp && timeout 5 "$R" -xc 'echo hi' </dev/null 2>&1)
if [[ "$out" == *"+ echo hi"* ]]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s out=[%s]\n' cli-xc-combined "$out"; fi
out=$(cd /tmp && timeout 5 "$R" -c 'echo "[$-]"' </dev/null 2>&1)
if [ "$out" = '[]' ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s out=[%s]\n' cli-default-flags "$out"; fi

# --- rsh --init-config ---
H="$WORK/home"; mkdir -p "$H"
out=$(cd "$WORK" && HOME="$H" timeout 5 "$R" --init-config --print-paths 2>&1); rc=$?
expected="$(printf '%s\n' "$H/.rshrc" "$H/.rsh_env" "$H/.rsh_aliases" "$H/.rsh_functions" "$H/.rsh_profile" "$H/.rsh_logout")"
if [ "$out" = "$expected" ] && [ "$rc" = 0 ] && [ ! -e "$H/.rshrc" ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s]\n' init-config-print-paths "$rc" "$out"; fi
out=$(cd "$WORK" && HOME="$H" timeout 5 "$R" --init-config 2>&1); rc=$?
created_ok=1
for f in .rshrc .rsh_env .rsh_aliases .rsh_functions .rsh_profile .rsh_logout; do
  [ -f "$H/$f" ] || created_ok=0
done
if [ "$created_ok" = 1 ] && [ "$rc" = 0 ] && [[ "$out" == *"created:"* ]]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s]\n' init-config-creates "$rc" "$out"; fi
printf 'custom\n' > "$H/.rshrc"
out=$(cd "$WORK" && HOME="$H" timeout 5 "$R" --init-config 2>&1); rc=$?
if [ "$rc" = 0 ] && [[ "$out" == *"exists:"* ]] && [ "$(cat "$H/.rshrc")" = custom ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s] file=[%s]\n' init-config-keeps-existing "$rc" "$out" "$(cat "$H/.rshrc")"; fi
out=$(cd "$WORK" && HOME="$H" timeout 5 "$R" --init-config --force 2>&1); rc=$?
if [ "$rc" = 0 ] && [[ "$out" == *"updated:"* ]] && [ "$(cat "$H/.rshrc")" != custom ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s]\n' init-config-force "$rc" "$out"; fi
out=$(cd "$WORK" && HOME="$H" timeout 5 "$R" --init-config -c 'echo hi' 2>&1); rc=$?
if [ "$rc" != 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s]\n' init-config-rejects-c "$rc" "$out"; fi
out=$(cd "$WORK" && HOME="$H" timeout 5 "$R" --init-config script.sh 2>&1); rc=$?
if [ "$rc" != 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s]\n' init-config-rejects-script "$rc" "$out"; fi
out=$(cd "$WORK" && timeout 5 "$R" --init-config --print-paths </dev/null 2>&1); rc=$?
if [ "$rc" = 0 ] || [ -n "$out" ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s]\n' init-config-missing-home "$rc" "$out"; fi
# Generated files stay quiet and valid when sourced by rsh itself.
out=$(cd "$WORK" && HOME="$H" timeout 5 "$R" -c '. "$HOME/.rshrc"; echo ok' 2>&1); rc=$?
if [ "$out" = ok ] && [ "$rc" = 0 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s rc=%s out=[%s]\n' init-config-files-source "$rc" "$out"; fi

echo "options: pass=$pass fail=$fail"
[ "$fail" = 0 ]
