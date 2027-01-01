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
    /// A quoted array `"${arr[@]}"` appeared: keep empty elements when splitting.
    pub preserve_empty: bool,
    /// Per-character (aligned with `text.chars()`) flag: this character is a
    /// glob metacharacter produced by an unquoted context, so it may take part
    /// in pathname expansion. `*` from `"*"`, `\*`, `'*'` or a quoted expansion
    /// is left `false` and stays literal.
    glob_active: Vec<bool>,
}

/// Push `text` into the output buffer and extend the per-character glob mask
/// with `active` for each character.
fn push_text(out: &mut String, mask: &mut Vec<bool>, text: &str, active: bool) {
    out.push_str(text);
    mask.extend(std::iter::repeat_n(active, text.chars().count()));
}

/// Push a single character with an explicit glob-eligibility flag.
fn push_char(out: &mut String, mask: &mut Vec<bool>, ch: char, active: bool) {
    out.push(ch);
    mask.push(active);
}

/// Push a word-splitting marker: one character, never glob-eligible.
fn push_split_mark(out: &mut String, mask: &mut Vec<bool>) {
    push_char(out, mask, SPLIT_MARK, false);
}

/// Escape a literal glob metacharacter for the `glob` crate, which has no
/// backslash escape (`*` -> `[*]`, and so on).
fn escape_glob_char(ch: char) -> String {
    match ch {
        '*' | '?' | '[' | ']' => format!("[{ch}]"),
        other => other.to_string(),
    }
}

fn lookup_var(shell: &Shell, env: &EnvRef, name: &str) -> Option<String> {
    if name == "BASHPID" {
        return Some(std::process::id().to_string());
    }
    if name == "LINENO" {
        return Some(shell.current_line.to_string());
    }
    if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
        let idx: usize = name.parse().ok()?;
        if idx == 0 {
            return Some(shell.arg0.clone());
        }
        return shell.positional.get(idx - 1).cloned();
    }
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

