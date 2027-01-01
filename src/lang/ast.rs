//! Abstract syntax tree shared by the expression parser, the command-line
//! parser, the evaluator and the editor's syntax highlighter.

use std::rc::Rc;

/// A byte range in the source text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(start: usize, end: usize) -> Self {
        Self { start, end }
    }
}

/// A parsed program: a list of statements.
#[derive(Clone, Debug, Default)]
pub struct Program {
    pub stmts: Vec<Stmt>,
    /// Source line numbers parallel to `stmts` (for `$LINENO`).
    pub lines: Vec<usize>,
}

/// A statement in the rsh language.
#[derive(Clone, Debug)]
pub enum Stmt {
    Let {
        name: String,
        expr: Expr,
        span: Span,
    },
    Assign {
        name: String,
        expr: Expr,
        span: Span,
    },
    /// Bash-style `NAME=value` (or `NAME+=value`) assignment with no spaces
    /// around the `=`: the value is a shell word expanded like an argument but
    /// never word-split. `append` is true for `NAME+=value`, which appends to
    /// the current value (bash string append, or array append when the name
    /// already holds an array).
    ShellAssign {
        name: String,
        append: bool,
        word: Word,
        span: Span,
    },
    Fn {
        name: String,
        params: Vec<String>,
        body: Rc<Program>,
        span: Span,
    },
    /// Bash-style shell function `name() { list; }`.
    ShellFn {
        name: String,
        body: Rc<Program>,
        span: Span,
    },
    /// Bash-style array assignment `arr=(...)`, `arr+=(...)` or `arr[i]=...`.
    ArrayAssign {
        name: String,
        index: Option<String>,
        append: bool,
        words: Vec<Word>,
        value: Option<String>,
        span: Span,
    },
    /// `local -a arr=(...)` / `declare -A map=(...)` declaration with literal.
    ArrayDecl {
        name: String,
        assoc: bool,
        local: bool,
        global: bool,
        append: bool,
        words: Vec<Word>,
        span: Span,
    },
    /// Parenthesized single word `(name)`: runs a shell function in a subshell
    /// when one exists, otherwise evaluates the rsh variable expression.
    ParenWord {
        name: String,
        span: Span,
    },
    If {
        branches: Vec<(Expr, Program)>,
        else_body: Option<Program>,
        span: Span,
    },
    For {
        var: String,
        iter: Expr,
        body: Program,
        span: Span,
    },
    While {
        cond: Expr,
        body: Program,
        span: Span,
    },
    /// Bash-style `if cond; then body; elif ...; else ...; fi`. Each condition
    /// is a command program whose exit status decides the branch.
    PosixIf {
        branches: Vec<(Program, Program)>,
        else_body: Option<Program>,
        span: Span,
    },
    /// Bash-style `for name in words; do body; done` ("until" inverts the
    /// condition for `PosixWhile`).
    PosixFor {
        var: String,
        words: Vec<Word>,
        body: Program,
        span: Span,
    },
    PosixWhile {
        cond: Program,
        body: Program,
        until: bool,
        span: Span,
    },
    /// A compound statement with trailing redirections (`for ... done > out`).
    Redirected {
        inner: Box<Stmt>,
        redirs: Vec<Redir>,
        span: Span,
    },
    /// Bash-style `case WORD in pat|pat) ...;; esac`.
    Case {
        word: Word,
        arms: Vec<CaseArm>,
        span: Span,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    Expr(Expr),
    Command(CommandLine),
}

/// A chain of command items connected by `;`, `&&`, `||` and `&`.
#[derive(Clone, Debug, Default)]
pub struct CommandLine {
    pub items: Vec<CommandItem>,
}

/// How a command item is connected to the previous one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Connector {
    /// `;` or newline: run regardless of the previous status.
    #[default]
    Always,
    /// `&&`: run only when the previous status was zero.
    And,
    /// `||`: run only when the previous status was non-zero.
    Or,
}

#[derive(Clone, Debug)]
pub struct CommandItem {
    pub connector: Connector,
    pub pipeline: Pipeline,
    /// This pipeline ended in `&` and runs asynchronously.
    pub background: bool,
}

/// A pipeline of stages joined by `|`.
#[derive(Clone, Debug, Default)]
pub struct Pipeline {
    pub stages: Vec<Stage>,
    /// `! cmd`: the pipeline's exit status is inverted.
    pub negated: bool,
}

#[derive(Clone, Debug)]
pub struct CaseArm {
    pub patterns: Vec<Word>,
    pub body: Program,
    pub span: Span,
    /// How this arm ends: `;;` (stop), `;&` (run the next arm body without
    /// testing its pattern) or `;;&` (keep testing later patterns).
    pub terminator: CaseTerminator,
}

