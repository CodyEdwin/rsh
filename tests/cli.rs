//! Integration tests for non-interactive modes (`-c`, scripts, stdin), native
//! execution, pipelines, redirections, globbing and builtins.

use std::path::Path;
use std::process::{Command, Output};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_rsh")
}

fn run(cwd: &Path, args: &[&str]) -> Output {
    Command::new(bin())
        .current_dir(cwd)
        .args(args)
        .env("NO_COLOR", "1")
        .env_remove("RSH_HISTORY_FILE")
        .output()
        .expect("run rsh")
}

fn run_c(cwd: &Path, code: &str) -> Output {
    run(cwd, &["-c", code])
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

#[test]
fn version_help_and_bad_options() {
    let dir = tempfile::tempdir().unwrap();
    let v = run(dir.path(), &["--version"]);
    assert!(v.status.success());
    assert!(stdout(&v).starts_with("rsh "));
    assert!(stdout(&v).contains("reichsh"));
    let h = run(dir.path(), &["--help"]);
    assert!(h.status.success());
    assert!(stdout(&h).contains("USAGE"));
    assert!(stdout(&h).contains("--command"));
    let bad = run(dir.path(), &["--bogus"]);
    assert_eq!(code(&bad), 2);
    assert!(stderr(&bad).contains("unknown option"));
    let missing = run(dir.path(), &["-c"]);
    assert_eq!(code(&missing), 2);
}

#[test]
fn command_mode_language_smoke() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), r#"let x = 1 + 2; print("x={x}")"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "x=3\n");

    let o = run_c(
        dir.path(),
        r#"fn fact(n) { if n <= 1 { return 1 }; n * fact(n - 1) }; print(fact(6))"#,
    );
    assert_eq!(stdout(&o), "720\n");

    // A final non-nil value in -c mode is echoed like the interactive REPL.
    let o = run_c(dir.path(), "1 + 2 * 3");
    assert_eq!(stdout(&o), "7\n");

    let o = run_c(
        dir.path(),
        r#"for x in [1, 2, 3] { if x > 1 { print(x) } }"#,
    );
    assert_eq!(stdout(&o), "2\n3\n");
}

#[test]
fn script_and_stdin_modes_do_not_echo_final_values() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("s.rsh");
    std::fs::write(&script, "let x = 40\nprint(\"answer={x + 2}\")\n1 + 2\n").unwrap();
    let o = run(dir.path(), &[script.to_str().unwrap()]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "answer=42\n");

    // Execute a script that ends with a failing command: exit status follows.
    let fail = dir.path().join("fail.rsh");
    std::fs::write(&fail, "false\n").unwrap();
    let o = run(dir.path(), &[fail.to_str().unwrap()]);
    assert_eq!(code(&o), 1);

    // Stdin script mode.
    let mut child = Command::new(bin())
        .current_dir(dir.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"print(\"from stdin\")\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(stdout(&out), "from stdin\n");
}

