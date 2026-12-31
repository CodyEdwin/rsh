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
    -i, --interactive      Force interactive mode
    -l, --login            Accepted for login-shell compatibility
        --version          Print version and exit
    -h, --help             Print this help and exit

With no SCRIPT and no -c, rsh reads commands from stdin when it is not a
terminal, and starts the interactive shell (reichsh) when it is.

EXAMPLES:
    rsh -c 'print(\"hello\")'
    rsh script.rsh
    rsh                          # interactive
";

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Command(String),
    Script { path: PathBuf, args: Vec<String> },
    Stdin,
    Interactive,
    Version,
    Help,
    Error(String),
}

/// Parse command-line arguments (without argv[0]).
pub fn parse_args(args: &[String]) -> Mode {
    parse_args_with_login(args).0
}

/// Parse arguments and report whether login-shell startup was requested with
/// `-l`/`--login` or a combined flag such as `-lc`.
fn parse_args_with_login(args: &[String]) -> (Mode, bool) {
    let mut command: Option<String> = None;
    let mut script: Option<PathBuf> = None;
    let mut script_args: Vec<String> = Vec::new();
    let mut force_interactive = false;
    let mut login = false;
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
                    return (Mode::Error(format!("{arg} needs a command string")), login);
                };
                command = Some(code.clone());
                i += 2;
            }
            "--version" | "-V" => return (Mode::Version, login),
            "--help" | "-h" => return (Mode::Help, login),
            "-i" | "--interactive" => {
                force_interactive = true;
                i += 1;
            }
            "-l" | "--login" => {
                // Login-shell invocation (also seen as argv[0] "-rsh"). rsh
                // already loads its rc files for interactive shells, so this
                // flag is accepted as a no-op.
                login = true;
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
                        b'c' => {
                            if j + 1 != bytes.len() {
                                return (Mode::Error(format!("unknown option: {other}")), login);
                            }
                            let Some(code) = args.get(i + 1) else {
                                return (Mode::Error("-c needs a command string".into()), login);
                            };
                            command = Some(code.clone());
                            with_command = true;
                            break;
                        }
                        ch => {
                            return (
                                Mode::Error(format!("unknown option: -{}", ch as char)),
                                login,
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
                return (Mode::Error(format!("unknown option: {other}")), login);
            }
            other => {
                if script.is_none() {
                    script = Some(PathBuf::from(other));
                } else {
                    return (Mode::Error(format!("unexpected argument: {other}")), login);
                }
                i += 1;
            }
        }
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
    (mode, login)
}

/// Entry point used by `main` when argv[0] is not needed.
pub fn run(args: &[String]) -> i32 {
    run_with_argv0("rsh", args)
}

/// Entry point used by `main`. `argv[0]` is inspected for the leading `-` that
/// login(1)/sshd/su use to mark a login shell, in addition to `-l`/`--login`.
pub fn run_with_argv0(argv0: &str, args: &[String]) -> i32 {
    let (mode, flag_login) = parse_args_with_login(args);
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
    if (login || interactive) && !matches!(&mode, Mode::Version | Mode::Help | Mode::Error(_)) {
        crate::login::import_profile_environment();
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
        Mode::Error(msg) => {
            eprintln!("rsh: {msg}");
            eprintln!("Try 'rsh --help' for more information.");
            2
        }
        Mode::Command(code) => run_noninteractive_args(&code, true, &[], "rsh"),
        Mode::Script { path, args } => match std::fs::read_to_string(&path) {
            Ok(code) => {
                let arg0 = path.to_string_lossy().into_owned();
                run_noninteractive_args(&code, false, &args, &arg0)
            }
            Err(e) => {
                eprintln!("rsh: {}: {e}", path.display());
                127
            }
        },
        Mode::Stdin => {
            let mut input = String::new();
            match std::io::Read::read_to_string(&mut std::io::stdin(), &mut input) {
                Ok(_) => run_noninteractive_args(&input, false, &[], "rsh"),
                Err(e) => {
                    eprintln!("rsh: stdin: {e}");
                    1
                }
            }
        }
        Mode::Interactive => match crate::ui::run_interactive() {
            Ok(code) => code,
            Err(e) => {
                eprintln!("rsh: {e}");
                1
            }
        },
    }
}

/// Run source non-interactively and return the process exit status. In
/// `-c` mode a final non-nil value is printed like the interactive REPL does,
/// so value pipelines (`rsh -c 'ls("/etc") | where ...'`) show their result.
pub fn run_noninteractive(code: &str, echo_result: bool) -> i32 {
    run_noninteractive_args(code, echo_result, &[], "rsh")
}

/// Run source with positional arguments (`$1`, `$#`, `$@`) and `$0`.
pub fn run_noninteractive_args(code: &str, echo_result: bool, args: &[String], arg0: &str) -> i32 {
    let mut shell = Shell::new(false);
    shell.positional = args.to_vec();
    shell.arg0 = arg0.to_string();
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
