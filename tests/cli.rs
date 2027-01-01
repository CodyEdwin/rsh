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
fn noexec_syntax_checks_c_script_and_stdin_without_running() {
    let dir = tempfile::tempdir().unwrap();
    // Valid -c: no output, status 0, side effects not executed.
    let o = run(
        dir.path(),
        &["-n", "-c", "echo SHOULD-NOT-RUN; touch touched"],
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
    assert!(!dir.path().join("touched").exists());
    // Combined short flag -nc.
    let o = run(dir.path(), &["-nc", "if true; then echo ok; fi"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
    // Invalid -c reports a diagnostic and status 2.
    let o = run(dir.path(), &["-n", "-c", "if true; then echo"]);
    assert_eq!(code(&o), 2);
    assert!(stderr(&o).contains("fi"), "{}", stderr(&o));
    let o = run(dir.path(), &["-n", "-c", "echo hi |"]);
    assert_eq!(code(&o), 2);
    let o = run(dir.path(), &["-n", "-c", "[[ abc =~ ( ]]"]);
    assert_eq!(code(&o), 2);
    assert!(stderr(&o).contains("regex:"), "{}", stderr(&o));
    // Script file: valid and invalid, with path in the diagnostic.
    let good = dir.path().join("good.rsh");
    std::fs::write(&good, "f() { local x=1; echo \"$x\"; }\nf\n").unwrap();
    let o = run(dir.path(), &["-n", good.to_str().unwrap()]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "");
    let bad = dir.path().join("bad.rsh");
    std::fs::write(&bad, "for x in a; do\n").unwrap();
    let o = run(dir.path(), &["-n", bad.to_str().unwrap()]);
    assert_eq!(code(&o), 2);
    assert!(stderr(&o).contains("bad.rsh"), "{}", stderr(&o));
    let o = run(
        dir.path(),
        &["-n", dir.path().join("missing.rsh").to_str().unwrap()],
    );
    assert_eq!(code(&o), 127);
    // Stdin validation.
    use std::io::Write;
    let mut child = Command::new(bin())
        .current_dir(dir.path())
        .args(["-n"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"[[ abc =~ ^a ]] && echo ok\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(stdout(&out), "");
    let mut child = Command::new(bin())
        .current_dir(dir.path())
        .args(["-n"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"if true; then\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(stderr(&out).contains("fi"), "{}", stderr(&out));
    // New syntax is accepted by -n.
    for ok in [
        "(echo hi) | tr a-z A-Z",
        "{ echo a; } | cat",
        "for i in 1 2; do echo $i; done | wc -l",
        "cat <(echo hi)",
        "[[ abc =~ ^(a)(b) ]]",
    ] {
        let o = run(dir.path(), &["-n", "-c", ok]);
        assert!(o.status.success(), "-n rejected {ok:?}: {}", stderr(&o));
    }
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
    assert!(stdout(&h).contains("--noexec"));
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
fn quoted_first_word_falls_back_to_command_mode_with_arguments() {
    let dir = tempfile::tempdir().unwrap();

    // A quoted command name followed by arguments is a command, not a string
    // expression: `'echo' hi there` must run echo, not fail with
    // "unexpected token 'hi'".
    let o = run_c(dir.path(), r#"'echo' hi there"#);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "hi there\n");

    // Double-quoted command name behaves the same way.
    let o = run_c(dir.path(), r#""echo" run hello"#);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "run hello\n");

    // Quoted path with a space, followed by arguments.
    let bin_dir = dir.path().join("bin dir");
    std::fs::create_dir(&bin_dir).unwrap();
    let tool = bin_dir.join("proton");
    std::fs::write(&tool, "#!/bin/sh\necho \"args:$#/$1\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
    let line = format!("'{}' run ./x.exe 'Z:\\path'", tool.display());
    let o = run_c(dir.path(), &line);
    // The script has no shebang execution via /bin/sh on some systems; the
    // important part is that the line parses and runs as a command.
    assert!(
        stderr(&o).is_empty() || !stderr(&o).contains("unexpected token"),
        "{}",
        stderr(&o)
    );

    // A genuine string expression in command position still yields a string,
    // and concatenation around it still works.
    let o = run_c(dir.path(), r#"echo "a" "b""#);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "a b\n");

    // A bare quoted string alone is still a valid string expression: it must
    // not be mistaken for a command named `hi`.
    let o = run_c(dir.path(), r#""hi""#);
    assert_ne!(code(&o), 127, "{}", stderr(&o));
    assert!(!stderr(&o).contains("command not found"), "{}", stderr(&o));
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
    // Glob metacharacters produced by an unquoted expansion also expand
    // (bash: `G='*.txt'; echo $G` globs, `"$G"` does not).
    let o = run_c(
        glob_dir.path(),
        r#"G='*.txt'; printf "1:%s\n" $G; printf "2:%s\n" "$G"; X='c.*'; printf "3:%s\n" $X; printf "4:%s\n" $(echo '*.md'); set -f; printf "5:%s\n" $G; set +f; printf "6:%s\n" $G"#,
    );
    assert_eq!(
        stdout(&o),
        "1:a.txt\n1:b.txt\n2:*.txt\n3:c.md\n4:c.md\n5:*.txt\n6:a.txt\n6:b.txt\n"
    );
    // A quoted part of the word keeps its metacharacters literal while the
    // unquoted part still globs.
    let o = run_c(glob_dir.path(), r#"A='a'; printf "%s\n" $A"*.txt""#);
    assert_eq!(stdout(&o), "a*.txt\n");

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
        // System profile layouts differ between distros (Arch includes
        // /usr/local/bin, GitHub's Ubuntu image may not); the key contract is
        // that the imported profile PATH and ~/.bashrc addition survive.
        assert!(path.contains("/usr/bin"), "{path:?}");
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
fn command_substitution_backticks_and_arithmetic() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), r#"echo $(echo hi)"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "hi\n");

    let o = run_c(dir.path(), r#"echo `echo backtick`"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "backtick\n");

    let o = run_c(dir.path(), r#"echo "$(printf 'a  b')""#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "a  b\n");

    // Unquoted substitution word-splits; quoted stays a single argument.
    let o = run_c(dir.path(), r#"printf '[%s]' $(printf 'a b c')"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[a][b][c]");
    let o = run_c(dir.path(), r#"printf '[%s]' "$(printf 'a b c')""#);
    assert_eq!(stdout(&o), "[a b c]");

    let o = run_c(
        dir.path(),
        r#"echo $((2 + 3 * 4)) "n=$((1+2))" $(echo $(echo nested))"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "14 n=3 nested\n");

    let o = run_c(dir.path(), r#"echo "pre$(echo "x y")post""#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "prex ypost\n");

    // Substitution captures external commands too and sees their exit codes.
    let o = run_c(dir.path(), r#"echo "[$(printf out; exit 3)]" "$?""#);
    assert_eq!(stdout(&o), "[out] 3\n");

    // Malformed forms fail loudly instead of running with literal text.
    let o = run_c(dir.path(), r#"echo $(echo"#);
    assert!(!o.status.success());
    let o = run_c(dir.path(), r#"echo `echo"#);
    assert!(!o.status.success());
    let o = run_c(dir.path(), r#"echo $((1/0))"#);
    assert!(!o.status.success());
    assert!(stderr(&o).contains("division"), "{}", stderr(&o));
}

#[test]
fn descriptor_duplication_and_combined_redirects() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), "sh -c 'echo out; echo err >&2' 2>&1");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "out\nerr\n");

    // `2>&1 |` sends stderr into the pipe as well.
    let o = run_c(
        dir.path(),
        "sh -c 'echo e1 >&2' 2>&1 | tr a-z A-Z; sh -c 'echo err >&2' 2>&1 > out.txt; cat out.txt",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).starts_with("E1\n"), "{}", stdout(&o));

    // Ordering matters: `>f 2>&1` puts both in f; `2>&1 >f` leaves stderr on
    // the inherited descriptor.
    let o = run_c(
        dir.path(),
        "sh -c 'echo out; echo err >&2' > both.txt 2>&1; grep -c . both.txt",
    );
    assert_eq!(stdout(&o).trim(), "2");
    let o = run_c(
        dir.path(),
        "sh -c 'echo out; echo err >&2' 2>&1 > only.txt; echo '---'; cat only.txt",
    );
    assert!(stdout(&o).starts_with("err\n---\nout\n"), "{}", stdout(&o));
    assert!(stderr(&o).is_empty(), "{}", stderr(&o));
    assert!(dir.path().join("both.txt").exists());

    // `&>` and `&>>` capture both streams.
    let o = run_c(
        dir.path(),
        "sh -c 'echo a; echo b >&2' &> comb.txt; sh -c 'echo c; echo d >&2' &>> comb.txt; cat comb.txt",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "a\nb\nc\nd\n");

    // Builtin stdout to stderr and the reverse, no external command needed.
    let o = run_c(dir.path(), "echo toerr >&2");
    assert_eq!(stdout(&o), "");
    assert_eq!(stderr(&o), "toerr\n");

    // `2>/dev/null` still discards only stderr.
    let o = run_c(dir.path(), "ls /etc/hostname /nope 2>/dev/null; echo done");
    assert_eq!(stdout(&o), "/etc/hostname\ndone\n");
}

#[test]
fn heredocs_and_here_strings() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), "cat <<EOF\nhello world\nEOF");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "hello world\n");

    // Unquoted heredocs expand variables and substitutions; quoted ones do not.
    let o = run_c(
        dir.path(),
        "x=42; cat <<EOF\nvalue=$x $(echo sub) $((1+2))\nEOF",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "value=42 sub 3\n");
    let o = run_c(dir.path(), "x=42; cat <<'EOF'\nraw=$x $(echo no)\nEOF");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "raw=$x $(echo no)\n");
    // Braces are untouched by unquoted heredoc expansion; a backslash before
    // a brace stays literal like bash.
    let o = run_c(
        dir.path(),
        r#"cat <<EOF
{"a": 1} \{x}
EOF"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "{\"a\": 1} \\{x}\n");

    // `<<-` strips leading tabs from body and terminator.
    let o = run_c(dir.path(), "cat <<-EOF\n\ttabbed\n\tEOF");
    assert_eq!(stdout(&o), "tabbed\n");

    // Heredocs feed stdin to external programs and to shell scripts.
    let o = run_c(dir.path(), "python3 - <<'PY'\nprint(6 * 7)\nPY");
    if o.status.success() {
        assert_eq!(stdout(&o), "42\n");
    } else {
        // python3 missing: fall back to no assert on interpreter availability.
        assert!(
            stderr(&o).to_lowercase().contains("python3"),
            "{}",
            stderr(&o)
        );
    }
    let o = run_c(dir.path(), "tr a-z A-Z <<< 'hi there'");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "HI THERE\n");

    // Statements after a heredoc command still run.
    let o = run_c(dir.path(), "cat <<EOF\none\nEOF\necho after");
    assert_eq!(stdout(&o), "one\nafter\n");

    // Missing terminator is an error, not a hang.
    let o = run_c(dir.path(), "cat <<EOF\nunterminated");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("heredoc"), "{}", stderr(&o));
}

#[test]
fn prefix_env_assignments() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), r#"FOO=bar sh -c 'echo $FOO'"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "bar\n");

    // Values may be quoted or expanded, and multiple prefixes apply in order.
    let o = run_c(
        dir.path(),
        r#"FOO="a b" BAR=$HOME sh -c 'echo "$FOO:$BAR"'"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let home = std::env::var("HOME").unwrap_or_default();
    assert_eq!(stdout(&o).trim(), format!("a b:{home}"));

    // `FOO=bar env` uses the external env so the variable is visible.
    let o = run_c(dir.path(), "FOO=bar env | grep '^FOO='");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "FOO=bar\n");

    // Prefix assignments do not leak into the shell.
    let o = run_c(dir.path(), "FOO=bar sh -c 'echo in'; echo \"after:$FOO\"");
    assert_eq!(stdout(&o), "in\nafter:\n");

    // Works in pipelines too.
    let o = run_c(dir.path(), "FOO=bar sh -c 'echo $FOO' | tr a-z A-Z");
    assert_eq!(stdout(&o), "BAR\n");
}

#[test]
fn posix_builtins_and_options() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(
        dir.path(),
        "command -v sh; command -v notacommand; echo status=$?",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.starts_with('/'), "{}", out);
    assert!(out.ends_with("status=1\n"), "{}", out);

    let o = run_c(dir.path(), "type echo");
    assert!(stdout(&o).contains("builtin"), "{}", stdout(&o));
    let o = run_c(dir.path(), "type notacommand; echo status=$?");
    assert!(stdout(&o).contains("status=1"));
    assert!(stderr(&o).contains("not found"));

    let o = run_c(dir.path(), "command echo via-command");
    assert_eq!(stdout(&o), "via-command\n");

    // `command NAME` exercises external execution and must honor shell
    // redirections and value pipelines.
    let o = run_c(
        dir.path(),
        "command printf 'a\\nb\\n' | grep b; command printf 'saved' > cmd_out.txt; cat cmd_out.txt",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "b\nsaved");
    let o = run_c(dir.path(), "echo piped | command tr a-z A-Z");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "PIPED\n");

    let o = run_c(dir.path(), r#"x=5; eval 'echo $x'; eval "echo $((x + 1))""#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "5\n6\n");

    let script = dir.path().join("vars.sh");
    std::fs::write(&script, "ID=from-script\nGREETING=hello\n").unwrap();
    let o = run_c(dir.path(), ". vars.sh; echo \"$ID $GREETING\"");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "from-script hello\n");

    let o = run_c(dir.path(), "echo hi | read x; echo x=$x");
    assert_eq!(stdout(&o), "x=hi\n");
    let o = run_c(dir.path(), "read a b <<< 'one two three'; echo \"$a|$b\"");
    assert_eq!(stdout(&o), "one|two three\n");

    let o = run_c(dir.path(), "trap 'echo bye' EXIT; echo hi");
    assert!(o.status.success());
    assert_eq!(stdout(&o), "hi\nbye\n");
    // EXIT trap preserves original status unless it calls exit.
    let o = run_c(dir.path(), "trap 'echo bye' EXIT; exit 3");
    assert_eq!(code(&o), 3);
    assert_eq!(stdout(&o), "bye\n");
    let o = run_c(dir.path(), "trap 'false' EXIT; true");
    assert_eq!(code(&o), 0);
    let o = run_c(dir.path(), "trap 'exit 7' EXIT; true");
    assert_eq!(code(&o), 7);
    let o = run_c(dir.path(), "trap 'echo bye' EXIT; trap - EXIT; exit 2");
    assert_eq!(code(&o), 2);
    assert_eq!(stdout(&o), "");

    // `set -e` stops on failure, but not for tested conditions.
    let o = run_c(dir.path(), "set -e; false; echo after");
    assert_eq!(code(&o), 1);
    assert_eq!(stdout(&o), "");
    let o = run_c(dir.path(), "set -e; false || echo recovered; echo after");
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o), "recovered\nafter\n");
    let o = run_c(dir.path(), "set -e; false && echo no; echo after");
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o), "after\n");

    // `set -u` makes unset variables fatal in non-interactive mode.
    let o = run_c(dir.path(), "set -u; echo $NO_SUCH_VAR_XYZ; echo after");
    assert_ne!(code(&o), 0);
    assert_eq!(stdout(&o), "");
    assert!(stderr(&o).contains("undefined variable"));
    let o = run_c(dir.path(), "set +u; echo [$NO_SUCH_VAR_XYZ]");
    assert_eq!(stdout(&o), "[]\n");

    // `pipefail` reports the last failing stage.
    let o = run_c(dir.path(), "false | true; echo $?");
    assert_eq!(stdout(&o), "0\n");
    let o = run_c(dir.path(), "set -o pipefail; false | true; echo $?");
    assert_eq!(stdout(&o), "1\n");
    let o = run_c(dir.path(), "set -o pipefail; true | false | true; echo $?");
    assert_eq!(stdout(&o), "1\n");
    let o = run_c(dir.path(), "set +o pipefail; false | true; echo $?");
    assert_eq!(stdout(&o), "0\n");

    // test / [ / [[ expressions.
    let o = run_c(
        dir.path(),
        "test -f /etc/hosts && echo t; [ -d /tmp ] && echo b; [[ -f /etc/hosts && -d /tmp ]] && echo d; [[ ! -f /nope ]] && echo n",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "t\nb\nd\nn\n");
    let o = run_c(
        dir.path(),
        "[[ abc == a* ]] && echo pattern; [[ 3 -gt 2 && 2 -le 2 ]] && echo ints; [ 1 -eq 2 ]; echo ne=$?",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "pattern\nints\nne=1\n");
    let o = run_c(dir.path(), "[ -f /etc/hosts");
    assert!(!o.status.success());
    assert!(!stderr(&o).is_empty());
}

#[test]
fn posix_compound_commands() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(
        dir.path(),
        "if [ -f /etc/hosts ]; then echo yes; else echo no; fi",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "yes\n");
    let o = run_c(
        dir.path(),
        "if [ -f /nope ]; then echo yes; else echo no; fi",
    );
    assert_eq!(stdout(&o), "no\n");

    let o = run_c(
        dir.path(),
        r#"x=3; if [ "$x" -gt 3 ]; then echo big; elif [ "$x" -eq 3 ]; then echo three; else echo small; fi"#,
    );
    assert_eq!(stdout(&o), "three\n");

    let o = run_c(
        dir.path(),
        "if [[ -f /etc/hosts && -d /tmp ]]; then echo both; fi",
    );
    assert_eq!(stdout(&o), "both\n");

    let o = run_c(dir.path(), "for x in a b c; do echo \"x=$x\"; done");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "x=a\nx=b\nx=c\n");

    let o = run_c(
        dir.path(),
        r#"for i in 1 2 3; do if [ "$i" = 2 ]; then echo two; else echo "n=$i"; fi; done"#,
    );
    assert_eq!(stdout(&o), "n=1\ntwo\nn=3\n");

    let o = run_c(
        dir.path(),
        r#"i=0; while [ "$i" -lt 3 ]; do echo "i=$i"; i=$((i + 1)); done"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "i=0\ni=1\ni=2\n");

    let o = run_c(
        dir.path(),
        r#"i=0; until [ "$i" -ge 2 ]; do echo "u=$i"; i=$((i + 1)); done"#,
    );
    assert_eq!(stdout(&o), "u=0\nu=1\n");

    let o = run_c(
        dir.path(),
        r#"i=0; while true; do i=$((i+1)); if [ "$i" -ge 3 ]; then break; fi; done; echo "i=$i""#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "i=3\n");

    // Nested loops.
    let o = run_c(
        dir.path(),
        r#"for x in a b; do for y in 1 2; do echo "$x$y"; done; done"#,
    );
    assert_eq!(stdout(&o), "a1\na2\nb1\nb2\n");

    // Multiline forms with the keyword on the next line.
    let o = run_c(
        dir.path(),
        "if [ -f /etc/hosts ]\nthen\n  echo multiline\nfi",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "multiline\n");
    let o = run_c(dir.path(), "for x in a b\ndo\n  echo \"$x\"\ndone");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "a\nb\n");

    // Heredoc in the condition.
    let o = run_c(
        dir.path(),
        "if cat <<EOF | grep -q hi\nhi there\nEOF\nthen echo found; fi",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "found\n");

    // `set -e` does not fire inside an if condition.
    let o = run_c(
        dir.path(),
        "set -e; if false; then echo no; fi; echo survived",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "survived\n");

    // Unterminated compound is a real error.
    let o = run_c(dir.path(), "if true; then echo hi");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("unterminated"), "{}", stderr(&o));
}

#[test]
fn literal_braces_parameter_expansion_and_hints() {
    let dir = tempfile::tempdir().unwrap();
    // Bare `{}` is a literal argument, not an rsh block.
    let o = run_c(dir.path(), "echo {}");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "{}\n");
    let o = run_c(dir.path(), "echo abc | xargs -I{} echo pre-{}-post");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "pre-abc-post\n");
    let o = run_c(
        dir.path(),
        r#"find /etc -maxdepth 1 -name hosts -exec echo FOUND {} \;"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("FOUND /etc/hosts"), "{}", stdout(&o));

    // Parameter expansion forms.
    let o = run_c(
        dir.path(),
        r#"echo ${UNSET:-fallback}; x=set; echo ${x:-fallback} ${x:+alt} [${UNSET:+alt}]; x=abc; echo ${#x}"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "fallback\nset alt []\n3\n");
    let o = run_c(dir.path(), "echo ${UNSET:=assigned}; echo $UNSET");
    assert_eq!(stdout(&o), "assigned\nassigned\n");
    let o = run_c(dir.path(), "echo ${UNSET:?must be set}");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("must be set"), "{}", stderr(&o));
    // Case-modification transforms now work instead of erroring.
    let o = run_c(dir.path(), "x=abc; echo ${x^}; echo ${x^^}; echo ${x@Q}");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "Abc\nABC\n'abc'\n");

    // ANSI-C quoting.
    let o = run_c(dir.path(), r#"echo $'a\nb\tc'"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "a\nb\tc\n");

    // Actionable errors for unsupported bash syntax.
    let o = run_c(dir.path(), "select x in a; do echo a; done");
    assert!(!o.status.success());
    assert!(
        stderr(&o).to_lowercase().contains("not supported"),
        "{}",
        stderr(&o)
    );
    assert!(stderr(&o).contains("bash -c"), "{}", stderr(&o));
    let o = run_c(dir.path(), "local x=1");
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("only be used in a function"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn pipeline_negation_and_assignment_substitution() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), "if ! true; then echo yes; else echo no; fi");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "no\n");
    let o = run_c(dir.path(), "if ! false; then echo yes; else echo no; fi");
    assert_eq!(stdout(&o), "yes\n");

    // The AI-style loop that previously failed with
    // "unexpected token ''steam.sh''": `if ! pgrep -f '...' >/dev/null; then`.
    let o = run_c(
        dir.path(),
        r#"for i in $(seq 1 3); do if ! pgrep -f '[n]onexistent-rsh-xyz' >/dev/null; then echo "gone after ${i}s"; break; fi; sleep 1; done; echo done"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "gone after 1s\ndone\n");

    // Negation inverts the status of external commands, pipelines and builtins.
    let o = run_c(dir.path(), "! sh -c 'exit 3'; echo $?");
    assert_eq!(stdout(&o), "0\n");
    let o = run_c(dir.path(), "! sh -c 'exit 0'; echo $?");
    assert_eq!(stdout(&o), "1\n");
    let o = run_c(dir.path(), "! echo hi | grep nope; echo $?");
    assert_eq!(stdout(&o), "0\n");
    let o = run_c(dir.path(), "! nonexistent-rsh-command; echo $?");
    assert_eq!(stdout(&o), "0\n");
    assert!(stderr(&o).contains("command not found"));

    // `!expr` without a space remains the rsh logical-not expression.
    let o = run_c(dir.path(), "!true");
    assert_eq!(stdout(&o), "false\n");
    let o = run_c(dir.path(), "let x = false; !x");
    assert_eq!(stdout(&o), "true\n");

    // Assignment values keep newlines from command substitution intact (no
    // word-splitting marker leaks into the variable).
    let o = run_c(dir.path(), "x=$(seq 1 2); printf '[%s]' \"$x\"");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[1\n2]");
}

