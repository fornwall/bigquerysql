use super::deep_chains::{DEEP, deep_chain};
use super::*;
use crate::encoding::geography::{self, Geography};
use crate::function::{ArgumentCardinality, BuiltinFunction};
use crate::resolved::validate::{ViolationKind, validate};
use crate::types::{
    GraphElementKind, GraphElementType, GraphPropertyType, ParameterBound, TypeParameters,
};

/// The id of a column that no scan produces.
const UNKNOWN: usize = 9_999;

fn unknown(ty: Type) -> ResolvedColumn {
    ResolvedColumn::new(UNKNOWN, "$unknown", "c", ty)
}

fn string(value: &str) -> Expr {
    literal(Value::String(value.into()), Type::String)
}

fn violations(statement: &Statement) -> Vec<String> {
    let violations = validate(statement).into_iter();
    violations.map(|violation| violation.to_string()).collect()
}

/// Each row changes the first node its pattern matches in the tree of a statement, and lists
/// the violations the changed tree has.
macro_rules! violations {
    ($($test:ident { $(
        $sql:expr, $node:pat $(if $guard:expr)? => $change:expr, [$($violation:expr),* $(,)?];
    )* })*) => {$(
        #[test]
        fn $test() {$(
            let changed = changed!($sql, $node $(if $guard)? => $change);
            assert_eq!(violations(&changed), [$($violation),*] as [&str; _], "{}", $sql);
        )*}
    )*};
}

const SELECT_X: &str = "SELECT x FROM t WHERE x > 0";
const CORRELATED: &str = "SELECT (SELECT x) FROM t";
const VIEW: &str = "CREATE VIEW v AS SELECT x FROM t";
const MATERIALIZED_VIEW: &str = "CREATE MATERIALIZED VIEW mv AS SELECT x FROM t";
const REPLICA: &str = "CREATE MATERIALIZED VIEW mv AS REPLICA OF u";
const UNPIVOT: &str = "SELECT * FROM t UNPIVOT(v FOR k IN (x))";
const ARRAY_JOIN: &str = "SELECT a FROM t JOIN UNNEST([x]) AS a WITH OFFSET off ON a = x + off";
const SNAPSHOT: &str = "SELECT x FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()";
const PROCEDURE: &str = "CREATE PROCEDURE d.p(a INT64, t STRING) BEGIN SELECT 1; END";
const GRAPH: &str =
    "CREATE PROPERTY GRAPH d.g NODE TABLES (t KEY (x) LABEL Person PROPERTIES (x AS id))";
const ARRAY_AGGREGATE: &str =
    "GRAPH g LET x = [1, 2, 3] LET z = ARRAY_AGG(x + 1 ORDER BY x * 2, x + 3 LIMIT 2) RETURN z";
const OUTER_WINDOW_KEYS: &str =
    "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x ORDER BY o.x) FROM u LIMIT 1) FROM t o";
const LOCAL_WINDOW_KEYS: &str = "SELECT COUNT(*) OVER (PARTITION BY label ORDER BY x) FROM t";
const MATCH_RECOGNIZE: &str = "SELECT * FROM t MATCH_RECOGNIZE(PARTITION BY x ORDER BY label \
                               MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)";
const PRIVACY: &str = "SELECT WITH DIFFERENTIAL_PRIVACY \
                       OPTIONS(epsilon=1.0, delta=1e-5, privacy_unit_column=x) COUNT(*) FROM t";
const THRESHOLD: &str = "SELECT WITH AGGREGATION_THRESHOLD \
                         OPTIONS(threshold=1, privacy_unit_column=x) COUNT(*) FROM t";
const TWO_ADDS: &str = "ALTER TABLE t ADD COLUMN a INT64, ADD COLUMN b INT64";
const TWO_DROPS: &str = "ALTER TABLE t DROP COLUMN x, DROP COLUMN label";
const FORMATTED_CAST: &str = "SELECT CAST('a' AS BYTES FORMAT 'hex')";

fn drop_column(name: &str) -> AlterAction {
    AlterAction::DropColumn {
        is_if_exists: false,
        name: name.to_owned(),
    }
}

fn set_window_key_correlated(group: &mut AnalyticFunctionGroup, is_order: bool, to: bool) {
    if is_order {
        let ordering = group.order_by.as_mut().unwrap();
        ordering.order_by_item_list[0].column_ref.is_correlated = to;
    } else {
        let partitioning = group.partition_by.as_mut().unwrap();
        partitioning.partition_by_list[0].is_correlated = to;
    }
}

fn subquery() -> Expr {
    let statement = analyzed("SELECT (SELECT CURRENT_TIMESTAMP()) AS ts");
    let subquery = statement.descendants().find_map(|node| match node {
        Node::Expr(expr @ Expr::SubqueryExpr(_)) => Some(expr.clone()),
        _ => None,
    });
    subquery.unwrap()
}

