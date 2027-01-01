//! Signal traps: the trap table, async-signal-safe pending markers and
//! delivery between statements.
//!
//! A trapped signal is recorded by a tiny `extern "C"` handler that only sets
//! a bit in an atomic mask (async-signal-safe), and the shell command runs
//! later at a safe point — the top of `exec_program`'s statement loop — so
//! traps never re-enter the evaluator from a signal context. `trap '' SIG`
//! installs `SIG_IGN` instead of a handler, which is what makes the process
//! survive the signal.

use std::sync::atomic::{AtomicU64, Ordering};

/// Signals whose pending bit can be tracked (1..=64 fit in a `u64`).
const MAX_TRACKED: i32 = 64;

/// Linux realtime signal range as bash reports it (`SIGRTMIN`..`SIGRTMAX`).
/// glibc reserves the first three for its own use, so the range bash prints
/// starts at 34 and ends at 64.
const RTMIN: i32 = 34;
const RTMAX: i32 = 64;
/// First signal named `SIGRTMAX-n` instead of `SIGRTMIN+n` (bash splits the
/// range in half: 49 is `SIGRTMIN+15`, 50 is `SIGRTMAX-14`).
const RTMID: i32 = 50;

static PENDING: AtomicU64 = AtomicU64::new(0);

/// Signal names as bash prints them in `trap -p`.
const SIGNALS: &[(i32, &str)] = &[
    (1, "SIGHUP"),
    (2, "SIGINT"),
    (3, "SIGQUIT"),
    (4, "SIGILL"),
    (5, "SIGTRAP"),
    (6, "SIGABRT"),
    (7, "SIGBUS"),
    (8, "SIGFPE"),
    (9, "SIGKILL"),
    (10, "SIGUSR1"),
    (11, "SIGSEGV"),
    (12, "SIGUSR2"),
    (13, "SIGPIPE"),
    (14, "SIGALRM"),
    (15, "SIGTERM"),
    (16, "SIGSTKFLT"),
    (17, "SIGCHLD"),
    (18, "SIGCONT"),
    (19, "SIGSTOP"),
    (20, "SIGTSTP"),
    (21, "SIGTTIN"),
    (22, "SIGTTOU"),
    (23, "SIGURG"),
    (24, "SIGXCPU"),
    (25, "SIGXFSZ"),
    (26, "SIGVTALRM"),
    (27, "SIGPROF"),
    (28, "SIGWINCH"),
    (29, "SIGIO"),
    (30, "SIGPWR"),
    (31, "SIGSYS"),
];

/// The canonical `SIG...` name for a signal number.
pub fn signal_name(sig: i32) -> Option<String> {
    if let Some((_, name)) = SIGNALS.iter().find(|(n, _)| *n == sig) {
        return Some((*name).to_string());
    }
    realtime_name(sig)
}

/// Linux realtime signal names, spelled the way bash prints them:
/// `SIGRTMIN`, `SIGRTMIN+1`.., `SIGRTMAX-1`.., `SIGRTMAX`.
fn realtime_name(sig: i32) -> Option<String> {
    if !(RTMIN..=RTMAX).contains(&sig) {
        return None;
    }
    Some(match sig {
        RTMIN => "SIGRTMIN".to_string(),
        RTMAX => "SIGRTMAX".to_string(),
        n if n < RTMID => format!("SIGRTMIN+{}", n - RTMIN),
        n => format!("SIGRTMAX-{}", RTMAX - n),
    })
}

/// Resolve a signal specification (`USR1`, `SIGUSR1`, `10`) to a number.
/// Returns `None` for anything bash would reject as an invalid signal spec.
pub fn signal_number(spec: &str) -> Option<i32> {
    if let Ok(n) = spec.parse::<i32>() {
        return (1..MAX_TRACKED).contains(&n).then_some(n);
    }
    let upper = spec.to_ascii_uppercase();
    let name = if upper.starts_with("SIG") {
        upper.clone()
    } else {
        format!("SIG{upper}")
    };
    // Signals without an entry in the table (real-time ones) still resolve
    // when they exist in libc.
    if let Some((n, _)) = SIGNALS.iter().find(|(_, s)| *s == name) {
        return Some(*n);
    }
    realtime_number(&name)
}

/// Resolve `SIGRTMIN`, `SIGRTMIN+n`, `SIGRTMAX`, `SIGRTMAX-n` to a number.
fn realtime_number(name: &str) -> Option<i32> {
    if name == "SIGRTMIN" {
        return Some(RTMIN);
    }
    if name == "SIGRTMAX" {
        return Some(RTMAX);
    }
    if let Some(rest) = name.strip_prefix("SIGRTMIN+") {
        let n: i32 = rest.parse().ok()?;
        let sig = RTMIN + n;
        return (RTMIN..=RTMAX).contains(&sig).then_some(sig);
    }
    if let Some(rest) = name.strip_prefix("SIGRTMAX-") {
        let n: i32 = rest.parse().ok()?;
        let sig = RTMAX - n;
        return (RTMIN..=RTMAX).contains(&sig).then_some(sig);
    }
    None
}

