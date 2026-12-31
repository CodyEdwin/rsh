//! Integer arithmetic for `$(( ... ))` expansion.
//!
//! Supports decimal/hex/octal integers, variables (with or without a leading
//! `$`), parentheses, unary `+`/`-`/`!`/`~` and the usual C-like binary
//! operators (`* / % + - << >> < <= > >= == != & ^ | && ||`). Values are
//! `i64`; division by zero and syntax errors are reported as plain messages so
//! the caller can attach a source span.

pub fn eval(src: &str, lookup: &mut dyn FnMut(&str) -> Option<String>) -> Result<i64, String> {
    let mut parser = ArithParser {
        chars: src.chars().collect(),
        pos: 0,
        lookup,
    };
    let value = parser.parse_or()?;
    parser.skip_ws();
    if parser.pos < parser.chars.len() {
        return Err(format!(
            "unexpected '{}' in arithmetic expression",
            parser.chars[parser.pos]
        ));
    }
    Ok(value)
}

struct ArithParser<'a> {
    chars: Vec<char>,
    pos: usize,
    lookup: &'a mut dyn FnMut(&str) -> Option<String>,
}

impl ArithParser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_ws();
        self.chars.get(self.pos).copied()
    }

    fn eat(&mut self, s: &str) -> bool {
        self.skip_ws();
        let probe: Vec<char> = s.chars().collect();
        if self.chars[self.pos..].starts_with(&probe) {
            self.pos += probe.len();
            true
        } else {
            false
        }
    }

    fn parse_or(&mut self) -> Result<i64, String> {
        let mut left = self.parse_and()?;
        while self.eat("||") {
            let right = self.parse_and()?;
            left = i64::from(left != 0 || right != 0);
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<i64, String> {
        let mut left = self.parse_bitor()?;
        while self.eat("&&") {
            let right = self.parse_bitor()?;
            left = i64::from(left != 0 && right != 0);
        }
        Ok(left)
    }

    fn parse_bitor(&mut self) -> Result<i64, String> {
        let mut left = self.parse_bitxor()?;
        loop {
            self.skip_ws();
            if self.chars[self.pos..].starts_with(&['|']) && !self.starts("||") {
                self.pos += 1;
                let right = self.parse_bitxor()?;
                left |= right;
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_bitxor(&mut self) -> Result<i64, String> {
        let mut left = self.parse_bitand()?;
        while self.eat("^") {
            let right = self.parse_bitand()?;
            left ^= right;
        }
        Ok(left)
    }

    fn parse_bitand(&mut self) -> Result<i64, String> {
        let mut left = self.parse_equality()?;
        loop {
            self.skip_ws();
            if self.chars[self.pos..].starts_with(&['&']) && !self.starts("&&") {
                self.pos += 1;
                let right = self.parse_equality()?;
                left &= right;
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<i64, String> {
        let mut left = self.parse_relational()?;
        loop {
            if self.eat("==") {
                let right = self.parse_relational()?;
                left = i64::from(left == right);
            } else if self.eat("!=") {
                let right = self.parse_relational()?;
                left = i64::from(left != right);
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_relational(&mut self) -> Result<i64, String> {
        let mut left = self.parse_shift()?;
        loop {
            let op = if self.eat("<=") {
                "<="
            } else if self.eat(">=") {
                ">="
            } else if self.starts("<") && !self.eat("<<") {
                // Put back: parse_shift already consumed any `<<`, so a lone
                // `<` here is a comparison.
                self.eat("<");
                "<"
            } else if self.starts(">") && !self.eat(">>") {
                self.eat(">");
                ">"
            } else {
                break;
            };
            let right = self.parse_shift()?;
            left = i64::from(match op {
                "<" => left < right,
                "<=" => left <= right,
                ">" => left > right,
                ">=" => left >= right,
                _ => unreachable!(),
            });
        }
        Ok(left)
    }

    fn parse_shift(&mut self) -> Result<i64, String> {
        let mut left = self.parse_additive()?;
        loop {
            if self.eat("<<") {
                let right = self.parse_additive()?;
                left = left.wrapping_shl((right & 63) as u32);
            } else if self.eat(">>") {
                let right = self.parse_additive()?;
                left = left.wrapping_shr((right & 63) as u32);
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<i64, String> {
        let mut left = self.parse_multiplicative()?;
        loop {
            self.skip_ws();
            if self.chars[self.pos..].starts_with(&['+']) {
                self.pos += 1;
                let right = self.parse_multiplicative()?;
                left = left.wrapping_add(right);
            } else if self.chars[self.pos..].starts_with(&['-']) {
                self.pos += 1;
                let right = self.parse_multiplicative()?;
                left = left.wrapping_sub(right);
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<i64, String> {
        let mut left = self.parse_unary()?;
        loop {
            self.skip_ws();
            let op = match self.chars.get(self.pos).copied() {
                Some(c @ ('*' | '/' | '%')) => c,
                _ => break,
            };
            if op == '*' && self.chars.get(self.pos + 1) == Some(&'*') {
                break;
            }
            self.pos += 1;
            let right = self.parse_unary()?;
            left = match op {
                '*' => left.wrapping_mul(right),
                '/' => {
                    if right == 0 {
                        return Err("division by zero".into());
                    }
                    left.wrapping_div(right)
                }
                '%' => {
                    if right == 0 {
                        return Err("division by zero".into());
                    }
                    left.wrapping_rem(right)
                }
                _ => unreachable!(),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<i64, String> {
        self.skip_ws();
        match self.peek() {
            Some('+') => {
                self.pos += 1;
                self.parse_unary()
            }
            Some('-') => {
                self.pos += 1;
                Ok(self.parse_unary()?.wrapping_neg())
            }
            Some('!') => {
                self.pos += 1;
                Ok(i64::from(self.parse_unary()? == 0))
            }
            Some('~') => {
                self.pos += 1;
                Ok(!self.parse_unary()?)
            }
            _ => self.parse_power(),
        }
    }

    /// `**` binds tighter than unary operators and is right-associative.
    fn parse_power(&mut self) -> Result<i64, String> {
        let base = self.parse_primary()?;
        if self.eat("**") {
            let exp = self.parse_unary()?;
            if exp < 0 {
                return Err("negative exponent".into());
            }
            let mut result: i64 = 1;
            let mut b = base;
            let mut e = exp as u64;
            while e > 0 {
                if e & 1 == 1 {
                    result = result.wrapping_mul(b);
                }
                e >>= 1;
                if e > 0 {
                    b = b.wrapping_mul(b);
                }
            }
            return Ok(result);
        }
        Ok(base)
    }

    fn parse_primary(&mut self) -> Result<i64, String> {
        self.skip_ws();
        let Some(ch) = self.chars.get(self.pos).copied() else {
            return Err("unexpected end of arithmetic expression".into());
        };
        if ch == '(' {
            self.pos += 1;
            let value = self.parse_or()?;
            self.skip_ws();
            if self.chars.get(self.pos) != Some(&')') {
                return Err("missing ')' in arithmetic expression".into());
            }
            self.pos += 1;
            return Ok(value);
        }
        if ch.is_ascii_digit() {
            return self.parse_number();
        }
        if ch == '$' || ch.is_ascii_alphabetic() || ch == '_' {
            if ch == '$' {
                self.pos += 1;
            }
            let start = self.pos;
            while self.pos < self.chars.len()
                && (self.chars[self.pos].is_ascii_alphanumeric() || self.chars[self.pos] == '_')
            {
                self.pos += 1;
            }
            if start == self.pos {
                return Err("expected a variable name after '$'".into());
            }
            let name: String = self.chars[start..self.pos].iter().collect();
            let raw = (self.lookup)(&name).unwrap_or_default();
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Ok(0);
            }
            return trimmed
                .parse::<i64>()
                .map_err(|_| format!("invalid number in arithmetic: '{trimmed}'"));
        }
        Err(format!("unexpected '{ch}' in arithmetic expression"))
    }

    fn parse_number(&mut self) -> Result<i64, String> {
        let start = self.pos;
        if self.chars[self.pos] == '0' && matches!(self.chars.get(self.pos + 1), Some('x' | 'X')) {
            self.pos += 2;
            let digits = self.pos;
            while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_hexdigit() {
                self.pos += 1;
            }
            let text: String = self.chars[digits..self.pos].iter().collect();
            return i64::from_str_radix(&text, 16)
                .map_err(|_| format!("invalid hex number '0x{text}'"));
        }
        while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_alphanumeric() {
            self.pos += 1;
        }
        let text: String = self.chars[start..self.pos].iter().collect();
        if text.len() > 1 && text.starts_with('0') && text.chars().all(|c| ('0'..='7').contains(&c))
        {
            return i64::from_str_radix(&text, 8).map_err(|_| format!("invalid number '{text}'"));
        }
        text.parse::<i64>()
            .map_err(|_| format!("invalid number '{text}'"))
    }

    fn starts(&self, s: &str) -> bool {
        let probe: Vec<char> = s.chars().collect();
        self.chars[self.pos..].starts_with(&probe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_str(src: &str) -> Result<i64, String> {
        eval(src, &mut |name| match name {
            "i" => Some("4".into()),
            "empty" => None,
            _ => None,
        })
    }

    #[test]
    fn basic_arithmetic_and_precedence() {
        assert_eq!(eval_str("1 + 2 * 3").unwrap(), 7);
        assert_eq!(eval_str("(1 + 2) * 3").unwrap(), 9);
        assert_eq!(eval_str("2 ** 10").unwrap(), 1024);
        assert_eq!(eval_str("2 ** 3 ** 2").unwrap(), 512);
        assert_eq!(eval_str("-2 ** 2").unwrap(), -4);
        assert!(eval_str("2 ** -1").is_err());
        assert_eq!(eval_str("10 / 3").unwrap(), 3);
        assert_eq!(eval_str("10 % 3").unwrap(), 1);
        assert_eq!(eval_str("-2 + 5").unwrap(), 3);
        assert_eq!(eval_str("1 << 4").unwrap(), 16);
        assert_eq!(eval_str("3 > 2 && 1 == 1").unwrap(), 1);
        assert_eq!(eval_str("0x10 + 010").unwrap(), 24);
    }

    #[test]
    fn variables_and_errors() {
        assert_eq!(eval_str("i * 2 + 1").unwrap(), 9);
        assert_eq!(eval_str("$i + 1").unwrap(), 5);
        assert_eq!(eval_str("empty + 2").unwrap(), 2);
        assert!(eval_str("1 / 0").unwrap_err().contains("division"));
        assert!(eval_str("1 +").is_err());
        assert!(eval_str("").is_err());
    }
}
