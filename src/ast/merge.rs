#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Alias, ColumnList, Expr, InsertValuesRow, PathExpression, TableExpr, UpdateItemList};
use crate::labelled_enum::labelled_enum;

node! {
    /// `MERGE [INTO] target [AS alias] USING source ON condition WHEN ...`.
    MergeStatement {
        !target: PathExpression, ?alias: Alias, !source: TableExpr, !on: Expr,
        !when_clauses: MergeWhenClauseList,
    },
    /// The `WHEN` clauses of a `MERGE` statement, in written order.
    MergeWhenClauseList { ..clauses: MergeWhenClause },
}

node!(
    /// `WHEN [NOT] MATCHED [BY TARGET | BY SOURCE] [AND condition] THEN action`.
    MergeWhenClause
    label: |n| format!("MergeWhenClause(match_type={})", n.match_type.label()), {
        -match_type: MergeMatchType, ?condition: Expr, !action: MergeAction,
    }
);

labelled_enum! {
    /// Which rows a [`MergeWhenClause`] applies to.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum MergeMatchType {
        /// `WHEN MATCHED`
        Matched => "MATCHED",
        /// `WHEN NOT MATCHED [BY TARGET]`
        NotMatchedByTarget => "NOT_MATCHED_BY_TARGET",
        /// `WHEN NOT MATCHED BY SOURCE`
        NotMatchedBySource => "NOT_MATCHED_BY_SOURCE",
    }
    fn label(self) -> &'static str;
}

node!(
    /// The `INSERT`, `UPDATE SET` or `DELETE` action of a `MERGE` clause.
    MergeAction label: |n| format!("MergeAction({})", n.kind.label()), {
        !kind: {MergeActionKind},
    }
);

/// What a [`MergeAction`] does.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MergeActionKind {
    /// `INSERT [(column, ...)] VALUES (...)`, or `INSERT ROW` with no values in `row`.
    Insert {
        columns: Option<ColumnList>,
        row: InsertValuesRow,
    },
    /// `UPDATE SET item, ...`.
    Update(UpdateItemList),
    /// `DELETE`.
    Delete,
}

impl Dump for MergeActionKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            MergeActionKind::Insert { columns, row } => {
                d.opt(columns.as_ref());
                row.dump(d);
            }
            MergeActionKind::Update(items) => items.dump(d),
            MergeActionKind::Delete => {}
        }
    }
}

impl MergeActionKind {
    fn label(&self) -> &'static str {
        match self {
            MergeActionKind::Insert { .. } => "INSERT",
            MergeActionKind::Update(_) => "UPDATE",
            MergeActionKind::Delete => "DELETE",
        }
    }
}