/// The `trap -l` listing, formatted like bash's: every entry is
/// `"NN) SIGNAME"` followed by a tab, with a newline after each fifth entry.
pub fn signal_listing() -> String {
    let mut entries: Vec<(i32, String)> = SIGNALS
        .iter()
        .map(|(num, name)| (*num, (*name).to_string()))
        .collect();
    for sig in RTMIN..=RTMAX {
        if let Some(name) = realtime_name(sig) {
            entries.push((sig, name));
        }
    }
    let mut out = String::new();
    for (idx, (num, name)) in entries.iter().enumerate() {
        out.push_str(&format!("{num:>2}) {name}"));
        if (idx + 1) % 5 == 0 {
            out.push('\n');
        } else {
            out.push('\t');
        }
    }
    out.push('\n');
    out
}

/// Signals bash refuses to let a trap replace: they cannot be caught.
fn untrappable(sig: i32) -> bool {
    sig == libc::SIGKILL || sig == libc::SIGSTOP
}

extern "C" fn mark_pending(sig: i32) {
    if (1..MAX_TRACKED).contains(&sig) {
        PENDING.fetch_or(1u64 << (sig as u64 - 1), Ordering::SeqCst);
    }
}

/// Install a handler for `sig` that records the signal as pending.
pub fn install_pending_handler(sig: i32) {
    if untrappable(sig) {
        return;
    }
    // SAFETY: `mark_pending` only touches an atomic, so it is
    // async-signal-safe; `sigaction` with SA_RESTART keeps blocking syscalls
    // (including `waitpid`) working while a trap is armed.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = mark_pending as *const () as usize;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(sig, &action, std::ptr::null_mut());
    }
}

/// Restore the default disposition for `sig` (`trap - SIG`).
pub fn reset_signal(sig: i32) {
    // SAFETY: restoring SIG_DFL for a signal number the caller validated.
    unsafe {
        libc::signal(sig, libc::SIG_DFL);
    }
}

/// Set `SIG_IGN` for `sig` (`trap '' SIG`).
pub fn ignore_signal(sig: i32) {
    if untrappable(sig) {
        return;
    }
    // SAFETY: SIG_IGN is a valid disposition for every catchable signal.
    unsafe {
        libc::signal(sig, libc::SIG_IGN);
    }
}

/// Consume the set of signals that arrived since the last check.
pub fn take_pending() -> Vec<i32> {
    let mask = PENDING.swap(0, Ordering::SeqCst);
    let mut out = Vec::new();
    for sig in 1..MAX_TRACKED {
        if mask & (1u64 << (sig as u64 - 1)) != 0 {
            out.push(sig);
        }
    }
    out
}

/// Signals that were already ignored when the shell started. POSIX: a
/// non-interactive shell cannot trap or reset these, and `trap -p` reports
/// them as `trap -- '' SIGNAME` (bash does the same).
///
/// `SIGPIPE` is excluded: the Rust runtime sets it to `SIG_IGN` before `main`,
/// so it is never a real inheritance from the parent shell (bash does not
/// report it), and rsh resets it explicitly for the children it spawns.
pub fn inherited_ignored() -> Vec<i32> {
    let mut out = Vec::new();
    for (sig, _) in SIGNALS {
        if untrappable(*sig) || *sig == libc::SIGPIPE {
            continue;
        }
        // SAFETY: querying a disposition with a null `act` pointer.
        let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::sigaction(*sig, std::ptr::null(), &mut old) };
        if rc == 0 && old.sa_sigaction == libc::SIG_IGN {
            out.push(*sig);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signal_names_and_numbers_round_trip() {
        assert_eq!(signal_number("USR1"), Some(libc::SIGUSR1));
        assert_eq!(signal_number("SIGUSR1"), Some(libc::SIGUSR1));
        assert_eq!(signal_number("usr1"), Some(libc::SIGUSR1));
        assert_eq!(signal_number("10"), Some(libc::SIGUSR1));
        assert_eq!(signal_number("INT"), Some(libc::SIGINT));
        assert_eq!(signal_number("TERM"), Some(libc::SIGTERM));
        assert_eq!(signal_name(libc::SIGUSR1).as_deref(), Some("SIGUSR1"));
        assert_eq!(signal_name(RTMIN).as_deref(), Some("SIGRTMIN"));
        assert_eq!(signal_name(RTMAX).as_deref(), Some("SIGRTMAX"));
        assert_eq!(signal_number("SIGRTMIN+2"), Some(RTMIN + 2));
        assert_eq!(signal_number("RTMIN"), Some(RTMIN));
        assert_eq!(signal_number("SIGRTMAX-1"), Some(RTMAX - 1));
        assert_eq!(signal_number("BOGUS"), None);
        assert_eq!(signal_number(""), None);
    }

    #[test]
    fn listing_mentions_every_signal() {
        let listing = signal_listing();
        assert!(listing.contains("SIGHUP"));
        assert!(listing.contains("SIGUSR1"));
        assert!(listing.contains("SIGTERM"));
        // Realtime signals are part of bash's listing too.
        assert!(listing.contains("SIGRTMIN"));
        assert!(listing.contains("SIGRTMAX"));
        // bash's layout: a tab after every entry, a newline after each fifth.
        assert!(listing.contains(" 1) SIGHUP\t 2) SIGINT\t"));
    }

    #[test]
    fn pending_bits_round_trip() {
        // Clear anything left over from another test.
        let _ = take_pending();
        mark_pending(libc::SIGUSR1);
        mark_pending(libc::SIGTERM);
        let mut pending = take_pending();
        pending.sort_unstable();
        assert_eq!(pending, vec![libc::SIGUSR1, libc::SIGTERM]);
        assert!(take_pending().is_empty());
    }
}
