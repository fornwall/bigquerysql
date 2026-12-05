use std::sync::Arc;

use bigquerysql::{
    Column, SimpleCatalog, SimpleTable, Type,
    types::{MeasureType, StructField},
};

fn catalog() -> SimpleCatalog {
    let measure = Type::Measure(Arc::new(MeasureType::new(Type::Int64)));
    SimpleCatalog::new().with_table(SimpleTable::new(
        "measures",
        vec![Column::new("m", measure)],
    ))
}

#[test]
fn catalog_measure_values_cannot_escape_as_statement_outputs() {
    for sql in [
        "SELECT m FROM measures",
        "SELECT * FROM measures",
        "SELECT STRUCT(m) FROM measures",
        "SELECT AS VALUE m FROM measures",
        "SELECT AS STRUCT STRUCT(m) AS s FROM measures",
        "CREATE VIEW sq.v AS SELECT m FROM measures",
        "CREATE TABLE sq.t AS SELECT m FROM measures",
    ] {
        assert_eq!(
            super::support::rejected_against(&catalog(), sql).bigquery_string(),
            "Returning expressions of type MEASURE is not allowed at [1:1]",
            "{sql}",
        );
    }
    let nested = SimpleCatalog::new().with_table(SimpleTable::new(
        "nested",
        vec![Column::new(
            "a",
            Type::Array(Arc::new(Type::Struct(Arc::new(vec![StructField::named(
                "m",
                Type::Measure(Arc::new(MeasureType::new(Type::Int64))),
            )])))),
        )],
    ));
    assert_eq!(
        super::support::rejected_against(&nested, "SELECT a FROM nested").bigquery_string(),
        "Returning expressions of type MEASURE is not allowed at [1:1]",
    );
}

#[test]
fn measure_container_boundaries_apply_before_result_pruning() {
    crate::reply::assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT AS STRUCT m FROM measures",
                "SELECT AS STRUCT cannot contain MEASURE at [1:8]",
            ),
            (
                "SELECT (SELECT AS STRUCT m).m FROM measures",
                "SELECT AS STRUCT cannot contain MEASURE at [1:16]",
            ),
            (
                "SELECT ARRAY_LENGTH(ARRAY(SELECT m)) FROM measures",
                "Cannot use array subquery with column of type MEASURE<INT64> at [1:21]",
            ),
            (
                "SELECT ARRAY_LENGTH(ARRAY(SELECT STRUCT(m))) FROM measures",
                "Cannot use array subquery with column of type STRUCT<m MEASURE<INT64>> at [1:21]",
            ),
            (
                "SELECT ARRAY_LENGTH([m]) FROM measures",
                "No matching signature for operator ARRAY[...]\n  Argument types: MEASURE<INT64>\n  Signature: [T1, ...][]\n    Argument 1: expected T1, found MEASURE<INT64>: which is not allowed for ANY arguments at [1:21]",
            ),
            (
                "SELECT ARRAY_LENGTH([STRUCT(m)]) FROM measures",
                "No matching signature for operator ARRAY[...]\n  Argument types: STRUCT<m MEASURE<INT64>>\n  Signature: [T1, ...][]\n    Argument 1: expected T1, found STRUCT<m MEASURE<INT64>>: which is not allowed for ANY arguments at [1:21]",
            ),
            (
                "SELECT TO_JSON_STRING(STRUCT(m)) FROM measures",
                "No matching signature for function TO_JSON_STRING\n  Argument types: STRUCT<m MEASURE<INT64>>\n  Signature: TO_JSON_STRING(T1, [BOOL])\n    Argument 1: expected T1, found STRUCT<m MEASURE<INT64>>: which is not allowed for ANY arguments at [1:8]",
            ),
        ],
        "BigQuery dry runs on 2026-10-24 via bq_oracle.py; a catalog measure stands for the real GRAPH_EXPAND measure column",
        crate::reply::service,
    );
}

#[test]
fn only_agg_may_receive_direct_measure_arguments() {
    crate::reply::assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT m IS NULL FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:8]",
            ),
            (
                "SELECT m + 1 FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:8]",
            ),
            (
                "SELECT ARRAY_AGG(m) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:18]",
            ),
            (
                "SELECT CAST(m AS INT64) FROM measures",
                "Invalid cast from MEASURE<INT64> to INT64 at [1:13]",
            ),
        ],
        "BigQuery dry runs on 2026-10-24 via bq_oracle.py; catalog measure substitutes a GRAPH_EXPAND measure",
        crate::reply::service,
    );
}

