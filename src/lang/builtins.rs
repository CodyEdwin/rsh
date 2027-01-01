//! Builtin commands and native expression functions.

use std::cmp::Ordering;
use std::io::{BufRead, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;

use crate::lang::parser::parse_program;
use crate::lang::value::{Callable, EnvRef, RshError, Value, compare_values};
use crate::shell::Shell;

/// Command names dispatched as builtins when they appear in command position.
pub const COMMAND_BUILTINS: &[&str] = &[
    ".", ":", "[", "[[", "alias", "bg", "break", "cd", "command", "continue", "declare", "disown",
    "each", "echo", "env", "eval", "exit", "export", "fg", "first", "help", "jobs", "json", "last",
    "len", "local", "map", "open", "print", "prompt", "pwd", "quit", "read", "return", "save",
    "set", "shift", "skip", "sort", "source", "take", "test", "trap", "type", "typeset", "unalias",
    "unset", "wait", "where",
];

/// Expression builtins installed as native functions in the global scope.
pub const EXPR_BUILTINS: &[&str] = &[
    "print", "len", "str", "int", "float", "range", "ls", "cat", "exists", "env", "read", "join",
    "split", "trim", "upper", "lower", "keys", "values", "type", "first", "last", "take", "skip",
    "map", "where", "each", "sort", "json", "open", "save",
];

pub fn is_command_builtin(name: &str) -> bool {
    COMMAND_BUILTINS.contains(&name)
}

pub fn is_expr_builtin(name: &str) -> bool {
    EXPR_BUILTINS.contains(&name)
}

pub fn install_native_functions(shell: &mut Shell) {
    let table: &[(&'static str, crate::lang::value::NativeFn)] = &[
        ("print", native_print),
        ("len", native_len),
        ("str", native_str),
        ("int", native_int),
        ("float", native_float),
        ("range", native_range),
        ("ls", native_ls),
        ("cat", native_cat),
        ("exists", native_exists),
        ("env", native_env),
        ("read", native_read),
        ("join", native_join),
        ("split", native_split),
        ("trim", native_trim),
        ("upper", native_upper),
        ("lower", native_lower),
        ("keys", native_keys),
        ("values", native_values),
        ("type", native_type),
        ("first", native_first),
        ("last", native_last),
        ("take", native_take),
        ("skip", native_skip),
        ("map", native_map),
        ("where", native_where),
        ("each", native_each),
        ("sort", native_sort),
        ("json", native_json),
        ("open", native_open),
        ("save", native_save),
    ];
    let env = shell.env.clone();
    for (name, func) in table {
        env.borrow_mut().define(
            *name,
            Value::function(
                Some((*name).to_string()),
                Callable::Native { name, func: *func },
            ),
        );
    }
}

/// Expand a leading `~` or `~/...` using `$HOME`.
pub fn expand_tilde(path: &str) -> String {
    if path == "~" {
        return std::env::var("HOME").unwrap_or_else(|_| "/".into());
    }
    if let Some(rest) = path.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}/{rest}");
        }
    }
    path.to_string()
}

fn arg_error(name: &str, expected: &str) -> RshError {
    RshError::new(format!("{name}: expected {expected}"))
}

fn int_arg(name: &str, v: &Value) -> Result<i64, RshError> {
    v.as_int().ok_or_else(|| {
        RshError::new(format!(
            "{name}: expected an integer, got {}",
            v.type_name()
        ))
    })
}

fn len_of(value: &Value) -> Result<i64, RshError> {
    Ok(match value {
        Value::Nil => 0,
        Value::Str(s) => s.chars().count() as i64,
        Value::List(items) => items.len() as i64,
        Value::Map(pairs) => pairs.len() as i64,
        other => {
            return Err(RshError::new(format!(
                "len: cannot take the length of {}",
                other.type_name()
            )));
        }
    })
}

fn source_text(input: &Option<Value>, args: &[String]) -> Value {
    if let Some(a) = args.first() {
        Value::Str(a.clone())
    } else {
        input.clone().unwrap_or(Value::Nil)
    }
}

// ---------------------------------------------------------------------------
// Native expression functions
// ---------------------------------------------------------------------------

fn native_print(shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    let line = args
        .iter()
        .map(Value::to_text)
        .collect::<Vec<_>>()
        .join(" ");
    shell.emit(&format!("{line}\n"));
    Ok(Value::Nil)
}

fn native_len(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    let v = args
        .first()
        .ok_or_else(|| arg_error("len", "one argument"))?;
    Ok(Value::Int(len_of(v)?))
}

fn native_str(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    let v = args
        .first()
        .ok_or_else(|| arg_error("str", "one argument"))?;
    Ok(Value::Str(v.to_text()))
}

fn native_int(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    let v = args
        .first()
        .ok_or_else(|| arg_error("int", "one argument"))?;
    match v {
        Value::Int(i) => Ok(Value::Int(*i)),
        Value::Float(f) => Ok(Value::Int(*f as i64)),
        Value::Bool(b) => Ok(Value::Int(i64::from(*b))),
        Value::Str(s) => {
            if let Ok(i) = s.trim().parse::<i64>() {
                Ok(Value::Int(i))
            } else if let Ok(f) = s.trim().parse::<f64>() {
                Ok(Value::Int(f as i64))
            } else {
                Err(RshError::new(format!(
                    "int: cannot convert '{s}' to an integer"
                )))
            }
        }
        other => Err(RshError::new(format!(
            "int: cannot convert {} to an integer",
            other.type_name()
        ))),
    }
}

fn native_float(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    let v = args
        .first()
        .ok_or_else(|| arg_error("float", "one argument"))?;
    v.as_f64().map(Value::Float).ok_or_else(|| {
        RshError::new(format!(
            "float: cannot convert {} to a number",
            v.type_name()
        ))
    })
}

fn native_range(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.is_empty() || args.len() > 2 {
        return Err(arg_error("range", "one or two arguments"));
    }
    let a = int_arg("range", &args[0])?;
    let (start, end) = if args.len() == 2 {
        // v0 compatibility: range(a, b) is inclusive of b.
        (a, int_arg("range", &args[1])?)
    } else {
        (0, a - 1)
    };
    if end < start {
        return Ok(Value::list(Vec::new()));
    }
    let len = (end as i128) - (start as i128) + 1;
    if len > 10_000_000 {
        return Err(RshError::new("range: too many items"));
    }
    Ok(Value::list((start..=end).map(Value::Int).collect()))
}

fn native_ls(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() > 1 {
        return Err(arg_error("ls", "zero or one argument"));
    }
    let path = args
        .first()
        .map(|v| expand_tilde(&v.to_text()))
        .unwrap_or_else(|| ".".into());
    let mut names = Vec::new();
    let entries =
        std::fs::read_dir(&path).map_err(|e| RshError::new(format!("ls: {path}: {e}")))?;
    for entry in entries {
        let entry = entry.map_err(|e| RshError::new(format!("ls: {path}: {e}")))?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort();
    Ok(Value::list(names.into_iter().map(Value::Str).collect()))
}

fn native_cat(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("cat", "one argument"));
    }
    let path = expand_tilde(&args[0].to_text());
    let bytes = std::fs::read(&path).map_err(|e| RshError::new(format!("cat: {path}: {e}")))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(Value::list(
        text.lines().map(|l| Value::Str(l.to_string())).collect(),
    ))
}

fn native_exists(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("exists", "one argument"));
    }
    let path = expand_tilde(&args[0].to_text());
    Ok(Value::Bool(Path::new(&path).exists()))
}

fn native_env(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("env", "one variable name"));
    }
    let name = args[0].to_text();
    Ok(Value::Str(std::env::var(name).unwrap_or_default()))
}

fn native_read(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() > 1 {
        return Err(arg_error("read", "zero or one argument"));
    }
    if let Some(p) = args.first() {
        print!("{}", p.to_text());
        let _ = std::io::stdout().flush();
    }
    let mut line = String::new();
    let stdin = std::io::stdin();
    let n = stdin
        .lock()
        .read_line(&mut line)
        .map_err(|e| RshError::new(format!("read: {e}")))?;
    if n == 0 {
        return Ok(Value::Str(String::new()));
    }
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    Ok(Value::Str(line))
}