/// Index of the `}` matching the `${` at `open` (where `chars[open] == '{'`),
/// honoring nested braces and quotes inside the expansion.
fn find_matching_brace_char(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escape = false;
    let mut j = open;
    while j < chars.len() {
        let c = chars[j];
        if let Some(q) = quote {
            if escape {
                escape = false;
            } else if c == '\\' && q != '\'' {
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
            '{' => depth += 1,
            '}' => {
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

/// Index of the `)` matching the `(` at `open`, honouring quotes and nested
/// parentheses, substitutions, heredocs and case patterns. Used for `$(...)`.
fn find_matching_paren(chars: &[char], open: usize) -> Option<usize> {
    let text: String = chars.iter().collect();
    let byte_open: usize = chars[..open].iter().map(|c| c.len_utf8()).sum();
    let byte_close = crate::lang::cmdline::find_matching_paren(&text, byte_open)?;
    Some(text[..byte_close].chars().count())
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
/// Index just past the final `))` of the `$((...))` starting at `start`.
fn find_arith_end(chars: &[char], start: usize) -> Option<usize> {
    let expr_start = start + 3;
    let mut depth = 2i32;
    let mut j = expr_start;
    while j < chars.len() {
        match chars[j] {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    if j == 0 || chars[j - 1] != ')' {
                        return None;
                    }
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn eval_arith_inner(
    shell: &mut Shell,
    env: &EnvRef,
    inner: &str,
    span: Span,
) -> Result<String, RshError> {
    let value = eval_arithmetic_text(shell, env, inner, span)?;
    Ok(value.to_string())
}

/// Evaluate an arithmetic expression (array subscripts, slice offsets, etc.).
pub(crate) fn eval_arithmetic_text(
    shell: &mut Shell,
    env: &EnvRef,
    inner: &str,
    span: Span,
) -> Result<i64, RshError> {
    // Expand command/arithmetic substitutions and ${...} inside the arithmetic
    // first: `$(( $(echo 2) + 3 ))`, `$((1 + $((2*3))))`, `$(( ${x} + 1 ))`.
    let expanded_inner = expand_arith_substitutions(shell, env, inner, span)?;
    let mut lookup = |name: &str| lookup_var(shell, env, name);
    arith::eval(&expanded_inner, &mut lookup)
        .map_err(|e| RshError::at(format!("$((...)): {e}"), span))
}

fn expand_arithmetic(
    shell: &mut Shell,
    env: &EnvRef,
    chars: &[char],
    i: &mut usize,
    span: Span,
) -> Result<String, RshError> {
    let start = *i;
    let expr_start = start + 3;
    let Some(end) = find_arith_end(chars, start) else {
        return Err(RshError::at("unclosed $((...))", span));
    };
    let inner: String = chars[expr_start..end - 2].iter().collect();
    let value = eval_arith_inner(shell, env, &inner, span)?;
    *i = end;
    Ok(value)
}

fn expand_arith_substitutions(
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
        if ch == '$' && chars.get(i + 1) == Some(&'{') {
            let (value, end) = eval_braced_param(shell, env, &chars, i, span)?;
            out.push_str(&value);
            i = end;
            continue;
        }
        if ch == '$' && chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') {
            let Some(end) = find_arith_end(&chars, i) else {
                return Err(RshError::at("unclosed $((...))", span));
            };
            let nested: String = chars[i + 3..end - 2].iter().collect();
            out.push_str(&eval_arith_inner(shell, env, &nested, span)?);
            i = end;
            continue;
        }
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            out.push_str(&expand_command_subst(shell, env, &chars, &mut i, span)?);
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

/// Run `src` as an rsh command list and return its stdout with trailing
/// newlines removed, matching shell command-substitution semantics.
fn command_substitute(
    shell: &mut Shell,
    env: &EnvRef,
    src: &str,
    span: Span,
) -> Result<String, RshError> {
    // bash reports `$LINENO` inside `$(...)` relative to the line of the
    // enclosing statement (`current_line`, which for assignments is the end
    // line), with leading blank lines inside the substitution ignored.
    let leading_newlines = src.bytes().take_while(|b| *b == b'\n').count();
    let base_line = shell.current_line.saturating_sub(leading_newlines).max(1);
    let program = crate::lang::parser::parse_program_at(src, base_line)
        .map_err(|e| RshError::at(format!("command substitution: {}", e.message), span))?;
    let saved_line = shell.current_line;
    // Substitutions behave like subshells: `exit` and errors inside must not
    // terminate the parent shell. Save the parent's exit request and turn the
    // inner exit code into this command's status.
    let outer_exit = shell.exit_requested.take();
    let captured = capture_stdout(shell, |shell| shell.run_program_result(&program, env));
    let inner_exit = shell.exit_requested.take();
    shell.exit_requested = outer_exit;
    shell.current_line = saved_line;
    // The substitution ran in-process, so the inner program left its status in
    // `shell.last_status`; record it before anything else touches it. An
    // enclosing assignment turns this into `$?` (bash: `X=$(false)` is 1,
    // while a plain `false; X=1` is 0).
    let inner_status = inner_exit.unwrap_or(shell.last_status);
    shell.last_subst_status = Some(inner_status);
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

fn glob_matches(pattern: &str, text: &str) -> bool {
    match glob::Pattern::new(pattern) {
        Ok(p) => p.matches(text),
        Err(_) => pattern == text,
    }
}

fn char_boundaries(s: &str) -> Vec<usize> {
    let mut v: Vec<usize> = s.char_indices().map(|(i, _)| i).collect();
    v.push(s.len());
    v
}

/// The operator, scope and `end` index for a `${v^^}`-style transform.
struct CaseModify<'a> {
    op: &'a str,
    all: bool,
    arg: &'a str,
    end: usize,
}

/// `${v^}`, `${v^^}`, `${v,}`, `${v,,}`: bash's case transforms. Without a
/// pattern only the first character is changed; with a doubled operator, or a
/// `[pat]` pattern, every matching character is. `${v^^pat}` restricts the
/// transform to characters matching `pat` (bash treats the pattern as a set).
fn case_modify(
    shell: &mut Shell,
    env: &EnvRef,
    name_value: &Option<String>,
    name: &str,
    span: Span,
    spec: CaseModify<'_>,
) -> Result<(String, usize), RshError> {
    let CaseModify { op, all, arg, end } = spec;
    if name_value.is_none() && shell.nounset {
        return Err(RshError::at(format!("undefined variable: {name}"), span));
    }
    let value = name_value.clone().unwrap_or_default();
    // The argument is either empty (transform everything) or a `[pat]`
    // character set limiting which characters change.
    let pattern = if arg.is_empty() {
        None
    } else if let Some(inner) = arg.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        Some(expand_word_inner(shell, env, inner, span, false)?.text)
    } else {
        Some(expand_word_inner(shell, env, arg, span, false)?.text)
    };
    let mut out = String::with_capacity(value.len());
    let mut changed_one = false;
    for ch in value.chars() {
        let eligible = match &pattern {
            None => true,
            Some(p) => char_matches_set(p, ch),
        };
        let apply = eligible && (all || !changed_one);
        let mapped = if apply {
            changed_one = true;
            if op.starts_with('^') {
                ch.to_uppercase().next().unwrap_or(ch)
            } else {
                ch.to_lowercase().next().unwrap_or(ch)
            }
        } else {
            ch
        };
        out.push(mapped);
    }
    Ok((out, end))
}

/// Does a single character match a bash pattern set (`[pat]` contents)?
fn char_matches_set(pattern: &str, ch: char) -> bool {
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    for candidate in pattern.chars() {
        let mut b = [0u8; 4];
        let c = candidate.encode_utf8(&mut b);
        if c == s {
            return true;
        }
        let bracket = format!("[{candidate}]");
        if glob_matches(&bracket, s) {
            return true;
        }
    }
    false
}

/// `${v@Q}`/`${v@U}`/`${v@L}`/`${v@u}`/`${v@E}`/`${v@A}`: bash's parameter
/// transformation operators.
fn transform_param(
    shell: &mut Shell,
    env: &EnvRef,
    name_value: &Option<String>,
    name: &str,
    span: Span,
    op: &str,
    end: usize,
) -> Result<(String, usize), RshError> {
    if name_value.is_none() && shell.nounset {
        return Err(RshError::at(format!("undefined variable: {name}"), span));
    }
    let value = name_value.clone().unwrap_or_default();
    match op {
        // Quote the value the way bash would re-read it: single quotes, with
        // an embedded single quote escaped as `'\''`.
        "Q" => Ok((bash_quote(&value), end)),
        "U" => Ok((value.to_uppercase(), end)),
        "L" => Ok((value.to_lowercase(), end)),
        "u" => {
            let mut chars = value.chars();
            let out = match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            };
            Ok((out, end))
        }
        // `${v@E}` expands backslash escapes in the value.
        "E" => Ok((unescape_backslashes(shell, env, &value), end)),
        // `${v@A}` renders the assignment that recreates the variable.
        "A" => Ok((format!("{name}={}", bash_quote(&value)), end)),
        // `${v@P}`: the value as a prompt string (rsh keeps it literal).
        "P" => Ok((value, end)),
        // `${v@a}`: the variable's attributes (rsh tracks only export).
        "a" => Ok((
            if shell.is_exported(name) {
                "x".to_string()
            } else {
                String::new()
            },
            end,
        )),
        other => Err(RshError::at(
            format!(
                "unsupported parameter transformation '${{{name}@{other}}}'; supported: @Q, @U, @L, @u, @E, @A, @P, @a (or use `bash -c` for the rest)"
            ),
            span,
        )),
    }
}

/// Quote a string the way bash's `${v@Q}` does: wrap in single quotes and
/// escape an embedded single quote as `'\''`.
fn bash_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// Expand C-style backslash escapes (`${v@E}`).
fn unescape_backslashes(_shell: &mut Shell, _env: &EnvRef, value: &str) -> String {
    // bash's `${v@E}` expands the value as if it were a `$'...'` string:
    // `\n`, `\t`, `\\`, `\xHH`, and so on.
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len());
    let mut j = 0;
    while j < chars.len() {
        if chars[j] == '\\' && j + 1 < chars.len() {
            j = decode_ansi_c_escape(&chars, j, &mut out);
        } else {
            out.push(chars[j]);
            j += 1;
        }
    }
    out
}

fn remove_prefix_pattern(value: &str, pattern: &str, longest: bool) -> String {
    let bounds = char_boundaries(value);
    let iter: Box<dyn Iterator<Item = usize>> = if longest {
        Box::new(bounds.iter().rev().copied())
    } else {
        Box::new(bounds.iter().copied())
    };
    for k in iter {
        if glob_matches(pattern, &value[..k]) {
            return value[k..].to_string();
        }
    }
    value.to_string()
}

fn remove_suffix_pattern(value: &str, pattern: &str, longest: bool) -> String {
    let bounds = char_boundaries(value);
    let iter: Box<dyn Iterator<Item = usize>> = if longest {
        Box::new(bounds.iter().copied())
    } else {
        Box::new(bounds.iter().rev().copied())
    };
    for k in iter {
        if glob_matches(pattern, &value[k..]) {
            return value[..k].to_string();
        }
    }
    value.to_string()
}

/// Leftmost-longest glob match of `pattern` in `value` at or after byte
/// offset `from`. Returns byte range (start, end).
fn find_glob_match(value: &str, pattern: &str, from: usize) -> Option<(usize, usize)> {
    if pattern.is_empty() {
        return None;
    }
    let bounds = char_boundaries(value);
    for &start in bounds.iter().filter(|&&s| s >= from) {
        for &end in bounds.iter().rev() {
            if end < start {
                continue;
            }
            if glob_matches(pattern, &value[start..end]) {
                return Some((start, end));
            }
        }
    }
    None
}

/// Split a replacement spec at the first unescaped `/` outside quotes.
fn split_replacement_spec(spec: &str) -> (&str, &str) {
    let bytes = spec.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && q == b'"' {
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
            b'/' => return (&spec[..i], &spec[i + 1..]),
            _ => {}
        }
        i += 1;
    }
    (spec, "")
}

fn eval_expansion_arith(
    shell: &mut Shell,
    env: &EnvRef,
    expr: &str,
    span: Span,
) -> Result<i64, RshError> {
    let mut lookup = |name: &str| lookup_var(shell, env, name);
    arith::eval(expr, &mut lookup).map_err(|e| RshError::at(format!("arithmetic: {e}"), span))
}

fn substring_expansion(
    shell: &mut Shell,
    env: &EnvRef,
    value: &str,
    spec: &str,
    span: Span,
) -> Result<String, RshError> {
    let chars: Vec<char> = value.chars().collect();
    let (off_expr, len_expr) = match spec.split_once(':') {
        Some((a, b)) => (a, Some(b)),
        None => (spec, None),
    };
    let offset = eval_expansion_arith(shell, env, off_expr, span)?;
    let start = if offset < 0 {
        (chars.len() as i64 + offset).max(0)
    } else {
        offset.min(chars.len() as i64)
    } as usize;
    let end = match len_expr {
        Some(expr) => {
            let len = eval_expansion_arith(shell, env, expr, span)?;
            if len < 0 {
                (chars.len() as i64 + len).max(start as i64) as usize
            } else {
                start.saturating_add(len as usize)
            }
        }
        None => chars.len(),
    }
    .min(chars.len());
    Ok(chars[start..end.max(start)].iter().collect())
}

fn replace_expansion(
    value: &str,
    pattern: &str,
    replacement: &str,
    all: bool,
    anchor_start: bool,
    anchor_end: bool,
) -> String {
    if pattern.is_empty() {
        return value.to_string();
    }
    if anchor_start {
        let bounds = char_boundaries(value);
        for &k in bounds.iter().rev() {
            if glob_matches(pattern, &value[..k]) {
                return format!("{replacement}{}", &value[k..]);
            }
        }
        return value.to_string();
    }
    if anchor_end {
        let bounds = char_boundaries(value);
        for &k in bounds.iter() {
            if glob_matches(pattern, &value[k..]) {
                return format!("{}{replacement}", &value[..k]);
            }
        }
        return value.to_string();
    }
    if !all {
        if let Some((s, e)) = find_glob_match(value, pattern, 0) {
            return format!("{}{replacement}{}", &value[..s], &value[e..]);
        }
        return value.to_string();
    }
    let mut out = String::new();
    let mut pos = 0usize;
    while let Some((s, e)) = find_glob_match(value, pattern, pos) {
        out.push_str(&value[pos..s]);
        out.push_str(replacement);
        if e == s {
            // Zero-length match: copy one char and continue to avoid looping.
            if let Some(ch) = value[e..].chars().next() {
                out.push(ch);
                pos = e + ch.len_utf8();
            } else {
                pos = e;
                break;
            }
        } else {
            pos = e;
        }
    }
    out.push_str(&value[pos..]);
    out
}

/// Split a leading `[subscript]` from the rest of a `${...}` body, honoring
/// quotes and nested brackets inside the subscript. Returns `(subscript, rest)`.
fn split_subscript_rest(s: &str) -> Option<(&str, &str)> {
    if !s.starts_with('[') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut j = 1usize;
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
        return None;
    }
    Some((&s[1..j - 1], &s[j..]))
}

/// Join array elements for `${arr[@]}` (marker-separated for word splitting)
/// or `${arr[*]}` (joined with the first IFS character, default space).
fn array_join(shell: &mut Shell, env: &EnvRef, items: &[String], at: bool) -> String {
    if at {
        if items.is_empty() {
            return String::new();
        }
        return items.join(&SPLIT_MARK.to_string());
    }
    let sep = env
        .borrow()
        .get("IFS")
        .map(|v| v.to_text().chars().next().unwrap_or(' '))
        .unwrap_or(' ');
    let _ = shell;
    if items.is_empty() {
        String::new()
    } else {
        items.join(&sep.to_string())
    }
}

/// True when `text` is exactly an empty `${arr[@]}` / `${arr[*]}` (or
/// `${!arr[@]}` keys) expansion. Used to make an empty quoted array expand to
/// zero arguments while `"[${arr[@]}]"` still yields one literal argument.
fn whole_array_at_is_empty(shell: &mut Shell, env: &EnvRef, text: &str) -> bool {
    let t = text.trim();
    if !t.starts_with("${") || !t.ends_with('}') {
        return false;
    }
    let inner = &t[2..t.len() - 1];
    if inner.starts_with('#') {
        return false;
    }
    let inner = inner.strip_prefix('!').unwrap_or(inner);
    let Some(open) = inner.find('[') else {
        return false;
    };
    let base = &inner[..open];
    let Some((sub, after)) = split_subscript_rest(&inner[open..]) else {
        return false;
    };
    if !after.is_empty() || (sub != "@" && sub != "*") {
        return false;
    }
    let _ = shell;
    match env.borrow().get(base) {
        Some(v) => crate::lang::arrays::len(&v) == 0,
        None => true,
    }
}

/// Slice array elements for `${arr[@]:offset[:length]}`.
///
/// Indexed arrays slice by **index** (bash: `${a[*]:2}` keeps elements whose
/// index is at least 2, so sparse arrays are not compacted first), while other
/// values slice positionally over their element list.
fn slice_array_items(
    shell: &mut Shell,
    env: &EnvRef,
    value: Option<&Value>,
    items: &[String],
    spec: &str,
    span: Span,
) -> Result<Vec<String>, RshError> {
    let (off_raw, len_raw) = match spec.split_once(':') {
        Some((a, b)) => (a, Some(b)),
        None => (spec, None),
    };
    let offset = if off_raw.trim().is_empty() {
        0
    } else {
        eval_arithmetic_text(shell, env, off_raw.trim(), span)?
    };
    let count = match len_raw {
        Some(raw) if !raw.trim().is_empty() => {
            let n = eval_arithmetic_text(shell, env, raw.trim(), span)?;
            if n < 0 {
                return Err(RshError::at(format!("{n}: substring expression < 0"), span));
            }
            Some(n as usize)
        }
        _ => None,
    };
    if let Some(Value::Array(slots)) = value {
        let slots = slots.borrow();
        let max = slots
            .iter()
            .rposition(|slot| slot.is_some())
            .map(|i| i as i64)
            .unwrap_or(-1);
        let start = if offset < 0 {
            (max + 1 + offset).max(0)
        } else {
            offset
        };
        let mut out: Vec<String> = Vec::new();
        for (idx, slot) in slots.iter().enumerate() {
            if (idx as i64) < start {
                continue;
            }
            let Some(text) = slot else { continue };
            if count.is_some_and(|n| out.len() >= n) {
                break;
            }
            out.push(text.clone());
        }
        return Ok(out);
    }
    let len = items.len() as i64;
    let start = if offset < 0 {
        (len + offset).max(0)
    } else {
        offset.min(len)
    } as usize;
    let end = match count {
        Some(n) => start.saturating_add(n).min(items.len()),
        None => items.len(),
    };
    Ok(items[start..end.max(start)].to_vec())
}

/// Split `NAME[index]` into `(NAME, index)` when the name is an identifier.
#[allow(dead_code)]
fn split_subscript(s: &str) -> Option<(&str, &str)> {
    let open = s.find('[')?;
    if !s.ends_with(']') {
        return None;
    }
    let name = &s[..open];
    if !is_ident(name) {
        return None;
    }
    Some((name, &s[open + 1..s.len() - 1]))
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
    let Some(j) = find_matching_brace_char(chars, start + 1) else {
        return Err(RshError::at("unclosed ${...}", span));
    };
    let inner: String = chars[start + 2..j].iter().collect();
    let end = j + 1;
    if inner.is_empty() {
        return Err(RshError::at("empty variable name in ${}", span));
    }
    // `${@}`, `${*}`, `${#}`.
    if inner == "#" {
        return Ok((shell.positional.len().to_string(), end));
    }
    if inner == "@" || inner == "*" {
        return Ok((positional_joined(shell), end));
    }
    if inner == "-" {
        return Ok((shell.option_flags(), end));
    }
    // `${#NAME}` / `${#1}` / `${#NAME[@]}` / `${#NAME[0]}`.
    if let Some(rest) = inner.strip_prefix('#') {
        if let Some(open) = rest.find('[') {
            let base = &rest[..open];
            if let Some((subscript, after)) = split_subscript_rest(&rest[open..]) {
                if after.is_empty() {
                    if subscript == "@" || subscript == "*" {
                        let count = env
                            .borrow()
                            .get(base)
                            .map(|v| crate::lang::arrays::len(&v))
                            .unwrap_or(0);
                        return Ok((count.to_string(), end));
                    }
                    let elem = crate::lang::arrays::get_element(shell, env, base, subscript, span)?;
                    return Ok((elem.unwrap_or_default().chars().count().to_string(), end));
                }
            }
        }
        let value = if rest.chars().all(|c| c.is_ascii_digit()) && !rest.is_empty() {
            let index: usize = rest.parse().unwrap_or(0);
            positional_at(shell, index)
        } else if is_ident(rest) {
            lookup_var(shell, env, rest).unwrap_or_default()
        } else {
            return Err(RshError::at(
                format!(
                    "unsupported parameter expansion '${{{inner}}}' (only ${{#NAME}} and ${{#N}} are supported)"
                ),
                span,
            ));
        };
        return Ok((value.chars().count().to_string(), end));
    }
    // `${!NAME[@]}` / `${!NAME[*]}`: array indices or associative keys.
    if let Some(rest) = inner.strip_prefix('!') {
        if let Some(open) = rest.find('[') {
            let base = &rest[..open];
            if let Some((subscript, after)) = split_subscript_rest(&rest[open..]) {
                if after.is_empty() && (subscript == "@" || subscript == "*") {
                    let keys = env
                        .borrow()
                        .get(base)
                        .map(|v| crate::lang::arrays::keys(&v))
                        .unwrap_or_default();
                    return Ok((array_join(shell, env, &keys, subscript == "@"), end));
                }
            }
        }
    }
    // Read the parameter name: either NAME or a positional index (`$1`,
    // `${10}`, `${1:-default}` ...).
    let bytes = inner.as_bytes();
    let mut n = 0usize;
    let name_value: Option<String>;
    let mut positional_index: Option<usize> = None;
    if bytes.first().is_some_and(|b| b.is_ascii_digit()) {
        while n < bytes.len() && bytes[n].is_ascii_digit() {
            n += 1;
        }
        let index: usize = inner[..n].parse().unwrap_or(0);
        positional_index = Some(index);
        name_value = if index == 0 {
            Some(shell.arg0.clone())
        } else {
            shell.positional.get(index - 1).cloned()
        };
    } else if bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        n = 1;
        while n < bytes.len() && (bytes[n].is_ascii_alphanumeric() || bytes[n] == b'_') {
            n += 1;
        }
        name_value = lookup_var(shell, env, &inner[..n]);
    } else {
        return Err(RshError::at(
            format!("invalid parameter expansion '${{{inner}}}'"),
            span,
        ));
    }
    let name = &inner[..n];
    let mut name_value = name_value;
    let mut rest = &inner[n..];
    if let Some((subscript, after)) = split_subscript_rest(rest) {
        if subscript == "@" || subscript == "*" {
            let at = subscript == "@";
            let value = env.borrow().get(name);
            let items = match &value {
                Some(v) => crate::lang::arrays::elements(v),
                None => lookup_var(shell, env, name)
                    .map(|s| vec![s])
                    .unwrap_or_default(),
            };
            if let Some(spec) = after.strip_prefix(':') {
                if !spec.starts_with(['-', '=', '+', '?']) {
                    let sliced = slice_array_items(shell, env, value.as_ref(), &items, spec, span)?;
                    return Ok((array_join(shell, env, &sliced, at), end));
                }
            }
            if let Some(spec) = after.strip_prefix('/') {
                let (all, spec) = if let Some(rest) = spec.strip_prefix('/') {
                    (true, rest)
                } else {
                    (false, spec)
                };
                let (pat_raw, rep_raw) = split_replacement_spec(spec);
                let pattern = expand_word_inner(shell, env, pat_raw, span, false)?.text;
                let replacement = expand_word_inner(shell, env, rep_raw, span, false)?.text;
                let replaced: Vec<String> = items
                    .iter()
                    .map(|item| replace_expansion(item, &pattern, &replacement, all, false, false))
                    .collect();
                return Ok((array_join(shell, env, &replaced, at), end));
            }
            // Pattern removal per element: ${arr[@]#pat}, ${arr[@]%%pat}.
            for (prefix, kind) in [("%%", 's'), ("%", 's'), ("##", 'p'), ("#", 'p')] {
                if let Some(arg) = after.strip_prefix(prefix) {
                    let pattern = expand_word_inner(shell, env, arg, span, false)?.text;
                    let longest = prefix.len() == 2;
                    let out: Vec<String> = items
                        .iter()
                        .map(|item| {
                            if kind == 'p' {
                                remove_prefix_pattern(item, &pattern, longest)
                            } else {
                                remove_suffix_pattern(item, &pattern, longest)
                            }
                        })
                        .collect();
                    return Ok((array_join(shell, env, &out, at), end));
                }
            }
            // Default/alternate on the whole array: `${arr[@]:-x}` is x only
            // when there are no elements at all (bash semantics).
            for (op, colon) in [(":-", true), (":+", true), ("-", false), ("+", false)] {
                if let Some(arg) = after.strip_prefix(op) {
                    let empty =
                        items.is_empty() || (colon && items.len() == 1 && items[0].is_empty());
                    let use_arg = if op.ends_with('+') { !empty } else { empty };
                    if !use_arg {
                        return Ok((array_join(shell, env, &items, at), end));
                    }
                    let value = expand_word_inner(shell, env, arg, span, false)?.text;
                    return Ok((value, end));
                }
            }
            if !after.is_empty() {
                return Err(RshError::at(
                    format!(
                        "unsupported array expansion '${{{inner}}}'; supported: ${{{name}[@]}}, ${{{name}[i]}}, ${{{name}[@]:off[:len]}}, ${{{name}[@]/pat/rep}}, ${{{name}[@]#pat}}, ${{{name}[@]%pat}}"
                    ),
                    span,
                ));
            }
            return Ok((array_join(shell, env, &items, at), end));
        }
        name_value = crate::lang::arrays::get_element(shell, env, name, subscript, span)?;
        rest = after;
    }
    if rest.is_empty() {
        return match name_value {
            Some(v) => Ok((v, end)),
            None if shell.nounset => Err(RshError::at(format!("undefined variable: {name}"), span)),
            None => Ok((String::new(), end)),
        };
    }
    let expand_arg = |shell: &mut Shell, arg: &str| -> Result<String, RshError> {
        Ok(expand_word_inner(shell, env, arg, span, false)?.text)
    };
    // Case modification: `${v^}`, `${v^^}`, `${v,}`, `${v,,}` with an optional
    // character-set pattern.
    for (op, all) in [("^^", true), (",,", true), ("^", false), (",", false)] {
        if let Some(arg) = rest.strip_prefix(op) {
            return case_modify(
                shell,
                env,
                &name_value,
                name,
                span,
                CaseModify { op, all, arg, end },
            );
        }
    }
    // Transformation operators: `${v@Q}`, `${v@U}`, `${v@L}`, `${v@u}`,
    // `${v@E}`, `${v@A}`, `${v@P}`, `${v@a}`.
    if let Some(spec) = rest.strip_prefix('@')
        && spec.len() == 1
    {
        return transform_param(shell, env, &name_value, name, span, spec, end);
    }
    // Pattern removal: %%/%, ##/#.
    for (prefix, kind) in [("%%", 's'), ("%", 's'), ("##", 'p'), ("#", 'p')] {
        if let Some(arg) = rest.strip_prefix(prefix) {
            if name_value.is_none() && shell.nounset {
                return Err(RshError::at(format!("undefined variable: {name}"), span));
            }
            let value = name_value.unwrap_or_default();
            let pattern = expand_arg(shell, arg)?;
            let longest = prefix.len() == 2;
            let out = if kind == 'p' {
                remove_prefix_pattern(&value, &pattern, longest)
            } else {
                remove_suffix_pattern(&value, &pattern, longest)
            };
            return Ok((out, end));
        }
    }
    // Substring: ${v:offset[:length]}; `:-` etc. were matched above? They
    // start with ':' too, so exclude their operator prefixes.
    if let Some(spec) = rest.strip_prefix(':') {
        if !spec.starts_with(['-', '=', '+', '?']) {
            if name_value.is_none() && shell.nounset {
                return Err(RshError::at(format!("undefined variable: {name}"), span));
            }
            let value = name_value.unwrap_or_default();
            let out = substring_expansion(shell, env, &value, spec, span)?;
            return Ok((out, end));
        }
    }
    // Replacement: ${v/pat/rep}, ${v//pat/rep}, ${v/#pat/rep},
    // ${v/%pat/rep}.
    if let Some(spec) = rest.strip_prefix('/') {
        if name_value.is_none() && shell.nounset {
            return Err(RshError::at(format!("undefined variable: {name}"), span));
        }
        let value = name_value.unwrap_or_default();
        let (all, spec) = if let Some(rest) = spec.strip_prefix('/') {
            (true, rest)
        } else {
            (false, spec)
        };
        let (pat_raw, rep_raw) = split_replacement_spec(spec);
        let (anchor_start, anchor_end, pat_raw) = if let Some(p) = pat_raw.strip_prefix('#') {
            (true, false, p)
        } else if let Some(p) = pat_raw.strip_prefix('%') {
            (false, true, p)
        } else {
            (false, false, pat_raw)
        };
        let pattern = expand_arg(shell, pat_raw)?;
        let replacement = expand_arg(shell, rep_raw)?;
        let out = replace_expansion(
            &value,
            &pattern,
            &replacement,
            all,
            anchor_start,
            anchor_end,
        );
        return Ok((out, end));
    }
    // Multi-character `@` specs (e.g. `${v@XY}`) reach here and are reported
    // by `transform_param` as unsupported.
    if let Some(op) = rest.strip_prefix('@') {
        return transform_param(shell, env, &name_value, name, span, op, end);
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
                "unsupported parameter expansion '${{{inner}}}'; supported: ${{NAME}}, ${{#NAME}}, ${{NAME:-default}}, ${{NAME:=default}}, ${{NAME:+alt}}, ${{NAME:?msg}}, ${{NAME#pat}}, ${{NAME##pat}}, ${{NAME%pat}}, ${{NAME%%pat}}, ${{NAME:off[:len]}}, ${{NAME/pat/rep}}, ${{NAME//pat/rep}}"
            ),
            span,
        ));
    };
    let value = name_value;
    let null_or_unset = match &value {
        None => true,
        Some(v) => op.starts_with(':') && v.is_empty(),
    };
    let result = match op {
        ":-" | "-" => {
            if null_or_unset {
                expand_arg(shell, arg)?
            } else {
                value.unwrap_or_default()
            }
        }
        ":=" | "=" => {
            if null_or_unset {
                let v = expand_arg(shell, arg)?;
                if let Some(index) = positional_index {
                    if index == 0 {
                        shell.arg0 = v.clone();
                    } else {
                        while shell.positional.len() < index {
                            shell.positional.push(String::new());
                        }
                        shell.positional[index - 1] = v.clone();
                    }
                } else {
                    shell.set_var(name, Value::Str(v.clone()));
                }
                v
            } else {
                value.unwrap_or_default()
            }
        }
        ":+" | "+" => {
            if null_or_unset {
                String::new()
            } else {
                expand_arg(shell, arg)?
            }
        }
        ":?" | "?" => {
            if null_or_unset {
                let msg = if arg.is_empty() {
                    "parameter null or not set".to_string()
                } else {
                    expand_arg(shell, arg)?
                };
                return Err(RshError::at(format!("{name}: {msg}"), span));
            }
            value.unwrap_or_default()
        }
        _ => unreachable!(),
    };
    Ok((result, end))
}

