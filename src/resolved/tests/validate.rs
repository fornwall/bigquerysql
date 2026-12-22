use super::deep_chains::{DEEP, deep_chain};
use super::*;
use crate::catalog::GraphPropertyValue;
use crate::encoding::geography;
use crate::function::BuiltinFunction;
use crate::resolved::validate::validate;
use crate::types::TypeParameters;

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
const MATCH_RECOGNIZE: &str = "SELECT * FROM t MATCH_RECOGNIZE(PARTITION BY x ORDER BY label \
                               MEASURES COUNT(*) AS n PATTERN (a) DEFINE a AS TRUE)";
const THRESHOLD: &str = "SELECT WITH AGGREGATION_THRESHOLD \
                         OPTIONS(threshold=1, privacy_unit_column=x) COUNT(*) FROM t";
const TWO_ADDS: &str = "ALTER TABLE t ADD COLUMN a INT64, ADD COLUMN b INT64";
const MULTI_LEVEL: &str = "SELECT SUM(SUM(x) GROUP BY x) FROM t";
const FORMATTED_CAST: &str = "SELECT CAST('a' AS BYTES FORMAT 'hex')";

fn subquery() -> Expr {
    let statement = analyzed("SELECT (SELECT CURRENT_TIMESTAMP()) AS ts");
    let subquery = statement.descendants().find_map(|node| match node {
        Node::Expr(expr @ Expr::SubqueryExpr(_)) => Some(expr.clone()),
        _ => None,
    });
    subquery.unwrap()
}

