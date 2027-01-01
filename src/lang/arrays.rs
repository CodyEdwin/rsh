//! Bash-style indexed and associative arrays: storage, assignment, lookup and
//! unset helpers shared by the parser/evaluator and expansion code.

use std::cell::RefCell;
use std::rc::Rc;

use crate::exec::expand::{eval_arithmetic_text, expand_target, expand_word_to_args};
use crate::lang::ast::{Span, Word};
use crate::lang::value::{EnvRef, RshError, Value};
use crate::shell::Shell;

pub fn new_indexed() -> Value {
    Value::Array(Rc::new(RefCell::new(Vec::new())))
}

pub fn new_assoc() -> Value {
    Value::Assoc(Rc::new(RefCell::new(Vec::new())))
}

pub fn is_indexed(value: &Value) -> bool {
    matches!(value, Value::Array(_))
}

pub fn is_assoc(value: &Value) -> bool {
    matches!(value, Value::Assoc(_))
}

/// Assign a shell variable following dynamic function-frame rules: update the
/// nearest existing binding (local or global), otherwise create in the root
/// for function calls or the current scope elsewhere.
pub fn set_shell_value(env: &EnvRef, name: &str, value: Value) {
    let mut scope = env.borrow_mut();
    if scope.in_function_scope() {
        scope.assign_shell(name, value);
    } else {
        scope.assign(name, value);
    }
}

/// Elements produced by `${arr[@]}` / `${arr[*]}`: set slots for indexed
/// arrays (holes skipped), values for associative arrays, list items for
/// BASH_REMATCH/lists.
pub fn elements(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items.borrow().iter().filter_map(|v| v.clone()).collect(),
        Value::Assoc(pairs) => pairs.borrow().iter().map(|(_, v)| v.clone()).collect(),
        Value::List(items) => items.iter().map(Value::to_text).collect(),
        Value::Map(pairs) => pairs.iter().map(|(_, v)| v.to_text()).collect(),
        Value::Nil => Vec::new(),
        other => vec![other.to_text()],
    }
}

/// Indices/keys for `${!arr[@]}` / `${!map[@]}`.
pub fn keys(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .borrow()
            .iter()
            .enumerate()
            .filter_map(|(i, v)| v.as_ref().map(|_| i.to_string()))
            .collect(),
        Value::Assoc(pairs) => pairs.borrow().iter().map(|(k, _)| k.clone()).collect(),
        Value::List(items) => (0..items.len()).map(|i| i.to_string()).collect(),
        Value::Map(pairs) => (0..pairs.len()).map(|i| i.to_string()).collect(),
        Value::Nil => Vec::new(),
        _ => vec!["0".to_string()],
    }
}

/// Number of elements for `${#arr[@]}` / `${#map[@]}`.
pub fn len(value: &Value) -> usize {
    match value {
        Value::Array(items) => items.borrow().iter().filter(|v| v.is_some()).count(),
        Value::Assoc(pairs) => pairs.borrow().len(),
        Value::List(items) => items.len(),
        Value::Map(pairs) => pairs.len(),
        Value::Nil => 0,
        _ => 1,
    }
}

/// Resolve a possibly negative subscript. Bash resolves negatives against the
/// array length (one past the highest assigned index).
fn checked_index(len: usize, raw: i64) -> Result<usize, RshError> {
    let adjusted = if raw < 0 { len as i64 + raw } else { raw };
    if adjusted < 0 {
        return Err(RshError::new(format!("bad array subscript: {raw}")));
    }
    Ok(adjusted as usize)
}

/// Parse a subscripted name like `arr[1]` or `map[key]` (used by unset and
/// declaration paths where the argument is already expanded).
pub fn parse_subscripted(name: &str) -> Option<(&str, &str)> {
    let open = name.find('[')?;
    if !name.ends_with(']') {
        return None;
    }
    let base = &name[..open];
    if base.is_empty() {
        return None;
    }
    Some((base, &name[open + 1..name.len() - 1]))
}

