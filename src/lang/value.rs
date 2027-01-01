//! Runtime values, functions, lexical environments and native function
//! registration.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;

use crate::lang::ast::{Program, Span};
use crate::shell::Shell;

/// Error raised while parsing, evaluating or executing rsh code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RshError {
    pub message: String,
    pub span: Option<Span>,
}

impl RshError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            span: None,
        }
    }

    pub fn at(message: impl Into<String>, span: Span) -> Self {
        Self {
            message: message.into(),
            span: Some(span),
        }
    }
}

impl fmt::Display for RshError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RshError {}

impl From<String> for RshError {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<&str> for RshError {
    fn from(message: &str) -> Self {
        Self::new(message)
    }
}

impl From<std::io::Error> for RshError {
    fn from(e: std::io::Error) -> Self {
        Self::new(e.to_string())
    }
}

impl From<crate::lang::parser::ParseError> for RshError {
    fn from(e: crate::lang::parser::ParseError) -> Self {
        Self {
            message: e.message,
            span: Some(e.span),
        }
    }
}

/// A lexical environment. Closures capture an `EnvRef`; recursive functions
/// intentionally keep their defining environment alive for the process
/// lifetime (a small, bounded leak that avoids a garbage collector).
#[derive(Clone, Debug, Default)]
pub struct Env {
    vars: HashMap<String, Value>,
    parent: Option<EnvRef>,
    /// True for a bash-style shell-function call frame; used to choose
    /// dynamic assignment (global fallback) and `local` scoping.
    is_function_frame: bool,
}

pub type EnvRef = Rc<RefCell<Env>>;

impl Env {
    pub fn root() -> EnvRef {
        Rc::new(RefCell::new(Env::default()))
    }

    pub fn child(parent: &EnvRef) -> EnvRef {
        Rc::new(RefCell::new(Env {
            vars: HashMap::new(),
            parent: Some(parent.clone()),
            is_function_frame: false,
        }))
    }

    pub fn function_child(parent: &EnvRef) -> EnvRef {
        Rc::new(RefCell::new(Env {
            vars: HashMap::new(),
            parent: Some(parent.clone()),
            is_function_frame: true,
        }))
    }

    /// True when this environment or any enclosing frame is a shell-function
    /// call frame.
    pub fn in_function_scope(&self) -> bool {
        if self.is_function_frame {
            return true;
        }
        match &self.parent {
            Some(p) => p.borrow().in_function_scope(),
            None => false,
        }
    }

    /// Shell-style assignment: update the nearest existing binding (local or
    /// caller-local), otherwise create a global binding at the root.
    pub fn assign_shell(&mut self, name: &str, value: Value) {
        if self.vars.contains_key(name) {
            self.vars.insert(name.to_string(), value);
            return;
        }
        if let Some(p) = &self.parent {
            if p.borrow().get(name).is_some() {
                p.borrow_mut().assign_shell(name, value);
                return;
            }
            p.borrow_mut().assign_shell(name, value);
        } else {
            self.vars.insert(name.to_string(), value);
        }
    }

    /// Remove the nearest visible binding (including globals from a function
    /// frame), returning whether anything was removed.
    pub fn unset_visible(&mut self, name: &str) -> bool {
        if self.vars.remove(name).is_some() {
            return true;
        }
        match &self.parent {
            Some(p) => p.borrow_mut().unset_visible(name),
            None => false,
        }
    }

    /// Look up a name in this environment and its parents.
    pub fn get(&self, name: &str) -> Option<Value> {
        if let Some(v) = self.vars.get(name) {
            return Some(v.clone());
        }
        match &self.parent {
            Some(p) => p.borrow().get(name),
            None => None,
        }
    }

    pub fn define(&mut self, name: impl Into<String>, value: Value) {
        self.vars.insert(name.into(), value);
    }

    /// Assign to an existing binding in this scope or a parent; otherwise
    /// create a binding in this scope. Returns true when an existing binding
    /// was updated.
    pub fn assign(&mut self, name: &str, value: Value) -> bool {
        if self.vars.contains_key(name) {
            self.vars.insert(name.to_string(), value);
            return true;
        }
        if let Some(p) = &self.parent {
            let updated = p.borrow_mut().assign(name, value.clone());
            if updated {
                return true;
            }
        }
        self.vars.insert(name.to_string(), value);
        false
    }

    /// Define/overwrite a binding at the root of the environment chain.
    pub fn define_global(&mut self, name: &str, value: Value) {
        if let Some(p) = &self.parent {
            p.borrow_mut().define_global(name, value);
        } else {
            self.vars.insert(name.to_string(), value);
        }
    }

    pub fn remove_local(&mut self, name: &str) -> Option<Value> {
        self.vars.remove(name)
    }

