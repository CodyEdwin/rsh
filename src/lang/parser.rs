//! Parser for rsh statements and expressions.
//!
//! A source file is split into statements at top-level newlines and `;`
//! (respecting quotes, comments and bracket nesting). Each statement is then
//! classified as a keyword statement (`let`, `fn`, `if`, ...), an assignment,
//! an expression statement (`print(...)`, `ls(...) | ...`) or a command line.
//! Block bodies are parsed recursively from their raw source text, so commands
//! may appear inside `if`/`for`/`while` bodies and closures.

use std::rc::Rc;

use crate::lang::ast::*;
use crate::lang::cmdline;
use crate::lang::lexer::{LexError, Token, TokenKind, tokenize};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    pub message: String,
    pub span: Span,
    pub incomplete: bool,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ParseError {}

impl From<LexError> for ParseError {
    fn from(e: LexError) -> Self {
        Self {
            message: e.message,
            span: e.span,
            incomplete: e.incomplete,
        }
    }
}

/// Result of checking whether a buffer is ready to execute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completeness {
    /// Parses, or fails in a way that is worth reporting now.
    Complete,
    /// More input is needed (open quotes/brackets or a dangling operator).
    Incomplete,
}

const KEYWORDS: &[&str] = &[
    "let", "fn", "if", "else", "for", "while", "return", "break", "continue", "in", "true",
    "false", "nil", "and", "or", "not",
];

pub fn is_keyword(word: &str) -> bool {
    KEYWORDS.contains(&word)
}

/// True when the buffer can be executed (or should be reported as an error).
/// Invalid syntax that is not merely incomplete returns `Complete` so the
/// editor submits it and the evaluator reports the diagnostic.
pub fn completeness(src: &str) -> Completeness {
    match parse_program(src) {
        Ok(_) => Completeness::Complete,
        Err(e) if e.incomplete => Completeness::Incomplete,
        Err(_) => Completeness::Complete,
    }
}

pub fn is_complete(src: &str) -> bool {
    completeness(src) == Completeness::Complete
}

#[derive(Default, Debug)]
struct ScanState {
    quote: Option<char>,
    escape: bool,
    curly: i32,
    paren: i32,
    bracket: i32,
    trailing_backslash: bool,
    in_comment: bool,
}

impl ScanState {
    fn depth(&self) -> i32 {
        self.curly + self.paren + self.bracket
    }
}

/// Scan quotes, escapes, comments and bracket nesting. Used both for
/// completeness checking and for statement splitting.
fn scan(src: &str) -> ScanState {
    let bytes = src.as_bytes();
    let mut st = ScanState::default();
    let mut i = 0usize;
    let mut pending: Vec<crate::lang::posix::HeredocHeader> = Vec::new();
    while i < bytes.len() {
        let b = bytes[i];
        let prev = if i == 0 { None } else { Some(bytes[i - 1]) };
        if st.in_comment {
            if b == b'\n' {
                st.in_comment = false;
                if !pending.is_empty() {
                    let headers = std::mem::take(&mut pending);
                    i = crate::lang::posix::skip_heredoc_bodies(src, i + 1, &headers);
                    continue;
                }
            }
            i += 1;
            continue;
        }
        if let Some(q) = st.quote {
            let ch = b as char;
            if st.escape {
                st.escape = false;
            } else if b == b'\\' && q != '\'' {
                st.escape = true;
            } else if ch == q {
                st.quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'['
            && cmdline::is_double_bracket_start(src, i)
            && crate::lang::posix::is_command_position(src, i)
        {
            if let Some(end) = cmdline::skip_double_bracket(bytes, i) {
                i = end;
                continue;
            }
            st.bracket += 1;
            break;
        }
        match b {
            b'\\' => {
                if i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                st.trailing_backslash = true;
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                if let Some(end) = crate::lang::cmdline::skip_ansi_c_quote(bytes, i) {
                    i = end;
                    continue;
                }
                st.quote = Some('\'');
                break;
            }
            b'\'' | b'"' => st.quote = Some(b as char),
            b'#' if prev.is_none_or(|p| p.is_ascii_whitespace()) => st.in_comment = true,
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                if let Some(end) = crate::lang::cmdline::skip_dollar_paren(bytes, i) {
                    i = end;
                    continue;
                }
                st.paren += 1;
                break;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                if let Some(end) = crate::lang::cmdline::skip_braced_param(bytes, i) {
                    i = end;
                    continue;
                }
                st.curly += 1;
                break;
            }
            b'\n' => {
                if !pending.is_empty() {
                    let headers = std::mem::take(&mut pending);
                    i = crate::lang::posix::skip_heredoc_bodies(src, i + 1, &headers);
                    continue;
                }
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) != Some(&b'<') => {
                if let Some(h) = crate::lang::posix::parse_heredoc_at(src, i) {
                    i = h.end;
                    pending.push(h);
                    continue;
                }
            }
            b'{' => st.curly += 1,
            b'}' => st.curly -= 1,
            b'(' => {
                if let Some(close) = crate::lang::cmdline::find_matching_paren(src, i) {
                    i = close + 1;
                    continue;
                }
                st.paren += 1;
                break;
            }
            b')' => st.paren -= 1,
            b'[' => st.bracket += 1,
            b']' => st.bracket -= 1,
            _ => {}
        }
        i += 1;
    }
    st
}

/// Find the matching `}` for the `{` at byte offset `open_pos`.
/// Returns the byte offset of the closing brace. Honors quotes, escapes,
/// comments, nested braces, `$(...)`/`${...}` substitutions and heredoc
/// bodies (whose literal text must not close the group).
pub fn find_matching_brace(src: &str, open_pos: usize) -> Option<usize> {
    if src.as_bytes().get(open_pos) != Some(&b'{') {
        return None;
    }
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut comment = false;
    let mut pending: Vec<crate::lang::posix::HeredocHeader> = Vec::new();
    let mut i = open_pos;
    let mut prev: Option<u8> = None;
    while i < len {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
                if !pending.is_empty() {
                    let headers = std::mem::take(&mut pending);
                    i = crate::lang::posix::skip_heredoc_bodies(src, i + 1, &headers);
                    prev = Some(b'\n');
                    continue;
                }
            }
            prev = Some(b);
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' && q != b'\'' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            prev = Some(b);
            i += 1;
            continue;
        }
        if b == b'['
            && cmdline::is_double_bracket_start(src, i)
            && crate::lang::posix::is_command_position(src, i)
        {
            if let Some(end) = cmdline::skip_double_bracket(bytes, i) {
                prev = Some(b']');
                i = end;
                continue;
            }
        }
        match b {
            b'\\' => {
                prev = Some(b);
                i += 2;
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                if let Some(end) = crate::lang::cmdline::skip_ansi_c_quote(bytes, i) {
                    prev = Some(b'\'');
                    i = end;
                    continue;
                }
            }
            b'\'' | b'"' => quote = Some(b),
            b'#' if prev.is_none_or(|p| p.is_ascii_whitespace()) => comment = true,
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                if let Some(end) = crate::lang::cmdline::skip_dollar_paren(bytes, i) {
                    prev = Some(b')');
                    i = end;
                    continue;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                if let Some(end) = crate::lang::cmdline::skip_braced_param(bytes, i) {
                    prev = Some(b'}');
                    i = end;
                    continue;
                }
            }
            b'\n' if !pending.is_empty() => {
                let headers = std::mem::take(&mut pending);
                i = crate::lang::posix::skip_heredoc_bodies(src, i + 1, &headers);
                prev = Some(b'\n');
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) != Some(&b'<') => {
                if let Some(h) = crate::lang::posix::parse_heredoc_at(src, i) {
                    i = h.end;
                    pending.push(h);
                    prev = Some(b'F');
                    continue;
                }
            }
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        prev = Some(b);
        i += 1;
    }
    None
}

fn ends_with_continuation(s: &str) -> bool {
    let t = s.trim_end();
    if t.is_empty() {
        return false;
    }
    t.ends_with('|')
        || t.ends_with("&&")
        || t.ends_with(',')
        || (t.ends_with('=') && (first_word(t) == "let" || looks_like_assignment(t)))
}

