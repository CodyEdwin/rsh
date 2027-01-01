//! POSIX/bash compatibility parsing: heredocs, here-strings and the bash
//! compound-command forms (`if ... then ... fi`, `for ... do ... done`,
//! `while/until ... do ... done`).
//!
//! Everything here desugars into the native rsh AST; no bash process is
//! involved. The module also owns the statement splitter used by
//! `parse_program`, because statement boundaries depend on heredoc bodies and
//! on bash keyword blocks.

use crate::lang::ast::{CaseTerminator, Span};
use crate::lang::parser::ParseError;

/// One heredoc body extracted from a command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heredoc {
    pub body: String,
    /// Delimiter was quoted/escaped, so the body is taken literally.
    pub quoted: bool,
}

/// A heredoc/here-string operator found in source text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeredocHeader {
    pub delimiter: String,
    pub strip_tabs: bool,
    pub quoted: bool,
    /// Index of the operator (`<<`).
    pub start: usize,
    /// Index just past the delimiter word.
    pub end: usize,
}

fn err(message: impl Into<String>, span: Span, incomplete: bool) -> ParseError {
    ParseError {
        message: message.into(),
        span,
        incomplete,
    }
}

/// Parse a heredoc operator at `i` (which must point at `<<`), returning the
/// delimiter word. Returns `None` when this is not a heredoc (e.g. `<<<`).
pub fn parse_heredoc_at(src: &str, i: usize) -> Option<HeredocHeader> {
    let bytes = src.as_bytes();
    if bytes.get(i) != Some(&b'<') || bytes.get(i + 1) != Some(&b'<') {
        return None;
    }
    if bytes.get(i + 2) == Some(&b'<') {
        return None;
    }
    let mut j = i + 2;
    let mut strip_tabs = false;
    if bytes.get(j) == Some(&b'-') {
        strip_tabs = true;
        j += 1;
    }
    while j < bytes.len() && matches!(bytes[j], b' ' | b'\t') {
        j += 1;
    }
    let mut delimiter = String::new();
    let mut quoted = false;
    let mut quote: Option<u8> = None;
    while j < bytes.len() {
        let b = bytes[j];
        if let Some(q) = quote {
            if q != b'\'' && b == b'\\' {
                if let Some(&next) = bytes.get(j + 1) {
                    delimiter.push(next as char);
                    j += 2;
                    continue;
                }
            }
            if b == q {
                quote = None;
                j += 1;
                continue;
            }
            delimiter.push(b as char);
            j += 1;
            continue;
        }
        match b {
            b'\'' | b'"' => {
                quoted = true;
                quote = Some(b);
                j += 1;
            }
            b'\\' => {
                quoted = true;
                if let Some(&next) = bytes.get(j + 1) {
                    delimiter.push(next as char);
                    j += 2;
                } else {
                    j += 1;
                }
            }
            b' ' | b'\t' | b'\r' | b'\n' | b';' | b'|' | b'&' | b'<' | b'>' | b'(' | b')' => {
                break;
            }
            _ => {
                delimiter.push(b as char);
                j += 1;
            }
        }
    }
    Some(HeredocHeader {
        delimiter,
        strip_tabs,
        quoted,
        start: i,
        end: j,
    })
}

