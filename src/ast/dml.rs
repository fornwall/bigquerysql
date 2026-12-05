use super::dump::{Dump, Dumper, node};
use super::{
    Alias, Expr, FromClause, Hint, Identifier, PathExpression, Query, SelectColumn, Statement,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node!(InsertStatement label: |n| match n.insert_mode.label() {
    Some(mode) => format!("InsertStatement(insert_mode={mode})"),
    None => "InsertStatement".to_string(),
}, {
    !target: Expr, ?hint: Hint, -insert_mode: InsertMode, ?version_aware: VersionAwareClause,
    ?columns: InsertColumnList, ?source: InsertSource, ?on_conflict: OnConflictClause,
    ?assert_rows_modified: AssertRowsModified, ?returning: ReturningClause,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum InsertMode {
        Default => None,
        Ignore => Some("IGNORE"),
        Replace => Some("REPLACE"),
        Update => Some("UPDATE"),
    }
    fn label(self) -> Option<&'static str>;
}

node!(
    enum InsertSource {
        Values(InsertValuesRowList),
        Query(Box<Query>),
    }
);

node! {
    InsertColumnList { ..items: InsertColumnItem },
    InsertColumnItem { !identifier: Identifier },
    InsertValuesRowList { ..rows: InsertValuesRow },
    InsertValuesRow { ..values: Expr },
    DeleteStatement {
        !target: Expr, ?hint: Hint, ?alias: Alias, ?version_aware: VersionAwareClause,
        ?with_offset: WithOffset, ?where_expr: Expr, ?assert_rows_modified: AssertRowsModified,
        ?returning: ReturningClause,
    },
    UpdateStatement {
        !target: Expr, ?hint: Hint, ?alias: Alias, ?version_aware: VersionAwareClause,
        ?with_offset: WithOffset, !items: UpdateItemList, ?from: FromClause, ?where_expr: Expr,
        ?assert_rows_modified: AssertRowsModified, ?returning: ReturningClause,
    },
    TruncateStatement { !target: PathExpression, ?where_expr: Expr },
    UpdateItemList { ..items: UpdateItem },
    UpdateItem { !value: UpdateItemValue },
}

node!(
    enum UpdateItemValue {
        SetValue(Box<UpdateSetValue>),
        Nested(Box<Statement>),
    }
);

node! {
    UpdateSetValue { !target: Expr, !value: Expr },
    WithOffset { ?alias: Alias },
}

node!(
    enum VersionAwareClause {
        TemporalAt(TemporalAt),
        WithTimestamp(WithTimestamp),
    }
);

node! {
    TemporalAt { !expr: Expr },
    WithTimestamp { ?alias: Alias },
    ColumnList { ..names: Identifier },
}

node!(OnConflictClause label: |n| match n.action {
    ConflictAction::Nothing => "OnConflictClause(conflict_action=NOTHING)",
    ConflictAction::Update => "OnConflictClause(conflict_action=UPDATE)",
}, {
    ?target: ConflictTarget, -action: ConflictAction, ?update_items: UpdateItemList,
    ?where_expr: Expr,
});

node!(
    enum ConflictTarget {
        Columns(ColumnList),
        Constraint(Identifier),
    }
);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictAction {
    Nothing,
    Update,
}

node!(AssertRowsModified { !value: Expr });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReturningClause {
    pub columns: Vec<SelectColumn>,
    pub select_list_span: Span,
    pub action_alias: Option<Alias>,
    pub span: Span,
}

impl Dump for ReturningClause {
    fn dump(&self, d: &mut Dumper) {
        d.line("ReturningClause", self.span);
        d.child(|d| {
            d.list_node("SelectList", self.select_list_span, &self.columns);
            d.opt(self.action_alias.as_ref());
        });
    }
}
