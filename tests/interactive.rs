//! PTY-driven tests of the interactive shell: prompt, rc config, completion,
//! history hints/search, multiline editing, job control and async prompt.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use common::PtyShell;

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=t@example.com", "-c", "user.name=t"])
        .args(args)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn prompt_appears_and_commands_run() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "no initial prompt: {:?}",
        sh.text()
    );
    let prompt = sh.text();
    // Default prompt has user@host, a path, the prompt symbol and a right-side
    // clock (NO_COLOR keeps it free of ANSI escapes).
    assert!(prompt.contains('@'), "{prompt:?}");
    assert!(prompt.contains("» "), "{prompt:?}");
    let mark = sh.mark();
    sh.send_line("echo hello-interactive");
    assert!(
        sh.wait_for_after(mark, "hello-interactive", Duration::from_secs(3)),
        "command output missing: {:?}",
        sh.since(mark)
    );
    assert!(
        sh.wait_prompt_after(mark, Duration::from_secs(3)),
        "prompt did not return: {:?}",
        sh.since(mark)
    );

    // Expression statements are echoed, and errors do not kill the shell.
    let mark = sh.mark();
    sh.send_line("1 + 2 * 3");
    assert!(
        sh.wait_for_after(mark, "7", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let mark = sh.mark();
    sh.send_line("no_such_cmd_xyz");
    assert!(
        sh.wait_for_after(mark, "command not found", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    assert!(sh.wait_prompt_after(mark, Duration::from_secs(3)));
    // Status segment shows the failure in the next prompt.
    assert!(
        sh.wait_until(|t| t.contains("127"), Duration::from_secs(2)),
        "{:?}",
        sh.since(mark)
    );

    let status = sh.finish();
    assert!(status.success(), "clean exit failed: {status:?}");
}

#[test]
fn rc_aliases_prompt_settings_and_transient_setting() {
    let rc = "\
alias hi='echo ALIASED-OK'
prompt segments path git
prompt rsegments time
prompt glyphs ascii
prompt theme plain
prompt symbol 'λ'
prompt transient on
";
    let mut sh = PtyShell::spawn(None, Some(rc), &[]);
    assert!(
        sh.wait_until(|t| t.contains("λ "), Duration::from_secs(5)),
        "custom prompt symbol missing: {:?}",
        sh.text()
    );
    let mark = sh.mark();
    sh.send_line("hi");
    assert!(
        sh.wait_for_after(mark, "ALIASED-OK", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    // The next prompt returns (with the custom symbol) after the command.
    assert!(
        sh.wait_for_after(mark, "~/work λ", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    // `prompt show` reflects live config changes.
    let mark = sh.mark();
    sh.send_line("prompt show");
    assert!(
        sh.wait_for_after(mark, "\"theme\": \"plain\"", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let status = sh.finish();
    assert!(status.success(), "{status:?}");
}

#[test]
fn rsh_native_startup_files_load_in_order_and_login_files_gate() {
    let files: &[(&str, &str)] = &[
        (".rsh_env", "export RSH_RC_ENV=env-ok\n"),
        (".rsh_aliases", "alias rc-alias='echo alias-ok'\n"),
        (
            ".rsh_profile",
            "export RSH_RC_PROFILE=profile-ok\necho PROFILE-RAN\n",
        ),
        (".rsh_logout", "echo LOGOUT > \"$HOME/logout-ran\"\n"),
        (".rshrc", "export RSH_RC_MAIN=rc-ok\n"),
    ];
    // Non-login interactive shell: env/aliases/rc load, profile/logout do not.
    let mut sh = PtyShell::spawn_custom(None, None, &[], &[], files);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );
    assert!(
        !sh.text().contains("PROFILE-RAN"),
        "profile ran in non-login shell: {:?}",
        sh.text()
    );
    let mark = sh.mark();
    sh.send_line("echo \"$RSH_RC_ENV|$RSH_RC_MAIN|[$RSH_RC_PROFILE]\"");
    assert!(
        sh.wait_for_after(mark, "env-ok|rc-ok|[]", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let mark = sh.mark();
    sh.send_line("rc-alias");
    assert!(
        sh.wait_for_after(mark, "alias-ok", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    sh.send_line("exit 0");
    let status = sh.try_exit(Duration::from_secs(3)).expect("shell exit");
    assert!(status.success(), "{status:?}");
    assert!(
        !sh.home_path().join("logout-ran").exists(),
        "logout ran in non-login shell"
    );
    drop(sh);

    // Login interactive shell (`-l`): profile loads and logout runs.
    let mut sh = PtyShell::spawn_custom(None, None, &[], &["-l"], files);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );
    assert!(
        sh.text().contains("PROFILE-RAN"),
        "profile did not run in login shell: {:?}",
        sh.text()
    );
    let mark = sh.mark();
    sh.send_line("echo \"$RSH_RC_PROFILE\"");
    assert!(
        sh.wait_for_after(mark, "profile-ok", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    sh.send_line("exit 0");
    let status = sh.try_exit(Duration::from_secs(3)).expect("shell exit");
    assert!(status.success(), "{status:?}");
    assert!(
        sh.home_path().join("logout-ran").exists(),
        "logout did not run in login shell"
    );
    drop(sh);
}

#[test]
fn interactive_subshell_isolation_background_and_ctrl_c() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );
    // Isolation and status in the interactive loop.
    let mark = sh.mark();
    sh.send_line("x=1; (x=2; echo sub=$x; cd /tmp; pwd); echo parent=$x; pwd");
    assert!(
        sh.wait_for_after(mark, "parent=1", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(out.contains("sub=2"), "{out:?}");
    assert!(out.contains("/tmp"), "{out:?}");
    assert!(out.contains("parent=1"), "{out:?}");
    assert!(sh.wait_prompt_after(mark, Duration::from_secs(3)));

    // Backgrounded subshell runs in the job table and wait collects it.
    let mark = sh.mark();
    sh.send_line("(sleep 0.05; echo BG-SUB) & wait; echo AFTER-WAIT");
    assert!(
        sh.wait_for_after(mark, "AFTER-WAIT", Duration::from_secs(4)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    let bg = out.find("BG-SUB").expect("background subshell output");
    let after = out.find("AFTER-WAIT").unwrap();
    assert!(bg < after, "wait did not order bg output first: {out:?}");
    assert!(sh.wait_prompt_after(mark, Duration::from_secs(3)));

    // Ctrl-C interrupts a subshell foreground job and the parent survives.
    let mark = sh.mark();
    sh.send_line("(sleep 30)");
    std::thread::sleep(Duration::from_millis(350));
    sh.ctrl_c();
    assert!(
        sh.wait_for_after(mark, "130", Duration::from_secs(4)),
        "Ctrl-C did not interrupt subshell: {:?}",
        sh.since(mark)
    );
    let mark = sh.mark();
    sh.send_line("echo STILL-ALIVE");
    assert!(
        sh.wait_for_after(mark, "STILL-ALIVE", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let status = sh.finish();
    assert!(status.success(), "{status:?}");
}

#[test]
fn interactive_process_substitution_and_prompt_return() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );
    let mark = sh.mark();
    sh.send_line("diff <(echo a) <(echo b); echo rc=$?");
    assert!(
        sh.wait_for_after(mark, "rc=1", Duration::from_secs(4)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(out.contains("< a"), "{out:?}");
    assert!(out.contains("> b"), "{out:?}");
    assert!(sh.wait_prompt_after(mark, Duration::from_secs(3)));
    let mark = sh.mark();
    sh.send_line("echo $(cat <(echo interactive-proc))");
    assert!(
        sh.wait_for_after(mark, "interactive-proc", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let status = sh.finish();
    assert!(status.success(), "{status:?}");
}

#[test]
fn interactive_shell_functions_and_locals() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );
    let mark = sh.mark();
    sh.send_line("f() { local x=2; echo \"f=$x:$1\"; }; x=1; f arg; echo out=$x");
    assert!(
        sh.wait_for_after(mark, "out=1", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(out.contains("f=2:arg"), "{out:?}");
    let mark = sh.mark();
    sh.send_line("f() { echo pipe; }; f | tr a-z A-Z");
    assert!(
        sh.wait_for_after(mark, "PIPE", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let status = sh.finish();
    assert!(status.success(), "{status:?}");
}

#[test]
fn ctrl_c_interrupts_foreground_job() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );
    let mark = sh.mark();
    sh.send_line("sleep 30");
    std::thread::sleep(Duration::from_millis(350));
    sh.ctrl_c();
    // The next prompt shows the 130 status segment once the job is interrupted.
    assert!(
        sh.wait_for_after(mark, "130", Duration::from_secs(4)),
        "Ctrl-C did not interrupt the job: {:?}",
        sh.since(mark)
    );
    // The shell is still alive and accepts the next command.
    let mark = sh.mark();
    sh.send_line("echo still-alive");
    assert!(
        sh.wait_for_after(mark, "still-alive", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}

#[test]
fn ctrl_z_jobs_bg_fg_roundtrip() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );

    // Start a long job and suspend it with Ctrl-Z.
    let mark = sh.mark();
    sh.send_line("sleep 30");
    std::thread::sleep(Duration::from_millis(350));
    sh.ctrl_z();
    assert!(
        sh.wait_for_after(mark, "Stopped", Duration::from_secs(4)),
        "Ctrl-Z did not stop the job: {:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(out.contains("sleep 30"), "expected job command: {out:?}");

    // `jobs` lists it as stopped.
    std::thread::sleep(Duration::from_millis(150));
    let mark = sh.mark();
    sh.send_line("jobs");
    assert!(
        sh.wait_for_after(mark, "Stopped", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(out.contains("sleep 30"), "{out:?}");

    // `bg` resumes it in the background.
    let mark = sh.mark();
    sh.send_line("bg");
    assert!(
        sh.wait_for_after(mark, "sleep 30 &", Duration::from_secs(3)),
        "expected bg resume message: {:?}",
        sh.since(mark)
    );
    let mark = sh.mark();
    sh.send_line("jobs");
    assert!(
        sh.wait_for_after(mark, "Running", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(out.contains("sleep 30"), "{out:?}");

    // `fg` brings it back to the foreground; interrupt it with Ctrl-C.
    let mark = sh.mark();
    sh.send_line("fg");
    std::thread::sleep(Duration::from_millis(350));
    sh.ctrl_c();
    assert!(
        sh.wait_for_after(mark, "130", Duration::from_secs(4)),
        "fg + Ctrl-C did not finish the job: {:?}",
        sh.since(mark)
    );
    // No jobs remain: the listing prints nothing before the marker command.
    std::thread::sleep(Duration::from_millis(150));
    let mark = sh.mark();
    sh.send_line("jobs; echo jobs-checked");
    assert!(
        sh.wait_for_after(mark, "jobs-checked", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(!out.contains("sleep 30"), "job should be gone: {out:?}");

    let _ = sh.finish();
}

#[test]
fn background_ampersand_and_wait_in_interactive_shell() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );

    let mark = sh.mark();
    sh.send_line("sleep 0.4 &");
    assert!(
        sh.wait_for_after(mark, "[1]", Duration::from_secs(3)),
        "expected job id notice: {:?}",
        sh.since(mark)
    );

    let mark = sh.mark();
    sh.send_line("jobs");
    assert!(
        sh.wait_for_after(mark, "Running", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    let out = sh.since(mark);
    assert!(out.contains("sleep 0.4"), "{out:?}");

    let mark = sh.mark();
    sh.send_line("wait; echo after-wait");
    assert!(
        sh.wait_for_after(mark, "after-wait", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );

    // Same-line background + wait.
    let mark = sh.mark();
    sh.send_line("sleep 0.2 & wait; echo combined-done");
    assert!(
        sh.wait_for_after(mark, "combined-done", Duration::from_secs(4)),
        "{:?}",
        sh.since(mark)
    );

    // wait collects and returns the background job's exit status through $?.
    let mark = sh.mark();
    sh.send_line("sh -c 'exit 7' & wait; echo bg-status=$?");
    assert!(
        sh.wait_for_after(mark, "bg-status=7", Duration::from_secs(4)),
        "{:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}

#[test]
fn completion_popup_appears_while_typing_and_tab_inserts() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );

    // Typing a prefix opens the completion popup without pressing Tab.
    let mark = sh.mark();
    sh.send("e");
    assert!(
        sh.wait_for_after(mark, "echo", Duration::from_secs(3)),
        "completion popup did not show echo while typing: {:?}",
        sh.since(mark)
    );
    assert!(
        sh.wait_for_after(mark, "export", Duration::from_secs(3)),
        "completion popup did not show export while typing: {:?}",
        sh.since(mark)
    );
    sh.ctrl_c();
    std::thread::sleep(Duration::from_millis(150));

    // Narrow the popup to one candidate, accept it with Tab, then finish the
    // command. Tab inserts the highlighted candidate into the buffer; it does
    // not run the command, and Enter is not needed to accept the popup.
    let mark = sh.mark();
    sh.send("ec");
    assert!(
        sh.wait_for_after(mark, "echo", Duration::from_secs(3)),
        "completion popup did not appear for 'ec': {:?}",
        sh.since(mark)
    );
    sh.tab(); // accept the highlighted suggestion "echo"
    std::thread::sleep(Duration::from_millis(200));
    sh.send("completed-arg");
    sh.enter();
    assert!(
        sh.wait_for_after(mark, "\ncompleted-arg", Duration::from_secs(3)),
        "completion did not produce an executable command: {:?}",
        sh.since(mark)
    );
    assert!(
        !sh.since(mark).contains("command not found"),
        "line was not completed correctly: {:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}

#[test]
fn auto_completion_popup_does_not_swallow_enter() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );

    // With the popup open on a partial command, Enter must run the line as
    // typed instead of accepting a suggestion the user never committed.
    let mark = sh.mark();
    sh.send("e");
    assert!(
        sh.wait_for_after(mark, "echo", Duration::from_secs(3)),
        "completion popup did not appear: {:?}",
        sh.since(mark)
    );
    sh.enter();
    assert!(
        sh.wait_for_after(mark, "command not found: e", Duration::from_secs(3)),
        "Enter with the popup open did not submit the typed line: {:?}",
        sh.since(mark)
    );

    // Typing a whole command with the popup active mid-line still runs it in
    // one Enter, and no empty "NO RECORDS FOUND" message flashes.
    std::thread::sleep(Duration::from_millis(150));
    let mark = sh.mark();
    sh.send("echo enter-runs-line");
    sh.enter();
    assert!(
        sh.wait_for_after(mark, "\nenter-runs-line", Duration::from_secs(3)),
        "command did not execute in one Enter: {:?}",
        sh.since(mark)
    );
    assert!(
        !sh.since(mark).contains("NO RECORDS FOUND"),
        "empty popup should never flash a message: {:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}

#[test]
fn completion_popup_after_sudo_offers_external_commands() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );
    // After `sudo` the next word is an external command; typing its prefix
    // opens the popup with PATH executables (not shell builtins/functions).
    let mark = sh.mark();
    sh.send("sudo gre");
    assert!(
        sh.wait_for_after(mark, "grep", Duration::from_secs(3)),
        "no completion popup for a command after sudo: {:?}",
        sh.since(mark)
    );
    sh.tab(); // accept grep
    std::thread::sleep(Duration::from_millis(150));
    sh.send("--version");
    sh.enter();
    assert!(
        sh.wait_for_after(mark, "GNU grep", Duration::from_secs(3)),
        "Tab after sudo did not complete the command: {:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}

#[test]
fn history_hint_and_ctrl_r_search() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );

    let mark = sh.mark();
    sh.send_line("echo history-payload");
    assert!(
        sh.wait_for_after(mark, "history-payload", Duration::from_secs(3)),
        "{:?}",
        sh.since(mark)
    );
    std::thread::sleep(Duration::from_millis(200));

    // Typing a prefix shows the rest of the history entry as an inline hint.
    let mark = sh.mark();
    sh.send("echo hist");
    assert!(
        sh.wait_for_after(mark, "ory-payload", Duration::from_secs(3)),
        "history hint missing: {:?}",
        sh.since(mark)
    );
    sh.ctrl_c();
    std::thread::sleep(Duration::from_millis(150));

    // Ctrl-R opens the incremental history search with our indicator text.
    let mark = sh.mark();
    sh.write_bytes(&[0x12]); // Ctrl-R
    sh.send("history-payload");
    assert!(
        sh.wait_for_after(
            mark,
            "reverse-search: history-payload",
            Duration::from_secs(3)
        ),
        "history search indicator missing: {:?}",
        sh.since(mark)
    );
    sh.enter(); // accept the match
    std::thread::sleep(Duration::from_millis(200));
    sh.enter(); // run it
    assert!(
        sh.wait_for_after(mark, "history-payload", Duration::from_secs(3)),
        "search result did not execute: {:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}

#[test]
fn multiline_validation_and_execution() {
    let mut sh = PtyShell::spawn(None, None, &[]);
    assert!(
        sh.wait_initial_prompt(Duration::from_secs(5)),
        "{:?}",
        sh.text()
    );

    let mark = sh.mark();
    sh.send("if true {");
    sh.enter();
    assert!(
        sh.wait_for_after(mark, "…", Duration::from_secs(3)),
        "continuation indicator missing: {:?}",
        sh.since(mark)
    );
    assert!(
        !sh.since(mark).contains("multi-line-output"),
        "must not execute early"
    );

    sh.send("echo multi-line-output");
    sh.enter();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !sh.since(mark).contains("multi-line-output\r\n"),
        "must still wait for closing brace"
    );

    sh.send("}");
    sh.enter();
    assert!(
        sh.wait_for_after(mark, "multi-line-output", Duration::from_secs(3)),
        "multiline command did not run: {:?}",
        sh.since(mark)
    );
    std::thread::sleep(Duration::from_millis(200));

    // Ctrl-C at a fresh prompt yields status 130 and does not exit.
    let mark = sh.mark();
    sh.ctrl_c();
    assert!(
        sh.wait_for_after(mark, "130", Duration::from_secs(3)),
        "Ctrl-C at the prompt should set status 130: {:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}

#[test]
fn prompt_is_async_and_repaints_when_git_is_slow() {
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q"]);
    git(repo.path(), &["checkout", "-q", "-b", "testbranch"]);
    git(
        repo.path(),
        &["commit", "-q", "--allow-empty", "-m", "init"],
    );

    // A `git` shim that stalls before delegating to the real binary.
    let fake = tempfile::tempdir().unwrap();
    let shim = fake.path().join("git");
    std::fs::write(&shim, "#!/bin/sh\nsleep 1.5\nexec /usr/bin/git \"$@\"\n").unwrap();
    std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old_path = std::env::var("PATH").unwrap_or_default();
    let path = format!("{}:{old_path}", fake.path().display());

    let started = Instant::now();
    let mut sh = PtyShell::spawn(Some(repo.path()), None, &[("PATH", &path)]);
    let got_prompt = sh.wait_initial_prompt(Duration::from_millis(900));
    let elapsed = started.elapsed();
    assert!(
        got_prompt,
        "first prompt should not wait for slow git ({elapsed:?}): {:?}",
        sh.text()
    );
    assert!(
        elapsed < Duration::from_millis(900),
        "prompt took {elapsed:?}"
    );
    // Git info is not available yet, so the branch cannot be on screen.
    assert!(
        !sh.text().contains("testbranch"),
        "git branch should not have been synchronously resolved: {:?}",
        sh.text()
    );

    // Input is accepted immediately while the slow git is still running.
    let mark = sh.mark();
    let typed_at = Instant::now();
    sh.send_line("echo fast-while-git-waits");
    assert!(
        sh.wait_for_after(mark, "fast-while-git-waits", Duration::from_millis(800)),
        "typing was blocked by slow git ({} ms): {:?}",
        typed_at.elapsed().as_millis(),
        sh.since(mark)
    );

    // Once the worker finishes, reedline repaints the prompt in place and the
    // branch appears without any further keystrokes.
    assert!(
        sh.wait_for_after(mark, "testbranch", Duration::from_secs(6)),
        "async git repaint did not show the branch: {:?}",
        sh.since(mark)
    );
    let _ = sh.finish();
}