violations! {
    column_references_need_a_visible_column {
        SELECT_X,
            NodeMut::Expr(Expr::ColumnRef { column, .. }) => column.id = UNKNOWN,
            ["[column not visible] ColumnRef: #9999 (t.x) is marked is_correlated=false and so must be produced below"];
        SELECT_X,
            NodeMut::Expr(Expr::ColumnRef { is_correlated, .. }) => *is_correlated = true,
            ["[column not visible] ColumnRef: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter"];
        CORRELATED,
            NodeMut::Expr(Expr::ColumnRef { is_correlated, .. }) => *is_correlated = false,
            ["[column not visible] ColumnRef: #1 (t.x) is marked is_correlated=false and so must be produced below"];
        "SELECT x FROM t",
            NodeMut::QueryStmt(query) => query.output_columns[0].column = unknown(Type::Int64),
            ["[column not visible] QueryStmt: output column x names #9999 ($unknown.c), which the query does not produce"];
        "SELECT COUNT(*) FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(scan)) => {
                let leaked = scan.input.column_list()[0].clone();
                scan.base.column_list.push(leaked);
            },
            ["[column not produced] AggregateScan: exposes #1 (t.x), which neither its input produces nor it computes"];
    }

    subquery_parameters_name_the_columns_of_the_enclosing_query {
        CORRELATED,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.parameter_list.clear(),
            ["[column not visible] ColumnRef: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter"];
        "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x) FROM u LIMIT 1) FROM t o",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.parameter_list.clear(),
            ["[column not visible] WindowPartitioning: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter"];
        CORRELATED,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.parameter_list[0].is_correlated = true;
            },
            ["[column not visible] SubqueryExpr: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter"];
        CORRELATED,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.parameter_list[0].column = unknown(Type::Int64);
            },
            [
                "[column not visible] SubqueryExpr: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below",
                "[column not visible] ColumnRef: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter",
            ];
        "SELECT (SELECT x + k) FROM t, u",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.parameter_list.reverse(),
            ["[unordered parameter list] SubqueryExpr: parameter_list is not strictly increasing by column id"];
    }

    columns_are_defined_once {
        "SELECT v + 1 AS w FROM one_row()",
            NodeMut::Scan(Scan::Project(scan)) => {
                let Scan::Tvf(input) = &*scan.input else { unreachable!() };
                scan.exprs[0].column.id = input.column_list[0].id;
            },
            [
                "[duplicate column id] ComputedColumn: #1 ($query.w) was already defined as #1 (one_row.v)",
                "[column not produced] ProjectScan: exposes #2 ($query.w), which neither its input produces nor it computes",
            ];
        UNPIVOT,
            NodeMut::Scan(Scan::Unpivot(scan)) => {
                scan.value_column_list[0].id = scan.label_column.id;
            },
            [
                "[duplicate column id] UnpivotScan: #4 ($unpivot.k) was already defined as #4 ($unpivot.v)",
                "[column not produced] UnpivotScan: exposes #3 ($unpivot.v), which neither its input produces nor it computes",
            ];
    }

    filters_joins_and_limits_need_their_types {
        SELECT_X,
            NodeMut::Scan(Scan::Filter(scan)) => scan.predicate = int64(1),
            ["[type mismatch] FilterScan: predicate has type INT64, not BOOL"];
        "SELECT x FROM t JOIN u ON x = k",
            NodeMut::Scan(Scan::Join(scan)) => scan.join_expr = Some(int64(1)),
            ["[type mismatch] JoinScan: join_expr has type INT64, not BOOL"];
        "SELECT x FROM t LIMIT 1",
            NodeMut::Scan(Scan::LimitOffset(scan)) => scan.limit = string("1"),
            ["[type mismatch] LimitOffsetScan: limit has type STRING, not INT64"];
        "SELECT x FROM t LIMIT 1 OFFSET 1",
            NodeMut::Scan(Scan::LimitOffset(scan)) => scan.offset = Some(string("1")),
            ["[type mismatch] LimitOffsetScan: offset has type STRING, not INT64"];
        "ASSERT TRUE AS 'a reason'",
            NodeMut::AssertStmt(assert) => assert.expression = int64(1),
            ["[type mismatch] AssertStmt: expression has type INT64, not BOOL"];
    }

    a_table_scan_pairs_its_columns_with_their_indexes {
        "SELECT x, label FROM t",
            NodeMut::Scan(Scan::Table(scan)) => scan.column_index_list.reverse(),
            [
                "[table index mismatch] TableScan: #1 is x:INT64 Unspecified but its catalog ordinal 1 is label:STRING Unspecified",
                "[table index mismatch] TableScan: #2 is label:STRING Unspecified but its catalog ordinal 0 is x:INT64 Unspecified",
            ];
        "SELECT x, label FROM t",
            NodeMut::Scan(Scan::Table(scan)) => {
                scan.column_index_list.pop();
            },
            ["[length mismatch] TableScan: column_list has 2 entries and column_index_list has 1"];
    }

    a_snapshot_time_is_a_constant_timestamp {
        SNAPSHOT,
            NodeMut::Scan(Scan::Table(scan)) => {
                scan.for_system_time_expr = Some(Box::new(int64(1)));
            },
            ["[type mismatch] TableScan: for_system_time_expr has type INT64, not TIMESTAMP"];
        SNAPSHOT,
            NodeMut::Scan(Scan::Table(scan)) => {
                let column = Expr::local_column_ref(scan.column_list[0].clone());
                scan.for_system_time_expr = Some(Box::new(column));
            },
            [
                "[type mismatch] TableScan: for_system_time_expr has type INT64, not TIMESTAMP",
                "[column not visible] ColumnRef: #1 (t.x) is marked is_correlated=false and so must be produced below",
            ];
        "SELECT 1 AS a FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            NodeMut::Scan(Scan::Table(scan)) => {
                scan.for_system_time_expr = Some(Box::new(subquery()));
            },
            ["[non-constant snapshot] TableScan: a FOR SYSTEM_TIME AS OF expression BigQuery cannot evaluate"];
        "CREATE TABLE d.n CLONE t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            NodeMut::Scan(Scan::Table(scan)) => {
                scan.for_system_time_expr = Some(Box::new(subquery()));
            },
            ["[non-constant snapshot] TableScan: a FOR SYSTEM_TIME AS OF expression BigQuery cannot evaluate"];
        "UNDROP SCHEMA d FOR SYSTEM_TIME AS OF TIMESTAMP '2020-01-01'",
            NodeMut::UndropStmt(undrop) => undrop.for_system_time_expr = Some(subquery()),
            ["[non-constant snapshot] UndropStmt: a FOR SYSTEM_TIME AS OF expression BigQuery cannot evaluate"];
        "UNDROP SCHEMA d FOR SYSTEM_TIME AS OF TIMESTAMP '2020-01-01'",
            NodeMut::UndropStmt(undrop) => {
                undrop.for_system_time_expr = Some(literal(Value::Timestamp(0), Type::Timestamp));
            },
            [];
    }

    an_array_scan_reads_one_array_and_defines_its_element {
        "SELECT 1 FROM UNNEST([1])",
            NodeMut::Scan(Scan::Array(scan)) => {
                scan.array_expr_list.clear();
                scan.element_column_list.clear();
            },
            ["[length mismatch] ArrayScan: array_expr_list has 0 entries, but UNNEST requires exactly one"];
        "SELECT 1 FROM UNNEST([1])",
            NodeMut::Scan(Scan::Array(scan)) => {
                scan.array_expr_list.push(scan.array_expr_list[0].clone());
                scan.element_column_list.push(unknown(Type::Int64));
            },
            ["[length mismatch] ArrayScan: array_expr_list has 2 entries, but UNNEST requires exactly one"];
        "SELECT 1 FROM UNNEST([1])",
            NodeMut::Scan(Scan::Array(scan)) => scan.element_column_list.clear(),
            ["[length mismatch] ArrayScan: array_expr_list has 1 entries and element_column_list has 0"];
        ARRAY_JOIN,
            NodeMut::Scan(Scan::Array(scan)) => {
                let element = Expr::local_column_ref(scan.element_column_list[0].clone());
                let Expr::FunctionCall { args, .. } = &mut scan.array_expr_list[0] else {
                    unreachable!()
                };
                args[0] = element;
            },
            ["[column not visible] ColumnRef: #3 ($array.a) is marked is_correlated=false and so must be produced below"];
        ARRAY_JOIN,
            NodeMut::Scan(Scan::Array(scan)) => {
                let offset = scan.array_offset_column.clone().unwrap();
                let Expr::FunctionCall { args, .. } = &mut scan.array_expr_list[0] else {
                    unreachable!()
                };
                args[0] = Expr::local_column_ref(offset);
            },
            ["[column not visible] ColumnRef: #4 ($array_offset.off) is marked is_correlated=false and so must be produced below"];
        ARRAY_JOIN,
            NodeMut::Scan(Scan::Array(scan)) => {
                let Some(Expr::FunctionCall { args, .. }) = &mut scan.join_expr else {
                    unreachable!()
                };
                args[0] = Expr::local_column_ref(unknown(Type::Int64));
            },
            ["[column not visible] ColumnRef: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below"];
    }

    match_recognize_partitions_and_orders_by_its_inputs_columns {
        MATCH_RECOGNIZE,
            NodeMut::AnalyticFunctionGroup(group) => {
                let partitioning = group.partition_by.as_mut().unwrap();
                partitioning.partition_by_list[0].column = unknown(Type::Int64);
            },
            [
                "[column not produced] MatchRecognizeScan: partitions by #9999 ($unknown.c), which its input does not produce",
                "[column not produced] MatchRecognizeScan: exposes #3 ($partitionby.x), which neither its input produces nor it computes",
                "[column not visible] WindowPartitioning: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below",
            ];
        MATCH_RECOGNIZE,
            NodeMut::AnalyticFunctionGroup(group) => {
                let ordering = group.order_by.as_mut().unwrap();
                ordering.order_by_item_list[0].column_ref.column = unknown(Type::String);
            },
            [
                "[column not produced] MatchRecognizeScan: orders by #9999 ($unknown.c), which its input does not produce",
                "[column not visible] OrderByItem: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below",
            ];
    }

    sort_keys_are_local_columns {
        "SELECT x FROM t ORDER BY x",
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true,
            ["[column not visible] OrderByItem: sort key #1 (t.x) is correlated, but ORDER BY computes an outer key into a local column"];
        "SELECT ARRAY_AGG(x ORDER BY x) FROM t",
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true,
            ["[column not visible] OrderByItem: aggregate sort key #1 (t.x) is correlated, but an aggregate ORDER BY computes an outer key into a local column"];
        "SELECT (SELECT ARRAY_AGG(o.x ORDER BY k) FROM u) FROM t o",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                let parameter = subquery.parameter_list[0].column.clone();
                subquery.subquery.for_each_node_mut(|node| {
                    if let NodeMut::OrderByItem(item) = node {
                        item.column_ref.column = parameter.clone();
                    }
                });
            },
            ["[column not visible] OrderByItem: aggregate sort key #1 (t.x) is not visible at the aggregate call"];
    }

    window_keys_are_marked_correlated_when_they_are {
        OUTER_WINDOW_KEYS,
            NodeMut::AnalyticFunctionGroup(group) => set_window_key_correlated(group, false, false),
            ["[column not visible] WindowPartitioning: #1 (t.x) is marked is_correlated=false and so must be produced below"];
        OUTER_WINDOW_KEYS,
            NodeMut::AnalyticFunctionGroup(group) => set_window_key_correlated(group, true, false),
            ["[column not visible] OrderByItem: #1 (t.x) is marked is_correlated=false and so must be produced below"];
        LOCAL_WINDOW_KEYS,
            NodeMut::AnalyticFunctionGroup(group) => set_window_key_correlated(group, false, true),
            ["[column not visible] WindowPartitioning: #2 (t.label) is marked is_correlated=true and so must be passed down as a correlated parameter"];
        LOCAL_WINDOW_KEYS,
            NodeMut::AnalyticFunctionGroup(group) => set_window_key_correlated(group, true, true),
            ["[column not visible] OrderByItem: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter"];
    }

    the_items_of_a_set_operation_match_its_columns {
        "SELECT x FROM t UNION ALL SELECT k FROM u",
            NodeMut::SetOperationItem(item) => item.output_column_list.push(unknown(Type::Int64)),
            [
                "[length mismatch] SetOperationItem: column_list has 1 entries and input_item_list[0].output_column_list has 2",
                "[column not visible] SetOperationItem: branch 0 maps output column #9999 ($unknown.c), which that branch's scan does not produce",
            ];
        "WITH RECURSIVE q AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM q) SELECT * FROM q",
            NodeMut::Scan(Scan::Recursive(scan)) => {
                scan.recursive_term.output_column_list.push(unknown(Type::Int64));
            },
            [
                "[length mismatch] RecursiveScan: data column_list has 1 entries and recursive_term.output_column_list has 2",
                "[column not visible] SetOperationItem: recursive_term maps output column #9999 ($unknown.c), which its scan does not produce",
            ];
        "WITH RECURSIVE q AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM q) SELECT * FROM q",
            NodeMut::Scan(Scan::RecursiveRef(scan)) => {
                scan.column_list.push(unknown(Type::String));
            },
            ["[bad recursive reference] RecursiveRefScan: exposes 2 column(s) where the recursive scan has 1 data column(s)"];
    }

    a_with_reference_matches_its_entry {
        "WITH q AS (SELECT x FROM t) SELECT x FROM q",
            NodeMut::Scan(Scan::WithRef(scan)) => scan.with_query_name = "r".to_owned(),
            ["[bad WITH reference] WithRefScan: names no WITH entry: r"];
        "WITH q AS (SELECT x FROM t) SELECT x FROM q",
            NodeMut::Scan(Scan::WithRef(scan)) => scan.column_list.push(unknown(Type::Int64)),
            ["[bad WITH reference] WithRefScan: q exposes 2 column(s) where its entry's subquery exposes 1"];
        "WITH q AS (SELECT 1 a), r AS (SELECT 'x' a) SELECT * FROM q UNION ALL SELECT LENGTH(a) FROM r",
            NodeMut::Scan(Scan::WithRef(scan)) if scan.with_query_name == "q" => {
                scan.with_query_name = "r".to_owned();
            },
            ["[inconsistent column type] WithRefScan: r column 0 has type INT64 but its entry produces STRING"];
        "WITH q AS (SELECT COLLATE('x', 'und:ci') a), r AS (SELECT 'x' a) \
         SELECT q.a, r.a FROM q CROSS JOIN r",
            NodeMut::Scan(Scan::WithRef(scan)) if scan.with_query_name == "q" => {
                scan.with_query_name = "r".to_owned();
            },
            ["[inconsistent column collation] WithRefScan: r column 0 has a different collation from its entry"];
        "WITH q AS (SELECT 1 a), r AS (SELECT 2 a) SELECT q.a, r.a FROM q CROSS JOIN r",
            NodeMut::WithEntry(entry) if entry.name == "r" => entry.name = "q".to_owned(),
            [
                "[bad WITH reference] WithEntry: duplicate resolved WITH entry name: q",
                "[bad WITH reference] WithRefScan: names no WITH entry: r",
            ];
    }

    the_lists_of_a_pivot_or_unpivot_match {
        "SELECT * FROM t PIVOT(SUM(x) FOR label IN ('a'))",
            NodeMut::PivotColumn(column) => column.pivot_value_index = 1,
            ["[length mismatch] PivotColumn: pivot value index 1 is out of range"];
        UNPIVOT, NodeMut::Scan(Scan::Unpivot(scan)) => scan.label_list.clear(),
            ["[length mismatch] UnpivotScan: label_list has 0 entries and unpivot_arg_list has 1"];
        UNPIVOT, NodeMut::UnpivotArg(arg) => arg.column_list.clear(),
            ["[length mismatch] UnpivotArg: column_list has 0 entries and value_column_list has 1"];
        UNPIVOT, NodeMut::UnpivotArg(arg) => arg.column_list[0] = int64(1),
            ["[type mismatch] UnpivotArg: column_list is not a ColumnRef"];
        UNPIVOT, NodeMut::Scan(Scan::Unpivot(scan)) => scan.column_list.reverse(),
            ["[length mismatch] UnpivotScan: column_list does not retain projected/value/label order"];
        UNPIVOT, NodeMut::Scan(Scan::Unpivot(scan)) => scan.label_column.ty = Type::Float64,
            [
                "[inconsistent column type] OutputColumn: column #4 ($unpivot.k) was minted as FLOAT64 and occurs here as STRING",
                "[inconsistent column type] ProjectScan: column #4 ($unpivot.k) was minted as FLOAT64 and occurs here as STRING",
                "[type mismatch] UnpivotScan: label column has type FLOAT64, not STRING or INT64",
                "[type mismatch] UnpivotScan: label has type STRING, not FLOAT64",
                "[inconsistent column type] UnpivotScan: column #4 ($unpivot.k) was minted as FLOAT64 and occurs here as STRING",
            ];
        UNPIVOT,
            NodeMut::Scan(Scan::Unpivot(scan)) => {
                scan.value_column_list[0].collation = Collation::UndCi;
            },
            [
                "[type mismatch] UnpivotScan: collation UndCi cannot annotate type INT64",
                "[inconsistent column collation] OutputColumn: column #3 ($unpivot.v) was minted with UndCi and occurs here with Unspecified",
                "[inconsistent column collation] ProjectScan: column #3 ($unpivot.v) was minted with UndCi and occurs here with Unspecified",
                "[inconsistent column collation] UnpivotArg: output #3 has collation UndCi, but input #1 has Unspecified",
                "[inconsistent column collation] UnpivotScan: column #3 ($unpivot.v) was minted with UndCi and occurs here with Unspecified",
            ];
    }

    a_change_history_scan_records_its_bounds {
        "SELECT x FROM APPENDS(TABLE t)",
            NodeMut::Scan(Scan::Tvf(scan)) => scan.history_bounds = None,
            ["[misplaced history bounds] TvfScan: history bounds are absent on a call that reads change history"];
        "SELECT x FROM APPENDS(TABLE t)",
            NodeMut::TvfArgument(TvfArgument::Relation(relation)) => {
                relation.scan = ScanSpine::new(Scan::SingleRow);
            },
            [
                "[misplaced history bounds] TvfScan: a history call whose input is a table_argument does not read a table scan",
                "[column not visible] TvfScan: relation argument column #1 is not produced by the argument's own scan",
                "[column not visible] TvfScan: relation argument column #2 is not produced by the argument's own scan",
            ];
    }

    a_table_function_scan_matches_its_signature {
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                scan.argument_list[0] = TvfArgument::Omitted;
                scan.signature.arguments[0] = ConcreteTvfArgument::Omitted;
                scan.function_call_signature.arguments[0].optional = true;
            },
            [];
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                scan.argument_list[0] = TvfArgument::Omitted;
                scan.signature.arguments[0] = ConcreteTvfArgument::Omitted;
            },
            ["[type mismatch] TvfScan: required argument 1 is omitted"];
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                let literal_value = Some(Value::Int64(1));
                let ty = Type::String;
                scan.signature.arguments[0] = ConcreteTvfArgument::Scalar { ty, literal_value };
            },
            ["[type mismatch] TvfScan: argument has type INT64, signature argument has type STRING"];
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                let ty = Type::Int64;
                let literal_value = None;
                scan.signature.arguments[0] = ConcreteTvfArgument::Scalar { ty, literal_value };
            },
            ["[literal value mismatch] TvfScan: the concrete signature carries None, the argument expression carries Some(Int64(1))"];
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                let (nan, ty) = (Value::Float64(f64::NAN), Type::Float64);
                scan.argument_list[0] = TvfArgument::Expr(literal(nan.clone(), ty.clone()));
                scan.function_call_signature.arguments[0] =
                    TableValuedFunctionArgument::scalar("n", ty.clone());
                let literal_value = Some(nan);
                scan.signature.arguments[0] = ConcreteTvfArgument::Scalar { ty, literal_value };
            },
            [];
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => scan.column_list[0].name = "other".into(),
            ["[table index mismatch] TvfScan: column #1 is named other, signature column 0 is named value"];
    }

    calls_match_their_functions_signature {
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::Length);
            },
            ["[type mismatch] FunctionCall: length argument and result types match no fixed registry signature"];
        "SELECT TO_HEX(b'x')",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::ByteLength);
            },
            ["[type mismatch] FunctionCall: byte_length argument and result types match no fixed registry signature"];
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { args, .. }) => args.clear(),
            ["[type mismatch] FunctionCall: abs argument and result types match no fixed registry signature"];
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::Count);
            },
            ["[type mismatch] FunctionCall: count has incompatible kind Aggregate"];
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::RowNumber);
            },
            [
                "[type mismatch] FunctionCall: row_number has incompatible kind Analytic",
                "[type mismatch] FunctionCall: row_number argument and result types match no fixed registry signature",
            ];
        "SELECT SUM(x) FROM t",
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.function = Function::Builtin(BuiltinFunction::Abs);
            },
            ["[type mismatch] AggregateFunctionCall: abs has incompatible kind Scalar"];
        "SELECT SUM(x) OVER () FROM t",
            NodeMut::Expr(Expr::AnalyticFunctionCall(call)) => {
                call.function = Function::Builtin(BuiltinFunction::Abs);
            },
            ["[type mismatch] AnalyticFunctionCall: abs has incompatible kind Scalar"];
        "SELECT CASE WHEN TRUE THEN 1 WHEN FALSE THEN 2 ELSE 3 END",
            NodeMut::Expr(Expr::FunctionCall { signature, args, .. }) => {
                let arguments = vec![
                    SignatureArgument::repeated(Type::String, 2),
                    SignatureArgument::repeated(Type::Int64, 2),
                    SignatureArgument::required(Type::Int64),
                ];
                *signature = CallSignature::of(arguments, args);
            },
            [
                "[type mismatch] FunctionCall: argument 0 has type BOOL, not STRING",
                "[type mismatch] FunctionCall: argument 2 has type BOOL, not STRING",
            ];
    }

    aggregate_calls_belong_in_the_aggregate_list {
        "SELECT COUNT(*) FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(scan)) => {
                scan.base.group_by_list[0].expr = scan.base.aggregate_list[0].expr.clone();
            },
            ["[misplaced aggregate call] AggregateFunctionCall: $count_star stands outside an AggregateScan's aggregate_list, where only a ColumnRef to the computed column is legal"];
        "SELECT x FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(scan)) => {
                scan.base.group_by_list[0].column.collation = Collation::UndCi;
            },
            [
                "[type mismatch] ComputedColumn: collation UndCi cannot annotate type INT64",
                "[inconsistent column collation] OutputColumn: column #3 ($groupby.x) was minted with UndCi and occurs here with Unspecified",
                "[inconsistent column collation] ProjectScan: column #3 ($groupby.x) was minted with UndCi and occurs here with Unspecified",
                "[type mismatch] AggregateScan: collation UndCi cannot annotate type INT64",
                "[inconsistent column collation] AggregateScan: column #3 ($groupby.x) was minted with UndCi and occurs here with Unspecified",
            ];
        "SELECT x, GROUPING(x) FROM t GROUP BY ROLLUP(x)",
            NodeMut::GroupingCall(call) => call.group_by_column = unknown(Type::Int64),
            ["[column not produced] GroupingCall: argument #9999 ($unknown.c) is not produced by group_by_list"];
        "SELECT x, GROUPING(x) FROM t GROUP BY ROLLUP(x)",
            NodeMut::GroupingCall(call) => call.output_column.ty = Type::String,
            [
                "[inconsistent column type] OutputColumn: column #5 ($grouping_call.$grouping_call1) was minted as STRING and occurs here as INT64",
                "[inconsistent column type] ProjectScan: column #5 ($grouping_call.$grouping_call1) was minted as STRING and occurs here as INT64",
                "[type mismatch] GroupingCall: output #5 ($grouping_call.$grouping_call1) has type STRING, not INT64",
                "[inconsistent column type] AggregateScan: column #5 ($grouping_call.$grouping_call1) was minted as STRING and occurs here as INT64",
            ];
    }

    the_options_of_an_aggregation_read_columns_but_no_aggregates {
        PRIVACY,
            NodeMut::ResolvedOption(option) if option.name == "privacy_unit_column" => {
                option.value = Expr::local_column_ref(unknown(Type::Int64));
            },
            ["[column not visible] ColumnRef: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below"];
        PRIVACY,
            NodeMut::Scan(Scan::DifferentialPrivacyAggregate(scan)) => {
                scan.option_list[0].value = scan.base.aggregate_list[0].expr.clone();
            },
            ["[misplaced aggregate call] AggregateFunctionCall: $differential_privacy_count_star stands outside an AggregateScan's aggregate_list, where only a ColumnRef to the computed column is legal"];
        THRESHOLD,
            NodeMut::ResolvedOption(option) if option.name == "privacy_unit_column" => {
                option.value = Expr::local_column_ref(unknown(Type::Int64));
            },
            ["[column not visible] ColumnRef: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below"];
        THRESHOLD,
            NodeMut::Scan(Scan::AggregationThresholdAggregate(scan)) => {
                scan.option_list[0].value = scan.base.aggregate_list[0].expr.clone();
            },
            ["[misplaced aggregate call] AggregateFunctionCall: $count_star stands outside an AggregateScan's aggregate_list, where only a ColumnRef to the computed column is legal"];
        THRESHOLD,
            NodeMut::Scan(Scan::AggregationThresholdAggregate(scan)) => {
                scan.option_list.push(scan.option_list[0].clone());
            },
            ["[invalid option] AggregationThresholdAggregateScan: duplicate option threshold"];
    }

    options_have_a_name {
        "ALTER TABLE t SET OPTIONS(tags += [('a', 'b')])",
            NodeMut::ResolvedOption(option) => option.name.clear(),
            ["[invalid option] ResolvedOption: empty name"];
        "ALTER TABLE t SET OPTIONS(tags += [('a', 'b')])",
            NodeMut::ResolvedOption(option) => option.qualifier = Some("engine".to_owned()),
            ["[invalid option] ResolvedOption: qualified option tags has a compound assignment"];
        "CREATE VIEW v AS SELECT x FROM t GROUP @{h=1} BY x",
            NodeMut::ResolvedOption(option) => option.name.clear(),
            ["[invalid option] ResolvedOption: empty name"];
        "SELECT 1 IN @{h=1} (SELECT 1)",
            NodeMut::ResolvedOption(option) => option.name.clear(),
            ["[invalid option] ResolvedOption: empty name"];
        "@{h=1} MERGE t USING u ON t.x = u.k WHEN MATCHED THEN DELETE",
            NodeMut::ResolvedOption(option) => option.name.clear(),
            ["[invalid option] ResolvedOption: empty name"];
    }

    constructed_values_have_the_types_of_their_parts {
        "SELECT c",
            NodeMut::Expr(Expr::Constant { ty, .. }) => *ty = Type::String,
            [
                "[type mismatch] ComputedColumn: expr has type STRING, not INT64",
                "[inconsistent column type] Constant: node type is STRING, but constant c has type INT64",
            ];
        "SELECT (x, label) FROM t",
            NodeMut::Expr(Expr::MakeStruct { fields, .. }) => {
                fields.pop();
            },
            ["[length mismatch] MakeStruct: fields has 1 entries and struct type fields has 2"];
        "SELECT (x, label) FROM t",
            NodeMut::Expr(Expr::MakeStruct { fields, .. }) => fields.reverse(),
            [
                "[inconsistent column type] MakeStruct: field 0 has type INT64 but its expression has STRING",
                "[inconsistent column type] MakeStruct: field 1 has type STRING but its expression has INT64",
            ];
        FORMATTED_CAST,
            NodeMut::Expr(Expr::Cast { format: Some(format), .. }) => {
                format.time_zone = Some(string("UTC"));
            },
            [];
        FORMATTED_CAST,
            NodeMut::Expr(Expr::Cast { format: Some(format), .. }) => format.format = int64(1),
            ["[type mismatch] Cast: FORMAT has type INT64, not STRING"];
        FORMATTED_CAST,
            NodeMut::Expr(Expr::Cast { format: Some(format), .. }) => {
                format.time_zone = Some(int64(1));
            },
            ["[type mismatch] Cast: AT TIME ZONE has type INT64, not STRING"];
        "SELECT WITH(a AS 1, b AS a + 1, b)",
            NodeMut::Expr(Expr::WithExpr(with)) => {
                let later = with.assignment_list[1].column.clone();
                with.assignment_list[0].expr = Expr::local_column_ref(later);
            },
            ["[column not visible] ColumnRef: #2 ($with_expr.b) is marked is_correlated=false and so must be produced below"];
    }

    in_subqueries_compare_equivalent_types {
        "SELECT 1 IN (SELECT 1)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.in_expr = Some(Box::new(literal(Value::Bool(true), Type::Bool)));
            },
            ["[type mismatch] SubqueryExpr: IN operand has type BOOL, but the output column has type INT64"];
        "SELECT STRUCT(1 AS a) IN (SELECT AS STRUCT 1 AS a)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                let (fields, ty) = (vec![int64(1)], struct_of("b", Type::Int64));
                subquery.in_expr = Some(Box::new(Expr::MakeStruct { fields, ty }));
            },
            [];
        "SELECT (SELECT AS STRUCT 1 AS a)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.ty = struct_of("A", Type::Int64);
            },
            [];
        "SELECT ARRAY(SELECT AS STRUCT 1 AS a)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.ty = Type::Array(Arc::new(struct_of("A", Type::Int64)));
            },
            [];
        "SELECT (SELECT COLLATE('a', 'und:ci'))",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.ty = Type::Int64,
            [
                "[type mismatch] ComputedColumn: expr has type INT64, not STRING",
                "[type mismatch] Expr: collation UndCi cannot annotate type INT64",
                "[type mismatch] SubqueryExpr: SCALAR subquery result has type INT64, not STRING",
            ];
        "SELECT (SELECT 'a')",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.in_collation = Collation::UndCi,
            ["[type mismatch] SubqueryExpr: in_collation is specified for a non-IN subquery"];
        "SELECT ARRAY(SELECT 'a')",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.in_collation = Collation::UndCi,
            ["[type mismatch] SubqueryExpr: in_collation is specified for a non-IN subquery"];
        "SELECT EXISTS(SELECT 'a')",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.in_collation = Collation::UndCi,
            ["[type mismatch] SubqueryExpr: in_collation is specified for a non-IN subquery"];
        "SELECT 1 IN (SELECT 1)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.in_collation = Collation::UndCi,
            [
                "[type mismatch] SubqueryExpr: collation UndCi cannot annotate type INT64",
                "[type mismatch] SubqueryExpr: collation UndCi cannot annotate type INT64",
            ];
    }

    an_array_aggregate_sees_its_element_and_precomputed_columns {
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => array.array = int64(1),
            ["[inconsistent column type] ArrayAggregate: element_column must have the input array's element type"];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => array.element_column.ty = Type::String,
            [
                "[inconsistent column type] ArrayAggregate: element_column must have the input array's element type",
                "[inconsistent column type] ColumnRef: column #2 ($horizontal_aggregate.x) was minted as STRING and occurs here as INT64",
                "[inconsistent column type] ColumnRef: column #2 ($horizontal_aggregate.x) was minted as STRING and occurs here as INT64",
                "[inconsistent column type] ColumnRef: column #2 ($horizontal_aggregate.x) was minted as STRING and occurs here as INT64",
            ];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => {
                array.element_column.collation = Collation::UndCi;
            },
            [
                "[type mismatch] ArrayAggregate: collation UndCi cannot annotate type INT64",
                "[inconsistent column type] ArrayAggregate: element_column must have the input array's element collation",
                "[inconsistent column collation] ColumnRef: column #2 ($horizontal_aggregate.x) was minted with UndCi and occurs here with Unspecified",
                "[inconsistent column collation] ColumnRef: column #2 ($horizontal_aggregate.x) was minted with UndCi and occurs here with Unspecified",
                "[inconsistent column collation] ColumnRef: column #2 ($horizontal_aggregate.x) was minted with UndCi and occurs here with Unspecified",
            ];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => array.aggregate = int64(1),
            [
                "[type mismatch] ComputedColumn: expr has type INT64, not ARRAY<INT64>",
                "[misplaced aggregate call] ArrayAggregate: aggregate must be an AggregateFunctionCall",
            ];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => {
                array.array = Expr::local_column_ref(array.element_column.clone());
            },
            [
                "[inconsistent column type] ArrayAggregate: element_column must have the input array's element type",
                "[column not visible] ColumnRef: #2 ($horizontal_aggregate.x) is marked is_correlated=false and so must be produced below",
            ];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => {
                let computed = &mut array.pre_aggregate_computed_column_list;
                computed[0].expr = Expr::local_column_ref(computed[1].column.clone());
            },
            ["[column not visible] ColumnRef: #4 ($orderby.$orderbycol2) is marked is_correlated=false and so must be produced below"];
        ARRAY_AGGREGATE,
            NodeMut::ComputedColumn(computed) if computed.column.name.as_ref() == "z" => {
                let Expr::ArrayAggregate(array) = &computed.expr else { unreachable!() };
                computed.expr = Expr::local_column_ref(array.element_column.clone());
            },
            [
                "[type mismatch] ComputedColumn: expr has type INT64, not ARRAY<INT64>",
                "[column not visible] ColumnRef: #2 ($horizontal_aggregate.x) is marked is_correlated=false and so must be produced below",
            ];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.where_expr = Some(Box::new(literal(Value::Bool(true), Type::Bool)));
            },
            ["[contradictory statement modifiers] ArrayAggregate: horizontal aggregates cannot filter rows or group multiple levels"];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.multi_level = Some(Box::new(AggregateGrouping {
                    group_by_list: vec![ComputedColumn {
                        column: unknown(Type::Int64),
                        expr: int64(1),
                    }],
                    hint_list: Vec::new(),
                    aggregate_list: Vec::new(),
                    having_expr: None,
                }));
            },
            [
                "[contradictory statement modifiers] ArrayAggregate: horizontal aggregates cannot filter rows or group multiple levels",
                "[column not visible] OrderByItem: aggregate sort key #3 ($orderby.$orderbycol1) is not visible at the aggregate call",
                "[column not visible] OrderByItem: aggregate sort key #4 ($orderby.$orderbycol2) is not visible at the aggregate call",
                "[column not visible] ColumnRef: #2 ($horizontal_aggregate.x) is marked is_correlated=false and so must be produced below",
            ];
    }

    graph_scans_match_the_graphs_elements {
        "GRAPH g MATCH (a:Person) RETURN 1 AS x",
            NodeMut::Scan(Scan::GraphNode(scan)) => {
                let edge = GraphElementType::new(["g"], GraphElementKind::Edge, Vec::new());
                scan.column_list[0].ty = Type::GraphElement(Arc::new(edge));
            },
            [
                "[inconsistent column type] GraphPatternScan: column #1 ($element_table.a) was minted as GRAPH_EDGE(g)<> and occurs here as GRAPH_NODE(g)<id INT64>",
                "[inconsistent column type] GraphPathScan.head: column #1 ($element_table.a) was minted as GRAPH_EDGE(g)<> and occurs here as GRAPH_NODE(g)<id INT64>",
                "[inconsistent column type] GraphPathScan.tail: column #1 ($element_table.a) was minted as GRAPH_EDGE(g)<> and occurs here as GRAPH_NODE(g)<id INT64>",
                "[column not produced] GraphPathScan: unquantified path head is not its first input element",
                "[column not produced] GraphPathScan: unquantified path tail is not its final input element",
                "[inconsistent column type] GraphPathScan: column #1 ($element_table.a) was minted as GRAPH_EDGE(g)<> and occurs here as GRAPH_NODE(g)<id INT64>",
                "[type mismatch] GraphNodeScan: output is Edge, expected Node",
                "[bad graph reference] GraphNodeScan: element type tables do not match target_element_table_list",
                "[inconsistent column type] GraphRefScan: column #1 ($element_table.a) was minted as GRAPH_EDGE(g)<> and occurs here as GRAPH_NODE(g)<id INT64>",
            ];
        "GRAPH g MATCH (a:Person) RETURN 1 AS x",
            NodeMut::Scan(Scan::GraphNode(scan)) => {
                let properties = vec![GraphPropertyType::new("id", Type::Int64)];
                scan.column_list[0].ty = Type::GraphElement(Arc::new(
                    GraphElementType::new_with_element_tables(
                        ["g"], GraphElementKind::Node, ["PERSON"], properties,
                    ),
                ));
            },
            [];
        "GRAPH g MATCH (a:Person) RETURN 1 AS x",
            NodeMut::Scan(Scan::GraphNode(scan)) => {
                let target = Arc::clone(&scan.target_element_table_list[0]);
                scan.target_element_table_list.push(target);
            },
            ["[bad graph reference] GraphNodeScan: element type tables do not match target_element_table_list"];
        "GRAPH g MATCH (a:Person) RETURN 1 AS x",
            NodeMut::Scan(Scan::GraphPath(scan)) => scan.tail.id = UNKNOWN,
            ["[column not produced] GraphPathScan: unquantified path tail is not its final input element"];
        "GRAPH g MATCH (a:Person) RETURN a.id AS x",
            NodeMut::Expr(Expr::GraphGetElementProperty(property)) => property.ty = Type::String,
            [
                "[type mismatch] ComputedColumn: expr has type STRING, not INT64",
                "[type mismatch] GraphGetElementProperty: property `id` has type INT64, but node reports STRING",
            ];
        "GRAPH g LET a = 1 LET b = 2 RETURN b",
            NodeMut::Scan(Scan::GraphLinear(linear)) if linear.scan_list.len() == 3 => {
                let graph_ref = |scan: &Scan| {
                    let column_list = scan.column_list().to_vec();
                    Scan::GraphRef(GraphRefScan { column_list })
                };
                let (inherited, following) =
                    (graph_ref(&linear.scan_list[0]), graph_ref(&linear.scan_list[1]));
                let second = std::mem::replace(&mut linear.scan_list[1], Scan::SingleRow);
                linear.scan_list[1] = Scan::GraphLinear(GraphLinearScan {
                    column_list: second.column_list().to_vec(),
                    scan_list: vec![inherited, second, following],
                });
            },
            [];
        "GRAPH g LET a = 1 LET b = 2 RETURN b",
            NodeMut::Scan(Scan::GraphRef(scan)) if !scan.column_list.is_empty() => {
                scan.column_list[0] = unknown(Type::Int64);
            },
            [
                "[bad graph reference] GraphRefScan: column #9999 ($unknown.c) is not produced by the preceding operator",
                "[column not visible] ColumnRef: #2 ($graph_table.b) is marked is_correlated=false and so must be produced below",
            ];
    }

    graph_definitions_find_labels_and_properties_in_any_case {
        GRAPH,
            NodeMut::CreatePropertyGraphStmt(graph) => {
                rename_property(graph, "ID");
            },
            [];
        GRAPH,
            NodeMut::CreatePropertyGraphStmt(graph) => rename_property(graph, "idx"),
            [
                "[bad graph reference] GraphPropertyDefinition: idx is not in the statement's property_declaration_list",
                "[bad graph reference] GraphElementLabel: idx is not in the statement's property_declaration_list",
            ];
        GRAPH,
            NodeMut::GraphElementTable(table) => table.label_name_list[0] = "PERSON".to_owned(),
            [];
        GRAPH,
            NodeMut::GraphElementTable(table) => table.label_name_list[0] = "Persons".to_owned(),
            ["[bad graph reference] GraphElementTable: label Persons is not in the statement's label_list"];
    }

    dml_lists_match_the_target {
        "INSERT INTO t (x, label) VALUES (1, 'a')",
            NodeMut::InsertRow(row) => {
                row.value_list.pop();
            },
            ["[length mismatch] InsertRow: insert_column_list has 2 entries and row_list[0].value_list has 1"];
        "DELETE FROM t WHERE x = 1",
            NodeMut::DeleteStmt(delete) => {
                delete.column_access_list.pop();
            },
            ["[length mismatch] DeleteStmt: table_scan.column_list has 1 entries and column_access_list has 0"];
        "UPDATE t SET x = 1 WHERE x = 0",
            NodeMut::UpdateItem(item) => {
                item.target = Expr::local_column_ref(unknown(Type::Int64));
            },
            [
                "[column not visible] UpdateItem: SET target #9999 ($unknown.c) is not a column of the target scan",
                "[column not visible] ColumnRef: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below",
            ];
        "UPDATE structured SET s.a = 1 WHERE true",
            NodeMut::UpdateItem(item) => item.target = int64(1),
            ["[malformed field path] UpdateItem: SET target of type INT64 is not a chain of field accesses over a column reference"];
        "UPDATE structured SET s.a = 1 WHERE true",
            NodeMut::UpdateItem(item) => {
                let Expr::GetStructField { expr, .. } = &mut item.target else { unreachable!() };
                **expr = Expr::local_column_ref(unknown(expr.ty().clone()));
            },
            [
                "[column not visible] UpdateItem: SET target #9999 ($unknown.c) is not a column of the target scan",
                "[column not visible] ColumnRef: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below",
            ];
        "MERGE t USING u ON t.x = u.k WHEN MATCHED THEN UPDATE SET x = 1",
            NodeMut::MergeWhen(when) => when.update_item_list.clear(),
            ["[length mismatch] MergeWhen: update_item_list does not fit the Update action at index 0"];
    }

    a_view_records_the_query_it_has {
        VIEW, NodeMut::CreateViewStmt(view) => view.base.sql.clear(),
            ["[unrecorded written SQL] CreateViewStmt: the SQL of the view body was not recorded"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => view.base.sql.clear(),
            ["[unrecorded written SQL] CreateMaterializedViewStmt: the SQL of the view body was not recorded"];
        REPLICA,
            NodeMut::CreateMaterializedViewStmt(view) => {
                let source = view.replica_source.clone().unwrap();
                view.base.query = Some(Scan::Table(Box::new(source)));
                view.base.sql = "REPLICA OF u".to_owned();
            },
            ["[contradictory statement modifiers] CreateMaterializedViewStmt: a query and a replica source cannot both be present"];
        REPLICA,
            NodeMut::CreateMaterializedViewStmt(view) => {
                view.base.sql_security = SqlSecurity::Invoker;
            },
            ["[contradictory statement modifiers] CreateMaterializedViewStmt: SQL SECURITY cannot be specified with AS REPLICA OF"];
        REPLICA,
            NodeMut::CreateMaterializedViewStmt(view) => view.base.sql = "SELECT 1".to_owned(),
            ["[contradictory statement modifiers] CreateMaterializedViewStmt: a view with no query carries the SQL of one"];
    }

    a_view_declares_the_columns_it_outputs {
        VIEW,
            NodeMut::CreateViewStmt(view) => {
                view.base.output_column_list[0].column = unknown(Type::Int64);
            },
            ["[column not visible] CreateViewStmt: output column x names #9999 ($unknown.c), which the query does not produce"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => {
                view.base.output_column_list[0].column = unknown(Type::Int64);
            },
            ["[column not visible] CreateMaterializedViewStmt: output column x names #9999 ($unknown.c), which the query does not produce"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => {
                view.base.column_definition_list[0].ty = Type::String;
            },
            ["[type mismatch] CreateMaterializedViewStmt: column definition x is STRING where the output column it matches is INT64"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => view.base.column_definition_list.clear(),
            ["[length mismatch] CreateMaterializedViewStmt: output_column_list has 1 entries and column_definition_list has 0"];
    }

    a_value_table_has_one_anonymous_column {
        "SELECT AS STRUCT 1 AS a",
            NodeMut::QueryStmt(query) => query.output_columns.push(query.output_columns[0].clone()),
            ["[value table shape] QueryStmt: a value table produces exactly one output column; this one has 2"];
        "SELECT AS STRUCT 1 AS a",
            NodeMut::QueryStmt(query) => query.output_columns[0].name = "named".into(),
            ["[value table shape] QueryStmt: a value table's output column is anonymous; this one is named named"];
        "SELECT AS STRUCT 1 AS a",
            NodeMut::QueryStmt(query) => {
                query.output_columns[0].name = "named".into();
                query.is_value_table = false;
            },
            [];
        VIEW,
            NodeMut::CreateViewStmt(view) => {
                view.base.is_value_table = true;
                view.base.output_column_list[0].name = "$value_column".into();
            },
            [];
        VIEW,
            NodeMut::CreateViewStmt(view) => view.base.is_value_table = true,
            ["[value table shape] CreateViewStmt: a value table's output column is anonymous; this one is named x"];
        VIEW,
            NodeMut::CreateViewStmt(view) => {
                view.base.is_value_table = true;
                view.base.output_column_list.clear();
                view.base.column_definition_list.clear();
            },
            ["[value table shape] CreateViewStmt: a value table produces exactly one output column; this one has 0"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => {
                view.base.is_value_table = true;
                view.base.output_column_list[0].name = "$value_column".into();
            },
            [];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => view.base.is_value_table = true,
            ["[value table shape] CreateMaterializedViewStmt: a value table's output column is anonymous; this one is named x"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => {
                view.base.is_value_table = true;
                view.base.output_column_list.clear();
                view.base.column_definition_list.clear();
            },
            ["[value table shape] CreateMaterializedViewStmt: a value table produces exactly one output column; this one has 0"];
        REPLICA,
            NodeMut::CreateMaterializedViewStmt(view) => view.base.is_value_table = true,
            [];
    }

    an_alter_touches_a_column_once {
        TWO_ADDS,
            NodeMut::AlterObjectStmt(alter) => {
                let AlterAction::AddColumn(second) = &mut alter.alter_action_list[1] else {
                    unreachable!()
                };
                second.column_definition.name = "a".to_owned();
            },
            ["[malformed alter action] AlterTableStmt: column added twice: a"];
        TWO_ADDS,
            NodeMut::AlterObjectStmt(alter) => alter.alter_action_list[1] = drop_column("a"),
            ["[malformed alter action] AlterTableStmt: newly added column is being dropped: a"];
        TWO_DROPS,
            NodeMut::AlterObjectStmt(alter) => alter.alter_action_list[1] = drop_column("x"),
            ["[malformed alter action] AlterTableStmt: column dropped twice: x"];
        "ALTER TABLE t RENAME COLUMN x TO y",
            NodeMut::AlterObjectStmt(alter) => {
                alter.alter_action_list.push(AlterAction::DropPrimaryKey { is_if_exists: true });
            },
            ["[malformed alter action] AlterTableStmt: RENAME COLUMN cannot be used with another alter action"];
    }

    an_alter_action_names_its_column {
        "ALTER TABLE t ALTER COLUMN x SET OPTIONS(description = 'd')",
            NodeMut::AlterAction(AlterAction::AlterColumnOptions { column, .. }) => column.clear(),
            ["[malformed alter action] AlterColumnOptionsAction: names an empty column"];
        "ALTER TABLE t ALTER COLUMN x DROP NOT NULL",
            NodeMut::AlterAction(AlterAction::AlterColumnDropNotNull { column, .. }) => column.clear(),
            ["[malformed alter action] AlterColumnDropNotNullAction: names an empty column"];
        "ALTER TABLE t ALTER COLUMN x DROP DEFAULT",
            NodeMut::AlterAction(AlterAction::AlterColumnDropDefault { column, .. }) => column.clear(),
            ["[malformed alter action] AlterColumnDropDefaultAction: names an empty column"];
    }

    an_alter_action_is_valid_for_its_object {
        "ALTER TABLE t ADD COLUMN a INT64",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::View,
            ["[malformed alter action] AlterViewStmt: ALTER VIEW does not support the action ADD COLUMN"];
        "ALTER TABLE t RENAME TO u",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::Schema,
            ["[malformed alter action] AlterSchemaStmt: ALTER SCHEMA does not support the action RENAME TO"];
        "ALTER TABLE t ALTER COLUMN x SET OPTIONS(description = 'd')",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::Model,
            ["[malformed alter action] AlterModelStmt: ALTER MODEL does not support the action ALTER COLUMN SET OPTIONS"];
        "ALTER TABLE t SET DEFAULT COLLATE 'und:ci'",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::View,
            ["[malformed alter action] AlterViewStmt: ALTER VIEW does not support the action SET DEFAULT COLLATE"];
        "ALTER TABLE t DROP PRIMARY KEY",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::Model,
            ["[malformed alter action] AlterModelStmt: ALTER MODEL does not support the action DROP PRIMARY KEY"];
        "ALTER TABLE t DROP PRIMARY KEY, DROP CONSTRAINT c",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::View,
            [];
        "ALTER TABLE t ALTER COLUMN x SET OPTIONS(description = 'd')",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::MaterializedView,
            [];
    }

    type_parameters_fit_their_type {
        "ALTER TABLE t ALTER COLUMN x SET DATA TYPE NUMERIC",
            NodeMut::AlterAction(AlterAction::AlterColumnSetDataType(set)) => {
                let precision = ParameterBound::Integer(5);
                let parameters = TypeParameters::NumericDigits { precision, scale: 1 };
                set.updated_type_parameters = parameters;
                set.updated_type_parameter_tree.parameters = parameters;
                set.updated_annotations = Some(ColumnAnnotations {
                    type_parameters: parameters,
                    ..ColumnAnnotations::default()
                });
                set.updated_type = Type::Int64;
            },
            [
                "[type mismatch] AlterColumnSetDataTypeAction: type parameters NumericDigits { precision: Integer(5), scale: 1 } cannot annotate type INT64",
                "[type mismatch] AlterColumnSetDataTypeAction: updated type parameter tree TypeParameterTree { parameters: NumericDigits { precision: Integer(5), scale: 1 }, children: [] } cannot annotate type INT64",
                "[type mismatch] ColumnAnnotations: type parameters NumericDigits { precision: Integer(5), scale: 1 } cannot annotate type INT64",
            ];
        "CREATE TABLE d.n (x INT64 NOT NULL)",
            NodeMut::ColumnAnnotations(annotations) => {
                annotations.type_parameters =
                    TypeParameters::StringLength(ParameterBound::Integer(5));
            },
            ["[type mismatch] ColumnAnnotations: type parameters StringLength(Integer(5)) cannot annotate type INT64"];
        "CREATE TABLE d.n (x INT64 NOT NULL)",
            NodeMut::ColumnAnnotations(annotations) => {
                let precision = ParameterBound::Integer(5);
                annotations.type_parameters = TypeParameters::NumericDigits { precision, scale: 2 };
            },
            ["[type mismatch] ColumnAnnotations: type parameters NumericDigits { precision: Integer(5), scale: 2 } cannot annotate type INT64"];
        "CREATE TABLE d.n (x STRING(5))",
            NodeMut::ColumnAnnotations(annotations) => {
                annotations.type_parameters =
                    TypeParameters::StringLength(ParameterBound::Integer(0));
            },
            ["[type mismatch] ColumnAnnotations: type parameters StringLength(Integer(0)) cannot annotate type STRING"];
        "CREATE TABLE d.n (a INT64, PRIMARY KEY (a) NOT ENFORCED)",
            NodeMut::PrimaryKey(key) => key.column_offset_list = vec![7],
            ["[length mismatch] CreateTableStmt: PRIMARY KEY names column offset 7, past the end of the 1 column(s)"];
    }

    a_procedure_has_a_body_or_a_language {
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => {
                procedure.argument_name_list.pop();
            },
            ["[length mismatch] CreateProcedureStmt: argument_name_list has 1 entries and signature arguments has 2"];
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => {
                procedure.argument_name_list[0] = "b".to_owned();
            },
            ["[unrecorded written SQL] CreateProcedureStmt: argument_name_list names \"b\" where the signature names \"a\""];
        "CREATE PROCEDURE d.p(a INT64, t TABLE<x INT64>) OPTIONS(strict_mode=FALSE) BEGIN SELECT 1; END",
            NodeMut::CreateProcedureStmt(procedure) => {
                procedure.signature.arguments[1].mode = ProcedureParameterMode::InOut;
            },
            ["[contradictory statement modifiers] CreateProcedureStmt: table argument \"t\" carries mode Some(\"INOUT\"), which only a scalar argument can have"];
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => procedure.language = "python".to_owned(),
            ["[contradictory statement modifiers] CreateProcedureStmt: procedure_body is present and language is present; exactly one is required"];
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => procedure.procedure_body.clear(),
            ["[contradictory statement modifiers] CreateProcedureStmt: procedure_body is absent and language is absent; exactly one is required"];
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => procedure.code = "print(1)".to_owned(),
            ["[contradictory statement modifiers] CreateProcedureStmt: code is present where language is absent"];
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => {
                procedure.external_security = SqlSecurity::Definer;
            },
            ["[contradictory statement modifiers] CreateProcedureStmt: external_security is set on a procedure with a BEGIN...END body"];
        "CALL BQ.ABORT_SESSION()",
            NodeMut::CallStmt(call) => call.procedure_name_path = vec!["other".to_owned()],
            ["[contradictory statement modifiers] CallStmt: system procedure identity, signature and arguments disagree"];
        "CALL BQ.ABORT_SESSION()",
            NodeMut::CallStmt(call) => call.signature = SystemProcedure::AbortSession.signature(1),
            ["[contradictory statement modifiers] CallStmt: system procedure identity, signature and arguments disagree"];
    }
}

fn rename_property(graph: &mut CreatePropertyGraphStmt, name: &str) {
    let definition = &mut graph.node_table_list[0].property_definition_list[0];
    definition.property_declaration_name = name.to_owned();
    graph.label_list[0].property_declaration_name_list[0] = name.to_owned();
}

#[test]
fn a_deep_join_is_validated_without_recursion() {
    let mut statement = analyzed("SELECT 1 AS a");
    let Statement::Query(query) = &mut statement else {
        unreachable!();
    };
    let Scan::Project(project) = &mut query.query else {
        unreachable!();
    };
    project.input = ScanSpine::new(deep_chain(DEEP));
    assert_eq!(validate(&statement), []);
}

#[test]
fn a_literals_value_has_its_type() {
    let number = Value::Int64(1);
    let text = || Value::String("text".into());
    let point = || Value::Geography(geography::point(1.0, 2.0).unwrap());
    let nested = "STRUCT<a INT64, b ARRAY<STRING>>";
    let array = |elements: &[Value]| Value::Array(elements.to_vec());
    let struct_of = |fields: &[Value]| Value::Struct(fields.to_vec());
    for (ty, value, is_valid) in [
        ("INT64", number.clone(), true),
        ("INT64", text(), false),
        ("GEOGRAPHY", Value::Geography(Geography::Empty), true),
        ("GEOGRAPHY", text(), false),
        ("STRING", Value::Geography(Geography::Empty), false),
        ("ARRAY<INT64>", array(&[]), true),
        ("ARRAY<INT64>", array(&[Value::Null, number.clone()]), true),
        ("ARRAY<INT64>", array(&[Value::Null, text()]), false),
        (
            "STRUCT<g ARRAY<GEOGRAPHY>>",
            struct_of(&[array(&[Value::Null, point()])]),
            true,
        ),
        (
            nested,
            struct_of(&[Value::Null, array(&[Value::Null, text()])]),
            true,
        ),
        (nested, array(&[]), false),
        (nested, struct_of(std::slice::from_ref(&number)), false),
        (nested, struct_of(&[text(), Value::Null]), false),
        (nested, struct_of(&[Value::Null, array(&[number])]), false),
    ] {
        let sql = format!("SELECT CAST(NULL AS {ty})");
        let changed = changed!(&sql, NodeMut::Expr(Expr::Literal { value: old, .. }) => {
            *old = value.clone();
        });
        let kinds: Vec<_> = validate(&changed).iter().map(|found| found.kind).collect();
        let expected = [ViolationKind::LiteralValueMismatch];
        let expected = if is_valid { &[][..] } else { &expected };
        assert_eq!(kinds, expected, "{ty}: {value:?}");
    }
}

#[test]
fn a_call_has_the_arguments_its_signature_binds() {
    let mut without_type = SignatureArgument::any_type(ArgumentCardinality::Required);
    without_type.occurrences = 1;
    let repeated = |occurrences| SignatureArgument::repeated(Type::Int64, occurrences);
    for (arguments, expected) in [
        (
            vec![SignatureArgument::required(Type::String)],
            ViolationKind::TypeMismatch,
        ),
        (vec![without_type], ViolationKind::TypeMismatch),
        (
            vec![SignatureArgument::typed(
                Type::Int64,
                ArgumentCardinality::Required,
                0,
            )],
            ViolationKind::LengthMismatch,
        ),
        (
            vec![SignatureArgument::optional(Type::Int64, 2)],
            ViolationKind::LengthMismatch,
        ),
        (vec![repeated(0)], ViolationKind::LengthMismatch),
        (
            vec![repeated(usize::MAX), repeated(1)],
            ViolationKind::LengthMismatch,
        ),
    ] {
        let changed = changed!("SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { signature, args, .. }) => {
                *signature = CallSignature::of(arguments.clone(), args);
            }
        );
        let mut found = validate(&changed).into_iter();
        assert!(found.any(|found| found.kind == expected), "{arguments:?}");
    }
}

#[test]
fn a_computed_column_has_the_type_of_its_expression() {
    for sql in [
        "SELECT x + 1 FROM t",
        "SELECT x, SUM(x) FROM t GROUP BY x",
        "SELECT SUM(x) OVER (PARTITION BY x ORDER BY x) FROM t",
        "SELECT WITH(a AS x, b AS a + 1, b) FROM t",
    ] {
        let mut ids = Vec::new();
        analyzed(sql).for_each_node_mut(|node| {
            if let NodeMut::ComputedColumn(computed) = node {
                ids.push(computed.column.id);
            }
        });
        assert!(!ids.is_empty(), "{sql}");
        for id in ids {
            let changed = changed!(sql,
                NodeMut::ComputedColumn(computed) if computed.column.id == id => {
                    computed.expr = string("wrong type");
                }
            );
            let expected = "[type mismatch] ComputedColumn: expr has type STRING, not INT64";
            assert_eq!(violations(&changed), [expected], "{sql}: column {id}");
        }
    }
    let array = |ty| Type::Array(Arc::new(ty));
    for (sql, wrap) in [
        ("SELECT CAST(NULL AS STRUCT<field INT64>)", None),
        (
            "SELECT CAST(NULL AS ARRAY<STRUCT<field INT64>>)",
            Some(&array as &dyn Fn(Type) -> Type),
        ),
        (
            "SELECT CAST(NULL AS STRUCT<outer_field STRUCT<field INT64>>)",
            Some(&|ty| struct_of("outer_field", ty)),
        ),
    ] {
        for (name, field_type, is_valid) in [
            ("FIELD", Type::Int64, true),
            ("other", Type::Int64, false),
            ("field", Type::String, false),
        ] {
            let ty = struct_of(name, field_type);
            let ty = wrap.map_or_else(|| ty.clone(), |wrap| wrap(ty.clone()));
            let changed = changed!(sql, NodeMut::Expr(Expr::Literal { ty: old, .. }) => {
                *old = ty.clone();
            });
            let found = validate(&changed);
            let nodes: Vec<_> = found.iter().map(|found| found.node).collect();
            let expected: &[_] = if is_valid { &[] } else { &["ComputedColumn"] };
            assert_eq!(nodes, expected, "{sql}: {ty:?}");
        }
    }
}

#[test]
fn a_hint_reads_no_columns() {
    for sql in [
        "SELECT LENGTH(label) @{h='v'} FROM t",
        "SELECT 1 IN @{h='v'} (SELECT 1)",
        "SELECT SUM(x) OVER (ORDER @{h='v'} BY label) FROM t",
        "CREATE VIEW v AS SELECT @{h='v'} 1 AS y",
        "CREATE VIEW v AS SELECT x FROM t @{h='v'}",
        "@{h='v'} DELETE FROM t WHERE true",
    ] {
        let changed = changed!(sql, NodeMut::ResolvedOption(option) if option.name == "h" => {
            option.value = Expr::local_column_ref(unknown(Type::Int64));
        });
        let mut found = validate(&changed).into_iter();
        assert!(
            found.any(|found| found.kind == ViolationKind::InvalidOption),
            "{sql}"
        );
    }
}

#[test]
fn a_subquery_has_the_type_columns_and_operand_of_its_kind() {
    let check = |sql: &str, change: &dyn Fn(&mut SubqueryExpr), expected| {
        let changed =
            changed!(sql, NodeMut::Expr(Expr::SubqueryExpr(subquery)) => change(subquery));
        let found = validate(&changed).into_iter();
        let found = found.filter(|found| found.node == "SubqueryExpr");
        let kinds: Vec<_> = found.map(|found| found.kind).collect();
        assert_eq!(kinds, [expected], "{sql}");
    };
    for (sql, has_columns) in [
        ("SELECT (SELECT 1)", true),
        ("SELECT ARRAY(SELECT 1)", true),
        ("SELECT 1 IN (SELECT 1)", true),
        ("SELECT EXISTS(SELECT 1)", false),
    ] {
        for ty in [Type::String, Type::Array(Arc::new(Type::String))] {
            check(
                sql,
                &|subquery| subquery.ty = ty.clone(),
                ViolationKind::TypeMismatch,
            );
        }
        check(
            sql,
            &|subquery| {
                let operand = subquery.in_expr.take();
                subquery.in_expr = operand.is_none().then(|| Box::new(int64(1)));
            },
            ViolationKind::ContradictoryStatementModifiers,
        );
        for count in [0, 2] {
            let resize = |subquery: &mut SubqueryExpr| {
                let columns = subquery.subquery.column_list_mut().unwrap();
                columns.resize(count, columns[0].clone());
            };
            if has_columns {
                check(sql, &resize, ViolationKind::LengthMismatch);
            }
        }
    }
}

#[test]
fn analyzed_trees_are_valid() {
    for sql in [
        "SELECT COALESCE(1, 2, 3)",
        "SELECT CASE WHEN TRUE THEN 1 WHEN FALSE THEN 2 ELSE 3 END",
        "SELECT CASE 1 WHEN 1 THEN 'one' WHEN 2 THEN 'two' ELSE 'other' END",
        "SELECT JSON_OBJECT('a', 1, 'b', 'text')",
        "SELECT FORMAT('%d %s', 1, 'text')",
        "SELECT JSON_STRIP_NULLS(JSON '{\"a\":null}', include_arrays => FALSE)",
        "SELECT REGEXP_REPLACE('hello', 'l', 'x')",
        "SELECT ROUND(1.2, 1)",
        "SELECT ARRAY_IS_DISTINCT(ERROR('x'))",
        "SELECT SUM(x), COUNT(*) FROM t",
        "SELECT SUM(x) OVER(), ROW_NUMBER() OVER() FROM t",
        "SELECT (SELECT AS STRUCT 1 AS a, 'x' AS b)",
        "SELECT ARRAY(SELECT AS STRUCT 1 AS a, 'x' AS b)",
        "SELECT EXISTS(SELECT 1, 'x')",
        "SELECT EXISTS(SELECT AS VALUE 1)",
        "SELECT 1 IN (SELECT 1.0)",
        "SELECT STRUCT(1 AS a) IN (SELECT AS STRUCT 1 AS b)",
        "SELECT COLLATE('a', 'und:ci') IN (SELECT 'A')",
        "WITH q AS (SELECT 1 a) SELECT (WITH q AS (SELECT 'inner' a) SELECT a FROM q), a FROM q",
        "SELECT (SELECT m FROM u MATCH_RECOGNIZE(ORDER BY o.x MEASURES MAX(k) AS m \
         PATTERN (a) DEFINE a AS TRUE)) FROM t o",
    ] {
        analyzed(sql);
    }
}
