#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::Expr;
use super::dump::{Dump, Dumper, node};
use std::fmt;

node!(
    /// A dotted name such as `project.dataset.table`, `t.column` or `struct_value.field`.
    PathExpression { ..names: Identifier }
);

impl PathExpression {
    /// The path as SQL, backquoting each name that needs it.
    pub fn to_sql(&self) -> String {
        crate::lexer::keyword::to_path_literal(self.names.iter().map(Identifier::as_str))
    }

    /// The names joined with `.`, unquoted, as messages quote a path.
    pub fn written_path(&self) -> Box<str> {
        self.to_string().into_boxed_str()
    }
}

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

node!(
    /// A single name, quoted or not; `name` holds it unescaped.
    Identifier label: |n| format!(
        "Identifier({})",
        crate::lexer::keyword::to_identifier_literal(&n.name)
    ), {
        -name: String,
    }
);

impl Identifier {
    /// The unescaped name.
    pub fn as_str(&self) -> &str {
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

node!(
    /// A comma-separated list of names, as in `DECLARE a, b INT64`.
    IdentifierList { ..names: Identifier }
);

node!(
    /// A column name, or a `**` unpack expression, in a column list such as `SELECT * EXCEPT`'s.
    enum IdentifierOrUnpack {
        Identifier(Identifier),
        Unpack(Expr),
    }
);

node!(
    /// An alias introduced with or without `AS`.
    Alias { !name: Identifier }
);