fn native_join(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.is_empty() || args.len() > 2 {
        return Err(arg_error("join", "a list and an optional separator"));
    }
    let sep = args
        .get(1)
        .map(Value::to_text)
        .unwrap_or_else(|| " ".into());
    let Value::List(items) = &args[0] else {
        return Err(RshError::new("join: first argument must be a list"));
    };
    Ok(Value::Str(
        items
            .iter()
            .map(Value::to_text)
            .collect::<Vec<_>>()
            .join(&sep),
    ))
}

fn native_split(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.is_empty() || args.len() > 2 {
        return Err(arg_error("split", "a string and an optional separator"));
    }
    let s = args[0].to_text();
    let parts: Vec<Value> = match args.get(1) {
        Some(v) => s
            .split(&v.to_text())
            .map(|p| Value::Str(p.to_string()))
            .collect(),
        None => s
            .split_whitespace()
            .map(|p| Value::Str(p.to_string()))
            .collect(),
    };
    Ok(Value::list(parts))
}

fn native_trim(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("trim", "one argument"));
    }
    Ok(Value::Str(args[0].to_text().trim().to_string()))
}

fn native_upper(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("upper", "one argument"));
    }
    Ok(Value::Str(args[0].to_text().to_uppercase()))
}

fn native_lower(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("lower", "one argument"));
    }
    Ok(Value::Str(args[0].to_text().to_lowercase()))
}

fn native_keys(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("keys", "one argument"));
    }
    match &args[0] {
        Value::Map(pairs) => Ok(Value::list(
            pairs.iter().map(|(k, _)| Value::Str(k.clone())).collect(),
        )),
        other => Err(RshError::new(format!(
            "keys: expected a map, got {}",
            other.type_name()
        ))),
    }
}

fn native_values(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("values", "one argument"));
    }
    match &args[0] {
        Value::Map(pairs) => Ok(Value::list(pairs.iter().map(|(_, v)| v.clone()).collect())),
        other => Err(RshError::new(format!(
            "values: expected a map, got {}",
            other.type_name()
        ))),
    }
}

fn native_type(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("type", "one argument"));
    }
    Ok(Value::Str(args[0].type_name().to_string()))
}

fn first_value(v: &Value, name: &str) -> Result<Value, RshError> {
    match v {
        Value::List(items) => Ok(items.first().cloned().unwrap_or(Value::Nil)),
        Value::Str(s) => Ok(s
            .chars()
            .next()
            .map(|c| Value::Str(c.to_string()))
            .unwrap_or(Value::Nil)),
        Value::Nil => Ok(Value::Nil),
        other => Err(RshError::new(format!(
            "{name}: cannot take an item from {}",
            other.type_name()
        ))),
    }
}

fn last_value(v: &Value, name: &str) -> Result<Value, RshError> {
    match v {
        Value::List(items) => Ok(items.last().cloned().unwrap_or(Value::Nil)),
        Value::Str(s) => Ok(s
            .chars()
            .next_back()
            .map(|c| Value::Str(c.to_string()))
            .unwrap_or(Value::Nil)),
        Value::Nil => Ok(Value::Nil),
        other => Err(RshError::new(format!(
            "{name}: cannot take an item from {}",
            other.type_name()
        ))),
    }
}

fn native_first(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    let v = args
        .first()
        .ok_or_else(|| arg_error("first", "one argument"))?;
    first_value(v, "first")
}

fn native_last(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    let v = args
        .first()
        .ok_or_else(|| arg_error("last", "one argument"))?;
    last_value(v, "last")
}

fn slice_value(v: &Value, n: i64, take: bool, name: &str) -> Result<Value, RshError> {
    match v {
        Value::List(items) => {
            let len = items.len() as i64;
            let out: Vec<Value> = if take {
                let end = if n < 0 { (len + n).max(0) } else { n.min(len) };
                items[..end as usize].to_vec()
            } else {
                let start = if n < 0 { (len + n).max(0) } else { n.min(len) };
                items[start as usize..].to_vec()
            };
            Ok(Value::list(out))
        }
        Value::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            let len = chars.len() as i64;
            let out: String = if take {
                let end = if n < 0 { (len + n).max(0) } else { n.min(len) };
                chars[..end as usize].iter().collect()
            } else {
                let start = if n < 0 { (len + n).max(0) } else { n.min(len) };
                chars[start as usize..].iter().collect()
            };
            Ok(Value::Str(out))
        }
        Value::Nil => Ok(Value::list(Vec::new())),
        other => Err(RshError::new(format!(
            "{name}: cannot slice {}",
            other.type_name()
        ))),
    }
}

fn native_take(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.is_empty() || args.len() > 2 {
        return Err(arg_error("take", "a value and an optional count"));
    }
    let n = match args.get(1) {
        Some(v) => int_arg("take", v)?,
        None => 10,
    };
    slice_value(&args[0], n, true, "take")
}

fn native_skip(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.is_empty() || args.len() > 2 {
        return Err(arg_error("skip", "a value and an optional count"));
    }
    let n = match args.get(1) {
        Some(v) => int_arg("skip", v)?,
        None => 0,
    };
    slice_value(&args[0], n, false, "skip")
}

fn function_arg<'a>(args: &'a [Value], index: usize, name: &str) -> Result<&'a Value, RshError> {
    let Some(v) = args.get(index) else {
        return Err(arg_error(name, "a function argument"));
    };
    if matches!(v, Value::Function(_)) {
        Ok(v)
    } else {
        Err(RshError::new(format!(
            "{name}: expected a function, got {}",
            v.type_name()
        )))
    }
}

fn native_map(shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 2 {
        return Err(arg_error("map", "a list and a function"));
    }
    let func = function_arg(args, 1, "map")?.clone();
    let items = args[0].iter_values()?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(shell.call_value(&func, vec![item])?);
    }
    Ok(Value::list(out))
}

fn native_where(shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 2 {
        return Err(arg_error("where", "a list and a function"));
    }
    let func = function_arg(args, 1, "where")?.clone();
    let items = args[0].iter_values()?;
    let mut out = Vec::new();
    for item in items {
        let keep = shell.call_value(&func, vec![item.clone()])?;
        if keep.truthy() {
            out.push(item);
        }
    }
    Ok(Value::list(out))
}

fn native_each(shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 2 {
        return Err(arg_error("each", "a list and a function"));
    }
    let func = function_arg(args, 1, "each")?.clone();
    let items = args[0].iter_values()?;
    let mut out = Vec::new();
    for item in items {
        let v = shell.call_value(&func, vec![item])?;
        if !v.is_nil() {
            out.push(v);
        }
    }
    Ok(Value::list(out))
}

fn native_sort(shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.is_empty() || args.len() > 2 {
        return Err(arg_error("sort", "a list and an optional key function"));
    }
    let items = args[0].iter_values()?;
    if args.len() == 1 {
        let mut sorted = items;
        sorted.sort_by(compare_values);
        return Ok(Value::list(sorted));
    }
    let func = function_arg(args, 1, "sort")?.clone();
    let mut decorated = Vec::with_capacity(items.len());
    for item in items {
        let key = shell.call_value(&func, vec![item.clone()])?;
        decorated.push((key, item));
    }
    decorated.sort_by(|a, b| compare_values(&a.0, &b.0));
    Ok(Value::list(
        decorated.into_iter().map(|(_, item)| item).collect(),
    ))
}

fn native_json(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("json", "one argument"));
    }
    let json = serde_json::to_string_pretty(&args[0].to_json())
        .map_err(|e| RshError::new(format!("json: {e}")))?;
    Ok(Value::Str(json))
}

fn native_open(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 1 {
        return Err(arg_error("open", "one path"));
    }
    let path = expand_tilde(&args[0].to_text());
    let bytes = std::fs::read(&path).map_err(|e| RshError::new(format!("open: {path}: {e}")))?;
    Ok(Value::Str(String::from_utf8_lossy(&bytes).into_owned()))
}

fn native_save(_shell: &mut Shell, args: &[Value]) -> Result<Value, RshError> {
    if args.len() != 2 {
        return Err(arg_error("save", "a path and data"));
    }
    let path = expand_tilde(&args[0].to_text());
    std::fs::write(&path, args[1].to_text())
        .map_err(|e| RshError::new(format!("save: {path}: {e}")))?;
    Ok(Value::Nil)
}

// ---------------------------------------------------------------------------
// Command builtins
// ---------------------------------------------------------------------------

