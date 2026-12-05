use super::*;
use crate::types::Type;
use std::fmt;

impl Statement {
    /// Renders the tree as indented text in the style of GoogleSQL's resolved
    /// AST debug string.
    pub fn debug_string(&self) -> String {
        let mut out = String::new();
        self.write_debug_string(&mut out)
            .expect("writing a dump into a String cannot fail");
        out
    }

    /// Writes [`debug_string`](Self::debug_string) to `out`.
    pub fn write_debug_string(&self, out: &mut dyn fmt::Write) -> fmt::Result {
        dump_hint_lines(out, 0, "hints", self.hint_list())?;
        self.dump_body(out, 0)
    }
}

fn indent(out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
    for _ in 0..depth {
        out.write_str("  ")?;
    }
    Ok(())
}

macro_rules! write_line {
    ($out:expr, $depth:expr, $($args:tt)*) => {{
        indent($out, $depth)?;
        writeln!($out, $($args)*)
    }};
}

mod expressions;
mod scans;
mod statements;

struct Col<'a>(&'a ResolvedColumn);

impl fmt::Display for Col<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}#{}", self.0.table_name, self.0.name, self.0.id)
    }
}

struct Key<'a>(&'a KeyColumnRef);

impl fmt::Display for Key<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", Col(&self.0.column))?;
        if self.0.is_correlated {
            f.write_str(" (correlated)")?;
        }
        Ok(())
    }
}

struct Keys<'a>(&'a [KeyColumnRef]);

impl fmt::Display for Keys<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        separated(f, self.0, ", ", |f, key| write!(f, "{}", Key(key)))
    }
}

struct Columns<'a>(&'a [ResolvedColumn]);

impl fmt::Display for Columns<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        separated(f, self.0, ", ", |f, column| write!(f, "{}", Col(column)))
    }
}

fn separated<T>(
    out: &mut dyn fmt::Write,
    items: &[T],
    separator: &str,
    mut write_item: impl FnMut(&mut dyn fmt::Write, &T) -> fmt::Result,
) -> fmt::Result {
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.write_str(separator)?;
        }
        write_item(out, item)?;
    }
    Ok(())
}

trait Nested {
    fn dump_nested(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result;
}

impl Nested for Expr {
    fn dump_nested(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        self.dump(out, depth)
    }
}

impl Nested for DmlValue {
    fn dump_nested(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        self.dump(out, depth)
    }
}

fn nested_line(
    out: &mut dyn fmt::Write,
    depth: usize,
    label: &str,
    node: &impl Nested,
) -> fmt::Result {
    indent(out, depth)?;
    write!(out, "{label}: ")?;
    node.dump_nested(out, depth)?;
    out.write_char('\n')
}

struct Def<'a>(&'a ResolvedColumn);

impl fmt::Display for Def<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.0.name, self.0.id)
    }
}

struct Source(Option<NodeSource>);

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(source) => write!(f, " node_source={}", source.label()),
            None => Ok(()),
        }
    }
}

fn null_order(mode: NullOrderMode) -> &'static str {
    match mode {
        NullOrderMode::Unspecified => "",
        NullOrderMode::NullsFirst => " NULLS FIRST",
        NullOrderMode::NullsLast => " NULLS LAST",
    }
}

fn if_exists(is_if_exists: bool) -> &'static str {
    if is_if_exists { " IF EXISTS" } else { "" }
}

fn computed_column_line(
    out: &mut dyn fmt::Write,
    depth: usize,
    label: Option<&str>,
    cc: &ComputedColumn,
) -> fmt::Result {
    indent(out, depth)?;
    if let Some(label) = label {
        write!(out, "{label}: ")?;
    }
    write!(out, "{} := ", Def(&cc.column))?;
    cc.expr.dump(out, depth)?;
    out.write_char('\n')
}

impl TableScan {
    fn dump_line(&self, out: &mut dyn fmt::Write, depth: usize) -> fmt::Result {
        indent(out, depth)?;
        write!(out, "TableScan({}", self.table.name())?;
        if let Some(alias) = &self.alias {
            write!(out, " AS {alias}")?;
        }
        writeln!(
            out,
            ") [{}] column_index_list={:?}{}",
            Columns(&self.column_list),
            self.column_index_list,
            Source(self.node_source),
        )?;
        match &self.for_system_time_expr {
            None => Ok(()),
            Some(expr) => expr_block(
                out,
                depth + 1,
                "for_system_time_expr",
                std::slice::from_ref(&**expr),
            ),
        }
    }
}