#[test]
fn internal_structs_can_project_other_fields_without_exposing_measures() {
    super::support::analyzed_against(&catalog(), "SELECT STRUCT(m, 1 AS n).n FROM measures");
    super::support::analyzed_against(&catalog(), "SELECT 1 FROM (SELECT m FROM measures)");
}

#[test]
fn measure_argument_refusal_follows_resolution_and_precedes_signature_matching() {
    crate::reply::assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT EDIT_DISTANCE(m,'a',wrong=>1) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:22]",
            ),
            (
                "SELECT EDIT_DISTANCE('a','b',max_distance=>m) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:30]",
            ),
            (
                "SELECT MAKE_INTERVAL(day=>m,year=>m) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:22]",
            ),
            (
                "SELECT MAKE_INTERVAL(wrong=>1,day=>m) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:31]",
            ),
            (
                "SELECT MAKE_INTERVAL(day=>m,day=>1) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:22]",
            ),
        ],
        "BigQuery dry runs on 2026-10-24 via bq_oracle.py against the active graph fixture; named arguments remain in written order",
        crate::reply::service,
    );
    crate::reply::assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ABS(m,1) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:12]",
            ),
            (
                "SELECT ABS(wrong=>m) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:12]",
            ),
            (
                "SELECT SUBSTR(DATE '2020-01-01',m) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:33]",
            ),
            (
                "SELECT IF(1,m,1) FROM measures",
                "MEASURE-typed arguments are only permitted in the AGG function at [1:13]",
            ),
            (
                "SELECT IF(unknown_name,m,1) FROM measures",
                "Unrecognized name: unknown_name at [1:11]",
            ),
            (
                "SELECT IF(m,unknown_name,1) FROM measures",
                "Unrecognized name: unknown_name at [1:13]",
            ),
            (
                "SELECT ABS(m,missing) FROM measures",
                "Unrecognized name: missing at [1:14]",
            ),
        ],
        "BigQuery dry runs on 2026-10-24 via bq_oracle.py against sq_measure_declaration_alias_20261024; the FROM binding is replaced by this catalog",
        crate::reply::service,
    );
}

#[test]
fn nested_measure_signature_refusal_follows_argument_names_and_precedes_unification() {
    crate::reply::assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT ABS(wrong=>STRUCT(m)) FROM measures",
                "No matching signature for function ABS\n  Argument types: wrong => STRUCT<m MEASURE<INT64>>\n  Signature: ABS(INT64)\n    Named argument `wrong` does not exist in signature\n  Signature: ABS(FLOAT64)\n    Named argument `wrong` does not exist in signature\n  Signature: ABS(NUMERIC)\n    Named argument `wrong` does not exist in signature\n  Signature: ABS(BIGNUMERIC)\n    Named argument `wrong` does not exist in signature at [1:8]",
            ),
            (
                "SELECT TO_JSON_STRING(STRUCT(m),1) FROM measures",
                "No matching signature for function TO_JSON_STRING\n  Argument types: STRUCT<m MEASURE<INT64>>, INT64\n  Signature: TO_JSON_STRING(T1, [BOOL])\n    Argument 1: expected T1, found STRUCT<m MEASURE<INT64>>: which is not allowed for ANY arguments at [1:8]",
            ),
            (
                "SELECT TO_JSON_STRING(STRUCT(m),format=>true) FROM measures",
                "No matching signature for function TO_JSON_STRING\n  Argument types: STRUCT<m MEASURE<INT64>>, format => BOOL\n  Signature: TO_JSON_STRING(T1, [BOOL])\n    Named argument `format` does not exist in signature at [1:8]",
            ),
            (
                "SELECT IFNULL(STRUCT(m),1) FROM measures",
                "No matching signature for function IFNULL\n  Argument types: STRUCT<m MEASURE<INT64>>, INT64\n  Signature: IFNULL(T1, T1)\n    Argument 1: expected T1, found STRUCT<m MEASURE<INT64>>: which is not allowed for ANY arguments at [1:8]",
            ),
            (
                "SELECT COALESCE(1,STRUCT(m)) FROM measures",
                "No matching signature for function COALESCE\n  Argument types: INT64, STRUCT<m MEASURE<INT64>>\n  Signature: COALESCE([T1, ...])\n    Argument 2: expected T1, found STRUCT<m MEASURE<INT64>>: which is not allowed for ANY arguments at [1:8]",
            ),
        ],
        "BigQuery dry runs on 2026-10-24 via bq_oracle.py against sq_measure_declaration_alias_20261024; the FROM binding is replaced by this catalog",
        crate::reply::service,
    );
}

