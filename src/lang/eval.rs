//! Tree-walking evaluator for rsh.

use std::cmp::Ordering;

use crate::lang::ast::*;
use crate::lang::parser::{parse_expression, parse_program};
use crate::lang::value::{Callable, Env, EnvRef, RshError, Value, compare_values, values_equal};
use crate::shell::Shell;

/// Result of executing a statement or block.
#[derive(Debug)]
pub enum Flow {
    Normal(Value),
    Return(Value),
    Break,
    Continue,
}

impl Shell {
    /// Parse and evaluate a complete source string in the global environment.
    pub fn run_source(&mut self, src: &str) -> Result<Value, RshError> {
        let program = parse_program(src)?;
        let env = self.env.clone();
        self.run_program_result(&program, &env)
    }

    /// Evaluate a parsed program and require it not to leak loop control.
    pub fn run_program_result(
        &mut self,
        program: &Program,
        env: &EnvRef,
    ) -> Result<Value, RshError> {
        match self.exec_program(program, env)? {
            Flow::Normal(v) => Ok(v),
            Flow::Return(v) => Ok(v),
            Flow::Break => Err(RshError::new("'break' outside a loop")),
            Flow::Continue => Err(RshError::new("'continue' outside a loop")),
        }
    }

    pub fn exec_program(&mut self, program: &Program, env: &EnvRef) -> Result<Flow, RshError> {
        let mut result = Value::Nil;
        for (idx, stmt) in program.stmts.iter().enumerate() {
            // Deliver any signal trap that arrived while the previous
            // statement ran (bash runs traps between commands).
            if !self.signal_traps.is_empty() {
                self.run_pending_traps(env);
                if self.exit_requested.is_some() {
                    break;
                }
            }
            if let Some(line) = program.lines.get(idx) {
                self.current_line = *line;
            }
            match self.exec_stmt(stmt, env)? {
                Flow::Normal(v) => result = v,
                other => return Ok(other),
            }
            if let Some(flow) = self.deferred_flow.take() {
                return Ok(flow);
            }
            if let Some(code) = self.return_requested.take() {
                self.last_status = code;
                return Ok(Flow::Return(Value::Int(code as i64)));
            }
            if self.exit_requested.is_some() || self.loop_action.is_some() {
                break;
            }
            if self.errexit
                && !self.interactive
                && self.last_status != 0
                && !self.last_errexit_exempt
                && self.exit_requested.is_none()
            {
                self.exit_requested = Some(self.last_status);
                break;
            }
        }
        // A signal that arrived during the last statement still runs its trap
        // before the program finishes (bash runs traps between commands, and
        // the end of the program is such a boundary).
        if !self.signal_traps.is_empty() {
            self.run_pending_traps(env);
        }
        Ok(Flow::Normal(result))
    }

