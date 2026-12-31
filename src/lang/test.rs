//! `test`, `[` and `[[` evaluation.
//!
//! The evaluator works on already-expanded argument words and supports the
//! common POSIX/bash subset used in shell one-liners: `!`, `&&`, `||`,
//! parentheses, file predicates, string and integer comparisons.

use std::os::unix::fs::MetadataExt;
use std::path::Path;

pub fn eval(args: &[String]) -> Result<bool, String> {
    eval_with(args, false)
}

/// `[[ ... ]]` variant: enables glob pattern matching for `==` / `!=` and
/// POSIX ERE matching for `=~`.
pub fn eval_bash(args: &[String]) -> Result<bool, String> {
    eval_bash_capture(args).map(|(value, _)| value)
}

/// Like `eval_bash`, also returning the `BASH_REMATCH` values from the last
/// `=~` evaluated (an empty vector means the regex did not match).
pub fn eval_bash_capture(args: &[String]) -> Result<(bool, Option<Vec<String>>), String> {
    let mut parser = TestParser {
        args,
        pos: 0,
        pattern: true,
        regex_captures: None,
    };
    if args.is_empty() {
        return Ok((false, None));
    }
    let value = parser.parse_or()?;
    if parser.pos < args.len() {
        return Err(format!("unexpected argument '{}'", args[parser.pos]));
    }
    Ok((value, parser.regex_captures))
}

fn eval_with(args: &[String], pattern: bool) -> Result<bool, String> {
    let mut parser = TestParser {
        args,
        pos: 0,
        pattern,
        regex_captures: None,
    };
    if args.is_empty() {
        return Ok(false);
    }
    let value = parser.parse_or()?;
    if parser.pos < args.len() {
        return Err(format!("unexpected argument '{}'", args[parser.pos]));
    }
    Ok(value)
}

struct TestParser<'a> {
    args: &'a [String],
    pos: usize,
    pattern: bool,
    regex_captures: Option<Vec<String>>,
}

