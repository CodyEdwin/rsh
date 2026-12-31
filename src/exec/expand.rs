//! Shell-word expansion for command arguments and redirection targets.
//!
//! Supported: single/double quotes, backslash escapes, `$NAME`, `${NAME}`,
//! `$?`, `$$`, `{expr}` inside double quotes, tilde expansion and globbing of
//! unquoted `*`, `?` and `[...]` patterns. A variable's value is never
//! word-split (zsh/fish behaviour), which avoids a whole class of bugs.

use glob::{MatchOptions, glob_with};

use crate::exec::capture::capture_stdout;
use crate::lang::arith;
use crate::lang::ast::Span;
use crate::lang::parser::{parse_expression, parse_program};
use crate::lang::value::{EnvRef, RshError, Value};
use crate::shell::Shell;

/// Internal marker separating words produced by an unquoted command
/// substitution. It cannot survive in normal text and is replaced by real
/// argument splitting in `expand_word_to_args`.
const SPLIT_MARK: char = '\u{1f}';

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandedWord {
    pub text: String,
    /// An unquoted glob character appeared in the source word.
    pub glob: bool,
    /// An unquoted command substitution appeared, so split marks in `text`
    /// are word separators and an empty result yields no argument.
    pub split: bool,
}

fn lookup_var(shell: &Shell, env: &EnvRef, name: &str) -> Option<String> {
    if let Some(v) = env.borrow().get(name) {
        return Some(v.to_text());
    }
    let _ = shell;
    std::env::var(name).ok()
}

/// True when the raw word is a single balanced `{ ... }` block.
pub fn is_block_word(raw: &str) -> bool {
    let t = raw.trim();
    t.starts_with('{') && crate::lang::parser::find_matching_brace(t, 0) == Some(t.len() - 1)
}

/// Parse and evaluate a block argument such as `{ |f| "x" in f }`. Returns
/// `Ok(None)` when the word is not a block at all.
pub fn parse_block(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
) -> Result<Option<Value>, RshError> {
    if !is_block_word(raw) {
        return Ok(None);
    }
    let t = raw.trim();
    let expr =
        parse_expression(t).map_err(|e| RshError::at(format!("bad block: {}", e.message), span))?;
    let value = shell.eval_expr(&expr, env)?;
    if matches!(value, Value::Function(_)) {
        Ok(Some(value))
    } else {
        Err(RshError::at("block must be a closure: { |x| ... }", span))
    }
}

