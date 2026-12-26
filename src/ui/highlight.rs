//! Syntax highlighting for the line editor. The tokenizer is deliberately
//! error-tolerant: any half-typed input still gets sensible colours.

use nu_ansi_term::{Color, Style};
use reedline::{Highlighter, StyledText};

use crate::lang::parser::is_keyword;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HlKind {
    Default,
    Command,
    Keyword,
    Str,
    Number,
    Comment,
    Var,
    Op,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HlSegment {
    pub kind: HlKind,
    pub text: String,
}

impl HlKind {
    pub fn style(self) -> Style {
        match self {
            HlKind::Default => Style::new(),
            HlKind::Command => Style::new().fg(Color::LightBlue).bold(),
            HlKind::Keyword => Style::new().fg(Color::LightMagenta).bold(),
            HlKind::Str => Style::new().fg(Color::LightGreen),
            HlKind::Number => Style::new().fg(Color::LightYellow),
            HlKind::Comment => Style::new().fg(Color::DarkGray),
            HlKind::Var => Style::new().fg(Color::LightCyan),
            HlKind::Op => Style::new().fg(Color::LightCyan),
            HlKind::Error => Style::new().fg(Color::LightRed).bold(),
        }
    }
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Tokenize one line (or a complete buffer) into styled segments covering the
/// exact input bytes.
pub fn highlight_segments(line: &str) -> Vec<HlSegment> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut out: Vec<HlSegment> = Vec::new();
    let mut i = 0usize;
    // Start of a command: line start and after |, &&, ||, ;, &.
    let mut cmd_pos = true;
    // Inside a `{ |x| ... }` closure header pipes are not pipelines.
    let mut in_closure_header = false;

    let push = |out: &mut Vec<HlSegment>, kind: HlKind, text: &str| {
        if text.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut() {
            if last.kind == kind && kind != HlKind::Command && kind != HlKind::Keyword {
                last.text.push_str(text);
                return;
            }
        }
        out.push(HlSegment {
            kind,
            text: text.to_string(),
        });
    };

    while i < len {
        let b = bytes[i];
        match b {
            b' ' | b'\t' | b'\r' => {
                let start = i;
                while i < len && matches!(bytes[i], b' ' | b'\t' | b'\r') {
                    i += 1;
                }
                push(&mut out, HlKind::Default, &line[start..i]);
            }
            b'\n' => {
                // Newline inside a multi-line buffer starts a fresh logical line.
                push(&mut out, HlKind::Default, "\n");
                i += 1;
                cmd_pos = true;
                in_closure_header = false;
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                push(&mut out, HlKind::Comment, &line[i..]);
                break;
            }
            b'\'' | b'"' => {
                let quote = b;
                let start = i;
                i += 1;
                let mut closed = false;
                while i < len {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(len);
                        continue;
                    }
                    if bytes[i] == quote {
                        i += 1;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                push(
                    &mut out,
                    if closed { HlKind::Str } else { HlKind::Error },
                    &line[start..i],
                );
                cmd_pos = false;
            }
            b'$' => {
                let start = i;
                i += 1;
                if i < len && bytes[i] == b'{' {
                    while i < len && bytes[i] != b'}' {
                        i += 1;
                    }
                    if i < len {
                        i += 1;
                    }
                } else {
                    while i < len && is_ident_continue(bytes[i]) {
                        i += 1;
                    }
                }
                push(&mut out, HlKind::Var, &line[start..i]);
                cmd_pos = false;
            }
            b'0'..=b'9' => {
                let start = i;
                while i < len && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    i += 1;
                    while i < len && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                push(&mut out, HlKind::Number, &line[start..i]);
                cmd_pos = false;
            }
            c if is_ident_start(c) => {
                let start = i;
                i += 1;
                while i < len && is_ident_continue(bytes[i]) {
                    i += 1;
                }
                let word = &line[start..i];
                let kind = if is_keyword(word) {
                    HlKind::Keyword
                } else if cmd_pos {
                    HlKind::Command
                } else {
                    HlKind::Default
                };
                push(&mut out, kind, word);
                if kind != HlKind::Keyword {
                    cmd_pos = false;
                }
            }
            b'|' if i + 1 < len && bytes[i + 1] == b'|' => {
                push(&mut out, HlKind::Op, "||");
                i += 2;
                cmd_pos = true;
            }
            b'&' if i + 1 < len && bytes[i + 1] == b'&' => {
                push(&mut out, HlKind::Op, "&&");
                i += 2;
                cmd_pos = true;
            }
            b'|' => {
                // Inside `{ |x| ... }` the first pipes delimit closure params.
                if in_closure_header {
                    push(&mut out, HlKind::Op, "|");
                } else {
                    push(&mut out, HlKind::Op, "|");
                    cmd_pos = true;
                }
                if !in_closure_header {
                    // Heuristic: a `|` directly after `{` opens a closure header.
                    let before = line[..i].trim_end();
                    if before.ends_with('{') {
                        in_closure_header = true;
                        cmd_pos = false;
                    }
                } else {
                    in_closure_header = false;
                }
                i += 1;
            }
            b';' | b'&' => {
                // Reaching here means single `;` or `&` (&& was handled above).
                push(&mut out, HlKind::Op, &line[i..i + 1]);
                i += 1;
                cmd_pos = true;
            }
            b'{' | b'}' => {
                push(&mut out, HlKind::Default, &line[i..i + 1]);
                i += 1;
                in_closure_header = false;
            }
            b'>' | b'<' => {
                let start = i;
                i += 1;
                if i < len && bytes[i] == b'>' && b == b'>' {
                    i += 1;
                }
                push(&mut out, HlKind::Op, &line[start..i]);
                cmd_pos = false;
            }
            b'=' | b'!' | b'+' | b'-' | b'*' | b'/' | b'%' | b'(' | b')' | b'[' | b']' | b','
            | b':' | b'.' => {
                let start = i;
                i += 1;
                // Collapse two-character operators for nice styling.
                if i < len {
                    let two = &bytes[start..=i];
                    if matches!(two, b"==" | b"!=" | b"<=" | b">=" | b"**" | b".." | b"->") {
                        i += 1;
                    }
                }
                push(&mut out, HlKind::Op, &line[start..i]);
            }
            _ => {
                // Consume one UTF-8 character unchanged.
                let ch = line[i..].chars().next().unwrap_or('?');
                let end = i + ch.len_utf8();
                push(&mut out, HlKind::Default, &line[i..end]);
                i = end;
                cmd_pos = false;
            }
        }
    }
    out
}

/// Reedline highlighter backed by the rsh error-tolerant tokenizer.
#[derive(Default)]
pub struct RshHighlighter;

impl Highlighter for RshHighlighter {
    fn highlight(&self, line: &str, _cursor: usize) -> StyledText {
        let mut styled = StyledText::new();
        for seg in highlight_segments(line) {
            styled.push((seg.kind.style(), seg.text));
        }
        styled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds_for(src: &str) -> Vec<(HlKind, String)> {
        highlight_segments(src)
            .into_iter()
            .filter(|s| !s.text.trim().is_empty())
            .map(|s| (s.kind, s.text))
            .collect()
    }

    #[test]
    fn segments_cover_the_input_exactly() {
        for src in [
            "let x = 1 + 2",
            "ls -la | grep foo",
            "echo \"hi\" # comment",
            "where { |f| \"os-release\" in f }",
            "unterminated \"string",
            "",
            "héllo λ",
        ] {
            let joined: String = highlight_segments(src)
                .into_iter()
                .map(|s| s.text)
                .collect();
            assert_eq!(joined, src, "segments must reproduce {src:?}");
        }
    }

    #[test]
    fn highlights_language_pieces() {
        let segs = kinds_for("let x = 1 + \"hi\" # c");
        assert_eq!(segs[0], (HlKind::Keyword, "let".into()));
        assert!(segs.iter().any(|(k, t)| *k == HlKind::Number && t == "1"));
        assert!(segs.iter().any(|(k, t)| *k == HlKind::Str && t == "\"hi\""));
        assert!(
            segs.iter()
                .any(|(k, t)| *k == HlKind::Comment && t == "# c")
        );
        assert!(segs.iter().any(|(k, t)| *k == HlKind::Op && t == "+"));
    }

    #[test]
    fn colors_commands_after_pipes_and_logical_ops() {
        let segs = kinds_for("ls -la | grep foo && echo done");
        let cmds: Vec<&str> = segs
            .iter()
            .filter(|(k, _)| *k == HlKind::Command)
            .map(|(_, t)| t.as_str())
            .collect();
        assert_eq!(cmds, ["ls", "grep", "echo"]);
        assert!(segs.iter().any(|(k, t)| *k == HlKind::Op && t == "|"));
        assert!(segs.iter().any(|(k, t)| *k == HlKind::Op && t == "&&"));
        // Adjacent default text (the space before the argument) is coalesced.
        assert!(
            segs.iter()
                .any(|(k, t)| *k == HlKind::Default && t.trim() == "foo")
        );
    }

    #[test]
    fn variables_and_unterminated_strings() {
        let segs = kinds_for("echo $HOME ${USER}");
        let vars: Vec<&str> = segs
            .iter()
            .filter(|(k, _)| *k == HlKind::Var)
            .map(|(_, t)| t.as_str())
            .collect();
        assert_eq!(vars, ["$HOME", "${USER}"]);
        let segs = kinds_for("echo \"oops");
        assert!(segs.iter().any(|(k, _)| *k == HlKind::Error));
    }

    #[test]
    fn closure_parameter_is_not_colored_as_command() {
        let segs = kinds_for("where { |f| f == \"x\" }");
        let cmds: Vec<&str> = segs
            .iter()
            .filter(|(k, _)| *k == HlKind::Command)
            .map(|(_, t)| t.as_str())
            .collect();
        assert_eq!(cmds, ["where"]);
        assert!(segs.iter().any(|(k, t)| *k == HlKind::Default && t == "f"));
    }

    #[test]
    fn highlighter_produces_styled_text() {
        let styled = RshHighlighter.highlight("let x = 1", 0);
        assert!(!styled.buffer.is_empty());
        let rendered: String = styled.buffer.iter().map(|(_, t)| t.as_str()).collect();
        assert_eq!(rendered, "let x = 1");
    }
}
