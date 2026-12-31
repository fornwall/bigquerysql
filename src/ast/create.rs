use super::*;

labelled_enum! {
    /// The scope keyword after `CREATE [OR REPLACE]`.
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

/// The words of a `CREATE` statement around the kind of its object: `CREATE [OR REPLACE] [TEMP]
/// kind [IF NOT EXISTS]`.
#[derive(Debug, Clone, Copy)]
pub struct CreateHead {
    /// `CREATE`
    pub start: Span,
    /// The scope keyword.
    pub scope: CreateScope,
    /// `OR REPLACE`
    pub is_or_replace: bool,
    /// `IF NOT EXISTS`
    pub is_if_not_exists: bool,
}

impl CreateHead {
    /// Whether the statement creates a temporary object.
    pub fn is_temporary(self) -> bool {
        self.scope == CreateScope::Temporary
    }
}

labelled_enum! {
    /// The `SQL SECURITY` of a view or procedure, or the `EXTERNAL SECURITY` of a function.
    pub enum SqlSecurity {
        /// No security clause.
        Unspecified => None,
        /// `INVOKER`
        Invoker => Some("SQL SECURITY INVOKER"),
        /// `DEFINER`
        Definer => Some("SQL SECURITY DEFINER"),
    }
    pub fn label(self) -> Option<&'static str>;
}

node! {
    /// `PARTITION BY expression, ...`, of a table or window.
    PartitionBy { hint: Option<Hint>, exprs: Vec<Expr> },
    /// `CLUSTER BY expression, ...`.
    ClusterBy { exprs: Vec<Expr> },
    /// `CREATE CONNECTION name [OPTIONS (...)]`.
    CreateConnectionStatement {
        name: PathExpression, options: Option<OptionsList>, +head: CreateHead,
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