/// Index of the `)` matching the `(` at `open`, honouring quotes and nested
/// parentheses. Used for `$(...)`.
fn find_matching_paren(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut j = open;
    while j < chars.len() {
        let c = chars[j];
        if let Some(q) = quote {
            if q == '"' && escape {
                escape = false;
            } else if q == '"' && c == '\\' {
                escape = true;
            } else if c == q {
                quote = None;
            }
            j += 1;
            continue;
        }
        match c {
            '\\' => {
                j += 2;
                continue;
            }
            '\'' | '"' => quote = Some(c),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Closing backtick for the one at `open` (an escaped backtick inside does
/// not close it).
fn find_closing_backtick(chars: &[char], open: usize) -> Option<usize> {
    let mut j = open + 1;
    while j < chars.len() {
        if chars[j] == '\\' {
            j += 2;
            continue;
        }
        if chars[j] == '`' {
            return Some(j);
        }
        j += 1;
    }
    None
}

/// Evaluate `$(( ... ))` with source starting at `$` (chars[*i]); advance
/// *i past the closing `))`.
fn expand_arithmetic(
    shell: &mut Shell,
    env: &EnvRef,
    chars: &[char],
    i: &mut usize,
    span: Span,
) -> Result<String, RshError> {
    let start = *i;
    let expr_start = start + 3;
    let mut depth = 2i32;
    let mut j = expr_start;
    let mut end = None;
    while j < chars.len() {
        match chars[j] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    if j == 0 || chars[j - 1] != ')' {
                        return Err(RshError::at("malformed $((...))", span));
                    }
                    end = Some(j + 1);
                    break;
                }
            }
            _ => {}
        }
        j += 1;
    }
    let Some(end) = end else {
        return Err(RshError::at("unclosed $((...))", span));
    };
    let inner: String = chars[expr_start..end - 2].iter().collect();
    let mut lookup = |name: &str| lookup_var(shell, env, name);
    let value = arith::eval(&inner, &mut lookup)
        .map_err(|e| RshError::at(format!("$((...)): {e}"), span))?;
    *i = end;
    Ok(value.to_string())
}

/// Run `src` as an rsh command list and return its stdout with trailing
/// newlines removed, matching shell command-substitution semantics.
fn command_substitute(
    shell: &mut Shell,
    env: &EnvRef,
    src: &str,
    span: Span,
) -> Result<String, RshError> {
    let program = parse_program(src)
        .map_err(|e| RshError::at(format!("command substitution: {}", e.message), span))?;
    // Substitutions behave like subshells: `exit` and errors inside must not
    // terminate the parent shell. Save the parent's exit request and turn the
    // inner exit code into this command's status.
    let outer_exit = shell.exit_requested.take();
    let captured = capture_stdout(shell, |shell| shell.run_program_result(&program, env));
    let inner_exit = shell.exit_requested.take();
    shell.exit_requested = outer_exit;
    let (_value, text) = match captured {
        Ok(pair) => pair,
        Err(e) => {
            if let Some(code) = inner_exit {
                shell.last_status = code;
            }
            return Err(e);
        }
    };
    if let Some(code) = inner_exit {
        shell.last_status = code;
    }
    let _ = span;
    Ok(text.trim_end_matches('\n').to_string())
}

fn is_ident(s: &str) -> bool {
    let mut bytes = s.bytes();
    match bytes.next() {
        Some(b) if b.is_ascii_alphabetic() || b == b'_' => {}
        _ => return false,
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Evaluate `${...}` with source at `chars[start] == '$'` and
/// `chars[start + 1] == '{'`. Returns the expanded value and the index just
/// past the closing `}`.
pub(crate) fn eval_braced_param(
    shell: &mut Shell,
    env: &EnvRef,
    chars: &[char],
    start: usize,
    span: Span,
) -> Result<(String, usize), RshError> {
    let mut j = start + 2;
    while j < chars.len() && chars[j] != '}' {
        j += 1;
    }
    if j >= chars.len() {
        return Err(RshError::at("unclosed ${...}", span));
    }
    let inner: String = chars[start + 2..j].iter().collect();
    let end = j + 1;
    if inner.is_empty() {
        return Err(RshError::at("empty variable name in ${}", span));
    }
    // `${#NAME}`: length in characters.
    if let Some(rest) = inner.strip_prefix('#') {
        if !is_ident(rest) {
            return Err(RshError::at(
                format!(
                    "unsupported parameter expansion '${{{inner}}}' (only ${{#NAME}} is supported)"
                ),
                span,
            ));
        }
        let value = lookup_var(shell, env, rest).unwrap_or_default();
        return Ok((value.chars().count().to_string(), end));
    }
    // Read the variable name prefix.
    let bytes = inner.as_bytes();
    let mut n = 0usize;
    if bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        n = 1;
        while n < bytes.len() && (bytes[n].is_ascii_alphanumeric() || bytes[n] == b'_') {
            n += 1;
        }
    }
    let name = &inner[..n];
    let rest = &inner[n..];
    if name.is_empty() {
        return Err(RshError::at(
            format!("invalid parameter expansion '${{{inner}}}'"),
            span,
        ));
    }
    if rest.is_empty() {
        return match lookup_var(shell, env, name) {
            Some(v) => Ok((v, end)),
            None if shell.nounset => Err(RshError::at(format!("undefined variable: {name}"), span)),
            None => Ok((String::new(), end)),
        };
    }
    let (op, arg) = if let Some(arg) = rest.strip_prefix(":-") {
        (":-", arg)
    } else if let Some(arg) = rest.strip_prefix(":=") {
        (":=", arg)
    } else if let Some(arg) = rest.strip_prefix(":+") {
        (":+", arg)
    } else if let Some(arg) = rest.strip_prefix(":?") {
        (":?", arg)
    } else if let Some(arg) = rest.strip_prefix('-') {
        ("-", arg)
    } else if let Some(arg) = rest.strip_prefix('=') {
        ("=", arg)
    } else if let Some(arg) = rest.strip_prefix('+') {
        ("+", arg)
    } else if let Some(arg) = rest.strip_prefix('?') {
        ("?", arg)
    } else {
        return Err(RshError::at(
            format!(
                "unsupported parameter expansion '${{{inner}}}'; supported forms: ${{NAME}}, ${{#NAME}}, ${{NAME:-default}}, ${{NAME:=default}}, ${{NAME:+alt}}, ${{NAME:?msg}}"
            ),
            span,
        ));
    };
    let value = lookup_var(shell, env, name);
    let null_or_unset = match &value {
        None => true,
        Some(v) => op.starts_with(':') && v.is_empty(),
    };
    let result = match op {
        ":-" | "-" => {
            if null_or_unset {
                expand_heredoc(shell, env, arg, span)?
            } else {
                value.unwrap_or_default()
            }
        }
        ":=" | "=" => {
            if null_or_unset {
                let v = expand_heredoc(shell, env, arg, span)?;
                shell.set_var(name, Value::Str(v.clone()));
                v
            } else {
                value.unwrap_or_default()
            }
        }
        ":+" | "+" => {
            if null_or_unset {
                String::new()
            } else {
                expand_heredoc(shell, env, arg, span)?
            }
        }
        ":?" | "?" => {
            if null_or_unset {
                let msg = if arg.is_empty() {
                    "parameter null or not set".to_string()
                } else {
                    expand_heredoc(shell, env, arg, span)?
                };
                return Err(RshError::at(format!("{name}: {msg}"), span));
            }
            value.unwrap_or_default()
        }
        _ => unreachable!(),
    };
    Ok((result, end))
}

/// Evaluate `$(...)` starting at `$` (chars[*i]) and advance past `)`.
fn expand_command_subst(
    shell: &mut Shell,
    env: &EnvRef,
    chars: &[char],
    i: &mut usize,
    span: Span,
) -> Result<String, RshError> {
    let start = *i;
    let open = start + 1;
    let Some(close) = find_matching_paren(chars, open).filter(|_| chars[open] == '(') else {
        return Err(RshError::at("unclosed $(...) command substitution", span));
    };
    let inner: String = chars[open + 1..close].iter().collect();
    let out = command_substitute(shell, env, &inner, span)?;
    *i = close + 1;
    Ok(out)
}

fn expand_backtick_subst(
    shell: &mut Shell,
    env: &EnvRef,
    chars: &[char],
    i: &mut usize,
    span: Span,
) -> Result<String, RshError> {
    let open = *i;
    let Some(close) = find_closing_backtick(chars, open) else {
        return Err(RshError::at("unclosed `...` command substitution", span));
    };
    let inner: String = chars[open + 1..close].iter().collect();
    // Inside backticks, backslash escapes the next character for the inner
    // shell; undo `\$`, `` \` `` and `\\` before evaluating.
    let unescaped = inner
        .replace("\\`", "`")
        .replace("\\$", "$")
        .replace("\\\\", "\\");
    let out = command_substitute(shell, env, &unescaped, span)?;
    *i = close + 1;
    Ok(out)
}

/// Expand the inside of a double-quoted word: command substitution and
/// arithmetic are resolved first, everything else is left for
/// `Shell::interpolate_segment`.
fn expand_double_inner(
    shell: &mut Shell,
    env: &EnvRef,
    inner: &str,
    span: Span,
) -> Result<String, RshError> {
    let chars: Vec<char> = inner.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            out.push(ch);
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            if chars.get(i + 2) == Some(&'(') {
                out.push_str(&expand_arithmetic(shell, env, &chars, &mut i, span)?);
            } else {
                out.push_str(&expand_command_subst(shell, env, &chars, &mut i, span)?);
            }
            continue;
        }
        if ch == '`' {
            out.push_str(&expand_backtick_subst(shell, env, &chars, &mut i, span)?);
            continue;
        }
        out.push(ch);
        i += 1;
    }
    Ok(out)
}