fn options_block(
    out: &mut dyn fmt::Write,
    depth: usize,
    label: &str,
    options: &[ResolvedOption],
) -> fmt::Result {
    if options.is_empty() {
        return Ok(());
    }
    write_line!(out, depth, "{label}:")?;
    for option in options {
        indent(out, depth + 1)?;
        match option.assignment_op.compound_label() {
            None => write!(out, "{} := ", option.name)?,
            Some(op) => write!(out, "{}{op} ", option.name)?,
        }
        option.value.dump(out, depth + 1)?;
        out.write_char('\n')?;
    }
    Ok(())
}

struct DumpCollation<'a>(&'a Collation);

impl fmt::Display for DumpCollation<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Collation::Unspecified => f.write_str("_"),
            Collation::Named(name) => f.write_str(name),
            Collation::UndCi => f.write_str("und:ci"),
            Collation::Children(children) => {
                f.write_str("[")?;
                separated(f, children, ",", |f, child| {
                    write!(f, "{}", DumpCollation(child))
                })?;
                f.write_str("]")
            }
        }
    }
}

fn dump_comma(out: &mut dyn fmt::Write, depth: usize, args: &[Expr]) -> fmt::Result {
    for (i, a) in args.iter().enumerate() {
        if i > 0 {
            out.write_str(", ")?;
        }
        a.dump(out, depth)?;
    }
    Ok(())
}

fn dump_hint_lines(
    out: &mut dyn fmt::Write,
    depth: usize,
    label: &str,
    hints: &[ResolvedOption],
) -> fmt::Result {
    for hint in hints {
        indent(out, depth)?;
        write!(out, "{label}: ")?;
        dump_hint_assignment(out, depth, hint, " = ")?;
        out.write_char('\n')?;
    }
    Ok(())
}

fn dump_hint_assignment(
    out: &mut dyn fmt::Write,
    depth: usize,
    hint: &ResolvedOption,
    operator: &str,
) -> fmt::Result {
    if let Some(qualifier) = &hint.qualifier {
        write!(out, "{qualifier}.")?;
    }
    write!(out, "{}{operator}", hint.name)?;
    hint.value.dump(out, depth)
}

fn dump_inline_hints(
    out: &mut dyn fmt::Write,
    depth: usize,
    hints: &[ResolvedOption],
) -> fmt::Result {
    if hints.is_empty() {
        return Ok(());
    }
    out.write_str(" hints(")?;
    separated(out, hints, ", ", |out, hint| {
        dump_hint_assignment(out, depth, hint, " := ")
    })?;
    out.write_char(')')
}

fn dump_graph_label(out: &mut dyn fmt::Write, label: &GraphLabelExpr) -> fmt::Result {
    match label {
        GraphLabelExpr::Wildcard { .. } => out.write_char('%'),
        GraphLabelExpr::Label(label) => {
            if let Some(catalog_label) = &label.label {
                out.write_str(catalog_label.name())
            } else if let Some(name) = &label.label_name {
                name.dump(out, 0)
            } else {
                out.write_str("<unset>")
            }
        }
        GraphLabelExpr::Nary {
            op, operand_list, ..
        } => {
            let separator = match op {
                GraphLabelLogicalOp::Not => {
                    out.write_char('!')?;
                    return operand_list
                        .first()
                        .map_or(Ok(()), |operand| dump_graph_label(out, operand));
                }
                GraphLabelLogicalOp::And => " & ",
                GraphLabelLogicalOp::Or => " | ",
            };
            out.write_char('(')?;
            separated(out, operand_list, separator, dump_graph_label)?;
            out.write_char(')')
        }
    }
}

fn expr_block(out: &mut dyn fmt::Write, depth: usize, label: &str, exprs: &[Expr]) -> fmt::Result {
    if exprs.is_empty() {
        return Ok(());
    }
    write_line!(out, depth, "{label}:")?;
    for expr in exprs {
        indent(out, depth + 1)?;
        expr.dump(out, depth + 1)?;
        out.write_char('\n')?;
    }
    Ok(())
}