/// Evaluate one element/key lookup. Returns `None` for an unset slot or
/// missing key; scalar variables behave like single-element index 0.
pub fn get_element(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    subscript: &str,
    span: Span,
) -> Result<Option<String>, RshError> {
    let Some(value) = env.borrow().get(name) else {
        return Ok(None);
    };
    match value {
        Value::Assoc(pairs) => {
            let key = expand_target(shell, env, subscript, span)?;
            Ok(pairs
                .borrow()
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone()))
        }
        Value::Array(items) => {
            let raw = eval_arithmetic_text(shell, env, subscript, span)?;
            let items = items.borrow();
            match checked_index(items.len(), raw) {
                Ok(idx) => Ok(items.get(idx).cloned().flatten()),
                Err(e) => Err(RshError::at(e.message, span)),
            }
        }
        Value::List(items) => {
            let idx = eval_arithmetic_text(shell, env, subscript, span)?;
            if idx < 0 {
                return Ok(None);
            }
            Ok(items.get(idx as usize).map(Value::to_text))
        }
        other => {
            let idx = eval_arithmetic_text(shell, env, subscript, span)?;
            if idx == 0 {
                Ok(Some(other.to_text()))
            } else {
                Ok(None)
            }
        }
    }
}

/// Split an array-literal word of the form `[subscript]=value` or
/// `[subscript]+=value` into `(subscript, value, append)`. Returns `None` when
/// the word is a plain element (`[x]` with no `=`, or a quoted/expanded word
/// that only happens to start with a bracket).
fn split_subscript_word(raw: &str) -> Option<(&str, &str, bool)> {
    let bytes = raw.as_bytes();
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut close = None;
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
            b'"' | b'\'' => quote = Some(b),
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let close = close?;
    let rest = &raw[close + 1..];
    if let Some(value) = rest.strip_prefix("+=") {
        Some((&raw[1..close], value, true))
    } else {
        rest.strip_prefix('=')
            .map(|value| (&raw[1..close], value, false))
    }
}

/// `arr=(...)` / `arr+=(...)` literal assignment. Elements may carry explicit
/// subscripts (`a=([1]=x [3]=y)`, `a+=([2]=z)`, `a=([1]+=x)`); plain elements
/// fill the next free slot after the highest index used so far, matching bash.
/// An already-declared associative array routes to the associative path.
pub fn assign_literal(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    append: bool,
    words: &[Word],
    span: Span,
) -> Result<(), RshError> {
    let existing = env.borrow().get(name);
    if matches!(existing, Some(Value::Assoc(_))) {
        return assign_assoc_literal(shell, env, name, append, words, span);
    }
    let mut slots: Vec<Option<String>> = Vec::new();
    if append {
        match existing {
            Some(Value::Array(items)) => slots = items.borrow().clone(),
            Some(Value::Str(s)) => slots.push(Some(s)),
            _ => {}
        }
    }
    // Bash places plain elements after the highest index used so far, so the
    // auto index tracks the subscript of the previous explicit element and is
    // not simply the slot count (holes from `unset` must not shift it).
    let mut next = match slots.iter().rposition(|slot| slot.is_some()) {
        Some(last) => last + 1,
        None => 0,
    };
    for word in words {
        let at = if word.span.end > word.span.start {
            word.span
        } else {
            span
        };
        match split_subscript_word(&word.raw) {
            Some((sub_raw, value_raw, plus)) => {
                let sub = sub_raw.trim();
                if sub.is_empty() {
                    return Err(RshError::at("bad array subscript", at));
                }
                let raw_index = eval_arithmetic_text(shell, env, sub, at)?;
                let value = expand_target(shell, env, value_raw, at)?;
                let idx = checked_index(slots.len(), raw_index)
                    .map_err(|e| RshError::at(e.message, at))?;
                if slots.len() <= idx {
                    slots.resize(idx + 1, None);
                }
                if plus {
                    slots[idx].get_or_insert_with(String::new).push_str(&value);
                } else {
                    slots[idx] = Some(value);
                }
                next = idx + 1;
            }
            None => {
                let expanded = expand_word_to_args(shell, env, &word.raw, at)?;
                for item in expanded {
                    if slots.len() <= next {
                        slots.resize(next + 1, None);
                    }
                    slots[next] = Some(item);
                    next += 1;
                }
            }
        }
    }
    set_shell_value(env, name, Value::Array(Rc::new(RefCell::new(slots))));
    Ok(())
}