/// Split source into top-level statements. Separators are newlines (unless
/// the statement clearly continues) and `;` at bracket depth zero. Comments
/// are dropped from the returned text. The input is expected to be balanced;
/// unbalanced input still yields a best-effort tail.
pub fn split_statements(src: &str) -> Vec<&str> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut end = 0usize;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut comment = false;
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
                if let Some(s) = start {
                    if ends_with_continuation(&src[s..end]) {
                        end = i + 1;
                    } else {
                        push_trimmed(&mut out, &src[s..end]);
                        start = None;
                    }
                }
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if start.is_none() {
                start = Some(i);
            }
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            end = i;
            continue;
        }
        match b {
            b'\\' if i + 1 < bytes.len() && bytes[i + 1] == b'\n' => {
                // Line continuation: skip both bytes; pending text stays.
                i += 2;
            }
            b'\'' | b'"' => {
                if start.is_none() {
                    start = Some(i);
                }
                quote = Some(b);
                i += 1;
                end = i;
            }
            b'#' if start.is_none() || (i > 0 && bytes[i - 1].is_ascii_whitespace()) => {
                comment = true;
                i += 1;
            }
            b'{' | b'(' | b'[' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth += 1;
                i += 1;
                end = i;
            }
            b'}' | b')' | b']' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth -= 1;
                i += 1;
                end = i;
            }
            b';' if depth <= 0 => {
                if let Some(s) = start {
                    push_trimmed(&mut out, &src[s..end]);
                }
                start = None;
                i += 1;
            }
            b'\n' if depth <= 0 => {
                if let Some(s) = start {
                    if ends_with_continuation(&src[s..end]) {
                        end = i + 1;
                    } else {
                        push_trimmed(&mut out, &src[s..end]);
                        start = None;
                    }
                }
                i += 1;
            }
            _ => {
                if !b.is_ascii_whitespace() {
                    if start.is_none() {
                        start = Some(i);
                    }
                    end = i + 1;
                } else if start.is_some() {
                    end = i + 1;
                }
                i += 1;
            }
        }
    }
    if let Some(s) = start {
        push_trimmed(&mut out, &src[s..end]);
    }
    out
}

fn push_trimmed<'a>(out: &mut Vec<&'a str>, s: &'a str) {
    let t = s.trim();
    if !t.is_empty() {
        out.push(t);
    }
}

fn first_word(s: &str) -> &str {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    &s[..i]
}

fn looks_like_assignment(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    if i >= bytes.len() || !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_') {
        return false;
    }
    i += 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    // `NAME+=value` (bash append assignment) binds the operator directly to the
    // name; `x += 1` is never a shell assignment.
    if bytes.get(i) == Some(&b'+') && bytes.get(i + 1) == Some(&b'=') {
        return true;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i < bytes.len() && bytes[i] == b'=' && bytes.get(i + 1) != Some(&b'=')
}

/// First token is `ident(`, `ident[`, `ident.` (or `(`), i.e. an expression
/// rather than a command. `ls -la` deliberately does not match, and neither
/// does `echo (hi)`: the call bracket must touch the name.
pub(crate) fn looks_like_expression(s: &str) -> bool {
    let bytes = s.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    match first {
        b'[' => {
            // `[ -f x ]` / `[[ ... ]]` are commands; `[1, 2]` is a list.
            return !bytes
                .get(1)
                .is_none_or(|b| b.is_ascii_whitespace() || *b == b'[' || *b == b']');
        }
        b'(' | b'{' | b'"' | b'\'' | b'!' | b'-' => return true,
        b'0'..=b'9' => return true,
        _ => {}
    }
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let word = &s[..i];
    // `true`/`false`/`nil` in command position are commands (exit status),
    // not value expressions; wrap them in parentheses to echo the value.
    if word == "not" {
        return true;
    }
    matches!(bytes.get(i), Some(b'(' | b'[' | b'.'))
}

/// End of the first shell word starting at the beginning of `s` (respecting
/// quotes, escapes and `$(...)`), or `None` when it runs to the end without
/// being followed by whitespace/comment.
fn first_word_end(s: &str) -> usize {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && q != b'\'' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                i += 2;
                continue;
            }
            b'\'' | b'"' => quote = Some(b),
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                // Skip a command substitution as one unit.
                let mut j = i + 2;
                let mut depth = 1i32;
                let mut inner_quote: Option<u8> = None;
                while j < bytes.len() && depth > 0 {
                    let c = bytes[j];
                    if let Some(q) = inner_quote {
                        if c == b'\\' && q == b'"' {
                            j += 2;
                            continue;
                        }
                        if c == q {
                            inner_quote = None;
                        }
                    } else {
                        match c {
                            b'\\' => {
                                j += 2;
                                continue;
                            }
                            b'\'' | b'"' => inner_quote = Some(c),
                            b'(' => depth += 1,
                            b')' => depth -= 1,
                            _ => {}
                        }
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
            b'<' | b'>' if bytes.get(i + 1) == Some(&b'(') => {
                // Process substitution is part of the same shell word even
                // when it contains whitespace: `x=<(echo hi)`.
                match crate::lang::cmdline::find_matching_paren(s, i + 1) {
                    Some(close) => {
                        i = close + 1;
                        continue;
                    }
                    None => return bytes.len(),
                }
            }
            b' ' | b'\t' | b'\r' | b'\n' => return i,
            _ => {}
        }
        i += 1;
    }
    i
}

/// True for `NAME=value command ...`: an assignment prefix followed by a
/// command, which must be parsed as a command line rather than a variable
/// assignment.
fn is_env_prefix_command(s: &str) -> bool {
    if !looks_like_assignment(s) {
        return false;
    }
    // The first word must bind `=`/`+=` directly to the name (no `x = 1`).
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let bound = bytes.get(i) == Some(&b'=')
        || (bytes.get(i) == Some(&b'+') && bytes.get(i + 1) == Some(&b'='));
    if !bound {
        return false;
    }
    let end = first_word_end(s);
    let rest = s[end..].trim_start();
    !rest.is_empty() && !rest.starts_with('#')
}

/// How to classify a statement that does not start with a keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Top level: `ls -la` is a command, `ls(...)` is an expression.
    CommandFirst,
    /// Inside blocks, function bodies and closures: try a full expression
    /// first so `x * 2` and `{ |x| x + 1 }` work, then fall back to commands.
    ExprFirst,
}

/// Parse a whole source string into a program.
pub fn parse_program(src: &str) -> Result<Program, ParseError> {
    parse_program_mode_at(src, Mode::CommandFirst, 1)
}

/// Like `parse_program`, but the first line of `src` is `base_line` (used by
/// `eval` and command substitution so `$LINENO` matches the caller's file).
pub(crate) fn parse_program_at(src: &str, base_line: usize) -> Result<Program, ParseError> {
    parse_program_mode_at(src, Mode::CommandFirst, base_line)
}

/// Parse a whole source string into a program, classifying statements in
/// command-first mode (used for condition/body text of bash compound forms).
/// The first line of `src` is reported as `base_line` (for `$LINENO` inside
/// nested bodies).
pub(crate) fn parse_program_commands_at(
    src: &str,
    base_line: usize,
) -> Result<Program, ParseError> {
    parse_program_mode_at(src, Mode::CommandFirst, base_line)
}

fn parse_program_mode_at(src: &str, mode: Mode, base_line: usize) -> Result<Program, ParseError> {
    let st = scan(src);
    if st.quote.is_some() || st.trailing_backslash {
        return Err(ParseError {
            message: "unterminated input".into(),
            span: Span::new(src.len().saturating_sub(1), src.len()),
            incomplete: true,
        });
    }
    if st.depth() > 0 {
        return Err(ParseError {
            message: "unclosed block or bracket".into(),
            span: Span::new(src.len(), src.len()),
            incomplete: true,
        });
    }
    let statements: Vec<&str> = crate::lang::posix::split_statements(src)?;
    let mut stmts = Vec::new();
    let mut lines = Vec::new();
    let mut search_from = 0usize;
    for statement in statements {
        if statement.is_empty() {
            continue;
        }
        let line = match src[search_from..].find(statement) {
            Some(pos) => {
                let abs = search_from + pos;
                search_from = abs + statement.len();
                base_line + src[..abs].bytes().filter(|b| *b == b'\n').count()
            }
            None => base_line + src.bytes().filter(|b| *b == b'\n').count(),
        };
        let stmt = parse_statement_at(statement, mode, line)?;
        // bash anchors `$LINENO` for assignment values at the line where the
        // assignment statement ends (the value is expanded after the whole
        // statement was read), while commands use their start line.
        let recorded = if is_assignment_stmt(&stmt) {
            line + statement.bytes().filter(|b| *b == b'\n').count()
        } else {
            line
        };
        stmts.push(stmt);
        lines.push(recorded);
    }
    Ok(Program { stmts, lines })
}

