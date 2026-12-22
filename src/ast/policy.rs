use super::node::node;
use super::{Expr, PathExpression};

node! {
    /// `CREATE [OR REPLACE] ROW ACCESS POLICY [IF NOT EXISTS] [name] ON target
    /// [GRANT TO (grantee, ...)] FILTER USING (predicate)`.
    CreateRowAccessPolicyStatement {
        target: PathExpression,
        grant_to: Option<GrantToClause>,
        filter_using: FilterUsingClause,
        name: Option<PathExpression>,
        /// Whether the optional `ACCESS` keyword is written.
        -has_access_keyword: bool,
        +is_or_replace: bool,
        +is_if_not_exists: bool,
    },
    /// `GRANT TO (grantee, ...)`, or `TO grantee, ...` when `has_grant_keyword_and_parens` is
    /// false.
    GrantToClause { grantees: GranteeList, -has_grant_keyword_and_parens: bool },
    /// `FILTER USING (predicate)`, or `USING (predicate)` when `has_filter_keyword` is false.
    FilterUsingClause { predicate: Expr, -has_filter_keyword: bool },
    /// The grantees of a policy or restriction, each a string literal or parameter.
    list GranteeList { Expr },
}
