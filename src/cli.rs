//! Command-line entry point: `-c`, scripts, stdin and the interactive REPL.

use std::io::IsTerminal;
use std::path::PathBuf;

use crate::lang::value::RshError;
use crate::shell::Shell;

pub const HELP: &str = "\
rsh — a fast, structured shell with a ble.sh-class editor and p10k-style prompt

USAGE:
    rsh [OPTIONS] [SCRIPT [ARGS...]]

OPTIONS:
    -c, --command <CODE>   Evaluate CODE and exit
    -n, --noexec           Parse and check syntax only; do not execute
    -x, --xtrace           Trace commands to stderr (like set -x)
    -i, --interactive      Force interactive mode
    -l, --login            Login shell (loads ~/.rsh_profile / ~/.rsh_logout)
        --init-config      Create missing ~/.rsh* startup files and exit
        --force            With --init-config: overwrite existing files
        --print-paths      With --init-config: print managed paths, write nothing
        --version          Print version and exit
    -h, --help             Print this help and exit

With no SCRIPT and no -c, rsh reads commands from stdin when it is not a
terminal, and starts the interactive shell (reichsh) when it is.

EXAMPLES:
    rsh -c 'print(\"hello\")'
    rsh -n -c 'if true; then echo ok; fi'   # syntax check only
    rsh -n script.rsh
    rsh script.rsh
    rsh                          # interactive

New in 1.6: bash-compatible indexed and associative arrays, PIPESTATUS and
introspection variables (LINENO, FUNCNAME, BASH_SOURCE, BASH_LINENO, $-),
shell options (set -x/PS4, set -f, set -C with >|), and `rsh --init-config`
to scaffold the rsh-native startup files (~/.rshrc, ~/.rsh_env,
~/.rsh_aliases, ~/.rsh_functions, ~/.rsh_profile, ~/.rsh_logout).
";

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Command(String),
    Script { path: PathBuf, args: Vec<String> },
    Stdin,
    Interactive,
    Version,
    Help,
    InitConfig { force: bool, print_paths: bool },
    Error(String),
}

/// Parse command-line arguments (without argv[0]).
pub fn parse_args(args: &[String]) -> Mode {
    parse_args_with_login(args).0
}

/// Parse arguments and report whether login-shell startup was requested with
/// `-l`/`--login` or a combined flag such as `-lc`.
fn parse_args_with_login(args: &[String]) -> (Mode, bool) {
    let (mode, login, _, _) = parse_args_with_flags(args);
    (mode, login)
}