/// `arr[i]=value` / `arr[i]+=value` / `map[key]=value`.
pub fn assign_element(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    index_raw: &str,
    value_raw: &str,
    append: bool,
    span: Span,
) -> Result<(), RshError> {
    let existing = env.borrow().get(name);
    if let Some(Value::Assoc(pairs)) = existing {
        let key = expand_target(shell, env, index_raw, span)?;
        let value = expand_target(shell, env, value_raw, span)?;
        let mut map = pairs.borrow_mut();
        if let Some((_, old)) = map.iter_mut().find(|(k, _)| *k == key) {
            if append {
                old.push_str(&value);
            } else {
                *old = value;
            }
        } else {
            map.push((key, value));
        }
        return Ok(());
    }
    let raw_index = eval_arithmetic_text(shell, env, index_raw, span)?;
    let value = expand_target(shell, env, value_raw, span)?;
    let array = match existing {
        Some(v @ Value::Array(_)) => v,
        Some(Value::Str(s)) => {
            let v = Value::Array(Rc::new(RefCell::new(vec![Some(s)])));
            set_shell_value(env, name, v.clone());
            v
        }
        _ => {
            let v = new_indexed();
            set_shell_value(env, name, v.clone());
            v
        }
    };
    if let Value::Array(arr) = array {
        let mut slots = arr.borrow_mut();
        let idx =
            checked_index(slots.len(), raw_index).map_err(|e| RshError::at(e.message, span))?;
        if slots.len() <= idx {
            slots.resize(idx + 1, None);
        }
        if append {
            slots[idx].get_or_insert_with(String::new).push_str(&value);
        } else {
            slots[idx] = Some(value);
        }
    }
    Ok(())
}