/// Expand one shell word without globbing.
pub fn expand_word(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
) -> Result<ExpandedWord, RshError> {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut glob = false;
    let mut split = false;
    let mut i = 0usize;

    // Tilde expansion only applies to an unquoted leading `~` or `~/...`.
    if chars.first() == Some(&'~') && (chars.len() == 1 || chars.get(1) == Some(&'/')) {
        if let Ok(home) = std::env::var("HOME") {
            out.push_str(&home);
            i = 1;
        }
    }

    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '\\' => {
                if i + 1 < chars.len() {
                    let next = chars[i + 1];
                    if next != '\n' {
                        out.push(next);
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '\'' => {
                i += 1;
                let mut closed = false;
                while i < chars.len() {
                    if chars[i] == '\'' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    out.push(chars[i]);
                    i += 1;
                }
                if !closed {
                    return Err(RshError::at("unterminated single quote", span));
                }
            }
            '"' => {
                i += 1;
                let mut inner = String::new();
                let mut closed = false;
                while i < chars.len() {
                    let c = chars[i];
                    if c == '\\' && i + 1 < chars.len() {
                        inner.push(c);
                        inner.push(chars[i + 1]);
                        i += 2;
                        continue;
                    }
                    if c == '$' && chars.get(i + 1) == Some(&'(') {
                        let open = i + 1;
                        let Some(close) = find_matching_paren(&chars, open) else {
                            return Err(RshError::at("unclosed $(...) command substitution", span));
                        };
                        inner.extend(&chars[i..=close]);
                        i = close + 1;
                        continue;
                    }
                    if c == '`' {
                        let Some(close) = find_closing_backtick(&chars, i) else {
                            return Err(RshError::at("unclosed `...` command substitution", span));
                        };
                        inner.extend(&chars[i..=close]);
                        i = close + 1;
                        continue;
                    }
                    if c == '"' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    inner.push(c);
                    i += 1;
                }
                if !closed {
                    return Err(RshError::at("unterminated double quote", span));
                }
                let inner = expand_double_inner(shell, env, &inner, span)?;
                let expanded = shell.interpolate_segment(&inner, env, span, false)?;
                out.push_str(&expanded);
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                // ANSI-C quoting: `$'...'` decodes backslash escapes.
                let mut j = i + 2;
                let mut text = String::new();
                let mut closed = false;
                while j < chars.len() {
                    match chars[j] {
                        '\\' if j + 1 < chars.len() => {
                            let esc = chars[j + 1];
                            text.push(match esc {
                                'n' => '\n',
                                't' => '\t',
                                'r' => '\r',
                                'a' => '\x07',
                                'b' => '\x08',
                                'e' | 'E' => '\x1b',
                                'f' => '\x0c',
                                'v' => '\x0b',
                                '\\' => '\\',
                                '\'' => '\'',
                                '"' => '"',
                                '?' => '?',
                                other => other,
                            });
                            j += 2;
                        }
                        '\'' => {
                            closed = true;
                            j += 1;
                            break;
                        }
                        c => {
                            text.push(c);
                            j += 1;
                        }
                    }
                }
                if !closed {
                    return Err(RshError::at("unterminated $'...' string", span));
                }
                out.push_str(&text);
                i = j;
            }
            '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                let value = expand_arithmetic(shell, env, &chars, &mut i, span)?;
                out.push_str(&value);
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let value = expand_command_subst(shell, env, &chars, &mut i, span)?;
                append_unquoted_substitution(&mut out, &value, &mut split);
            }
            '`' => {
                let value = expand_backtick_subst(shell, env, &chars, &mut i, span)?;
                append_unquoted_substitution(&mut out, &value, &mut split);
            }
            '$' => {
                let expanded = expand_dollar(shell, env, &chars, &mut i, span)?;
                out.push_str(&expanded);
            }
            '*' | '?' | '[' => {
                glob = true;
                out.push(ch);
                i += 1;
            }
            _ => {
                out.push(ch);
                i += 1;
            }
        }
    }
    Ok(ExpandedWord {
        text: out,
        glob,
        split,
    })
}

