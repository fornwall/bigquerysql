//! Catalogs that break the contract of the traits they implement.

use super::{analyzed_against, tree};
use crate::schema::columns;
use bigquerysql::catalog::{CatalogError, Table, VectorSearchEmbedding};
use bigquerysql::{Catalog, Column};
use std::sync::Arc;

#[derive(Clone, Debug)]
struct Broken {
    columns: Vec<Column>,
    primary_key: Vec<usize>,
    embedding_column: &'static str,
}

impl Table for Broken {
    fn name(&self) -> &str {
        "broken"
    }
    fn columns(&self) -> &[Column] {
        &self.columns
    }
    fn primary_key(&self) -> Option<&[usize]> {
        Some(&self.primary_key)
    }
    fn anonymization_user_id_column_name_path(&self) -> Option<&[String]> {
        None
    }
    fn is_partitioned(&self) -> bool {
        false
    }
    fn vector_search_embedding(
        &self,
        _source: &str,
    ) -> Result<Option<VectorSearchEmbedding>, CatalogError> {
        let embedding_column = self.embedding_column.to_owned();
        Ok(Some(VectorSearchEmbedding { embedding_column }))
    }
}

impl Catalog for Broken {
    fn find_table(&self, path: &[&str]) -> Result<Arc<dyn Table>, CatalogError> {
        match path {
            ["broken"] => Ok(Arc::new(self.clone())),
            _ => Err(CatalogError::NotFound),
        }
    }
}

fn broken(primary_key: Vec<usize>, embedding_column: &'static str) -> Broken {
    Broken {
        columns: columns("k INT64, j INT64, text STRING"),
        primary_key,
        embedding_column,
    }
}

#[test]
fn a_malformed_primary_key_stands_the_foreign_key_rule_down() {
    for key in [vec![], vec![7], vec![0, 0]] {
        for sql in [
            "CREATE TABLE t1 (a INT64, FOREIGN KEY (a) REFERENCES broken(k) NOT ENFORCED)",
            "CREATE TABLE t1 (a INT64, b INT64, \
             FOREIGN KEY (a, b) REFERENCES broken(k, j) NOT ENFORCED)",
        ] {
            analyzed_against(&broken(key.clone(), "missing"), sql);
        }
    }
}

#[test]
fn embedding_metadata_must_name_an_embedding_result_column() {
    let sql = "SELECT * FROM VECTOR_SEARCH(TABLE broken, 'text', query_value => 'hello')";
    for column in ["missing", "text"] {
        assert_eq!(
            tree(&broken(vec![0], column), sql).unwrap_err().to_string(),
            format!(
                "VECTOR_SEARCH catalog generation metadata names an absent or invalid embedding \
                 column: {column}"
            )
        );
    }
}
