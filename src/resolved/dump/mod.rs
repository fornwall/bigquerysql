use super::*;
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
        let mut d = Dumper {
            out,
            depth: 0,
            has_line: false,
            result: Ok(()),
        };
        self.dump(&mut d);
        writeln!(d);
        d.result
    }
}

/// Writes a tree as indented lines. The first error ends the output and is kept in `result`.
struct Dumper<'a> {
    out: &'a mut dyn fmt::Write,
    depth: usize,
    has_line: bool,
    result: fmt::Result,
}

/// Starts a line with the formatted text.
macro_rules! line {
    ($d:expr, $($text:tt)*) => {{
        $d.start_line();
        write!($d, $($text)*);
    }};
}

mod expressions;
mod scans;
mod statements;

impl Dumper<'_> {
    /// Appends to the current line; `write!` calls this.
    fn write_fmt(&mut self, text: fmt::Arguments<'_>) {
        if self.result.is_ok() {
            self.result = self.out.write_fmt(text);
        }
    }

    fn start_line(&mut self) {
        if self.result.is_err() {
            return;
        }
        if self.has_line {
            writeln!(self);
        }
        self.has_line = true;
        for _ in 0..self.depth {
            write!(self, "  ");
        }
    }

    /// Indents the lines `body` starts.
    fn nest(&mut self, body: impl FnOnce(&mut Self)) {
        self.depth += 1;
        body(self);
        self.depth -= 1;
    }

    /// Starts a line that `body` continues, and indents the lines it starts below it.
    fn node(&mut self, body: impl FnOnce(&mut Self)) {
        self.start_line();
        self.nest(body);
    }

    /// The items below a `label:` line, or nothing without items.
    fn block<T>(&mut self, label: &str, items: &[T], mut item: impl FnMut(&mut Self, &T)) {
        if !items.is_empty() {
            self.node(|d| {
                write!(d, "{label}:");
                items.iter().for_each(|i| item(d, i));
            });
        }
    }

    fn separated<T>(&mut self, items: &[T], separator: &str, mut item: impl FnMut(&mut Self, &T)) {
        for (i, each) in items.iter().enumerate() {
            if i > 0 {
                write!(self, "{separator}");
            }
            item(self, each);
        }
    }

    fn flag(&mut self, name: &str, is_set: bool) {
        if is_set {
            line!(self, "{name}");
        }
    }

    fn optional(&mut self, name: &str, value: Option<impl fmt::Display>) {
        if let Some(value) = value {
            line!(self, "{name}: {value}");
        }
    }

    fn expr(&mut self, label: &str, expr: &Expr) {
        line!(self, "{label}: ");
        expr.dump(self);
    }

    /// One labelled line per expression.
    fn exprs<'e>(&mut self, label: &str, exprs: impl IntoIterator<Item = &'e Expr>) {
        for expr in exprs {
            self.expr(label, expr);
        }
    }

    fn expr_block(&mut self, label: &str, exprs: &[Expr]) {
        self.block(label, exprs, |d, expr| {
            d.start_line();
            expr.dump(d);
        });
    }

    fn comma_separated(&mut self, exprs: &[Expr]) {
        self.separated(exprs, ", ", |d, expr| expr.dump(d));
    }

    fn computed_columns(&mut self, label: &str, computed_columns: &[ComputedColumn]) {
        for computed in computed_columns {
            line!(self, "{label}{} := ", definition(&computed.column));
            computed.expr.dump(self);
        }
    }

    fn scans<'s>(&mut self, label: &str, scans: impl IntoIterator<Item = &'s Scan>) {
        for scan in scans {
            self.node(|d| {
                write!(d, "{label}:");
                scan.dump(d);
            });
        }
    }

    fn options(&mut self, label: &str, options: &[ResolvedOption]) {
        self.block(label, options, |d, option| {
            let operator = match option.assignment_op {
                AssignmentOp::Assign => " :=",
                compound => compound.label(),
            };
            line!(d, "{}{operator} ", option.name);
            option.value.dump(d);
        });
    }

    fn hints(&mut self, label: &str, hints: &[ResolvedOption]) {
        for hint in hints {
            line!(self, "{label}: ");
            self.hint(hint, "=");
        }
    }

    fn inline_hints(&mut self, hints: &[ResolvedOption]) {
        if !hints.is_empty() {
            write!(self, " hints(");
            self.separated(hints, ", ", |d, hint| d.hint(hint, ":="));
            write!(self, ")");
        }
    }

    fn hint(&mut self, hint: &ResolvedOption, operator: &str) {
        if let Some(qualifier) = &hint.qualifier {
            write!(self, "{qualifier}.");
        }
        write!(self, "{} {operator} ", hint.name);
        hint.value.dump(self);
    }
}

