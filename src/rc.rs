//! Interactive rc file loading. Order matches rsh v0:
//! `/etc/rsh/rshrc`, `~/.rshrc`, legacy names, then `~/.config/rsh/rc.d/*.rsh`.

use std::path::{Path, PathBuf};

use crate::lang::parser::parse_program;
use crate::shell::Shell;

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

/// Candidate rc files in the order they are sourced.
pub fn rc_files() -> Vec<PathBuf> {
    let mut files = vec![PathBuf::from("/etc/rsh/rshrc")];
    if let Some(home) = home_dir() {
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

/// Source the rc files once for an interactive shell.
pub fn load_rc(shell: &mut Shell) {
    if shell.rc_loaded {
        return;
    }
    shell.rc_loaded = true;
    for path in rc_files() {
        if !path.is_file() {
            continue;
        }
        source_file(shell, &path);
        if shell.exit_requested.is_some() {
            break;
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
    fn rc_files_include_v0_order() {
        // HOME is read from the environment; this only checks relative order
        // of fixed entries and the presence of the canonical names.
        let files = rc_files();
        let strs: Vec<String> = files
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        assert_eq!(strs[0], "/etc/rsh/rshrc");
        let extension = std::env::var("HOME").map(|h| format!("{h}/.rshrc"));
        if let Ok(canonical) = extension {
            assert!(strs.contains(&canonical));
            let pos = strs.iter().position(|s| *s == canonical).unwrap();
            let dropin = format!("{}/.config/rsh/rc.d/", std::env::var("HOME").unwrap());
            // Drop-ins (if any exist on this machine) sort after the legacy files.
            for (i, s) in strs.iter().enumerate() {
                if s.starts_with(&dropin) {
                    assert!(i > pos);
                }
            }
        }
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
}
