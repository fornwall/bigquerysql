use super::{catalog, tree_with};
use bigquerysql::{AnalyzeOptions, Error, TemporaryTableHolder};

pub(crate) fn tree_in_a_script(sql: &str) -> Result<String, Error> {
    let options = AnalyzeOptions::default()
        .with_temporary_table_holder(TemporaryTableHolder::ScriptOrSession);
    tree_with(&catalog(), &options, sql)
}