/// Dispatch a command builtin. `args` are expanded words, `blocks` are
/// evaluated block arguments (closures) and `input` is the value piped in.
pub fn run_builtin(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    args: &[String],
    blocks: &[Value],
    input: Option<Value>,
) -> Result<Value, RshError> {
    match name {
        "print" => bi_print(shell, args, &input, false),
        "echo" => bi_print(shell, args, &input, true),
        "cd" => bi_cd(args),
        "pwd" => {
            let p = std::env::current_dir().map_err(|e| RshError::new(format!("pwd: {e}")))?;
            Ok(Value::Str(p.to_string_lossy().into_owned()))
        }
        "env" => {
            let mut map: Vec<(String, Value)> =
                std::env::vars().map(|(k, v)| (k, Value::Str(v))).collect();
            map.sort_by(|a, b| a.0.cmp(&b.0));
            Ok(Value::map(map))
        }
        "len" => {
            let v = source_text(&input, args);
            Ok(Value::Int(len_of(&v)?))
        }
        "first" => {
            if let Some(a) = args.first() {
                return Ok(a
                    .chars()
                    .next()
                    .map(|c| Value::Str(c.to_string()))
                    .unwrap_or(Value::Nil));
            }
            match input.clone().unwrap_or(Value::Nil) {
                Value::List(items) => Ok(items.first().cloned().unwrap_or(Value::Nil)),
                Value::Str(s) => Ok(s
                    .chars()
                    .next()
                    .map(|c| Value::Str(c.to_string()))
                    .unwrap_or(Value::Nil)),
                Value::Nil => Ok(Value::Nil),
                other => Err(RshError::new(format!(
                    "first: cannot take the first item of {}",
                    other.type_name()
                ))),
            }
        }
        "last" => {
            if let Some(a) = args.first() {
                return Ok(a
                    .chars()
                    .next_back()
                    .map(|c| Value::Str(c.to_string()))
                    .unwrap_or(Value::Nil));
            }
            match input.clone().unwrap_or(Value::Nil) {
                Value::List(items) => Ok(items.last().cloned().unwrap_or(Value::Nil)),
                Value::Str(s) => Ok(s
                    .chars()
                    .next_back()
                    .map(|c| Value::Str(c.to_string()))
                    .unwrap_or(Value::Nil)),
                Value::Nil => Ok(Value::Nil),
                other => Err(RshError::new(format!(
                    "last: cannot take the last item of {}",
                    other.type_name()
                ))),
            }
        }
        "take" => bi_slice(args, &input, true),
        "skip" => bi_slice(args, &input, false),
        "where" => bi_where(shell, blocks, &input),
        "each" => bi_each(shell, blocks, &input),
        "map" => bi_map(shell, blocks, &input),
        "sort" => bi_sort(shell, blocks, &input),
        "json" => {
            let v = source_text(&input, args);
            let json = serde_json::to_string_pretty(&v.to_json())
                .map_err(|e| RshError::new(format!("json: {e}")))?;
            Ok(Value::Str(json))
        }
        "open" => {
            let Some(path) = args.first() else {
                return Err(RshError::new("open needs a path"));
            };
            let path = expand_tilde(path);
            let bytes =
                std::fs::read(&path).map_err(|e| RshError::new(format!("open: {path}: {e}")))?;
            Ok(Value::Str(String::from_utf8_lossy(&bytes).into_owned()))
        }
        "save" => {
            let Some(path) = args.first() else {
                return Err(RshError::new("save needs a path"));
            };
            let path = expand_tilde(path);
            let data = args
                .get(1)
                .cloned()
                .unwrap_or_else(|| input.clone().unwrap_or(Value::Nil).to_text());
            std::fs::write(&path, data).map_err(|e| RshError::new(format!("save: {path}: {e}")))?;
            Ok(Value::Nil)
        }
        "help" => {
            shell.emit(HELP_TEXT);
            Ok(Value::Nil)
        }
        "alias" => bi_alias(shell, args),
        "unalias" => {
            for name in args {
                shell.aliases.remove(name);
            }
            Ok(Value::Nil)
        }
        "export" => bi_export(shell, env, args),
        "unset" => bi_unset(shell, env, args),
        "local" => bi_local(shell, env, args),
        "declare" | "typeset" => bi_declare(shell, env, args),
        "return" => bi_return(shell, args),
        "source" | "." => bi_source(shell, env, args),
        ":" => Ok(Value::Nil),
        "shift" => bi_shift(shell, args),
        "break" | "continue" => bi_loop_control(shell, name, args),
        "set" => bi_set(shell, args),
        "eval" => bi_eval(shell, env, args),
        "type" => bi_type(shell, env, args),
        "command" => bi_command(shell, env, args, &input),
        "read" => bi_read(shell, env, args, &input),
        "trap" => bi_trap(shell, args),
        "test" | "[" | "[[" => bi_test(shell, env, name, args),
        "prompt" => {
            match shell.prompt.apply_command(args) {
                Ok(Some(msg)) => {
                    shell.emit(&format!("{msg}\n"));
                }
                Ok(None) => {}
                Err(msg) => return Err(RshError::new(msg)),
            }
            Ok(Value::Nil)
        }
        "exit" | "quit" => {
            let code = if let Some(a) = args.first() {
                a.parse::<i64>()
                    .map_err(|_| RshError::new(format!("exit: not a number: '{a}'")))?
                    as i32
            } else {
                shell.last_status
            };
            shell.exit_requested = Some(code & 0xff);
            Ok(Value::Nil)
        }
        "jobs" => crate::exec::jobs::bi_jobs(shell, args),
        "fg" => crate::exec::jobs::bi_fg(shell, args),
        "bg" => crate::exec::jobs::bi_bg(shell, args),
        "wait" => crate::exec::jobs::bi_wait(shell, args),
        "disown" => crate::exec::jobs::bi_disown(shell, args),
        other => Err(RshError::new(format!("unknown builtin: {other}"))),
    }
}

fn bi_print(
    shell: &mut Shell,
    args: &[String],
    input: &Option<Value>,
    is_echo: bool,
) -> Result<Value, RshError> {
    let mut newline = true;
    let mut start = 0usize;
    if is_echo && args.first().map(String::as_str) == Some("-n") {
        newline = false;
        start = 1;
    }
    let args = &args[start..];
    let mut text = if !args.is_empty() {
        args.join(" ")
    } else if let Some(v) = input {
        v.to_text()
    } else {
        String::new()
    };
    if newline {
        text.push('\n');
    }
    shell.emit(&text);
    Ok(Value::Nil)
}

fn bi_cd(args: &[String]) -> Result<Value, RshError> {
    let target = match args.first() {
        Some(t) if t == "-" => {
            std::env::var("OLDPWD").map_err(|_| RshError::new("cd: OLDPWD is not set"))?
        }
        Some(t) => expand_tilde(t),
        None => std::env::var("HOME").unwrap_or_else(|_| "/".into()),
    };
    let old = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::env::set_current_dir(&target).map_err(|e| RshError::new(format!("cd: {target}: {e}")))?;
    let new = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    // SAFETY: the shell mutates its environment on the main thread; no
    // concurrent code reads these variables.
    unsafe {
        std::env::set_var("OLDPWD", old);
        std::env::set_var("PWD", new);
    }
    Ok(Value::Nil)
}

fn bi_slice(args: &[String], input: &Option<Value>, take: bool) -> Result<Value, RshError> {
    let name = if take { "take" } else { "skip" };
    let n: i64 = match args.first() {
        Some(a) => a
            .parse()
            .map_err(|_| RshError::new(format!("{name}: expected an integer, got '{a}'")))?,
        None => {
            if take {
                10
            } else {
                0
            }
        }
    };
    match input.clone().unwrap_or(Value::Nil) {
        Value::List(items) => {
            let len = items.len() as i64;
            let out: Vec<Value> = if take {
                let end = if n < 0 { (len + n).max(0) } else { n.min(len) };
                items[..end as usize].to_vec()
            } else {
                let start = if n < 0 { (len + n).max(0) } else { n.min(len) };
                items[start as usize..].to_vec()
            };
            Ok(Value::list(out))
        }
        Value::Str(s) => {
            let chars: Vec<char> = s.chars().collect();
            let len = chars.len() as i64;
            let out: String = if take {
                let end = if n < 0 { (len + n).max(0) } else { n.min(len) };
                chars[..end as usize].iter().collect()
            } else {
                let start = if n < 0 { (len + n).max(0) } else { n.min(len) };
                chars[start as usize..].iter().collect()
            };
            Ok(Value::Str(out))
        }
        Value::Nil => Ok(Value::list(Vec::new())),
        other => Err(RshError::new(format!(
            "{name}: cannot slice {}",
            other.type_name()
        ))),
    }
}