impl TestParser<'_> {
    fn peek(&self) -> Option<&str> {
        self.args.get(self.pos).map(String::as_str)
    }

    fn next(&mut self) -> Option<&str> {
        let v = self.args.get(self.pos).map(String::as_str);
        if v.is_some() {
            self.pos += 1;
        }
        v
    }

    fn parse_or(&mut self) -> Result<bool, String> {
        let mut left = self.parse_and()?;
        while matches!(self.peek(), Some("||" | "-o")) {
            self.pos += 1;
            let right = self.parse_and()?;
            left = left || right;
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<bool, String> {
        let mut left = self.parse_not()?;
        while matches!(self.peek(), Some("&&" | "-a")) {
            self.pos += 1;
            let right = self.parse_not()?;
            left = left && right;
        }
        Ok(left)
    }

    fn parse_not(&mut self) -> Result<bool, String> {
        if self.peek() == Some("!") {
            self.pos += 1;
            return Ok(!self.parse_not()?);
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<bool, String> {
        let Some(tok) = self.peek().map(str::to_string) else {
            return Err("missing operand".into());
        };
        let tok = tok.as_str();
        if tok == "(" {
            self.pos += 1;
            let value = self.parse_or()?;
            if self.next() != Some(")") {
                return Err("missing ')'".into());
            }
            return Ok(value);
        }
        // Unary predicates: `-f file`, `-n str`, `-z str`, ...
        if is_unary(tok) {
            self.pos += 1;
            let Some(operand) = self.next() else {
                return Err(format!("'{tok}' needs an operand"));
            };
            return Ok(eval_unary(tok, operand));
        }
        let left = self.next().ok_or("missing operand")?.to_string();
        // Binary predicate: `left <op> right`.
        let op = self.peek().map(str::to_string);
        if let Some(op) = op {
            if is_binary(&op) {
                self.pos += 1;
                let right = self
                    .next()
                    .ok_or_else(|| format!("'{op}' needs a right operand"))?
                    .to_string();
                return eval_binary(&left, &op, &right, self.pattern, &mut self.regex_captures);
            }
        }
        // A single non-empty word is true.
        Ok(!left.is_empty())
    }
}

fn is_unary(op: &str) -> bool {
    matches!(
        op,
        "-e" | "-a"
            | "-f"
            | "-d"
            | "-r"
            | "-w"
            | "-x"
            | "-s"
            | "-L"
            | "-h"
            | "-p"
            | "-S"
            | "-b"
            | "-c"
            | "-n"
            | "-z"
            | "-t"
    )
}

fn is_binary(op: &str) -> bool {
    matches!(
        op,
        "=" | "=="
            | "!="
            | "<"
            | ">"
            | "-eq"
            | "-ne"
            | "-lt"
            | "-le"
            | "-gt"
            | "-ge"
            | "-nt"
            | "-ot"
            | "=~"
    )
}

fn eval_unary(op: &str, operand: &str) -> bool {
    let path = Path::new(operand);
    match op {
        "-n" => !operand.is_empty(),
        "-z" => operand.is_empty(),
        "-e" | "-a" => path.exists(),
        "-f" => path.is_file(),
        "-d" => path.is_dir(),
        "-s" => path.metadata().map(|m| m.len() > 0).unwrap_or(false),
        "-L" | "-h" => path
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false),
        "-r" => accessible(path, libc::R_OK),
        "-w" => accessible(path, libc::W_OK),
        "-x" => accessible(path, libc::X_OK),
        "-p" => path
            .metadata()
            .map(|m| (m.mode() & libc::S_IFMT) == libc::S_IFIFO)
            .unwrap_or(false),
        "-S" => path
            .metadata()
            .map(|m| (m.mode() & libc::S_IFMT) == libc::S_IFSOCK)
            .unwrap_or(false),
        "-b" => path
            .metadata()
            .map(|m| (m.mode() & libc::S_IFMT) == libc::S_IFBLK)
            .unwrap_or(false),
        "-c" => path
            .metadata()
            .map(|m| (m.mode() & libc::S_IFMT) == libc::S_IFCHR)
            .unwrap_or(false),
        "-t" => operand
            .trim()
            .parse::<i32>()
            .map(|fd| {
                // SAFETY: isatty has no memory-safety preconditions.
                unsafe { libc::isatty(fd) == 1 }
            })
            .unwrap_or(false),
        _ => false,
    }
}

fn accessible(path: &Path, mode: i32) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: access(2) only reads the NUL-terminated path.
    unsafe { libc::access(c.as_ptr(), mode) == 0 }
}

fn eval_binary(
    left: &str,
    op: &str,
    right: &str,
    pattern: bool,
    regex_captures: &mut Option<Vec<String>>,
) -> Result<bool, String> {
    match op {
        "=~" => {
            if !pattern {
                return Err("unknown operator '=~'".into());
            }
            match crate::lang::regex::find(right, left) {
                Ok(Some(groups)) => {
                    let mut values = Vec::with_capacity(groups.len());
                    for group in groups {
                        match group {
                            Some((start, end)) => {
                                let text = left
                                    .as_bytes()
                                    .get(start..end)
                                    .map(|b| String::from_utf8_lossy(b).into_owned())
                                    .unwrap_or_default();
                                values.push(text);
                            }
                            None => values.push(String::new()),
                        }
                    }
                    *regex_captures = Some(values);
                    Ok(true)
                }
                Ok(None) => {
                    *regex_captures = Some(Vec::new());
                    Ok(false)
                }
                Err(e) => Err(format!("regex: {e}")),
            }
        }
        "=" | "==" => {
            if pattern && right.contains(['*', '?', '[']) {
                Ok(glob::Pattern::new(right)
                    .map(|p| p.matches(left))
                    .unwrap_or(false))
            } else {
                Ok(left == right)
            }
        }
        "!=" => {
            if pattern && right.contains(['*', '?', '[']) {
                Ok(glob::Pattern::new(right)
                    .map(|p| !p.matches(left))
                    .unwrap_or(true))
            } else {
                Ok(left != right)
            }
        }
        "<" => Ok(left < right),
        ">" => Ok(left > right),
        "-nt" => Ok(mtime(left) > mtime(right)),
        "-ot" => Ok(mtime(left) < mtime(right)),
        _ => {
            let l: i64 = left
                .trim()
                .parse()
                .map_err(|_| format!("integer expression expected: '{left}'"))?;
            let r: i64 = right
                .trim()
                .parse()
                .map_err(|_| format!("integer expression expected: '{right}'"))?;
            Ok(match op {
                "-eq" => l == r,
                "-ne" => l != r,
                "-lt" => l < r,
                "-le" => l <= r,
                "-gt" => l > r,
                "-ge" => l >= r,
                _ => return Err(format!("unknown operator '{op}'")),
            })
        }
    }
}

fn mtime(path: &str) -> std::time::SystemTime {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn file_string_and_integer_tests() {
        assert!(eval(&args(&["-d", "/tmp"])).unwrap());
        assert!(!eval(&args(&["-f", "/tmp"])).unwrap());
        assert!(eval(&args(&["-n", "x"])).unwrap());
        assert!(eval(&args(&["-z", ""])).unwrap());
        assert!(eval(&args(&["a", "=", "a"])).unwrap());
        assert!(eval(&args(&["a", "!=", "b"])).unwrap());
        assert!(eval(&args(&["3", "-gt", "2"])).unwrap());
        assert!(!eval(&args(&["3", "-lt", "2"])).unwrap());
        assert!(eval(&args(&["!", "-f", "/tmp"])).unwrap());
        assert!(eval(&args(&["-d", "/tmp", "&&", "-f", "/etc/hosts"])).unwrap());
        assert!(eval(&args(&["-f", "/nope", "||", "a", "=", "a"])).unwrap());
        assert!(eval(&args(&["(", "a", "=", "b", "||", "-d", "/tmp", ")"])).unwrap());
        assert!(eval(&args(&[""])).is_ok_and(|v| !v));
        assert!(eval(&args(&["-q", "x"])).is_err());
        assert!(eval(&args(&["1", "-lt", "x"])).is_err());
    }
}