/// Evaluate `<(cmd)` / `>(cmd)` starting at `<` or `>` (chars[*i]) and advance
/// past the closing `)`. Returns the `/dev/fd/N` path handed to the command;
/// the descriptor is kept in `shell.proc_substs` until the pipeline finishes.
fn expand_process_subst(
    shell: &mut Shell,
    env: &EnvRef,
    chars: &[char],
    i: &mut usize,
    span: Span,
) -> Result<String, RshError> {
    use std::os::fd::AsRawFd;
    let start = *i;
    let is_input = chars[start] == '<';
    let open = start + 1;
    let Some(close) = find_matching_paren(chars, open).filter(|_| chars.get(open) == Some(&'('))
    else {
        return Err(RshError::at("unclosed process substitution", span));
    };
    let inner: String = chars[open + 1..close].iter().collect();
    let program = parse_program(&inner)
        .map_err(|e| RshError::at(format!("process substitution: {}", e.message), span))?;
    if program.stmts.is_empty() {
        return Err(RshError::at(
            "empty process substitution: expected a command inside '<( ... )'",
            span,
        ));
    }
    if !std::path::Path::new("/dev/fd").exists() {
        return Err(RshError::at(
            "process substitution requires /dev/fd (Linux procfs)",
            span,
        ));
    }
    let (read_end, write_end) = nix::unistd::pipe2(nix::fcntl::OFlag::O_CLOEXEC)
        .map_err(|e| RshError::at(format!("process substitution pipe: {e}"), span))?;
    let (parent_fd, child_io) = if is_input {
        // `<(...)`: child's stdout writes into the pipe, parent exposes read.
        (
            read_end,
            crate::exec::StageIo {
                stdin: None,
                stdout: Some(write_end),
                stderr: None,
            },
        )
    } else {
        // `>(...)`: parent exposes write, child reads from the pipe.
        (
            write_end,
            crate::exec::StageIo {
                stdin: Some(read_end),
                stdout: None,
                stderr: None,
            },
        )
    };
    let raw = parent_fd.as_raw_fd();
    // The command that receives `/dev/fd/N` is usually an external process;
    // clear CLOEXEC so it inherits the descriptor. cleanup closes it later.
    nix::fcntl::fcntl(
        &parent_fd,
        nix::fcntl::FcntlArg::F_SETFD(nix::fcntl::FdFlag::empty()),
    )
    .map_err(|e| RshError::at(format!("process substitution fd: {e}"), span))?;
    let pid = crate::exec::subshell::spawn_subshell(shell, env, &program, child_io, None)
        .map_err(|e| RshError::at(format!("process substitution: {}", e.message), span))?;
    shell.proc_substs.push(parent_fd);
    shell.proc_subst_pids.push(pid);
    *i = close + 1;
    Ok(format!("/dev/fd/{raw}"))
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

/// Decode one backslash escape inside `$'...'` starting at `chars[j] == '\\'`
/// and return the index after the escape. Supports the common bash ANSI-C
/// forms including `\xHH`, `\uHHHH`, `\UHHHHHHHH`, octal `\NNN` and `\cX`.
fn decode_ansi_c_escape(chars: &[char], j: usize, out: &mut String) -> usize {
    let len = chars.len();
    let esc = chars[j + 1];
    let simple = |c: char| Some(c);
    let mapped = match esc {
        'n' => simple('\n'),
        't' => simple('\t'),
        'r' => simple('\r'),
        'a' => simple('\x07'),
        'b' => simple('\x08'),
        'e' | 'E' => simple('\x1b'),
        'f' => simple('\x0c'),
        'v' => simple('\x0b'),
        '\\' => simple('\\'),
        '\'' => simple('\''),
        '"' => simple('"'),
        '?' => simple('?'),
        _ => None,
    };
    if let Some(c) = mapped {
        out.push(c);
        return j + 2;
    }
    if esc == 'c' && j + 2 < len {
        let c = chars[j + 2];
        let ctrl = if c == '?' {
            '\x7f'
        } else {
            char::from_u32((c as u32) & 0x1f).unwrap_or(c)
        };
        out.push(ctrl);
        return j + 3;
    }
    let radix_end = match esc {
        'x' => 2,
        'u' => 4,
        'U' => 8,
        _ => 0,
    };
    if radix_end > 0 {
        let mut k = j + 2;
        let mut value: u32 = 0;
        let mut digits = 0;
        while k < len && digits < radix_end {
            let Some(d) = chars[k].to_digit(16) else {
                break;
            };
            value = value.saturating_mul(16).saturating_add(d);
            k += 1;
            digits += 1;
        }
        if digits == 0 {
            // Unknown escape: keep the backslash and letter literally.
            out.push('\\');
            out.push(esc);
            return j + 2;
        }
        if esc == 'x' {
            // `\xHH` is a byte value.
            out.push(char::from_u32(value & 0xff).unwrap_or('\u{fffd}'));
        } else {
            out.push(char::from_u32(value).unwrap_or('\u{fffd}'));
        }
        return k;
    }
    if ('0'..='7').contains(&esc) {
        let mut k = j + 1;
        let mut value: u32 = 0;
        let mut digits = 0;
        while k < len && digits < 3 {
            let Some(d) = chars[k].to_digit(8) else { break };
            value = value * 8 + d;
            k += 1;
            digits += 1;
        }
        out.push(char::from_u32(value & 0xff).unwrap_or('\u{fffd}'));
        return k;
    }
    // Unknown escape: preserve it like bash does.
    out.push('\\');
    out.push(esc);
    j + 2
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

/// Expand one shell word without globbing. Unquoted command substitutions are
/// marked for word splitting (used for command arguments).
pub fn expand_word(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
) -> Result<ExpandedWord, RshError> {
    expand_word_inner(shell, env, raw, span, true)
}

/// Shared word expander. `split_substitutions` is false for assignment values
/// and redirection targets, where bash does not word-split or glob the result.
fn expand_word_inner(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
    split_substitutions: bool,
) -> Result<ExpandedWord, RshError> {
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::new();
    let mut mask: Vec<bool> = Vec::new();
    let mut split = false;
    let mut preserve_empty = false;
    let mut i = 0usize;

    // Tilde expansion only applies to an unquoted leading `~` or `~/...`.
    if chars.first() == Some(&'~') && (chars.len() == 1 || chars.get(1) == Some(&'/')) {
        if let Ok(home) = std::env::var("HOME") {
            // The home path is a literal path, never a glob pattern.
            push_text(&mut out, &mut mask, &home, false);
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
                        // A backslash-escaped character is quoted: never a glob.
                        push_char(&mut out, &mut mask, next, false);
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
                    push_char(&mut out, &mut mask, chars[i], false);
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
                    if c == '$' && chars.get(i + 1) == Some(&'{') {
                        // Keep nested quotes inside `${...}` from closing the
                        // surrounding double quote (`"${a:-"x y"}"`).
                        let Some(end) = find_matching_brace_char(&chars, i + 1) else {
                            return Err(RshError::at("unclosed ${...}", span));
                        };
                        inner.extend(&chars[i..=end]);
                        i = end + 1;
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
                if inner == "$@" {
                    // `"$@"` expands to one argument per positional parameter.
                    if split_substitutions {
                        for (n, arg) in shell.positional.iter().enumerate() {
                            if n > 0 {
                                push_split_mark(&mut out, &mut mask);
                            }
                            push_text(&mut out, &mut mask, arg, false);
                        }
                        split = true;
                    } else {
                        push_text(&mut out, &mut mask, &positional_joined(shell), false);
                    }
                    continue;
                }
                if whole_array_at_is_empty(shell, env, &inner) {
                    split = true;
                    continue;
                }
                let inner = expand_double_inner(shell, env, &inner, span)?;
                let expanded = shell.interpolate_segment(&inner, env, span, false)?;
                if expanded.contains(SPLIT_MARK) {
                    split = true;
                    preserve_empty = true;
                }
                push_text(&mut out, &mut mask, &expanded, false);
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                // ANSI-C quoting: `$'...'` decodes backslash escapes.
                let mut j = i + 2;
                let mut text = String::new();
                let mut closed = false;
                while j < chars.len() {
                    match chars[j] {
                        '\\' if j + 1 < chars.len() => {
                            j = decode_ansi_c_escape(&chars, j, &mut text);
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
                // ANSI-C quotes are quoted text: metacharacters stay literal.
                push_text(&mut out, &mut mask, &text, false);
                i = j;
            }
            '$' if chars.get(i + 1) == Some(&'(') && chars.get(i + 2) == Some(&'(') => {
                let value = expand_arithmetic(shell, env, &chars, &mut i, span)?;
                push_text(&mut out, &mut mask, &value, true);
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let value = expand_command_subst(shell, env, &chars, &mut i, span)?;
                if split_substitutions {
                    append_unquoted_substitution(&mut out, &mut mask, &value, &mut split);
                } else {
                    push_text(&mut out, &mut mask, &value, false);
                }
            }
            '`' => {
                let value = expand_backtick_subst(shell, env, &chars, &mut i, span)?;
                if split_substitutions {
                    append_unquoted_substitution(&mut out, &mut mask, &value, &mut split);
                } else {
                    push_text(&mut out, &mut mask, &value, false);
                }
            }
            '$' => {
                let tail_src: String = chars[i..].iter().collect();
                let whole = tail_src.trim();
                let mut consumed = false;
                if whole.starts_with("${") && whole.ends_with('}') {
                    if let Some(close) = whole.find('}') {
                        if close + 1 == whole.len()
                            && whole_array_at_is_empty(shell, env, &whole[..=close])
                        {
                            // Advance past the expansion and mark split so an
                            // empty `${arr[@]}` produces zero arguments.
                            if let Some(end_idx) = find_matching_brace_char(&chars, i + 1) {
                                i = end_idx + 1;
                            }
                            split = true;
                            consumed = true;
                        }
                    }
                }
                if !consumed {
                    let expanded = expand_dollar(shell, env, &chars, &mut i, span)?;
                    if expanded.contains(SPLIT_MARK) {
                        split = true;
                    }
                    // Unquoted `$var` results are eligible for pathname
                    // expansion, matching bash (`G='*.txt'; echo $G`).
                    push_text(&mut out, &mut mask, &expanded, true);
                }
            }
            '<' | '>' if chars.get(i + 1) == Some(&'(') => {
                let path = expand_process_subst(shell, env, &chars, &mut i, span)?;
                push_text(&mut out, &mut mask, &path, false);
            }
            '*' | '?' | '[' => {
                // A literal unquoted metacharacter is glob-eligible.
                push_char(&mut out, &mut mask, ch, true);
                i += 1;
            }
            _ => {
                // Any other unquoted literal is also glob-eligible so bracket
                // ranges (`[a-z]`, closing `]`) keep working.
                push_char(&mut out, &mut mask, ch, true);
                i += 1;
            }
        }
    }
    let glob = out
        .chars()
        .zip(mask.iter())
        .any(|(c, active)| *active && matches!(c, '*' | '?' | '['));
    Ok(ExpandedWord {
        text: out,
        glob,
        split,
        preserve_empty,
        glob_active: mask,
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
                    out.push_str(&shell.shell_pid.to_string());
                    i += 2;
                    continue;
                }
                Some('#') => {
                    out.push_str(&shell.positional.len().to_string());
                    i += 2;
                    continue;
                }
                Some('!') => {
                    out.push_str(
                        &shell
                            .last_bg_pid
                            .map(|pid| pid.to_string())
                            .unwrap_or_default(),
                    );
                    i += 2;
                    continue;
                }
                Some('@') | Some('*') => {
                    out.push_str(&positional_joined(shell));
                    i += 2;
                    continue;
                }
                Some(c @ '0'..='9') => {
                    out.push_str(&positional_at(shell, (c as u8 - b'0') as usize));
                    i += 2;
                    continue;
                }
                Some('{') => {
                    let (value, end) = eval_braced_param(shell, env, &chars, i, span)?;
                    out.push_str(&value);
                    i = end;
                    continue;
                }
                Some('-') => {
                    out.push_str(&shell.option_flags());
                    i += 2;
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
fn append_unquoted_substitution(
    out: &mut String,
    mask: &mut Vec<bool>,
    value: &str,
    split: &mut bool,
) {
    *split = true;
    for (n, word) in value.split_whitespace().enumerate() {
        if n > 0 {
            push_split_mark(out, mask);
        }
        // Unquoted command substitution results are word-split *and* eligible
        // for pathname expansion, matching bash (`echo $(echo '*.txt')`).
        push_text(out, mask, word, true);
    }
}

/// Expand `$...` at chars[*i] (which is `$`) and advance *i past it.
fn positional_at(shell: &Shell, index: usize) -> String {
    if index == 0 {
        shell.arg0.clone()
    } else {
        shell.positional.get(index - 1).cloned().unwrap_or_default()
    }
}

fn positional_joined(shell: &Shell) -> String {
    shell.positional.join(" ")
}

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
            Ok(shell.shell_pid.to_string())
        }
        Some('#') => {
            *i = start + 2;
            Ok(shell.positional.len().to_string())
        }
        Some('!') => {
            *i = start + 2;
            Ok(shell
                .last_bg_pid
                .map(|pid| pid.to_string())
                .unwrap_or_default())
        }
        Some('@') | Some('*') => {
            *i = start + 2;
            Ok(positional_joined(shell))
        }
        Some(c @ '0'..='9') => {
            let index = (c as u8 - b'0') as usize;
            if shell.nounset && index > shell.positional.len() {
                return Err(RshError::at(format!("undefined variable: ${index}"), span));
            }
            *i = start + 2;
            Ok(positional_at(shell, index))
        }
        Some('{') => {
            let (value, end) = eval_braced_param(shell, env, chars, start, span)?;
            *i = end;
            Ok(value)
        }
        Some('-') => {
            *i = start + 2;
            Ok(shell.option_flags())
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

/// Build the glob pattern for a segment: metacharacters whose mask entry is
/// active stay wildcards, quoted/escaped ones are replaced by their literal
/// character class (`[*]`, `[?]`, `[[]`).
fn build_glob_pattern(segment: &str, mask: &[bool]) -> String {
    let mut pattern = String::new();
    for (idx, ch) in segment.chars().enumerate() {
        let active = mask.get(idx).copied().unwrap_or(false);
        if active && matches!(ch, '*' | '?' | '[' | ']') {
            pattern.push(ch);
        } else {
            pattern.push_str(&escape_glob_char(ch));
        }
    }
    pattern
}

/// Pathname expansion over a segment whose quoted metacharacters stay literal.
fn glob_expand_masked(segment: &str, mask: &[bool]) -> Option<Vec<String>> {
    let pattern = build_glob_pattern(segment, mask);
    glob_expand(&pattern)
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
    // Split `text` into arguments while keeping the per-character glob mask
    // aligned with each segment (SPLIT_MARK characters are one char each).
    let mut segments: Vec<(String, Vec<bool>)> = Vec::new();
    if !word.split {
        // No word splitting: the whole (possibly empty) expansion is exactly
        // one argument, so `""` and `${UNSET:-}` still produce a word.
        segments.push((word.text.clone(), word.glob_active.clone()));
    } else {
        let chars: Vec<char> = word.text.chars().collect();
        let mut cur_text = String::new();
        let mut cur_mask: Vec<bool> = Vec::new();
        for (idx, ch) in chars.iter().enumerate() {
            let active = word.glob_active.get(idx).copied().unwrap_or(false);
            if *ch == SPLIT_MARK {
                let keep = word.preserve_empty || !cur_text.is_empty();
                if keep {
                    segments.push((std::mem::take(&mut cur_text), std::mem::take(&mut cur_mask)));
                } else {
                    cur_text.clear();
                    cur_mask.clear();
                }
                continue;
            }
            cur_text.push(*ch);
            cur_mask.push(active);
        }
        if !cur_text.is_empty() || word.preserve_empty {
            segments.push((cur_text, cur_mask));
        }
    }
    let noglob = shell.noglob;
    let mut args: Vec<String> = Vec::new();
    for (segment, mask) in segments {
        if !noglob && mask.iter().any(|a| *a) && segment.contains(['*', '?', '[']) {
            if let Some(matches) = glob_expand_masked(&segment, &mask) {
                args.extend(matches);
                continue;
            }
        }
        args.push(segment);
    }
    Ok(args)
}

/// Expand a redirection target or assignment value (no globbing and no word
/// splitting of command substitution results, matching shell semantics).
pub fn expand_target(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
) -> Result<String, RshError> {
    let text = expand_word_inner(shell, env, raw, span, false)?.text;
    if text.contains(SPLIT_MARK) {
        Ok(text.replace(SPLIT_MARK, " "))
    } else {
        Ok(text)
    }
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
    fn glob_metacharacters_from_expansion_globs_but_quoted_ones_do_not() {
        let dir = tempfile::tempdir().unwrap();
        for f in ["a.txt", "b.txt", "c.log"] {
            std::fs::write(dir.path().join(f), "x").unwrap();
        }
        let mut shell = Shell::new(false);
        let env = Env::root();
        env.borrow_mut()
            .define("PAT", Value::Str(format!("{}/*.txt", dir.path().display())));
        let expected: Vec<String> = ["a.txt", "b.txt"]
            .iter()
            .map(|f| dir.path().join(f).to_string_lossy().into_owned())
            .collect();
        // Unquoted `$PAT` globs its metacharacters (bash: `G='*.txt'; echo $G`).
        let args = expand_word_to_args(&mut shell, &env, "$PAT", Span::default()).unwrap();
        assert_eq!(args, expected);
        // `"$PAT"` stays literal.
        let quoted = expand_word_to_args(&mut shell, &env, "\"$PAT\"", Span::default()).unwrap();
        assert_eq!(quoted, [format!("{}/*.txt", dir.path().display())]);
        // `set -f` disables pathname expansion for expansion-produced globs too.
        shell.noglob = true;
        let noglob = expand_word_to_args(&mut shell, &env, "$PAT", Span::default()).unwrap();
        assert_eq!(noglob, [format!("{}/*.txt", dir.path().display())]);
        shell.noglob = false;
        // A literal `*` stays a wildcard next to a quoted segment.
        let mixed = expand_word_to_args(
            &mut shell,
            &env,
            &format!("{}/'*.log'", dir.path().display()),
            Span::default(),
        )
        .unwrap();
        assert_eq!(mixed, [format!("{}/*.log", dir.path().display())]);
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
