use super::Expr;
use super::dump::{Dump, Dumper, node};
use std::fmt;

node!(PathExpression { ..names: Identifier });

impl PathExpression {
    pub fn to_sql(&self) -> String {
        crate::lexer::keyword::to_path_literal(self.names.iter().map(Identifier::as_str))
    }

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

node!(Identifier label: |n| format!(
    "Identifier({})",
    crate::lexer::keyword::to_identifier_literal(&n.name)
), {
    -name: String,
});

impl Identifier {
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

node!(IdentifierList { ..names: Identifier });

node!(
    enum IdentifierOrUnpack {
        Identifier(Identifier),
        Unpack(Expr),
    }
);

node!(Alias { !name: Identifier });
