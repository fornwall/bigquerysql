#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::alter::if_exists_label;
use super::create::create_statement_label;
use super::dump::{Dump, Dumper, node};
use super::{AlterAction, AlterActionList, CreateScope, Expr, Identifier, PathExpression};
use crate::error::Span;

/// `CREATE [OR REPLACE] ROW ACCESS POLICY [IF NOT EXISTS] [name] ON target
/// [GRANT TO (grantee, ...)] FILTER USING (predicate)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CreateRowAccessPolicyStatement {
    pub name: Option<PathExpression>,
    pub target: PathExpression,
    pub grant_to: Option<GrantToClause>,
    pub filter_using: FilterUsingClause,
    /// Whether the optional `ACCESS` keyword is written.
    pub has_access_keyword: bool,
    pub is_or_replace: bool,
    pub is_if_not_exists: bool,
    pub span: Span,
}

impl Dump for CreateRowAccessPolicyStatement {
    fn dump(&self, d: &mut Dumper) {
        let label = create_statement_label(
            "CreateRowAccessPolicyStatement",
            CreateScope::Default,
            self.is_or_replace,
            self.is_if_not_exists,
        );
        d.line(&label, self.span);
        d.child(|d| {
            self.target.dump(d);
            d.opt(self.grant_to.as_ref());
            self.filter_using.dump(d);
            d.opt(self.name.as_ref());
        });
    }
}

node!(
    /// `ALTER ROW ACCESS POLICY [IF EXISTS] name ON target action, ...`.
    AlterRowAccessPolicyStatement
    label: |n| if_exists_label("AlterRowAccessPolicyStatement", n.is_if_exists),
    {
        !name: Identifier, !target: PathExpression, !actions: AlterActionList,
        -is_if_exists: bool,
    }
);

node! {
    /// `ALTER ALL ROW ACCESS POLICIES ON target action`.
    AlterAllRowAccessPoliciesStatement { !target: PathExpression, !action: AlterAction },
    /// `GRANT TO (grantee, ...)`, or `TO grantee, ...` when `has_grant_keyword_and_parens` is
    /// false.
    GrantToClause { !grantees: GranteeList, -has_grant_keyword_and_parens: bool },
}

node!(
    /// `REVOKE FROM (grantee, ...)`, or `REVOKE FROM ALL` when `grantees` is `None`.
    RevokeFromClause label: |n| if n.grantees.is_some() {
        "RevokeFromClause"
    } else {
        "RevokeFromClause(is_revoke_from_all)"
    }, {
        ?grantees: GranteeList,
    }
);

node! {
    /// `FILTER USING (predicate)`, or `USING (predicate)` when `has_filter_keyword` is false.
    FilterUsingClause { !predicate: Expr, -has_filter_keyword: bool },
    /// The grantees of a policy or restriction, each a string literal or parameter.
    GranteeList { ..grantees: Expr },
}
