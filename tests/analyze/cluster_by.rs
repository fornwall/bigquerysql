use super::{catalog, tree_with};
use bigquerysql::service::analyze_request;
use bigquerysql::{AnalyzeOptions, Error, TemporaryTableHolder, parse};

fn script_options() -> AnalyzeOptions {
    AnalyzeOptions::default().with_temporary_table_holder(TemporaryTableHolder::ScriptOrSession)
}

pub(crate) fn tree_in_a_script(sql: &str) -> Result<String, Error> {
    tree_with(&catalog(), &script_options(), sql)
}

pub(crate) fn request_tree_in_a_script(sql: &str) -> Result<String, Error> {
    request_tree(sql, &script_options())
}

pub(crate) fn request_tree(sql: &str, options: &AnalyzeOptions) -> Result<String, Error> {
    let statement = parse(sql)?;
    let analysis = analyze_request(&statement, sql, &catalog(), options)?;
    Ok(analysis.statement().debug_string())
}