/// Unset `arr[i]` / `map[key]` in place. Returns true when handled.
pub fn unset_element(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    subscript: &str,
    span: Span,
) -> Result<bool, RshError> {
    let Some(value) = env.borrow().get(name) else {
        return Ok(false);
    };
    match value {
        Value::Assoc(pairs) => {
            let key = expand_target(shell, env, subscript, span)?;
            pairs.borrow_mut().retain(|(k, _)| *k != key);
            Ok(true)
        }
        Value::Array(items) => {
            let raw = eval_arithmetic_text(shell, env, subscript, span)?;
            let mut slots = items.borrow_mut();
            let idx = checked_index(slots.len(), raw).map_err(|e| RshError::at(e.message, span))?;
            if idx < slots.len() {
                slots[idx] = None;
            }
            Ok(true)
        }
        other => {
            let idx = eval_arithmetic_text(shell, env, subscript, span)?;
            if idx == 0 {
                env.borrow_mut().unset_visible(name);
                let _ = other;
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }
}

/// Parse one explicit `[key]=value` / `[key]+=value` element of an associative
/// array literal. Returns `(key, value, append)` with the pieces unexpanded.
fn split_assoc_word(raw: &str) -> Option<(&str, &str, bool)> {
    let raw = raw.trim();
    if !raw.starts_with('[') {
        return None;
    }
    // Find the `]` that closes the key, honouring quoting so `["a b"]` and
    // `["a]b"]` work, then require `=` or `+=` right after it.
    let bytes = raw.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 1usize;
    let mut close = None;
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
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b']' {
            close = Some(i);
            break;
        }
        i += 1;
    }
    let close = close?;
    let key_raw = &raw[1..close];
    let rest = &raw[close + 1..];
    if let Some(value) = rest.strip_prefix("+=") {
        Some((key_raw, value, true))
    } else {
        rest.strip_prefix('=').map(|value| (key_raw, value, false))
    }
}

/// `declare -A map=([key]=value ...)` literal assignment.
///
/// Bash accepts two literal shapes for an associative array: explicit
/// `[key]=value` elements, or plain alternating key/value words. Mixing is an
/// error unless the subscripted words come first, in which case the remaining
/// words are treated as further keys and values. With `append` (`+=`) pairs are
/// merged into the existing map; otherwise the map is replaced.
pub fn assign_assoc_literal(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    append: bool,
    words: &[Word],
    span: Span,
) -> Result<(), RshError> {
    // Decide the literal's shape from its first word: an explicit `[k]=v`
    // element locks the whole literal into subscript mode (bash rejects plain
    // words that follow), otherwise every word is a key/value pair.
    let explicit_mode = words
        .first()
        .is_some_and(|first| split_assoc_word(&first.raw).is_some());
    let mut pairs: Vec<(String, String, bool)> = Vec::new();
    if explicit_mode {
        for word in words {
            let at = if word.span.end > word.span.start {
                word.span
            } else {
                span
            };
            let Some((key_raw, value_raw, plus)) = split_assoc_word(&word.raw) else {
                return Err(RshError::at(
                    format!(
                        "{name}: {}: must use subscript when assigning associative array",
                        word.raw.trim()
                    ),
                    at,
                ));
            };
            let key = expand_target(shell, env, key_raw, at)?;
            let value = expand_target(shell, env, value_raw, at)?;
            pairs.push((key, value, plus));
        }
    } else {
        // Alternating key/value words; an odd trailing word becomes a key with
        // an empty value, matching bash.
        let mut flat: Vec<String> = Vec::new();
        for word in words {
            let at = if word.span.end > word.span.start {
                word.span
            } else {
                span
            };
            flat.extend(expand_word_to_args(shell, env, &word.raw, at)?);
        }
        let mut iter = flat.into_iter();
        while let Some(key) = iter.next() {
            let value = iter.next().unwrap_or_default();
            pairs.push((key, value, false));
        }
    }
    let existing = env.borrow().get(name);
    // `+=` in a replacing literal extends the value the key had *before* the
    // literal started (bash's assignment evaluator keeps reading the old map
    // while the new one is being built), while an appended literal accumulates
    // in place. Snapshot the old map to reproduce that.
    let snapshot: Vec<(String, String)> = match &existing {
        Some(Value::Assoc(map)) => map.borrow().clone(),
        _ => Vec::new(),
    };
    let target = if append {
        match existing {
            Some(v @ Value::Assoc(_)) => v,
            _ => new_assoc(),
        }
    } else {
        new_assoc()
    };
    if let Value::Assoc(map) = &target {
        let mut map = map.borrow_mut();
        if !append {
            map.clear();
        }
        for (key, value, plus) in pairs {
            if plus {
                let base = if append {
                    map.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone())
                } else {
                    snapshot
                        .iter()
                        .find(|(k, _)| *k == key)
                        .map(|(_, v)| v.clone())
                };
                let grown = format!("{}{value}", base.unwrap_or_default());
                if let Some((_, old)) = map.iter_mut().find(|(k, _)| *k == key) {
                    *old = grown;
                } else {
                    map.push((key, grown));
                }
            } else if let Some((_, old)) = map.iter_mut().find(|(k, _)| *k == key) {
                *old = value;
            } else {
                map.push((key, value));
            }
        }
    }
    set_shell_value(env, name, target);
    Ok(())
}

/// Ensure an array variable exists with the requested type (`-a` indexed,
/// `-A` associative). Existing compatible arrays are preserved; scalars are
/// converted to a one-element indexed array.
pub fn declare_in(env: &EnvRef, name: &str, assoc: bool, force_new: bool) {
    let existing = env.borrow().get(name);
    let value = match existing {
        Some(v) if assoc && is_assoc(&v) && !force_new => v,
        Some(v) if !assoc && is_indexed(&v) && !force_new => v,
        Some(Value::Str(s)) if !assoc => Value::array(vec![s]),
        _ => {
            if assoc {
                new_assoc()
            } else {
                new_indexed()
            }
        }
    };
    env.borrow_mut().define(name, value);
}
