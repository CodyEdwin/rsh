//! Interactive front end (reichsh): reedline-based line editor with rsh
//! highlighting, history hints, native completion, multiline validation,
//! asynchronous prompt updates and interactive job control.

pub mod completer;
pub mod highlight;
pub mod prompt;

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use nu_ansi_term::{Color, Style};
use reedline::{
    ColumnarMenu, Completer, DefaultHinter, EditCommand, Emacs, FileBackedHistory, KeyCode,
    KeyModifiers, Keybindings, MenuBuilder, Reedline, ReedlineEvent, ReedlineMenu, Signal,
    ValidationResult, Validator, default_emacs_keybindings,
};

use crate::cli::report_runtime_error;
use crate::exec::jobs::reap_jobs;
use crate::lang::parser::{Completeness, completeness};
use crate::prompt::PromptUpdater;
use crate::shell::Shell;
use crate::ui::completer::{CompletionContext, RshCompleter, update_context};
use crate::ui::highlight::RshHighlighter;
use crate::ui::prompt::RshPrompt;

/// Multiline validator driven by the parser's completeness checker.
pub struct RshValidator;

impl Validator for RshValidator {
    fn validate(&self, line: &str) -> ValidationResult {
        match completeness(line) {
            Completeness::Complete => ValidationResult::Complete,
            Completeness::Incomplete => ValidationResult::Incomplete,
        }
    }
}

/// Path of the persistent history file (overridable for tests and packaging).
pub fn history_path() -> PathBuf {
    if let Some(p) = std::env::var_os("RSH_HISTORY_FILE") {
        return PathBuf::from(p);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".local/share/reichsh/history")
}

/// Create the history file with private (0600) permissions, or tighten an
/// existing regular file, before reedline opens it. History can contain
/// secrets typed as command arguments and must not be world-readable.
fn secure_history_file(path: &std::path::Path) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let private = || std::fs::Permissions::from_mode(0o600);
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => {
            let _ = std::fs::set_permissions(path, private());
        }
        Ok(_) => {
            // Symlink or directory: leave it alone; reedline will either use
            // it as configured or fail and fall back to in-memory history.
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = std::fs::set_permissions(path, private());
                }
                Err(_) => {}
            }
        }
        Err(_) => {}
    }
}

fn load_history() -> Box<dyn reedline::History> {
    let path = history_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    secure_history_file(&path);
    match FileBackedHistory::with_file(100_000, path) {
        Ok(h) => Box::new(h),
        Err(_) => Box::new(FileBackedHistory::default()),
    }
}

fn current_minute() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / 60) as i64)
        .unwrap_or(0)
}

fn add_keybindings(kb: &mut Keybindings) {
    // Tab opens the completion menu or cycles to the next candidate.
    kb.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::Menu("completion_menu".to_string()),
            ReedlineEvent::MenuNext,
        ]),
    );
    // Alt+Enter inserts a newline for explicit multi-line input.
    kb.add_binding(
        KeyModifiers::ALT,
        KeyCode::Enter,
        ReedlineEvent::Edit(vec![EditCommand::InsertNewline]),
    );
}

/// Build the configured reedline editor plus its prompt updater and prompt
/// objects. Kept separate from the loop so the pieces can be unit-tested.
struct EditorBundle {
    editor: Reedline,
    updater: PromptUpdater,
    prompt: RshPrompt,
    transient: RshPrompt,
    completion_ctx: Arc<Mutex<CompletionContext>>,
}

fn build_editor() -> EditorBundle {
    let completion_ctx = Arc::new(Mutex::new(CompletionContext::default()));
    let completer = RshCompleter::new(completion_ctx.clone());
    let menu = ColumnarMenu::default()
        .with_name("completion_menu")
        .with_columns(3)
        .with_column_width(None)
        .with_column_padding(2);
    let mut keybindings = default_emacs_keybindings();
    add_keybindings(&mut keybindings);

    let mut editor = Reedline::create()
        .with_history(load_history())
        .with_highlighter(Box::new(RshHighlighter))
        .with_hinter(Box::new(
            DefaultHinter::default()
                .with_style(Style::new().fg(Color::DarkGray))
                .with_min_chars(1),
        ))
        .with_completer(Box::new(completer) as Box<dyn Completer + Send>)
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(menu)))
        .with_validator(Box::new(RshValidator))
        .with_edit_mode(Box::new(Emacs::new(keybindings)))
        .with_history_exclusion_prefix(Some(" ".to_string()))
        .with_quick_completions(false)
        .with_partial_completions(false)
        .with_poll_interval(Duration::from_millis(100));

    let repaint = editor.repaint_signal();
    let updater = PromptUpdater::spawn(repaint.clone());
    let shared = updater.handle();
    let prompt = RshPrompt::new(shared.clone(), false);
    let transient = RshPrompt::new(shared.clone(), true);

    // Repaint once per minute while idle so the clock segment stays current.
    let idle_repaint = repaint.clone();
    let last_minute = Arc::new(AtomicI64::new(current_minute()));
    let idle_minute = last_minute.clone();
    editor = editor
        .with_transient_prompt(Box::new(RshPrompt::new(shared, true)))
        .with_idle_callback(Box::new(move || {
            let now = current_minute();
            if idle_minute.load(Ordering::Relaxed) != now {
                idle_minute.store(now, Ordering::Relaxed);
                idle_repaint.request_repaint();
            }
        }));

    EditorBundle {
        editor,
        updater,
        prompt,
        transient,
        completion_ctx,
    }
}