#[test]
fn measure_array_type_inference_and_coercion_precede_constructor_matching() {
    crate::reply::assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT [m,1] FROM measures",
                "Array elements of types {INT64, MEASURE<INT64>} do not have a common supertype; each MEASURE type is unique and does not coerce to other MEASURE types at [1:8]",
            ),
            (
                "SELECT ARRAY<INT64>[m] FROM measures",
                "Array element type MEASURE<INT64> does not coerce to INT64 at [1:21]",
            ),
        ],
        "BigQuery dry runs on 2026-10-24 via bq_oracle.py against sq_measure_declaration_alias_20261024; the FROM binding is replaced by this catalog",
        crate::reply::service,
    );
}

#[test]
fn distinct_measure_types_still_reject_a_common_array_element_type() {
    let distinct = SimpleCatalog::new().with_table(SimpleTable::new(
        "independent",
        vec![
            Column::new("m", Type::Measure(Arc::new(MeasureType::new(Type::Int64)))),
            Column::new("n", Type::Measure(Arc::new(MeasureType::new(Type::Int64)))),
        ],
    ));
    assert_eq!(
        super::support::rejected_against(&distinct, "SELECT [m,n] FROM independent")
            .bigquery_string(),
        "Array elements of types {MEASURE<INT64>, MEASURE<INT64>} do not have a common supertype; each MEASURE type is unique and does not coerce to other MEASURE types at [1:8]",
        "BigQuery dry run on 2026-11-07 over two measures of one GRAPH_EXPAND node table: \
         distinct MEASURE types stay two members of the set though they print alike"
    );
    crate::reply::assert_replies_against(
        &catalog(),
        &[
            (
                "SELECT [m,m] FROM measures",
                "No matching signature for operator ARRAY[...]\n  Argument types: MEASURE<INT64>, MEASURE<INT64>\n  Signature: [T1, ...][]\n    Argument 1: expected T1, found MEASURE<INT64>: which is not allowed for ANY arguments at [1:8]",
            ),
            (
                "SELECT [m,NULL] FROM measures",
                "No matching signature for operator ARRAY[...]\n  Argument types: MEASURE<INT64>, MEASURE<INT64>\n  Signature: [T1, ...][]\n    Argument 1: expected T1, found MEASURE<INT64>: which is not allowed for ANY arguments at [1:8]",
            ),
            (
                "SELECT IF(1,STRUCT(m),STRUCT(m)) FROM measures",
                "No matching signature for function IF\n  Argument types: INT64, STRUCT<m MEASURE<INT64>>, STRUCT<m MEASURE<INT64>>\n  Signature: IF(BOOL, T1, T1)\n    Argument 1: Unable to coerce type INT64 to expected type BOOL at [1:8]",
            ),
        ],
        "BigQuery dry runs on 2026-10-24: independently expanded graph measures retain distinct types, repeated references preserve the same identity",
        crate::reply::service,
    );
}

#[test]
fn agg_preserves_the_measure_identity_and_returns_its_complete_result_type() {
    use bigquerysql::resolved::{self as r, visit::Visitable};
    for result_type in [
        Type::Int64,
        Type::Struct(Arc::new(vec![StructField::named("total", Type::Int64)])),
    ] {
        let measure = Type::Measure(Arc::new(MeasureType::new(result_type.clone())));
        let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
            "measures",
            vec![Column::new("m", measure.clone())],
        ));
        let statement =
            super::support::analyzed_against(&catalog, "SELECT AGG(m) AS total FROM measures");
        let r::Statement::Query(query) = &statement else {
            panic!("query")
        };
        assert_eq!(query.output_columns[0].column.ty, result_type);
        let calls: Vec<_> = statement
            .descendants()
            .filter_map(|node| match node.as_expr() {
                Some(r::Expr::AggregateFunctionCall(call)) => Some(call),
                _ => None,
            })
            .collect();
        let [call] = calls.as_slice() else {
            panic!("one aggregate")
        };
        assert_eq!(
            call.function.clone(),
            bigquerysql::resolved::Function::Builtin(bigquerysql::resolved::BuiltinFunction::Agg)
        );
        assert_eq!(call.args[0].ty(), &measure);
        assert_eq!(
            call.signature.arguments(&call.args)[0].ty.as_ref(),
            Some(&measure)
        );
        assert_eq!(call.ty, result_type);
    }
}