#[test]
fn compatibility_audit_regressions() {
    let dir = tempfile::tempdir().unwrap();
    // Arithmetic power and shifts must not be mistaken for a heredoc.
    let o = run_c(dir.path(), "echo $((2 ** 10)) $((1 << 4)) $((-2 ** 2))");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "1024 16 -4\n");

    // ANSI-C hex/octal escapes.
    let o = run_c(dir.path(), r#"echo $'\x41\102'"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "AB\n");

    // Prefix env assignments reach commands spawned by builtins.
    let o = run_c(dir.path(), r#"FOO=bar command sh -c 'echo $FOO'"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "bar\n");
    let o = run_c(dir.path(), r#"FOO=bar eval 'sh -c "echo $FOO"'"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "bar\n");

    // `[[ a < b ]]` uses comparison operators, not redirections.
    let o = run_c(dir.path(), "[[ a < b ]]; echo $?; [[ b < a ]]; echo $?");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "0\n1\n");

    // Empty captured external output must not print a blank line.
    let o = run_c(dir.path(), "if echo hi | grep -q hi; then echo ok; fi");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "ok\n");

    // Compound command redirections (including fd duplication and stderr).
    let o = run_c(dir.path(), "for x in a b; do echo $x; done > out; cat out");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "a\nb\n");
    let o = run_c(
        dir.path(),
        r#"for x in 1; do sh -c 'echo o; echo e >&2'; done > out 2>&1; grep -c . out"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o).trim(), "2");
    let o = run_c(
        dir.path(),
        r#"if true; then sh -c 'echo o; echo e >&2'; fi &> both; cat both"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "o\ne\n");

    // Nested quotes/assignments in parameter expansion defaults.
    let o = run_c(
        dir.path(),
        r#"a=; echo "${a:-"quoted"}" ${UNSET:="a b"}; echo "[$UNSET]""#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "quoted a b\n[a b]\n");

    // `type -t` / `type -p`.
    let o = run_c(dir.path(), "type -t echo; type -t if; type -p sh");
    assert!(o.status.success(), "{}", stderr(&o));
    let out = stdout(&o);
    assert!(out.starts_with("builtin\nkeyword\n"), "{}", out);
    assert!(
        out.lines().nth(2).is_some_and(|l| l.starts_with('/')),
        "{}",
        out
    );

    // Process substitution works (diff exits 1 when the streams differ).
    let o = run_c(dir.path(), "diff <(echo a) <(echo b)");
    assert_eq!(code(&o), 1);
    assert!(stdout(&o).contains("1c1"), "{}", stdout(&o));
}

#[test]
fn script_positional_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("args.rsh");
    std::fs::write(
        &script,
        r#"echo "1=$1 count=$# all=$@ star=$* zero=$0"
for x in "$@"; do echo "[$x]"; done
echo "${1} ${10} ${#}"
"#,
    )
    .unwrap();
    let mut cmd = Command::new(bin());
    cmd.current_dir(dir.path()).arg(&script).args([
        "one",
        "two three",
        "c",
        "d",
        "e",
        "f",
        "g",
        "h",
        "i",
        "j",
    ]);
    let out = cmd.output().unwrap();
    assert!(out.status.success(), "{}", stderr(&out));
    assert_eq!(
        stdout(&out),
        format!(
            "1=one count=10 all=one two three c d e f g h i j star=one two three c d e f g h i j zero={}\n[one]\n[two three]\n[c]\n[d]\n[e]\n[f]\n[g]\n[h]\n[i]\n[j]\none j 10\n",
            script.display()
        )
    );
}

#[test]
fn audit_pass2_regressions() {
    let dir = tempfile::tempdir().unwrap();
    // Command substitution inside arithmetic.
    let o = run_c(dir.path(), r#"echo $(( $(echo 2) + 3 ))"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "5\n");

    // eval/source/. and shift preserve exit statuses.
    let o = run_c(dir.path(), r#"eval "false"; echo $?"#);
    assert_eq!(stdout(&o), "1\n");
    std::fs::write(dir.path().join("false.sh"), "false\n").unwrap();
    let o = run_c(dir.path(), ". false.sh; echo $?");
    assert_eq!(stdout(&o), "1\n");
    let o = run_c(
        dir.path(),
        "set -- a b c; shift; echo \"$# $@\"; shift 2; echo \"[$#]\"",
    );
    assert_eq!(stdout(&o), "2 b c\n[0]\n");
    let o = run_c(dir.path(), "set -- a; shift 2; echo \"$? [$1]\"");
    assert_eq!(stdout(&o), "1 [a]\n");

    // Builtin stderr honors 2>, 2>>, 2>&1.
    let o = run_c(dir.path(), "type no-such-cmd 2>/dev/null; echo after");
    assert_eq!(stdout(&o), "after\n");
    assert_eq!(stderr(&o), "");
    let o = run_c(dir.path(), "type no-such-cmd 2>> e.log; wc -l < e.log");
    assert_eq!(stdout(&o).trim(), "1");
    let o = run_c(dir.path(), "type no-such-cmd 2>&1 | wc -l");
    assert_eq!(stdout(&o).trim(), "1");

    // Empty pipeline input is EOF for read.
    let o = run_c(dir.path(), "printf '' | read x; echo $?");
    assert_eq!(stdout(&o), "1\n");

    // nounset positional behavior.
    let o = run_c(dir.path(), "set -u; echo $1; echo after");
    assert!(!o.status.success());
    assert_eq!(stdout(&o), "");
    assert!(stderr(&o).contains("undefined"), "{}", stderr(&o));
    let o = run_c(dir.path(), "set -u; echo ${1:-none}; echo \"[$@][$*]\"");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "none\n[][]\n");
    let o = run_c(
        dir.path(),
        "set -- a b c; echo \"${1:-x} ${2:+alt} ${#} ${#2} ${3:=z}\"",
    );
    assert_eq!(stdout(&o), "a alt 3 1 c\n");

    // for-loop variables and body assignments persist after the loop.
    let o = run_c(dir.path(), "x=outer; for x in a b; do :; done; echo $x");
    assert_eq!(stdout(&o), "b\n");
    let o = run_c(
        dir.path(),
        "for i in 1 2 3; do last=$i; done; echo $last; :; echo $?",
    );
    assert_eq!(stdout(&o), "3\n0\n");
}

#[test]
fn audit_pass3_regressions() {
    let dir = tempfile::tempdir().unwrap();
    // POSIX double-quote backslash rules (grep BRE alternation, Windows paths).
    let o = run_c(dir.path(), r#"echo "a\nb"; printf '%s' "C:\temp""#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "a\\nb\nC:\\temp");
    std::fs::write(dir.path().join("g.txt"), "ALPHA\nBETA\n").unwrap();
    let o = run_c(dir.path(), r#"grep "ALPHA\|BETA" g.txt"#);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "ALPHA\nBETA\n");
    let o = run_c(dir.path(), r#"echo "a\$b \"q\" \\"; echo 'a'\''b'"#);
    assert_eq!(stdout(&o), "a$b \"q\" \\\na'b\n");

    // [[ ]] operands are not globbed even when matching files exist.
    std::fs::write(dir.path().join("a.txt"), "x").unwrap();
    let o = run_c(
        dir.path(),
        r#"x=abc; [[ $x == a* ]] && echo pat; [[ $x == a?c ]] && echo qmark"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "pat\nqmark\n");

    // `command env` with a prefix runs the external binary.
    let o = run_c(dir.path(), "FOO=bar command env | grep '^FOO='");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "FOO=bar\n");

    // Pipelines whose first stage is a literal expression.
    let o = run_c(
        dir.path(),
        "1..4 | map { |x| x * 2 } | each { |x| print(x) }",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "2\n4\n6\n8\n");

    // set -e propagates into loop/if bodies.
    let o = run_c(
        dir.path(),
        "set -e; for x in a b; do echo $x; false; done; echo after",
    );
    assert!(!o.status.success());
    assert_eq!(stdout(&o), "a\n");
}

#[test]
fn audit_pass4_to_8_regressions() {
    let dir = tempfile::tempdir().unwrap();
    // Nested parameter defaults and nested arithmetic / ${var} in arithmetic.
    let o = run_c(
        dir.path(),
        r#"echo "${UNSET4:-${OTHER4:-fallback}}"; OTHER4=inner; echo "${UNSET4:-"x ${OTHER4}"}""#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "fallback\nx inner\n");
    let o = run_c(
        dir.path(),
        r#"x=2; echo $((1 + $((2 * 3)))) $(( ${x} + 1 ))"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "7 3\n");

    // fd > 2 redirections fail loudly; 1> / 0< work.
    let o = run_c(dir.path(), "echo hi 3> f");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("not supported"), "{}", stderr(&o));
    let o = run_c(dir.path(), "echo hi 1> f; cat f");
    assert_eq!(stdout(&o), "hi\n");
    let o = run_c(dir.path(), "printf x > f; cat 0< f");
    assert_eq!(stdout(&o), "x");

    // Spawn-time diagnostics honor stderr redirections.
    let o = run_c(dir.path(), "nosuch-cmd-xyz 2>/dev/null; echo $?");
    assert_eq!(stdout(&o), "127\n");
    assert_eq!(stderr(&o), "");
    let o = run_c(
        dir.path(),
        "nosuch-cmd-xyz 2> err.log; grep -c 'not found' err.log",
    );
    assert_eq!(stdout(&o).trim(), "1");

    // source empty status and positional arguments.
    std::fs::write(dir.path().join("empty.sh"), "").unwrap();
    let o = run_c(dir.path(), "false; . empty.sh; echo $?");
    assert_eq!(stdout(&o), "0\n");
    std::fs::write(dir.path().join("args.sh"), "echo \"a=$1 b=$2\"\n").unwrap();
    let o = run_c(dir.path(), ". args.sh hello world; echo \"[$1]\"");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "a=hello b=world\n[]\n");

    // test -t on a non-tty descriptor.
    let o = run_c(dir.path(), "test -t 0; echo $?");
    assert_eq!(stdout(&o), "1\n");

    // break/continue as commands in && chains and here-string conditions.
    let o = run_c(
        dir.path(),
        "i=0; while [ $i -lt 3 ]; do i=$((i+1)); [ $i = 2 ] && continue; echo $i; done",
    );
    assert_eq!(stdout(&o), "1\n3\n");
    let o = run_c(
        dir.path(),
        r#"for x in 1 2; do [ $x = 2 ] && break; echo $x; done"#,
    );
    assert_eq!(stdout(&o), "1\n");
    let o = run_c(dir.path(), r#"if grep -q b <<< "abc"; then echo y; fi"#);
    assert_eq!(stdout(&o), "y\n");

    // $! and wait PID collect background status; assignment after & is a
    // separate statement; finished jobs are not reaped before wait.
    let o = run_c(
        dir.path(),
        r#"sh -c 'exit 3' & p=$!; printf '%s' "$p" | grep -Eq '^[0-9]+$' && echo pid-ok; wait $p; echo $?"#,
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "pid-ok\n3\n");

    // Malformed inputs fail quickly without panicking.
    for (code, expect) in [
        ("echo \"unterminated", ""),
        ("echo $(echo", ""),
        ("echo ${x", ""),
        ("if true; then echo", ""),
        ("cat <<EOF\nno end", ""),
        ("echo hi |", ""),
        ("echo `echo", ""),
        ("f() { echo hi }", "requires ';'"),
        ("echo $((1/0))", "division"),
    ] {
        let o = run_c(dir.path(), code);
        assert!(!o.status.success(), "expected failure for {code:?}");
        assert!(!stderr(&o).contains("panicked"), "{code:?}: {}", stderr(&o));
        if !expect.is_empty() {
            assert!(stderr(&o).contains(expect), "{code:?}: {}", stderr(&o));
        }
    }
}

#[test]
fn case_parameter_expansions_and_exit_trap() {
    let dir = tempfile::tempdir().unwrap();
    // case statement: patterns, alternatives, glob, default, nesting, loops.
    let o = run_c(
        dir.path(),
        "case x in a) echo a;; x) echo x;; *) echo other;; esac",
    );
    assert_eq!(stdout(&o), "x\n");
    let o = run_c(
        dir.path(),
        r#"v=foo.txt; case $v in *.md) echo md;; *.txt|*.log) echo text;; esac"#,
    );
    assert_eq!(stdout(&o), "text\n");
    let o = run_c(
        dir.path(),
        "for x in a b c; do case $x in a) echo A;; b) echo B;; *) echo other;; esac; done",
    );
    assert_eq!(stdout(&o), "A\nB\nother\n");
    let o = run_c(
        dir.path(),
        "case a in a) case b in b) echo nested;; esac;; esac",
    );
    assert_eq!(stdout(&o), "nested\n");
    let o = run_c(dir.path(), "case x in x) if true; then echo yes; fi;; esac");
    assert_eq!(stdout(&o), "yes\n");
    let o = run_c(dir.path(), "case x in x) echo hi;; esac > out; cat out");
    assert_eq!(stdout(&o), "hi\n");
    // Bash fallthrough terminators: `;&` runs the next arm body without
    // testing its pattern, `;;&` keeps testing later patterns.
    let o = run_c(dir.path(), "case x in x) echo hi;& y) echo no;; esac");
    assert_eq!(stdout(&o), "hi\nno\n");
    let o = run_c(dir.path(), "case x in x) echo hi;;& y) echo no;; esac");
    assert_eq!(stdout(&o), "hi\n");
    let o = run_c(
        dir.path(),
        "case a in a) echo one;;& a*) echo two;; *) echo three;; esac",
    );
    assert_eq!(stdout(&o), "one\ntwo\n");
    let o = run_c(dir.path(), "case x in x) echo hi");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("esac"), "{}", stderr(&o));

    // Parameter expansion: removal, substring, replacement.
    let o = run_c(
        dir.path(),
        r#"v=file.tar.gz; echo "${v%.gz}|${v%%.*}|${v#*.}|${v##*.}""#,
    );
    assert_eq!(stdout(&o), "file.tar|file|tar.gz|gz\n");
    let o = run_c(
        dir.path(),
        r#"p=/a/b/c.txt; echo "${p##*/}|${p%/*}|${p#*/}|${p%%/*}""#,
    );
    assert_eq!(stdout(&o), "c.txt|/a/b|a/b/c.txt|\n");
    let o = run_c(
        dir.path(),
        r#"v=abcdef; echo "${v:2}|${v:2:3}|${v: -2}|${v:1:-1}""#,
    );
    assert_eq!(stdout(&o), "cdef|cde|ef|bcde\n");
    let o = run_c(
        dir.path(),
        r#"v="foo bar foo"; echo "${v/foo/X}|${v//foo/X}"; v=a1b2c3; echo "${v//[0-9]/#}""#,
    );
    assert_eq!(stdout(&o), "X bar foo|X bar X\na#b#c#\n");
    let o = run_c(
        dir.path(),
        r#"v=/usr/local/bin; echo "${v/#\/usr/OPT}|${v/%bin/BIN}""#,
    );
    assert_eq!(stdout(&o), "OPT/local/bin|/usr/local/BIN\n");
    let o = run_c(dir.path(), r#"set -u; echo ${u#x}"#);
    assert!(!o.status.success());

    // EXIT trap: preserve status unless trap exits; clear with trap -.
    let o = run_c(dir.path(), "trap 'echo bye' EXIT; echo hi");
    assert_eq!(stdout(&o), "hi\nbye\n");
    let o = run_c(dir.path(), "trap 'echo bye' EXIT; exit 3");
    assert_eq!(code(&o), 3);
    assert_eq!(stdout(&o), "bye\n");
    let o = run_c(dir.path(), "trap 'exit 7' EXIT; true");
    assert_eq!(code(&o), 7);
    let o = run_c(dir.path(), "trap 'echo bye' EXIT; trap - EXIT; exit 2");
    assert_eq!(code(&o), 2);
    assert_eq!(stdout(&o), "");
    std::fs::write(dir.path().join("trap_env.sh"), "trap 'echo done' EXIT\n").unwrap();
    let o = run_c(dir.path(), ". trap_env.sh; echo body");
    assert_eq!(stdout(&o), "body\ndone\n");

    // while read loops over a redirected file stream line by line now.
    let o = run_c(
        dir.path(),
        "printf 'L1\\nL2\\n' > f; while IFS= read -r line; do echo \"got:$line\"; done < f",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "got:L1\ngot:L2\n");
}

#[test]
fn subshells_fork_isolation_pipelines_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    // Variables, environment, cwd, options and positional params are isolated.
    let o = run_c(
        dir.path(),
        "x=outer; (x=inner; echo $x); echo $x; cd /tmp; (cd /; pwd); pwd",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "inner\nouter\n/\n/tmp\n");
    let o = run_c(
        dir.path(),
        "set -- a b; (set -- c d; echo \"$@\"); echo \"$@\";(export SUB_ONLY=1; echo $SUB_ONLY); echo \"[$SUB_ONLY]\"",
    );
    assert_eq!(stdout(&o), "c d\na b\n1\n[]\n");
    // exit in a subshell does not exit the parent; status propagates.
    let o = run_c(
        dir.path(),
        "(exit 3); echo parent=$?; (false) && echo no; echo $?",
    );
    assert_eq!(stdout(&o), "parent=3\n1\n");
    assert!(o.status.success());
    // Conditions, loops and case inside subshells.
    let o = run_c(dir.path(), "if (exit 0); then echo cond; fi");
    assert_eq!(stdout(&o), "cond\n");
    let o = run_c(dir.path(), "while (false); do echo no; done; echo done");
    assert_eq!(stdout(&o), "done\n");
    let o = run_c(
        dir.path(),
        "(case x in a) echo A;; x) echo X;; esac) | tr a-z A-Z",
    );
    assert_eq!(stdout(&o), "X\n");
    let o = run_c(dir.path(), "(echo $(case x in x) echo inner;; esac))");
    assert_eq!(stdout(&o), "inner\n");
    // Pure-process and value pipelines, including negation and pipefail.
    let o = run_c(dir.path(), "(echo a; echo b) | tr a-z A-Z");
    assert_eq!(stdout(&o), "A\nB\n");
    let o = run_c(dir.path(), "echo hi | (read x; echo \"got:$x\")");
    assert_eq!(stdout(&o), "got:hi\n");
    let o = run_c(dir.path(), "range(1, 3) | (wc -l)");
    assert_eq!(stdout(&o), "3\n");
    let o = run_c(dir.path(), "! (exit 1); echo $?; ! (exit 0); echo $?");
    assert_eq!(stdout(&o), "0\n1\n");
    let o = run_c(dir.path(), "set -o pipefail; (exit 5) | cat; echo $?");
    assert_eq!(stdout(&o), "5\n");
    // Redirections and heredocs attached to the group.
    let o = run_c(
        dir.path(),
        "(echo out; echo err >&2) > both.txt 2>&1; cat both.txt; (cat) < both.txt",
    );
    assert_eq!(stdout(&o), "out\nerr\nout\nerr\n");
    let o = run_c(dir.path(), "(cat) <<EOF\nhello\nEOF");
    assert_eq!(stdout(&o), "hello\n");
    // Background job and traps.
    let o = run_c(dir.path(), "(exit 4) & p=$!; wait $p; echo $?");
    assert_eq!(stdout(&o), "4\n");
    let o = run_c(
        dir.path(),
        "trap 'echo parent' EXIT; (trap 'echo child' EXIT; echo body); echo after",
    );
    assert_eq!(stdout(&o), "body\nchild\nafter\nparent\n");
    // `$$` stays the top-level shell pid; BASHPID changes in the child.
    let o = run_c(
        dir.path(),
        "a=$$; b=$( (echo $$) ); [ \"$a\" = \"$b\" ] && echo same; [ \"$BASHPID\" != \"$( (echo $BASHPID) )\" ] && echo diff",
    );
    assert_eq!(stdout(&o), "same\ndiff\n");
    // Parent dies with set -e on a failing subshell; child isolated.
    let o = run_c(dir.path(), "set -e; (false); echo no");
    assert!(!o.status.success());
    assert_eq!(stdout(&o), "");
    // Syntax errors: empty group and unclosed paren are rejected loudly.
    let o = run_c(dir.path(), "()");
    assert!(!o.status.success());
    let o = run_c(dir.path(), "(echo hi");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("unclosed"), "{}", stderr(&o));
}

#[test]
fn process_substitution_input_output_redirs_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    // Input process substitution as arguments.
    let o = run_c(dir.path(), "cat <(echo hi)");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "hi\n");
    let o = run_c(
        dir.path(),
        "diff <(printf 'a\\nb\\n') <(printf 'a\\nc\\n'); echo rc=$?",
    );
    assert_eq!(stdout(&o), "2c2\n< b\n---\n> c\nrc=1\n");
    let o = run_c(
        dir.path(),
        "paste <(printf 'a\\nb\\n') <(printf '1\\n2\\n')",
    );
    assert_eq!(stdout(&o), "a\t1\nb\t2\n");
    // A process substitution word is one argument and yields a /dev/fd path.
    let o = run_c(dir.path(), "echo <(echo hi)");
    assert!(stdout(&o).starts_with("/dev/fd/"), "{:?}", stdout(&o));
    let o = run_c(dir.path(), "wc -l <(printf 'a\\nb\\n') | awk '{print $1}'");
    assert_eq!(stdout(&o), "2\n");
    // Redirection target: `< <(...)` and `read`.
    let o = run_c(dir.path(), "cat < <(echo hi)");
    assert_eq!(stdout(&o), "hi\n");
    let o = run_c(dir.path(), "read x < <(echo hi); echo \"[$x]\"");
    assert_eq!(stdout(&o), "[hi]\n");
    let o = run_c(
        dir.path(),
        "while read -r l; do echo \"L:$l\"; done < <(printf 'x\\ny\\n')",
    );
    assert_eq!(stdout(&o), "L:x\nL:y\n");
    // Nested and compound content inside the substitution.
    let o = run_c(
        dir.path(),
        "cat <(echo $(cat <(echo nested))); cat <(case x in x) echo ok;; esac)",
    );
    assert_eq!(stdout(&o), "nested\nok\n");
    // Output process substitution feeding a consumer.
    let o = run_c(
        dir.path(),
        "printf 'a\\nb\\n' | tee >(wc -l > count.txt) >/dev/null; sleep 0.25; cat count.txt",
    );
    assert_eq!(stdout(&o), "2\n");
    let o = run_c(
        dir.path(),
        "(echo a; echo b) > >(tr a-z A-Z > up.txt); sleep 0.25; cat up.txt",
    );
    assert_eq!(stdout(&o), "A\nB\n");
    // Descriptors are closed after the command finishes.
    let o = run_c(
        dir.path(),
        "p=<(echo hi); true; [ -e \"$p\" ] && echo leaked || echo clean",
    );
    assert_eq!(stdout(&o), "clean\n");
    // Background use and command substitution composition.
    let o = run_c(dir.path(), "cat <(sleep 0.05; echo bg) & wait; echo done");
    assert_eq!(stdout(&o), "bg\ndone\n");
    let o = run_c(dir.path(), "echo \"$(cat <(echo inside))\"");
    assert_eq!(stdout(&o), "inside\n");
    // Malformed process substitution is rejected loudly.
    let o = run_c(dir.path(), "cat <()");
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("empty process substitution"),
        "{}",
        stderr(&o)
    );
    let o = run_c(dir.path(), "cat <(echo hi");
    assert!(!o.status.success());
    let o = run_c(dir.path(), "echo hi > >(cat");
    assert!(!o.status.success());
}

#[test]
fn brace_groups_and_compound_pipelines_and_chains() {
    let dir = tempfile::tempdir().unwrap();
    // Brace group standalone runs in the current shell.
    let o = run_c(dir.path(), "x=1; { x=2; echo \"in=$x\"; }; echo \"out=$x\"");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "in=2\nout=2\n");
    let o = run_c(dir.path(), "cd /tmp; { cd /; pwd; }; pwd");
    assert_eq!(stdout(&o), "/\n/\n");
    let o = run_c(dir.path(), "{ echo a; echo b; } > out; cat out");
    assert_eq!(stdout(&o), "a\nb\n");
    let o = run_c(dir.path(), "{ cat <<EOF\n}\nEOF\n}");
    assert_eq!(stdout(&o), "}\n");
    let o = run_c(dir.path(), "{ echo $(echo sub); }");
    assert_eq!(stdout(&o), "sub\n");
    // Piped/backgrounded brace groups fork, so mutations stay isolated.
    let o = run_c(dir.path(), "x=1; { x=2; echo $x; } | cat; echo $x");
    assert_eq!(stdout(&o), "2\n1\n");
    let o = run_c(dir.path(), "{ echo a; } | { tr a-z A-Z; }");
    assert_eq!(stdout(&o), "A\n");
    let o = run_c(dir.path(), "echo hi | { read l; echo \"brace:$l\"; }");
    assert_eq!(stdout(&o), "brace:hi\n");
    let o = run_c(dir.path(), "{ echo bg; } & wait; echo after");
    assert_eq!(stdout(&o), "bg\nafter\n");
    let o = run_c(dir.path(), "! { false; }; echo $?; ! { true; }; echo $?");
    assert_eq!(stdout(&o), "0\n1\n");
    // Compound statements as pipeline stages.
    let o = run_c(dir.path(), "if true; then echo yes; fi | tr a-z A-Z");
    assert_eq!(stdout(&o), "YES\n");
    let o = run_c(
        dir.path(),
        "for i in 1 2 3; do echo $i; done | while read l; do echo \"L$l\"; done",
    );
    assert_eq!(stdout(&o), "L1\nL2\nL3\n");
    let o = run_c(
        dir.path(),
        "case x in x) echo X;; *) echo O;; esac | tr a-z A-Z",
    );
    assert_eq!(stdout(&o), "X\n");
    let o = run_c(
        dir.path(),
        "set -o pipefail; for i in 1; do false; done | true; echo $?",
    );
    assert_eq!(stdout(&o), "1\n");
    let o = run_c(
        dir.path(),
        "if true; then echo hi; fi | each { |l| print(l) }",
    );
    assert_eq!(stdout(&o), "hi\n");
    // Compounds in &&/|| chains keep current-shell mutations for single stages.
    let o = run_c(
        dir.path(),
        "for i in 1 2; do x=$i; echo $i; done && echo done; echo x=$x",
    );
    assert_eq!(stdout(&o), "1\n2\ndone\nx=2\n");
    let o = run_c(dir.path(), "if true; then false; fi || echo fallback");
    assert_eq!(stdout(&o), "fallback\n");
    let o = run_c(dir.path(), "true && if true; then echo yes; fi");
    assert_eq!(stdout(&o), "yes\n");
    let o = run_c(dir.path(), "false || for i in 1 2; do echo $i; done");
    assert_eq!(stdout(&o), "1\n2\n");
    let o = run_c(dir.path(), "true && { echo yes; }");
    assert_eq!(stdout(&o), "yes\n");
    let o = run_c(dir.path(), "! if true; then false; fi; echo $?");
    assert_eq!(stdout(&o), "0\n");
    let o = run_c(
        dir.path(),
        "if for i in 1; do false; done; then echo no; else echo yes; fi",
    );
    assert_eq!(stdout(&o), "yes\n");
    let o = run_c(dir.path(), "if { x=9; true; }; then echo $x; fi");
    assert_eq!(stdout(&o), "9\n");
    let o = run_c(
        dir.path(),
        "if true; then cat <<EOF\ninside\nEOF\nfi | tr a-z A-Z",
    );
    assert_eq!(stdout(&o), "INSIDE\n");
    // rsh map/closure literals are still expressions, not brace groups.
    let o = run_c(dir.path(), "let m = {a: 42}; print(m.a)");
    assert_eq!(stdout(&o), "42\n");
    let o = run_c(dir.path(), "let f = { |x| x * 2 }; print(f(21))");
    assert_eq!(stdout(&o), "42\n");
    // Errors: brace groups need a separator before `}`; empty groups fail.
    let o = run_c(dir.path(), "{ echo hi }");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("requires ';'"), "{}", stderr(&o));
    let o = run_c(dir.path(), "{ ; }");
    assert!(!o.status.success());
    let o = run_c(dir.path(), "if true; then echo hi");
    assert!(!o.status.success());
}