/// True for statements that assign shell variable(s): `NAME=value` and array
/// assignments/declarations with literal values. Their `$LINENO` anchor is the
/// end line of the statement (see `parse_program_mode_at`).
fn is_assignment_stmt(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::ShellAssign { .. } | Stmt::ArrayAssign { .. } | Stmt::ArrayDecl { .. }
    )
}

/// Keywords that introduce statements of their own. Value literals such as
/// `true`, `false` and `nil` are expressions, not statement keywords.
const STATEMENT_KEYWORDS: &[&str] = &[
    "let", "fn", "if", "else", "for", "while", "return", "break", "continue",
];

/// True for bash-style `name() { ... }` (also `name () {`) function definitions.
fn looks_like_bash_function(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes
        .first()
        .is_none_or(|b| !(b.is_ascii_alphabetic() || *b == b'_'))
    {
        return false;
    }
    let mut i = 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-')) {
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b'(') {
        return false;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) != Some(&b')') {
        return false;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    bytes.get(i) == Some(&b'{')
}

/// Parse a bash-style function definition: `name() { list; }`,
/// `function name { list; }` or `function name() { list; }`.
fn parse_shell_function(source: &str, base_line: usize) -> Result<Stmt, ParseError> {
    let span = Span::new(0, source.len());
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let keyword_form = source.starts_with("function")
        && bytes
            .get("function".len())
            .is_none_or(|b| b.is_ascii_whitespace());
    if keyword_form {
        i = "function".len();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
    }
    let name_start = i;
    if bytes
        .get(i)
        .is_none_or(|b| !(b.is_ascii_alphabetic() || *b == b'_'))
    {
        return Err(ParseError {
            message: "expected a function name".into(),
            span: Span::new(i, source.len()),
            incomplete: false,
        });
    }
    i += 1;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-')) {
        i += 1;
    }
    let name = source[name_start..i].to_string();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if bytes.get(i) == Some(&b'(') {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i) != Some(&b')') {
            return Err(ParseError {
                message: "expected ')' after '(' in function definition (bash functions take no parameter list)".into(),
                span: Span::new(i, source.len()),
                incomplete: false,
            });
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
    } else if !keyword_form {
        return Err(ParseError {
            message: "expected '()' after function name".into(),
            span: Span::new(i, source.len()),
            incomplete: false,
        });
    }
    if bytes.get(i) != Some(&b'{') {
        return Err(ParseError {
            message: format!("expected '{{' to start the body of function '{name}'"),
            span: Span::new(i, source.len()),
            incomplete: i >= bytes.len(),
        });
    }
    let brace = i;
    let Some(close) = find_matching_brace(source, brace) else {
        return Err(ParseError {
            message: format!("unclosed function body for '{name}' (missing '}}')"),
            span: Span::new(brace, source.len()),
            incomplete: true,
        });
    };
    let inner = &source[brace + 1..close];
    let last = inner.trim_end_matches([' ', '\t', '\r']).as_bytes().last();
    if !matches!(last, Some(b';' | b'\n')) {
        return Err(ParseError {
            message: format!(
                "function body requires ';' or a newline before '}}' (e.g. `{name}() {{ cmd; }}`)"
            ),
            span: Span::new(brace, close + 1),
            incomplete: false,
        });
    }
    let body_line = base_line + source[..brace].bytes().filter(|b| *b == b'\n').count();
    let body = parse_program_commands_at(inner, body_line)?;
    if body.stmts.is_empty() {
        return Err(ParseError {
            message: format!("function '{name}' has an empty body"),
            span: Span::new(brace, close + 1),
            incomplete: false,
        });
    }
    let tail = source[close + 1..].trim();
    if !tail.is_empty() {
        return Err(ParseError {
            message: "unexpected text after function definition (redirections on function definitions are not supported; put them on the call or inside the body)".into(),
            span: Span::new(close + 1, source.len()),
            incomplete: false,
        });
    }
    Ok(Stmt::ShellFn {
        name,
        body: Rc::new(body),
        span,
    })
}

/// Parse an array assignment statement: `arr=(...)`, `arr+=(...)`,
/// `arr[i]=value`, `arr[i]+=value`, or `local/declare [-a|-A|-g] arr=(...)`.
/// Returns `None` when the statement is not an array form (so normal command
/// parsing or builtin `local`/`declare` handles it).
fn parse_array_statement(source: &str) -> Result<Option<Stmt>, ParseError> {
    let source = source.trim();
    let span = Span::new(0, source.len());
    let (decl_keyword, local) = if source.starts_with("local")
        && source
            .as_bytes()
            .get(5)
            .is_some_and(|b| b.is_ascii_whitespace())
    {
        (Some("local"), true)
    } else if source.starts_with("declare")
        && source
            .as_bytes()
            .get(7)
            .is_some_and(|b| b.is_ascii_whitespace())
    {
        (Some("declare"), false)
    } else if source.starts_with("typeset")
        && source
            .as_bytes()
            .get(7)
            .is_some_and(|b| b.is_ascii_whitespace())
    {
        (Some("typeset"), false)
    } else {
        (None, false)
    };
    if let Some(keyword) = decl_keyword {
        let mut rest = source[keyword.len()..].trim_start();
        let mut assoc = false;
        let mut global = false;
        let mut saw_array_flag = false;
        loop {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let tok = &rest[..end];
            if tok == "--" {
                rest = rest[end..].trim_start();
                break;
            }
            if tok.starts_with('-') && tok.len() > 1 && !tok.starts_with("--") {
                let mut valid = true;
                for ch in tok[1..].chars() {
                    match ch {
                        'a' => {
                            assoc = false;
                            saw_array_flag = true;
                        }
                        'A' => {
                            assoc = true;
                            saw_array_flag = true;
                        }
                        'g' => global = true,
                        _ => {
                            valid = false;
                            break;
                        }
                    }
                }
                if !valid {
                    return Ok(None);
                }
                rest = rest[end..].trim_start();
                continue;
            }
            break;
        }
        let _ = saw_array_flag;
        let Some((name, append, open, close)) = parse_array_literal_at(rest) else {
            return Ok(None);
        };
        let tail = rest[close + 1..].trim();
        if !tail.is_empty() {
            return Err(ParseError {
                message: "unexpected text after array declaration".into(),
                span: Span::new(keyword.len(), source.len()),
                incomplete: false,
            });
        }
        let inner = &rest[open + 1..close];
        let words = if inner.trim().is_empty() {
            Vec::new()
        } else {
            cmdline::parse_words(inner)?
        };
        return Ok(Some(Stmt::ArrayDecl {
            name,
            assoc,
            local,
            global,
            append,
            words,
            span,
        }));
    }

    let bytes = source.as_bytes();
    if bytes
        .first()
        .is_none_or(|b| !(b.is_ascii_alphabetic() || *b == b'_'))
    {
        return Ok(None);
    }
    let mut i = 1usize;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let name = source[..i].to_string();
    let mut index: Option<String> = None;
    if bytes.get(i) == Some(&b'[') {
        let open = i;
        let mut j = i + 1;
        let mut depth = 1i32;
        let mut quote: Option<u8> = None;
        while j < bytes.len() && depth > 0 {
            let b = bytes[j];
            if let Some(q) = quote {
                if b == b'\\' && q != b'\'' {
                    j += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            } else {
                match b {
                    b'\'' | b'"' => quote = Some(b),
                    b'[' => depth += 1,
                    b']' => depth -= 1,
                    _ => {}
                }
            }
            j += 1;
        }
        if depth != 0 {
            return Err(ParseError {
                message: "unclosed '[' in array subscript".into(),
                span: Span::new(open, source.len()),
                incomplete: true,
            });
        }
        index = Some(source[open + 1..j - 1].to_string());
        i = j;
    }
    let append = if source[i..].starts_with("+=") {
        i += 2;
        true
    } else if bytes.get(i) == Some(&b'=') {
        i += 1;
        false
    } else {
        return Ok(None);
    };
    let rhs_start = i;
    if index.is_none() {
        if bytes.get(i) != Some(&b'(') {
            return Ok(None);
        }
        let Some(close) = cmdline::find_matching_paren(source, i) else {
            return Err(ParseError {
                message: "unclosed '(' in array assignment".into(),
                span: Span::new(i, source.len()),
                incomplete: true,
            });
        };
        let tail = source[close + 1..].trim();
        if !tail.is_empty() {
            return Err(ParseError {
                message: "unexpected text after array assignment".into(),
                span: Span::new(close + 1, source.len()),
                incomplete: false,
            });
        }
        let inner = &source[i + 1..close];
        let words = if inner.trim().is_empty() {
            Vec::new()
        } else {
            cmdline::parse_words(inner)?
        };
        return Ok(Some(Stmt::ArrayAssign {
            name,
            index: None,
            append,
            words,
            value: None,
            span,
        }));
    }
    // `m[k]=` / `a[0]=` assigns the empty string (bash allows it).
    let value = source[rhs_start..].trim();
    Ok(Some(Stmt::ArrayAssign {
        name,
        index,
        append,
        words: Vec::new(),
        value: Some(value.to_string()),
        span,
    }))
}

/// Parse `name=(...)` / `name+=(...)` starting at `s`; returns
/// `(name, append, open_paren_index, close_paren_index)`.
fn parse_array_literal_at(s: &str) -> Option<(String, bool, usize, usize)> {
    let bytes = s.as_bytes();
    if bytes
        .first()
        .is_none_or(|b| !(b.is_ascii_alphabetic() || *b == b'_'))
    {
        return None;
    }
    let mut i = 1usize;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    let name = s[..i].to_string();
    let append = if s[i..].starts_with("+=") {
        i += 2;
        true
    } else if bytes.get(i) == Some(&b'=') {
        i += 1;
        false
    } else {
        return None;
    };
    if bytes.get(i) != Some(&b'(') {
        return None;
    }
    let close = cmdline::find_matching_paren(s, i)?;
    Some((name, append, i, close))
}

/// True when `inner` names an executable found on PATH.
fn executable_in_path(name: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| {
        let candidate = dir.join(name);
        std::fs::metadata(candidate)
            .is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
    })
}

