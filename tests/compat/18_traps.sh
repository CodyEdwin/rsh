#!/usr/bin/env bash
# Signal traps (`trap` operand grammar, ignore/handler/reset forms, `trap -p`,
# `trap -l`) compared against bash's documented behaviour.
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
# Wrap a snippet in a script file so the shell re-execs only the child process
# whose status/signal we want to observe.
run_script() {
  local name="$1" body="$2" exp_out="$3" exp_rc="$4"
  printf '%s\n' "$body" >"$WORK/$name.sh"
  local out rc
  out=$(cd "$WORK" && timeout 5 "$R" "$WORK/$name.sh" </dev/null 2>"$WORK/.err"); rc=$?
  if [ "$out" != "$exp_out" ] || [ "$rc" != "$exp_rc" ]; then
    fail=$((fail+1))
    printf 'FAIL %-38s rc=%s(want %s) out=[%s](want [%s]) err=[%s]\n' \
      "$name" "$rc" "$exp_rc" "$out" "$exp_out" "$(cat "$WORK/.err")"
  else
    pass=$((pass+1))
  fi
}

# --- `trap -p` printing in bash's `trap -- 'cmd' SIGNAME` form ---
check trap-p-empty 'trap -p USR1' '' 0
check trap-p-defined "trap 'echo hi' USR1; trap -p USR1" "trap -- 'echo hi' SIGUSR1" 0
check trap-p-sig-prefix "trap 'echo hi' SIGUSR1; trap -p SIGUSR1" "trap -- 'echo hi' SIGUSR1" 0
check trap-p-number "trap 'echo hi' 10; trap -p 10" "trap -- 'echo hi' SIGUSR1" 0
check trap-p-ignore "trap '' INT; trap -p INT" "trap -- '' SIGINT" 0
check trap-p-lowercase "trap 'echo hi' usr1; trap -p usr1" "trap -- 'echo hi' SIGUSR1" 0
check trap-p-unset-other "trap 'echo hi' USR1; trap -p TERM" '' 0
# `trap -p` with no operands lists EXIT first then signals in number order.
# Filtered to the traps this matrix sets, so the inherited-ignore lines
# (`trap -- '' SIGHUP` and friends) do not make the expectation depend on
# the environment the harness runs in.
check trap-p-lists-exit-first "trap 'echo bye' EXIT; trap -p | grep EXIT" \
  $'trap -- \'echo bye\' EXIT\nbye' 0
check trap-p-exit-after-signal "trap 'echo a' USR1; trap 'echo bye' EXIT; trap -p | grep -e EXIT -e USR1" \
  $'trap -- \'echo bye\' EXIT\ntrap -- \'echo a\' SIGUSR1\nbye' 0
check trap-p-action-only "trap 'echo a' USR1; trap -P USR1" 'echo a' 0

# --- `trap -l` signal listing ---
check trap-l-head 'trap -l | head -1' \
  ' 1) SIGHUP	 2) SIGINT	 3) SIGQUIT	 4) SIGILL	 5) SIGTRAP' 0
check trap-l-has-rtmin 'trap -l | grep -c "34) SIGRTMIN"' '1' 0
check trap-l-has-rtmax 'trap -l | grep -c "64) SIGRTMAX"' '1' 0
# `trap -l` must not disturb the trap table.
check trap-l-keeps-traps "trap 'echo a' USR1; trap -l >/dev/null; trap -p USR1" \
  "trap -- 'echo a' SIGUSR1" 0

# --- handler / ignore / reset ---
check handler-runs "trap 'echo caught' USR1; kill -USR1 \$\$; echo after" $'caught\nafter' 0
check handler-number "trap 'echo n' 10; kill -10 \$\$; echo after" $'n\nafter' 0
check handler-lowercase "trap 'echo lc' usr1; kill -USR1 \$\$; echo after" $'lc\nafter' 0
check handler-sig-prefix "trap 'echo sfx' SIGUSR1; kill -USR1 \$\$; echo after" $'sfx\nafter' 0
check ignore-survives "trap '' USR1; kill -USR1 \$\$; echo survived" 'survived' 0
# `trap - SIG` restores the default action, so the next signal kills the shell
# (128 + 10 = 138, observed from the parent).
run_script reset-restores-default 'trap "echo x" USR1
trap - USR1
kill -USR1 $$
echo never' '' 138
check handler-before-next-stmt "trap 'echo t' USR1; kill -USR1 \$\$; echo a; echo b" $'t\na\nb' 0
check multip-signals-setting "trap 'echo m' TERM USR1; kill -USR1 \$\$; echo after" $'m\nafter' 0
# The trap's own status does not become the shell status.
check trap-status-preserved "trap 'false' USR1; kill -USR1 \$\$; echo rc=\$?" 'rc=0' 0
check trap-sees-status "trap 'echo in=\$?' USR1; false; kill -USR1 \$\$" 'in=0' 0

