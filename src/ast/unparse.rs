//! Renders a row access policy's filter expression back to SQL for the policy's resolved
//! `predicate_str`, formatted as GoogleSQL's unparser does, which is the text BigQuery stores as
//! the policy's `filterPredicate`.

use super::expr::UnaryOp;
use super::{Expr, FunctionCall, PathExpression, PredicateRhs, TypeKind};
use crate::lexer::keyword::to_identifier_literal;

pub(crate) fn expression_sql(src: &str, expr: &Expr) -> String {
    let mut out = Formatter {
        src,
        lines: String::new(),
        line: String::new(),
        indentation: 0,
        after_unary_sign: false,
    };
    out.expr(expr);
    // The last token can end a line.
    (out.lines + &out.line).trim_end().to_string()
}

/// The length a line reaches before it breaks, without its indentation.
const COLUMN_LIMIT: usize = 100;
/// The indentation of a line that starts within the arguments of a call.
const INDENT: &str = "  ";

const WORD_SEPARATORS: [&str; 5] = ["AND", "OR", "ON", "IN", "BY"];
const NON_WORD_SEPARATORS: &[u8] = b",<>-+=*/%";

struct Formatter<'a> {
    src: &'a str,
    /// The finished lines, each with its line break.
    lines: String,
    line: String,
    /// How many calls enclose the next token.
    indentation: usize,
    after_unary_sign: bool,
}

impl Formatter<'_> {
    /// Appends a token, after a space if the tokens around it need one.
    fn print(&mut self, token: &str) {
        let Some(&first) = token.as_bytes().first() else {
            return;
        };
        let joins = match self.line.as_bytes().last() {
            None => {
                self.line = INDENT.repeat(self.indentation);
                true
            }
            Some(b'(' | b'[' | b'@' | b'.' | b'~' | b' ') => true,
            Some(_) if self.after_unary_sign => true,
            Some(_) if first == b'(' => !self.ends_in_separator(),
            Some(&last) => {
                matches!(first, b')' | b'[' | b']' | b',') || (first == b'.' && last != b',')
            }
        };
        if !joins {
            self.line.push(' ');
        }
        self.line.push_str(token);
        self.after_unary_sign = false;
        let indented = self.line.len() - self.line.trim_ascii_start().len();
        if self.line.len() >= indented + COLUMN_LIMIT && self.ends_in_separator() {
            self.lines.push_str(&self.line);
            self.lines.push('\n');
            self.line.clear();
        }
    }

    fn print_unary(&mut self, operator: &str) {
        // Two signs in a row would start a comment.
        self.after_unary_sign &= !(operator == "-" && self.line.ends_with('-'));
        self.print(operator);
        self.after_unary_sign = operator.len() == 1;
    }

    fn ends_in_separator(&self) -> bool {
        let is_word = |byte: &u8| byte.is_ascii_alphanumeric();
        let line = self.line.as_bytes();
        match line.last() {
            Some(last) if !is_word(last) => NON_WORD_SEPARATORS.contains(last),
            _ => {
                let start = line.iter().rposition(|byte| !is_word(byte));
                WORD_SEPARATORS.contains(&&self.line[start.map_or(0, |index| index + 1)..])
            }
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::StringLiteral {
                components: (first, others),
                ..
            }
            | Expr::BytesLiteral {
                components: (first, others),
                ..
            } => {
                self.print(first.span.text(self.src));
                for component in others {
                    self.print(component.span.text(self.src));
                }
            }
            Expr::TypedLiteral { value, span, .. } => {
                let mut words = span
                    .text(self.src)
                    .split(|c: char| !c.is_ascii_alphabetic());
                self.print(&words.next().unwrap_or_default().to_ascii_uppercase());
                self.expr(value);
            }
            Expr::Path(path) => self.path(path),
            Expr::Parenthesized { .. } => match expr.unparenthesized() {
                inner @ (Expr::IntLiteral { .. }
                | Expr::FloatLiteral { .. }
                | Expr::BoolLiteral { .. }
                | Expr::NullLiteral { .. }
                | Expr::StringLiteral { .. }
                | Expr::BytesLiteral { .. }
                | Expr::NamedParameter { .. }
                | Expr::PositionalParameter { .. }) => self.expr(inner),
                inner => {
                    self.print("(");
                    self.expr(inner);
                    self.print(")");
                }
            },
            Expr::NamedParameter { name, .. } => {
                self.print("@");
                self.print(&to_identifier_literal(&name.name));
            }
            Expr::SystemVariable { path, .. } => {
                self.print("@@");
                self.path(path);
            }
            Expr::Unary { op, operand, .. } => {
                if matches!(op, UnaryOp::IsUnknown | UnaryOp::IsNotUnknown) {
                    self.expr(operand);
                    self.print_unary(op.symbol());
                } else {
                    self.print_unary(op.symbol());
                    self.expr(operand);
                }
            }
            Expr::Binary {
                op, left, right, ..
            } => self.separated([&**left, right], op.symbol()),
            Expr::BitwiseShift {
                op, left, right, ..
            } => self.separated([&**left, right], op.symbol()),
            Expr::And { conjuncts, .. } => self.separated(conjuncts, "AND"),
            Expr::Or { disjuncts, .. } => self.separated(disjuncts, "OR"),
            Expr::Concat { operands, .. } => self.separated(operands, "||"),
            Expr::Between {
                operand,
                low,
                high,
                negated,
                ..
            } => {
                self.expr(operand);
                self.print(if *negated { "NOT BETWEEN" } else { "BETWEEN" });
                self.separated([&**low, high], "AND");
            }
            Expr::In {
                operand,
                rhs: PredicateRhs::List(values),
                negated,
                ..
            } => {
                self.expr(operand);
                self.print(if *negated { "NOT IN" } else { "IN" });
                self.print("(");
                self.separated(values.iter(), ",");
                self.print(")");
            }
            Expr::Cast {
                operand,
                type_name,
                format: None,
                is_safe,
                ..
            } if let TypeKind::Simple(name) = &type_name.kind
                && type_name.span == name.span =>
            {
                self.print(if *is_safe { "SAFE_CAST" } else { "CAST" });
                self.print("(");
                self.expr(operand);
                self.print("AS");
                self.path(name);
                self.print(")");
            }
            Expr::FunctionCall(FunctionCall {
                name,
                chained_base: None,
                args,
                distinct,
                modifiers: None,
                hint: None,
                ..
            }) => {
                self.path(name);
                self.print("(");
                self.indentation += 1;
                if *distinct {
                    self.print("DISTINCT");
                }
                self.separated(args, ",");
                self.indentation -= 1;
                self.print(")");
            }
            // SHORTCUT: any other expression keeps its layout and the case of its keywords;
            // GoogleSQL's unparser formats all of them, a `CASE` or a subquery over several lines.
            _ => self.print(expr.span().text(self.src)),
        }
    }

    fn separated<'a>(&mut self, items: impl IntoIterator<Item = &'a Expr>, separator: &str) {
        for (index, item) in items.into_iter().enumerate() {
            if index > 0 {
                self.print(separator);
            }
            self.expr(item);
        }
    }

    fn path(&mut self, path: &PathExpression) {
        for (index, name) in path.names.iter().enumerate() {
            if index > 0 {
                self.print(".");
            }
            self.print(&to_identifier_literal(&name.name));
        }
    }
}
