use super::dump::{Dump, Dumper, node};
use super::{ColumnList, OptionsList, PathExpression};

node! {
    AnalyzeStatement { ?options: OptionsList, ?tables: TableAndColumnInfoList },
    TableAndColumnInfoList { ..entries: TableAndColumnInfo },
    TableAndColumnInfo { !table: PathExpression, ?columns: ColumnList },
}