/// Parse arguments into `(mode, login, noexec, xtrace)`. `-n`/`--noexec`
/// validates syntax without executing; `-x`/`--xtrace` traces commands.
/// Combined short forms like `-nc` or `-xc` are accepted.
fn parse_args_with_flags(args: &[String]) -> (Mode, bool, bool, bool) {
    let mut command: Option<String> = None;
    let mut script: Option<PathBuf> = None;
    let mut script_args: Vec<String> = Vec::new();
    let mut force_interactive = false;
    let mut login = false;
    let mut noexec = false;
    let mut xtrace = false;
    let mut init_config = false;
    let mut force = false;
    let mut print_paths = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        // Everything after the script path is a positional script argument.
        if script.is_some() {
            script_args.extend_from_slice(&args[i..]);
            break;
        }
        match arg.as_str() {
            "-c" | "--command" => {
                let Some(code) = args.get(i + 1) else {
                    return (
                        Mode::Error(format!("{arg} needs a command string")),
                        login,
                        noexec,
                        xtrace,
                    );
                };
                command = Some(code.clone());
                i += 2;
            }
            "--version" | "-V" => return (Mode::Version, login, noexec, xtrace),
            "--help" | "-h" => return (Mode::Help, login, noexec, xtrace),
            "-i" | "--interactive" => {
                force_interactive = true;
                i += 1;
            }
            "-l" | "--login" => {
                login = true;
                i += 1;
            }
            "-n" | "--noexec" => {
                noexec = true;
                i += 1;
            }
            "-x" | "--xtrace" => {
                xtrace = true;
                i += 1;
            }
            "--init-config" => {
                init_config = true;
                i += 1;
            }
            "--force" => {
                force = true;
                i += 1;
            }
            "--print-paths" => {
                print_paths = true;
                i += 1;
            }
            other if other.starts_with('-') && other.len() > 2 && !other.starts_with("--") => {
                // Combined short flags such as `-lc 'cmd'` or `-il`.
                let bytes = other.as_bytes();
                let mut j = 1usize;
                let mut with_command = false;
                while j < bytes.len() {
                    match bytes[j] {
                        b'l' => login = true,
                        b'i' => force_interactive = true,
                        b'n' => noexec = true,
                        b'x' => xtrace = true,
                        b'c' => {
                            if j + 1 != bytes.len() {
                                return (
                                    Mode::Error(format!("unknown option: {other}")),
                                    login,
                                    noexec,
                                    xtrace,
                                );
                            }
                            let Some(code) = args.get(i + 1) else {
                                return (
                                    Mode::Error("-c needs a command string".into()),
                                    login,
                                    noexec,
                                    xtrace,
                                );
                            };
                            command = Some(code.clone());
                            with_command = true;
                            break;
                        }
                        ch => {
                            return (
                                Mode::Error(format!("unknown option: -{}", ch as char)),
                                login,
                                noexec,
                                xtrace,
                            );
                        }
                    }
                    j += 1;
                }
                i += if with_command { 2 } else { 1 };
            }
            "--" => {
                if let Some(s) = args.get(i + 1) {
                    script = Some(PathBuf::from(s));
                    script_args.extend_from_slice(args.get(i + 2..).unwrap_or(&[]));
                }
                break;
            }
            other if other.starts_with("--command=") => {
                command = Some(other["--command=".len()..].to_string());
                i += 1;
            }
            other if other.starts_with('-') && other != "-" => {
                return (
                    Mode::Error(format!("unknown option: {other}")),
                    login,
                    noexec,
                    xtrace,
                );
            }
            other => {
                if script.is_none() {
                    script = Some(PathBuf::from(other));
                } else {
                    return (
                        Mode::Error(format!("unexpected argument: {other}")),
                        login,
                        noexec,
                        xtrace,
                    );
                }
                i += 1;
            }
        }
    }
    if init_config {
        if command.is_some() || script.is_some() {
            return (
                Mode::Error("--init-config cannot be combined with -c or a script".into()),
                login,
                noexec,
                xtrace,
            );
        }
        return (
            Mode::InitConfig { force, print_paths },
            login,
            noexec,
            xtrace,
        );
    }
    if force || print_paths {
        return (
            Mode::Error("--force/--print-paths require --init-config".into()),
            login,
            noexec,
            xtrace,
        );
    }
    let mode = if let Some(code) = command {
        Mode::Command(code)
    } else if let Some(path) = script {
        Mode::Script {
            path,
            args: script_args,
        }
    } else if force_interactive
        || (std::io::stdin().is_terminal() && std::io::stdout().is_terminal())
    {
        Mode::Interactive
    } else {
        Mode::Stdin
    };
    (mode, login, noexec, xtrace)
}

/// Entry point used by `main` when argv[0] is not needed.
pub fn run(args: &[String]) -> i32 {
    run_with_argv0("rsh", args)
}

/// Entry point used by `main`. `argv[0]` is inspected for the leading `-` that
/// login(1)/sshd/su use to mark a login shell, in addition to `-l`/`--login`.
pub fn run_with_argv0(argv0: &str, args: &[String]) -> i32 {
    let (mode, flag_login, noexec, xtrace) = parse_args_with_flags(args);
    let argv0_login = argv0
        .rsplit('/')
        .next()
        .is_some_and(|name| name.starts_with('-'));
    let login = argv0_login || flag_login;
    // Login shells and every interactive session import the environment from
    // bash's profile scripts (see login.rs): graphical terminals often start a
    // non-login shell and would otherwise miss PATH/JAVA_HOME additions from
    // ~/.bashrc after switching the login shell. Non-interactive `-c`/scripts
    // are untouched and stay fast.
    let interactive = matches!(&mode, Mode::Interactive);
    if (login || interactive)
        && !noexec
        && !matches!(
            &mode,
            Mode::Version | Mode::Help | Mode::InitConfig { .. } | Mode::Error(_)
        )
    {
        crate::login::import_profile_environment();
    }
    if noexec {
        return match mode {
            Mode::Version => {
                println!("rsh {} ({})", crate::VERSION, crate::INTERACTIVE_NAME);
                0
            }
            Mode::Help => {
                print!("{HELP}");
                0
            }
            Mode::InitConfig { .. } => {
                eprintln!("rsh: --init-config cannot be combined with -n");
                2
            }
            Mode::Error(msg) => {
                eprintln!("rsh: {msg}");
                eprintln!("Try 'rsh --help' for more information.");
                2
            }
            Mode::Command(code) => syntax_check(&code, None),
            Mode::Script { path, .. } => match std::fs::read_to_string(&path) {
                Ok(code) => syntax_check(&code, Some(&path)),
                Err(e) => {
                    eprintln!("rsh: {}: {e}", path.display());
                    127
                }
            },
            Mode::Stdin | Mode::Interactive => {
                let mut input = String::new();
                match std::io::Read::read_to_string(&mut std::io::stdin(), &mut input) {
                    Ok(_) => syntax_check(&input, None),
                    Err(e) => {
                        eprintln!("rsh: stdin: {e}");
                        1
                    }
                }
            }
        };
    }
    match mode {
        Mode::Version => {
            println!("rsh {} ({})", crate::VERSION, crate::INTERACTIVE_NAME);
            0
        }
        Mode::Help => {
            print!("{HELP}");
            0
        }
        Mode::InitConfig { force, print_paths } => {
            let Some(home) = std::env::var_os("HOME") else {
                eprintln!("rsh: --init-config: HOME is not set");
                return 1;
            };
            crate::rc::init_config(std::path::Path::new(&home), force, print_paths)
        }
        Mode::Error(msg) => {
            eprintln!("rsh: {msg}");
            eprintln!("Try 'rsh --help' for more information.");
            2
        }
        Mode::Command(code) => run_noninteractive_args_with(&code, true, &[], "rsh", xtrace),
        Mode::Script { path, args } => match std::fs::read_to_string(&path) {
            Ok(code) => {
                let arg0 = path.to_string_lossy().into_owned();
                run_noninteractive_args_with(&code, false, &args, &arg0, xtrace)
            }
            Err(e) => {
                eprintln!("rsh: {}: {e}", path.display());
                127
            }
        },
        Mode::Stdin => {
            let mut input = String::new();
            match std::io::Read::read_to_string(&mut std::io::stdin(), &mut input) {
                Ok(_) => run_noninteractive_args_with(&input, false, &[], "rsh", xtrace),
                Err(e) => {
                    eprintln!("rsh: stdin: {e}");
                    1
                }
            }
        }
        Mode::Interactive => match crate::ui::run_interactive(login, xtrace) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("rsh: {e}");
                1
            }
        },
    }
}