    pub fn exec_stmt(&mut self, stmt: &Stmt, env: &EnvRef) -> Result<Flow, RshError> {
        match stmt {
            Stmt::Let { name, expr, .. } => {
                let value = self.eval_expr(expr, env)?;
                env.borrow_mut().define(name.clone(), value);
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::Assign { name, expr, .. } => {
                let value = self.eval_expr(expr, env)?;
                env.borrow_mut().assign(name, value);
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::ArrayAssign {
                name,
                index,
                append,
                words,
                value,
                span,
            } => {
                if let Some(index) = index {
                    let value = value.clone().unwrap_or_default();
                    crate::lang::arrays::assign_element(
                        self, env, name, index, &value, *append, *span,
                    )?;
                } else {
                    crate::lang::arrays::assign_literal(self, env, name, *append, words, *span)?;
                }
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::ArrayDecl {
                name,
                assoc,
                local,
                global,
                append,
                words,
                span,
            } => {
                let target = if *local {
                    let Some(frame) = self.local_frames.last().cloned() else {
                        return Err(RshError::at("local: can only be used in a function", *span));
                    };
                    frame
                } else if *global {
                    env.clone()
                } else if self.function_depth > 0 {
                    self.local_frames
                        .last()
                        .cloned()
                        .unwrap_or_else(|| env.clone())
                } else {
                    env.clone()
                };
                if *global {
                    let value = if *assoc {
                        crate::lang::arrays::new_assoc()
                    } else {
                        crate::lang::arrays::new_indexed()
                    };
                    target.borrow_mut().define_global(name, value);
                } else {
                    crate::lang::arrays::declare_in(&target, name, *assoc, false);
                }
                if *assoc {
                    crate::lang::arrays::assign_assoc_literal(
                        self, &target, name, *append, words, *span,
                    )?;
                } else {
                    crate::lang::arrays::assign_literal(
                        self, &target, name, *append, words, *span,
                    )?;
                }
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::ShellAssign {
                name, append, word, ..
            } => {
                self.last_subst_status = None;
                let value = crate::exec::expand::expand_target(self, env, &word.raw, word.span)?;
                let existing = { env.borrow().get(name) };
                let value = if *append {
                    crate::exec::append_shell_value(existing, value)
                } else {
                    Value::Str(value)
                };
                let is_append = *append;
                let text = value.to_text();
                crate::exec::xtrace_line(
                    self,
                    &format!("{name}{}={text}", if is_append { "+" } else { "" }),
                );
                self.assign_shell_var(env, name, value);
                // bash: a bare assignment's status is its last command
                // substitution's, or 0 when there is none.
                self.last_status = self.last_subst_status.take().unwrap_or(0);
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::ParenWord { name, span } => {
                if self.functions.contains_key(name) {
                    crate::exec::functions::call_function_in_subshell(self, env, name)?;
                    Ok(Flow::Normal(Value::Nil))
                } else {
                    let expr = Expr::new(ExprKind::Var(name.clone()), *span);
                    Ok(Flow::Normal(self.eval_expr(&expr, env)?))
                }
            }
            Stmt::ShellFn { name, body, .. } => {
                self.functions.insert(
                    name.clone(),
                    crate::shell::ShellFunction {
                        body: body.clone(),
                        source: self.source_name.clone(),
                    },
                );
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::Fn {
                name, params, body, ..
            } => {
                let value = Value::function(
                    Some(name.clone()),
                    Callable::User {
                        params: params.clone(),
                        body: body.clone(),
                        env: env.clone(),
                    },
                );
                env.borrow_mut().define(name.clone(), value);
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::If {
                branches,
                else_body,
                ..
            } => {
                for (cond, body) in branches {
                    let c = self.eval_expr(cond, env)?;
                    if c.truthy() {
                        let child = Env::child(env);
                        return self.exec_program(body, &child);
                    }
                }
                if let Some(body) = else_body {
                    let child = Env::child(env);
                    return self.exec_program(body, &child);
                }
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::For {
                var, iter, body, ..
            } => {
                let seq = self.eval_expr(iter, env)?;
                let items = seq.iter_values()?;
                let mut result = Value::Nil;
                for item in items {
                    let child = Env::child(env);
                    child.borrow_mut().define(var.clone(), item);
                    match self.exec_program(body, &child)? {
                        Flow::Normal(v) => result = v,
                        Flow::Continue => continue,
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                    if self.exit_requested.is_some() {
                        break;
                    }
                }
                Ok(Flow::Normal(result))
            }
            Stmt::While { cond, body, .. } => {
                let mut result = Value::Nil;
                let mut iterations = 0u64;
                loop {
                    let c = self.eval_expr(cond, env)?;
                    if !c.truthy() {
                        break;
                    }
                    iterations += 1;
                    if iterations > 1_000_000 {
                        return Err(RshError::new("while loop exceeded 1,000,000 iterations"));
                    }
                    let child = Env::child(env);
                    match self.exec_program(body, &child)? {
                        Flow::Normal(v) => result = v,
                        Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                    if self.exit_requested.is_some() {
                        break;
                    }
                }
                Ok(Flow::Normal(result))
            }
            Stmt::PosixIf {
                branches,
                else_body,
                ..
            } => {
                let saved_errexit = self.errexit;
                self.errexit = false;
                let mut chosen: Option<&Program> = None;
                for (cond, body) in branches {
                    let flow = self.exec_program(cond, env);
                    match flow {
                        Ok(_) => {}
                        Err(e) => {
                            self.errexit = saved_errexit;
                            return Err(e);
                        }
                    }
                    if self.last_status == 0 {
                        chosen = Some(body);
                        break;
                    }
                    if self.exit_requested.is_some() {
                        break;
                    }
                }
                self.errexit = saved_errexit;
                if let Some(body) = chosen {
                    return self.exec_program(body, env);
                }
                if let Some(body) = else_body {
                    return self.exec_program(body, env);
                }
                // bash: an `if` with no matching branch succeeds.
                self.last_status = 0;
                Ok(Flow::Normal(Value::Nil))
            }
            Stmt::PosixFor {
                var, words, body, ..
            } => {
                let mut items: Vec<Value> = Vec::new();
                for word in words {
                    let expanded =
                        crate::exec::expand::expand_word_to_args(self, env, &word.raw, word.span)?;
                    items.extend(expanded.into_iter().map(Value::Str));
                }
                let mut result = Value::Nil;
                let mut body_status = 0i32;
                for item in items {
                    // Bash loop variables and body assignments live in the
                    // current shell environment (they persist after the loop).
                    env.borrow_mut().define(var.clone(), item);
                    let flow = self.exec_program(body, env)?;
                    let action = self.loop_action.take();
                    if let Some(action) = action {
                        body_status = self.last_status;
                        match action {
                            crate::shell::LoopAction::Break => break,
                            crate::shell::LoopAction::Continue => continue,
                        }
                    }
                    match flow {
                        Flow::Normal(v) => result = v,
                        Flow::Continue => {
                            body_status = self.last_status;
                            continue;
                        }
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                    body_status = self.last_status;
                    if self.exit_requested.is_some() {
                        break;
                    }
                }
                self.last_status = body_status;
                Ok(Flow::Normal(result))
            }
            Stmt::PosixWhile {
                cond, body, until, ..
            } => {
                let mut result = Value::Nil;
                let mut iterations = 0u64;
                let mut body_status = 0i32;
                let saved_errexit = self.errexit;
                loop {
                    self.errexit = false;
                    let flow = self.exec_program(cond, env);
                    self.errexit = saved_errexit;
                    flow?;
                    let ok = self.last_status == 0;
                    if ok == *until {
                        break;
                    }
                    if self.exit_requested.is_some() {
                        break;
                    }
                    iterations += 1;
                    if iterations > 1_000_000 {
                        return Err(RshError::new("while loop exceeded 1,000,000 iterations"));
                    }
                    let flow = self.exec_program(body, env)?;
                    let action = self.loop_action.take();
                    if let Some(action) = action {
                        body_status = self.last_status;
                        match action {
                            crate::shell::LoopAction::Break => break,
                            crate::shell::LoopAction::Continue => continue,
                        }
                    }
                    match flow {
                        Flow::Normal(v) => result = v,
                        Flow::Continue => {
                            body_status = self.last_status;
                            continue;
                        }
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                    body_status = self.last_status;
                    if self.exit_requested.is_some() {
                        break;
                    }
                }
                self.last_status = body_status;
                Ok(Flow::Normal(result))
            }
            Stmt::Redirected { inner, redirs, .. } => {
                crate::exec::with_redirected_std(self, env, redirs, |shell| {
                    shell.exec_stmt(inner, env)
                })
            }
            Stmt::Case { word, arms, .. } => {
                let value = crate::exec::expand::expand_target(self, env, &word.raw, word.span)?;
                // bash: `;;` stops, `;&` runs the next arm's body without
                // testing its pattern, `;;&` keeps testing later patterns.
                let mut matched_idx: Option<usize> = None;
                for (idx, arm) in arms.iter().enumerate() {
                    for pattern in &arm.patterns {
                        let pat = crate::exec::expand::expand_target(
                            self,
                            env,
                            &pattern.raw,
                            pattern.span,
                        )?;
                        let matched = match glob::Pattern::new(&pat) {
                            Ok(p) => p.matches(&value),
                            Err(_) => pat == value,
                        };
                        if matched {
                            matched_idx = Some(idx);
                            break;
                        }
                    }
                    if matched_idx.is_some() {
                        break;
                    }
                }
                let Some(start) = matched_idx else {
                    self.last_status = 0;
                    return Ok(Flow::Normal(Value::Nil));
                };
                let mut idx = start;
                let mut flow = Flow::Normal(Value::Nil);
                loop {
                    let arm = &arms[idx];
                    self.last_status = 0;
                    match self.exec_program(&arm.body, env)? {
                        Flow::Normal(_) => {}
                        other => {
                            flow = other;
                            break;
                        }
                    }
                    match arm.terminator {
                        crate::lang::ast::CaseTerminator::Break => break,
                        // `;&`: the next arm runs unconditionally.
                        crate::lang::ast::CaseTerminator::Fallthrough => {
                            if idx + 1 >= arms.len() {
                                break;
                            }
                            idx += 1;
                            continue;
                        }
                        // `;;&`: continue testing the remaining patterns.
                        crate::lang::ast::CaseTerminator::Continue => {
                            let mut next: Option<usize> = None;
                            for (cand, arm) in arms.iter().enumerate().skip(idx + 1) {
                                for pattern in &arm.patterns {
                                    let pat = crate::exec::expand::expand_target(
                                        self,
                                        env,
                                        &pattern.raw,
                                        pattern.span,
                                    )?;
                                    let matched = match glob::Pattern::new(&pat) {
                                        Ok(p) => p.matches(&value),
                                        Err(_) => pat == value,
                                    };
                                    if matched {
                                        next = Some(cand);
                                        break;
                                    }
                                }
                                if next.is_some() {
                                    break;
                                }
                            }
                            match next {
                                Some(n) => idx = n,
                                None => break,
                            }
                        }
                    }
                }
                Ok(flow)
            }
            Stmt::Return(expr) => {
                let value = match expr {
                    Some(e) => self.eval_expr(e, env)?,
                    None => Value::Nil,
                };
                Ok(Flow::Return(value))
            }
            Stmt::Break => Ok(Flow::Break),
            Stmt::Continue => Ok(Flow::Continue),
            Stmt::Expr(expr) => {
                let value = self.eval_expr(expr, env)?;
                Ok(Flow::Normal(value))
            }
            Stmt::Command(line) => {
                let value = crate::exec::execute_command_line(self, env, line)?;
                Ok(Flow::Normal(value))
            }
        }
    }

    pub fn eval_expr(&mut self, expr: &Expr, env: &EnvRef) -> Result<Value, RshError> {
        let span = expr.span;
        match &expr.kind {
            ExprKind::Nil => Ok(Value::Nil),
            ExprKind::Bool(b) => Ok(Value::Bool(*b)),
            ExprKind::Int(i) => Ok(Value::Int(*i)),
            ExprKind::Float(f) => Ok(Value::Float(*f)),
            ExprKind::Str(raw) => {
                let s = self.interpolate(raw, env, span)?;
                Ok(Value::Str(s))
            }
            ExprKind::Var(name) => {
                if let Some(v) = env.borrow().get(name) {
                    return Ok(v);
                }
                if let Ok(v) = std::env::var(name) {
                    return Ok(Value::Str(v));
                }
                Err(RshError::at(format!("undefined variable: {name}"), span))
            }
            ExprKind::List(items) => {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval_expr(item, env)?);
                }
                Ok(Value::list(out))
            }
            ExprKind::Map(pairs) => {
                let mut out = Vec::with_capacity(pairs.len());
                for (k, v) in pairs {
                    out.push((k.clone(), self.eval_expr(v, env)?));
                }
                Ok(Value::map(out))
            }
            ExprKind::Closure { params, body } => Ok(Value::function(
                None,
                Callable::User {
                    params: params.clone(),
                    body: body.clone(),
                    env: env.clone(),
                },
            )),
            ExprKind::Unary { op, expr } => {
                let v = self.eval_expr(expr, env)?;
                match op {
                    UnOp::Not => Ok(Value::Bool(!v.truthy())),
                    UnOp::Neg => match v {
                        Value::Int(i) => i
                            .checked_neg()
                            .map(Value::Int)
                            .ok_or_else(|| RshError::at("integer overflow", span)),
                        Value::Float(f) => Ok(Value::Float(-f)),
                        other => Err(RshError::at(
                            format!("cannot negate {}", other.type_name()),
                            span,
                        )),
                    },
                }
            }
            ExprKind::Binary { op, left, right } => self.eval_binary(*op, left, right, env, span),
            ExprKind::Index { target, index } => {
                let target = self.eval_expr(target, env)?;
                let index = self.eval_expr(index, env)?;
                eval_index(&target, &index, span)
            }
            ExprKind::Field { target, field } => {
                let target = self.eval_expr(target, env)?;
                match target {
                    Value::Map(_) => Ok(target.map_get(field).unwrap_or(Value::Nil)),
                    other => Err(RshError::at(
                        format!("cannot read field '{field}' from {}", other.type_name()),
                        span,
                    )),
                }
            }
            ExprKind::Call { callee, args } => {
                let callee = self.eval_expr(callee, env)?;
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.eval_expr(arg, env)?);
                }
                self.call_value(&callee, values)
            }
        }
    }

    fn eval_binary(
        &mut self,
        op: BinOp,
        left: &Expr,
        right: &Expr,
        env: &EnvRef,
        span: Span,
    ) -> Result<Value, RshError> {
        // Short-circuit logical operators return booleans.
        match op {
            BinOp::And => {
                let l = self.eval_expr(left, env)?;
                if !l.truthy() {
                    return Ok(Value::Bool(false));
                }
                let r = self.eval_expr(right, env)?;
                return Ok(Value::Bool(r.truthy()));
            }
            BinOp::Or => {
                let l = self.eval_expr(left, env)?;
                if l.truthy() {
                    return Ok(Value::Bool(true));
                }
                let r = self.eval_expr(right, env)?;
                return Ok(Value::Bool(r.truthy()));
            }
            _ => {}
        }
        let a = self.eval_expr(left, env)?;
        let b = self.eval_expr(right, env)?;
        eval_binary_values(op, &a, &b, span)
    }

    pub fn call_value(&mut self, callee: &Value, args: Vec<Value>) -> Result<Value, RshError> {
        let Value::Function(func) = callee else {
            return Err(RshError::new(format!(
                "not a function: {}",
                callee.type_name()
            )));
        };
        match &func.callable {
            Callable::Native { func: f, .. } => f(self, &args),
            Callable::User { params, body, env } => {
                let child = Env::child(env);
                {
                    let mut c = child.borrow_mut();
                    for (i, p) in params.iter().enumerate() {
                        c.define(p.clone(), args.get(i).cloned().unwrap_or(Value::Nil));
                    }
                }
                match self.exec_program(body, &child)? {
                    Flow::Normal(v) => Ok(v),
                    Flow::Return(v) => Ok(v),
                    Flow::Break => Err(RshError::new("'break' outside a loop")),
                    Flow::Continue => Err(RshError::new("'continue' outside a loop")),
                }
            }
        }
    }

    /// Resolve `{expr}`, `$name` and backslash escapes in a double-quoted
    /// string literal (which still includes its surrounding quotes).
    fn interpolate(&mut self, raw: &str, env: &EnvRef, span: Span) -> Result<String, RshError> {
        if raw.len() < 2 {
            return Ok(String::new());
        }
        let inner = &raw[1..raw.len() - 1];
        if raw.starts_with('\'') {
            return Ok(inner.to_string());
        }
        self.interpolate_segment(inner, env, span, true)
    }

    /// Expand double-quoted-string contents: backslash escapes, `{expr}` and
    /// `$name` / `${name}` / `$?`. When `strict` is false an unset `$name`
    /// expands to nothing (shell-word behaviour); in language strings it is an
    /// error.
    pub fn interpolate_segment(
        &mut self,
        inner: &str,
        env: &EnvRef,
        span: Span,
        strict: bool,
    ) -> Result<String, RshError> {
        let chars: Vec<char> = inner.chars().collect();
        let mut out = String::new();
        let mut i = 0usize;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '\\' && i + 1 < chars.len() {
                let next = chars[i + 1];
                if strict {
                    // rsh language string escapes.
                    out.push(match next {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        '\\' => '\\',
                        '"' => '"',
                        '{' => '{',
                        '$' => '$',
                        other => other,
                    });
                } else {
                    // Shell double-quote semantics: backslash only escapes
                    // $, `, ", \ and newline; anything else keeps the slash
                    // (e.g. `grep "a\|b"` and Windows paths).
                    match next {
                        '\\' | '"' | '$' | '`' => out.push(next),
                        '\n' => {}
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                    if next == '$' && chars.get(i + 2) == Some(&'{') {
                        // `"\${...}"` is a literal `${...}`: the escaped `$`
                        // must not start a parameter expansion or rsh `{...}`
                        // interpolation of the braces that follow.
                        let mut depth = 0usize;
                        let mut j = i + 2;
                        while j < chars.len() {
                            match chars[j] {
                                '{' => depth += 1,
                                '}' => {
                                    depth -= 1;
                                    out.push(chars[j]);
                                    j += 1;
                                    if depth == 0 {
                                        break;
                                    }
                                    continue;
                                }
                                _ => {}
                            }
                            out.push(chars[j]);
                            j += 1;
                        }
                        i = j;
                        continue;
                    }
                }
                i += 2;
                continue;
            }
            if ch == '{' {
                let mut depth = 1usize;
                let mut j = i + 1;
                while j < chars.len() && depth > 0 {
                    match chars[j] {
                        '{' => depth += 1,
                        '}' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                if depth != 0 {
                    return Err(RshError::at("unclosed interpolation", span));
                }
                let src: String = chars[i + 1..j - 1].iter().collect();
                let inner_expr = parse_expression(&src)?;
                let value = self.eval_expr(&inner_expr, env)?;
                out.push_str(&value.to_text());
                i = j;
                continue;
            }
            if ch == '$' && i + 1 < chars.len() {
                let next = chars[i + 1];
                if next == '?' {
                    out.push_str(&self.last_status.to_string());
                    i += 2;
                    continue;
                }
                if next == '$' {
                    out.push_str(&self.shell_pid.to_string());
                    i += 2;
                    continue;
                }
                if next == '#' {
                    out.push_str(&self.positional.len().to_string());
                    i += 2;
                    continue;
                }
                if next == '-' {
                    out.push_str(&self.option_flags());
                    i += 2;
                    continue;
                }
                if next == '!' {
                    out.push_str(
                        &self
                            .last_bg_pid
                            .map(|pid| pid.to_string())
                            .unwrap_or_default(),
                    );
                    i += 2;
                    continue;
                }
                if next == '@' || next == '*' {
                    out.push_str(&self.positional.join(" "));
                    i += 2;
                    continue;
                }
                if next == '0' {
                    out.push_str(&self.arg0);
                    i += 2;
                    continue;
                }
                if next.is_ascii_digit() {
                    let index = (next as u8 - b'0') as usize;
                    if self.nounset && index > self.positional.len() {
                        return Err(RshError::at(format!("undefined variable: ${index}"), span));
                    }
                    out.push_str(
                        self.positional
                            .get(index.saturating_sub(1))
                            .map(String::as_str)
                            .unwrap_or(""),
                    );
                    i += 2;
                    continue;
                }
                let (value, end) = if next == '{' {
                    crate::exec::expand::eval_braced_param(self, env, &chars, i, span)?
                } else if next.is_ascii_alphabetic() || next == '_' {
                    let mut j = i + 2;
                    while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                        j += 1;
                    }
                    let name: String = chars[i + 1..j].iter().collect();
                    let value = if name == "LINENO" {
                        self.current_line.to_string()
                    } else if let Some(v) = env.borrow().get(&name) {
                        v.to_text()
                    } else if name == "BASHPID" {
                        std::process::id().to_string()
                    } else if let Ok(v) = std::env::var(&name) {
                        v
                    } else if strict || self.nounset {
                        return Err(RshError::at(format!("undefined variable: {name}"), span));
                    } else {
                        String::new()
                    };
                    (value, j)
                } else {
                    out.push(ch);
                    i += 1;
                    continue;
                };
                out.push_str(&value);
                i = end;
                continue;
            }
            out.push(ch);
            i += 1;
        }
        Ok(out)
    }
}

/// Operator application on evaluated values.
pub fn eval_binary_values(op: BinOp, a: &Value, b: &Value, span: Span) -> Result<Value, RshError> {
    use BinOp::*;
    match op {
        Eq => Ok(Value::Bool(values_equal(a, b))),
        Ne => Ok(Value::Bool(!values_equal(a, b))),
        Lt | Le | Gt | Ge => {
            let ord = compare_operands(a, b, span)?;
            let result = match op {
                Lt => ord == Ordering::Less,
                Le => ord != Ordering::Greater,
                Gt => ord == Ordering::Greater,
                Ge => ord != Ordering::Less,
                _ => unreachable!(),
            };
            Ok(Value::Bool(result))
        }
        In => eval_in(a, b, span),
        Range => {
            let (Some(start), Some(end)) = (strict_int(a), strict_int(b)) else {
                return Err(RshError::at("'..' requires integer operands", span));
            };
            if end < start {
                return Ok(Value::list(Vec::new()));
            }
            let len = (end - start) as i128 + 1;
            if len > 10_000_000 {
                return Err(RshError::at("range is too large", span));
            }
            Ok(Value::list((start..=end).map(Value::Int).collect()))
        }
        And | Or => unreachable!("short-circuited by eval_binary"),
        Add => eval_add(a, b, span),
        Sub => eval_numeric(op, a, b, span, |x, y| x.checked_sub(y), |x, y| x - y),
        Mul => {
            if let (Value::Str(s), Some(n)) = (a, strict_int(b)) {
                if n < 0 {
                    return Err(RshError::at(
                        "cannot repeat a string a negative number of times",
                        span,
                    ));
                }
                return Ok(Value::Str(s.repeat(n as usize)));
            }
            if let (Some(n), Value::Str(s)) = (strict_int(a), b) {
                if n < 0 {
                    return Err(RshError::at(
                        "cannot repeat a string a negative number of times",
                        span,
                    ));
                }
                return Ok(Value::Str(s.repeat(n as usize)));
            }
            if let (Value::List(items), Some(n)) = (a, strict_int(b)) {
                if n < 0 {
                    return Err(RshError::at(
                        "cannot repeat a list a negative number of times",
                        span,
                    ));
                }
                let mut out = Vec::with_capacity(items.len() * n as usize);
                for _ in 0..n {
                    out.extend(items.iter().cloned());
                }
                return Ok(Value::list(out));
            }
            eval_numeric(op, a, b, span, |x, y| x.checked_mul(y), |x, y| x * y)
        }
        Div => {
            let (Some(x), Some(y)) = (num_f64(a), num_f64(b)) else {
                return Err(type_error(op, a, b, span));
            };
            if y == 0.0 {
                return Err(RshError::at("division by zero", span));
            }
            Ok(Value::Float(x / y))
        }
        Rem => match (a, b) {
            (Value::Int(x), Value::Int(y)) => {
                if *y == 0 {
                    return Err(RshError::at("division by zero", span));
                }
                let r = x % y;
                let v = if r != 0 && ((r < 0) != (*y < 0)) {
                    r + y
                } else {
                    r
                };
                Ok(Value::Int(v))
            }
            _ => {
                let (Some(x), Some(y)) = (num_f64(a), num_f64(b)) else {
                    return Err(type_error(op, a, b, span));
                };
                if y == 0.0 {
                    return Err(RshError::at("division by zero", span));
                }
                let r = x % y;
                Ok(Value::Float(if r != 0.0 && ((r < 0.0) != (y < 0.0)) {
                    r + y
                } else {
                    r
                }))
            }
        },
        Pow => match (a, b) {
            (Value::Int(x), Value::Int(y)) if *y >= 0 => {
                let exp =
                    u32::try_from(*y).map_err(|_| RshError::at("exponent too large", span))?;
                x.checked_pow(exp)
                    .map(Value::Int)
                    .ok_or_else(|| RshError::at("integer overflow in exponentiation", span))
            }
            _ => {
                let (Some(x), Some(y)) = (num_f64(a), num_f64(b)) else {
                    return Err(type_error(op, a, b, span));
                };
                Ok(Value::Float(x.powf(y)))
            }
        },
    }
}

fn strict_int(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(*i),
        _ => None,
    }
}

fn num_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        _ => None,
    }
}

fn type_error(op: BinOp, a: &Value, b: &Value, span: Span) -> RshError {
    RshError::at(
        format!(
            "cannot apply '{}' to {} and {}",
            op.symbol(),
            a.type_name(),
            b.type_name()
        ),
        span,
    )
}

fn eval_add(a: &Value, b: &Value, span: Span) -> Result<Value, RshError> {
    match (a, b) {
        (Value::Str(x), Value::Str(y)) => Ok(Value::Str(format!("{x}{y}"))),
        (Value::List(x), Value::List(y)) => {
            let mut out = Vec::with_capacity(x.len() + y.len());
            out.extend(x.iter().cloned());
            out.extend(y.iter().cloned());
            Ok(Value::list(out))
        }
        (Value::Int(x), Value::Int(y)) => x
            .checked_add(*y)
            .map(Value::Int)
            .ok_or_else(|| RshError::at("integer overflow", span)),
        _ => {
            if matches!(a, Value::Int(_) | Value::Float(_))
                && matches!(b, Value::Int(_) | Value::Float(_))
            {
                Ok(Value::Float(
                    num_f64(a).unwrap_or(0.0) + num_f64(b).unwrap_or(0.0),
                ))
            } else {
                Err(type_error(BinOp::Add, a, b, span))
            }
        }
    }
}

fn eval_numeric(
    op: BinOp,
    a: &Value,
    b: &Value,
    span: Span,
    int_op: fn(i64, i64) -> Option<i64>,
    float_op: fn(f64, f64) -> f64,
) -> Result<Value, RshError> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => int_op(*x, *y)
            .map(Value::Int)
            .ok_or_else(|| RshError::at("integer overflow", span)),
        _ => {
            let (Some(x), Some(y)) = (num_f64(a), num_f64(b)) else {
                return Err(type_error(op, a, b, span));
            };
            Ok(Value::Float(float_op(x, y)))
        }
    }
}

fn compare_operands(a: &Value, b: &Value, span: Span) -> Result<Ordering, RshError> {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => Ok(x.cmp(y)),
        (Value::Int(_) | Value::Float(_), Value::Int(_) | Value::Float(_)) => {
            let x = num_f64(a).unwrap_or(0.0);
            let y = num_f64(b).unwrap_or(0.0);
            Ok(x.partial_cmp(&y).unwrap_or(Ordering::Equal))
        }
        (Value::Str(x), Value::Str(y)) => Ok(x.cmp(y)),
        (Value::Bool(x), Value::Bool(y)) => Ok(x.cmp(y)),
        (Value::List(_), Value::List(_)) => Ok(compare_values(a, b)),
        _ => Err(RshError::at(
            format!("cannot compare {} and {}", a.type_name(), b.type_name()),
            span,
        )),
    }
}

fn eval_in(a: &Value, b: &Value, span: Span) -> Result<Value, RshError> {
    let found = match b {
        Value::List(items) => items.iter().any(|item| values_equal(a, item)),
        Value::Map(pairs) => {
            let key = a.to_text();
            pairs.iter().any(|(k, _)| *k == key)
        }
        Value::Str(haystack) => match a {
            Value::Str(needle) => haystack.contains(needle.as_str()),
            other => {
                return Err(RshError::at(
                    format!("cannot search for {} in a string", other.type_name()),
                    span,
                ));
            }
        },
        other => {
            return Err(RshError::at(
                format!("'in' does not work on {}", other.type_name()),
                span,
            ));
        }
    };
    Ok(Value::Bool(found))
}

fn eval_index(target: &Value, index: &Value, span: Span) -> Result<Value, RshError> {
    match target {
        Value::List(items) => {
            let Some(i) = strict_int(index) else {
                return Err(RshError::at("list index must be an integer", span));
            };
            let len = items.len() as i64;
            let idx = if i < 0 { len + i } else { i };
            if idx < 0 || idx >= len {
                return Err(RshError::at(
                    format!("index {i} out of range for list of length {len}"),
                    span,
                ));
            }
            Ok(items[idx as usize].clone())
        }
        Value::Str(s) => {
            let Some(i) = strict_int(index) else {
                return Err(RshError::at("string index must be an integer", span));
            };
            let chars: Vec<char> = s.chars().collect();
            let len = chars.len() as i64;
            let idx = if i < 0 { len + i } else { i };
            if idx < 0 || idx >= len {
                return Err(RshError::at(
                    format!("index {i} out of range for string of length {len}"),
                    span,
                ));
            }
            Ok(Value::Str(chars[idx as usize].to_string()))
        }
        Value::Map(pairs) => {
            let key = index.to_text();
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| RshError::at(format!("key not found: {key}"), span))
        }
        other => Err(RshError::at(
            format!("cannot index {}", other.type_name()),
            span,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lang::value::values_equal;

    fn run(src: &str) -> Value {
        Shell::new(false).run_source(src).unwrap()
    }

    fn run_err(src: &str) -> RshError {
        Shell::new(false).run_source(src).unwrap_err()
    }

    fn list_of(v: &Value) -> Vec<String> {
        match v {
            Value::List(items) => items.iter().map(Value::to_text).collect(),
            other => panic!("expected list, got {other:?}"),
        }
    }

    #[test]
    fn let_assignment_and_interpolation() {
        assert_eq!(run("let x = 1 + 2\n\"x={x}\"").to_text(), "x=3");
        assert_eq!(
            run("let name = \"rsh\"\n\"hi {name}, {1 + 2}\"").to_text(),
            "hi rsh, 3"
        );
        assert_eq!(
            run("let name = \"rsh\"\n\"$name/$name\"").to_text(),
            "rsh/rsh"
        );
        assert_eq!(run("let a = 1\na = 2\n(a)").to_text(), "2");
        assert_eq!(run("'no {interp} $here'").to_text(), "no {interp} $here");
        assert_eq!(run("\"tab\\there\"").to_text(), "tab\there");
        let home = std::env::var("HOME").unwrap();
        assert_eq!(run("\"$HOME\"").to_text(), home);
    }

    #[test]
    fn functions_and_closures() {
        assert_eq!(run("fn add(a, b) { a + b }\nadd(2, 3)").to_text(), "5");
        assert_eq!(
            run("fn fact(n) { if n <= 1 { return 1 }; n * fact(n - 1) }\nfact(6)").to_text(),
            "720"
        );
        assert_eq!(
            run("fn make(n) { { |x| x + n } }\nlet add3 = make(3)\nadd3(4)").to_text(),
            "7"
        );
        assert_eq!(
            run("let double = { |x| x * 2 }\ndouble(21)").to_text(),
            "42"
        );
        assert_eq!(run("fn noret() { return }\nnoret()").to_text(), "");
    }

    #[test]
    fn control_flow_and_loops() {
        assert_eq!(
            run("for x in [1, 2, 3] { if x > 1 { x * 10 } }").to_text(),
            "30"
        );
        assert_eq!(
            run("for x in [1, 2, 3] { if x == 2 { continue }; if x == 3 { break }; x }").to_text(),
            "1"
        );
        assert_eq!(
            run("let i = 0\nlet total = 0\nwhile i < 4 { total = total + i; i = i + 1 }\n(total)")
                .to_text(),
            "6"
        );
        assert_eq!(
            run("let out = []\nfor x in [1,2,3,4,5] { if x == 2 { continue }; if x == 5 { break }; out = out + [x] }\n(out)")
                .to_text(),
            "1\n3\n4"
        );
        assert_eq!(
            run("if false { 1 } else if true { 2 } else { 3 }").to_text(),
            "2"
        );
        assert_eq!(run("if false { 1 } else { 3 }").to_text(), "3");
        // `if` and loops create child scopes for `let`.
        assert_eq!(run("let x = 1\nif true { let x = 9 }\n(x)").to_text(), "1");
        assert_eq!(run("for x in {a: 1, b: 2} { x }").to_text(), "b");
    }

    #[test]
    fn operators() {
        assert_eq!(run("1 + 2 * 3 ** 2").to_text(), "19");
        assert_eq!(run("2 ** 3 ** 2").to_text(), "512");
        assert_eq!(run("-5 + 2").to_text(), "-3");
        assert_eq!(run("7 / 2").to_text(), "3.5");
        assert_eq!(run("7 % 3").to_text(), "1");
        assert_eq!(run("-7 % 3").to_text(), "2");
        assert_eq!(run("not false").to_text(), "true");
        assert_eq!(run("!true").to_text(), "false");
        assert_eq!(run("1 < 2 && 2 <= 2 && 3 > 2").to_text(), "true");
        assert_eq!(run("(false || true)").to_text(), "true");
        assert_eq!(run("1 == 1.0").to_text(), "true");
        assert_eq!(run("1 != 2").to_text(), "true");
        assert_eq!(run("\"a\" + \"b\"").to_text(), "ab");
        assert_eq!(run("[1, 2] + [3]").to_text(), "1\n2\n3");
        assert_eq!(run("\"ab\" * 3").to_text(), "ababab");
        assert_eq!(run("1 in [1, 2]").to_text(), "true");
        assert_eq!(run("\"el\" in \"hello\"").to_text(), "true");
        assert_eq!(run("\"a\" in {a: 1}").to_text(), "true");
        assert_eq!(run("(1..3)[1]").to_text(), "2");
        assert_eq!(run("(false && (1 / 0 == 0))").to_text(), "false");
    }

    #[test]
    fn collections_indexing_fields() {
        assert_eq!(run("{a: 1, b: [2, 3]}").to_text(), "{\"a\":1,\"b\":[2,3]}");
        assert_eq!(
            run("let m = {a: 1, b: [2, 3]}\nm.b[1] + m.a").to_text(),
            "4"
        );
        assert_eq!(run("let xs = [10, 20, 30]\nxs[0] + xs[-1]").to_text(), "40");
        assert_eq!(run("\"héllo\"[1]").to_text(), "é");
        assert_eq!(run("({a: 2}).a").to_text(), "2");
        assert_eq!(run("({a: 2}).missing").to_text(), "");
        assert!(values_equal(&run("[1, [2, 3]]"), &run("[1, [2, 3]]")));
        assert!(values_equal(&run("{a: 1, b: 2}"), &run("{b: 2, a: 1}")));
    }

    #[test]
    fn expression_builtins() {
        assert_eq!(run("len([1, 2, 3])").to_text(), "3");
        assert_eq!(run("len(\"héllo\")").to_text(), "5");
        assert_eq!(run("len({a: 1, b: 2})").to_text(), "2");
        assert_eq!(run("str(1.5)").to_text(), "1.5");
        assert_eq!(run("int(\"42\") + float(\"0.5\")").to_text(), "42.5");
        assert_eq!(list_of(&run("range(1, 3)")), ["1", "2", "3"]);
        assert_eq!(list_of(&run("range(3)")), ["0", "1", "2"]);
        assert_eq!(run("join([\"a\", \"b\"], \",\")").to_text(), "a,b");
        assert_eq!(run("join(split(\"a b c\"), \"-\")").to_text(), "a-b-c");
        assert_eq!(run("trim(\"  hi  \")").to_text(), "hi");
        assert_eq!(run("upper(\"hi\") + lower(\"YO\")").to_text(), "HIyo");
        assert_eq!(run("keys({a: 1, b: 2})").to_text(), "a\nb");
        assert_eq!(run("values({a: 1, b: 2})").to_text(), "1\n2");
        assert_eq!(run("type(1) + \"/\" + type(\"x\")").to_text(), "int/string");
        assert_eq!(run("exists(\"/etc\")").to_text(), "true");
        assert_eq!(run("exists(\"/definitely/not/here\")").to_text(), "false");
        assert!(run("len(ls(\"/etc\"))").as_int().unwrap() > 0);
        let _ = run("env(\"PATH\")");
    }

    #[test]
    fn runtime_errors_are_clean() {
        for (src, needle) in [
            ("missing_variable()", "undefined variable"),
            ("1 / 0", "division by zero"),
            ("[1][5]", "out of range"),
            ("{a: 1}[\"b\"]", "key not found"),
            ("1 + \"x\"", "cannot apply"),
            ("break", "outside a loop"),
            ("continue", "outside a loop"),
            ("fn f() { break }\nf()", "outside a loop"),
            ("1(\"x\")", "not a function"),
            ("for x in 42 { x }", "cannot iterate"),
            ("\"x\" < 1", "cannot compare"),
        ] {
            let err = run_err(src);
            assert!(
                err.message.contains(needle),
                "for {src:?} expected {needle:?}, got {:?}",
                err.message
            );
        }
    }

    #[test]
    fn while_loop_guard() {
        let err = run_err("while true { }");
        assert!(err.message.contains("1,000,000"));
    }

    #[test]
    fn exit_builtin_stops_execution() {
        // `exit` is a command; the stub executor does not support commands yet,
        // so exercise the request flag through the builtin dispatch.
        let mut shell = Shell::new(false);
        let env = shell.env.clone();
        crate::lang::builtins::run_builtin(&mut shell, &env, "exit", &["7".into()], &[], None)
            .unwrap();
        assert_eq!(shell.exit_requested, Some(7));
    }
}
