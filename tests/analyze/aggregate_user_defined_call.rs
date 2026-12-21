use super::{
    ACCEPTED, analyzed_against, assert_outcomes_against, assert_outcomes_with, rejected_against,
    udf_stub::StubFunction,
};
use bigquerysql::ErrorKind;

use bigquerysql::{
    AnalyzeOptions, Column, NamedParameters, QueryParameters, SimpleCatalog, SimpleTable, Type,
    analyze,
    catalog::{
        CatalogFunctionOptions, UserDefinedArgument, UserDefinedArgumentType,
        UserDefinedFunctionSignature, WindowOrdering, WindowSupport,
    },
    resolved::ArgumentCardinality,
};

fn argument(name: &str, ty: Type, is_not_aggregate: bool) -> UserDefinedArgument {
    UserDefinedArgument {
        name: Some(name.to_string()),
        ty: UserDefinedArgumentType::Concrete(ty),
        cardinality: ArgumentCardinality::Required,
        is_not_aggregate,
    }
}

pub(crate) fn catalog() -> SimpleCatalog {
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
fn a_not_aggregate_argument_takes_a_constant_or_parameter() {
    let options = AnalyzeOptions::default().with_query_parameters(QueryParameters::Named(
        NamedParameters::new([("p", Type::Int64)]),
    ));
    assert_outcomes_with(
        &catalog(),
        &options,
        &[
            ("SELECT h(x, 10) AS r FROM t", ACCEPTED),
            ("SELECT h(x, NULL) AS r FROM t", ACCEPTED),
            ("SELECT h(x, CAST(1 AS INT64)) AS r FROM t", ACCEPTED),
            ("SELECT h(x, @p) AS r FROM t", ACCEPTED),
        ],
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
                None => assert_eq!(error.kind(), ErrorKind::Unsupported, "{error:?}"),
            }
        }
    }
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
    let any1 = || UserDefinedArgument {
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
    assert_outcomes_against(
        &catalog_function_catalog(),
        &[
            (
                "SELECT g(x, x) OVER (ORDER BY x ROWS 1 PRECEDING) AS r FROM t",
                ACCEPTED,
            ),
            (
                "SELECT g(DISTINCT x, x IGNORE NULLS ORDER BY x LIMIT 1) AS r FROM t",
                ACCEPTED,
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
    );
}

#[test]
fn a_catalog_function_unifies_templated_arguments() {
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
fn a_signature_refusal_calls_an_analytic_function_one() {
    assert_outcomes_against(
        &catalog_function_catalog(),
        &[(
            "SELECT nullary_analytic(x) OVER () AS r FROM t",
            "No matching signature for analytic function nullary_analytic\n  \
             Argument types: INT64\n  Signature: nullary_analytic()\n    Signature accepts at \
             most 0 arguments, found 1 argument at [1:8]",
        )],
    );
}
