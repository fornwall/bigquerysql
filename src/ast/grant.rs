use super::node::node;
use super::{GranteeList, Identifier, PathExpression};

node! {
    /// `GRANT privileges ON [object_type] target TO grantee, ...`.
    GrantStatement {
        privileges: Privileges, object_type: Vec<Identifier>, target: PathExpression,
        grantees: GranteeList,
    },
    /// `REVOKE privileges ON [object_type] target FROM grantee, ...`.
    RevokeStatement {
        privileges: Privileges, object_type: Vec<Identifier>, target: PathExpression,
        grantees: GranteeList,
    },
    /// The privileges of a `GRANT`, `REVOKE` or privilege restriction; empty for
    /// `ALL [PRIVILEGES]`.
    Privileges { privileges: Vec<Privilege> },
    /// One privilege, such as `SELECT` or `UPDATE (column, ...)`.
    Privilege { action: Identifier, paths: Option<PathExpressionList> },
    /// A comma-separated list of paths.
    list PathExpressionList { PathExpression },
}
