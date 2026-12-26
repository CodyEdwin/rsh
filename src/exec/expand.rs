//! Shell-word expansion for command arguments and redirection targets.
//!
//! Supported: single/double quotes, backslash escapes, `$NAME`, `${NAME}`,
//! `$?`, `$$`, `{expr}` inside double quotes, tilde expansion and globbing of
//! unquoted `*`, `?` and `[...]` patterns. A variable's value is never
//! word-split (zsh/fish behaviour), which avoids a whole class of bugs.

use glob::{MatchOptions, glob_with};

use crate::lang::ast::Span;
use crate::lang::parser::parse_expression;
use crate::lang::value::{EnvRef, RshError, Value};
use crate::shell::Shell;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandedWord {
    pub text: String,
    /// An unquoted glob character appeared in the source word.
    pub glob: bool,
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
                let expanded = shell.interpolate_segment(&inner, env, span, false)?;
                out.push_str(&expanded);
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
    Ok(ExpandedWord { text: out, glob })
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
            let mut j = start + 2;
            while j < chars.len() && chars[j] != '}' {
                j += 1;
            }
            if j >= chars.len() {
                return Err(RshError::at("unclosed ${...}", span));
            }
            let name: String = chars[start + 2..j].iter().collect();
            *i = j + 1;
            if name.is_empty() {
                return Err(RshError::at("empty variable name in ${}", span));
            }
            Ok(lookup_var(shell, env, &name).unwrap_or_default())
        }
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {
            let mut j = start + 2;
            while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                j += 1;
            }
            let name: String = chars[start + 1..j].iter().collect();
            *i = j;
            Ok(lookup_var(shell, env, &name).unwrap_or_default())
        }
        _ => {
            *i = start + 1;
            Ok("$".into())
        }
    }
}

/// Expand a word for command arguments, applying globbing. One source word may
/// expand to several arguments.
pub fn expand_word_to_args(
    shell: &mut Shell,
    env: &EnvRef,
    raw: &str,
    span: Span,
) -> Result<Vec<String>, RshError> {
    let word = expand_word(shell, env, raw, span)?;
    if word.glob && word.text.contains(['*', '?', '[']) {
        let options = MatchOptions {
            case_sensitive: true,
            require_literal_separator: true,
            require_literal_leading_dot: true,
        };
        if let Ok(paths) = glob_with(&word.text, options) {
            let mut matches: Vec<String> = paths
                .filter_map(Result::ok)
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            if !matches.is_empty() {
                matches.sort();
                return Ok(matches);
            }
        }
    }
    Ok(vec![word.text])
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
