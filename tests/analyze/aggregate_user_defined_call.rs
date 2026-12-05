use super::{
    ACCEPTED_OUTRIGHT, analyzed_against, assert_replies_against, assert_replies_with,
    rejected_against, udf_stub::StubFunction,
};

use bigquerysql::{
    AnalyzeOptions, Column, Error, NamedParameters, QueryParameters, SimpleCatalog, SimpleTable,
    Type, analyze,
    catalog::{
        CatalogFunctionOptions, UserDefinedArgumentInfo, UserDefinedArgumentType,
        UserDefinedFunctionSignature, WindowOrdering, WindowSupport,
    },
    resolved::ArgumentCardinality,
};

fn argument(name: &str, ty: Type, is_not_aggregate: bool) -> UserDefinedArgumentInfo {
    UserDefinedArgumentInfo {
        name: Some(name.to_string()),
        ty: UserDefinedArgumentType::Concrete(ty),
        cardinality: ArgumentCardinality::Required,
        is_not_aggregate,
    }
}

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new("t", vec![Column::new("x", Type::Int64)]))
        .with_function(
            StubFunction::new(
                ["f"],
                vec![UserDefinedFunctionSignature {
                    arguments: vec![argument("x", Type::Int64, false)],
                    result_type: Type::Int64,
                }],
            )
            .aggregate(),
        )
        .with_function(StubFunction::new(
            ["scalar"],
            vec![UserDefinedFunctionSignature {
                arguments: vec![argument("x", Type::Int64, false)],
                result_type: Type::Int64,
            }],
        ))
        .with_function(
            StubFunction::new(
                ["h"],
                vec![UserDefinedFunctionSignature {
                    arguments: vec![
                        argument("x", Type::Int64, false),
                        argument("y", Type::Int64, true),
                    ],
                    result_type: Type::Int64,
                }],
            )
            .aggregate(),
        )
}