impl TableScan {
    fn dump(&self, d: &mut Dumper) {
        write!(d, "TableScan({}", self.table.name());
        if let Some(alias) = &self.alias {
            write!(d, " AS {alias}");
        }
        write!(
            d,
            ") [{}] column_index_list={:?}{}",
            columns(&self.column_list),
            self.column_index_list,
            node_source(self.node_source),
        );
        if let Some(expr) = &self.for_system_time_expr {
            d.expr_block("for_system_time_expr", std::slice::from_ref(&**expr));
        }
    }
}

fn text_if(condition: bool, text: &'static str) -> &'static str {
    if condition { text } else { "" }
}

fn joined<T>(
    items: &[T],
    separator: &str,
    write_item: impl Fn(&mut fmt::Formatter<'_>, &T) -> fmt::Result,
) -> impl fmt::Display {
    fmt::from_fn(move |f| {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                f.write_str(separator)?;
            }
            write_item(f, item)?;
        }
        Ok(())
    })
}

fn column(column: &ResolvedColumn) -> impl fmt::Display {
    fmt::from_fn(|f| write!(f, "{}.{}#{}", column.table_name, column.name, column.id))
}

fn columns(columns: &[ResolvedColumn]) -> impl fmt::Display {
    joined(columns, ", ", |f, each| write!(f, "{}", column(each)))
}

fn key(key: &KeyColumnRef) -> impl fmt::Display {
    let correlated = text_if(key.is_correlated, " (correlated)");
    fmt::from_fn(move |f| write!(f, "{}{correlated}", column(&key.column)))
}

fn keys(keys: &[KeyColumnRef]) -> impl fmt::Display {
    joined(keys, ", ", |f, each| write!(f, "{}", key(each)))
}

/// A column where it is computed.
fn definition(column: &ResolvedColumn) -> impl fmt::Display {
    let collate = collate_clause(&column.collation);
    fmt::from_fn(move |f| write!(f, "{}#{}{collate}", column.name, column.id))
}

fn node_source(source: Option<NodeSource>) -> impl fmt::Display {
    fmt::from_fn(move |f| match source {
        Some(source) => write!(f, " node_source={}", source.label()),
        None => Ok(()),
    })
}

fn null_order(mode: NullOrderMode) -> impl fmt::Display {
    fmt::from_fn(move |f| match mode.label() {
        Some(label) => write!(f, " {label}"),
        None => Ok(()),
    })
}

/// ` COLLATE` and the collation, if there is one.
fn collate_clause(collation: &Collation) -> impl fmt::Display {
    fmt::from_fn(|f| {
        if collation.is_specified() {
            write!(f, " COLLATE {}", spec(collation))?;
        }
        Ok(())
    })
}

/// A collation, with `_` for an uncollated part of a nested one.
fn spec(collation: &Collation) -> impl fmt::Display {
    fmt::from_fn(|f| match collation {
        Collation::Unspecified => f.write_str("_"),
        Collation::Named(name) => f.write_str(name),
        Collation::UndCi => f.write_str("und:ci"),
        Collation::Children(children) => {
            let children = joined(children, ",", |f, child| write!(f, "{}", spec(child)));
            write!(f, "[{children}]")
        }
    })
}
