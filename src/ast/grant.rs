use super::alter::if_exists_label;
use super::dump::{Dump, Dumper, node};
use super::{AlterActionList, GranteeList, Identifier, PathExpression};

node!(create(Default) CreatePrivilegeRestrictionStatement {
    !privileges: Privileges, !object_type: Identifier, !name: PathExpression,
    ?restrict_to: RestrictToClause, -is_or_replace: bool, -is_if_not_exists: bool,
});

node!(AlterPrivilegeRestrictionStatement
    label: |n| if_exists_label("AlterPrivilegeRestrictionStatement", n.is_if_exists),
    {
        !privileges: Privileges, !object_type: Identifier, !name: PathExpression,
        !actions: AlterActionList, -is_if_exists: bool,
    }
);

node! {
    RestrictToClause { !restrictees: GranteeList },
    AddToRestricteeListClause { -is_if_not_exists: bool, !restrictees: GranteeList },
    RemoveFromRestricteeListClause { -is_if_exists: bool, !restrictees: GranteeList },
    GrantStatement {
        !privileges: Privileges, ..object_type: Identifier, !target: PathExpression,
        !grantees: GranteeList,
    },
    RevokeStatement {
        !privileges: Privileges, ..object_type: Identifier, !target: PathExpression,
        !grantees: GranteeList,
    },
    Privileges { ..privileges: Privilege },
    Privilege { !action: Identifier, ?paths: PathExpressionList },
    PathExpressionList { ..paths: PathExpression },
}
