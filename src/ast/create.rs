#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Expr, Hint, Identifier, OptionsList, PathExpression};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

pub(super) fn create_statement_modifiers(
    scope: CreateScope,
    is_or_replace: bool,
    is_if_not_exists: bool,
) -> Vec<&'static str> {
    let mut mods: Vec<&'static str> = Vec::new();
    if let Some(scope) = scope.label() {
        mods.push(scope);
    }
    if is_or_replace {
        mods.push("is_or_replace");
    }
    if is_if_not_exists {
        mods.push("is_if_not_exists");
    }
    mods
}

pub(super) fn labelled(node: &str, mods: &[&str]) -> String {
    if mods.is_empty() {
        node.to_string()
    } else {
        format!("{node}({})", mods.join(", "))
    }
}

pub(super) fn create_statement_label(
    node: &str,
    scope: CreateScope,
    is_or_replace: bool,
    is_if_not_exists: bool,
) -> String {
    let mods = create_statement_modifiers(scope, is_or_replace, is_if_not_exists);
    labelled(node, &mods)
}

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
    fn label(self) -> Option<&'static str>;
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
    PartitionBy { ?hint: Hint, ..exprs: Expr },
    /// `CLUSTER BY expression, ...`.
    ClusterBy { ..exprs: Expr },
}

node!(
    /// `CREATE CONNECTION name [OPTIONS (...)]`.
    create(Default) CreateConnectionStatement {
        !name: PathExpression, ?options: OptionsList, -is_or_replace: bool,
        -is_if_not_exists: bool,
    }
);

node! {
    /// `WITH CONNECTION connection`.
    WithConnectionClause { !connection: ConnectionClause },
    /// `CONNECTION name`, `CONNECTION DEFAULT` or `CONNECTION (key = value, ...)`.
    ConnectionClause { !value: ConnectionClauseValue },
}

impl ConnectionClause {
    pub(crate) fn name(&self) -> Option<&Expr> {
        match &self.value {
            ConnectionClauseValue::Name(name) => Some(name),
            ConnectionClauseValue::Properties(_) => None,
        }
    }
}

node!(
    /// What a [`ConnectionClause`] names: a connection path or `DEFAULT`, or inline
    /// properties.
    enum ConnectionClauseValue {
        Name(Expr),
        Properties(ConnectionKeyValuePairList),
    }
);

/// The `(key = value, ...)` of an inline connection.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConnectionKeyValuePairList {
    pub pairs: Vec<ConnectionKeyValuePair>,
    pub span: Span,
}

impl Dump for ConnectionKeyValuePairList {
    fn dump(&self, d: &mut Dumper) {
        d.each(&self.pairs);
    }
}

node!(
    /// One `key = value` of an inline connection.
    ConnectionKeyValuePair { !key: Identifier, !value: Expr }
);