#[test]
fn readme_examples_work() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), r#"let name = "reich"; print("hello {name}")"#);
    assert_eq!(stdout(&o), "hello reich\n");

    let o = run_c(
        dir.path(),
        r#"fn hi(who) { print("hi {who}") }; for f in ls("/etc") { if "release" in f { hi(f) } }"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        stdout(&o).contains("hi os-release") || stdout(&o).contains("hi arch-release"),
        "{}",
        stdout(&o)
    );

    let o = run_c(
        dir.path(),
        r#"ls("/etc") | where { |f| "os-release" in f } | each { |f| print(f) }"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "os-release\n");

    let o = run_c(
        dir.path(),
        r#"ls -la /etc | where { |l| "os-release" in l } | each { |l| print(l) }"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("os-release"), "{out}");
}

#[test]
fn builtin_commands_and_pipelines() {
    let dir = tempfile::tempdir().unwrap();
    // echo into native filters and external tools
    let o = run_c(dir.path(), r#"echo "a b c" | tr " " "\n" | sort -r"#);
    assert_eq!(stdout(&o), "c\nb\na\n");
    let o = run_c(dir.path(), r#"echo "a b c" | tr " " "\n" | sort"#);
    assert_eq!(stdout(&o), "a\nb\nc\n");
    let o = run_c(
        dir.path(),
        r#"echo hi | where { |x| x == "hi" } | each { |x| print("got {x}") }"#,
    );
    assert_eq!(stdout(&o), "got hi\n");

    // structured builtins over values
    let o = run_c(
        dir.path(),
        r#"range(1, 4) | map { |x| x * 2 } | each { |x| print(x) }"#,
    );
    assert_eq!(stdout(&o), "2\n4\n6\n8\n");
    let o = run_c(
        dir.path(),
        r#"range(1, 4) | where { |x| x % 2 == 0 } | each { |x| print(x) }"#,
    );
    assert_eq!(stdout(&o), "2\n4\n");
    let o = run_c(dir.path(), r#"[3, 1, 2] | sort | each { |x| print(x) }"#);
    assert_eq!(stdout(&o), "1\n2\n3\n");
    let o = run_c(
        dir.path(),
        r#"["bbb", "a", "cc"] | sort { |s| len(s) } | each { |s| print(s) }"#,
    );
    assert_eq!(stdout(&o), "a\ncc\nbbb\n");

    // first/last/take/skip/len/json/save/open
    let o = run_c(
        dir.path(),
        r#"let xs = [10, 20, 30]; print("{first(xs)} {last(xs)}"); print(join(take(xs, 2), ",")); print(join(skip(xs, 1), ","))"#,
    );
    assert_eq!(stdout(&o), "10 30\n10,20\n20,30\n");
    let o = run_c(dir.path(), r#"print(json({name: "rsh", ok: true}))"#);
    assert!(stdout(&o).contains("\"name\": \"rsh\""), "{}", stdout(&o));
    let o = run_c(
        dir.path(),
        r#"save("f.txt", "saved"); print(open("f.txt"))"#,
    );
    assert_eq!(stdout(&o), "saved\n");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("f.txt")).unwrap(),
        "saved"
    );

    // env builtin returns a map for the structured pipeline; external env with
    // arguments is the real utility.
    let o = run_c(
        dir.path(),
        r#"env | where { |k| k == "PATH" } | each { |k| print(k) }"#,
    );
    assert_eq!(stdout(&o), "PATH\n");
    let o = run_c(
        dir.path(),
        r#"env RSH_INTEGRATION_TEST=ok sh -c 'echo $RSH_INTEGRATION_TEST'"#,
    );
    assert_eq!(stdout(&o), "ok\n");

    // print/echo output redirection works for builtins.
    let o = run_c(
        dir.path(),
        r#"echo one > out.txt; echo two >> out.txt; cat out.txt"#,
    );
    assert_eq!(stdout(&o), "one\ntwo\n");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("out.txt")).unwrap(),
        "one\ntwo\n"
    );
}

#[test]
fn external_execution_uses_path_and_status_codes() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), "false");
    assert_eq!(code(&o), 1);
    let o = run_c(dir.path(), "true");
    assert_eq!(code(&o), 0);
    let o = run_c(dir.path(), "definitely_not_a_command_xyz");
    assert_eq!(code(&o), 127);
    assert!(stderr(&o).contains("command not found"));
    let o = run_c(dir.path(), "definitely_not_a_command_xyz || echo fallback");
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o), "fallback\n");
    let o = run_c(dir.path(), "false && echo no || echo yes");
    assert_eq!(stdout(&o), "yes\n");
    let o = run_c(dir.path(), "false && echo no");
    assert_eq!(code(&o), 1);
    assert_eq!(stdout(&o), "");

    // Permission denied -> 126.
    let noexec = dir.path().join("noexec");
    std::fs::write(&noexec, "#!/bin/sh\necho nope\n").unwrap();
    let o = run_c(dir.path(), "./noexec");
    assert_eq!(code(&o), 126);
    assert!(stderr(&o).contains("permission denied"), "{}", stderr(&o));

    // Resolve via a custom PATH entry.
    let bin_dir = dir.path().join("bin");
    std::fs::create_dir(&bin_dir).unwrap();
    let tool = bin_dir.join("mytool");
    std::fs::write(&tool, "#!/bin/sh\necho tool-ran \"$@\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = Command::new(bin());
    cmd.current_dir(dir.path()).args(["-c", "mytool a b"]);
    let old_path = std::env::var("PATH").unwrap_or_default();
    cmd.env("PATH", format!("{}:{old_path}", bin_dir.display()));
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "tool-ran a b\n");
}

