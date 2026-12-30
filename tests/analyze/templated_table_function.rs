use std::sync::Arc;

use super::analyzed_against;
use bigquerysql::ast::{Query, StatementKind};
use bigquerysql::catalog::{SimpleTableValuedFunction, TableValuedFunction, TemplatedFunctionBody};
use bigquerysql::resolved::{OutputColumn, Statement};
use bigquerysql::{Result, SimpleCatalog, parse};

/// A table function whose body each call resolves for its arguments.
struct Template {
    definition: SimpleTableValuedFunction,
    source: String,
    query: Query,
}

impl TableValuedFunction for Template {
    fn definition(&self) -> &SimpleTableValuedFunction {
        &self.definition
    }

    fn templated_body(&self) -> Option<TemplatedFunctionBody<'_, Query>> {
        Some(TemplatedFunctionBody {
            source: &self.source,
            body: &self.query,
            default_project: None,
        })
    }

    fn specialize_sql_body(
        &self,
        specialized: SimpleTableValuedFunction,
        output: Vec<OutputColumn>,
    ) -> Result<Arc<dyn TableValuedFunction>> {
        assert_eq!(output.len(), specialized.output_columns.len());
        assert!(specialized.resolved_body.is_some());
        Ok(Arc::new(specialized))
    }
}

pub(crate) fn catalog() -> SimpleCatalog {
    [
        // `sq_scratch.recursion_probe` is a function of BigQuery's, which the cases measure.
        "CREATE TABLE FUNCTION sq_scratch.recursion_probe(x ANY TABLE) AS SELECT * FROM x",
        "CREATE TABLE FUNCTION d.repeat(v ANY TYPE, n INT64) AS \
         SELECT v AS a FROM UNNEST(GENERATE_ARRAY(1, n))",
        "CREATE TABLE FUNCTION d.first_letter(t ANY TABLE) AS SELECT SUBSTR(a, 1, 1) AS l FROM t",
        "CREATE TABLE FUNCTION d.as_text(t ANY TABLE) RETURNS TABLE<a STRING> AS SELECT a FROM t",
        "CREATE TABLE FUNCTION d.nested(t ANY TABLE) AS SELECT l FROM d.first_letter(TABLE t)",
        "CREATE TABLE FUNCTION d.reads_a_missing_table(v ANY TYPE) AS SELECT v AS a FROM d.gone",
        "CREATE TABLE FUNCTION d.endless(t ANY TABLE) AS SELECT * FROM d.endless(TABLE t)",
        "CREATE TABLE FUNCTION d.kept_text(v ANY TYPE) AS SELECT CAST(v AS STRING(3)) AS a",
    ]
    .into_iter()
    .fold(super::catalog(), |catalog, sql| {
        let created = analyzed_against(&super::catalog(), sql);
        let Statement::CreateTableFunction(create) = &created else {
            unreachable!("every statement creates a table function");
        };
        let StatementKind::Query(body) = parse(&create.code).expect("a query").kind else {
            unreachable!("the body of a table function is a query");
        };
        let name = create.name_path.clone();
        catalog.with_table_valued_function(Template {
            definition: SimpleTableValuedFunction::new(name, create.signature.clone()),
            source: create.code.clone(),
            query: body.query,
        })
    })
}
