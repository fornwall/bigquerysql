#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{
    Alias, Expr, FromClause, Hint, Identifier, PathExpression, Query, SelectColumn, Statement,
    TableExpr,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node!(
    /// `INSERT [OR mode] [INTO] target [(column, ...)] {VALUES ... | query}`; `target` is a
    /// path, or a nested array path inside an `UPDATE`.
    InsertStatement label: |n| match n.insert_mode.label() {
        Some(mode) => format!("InsertStatement(insert_mode={mode})"),
        None => "InsertStatement".to_string(),
    }, {
        !target: Expr, ?hint: Hint, -insert_mode: InsertMode,
        ?version_aware: VersionAwareClause, ?columns: InsertColumnList,
        ?source: InsertSource, ?on_conflict: OnConflictClause,
        ?assert_rows_modified: AssertRowsModified, ?returning: ReturningClause,
    }
);

labelled_enum! {
    /// The `INSERT OR ...` conflict mode.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum InsertMode {
        /// Plain `INSERT`.
        Default => None,
        /// `INSERT OR IGNORE`
        Ignore => Some("IGNORE"),
        /// `INSERT OR REPLACE`
        Replace => Some("REPLACE"),
        /// `INSERT OR UPDATE`
        Update => Some("UPDATE"),
    }
    fn label(self) -> Option<&'static str>;
}

node!(
    /// The rows an [`InsertStatement`] inserts.
    enum InsertSource {
        Values(InsertValuesRowList),
        Query(Box<Query>),
    }
);

node! {
    /// The `(column, ...)` list of an `INSERT`.
    InsertColumnList { ..items: InsertColumnItem },
    /// One column of an `INSERT` column list.
    InsertColumnItem { !identifier: Identifier },
    /// `VALUES (...), ...`.
    InsertValuesRowList { ..rows: InsertValuesRow },
    /// One `(value, ...)` row of `VALUES`.
    InsertValuesRow { ..values: Expr },
    /// `DELETE [FROM] target [[AS] alias] [WITH OFFSET ...] [USING ...] WHERE condition`.
    DeleteStatement {
        !target: Expr, ?hint: Hint, ?alias: Alias, ?version_aware: VersionAwareClause,
        ?with_offset: WithOffset, ?using: DeleteUsingClause, ?where_expr: Expr,
        ?assert_rows_modified: AssertRowsModified, ?returning: ReturningClause,
    },
    /// `USING table, ...` of a `DELETE`, which BigQuery parses and refuses.
    DeleteUsingClause { !table: TableExpr },
    /// `UPDATE target [[AS] alias] SET item, ... [FROM ...] WHERE condition`.
    UpdateStatement {
        !target: Expr, ?hint: Hint, ?alias: Alias, ?version_aware: VersionAwareClause,
        ?with_offset: WithOffset, !items: UpdateItemList, ?from: FromClause,
        ?where_expr: Expr, ?assert_rows_modified: AssertRowsModified,
        ?returning: ReturningClause,
    },
    /// `TRUNCATE TABLE target [WHERE condition]`.
    TruncateStatement { !target: PathExpression, ?where_expr: Expr },
    /// The `SET` items of an `UPDATE`.
    UpdateItemList { ..items: UpdateItem },
    /// One `SET` item of an `UPDATE`.
    UpdateItem { !value: UpdateItemValue },
}

node!(
    /// An `UPDATE` item: `target = value`, or a parenthesized nested DML statement on an array
    /// field.
    enum UpdateItemValue {
        SetValue(Box<UpdateSetValue>),
        Nested(Box<Statement>),
    }
);

node! {
    /// `target = value` in `UPDATE ... SET`.
    UpdateSetValue { !target: Expr, !value: Expr },
    /// `WITH OFFSET [[AS] alias]`.
    WithOffset { ?alias: Alias },
}

node!(
    /// `AT (expression)` or `WITH TIMESTAMP [AS alias]` after a DML target.
    enum VersionAwareClause {
        TemporalAt(TemporalAt),
        WithTimestamp(WithTimestamp),
    }
);

node! {
    /// `AT (expression)` after a DML target.
    TemporalAt { !expr: Expr },
    /// `WITH TIMESTAMP [AS alias]` after a DML target.
    WithTimestamp { ?alias: Alias },
    /// A parenthesized list of column names, `(column, ...)`.
    ColumnList { ..names: Identifier },
}

node!(
    /// `ON CONFLICT [target] DO {NOTHING | UPDATE SET ... [WHERE ...]}` of an `INSERT`.
    OnConflictClause label: |n| match n.action {
        ConflictAction::Nothing => "OnConflictClause(conflict_action=NOTHING)",
        ConflictAction::Update => "OnConflictClause(conflict_action=UPDATE)",
    }, {
        ?target: ConflictTarget, -action: ConflictAction, ?update_items: UpdateItemList,
        ?where_expr: Expr,
    }
);

node!(
    /// The columns or the named constraint an `ON CONFLICT` clause applies to.
    enum ConflictTarget {
        Columns(ColumnList),
        Constraint(Identifier),
    }
);

/// What an [`OnConflictClause`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConflictAction {
    /// `DO NOTHING`
    Nothing,
    /// `DO UPDATE`
    Update,
}

node!(
    /// `ASSERT_ROWS_MODIFIED count`.
    AssertRowsModified { !value: Expr }
);

/// `THEN RETURN [WITH ACTION [AS alias]] select_list` of a DML statement.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReturningClause {
    pub columns: Vec<SelectColumn>,
    pub select_list_span: Span,
    /// The `WITH ACTION` column's alias, named `ACTION` when no alias is written.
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