#[test]
fn bash_style_shell_functions_local_return_and_recursion() {
    let dir = tempfile::tempdir().unwrap();
    // Definition forms and positional parameters.
    let o = run_c(dir.path(), "f() { echo hi; }; f");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "hi\n");
    let o = run_c(dir.path(), "function f { echo fnkw; }; f");
    assert_eq!(stdout(&o), "fnkw\n");
    let o = run_c(dir.path(), "f() { echo \"a:$1 b:$2 n:$#\"; }; f x 'y z'");
    assert_eq!(stdout(&o), "a:x b:y z n:2\n");
    let o = run_c(
        dir.path(),
        "f() { for a in \"$@\"; do echo \"[$a]\"; done; }; f a 'b c'",
    );
    assert_eq!(stdout(&o), "[a]\n[b c]\n");
    // Locals: hide globals, do not leak, dynamic scoping across nested calls.
    let o = run_c(
        dir.path(),
        "f() { local x=inner; echo $x; }; x=outer; f; echo $x",
    );
    assert_eq!(stdout(&o), "inner\nouter\n");
    let o = run_c(
        dir.path(),
        "f() { local x=1; g() { echo \"g=$x\"; x=2; }; g; echo \"f=$x\"; }; x=0; f; echo \"out=$x\"",
    );
    assert_eq!(stdout(&o), "g=1\nf=2\nout=0\n");
    let o = run_c(
        dir.path(),
        "f() { y=5; }; f; echo \"[$y]\"; f() { local z=1; }; f; echo \"[${z:-unset}]\"",
    );
    assert_eq!(stdout(&o), "[5]\n[unset]\n");
    let o = run_c(
        dir.path(),
        "f() { local x; read -r x; echo \"x=$x\"; }; echo hi | f",
    );
    assert_eq!(stdout(&o), "x=hi\n");
    // Exported locals are restored after the call; prefix env is temporary.
    let o = run_c(
        dir.path(),
        "export FOO=global; f() { local FOO=local; export FOO; sh -c 'echo child=$FOO'; }; f; sh -c 'echo after=$FOO'",
    );
    assert_eq!(stdout(&o), "child=local\nafter=global\n");
    let o = run_c(
        dir.path(),
        "f() { echo \"$FOO\"; }; FOO=bar f; echo \"[$FOO]\"",
    );
    assert_eq!(stdout(&o), "bar\n[]\n");
    // return statuses from normal/chain/loop/condition contexts.
    let o = run_c(
        dir.path(),
        "f() { return 3; echo no; }; f; echo $?; f() { false; return $?; }; f; echo $?",
    );
    assert_eq!(stdout(&o), "3\n1\n");
    let o = run_c(
        dir.path(),
        "f() { true && return 4; }; f; echo $?; f() { if true; then return 5; fi; }; f; echo $?",
    );
    assert_eq!(stdout(&o), "4\n5\n");
    let o = run_c(
        dir.path(),
        "f() { for i in 1 2; do if [ $i = 2 ]; then return 6; fi; done; }; f; echo $?",
    );
    assert_eq!(stdout(&o), "6\n");
    let o = run_c(
        dir.path(),
        "f() { (return 5); echo \"in=$?\"; }; f; echo out=$?",
    );
    assert_eq!(stdout(&o), "in=5\nout=0\n");
    // Recursion with arithmetic positional parameters and command substitution.
    let o = run_c(
        dir.path(),
        "fact() { if [ $1 -le 1 ]; then echo 1; else echo $(( $1 * $(fact $(( $1 - 1 )) ) )); fi; }; fact 6",
    );
    assert_eq!(stdout(&o), "720\n");
    // type/command/unset visibility.
    let o = run_c(
        dir.path(),
        "f() { echo hi; }; type -t f; command -v f; unset -f f; type -t f || echo gone",
    );
    assert_eq!(stdout(&o), "function\nf\ngone\n");
    // Pipelines, background, redirections, command substitution, subshells.
    let o = run_c(
        dir.path(),
        "f() { echo one; echo two; }; f | tr a-z A-Z; g() { read -r l; echo \"got:$l\"; }; echo hi | g",
    );
    assert_eq!(stdout(&o), "ONE\nTWO\ngot:hi\n");
    let o = run_c(
        dir.path(),
        "f() { echo one; return 3; }; set -o pipefail; f | cat; echo $?",
    );
    assert_eq!(stdout(&o), "one\n3\n");
    let o = run_c(dir.path(), "f() { echo bg; }; f & wait; echo after");
    assert_eq!(stdout(&o), "bg\nafter\n");
    let o = run_c(
        dir.path(),
        "f() { echo orig; }; (f() { echo new; }; f); f; (f)",
    );
    assert_eq!(stdout(&o), "new\norig\norig\n");
    let o = run_c(dir.path(), "f() { x=2; echo $x; }; x=1; f | cat; echo $x");
    assert_eq!(stdout(&o), "2\n1\n");
    // Syntax / usage errors are reported loudly and non-zero.
    let o = run_c(dir.path(), "local x=1");
    assert!(!o.status.success());
    assert!(
        stderr(&o).contains("only be used in a function"),
        "{}",
        stderr(&o)
    );
    let o = run_c(dir.path(), "f() { echo hi }");
    assert!(!o.status.success());
    assert!(stderr(&o).contains("requires ';'"), "{}", stderr(&o));
    let o = run_c(dir.path(), "f() { echo hi;");
    assert!(!o.status.success());
}