fn closure_arg<'a>(blocks: &'a [Value], name: &str) -> Result<&'a Value, RshError> {
    let Some(block) = blocks.first() else {
        return Err(RshError::new(format!(
            "{name} needs a block: {name} {{ |x| ... }}"
        )));
    };
    if !matches!(block, Value::Function(_)) {
        return Err(RshError::new(format!("{name}: block is not a function")));
    }
    Ok(block)
}

fn bi_where(shell: &mut Shell, blocks: &[Value], input: &Option<Value>) -> Result<Value, RshError> {
    let func = closure_arg(blocks, "where")?.clone();
    let items = input.clone().unwrap_or(Value::Nil).iter_values()?;
    let mut out = Vec::new();
    for item in items {
        let keep = shell.call_value(&func, vec![item.clone()])?;
        if keep.truthy() {
            out.push(item);
        }
    }
    Ok(Value::list(out))
}

fn bi_each(shell: &mut Shell, blocks: &[Value], input: &Option<Value>) -> Result<Value, RshError> {
    let func = closure_arg(blocks, "each")?.clone();
    let items = input.clone().unwrap_or(Value::Nil).iter_values()?;
    let mut out = Vec::new();
    for item in items {
        let v = shell.call_value(&func, vec![item])?;
        if !v.is_nil() {
            out.push(v);
        }
    }
    Ok(Value::list(out))
}

fn bi_map(shell: &mut Shell, blocks: &[Value], input: &Option<Value>) -> Result<Value, RshError> {
    let func = closure_arg(blocks, "map")?.clone();
    let items = input.clone().unwrap_or(Value::Nil).iter_values()?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(shell.call_value(&func, vec![item])?);
    }
    Ok(Value::list(out))
}

fn bi_sort(shell: &mut Shell, blocks: &[Value], input: &Option<Value>) -> Result<Value, RshError> {
    let items = input.clone().unwrap_or(Value::Nil).iter_values()?;
    if blocks.is_empty() {
        let mut sorted = items;
        sorted.sort_by(compare_values);
        return Ok(Value::list(sorted));
    }
    let func = closure_arg(blocks, "sort")?.clone();
    let mut decorated = Vec::with_capacity(items.len());
    for item in items {
        let key = shell.call_value(&func, vec![item.clone()])?;
        decorated.push((key, item));
    }
    decorated.sort_by(|a, b| compare_values(&a.0, &b.0).then(Ordering::Equal));
    Ok(Value::list(
        decorated.into_iter().map(|(_, item)| item).collect(),
    ))
}

pub fn strip_quotes(value: &str) -> String {
    let v = value.trim();
    if v.len() >= 2
        && ((v.starts_with('\'') && v.ends_with('\'')) || (v.starts_with('"') && v.ends_with('"')))
    {
        v[1..v.len() - 1].to_string()
    } else {
        v.to_string()
    }
}

fn bi_alias(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    if args.is_empty() {
        let mut text = String::new();
        for (name, value) in &shell.aliases {
            text.push_str(&format!("alias {name}='{value}'\n"));
        }
        shell.emit(&text);
        return Ok(Value::Nil);
    }
    for item in args {
        if let Some((name, value)) = item.split_once('=') {
            let name = name.trim();
            if name.is_empty() {
                return Err(RshError::new("alias: empty alias name"));
            }
            shell.aliases.insert(name.to_string(), strip_quotes(value));
        }
    }
    Ok(Value::Nil)
}

/// Assign a variable for a shell builtin: dynamic in function frames (update
/// a local/caller-local or create a global), otherwise the current scope.
fn assign_var(env: &EnvRef, name: &str, value: Value) {
    let mut scope = env.borrow_mut();
    if scope.in_function_scope() {
        scope.assign_shell(name, value);
    } else {
        scope.define(name.to_string(), value);
    }
}

fn is_valid_shell_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn bi_export(shell: &mut Shell, env: &EnvRef, args: &[String]) -> Result<Value, RshError> {
    for item in args {
        if item == "--" {
            continue;
        }
        if let Some((name, value)) = item.split_once('=') {
            let name = name.trim();
            if name.is_empty() {
                return Err(RshError::new("export: empty variable name"));
            }
            let value = strip_quotes(value);
            shell.exported.insert(name.to_string());
            assign_var(env, name, Value::Str(value.clone()));
            crate::exec::functions::export_env_var(shell, name, &value);
        } else if !item.trim().is_empty() {
            // `export NAME` marks an existing value for export by copying it
            // into the process environment when a value exists.
            let name = item.trim();
            shell.exported.insert(name.to_string());
            if let Some(v) = env.borrow().get(name) {
                let text = v.to_text();
                crate::exec::functions::export_env_var(shell, name, &text);
            }
        }
    }
    Ok(Value::Nil)
}

fn unset_variable(shell: &mut Shell, env: &EnvRef, name: &str) {
    // SAFETY: environment mutation happens on the shell thread.
    unsafe {
        std::env::remove_var(name);
    }
    // bash: `unset` drops the export attribute as well, so a later plain
    // assignment does not become visible to children.
    shell.exported.remove(name);
    env.borrow_mut().unset_visible(name);
}

fn bi_unset(shell: &mut Shell, env: &EnvRef, args: &[String]) -> Result<Value, RshError> {
    let mut mode_function = false;
    let mut mode_variable = false;
    let mut names: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "--" => {}
            "-f" => mode_function = true,
            "-v" => mode_variable = true,
            s if s.starts_with('-') && s.len() > 1 => {
                if s[1..].chars().all(|c| c == 'f' || c == 'v') {
                    for c in s[1..].chars() {
                        if c == 'f' {
                            mode_function = true;
                        } else {
                            mode_variable = true;
                        }
                    }
                } else {
                    return Err(RshError::new(format!("unset: invalid option '{s}'")));
                }
            }
            other => names.push(other),
        }
    }
    for name in names {
        let name = name.trim();
        if mode_function {
            shell.functions.remove(name);
            continue;
        }
        if let Some((base, subscript)) = crate::lang::arrays::parse_subscripted(name) {
            if crate::lang::arrays::unset_element(
                shell,
                env,
                base,
                subscript,
                crate::lang::ast::Span::default(),
            )? {
                continue;
            }
        }
        if mode_variable {
            unset_variable(shell, env, name);
            continue;
        }
        // Plain `unset NAME`: remove the variable if present, otherwise a
        // shell function of that name.
        let had_var = env.borrow().get(name).is_some();
        if had_var {
            unset_variable(shell, env, name);
        } else {
            shell.functions.remove(name);
        }
    }
    Ok(Value::Nil)
}