/// Start the interactive shell.
pub fn run_interactive() -> Result<i32, String> {
    let mut shell = Shell::new(true);
    shell.init_job_control();
    // v0 compatibility aliases would shadow real commands if rls is absent;
    // instead, start with no aliases and let rc files define them.
    crate::rc::load_rc(&mut shell);
    if let Some(code) = shell.exit_requested {
        return Ok(code);
    }

    let EditorBundle {
        mut editor,
        mut updater,
        prompt,
        transient: _transient,
        completion_ctx,
    } = build_editor();

    loop {
        // Collect finished background jobs and their notices before painting.
        reap_jobs(&mut shell);
        update_context(&completion_ctx, &shell);
        updater.before_prompt(&shell);

        let signal = match editor.read_line(&prompt) {
            Ok(sig) => sig,
            Err(e) => return Err(format!("line editor: {e}")),
        };
        match signal {
            Signal::Success(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed == ":q" || trimmed == ":quit" {
                    return Ok(0);
                }
                let started = Instant::now();
                let result = shell.run_source(&line);
                shell.last_duration = started.elapsed().as_secs_f64();
                match result {
                    Ok(value) => {
                        if !value.is_nil() {
                            println!("{}", value.to_text());
                        }
                    }
                    Err(e) => {
                        report_runtime_error(&e);
                        if shell.exit_requested.is_none() {
                            shell.last_status = 1;
                        }
                    }
                }
                if let Some(code) = shell.exit_requested {
                    return Ok(code);
                }
            }
            Signal::CtrlC(_) => {
                // Like bash: Ctrl-C at an empty prompt sets status 130.
                shell.last_status = 130;
            }
            Signal::CtrlD => {
                // EOF on an empty line: leave with the last command's status.
                return Ok(shell.last_status);
            }
            Signal::ExternalBreak(_) | Signal::HostCommand(_) => {}
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validator_follows_parser_completeness() {
        let v = RshValidator;
        assert!(matches!(v.validate("print(1)"), ValidationResult::Complete));
        for incomplete in ["print(", "\"open", "if x {", "ls |", "let x ="] {
            assert!(
                matches!(v.validate(incomplete), ValidationResult::Incomplete),
                "{incomplete:?} should be incomplete"
            );
        }
        // Invalid but complete-looking input is submitted so the evaluator can
        // report a diagnostic rather than trapping the user in continuation.
        assert!(matches!(v.validate("let = 3"), ValidationResult::Complete));
    }

    #[test]
    fn history_path_respects_override_and_home() {
        // Avoid mutating process env in parallel tests; check the default shape
        // only when no override is set in this test process.
        let p = history_path();
        if let Some(override_path) = std::env::var_os("RSH_HISTORY_FILE") {
            assert_eq!(p, PathBuf::from(override_path));
        } else {
            assert!(p.ends_with(".local/share/reichsh/history"));
        }
    }

    #[test]
    fn history_file_is_created_and_tightened_to_0600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/history");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        secure_history_file(&path);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "new history file must be private");

        // An existing loose file is tightened on the next start.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        secure_history_file(&path);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "existing history file must be tightened");

        // Calling it twice on an existing private file is a no-op.
        secure_history_file(&path);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn keybindings_include_tab_menu_and_alt_enter() {
        let mut kb = default_emacs_keybindings();
        add_keybindings(&mut kb);
        let events: Vec<&ReedlineEvent> = kb.get_keybindings().values().collect();
        assert!(events.iter().any(|e| matches!(
            e,
            ReedlineEvent::UntilFound(inner)
                if inner.iter().any(|i| matches!(i, ReedlineEvent::Menu(name) if name == "completion_menu"))
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            ReedlineEvent::Edit(cmds)
                if matches!(cmds.first(), Some(EditCommand::InsertNewline))
        )));
        // Ctrl-R history search comes from the default emacs bindings.
        assert!(
            events
                .iter()
                .any(|e| matches!(e, ReedlineEvent::SearchHistory))
        );
    }
}
