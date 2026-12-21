use super::node::node;
use super::{ColumnList, OptionsList, PathExpression};

node! {
    /// `ANALYZE [OPTIONS (...)] [table [(column, ...)], ...]`.
    AnalyzeStatement { options: Option<OptionsList>, tables: Option<TableAndColumnInfoList> },
    /// The tables an `ANALYZE` statement names.
    list TableAndColumnInfoList { TableAndColumnInfo },
    /// One `ANALYZE` table, optionally limited to some columns.
    TableAndColumnInfo { table: PathExpression, columns: Option<ColumnList> },
}
