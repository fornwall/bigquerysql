use super::node::node;
use super::{GranteeList, Identifier, PathExpression};

node! {
    /// `GRANT privileges ON [object_type] target TO grantee, ...` or
    /// `REVOKE privileges ON [object_type] target FROM grantee, ...`.
    GrantOrRevokeStatement {
        /// Whether the statement is a `REVOKE`.
        -is_revoke: bool,
        privileges: Privileges, object_type: Vec<Identifier>, target: PathExpression,
        grantees: GranteeList,
    } as if *is_revoke { "RevokeStatement" } else { "GrantStatement" },
    /// The privileges of a `GRANT`, `REVOKE` or privilege restriction; empty for
    /// `ALL [PRIVILEGES]`.
    Privileges { privileges: Vec<Privilege> },
    /// One privilege, such as `SELECT` or `UPDATE (column, ...)`.
    Privilege { action: Identifier, paths: Option<PathExpressionList> },
    /// A comma-separated list of paths.
    list PathExpressionList { PathExpression },
}