    pub fn has_local(&self, name: &str) -> bool {
        self.vars.contains_key(name)
    }

    pub fn local_names(&self) -> Vec<String> {
        self.vars.keys().cloned().collect()
    }

    /// Names visible from this environment, nearest scope first.
    pub fn visible_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.vars.keys().cloned().collect();
        names.sort();
        if let Some(p) = &self.parent {
            for n in p.borrow().visible_names() {
                if !self.vars.contains_key(&n) {
                    names.push(n);
                }
            }
        }
        names
    }
}

/// Native function signature for expression builtins.
pub type NativeFn = fn(&mut Shell, &[Value]) -> Result<Value, RshError>;

#[derive(Clone)]
pub enum Callable {
    User {
        params: Vec<String>,
        body: Rc<Program>,
        env: EnvRef,
    },
    Native {
        name: &'static str,
        func: NativeFn,
    },
}

pub struct Function {
    pub name: Option<String>,
    pub callable: Callable,
}

impl fmt::Debug for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.callable {
            Callable::User { params, .. } => f
                .debug_struct("UserFn")
                .field("name", &self.name)
                .field("params", params)
                .finish(),
            Callable::Native { name, .. } => {
                f.debug_struct("NativeFn").field("name", name).finish()
            }
        }
    }
}

/// A runtime value. Lists and maps are immutable and cheap to clone.
#[derive(Clone, Debug)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Rc<Vec<Value>>),
    Map(Rc<Vec<(String, Value)>>),
    /// Bash-style indexed array; `None` slots are unset elements.
    Array(Rc<RefCell<Vec<Option<String>>>>),
    /// Bash-style associative array (insertion-ordered key/value pairs).
    Assoc(Rc<RefCell<Vec<(String, String)>>>),
    Function(Rc<Function>),
}

impl Value {
    pub fn list(items: Vec<Value>) -> Self {
        Value::List(Rc::new(items))
    }

    pub fn map(pairs: Vec<(String, Value)>) -> Self {
        Value::Map(Rc::new(pairs))
    }

    pub fn array(items: Vec<String>) -> Self {
        Value::Array(Rc::new(RefCell::new(items.into_iter().map(Some).collect())))
    }

    pub fn assoc(pairs: Vec<(String, String)>) -> Self {
        Value::Assoc(Rc::new(RefCell::new(pairs)))
    }

    pub fn string(s: impl Into<String>) -> Self {
        Value::Str(s.into())
    }

    pub fn function(name: Option<String>, callable: Callable) -> Self {
        Value::Function(Rc::new(Function { name, callable }))
    }

    pub fn is_nil(&self) -> bool {
        matches!(self, Value::Nil)
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::Str(_) => "string",
            Value::List(_) => "list",
            Value::Map(_) => "map",
            Value::Array(_) => "array",
            Value::Assoc(_) => "assoc",
            Value::Function(_) => "function",
        }
    }

    pub fn truthy(&self) -> bool {
        match self {
            Value::Nil => false,
            Value::Bool(b) => *b,
            Value::Int(i) => *i != 0,
            Value::Float(f) => *f != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::List(l) => !l.is_empty(),
            Value::Map(m) => !m.is_empty(),
            Value::Array(a) => a.borrow().iter().any(Option::is_some),
            Value::Assoc(a) => !a.borrow().is_empty(),
            Value::Function(_) => true,
        }
    }

    /// Plain-text rendering used by `print`, interpolation, prompts and
    /// command arguments.
    pub fn to_text(&self) -> String {
        match self {
            Value::Nil => String::new(),
            Value::Bool(b) => if *b { "true" } else { "false" }.to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => format_float(*f),
            Value::Str(s) => s.clone(),
            Value::List(items) => items
                .iter()
                .map(Value::to_text)
                .collect::<Vec<_>>()
                .join("\n"),
            Value::Map(_) => serde_json::to_string(&self.to_json()).unwrap_or_else(|_| "{}".into()),
            Value::Array(items) => items
                .borrow()
                .first()
                .and_then(|v| v.clone())
                .unwrap_or_default(),
            Value::Assoc(map) => map
                .borrow()
                .iter()
                .find(|(k, _)| k == "0")
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
            Value::Function(func) => match &func.name {
                Some(n) => format!("<fn {n}>"),
                None => "<fn>".to_string(),
            },
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            Value::Float(f) if f.is_finite() => Some(*f as i64),
            Value::Bool(b) => Some(i64::from(*b)),
            Value::Str(s) => s.trim().parse::<i64>().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            Value::Str(s) => s.trim().parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// Convert to a `serde_json` value for the `json` builtin.
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Nil => serde_json::Value::Null,
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Int(i) => serde_json::Value::from(*i),
            Value::Float(f) => serde_json::Number::from_f64(*f)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
            Value::Str(s) => serde_json::Value::String(s.clone()),
            Value::List(items) => {
                serde_json::Value::Array(items.iter().map(Value::to_json).collect())
            }
            Value::Map(pairs) => {
                let mut map = serde_json::Map::new();
                for (k, v) in pairs.iter() {
                    map.insert(k.clone(), v.to_json());
                }
                serde_json::Value::Object(map)
            }
            Value::Array(items) => serde_json::Value::Array(
                items
                    .borrow()
                    .iter()
                    .map(|item| match item {
                        Some(s) => serde_json::Value::String(s.clone()),
                        None => serde_json::Value::Null,
                    })
                    .collect(),
            ),
            Value::Assoc(pairs) => {
                let mut map = serde_json::Map::new();
                for (k, v) in pairs.borrow().iter() {
                    map.insert(k.clone(), serde_json::Value::String(v.clone()));
                }
                serde_json::Value::Object(map)
            }
            Value::Function(_) => serde_json::Value::Null,
        }
    }

    /// Iterate as `.each`/`.for` do: lists yield items, strings yield
    /// characters, maps yield keys, nil yields nothing.
    pub fn iter_values(&self) -> Result<Vec<Value>, RshError> {
        match self {
            Value::Nil => Ok(Vec::new()),
            Value::List(items) => Ok((**items).clone()),
            Value::Str(s) => Ok(s.chars().map(|c| Value::Str(c.to_string())).collect()),
            Value::Map(pairs) => Ok(pairs.iter().map(|(k, _)| Value::Str(k.clone())).collect()),
            Value::Array(items) => Ok(items
                .borrow()
                .iter()
                .filter_map(|v| v.clone())
                .map(Value::Str)
                .collect()),
            Value::Assoc(pairs) => Ok(pairs
                .borrow()
                .iter()
                .map(|(k, _)| Value::Str(k.clone()))
                .collect()),
            other => Err(RshError::new(format!(
                "cannot iterate over {}",
                other.type_name()
            ))),
        }
    }

    pub fn map_get(&self, key: &str) -> Option<Value> {
        match self {
            Value::Map(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()),
            _ => None,
        }
    }
}

