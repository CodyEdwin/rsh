//! POSIX extended regular expressions for `[[ str =~ regex ]]`.
//!
//! Uses the C library's `regcomp`/`regexec` (no extra dependency), capturing
//! the full match and all parenthesized groups.

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int};

/// One match: index 0 is the full match, the rest are capture groups.
pub type Captures = Vec<Option<(usize, usize)>>;

struct Compiled {
    re: libc::regex_t,
}

impl Drop for Compiled {
    fn drop(&mut self) {
        // SAFETY: regfree is only called on a successfully compiled regex_t.
        unsafe { libc::regfree(&mut self.re) };
    }
}

fn regex_error(code: c_int, re: &libc::regex_t) -> String {
    // SAFETY: regerror with a null buffer returns the required size.
    let needed = unsafe { libc::regerror(code, re, std::ptr::null_mut(), 0) };
    if needed == 0 {
        return format!("regex error {code}");
    }
    let mut buf = vec![0u8; needed];
    // SAFETY: buffer is large enough for the message including the NUL.
    unsafe {
        libc::regerror(code, re, buf.as_mut_ptr() as *mut c_char, needed);
    }
    // SAFETY: regerror NUL-terminates the buffer.
    unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
        .to_string_lossy()
        .into_owned()
}

/// Count capturing groups in a POSIX ERE (parentheses outside bracket
/// expressions, not backslash-escaped).
fn count_groups(pattern: &str) -> usize {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    let mut count = 0usize;
    let mut in_class = false;
    let mut class_first = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' {
            i += 2;
            continue;
        }
        if in_class {
            if c == ']' && !class_first {
                in_class = false;
            }
            class_first = false;
            i += 1;
            continue;
        }
        match c {
            '[' => {
                in_class = true;
                class_first = true;
                // `[^...]` or `[]...]`: the first `]` is literal.
                if chars.get(i + 1) == Some(&'^') {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            '(' => count += 1,
            _ => {}
        }
        i += 1;
    }
    count
}

/// Match `pattern` (POSIX ERE) against `text`. Returns `None` when there is no
/// match, or the capture spans (`[0]` is the full match) on success. Invalid
/// patterns return a human-readable error from the C library.
pub fn find(pattern: &str, text: &str) -> Result<Option<Captures>, String> {
    let cpattern = CString::new(pattern).map_err(|_| "pattern contains a NUL byte".to_string())?;
    let ctext = CString::new(text).map_err(|_| "input contains a NUL byte".to_string())?;
    let mut re: libc::regex_t = unsafe { std::mem::zeroed() };
    // SAFETY: re is zeroed and pattern is a valid NUL-terminated string.
    let code = unsafe { libc::regcomp(&mut re, cpattern.as_ptr(), libc::REG_EXTENDED) };
    if code != 0 {
        return Err(regex_error(code, &re));
    }
    let compiled = Compiled { re };
    let group_count = count_groups(pattern);
    let nmatch = group_count + 1;
    let mut matches = vec![libc::regmatch_t { rm_so: 0, rm_eo: 0 }; nmatch];
    // SAFETY: compiled.re is a valid regex_t and matches has nmatch entries.
    let status = unsafe {
        libc::regexec(
            &compiled.re,
            ctext.as_ptr(),
            nmatch,
            matches.as_mut_ptr(),
            0,
        )
    };
    if status == libc::REG_NOMATCH {
        return Ok(None);
    }
    if status != 0 {
        return Err(regex_error(status, &compiled.re));
    }
    let mut captures = Vec::with_capacity(nmatch);
    for m in matches {
        if m.rm_so < 0 || m.rm_eo < 0 {
            captures.push(None);
        } else {
            captures.push(Some((m.rm_so as usize, m.rm_eo as usize)));
        }
    }
    Ok(Some(captures))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_and_captures() {
        let m = find("(a+)(b+)?", "xxaaabyy").unwrap().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0], Some((2, 6)));
        assert_eq!(m[1], Some((2, 5)));
        assert_eq!(m[2], Some((5, 6)));
    }

    #[test]
    fn alternation_anchors_and_classes() {
        assert!(find("^(foo|bar)[0-9]+$", "bar42").unwrap().is_some());
        assert!(find("^(foo|bar)[0-9]+$", "baz42").unwrap().is_none());
        assert!(find("[]]", "]").unwrap().is_some());
        assert!(find("[^a]", "b").unwrap().is_some());
        assert!(find("[^a]", "a").unwrap().is_none());
        assert!(find("a\\(b", "a(b").unwrap().is_some());
    }

    #[test]
    fn unmatched_groups_are_none() {
        let m = find("(x)?(b)", "b").unwrap().unwrap();
        assert_eq!(m.len(), 3);
        assert_eq!(m[0], Some((0, 1)));
        assert_eq!(m[1], None);
        assert_eq!(m[2], Some((0, 1)));
    }

    #[test]
    fn invalid_patterns_report_errors() {
        assert!(find("(", "x").is_err());
        assert!(find("[", "x").is_err());
        assert!(find("*", "x").is_err());
    }
}
