//! Interactive rc file loading.
//!
//! rsh has its own startup files instead of reading bash syntax. Interactive
//! shells source, in order:
//! `/etc/rsh/rsh_profile` (login only), `/etc/rsh/rsh_env`,
//! `/etc/rsh/rsh_aliases`, `/etc/rsh/rsh_functions`, `/etc/rsh/rshrc`,
//! then the matching `~/.rsh_*` files, `~/.rshrc`, legacy names and
//! `~/.config/rsh/rc.d/*.rsh`. Login shells run `/etc/rsh/rsh_logout` and
//! `~/.rsh_logout` when they exit.

use std::path::{Path, PathBuf};

use crate::lang::parser::parse_program;
use crate::shell::Shell;

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Build the rc file list for a given home directory and login mode.
pub(crate) fn rc_files_in(home: Option<&Path>, login: bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    if login {
        files.push(PathBuf::from("/etc/rsh/rsh_profile"));
    }
    files.push(PathBuf::from("/etc/rsh/rsh_env"));
    files.push(PathBuf::from("/etc/rsh/rsh_aliases"));
    files.push(PathBuf::from("/etc/rsh/rsh_functions"));
    files.push(PathBuf::from("/etc/rsh/rshrc"));
    if let Some(home) = home {
        if login {
            files.push(home.join(".rsh_profile"));
        }
        files.push(home.join(".rsh_env"));
        files.push(home.join(".rsh_aliases"));
        files.push(home.join(".rsh_functions"));
        files.push(home.join(".rshrc"));
        // Legacy locations kept for v0 compatibility.
        files.push(PathBuf::from("/etc/rsh/rc.rsh"));
        files.push(home.join(".config/rsh/rc.rsh"));
        files.push(PathBuf::from("/etc/rsh/reichrc.rsh"));
        files.push(home.join(".config/rsh/reichrc.rsh"));
        files.push(home.join(".reichrc.rsh"));
        let rc_d = home.join(".config/rsh/rc.d");
        if let Ok(entries) = std::fs::read_dir(&rc_d) {
            let mut dropins: Vec<PathBuf> = entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext == "rsh") && p.is_file())
                .collect();
            dropins.sort();
            files.extend(dropins);
        }
    }
    files
}

/// Candidate rc files in the order they are sourced for an interactive shell.
pub fn rc_files() -> Vec<PathBuf> {
    rc_files_in(home_dir().as_deref(), false)
}

/// Candidate rc files for a login shell.
pub fn rc_files_login() -> Vec<PathBuf> {
    rc_files_in(home_dir().as_deref(), true)
}

/// Native startup files managed by `rsh --init-config`, with starter
/// templates. Existing files are left untouched unless `--force` is used.
const STARTER_FILES: &[(&str, &str)] = &[
    (
        ".rshrc",
        "# ~/.rshrc — interactive rsh startup file\n\
# Sourced by interactive rsh after .rsh_env, .rsh_aliases and .rsh_functions.\n\
# Put interactive settings here, for example:\n\
#   prompt symbol 'λ'\n\
#   alias ll='ls -la'\n",
    ),
    (
        ".rsh_env",
        "# ~/.rsh_env — environment for rsh shells\n\
# Export variables here, for example:\n\
#   export EDITOR=vim\n\
#   export PATH=\"$HOME/.local/bin:$PATH\"\n",
    ),
    (
        ".rsh_aliases",
        "# ~/.rsh_aliases — aliases for interactive rsh\n\
# Example:\n\
#   alias ll='ls -la'\n",
    ),
    (
        ".rsh_functions",
        "# ~/.rsh_functions — shell functions for rsh\n\
# Example:\n\
#   greet() { echo \"hello $1\"; }\n",
    ),
    (
        ".rsh_profile",
        "# ~/.rsh_profile — login-shell profile for rsh\n\
# Sourced only for login shells (rsh -l / rsh --login / -rsh).\n",
    ),
    (
        ".rsh_logout",
        "# ~/.rsh_logout — login-shell logout file for rsh\n\
# Sourced when a login shell exits.\n",
    ),
];

/// Paths managed by `rsh --init-config` for a given home directory.
pub fn init_config_paths(home: &Path) -> Vec<PathBuf> {
    STARTER_FILES
        .iter()
        .map(|(name, _)| home.join(name))
        .collect()
}

/// Write a line to stdout, ignoring broken-pipe errors so `rsh --init-config
/// | head` exits quietly like other shells.
fn say(line: &str) {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
}