/// The terminator of a `case` arm (bash's `;;`, `;&` and `;;&`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaseTerminator {
    /// `;;` (or the implicit end before `esac`): stop after this arm.
    #[default]
    Break,
    /// `;&`: run the next arm's body without testing its pattern.
    Fallthrough,
    /// `;;&`: continue testing subsequent patterns.
    Continue,
}

#[derive(Clone, Debug)]
pub enum Stage {
    /// A native rsh expression, e.g. `ls("/etc")` or a literal pipeline.
    Expr(Expr),
    /// A command: builtin, user function or external program.
    Command(CommandStage),
    /// A fork-isolated subshell `( ... )` with optional redirections.
    Subshell {
        body: Program,
        redirs: Vec<Redir>,
        /// Set by the parser for `! ( ... )`; the pipeline consumes it.
        negated: bool,
        span: Span,
    },
    /// A brace group `{ list; }`. Standalone it runs in the current shell;
    /// as a pipeline/background stage it runs in a forked child.
    Brace {
        body: Program,
        redirs: Vec<Redir>,
        negated: bool,
        span: Span,
    },
    /// A POSIX compound statement (`if`/`for`/`while`/`case`) used as a
    /// pipeline or chain stage. A single-stage item still runs in the current
    /// shell; multi-stage pipelines and background items fork it.
    Compound {
        stmt: Box<Stmt>,
        negated: bool,
        span: Span,
    },
}

/// One shell command inside a pipeline.
#[derive(Clone, Debug, Default)]
pub struct CommandStage {
    pub words: Vec<Word>,
    pub redirs: Vec<Redir>,
    pub span: Span,
}

/// A shell word. `raw` keeps quotes, escapes and `{ ... }` blocks so the
/// evaluator can expand it with full knowledge of quoting.
#[derive(Clone, Debug)]
pub struct Word {
    pub raw: String,
    pub span: Span,
}

impl Word {
    pub fn new(raw: impl Into<String>, span: Span) -> Self {
        Self {
            raw: raw.into(),
            span,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirKind {
    Read,
    Write,
    /// `>|`: truncate/overwrite even when noclobber (`set -C`) is active.
    Clobber,
    Append,
    StderrWrite,
    StderrAppend,
    /// Both stdout and stderr to a file (`&> file`, `&>> file`).
    WriteBoth,
    AppendBoth,
    /// Duplicate a descriptor: payload is the fd being redirected, the target
    /// word is the source fd (`2>&1` is `FdDup(2)` with target `1`).
    FdDup(u8),
    /// Here-document (`<<EOF`), body carried in `Redir::heredoc`.
    Heredoc,
    /// Here-string (`<<< word`), target expands to the stdin text.
    HereString,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeredocBody {
    pub text: String,
    /// Delimiter was quoted, so the body is literal (no expansion).
    pub quoted: bool,
}

#[derive(Clone, Debug)]
pub struct Redir {
    pub kind: RedirKind,
    pub target: Word,
    /// Heredoc body for `RedirKind::Heredoc`.
    pub heredoc: Option<HeredocBody>,
    pub span: Span,
}

/// An expression with its source span.
#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// Raw string literal, including its surrounding quotes. Interpolation and
    /// escapes are resolved when the literal is evaluated.
    Str(String),
    Var(String),
    List(Vec<Expr>),
    Map(Vec<(String, Expr)>),
    Closure {
        params: Vec<String>,
        body: Rc<Program>,
    },
    Unary {
        op: UnOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Index {
        target: Box<Expr>,
        index: Box<Expr>,
    },
    Field {
        target: Box<Expr>,
        field: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    In,
    Range,
    And,
    Or,
}

impl BinOp {
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::Pow => "**",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::In => "in",
            BinOp::Range => "..",
            BinOp::And => "&&",
            BinOp::Or => "||",
        }
    }

    pub fn from_symbol(s: &str) -> Option<Self> {
        Some(match s {
            "+" => BinOp::Add,
            "-" => BinOp::Sub,
            "*" => BinOp::Mul,
            "/" => BinOp::Div,
            "%" => BinOp::Rem,
            "**" => BinOp::Pow,
            "==" => BinOp::Eq,
            "!=" => BinOp::Ne,
            "<" => BinOp::Lt,
            "<=" => BinOp::Le,
            ">" => BinOp::Gt,
            ">=" => BinOp::Ge,
            "in" => BinOp::In,
            ".." => BinOp::Range,
            "and" | "&&" => BinOp::And,
            "or" | "||" => BinOp::Or,
            _ => return None,
        })
    }

    /// Binding power; higher binds tighter.
    pub fn precedence(self) -> u8 {
        match self {
            BinOp::Or => 1,
            BinOp::And => 2,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::In => 3,
            BinOp::Range => 4,
            BinOp::Add | BinOp::Sub => 5,
            BinOp::Mul | BinOp::Div | BinOp::Rem => 6,
            BinOp::Pow => 7,
        }
    }

    pub fn is_right_assoc(self) -> bool {
        matches!(self, BinOp::Pow)
    }
}