/// Validate source without executing it (`rsh -n`). Returns 0 on success,
/// 2 on a syntax error (bash-compatible status).
fn syntax_check(code: &str, path: Option<&std::path::Path>) -> i32 {
    let report = |msg: &str| match path {
        Some(path) => eprintln!("rsh: {}: {msg}", path.display()),
        None => eprintln!("rsh: {msg}"),
    };
    let program = match crate::lang::parser::parse_program(code) {
        Ok(program) => program,
        Err(e) => {
            report(&format!("{} (at byte {})", e.message, e.span.start));
            return 2;
        }
    };
    if let Err(msg) = validate_program_regexes(&program) {
        report(&msg);
        return 2;
    }
    0
}

/// Validate constant regex patterns in `[[ ... =~ ... ]]` during `rsh -n`,
/// matching bash's syntax-check behavior for invalid literals. Dynamic RHS
/// values (containing `$` or backticks) are left to runtime.
fn validate_program_regexes(program: &crate::lang::ast::Program) -> Result<(), String> {
    for stmt in &program.stmts {
        validate_stmt_regexes(stmt)?;
    }
    Ok(())
}

fn validate_stmt_regexes(stmt: &crate::lang::ast::Stmt) -> Result<(), String> {
    use crate::lang::ast::Stmt;
    match stmt {
        Stmt::ShellFn { body, .. } | Stmt::Fn { body, .. } => validate_program_regexes(body)?,
        Stmt::If {
            branches,
            else_body,
            ..
        } => {
            for (_, body) in branches {
                validate_program_regexes(body)?;
            }
            if let Some(body) = else_body {
                validate_program_regexes(body)?;
            }
        }
        Stmt::For { body, .. } | Stmt::While { body, .. } => validate_program_regexes(body)?,
        Stmt::PosixIf {
            branches,
            else_body,
            ..
        } => {
            for (cond, body) in branches {
                validate_program_regexes(cond)?;
                validate_program_regexes(body)?;
            }
            if let Some(body) = else_body {
                validate_program_regexes(body)?;
            }
        }
        Stmt::PosixFor { body, .. } => validate_program_regexes(body)?,
        Stmt::PosixWhile { cond, body, .. } => {
            validate_program_regexes(cond)?;
            validate_program_regexes(body)?;
        }
        Stmt::Redirected { inner, .. } => validate_stmt_regexes(inner)?,
        Stmt::Case { arms, .. } => {
            for arm in arms {
                validate_program_regexes(&arm.body)?;
            }
        }
        Stmt::Command(line) => {
            for item in &line.items {
                for stage in &item.pipeline.stages {
                    validate_stage_regexes(stage)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_stage_regexes(stage: &crate::lang::ast::Stage) -> Result<(), String> {
    use crate::lang::ast::Stage;
    match stage {
        Stage::Subshell { body, .. } | Stage::Brace { body, .. } => {
            validate_program_regexes(body)?;
        }
        Stage::Compound { stmt, .. } => validate_stmt_regexes(stmt)?,
        Stage::Command(cmd) => validate_command_regexes(cmd)?,
        Stage::Expr(_) => {}
    }
    Ok(())
}

fn validate_command_regexes(cmd: &crate::lang::ast::CommandStage) -> Result<(), String> {
    if cmd.words.first().map(|w| w.raw.as_str()) != Some("[[") {
        return Ok(());
    }
    for pair in cmd.words.windows(2) {
        if pair[0].raw != "=~" {
            continue;
        }
        let raw = pair[1].raw.as_str();
        // Quoted RHS is escaped to a literal string at runtime; dynamic RHS
        // can only be validated when evaluated.
        if raw.contains('$') || raw.contains('`') || raw.contains('\'') || raw.contains('"') {
            continue;
        }
        crate::lang::regex::find(raw, "").map_err(|e| format!("regex: {e}"))?;
    }
    Ok(())
}

/// Run source non-interactively and return the process exit status. In
/// `-c` mode a final non-nil value is printed like the interactive REPL does,
/// so value pipelines (`rsh -c 'ls("/etc") | where ...'`) show their result.
pub fn run_noninteractive(code: &str, echo_result: bool) -> i32 {
    run_noninteractive_args(code, echo_result, &[], "rsh")
}

/// Run source with positional arguments (`$1`, `$#`, `$@`) and `$0`.
pub fn run_noninteractive_args(code: &str, echo_result: bool, args: &[String], arg0: &str) -> i32 {
    run_noninteractive_args_with(code, echo_result, args, arg0, false)
}

fn run_noninteractive_args_with(
    code: &str,
    echo_result: bool,
    args: &[String],
    arg0: &str,
    xtrace: bool,
) -> i32 {
    let mut shell = Shell::new(false);
    shell.xtrace = xtrace;
    shell.positional = args.to_vec();
    shell.arg0 = arg0.to_string();
    if arg0 != "rsh" {
        // Script mode: record the `main` frame so FUNCNAME/BASH_SOURCE report
        // the script the way bash does.
        shell.enter_script_frame(arg0);
    }
    let status = match shell.run_source(code) {
        Ok(value) => {
            if echo_result && !value.is_nil() {
                println!("{}", value.to_text());
            }
            shell.exit_requested.unwrap_or(shell.last_status)
        }
        Err(e) => {
            report_runtime_error(&e);
            shell.exit_requested.unwrap_or(1)
        }
    };
    shell.run_exit_trap(status)
}

pub fn report_runtime_error(e: &RshError) {
    match e.span {
        Some(span) if span.start != 0 || span.end != 0 => {
            eprintln!("rsh: {} (at byte {})", e.message, span.start)
        }
        _ => eprintln!("rsh: {}", e.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_modes() {
        assert_eq!(
            parse_args(&args(&["-c", "print(1)"])),
            Mode::Command("print(1)".into())
        );
        assert_eq!(
            parse_args(&args(&["--command=print(1)"])),
            Mode::Command("print(1)".into())
        );
        assert_eq!(
            parse_args(&args(&["script.rsh"])),
            Mode::Script {
                path: PathBuf::from("script.rsh"),
                args: Vec::new()
            }
        );
        assert_eq!(
            parse_args(&args(&["--", "-odd"])),
            Mode::Script {
                path: PathBuf::from("-odd"),
                args: Vec::new()
            }
        );
        assert_eq!(
            parse_args(&args(&["a", "b", "-x"])),
            Mode::Script {
                path: PathBuf::from("a"),
                args: args(&["b", "-x"])
            }
        );
        assert_eq!(parse_args(&args(&["--version"])), Mode::Version);
        assert_eq!(parse_args(&args(&["-h"])), Mode::Help);
        assert!(matches!(parse_args(&args(&["-c"])), Mode::Error(_)));
        assert!(matches!(parse_args(&args(&["--bogus"])), Mode::Error(_)));

        // Login-shell flags, alone and combined as `-lc` / `-ilc`.
        assert_eq!(
            parse_args(&args(&["-l", "-c", "print(1)"])),
            Mode::Command("print(1)".into())
        );
        assert_eq!(
            parse_args(&args(&["--login", "--command", "print(2)"])),
            Mode::Command("print(2)".into())
        );
        assert_eq!(
            parse_args(&args(&["-lc", "print(3)"])),
            Mode::Command("print(3)".into())
        );
        assert_eq!(
            parse_args(&args(&["-ilc", "print(4)"])),
            Mode::Command("print(4)".into())
        );
        assert_eq!(
            parse_args(&args(&["-il", "script.rsh"])),
            Mode::Script {
                path: PathBuf::from("script.rsh"),
                args: Vec::new()
            }
        );
        assert!(matches!(parse_args(&args(&["-lc"])), Mode::Error(_)));
        assert!(matches!(parse_args(&args(&["-ci"])), Mode::Error(_)));
        assert!(matches!(parse_args(&args(&["-lz"])), Mode::Error(_)));
    }
}
