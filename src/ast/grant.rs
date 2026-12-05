#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::alter::if_exists_label;
use super::dump::{Dump, Dumper, node};
use super::{AlterActionList, GranteeList, Identifier, PathExpression};

node!(
    /// `CREATE PRIVILEGE RESTRICTION ON privileges ON object_type name [RESTRICT TO (...)]`.
    create(Default) CreatePrivilegeRestrictionStatement {
        !privileges: Privileges, !object_type: Identifier, !name: PathExpression,
        ?restrict_to: RestrictToClause, -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node!(
    /// `ALTER PRIVILEGE RESTRICTION [IF EXISTS] ON privileges ON object_type name action, ...`.
    AlterPrivilegeRestrictionStatement
    label: |n| if_exists_label("AlterPrivilegeRestrictionStatement", n.is_if_exists),
    {
        !privileges: Privileges, !object_type: Identifier, !name: PathExpression,
        !actions: AlterActionList, -is_if_exists: bool,
    }
);

node! {
    /// `RESTRICT TO (grantee, ...)`.
    RestrictToClause { !restrictees: GranteeList },
    /// `ADD [IF NOT EXISTS] (grantee, ...)` to a restriction or row access policy.
    AddToRestricteeListClause { -is_if_not_exists: bool, !restrictees: GranteeList },
    /// `REMOVE [IF EXISTS] (grantee, ...)` from a restriction or row access policy.
    RemoveFromRestricteeListClause { -is_if_exists: bool, !restrictees: GranteeList },
    /// `GRANT privileges ON [object_type] target TO grantee, ...`.
    GrantStatement {
        !privileges: Privileges, ..object_type: Identifier, !target: PathExpression,
        !grantees: GranteeList,
    },
    /// `REVOKE privileges ON [object_type] target FROM grantee, ...`.
    RevokeStatement {
        !privileges: Privileges, ..object_type: Identifier, !target: PathExpression,
        !grantees: GranteeList,
    },
    /// The privileges of a `GRANT`, `REVOKE` or privilege restriction; empty for
    /// `ALL [PRIVILEGES]`.
    Privileges { ..privileges: Privilege },
    /// One privilege, such as `SELECT` or `UPDATE (column, ...)`.
    Privilege { !action: Identifier, ?paths: PathExpressionList },
    /// A comma-separated list of paths.
    PathExpressionList { ..paths: PathExpression },
}
