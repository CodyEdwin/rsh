//! Parser for command lines: shell words, block arguments, pipes, `&&`/`||`,
//! background `&` and redirections.

use crate::lang::ast::*;
use crate::lang::parser::{ParseError, find_matching_brace, parse_expression};

/// A pipeline stage is an rsh expression only for unambiguous expression
/// syntax: a call/index/field on a name (`ls("/etc")`, `xs[0]`), a grouping,
/// a list/map/closure literal. Bare `true`/`false`/numbers in command position
/// stay commands so `false && ...` has shell exit-status semantics.
fn stage_is_expression(seg: &str) -> bool {
    // `! cmd` (bang + whitespace) is pipeline negation, not logical-not.
    let bytes = seg.as_bytes();
    if bytes.first() == Some(&b'!') && bytes.get(1).is_some_and(|b| b.is_ascii_whitespace()) {
        return false;
    }
    crate::lang::parser::looks_like_expression(seg)
}

enum Piece {
    Word(Word),
    Redir(RedirKind),
}

fn err(message: impl Into<String>, span: Span, incomplete: bool) -> ParseError {
    ParseError {
        message: message.into(),
        span,
        incomplete,
    }
}

/// Parse one command-line statement (everything after top-level `;` splitting).
pub fn parse_command_line(src: &str) -> Result<CommandLine, ParseError> {
    let (head, heredocs) = crate::lang::posix::extract_heredocs(src)?;
    let mut heredocs: std::collections::VecDeque<crate::lang::posix::Heredoc> =
        heredocs.into_iter().collect();
    let src = head;
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut items: Vec<CommandItem> = Vec::new();
    let mut stages: Vec<Stage> = Vec::new();
    let mut pending_connector = Connector::Always;
    let mut stage_start = 0usize;
    let mut last_sep_op = false;
    let mut quote: Option<u8> = None;
    let mut escape = false;
    let mut comment = false;
    let mut in_double_bracket = false;
    let mut depth = 0i32;
    let mut i = 0usize;

    macro_rules! finish_stage {
        ($end:expr) => {{
            let seg = src[stage_start..$end].trim();
            if seg.is_empty() {
                return Err(err(
                    "expected a command",
                    Span::new(stage_start, $end),
                    true,
                ));
            }
            stages.push(parse_stage(seg, &mut heredocs)?);
        }};
    }
    macro_rules! finish_item {
        ($bg:expr) => {{
            if !stages.is_empty() {
                let negated = take_pipeline_negation(&mut stages)?;
                items.push(CommandItem {
                    connector: pending_connector,
                    pipeline: Pipeline {
                        stages: std::mem::take(&mut stages),
                        negated,
                    },
                    background: $bg,
                });
            }
        }};
    }

    while i < len {
        let b = bytes[i];
        if comment {
            if b == b'\n' {
                comment = false;
            }
            i += 1;
            continue;
        }
        if let Some(q) = quote {
            if q == b'"' && !escape && b == b'$' && bytes.get(i + 1) == Some(&b'{') {
                if let Some(end) = skip_braced_param(bytes, i) {
                    i = end;
                    continue;
                }
                return Err(err("unclosed ${...}", Span::new(i, len), true));
            }
            if q == b'"' && !escape && b == b'$' && bytes.get(i + 1) == Some(&b'(') {
                if let Some(end) = skip_dollar_paren(bytes, i) {
                    i = end;
                    continue;
                }
                return Err(err(
                    "unclosed $(...) command substitution",
                    Span::new(i, len),
                    true,
                ));
            }
            if q == b'"' && !escape && b == b'`' {
                if let Some(end) = skip_backtick(bytes, i) {
                    i = end;
                    continue;
                }
                return Err(err(
                    "unclosed `...` command substitution",
                    Span::new(i, len),
                    true,
                ));
            }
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
        if in_double_bracket {
            // `[[ ... ]]` is one command: &&, ||, ;, | inside are test
            // operators, not shell separators.
            if b == b']' && bytes.get(i + 1) == Some(&b']') {
                in_double_bracket = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        match b {
            b'\\' => {
                i += 2;
            }
            b'`' => {
                if let Some(end) = skip_backtick(bytes, i) {
                    i = end;
                } else {
                    return Err(err(
                        "unclosed `...` command substitution",
                        Span::new(i, len),
                        true,
                    ));
                }
            }
            b'$' if bytes.get(i + 1) == Some(&b'(') => {
                if let Some(end) = skip_dollar_paren(bytes, i) {
                    i = end;
                } else {
                    return Err(err(
                        "unclosed $(...) command substitution",
                        Span::new(i, len),
                        true,
                    ));
                }
            }
            b'\'' | b'"' => {
                quote = Some(b);
                i += 1;
            }
            b'#' if i == 0 || bytes[i - 1].is_ascii_whitespace() => {
                comment = true;
                i += 1;
            }
            b'[' if bytes.get(i + 1) == Some(&b'[')
                && (i == 0 || bytes[i - 1].is_ascii_whitespace()) =>
            {
                in_double_bracket = true;
                i += 2;
            }
            b'{' | b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b')' | b']' => {
                depth -= 1;
                i += 1;
            }
            b'|' if depth <= 0 => {
                if bytes.get(i + 1) == Some(&b'|') {
                    // logical OR
                    finish_stage!(i);
                    finish_item!(false);
                    pending_connector = Connector::Or;
                    stage_start = i + 2;
                    last_sep_op = true;
                    i += 2;
                } else {
                    finish_stage!(i);
                    stage_start = i + 1;
                    last_sep_op = true;
                    i += 1;
                }
            }
            b'>' if bytes.get(i + 1) == Some(&b'&') => {
                // `2>&1` / `>&2`: the `&` is not a background separator.
                i += 2;
            }
            b'&' if depth <= 0 && bytes.get(i + 1) == Some(&b'>') => {
                // `&> file` / `&>> file`: combined stdout+stderr redirect.
                i += 2;
            }
            b'&' if depth <= 0 => {
                if bytes.get(i + 1) == Some(&b'&') {
                    finish_stage!(i);
                    finish_item!(false);
                    pending_connector = Connector::And;
                    stage_start = i + 2;
                    last_sep_op = true;
                    i += 2;
                } else {
                    // A single `&` backgrounds this pipeline and the line may
                    // continue with another command (`sleep 1 & wait`).
                    finish_stage!(i);
                    finish_item!(true);
                    pending_connector = Connector::Always;
                    last_sep_op = false;
                    stage_start = i + 1;
                    i += 1;
                }
            }
            b';' if depth <= 0 => {
                finish_stage!(i);
                finish_item!(false);
                pending_connector = Connector::Always;
                stage_start = i + 1;
                last_sep_op = false;
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    let tail = src[stage_start..].trim();
    if tail.is_empty() {
        if last_sep_op {
            return Err(err(
                "expected a command after the operator",
                Span::new(len, len),
                true,
            ));
        }
        if items.is_empty() {
            return Err(err("empty command", Span::new(0, len), false));
        }
    } else {
        stages.push(parse_stage(tail, &mut heredocs)?);
        finish_item!(false);
    }

    Ok(CommandLine { items })
}

/// Strip a leading standalone `!` word from the first stage and report that
/// the pipeline is negated (`! cmd`). An argument `!` elsewhere is untouched.
fn take_pipeline_negation(stages: &mut [Stage]) -> Result<bool, ParseError> {
    let Some(Stage::Command(cmd)) = stages.first_mut() else {
        return Ok(false);
    };
    if cmd.words.first().map(|w| w.raw.as_str()) != Some("!") {
        return Ok(false);
    }
    cmd.words.remove(0);
    if cmd.words.is_empty() && cmd.redirs.is_empty() {
        return Err(err("expected a command after '!'", cmd.span, true));
    }
    Ok(true)
}

fn parse_stage(
    seg: &str,
    heredocs: &mut std::collections::VecDeque<crate::lang::posix::Heredoc>,
) -> Result<Stage, ParseError> {
    if stage_is_expression(seg) {
        // Fall back to a command when the segment merely starts like an
        // expression (e.g. a quoted executable name or `-`-prefixed word).
        if let Ok(expr) = parse_expression(seg) {
            return Ok(Stage::Expr(expr));
        }
    }
    let pieces = tokenize_stage(seg, seg.trim_start().starts_with("[["))?;
    let mut words = Vec::new();
    let mut redirs = Vec::new();
    let mut iter = pieces.into_iter().peekable();
    while let Some(piece) = iter.next() {
        match piece {
            Piece::Word(w) => words.push(w),
            Piece::Redir(kind) => {
                let start = seg.len();
                if kind == RedirKind::Heredoc {
                    let body = heredocs.pop_front().ok_or_else(|| {
                        err(
                            "heredoc body expected after a newline",
                            Span::new(seg.len(), seg.len()),
                            true,
                        )
                    })?;
                    redirs.push(Redir {
                        kind,
                        target: Word::new("", Span::new(0, 0)),
                        heredoc: Some(HeredocBody {
                            text: body.body,
                            quoted: body.quoted,
                        }),
                        span: Span::new(0, start),
                    });
                    // The delimiter word is syntax, not an argument.
                    let _delimiter = iter.next();
                    continue;
                }
                match iter.next() {
                    Some(Piece::Word(target)) => redirs.push(Redir {
                        kind,
                        target,
                        heredoc: None,
                        span: Span::new(0, start),
                    }),
                    Some(Piece::Redir(_)) | None => {
                        return Err(err(
                            "redirection needs a file name",
                            Span::new(seg.len(), seg.len()),
                            iter.peek().is_none(),
                        ));
                    }
                }
            }
        }
    }
    if words.is_empty() && redirs.is_empty() {
        return Err(err("empty command", Span::new(0, seg.len()), false));
    }
    if words.is_empty() {
        return Err(err(
            "redirection without a command",
            Span::new(0, seg.len()),
            false,
        ));
    }
    Ok(Stage::Command(CommandStage {
        words,
        redirs,
        span: Span::new(0, seg.len()),
    }))
}

/// Index just past the `}` matching the `${` at `start` (`bytes[start] == '$'`,
/// `bytes[start + 1] == '{'`), honoring nested quotes/braces, or `None`.
pub(crate) fn skip_braced_param(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    let mut j = start + 2;
    let mut depth = 1i32;
    let mut quote: Option<u8> = None;
    while j < len {
        let c = bytes[j];
        if let Some(q) = quote {
            if c == b'\\' && q == b'"' {
                j += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            j += 1;
            continue;
        }
        match c {
            b'\\' => {
                j += 2;
                continue;
            }
            b'\'' | b'"' => quote = Some(c),
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Index just past the `)` matching the `$(` at `start`, or `None` when
/// unterminated. Honors quotes, escapes and nested `$(...)` / `(...)`.
pub(crate) fn skip_dollar_paren(bytes: &[u8], start: usize) -> Option<usize> {
    let len = bytes.len();
    let mut j = start + 2;
    let mut depth = 1i32;
    let mut quote: Option<u8> = None;
    while j < len {
        let c = bytes[j];
        if let Some(q) = quote {
            if c == b'\\' && q == b'"' {
                j += 2;
                continue;
            }
            if c == q {
                quote = None;
            }
            j += 1;
            continue;
        }
        match c {
            b'\\' => {
                j += 2;
                continue;
            }
            b'\'' | b'"' => quote = Some(c),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(j + 1);
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// Index just past the closing backtick for the one at `start`.
fn skip_backtick(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j += 2;
            continue;
        }
        if bytes[j] == b'`' {
            return Some(j + 1);
        }
        j += 1;
    }
    None
}

/// Parse trailing redirections for a compound command (`> out 2>&1`).
pub fn parse_redirs(src: &str) -> Result<Vec<Redir>, ParseError> {
    let pieces = tokenize_stage(src, false)?;
    let mut redirs = Vec::new();
    let mut iter = pieces.into_iter().peekable();
    while let Some(piece) = iter.next() {
        match piece {
            Piece::Word(w) => {
                return Err(err(
                    format!("unexpected '{}' after compound command", w.raw),
                    w.span,
                    false,
                ));
            }
            Piece::Redir(kind) => {
                if kind == RedirKind::Heredoc {
                    return Err(err(
                        "heredocs on compound commands are not supported",
                        Span::new(0, src.len()),
                        false,
                    ));
                }
                let start = src.len();
                match iter.next() {
                    Some(Piece::Word(target)) => redirs.push(Redir {
                        kind,
                        target,
                        heredoc: None,
                        span: Span::new(0, start),
                    }),
                    _ => {
                        return Err(err(
                            "redirection needs a file name",
                            Span::new(src.len(), src.len()),
                            true,
                        ));
                    }
                }
            }
        }
    }
    Ok(redirs)
}

/// Parse a statement into command words only (used for `for x in words`).
pub fn parse_words(src: &str) -> Result<Vec<Word>, ParseError> {
    let pieces = tokenize_stage(src, src.trim_start().starts_with("[["))?;
    Ok(pieces
        .into_iter()
        .filter_map(|p| match p {
            Piece::Word(w) => Some(w),
            Piece::Redir(_) => None,
        })
        .collect())
}

fn redir_at(seg: &str, i: usize) -> Option<(RedirKind, usize)> {
    let rest = &seg[i..];
    if rest.starts_with("2>&") {
        Some((RedirKind::FdDup(2), 3))
    } else if rest.starts_with("1>&") {
        Some((RedirKind::FdDup(1), 3))
    } else if rest.starts_with("&>>") {
        Some((RedirKind::AppendBoth, 3))
    } else if rest.starts_with("&>") {
        Some((RedirKind::WriteBoth, 2))
    } else if rest.starts_with(">&") {
        Some((RedirKind::FdDup(1), 2))
    } else if rest.starts_with("1>>") {
        Some((RedirKind::Append, 3))
    } else if rest.starts_with("1>") {
        Some((RedirKind::Write, 2))
    } else if rest.starts_with("0<") {
        Some((RedirKind::Read, 2))
    } else if rest.starts_with("2>>") {
        Some((RedirKind::StderrAppend, 3))
    } else if rest.starts_with("2>") {
        Some((RedirKind::StderrWrite, 2))
    } else if rest.starts_with("<<<") {
        Some((RedirKind::HereString, 3))
    } else if rest.starts_with("<<-") {
        Some((RedirKind::Heredoc, 3))
    } else if rest.starts_with("<<") {
        Some((RedirKind::Heredoc, 2))
    } else if rest.starts_with(">>") {
        Some((RedirKind::Append, 2))
    } else if rest.starts_with('>') {
        Some((RedirKind::Write, 1))
    } else if rest.starts_with('<') {
        Some((RedirKind::Read, 1))
    } else {
        None
    }
}

/// Tokenize one command stage into words and redirection operators. Quoted
/// strings and `{ ... }` blocks stay inside their word verbatim.
fn tokenize_stage(seg: &str, in_double_bracket: bool) -> Result<Vec<Piece>, ParseError> {
    let bytes = seg.as_bytes();
    let len = bytes.len();
    let mut pieces = Vec::new();
    let mut i = 0usize;
    while i < len {
        // Skip whitespace.
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        if bytes[i] == b'#' && !in_double_bracket {
            // A comment runs to the end of its line; a continued stage may
            // have more words on the next line.
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if !in_double_bracket {
            // Only fds 0/1/2 are supported. Reject `3>file` / `3<file`
            // instead of silently turning `3` into an argument.
            if bytes[i].is_ascii_digit() && matches!(bytes.get(i + 1), Some(b'>' | b'<')) {
                let allowed = match bytes[i + 1] {
                    b'>' => matches!(bytes[i], b'1' | b'2'),
                    b'<' => bytes[i] == b'0',
                    _ => true,
                };
                if !allowed {
                    return Err(err(
                        format!(
                            "redirection to fd {} is not supported (only 0, 1, 2)",
                            (bytes[i] as char)
                        ),
                        Span::new(i, i + 2),
                        false,
                    ));
                }
            }
            if (bytes[i] == b'<' || bytes[i] == b'>') && bytes.get(i + 1) == Some(&b'(') {
                return Err(err(
                    "process substitution '<(...)' is not supported by rsh; use bash -c '...'",
                    Span::new(i, len),
                    false,
                ));
            }
            if let Some((kind, n)) = redir_at(seg, i) {
                pieces.push(Piece::Redir(kind));
                i += n;
                continue;
            }
        }
        let start = i;
        let mut quote: Option<u8> = None;
        while i < len {
            let b = bytes[i];
            if let Some(q) = quote {
                if q == b'"' && b == b'$' && bytes.get(i + 1) == Some(&b'{') {
                    match skip_braced_param(bytes, i) {
                        Some(end) => i = end,
                        None => return Err(err("unclosed ${...}", Span::new(i, len), true)),
                    }
                    continue;
                }
                if q == b'"' && b == b'$' && bytes.get(i + 1) == Some(&b'(') {
                    match skip_dollar_paren(bytes, i) {
                        Some(end) => i = end,
                        None => {
                            return Err(err(
                                "unclosed $(...) command substitution",
                                Span::new(i, len),
                                true,
                            ));
                        }
                    }
                    continue;
                }
                if q == b'"' && b == b'`' {
                    match skip_backtick(bytes, i) {
                        Some(end) => i = end,
                        None => {
                            return Err(err(
                                "unclosed `...` command substitution",
                                Span::new(i, len),
                                true,
                            ));
                        }
                    }
                    continue;
                }
                if b == b'\\' {
                    i = (i + 2).min(len);
                } else if b == q {
                    quote = None;
                    i += 1;
                } else {
                    i += 1;
                }
                continue;
            }
            match b {
                b' ' | b'\t' | b'\r' | b'\n' => break,
                b'\\' => {
                    i = (i + 2).min(len);
                }
                b'\'' | b'"' => {
                    quote = Some(b);
                    i += 1;
                }
                b'>' | b'<' if !in_double_bracket => break,
                b'$' if bytes.get(i + 1) == Some(&b'{') => {
                    // Keep `${...}` (which may contain spaces/quotes) inside
                    // one word.
                    match skip_braced_param(bytes, i) {
                        Some(end) => i = end,
                        None => return Err(err("unclosed ${...}", Span::new(i, len), true)),
                    }
                }
                b'$' if bytes.get(i + 1) == Some(&b'(') => {
                    // Keep `$(...)` (including its spaces) inside one word.
                    let mut j = i + 2;
                    let mut depth = 1i32;
                    let mut q: Option<u8> = None;
                    while j < len && depth > 0 {
                        let c = bytes[j];
                        if let Some(qq) = q {
                            if c == b'\\' && qq == b'"' {
                                j += 2;
                                continue;
                            }
                            if c == qq {
                                q = None;
                            }
                        } else {
                            match c {
                                b'\\' => {
                                    j += 2;
                                    continue;
                                }
                                b'\'' | b'"' => q = Some(c),
                                b'(' => depth += 1,
                                b')' => depth -= 1,
                                _ => {}
                            }
                        }
                        j += 1;
                    }
                    if depth != 0 {
                        return Err(err(
                            "unclosed $(...) command substitution",
                            Span::new(i, len),
                            true,
                        ));
                    }
                    i = j;
                }
                b'`' => {
                    // Keep a backtick substitution inside one word.
                    let mut j = i + 1;
                    while j < len {
                        if bytes[j] == b'\\' {
                            j += 2;
                            continue;
                        }
                        if bytes[j] == b'`' {
                            j += 1;
                            break;
                        }
                        j += 1;
                    }
                    if j > len || bytes.get(j - 1) != Some(&b'`') {
                        return Err(err(
                            "unclosed `...` command substitution",
                            Span::new(i, len),
                            true,
                        ));
                    }
                    i = j;
                }
                b'{' if i == start => match find_matching_brace(seg, i) {
                    Some(close) => i = close + 1,
                    None => {
                        return Err(err("unclosed '{' in command", Span::new(i, len), true));
                    }
                },
                _ => i += 1,
            }
        }
        if i == start {
            // Defensive: always make progress on an unexpected byte.
            i += 1;
            continue;
        }
        if quote.is_some() {
            return Err(err("unterminated string", Span::new(start, len), true));
        }
        pieces.push(Piece::Word(Word::new(&seg[start..i], Span::new(start, i))));
    }
    Ok(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(src: &str) -> CommandLine {
        parse_command_line(src).unwrap()
    }

    #[test]
    fn parses_words_and_redirs() {
        let l = line("grep -n foo src/main.rs > out.txt 2>err.log < in.txt");
        assert_eq!(l.items.len(), 1);
        let Pipeline { stages, .. } = &l.items[0].pipeline;
        let Stage::Command(c) = &stages[0] else {
            panic!()
        };
        let words: Vec<&str> = c.words.iter().map(|w| w.raw.as_str()).collect();
        assert_eq!(words, ["grep", "-n", "foo", "src/main.rs"]);
        let kinds: Vec<RedirKind> = c.redirs.iter().map(|r| r.kind).collect();
        assert_eq!(
            kinds,
            [RedirKind::Write, RedirKind::StderrWrite, RedirKind::Read]
        );
        assert_eq!(c.redirs[0].target.raw, "out.txt");
    }

    #[test]
    fn parses_quoted_words_and_blocks() {
        let l = line(r#"where { |f| "a b" in f } | each { |x| print(x) }"#);
        let Pipeline { stages, .. } = &l.items[0].pipeline;
        assert_eq!(stages.len(), 2);
        let Stage::Command(where_cmd) = &stages[0] else {
            panic!()
        };
        assert_eq!(where_cmd.words[0].raw, "where");
        assert!(where_cmd.words[1].raw.starts_with('{'));
        assert_eq!(where_cmd.words[1].raw.matches('|').count(), 2);

        let l = line(r#"echo "a;b | c" 'd && e'"#);
        let Stage::Command(c) = &l.items[0].pipeline.stages[0] else {
            panic!()
        };
        let words: Vec<&str> = c.words.iter().map(|w| w.raw.as_str()).collect();
        assert_eq!(words, ["echo", "\"a;b | c\"", "'d && e'"]);
    }

    #[test]
    fn parses_expr_stage_and_mixed_pipeline() {
        let l = line(r#"ls("/etc") | where { |f| "os-release" in f } | each { |f| print(f) }"#);
        let stages = &l.items[0].pipeline.stages;
        assert_eq!(stages.len(), 3);
        assert!(matches!(stages[0], Stage::Expr(_)));
        assert!(matches!(stages[1], Stage::Command(_)));
    }

    #[test]
    fn parses_logical_chains_and_background() {
        let l = line("make && ./test || echo failed");
        assert_eq!(l.items.len(), 3);
        assert_eq!(l.items[0].connector, Connector::Always);
        assert_eq!(l.items[1].connector, Connector::And);
        assert_eq!(l.items[2].connector, Connector::Or);
        assert!(l.items.iter().all(|i| !i.background));

        let l = line("sleep 1 &");
        assert_eq!(l.items.len(), 1);
        assert!(l.items[0].background);

        let l = line("a && b && c");
        assert_eq!(l.items.len(), 3);

        // A background pipeline may be followed by more commands.
        let l = line("sleep 1 & wait; echo done");
        assert_eq!(l.items.len(), 3);
        assert!(l.items[0].background);
        assert!(!l.items[1].background);
        assert!(!l.items[2].background);
    }

    #[test]
    fn operators_inside_quotes_or_blocks_are_not_separators() {
        let l = line(r#"print("a && b | c")"#);
        assert_eq!(l.items.len(), 1);
        let l = line(r#"echo "x | y" && echo "p && q""#);
        assert_eq!(l.items.len(), 2);
        let l = line(r#"ls | where { |f| f == "a || b" }"#);
        assert_eq!(l.items[0].pipeline.stages.len(), 2);
    }

    #[test]
    fn dangling_operators_are_incomplete() {
        for src in ["ls |", "ls &&", "ls ||", "ls | | grep x", "&& ls"] {
            let e = parse_command_line(src).unwrap_err();
            assert!(e.incomplete, "expected incomplete for {src:?}: {e:?}");
        }
        let e = parse_command_line("> file").unwrap_err();
        assert!(!e.incomplete || e.message.contains("command"), "{e:?}");
    }

    #[test]
    fn redir_without_target_is_error() {
        let e = parse_command_line("echo hi >").unwrap_err();
        assert!(e.incomplete);
        let e = parse_command_line("echo hi > > x").unwrap_err();
        assert!(!e.message.is_empty());
    }

    #[test]
    fn attached_redirections() {
        let l = line("echo hi>out 2>>err");
        let Stage::Command(c) = &l.items[0].pipeline.stages[0] else {
            panic!()
        };
        assert_eq!(c.words.len(), 2);
        assert_eq!(c.redirs.len(), 2);
        assert_eq!(c.redirs[0].kind, RedirKind::Write);
        assert_eq!(c.redirs[1].kind, RedirKind::StderrAppend);
    }
}
