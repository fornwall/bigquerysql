use super::node::{Kind as _, node};
use super::{
    Alias, AtVersionClause, ColumnList, Expr, InsertValuesRow, PathExpression, TableExpr,
    UpdateItemList,
};
use crate::labelled_enum::labelled_enum;

node! {
    /// `MERGE [INTO] target [AT (...)] [AS alias] USING source ON condition WHEN ...`, of which
    /// BigQuery does not support `AT`.
    MergeStatement {
        target: PathExpression, at_version: Option<AtVersionClause>, alias: Option<Alias>,
        source: TableExpr, on: Expr, when_clauses: MergeWhenClauseList,
    },
    /// The `WHEN` clauses of a `MERGE` statement, in source order.
    list MergeWhenClauseList { MergeWhenClause },
    /// `WHEN [NOT] MATCHED [BY TARGET | BY SOURCE] [AND condition] THEN action`.
    MergeWhenClause { +match_type: MergeMatchType, condition: Option<Expr>, action: MergeAction },
}

labelled_enum! {
    /// Which rows a [`MergeWhenClause`] applies to.
    pub enum MergeMatchType {
        /// `WHEN MATCHED`
        Matched => "MATCHED",
        /// `WHEN NOT MATCHED [BY TARGET]`
        NotMatchedByTarget => "NOT_MATCHED_BY_TARGET",
        /// `WHEN NOT MATCHED BY SOURCE`
        NotMatchedBySource => "NOT_MATCHED_BY_SOURCE",
    }
    pub fn label(self) -> &'static str;
}

node! {
    /// The `INSERT`, `UPDATE SET` or `DELETE` action of a `MERGE` clause.
    MergeAction { kind: MergeActionKind } as format!("MergeAction({})", kind.name()),
    /// What a [`MergeAction`] does.
    kind MergeActionKind {
        /// `INSERT [(column, ...)] VALUES (...)`, or `INSERT ROW` with no values in `row`.
        Insert {
            columns: Option<ColumnList>,
            row: InsertValuesRow,
        } as "INSERT",
        /// `UPDATE SET item, ...`.
        Update(UpdateItemList) as "UPDATE",
        /// `DELETE`.
        Delete as "DELETE",
    },
}
