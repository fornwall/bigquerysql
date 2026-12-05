#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{ColumnList, OptionsList, PathExpression};

node! {
    /// `ANALYZE [OPTIONS (...)] [table [(column, ...)], ...]`.
    AnalyzeStatement { ?options: OptionsList, ?tables: TableAndColumnInfoList },
    /// The tables an `ANALYZE` statement names.
    TableAndColumnInfoList { ..entries: TableAndColumnInfo },
    /// One `ANALYZE` table, optionally limited to some columns.
    TableAndColumnInfo { !table: PathExpression, ?columns: ColumnList },
}
