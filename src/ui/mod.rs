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
    ColumnarMenu, Completer, DefaultHinter, EditCommand, EditMode, Editor, Emacs,
    FileBackedHistory, KeyCode, KeyModifiers, Keybindings, Menu, MenuBuilder, MenuEvent,
    MenuSettings, Painter, PromptEditMode, Reedline, ReedlineEvent, ReedlineMenu, ReedlineRawEvent,
    Signal, Suggestion, ValidationResult, Validator, default_emacs_keybindings,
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

const MENU_NAME: &str = "completion_menu";

/// Characters that stay inside the word a completion popup is showing for.
/// Whitespace and shell metacharacters end the word and dismiss the popup.
const MENU_WORD_CHARS: &str = "-_.$/~:@+";

fn is_menu_word_char(c: char) -> bool {
    c.is_alphanumeric() || MENU_WORD_CHARS.contains(c)
}

/// True when an edit batch is a plain insertion of word characters and should
/// therefore refresh/open the completion popup. Whitespace, shell punctuation
/// and edits that move or delete text do not open a popup.
fn commands_should_open_menu(commands: &[EditCommand]) -> bool {
    let mut inserted_word_char = false;
    for command in commands {
        match command {
            EditCommand::InsertChar(c) => {
                if !is_menu_word_char(*c) {
                    return false;
                }
                inserted_word_char = true;
            }
            EditCommand::InsertString(s) => {
                for c in s.chars() {
                    if !is_menu_word_char(c) {
                        return false;
                    }
                    inserted_word_char = true;
                }
            }
            _ => return false,
        }
    }
    inserted_word_char
}

/// Emacs edit mode with prompt_toolkit-style "complete while typing":
/// typing word characters opens (or refreshes) the completion popup, Enter
/// always runs the line instead of accepting a popup entry, and Tab accepts
/// the highlighted candidate (or opens the popup when it is not showing).
struct AutoMenuMode {
    inner: Emacs,
}

impl AutoMenuMode {
    fn new(keybindings: Keybindings) -> Self {
        Self {
            inner: Emacs::new(keybindings),
        }
    }
}

impl EditMode for AutoMenuMode {
    fn parse_event(&mut self, event: ReedlineRawEvent) -> ReedlineEvent {
        match self.inner.parse_event(event) {
            ReedlineEvent::Enter => {
                // Close a visible completion popup first so Enter submits the
                // line (or continues multiline input) rather than accepting a
                // suggestion the user never asked to commit.
                ReedlineEvent::Multiple(vec![ReedlineEvent::MenuCancel, ReedlineEvent::Enter])
            }
            ReedlineEvent::Edit(commands) => {
                let open_menu = commands_should_open_menu(&commands);
                if open_menu {
                    ReedlineEvent::Multiple(vec![
                        ReedlineEvent::Edit(commands),
                        ReedlineEvent::Menu(MENU_NAME.to_string()),
                    ])
                } else {
                    ReedlineEvent::Edit(commands)
                }
            }
            other => other,
        }
    }

    fn edit_mode(&self) -> PromptEditMode {
        self.inner.edit_mode()
    }
}

fn add_keybindings(kb: &mut Keybindings) {
    // With the popup appearing while typing, Tab accepts the highlighted
    // candidate. When no popup is showing (e.g. after a space or on an empty
    // word), Tab opens it; a second Tab accepts the first candidate.
    kb.add_binding(
        KeyModifiers::NONE,
        KeyCode::Tab,
        ReedlineEvent::UntilFound(vec![
            ReedlineEvent::MenuAccept,
            ReedlineEvent::Menu(MENU_NAME.to_string()),
        ]),
    );
    // Alt+Enter inserts a newline for explicit multi-line input.
    kb.add_binding(
        KeyModifiers::ALT,
        KeyCode::Enter,
        ReedlineEvent::Edit(vec![EditCommand::InsertNewline]),
    );
}

/// ColumnarMenu with one addition for complete-while-typing: a menu that has
/// just been refreshed to zero candidates reports itself inactive, so it is
/// neither drawn as "NO RECORDS FOUND" nor allowed to hide the history hint.
/// Once a later keystroke produces matches it becomes active and visible again.
struct AutoMenu {
    inner: ColumnarMenu,
    /// True once `update_working_details` has run since the last activation.
    /// Before that first refresh the menu must report active so reedline asks
    /// the completer for values at all.
    refreshed: bool,
}

impl AutoMenu {
    fn new(inner: ColumnarMenu) -> Self {
        Self {
            inner,
            refreshed: false,
        }
    }
}

impl Menu for AutoMenu {
    fn settings(&self) -> &MenuSettings {
        self.inner.settings()
    }

    fn is_active(&self) -> bool {
        self.inner.is_active() && (!self.refreshed || !self.inner.get_values().is_empty())
    }

    fn set_active(&mut self, active: bool) {
        self.inner.set_active(active);
    }

    fn clear_input(&mut self) {
        self.inner.clear_input();
    }

    fn menu_event(&mut self, event: MenuEvent) {
        if matches!(event, MenuEvent::Activate(_)) {
            self.refreshed = false;
        }
        self.inner.menu_event(event);
    }

