use super::node::node;
use super::{Expr, Hint, Identifier, OptionsList, PathExpression};
use crate::labelled_enum::labelled_enum;

labelled_enum! {
    /// The scope keyword after `CREATE [OR REPLACE]`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum CreateScope {
        /// No scope keyword.
        Default => None,
        /// `TEMP` or `TEMPORARY`
        Temporary => Some("is_temp"),
        /// `PUBLIC`
        Public => Some("is_public"),
        /// `PRIVATE`
        Private => Some("is_private"),
    }
    pub(super) fn label(self) -> Option<&'static str>;
}

labelled_enum! {
    /// The `SQL SECURITY` of a view or procedure, or the `EXTERNAL SECURITY` of a function.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum SqlSecurity {
        /// No security clause.
        Unspecified => None,
        /// `INVOKER`
        Invoker => Some("SQL SECURITY INVOKER"),
        /// `DEFINER`
        Definer => Some("SQL SECURITY DEFINER"),
    }
    pub(super) fn label(self) -> Option<&'static str>;
}

impl SqlSecurity {
    pub(super) fn external_label(self) -> Option<&'static str> {
        match self {
            SqlSecurity::Unspecified => None,
            SqlSecurity::Invoker => Some("EXTERNAL SECURITY INVOKER"),
            SqlSecurity::Definer => Some("EXTERNAL SECURITY DEFINER"),
        }
    }
}

node! {
    /// `PARTITION BY expression, ...`, of a table or window.
    PartitionBy { hint: Option<Hint>, exprs: Vec<Expr> },
    /// `CLUSTER BY expression, ...`.
    ClusterBy { exprs: Vec<Expr> },
    /// `CREATE CONNECTION name [OPTIONS (...)]`.
    CreateConnectionStatement {
        name: PathExpression, options: Option<OptionsList>, +is_or_replace: bool,
        +is_if_not_exists: bool,
    },
    /// `WITH CONNECTION connection`.
    WithConnectionClause { connection: ConnectionClause },
    /// `CONNECTION name`, `CONNECTION DEFAULT` or `CONNECTION (key = value, ...)`.
    ConnectionClause { value: ConnectionClauseValue },
}

impl ConnectionClause {
    pub(crate) fn name(&self) -> Option<&Expr> {
        match &self.value {
            ConnectionClauseValue::Name(name) => Some(name),
            ConnectionClauseValue::Properties(_) => None,
        }
    }
}

node! {
    /// What a [`ConnectionClause`] names: a connection path or `DEFAULT`, or inline
    /// properties.
    enum ConnectionClauseValue {
        Name(Expr),
        Properties(ConnectionKeyValuePairList),
    },
    /// The `(key = value, ...)` of an inline connection.
    list ConnectionKeyValuePairList { ConnectionKeyValuePair } as "",
    /// One `key = value` of an inline connection.
    ConnectionKeyValuePair { key: Identifier, value: Expr },
}