pub fn format_float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    if f == f.trunc() && f.abs() < 1e15 {
        format!("{}", f as i64)
    } else {
        let s = format!("{f}");
        s
    }
}

/// Numeric equality/comparison used by the language operators.
pub fn numeric_pair(a: &Value, b: &Value) -> Option<(f64, f64, bool)> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Some((*x as f64, *y as f64, true)),
        (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
            Some((a.as_f64()?, b.as_f64()?, false))
        }
        _ => None,
    }
}

/// Total ordering for `sort` and comparisons. Numbers compare numerically;
/// strings lexicographically; other same-type values fall back to their text
/// rendering; mixed types order by type name to keep the sort total.
pub fn compare_values(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    if let (Value::Int(x), Value::Int(y)) = (a, b) {
        return x.cmp(y);
    }
    if let Some((x, y, _)) = numeric_pair(a, b) {
        return x.partial_cmp(&y).unwrap_or(Ordering::Equal);
    }
    match (a, b) {
        (Value::Str(x), Value::Str(y)) => x.cmp(y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        (Value::Nil, Value::Nil) => Ordering::Equal,
        (Value::List(x), Value::List(y)) => {
            for (xi, yi) in x.iter().zip(y.iter()) {
                let o = compare_values(xi, yi);
                if o != Ordering::Equal {
                    return o;
                }
            }
            x.len().cmp(&y.len())
        }
        _ => (a.type_name(), a.to_text()).cmp(&(b.type_name(), b.to_text())),
    }
}

/// Structural equality following the language's `==` operator.
pub fn values_equal(a: &Value, b: &Value) -> bool {
    if let (Value::Int(x), Value::Int(y)) = (a, b) {
        return x == y;
    }
    if let Some((x, y, _)) = numeric_pair(a, b) {
        return x == y;
    }
    match (a, b) {
        (Value::Nil, Value::Nil) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Str(x), Value::Str(y)) => x == y,
        (Value::List(x), Value::List(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(a, b)| values_equal(a, b))
        }
        (Value::Array(x), Value::Array(y)) => *x.borrow() == *y.borrow(),
        (Value::Assoc(x), Value::Assoc(y)) => *x.borrow() == *y.borrow(),
        (Value::Map(x), Value::Map(y)) => {
            x.len() == y.len()
                && x.iter().all(|(k, v)| {
                    y.iter()
                        .find(|(k2, _)| k2 == k)
                        .is_some_and(|(_, v2)| values_equal(v, v2))
                })
        }
        (Value::Function(x), Value::Function(y)) => Rc::ptr_eq(x, y),
        _ => false,
    }
}
