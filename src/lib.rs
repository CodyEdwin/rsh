//! rsh — a fast, structured shell.
//!
//! The crate is split into a language layer (`lang`), an execution layer
//! (`exec`), an interactive line-editor layer (`ui`) and a prompt engine
//! (`prompt`). Non-interactive modes never start the editor.

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The historical name of the interactive front end.
pub const INTERACTIVE_NAME: &str = "reichsh";

pub mod cli;
pub mod exec;
pub mod lang;
pub mod login;
pub mod prompt;
pub mod rc;
pub mod shell;
pub mod ui;
