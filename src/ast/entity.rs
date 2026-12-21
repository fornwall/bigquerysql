use super::node::node;
use super::{AlterActionList, Expr, Identifier, OptionsList, PathExpression};

node! {
    /// `CREATE entity_type name ...` for an object kind without dedicated syntax, such as
    /// `CREATE RESERVATION`.
    CreateEntityStatement {
        entity_type: Identifier, name: PathExpression, options: Option<OptionsList>,
        body: Option<Expr>, with_condition: Option<WithConditionClause>,
        +scope: super::CreateScope, +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `WITH CONDITION (condition)`.
    WithConditionClause { condition: Expr },
    /// `ALTER entity_type [IF EXISTS] name action, ...` for a generic object kind.
    AlterEntityStatement {
        entity_type: Identifier, name: Option<PathExpression>, actions: AlterActionList,
        +is_if_exists: bool,
    },
    /// `DROP entity_type [IF EXISTS] name` for a generic object kind.
    DropEntityStatement { entity_type: Identifier, name: PathExpression, +is_if_exists: bool },
}