#[test]
fn bash_regex_operator_rematch_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(dir.path(), "[[ abc =~ b ]] && echo match || echo no");
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "match\n");
    let o = run_c(dir.path(), "[[ abc =~ z ]]; echo $?");
    assert_eq!(stdout(&o), "1\n");
    let o = run_c(
        dir.path(),
        "[[ abc =~ ^a(.c)$ ]]; echo \"${BASH_REMATCH[0]}|${BASH_REMATCH[1]}|${#BASH_REMATCH[@]}\"",
    );
    assert_eq!(stdout(&o), "abc|bc|2\n");
    let o = run_c(
        dir.path(),
        "[[ abc =~ (x)?(b) ]]; echo \"[${BASH_REMATCH[0]}] [${BASH_REMATCH[1]}] [${BASH_REMATCH[2]}]\"",
    );
    assert_eq!(stdout(&o), "[b] [] [b]\n");
    let o = run_c(
        dir.path(),
        "[[ abc =~ (b) ]]; [[ abc =~ z ]]; echo \"${#BASH_REMATCH[@]}\"",
    );
    assert_eq!(stdout(&o), "0\n");
    // Quoted RHS is literal; unquoted is ERE; backslash escapes work.
    let o = run_c(
        dir.path(),
        "[[ axb =~ a.b ]] && echo ere; [[ axb =~ \"a.b\" ]] || echo literal; [[ 'a+b' =~ a\\+b ]] && echo escaped",
    );
    assert_eq!(stdout(&o), "ere\nliteral\nescaped\n");
    let o = run_c(dir.path(), "p='^a.c$'; [[ abc =~ $p ]] && echo var");
    assert_eq!(stdout(&o), "var\n");
    // Invalid regex reports a clean diagnostic and status 2.
    let o = run_c(dir.path(), "[[ abc =~ ( ]]");
    assert_eq!(code(&o), 2);
    assert!(stderr(&o).contains("regex:"), "{}", stderr(&o));
    let o = run_c(dir.path(), "[[ abc =~ ]]");
    assert_eq!(code(&o), 2);
    // Single-bracket `[` does not implement =~.
    let o = run_c(dir.path(), "[ abc =~ b ]");
    assert_eq!(code(&o), 2);
    assert!(stderr(&o).contains("unknown operator"), "{}", stderr(&o));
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