fn bi_local(shell: &mut Shell, env: &EnvRef, args: &[String]) -> Result<Value, RshError> {
    if shell.function_depth == 0 {
        eprintln!("rsh: local: can only be used in a function");
        shell.last_status = 1;
        return Ok(Value::Nil);
    }
    let frame = match shell.local_frames.last() {
        Some(frame) => frame.clone(),
        None => env.clone(),
    };
    let mut assoc = false;
    let mut array_flag = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            i += 1;
            break;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            let mut valid = true;
            for ch in arg[1..].chars() {
                match ch {
                    'a' => {
                        array_flag = true;
                        assoc = false;
                    }
                    'A' => {
                        array_flag = true;
                        assoc = true;
                    }
                    'g' => {}
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if !valid {
                eprintln!("rsh: local: unsupported option '{arg}'");
                shell.last_status = 2;
                return Ok(Value::Nil);
            }
            i += 1;
            continue;
        }
        break;
    }
    for arg in &args[i..] {
        if arg == "--" {
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 && !arg.contains('=') {
            eprintln!("rsh: local: unsupported option '{arg}'");
            shell.last_status = 2;
            return Ok(Value::Nil);
        }
        if let Some((name, value)) = arg.split_once('=') {
            if !is_valid_shell_name(name) {
                eprintln!("rsh: local: `{arg}`: not a valid identifier");
                shell.last_status = 1;
                return Ok(Value::Nil);
            }
            if array_flag {
                crate::lang::arrays::declare_in(&frame, name, assoc, false);
                continue;
            }
            if std::env::var_os(name).is_some() {
                crate::exec::functions::backup_process_env(shell, name);
                // SAFETY: environment mutation happens on the shell thread.
                unsafe {
                    std::env::set_var(name, value);
                }
            }
            frame
                .borrow_mut()
                .define(name.to_string(), Value::Str(value.to_string()));
        } else {
            let name = arg.as_str();
            if !is_valid_shell_name(name) {
                eprintln!("rsh: local: `{arg}`: not a valid identifier");
                shell.last_status = 1;
                return Ok(Value::Nil);
            }
            if array_flag {
                crate::lang::arrays::declare_in(&frame, name, assoc, false);
            } else {
                frame
                    .borrow_mut()
                    .define(name.to_string(), Value::Str(String::new()));
            }
        }
    }
    Ok(Value::Nil)
}

fn bi_declare(shell: &mut Shell, env: &EnvRef, args: &[String]) -> Result<Value, RshError> {
    let mut assoc = false;
    let mut indexed = false;
    let mut global = false;
    let mut print_mode = false;
    let mut names: Vec<&String> = Vec::new();
    for arg in args {
        if arg == "--" {
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 && !arg.starts_with("--") {
            let mut valid = true;
            for ch in arg[1..].chars() {
                match ch {
                    'a' => indexed = true,
                    'A' => assoc = true,
                    'g' => global = true,
                    'p' => print_mode = true,
                    _ => {
                        valid = false;
                        break;
                    }
                }
            }
            if !valid {
                eprintln!("rsh: declare: unsupported option '{arg}'");
                shell.last_status = 2;
                return Ok(Value::Nil);
            }
            continue;
        }
        names.push(arg);
    }
    let target = if global {
        env.clone()
    } else if shell.function_depth > 0 {
        shell
            .local_frames
            .last()
            .cloned()
            .unwrap_or_else(|| env.clone())
    } else {
        env.clone()
    };
    for item in names {
        if print_mode {
            if let Some(value) = env.borrow().get(item.as_str()) {
                match value {
                    Value::Array(items) => {
                        let rendered: Vec<String> = items
                            .borrow()
                            .iter()
                            .enumerate()
                            .filter_map(|(idx, slot)| {
                                slot.as_ref().map(|v| format!("[{idx}]=\"{v}\""))
                            })
                            .collect();
                        shell.emit(&format!("declare -a {}=({})\n", item, rendered.join(" ")));
                    }
                    Value::Assoc(pairs) => {
                        let rendered: Vec<String> = pairs
                            .borrow()
                            .iter()
                            .map(|(k, v)| format!("[{k}]=\"{v}\""))
                            .collect();
                        shell.emit(&format!("declare -A {}=({})\n", item, rendered.join(" ")));
                    }
                    other => shell.emit(&format!("declare -- {}=\"{}\"\n", item, other.to_text())),
                }
            }
            continue;
        }
        if let Some((name, value)) = item.split_once('=') {
            if !is_valid_shell_name(name) {
                eprintln!("rsh: declare: `{item}`: not a valid identifier");
                shell.last_status = 1;
                return Ok(Value::Nil);
            }
            if indexed || assoc {
                crate::lang::arrays::declare_in(&target, name, assoc, false);
            } else if global {
                target
                    .borrow_mut()
                    .define_global(name, Value::Str(value.to_string()));
            } else {
                assign_var(&target, name, Value::Str(value.to_string()));
            }
            continue;
        }
        let name = item.as_str();
        if !is_valid_shell_name(name) {
            eprintln!("rsh: declare: `{item}`: not a valid identifier");
            shell.last_status = 1;
            return Ok(Value::Nil);
        }
        if indexed || assoc {
            if global {
                let value = if assoc {
                    crate::lang::arrays::new_assoc()
                } else {
                    crate::lang::arrays::new_indexed()
                };
                target.borrow_mut().define_global(name, value);
            } else {
                crate::lang::arrays::declare_in(&target, name, assoc, false);
            }
        } else if global {
            target
                .borrow_mut()
                .define_global(name, Value::Str(String::new()));
        } else {
            assign_var(&target, name, Value::Str(String::new()));
        }
    }
    Ok(Value::Nil)
}

fn bi_return(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    if shell.function_depth == 0 {
        eprintln!("rsh: return: can only `return' from a function or sourced script");
        shell.last_status = 2;
        return Ok(Value::Nil);
    }
    let code = if let Some(arg) = args.first() {
        match arg.trim().parse::<i32>() {
            Ok(code) => code,
            Err(_) => {
                eprintln!("rsh: return: {arg}: numeric argument required");
                shell.last_status = 2;
                return Ok(Value::Nil);
            }
        }
    } else {
        shell.last_status
    };
    shell.last_status = code;
    shell.return_requested = Some(code);
    Ok(Value::Nil)
}

fn bi_source(shell: &mut Shell, env: &EnvRef, args: &[String]) -> Result<Value, RshError> {
    let Some(first) = args.first() else {
        return Err(RshError::new("source: filename argument required"));
    };
    let path = expand_tilde(first);
    let text = std::fs::read_to_string(&path).map_err(|e| RshError::new(format!("source: {e}")))?;
    let program = parse_program(&text)?;
    // `. file arg1 arg2` temporarily sets the positional parameters.
    let saved_positional = if args.len() > 1 {
        Some(std::mem::replace(&mut shell.positional, args[1..].to_vec()))
    } else {
        None
    };
    // bash reports a sourced file as a `source` frame (only visible in
    // FUNCNAME when called from inside a function); BASH_SOURCE records the
    // file name and BASH_LINENO the caller line in the previous file.
    let saved_source_name = shell.source_name.clone();
    let call_line = shell.current_line;
    if !shell.frames.is_empty() {
        shell.frames.push(crate::shell::Frame {
            name: Some("source".to_string()),
            line: call_line,
            source: path.clone(),
        });
    } else {
        shell.frames.push(crate::shell::Frame {
            name: None,
            line: call_line,
            source: path.clone(),
        });
    }
    shell.source_name = path.clone();
    shell.sync_introspection();
    let result = if program.stmts.is_empty() {
        shell.last_status = 0;
        Ok(Value::Nil)
    } else {
        shell.run_program_result(&program, env)
    };
    if let Some(saved) = saved_positional {
        shell.positional = saved;
    }
    shell.frames.pop();
    shell.source_name = saved_source_name;
    shell.sync_introspection();
    result?;
    Ok(Value::Nil)
}

fn bi_set(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    let mut i = 0usize;
    let print_options = |shell: &mut Shell| {
        let onoff = |b: bool| if b { "on" } else { "off" };
        shell.emit(&format!("errexit         {}\n", onoff(shell.errexit)));
        shell.emit(&format!("nounset         {}\n", onoff(shell.nounset)));
        shell.emit(&format!("pipefail        {}\n", onoff(shell.pipefail)));
        shell.emit(&format!("xtrace          {}\n", onoff(shell.xtrace)));
        shell.emit(&format!("noglob          {}\n", onoff(shell.noglob)));
        shell.emit(&format!("noclobber       {}\n", onoff(shell.noclobber)));
    };
    while i < args.len() {
        let arg = &args[i];
        if arg == "--" {
            shell.positional = args[i + 1..].to_vec();
            return Ok(Value::Nil);
        }
        let mut chars = arg.chars();
        let Some(first) = chars.next() else {
            i += 1;
            continue;
        };
        if first != '-' && first != '+' {
            // `set a b c` sets positional parameters.
            shell.positional = args[i..].to_vec();
            return Ok(Value::Nil);
        }
        let enable = first == '-';
        let opts: Vec<char> = chars.collect();
        if opts.is_empty() {
            i += 1;
            continue;
        }
        let mut j = 0usize;
        while j < opts.len() {
            match opts[j] {
                'e' => shell.errexit = enable,
                'u' => shell.nounset = enable,
                'x' => shell.xtrace = enable,
                'f' => shell.noglob = enable,
                'C' => shell.noclobber = enable,
                'E' | 'v' | 'h' | 'B' | 'm' => {}
                'o' => {
                    let rest_is_name = j + 1 == opts.len();
                    let name = if rest_is_name {
                        args.get(i + 1).filter(|n| !n.starts_with(['-', '+']))
                    } else {
                        None
                    };
                    let Some(name) = name else {
                        print_options(shell);
                        j += 1;
                        continue;
                    };
                    match name.as_str() {
                        "pipefail" => shell.pipefail = enable,
                        "errexit" => shell.errexit = enable,
                        "nounset" => shell.nounset = enable,
                        "xtrace" => shell.xtrace = enable,
                        "noglob" => shell.noglob = enable,
                        "noclobber" => shell.noclobber = enable,
                        "verbose" => {}
                        other => {
                            return Err(RshError::new(format!("set: invalid option '{other}'")));
                        }
                    }
                    i += 1;
                    j += 1;
                    continue;
                }
                other => {
                    return Err(RshError::new(format!("set: invalid option '-{other}'")));
                }
            }
            j += 1;
        }
        i += 1;
    }
    Ok(Value::Nil)
}

/// `trap [-lpP] [[action] signal_spec ...]`, matching bash's operand grammar:
///
/// * no operands, or `--` alone: print every trap (`trap -p` form);
/// * `-p`: print the named traps (or all of them);
/// * `-P`: print the *action text* of the named traps;
/// * `-l`: list signal names and numbers;
/// * one operand: a signal spec to reset, or a usage error when it is not a
///   signal (`trap USR1` resets SIGHUP-free; `trap bogus` exits 2);
/// * `action sig...` / `- sig...`: set or reset each listed signal, where an
///   empty action (`trap '' SIG`) means "ignore".
///
/// Signals that were ignored when the shell started stay ignored: a
/// non-interactive shell can neither trap nor reset them (POSIX), and bash
/// silently keeps them that way.
fn bi_trap(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    use crate::exec::traps;
    let is_exit = |s: &str| s == "0" || s.eq_ignore_ascii_case("EXIT");

    let mut print_mode = false;
    let mut print_action = false;
    let mut list_only = false;
    let mut saw_dashdash = false;
    let mut rest = args;
    while let Some(first) = rest.first() {
        match first.as_str() {
            "-p" => {
                print_mode = true;
                rest = &rest[1..];
            }
            "-P" => {
                print_action = true;
                rest = &rest[1..];
            }
            "-l" => {
                list_only = true;
                rest = &rest[1..];
            }
            "--" => {
                saw_dashdash = true;
                rest = &rest[1..];
                break;
            }
            _ => break,
        }
    }

    if list_only {
        shell.emit(&traps::signal_listing());
        shell.last_status = 0;
        return Ok(Value::Nil);
    }

    // `trap` / `trap --` / `trap -p` with nothing else print all traps.
    if rest.is_empty() {
        if print_action {
            eprintln!("rsh: trap: -P requires at least one signal name");
            shell.last_status = 2;
            return Ok(Value::Nil);
        }
        if args.is_empty() || print_mode || saw_dashdash {
            print_trap_list(shell, None, false);
        }
        shell.last_status = 0;
        return Ok(Value::Nil);
    }

    // `trap -p SIG...` / `trap -P SIG...`
    if print_mode || print_action {
        // bash: `-p` prints `trap -- 'cmd' SIG`, `-P` prints the action alone.
        let ok = print_trap_list(shell, Some(rest), print_action);
        shell.last_status = i32::from(!ok);
        return Ok(Value::Nil);
    }

    // A single operand is a signal spec to reset, not an action. An unknown
    // one is a usage error (bash: `trap bogus` -> status 2).
    if rest.len() == 1 {
        let spec = &rest[0];
        if is_exit(spec) {
            shell.exit_trap = None;
            shell.last_status = 0;
            return Ok(Value::Nil);
        }
        if traps::signal_number(spec).is_none() {
            eprintln!("rsh: trap: usage: trap [-Plp] [[action] signal_spec ...]");
            shell.last_status = 2;
            return Ok(Value::Nil);
        }
        reset_trap(shell, spec);
        shell.last_status = 0;
        return Ok(Value::Nil);
    }

    // `trap - SIG...` resets the listed traps. A bare `trap -` is a usage error
    // that leaves every trap untouched.
    if rest[0] == "-" {
        let specs = &rest[1..];
        if specs.is_empty() {
            eprintln!("rsh: trap: usage: trap [-Plp] [[action] signal_spec ...]");
            shell.last_status = 2;
            return Ok(Value::Nil);
        }
        for spec in specs {
            if is_exit(spec) {
                shell.exit_trap = None;
                continue;
            }
            if !reset_trap(shell, spec) {
                shell.last_status = 1;
                return Ok(Value::Nil);
            }
        }
        shell.last_status = 0;
        return Ok(Value::Nil);
    }

    // `action sig...`
    let cmd = &rest[0];
    for spec in &rest[1..] {
        if is_exit(spec) {
            shell.exit_trap = Some(cmd.clone());
            continue;
        }
        let Some(sig) = traps::signal_number(spec) else {
            eprintln!("rsh: trap: {spec}: invalid signal specification");
            shell.last_status = 1;
            return Ok(Value::Nil);
        };
        if shell.inherited_ignored.contains(&sig) {
            continue;
        }
        shell.signal_traps.insert(sig, cmd.clone());
        if cmd.is_empty() {
            // `trap '' SIG` ignores the signal completely.
            traps::ignore_signal(sig);
        } else {
            traps::install_pending_handler(sig);
        }
    }
    shell.last_status = 0;
    Ok(Value::Nil)
}

/// Reset one trap (`trap - SIG` / `trap SIG`). Reports the diagnostic and
/// returns false when `spec` is not a signal.
fn reset_trap(shell: &mut Shell, spec: &str) -> bool {
    use crate::exec::traps;
    let Some(sig) = traps::signal_number(spec) else {
        eprintln!("rsh: trap: {spec}: invalid signal specification");
        return false;
    };
    // POSIX: a signal ignored on entry cannot be reset by a non-interactive
    // shell; bash silently keeps it ignored.
    if shell.inherited_ignored.contains(&sig) {
        return true;
    }
    shell.signal_traps.remove(&sig);
    traps::reset_signal(sig);
    true
}

/// Print traps in bash's `trap -- 'cmd' SIGNAME` form. With `specs` as `None`
/// every trap is printed (EXIT first, then signals in signal-number order);
/// with `Some`, only the named ones. `action_only` prints just the action text
/// (bash's `trap -P`). Returns false when a named spec was not a signal, so
/// the caller can set a non-zero status while still printing the good ones.
fn print_trap_list(shell: &mut Shell, specs: Option<&[String]>, action_only: bool) -> bool {
    use crate::exec::traps;
    let is_exit = |s: &str| s == "0" || s.eq_ignore_ascii_case("EXIT");
    let mut out = String::new();
    let emit = |out: &mut String, cmd: &str, name: &str| {
        if action_only {
            out.push_str(cmd);
            out.push('\n');
        } else {
            out.push_str(&format!("trap -- '{cmd}' {name}\n"));
        }
    };
    let mut ok = true;
    match specs {
        None => {
            if let Some(cmd) = &shell.exit_trap {
                emit(&mut out, cmd, "EXIT");
            }
            // Signals ignored on entry are printed too, as bash does.
            let mut entries: Vec<(i32, String)> = shell
                .inherited_ignored
                .iter()
                .map(|sig| (*sig, String::new()))
                .collect();
            for (sig, cmd) in &shell.signal_traps {
                if let Some(slot) = entries.iter_mut().find(|(n, _)| n == sig) {
                    slot.1 = cmd.clone();
                } else {
                    entries.push((*sig, cmd.clone()));
                }
            }
            entries.sort_by_key(|(sig, _)| *sig);
            for (sig, cmd) in entries {
                if let Some(name) = traps::signal_name(sig) {
                    emit(&mut out, &cmd, &name);
                }
            }
        }
        Some(specs) => {
            for spec in specs {
                if is_exit(spec) {
                    if let Some(cmd) = &shell.exit_trap {
                        emit(&mut out, cmd, "EXIT");
                    }
                    continue;
                }
                let Some(sig) = traps::signal_number(spec) else {
                    eprintln!("rsh: trap: {spec}: invalid signal specification");
                    ok = false;
                    continue;
                };
                let name = traps::signal_name(sig).unwrap_or_else(|| "?".to_string());
                if shell.inherited_ignored.contains(&sig) {
                    // bash reports a signal ignored on entry as `trap -- '' SIG`.
                    emit(&mut out, "", &name);
                } else if let Some(cmd) = shell.signal_traps.get(&sig) {
                    emit(&mut out, cmd, &name);
                }
            }
        }
    }
    shell.emit(&out);
    ok
}

fn bi_loop_control(shell: &mut Shell, name: &str, args: &[String]) -> Result<Value, RshError> {
    if !args.is_empty() {
        return Err(RshError::new(format!(
            "{name}: numeric loop levels are not supported"
        )));
    }
    shell.loop_action = Some(if name == "break" {
        crate::shell::LoopAction::Break
    } else {
        crate::shell::LoopAction::Continue
    });
    shell.last_status = 0;
    Ok(Value::Nil)
}

fn bi_shift(shell: &mut Shell, args: &[String]) -> Result<Value, RshError> {
    let n = match args.first() {
        Some(a) => a
            .parse::<usize>()
            .map_err(|_| RshError::new(format!("shift: not a number: '{a}'")))?,
        None => 1,
    };
    if n > shell.positional.len() {
        shell.last_status = 1;
        return Ok(Value::Nil);
    }
    shell.positional.drain(..n);
    shell.last_status = 0;
    Ok(Value::Nil)
}

fn bi_eval(shell: &mut Shell, env: &EnvRef, args: &[String]) -> Result<Value, RshError> {
    let src = args.join(" ");
    if src.trim().is_empty() {
        return Ok(Value::Nil);
    }
    // bash starts `eval` source at the caller's `$LINENO`.
    let base_line = shell.current_line;
    let program = crate::lang::parser::parse_program_at(&src, base_line)?;
    let saved_line = shell.current_line;
    let result = shell.run_program_result(&program, env);
    shell.current_line = saved_line;
    result
}

/// Describe a command name for `type`, `command -v` and `command -V`.
struct CommandInfo {
    /// Short description used by `type` / `command -V`.
    long: String,
    /// What `command -v` prints.
    short: String,
    /// `type -t` classification.
    kind: &'static str,
}

fn lookup_command(shell: &Shell, env: &EnvRef, name: &str) -> Option<CommandInfo> {
    if matches!(
        name,
        "if" | "then"
            | "else"
            | "elif"
            | "fi"
            | "for"
            | "while"
            | "until"
            | "do"
            | "done"
            | "in"
            | "function"
            | "time"
            | "!"
    ) {
        return Some(CommandInfo {
            long: "a shell keyword".to_string(),
            short: name.to_string(),
            kind: "keyword",
        });
    }
    if let Some(alias) = shell.aliases.get(name) {
        return Some(CommandInfo {
            long: format!("alias for '{alias}'"),
            short: name.to_string(),
            kind: "alias",
        });
    }
    if shell.functions.contains_key(name) {
        return Some(CommandInfo {
            long: "a shell function".to_string(),
            short: name.to_string(),
            kind: "function",
        });
    }
    if is_command_builtin(name) {
        return Some(CommandInfo {
            long: "a shell builtin".to_string(),
            short: name.to_string(),
            kind: "builtin",
        });
    }
    // Only user-defined functions count here; expression builtins (ls, cat,
    // read...) share names with external commands and are not shell functions.
    if let Some(Value::Function(func)) = env.borrow().get(name) {
        if matches!(func.callable, Callable::User { .. }) {
            return Some(CommandInfo {
                long: "a shell function".to_string(),
                short: name.to_string(),
                kind: "function",
            });
        }
    }
    match crate::exec::resolve_executable(name) {
        crate::exec::ExecResolution::Found(path) => Some(CommandInfo {
            long: path.display().to_string(),
            short: path.display().to_string(),
            kind: "file",
        }),
        _ => None,
    }
}

fn bi_type(shell: &mut Shell, env: &EnvRef, args: &[String]) -> Result<Value, RshError> {
    let mut mode_t = false;
    let mut mode_p = false;
    let mut names: Vec<&str> = Vec::new();
    for arg in args {
        match arg.as_str() {
            "-t" => mode_t = true,
            "-p" => mode_p = true,
            "-a" | "-f" => {}
            other => names.push(other),
        }
    }
    let mut status = 0;
    for name in names {
        match lookup_command(shell, env, name) {
            Some(info) => {
                if mode_t {
                    shell.emit(&format!("{}\n", info.kind));
                } else if mode_p {
                    if info.kind == "file" {
                        shell.emit(&format!("{}\n", info.long));
                    }
                } else {
                    shell.emit(&format!("{name} is {}\n", info.long));
                }
            }
            None => {
                if !mode_t && !mode_p {
                    eprintln!("type: {name}: not found");
                }
                status = 1;
            }
        }
    }
    shell.last_status = status;
    Ok(Value::Nil)
}

fn bi_command(
    shell: &mut Shell,
    env: &EnvRef,
    args: &[String],
    input: &Option<Value>,
) -> Result<Value, RshError> {
    // `command -v name...` / `command -V name...`: query without running.
    if let Some(first) = args.first() {
        if first == "-v" || first == "-V" {
            let verbose = first == "-V";
            let mut status = 0;
            for name in &args[1..] {
                match lookup_command(shell, env, name) {
                    Some(info) => {
                        if verbose {
                            shell.emit(&format!("{name} is {}\n", info.long));
                        } else {
                            shell.emit(&format!("{}\n", info.short));
                        }
                    }
                    None => status = 1,
                }
            }
            shell.last_status = status;
            return Ok(Value::Nil);
        }
    }
    if args.is_empty() {
        return Ok(Value::Nil);
    }
    let name = &args[0];
    let rest = &args[1..];
    // `env`/`sort` are hybrid names: with arguments (or a prefix environment)
    // they mean the external tools, so `command env` must run the binary.
    let shadowed = match name.as_str() {
        "env" => !rest.is_empty() || !shell.prefix_env.is_empty(),
        "sort" => !rest.is_empty(),
        _ => false,
    };
    if is_command_builtin(name) && !shadowed {
        let value = run_builtin(shell, env, name, rest, &[], input.clone())?;
        return Ok(value);
    }
    match crate::exec::resolve_executable(name) {
        crate::exec::ExecResolution::Found(path) => {
            use std::process::Stdio;
            let mut cmd = std::process::Command::new(&path);
            cmd.arg0(name)
                .args(rest)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            for (k, v) in &shell.prefix_env {
                cmd.env(k, v);
            }
            let stdin_text = input.as_ref().map(|v| {
                let mut text = v.to_text();
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text
            });
            if stdin_text.is_some() {
                cmd.stdin(Stdio::piped());
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| RshError::new(format!("command: {name}: {e}")))?;
            // Feed pipeline input from a helper thread so a child that writes
            // a lot before reading stdin cannot deadlock us.
            let writer = match (child.stdin.take(), stdin_text) {
                (Some(mut stdin), Some(text)) => Some(std::thread::spawn(move || {
                    let _ = stdin.write_all(text.as_bytes());
                    let _ = stdin.flush();
                })),
                _ => None,
            };
            let output = child
                .wait_with_output()
                .map_err(|e| RshError::new(format!("command: {name}: {e}")))?;
            if let Some(handle) = writer {
                let _ = handle.join();
            }
            // Route output through the shell's capture buffer so redirections
            // (`command ls > out`) and value pipelines (`command ls | grep`)
            // see it, unlike a raw inherited-stdio spawn.
            shell.emit(&String::from_utf8_lossy(&output.stdout));
            let err_text = String::from_utf8_lossy(&output.stderr);
            if !err_text.is_empty() {
                eprint!("{err_text}");
            }
            shell.last_status = output.status.code().unwrap_or(1);
            Ok(Value::Nil)
        }
        crate::exec::ExecResolution::NotExecutable(p) => {
            eprintln!("rsh: permission denied: {}", p.display());
            shell.last_status = 126;
            Ok(Value::Nil)
        }
        crate::exec::ExecResolution::NotFound => {
            crate::exec::command_not_found(name);
            shell.last_status = 127;
            Ok(Value::Nil)
        }
    }
}

fn bi_read(
    shell: &mut Shell,
    env: &EnvRef,
    args: &[String],
    input: &Option<Value>,
) -> Result<Value, RshError> {
    let mut names: Vec<String> = Vec::new();
    let mut array_name: Option<String> = None;
    let mut raw = false;
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            i += 1;
            while i < args.len() {
                names.push(args[i].clone());
                i += 1;
            }
            break;
        }
        if arg == "-a" || arg == "--array" {
            i += 1;
            let Some(name) = args.get(i) else {
                return Err(RshError::new("read: -a needs an array name"));
            };
            array_name = Some(name.clone());
            i += 1;
            continue;
        }
        if arg == "-p" || arg == "--prompt" {
            // Prompt text is consumed; non-interactive reads ignore it.
            i += 2;
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 && !arg.starts_with("--") {
            for c in arg[1..].chars() {
                match c {
                    'r' => raw = true,
                    's' => {}
                    'p' => {
                        // `-rp PROMPT`: consume the prompt word.
                        i += 1;
                    }
                    'a' => {
                        i += 1;
                        let Some(name) = args.get(i) else {
                            return Err(RshError::new("read: -a needs an array name"));
                        };
                        array_name = Some(name.clone());
                    }
                    other => {
                        return Err(RshError::new(format!("read: invalid option '-{other}'")));
                    }
                }
            }
            i += 1;
            continue;
        }
        names.push(arg.to_string());
        i += 1;
    }
    if array_name.is_none() && names.is_empty() {
        names.push("REPLY".to_string());
    }
    // Pipeline/heredoc input is authoritative: an empty stream is EOF and
    // must not fall back to reading the process stdin.
    let line: Option<String> = match input {
        Some(Value::List(items)) => items.first().map(|v| v.to_text()),
        Some(Value::Str(s)) => Some(s.clone()),
        Some(Value::Nil) => None,
        Some(other) => Some(other.to_text()),
        None => {
            let mut buf = String::new();
            let stdin = std::io::stdin();
            let n = std::io::BufRead::read_line(&mut stdin.lock(), &mut buf)
                .map_err(|e| RshError::new(format!("read: {e}")))?;
            if n > 0 { Some(buf) } else { None }
        }
    };
    let Some(mut text) = line else {
        shell.last_status = 1;
        return Ok(Value::Nil);
    };
    while text.ends_with('\n') || text.ends_with('\r') {
        text.pop();
    }
    if !raw {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            } else {
                out.push(c);
            }
        }
        text = out;
    }
    let ifs = env
        .borrow()
        .get("IFS")
        .map(|v| v.to_text())
        .or_else(|| std::env::var("IFS").ok())
        .unwrap_or_else(|| " \t\n".to_string());
    let fields: Vec<String> =
        if ifs.contains(' ') || ifs.contains('\t') || ifs.contains('\n') || ifs.is_empty() {
            text.split_whitespace().map(str::to_string).collect()
        } else {
            text.split(|c| ifs.contains(c))
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        };
    if let Some(array_name) = array_name {
        assign_var(env, &array_name, Value::array(fields));
        shell.last_status = 0;
        return Ok(Value::Nil);
    }
    let trimmed = text.trim();
    if names.len() == 1 {
        assign_var(env, &names[0], Value::Str(trimmed.to_string()));
    } else {
        for (idx, name) in names.iter().enumerate() {
            let value = if idx + 1 == names.len() {
                fields.get(idx..).map(|f| f.join(" ")).unwrap_or_default()
            } else {
                fields.get(idx).cloned().unwrap_or_default()
            };
            assign_var(env, name, Value::Str(value));
        }
    }
    shell.last_status = 0;
    Ok(Value::Nil)
}

