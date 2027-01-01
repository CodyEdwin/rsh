#!/usr/bin/env bash
# PIPESTATUS plus bash introspection variables (LINENO, FUNCNAME, BASH_SOURCE,
# BASH_LINENO, `$-`).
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
# Run a script file (introspection depends on script mode: `$0` names the file).
check_script() {
  local name="$1" body="$2" exp_out="$3" exp_rc="$4"
  local out rc
  printf '%b' "$body" > "$WORK/script.sh"
  out=$(cd "$WORK" && timeout 5 "$R" "$WORK/script.sh" </dev/null 2>"$WORK/.err"); rc=$?
  if [ "$out" != "$exp_out" ] || [ "$rc" != "$exp_rc" ]; then
    fail=$((fail+1))
    printf 'FAIL %-38s rc=%s(want %s) out=[%s](want [%s]) err=[%s]\n' \
      "$name" "$rc" "$exp_rc" "$out" "$exp_out" "$(cat "$WORK/.err")"
  else
    pass=$((pass+1))
  fi
}

# --- PIPESTATUS: pure external pipelines ---
check pipe-ext-two 'false | true; echo "${PIPESTATUS[@]}"' '1 0' 0
check pipe-ext-three 'false | true | true; echo "${PIPESTATUS[@]}"' '1 0 0' 0
check pipe-ext-last 'true | false; echo "${PIPESTATUS[@]}"' '0 1' 0
check pipe-ext-all-fail 'false | false; echo "${PIPESTATUS[@]}"' '1 1' 0
check pipe-ext-status-dollar 'false | true; echo "$?"' '0' 0
check pipe-ext-no-pipe 'true; echo "${PIPESTATUS[@]}"' '0' 0
check pipe-ext-single-fail 'false; echo "${PIPESTATUS[@]}"' '1' 0
check pipe-ext-status-exit-code 'sh -c "exit 7" | sh -c "exit 3"; echo "${PIPESTATUS[@]}"' '7 3' 0
check pipe-ext-count 'false | true | false; echo "${#PIPESTATUS[@]}"' '3' 0
check pipe-ext-index 'false | true; echo "${PIPESTATUS[0]}"' '1' 0

# --- PIPESTATUS: builtins, values, subshells, functions, negation ---
check pipe-builtin 'echo hi | grep -q hi; echo "${PIPESTATUS[@]}"' '0 0' 0
check pipe-builtin-fail 'echo hi | grep -q nope; echo "${PIPESTATUS[@]}"' '0 1' 0
check pipe-value-pipeline 'print(1) | print(2); echo "${PIPESTATUS[@]}"' $'1\n2\n0 0' 0
check pipe-subshell '(false) | true; echo "${PIPESTATUS[@]}"' '1 0' 0
check pipe-brace '{ false; } | true; echo "${PIPESTATUS[@]}"' '1 0' 0
check pipe-function 'f() { return 3; }; f | cat >/dev/null; echo "${PIPESTATUS[@]}"' '3 0' 0
check pipe-function-inner 'f() { false; true; }; f | cat >/dev/null; echo "${PIPESTATUS[@]}"' '0 0' 0
check pipe-negated '! false; echo "${PIPESTATUS[@]} $?"' '1 0' 0
check pipe-negated-pipeline '! false | true; echo "${PIPESTATUS[@]} $?"' '1 0 1' 0
check pipe-negated-true '! true; echo "${PIPESTATUS[@]} $?"' '0 1' 0
check pipe-pipefail 'set -o pipefail; false | true; echo "${PIPESTATUS[@]} $?"' '1 0 1' 0
check pipe-pipefail-three 'set -o pipefail; true | false | true; echo "$?"' '1' 0
check pipe-no-pipefail 'false | true; echo "$?"' '0' 0
check pipe-background 'false | true & wait; echo ok' 'ok' 0
check pipe-after-command 'false | true; echo x >/dev/null; echo "${PIPESTATUS[@]}"' '0' 0
check pipe-errtrace-reset 'false | true; a=${PIPESTATUS[@]}; echo "$a"' '1 0' 0
check pipe-inside-function 'f() { false | true; echo "${PIPESTATUS[@]}"; }; f' '1 0' 0

