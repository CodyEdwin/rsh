//! Hand-written lexer for the expression part of rsh.
//!
//! Command lines are tokenized separately by `cmdline` because shell words
//! have their own quoting and brace-block rules. Both share the same byte-span
//! convention so diagnostics and highlighting line up with the source.

use crate::lang::ast::Span;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Number,
    Str,
    Var,
    Ident,
    Op,
    Punct,
    Newline,
    Eof,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub kind: TokenKind,
    pub text: String,
    pub span: Span,
}

impl Token {
    pub fn is_punct(&self, p: &str) -> bool {
        self.kind == TokenKind::Punct && self.text == p
    }

    pub fn is_op(&self, op: &str) -> bool {
        self.kind == TokenKind::Op && self.text == op
    }

    pub fn is_ident(&self, name: &str) -> bool {
        self.kind == TokenKind::Ident && self.text == name
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LexError {
    pub message: String,
    pub span: Span,
    /// True when the input ended in the middle of a token, which the editor
    /// uses to decide that more input is needed rather than reporting an error.
    pub incomplete: bool,
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LexError {}

const OPERATORS: &[&str] = &[
    "**", "==", "!=", "<=", ">=", "..", "&&", "||", "+", "-", "*", "/", "%", "<", ">", "=", "!",
    "|",
];

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Tokenize expression source. An unterminated string produces an incomplete
/// error; any other bad byte is a hard error.
pub fn tokenize(src: &str) -> Result<Vec<Token>, LexError> {
    let bytes = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' => {
                i += 1;
            }
            b'\n' => {
                out.push(Token {
                    kind: TokenKind::Newline,
                    text: "\n".into(),
                    span: Span::new(i, i + 1),
                });
                i += 1;
            }
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' | b'\'' => {
                let quote = b;
                let start = i;
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => {
                            i += 2;
                        }
                        c if c == quote => {
                            i += 1;
                            closed = true;
                            break;
                        }
                        _ => i += 1,
                    }
                }
                if !closed {
                    return Err(LexError {
                        message: "unterminated string".into(),
                        span: Span::new(start, bytes.len()),
                        incomplete: true,
                    });
                }
                out.push(Token {
                    kind: TokenKind::Str,
                    text: src[start..i].to_string(),
                    span: Span::new(start, i),
                });
            }
            b'$' => {
                let start = i;
                i += 1;
                if i < bytes.len() && is_ident_start(bytes[i]) {
                    i += 1;
                    while i < bytes.len() && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                    out.push(Token {
                        kind: TokenKind::Var,
                        text: src[start..i].to_string(),
                        span: Span::new(start, i),
                    });
                } else {
                    return Err(LexError {
                        message: "expected a variable name after '$'".into(),
                        span: Span::new(start, i),
                        incomplete: i >= bytes.len(),
                    });
                }
            }
            b'0'..=b'9' => {
                let start = i;
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                // A single dot is a decimal point; two dots are the range op.
                if i + 1 < bytes.len() && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                out.push(Token {
                    kind: TokenKind::Number,
                    text: src[start..i].to_string(),
                    span: Span::new(start, i),
                });
            }
            c if is_ident_start(c) => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                out.push(Token {
                    kind: TokenKind::Ident,
                    text: src[start..i].to_string(),
                    span: Span::new(start, i),
                });
            }
            _ => {
                if let Some(op) = OPERATORS
                    .iter()
                    .filter(|op| src[i..].starts_with(**op))
                    .max_by_key(|op| op.len())
                {
                    out.push(Token {
                        kind: TokenKind::Op,
                        text: (*op).to_string(),
                        span: Span::new(i, i + op.len()),
                    });
                    i += op.len();
                } else if b"[]{}()".contains(&b) || b",.:;".contains(&b) {
                    out.push(Token {
                        kind: TokenKind::Punct,
                        text: (b as char).to_string(),
                        span: Span::new(i, i + 1),
                    });
                    i += 1;
                } else {
                    let ch = src[i..].chars().next().unwrap_or('\u{fffd}');
                    return Err(LexError {
                        message: format!("unexpected character {ch:?}"),
                        span: Span::new(i, i + ch.len_utf8()),
                        incomplete: false,
                    });
                }
            }
        }
    }
    out.push(Token {
        kind: TokenKind::Eof,
        text: String::new(),
        span: Span::new(bytes.len(), bytes.len()),
    });
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<TokenKind> {
        tokenize(src).unwrap().into_iter().map(|t| t.kind).collect()
    }

    #[test]
    fn tokenizes_expression_pieces() {
        let toks = tokenize(r#"let x = "hi {name}" + 1.5 # comment"#).unwrap();
        let texts: Vec<_> = toks
            .iter()
            .filter(|t| t.kind != TokenKind::Eof)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(texts, ["let", "x", "=", "\"hi {name}\"", "+", "1.5"]);
        assert_eq!(
            kinds("1..3"),
            [
                TokenKind::Number,
                TokenKind::Op,
                TokenKind::Number,
                TokenKind::Eof
            ]
        );
        assert_eq!(
            toks.iter().filter(|t| t.kind == TokenKind::Ident).count(),
            2
        );
    }

    #[test]
    fn operators_are_maximal_munch() {
        let toks = tokenize("a ** b <= c && d != e").unwrap();
        let ops: Vec<_> = toks
            .iter()
            .filter(|t| t.kind == TokenKind::Op)
            .map(|t| t.text.as_str())
            .collect();
        assert_eq!(ops, ["**", "<=", "&&", "!="]);
    }

    #[test]
    fn unterminated_string_is_incomplete() {
        let err = tokenize("\"hello").unwrap_err();
        assert!(err.incomplete);
        let err = tokenize("let x = 'oops").unwrap_err();
        assert!(err.incomplete);
    }

    #[test]
    fn bad_character_is_error() {
        let err = tokenize("let x = @").unwrap_err();
        assert!(!err.incomplete);
        assert!(err.message.contains('@'));
    }

    #[test]
    fn spans_are_byte_accurate_with_unicode() {
        let toks = tokenize("print(\"héllo\")").unwrap();
        let s = toks.iter().find(|t| t.kind == TokenKind::Str).unwrap();
        assert_eq!(&"print(\"héllo\")"[s.span.start..s.span.end], "\"héllo\"");
    }
}