violations! {
    column_references_are_in_scope {
        SELECT_X,
            NodeMut::Expr(Expr::ColumnRef { column, .. }) => column.id = UNKNOWN,
            ["[column not visible] ColumnRef: #9999 (t.x) is marked is_correlated=false and so must be produced below"];
        SELECT_X,
            NodeMut::Expr(Expr::ColumnRef { is_correlated, .. }) => *is_correlated = true,
            ["[column not visible] ColumnRef: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter"];
        "SELECT x FROM t",
            NodeMut::QueryStmt(query) => query.output_columns[0].column = unknown(Type::Int64),
            ["[column not visible] QueryStmt: output column x names #9999 ($unknown.c), which the query does not produce"];
        "SELECT COUNT(*) FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(scan)) => {
                let leaked = scan.input.column_list()[0].clone();
                scan.base.column_list.push(leaked);
            },
            ["[column not produced] AggregateScan: exposes #1 (t.x), which neither its input produces nor it computes"];
        CORRELATED,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.parameter_list.clear(),
            ["[column not visible] ColumnRef: #1 (t.x) is marked is_correlated=true and so must be passed down as a correlated parameter"];
        "SELECT (SELECT x + k) FROM t, u",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.parameter_list.reverse(),
            ["[unordered parameter list] SubqueryExpr: parameter_list is not strictly increasing by column id"];
        "SELECT v + 1 AS w FROM one_row()",
            NodeMut::Scan(Scan::Project(scan)) => {
                let Scan::Tvf(input) = &*scan.input else { unreachable!() };
                scan.exprs[0].column.id = input.column_list[0].id;
            },
            [
                "[duplicate column id] ComputedColumn: #1 ($query.w) was already defined as #1 (one_row.v)",
                "[column not produced] ProjectScan: exposes #2 ($query.w), which neither its input produces nor it computes",
            ];
        "SELECT ARRAY_AGG(x ORDER BY x) FROM t",
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true,
            ["[column not visible] OrderByItem: aggregate sort key #1 (t.x) is correlated, but an aggregate ORDER BY computes an outer key into a local column"];
        OUTER_WINDOW_KEYS,
            NodeMut::AnalyticFunctionGroup(group) => {
                group.partition_by.as_mut().unwrap().partition_by_list[0].is_correlated = false;
            },
            ["[column not visible] WindowPartitioning: #1 (t.x) is marked is_correlated=false and so must be produced below"];
    }

    scans_expose_what_they_read {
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
        SNAPSHOT,
            NodeMut::Scan(Scan::Table(scan)) => {
                scan.for_system_time_expr = Some(Box::new(int64(1)));
            },
            ["[type mismatch] TableScan: for_system_time_expr has type INT64, not TIMESTAMP"];
        "SELECT 1 AS a FROM t FOR SYSTEM_TIME AS OF CURRENT_TIMESTAMP()",
            NodeMut::Scan(Scan::Table(scan)) => {
                scan.for_system_time_expr = Some(Box::new(subquery()));
            },
            ["[non-constant snapshot] TableScan: a FOR SYSTEM_TIME AS OF expression BigQuery cannot evaluate"];
        "SELECT 1 FROM UNNEST([1])",
            NodeMut::Scan(Scan::Array(scan)) => {
                scan.array_expr_list.push(scan.array_expr_list[0].clone());
                scan.element_column_list.push(unknown(Type::Int64));
            },
            ["[length mismatch] ArrayScan: array_expr_list has 2 entries, but UNNEST requires exactly one"];
        ARRAY_JOIN,
            NodeMut::Scan(Scan::Array(scan)) => {
                let element = Expr::local_column_ref(scan.element_column_list[0].clone());
                let Expr::FunctionCall { args, .. } = &mut scan.array_expr_list[0] else {
                    unreachable!()
                };
                args[0] = element;
            },
            ["[column not visible] ColumnRef: #3 ($array.a) is marked is_correlated=false and so must be produced below"];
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
        "SELECT x FROM t UNION ALL SELECT k FROM u",
            NodeMut::SetOperationItem(item) => item.output_column_list.push(unknown(Type::Int64)),
            [
                "[length mismatch] SetOperationItem: column_list has 1 entries and input_item_list[0].output_column_list has 2",
                "[column not visible] SetOperationItem: branch 0 maps output column #9999 ($unknown.c), which that branch's scan does not produce",
            ];
        "WITH RECURSIVE q AS (SELECT 1 AS n UNION ALL SELECT n + 1 FROM q) SELECT * FROM q",
            NodeMut::Scan(Scan::RecursiveRef(scan)) => {
                scan.column_list.push(unknown(Type::String));
            },
            ["[bad recursive reference] RecursiveRefScan: exposes 2 column(s) where the recursive scan has 1 data column(s)"];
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
        "SELECT * FROM t PIVOT(SUM(x) FOR label IN ('a'))",
            NodeMut::PivotColumn(column) => column.pivot_value_index = 1,
            ["[length mismatch] PivotColumn: pivot value index 1 is out of range"];
        UNPIVOT, NodeMut::UnpivotArg(arg) => arg.column_list.clear(),
            ["[length mismatch] UnpivotArg: column_list has 0 entries and value_column_list has 1"];
        UNPIVOT, NodeMut::Scan(Scan::Unpivot(scan)) => scan.column_list.reverse(),
            ["[length mismatch] UnpivotScan: column_list does not retain projected/value/label order"];
    }

    expressions_have_the_types_of_their_parts {
        SELECT_X,
            NodeMut::Scan(Scan::Filter(scan)) => scan.predicate = int64(1),
            ["[type mismatch] FilterScan: predicate has type INT64, not BOOL"];
        "SELECT x FROM t LIMIT 1",
            NodeMut::Scan(Scan::LimitOffset(scan)) => scan.limit = string("1"),
            ["[type mismatch] LimitOffsetScan: limit has type STRING, not INT64"];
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
            NodeMut::Expr(Expr::Cast { format: Some(format), .. }) => format.format = int64(1),
            ["[type mismatch] Cast: FORMAT has type INT64, not STRING"];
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
        "SELECT (SELECT 'a')",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.in_collation = Collation::UndCi,
            ["[type mismatch] SubqueryExpr: in_collation is specified for a non-IN subquery"];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => array.array = int64(1),
            ["[inconsistent column type] ArrayAggregate: element_column must have the input array's element type"];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => array.aggregate = int64(1),
            [
                "[type mismatch] ComputedColumn: expr has type INT64, not ARRAY<INT64>",
                "[misplaced aggregate call] ArrayAggregate: aggregate must be an AggregateFunctionCall",
            ];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.where_expr = Some(Box::new(literal(Value::Bool(true), Type::Bool)));
            },
            ["[contradictory statement modifiers] ArrayAggregate: horizontal aggregates cannot filter rows or group multiple levels"];
        "SELECT CAST(NULL AS STRUCT<g ARRAY<GEOGRAPHY>>)",
            NodeMut::Expr(Expr::Literal { value, .. }) => {
                let point = Value::Geography(geography::point(1.0, 2.0).unwrap());
                *value = Value::Struct(vec![Value::Array(vec![Value::Null, point])]);
            },
            [];
        "SELECT CAST(NULL AS STRUCT<g ARRAY<GEOGRAPHY>>)",
            NodeMut::Expr(Expr::Literal { value, .. }) => {
                *value = Value::Struct(vec![Value::Array(vec![Value::Null, Value::Int64(1)])]);
            },
            ["[literal value mismatch] Literal: value does not match type STRUCT<g ARRAY<GEOGRAPHY>>"];
        "SELECT x + 1 FROM t",
            NodeMut::ComputedColumn(computed) => computed.expr = string("1"),
            ["[type mismatch] ComputedColumn: expr has type STRING, not INT64"];
        "SELECT CAST(NULL AS ARRAY<STRUCT<field INT64>>)",
            NodeMut::Expr(Expr::Literal { ty, .. }) => {
                *ty = Type::Array(Arc::new(struct_of("FIELD", Type::Int64)));
            },
            [];
        "SELECT EXISTS(SELECT 1)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.in_expr = Some(Box::new(int64(1)));
            },
            ["[contradictory statement modifiers] SubqueryExpr: in_expr must be present exactly for IN subqueries"];
        "SELECT ARRAY(SELECT 1)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.subquery.column_list_mut().unwrap().clear();
            },
            ["[length mismatch] SubqueryExpr: ARRAY subquery requires one output column, found 0"];
    }

    calls_fit_their_function_and_place {
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::Length);
            },
            ["[type mismatch] FunctionCall: length argument and result types match no fixed registry signature"];
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::Count);
            },
            ["[type mismatch] FunctionCall: count has incompatible kind Aggregate"];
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
        "SELECT COUNT(*) FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(scan)) => {
                scan.base.group_by_list[0].expr = scan.base.aggregate_list[0].expr.clone();
            },
            ["[misplaced aggregate call] AggregateFunctionCall: $count_star stands outside an AggregateScan's aggregate_list, where only a ColumnRef to the computed column is legal"];
        "SELECT x, GROUPING(x) FROM t GROUP BY ROLLUP(x)",
            NodeMut::GroupingCall(call) => call.group_by_column = unknown(Type::Int64),
            ["[column not produced] GroupingCall: argument #9999 ($unknown.c) is not produced by group_by_list"];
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
        "SELECT x FROM APPENDS(TABLE t)",
            NodeMut::Scan(Scan::Tvf(scan)) => scan.history_bounds = None,
            ["[misplaced history bounds] TvfScan: history bounds are absent on a call that reads change history"];
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { signature, args, .. }) => {
                let arguments = [usize::MAX, 1].map(|n| SignatureArgument::repeated(Type::Int64, n));
                *signature = CallSignature::of(arguments.to_vec(), args);
            },
            ["[length mismatch] FunctionCall: signature occurrence counts do not match the argument count"];
        "SELECT SUM(x) FROM t",
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.where_expr = Some(Box::new(int64(1)));
            },
            ["[type mismatch] AggregateFunctionCall: where_expr has type INT64, not BOOL"];
        MULTI_LEVEL,
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                let grouping = call.multi_level.as_mut().unwrap();
                let output = grouping.aggregate_list[0].column.clone();
                grouping.group_by_list[0].expr = Expr::local_column_ref(output);
            },
            ["[column not visible] ColumnRef: #4 ($aggregate.$agg1) is marked is_correlated=false and so must be produced below"];
        MULTI_LEVEL,
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.multi_level.as_mut().unwrap().aggregate_list[0].expr = int64(1);
            },
            ["[misplaced aggregate call] AggregateGrouping: aggregate_list entry is not an AggregateFunctionCall"];
        MULTI_LEVEL,
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                call.multi_level.as_mut().unwrap().group_by_list.clear();
            },
            ["[contradictory statement modifiers] AggregateFunctionCall: multi-level aggregate fields require grouping keys and exclude HAVING MAX/MIN"];
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                scan.argument_list.pop();
                scan.signature.arguments.pop();
            },
            ["[length mismatch] TvfScan: argument_list has 0 entries and function_call_signature arguments has 1"];
    }

    graphs_name_elements_that_exist {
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
            NodeMut::Scan(Scan::GraphRef(scan)) if !scan.column_list.is_empty() => {
                scan.column_list[0] = unknown(Type::Int64);
            },
            [
                "[bad graph reference] GraphRefScan: column #9999 ($unknown.c) is not produced by the preceding operator",
                "[column not visible] ColumnRef: #2 ($graph_table.b) is marked is_correlated=false and so must be produced below",
            ];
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
        "SELECT * FROM GRAPH_EXPAND('people')",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                let TableValuedFunctionIdentity::GraphExpand(call) = &mut scan.tvf else {
                    unreachable!()
                };
                call.values[0] = GraphPropertyValue::InputColumn(9);
            },
            ["[table index mismatch] TvfScan: GRAPH_EXPAND reads InputColumn(9) of person, which has 1"];
        "CREATE PROPERTY GRAPH d.g NODE TABLES (t KEY (x) PROPERTIES (x, MEASURE(SUM(x)) AS total))",
            NodeMut::GraphPropertyDefinition(definition) if definition.is_measure => {
                definition.is_measure = false;
            },
            [
                "[misplaced aggregate call] AggregateFunctionCall: sum stands outside an AggregateScan's aggregate_list, where only a ColumnRef to the computed column is legal",
                "[bad graph reference] CatalogColumnRef: a named graph property reference belongs to a measure definition",
            ];
    }

    statements_have_lists_and_modifiers_that_agree {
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
        "MERGE t USING u ON t.x = u.k WHEN MATCHED THEN UPDATE SET x = 1",
            NodeMut::MergeWhen(when) => when.update_item_list.clear(),
            ["[length mismatch] MergeWhen: update_item_list does not fit the Update action at index 0"];
        "SELECT AS STRUCT 1 AS a",
            NodeMut::QueryStmt(query) => query.output_columns.push(query.output_columns[0].clone()),
            ["[malformed value table] QueryStmt: a value table produces exactly one output column; this one has 2"];
        "SELECT AS STRUCT 1 AS a",
            NodeMut::QueryStmt(query) => query.output_columns[0].name = "named".into(),
            ["[malformed value table] QueryStmt: a value table's output column is anonymous; this one is named named"];
        VIEW, NodeMut::CreateViewStmt(view) => view.base.sql.clear(),
            ["[missing SQL] CreateViewStmt: the SQL of the view body was not recorded"];
        REPLICA,
            NodeMut::CreateMaterializedViewStmt(view) => {
                let source = view.replica_source.clone().unwrap();
                view.base.query = Some(Scan::Table(Box::new(source)));
                view.base.sql = "REPLICA OF u".to_owned();
            },
            ["[contradictory statement modifiers] CreateMaterializedViewStmt: a query and a replica source cannot both be present"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => {
                view.base.column_definition_list[0].ty = Type::String;
            },
            ["[type mismatch] CreateMaterializedViewStmt: column definition x is STRING where the output column it matches is INT64"];
        MATERIALIZED_VIEW,
            NodeMut::CreateMaterializedViewStmt(view) => view.base.column_definition_list.clear(),
            ["[length mismatch] CreateMaterializedViewStmt: output_column_list has 1 entries and column_definition_list has 0"];
        TWO_ADDS,
            NodeMut::AlterObjectStmt(alter) => {
                let AlterAction::AddColumn(second) = &mut alter.alter_action_list[1] else {
                    unreachable!()
                };
                second.column_definition.name = "a".to_owned();
            },
            ["[malformed alter action] AlterTableStmt: column added twice: a"];
        TWO_ADDS,
            NodeMut::AlterObjectStmt(alter) => {
                let (is_if_exists, name) = (false, "a".to_owned());
                alter.alter_action_list[1] = AlterAction::DropColumn { is_if_exists, name };
            },
            ["[malformed alter action] AlterTableStmt: newly added column is being dropped: a"];
        "ALTER TABLE t RENAME COLUMN x TO y",
            NodeMut::AlterObjectStmt(alter) => {
                alter.alter_action_list.push(AlterAction::DropPrimaryKey { is_if_exists: true });
            },
            ["[malformed alter action] AlterTableStmt: RENAME COLUMN cannot be used with another alter action"];
        "ALTER TABLE t ALTER COLUMN x SET OPTIONS(description = 'd')",
            NodeMut::AlterAction(AlterAction::AlterColumnOptions { column, .. }) => column.clear(),
            ["[malformed alter action] AlterColumnOptionsAction: names an empty column"];
        "ALTER TABLE t ADD COLUMN a INT64",
            NodeMut::AlterObjectStmt(alter) => alter.object = AlterObject::View,
            ["[malformed alter action] AlterViewStmt: ALTER VIEW does not support the action ADD COLUMN"];
        "CREATE TABLE d.n (x INT64 NOT NULL)",
            NodeMut::ColumnAnnotations(annotations) => {
                annotations.type_parameters = TypeParameters::StringLength(5);
            },
            ["[type mismatch] ColumnAnnotations: type parameters StringLength(5) cannot annotate type INT64"];
        "CREATE TABLE d.n (a INT64, PRIMARY KEY (a) NOT ENFORCED)",
            NodeMut::PrimaryKey(key) => key.column_offset_list = vec![7],
            ["[length mismatch] CreateTableStmt: PRIMARY KEY names column offset 7, past the end of the 1 column(s)"];
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => {
                procedure.argument_name_list.pop();
            },
            ["[length mismatch] CreateProcedureStmt: argument_name_list has 1 entries and signature arguments has 2"];
        PROCEDURE,
            NodeMut::CreateProcedureStmt(procedure) => procedure.language = "python".to_owned(),
            ["[contradictory statement modifiers] CreateProcedureStmt: procedure_body is present and language is present; exactly one is required"];
        "CALL BQ.ABORT_SESSION()",
            NodeMut::CallStmt(call) => call.procedure_name_path = vec!["other".to_owned()],
            ["[contradictory statement modifiers] CallStmt: system procedure identity, signature and arguments disagree"];
        "ALTER TABLE t SET OPTIONS(tags += [('a', 'b')])",
            NodeMut::ResolvedOption(option) => option.name.clear(),
            ["[invalid option] ResolvedOption: empty name"];
        "ALTER TABLE t SET OPTIONS(tags += [('a', 'b')])",
            NodeMut::ResolvedOption(option) => option.qualifier = Some("engine".to_owned()),
            ["[invalid option] ResolvedOption: qualified option tags has a compound assignment"];
        THRESHOLD,
            NodeMut::Scan(Scan::AggregationThresholdAggregate(scan)) => {
                scan.option_list.push(scan.option_list[0].clone());
            },
            ["[invalid option] AggregationThresholdAggregateScan: duplicate option threshold"];
        "CREATE VIEW v AS SELECT x FROM t @{h='v'}",
            NodeMut::ResolvedOption(option) => {
                option.value = Expr::local_column_ref(unknown(Type::Int64));
            },
            [
                "[invalid option] Scan: hint h reads a column, but a hint value is constant",
                "[column not visible] ColumnRef: #9999 ($unknown.c) is marked is_correlated=false and so must be produced below",
            ];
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