#[test]
fn pure_external_pipeline_is_a_real_os_pipeline() {
    let dir = tempfile::tempdir().unwrap();
    // `head -n 1` closes the pipe after one line. If `yes` inherited Rust's
    // ignored SIGPIPE, `yes` would not terminate promptly and be killed with
    // status 141 by timeout; a real shell pipeline completes immediately.
    let start = std::time::Instant::now();
    let o = run_c(dir.path(), "yes rsh | head -n 3");
    assert!(o.status.success(), "stderr: {}", stderr(&o));
    assert_eq!(stdout(&o), "rsh\nrsh\nrsh\n");
    assert!(start.elapsed() < std::time::Duration::from_secs(3));

    // Large data through a 3-stage pipeline (checks we don't deadlock).
    let o = run_c(dir.path(), "seq 1 20000 | grep 99 | wc -l");
    assert!(o.status.success(), "{}", stderr(&o));
    let n: usize = stdout(&o).trim().parse().unwrap();
    assert!(n > 0);

    // Exit status is the last stage's status.
    let o = run_c(dir.path(), "false | true");
    assert_eq!(code(&o), 0);
    let o = run_c(dir.path(), "true | false");
    assert_eq!(code(&o), 1);
}

#[test]
fn redirections_and_globs() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(
        dir.path(),
        r#"sh -c "echo err >&2; echo out" 2> err.txt; cat err.txt"#,
    );
    assert_eq!(stdout(&o), "out\nerr\n");
    let o = run_c(
        dir.path(),
        "echo data > data.txt; cat < data.txt; echo more >> data.txt; wc -l < data.txt | tr -d ' '",
    );
    assert_eq!(stdout(&o), "data\n2\n");

    // Input redirection of a builtin.
    std::fs::write(dir.path().join("lines.txt"), "alpha\nbeta\ngamma\n").unwrap();
    let o = run_c(dir.path(), r#"where { |l| "beta" in l } < lines.txt"#);
    assert_eq!(stdout(&o), "beta\n");

    // Output redirection of a value pipeline.
    let o = run_c(
        dir.path(),
        r#"ls("/etc") | where { |f| "os-release" in f } > picked.txt; cat picked.txt"#,
    );
    assert_eq!(stdout(&o), "os-release\n");

    // Globbing only expands unquoted wildcards (isolated directory so files
    // created above don't participate).
    let glob_dir = tempfile::tempdir().unwrap();
    for f in ["a.txt", "b.txt", "c.md", ".hidden.txt"] {
        std::fs::write(glob_dir.path().join(f), "x").unwrap();
    }
    let o = run_c(glob_dir.path(), r#"printf "%s\n" *.txt"#);
    assert_eq!(stdout(&o), "a.txt\nb.txt\n");
    let o = run_c(glob_dir.path(), r#"printf "%s\n" '*.txt'"#);
    assert_eq!(stdout(&o), "*.txt\n");
    let o = run_c(glob_dir.path(), r#"printf "%s\n" *.nomatch"#);
    assert_eq!(stdout(&o), "*.nomatch\n");

    // Quoting, escapes, interpolation and command arguments.
    let o = run_c(
        dir.path(),
        r#"let who = "world"; printf "%s|%s|%s\n" "hello {who}" '$who' hello\ world"#,
    );
    assert_eq!(stdout(&o), "hello world|$who|hello world\n");

    // Missing redirection target fails cleanly with status 1.
    let o = run_c(dir.path(), "cat < no_such_file_xyz");
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("no_such_file_xyz"));
}

#[test]
fn background_jobs_and_wait_noninteractive() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), "sleep 0.1 & echo foreground; wait; echo done");
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    let fg = out.find("foreground").expect(&out);
    let done = out.find("done").expect(&out);
    assert!(fg < done, "{out}");
    // `wait` actually waited: the marker is written by the background job.
    let marker = dir.path().join("marker");
    let cmd = format!(
        "sh -c 'sleep 0.2; echo bg > {}' & wait; cat {}",
        marker.display(),
        marker.display()
    );
    let o = run_c(dir.path(), &cmd);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "bg\n");

    // Background exit status is collected by wait.
    let o = run_c(dir.path(), "sh -c 'exit 7' & wait; echo status=$?");
    assert_eq!(stdout(&o), "status=7\n");
}

