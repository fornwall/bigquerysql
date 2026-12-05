use bigquerysql::resolved as r;
use bigquerysql::resolved::visit::{Node, NodeMut, Visitable, VisitableMut};
use bigquerysql::{
    AnalyzeOptions, Column, QueryParameters, Type, analyze_with, catalog::CatalogError,
};

use super::catalog_stub::{CatalogAnswers, StubCatalog};
use super::{analyzed_against, assert_well_formed};

struct ExternalSchema;

impl CatalogAnswers for ExternalSchema {
    fn unanswered(&self, _path: &[&str]) -> CatalogError {
        CatalogError::NotFound
    }

    fn resolve_external_query(
        &self,
        connection_id: &r::Expr,
        query: &r::Expr,
        options: Option<&r::Expr>,
    ) -> Result<Vec<Column>, CatalogError> {
        assert_eq!(string_value(connection_id), "project.us.connection");
        assert_eq!(
            string_value(query),
            "SELECT remote_integer FROM remote_table"
        );
        assert_eq!(
            options.map(string_value),
            Some("{\"default_type_for_decimal_columns\":\"numeric\"}")
        );
        Ok(vec![Column::new("remote_integer", Type::Int64)])
    }
}

fn string_value(expr: &r::Expr) -> &str {
    match expr {
        r::Expr::Literal {
            value: r::Value::String(value),
            ..
        } => value,
        other => panic!("expected a string literal, got {other:?}"),
    }
}

#[test]
fn the_external_schema_provider_receives_the_arguments_and_owns_the_schema() {
    let statement = analyzed_against(
        &StubCatalog(ExternalSchema),
        "SELECT remote_integer FROM EXTERNAL_QUERY('project.us.connection', \
         'SELECT remote_integer FROM remote_table', \
         '{\"default_type_for_decimal_columns\":\"numeric\"}')",
    );
    let scan = statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::Tvf(scan)) => Some(scan),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        scan.tvf,
        r::TableValuedFunctionIdentity::Builtin(r::BuiltinTableValuedFunction::ExternalQuery)
    );
    assert_eq!(
        scan.signature.result_schema,
        vec![Column::new("remote_integer", Type::Int64)]
    );
    assert_eq!(scan.column_list[0].ty, Type::Int64);
}

struct ParameterSchema;

impl CatalogAnswers for ParameterSchema {
    fn unanswered(&self, _path: &[&str]) -> CatalogError {
        CatalogError::NotFound
    }

    fn resolve_external_query(
        &self,
        connection_id: &r::Expr,
        query: &r::Expr,
        options: Option<&r::Expr>,
    ) -> Result<Vec<Column>, CatalogError> {
        assert!(matches!(connection_id, r::Expr::Parameter { .. }));
        assert!(matches!(query, r::Expr::Parameter { .. }));
        assert!(options.is_none());
        Ok(vec![Column::new("remote_parameter_result", Type::Bytes)])
    }
}

fn parameterized_external_query() -> r::Statement {
    let sql = "SELECT remote_parameter_result FROM EXTERNAL_QUERY(@connection, @query)";
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::named([
        ("connection", Type::String),
        ("query", Type::String),
    ]));
    let statement = analyze_with(sql, &StubCatalog(ParameterSchema), &options)
        .expect("resolves")
        .into_statement();
    assert_well_formed(sql, &statement);
    statement
}

#[test]
fn the_external_schema_provider_receives_parameters_unevaluated() {
    parameterized_external_query();
}

#[test]
fn a_builtin_tvfs_omitted_optional_slot_cannot_be_removed() {
    let mut statement = parameterized_external_query();
    statement.for_each_node_mut(|node| {
        if let NodeMut::Scan(r::Scan::Tvf(scan)) = node {
            assert!(matches!(
                scan.argument_list.pop(),
                Some(r::TvfArgument::Omitted)
            ));
            scan.signature.arguments.pop();
        }
    });
    assert!(
        r::validate::validate(&statement)
            .iter()
            .any(|violation| violation.kind == r::validate::ViolationKind::LengthMismatch)
    );
}
