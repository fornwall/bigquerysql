use super::alter::if_exists_label;
use super::create::create_statement_label;
use super::dump::{Dump, Dumper, node};
use super::{AlterAction, AlterActionList, CreateScope, Expr, Identifier, PathExpression};
use crate::error::Span;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CreateRowAccessPolicyStatement {
    pub name: Option<PathExpression>,
    pub target: PathExpression,
    pub grant_to: Option<GrantToClause>,
    pub filter_using: FilterUsingClause,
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

node!(AlterRowAccessPolicyStatement
    label: |n| if_exists_label("AlterRowAccessPolicyStatement", n.is_if_exists),
    {
        !name: Identifier, !target: PathExpression, !actions: AlterActionList,
        -is_if_exists: bool,
    }
);

node! {
    AlterAllRowAccessPoliciesStatement { !target: PathExpression, !action: AlterAction },
    GrantToClause { !grantees: GranteeList, -has_grant_keyword_and_parens: bool },
}

node!(RevokeFromClause label: |n| if n.grantees.is_some() {
    "RevokeFromClause"
} else {
    "RevokeFromClause(is_revoke_from_all)"
}, {
    ?grantees: GranteeList,
});

node! {
    FilterUsingClause { !predicate: Expr, -has_filter_keyword: bool },
    GranteeList { ..grantees: Expr },
}