#[test]
fn agg_requires_a_measure_and_observes_its_modifier_boundaries() {
    let catalog = SimpleCatalog::new().with_table(SimpleTable::new(
        "measures",
        vec![
            Column::new(
                "n_metric",
                Type::Measure(Arc::new(MeasureType::new(Type::Int64))),
            ),
            Column::new("n_key", Type::Int64),
        ],
    ));
    crate::reply::assert_replies_against(
        &catalog,
        &[
            (
                "SELECT AGG(DISTINCT n_metric) FROM measures",
                "Aggregate function AGG does not support DISTINCT in arguments at [1:8]",
            ),
            (
                "SELECT AGG(n_metric IGNORE NULLS) FROM measures",
                "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function AGG at [1:8]",
            ),
            (
                "SELECT AGG(n_metric RESPECT NULLS) FROM measures",
                "IGNORE NULLS and RESPECT NULLS are not allowed for aggregate function AGG at [1:8]",
            ),
            (
                "SELECT AGG(n_metric ORDER BY n_key) FROM measures",
                "Aggregate function AGG does not support ORDER BY in arguments at [1:21]",
            ),
            (
                "SELECT AGG(n_metric LIMIT 1) FROM measures",
                "Aggregate function AGG does not support LIMIT in arguments at [1:21]",
            ),
            (
                "SELECT AGG(n_metric HAVING MAX n_key) FROM measures",
                "Aggregate function AGG does not support HAVING in arguments at [1:21]",
            ),
            (
                "SELECT AGG(n_metric WHERE TRUE) FROM measures",
                "AGG Function does not support WHERE modifier at [1:21]",
            ),
            (
                "SELECT AGG(n_metric GROUP BY n_key) FROM measures",
                "AGG Function does not support GROUP BY modifiers at [1:8]",
            ),
            (
                "SELECT AGG(n_metric) OVER () FROM measures",
                "AGG function cannot be used as an analytic function at [1:8]",
            ),
            (
                "SELECT SAFE.AGG(n_metric) FROM measures",
                "Function AGG does not support SAFE error mode at [1:8]",
            ),
            (
                "SELECT AGG(STRUCT(n_metric)) FROM measures",
                "No matching signature for aggregate function AGG\n  Argument types: STRUCT<n_metric MEASURE<INT64>>\n  Signature: AGG(MEASURE<T1>)\n    Argument 1: expected MEASURE<T1>, found STRUCT<n_metric MEASURE<INT64>> at [1:8]",
            ),
            (
                "SELECT AGG(n_metric,n_metric) FROM measures",
                "No matching signature for aggregate function AGG\n  Argument types: MEASURE<INT64>, MEASURE<INT64>\n  Signature: AGG(MEASURE<T1>)\n    Signature accepts at most 1 argument, found 2 arguments at [1:8]",
            ),
            (
                "SELECT AGG(metric => n_metric) FROM measures",
                "No matching signature for aggregate function AGG\n  Argument types: metric => MEASURE<INT64>\n  Signature: AGG(MEASURE<T1>)\n    Named argument `metric` does not exist in signature at [1:8]",
            ),
            (
                "SELECT AGG(1 GROUP BY missing) FROM measures",
                "AGG Function does not support GROUP BY modifiers at [1:8]",
            ),
            (
                "SELECT AGG(missing GROUP BY n_key) FROM measures",
                "AGG Function does not support GROUP BY modifiers at [1:8]",
            ),
            (
                "SELECT AGG(1 WHERE missing) FROM measures",
                "No matching signature for aggregate function AGG\n  Argument types: INT64\n  Signature: AGG(MEASURE<T1>)\n    Argument 1: expected MEASURE<T1>, found INT64 at [1:8]",
            ),
            (
                "SELECT AGG(missing WHERE TRUE) FROM measures",
                "Unrecognized name: missing at [1:12]",
            ),
            (
                "SELECT SAFE.AGG(missing) FROM measures",
                "Function AGG does not support SAFE error mode at [1:8]",
            ),
            (
                "SELECT AGG(missing) OVER () FROM measures",
                "Unrecognized name: missing at [1:12]",
            ),
            (
                "SELECT AGG(1) OVER () FROM measures",
                "AGG function cannot be used as an analytic function at [1:8]",
            ),
            (
                "SELECT AGG(n_metric,n_metric) OVER () FROM measures",
                "AGG function cannot be used as an analytic function at [1:8]",
            ),
            (
                "SELECT AGG(metric => n_metric) OVER () FROM measures",
                "AGG function cannot be used as an analytic function at [1:8]",
            ),
            (
                "SELECT AGG(n_metric GROUP BY ()) FROM measures",
                "GROUP BY () is not supported inside an aggregate function. at [1:30]",
            ),
            (
                "SELECT AGG(n_metric GROUP BY ROLLUP(n_key)) FROM measures",
                "GROUP BY ROLLUP is not supported inside an aggregate function. at [1:30]",
            ),
            (
                "SELECT AGG(n_metric HAVING MAX n_key GROUP BY n_key) FROM measures",
                "GROUP BY cannot be used with a HAVING MAX/MIN modifier. at [1:38]",
            ),
        ],
        "BigQuery dry runs over GRAPH_EXPAND on 2026-10-24 via bq_oracle.py",
        crate::reply::service,
    );
}