fn bi_test(
    shell: &mut Shell,
    env: &EnvRef,
    name: &str,
    args: &[String],
) -> Result<Value, RshError> {
    let mut words = args;
    match name {
        "[" => {
            if words.last().map(String::as_str) == Some("]") {
                words = &words[..words.len() - 1];
            } else {
                eprintln!("rsh: [: missing ']'");
                shell.last_status = 2;
                return Ok(Value::Nil);
            }
        }
        "[[" => {
            if words.last().map(String::as_str) == Some("]]") {
                words = &words[..words.len() - 1];
            } else {
                eprintln!("rsh: [[: missing ']]'");
                shell.last_status = 2;
                return Ok(Value::Nil);
            }
        }
        _ => {}
    }
    let (result, captures) = if name == "[[" {
        match crate::lang::test::eval_bash_capture(words) {
            Ok((value, captures)) => (Ok(value), captures),
            Err(e) => (Err(e), None),
        }
    } else {
        (crate::lang::test::eval(words), None)
    };
    if let Some(captures) = captures {
        let list = Value::list(captures.into_iter().map(Value::Str).collect());
        assign_var(env, "BASH_REMATCH", list);
    }
    match result {
        Ok(true) => shell.last_status = 0,
        Ok(false) => shell.last_status = 1,
        Err(msg) => {
            eprintln!("rsh: {name}: {msg}");
            shell.last_status = 2;
        }
    }
    Ok(Value::Nil)
}