#[test]
fn aliases_exports_and_source_in_scripts() {
    let dir = tempfile::tempdir().unwrap();
    let inc = dir.path().join("inc.rsh");
    std::fs::write(&inc, "let included = 41\nfn plus_one(x) { x + 1 }\n").unwrap();
    let script = format!(
        "source \"{}\"\nprint(plus_one(included))\nexport RSH_SCRIPT_VAR=abc\nsh -c 'echo $RSH_SCRIPT_VAR'\n",
        inc.display()
    );
    let o = run_c(dir.path(), &script);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "42\nabc\n");

    // Non-interactive alias definitions are accepted but not expanded (v0
    // semantics: aliases are an interactive convenience).
    let o = run_c(dir.path(), "alias hi='echo ALIASED'; hi");
    assert_eq!(code(&o), 127);
    assert!(
        stderr(&o).contains("command not found: hi"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn errors_are_reported_and_do_not_panic() {
    let dir = tempfile::tempdir().unwrap();
    for (src, needle) in [
        ("missing_variable()", "undefined variable"),
        ("1 / 0", "division by zero"),
        ("[1][5]", "out of range"),
        ("break", "outside a loop"),
        ("if x {", "unclosed"),
        ("let = 3", "expected variable name"),
        ("cd /definitely/not/a/dir", "cd:"),
        ("where { |x| x + }", "expected"),
    ] {
        let o = run_c(dir.path(), src);
        assert!(!o.status.success(), "{src:?} should fail");
        let combined = format!("{}{}", stdout(&o), stderr(&o));
        assert!(
            combined.to_lowercase().contains(&needle.to_lowercase()),
            "for {src:?} expected {needle:?} in {combined:?}"
        );
    }
    // A failing command inside a script does not abort the following lines
    // (shell semantics, unlike v0's exception-based executor).
    let o = run_c(dir.path(), "definitely_not_a_command_xyz\necho continued");
    assert_eq!(code(&o), 0);
    assert!(stdout(&o).contains("continued"));
    let o = run_c(dir.path(), "cd /definitely/not/a/dir\necho after-cd");
    assert!(stdout(&o).contains("after-cd"), "{}", stdout(&o));
}

#[test]
fn exit_builtin_sets_process_status_and_stops() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), "exit 7; echo not-reached");
    assert_eq!(code(&o), 7);
    assert_eq!(stdout(&o), "");
    let o = run_c(dir.path(), "false; exit");
    assert_eq!(code(&o), 1);
    let o = run_c(dir.path(), "exit notanumber");
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("not a number"));
}

#[test]
fn v0_builtins_cd_pwd_help_export_unset() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    std::fs::create_dir(&sub).unwrap();
    // cd/pwd work inside one -c string; `pwd` prints its value as command output.
    let o = run_c(dir.path(), "pwd; cd sub; pwd; cd -; pwd");
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    let lines: Vec<&str> = out.lines().collect();
    let canonical = |p: &Path| p.canonicalize().unwrap().display().to_string();
    assert_eq!(lines.len(), 3, "{out:?}");
    assert_eq!(lines[0], dir.path().display().to_string());
    assert_eq!(lines[1], canonical(&sub));
    assert_eq!(lines[2], canonical(dir.path()));

    let o = run_c(dir.path(), "help");
    assert!(stdout(&o).contains("rsh quick reference"));
    assert!(stdout(&o).contains("jobs / fg / bg"));

    // export is visible to children; unset removes it again.
    let o = run_c(
        dir.path(),
        "export RSH_BUILTIN_TEST=visible; sh -c 'echo $RSH_BUILTIN_TEST'; unset RSH_BUILTIN_TEST; sh -c 'echo [$RSH_BUILTIN_TEST]'",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "visible\n[]\n");

    // alias/unalias listings.
    let o = run_c(dir.path(), "alias ll='ls -l'; alias; unalias ll; alias");
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.contains("alias ll='ls -l'"), "{out:?}");
    assert_eq!(out.matches("alias ll=").count(), 1, "{out:?}");
}

