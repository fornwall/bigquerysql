//! Renders a row access policy's filter expression back to SQL, formatted as GoogleSQL's
//! unparser formats it, for the policy's resolved `predicate_str`.

use super::expr::UnaryOp;
use super::{Expr, PathExpression};
use crate::error::{Error, Result};
use crate::lexer::keyword::to_identifier_literal;

pub(crate) fn expression_sql(src: &str, expr: &Expr) -> Result<String> {
    let mut out = Formatter::default();
    write_expr(&mut out, src, expr)?;
    Ok(out.finish())
}

const COLUMN_LIMIT: usize = 100;
const INDENT: &str = "  ";

const WORD_SEPARATORS: [&str; 5] = ["AND", "OR", "ON", "IN", "BY"];
const NON_WORD_SEPARATORS: &[u8] = b",<>-+=*/%";

#[derive(Default)]
struct Formatter {
    unparsed: String,
    buffer: String,
    indentation: String,
    indentation_length_in_buffer: usize,
    last_was_single_char_unary: bool,
}

impl Formatter {
    fn print(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        match self.buffer.as_bytes().last() {
            None | Some(b'\n') => {
                self.buffer.push_str(&self.indentation);
                self.buffer.push_str(s);
                self.indentation_length_in_buffer = self.indentation.len();
            }
            Some(b'(' | b'[' | b'@' | b'.' | b'~' | b' ') => self.buffer.push_str(s),
            Some(&last) => {
                let first = s.as_bytes()[0];
                let joined = if self.last_was_single_char_unary {
                    true
                } else if first == b'(' {
                    !self.last_token_is_separator()
                } else {
                    matches!(first, b')' | b'[' | b']' | b',') || (first == b'.' && last != b',')
                };
                if !joined {
                    self.buffer.push(' ');
                }
                self.buffer.push_str(s);
            }
        }

        if self.buffer.len() >= self.indentation_length_in_buffer + COLUMN_LIMIT
            && self.last_token_is_separator()
        {
            self.flush_line();
        }
        self.last_was_single_char_unary = false;
    }

    fn print_unary(&mut self, s: &str) {
        if self.last_was_single_char_unary && self.buffer.ends_with('-') && s == "-" {
            self.last_was_single_char_unary = false;
        }
        self.print(s);
        self.last_was_single_char_unary = s.len() == 1;
    }

    fn last_token_is_separator(&self) -> bool {
        let bytes = self.buffer.as_bytes();
        let Some(&last) = bytes.last() else {
            return false;
        };
        if !last.is_ascii_alphanumeric() {
            return NON_WORD_SEPARATORS.contains(&last);
        }
        let start = bytes
            .iter()
            .rposition(|b| !b.is_ascii_alphanumeric())
            .map_or(0, |i| i + 1);
        WORD_SEPARATORS.contains(&&self.buffer[start..])
    }

    fn indent(&mut self) {
        self.indentation.push_str(INDENT);
    }

    fn dedent(&mut self) {
        self.indentation
            .truncate(self.indentation.len() - INDENT.len());
    }

    fn flush_line(&mut self) {
        if self.buffer.is_empty() && (self.unparsed.is_empty() || self.unparsed.ends_with('\n')) {
            return;
        }
        self.unparsed.push_str(&self.buffer);
        self.unparsed.push('\n');
        self.buffer.clear();
    }

    fn finish(mut self) -> String {
        self.flush_line();
        self.unparsed
            .trim_matches(|c: char| c.is_ascii_whitespace())
            .to_string()
    }
}

fn write_expr(out: &mut Formatter, src: &str, expr: &Expr) -> Result<()> {
    match expr {
        Expr::IntLiteral { span, .. }
        | Expr::FloatLiteral { span, .. }
        | Expr::BoolLiteral { span, .. }
        | Expr::NullLiteral { span } => {
            out.print(span.text(src));
            Ok(())
        }
        Expr::StringLiteral { components, .. } | Expr::BytesLiteral { components, .. } => {
            for component in components {
                out.print(component.span.text(src));
            }
            Ok(())
        }
        Expr::Path(path) => {
            write_path(out, path);
            Ok(())
        }
        Expr::Parenthesized { inner, .. } => {
            let inner = inner.unparenthesized();
            if visiting_prints_the_parentheses(inner) {
                out.print("(");
                write_expr(out, src, inner)?;
                out.print(")");
                Ok(())
            } else {
                write_expr(out, src, inner)
            }
        }
        Expr::NamedParameter { name, .. } => {
            out.print("@");
            out.print(&to_identifier_literal(&name.name));
            Ok(())
        }
        Expr::PositionalParameter { .. } => {
            out.print("?");
            Ok(())
        }
        Expr::SystemVariable { path, .. } => {
            out.print("@@");
            write_path(out, path);
            Ok(())
        }
        Expr::Unary { op, operand, .. } => {
            if matches!(op, UnaryOp::IsUnknown | UnaryOp::IsNotUnknown) {
                write_expr(out, src, operand)?;
                out.print_unary(op.symbol());
            } else {
                out.print_unary(op.symbol());
                write_expr(out, src, operand)?;
            }
            Ok(())
        }
        Expr::Binary {
            op, left, right, ..
        } => write_separated(out, src, [&**left, right], op.symbol()),
        Expr::BitwiseShift {
            op, left, right, ..
        } => {
            write_expr(out, src, left)?;
            out.print(op.symbol());
            write_expr(out, src, right)
        }
        Expr::And { conjuncts, .. } => write_separated(out, src, conjuncts, "AND"),
        Expr::Or { disjuncts, .. } => write_separated(out, src, disjuncts, "OR"),
        Expr::Concat { operands, .. } => write_separated(out, src, operands, "||"),
        Expr::FunctionCall {
            name,
            chained_base: None,
            args,
            distinct,
            modifiers: None,
            hint: None,
            ..
        } => {
            write_path(out, name);
            out.print("(");
            out.indent();
            if *distinct {
                out.print("DISTINCT");
            }
            write_separated(out, src, args, ",")?;
            out.dedent();
            out.print(")");
            Ok(())
        }
        _ => Err(Error::unsupported(format!(
            "rendering `{}` back to SQL (only the expression kinds `parser/unparser.cc` reaches \
             for a row access policy predicate are ported)",
            expr.span().text(src),
        ))),
    }
}

fn visiting_prints_the_parentheses(unparenthesized: &Expr) -> bool {
    !matches!(
        unparenthesized,
        Expr::IntLiteral { .. }
            | Expr::FloatLiteral { .. }
            | Expr::BoolLiteral { .. }
            | Expr::NullLiteral { .. }
            | Expr::StringLiteral { .. }
            | Expr::BytesLiteral { .. }
            | Expr::NamedParameter { .. }
            | Expr::PositionalParameter { .. }
    )
}

fn write_separated<'a>(
    out: &mut Formatter,
    src: &str,
    items: impl IntoIterator<Item = &'a Expr>,
    separator: &str,
) -> Result<()> {
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            out.print(separator);
        }
        write_expr(out, src, item)?;
    }
    Ok(())
}

fn write_path(out: &mut Formatter, path: &PathExpression) {
    for (index, name) in path.names.iter().enumerate() {
        if index > 0 {
            out.print(".");
        }
        out.print(&to_identifier_literal(&name.name));
    }
}

#[cfg(test)]
mod tests {
    use super::expression_sql;

    #[test]
    fn a_span_reaching_past_the_end_of_the_source_renders_as_empty_text() {
        let expression = crate::parse_expression("1 + 22").unwrap();
        assert_eq!(expression_sql("1", &expression).unwrap(), "1 +");
    }
}
