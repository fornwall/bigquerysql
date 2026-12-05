use super::{ACCEPTED_OUTRIGHT, assert_replies_against};
use bigquerysql::{Column, SimpleCatalog, SimpleTable, Type, types::StructField};

fn embedding_result() -> Type {
    Type::Struct(
        vec![
            StructField::named("result", Type::Array(Type::Float64.into())),
            StructField::named("status", Type::String),
        ]
        .into(),
    )
}

#[test]
fn vector_search_resolves_generated_embedding_query_shapes() {
    let catalog = SimpleCatalog::new().with_table(
        SimpleTable::new(
            "documents",
            vec![
                Column::new("text", Type::String),
                Column::new("embedding", embedding_result()),
            ],
        )
        .with_vector_search_embedding("text", "embedding"),
    );
    assert_replies_against(
        &catalog,
        &[
            (
                "SELECT base.text, distance FROM VECTOR_SEARCH(TABLE documents, 'text', query_value => 'hello')",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT base.text, distance FROM VECTOR_SEARCH(TABLE documents, 'text', query_value => [1.0])",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT query.text, base.text, distance FROM VECTOR_SEARCH(TABLE documents, 'text', (SELECT 'hello' AS text))",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT query.prompt, base.text, distance FROM VECTOR_SEARCH(TABLE documents, 'text', (SELECT 'hello' AS prompt), query_column_to_search => 'prompt')",
                ACCEPTED_OUTRIGHT,
            ),
        ],
        super::message,
    );
}

#[test]
fn external_object_metadata_resolves_the_original_schema_and_signed_url() {
    let catalog = SimpleCatalog::new().with_table(
        SimpleTable::new(
            "objects",
            vec![
                Column::new("uri", Type::String),
                Column::new("size", Type::Int64),
            ],
        )
        .external_object_table(),
    );
    assert_replies_against(
        &catalog,
        &[(
            "SELECT uri, size, signed_url FROM EXTERNAL_OBJECT_TRANSFORM(TABLE objects, ['SIGNED_URL'])",
            ACCEPTED_OUTRIGHT,
        )],
        super::message,
    );
}

#[derive(Debug)]
struct InconsistentGeneration {
    columns: Vec<Column>,
    target: String,
}

impl bigquerysql::catalog::Table for InconsistentGeneration {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn name(&self) -> &str {
        "documents"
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
    ) -> Result<
        Option<bigquerysql::catalog::VectorSearchEmbedding>,
        bigquerysql::catalog::CatalogError,
    > {
        Ok(Some(bigquerysql::catalog::VectorSearchEmbedding {
            embedding_column: self.target.clone(),
        }))
    }
}

struct InconsistentCatalog(std::sync::Arc<InconsistentGeneration>);

impl super::catalog_stub::CatalogAnswers for InconsistentCatalog {
    fn unanswered(&self, _path: &[&str]) -> bigquerysql::catalog::CatalogError {
        bigquerysql::catalog::CatalogError::NotFound
    }
    fn find_table(
        &self,
        _path: &[&str],
    ) -> Result<std::sync::Arc<dyn bigquerysql::catalog::Table>, bigquerysql::catalog::CatalogError>
    {
        Ok(self.0.clone())
    }
}

#[test]
fn embedding_metadata_must_name_an_embedding_result_column() {
    for target in ["missing", "text"] {
        let table = InconsistentGeneration {
            columns: vec![Column::new("text", Type::String)],
            target: target.to_owned(),
        };
        let catalog =
            super::catalog_stub::StubCatalog(InconsistentCatalog(std::sync::Arc::new(table)));
        assert_replies_against(
            &catalog,
            &[(
                "SELECT * FROM VECTOR_SEARCH(TABLE documents, 'text', query_value => 'hello')",
                format!(
                    "VECTOR_SEARCH catalog generation metadata names an absent or invalid \
                     embedding column: {target}"
                )
                .as_str(),
            )],
            super::message,
        );
    }
}
