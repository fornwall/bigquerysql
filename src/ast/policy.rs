use super::node::node;
use super::{AlterAction, AlterActionList, Expr, Identifier, PathExpression};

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
    /// `ALTER ROW ACCESS POLICY [IF EXISTS] name ON target action, ...`.
    AlterRowAccessPolicyStatement {
        name: Identifier, target: PathExpression, actions: AlterActionList, +is_if_exists: bool,
    },
    /// `ALTER ALL ROW ACCESS POLICIES ON target action`.
    AlterAllRowAccessPoliciesStatement { target: PathExpression, action: AlterAction },
    /// `GRANT TO (grantee, ...)`, or `TO grantee, ...` when `has_grant_keyword_and_parens` is
    /// false.
    GrantToClause { grantees: GranteeList, -has_grant_keyword_and_parens: bool },
    /// `REVOKE FROM (grantee, ...)`, or `REVOKE FROM ALL` when `grantees` is `None`.
    RevokeFromClause { grantees: Option<GranteeList> } as match grantees {
        Some(_) => "RevokeFromClause",
        None => "RevokeFromClause(is_revoke_from_all)",
    },
    /// `FILTER USING (predicate)`, or `USING (predicate)` when `has_filter_keyword` is false.
    FilterUsingClause { predicate: Expr, -has_filter_keyword: bool },
    /// The grantees of a policy or restriction, each a string literal or parameter.
    list GranteeList { Expr },
}
