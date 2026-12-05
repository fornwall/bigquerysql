use super::dump::{Dump, Dumper, node};
use super::{Alias, ColumnList, Expr, InsertValuesRow, PathExpression, TableExpr, UpdateItemList};
use crate::labelled_enum::labelled_enum;

node! {
    MergeStatement {
        !target: PathExpression, ?alias: Alias, !source: TableExpr, !on: Expr,
        !when_clauses: MergeWhenClauseList,
    },
    MergeWhenClauseList { ..clauses: MergeWhenClause },
}

node!(MergeWhenClause label: |n| format!("MergeWhenClause(match_type={})", n.match_type.label()), {
    -match_type: MergeMatchType, ?condition: Expr, !action: MergeAction,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum MergeMatchType {
        Matched => "MATCHED",
        NotMatchedByTarget => "NOT_MATCHED_BY_TARGET",
        NotMatchedBySource => "NOT_MATCHED_BY_SOURCE",
    }
    fn label(self) -> &'static str;
}

node!(MergeAction label: |n| format!("MergeAction({})", n.kind.label()), {
    !kind: {MergeActionKind},
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MergeActionKind {
    Insert {
        columns: Option<ColumnList>,
        row: InsertValuesRow,
    },
    Update(UpdateItemList),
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
