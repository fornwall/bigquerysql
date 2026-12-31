use super::*;

node! {
    /// `INSERT [OR mode] [INTO] target [(column, ...)] {VALUES ... | query}`; `target` is a
    /// path, or a nested array path inside an `UPDATE`. A `version` is `AT (...)` or
    /// `WITH TIMESTAMP`, and `returning` is `THEN RETURN`.
    InsertStatement {
        target: Expr, hint: Option<Hint>, +insert_mode: InsertMode,
        version: Option<NotSupported>, columns: Option<InsertColumnList>, source: InsertSource,
        on_conflict: Option<NotSupported>, assert_rows_modified: Option<ExprClause>,
        returning: Option<NotSupported>,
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
    InsertColumnItem { identifier: Identifier, using: Option<Box<NotSupported>> },
    /// `VALUES (...), ...`.
    list InsertValuesRowList { InsertValuesRow },
    /// One `(value, ...)` row of `VALUES`.
    InsertValuesRow { values: Vec<Expr> },
    /// The table of a `DELETE` or an `UPDATE`, or a nested array in an `UPDATE`:
    /// `path [[AS] alias] [WITH OFFSET ...]`.
    DmlTarget {
        path: Expr, hint: Option<Hint>, alias: Option<Alias>,
        version: Option<NotSupported>, with_offset: Option<WithOffset>,
    } as "",
    /// `DELETE [FROM] target [USING ...] WHERE condition`.
    DeleteStatement {
        target: DmlTarget, using: Option<NotSupported>, where_expr: Option<Expr>,
        assert_rows_modified: Option<ExprClause>, returning: Option<NotSupported>,
    },
    /// `UPDATE target SET item, ... [FROM ...] WHERE condition`.
    UpdateStatement {
        target: DmlTarget, items: UpdateItemList, from: Option<FromClause>,
        where_expr: Option<Expr>,
        assert_rows_modified: Option<ExprClause>, returning: Option<NotSupported>,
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
    /// A parenthesized list of column names, `(column, ...)`.
    list ColumnList { Identifier },
}