# --- LINENO ---
check lineno-top 'echo $LINENO' '1' 0
check lineno-second-line $'echo a\necho $LINENO' $'a\n2' 0
check lineno-third $'echo a\necho b\necho $LINENO' $'a\nb\n3' 0
check lineno-arith 'echo $((LINENO + 1))' '2' 0
check lineno-assign $'x=$LINENO\necho $x' '1' 0
check lineno-cmdsub $'echo a\necho $(echo $LINENO)' $'a\n2' 0
check lineno-eval $'echo a\neval "echo \$LINENO"' $'a\n2' 0
check lineno-backtick $'echo a\necho `echo $LINENO`' $'a\n2' 0
check lineno-pipeline $'true\ntrue\necho $LINENO | cat' '3' 0
check lineno-after-blank-lines $'\n\necho $LINENO' '3' 0
check lineno-semicolon 'echo a; echo $LINENO' $'a\n1' 0
check lineno-in-if $'echo top $LINENO\nif true; then\n  echo ifbody $LINENO\nfi' $'top 1\nifbody 3' 0
check lineno-in-for $'for i in 1; do\n  echo forbody $LINENO\ndone' 'forbody 2' 0
check lineno-in-while $'i=0\nwhile [ $i -lt 1 ]; do\n  echo whilebody $LINENO\n  i=1\ndone' 'whilebody 3' 0
check lineno-in-case $'case x in\n  x) echo casebody $LINENO ;;\nesac' 'casebody 2' 0
check lineno-in-brace $'{\n  echo brace $LINENO\n}' 'brace 2' 0
check lineno-in-subshell $'(\n  echo sub $LINENO\n)' 'sub 2' 0
check lineno-in-function $'f() {\n  echo fbody $LINENO\n}\nf' 'fbody 2' 0
check lineno-nested-function $'f() {\n  echo fbody $LINENO\n  g\n}\ng() {\n  echo gbody $LINENO\n}\nf' $'fbody 2\ngbody 6' 0
check lineno-heredoc-user $'cat >/dev/null <<EOF\nbody\nEOF\necho $LINENO' '4' 0

# --- FUNCNAME / BASH_SOURCE / BASH_LINENO ---
check funcname-top 'echo "[${FUNCNAME[@]}]"' '[]' 0
check funcname-in-function 'f() { echo "${FUNCNAME[0]}"; }; f' 'f' 0
check funcname-c-no-main 'f() { echo "[${FUNCNAME[0]}][${FUNCNAME[1]}]"; }; f' '[f][]' 0
check funcname-nested 'f() { g; }; g() { echo "${FUNCNAME[0]}/${FUNCNAME[1]}"; }; f' 'g/f' 0
check funcname-count 'f() { echo "${#FUNCNAME[@]}"; }; f' '1' 0
check_script script-funcname-main $'f() { echo "[${FUNCNAME[0]}][${FUNCNAME[1]}]"; }\nf\n' '[f][main]' 0
check_script script-funcname-deep $'f() { g; }\ng() { echo "${FUNCNAME[0]}/${FUNCNAME[1]}/${FUNCNAME[2]}"; }\nf\n' 'g/f/main' 0
check_script script-bash-source $'echo "${BASH_SOURCE[0]}"\n' "$WORK/script.sh" 0
check_script script-bash-source-fn $'f() { echo "${BASH_SOURCE[0]}"; }\nf\n' "$WORK/script.sh" 0
check_script script-bash-source-count $'f() { echo "${#BASH_SOURCE[@]}"; }\nf\n' '2' 0
check_script script-bash-lineno-call $'f() {\n  echo "${BASH_LINENO[0]}"\n}\nf\n' '4' 0
check_script script-bash-lineno-nested $'f() {\n  g\n}\ng() {\n  echo "${BASH_LINENO[0]}/${BASH_LINENO[1]}"\n}\nf\n' '2/7' 0
check bash-source-c-empty 'echo "[${BASH_SOURCE[@]}]"' '[]' 0
check bash-lineno-c-top 'echo "[${BASH_LINENO[@]}]"' '[]' 0
check source-file "echo 'echo x' > lib.sh; . ./lib.sh" 'x' 0
check source-file-bash-source "echo 'echo \${BASH_SOURCE[0]}' > lib.sh; . ./lib.sh" './lib.sh' 0
check source-file-funcname "echo 'g() { echo hi; }' > lib.sh; . ./lib.sh; g" 'hi' 0
check source-args "echo 'echo \$1' > lib.sh; . ./lib.sh one" 'one' 0
check source-positional-restored "set -- keep; echo 'echo \$1' > lib.sh; . ./lib.sh other; echo \"\$1\"" $'other\nkeep' 0

# --- `$-` option flags ---
check dash-dash-empty 'echo "[$-]"' '[]' 0
check dash-dash-f 'set -f; echo "$-"' 'f' 0
check dash-dash-C 'set -C; echo "$-"' 'C' 0
check dash-dash-x 'set -x 2>/dev/null; echo "$-"' 'x' 0
check dash-dash-e 'set -e; echo "$-"' 'e' 0
check dash-dash-u 'set -u; echo "$-"' 'u' 0
check dash-dash-fC 'set -f; set -C; echo "$-"' 'fC' 0
check dash-dash-after-unset 'set -f; set +f; echo "[$-]"' '[]' 0
check dash-dash-in-function 'f() { echo "$-"; }; set -f; f' 'f' 0

echo "introspection: pass=$pass fail=$fail"
[ "$fail" = 0 ]