#[test]
fn an_aggregate_user_defined_call_is_hoisted_like_any_other_aggregate() {
    assert_eq!(
        analyzed_against(&catalog(), "SELECT f(x) AS r FROM t").debug_string(),
        "\
QueryStmt
  output_columns:
    r := $aggregate.r#2 [INT64]
  ProjectScan [$aggregate.r#2]
    AggregateScan [$aggregate.r#2]
      aggregate: r#2 := f(ColumnRef(t.x#1) [INT64]) [INT64]
      TableScan(t) [t.x#1] column_index_list=[0]
",
    );
}

#[test]
fn a_routine_call_refuses_modifiers_and_over_clauses() {
    // measured against temporary functions of the same shapes
    assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT f(1) AS r",
                "Aggregate function f not allowed in SELECT without FROM clause at [1:8]",
            ),
            (
                "SELECT 1 AS r FROM t WHERE f(x) > 1",
                "Aggregate function f not allowed in WHERE clause at [1:28]",
            ),
            (
                "SELECT f(DISTINCT x) AS r FROM t",
                "SQL function inliner cannot inline aggregate function f with DISTINCT \
                 modifier at [1:8]",
            ),
            (
                "SELECT SAFE.f(x) AS r FROM t",
                "SQL function inliner cannot inline aggregate function f with SAFE mode \
                 modifier at [1:8]",
            ),
            (
                "SELECT f(x HAVING MAX x) AS r FROM t",
                "SQL function inliner cannot inline aggregate function f with HAVING \
                 modifier at [1:8]",
            ),
            (
                "SELECT f(x IGNORE NULLS) AS r FROM t",
                "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function f \
                 at [1:8]",
            ),
            (
                "SELECT f(x ORDER BY x) AS r FROM t",
                "Aggregate function f does not support ORDER BY in arguments at [1:12]",
            ),
            (
                "SELECT f(x LIMIT 1) AS r FROM t",
                "Aggregate function f does not support LIMIT in arguments at [1:12]",
            ),
            (
                "SELECT f(SUM(x)) AS r FROM t",
                "Multi-level aggregation requires the enclosing aggregate function to have \
                 one or more GROUP BY modifiers. at [1:8]",
            ),
            (
                "SELECT h(x, x) AS r FROM t",
                "Argument 2 to h must be a literal or query parameter at [1:13]",
            ),
            (
                "SELECT h(x, 1 + 1) AS r FROM t",
                "Argument 2 to h must be a literal or query parameter at [1:13]",
            ),
            (
                "SELECT f(x) OVER () AS r FROM t",
                "Aggregate function f does not support an OVER clause at [1:8]",
            ),
            (
                "SELECT scalar(x) OVER () AS r FROM t",
                "Function scalar does not support an OVER clause at [1:8]",
            ),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn a_not_aggregate_argument_takes_a_literal_a_parameter_and_a_folded_cast() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::Named(
        NamedParameters::new([("p", Type::Int64)]),
    ));
    assert_replies_with(
        &catalog(),
        &options,
        &[
            ("SELECT h(x, 10) AS r FROM t", ACCEPTED_OUTRIGHT),
            ("SELECT h(x, NULL) AS r FROM t", ACCEPTED_OUTRIGHT),
            (
                "SELECT h(x, CAST(1 AS INT64)) AS r FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            ("SELECT h(x, @p) AS r FROM t", ACCEPTED_OUTRIGHT),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn a_sql_declaration_refuses_argument_annotations() {
    use bigquerysql::{catalog::UserDefinedFunction, resolved::FunctionKind};

    #[derive(Debug)]
    struct SqlDeclaration {
        function: StubFunction,
        parameter_name: Option<&'static str>,
    }
    impl UserDefinedFunction for SqlDeclaration {
        fn is_sql_function(&self) -> bool {
            true
        }
        fn sql_parameter_name(&self, _index: usize) -> Option<&str> {
            self.parameter_name
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn name_path(&self) -> &[String] {
            self.function.name_path()
        }
        fn kind(&self) -> FunctionKind {
            self.function.kind()
        }
        fn signatures(&self) -> &[UserDefinedFunctionSignature] {
            self.function.signatures()
        }
    }
    for aggregate in [false, true] {
        let function = || {
            let stub = StubFunction::new(
                ["declaration"],
                vec![UserDefinedFunctionSignature {
                    arguments: vec![argument("signature_name", Type::String, false)],
                    result_type: Type::Int64,
                }],
            );
            if aggregate { stub.aggregate() } else { stub }
        };
        let sql = "SELECT declaration(signature_name => COLLATE('x', 'und:ci')) \
                   FROM UNNEST([1])";
        let generic = SimpleCatalog::new().with_function(function());
        assert!(analyze(sql, &generic).is_ok());
        for parameter_name in [Some("body_parameter"), None] {
            let catalog = SimpleCatalog::new().with_function(SqlDeclaration {
                function: function(),
                parameter_name,
            });
            assert!(analyze("SELECT declaration('x') FROM UNNEST([1])", &catalog).is_ok());
            let error = rejected_against(&catalog, sql);
            match parameter_name {
                Some(_) => {
                    assert_eq!(
                        error.message(),
                        "Annotations on arguments of SQL functions are not supported, but \
                         found annotations on argument body_parameter"
                    );
                    assert_eq!(
                        error.span().map(|span| span.start),
                        sql.find("signature_name")
                    );
                }
                None => assert!(error.is_unsupported(), "{error:?}"),
            }
        }
    }
}

#[test]
fn a_templated_aggregate_declaration_is_refused_without_a_position() {
    assert_replies_against(
        &catalog(),
        &[
            (
                "CREATE AGGREGATE FUNCTION d.f(x ANY TYPE) AS (SUM(x))",
                "ANY TYPE arguments are not supported for aggregate functions",
            ),
            (
                "CREATE TEMP AGGREGATE FUNCTION f(x ANY TYPE) AS (SUM(x))",
                "User defined aggregate function does not support template argument",
            ),
            (
                "CREATE AGGREGATE FUNCTION d.f(x INT64, y ANY TYPE) AS (SUM(x))",
                "ANY TYPE arguments are not supported for aggregate functions",
            ),
            ("CREATE FUNCTION d.f(x ANY TYPE) AS (x)", ACCEPTED_OUTRIGHT),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn a_horizontal_routine_aggregate_binds_its_array_element() {
    use bigquerysql::resolved::{
        Expr,
        visit::{Node, Visitable},
    };
    let catalog =
        catalog().with_property_graph(bigquerysql::catalog::SimplePropertyGraph::new(["g"]));
    let statement = analyzed_against(&catalog, "GRAPH g LET x=[1,2,3] LET z=f(x) RETURN z");
    let array = statement
        .descendants()
        .find_map(|node| match node {
            Node::Expr(Expr::ArrayAggregate(array)) => Some(array),
            _ => None,
        })
        .expect("a horizontal array aggregate");
    let Expr::AggregateFunctionCall(call) = &array.aggregate else {
        panic!("aggregate function call")
    };
    assert!(matches!(
        call.function,
        bigquerysql::resolved::Function::UserDefined(_)
    ));
    assert_eq!(
        array.array.ty(),
        &Type::Array(std::sync::Arc::new(Type::Int64))
    );
    assert!(
        matches!(&call.args[0], Expr::ColumnRef { column, is_correlated: false } if column.id == array.element_column.id)
    );
}

const WINDOWED: CatalogFunctionOptions = CatalogFunctionOptions {
    window: Some(WindowSupport {
        ordering: WindowOrdering::Optional,
        framing: true,
        null_handling: true,
    }),
    order_by_and_limit: true,
};

fn two_any1_arguments() -> Vec<UserDefinedFunctionSignature> {
    let any1 = || UserDefinedArgumentInfo {
        name: None,
        ty: UserDefinedArgumentType::Any1,
        cardinality: ArgumentCardinality::Required,
        is_not_aggregate: false,
    };
    vec![UserDefinedFunctionSignature {
        arguments: vec![any1(), any1()],
        result_type: Type::Int64,
    }]
}

fn catalog_function_catalog() -> SimpleCatalog {
    catalog()
        .with_function(
            StubFunction::new(["g"], two_any1_arguments())
                .aggregate()
                .catalog_function(WINDOWED),
        )
        .with_function(
            StubFunction::new(
                ["nullary_analytic"],
                vec![UserDefinedFunctionSignature {
                    arguments: Vec::new(),
                    result_type: Type::Int64,
                }],
            )
            .analytic()
            .catalog_function(WINDOWED),
        )
}

#[test]
fn a_catalog_function_takes_what_a_routine_is_refused() {
    assert_replies_against(
        &catalog_function_catalog(),
        &[
            (
                "SELECT g(x, x) OVER (ORDER BY x ROWS 1 PRECEDING) AS r FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT g(DISTINCT x, x IGNORE NULLS ORDER BY x LIMIT 1) AS r FROM t",
                ACCEPTED_OUTRIGHT,
            ),
            (
                "SELECT f(x) OVER (ORDER BY x ROWS 1 PRECEDING) AS r FROM t",
                "Aggregate function f does not support an OVER clause at [1:8]",
            ),
            (
                "SELECT f(x IGNORE NULLS) AS r FROM t",
                "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function f \
                 at [1:8]",
            ),
            (
                "SELECT f(x ORDER BY x) AS r FROM t",
                "Aggregate function f does not support ORDER BY in arguments at [1:12]",
            ),
        ],
        Error::bigquery_string,
    );
}

#[test]
fn templated_arguments_of_a_catalog_function_unify_to_one_supertype() {
    let resolved = analyzed_against(&catalog_function_catalog(), "SELECT g(x, 2.5) AS r FROM t")
        .debug_string();
    assert!(
        resolved.contains(
            "g(Cast(ColumnRef(t.x#1) [INT64]) [FLOAT64], Literal(Float64(2.5)) [FLOAT64]) [INT64]"
        ),
        "{resolved}"
    );
    let refused = rejected_against(&catalog_function_catalog(), "SELECT g(x, 'a') AS r FROM t")
        .message()
        .to_string();
    assert!(
        refused.contains(
            "Signature: g(T1, T1)\n    Unable to find common supertype for templated argument \
             <T1>\n      Input types for <T1>: {INT64, STRING}"
        ),
        "{refused}"
    );
}

#[test]
fn a_resolved_analytic_call_on_a_routine_is_malformed() {
    use bigquerysql::resolved::visit::{NodeMut, VisitableMut};

    let mut statement = analyzed_against(
        &catalog_function_catalog(),
        "SELECT g(x, x) OVER () AS r FROM t",
    );
    let routine: std::sync::Arc<dyn bigquerysql::catalog::UserDefinedFunction> =
        std::sync::Arc::new(StubFunction::new(["g"], two_any1_arguments()).aggregate());
    let mut changed = 0;
    statement.for_each_node_mut(|node| {
        if let NodeMut::Expr(bigquerysql::resolved::Expr::AnalyticFunctionCall(call)) = node {
            call.function =
                bigquerysql::resolved::Function::UserDefined(std::sync::Arc::clone(&routine));
            changed += 1;
        }
    });
    assert_eq!(changed, 1);
    let violations = bigquerysql::resolved::validate::validate(&statement);
    assert!(
        violations.iter().any(|violation| {
            violation.kind == bigquerysql::resolved::validate::ViolationKind::TypeMismatch
                && violation
                    .detail
                    .ends_with("has incompatible kind Aggregate")
        }),
        "{violations:?}"
    );
}

#[test]
fn a_no_matching_signature_refusal_names_an_analytic_function_as_one() {
    assert_replies_against(
        &catalog_function_catalog(),
        &[(
            "SELECT nullary_analytic(x) OVER () AS r FROM t",
            "ERROR: No matching signature for analytic function nullary_analytic\n  \
             Argument types: INT64\n  Signature: nullary_analytic()\n    Signature accepts at \
             most 0 arguments, found 1 argument [at 1:8]",
        )],
        Error::upstream_string,
    );
}
