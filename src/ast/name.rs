use super::Expr;
use super::node::node;
use crate::lexer::keyword::{to_identifier_literal, to_path_literal};
use std::borrow::Borrow;
use std::fmt;
use std::sync::Arc;

node! {
    /// A dotted name such as `project.dataset.table`, `t.column` or `struct_value.field`.
    PathExpression { names: Vec<Identifier> },
}

impl PathExpression {
    /// The names of the path, unescaped.
    pub fn name_strs(&self) -> Vec<&str> {
        self.names.iter().map(Identifier::as_str).collect()
    }

    /// The path as SQL, backquoting each name that needs it.
    pub fn to_sql(&self) -> String {
        to_path_literal(self.names.iter().map(Identifier::as_str))
    }
}

/// The names joined with `.`, unquoted, as messages name a path.
impl fmt::Display for PathExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, name) in self.names.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            f.write_str(&name.name)?;
        }
        Ok(())
    }
}

node! {
    /// A single name, quoted or not; `name` holds it unescaped.
    #[derive(Clone)]
    Identifier { -name: Arc<str> } as format!("Identifier({})", to_identifier_literal(name)),
}

impl Identifier {
    /// The unescaped name.
    pub fn as_str(&self) -> &str {
        &self.name
    }
}

/// Lets `names.join(".")` join names.
impl Borrow<str> for Identifier {
    fn borrow(&self) -> &str {
        &self.name
    }
}

impl AsRef<str> for Identifier {
    fn as_ref(&self) -> &str {
        &self.name
    }
}

impl fmt::Display for Identifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)
    }
}

node! {
    /// A comma-separated list of names, as in `DECLARE a, b INT64`.
    list IdentifierList { Identifier },
    /// A column name, or a `**` unpack expression, in a column list such as `SELECT * EXCEPT`'s.
    enum IdentifierOrUnpack {
        Identifier(Identifier),
        Unpack(Expr),
    },
    /// The columns of a list such as `SELECT * EXCEPT`'s.
    list IdentifierOrUnpackList { IdentifierOrUnpack } as "ExpressionList",
    /// An alias introduced with or without `AS`.
    Alias { name: Identifier },
}