# --- EXIT traps ---
check exit-trap-normal "trap 'echo bye' EXIT; echo main" $'main\nbye' 0
check exit-trap-status "trap 'echo at=\$?' EXIT; exit 3" 'at=3' 3
check exit-trap-overrides "trap 'exit 7' EXIT; exit 3" '' 7
check exit-trap-removed "trap 'echo bye' EXIT; trap - EXIT; echo done" 'done' 0
check exit-trap-print "trap 'echo bye' EXIT; trap -p | grep EXIT" $'trap -- \'echo bye\' EXIT\nbye' 0
check exit-trap-low-normal "trap 'echo bye' EXIT; false" 'bye' 1

# --- operand grammar: usage errors, invalid specs ---
check bogus-spec "trap 'echo hi' BOGUS; echo rc=\$?" 'rc=1' 0 'invalid signal specification'
check bogus-p "trap -p BOGUS; echo rc=\$?" 'rc=1' 0 'invalid signal specification'
check bogus-reset "trap - BOGUS; echo rc=\$?" 'rc=1' 0 'invalid signal specification'
# A single operand is a reset, an invalid one is a usage error (status 2).
check single-operand-resets "trap 'echo a' USR1; trap USR1; trap -p USR1; echo rc=\$?" 'rc=0' 0
check single-bogus-usage 'trap BOGUS; echo rc=$?' 'rc=2' 0 'usage: trap'
check bare-reset-usage "trap 'echo a' USR1; trap -; trap -p USR1" "trap -- 'echo a' SIGUSR1" 0 'usage: trap'
check action-no-signal "trap 'echo hi'; echo rc=\$?" 'rc=2' 0 'usage: trap'
# A valid spec before an invalid one is applied, then the error reports status 1.
check partial-application "trap 'echo hi' USR1 BOGUS; echo rc=\$?; trap -p USR1" \
  $'rc=1\ntrap -- \'echo hi\' SIGUSR1' 0 'invalid signal specification'

# --- trap table integrity across commands ---
check trap-print-status "false; trap -p USR1; echo rc=\$?" 'rc=0' 0
check trap-set-status "false; trap 'echo x' USR1; echo rc=\$?" 'rc=0' 0
# Re-defining replaces the previous action.
check trap-redefine "trap 'echo one' USR1; trap 'echo two' USR1; kill -USR1 \$\$" 'two' 0
# Ignoring replaces a handler and vice versa.
check trap-ignore-after-handler "trap 'echo one' USR1; trap '' USR1; kill -USR1 \$\$; echo ok" 'ok' 0

# --- subshells ---
# A subshell keeps the trap strings (so `trap -p` still reports them).
check subshell-keeps-strings "trap 'echo P' USR1; (trap -p USR1)" "trap -- 'echo P' SIGUSR1" 0
# `$$` is the *parent's* PID inside a subshell, so `kill -USR1 $$` signals the
# parent and its handler runs (bash-verified).
run_script subshell-resets "trap 'echo P' USR1
(trap - USR1; kill -USR1 \$\$)
echo never" $'P\nnever' 0
# A subshell does not inherit the parent's handler execution: the trap in the
# parent does not fire inside the child.
check subshell-parent-unaffected "trap 'echo P' USR1; (echo sub); kill -USR1 \$\$" $'sub\nP' 0

# --- signals ignored on entry are immutable (run through a parent that ignores) ---
out=$(cd "$WORK" && sh -c "trap '' HUP; '$R' -c 'trap -p HUP; trap \"echo x\" HUP; trap - HUP; trap -p HUP'" 2>&1)
n=$(printf '%s\n' "$out" | grep -c "trap -- '' SIGHUP")
if [ "$n" = 2 ]; then pass=$((pass+1)); else fail=$((fail+1)); printf 'FAIL %-38s out=[%s]\n' inherited-ignore-immutable "$out"; fi

# --- traps in a script file (status observed from the parent) ---
run_script trap-script-status "trap 'echo bye' EXIT
echo body
exit 4" $'body\nbye' 4
run_script trap-kill-self-handled "trap 'echo handled' USR1
kill -USR1 \$\$
echo after" $'handled\nafter' 0

echo "traps: pass=$pass fail=$fail"
[ "$fail" = 0 ]