/// Create missing native startup files in `home` (or overwrite them with
/// `force`). With `print_paths`, only print the managed paths and write
/// nothing. Returns a process exit status.
pub fn init_config(home: &Path, force: bool, print_paths: bool) -> i32 {
    let mut status = 0;
    for (name, template) in STARTER_FILES {
        let path = home.join(name);
        if print_paths {
            say(&path.display().to_string());
            continue;
        }
        let existed = path.exists();
        if existed && !force {
            say(&format!("exists: {}", path.display()));
            continue;
        }
        match std::fs::write(&path, template) {
            Ok(()) => {
                if existed {
                    say(&format!("updated: {}", path.display()));
                } else {
                    say(&format!("created: {}", path.display()));
                }
            }
            Err(e) => {
                eprintln!("rsh: --init-config: {}: {e}", path.display());
                status = 1;
            }
        }
    }
    status
}

/// Source the rc files once for an interactive shell.
pub fn load_rc(shell: &mut Shell) {
    if shell.rc_loaded {
        return;
    }
    shell.rc_loaded = true;
    let files = rc_files_in(home_dir().as_deref(), shell.login);
    for path in files {
        if !path.is_file() {
            continue;
        }
        source_file(shell, &path);
        if shell.exit_requested.is_some() {
            break;
        }
    }
}

/// Source logout files for a login interactive shell.
pub fn load_logout(shell: &mut Shell) {
    if !shell.login || shell.logout_loaded {
        return;
    }
    shell.logout_loaded = true;
    let mut files = vec![PathBuf::from("/etc/rsh/rsh_logout")];
    if let Some(home) = home_dir() {
        files.push(home.join(".rsh_logout"));
    }
    for path in files {
        if path.is_file() {
            source_file(shell, &path);
        }
    }
}

/// Source one file, reporting problems without aborting startup.
pub fn source_file(shell: &mut Shell, path: &Path) {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("rsh: {}: {e}", path.display());
            return;
        }
    };
    let program = match parse_program(&text) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("rsh: {}: {}", path.display(), e.message);
            return;
        }
    };
    let env = shell.env.clone();
    if let Err(e) = shell.run_program_result(&program, &env) {
        eprintln!("rsh: {}: {}", path.display(), e.message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rc_files_have_rsh_specific_names_and_order() {
        let home = Path::new("/home/tester");
        let files = rc_files_in(Some(home), false);
        let strs: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let expected_prefix = [
            "/etc/rsh/rsh_env",
            "/etc/rsh/rsh_aliases",
            "/etc/rsh/rsh_functions",
            "/etc/rsh/rshrc",
            "/home/tester/.rsh_env",
            "/home/tester/.rsh_aliases",
            "/home/tester/.rsh_functions",
            "/home/tester/.rshrc",
        ];
        assert_eq!(&strs[..expected_prefix.len()], expected_prefix);
        assert!(!strs.contains(&"/home/tester/.rsh_profile".to_string()));
        assert!(!strs.contains(&"/etc/rsh/rsh_profile".to_string()));

        let login = rc_files_in(Some(home), true);
        let login_strs: Vec<String> = login
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        assert_eq!(login_strs[0], "/etc/rsh/rsh_profile");
        let pos_env = login_strs
            .iter()
            .position(|s| s == "/etc/rsh/rsh_env")
            .unwrap();
        let pos_profile = login_strs
            .iter()
            .position(|s| s == "/home/tester/.rsh_profile")
            .unwrap();
        let pos_env_user = login_strs
            .iter()
            .position(|s| s == "/home/tester/.rsh_env")
            .unwrap();
        let pos_rc = login_strs
            .iter()
            .position(|s| s == "/home/tester/.rshrc")
            .unwrap();
        assert!(pos_env > 0 && pos_profile > pos_env);
        assert!(pos_env_user > pos_profile && pos_rc > pos_env_user);
    }

    #[test]
    fn sourcing_sets_aliases_and_exports() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("test.rsh");
        std::fs::write(
            &rc,
            "alias gs='git status'\nexport RSH_TEST_RC=ok\nprompt symbol '>>'\n",
        )
        .unwrap();
        let mut shell = Shell::new(true);
        source_file(&mut shell, &rc);
        assert_eq!(
            shell.aliases.get("gs").map(String::as_str),
            Some("git status")
        );
        assert_eq!(std::env::var("RSH_TEST_RC").as_deref(), Ok("ok"));
        assert_eq!(shell.prompt.symbol, ">>");
        // SAFETY: test-only cleanup on the test thread.
        unsafe {
            std::env::remove_var("RSH_TEST_RC");
        }
    }

    #[test]
    fn broken_rc_does_not_panic() {
        let dir = tempfile::tempdir().unwrap();
        let rc = dir.path().join("broken.rsh");
        std::fs::write(&rc, "if x {\n").unwrap();
        let mut shell = Shell::new(true);
        source_file(&mut shell, &rc);
        assert!(!shell.rc_loaded);
    }

    #[test]
    fn logout_only_runs_for_login_shells() {
        // Exercise the guard without touching the real home directory.
        let mut shell = Shell::new(true);
        shell.login = false;
        load_logout(&mut shell);
        assert!(!shell.logout_loaded);
        shell.login = true;
        assert!(!shell.logout_loaded);
    }
}