/// Find every heredoc operator in `text` outside quotes and comments.
pub fn find_heredocs(text: &str) -> Vec<HeredocHeader> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut comment = false;
    let mut paren_depth = 0i32;
    let mut brace_depth = 0i32;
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
            } else if b == b'\\' && q != b'\'' {
                escape = true;
            } else if b == q {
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
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => comment = true,
            c if (c.is_ascii_alphabetic() || c == b'_')
                && paren_depth <= 0
                && brace_depth <= 0
                && is_command_position(text, i) =>
            {
                // Heredocs inside a compound statement belong to its body and
                // are parsed when that compound is parsed; skip the whole
                // compound here so the top-level line is not truncated.
                if let Ok(Some(end)) = find_compound_end(text, i) {
                    i = end;
                    continue;
                }
                i += 1;
            }
            b'(' => paren_depth += 1,
            b')' => paren_depth -= 1,
            b'{' => brace_depth += 1,
            b'}' => brace_depth -= 1,
            b'<' if paren_depth <= 0
                && brace_depth <= 0
                && bytes.get(i + 1) == Some(&b'<')
                && bytes.get(i + 2) == Some(&b'<') =>
            {
                i += 3;
                continue;
            }
            b'<' if paren_depth <= 0
                && brace_depth <= 0
                && bytes.get(i + 1) == Some(&b'<')
                && bytes.get(i + 2) != Some(&b'<') =>
            {
                if let Some(h) = parse_heredoc_at(text, i) {
                    let end = h.end;
                    out.push(h);
                    i = end;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// True when `src` contains any heredoc operator (`<<` / `<<-`).
pub fn has_heredoc(src: &str) -> bool {
    !find_heredocs(src).is_empty()
}

/// Extract heredocs from a parsed statement. `src` is a complete statement
/// including body lines after the first newline. Returns the command head
/// (without body lines) and the bodies in the order the operators appear.
pub fn extract_heredocs(src: &str) -> Result<(&str, Vec<Heredoc>), ParseError> {
    let headers = find_heredocs(src);
    if headers.is_empty() {
        return Ok((src, Vec::new()));
    }
    let Some(nl) = find_command_newline(src) else {
        return Err(err(
            "heredoc body expected after a newline",
            Span::new(src.len(), src.len()),
            true,
        ));
    };
    let head = &src[..nl];
    // Re-scan the head only: the body is literal text.
    let headers = find_heredocs(head);
    let mut bodies = Vec::with_capacity(headers.len());
    let mut cursor = nl + 1;
    for h in &headers {
        if h.delimiter.is_empty() {
            return Err(err(
                "heredoc needs a delimiter",
                Span::new(h.start, h.end),
                false,
            ));
        }
        let mut body = String::new();
        let mut found = false;
        loop {
            let rest = &src[cursor..];
            let (raw_line, next) = match rest.find('\n') {
                Some(pos) => (&rest[..pos], cursor + pos + 1),
                None => (rest, src.len()),
            };
            let line = if h.strip_tabs {
                raw_line.trim_start_matches('\t')
            } else {
                raw_line
            };
            let has_newline = next > cursor + raw_line.len();
            if line == h.delimiter {
                cursor = next;
                found = true;
                break;
            }
            body.push_str(line);
            if has_newline {
                body.push('\n');
            }
            if next >= src.len() {
                if rest.is_empty() || raw_line.is_empty() {
                    break;
                }
                if next == cursor {
                    break;
                }
                cursor = next;
                if cursor >= src.len() {
                    break;
                }
                continue;
            }
            cursor = next;
        }
        if !found {
            return Err(err(
                format!("unterminated heredoc '{}'", h.delimiter),
                Span::new(h.start, src.len()),
                true,
            ));
        }
        bodies.push(Heredoc {
            body,
            quoted: h.quoted,
        });
    }
    Ok((head, bodies))
}

/// First newline that ends the command head (not escaped and outside quotes).
fn find_command_newline(src: &str) -> Option<usize> {
    let bytes = src.as_bytes();
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' && q != b'\'' {
                escape = true;
            } else if b == q {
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
            b'\n' => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Continuation used by the statement splitter: a line ending in a pipeline
/// or logical operator, a comma, or an unfinished `let`/assignment keeps the
/// statement open across the newline.
fn ends_with_continuation(s: &str) -> bool {
    let t = s.trim_end();
    if t.is_empty() {
        return false;
    }
    if t.ends_with('|') || t.ends_with("&&") || t.ends_with(',') {
        return true;
    }
    if t.ends_with('=') {
        let first: String = t
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
            .map(|b| b as char)
            .collect();
        if first == "let" || first == "export" {
            return true;
        }
        if let Some(eq) = t.find('=') {
            let name = t[..eq].trim_end();
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                return true;
            }
        }
    }
    false
}

/// Split source into statements on top-level `;`/newline. Unlike the simple
/// splitter this keeps heredoc bodies attached to their command and bash
/// keyword blocks (`if ... fi`, `for ... done`) together.
#[allow(unused_assignments)]
/// True when byte offset `start` in `src` is at a command position: start of
/// input, after a statement/pipeline operator, newline, `{`, `(`, `!`, or a
/// bash control keyword that introduces a command (`then`, `do`, `else`,
/// `elif`). Used to recognize compound commands and brace groups in pipelines.
pub(crate) fn is_command_position(src: &str, start: usize) -> bool {
    let bytes = src.as_bytes();
    let mut j = start;
    while j > 0 && matches!(bytes[j - 1], b' ' | b'\t' | b'\r') {
        j -= 1;
    }
    if j == 0 {
        return true;
    }
    let prev = bytes[j - 1];
    if matches!(prev, b'\n' | b';' | b'|' | b'&' | b'{' | b'(' | b'!') {
        return true;
    }
    let mut k = j;
    while k > 0 && (bytes[k - 1].is_ascii_alphanumeric() || bytes[k - 1] == b'_') {
        k -= 1;
    }
    if k < j {
        let word = &src[k..j];
        if matches!(
            word,
            "then" | "do" | "else" | "elif" | "if" | "while" | "until"
        ) {
            return true;
        }
    }
    false
}

/// True when `src` is a shell brace group `{ list; }`: starts with `{`, has a
/// matching `}`, and the text before `}` ends with `;` or a newline. Rsh map
/// and closure literals do not have that separator and stay expressions.
pub(crate) fn is_brace_group_statement(src: &str) -> bool {
    let t = src.trim_start();
    if !t.starts_with('{') {
        return false;
    }
    let Some(close) = crate::lang::parser::find_matching_brace(t, 0) else {
        return false;
    };
    let inner = &t[1..close];
    let last = inner.trim_end_matches([' ', '\t', '\r']).as_bytes().last();
    matches!(last, Some(b';' | b'\n'))
}

pub fn split_statements(src: &str) -> Result<Vec<&str>, ParseError> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut out: Vec<&str> = Vec::new();
    let mut start: Option<usize> = None;
    let mut end = 0usize;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut comment = false;
    let mut i = 0usize;
    let mut pending: Vec<HeredocHeader> = Vec::new();

    macro_rules! flush {
        ($cut:expr) => {{
            if let Some(s) = start {
                let t = src[s..$cut].trim();
                if !t.is_empty() {
                    out.push(t);
                }
            }
            start = None;
        }};
    }

    while i < len {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
            } else {
                i += 1;
                continue;
            }
        }
        if let Some(q) = quote {
            // `\$` escapes the dollar, so `"\${...}"` is literal text: do not
            // treat the braced text as a parameter expansion (which would also
            // leave `escape` set and swallow the closing quote).
            if q == b'"' && !escape && b == b'$' && bytes.get(i + 1) == Some(&b'{') {
                if let Some(skip) = crate::lang::cmdline::skip_braced_param(bytes, i) {
                    i = skip;
                    end = i;
                    continue;
                }
            }
            if escape {
                escape = false;
            } else if b == b'\\' && q != b'\'' {
                escape = true;
            } else if b == q {
                quote = None;
            }
            i += 1;
            end = i;
            continue;
        }
        if b == b'['
            && crate::lang::cmdline::is_double_bracket_start(src, i)
            && is_command_position(src, i)
        {
            if let Some(skip_end) = crate::lang::cmdline::skip_double_bracket(bytes, i) {
                if start.is_none() {
                    start = Some(i);
                }
                i = skip_end;
                end = i;
                continue;
            }
        }
        // A bash compound command anywhere at command position is kept as
        // part of the current statement (pipeline/chain stages included).
        if (b.is_ascii_alphabetic() || b == b'_') && is_command_position(src, i) {
            if let Some(compound_end) = find_compound_end(src, i)? {
                if start.is_none() {
                    start = Some(i);
                }
                i = compound_end;
                end = i;
                continue;
            }
        }
        match b {
            b'\\' if i + 1 < len && bytes[i + 1] == b'\n' => {
                // Line continuation: skip both bytes; pending text stays.
                i += 2;
            }
            b'\\' => {
                if start.is_none() {
                    start = Some(i);
                }
                i = (i + 2).min(len);
                end = i;
            }
            b'$' if bytes.get(i + 1) == Some(&b'\'') => {
                if start.is_none() {
                    start = Some(i);
                }
                match crate::lang::cmdline::skip_ansi_c_quote(bytes, i) {
                    Some(endpos) => {
                        i = endpos;
                        end = i;
                    }
                    None => {
                        return Err(err("unterminated $'...' string", Span::new(i, len), true));
                    }
                }
            }
            b'\'' | b'"' => {
                if start.is_none() {
                    start = Some(i);
                }
                quote = Some(b);
                i += 1;
                end = i;
            }
            b'#' if (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                comment = true;
                i += 1;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) == Some(&b'<') => {
                if start.is_none() {
                    start = Some(i);
                }
                i = (i + 3).min(len);
                end = i;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) != Some(&b'<') => {
                if start.is_none() {
                    start = Some(i);
                }
                if let Some(h) = parse_heredoc_at(src, i) {
                    end = h.end;
                    i = h.end;
                    pending.push(h);
                } else {
                    i += 1;
                    end = i;
                }
            }
            b'(' => {
                // Keep a parenthesized group/subshell (and everything inside
                // it, including case patterns) as part of one statement.
                if start.is_none() {
                    start = Some(i);
                }
                if let Some(close) = crate::lang::cmdline::find_matching_paren(src, i) {
                    i = close + 1;
                    end = i;
                } else {
                    return Err(err("unclosed '('", Span::new(i, len), true));
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                if start.is_none() {
                    start = Some(i);
                }
                if let Some(skip) = crate::lang::cmdline::skip_dollar_paren(bytes, i) {
                    i = skip;
                    end = i;
                } else {
                    return Err(err(
                        "unclosed $(...) command substitution",
                        Span::new(i, len),
                        true,
                    ));
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                if start.is_none() {
                    start = Some(i);
                }
                if let Some(skip) = crate::lang::cmdline::skip_braced_param(bytes, i) {
                    i = skip;
                    end = i;
                } else {
                    return Err(err("unclosed ${...}", Span::new(i, len), true));
                }
            }
            b'{' | b'[' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth += 1;
                i += 1;
                end = i;
            }
            b'}' | b']' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth -= 1;
                i += 1;
                end = i;
            }
            b')' => {
                if start.is_none() {
                    start = Some(i);
                }
                depth -= 1;
                i += 1;
                end = i;
            }
            b';' if depth <= 0 => {
                if pending.is_empty() {
                    flush!(i);
                }
                i += 1;
            }
            b'&' if depth <= 0 => {
                if bytes.get(i.wrapping_sub(1)) == Some(&b'>') {
                    // `2>&1` / `>&2`: fd duplication, not a separator.
                    i += 1;
                    end = i;
                } else if bytes.get(i + 1) == Some(&b'&') || bytes.get(i + 1) == Some(&b'>') {
                    // `&&` is a command-line connector; `&>` is a redirect.
                    i += 2;
                    end = i;
                } else {
                    // Single `&` ends the background statement (included in
                    // the statement) so `cmd & p=$!` parses as two statements.
                    flush!(i + 1);
                    i += 1;
                }
            }
            b'\n' => {
                if !pending.is_empty() && depth > 0 {
                    // Heredoc body inside an open brace group: consume the
                    // bodies but keep the statement open for the closing '}'.
                    let headers = std::mem::take(&mut pending);
                    let mut cursor = i + 1;
                    for h in &headers {
                        let mut found = false;
                        loop {
                            if cursor > len {
                                break;
                            }
                            let rest = &src[cursor..];
                            let (raw_line, next) = match rest.find('\n') {
                                Some(pos) => (&rest[..pos], cursor + pos + 1),
                                None => (rest, len),
                            };
                            let line = if h.strip_tabs {
                                raw_line.trim_start_matches('\t')
                            } else {
                                raw_line
                            };
                            if line == h.delimiter {
                                cursor = next;
                                found = true;
                                break;
                            }
                            if next >= len {
                                cursor = len;
                                break;
                            }
                            cursor = next;
                        }
                        if !found {
                            return Err(err(
                                format!("unterminated heredoc '{}'", h.delimiter),
                                Span::new(h.start, len),
                                true,
                            ));
                        }
                    }
                    i = cursor;
                    end = cursor;
                    continue;
                }
                if !pending.is_empty() && depth <= 0 {
                    // Consume heredoc bodies; the statement ends after the
                    // terminator line.
                    let mut cursor = i + 1;
                    let headers = std::mem::take(&mut pending);
                    for h in &headers {
                        let mut found = false;
                        loop {
                            if cursor > len {
                                break;
                            }
                            let rest = &src[cursor..];
                            let (raw_line, next) = match rest.find('\n') {
                                Some(pos) => (&rest[..pos], cursor + pos + 1),
                                None => (rest, len),
                            };
                            let line = if h.strip_tabs {
                                raw_line.trim_start_matches('\t')
                            } else {
                                raw_line
                            };
                            if line == h.delimiter {
                                cursor = next;
                                found = true;
                                break;
                            }
                            if next >= len {
                                cursor = len;
                                break;
                            }
                            cursor = next;
                        }
                        if !found {
                            return Err(err(
                                format!("unterminated heredoc '{}'", h.delimiter),
                                Span::new(h.start, len),
                                true,
                            ));
                        }
                    }
                    flush!(cursor);
                    end = cursor;
                    i = cursor;
                    continue;
                }
                if depth > 0 {
                    // Newlines inside brace groups / nested blocks do not end
                    // the statement, and heredoc bodies are already consumed.
                    if start.is_some() {
                        end = i + 1;
                    }
                    i += 1;
                    continue;
                }
                // Line continuation: a trailing operator keeps the statement
                // open across the newline.
                if let Some(s) = start {
                    if ends_with_continuation(&src[s..end]) {
                        i += 1;
                        continue;
                    }
                }
                flush!(i);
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
    if !pending.is_empty() {
        return Err(err(
            "heredoc body expected after a newline",
            Span::new(len, len),
            true,
        ));
    }
    if let Some(s) = start {
        let t = src[s..end].trim();
        if !t.is_empty() {
            out.push(t);
        }
    }
    Ok(out)
}
// ---------------------------------------------------------------------------

use crate::lang::ast::{CaseArm, Program, Stmt, Word};

struct Found {
    start: usize,
    end: usize,
    word: String,
}

/// Word (identifier characters) at `i`, returning the slice and end offset.
fn word_at(src: &str, i: usize) -> (&str, usize) {
    let bytes = src.as_bytes();
    let mut j = i;
    while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
        j += 1;
    }
    (&src[i..j], j)
}

/// True when the header after an `if`/`for`/`while` keyword reaches `target`
/// (`then` / `do`) before a `{` block opens. Distinguishes bash syntax from
/// rsh's brace-block form.
fn header_has_bash_keyword(src: &str, from: usize, target: &str) -> bool {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = from;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut depth = 0i32;
    while i < len {
        let b = bytes[i];
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if b == b'\\' && q != b'\'' {
                escape = true;
            } else if b == q {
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
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) == Some(&b'<') => {
                i += 3;
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) != Some(&b'<') => {
                // Heredocs in the header: skip their bodies before looking for
                // `then` / `do` on the following line.
                let Some(rel_nl) = find_command_newline(&src[i..]) else {
                    return false;
                };
                let nl = i + rel_nl;
                let line = &src[i..nl];
                let headers = find_heredocs(line);
                if headers.is_empty() {
                    i += 1;
                    continue;
                }
                let cursor = skip_heredoc_bodies(src, nl + 1, &headers);
                i = cursor;
                depth = 0;
                continue;
            }
            b'$' if bytes.get(i + 1) == Some(&b'{') => {
                // Skip `${...}` so its braces are not mistaken for a block.
                let mut j = i + 2;
                let mut inner = 1i32;
                while j < len && inner > 0 {
                    match bytes[j] {
                        b'{' => inner += 1,
                        b'}' => inner -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
            b'(' | b'[' => {
                depth += 1;
                i += 1;
                continue;
            }
            b')' | b']' => {
                depth -= 1;
                i += 1;
                continue;
            }
            b'{' if depth <= 0 => {
                // A brace group used as a condition (`if { cmd; }; then ...`)
                // is skipped; an rsh block opener (`if cond { ... }`) ends
                // the header without a bash keyword.
                if is_command_position(src, i) {
                    if let Some(close) = crate::lang::parser::find_matching_brace(src, i) {
                        i = close + 1;
                        continue;
                    }
                }
                return false;
            }
            b';' | b'\n' if depth <= 0 => {
                // Header ends here; the keyword may follow after whitespace,
                // further newlines or comments.
                let mut j = i + 1;
                loop {
                    while j < len && (bytes[j].is_ascii_whitespace() || bytes[j] == b';') {
                        j += 1;
                    }
                    if bytes.get(j) == Some(&b'#') {
                        while j < len && bytes[j] != b'\n' {
                            j += 1;
                        }
                        continue;
                    }
                    break;
                }
                let (w, _) = word_at(src, j);
                return w == target;
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                let mut j = i;
                while j < len && bytes[j] != b'\n' {
                    j += 1;
                }
                i = j;
                continue;
            }
            _ => {}
        }
        if depth <= 0 && (b.is_ascii_alphabetic() || b == b'_') {
            let (w, j) = word_at(src, i);
            if is_command_position(src, i) && matches!(w, "if" | "for" | "while" | "until" | "case")
            {
                if let Ok(Some(end)) = find_compound_end(src, i) {
                    i = end;
                    continue;
                }
            }
            if w == target {
                return true;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    false
}

/// True when `src` at `start` begins a bash-style compound statement.
fn is_bash_opener(src: &str, start: usize) -> bool {
    let bytes = src.as_bytes();
    if start >= bytes.len() {
        return false;
    }
    if !(bytes[start].is_ascii_alphabetic() || bytes[start] == b'_') {
        return false;
    }
    let (word, after) = word_at(src, start);
    match word {
        "if" => {
            // Avoid matching `if` as an argument of something else.
            let before_ok = start == 0 || !src.as_bytes()[start - 1].is_ascii_alphanumeric();
            before_ok && header_has_bash_keyword(src, after, "then")
        }
        "for" | "while" | "until" => header_has_bash_keyword(src, after, "do"),
        "case" => header_has_bash_keyword(src, after, "in"),
        _ => false,
    }
}

/// Consume heredoc bodies starting at `cursor` for `headers`; returns the
/// position after the last terminator (or `src.len()` when unterminated).
pub(crate) fn skip_heredoc_bodies(
    src: &str,
    mut cursor: usize,
    headers: &[HeredocHeader],
) -> usize {
    let len = src.len();
    for h in headers {
        loop {
            if cursor >= len {
                return len;
            }
            let rest = &src[cursor..];
            let (raw_line, next) = match rest.find('\n') {
                Some(pos) => (&rest[..pos], cursor + pos + 1),
                None => (rest, len),
            };
            let line = if h.strip_tabs {
                raw_line.trim_start_matches('\t')
            } else {
                raw_line
            };
            if line == h.delimiter {
                cursor = next;
                break;
            }
            if next >= len {
                return len;
            }
            cursor = next;
        }
    }
    cursor
}

/// Scan `src` from `from` for bash structural keywords at command position.
///
/// `targets` are returned immediately when seen at top level; `initial_stack`
/// tracks open compound commands (used to find the end of a whole compound).
/// Nested `if ... fi` / `for ... done` blocks are skipped over.
fn scan_for(
    src: &str,
    from: usize,
    targets: &[&str],
    mut stack: Vec<&'static str>,
) -> Result<Option<Found>, ParseError> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = from;
    let mut at_cmd = true;
    let mut paren_depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut comment = false;
    let mut pending: Vec<HeredocHeader> = Vec::new();
    while i < len {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
                at_cmd = true;
                if !pending.is_empty() {
                    let headers = std::mem::take(&mut pending);
                    i = skip_heredoc_bodies(src, i + 1, &headers);
                    at_cmd = true;
                    continue;
                }
            }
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
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                i += 2;
                continue;
            }
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
                at_cmd = false;
                continue;
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                comment = true;
                i += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'\n' => {
                at_cmd = true;
                if !pending.is_empty() {
                    let headers = std::mem::take(&mut pending);
                    i = skip_heredoc_bodies(src, i + 1, &headers);
                    at_cmd = true;
                    continue;
                }
                i += 1;
                continue;
            }
            b';' => {
                at_cmd = true;
                i += 1;
                continue;
            }
            b'&' | b'|' => {
                if bytes.get(i + 1) == Some(&b) {
                    i += 2;
                } else {
                    i += 1;
                }
                at_cmd = true;
                continue;
            }
            b'(' => {
                paren_depth += 1;
                at_cmd = true;
                i += 1;
                continue;
            }
            b')' => {
                if paren_depth > 0 {
                    paren_depth -= 1;
                    at_cmd = false;
                } else {
                    // End of a case pattern: the arm body starts a command.
                    at_cmd = true;
                }
                i += 1;
                continue;
            }
            b'!' if at_cmd => {
                i += 1;
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) == Some(&b'<') => {
                i += 3;
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) != Some(&b'<') => {
                if let Some(h) = parse_heredoc_at(src, i) {
                    i = h.end;
                    pending.push(h);
                    at_cmd = false;
                    continue;
                }
                i += 1;
                continue;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let (word, j) = word_at(src, i);
                if at_cmd {
                    if targets.contains(&word) && stack.is_empty() {
                        return Ok(Some(Found {
                            start: i,
                            end: j,
                            word: word.to_string(),
                        }));
                    }
                    match word {
                        "if" => {
                            if header_has_bash_keyword(src, j, "then") {
                                stack.push("fi");
                            }
                            at_cmd = false;
                        }
                        "for" | "while" | "until" => {
                            if header_has_bash_keyword(src, j, "do") {
                                stack.push("done");
                            }
                            at_cmd = false;
                        }
                        "case" => {
                            if header_has_bash_keyword(src, j, "in") {
                                stack.push("esac");
                            }
                            at_cmd = false;
                        }
                        "then" | "do" | "else" | "elif" => {
                            at_cmd = true;
                        }
                        "fi" | "done" | "esac" => {
                            if stack.last() == Some(&word) {
                                stack.pop();
                                if stack.is_empty() && targets.is_empty() {
                                    return Ok(Some(Found {
                                        start: i,
                                        end: j,
                                        word: word.to_string(),
                                    }));
                                }
                            }
                            at_cmd = false;
                        }
                        _ => at_cmd = false,
                    }
                }
                i = j;
                continue;
            }
            _ => {
                if at_cmd {
                    at_cmd = false;
                }
                i += 1;
            }
        }
    }
    if !stack.is_empty() {
        return Err(err(
            format!(
                "unterminated compound command (missing '{}')",
                stack.last().copied().unwrap_or("fi")
            ),
            Span::new(from.min(len), len),
            true,
        ));
    }
    Ok(None)
}

/// Find the byte offset just past the matching terminator of the bash
/// compound command starting at `start`, or `None` if `start` is not one.
pub fn find_compound_end(src: &str, start: usize) -> Result<Option<usize>, ParseError> {
    if !is_bash_opener(src, start) {
        return Ok(None);
    }
    let (word, after) = word_at(src, start);
    let root = match word {
        "if" => "fi",
        "case" => "esac",
        _ => "done",
    };
    let found = scan_for(src, after, &[], vec![root])?;
    match found {
        Some(f) => Ok(Some(f.end)),
        None => Err(err(
            format!("unterminated '{word}' (missing '{root}')"),
            Span::new(start, src.len()),
            true,
        )),
    }
}

/// True when `src` starts with a bash-style compound command.
pub fn is_compound_statement(src: &str) -> bool {
    let trimmed = src.trim_start();
    is_bash_opener(trimmed, 0)
}

/// Parse a complete bash compound statement into native rsh AST nodes.
pub fn parse_compound(src: &str) -> Result<Stmt, ParseError> {
    parse_compound_at(src, 1)
}

/// Like `parse_compound`, but the first line of `src` is reported as
/// `base_line` (for `$LINENO` inside the compound's bodies).
pub fn parse_compound_at(src: &str, base_line: usize) -> Result<Stmt, ParseError> {
    let src = src.trim();
    let span = Span::new(0, src.len());
    // Separate any trailing redirections (`done > out`) from the compound.
    let core_end = find_compound_end(src, 0)?.unwrap_or(src.len());
    let core = src[..core_end].trim();
    let tail = src[core_end..].trim();
    let (word, after) = word_at(core, 0);
    let inner = match word {
        "if" => parse_if(core, after, span, base_line)?,
        "for" => parse_for(core, after, span, base_line)?,
        "while" => parse_while(core, after, false, span, base_line)?,
        "until" => parse_while(core, after, true, span, base_line)?,
        "case" => parse_case(core, after, span, base_line)?,
        _ => {
            return Err(err(
                format!("unexpected compound command '{word}'"),
                span,
                false,
            ));
        }
    };
    if tail.is_empty() {
        Ok(inner)
    } else {
        let redirs = crate::lang::cmdline::parse_redirs(tail)?;
        Ok(Stmt::Redirected {
            inner: Box::new(inner),
            redirs,
            span,
        })
    }
}

/// Parse `src[start..end]` as a command program, reporting the first line of
/// the trimmed source at `base_line + newlines_before(src, first_non_ws)` so
/// `$LINENO` inside compound bodies matches bash line numbers.
fn clause_program_at(
    src: &str,
    start: usize,
    end: usize,
    base_line: usize,
) -> Result<Program, ParseError> {
    let raw = &src[start.min(src.len())..end.min(src.len())];
    let trimmed = raw.trim().trim_end_matches(';').trim();
    if trimmed.is_empty() {
        return Ok(Program::default());
    }
    let lead = raw.len() - raw.trim_start().len();
    let first = start + lead;
    let line = base_line
        + src[..first.min(src.len())]
            .bytes()
            .filter(|b| *b == b'\n')
            .count();
    crate::lang::parser::parse_program_commands_at(trimmed, line)
}

/// Find the end of a case arm body: a top-level `;;`, `;&`, `;;&` or the
/// closing `esac`. Returns `(body_end, next_index, terminator, is_esac)`.
fn find_case_boundary(
    src: &str,
    from: usize,
) -> Result<(usize, usize, crate::lang::ast::CaseTerminator, bool), ParseError> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = from;
    let mut at_cmd = true;
    let mut paren_depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut comment = false;
    let mut pending: Vec<HeredocHeader> = Vec::new();
    let mut stack: Vec<&'static str> = Vec::new();
    while i < len {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
                at_cmd = true;
                if !pending.is_empty() {
                    let headers = std::mem::take(&mut pending);
                    i = skip_heredoc_bodies(src, i + 1, &headers);
                    at_cmd = true;
                    continue;
                }
            }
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
            i += 1;
            continue;
        }
        match b {
            b'\\' => {
                i += 2;
                continue;
            }
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
                at_cmd = false;
                continue;
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                comment = true;
                i += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'\n' => {
                at_cmd = true;
                if !pending.is_empty() {
                    let headers = std::mem::take(&mut pending);
                    i = skip_heredoc_bodies(src, i + 1, &headers);
                    at_cmd = true;
                    continue;
                }
                i += 1;
                continue;
            }
            b';' => {
                if stack.is_empty() {
                    // `;;&` must be checked before `;;`; `;&` falls through to
                    // the next arm's body without testing its pattern.
                    if bytes.get(i + 1) == Some(&b';') && bytes.get(i + 2) == Some(&b'&') {
                        return Ok((i, i + 3, CaseTerminator::Continue, false));
                    }
                    if bytes.get(i + 1) == Some(&b';') {
                        return Ok((i, i + 2, CaseTerminator::Break, false));
                    }
                    if bytes.get(i + 1) == Some(&b'&') {
                        return Ok((i, i + 2, CaseTerminator::Fallthrough, false));
                    }
                }
                at_cmd = true;
                i += 1;
                continue;
            }
            b'&' | b'|' => {
                if bytes.get(i + 1) == Some(&b) {
                    i += 2;
                } else {
                    i += 1;
                }
                at_cmd = true;
                continue;
            }
            b'(' => {
                paren_depth += 1;
                at_cmd = true;
                i += 1;
                continue;
            }
            b')' => {
                if paren_depth > 0 {
                    paren_depth -= 1;
                    at_cmd = false;
                } else {
                    // End of a case pattern: the arm body starts a command.
                    at_cmd = true;
                }
                i += 1;
                continue;
            }
            b'!' if at_cmd => {
                i += 1;
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) == Some(&b'<') => {
                i += 3;
                continue;
            }
            b'<' if bytes.get(i + 1) == Some(&b'<') && bytes.get(i + 2) != Some(&b'<') => {
                if let Some(h) = parse_heredoc_at(src, i) {
                    i = h.end;
                    pending.push(h);
                    at_cmd = false;
                    continue;
                }
                i += 1;
                continue;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let (word, j) = word_at(src, i);
                if at_cmd {
                    if stack.is_empty() && word == "esac" {
                        return Ok((i, j, CaseTerminator::Break, true));
                    }
                    match word {
                        "if" => {
                            if header_has_bash_keyword(src, j, "then") {
                                stack.push("fi");
                            }
                            at_cmd = false;
                        }
                        "for" | "while" | "until" => {
                            if header_has_bash_keyword(src, j, "do") {
                                stack.push("done");
                            }
                            at_cmd = false;
                        }
                        "case" => {
                            if header_has_bash_keyword(src, j, "in") {
                                stack.push("esac");
                            }
                            at_cmd = false;
                        }
                        "then" | "do" | "else" | "elif" => {
                            at_cmd = true;
                        }
                        "fi" | "done" | "esac" => {
                            if stack.last() == Some(&word) {
                                stack.pop();
                            }
                            at_cmd = false;
                        }
                        _ => at_cmd = false,
                    }
                }
                i = j;
                continue;
            }
            _ => {
                if at_cmd {
                    at_cmd = false;
                }
                i += 1;
            }
        }
    }
    Err(err(
        "unterminated 'case' (missing 'esac')",
        Span::new(from.min(len), len),
        true,
    ))
}

fn parse_case(src: &str, after: usize, span: Span, base_line: usize) -> Result<Stmt, ParseError> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = after;
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let word_start = i;
    let mut quote: Option<u8> = None;
    let mut esc = false;
    while i < len {
        let b = bytes[i];
        if let Some(q) = quote {
            if esc {
                esc = false;
            } else if b == b'\\' && q != b'\'' {
                esc = true;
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
            b' ' | b'\t' | b'\r' | b'\n' | b';' => break,
            _ => i += 1,
        }
    }
    let word_raw = src[word_start..i.min(len)].trim();
    if word_raw.is_empty() {
        return Err(err(
            "expected a word after 'case'",
            Span::new(after.min(len), len),
            false,
        ));
    }
    let word = Word::new(word_raw, Span::new(word_start, word_start + word_raw.len()));
    let mut j = i;
    loop {
        while j < len && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if bytes.get(j) == Some(&b'#') {
            while j < len && bytes[j] != b'\n' {
                j += 1;
            }
            continue;
        }
        break;
    }
    let (kw, after_in) = word_at(src, j);
    if kw != "in" {
        return Err(err(
            "expected 'in' after case word",
            Span::new(j.min(len), (j + 1).min(len)),
            false,
        ));
    }
    let mut arms: Vec<CaseArm> = Vec::new();
    let mut cursor = after_in;
    loop {
        loop {
            while cursor < len && (bytes[cursor].is_ascii_whitespace() || bytes[cursor] == b';') {
                cursor += 1;
            }
            if bytes.get(cursor) == Some(&b'#') {
                while cursor < len && bytes[cursor] != b'\n' {
                    cursor += 1;
                }
                continue;
            }
            break;
        }
        if cursor >= len {
            return Err(err("unterminated 'case' (missing 'esac')", span, true));
        }
        let (kw2, _) = word_at(src, cursor);
        if kw2 == "esac" {
            return Ok(Stmt::Case { word, arms, span });
        }
        if bytes[cursor] == b';' && bytes.get(cursor + 1) == Some(&b';') {
            return Err(err(
                "unexpected ';;' in case",
                Span::new(cursor, (cursor + 2).min(len)),
                false,
            ));
        }
        if bytes[cursor] == b'(' {
            cursor += 1;
        }
        let mut patterns: Vec<Word> = Vec::new();
        let mut pstart = cursor;
        let mut k = cursor;
        let mut q: Option<u8> = None;
        let mut esc2 = false;
        let mut closed = false;
        while k < len {
            let b = bytes[k];
            if let Some(qq) = q {
                if esc2 {
                    esc2 = false;
                } else if b == b'\\' && qq != b'\'' {
                    esc2 = true;
                } else if b == qq {
                    q = None;
                }
                k += 1;
                continue;
            }
            match b {
                b'\\' => {
                    k += 2;
                    continue;
                }
                b'\'' | b'"' => {
                    q = Some(b);
                    k += 1;
                }
                b'$' if bytes.get(k + 1) == Some(&b'(') => {
                    if let Some(end) = crate::lang::cmdline::skip_dollar_paren(bytes, k) {
                        k = end;
                    } else {
                        k += 1;
                    }
                }
                b'$' if bytes.get(k + 1) == Some(&b'{') => {
                    if let Some(end) = crate::lang::cmdline::skip_braced_param(bytes, k) {
                        k = end;
                    } else {
                        k += 1;
                    }
                }
                b'|' => {
                    let raw = src[pstart..k].trim();
                    if raw.is_empty() {
                        return Err(err("empty case pattern", Span::new(pstart, k), false));
                    }
                    patterns.push(Word::new(raw, Span::new(pstart, k)));
                    k += 1;
                    pstart = k;
                }
                b')' => {
                    let raw = src[pstart..k].trim();
                    if raw.is_empty() {
                        return Err(err("empty case pattern", Span::new(pstart, k), false));
                    }
                    patterns.push(Word::new(raw, Span::new(pstart, k)));
                    k += 1;
                    closed = true;
                    break;
                }
                _ => k += 1,
            }
        }
        if !closed {
            return Err(err("case pattern needs ')'", Span::new(cursor, len), true));
        }
        let (body_end, next, terminator, is_esac) = find_case_boundary(src, k)?;
        let body = clause_program_at(src, k, body_end, base_line)?;
        arms.push(CaseArm {
            patterns,
            body,
            span: Span::new(cursor, body_end),
            terminator,
        });
        if is_esac {
            return Ok(Stmt::Case { word, arms, span });
        }
        cursor = next;
    }
}

fn parse_if(src: &str, after_if: usize, span: Span, base_line: usize) -> Result<Stmt, ParseError> {
    let Some(then) = scan_for(src, after_if, &["then"], Vec::new())? else {
        return Err(err(
            "unterminated 'if' (missing 'then')",
            Span::new(0, src.len()),
            true,
        ));
    };
    let cond = clause_program_at(src, after_if, then.start, base_line)?;
    let mut branches: Vec<(Program, Program)> = vec![(cond, Program::default())];
    let mut cursor = then.end;
    loop {
        let Some(found) = scan_for(src, cursor, &["elif", "else", "fi"], Vec::new())? else {
            return Err(err(
                "unterminated 'if' (missing 'fi')",
                Span::new(0, src.len()),
                true,
            ));
        };
        let body = clause_program_at(src, cursor, found.start, base_line)?;
        if let Some(last) = branches.last_mut() {
            last.1 = body;
        }
        match found.word.as_str() {
            "elif" => {
                let Some(then) = scan_for(src, found.end, &["then"], Vec::new())? else {
                    return Err(err(
                        "unterminated 'elif' (missing 'then')",
                        Span::new(found.start, src.len()),
                        true,
                    ));
                };
                branches.push((
                    clause_program_at(src, found.end, then.start, base_line)?,
                    Program::default(),
                ));
                cursor = then.end;
            }
            "else" => {
                let Some(fi) = scan_for(src, found.end, &["fi"], Vec::new())? else {
                    return Err(err(
                        "unterminated 'if' (missing 'fi')",
                        Span::new(0, src.len()),
                        true,
                    ));
                };
                let else_body = clause_program_at(src, found.end, fi.start, base_line)?;
                return Ok(Stmt::PosixIf {
                    branches,
                    else_body: Some(else_body),
                    span,
                });
            }
            _ => {
                return Ok(Stmt::PosixIf {
                    branches,
                    else_body: None,
                    span,
                });
            }
        }
    }
}

fn parse_for(
    src: &str,
    after_for: usize,
    span: Span,
    base_line: usize,
) -> Result<Stmt, ParseError> {
    let bytes = src.as_bytes();
    let mut i = after_for;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let name_start = i;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
    }
    if name_start == i {
        return Err(err("expected a variable name after 'for'", span, false));
    }
    let var = src[name_start..i].to_string();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    let (kw, after_kw) = word_at(src, i);
    if kw != "in" {
        return Err(err(
            "expected 'in' after the for-loop variable",
            Span::new(i, src.len().min(i + 1)),
            false,
        ));
    }
    let Some(do_kw) = scan_for(src, after_kw, &["do"], Vec::new())? else {
        return Err(err(
            "unterminated 'for' (missing 'do')",
            Span::new(0, src.len()),
            true,
        ));
    };
    let words_src = src[after_kw..do_kw.start]
        .trim()
        .trim_end_matches(';')
        .trim();
    let words = if words_src.is_empty() {
        Vec::new()
    } else {
        crate::lang::cmdline::parse_words(words_src)?
    };
    let Some(done) = scan_for(src, do_kw.end, &["done"], Vec::new())? else {
        return Err(err(
            "unterminated 'for' (missing 'done')",
            Span::new(0, src.len()),
            true,
        ));
    };
    let body = clause_program_at(src, do_kw.end, done.start, base_line)?;
    Ok(Stmt::PosixFor {
        var,
        words,
        body,
        span,
    })
}

fn parse_while(
    src: &str,
    after: usize,
    until: bool,
    span: Span,
    base_line: usize,
) -> Result<Stmt, ParseError> {
    let Some(do_kw) = scan_for(src, after, &["do"], Vec::new())? else {
        return Err(err(
            "unterminated loop (missing 'do')",
            Span::new(0, src.len()),
            true,
        ));
    };
    let cond = clause_program_at(src, after, do_kw.start, base_line)?;
    let Some(done) = scan_for(src, do_kw.end, &["done"], Vec::new())? else {
        return Err(err(
            "unterminated loop (missing 'done')",
            Span::new(0, src.len()),
            true,
        ));
    };
    let body = clause_program_at(src, do_kw.end, done.start, base_line)?;
    Ok(Stmt::PosixWhile {
        cond,
        body,
        until,
        span,
    })
}