fn keyed_measures() -> SimpleCatalog {
    SimpleCatalog::new().with_table(SimpleTable::new(
        "measures",
        vec![
            Column::new("k", Type::Int64),
            Column::new("m", Type::Measure(Arc::new(MeasureType::new(Type::Int64)))),
        ],
    ))
}

const AGG_ARGUMENT: &str = "Measure type rewriter expects argument to AGG function to be a direct column reference or a struct field access resolving to measure, or a row field access resolving to measure";
const MATCH_RECOGNIZE_AGGREGATE: &str =
    "Measure type rewriter does not support aggregating measures in a MATCH_RECOGNIZE scan";
const WITH_EXPRESSION: &str =
    "Measure type rewriter does not support WITH expressions emitting a measure type";
const WITH_SCAN_DUPLICATE: &str =
    "Measure type rewriter does not support WITH scans emitting duplicate measure columns";
const SCALAR_SUBQUERY: &str =
    "Measure type rewriter does not support scalar subqueries that emit measure columns";

#[test]
fn the_measure_rewriter_refuses_its_unsupported_shapes_only_when_agg_is_called() {
    use crate::reply::ACCEPTED_OUTRIGHT as ACCEPTED;
    crate::reply::assert_replies_against(
        &keyed_measures(),
        &[
            ("SELECT AGG(WITH(p AS 1, m)) FROM measures", AGG_ARGUMENT),
            (
                "SELECT AGG((SELECT m FROM measures LIMIT 1)) FROM measures",
                AGG_ARGUMENT,
            ),
            ("SELECT AGG(t.m) FROM measures AS t", ACCEPTED),
            ("SELECT AGG(STRUCT(m AS x).x) FROM measures", ACCEPTED),
            (
                "SELECT AGG(s.x) FROM (SELECT STRUCT(m AS x) AS s FROM measures)",
                ACCEPTED,
            ),
            (
                "SELECT AGG(s.x) FROM (SELECT WITH(p AS 1, STRUCT(m AS x)) AS s FROM measures)",
                WITH_EXPRESSION,
            ),
            (
                "SELECT AGG(m) FROM (SELECT m, WITH(p AS 1, m) AS r FROM measures)",
                WITH_EXPRESSION,
            ),
            (
                "SELECT 1 FROM (SELECT WITH(p AS 1, m) AS r FROM measures)",
                ACCEPTED,
            ),
            (
                "SELECT AGG(m), (SELECT WITH(p AS 1, 2)) FROM measures",
                ACCEPTED,
            ),
            (
                "WITH w AS (SELECT k AS a, k AS b, m FROM measures) SELECT AGG(m) FROM w",
                WITH_SCAN_DUPLICATE,
            ),
            (
                "WITH w AS (SELECT x AS a, x AS b FROM (SELECT 1 AS x)) SELECT AGG(m) FROM measures",
                WITH_SCAN_DUPLICATE,
            ),
            (
                "WITH w AS (SELECT m AS a, m AS b FROM measures) SELECT 1 FROM w",
                ACCEPTED,
            ),
            (
                "SELECT AGG(a) FROM (SELECT m AS a, m AS b FROM measures)",
                ACCEPTED,
            ),
            (
                "WITH w AS (SELECT 1 AS a, 1 AS b) SELECT AGG(m) FROM measures, w",
                ACCEPTED,
            ),
            (
                "SELECT AGG(x) FROM (SELECT (SELECT m FROM measures LIMIT 1) AS x)",
                SCALAR_SUBQUERY,
            ),
            (
                "SELECT 1 FROM (SELECT (SELECT m FROM measures LIMIT 1) FROM measures)",
                ACCEPTED,
            ),
            (
                "SELECT AGG(m), (SELECT STRUCT(m AS x, 1 AS n) FROM measures LIMIT 1).n FROM measures",
                ACCEPTED,
            ),
            (
                "SELECT AGG(m), EXISTS(SELECT m FROM measures) FROM measures",
                ACCEPTED,
            ),
            (
                "SELECT * FROM measures MATCH_RECOGNIZE(ORDER BY k MEASURES AGG(m) AS a PATTERN (x) DEFINE x AS true)",
                MATCH_RECOGNIZE_AGGREGATE,
            ),
            (
                "SELECT * FROM measures MATCH_RECOGNIZE(ORDER BY k MEASURES MAX(k) AS a PATTERN (x) DEFINE x AS true)",
                ACCEPTED,
            ),
        ],
        "BigQuery dry runs over GRAPH_EXPAND('sq_run_measures_20261107.mg') on 2026-11-07 via bq_oracle.py; the catalog measure column stands for the expanded measure",
        crate::reply::service,
    );
}