/// Expand an unquoted heredoc body: variables, `$(...)`, backticks and
/// arithmetic expand, while `{...}` stays literal (heredocs often hold JSON,
/// awk or code). No word splitting is performed.
pub fn expand_heredoc(
    shell: &mut Shell,
    env: &EnvRef,
    body: &str,
    span: Span,
) -> Result<String, RshError> {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() {
            let next = chars[i + 1];
            if matches!(next, '$' | '`' | '\\') {
                out.push(next);
            } else if next != '\n' {
                out.push('\\');
                out.push(next);
            }
            i += 2;
            continue;
        }
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            if chars.get(i + 2) == Some(&'(') {
                out.push_str(&expand_arithmetic(shell, env, &chars, &mut i, span)?);
            } else {
                out.push_str(&expand_command_subst(shell, env, &chars, &mut i, span)?);
            }
            continue;
        }
        if ch == '`' {
            out.push_str(&expand_backtick_subst(shell, env, &chars, &mut i, span)?);
            continue;
        }
        if ch == '$' {
            let next = chars.get(i + 1).copied();
            match next {
                Some('?') => {
                    out.push_str(&shell.last_status.to_string());
                    i += 2;
                    continue;
                }
                Some('$') => {
                    out.push_str(&std::process::id().to_string());
                    i += 2;
                    continue;
                }
                Some('{') => {
                    let (value, end) = eval_braced_param(shell, env, &chars, i, span)?;
                    out.push_str(&value);
                    i = end;
                    continue;
                }
                Some(c) if c.is_ascii_alphabetic() || c == '_' => {
                    let mut j = i + 2;
                    while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                        j += 1;
                    }
                    let name: String = chars[i + 1..j].iter().collect();
                    out.push_str(&lookup_var(shell, env, &name).unwrap_or_default());
                    i = j;
                    continue;
                }
                _ => {}
            }
        }
        out.push(ch);
        i += 1;
    }
    Ok(out)
}

