use super::alter::if_exists_label;
use super::dump::{Dump, Dumper, node};
use super::{AlterActionList, Expr, Identifier, OptionsList, PathExpression};

node!(create CreateEntityStatement {
    !entity_type: Identifier, !name: PathExpression, ?options: OptionsList, ?body: Expr,
    ?with_condition: WithConditionClause, -scope: super::CreateScope, -is_or_replace: bool,
    -is_if_not_exists: bool,
});

node!(WithConditionClause { !condition: Expr });

node!(AlterEntityStatement label: |n| if_exists_label("AlterEntityStatement", n.is_if_exists), {
    !entity_type: Identifier, ?name: PathExpression, !actions: AlterActionList, -is_if_exists: bool,
});

node!(DropEntityStatement label: |n| if_exists_label("DropEntityStatement", n.is_if_exists), {
    !entity_type: Identifier, !name: PathExpression, -is_if_exists: bool,
});