    fn can_quick_complete(&self) -> bool {
        self.inner.can_quick_complete()
    }

    fn can_partially_complete(
        &mut self,
        values_updated: bool,
        editor: &mut Editor,
        completer: &mut dyn Completer,
    ) -> bool {
        self.inner
            .can_partially_complete(values_updated, editor, completer)
    }

    fn update_values(&mut self, editor: &mut Editor, completer: &mut dyn Completer) {
        self.inner.update_values(editor, completer);
    }

    fn reset_position(&mut self) {
        self.inner.reset_position();
    }

    fn update_working_details(
        &mut self,
        editor: &mut Editor,
        completer: &mut dyn Completer,
        painter: &Painter,
    ) {
        self.inner
            .update_working_details(editor, completer, painter);
        self.refreshed = true;
    }

    fn replace_in_buffer(&self, editor: &mut Editor) {
        self.inner.replace_in_buffer(editor);
    }

    fn menu_required_lines(&self, terminal_columns: u16) -> u16 {
        self.inner.menu_required_lines(terminal_columns)
    }

    fn menu_string(&self, available_lines: u16, use_ansi_coloring: bool) -> String {
        self.inner.menu_string(available_lines, use_ansi_coloring)
    }

    fn min_rows(&self) -> u16 {
        self.inner.min_rows()
    }

    fn get_values(&self) -> &[Suggestion] {
        self.inner.get_values()
    }

    fn results_are_provisional(&self) -> bool {
        self.inner.results_are_provisional()
    }

    fn is_awaiting_first_answer(&self) -> bool {
        self.inner.is_awaiting_first_answer()
    }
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
        .with_name(MENU_NAME)
        .with_columns(3)
        .with_column_width(None)
        .with_column_padding(2)
        // Close the popup when the typed word ends (space, pipe, redirect, …).
        .with_word_chars(MENU_WORD_CHARS);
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
        .with_menu(ReedlineMenu::EngineCompleter(Box::new(AutoMenu::new(menu))))
        .with_validator(Box::new(RshValidator))
        .with_edit_mode(Box::new(AutoMenuMode::new(keybindings)))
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

/// Start the interactive shell. `login` selects login-only startup files
/// (`.rsh_profile`, `.rsh_logout` and their `/etc/rsh` counterparts).
pub fn run_interactive(login: bool, xtrace: bool) -> Result<i32, String> {
    let mut shell = Shell::new(true);
    shell.login = login;
    shell.xtrace = xtrace;
    shell.init_job_control();
    // v0 compatibility aliases would shadow real commands if rls is absent;
    // instead, start with no aliases and let rc files define them.
    crate::rc::load_rc(&mut shell);
    if let Some(code) = shell.exit_requested {
        crate::rc::load_logout(&mut shell);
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
            Err(e) => {
                crate::rc::load_logout(&mut shell);
                return Err(format!("line editor: {e}"));
            }
        };
        match signal {
            Signal::Success(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if trimmed == ":q" || trimmed == ":quit" {
                    crate::rc::load_logout(&mut shell);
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
                    crate::rc::load_logout(&mut shell);
                    return Ok(code);
                }
            }
            Signal::CtrlC(_) => {
                // Like bash: Ctrl-C at an empty prompt sets status 130.
                shell.last_status = 130;
            }
            Signal::CtrlD => {
                // EOF on an empty line: leave with the last command's status.
                crate::rc::load_logout(&mut shell);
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
    fn auto_menu_trigger_rules() {
        assert!(commands_should_open_menu(&[EditCommand::InsertChar('e')]));
        assert!(commands_should_open_menu(&[EditCommand::InsertChar('é')]));
        assert!(commands_should_open_menu(&[EditCommand::InsertChar('-')]));
        assert!(commands_should_open_menu(&[EditCommand::InsertChar('/')]));
        assert!(commands_should_open_menu(&[EditCommand::InsertChar('$')]));
        assert!(commands_should_open_menu(&[EditCommand::InsertString(
            "src/ma".into()
        )]));
        // Word boundaries, whitespace and non-insert edits never open it.
        for commands in [
            vec![EditCommand::InsertChar(' ')],
            vec![EditCommand::InsertChar('|')],
            vec![EditCommand::InsertChar(';')],
            vec![EditCommand::InsertChar('>')],
            vec![EditCommand::InsertChar('e'), EditCommand::InsertChar(' ')],
            vec![EditCommand::InsertString("a b".into())],
            vec![EditCommand::InsertNewline],
            vec![EditCommand::Backspace],
            vec![],
        ] {
            assert!(
                !commands_should_open_menu(&commands),
                "should not open menu for {commands:?}"
            );
        }
        // Word chars used by the menu must match the trigger predicate.
        for c in ['a', 'Z', '0', '-', '_', '.', '$', '/', '~', ':', '@', '+'] {
            assert!(is_menu_word_char(c), "{c:?}");
        }
        for c in [' ', '\t', '|', '&', ';', '<', '>', '(', ')', '"', '\''] {
            assert!(!is_menu_word_char(c), "{c:?}");
        }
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
