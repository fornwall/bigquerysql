//! Catalogs that break the contract of the traits they implement.

use super::tree;
use crate::schema::columns;
use bigquerysql::catalog::{CatalogError, Table, VectorSearchEmbedding};
use bigquerysql::{Catalog, Column};
use std::sync::Arc;

#[derive(Clone, Debug)]
struct Broken {
    columns: Vec<Column>,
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
        None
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

fn broken(embedding_column: &'static str) -> Broken {
    Broken {
        columns: columns("text STRING"),
        embedding_column,
    }
}

#[test]
fn embedding_metadata_must_name_an_embedding_result_column() {
    let sql = "SELECT * FROM VECTOR_SEARCH(TABLE broken, 'text', query_value => 'hello')";
    for column in ["missing", "text"] {
        assert_eq!(
            tree(&broken(column), sql).unwrap_err().to_string(),
            format!(
                "VECTOR_SEARCH catalog generation metadata names an absent or invalid embedding \
                 column: {column}"
            )
        );
    }
}