#[test]
fn measure_rewriter_refusals_follow_the_rewriters_tree_order_and_precede_service_validation() {
    crate::reply::assert_replies_against(
        &keyed_measures(),
        &[
            (
                "SELECT 1 FROM (SELECT (SELECT m FROM measures LIMIT 1), AGG(WITH(p AS 1, m)) FROM measures)",
                SCALAR_SUBQUERY,
            ),
            (
                "SELECT 1 FROM (SELECT AGG(WITH(p AS 1, m)), (SELECT m FROM measures LIMIT 1) FROM measures)",
                SCALAR_SUBQUERY,
            ),
            (
                "WITH w AS (SELECT (SELECT m FROM measures LIMIT 1) AS s, m AS a, m AS b FROM measures) SELECT AGG(a) FROM w",
                WITH_SCAN_DUPLICATE,
            ),
            (
                "WITH w AS (SELECT m AS a, m AS b FROM measures) SELECT 1 FROM (SELECT AGG(a), (SELECT m FROM measures LIMIT 1) FROM w)",
                WITH_SCAN_DUPLICATE,
            ),
            (
                "SELECT AGG(WITH(p AS 1, m)) FROM (SELECT * FROM measures) TABLESAMPLE BERNOULLI (1 PERCENT)",
                AGG_ARGUMENT,
            ),
            (
                "SELECT AGG(WITH(p AS 1, m)), MAX(k HAVING MAX k) FROM measures",
                AGG_ARGUMENT,
            ),
            (
                "SELECT MAX(k HAVING MAX k), AGG(WITH(p AS 1, m)) FROM measures",
                AGG_ARGUMENT,
            ),
            (
                "SELECT AGG(WITH(p AS 1, m)), COLLATE('a', 'binary') FROM measures",
                AGG_ARGUMENT,
            ),
            (
                "SELECT AGG(WITH(p AS 1, m)), (WITH RECURSIVE q AS (SELECT 1 AS x) SELECT x FROM q) FROM measures",
                "WITH RECURSIVE is only allowed at the top level of the SELECT, CREATE TABLE AS SELECT, CREATE VIEW, INSERT, EXPORT DATA statements.",
            ),
            (
                "CREATE VIEW sq.v AS SELECT AGG(WITH(p AS 1, m)) AS x FROM measures",
                AGG_ARGUMENT,
            ),
            (
                "CREATE TABLE sq.t AS SELECT AGG(WITH(p AS 1, m)) AS x FROM measures",
                AGG_ARGUMENT,
            ),
            (
                "CREATE TABLE FUNCTION sq.tf() AS (SELECT AGG(WITH(p AS 1, m)) AS x FROM measures)",
                AGG_ARGUMENT,
            ),
            (
                "CREATE MATERIALIZED VIEW sq.mv (x) AS SELECT AGG(WITH(p AS 1, m)) AS x FROM measures",
                AGG_ARGUMENT,
            ),
            (
                "CREATE VIEW sq.v AS SELECT AS VALUE AGG(WITH(p AS 1, m)) FROM measures",
                AGG_ARGUMENT,
            ),
            (
                "CREATE TABLE sq.t AS SELECT AS VALUE AGG(WITH(p AS 1, m)) FROM measures",
                AGG_ARGUMENT,
            ),
        ],
        "BigQuery dry runs over GRAPH_EXPAND('sq_run_measures_20261107.mg') on 2026-11-07 and 2026-11-08 via bq_oracle.py; each competing refusal answers alone in its own control",
        crate::reply::service,
    );
}