/// Append an unquoted substitution result: whitespace splits it into words
/// (marked with `SPLIT_MARK` for `expand_word_to_args`).
fn append_unquoted_substitution(out: &mut String, value: &str, split: &mut bool) {
    *split = true;
    for (n, word) in value.split_whitespace().enumerate() {
        if n > 0 {
            out.push(SPLIT_MARK);
        }
        out.push_str(word);
    }
}

/// Expand `$...` at chars[*i] (which is `$`) and advance *i past it.
fn expand_dollar(
    shell: &mut Shell,
    env: &EnvRef,
    chars: &[char],
    i: &mut usize,
    span: Span,
) -> Result<String, RshError> {
    let start = *i;
    let next = chars.get(start + 1).copied();
    match next {
        Some('?') => {
            *i = start + 2;
            Ok(shell.last_status.to_string())
        }
        Some('$') => {
            *i = start + 2;
            Ok(std::process::id().to_string())
        }
        Some('{') => {
            let (value, end) = eval_braced_param(shell, env, chars, start, span)?;
            *i = end;
            Ok(value)
        }
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            let mut j = start + 2;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let name: String = chars[start + 1..j].iter().collect();
            *i = j;
            match lookup_var(shell, env, &name) {
                Some(v) => Ok(v),
                None if shell.nounset => {
                    Err(RshError::at(format!("undefined variable: {name}"), span))
                }
                None => Ok(String::new()),
            }
        }
        _ => {
            *i = start + 1;
            Ok("$".into())
        }
    }
}

fn glob_expand(pattern: &str) -> Option<Vec<String>> {
    let options = MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: true,
    };
    if let Ok(paths) = glob_with(pattern, options) {
        let mut matches: Vec<String> = paths
            .filter_map(Result::ok)
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        if !matches.is_empty() {
            matches.sort();
            return Some(matches);
        }
    }
    None
}

/// Expand a word for command arguments, applying word splitting and
/// globbing. One source word may expand to several arguments.
pub fn expand_word_to_args(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
) -> Result<Vec<String>, RshError> {
    let word = expand_word(shell, env, raw, span)?;
    let segments: Vec<String> = if word.split {
        word.text
            .split(SPLIT_MARK)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        vec![word.text]
    };
    let mut args = Vec::new();
    for segment in segments {
        if word.glob && segment.contains(['*', '?', '[']) {
            if let Some(matches) = glob_expand(&segment) {
                args.extend(matches);
                continue;
            }
        }
        args.push(segment);
    }
    Ok(args)
}

/// Expand a redirection target (no globbing).
pub fn expand_target(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
) -> Result<String, RshError> {
    Ok(expand_word(shell, env, raw, span)?.text)
}