/// True when a parenthesized statement should run as a bash-style subshell
/// rather than an rsh expression grouping. `(x)` and `(1 + 2)` stay
/// expressions, while groups whose command word is a builtin, keyword-like
/// command or PATH executable (e.g. `(cd /tmp && pwd)`, `(true)`, `(ls)`,
/// `(if ...; fi)`) are subshells. An rsh call/index/field like `(ls("/"))`
/// is still an expression because the word is followed directly by `(`,
/// `[` or `.`.
fn paren_command_group(source: &str) -> bool {
    let t = source.trim();
    if !t.starts_with('(') || !t.ends_with(')') {
        return false;
    }
    let inner = t[1..t.len() - 1].trim();
    if inner.is_empty() {
        return false;
    }
    if inner.starts_with("! ") || inner.starts_with("!\t") {
        return true;
    }
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    if bytes
        .first()
        .is_none_or(|b| !(b.is_ascii_alphabetic() || *b == b'_'))
    {
        return false;
    }
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    // A directly attached `(`, `[` or `.` makes this an rsh expression
    // (call/index/field) such as `(ls("/"))` or `(x.y)`.
    if matches!(bytes.get(i), Some(b'(' | b'[' | b'.')) {
        return false;
    }
    let word = &inner[..i];
    if crate::lang::builtins::is_command_builtin(word) {
        return true;
    }
    if matches!(word, "true" | "false") {
        // Bare `(true)`/`(false)` are subshells (bash status semantics), while
        // `(false || true)` stays an rsh boolean expression.
        return inner.trim() == word;
    }
    if matches!(
        word,
        "return" | "local" | "if" | "for" | "while" | "until" | "case"
    ) {
        return true;
    }
    executable_in_path(word)
}

/// If `source` is exactly `(identifier)`, return the identifier. Used to
/// disambiguate `(f)` between a subshell calling shell function `f` and the
/// rsh variable-display expression `(x)`; the evaluator decides at runtime.
fn paren_word_identifier(source: &str) -> Option<String> {
    let t = source.trim();
    if !t.starts_with('(') || !t.ends_with(')') {
        return None;
    }
    let inner = t[1..t.len() - 1].trim();
    let bytes = inner.as_bytes();
    if bytes.is_empty()
        || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        || !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some(inner.to_string())
}

/// True when `source` starts with a parenthesized command group (possibly
/// followed by redirections or pipeline operators), e.g. `(cat) < in`.
fn starts_with_command_group(source: &str) -> bool {
    let t = source.trim_start();
    if !t.starts_with('(') {
        return false;
    }
    let Some(close) = crate::lang::cmdline::find_matching_paren(t, 0) else {
        return false;
    };
    paren_command_group(&t[..=close])
}

/// True for `! cmd` (bang followed by whitespace). `!expr` without a space
/// stays an rsh logical-not expression.
fn starts_with_bang_pipeline(source: &str) -> bool {
    let bytes = source.as_bytes();
    bytes.first() == Some(&b'!') && bytes.get(1).is_some_and(|b| b.is_ascii_whitespace())
}