pub const HELP_TEXT: &str = "\
rsh quick reference
  let x = 1 + 2                bind a value
  fn hi(name) { print(\"hi {name}\") }
  if x > 1 { ... } else if x == 1 { ... } else { ... }
  for f in ls(\"/etc\") { print(f) }
  ls | where { |f| f == \"etc\" } | sort
  cat file | each { |line| print(line) }
  \"interpolate {x} and $HOME\"
  ^command   force external      > file / >> file / < file / 2> file / 2>&1
  a && b || c                    conditionals       cmd &  background job
  $(cmd) `cmd` $((1+2))          substitution and arithmetic
  if ...; then ...; fi           for x in ...; do ...; done
  ( ... )                        isolated subshell (fork)
  { ...; }                       brace group (current shell; forked in pipes)
  f() { ...; } / function f { ... }   shell function; local x=1; return N
  <(cmd) / >(cmd)                process substitution (/dev/fd/N)
  [[ str =~ regex ]]             POSIX ERE; ${BASH_REMATCH[0]}, ${BASH_REMATCH[1]}
  rsh -n -c CODE | rsh -n FILE | ... | rsh -n   syntax check only
  FOO=bar cmd                    prefix environment        [[ -f x && -d y ]]
  command -v NAME / type NAME / set -e / set -o pipefail / eval / read
  jobs / fg / bg / wait / disown job control
Startup files: ~/.rshrc, ~/.rsh_env, ~/.rsh_aliases, ~/.rsh_functions,
               ~/.rsh_profile / ~/.rsh_logout (login), /etc/rsh/*
Prompt:
  prompt segments status user path git
  prompt rsegments time battery
  prompt theme rainbow|powerline|minimal|plain
  prompt glyphs nerd|unicode|ascii
  prompt symbol '❯'
  prompt transient on|off
Builtins: alias, bg, cd, disown, each, echo, env, exit, export, fg, first, help, jobs, json,
          last, len, local, map, open, print, prompt, pwd, quit, read, return, save, set,
          shift, skip, sort, source, take, test, trap, type, unalias, unset, wait, where
";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::value::Env;

    #[test]
    fn helpers_work() {
        assert_eq!(expand_tilde("~"), std::env::var("HOME").unwrap());
        assert_eq!(strip_quotes("'a b'"), "a b");
        assert_eq!(strip_quotes("plain"), "plain");
    }

    #[test]
    fn native_date_independent_values() {
        let mut shell = Shell::new(false);
        let env = Env::root();
        let f = shell.env.borrow().get("range").unwrap();
        let v = shell.call_value(&f, vec![Value::Int(3)]).unwrap();
        assert_eq!(v.to_text(), "0\n1\n2");
        let f = shell.env.borrow().get("range").unwrap();
        let v = shell
            .call_value(&f, vec![Value::Int(1), Value::Int(3)])
            .unwrap();
        assert_eq!(v.to_text(), "1\n2\n3");
        let f = shell.env.borrow().get("join").unwrap();
        let v = shell
            .call_value(
                &f,
                vec![
                    Value::list(vec![Value::Str("a".into()), Value::Str("b".into())]),
                    Value::Str(",".into()),
                ],
            )
            .unwrap();
        assert_eq!(v.to_text(), "a,b");
        let _ = env;
    }
}