#[test]
fn expression_read_builtin_reads_stdin() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(bin())
        .current_dir(dir.path())
        .args(["-c", "print(read(\"prompt> \"))"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"typed line\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("prompt> "), "{text:?}");
    assert!(text.contains("typed line"), "{text:?}");
}

#[test]
fn login_shell_imports_profile_environment_without_breaking_failures() {
    use std::os::unix::process::CommandExt;
    let dir = tempfile::tempdir().unwrap();
    let extra = dir.path().join("extrabin");
    std::fs::create_dir(&extra).unwrap();
    std::fs::write(
        dir.path().join(".bash_profile"),
        "export RSH_PROFILE_TEST=profile-ok\nif [ -f \"$HOME/.bashrc\" ]; then . \"$HOME/.bashrc\"; fi\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".bashrc"),
        "case $- in *i*) ;; *) return;; esac\nexport RSH_BASHRC_TEST=interactive-bashrc-ok\nexport PATH=\"$HOME/extrabin:$PATH\"\n",
    )
    .unwrap();

    let clean = |program: &Path, login_flag: bool, argv0_login: bool| {
        let mut cmd = Command::new(program);
        if argv0_login {
            cmd.arg0("-rsh");
        }
        cmd.env_clear()
            .env("HOME", dir.path())
            .env("USER", "tester")
            .env("LOGNAME", "tester")
            .env("TERM", "xterm-256color")
            .env("PATH", "/usr/bin:/bin");
        if login_flag {
            cmd.arg("-l");
        }
        if login_flag || argv0_login {
            cmd.args([
                "-c",
                r#"print(env("RSH_PROFILE_TEST") + "|" + env("RSH_BASHRC_TEST") + "|" + env("JAVA_HOME")); print(env("PATH"))"#,
            ]);
        } else {
            cmd.args([
                "-c",
                r#"print(env("RSH_PROFILE_TEST") + "|" + env("RSH_BASHRC_TEST")); print(env("PATH"))"#,
            ]);
        }
        cmd.output().expect("run rsh")
    };

    // Non-login shells never run bash profiles: inherited env is untouched.
    let out = clean(Path::new(bin()), false, false);
    assert!(out.status.success(), "{}", stderr(&out));
    let out_text = stdout(&out);
    let lines: Vec<&str> = out_text.lines().collect();
    assert_eq!(lines.first().copied(), Some("|"), "{lines:?}");
    assert_eq!(lines.get(1).copied(), Some("/usr/bin:/bin"), "{lines:?}");

    // `-l`/`--login` imports the environment from bash's login + interactive
    // profiles (/etc/profile, ~/.bash_profile, ~/.bashrc), including PATH
    // additions and exported tool variables.
    for out in [
        clean(Path::new(bin()), true, false),
        clean(Path::new(bin()), false, true),
    ] {
        assert!(out.status.success(), "{}", stderr(&out));
        let out_text = stdout(&out);
        let lines: Vec<&str> = out_text.lines().collect();
        assert!(
            lines
                .first()
                .is_some_and(|l| l.starts_with("profile-ok|interactive-bashrc-ok|")),
            "{lines:?}"
        );
        let path = lines.get(1).copied().unwrap_or("");
        assert!(
            path.starts_with(&format!("{}:", extra.display())),
            "profile PATH addition missing: {path:?}"
        );
        assert!(path.contains("/usr/local/bin"), "{path:?}");
    }

    // A broken profile must not stop a login shell from starting: the bash
    // helper exits before printing the environment marker, import is skipped,
    // and the inherited environment is used.
    let broken = tempfile::tempdir().unwrap();
    std::fs::write(broken.path().join(".bash_profile"), "exit 7\n").unwrap();
    let out = Command::new(bin())
        .env_clear()
        .env("HOME", broken.path())
        .env("USER", "tester")
        .env("PATH", "/usr/bin:/bin")
        .args(["-l", "-c", r#"print("survived=" + env("PATH"))"#])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "survived=/usr/bin:/bin\n");
}

#[test]
fn binary_has_no_python_dependency() {
    let dir = tempfile::tempdir().unwrap();
    // Run with a minimal PATH that contains no python binary at all.
    let mut cmd = Command::new(bin());
    cmd.current_dir(dir.path())
        .env("PATH", "/usr/bin:/bin")
        .args([
            "-c",
            "echo no-python | tr a-z A-Z; ls(\"/etc\") | where { |f| \"os-release\" in f } | each { |f| print(f) }",
        ]);
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "NO-PYTHON\nos-release\n");
    // Default runtime path never invokes bash for external commands: verify by
    // putting a trapping `bash` first on PATH and running an external tool.
    let trap = dir.path().join("trapbin");
    std::fs::create_dir(&trap).unwrap();
    let bash_trap = trap.join("bash");
    std::fs::write(&bash_trap, "#!/bin/sh\necho TRAPPED >&2\nexit 99\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bash_trap, std::fs::Permissions::from_mode(0o755)).unwrap();
    let old_path = std::env::var("PATH").unwrap_or_default();
    let out = Command::new(bin())
        .current_dir(dir.path())
        .env("PATH", format!("{}:{old_path}", trap.display()))
        .args(["-c", "printf ok; echo hi | tr a-z A-Z"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "okHI\n");
    assert!(!stderr(&out).contains("TRAPPED"), "{}", stderr(&out));
}
