use super::node::node;
use super::{AlterActionList, GranteeList, Identifier, PathExpression};

node! {
    /// `CREATE PRIVILEGE RESTRICTION ON privileges ON object_type name [RESTRICT TO (...)]`.
    CreatePrivilegeRestrictionStatement {
        privileges: Privileges, object_type: Identifier, name: PathExpression,
        restrict_to: Option<RestrictToClause>, +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `ALTER PRIVILEGE RESTRICTION [IF EXISTS] ON privileges ON object_type name action, ...`.
    AlterPrivilegeRestrictionStatement {
        privileges: Privileges, object_type: Identifier, name: PathExpression,
        actions: AlterActionList, +is_if_exists: bool,
    },
    /// `RESTRICT TO (grantee, ...)`.
    RestrictToClause { restrictees: GranteeList },
    /// `ADD [IF NOT EXISTS] (grantee, ...)` to a restriction or row access policy.
    AddToRestricteeListClause { -is_if_not_exists: bool, restrictees: GranteeList },
    /// `REMOVE [IF EXISTS] (grantee, ...)` from a restriction or row access policy.
    RemoveFromRestricteeListClause { -is_if_exists: bool, restrictees: GranteeList },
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
