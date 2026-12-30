use super::cluster_by::{request_tree_against, script_options};
use super::script::dry_run_against;
use bigquerysql::catalog::CatalogError;
use bigquerysql::service::script::check_script_step;
use bigquerysql::{Catalog, Error, parse};

/// Has no dataset but `ds`.
struct Procedures;

impl Catalog for Procedures {
    fn check_dataset_of_created(&self, name_path: &[&str]) -> Result<(), CatalogError> {
        match name_path {
            ["ds", _] => Ok(()),
            _ => Err(CatalogError::Failed(
                "the dataset does not exist".to_owned().into(),
            )),
        }
    }
}

pub(crate) fn tree(sql: &str) -> Result<String, Error> {
    dry_run_against(&Procedures, sql)
}

/// As [`tree`] for a step of a script.
pub(crate) fn tree_in_a_script(sql: &str) -> Result<String, Error> {
    check_script_step(&parse(sql)?, sql)?;
    request_tree_against(&Procedures, sql, &script_options())
}
