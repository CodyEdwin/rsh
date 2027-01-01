//! The rsh language: syntax tree, lexer, parser, command-line parser, values,
//! evaluator and builtins.

pub mod arith;
pub mod arrays;
pub mod ast;
pub mod builtins;
pub mod cmdline;
pub mod eval;
pub mod lexer;
pub mod parser;
pub mod posix;
pub mod regex;
pub mod test;
pub mod value;
