#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::alter::if_exists_label;
use super::dump::{Dump, Dumper, node};
use super::{AlterActionList, Expr, Identifier, OptionsList, PathExpression};

node!(
    /// `CREATE entity_type name ...` for an object kind without dedicated syntax, such as
    /// `CREATE RESERVATION`.
    create CreateEntityStatement {
        !entity_type: Identifier, !name: PathExpression, ?options: OptionsList, ?body: Expr,
        ?with_condition: WithConditionClause, -scope: super::CreateScope, -is_or_replace: bool,
        -is_if_not_exists: bool,
    }
);

node!(
    /// `WITH CONDITION (condition)`.
    WithConditionClause { !condition: Expr }
);

node!(
    /// `ALTER entity_type [IF EXISTS] name action, ...` for a generic object kind.
    AlterEntityStatement label: |n| if_exists_label("AlterEntityStatement", n.is_if_exists), {
        !entity_type: Identifier, ?name: PathExpression, !actions: AlterActionList,
        -is_if_exists: bool,
    }
);

node!(
    /// `DROP entity_type [IF EXISTS] name` for a generic object kind.
    DropEntityStatement label: |n| if_exists_label("DropEntityStatement", n.is_if_exists), {
        !entity_type: Identifier, !name: PathExpression, -is_if_exists: bool,
    }
);
