use super::node::node;
use super::{
    Alias, Expr, FromClause, Hint, Identifier, PathExpression, Query, SelectList, Statement,
    TableExpr,
};
use crate::labelled_enum::labelled_enum;

node! {
    /// `INSERT [OR mode] [INTO] target [(column, ...)] {VALUES ... | query}`; `target` is a
    /// path, or a nested array path inside an `UPDATE`.
    InsertStatement {
        target: Expr, hint: Option<Hint>, +insert_mode: InsertMode,
        version_aware: Option<VersionAwareClause>, columns: Option<InsertColumnList>,
        source: Option<InsertSource>, on_conflict: Option<OnConflictClause>,
        assert_rows_modified: Option<AssertRowsModified>, returning: Option<ReturningClause>,
    },
}

labelled_enum! {
    /// The `INSERT OR ...` conflict mode.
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
    pub(super) fn label(self) -> Option<&'static str>;
}

node! {
    /// The rows an [`InsertStatement`] inserts.
    enum InsertSource {
        Values(InsertValuesRowList),
        Query(Box<Query>),
    },
    /// The `(column, ...)` list of an `INSERT`.
    list InsertColumnList { InsertColumnItem },
    /// One column of an `INSERT` column list.
    InsertColumnItem { identifier: Identifier, using: Option<Box<InsertColumnUsingClause>> },
    /// `USING {FUNCTION function | lambda} [DEFAULT expression]` of a column, which BigQuery
    /// parses but does not support.
    InsertColumnUsingClause { function: Expr, default: Option<Expr> },
    /// `VALUES (...), ...`.
    list InsertValuesRowList { InsertValuesRow },
    /// One `(value, ...)` row of `VALUES`.
    InsertValuesRow { values: Vec<Expr> },
    /// `DELETE [FROM] target [[AS] alias] [WITH OFFSET ...] [USING ...] WHERE condition`.
    DeleteStatement {
        target: Expr, hint: Option<Hint>, alias: Option<Alias>,
        version_aware: Option<VersionAwareClause>, with_offset: Option<WithOffset>,
        using: Option<DeleteUsingClause>, where_expr: Option<Expr>,
        assert_rows_modified: Option<AssertRowsModified>, returning: Option<ReturningClause>,
    },
    /// `USING table, ...` of a `DELETE`, which BigQuery parses but does not support.
    DeleteUsingClause { table: TableExpr },
    /// `UPDATE target [[AS] alias] SET item, ... [FROM ...] WHERE condition`.
    UpdateStatement {
        target: Expr, hint: Option<Hint>, alias: Option<Alias>,
        version_aware: Option<VersionAwareClause>, with_offset: Option<WithOffset>,
        items: UpdateItemList, from: Option<FromClause>, where_expr: Option<Expr>,
        assert_rows_modified: Option<AssertRowsModified>, returning: Option<ReturningClause>,
    },
    /// `TRUNCATE TABLE target [WHERE condition]`.
    TruncateStatement { target: PathExpression, where_expr: Option<Expr> },
    /// The `SET` items of an `UPDATE`.
    list UpdateItemList { UpdateItem },
    /// One `SET` item of an `UPDATE`.
    UpdateItem { value: UpdateItemValue },
    /// An `UPDATE` item: `target = value`, or a parenthesized nested DML statement on an array
    /// field.
    enum UpdateItemValue {
        SetValue(Box<UpdateSetValue>),
        Nested(Box<Statement>),
    },
    /// `target = value` in `UPDATE ... SET`.
    UpdateSetValue { target: Expr, value: Expr },
    /// `WITH OFFSET [[AS] alias]`.
    WithOffset { alias: Option<Alias> },
    /// `AT (expression)` or `WITH TIMESTAMP [AS alias]` after a DML target.
    enum VersionAwareClause {
        TemporalAt(TemporalAt),
        WithTimestamp(WithTimestamp),
    },
    /// `AT (expression)` after a DML target.
    TemporalAt { expr: Expr },
    /// `WITH TIMESTAMP [AS alias]` after a DML target.
    WithTimestamp { alias: Option<Alias> },
    /// A parenthesized list of column names, `(column, ...)`.
    list ColumnList { Identifier },
    /// `ON CONFLICT [target] DO {NOTHING | UPDATE SET ... [WHERE ...]}` of an `INSERT`.
    OnConflictClause {
        target: Option<ConflictTarget>, +action: ConflictAction,
        update_items: Option<UpdateItemList>, where_expr: Option<Expr>,
    },
    /// The columns or the named constraint an `ON CONFLICT` clause applies to.
    enum ConflictTarget {
        Columns(ColumnList),
        Constraint(Identifier),
    },
}

labelled_enum! {
    /// What an [`OnConflictClause`] does.
    pub enum ConflictAction {
        /// `DO NOTHING`
        Nothing => "NOTHING",
        /// `DO UPDATE`
        Update => "UPDATE",
    }
    pub(super) fn label(self) -> &'static str;
}

node! {
    /// `ASSERT_ROWS_MODIFIED count`.
    AssertRowsModified { value: Expr },
    /// `THEN RETURN [WITH ACTION [AS alias]] select_list` of a DML statement.
    ReturningClause {
        select_list: SelectList,
        /// The `WITH ACTION` column's alias, named `ACTION` when no alias is written.
        action_alias: Option<Alias>,
    },
}
