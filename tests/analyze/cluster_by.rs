use super::{catalog, tree_with};
use bigquerysql::service::{Request, check_dry_run_names};
use bigquerysql::{AnalyzeOptions, Catalog, Error, parse};

pub(crate) fn script_options() -> AnalyzeOptions {
    AnalyzeOptions {
        in_script_or_session: true,
        ..AnalyzeOptions::default()
    }
}

pub(crate) fn tree_in_a_script(sql: &str) -> Result<String, Error> {
    tree_with(&catalog(), &script_options(), sql)
}

pub(crate) fn request_tree_in_a_script(sql: &str) -> Result<String, Error> {
    request_tree(sql, &script_options())
}

pub(crate) fn dry_run_tree(sql: &str) -> Result<String, Error> {
    let statement = parse(sql)?;
    let analysis =
        Request::new(&statement, sql, &catalog(), &AnalyzeOptions::default()).analyze()?;
    check_dry_run_names(analysis.statement())?;
    Ok(analysis.statement().debug_string())
}

pub(crate) fn request_tree(sql: &str, options: &AnalyzeOptions) -> Result<String, Error> {
    request_tree_against(&catalog(), sql, options)
}

pub(crate) fn request_tree_against(
    catalog: &dyn Catalog,
    sql: &str,
    options: &AnalyzeOptions,
) -> Result<String, Error> {
    let statement = parse(sql)?;
    let analysis = Request::new(&statement, sql, catalog, options).analyze()?;
    Ok(analysis.statement().debug_string())
}