/// Split a simple alias value into words for alias expansion. Falls back to
/// whitespace splitting when the value is not a plain single-stage command.
pub fn alias_words(value: &str) -> Vec<String> {
    match crate::lang::cmdline::parse_command_line(value) {
        Ok(line) if line.items.len() == 1 && line.items[0].pipeline.stages.len() == 1 => {
            match &line.items[0].pipeline.stages[0] {
                crate::lang::ast::Stage::Command(cmd) if cmd.redirs.is_empty() => {
                    cmd.words.iter().map(|w| w.raw.clone()).collect()
                }
                _ => value.split_whitespace().map(str::to_string).collect(),
            }
        }
        _ => value.split_whitespace().map(str::to_string).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::value::Env;

    fn expand(raw: &str) -> ExpandedWord {
        let mut shell = Shell::new(false);
        let env = Env::root();
        expand_word(&mut shell, &env, raw, Span::default()).unwrap()
    }

    #[test]
    fn quotes_escapes_and_variables() {
        assert_eq!(expand("plain").text, "plain");
        assert_eq!(expand("'a b'").text, "a b");
        assert_eq!(expand("\"a b\"").text, "a b");
        assert_eq!(expand("a\\ b").text, "a b");
        assert!(!expand("'*'").glob);
        assert!(expand("*").glob);
        assert_eq!(expand("\"$HOME\"").text, std::env::var("HOME").unwrap());
        assert_eq!(expand("$NO_SUCH_VAR_XYZ").text, "");
        assert_eq!(expand("${NO_SUCH_VAR_XYZ}end").text, "end");
        assert_eq!(expand("~").text, std::env::var("HOME").unwrap());
        assert_eq!(
            expand("~/x").text,
            format!("{}/x", std::env::var("HOME").unwrap())
        );
        assert_eq!(expand("\"~\"").text, "~");
    }

    #[test]
    fn interpolation_inside_double_quotes() {
        let mut shell = Shell::new(false);
        let env = Env::root();
        env.borrow_mut().define("name", Value::Str("rsh".into()));
        let w = expand_word(&mut shell, &env, "\"hi {name} {1 + 2}\"", Span::default()).unwrap();
        assert_eq!(w.text, "hi rsh 3");
        let w = expand_word(&mut shell, &env, "pre\"$name\"post", Span::default()).unwrap();
        assert_eq!(w.text, "prershpost");
    }

    #[test]
    fn globs_expand_unquoted_only() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["a.txt", "b.txt", "c.md", ".hidden.txt"] {
            std::fs::write(dir.path().join(f), "x").unwrap();
        }
        let mut shell = Shell::new(false);
        let env = Env::root();
        let pattern = format!("{}/*.txt", dir.path().display());
        let args = expand_word_to_args(&mut shell, &env, &pattern, Span::default()).unwrap();
        let expected: Vec<String> = ["a.txt", "b.txt"]
            .iter()
            .map(|f| dir.path().join(f).to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, expected);
        let quoted_pattern = format!("'{}/*.txt'", dir.path().display());
        let quoted =
            expand_word_to_args(&mut shell, &env, &quoted_pattern, Span::default()).unwrap();
        assert_eq!(quoted, [format!("{}/*.txt", dir.path().display())]);
        let none_pattern = format!("{}/*.nope", dir.path().display());
        let none = expand_word_to_args(&mut shell, &env, &none_pattern, Span::default()).unwrap();
        assert_eq!(none, [none_pattern]);
    }

    #[test]
    fn arithmetic_and_malformed_substitutions() {
        let mut shell = Shell::new(false);
        let env = Env::root();
        let w = expand_word(&mut shell, &env, "$((2 + 3 * 2))", Span::default()).unwrap();
        assert_eq!(w.text, "8");
        let w = expand_word(&mut shell, &env, "\"n=$((1+2))\"", Span::default()).unwrap();
        assert_eq!(w.text, "n=3");
        let w = expand_word(&mut shell, &env, "x$((4-1))y", Span::default()).unwrap();
        assert_eq!(w.text, "x3y");
        // Malformed forms fail loudly instead of leaking literal `$(` / `` ` ``.
        assert!(expand_word(&mut shell, &env, "$(echo", Span::default()).is_err());
        assert!(expand_word(&mut shell, &env, "`echo", Span::default()).is_err());
        assert!(expand_word(&mut shell, &env, "$((1/0))", Span::default()).is_err());
        assert!(expand_word(&mut shell, &env, "$(echo 'unterminated)", Span::default()).is_err());
        assert!(expand_word(&mut shell, &env, "$((1+))", Span::default()).is_err());
    }

    #[test]
    fn blocks_parse_to_functions() {
        let mut shell = Shell::new(false);
        let env = Env::root();
        let value = parse_block(&mut shell, &env, "{ |x| x + 1 }", Span::default())
            .unwrap()
            .unwrap();
        let out = shell.call_value(&value, vec![Value::Int(2)]).unwrap();
        assert_eq!(out.to_text(), "3");
        assert!(
            parse_block(&mut shell, &env, "word", Span::default())
                .unwrap()
                .is_none()
        );
        assert!(
            parse_block(&mut shell, &env, "{ |x| }", Span::default())
                .unwrap()
                .is_some()
        );
        assert!(parse_block(&mut shell, &env, "{ nope }", Span::default()).is_err());
    }
}