/// True when a top-level single `|` pipeline operator appears outside quotes
/// and brackets (logical `||` is an expression operator, not a pipe).
fn has_top_level_pipe(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut depth = 0i32;
    let mut comment = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => i += 2,
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                comment = true;
                i += 1;
            }
            b'(' => {
                if let Some(close) = crate::lang::cmdline::find_matching_paren(s, i) {
                    i = close + 1;
                } else {
                    i += 1;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                if let Some(end) = crate::lang::cmdline::skip_dollar_paren(bytes, i) {
                    i = end;
                } else {
                    i += 1;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                if let Some(end) = crate::lang::cmdline::skip_braced_param(bytes, i) {
                    i = end;
                } else {
                    i += 1;
                }
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            b'|' if depth <= 0 => {
                if bytes.get(i + 1) != Some(&b'|') && (i == 0 || bytes[i - 1] != b'|') {
                    return true;
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    false
}

/// True when a top-level `|`, `&` pipeline/logical/background operator appears
/// outside quotes and brackets. `ls("/etc") | where ...` starts like an
/// expression but is a command pipeline.
fn has_top_level_command_operator(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut depth = 0i32;
    let mut comment = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\\' => i += 2,
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                comment = true;
                i += 1;
            }
            b'(' => {
                if let Some(close) = crate::lang::cmdline::find_matching_paren(s, i) {
                    i = close + 1;
                } else {
                    i += 1;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                if let Some(end) = crate::lang::cmdline::skip_dollar_paren(bytes, i) {
                    i = end;
                } else {
                    i += 1;
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                if let Some(end) = crate::lang::cmdline::skip_braced_param(bytes, i) {
                    i = end;
                } else {
                    i += 1;
                }
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth -= 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            b'|' | b'&' if depth <= 0 => return true,
            _ => i += 1,
        }
    }
    false
}

/// True when a statement looks like `command -flag ...` rather than a
/// subtraction. Used only in expression-first blocks, where `ls -la` would
/// otherwise parse as `ls - la`.
fn has_flag_argument(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if i == 0 || i >= bytes.len() || !bytes[i].is_ascii_whitespace() {
        return false;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    // `-x`, `--long`, `-n5` are flags; a standalone `-` or `- 1` is an operator.
    bytes.get(i) == Some(&b'-') && bytes.get(i + 1).is_some_and(|b| !b.is_ascii_whitespace())
}

/// Parse a single expression (used by interpolation and tests).
pub fn parse_expression(src: &str) -> Result<Expr, ParseError> {
    let mut parser = Parser::new(src)?;
    let expr = parser.parse_expr(0)?;
    parser.expect_end()?;
    Ok(expr)
}

struct Parser<'a> {
    src: &'a str,
    toks: Vec<Token>,
    i: usize,
    /// Line number of the first line of `src` (for `$LINENO` in blocks).
    base_line: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Result<Self, ParseError> {
        Parser::with_base(src, 1)
    }

    fn with_base(src: &'a str, base_line: usize) -> Result<Self, ParseError> {
        let src = src.trim();
        Ok(Self {
            src,
            toks: tokenize(src)?,
            i: 0,
            base_line,
        })
    }

    /// Line number of `offset` inside `self.src` (1-based).
    fn line_at(&self, offset: usize) -> usize {
        self.base_line
            + self.src[..offset.min(self.src.len())]
                .bytes()
                .filter(|b| *b == b'\n')
                .count()
    }

    fn peek(&self) -> &Token {
        &self.toks[self.i.min(self.toks.len() - 1)]
    }

    fn peek_n(&self, n: usize) -> &Token {
        &self.toks[(self.i + n).min(self.toks.len() - 1)]
    }

    fn next(&mut self) -> Token {
        let t = self.peek().clone();
        if self.i < self.toks.len() - 1 {
            self.i += 1;
        }
        t
    }

    fn at_end(&self) -> bool {
        self.peek().kind == TokenKind::Eof
    }

    fn error<T>(&self, msg: impl Into<String>) -> Result<T, ParseError> {
        let t = self.peek();
        Err(ParseError {
            message: msg.into(),
            span: t.span,
            incomplete: t.kind == TokenKind::Eof,
        })
    }

    fn expect_punct(&mut self, p: &str) -> Result<Token, ParseError> {
        if self.peek().is_punct(p) {
            Ok(self.next())
        } else {
            let got = self.peek().text.clone();
            self.error(format!("expected '{p}', got '{got}'"))
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<String, ParseError> {
        if self.peek().kind == TokenKind::Ident {
            Ok(self.next().text)
        } else {
            let got = self.peek().text.clone();
            self.error(format!("expected {what}, got '{got}'"))
        }
    }

    fn skip_newlines(&mut self) {
        while self.peek().kind == TokenKind::Newline {
            self.i += 1;
        }
    }

    fn expect_end(&mut self) -> Result<(), ParseError> {
        self.skip_newlines();
        if self.at_end() {
            Ok(())
        } else {
            let t = self.peek();
            self.error(format!("unexpected token '{}'", t.text))
        }
    }

    fn parse_statement(&mut self) -> Result<Stmt, ParseError> {
        self.skip_newlines();
        let t = self.peek().clone();
        if t.kind == TokenKind::Eof {
            return Ok(Stmt::Expr(Expr::new(ExprKind::Nil, t.span)));
        }
        let span = t.span;
        if t.kind == TokenKind::Ident {
            match t.text.as_str() {
                "let" => {
                    self.next();
                    let name = self.expect_ident("variable name")?;
                    if !self.peek().is_op("=") {
                        return self.error("expected '=' after variable name");
                    }
                    self.next();
                    let expr = self.parse_expr(0)?;
                    return Ok(Stmt::Let { name, expr, span });
                }
                "fn" => {
                    self.next();
                    let name = self.expect_ident("function name")?;
                    self.expect_punct("(")?;
                    let mut params = Vec::new();
                    self.skip_newlines();
                    if !self.peek().is_punct(")") {
                        loop {
                            self.skip_newlines();
                            params.push(self.expect_ident("parameter name")?);
                            self.skip_newlines();
                            if self.peek().is_punct(",") {
                                self.next();
                                continue;
                            }
                            break;
                        }
                    }
                    self.expect_punct(")")?;
                    let body = self.parse_brace_block()?;
                    return Ok(Stmt::Fn {
                        name,
                        params,
                        body,
                        span,
                    });
                }
                "if" => {
                    self.next();
                    return self.parse_if(span);
                }
                "for" => {
                    self.next();
                    let var = self.expect_ident("loop variable")?;
                    if !self.peek().is_ident("in") {
                        return self.error("expected 'in' after loop variable");
                    }
                    self.next();
                    let iter = self.parse_expr(0)?;
                    let body = self.parse_brace_block()?;
                    return Ok(Stmt::For {
                        var,
                        iter,
                        body: (*body).clone(),
                        span,
                    });
                }
                "while" => {
                    self.next();
                    let cond = self.parse_expr(0)?;
                    let body = self.parse_brace_block()?;
                    return Ok(Stmt::While {
                        cond,
                        body: (*body).clone(),
                        span,
                    });
                }
                "return" => {
                    self.next();
                    if self.at_end() || self.peek().kind == TokenKind::Newline {
                        return Ok(Stmt::Return(None));
                    }
                    let expr = self.parse_expr(0)?;
                    return Ok(Stmt::Return(Some(expr)));
                }
                "break" => {
                    self.next();
                    return Ok(Stmt::Break);
                }
                "continue" => {
                    self.next();
                    return Ok(Stmt::Continue);
                }
                "else" => return self.error("'else' without a matching 'if'"),
                _ => {}
            }
        }
        // bare assignment: ident = expr
        if t.kind == TokenKind::Ident && self.peek_n(1).is_op("=") {
            let name = self.next().text;
            self.next();
            let expr = self.parse_expr(0)?;
            return Ok(Stmt::Assign { name, expr, span });
        }
        let expr = self.parse_expr(0)?;
        Ok(Stmt::Expr(expr))
    }

    fn parse_if(&mut self, span: Span) -> Result<Stmt, ParseError> {
        let mut branches = Vec::new();
        let cond = self.parse_expr(0)?;
        let body = self.parse_brace_block()?;
        branches.push((cond, (*body).clone()));
        let mut else_body = None;
        loop {
            let save = self.i;
            self.skip_newlines();
            if self.peek().kind == TokenKind::Ident && self.peek().text == "else" {
                self.next();
                self.skip_newlines();
                if self.peek().kind == TokenKind::Ident && self.peek().text == "if" {
                    self.next();
                    let cond = self.parse_expr(0)?;
                    let body = self.parse_brace_block()?;
                    branches.push((cond, (*body).clone()));
                    continue;
                }
                let body = self.parse_brace_block()?;
                else_body = Some((*body).clone());
                break;
            }
            self.i = save;
            break;
        }
        Ok(Stmt::If {
            branches,
            else_body,
            span,
        })
    }

    /// Parse a `{ ... }` block starting at the current `{` token. The body
    /// is parsed as a full program from the raw source slice, so commands are
    /// allowed inside control flow. Leaves the cursor after the closing brace.
    /// Expressions are tried first inside blocks, so `x * 2` is arithmetic.
    fn parse_brace_block(&mut self) -> Result<Rc<Program>, ParseError> {
        self.skip_newlines();
        let t = self.peek().clone();
        if !t.is_punct("{") {
            let got = t.text.clone();
            return self.error(format!("expected '{{' to start a block, got '{got}'"));
        }
        let open = t.span.start;
        let Some(close) = find_matching_brace(self.src, open) else {
            return Err(ParseError {
                message: "unclosed block".into(),
                span: Span::new(open, self.src.len()),
                incomplete: true,
            });
        };
        let inner = &self.src[open + 1..close];
        let program = parse_program_mode_at(inner, Mode::ExprFirst, self.line_at(open + 1))?;
        while !self.at_end() && self.peek().span.start <= close {
            self.i += 1;
        }
        Ok(Rc::new(program))
    }

    fn parse_expr(&mut self, min_prec: u8) -> Result<Expr, ParseError> {
        let mut left = self.parse_unary()?;
        loop {
            let t = self.peek().clone();
            let sym = if t.kind == TokenKind::Op || t.kind == TokenKind::Ident {
                t.text.as_str()
            } else {
                ""
            };
            let Some(op) = BinOp::from_symbol(sym) else {
                break;
            };
            let prec = op.precedence();
            if prec < min_prec {
                break;
            }
            self.next();
            let next_min = if op.is_right_assoc() { prec } else { prec + 1 };
            let right = self.parse_expr(next_min)?;
            let start = left.span.start;
            let end = right.span.end;
            left = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(left),
                    right: Box::new(right),
                },
                Span::new(start, end),
            );
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        let t = self.peek().clone();
        let op = if t.is_op("-") {
            Some(UnOp::Neg)
        } else if t.is_op("!") || t.is_ident("not") {
            Some(UnOp::Not)
        } else {
            None
        };
        if let Some(op) = op {
            self.next();
            let expr = self.parse_unary()?;
            let span = Span::new(t.span.start, expr.span.end);
            return Ok(Expr::new(
                ExprKind::Unary {
                    op,
                    expr: Box::new(expr),
                },
                span,
            ));
        }
        let primary = self.parse_primary()?;
        self.parse_postfix(primary)
    }

    fn parse_postfix(&mut self, mut expr: Expr) -> Result<Expr, ParseError> {
        loop {
            if self.peek().is_punct("(") {
                self.next();
                let mut args = Vec::new();
                self.skip_newlines();
                if !self.peek().is_punct(")") {
                    loop {
                        self.skip_newlines();
                        args.push(self.parse_expr(0)?);
                        self.skip_newlines();
                        if self.peek().is_punct(",") {
                            self.next();
                            continue;
                        }
                        break;
                    }
                }
                let close = self.expect_punct(")")?;
                let span = Span::new(expr.span.start, close.span.end);
                expr = Expr::new(
                    ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    },
                    span,
                );
            } else if self.peek().is_punct("[") {
                self.next();
                let index = self.parse_expr(0)?;
                let close = self.expect_punct("]")?;
                let span = Span::new(expr.span.start, close.span.end);
                expr = Expr::new(
                    ExprKind::Index {
                        target: Box::new(expr),
                        index: Box::new(index),
                    },
                    span,
                );
            } else if self.peek().is_punct(".") {
                self.next();
                let field = self.expect_ident("field name")?;
                let end = self.toks[self.i.saturating_sub(1)].span.end;
                let span = Span::new(expr.span.start, end);
                expr = Expr::new(
                    ExprKind::Field {
                        target: Box::new(expr),
                        field,
                    },
                    span,
                );
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let t = self.next();
        let span = t.span;
        match t.kind {
            TokenKind::Number => {
                if t.text.contains('.') {
                    let v: f64 = t.text.parse().map_err(|_| self.lex_number_error(&t))?;
                    Ok(Expr::new(ExprKind::Float(v), span))
                } else {
                    let v: i64 = t.text.parse().map_err(|_| self.lex_number_error(&t))?;
                    Ok(Expr::new(ExprKind::Int(v), span))
                }
            }
            TokenKind::Str => Ok(Expr::new(ExprKind::Str(t.text), span)),
            TokenKind::Var => Ok(Expr::new(ExprKind::Var(t.text[1..].to_string()), span)),
            TokenKind::Ident => match t.text.as_str() {
                "true" => Ok(Expr::new(ExprKind::Bool(true), span)),
                "false" => Ok(Expr::new(ExprKind::Bool(false), span)),
                "nil" => Ok(Expr::new(ExprKind::Nil, span)),
                _ => Ok(Expr::new(ExprKind::Var(t.text), span)),
            },
            TokenKind::Punct if t.text == "(" => {
                let expr = self.parse_expr(0)?;
                let close = self.expect_punct(")")?;
                Ok(Expr::new(expr.kind, Span::new(span.start, close.span.end)))
            }
            TokenKind::Punct if t.text == "[" => {
                let mut items = Vec::new();
                self.skip_newlines();
                if !self.peek().is_punct("]") {
                    loop {
                        self.skip_newlines();
                        items.push(self.parse_expr(0)?);
                        self.skip_newlines();
                        if self.peek().is_punct(",") {
                            self.next();
                            continue;
                        }
                        break;
                    }
                }
                let close = self.expect_punct("]")?;
                Ok(Expr::new(
                    ExprKind::List(items),
                    Span::new(span.start, close.span.end),
                ))
            }
            TokenKind::Punct if t.text == "{" => {
                if self.peek().is_op("|") {
                    self.parse_closure(span)
                } else {
                    self.parse_map(span)
                }
            }
            TokenKind::Eof => self.error("unexpected end of input"),
            _ => self.error(format!("unexpected token '{}'", t.text)),
        }
    }

    fn lex_number_error(&self, t: &Token) -> ParseError {
        ParseError {
            message: format!("invalid number '{}'", t.text),
            span: t.span,
            incomplete: false,
        }
    }

    fn parse_closure(&mut self, open_span: Span) -> Result<Expr, ParseError> {
        let open = open_span.start;
        let Some(close) = find_matching_brace(self.src, open) else {
            return Err(ParseError {
                message: "unclosed closure".into(),
                span: Span::new(open, self.src.len()),
                incomplete: true,
            });
        };
        if !self.peek().is_op("|") {
            return self.error("expected '|' to start closure parameters");
        }
        self.next();
        let mut params = Vec::new();
        loop {
            self.skip_newlines();
            if self.peek().is_op("|") {
                break;
            }
            params.push(self.expect_ident("closure parameter")?);
            self.skip_newlines();
            if self.peek().is_punct(",") {
                self.next();
                continue;
            }
        }
        if !self.peek().is_op("|") {
            return self.error("expected '|' to close closure parameters");
        }
        let header_close = self.next();
        if header_close.span.end > close {
            return Err(ParseError {
                message: "malformed closure header".into(),
                span: open_span,
                incomplete: false,
            });
        }
        let body_src = &self.src[header_close.span.end..close];
        let body = parse_program_mode_at(
            body_src,
            Mode::ExprFirst,
            self.line_at(header_close.span.end),
        )?;
        while !self.at_end() && self.peek().span.start <= close {
            self.i += 1;
        }
        let end = close + 1;
        Ok(Expr::new(
            ExprKind::Closure {
                params,
                body: Rc::new(body),
            },
            Span::new(open, end),
        ))
    }

    fn parse_map(&mut self, open_span: Span) -> Result<Expr, ParseError> {
        let mut pairs = Vec::new();
        self.skip_newlines();
        while !self.peek().is_punct("}") {
            if self.at_end() {
                return Err(ParseError {
                    message: "unclosed map literal".into(),
                    span: Span::new(open_span.start, self.src.len()),
                    incomplete: true,
                });
            }
            let key_tok = self.next();
            let key = match key_tok.kind {
                TokenKind::Ident => key_tok.text.clone(),
                TokenKind::Str => decode_plain_string(&key_tok.text),
                _ => {
                    return Err(ParseError {
                        message: "map keys must be identifiers or strings".into(),
                        span: key_tok.span,
                        incomplete: false,
                    });
                }
            };
            self.expect_punct(":")?;
            let value = self.parse_expr(0)?;
            pairs.push((key, value));
            self.skip_newlines();
            if self.peek().is_punct(",") {
                self.next();
                self.skip_newlines();
                continue;
            }
            break;
        }
        let close = self.expect_punct("}")?;
        Ok(Expr::new(
            ExprKind::Map(pairs),
            Span::new(open_span.start, close.span.end),
        ))
    }
}

/// Strip quotes from a simple map-key string without evaluation.
fn decode_plain_string(raw: &str) -> String {
    if raw.len() >= 2 {
        let inner = &raw[1..raw.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else {
                out.push(c);
            }
        }
        out
    } else {
        raw.to_string()
    }
}

/// Parse one statement string at top level.
pub fn parse_statement(src: &str) -> Result<Stmt, ParseError> {
    parse_statement_at(src, Mode::CommandFirst, 1)
}

fn parse_statement_at(src: &str, mode: Mode, base_line: usize) -> Result<Stmt, ParseError> {
    let source = src.trim();
    if source.is_empty() {
        return Ok(Stmt::Expr(Expr::new(ExprKind::Nil, Span::default())));
    }
    let word = first_word(source);
    if matches!(word, "select") {
        return Err(ParseError {
            message: format!(
                "'{word}' is not supported by rsh; use if/elif or run it via bash -c '...'"
            ),
            span: Span::new(0, source.len()),
            incomplete: false,
        });
    }
    if matches!(
        word,
        "then" | "do" | "done" | "fi" | "elif" | "else" | "esac"
    ) {
        return Err(ParseError {
            message: format!(
                "unexpected '{word}': close bash blocks with `if ...; then ...; fi` / `for ...; do ...; done`, or use rsh blocks `if cond {{ ... }}`"
            ),
            span: Span::new(0, source.len()),
            incomplete: false,
        });
    }
    if crate::lang::posix::is_brace_group_statement(source) {
        return cmdline::parse_command_line_at(source, base_line).map(Stmt::Command);
    }
    if crate::lang::posix::is_compound_statement(source) {
        let end = crate::lang::posix::find_compound_end(source, 0)?;
        match crate::lang::posix::parse_compound_at(source, base_line) {
            Ok(stmt) => return Ok(stmt),
            Err(e) => {
                let tail = end.map(|e| &source[e..]).unwrap_or("");
                if tail.contains(['|', '&']) {
                    return cmdline::parse_command_line_at(source, base_line).map(Stmt::Command);
                }
                return Err(e);
            }
        }
    }
    if word == "function" || looks_like_bash_function(source) {
        return parse_shell_function(source, base_line);
    }
    if let Some(stmt) = parse_array_statement(source)? {
        return Ok(stmt);
    }
    if STATEMENT_KEYWORDS.contains(&word) && !looks_like_assignment(source) {
        if word == "return" {
            // Keep rsh `return expr` working, but fall back to the shell
            // command form for `return $?`, `return "$x"`, etc.
            let parsed = Parser::with_base(source, base_line).and_then(|mut parser| {
                let stmt = parser.parse_statement()?;
                parser.expect_end()?;
                Ok(stmt)
            });
            match parsed {
                Ok(stmt) => return Ok(stmt),
                Err(e) if !e.incomplete => {
                    return cmdline::parse_command_line_at(source, base_line).map(Stmt::Command);
                }
                Err(e) => return Err(e),
            }
        }
        let mut parser = Parser::with_base(source, base_line)?;
        let stmt = parser.parse_statement()?;
        parser.expect_end()?;
        return Ok(stmt);
    }
    /// True for `NAME=value` / `NAME+=value` with no whitespace before the
    /// operator (bash-style assignment). Returns `(name, append, raw_value)`.
    fn split_shell_assignment(s: &str) -> Option<(&str, bool, &str)> {
        let bytes = s.as_bytes();
        if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
            return None;
        }
        let mut i = 1;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
            i += 1;
        }
        if bytes.get(i) == Some(&b'+') && bytes.get(i + 1) == Some(&b'=') {
            Some((&s[..i], true, &s[i + 2..]))
        } else if bytes.get(i) == Some(&b'=') {
            Some((&s[..i], false, &s[i + 1..]))
        } else {
            None
        }
    }

    if let Some((name, append, value)) = split_shell_assignment(source) {
        if !is_env_prefix_command(source) {
            let value_offset = source.len() - value.len();
            return Ok(Stmt::ShellAssign {
                name: name.to_string(),
                append,
                word: Word::new(value, Span::new(value_offset, source.len())),
                span: Span::new(0, source.len()),
            });
        }
    }
    if looks_like_assignment(source) && !is_env_prefix_command(source) {
        let mut parser = Parser::with_base(source, base_line)?;
        let stmt = parser.parse_statement()?;
        parser.expect_end()?;
        return Ok(stmt);
    }
    if mode == Mode::ExprFirst && !has_flag_argument(source) {
        // A bare builtin name in a block is still a command (`pwd`, `env`).
        let bare_builtin =
            first_word(source) == source && crate::lang::builtins::is_command_builtin(source);
        if !bare_builtin {
            if let Ok(mut parser) = Parser::with_base(source, base_line) {
                match parser.parse_expr(0).and_then(|e| {
                    parser.expect_end()?;
                    Ok(e)
                }) {
                    Ok(expr) => return Ok(Stmt::Expr(expr)),
                    Err(e) if e.incomplete => return Err(e),
                    Err(_) => {}
                }
            }
        }
    } else if mode == Mode::CommandFirst
        && looks_like_expression(source)
        && !starts_with_bang_pipeline(source)
    {
        // A statement starting with a digit, quote, `!expr` or `-` is an
        // expression even when it contains `&&`/`||`; a statement starting
        // with `name(` + a top-level pipe (`ls(...) | where`) is a pipeline.
        // `!` followed by whitespace is bash pipeline negation (`! cmd`),
        // which must go through the command-line parser instead.
        let unambiguous_expr = matches!(
            source.as_bytes().first(),
            Some(b'0'..=b'9' | b'"' | b'\'' | b'!' | b'-')
        ) && !has_top_level_pipe(source);
        if (unambiguous_expr || !has_top_level_command_operator(source))
            && !paren_command_group(source)
            && !starts_with_command_group(source)
        {
            if let Some(name) = paren_word_identifier(source) {
                return Ok(Stmt::ParenWord {
                    name,
                    span: Span::new(0, source.len()),
                });
            }
            let parsed = Parser::with_base(source, base_line).and_then(|mut parser| {
                let expr = parser.parse_expr(0)?;
                parser.expect_end()?;
                Ok(Stmt::Expr(expr))
            });
            match parsed {
                Ok(stmt) => return Ok(stmt),
                // A statement that merely *starts* like an expression can be a
                // plain command: `'/bin/echo' run hello`, `"cmd" arg`,
                // `-x`-prefixed words. The expression parse above is only
                // authoritative when it succeeds; otherwise fall through to the
                // command-line parser (same fallback `parse_stage` already does
                // via `stage_is_expression`).
                Err(e) if source.starts_with('(') && !e.incomplete => {}
                Err(e) if source.starts_with('{') && !e.incomplete => {
                    if crate::lang::parser::find_matching_brace(source, 0).is_some() {
                        return Err(ParseError {
                            message: "brace group requires ';' or a newline before '}' (maps/ closures use `{ key: value }` / `{ |x| ... }`)".into(),
                            span: Span::new(0, source.len()),
                            incomplete: false,
                        });
                    }
                    // Not a map/closure or brace group: let the command parser
                    // report the syntax problem.
                }
                // Quoted command word, `-`-prefixed word, or any other
                // expression-shaped statement that is not a valid expression:
                // let the command-line parser decide, and only surface the
                // expression error if that also fails (so both parse
                // failures report as before).
                Err(expr_err) => {
                    if let Ok(line) = cmdline::parse_command_line_at(source, base_line) {
                        return Ok(Stmt::Command(line));
                    }
                    return Err(expr_err);
                }
            }
        }
    }
    // Command line: let the command parser decide.
    match cmdline::parse_command_line_at(source, base_line) {
        Ok(line) => Ok(Stmt::Command(line)),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exprs(src: &str) -> Vec<Expr> {
        parse_program(src)
            .unwrap()
            .stmts
            .into_iter()
            .map(|s| match s {
                Stmt::Expr(e) => e,
                other => panic!("expected expr, got {other:?}"),
            })
            .collect()
    }

    #[test]
    fn splits_statements_and_quotes() {
        assert_eq!(
            split_statements("print(1); print(2)"),
            ["print(1)", "print(2)"]
        );
        assert_eq!(split_statements("echo \"a;b\""), ["echo \"a;b\""]);
        assert_eq!(
            split_statements("fn f() {\n print(1)\n print(2)\n}\nprint(3)"),
            ["fn f() {\n print(1)\n print(2)\n}", "print(3)"]
        );
        assert_eq!(
            split_statements("ls |\n where { |x| x == 1 }"),
            ["ls |\n where { |x| x == 1 }"]
        );
        assert_eq!(
            split_statements("print(\"a # b\") # c"),
            ["print(\"a # b\")"]
        );
        assert_eq!(
            split_statements("echo hi # comment\nprint(1)"),
            ["echo hi", "print(1)"]
        );
    }

    #[test]
    fn assignment_vs_command() {
        let stmts = parse_program("x = 1\nls -la\necho hi").unwrap().stmts;
        assert!(matches!(stmts[0], Stmt::Assign { .. }));
        assert!(matches!(stmts[1], Stmt::Command(_)));
        assert!(matches!(stmts[2], Stmt::Command(_)));
    }

    #[test]
    fn expression_precedence() {
        let p = parse_program("1 + 2 * 3 ** 2").unwrap();
        let Stmt::Expr(e) = &p.stmts[0] else { panic!() };
        let ExprKind::Binary { op, right, .. } = &e.kind else {
            panic!()
        };
        assert_eq!(*op, BinOp::Add);
        let ExprKind::Binary { op, right, .. } = &right.kind else {
            panic!()
        };
        assert_eq!(*op, BinOp::Mul);
        let ExprKind::Binary { op, .. } = &right.kind else {
            panic!()
        };
        assert_eq!(*op, BinOp::Pow);
    }

    #[test]
    fn right_assoc_power_and_unary() {
        let e = &exprs("2 ** 3 ** 2")[0];
        let ExprKind::Binary { op, right, .. } = &e.kind else {
            panic!()
        };
        assert_eq!(*op, BinOp::Pow);
        assert!(matches!(
            right.kind,
            ExprKind::Binary { op: BinOp::Pow, .. }
        ));
        let e = &exprs("-x[0]")[0];
        assert!(matches!(e.kind, ExprKind::Unary { op: UnOp::Neg, .. }));
    }

    #[test]
    fn postfix_calls_index_field() {
        let e = &exprs("foo(1, [2], m.key)[0].name")[0];
        let ExprKind::Field { field, target } = &e.kind else {
            panic!()
        };
        assert_eq!(field, "name");
        assert!(matches!(target.kind, ExprKind::Index { .. }));
    }

    #[test]
    fn parses_keyword_statements() {
        let p = parse_program(
            r#"
            let x = 1 + 2
            fn hi(name) { print("hi {name}") }
            if x > 1 { print("big") } else if x == 1 { print("one") } else { print("small") }
            for i in range(0, 2) { print(i) }
            while x > 0 { x = x - 1 }
            return x
            "#,
        )
        .unwrap();
        assert_eq!(p.stmts.len(), 6);
        assert!(matches!(p.stmts[0], Stmt::Let { .. }));
        match &p.stmts[1] {
            Stmt::Fn {
                name, params, body, ..
            } => {
                assert_eq!(name, "hi");
                assert_eq!(params.as_slice(), ["name"]);
                assert_eq!(body.stmts.len(), 1);
            }
            other => panic!("unexpected {other:?}"),
        }
        match &p.stmts[2] {
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                assert_eq!(branches.len(), 2);
                assert!(else_body.is_some());
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(matches!(p.stmts[3], Stmt::For { .. }));
        assert!(matches!(p.stmts[4], Stmt::While { .. }));
        assert!(matches!(p.stmts[5], Stmt::Return(Some(_))));
    }

    #[test]
    fn commands_inside_blocks() {
        let p = parse_program("for i in [1, 2] { echo hi; print(i) }").unwrap();
        let Stmt::For { body, .. } = &p.stmts[0] else {
            panic!()
        };
        assert_eq!(body.stmts.len(), 2);
        assert!(matches!(body.stmts[0], Stmt::Command(_)));
        assert!(matches!(body.stmts[1], Stmt::Expr(_)));
    }

    #[test]
    fn closures_and_maps() {
        let p = parse_program("let f = { |x| x * 2 }").unwrap();
        let Stmt::Let { expr, .. } = &p.stmts[0] else {
            panic!()
        };
        assert!(matches!(expr.kind, ExprKind::Closure { .. }));

        let e = &exprs("{\"a\": 1, b: [2, 3]}")[0];
        let ExprKind::Map(pairs) = &e.kind else {
            panic!()
        };
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].0, "a");
        let e = &exprs("{}")[0];
        assert!(matches!(e.kind, ExprKind::Map(ref m) if m.is_empty()));
    }

    #[test]
    fn nested_closure_body_allows_statements() {
        // `each { ... }` is a command with a block argument; the closure body
        // is parsed as a full program so commands and `let` both work.
        let p = parse_program("each { |x| let y = x + 1; print(y) }").unwrap();
        let Stmt::Command(line) = &p.stmts[0] else {
            panic!()
        };
        let Stage::Command(cmd) = &line.items[0].pipeline.stages[0] else {
            panic!()
        };
        let block = &cmd.words[1].raw;
        assert!(block.starts_with("{ |x|"));
        // And a closure used as an expression can contain statements too.
        let p = parse_program("let f = { |x| let y = x + 1; y * 2 }").unwrap();
        let Stmt::Let { expr, .. } = &p.stmts[0] else {
            panic!()
        };
        let ExprKind::Closure { body, .. } = &expr.kind else {
            panic!()
        };
        assert_eq!(body.stmts.len(), 2);
    }

    #[test]
    fn completeness_rules() {
        assert!(is_complete("print(1)"));
        assert!(is_complete("if x { print(1) }"));
        assert!(is_complete("echo hi"));
        assert!(is_complete("ls -la | grep x"));
        for src in [
            "print(",
            "\"hello",
            "'hello",
            "if x {",
            "fn f(a) {",
            "let x =",
            "ls |",
            "echo hi &&",
            "where { |x|",
            "x = 1 +",
        ] {
            assert_eq!(
                completeness(src),
                Completeness::Incomplete,
                "should be incomplete: {src:?}"
            );
        }
        // Invalid but complete-looking input submits and reports an error.
        assert_eq!(completeness("let = 3"), Completeness::Complete);
        assert_eq!(completeness(""), Completeness::Complete);
    }

    #[test]
    fn malformed_input_returns_errors_not_panics() {
        for src in [
            "1 +",
            "let 1 = 2",
            "if { }",
            "fn () {}",
            "for x in { }",
            "while { }",
            "}",
            "]",
            "foo[",
            "{\"a\":}",
            "print(1))",
            "a = = b",
            "1 2",
            "\u{0}\u{1}",
        ] {
            let _ = parse_program(src);
        }
    }

    #[test]
    fn adversarial_token_soup_never_panics() {
        // Deterministic pseudo-random combinations of tricky tokens exercise the
        // parser, statement splitter and completeness checker for panics/hangs.
        const TOKENS: &[&str] = &[
            "let",
            "fn",
            "if",
            "else",
            "for",
            "while",
            "return",
            "break",
            "continue",
            "x",
            "y",
            "=",
            "==",
            "(",
            ")",
            "[",
            "]",
            "{",
            "}",
            "|",
            "||",
            "&&",
            ";",
            "\n",
            "\"",
            "'",
            "'s'",
            "\"s\"",
            "{ |x| x }",
            "1",
            "1.5",
            "$x",
            ".",
            ":",
            ",",
            "+",
            "-",
            "*",
            "/",
            "%",
            "!",
            ">",
            ">>",
            "<",
            "2>",
            "#c",
            "\\",
            " ",
            "@",
            "\u{0}",
            "é",
            "..",
            "**",
        ];
        let mut state: u64 = 0x9e3779b97f4a7c15;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..4000 {
            let n = (next() % 24) as usize;
            let mut s = String::new();
            for _ in 0..n {
                s.push_str(TOKENS[(next() as usize) % TOKENS.len()]);
                if next() % 3 == 0 {
                    s.push(' ');
                }
            }
            let _ = completeness(&s);
            let _ = parse_program(&s);
            let _ = parse_expression(&s);
        }
    }

    #[test]
    fn line_continuations_stay_one_statement() {
        let stmts = split_statements("echo a \\\nb");
        assert_eq!(stmts.len(), 1);
        let line = cmdline::parse_command_line(stmts[0]).unwrap();
        let Stage::Command(cmd) = &line.items[0].pipeline.stages[0] else {
            panic!()
        };
        assert_eq!(cmd.words.len(), 3);
        assert_eq!(cmd.words[1].raw, "a");
    }
}