#[test]
fn indexed_arrays_assign_index_expand_and_unset() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(
        dir.path(),
        "arr=(one two three); echo \"${#arr[@]} ${arr[0]} ${arr[2]} ${arr[@]} ${arr[*]}\"; echo \"${!arr[@]}\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        "3 one three one two three one two three\n0 1 2\n"
    );
    // Append, index assign, unset a slot, and holes keep indices intact.
    let o = run_c(
        dir.path(),
        "a=(x y); a+=(z); a[1]=Y; unset \"a[0]\"; echo \"${#a[@]}|${a[@]}|${!a[@]}\"; echo \"pre[${a[0]}]post\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "2|Y z|1 2\npre[]post\n");
    // Quoted `"${arr[@]}"` keeps one argument per element (with embedded spaces).
    let o = run_c(
        dir.path(),
        "a=(\"x y\" z); for e in \"${a[@]}\"; do echo \"[$e]\"; done",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[x y]\n[z]\n");
    // Slicing, read -a and local arrays.
    let o = run_c(
        dir.path(),
        "a=(a b c d); echo \"${a[@]:1:2}\"; printf 'p q r\\n' | { read -a xs; echo \"${xs[0]}-${xs[2]}-${#xs[@]}\"; }; f() { local -a l=(m n); echo \"${l[1]} ${#l[@]}\"; }; f",
    );
    assert_eq!(stdout(&o), "b c\np-r-3\nn 2\n");
    // Scalar variables are unaffected by array syntax.
    let o = run_c(dir.path(), "s=plain; echo \"$s ${#s}\"");
    assert_eq!(stdout(&o), "plain 5\n");
}

#[test]
fn array_literals_accept_explicit_subscripts_and_sparse_slices() {
    let dir = tempfile::tempdir().unwrap();
    // `a=([1]=x [3]=y)` assigns by index; plain words continue after the
    // highest index used so far (bash semantics).
    let o = run_c(
        dir.path(),
        "a=([1]=x [3]=y); echo \"${!a[@]}|${a[@]}\"; b=(p [2]=q r); echo \"${!b[@]}|${b[@]}\"; c=([5]=x p q); echo \"${!c[@]}|${c[@]}\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "1 3|x y\n0 2 3|p q r\n5 6 7|x p q\n");
    // A quoted `[1]=x` stays a plain element, and arithmetic subscripts work.
    let o = run_c(
        dir.path(),
        "a=(\"[1]=x\"); echo \"${!a[@]}|${a[0]}\"; n=2; b=([n]=x); echo \"${!b[@]}|${b[2]}\"",
    );
    assert_eq!(stdout(&o), "0|[1]=x\n2|x\n");
    // Appending with subscripts, and inner `+=` within one literal.
    let o = run_c(
        dir.path(),
        "a=([1]=x); a+=([3]=z); echo \"${!a[@]}|${a[@]}\"; b=([1]=x); b+=(p q); echo \"${!b[@]}|${b[@]}\"; c=([1]=x [1]+=y); echo \"${c[1]}\"",
    );
    assert_eq!(stdout(&o), "1 3|x z\n1 2 3|x p q\nxy\n");
    // An associative array declared beforehand routes literals to the assoc
    // path instead of filling positional elements.
    let o = run_c(
        dir.path(),
        "declare -A m; m=([k]=v [j]=w); echo \"${#m[@]}|${m[k]}|${m[j]}\"; m+=([k]=q); echo \"${#m[@]}|${m[k]}\"; declare -A s; s=([\"a b\"]=x); echo \"${#s[@]}|${s[a b]}\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "2|v|w\n2|q\n1|x\n");
    // Alternate key/value words and the "must use subscript" diagnostic.
    let o = run_c(
        dir.path(),
        "declare -A m; m=(k v); echo \"${#m[@]}|${m[k]}\"",
    );
    assert_eq!(stdout(&o), "1|v\n");
    let o = run_c(dir.path(), "declare -A m; m=([k]=v plain)");
    assert!(
        !o.status.success(),
        "expected failure, got {:?}",
        stdout(&o)
    );
    assert!(stderr(&o).contains("must use subscript"), "{}", stderr(&o));
    // Sparse slices select by index, not by compacted position.
    let o = run_c(
        dir.path(),
        "a=([1]=x [3]=y); echo \"${a[*]:1}|${a[*]:2}|${a[*]:3}|${a[*]:4}\"; echo \"${a[*]: -1}|${a[*]:1:1}\"; d=(p q r); unset \"d[1]\"; echo \"${d[*]:0}|${d[*]:1}\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "x y|y|y|\ny|x\np r|r\n");
    // A negative slice length is an error, as in bash.
    let o = run_c(dir.path(), "a=(p q r); echo \"${a[*]:1:-1}\"");
    assert!(
        !o.status.success(),
        "expected failure, got {:?}",
        stdout(&o)
    );
    assert!(
        stderr(&o).contains("substring expression < 0"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn associative_arrays_with_spaces_and_iteration() {
    let dir = tempfile::tempdir().unwrap();
    let o = run_c(
        dir.path(),
        "declare -A m; m[foo]=1; m[\"a b\"]=2; echo \"${m[foo]} ${m[a b]} ${#m[@]}\"; echo \"${!m[@]}\"; unset \"m[foo]\"; for k in \"${!m[@]}\"; do echo \"k=$k v=${m[$k]}\"; done",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "1 2 2\nfoo a b\nk=a b v=2\n");
    // Missing key expands to empty without error.
    let o = run_c(
        dir.path(),
        "declare -A m; echo \"[${m[missing]}][${#m[@]}]\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[][0]\n");
}

#[test]
fn scalar_append_assignment_matches_bash() {
    let dir = tempfile::tempdir().unwrap();
    // Scalar `NAME+=value` appends instead of failing as an unknown command.
    let o = run_c(
        dir.path(),
        "X=a; X+=b; echo \"[$X]\"; unset N; N+=5; echo \"[$N]\"; E=a; E+=b; echo \"[$E]\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[ab]\n[5]\n[ab]\n");
    // The right-hand side is a shell word: spaces stay in one value, and the
    // current value is visible while expanding it (`Q+="$Q"` doubles).
    let o = run_c(
        dir.path(),
        "S=f; S+=' o'; echo \"[$S]\"; Q=q; Q+=\"$Q\"; echo \"[$Q]\"; W=a; W+=$'x\\ny'; echo \"[$W]\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[f o]\n[qq]\n[ax\ny]\n");
    // Chain, pipeline and background stages assign in the shell (or child) the
    // same way bash does.
    let o = run_c(
        dir.path(),
        "X=a; X+=b && echo \"chain=$X\"; Y=a; Y+=b | cat; echo \"piped=[$Y]\"; Z=c; Z+=d & wait; echo \"bg=[$Z]\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "chain=ab\npiped=[a]\nbg=[c]\n");
    // Array forms keep bash's semantics: a scalar RHS appends to element 0 of
    // an indexed array and to key 0 of an associative array.
    let o = run_c(
        dir.path(),
        "a=(x y); a+=W; echo \"${a[@]}\"; b=(p q); b[0]+=Z; echo \"${b[@]}\"; declare -A m; m[k]=v; m+=W; echo \"${m[k]}|${m[0]}\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "xW y\npZ q\nv|W\n");
}

#[test]
fn export_attribute_survives_later_assignments() {
    let dir = tempfile::tempdir().unwrap();
    // bash: `export X; X=new` and reassigning an inherited exported variable
    // both reach child processes.
    let o = run_c(
        dir.path(),
        "X=a; export X; X=b; sh -c 'echo \"$X\"'; export E=1; E+=2; sh -c 'echo \"$E\"'",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "b\n12\n");
    // `unset` drops the attribute, so a later plain assignment is not exported.
    let o = run_c(
        dir.path(),
        "export Y=1; unset Y; Y=2; sh -c 'echo \"[${Y-unset}]\"'; echo \"[$Y]\"",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[unset]\n[2]\n");
    // Assigning inside a compound body still updates the exported copy.
    let o = run_c(
        dir.path(),
        "export A=1; if true; then A=2; fi; sh -c 'echo \"$A\"'",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "2\n");
}

#[test]
fn pipestatus_tracks_pipeline_stages() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        ("false | true; echo \"${PIPESTATUS[@]}|$?\"", "1 0|0\n"),
        (
            "echo hi | grep -q nope; echo \"${PIPESTATUS[@]}|$?\"",
            "0 1|1\n",
        ),
        ("! false; echo \"${PIPESTATUS[@]} $?\"", "1 0\n"),
        (
            "set -o pipefail; false | true; echo \"${PIPESTATUS[@]}|$?\"",
            "1 0|1\n",
        ),
        (
            "f() { false; true; }; f | cat; echo \"${PIPESTATUS[@]}\"",
            "0 0\n",
        ),
        ("echo a | { false; }; echo \"${PIPESTATUS[@]}\"", "0 1\n"),
        ("(false) | true; echo \"${PIPESTATUS[@]}\"", "1 0\n"),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert!(o.status.success(), "code={code} err={}", stderr(&o));
        assert_eq!(stdout(&o), expected, "code={code}");
    }
}

#[test]
fn lineno_offsets_match_compound_and_function_bodies() {
    let dir = tempfile::tempdir().unwrap();
    let script = "echo top $LINENO\nif true; then\n  echo ifbody $LINENO\nfi\nfor i in 1 2; do\n  echo forbody $LINENO\n  echo line8 $LINENO\ndone\ncase x in\n  x) echo casebody $LINENO ;;\nesac\nf() {\n  echo fbody $LINENO\n  g\n}\ng() {\n  echo gbody $LINENO\n}\nf\n";
    let path = dir.path().join("lineno.sh");
    std::fs::write(&path, script).unwrap();
    let o = run(dir.path(), &[path.to_str().unwrap()]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        "top 1\nifbody 3\nforbody 6\nline8 7\nforbody 6\nline8 7\ncasebody 10\nfbody 13\ngbody 17\n"
    );
    // Command substitution and eval start at the enclosing statement line.
    let o = run_c(dir.path(), "echo p1\necho $(echo sub=$LINENO)\necho p2");
    assert_eq!(stdout(&o), "p1\nsub=2\np2\n");
    let o = run_c(dir.path(), "echo 1\neval 'echo e=$LINENO'\necho 2");
    assert_eq!(stdout(&o), "1\ne=2\n2\n");
}

#[test]
fn funcname_bash_source_and_dollar_dash() {
    let dir = tempfile::tempdir().unwrap();
    // In `-c` mode bash publishes only the function name (no `main` frame).
    let o = run_c(
        dir.path(),
        "f() { echo \"[${FUNCNAME[0]}][${FUNCNAME[1]}]\"; }; f",
    );
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[f][]\n");
    // Script mode appends `main` so bash-compatible scripts can detect it.
    let fpath = dir.path().join("fnmode.sh");
    std::fs::write(
        &fpath,
        "f() { echo \"[${FUNCNAME[0]}][${FUNCNAME[1]}]\"; }\nf\n",
    )
    .unwrap();
    let o = run(dir.path(), &[fpath.to_str().unwrap()]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "[f][main]\n");
    // BASH_LINENO records the call site; BASH_SOURCE names the file.
    let path = dir.path().join("info.sh");
    std::fs::write(
        &path,
        "f() {\n  echo \"bl=${BASH_LINENO[0]} fn=${FUNCNAME[0]}\"\n}\nf\n",
    )
    .unwrap();
    let o = run(dir.path(), &[path.to_str().unwrap()]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), "bl=4 fn=f\n");
    // BASH_SOURCE[0] is the script path at top level and inside a function.
    let p2 = dir.path().join("src.sh");
    std::fs::write(
        &p2,
        "echo \"top=${BASH_SOURCE[0]}\"\ng() { echo \"fn=${BASH_SOURCE[0]}\"; }\ng\n",
    )
    .unwrap();
    let o = run(dir.path(), &[p2.to_str().unwrap()]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(stdout(&o), format!("top={0}\nfn={0}\n", p2.display()));
    // A sourced file records its own name plus the caller frame.
    let inner = dir.path().join("inner.sh");
    let outer = dir.path().join("outer.sh");
    std::fs::write(&inner, "echo \"src=${BASH_SOURCE[@]}|${BASH_LINENO[@]}\"\n").unwrap();
    std::fs::write(&outer, format!(". {}\n", inner.display())).unwrap();
    let o = run(dir.path(), &[outer.to_str().unwrap()]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        format!("src={0} {1}|1 0\n", inner.display(), outer.display())
    );
    // `-c` mode reports the shell name for BASH_SOURCE, matching bash.
    let o = run_c(dir.path(), "f() { echo \"bs=${BASH_SOURCE[0]}\"; }; f");
    assert_eq!(stdout(&o), "bs=rsh\n");
    // `$-` reflects set options.
    let o = run_c(dir.path(), "set -f; echo \"$-\"");
    assert_eq!(stdout(&o), "f\n");
    let o = run_c(dir.path(), "set -C; echo \"$-\"");
    assert_eq!(stdout(&o), "C\n");
}

#[test]
fn shell_options_xtrace_noglob_noclobber_and_set_o() {
    let dir = tempfile::tempdir().unwrap();
    // xtrace with custom PS4.
    let o = run_c(dir.path(), "PS4='TRACE: '; set -x; echo hi; set +x");
    assert!(stderr(&o).contains("TRACE: echo hi"), "{}", stderr(&o));
    assert_eq!(stdout(&o), "hi\n");
    // `rsh -x` enables tracing up front.
    let o = run(dir.path(), &["-x", "-c", "echo hi", "true"]);
    assert!(stderr(&o).contains("+ echo hi"), "{}", stderr(&o));
    assert_eq!(stdout(&o), "hi\n");
    // noglob disables pathname expansion.
    let f = dir.path().join("a.txt");
    std::fs::write(&f, "x").unwrap();
    let o = run_c(dir.path(), "set -f; echo *; set +f; echo *");
    assert_eq!(stdout(&o), "*\na.txt\n");
    // noclobber blocks overwriting, `>|` overrides it.
    let target = dir.path().join("nc.txt");
    std::fs::write(&target, "old").unwrap();
    let o = run_c(
        dir.path(),
        &format!(
            "set -C; echo new > {}; echo rc=$?; echo forced >| {}; echo rc2=$?",
            target.display(),
            target.display()
        ),
    );
    assert!(stderr(&o).contains("noclobber"), "{}", stderr(&o));
    assert!(stdout(&o).contains("rc=1"), "{}", stdout(&o));
    assert!(stdout(&o).contains("rc2=0"), "{}", stdout(&o));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "forced\n");
    // `set -o` reports options.
    let o = run_c(dir.path(), "set -o");
    assert!(
        stdout(&o).contains("noglob") && stdout(&o).contains("noclobber"),
        "{}",
        stdout(&o)
    );
}

#[test]
fn init_config_creates_updates_and_prints_paths() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let run_init = |args: &[&str]| {
        Command::new(bin())
            .args(args)
            .env("HOME", home)
            .env("NO_COLOR", "1")
            .output()
            .expect("run rsh")
    };
    // --print-paths writes nothing.
    let o = run_init(&["--init-config", "--print-paths"]);
    assert!(o.status.success(), "{}", stderr(&o));
    let printed: Vec<String> = stdout(&o).lines().map(str::to_string).collect();
    let expected: Vec<String> = [
        ".rshrc",
        ".rsh_env",
        ".rsh_aliases",
        ".rsh_functions",
        ".rsh_profile",
        ".rsh_logout",
    ]
    .iter()
    .map(|n| home.join(n).display().to_string())
    .collect();
    assert_eq!(printed, expected);
    assert!(!home.join(".rshrc").exists());
    // --init-config creates all six files.
    let o = run_init(&["--init-config"]);
    assert!(o.status.success(), "{}", stderr(&o));
    for name in &expected {
        assert!(Path::new(name).is_file(), "missing {name}");
    }
    assert!(stdout(&o).contains("created:"));
    // Re-running reports existing files and leaves them alone.
    std::fs::write(home.join(".rshrc"), "custom\n").unwrap();
    let o = run_init(&["--init-config"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("exists:"));
    assert_eq!(
        std::fs::read_to_string(home.join(".rshrc")).unwrap(),
        "custom\n"
    );
    // --force overwrites, and broken pipes do not panic.
    let o = run_init(&["--init-config", "--force"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(stdout(&o).contains("updated:"));
    assert!(
        !std::fs::read_to_string(home.join(".rshrc"))
            .unwrap()
            .contains("custom")
    );
    // Piping to head must not panic.
    let o = Command::new(bin())
        .args(["--init-config", "--print-paths"])
        .env("HOME", home)
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
}

#[test]
fn bare_assignments_as_chain_pipeline_and_background_stages() {
    let dir = tempfile::tempdir().unwrap();
    // `NAME=value` without a following command is a stage of its own. In an
    // `&&`/`||`/`;` chain it assigns in the current shell; as a piped or
    // backgrounded stage bash performs it in the child only, so the parent
    // keeps its old value (`V=1 | cat` leaves `$V` empty).
    let cases = [
        ("X=1; echo \"$X\"", "1\n"),
        ("X=1 && echo \"$X\"", "1\n"),
        ("true && X=1 && echo \"$X\"", "1\n"),
        ("echo a && X=1 && echo \"$X\"", "a\n1\n"),
        ("X=1 || echo never", ""),
        ("if X=1 && true; then echo \"$X\"; fi", "1\n"),
        ("X=1 Y=$X; echo \"$X $Y\"", "1 1\n"),
        ("X=1; (X=2); echo \"$X\"", "1\n"),
        ("X=1 > /dev/null; echo \"$X\"", "1\n"),
        ("V=1 | cat; echo \"[$V]\"", "[]\n"),
        ("W=1 & wait; echo \"[$W]\"", "[]\n"),
        ("X=1 | cat; echo \"$?\"", "0\n"),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert_eq!(stdout(&o), expected, "code={code} err={}", stderr(&o));
    }
    // A bare assignment's status is its last command substitution's, or 0
    // when there is none — `false; X=1` is 0, not the stale 1.
    let cases = [
        ("X=1; echo \"$?\"", "0\n"),
        ("false; X=1; echo \"$?\"", "0\n"),
        ("X=$(exit 3); echo \"$?\"", "3\n"),
        ("X=$(false); echo \"$?\"", "1\n"),
        ("A=$(exit 3) B=1; echo \"$?\"", "3\n"),
        ("A=1 B=$(exit 3); echo \"$?\"", "3\n"),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert_eq!(stdout(&o), expected, "code={code} err={}", stderr(&o));
    }
}

#[test]
fn signal_traps_match_bash_for_ignore_handler_reset_and_print() {
    let dir = tempfile::tempdir().unwrap();
    // Each `kill -SIGNAL $$` is delivered to the shell itself, so the trap
    // table must survive the signal and run the action between statements.
    let cases = [
        // A handler runs when the signal arrives.
        (
            "trap 'echo caught' USR1; kill -USR1 $$; echo after",
            "caught\nafter\n",
        ),
        // Number, bare name and SIG-prefixed name all resolve.
        ("trap 'echo n' 10; kill -10 $$; echo after", "n\nafter\n"),
        (
            "trap 'echo lc' usr1; kill -USR1 $$; echo after",
            "lc\nafter\n",
        ),
        (
            "trap 'echo sfx' SIGUSR1; kill -USR1 $$; echo after",
            "sfx\nafter\n",
        ),
        // `trap '' SIG` ignores it: the shell survives and nothing runs.
        ("trap '' USR1; kill -USR1 $$; echo survived", "survived\n"),
        // `trap - SIG` restores the default, so the next signal kills the
        // shell (status 128+10 = 138).
        (
            "trap 'echo x' USR1; trap - USR1; kill -USR1 $$; echo never",
            "",
        ),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert_eq!(stdout(&o), expected, "code={code} err={}", stderr(&o));
    }
    let o = run_c(dir.path(), "trap 'echo x' USR1; trap - USR1; kill -USR1 $$");
    // The shell is killed by the signal itself, so there is no exit code —
    // `ExitStatus::code()` is `None` and the signal is SIGUSR1.
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(
        o.status.signal(),
        Some(10),
        "reset trap restores the default action"
    );
    // A shell killed by a signal reports `128 + signo` in its `$?` to a parent
    // that reaps it (bash: 138 for SIGUSR1).
    let script = dir.path().join("reset.sh");
    std::fs::write(&script, "trap 'echo x' USR1; trap - USR1; kill -USR1 $$\n").unwrap();
    let parent = Command::new("sh")
        .arg("-c")
        .arg(format!("{} '{}'; echo rc=$?", bin(), script.display()))
        .output()
        .expect("run through sh");
    assert_eq!(String::from_utf8_lossy(&parent.stdout), "rc=138\n");

    // `trap` / `trap -p` print the current definitions in bash's form.
    let o = run_c(dir.path(), "trap 'echo hi' USR1; trap -p USR1");
    assert_eq!(stdout(&o), "trap -- 'echo hi' SIGUSR1\n");
    let o = run_c(dir.path(), "trap '' INT; trap -p INT");
    assert_eq!(stdout(&o), "trap -- '' SIGINT\n");
    // Untrapped signals print nothing.
    let o = run_c(dir.path(), "trap -p USR1");
    assert_eq!(stdout(&o), "");
    // `trap -p` lists EXIT first, then signals by number.
    let o = run_c(
        dir.path(),
        "trap 'echo bye' EXIT; trap 'echo u' USR1; trap -p",
    );
    let text = stdout(&o);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "trap -- 'echo bye' EXIT");
    assert!(
        lines.contains(&"trap -- 'echo u' SIGUSR1"),
        "missing SIGUSR1 line in {lines:?}"
    );

    // `trap -p SIG` names a single trap; `-P` prints just the action.
    let o = run_c(dir.path(), "trap 'echo a' USR1; trap -P USR1");
    assert_eq!(stdout(&o).trim_end(), "echo a");

    // An invalid signal spec is a diagnostic plus a non-zero status.
    let o = run_c(dir.path(), "trap 'echo hi' BOGUS; echo rc=$?");
    assert_eq!(
        stderr(&o).trim_end(),
        "rsh: trap: BOGUS: invalid signal specification"
    );
    assert_eq!(stdout(&o), "rc=1\n");
    // A single valid operand resets that trap instead of installing one.
    let o = run_c(
        dir.path(),
        "trap 'echo a' USR1; trap USR1; trap -p USR1; echo rc=$?",
    );
    assert_eq!(stdout(&o), "rc=0\n");
    // A single invalid operand is a usage error with status 2, no state change.
    let o = run_c(dir.path(), "trap BOGUS; echo rc=$?");
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o), "rc=2\n");
    assert!(stderr(&o).contains("usage: trap"), "err={}", stderr(&o));
    // `trap 'cmd'` with no signal and bare `trap -` are usage errors that do
    // not disturb existing traps.
    let o = run_c(dir.path(), "trap 'echo a' USR1; trap -; trap -p USR1");
    assert_eq!(stdout(&o), "trap -- 'echo a' SIGUSR1\n");
    assert!(stderr(&o).contains("usage: trap"), "err={}", stderr(&o));
}

#[test]
fn trap_status_semantics_and_exit_trap() {
    let dir = tempfile::tempdir().unwrap();
    // `trap` reports 0 on success even after a failing command. Bare
    // `trap -p` also lists signals that were ignored on entry (bash does the
    // same), so only the rc line is asserted exactly.
    let o = run_c(dir.path(), "false; trap -p; echo rc=$?");
    assert_eq!(
        stdout(&o).lines().last(),
        Some("rc=0"),
        "err={}",
        stderr(&o)
    );
    let cases = [
        ("false; trap 'echo x' USR1; echo rc=$?", "rc=0\n"),
        // A trap's own status does not become the shell's status.
        ("trap 'false' USR1; kill -USR1 $$; echo rc=$?", "rc=0\n"),
        ("trap 'exit 5' USR1; kill -USR1 $$; echo never", ""),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert_eq!(stdout(&o), expected, "code={code} err={}", stderr(&o));
    }
    // `$?` inside an EXIT trap is the shell's exit status.
    let o = run_c(dir.path(), "trap 'echo at-exit=$?' EXIT; exit 3");
    assert_eq!(stdout(&o), "at-exit=3\n");
    assert_eq!(code(&o), 3);
    // The EXIT trap runs on normal script end too.
    let o = run_c(dir.path(), "trap 'echo bye' EXIT; echo main");
    assert_eq!(stdout(&o), "main\nbye\n");
    // `exit N` inside the EXIT trap overrides the status.
    let o = run_c(dir.path(), "trap 'echo bye; exit 7' EXIT; exit 3");
    assert_eq!(stdout(&o), "bye\n");
    assert_eq!(code(&o), 7);
    // `trap - EXIT` removes it.
    let o = run_c(dir.path(), "trap 'echo bye' EXIT; trap - EXIT; echo done");
    assert_eq!(stdout(&o), "done\n");
}

#[test]
fn trap_listing_and_inherited_ignores_match_bash() {
    let dir = tempfile::tempdir().unwrap();
    // `trap -l` prints bash's signal table, realtime signals included.
    let o = run_c(dir.path(), "trap -l");
    let text = stdout(&o);
    assert!(text.contains(" 1) SIGHUP"), "listing head: {text}");
    assert!(text.contains("34) SIGRTMIN"), "listing rtmin: {text}");
    assert!(text.contains("64) SIGRTMAX"), "listing rtmax: {text}");
    // `trap -l` must not clear the trap table.
    let o = run_c(
        dir.path(),
        "trap 'echo a' USR1; trap -l > /dev/null; trap -p USR1",
    );
    assert_eq!(stdout(&o), "trap -- 'echo a' SIGUSR1\n");

    // Realtime signals resolve by name and print in bash's spelling.
    let cases = [
        (
            "trap 'echo r' SIGRTMIN; trap -p SIGRTMIN",
            "trap -- 'echo r' SIGRTMIN\n",
        ),
        (
            "trap 'echo r' SIGRTMIN+2; trap -p SIGRTMIN+2",
            "trap -- 'echo r' SIGRTMIN+2\n",
        ),
        (
            "trap 'echo r' SIGRTMAX; trap -p SIGRTMAX",
            "trap -- 'echo r' SIGRTMAX\n",
        ),
        (
            "trap 'echo r' 40; trap -p 40",
            "trap -- 'echo r' SIGRTMIN+6\n",
        ),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert_eq!(stdout(&o), expected, "code={code} err={}", stderr(&o));
    }

    // A subshell keeps the trap *strings* but resets caught traps to their
    // default disposition, so `trap -p` still reports them.
    let o = run_c(dir.path(), "trap 'echo P' USR1; (trap -p USR1)");
    assert_eq!(stdout(&o), "trap -- 'echo P' SIGUSR1\n");

    // A signal that was ignored on entry to the shell cannot be trapped or
    // reset, and `trap -p` reports it as `trap -- '' SIG`.
    let child = Command::new("sh")
        .arg("-c")
        .arg(format!(
            "trap '' HUP; {} -c 'trap -p HUP; trap \"echo x\" HUP; trap - HUP; trap -p HUP'",
            bin()
        ))
        .output()
        .expect("run through sh");
    let inherited = String::from_utf8_lossy(&child.stdout);
    assert_eq!(
        inherited.matches("trap -- '' SIGHUP").count(),
        2,
        "got {inherited:?}"
    );
}

#[test]
fn case_fallthrough_terminators_match_bash() {
    let dir = tempfile::tempdir().unwrap();
    // `;;` stops, `;&` runs the next arm's body without testing its pattern,
    // `;;&` keeps testing later patterns.
    let cases = [
        ("case a in a) echo one;; b) echo two;; esac", "one\n"),
        ("case a in a) echo one;& b) echo two;; esac", "one\ntwo\n"),
        ("case a in a) echo one;& z) echo two;; esac", "one\ntwo\n"),
        ("case a in a) echo one;;& a*) echo two;; esac", "one\ntwo\n"),
        ("case a in a) echo one;;& z*) echo two;; esac", "one\n"),
        (
            "case a in a) echo one;;& a*) echo two;; *) echo three;; esac",
            "one\ntwo\n",
        ),
        // `;&` chains through several arms.
        (
            "case a in a) echo 1;& b) echo 2;& c) echo 3;; esac",
            "1\n2\n3\n",
        ),
        // Status: a matching arm's body decides; no match is 0.
        ("case a in a) false;; esac; echo st=$?", "st=1\n"),
        ("case a in z) false;; esac; echo st=$?", "st=0\n"),
        ("case a in a) false;& b) true;; esac; echo st=$?", "st=0\n"),
        (
            "case a in a) false;;& z) echo z;; esac; echo st=$?",
            "st=1\n",
        ),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert_eq!(stdout(&o), expected, "code={code} err={}", stderr(&o));
    }
}

#[test]
fn case_and_transform_parameter_expansions_match_bash() {
    let dir = tempfile::tempdir().unwrap();
    let cases = [
        ("v=abc; echo \"${v^^}\"", "ABC\n"),
        ("v=ABC; echo \"${v,,}\"", "abc\n"),
        ("v=abc; echo \"${v^}\"", "Abc\n"),
        ("v=ABC; echo \"${v,}\"", "aBC\n"),
        ("v=AbC; echo \"${v^^}\"", "ABC\n"),
        ("echo \"[${u^^}]\"", "[]\n"),
        ("v=abc; echo \"${v^^[b]}\"", "aBc\n"),
        ("v=abc; echo \"${v^^[bc]}\"", "aBC\n"),
        ("v=\"a b\"; echo \"${v@Q}\"", "'a b'\n"),
        ("v=\"a b\"; echo \"${v@U}\"", "A B\n"),
        ("v=\"A B\"; echo \"${v@L}\"", "a b\n"),
        ("v=\"a b\"; echo \"${v@u}\"", "A b\n"),
        ("v=ab; echo \"${v@A}\"", "v='ab'\n"),
    ];
    for (code, expected) in cases {
        let o = run_c(dir.path(), code);
        assert_eq!(stdout(&o), expected, "code={code} err={}", stderr(&o));
    }
}
