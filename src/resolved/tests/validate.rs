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

/// Each row changes the first node its pattern matches in the tree of a statement, and lists
/// the violations the changed tree has.
macro_rules! violations {
    ($($test:ident { $(
        $sql:expr, $node:pat $(if $guard:expr)? => $change:expr, [$($violation:expr),* $(,)?];
    )* })*) => {$(
        #[test]
        fn $test() {$(
            let changed = changed!($sql, $node $(if $guard)? => $change);
            assert_eq!(validate(&changed), [$($violation),*] as [&str; _], "{}", $sql);
        )*}
    )*};
}

const CORRELATED: &str = "SELECT (SELECT x) FROM t";
const UNPIVOT: &str = "SELECT * FROM t UNPIVOT(v FOR k IN (x))";
const ARRAY_AGGREGATE: &str =
    "GRAPH g LET x = [1, 2, 3] LET z = ARRAY_AGG(x + 1 ORDER BY x * 2, x + 3 LIMIT 2) RETURN z";
const MULTI_LEVEL: &str = "SELECT SUM(SUM(x) GROUP BY x) FROM t";

violations! {
    columns_are_read_in_their_scope {
        "SELECT x FROM t WHERE x > 0",
            NodeMut::Expr(Expr::ColumnRef { column, .. }) => column.id = UNKNOWN,
            ["ColumnRef: reads t.x#9999, which is not in scope"];
        CORRELATED,
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => subquery.parameter_list.clear(),
            ["ColumnRef: reads from an enclosing query t.x#1, which is not in scope"];
        "SELECT x FROM t",
            NodeMut::QueryStmt(query) => query.output_columns[0].column = unknown(Type::Int64),
            ["QueryStmt: outputs $unknown.c#9999, which is not in scope"];
        "SELECT COUNT(*) FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(scan)) => {
                let leaked = scan.input.column_list()[0].clone();
                scan.base.column_list.push(leaked);
            },
            ["AggregateScan: exposes t.x#1, which is not in scope"];
        "SELECT v + 1 AS w FROM one_row()",
            NodeMut::Scan(Scan::Project(scan)) => {
                let Scan::Tvf(input) = &*scan.input else { unreachable!() };
                scan.exprs[0].column.id = input.column_list[0].id;
            },
            [
                "ComputedColumn: $query.w#1 was already defined as one_row.v#1",
                "ProjectScan: exposes $query.w#2, which is not in scope",
            ];
        "SELECT ARRAY_AGG(x ORDER BY x) FROM t",
            NodeMut::OrderByItem(item) => item.column_ref.is_correlated = true,
            ["AggregateFunctionCall: sort key t.x#1 is correlated, but ORDER BY computes an outer key into a local column"];
        "SELECT (SELECT COUNT(*) OVER (PARTITION BY o.x) FROM u LIMIT 1) FROM t o",
            NodeMut::AnalyticFunctionGroup(group) => {
                group.partition_by.as_mut().unwrap().partition_by_list[0].is_correlated = false;
            },
            ["AnalyticFunctionGroup: reads t.x#1, which is not in scope"];
        "SELECT a FROM t JOIN UNNEST([x]) AS a WITH OFFSET off ON a = x + off",
            NodeMut::Scan(Scan::Array(scan)) => {
                let element = Expr::local_column_ref(scan.element_column.clone());
                let Expr::FunctionCall { args, .. } = &mut scan.array_expr else {
                    unreachable!()
                };
                args[0] = element;
            },
            ["ColumnRef: reads $array.a#3, which is not in scope"];
        "SELECT x, GROUPING(x) FROM t GROUP BY ROLLUP(x)",
            NodeMut::GroupingCall(call) => call.group_by_column = unknown(Type::Int64),
            ["AggregateScan: groups by $unknown.c#9999, which is not in scope"];
        MULTI_LEVEL,
            NodeMut::Expr(Expr::AggregateFunctionCall(call)) => {
                let grouping = call.multi_level.as_mut().unwrap();
                let output = grouping.aggregate_list[0].column.clone();
                grouping.group_by_list[0].expr = Expr::local_column_ref(output);
            },
            ["ColumnRef: reads $aggregate.$agg1#4, which is not in scope"];
        "GRAPH g MATCH (a:Person) RETURN 1 AS x",
            NodeMut::Scan(Scan::GraphPath(scan)) => scan.tail.id = UNKNOWN,
            ["GraphPathScan: ends at $element_table.a#9999, which is not in scope"];
        "GRAPH g LET a = 1 LET b = 2 RETURN b",
            NodeMut::Scan(Scan::GraphRef(scan)) if !scan.column_list.is_empty() => {
                scan.column_list[0] = unknown(Type::Int64);
            },
            [
                "GraphRefScan: exposes $unknown.c#9999, which is not in scope",
                "ColumnRef: reads $graph_table.b#2, which is not in scope",
            ];
        "UPDATE t SET x = 1 WHERE x = 0",
            NodeMut::UpdateItem(item) => {
                item.target = Expr::local_column_ref(unknown(Type::Int64));
            },
            [
                "UpdateStmt: sets $unknown.c#9999, which is not in scope",
                "ColumnRef: reads $unknown.c#9999, which is not in scope",
            ];
        "CREATE VIEW v AS SELECT x FROM t @{h='v'}",
            NodeMut::ResolvedOption(option) => {
                option.value = Expr::local_column_ref(unknown(Type::Int64));
            },
            ["ColumnRef: reads $unknown.c#9999, which is not in scope"];
    }

    lists_agree {
        "SELECT x, label FROM t",
            NodeMut::Scan(Scan::Table(scan)) => scan.column_index_list.reverse(),
            [
                "TableScan: t.x#1 of type INT64 is not declared column 1",
                "TableScan: t.label#2 of type STRING is not declared column 0",
            ];
        "SELECT x, label FROM t",
            NodeMut::Scan(Scan::Table(scan)) => {
                scan.column_index_list.pop();
            },
            ["TableScan: column_list has 2 entries and column_index_list has 1"];
        "WITH q AS (SELECT x FROM t) SELECT x FROM q",
            NodeMut::Scan(Scan::WithRef(scan)) => scan.with_query_name = "r".to_owned(),
            ["WithRefScan: names no WITH entry: r"];
        "WITH q AS (SELECT 1 a), r AS (SELECT 'x' a) SELECT * FROM q UNION ALL SELECT LENGTH(a) FROM r",
            NodeMut::Scan(Scan::WithRef(scan)) if scan.with_query_name == "q" => {
                scan.with_query_name = "r".to_owned();
            },
            ["WithRefScan: q.a#3 of type INT64 stands for r.a#2 of type STRING"];
        "SELECT * FROM t PIVOT(SUM(x) FOR label IN ('a'))",
            NodeMut::PivotColumn(column) => column.pivot_value_index = 1,
            ["PivotScan: pivot value index 1 is out of range"];
        UNPIVOT, NodeMut::UnpivotArg(arg) => arg.column_list.clear(),
            ["UnpivotScan: column_list has 0 entries and value_column_list has 1"];
        "SELECT value FROM emit(1)",
            NodeMut::Scan(Scan::Tvf(scan)) => scan.argument_list[0] = TvfArgument::Omitted,
            ["TvfScan: an argument is not what the function declares"];
        "SELECT * FROM GRAPH_EXPAND('people')",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                let TableValuedFunctionIdentity::GraphExpand(call) = &mut scan.tvf else {
                    unreachable!()
                };
                call.values[0] = GraphExpandValue::Property(GraphPropertyValue::InputColumn(9));
            },
            ["TvfScan: GRAPH_EXPAND reads InputColumn(9) of person, which has 1"];
        "SELECT * FROM GAP_FILL((SELECT DATE '2020-01-01' AS t), 't', INTERVAL 1 DAY)",
            NodeMut::Scan(Scan::Tvf(scan)) => {
                let TableValuedFunctionIdentity::Builtin(BuiltinTableValuedFunctionCall::GapFill(call)) =
                    &mut scan.tvf
                else {
                    unreachable!()
                };
                call.time = 1;
            },
            ["TvfScan: a table function names columns that its argument or its result does not have"];
        "GRAPH g MATCH (a:Person) RETURN 1 AS x",
            NodeMut::Scan(Scan::GraphNode(scan)) => {
                let target = Arc::clone(&scan.target_element_table_list[0]);
                scan.target_element_table_list.push(target);
            },
            ["GraphNodeScan: $element_table.a#1 is not an element of the tables scanned"];
        "INSERT INTO t (x, label) VALUES (1, 'a')",
            NodeMut::InsertRow(row) => {
                row.value_list.pop();
            },
            ["InsertStmt: insert_column_list has 2 entries and value_list has 1"];
        "SELECT AS STRUCT 1 AS a",
            NodeMut::QueryStmt(query) => query.output_columns.push(query.output_columns[0].clone()),
            ["QueryStmt: a value table has 2 output columns, not one"];
        "CREATE TABLE d.n (a INT64, PRIMARY KEY (a) NOT ENFORCED)",
            NodeMut::PrimaryKey(key) => key.column_offset_list = vec![7],
            ["CreateTableStmt: a key names column 7 of 1"];
    }

    types_agree {
        "SELECT x FROM t WHERE x > 0",
            NodeMut::Scan(Scan::Filter(scan)) => scan.predicate = int64(1),
            ["FilterScan: predicate has type INT64, not BOOL"];
        "SELECT (x, label) FROM t",
            NodeMut::Expr(Expr::MakeStruct { fields, .. }) => fields.reverse(),
            [
                "MakeStruct: field has type STRING, not INT64",
                "MakeStruct: field has type INT64, not STRING",
            ];
        "SELECT 1 IN (SELECT 1)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.in_expr = Some(Box::new(literal(Value::Bool(true), Type::Bool)));
            },
            ["SubqueryExpr: IN operand has type BOOL, but the output column has type INT64"];
        "SELECT STRUCT(1 AS a) IN (SELECT AS STRUCT 1 AS a)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                let (fields, ty) = (vec![int64(1)], struct_of("b", Type::Int64));
                subquery.in_expr = Some(Box::new(Expr::MakeStruct { fields, ty }));
            },
            [];
        "SELECT ARRAY(SELECT 1)",
            NodeMut::Expr(Expr::SubqueryExpr(subquery)) => {
                subquery.subquery.column_list_mut().unwrap().clear();
            },
            ["SubqueryExpr: produces 0 columns, not one"];
        ARRAY_AGGREGATE,
            NodeMut::Expr(Expr::ArrayAggregate(array)) => array.array = int64(1),
            ["ArrayAggregate: $horizontal_aggregate.x#2 of type INT64 is not an element of INT64"];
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
            ["Literal: value does not match type STRUCT<g ARRAY<GEOGRAPHY>>"];
        "SELECT CAST(NULL AS ARRAY<STRUCT<field INT64>>)",
            NodeMut::Expr(Expr::Literal { ty, .. }) => {
                *ty = Type::Array(Arc::new(struct_of("FIELD", Type::Int64)));
            },
            [];
        "GRAPH g MATCH (a:Person) RETURN a.id AS x",
            NodeMut::Expr(Expr::GraphGetElementProperty(access)) => {
                Arc::make_mut(&mut access.property).ty = Type::String;
            },
            [
                "ComputedColumn: expr has type STRING, not INT64",
                "GraphGetElementProperty: GRAPH_NODE(g)<id INT64> has no property `id` of type STRING",
            ];
        "CREATE MATERIALIZED VIEW mv AS SELECT x FROM t",
            NodeMut::CreateMaterializedViewStmt(view) => {
                view.base.column_definition_list[0].ty = Type::String;
            },
            ["CreateMaterializedViewStmt: output t.x#1 has type INT64, not STRING"];
        "CREATE TABLE d.n (x INT64 NOT NULL)",
            NodeMut::ColumnAnnotations(annotations) => {
                annotations.type_parameters = TypeParameters::StringLength(5);
            },
            ["ColumnDefinition: type parameters StringLength(5) cannot annotate type INT64"];
    }

    calls_fit_their_function_and_place {
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::Length);
            },
            ["FunctionCall: length argument and result types match no fixed registry signature"];
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { function, .. }) => {
                *function = Function::Builtin(BuiltinFunction::Count);
            },
            ["FunctionCall: count has incompatible kind Aggregate"];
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
                "FunctionCall: argument has type BOOL, not STRING",
                "FunctionCall: argument has type BOOL, not STRING",
            ];
        "SELECT JSON_OBJECT('a', 1, 'b', 'x')",
            NodeMut::Expr(Expr::FunctionCall { args, .. }) => args.swap(1, 3),
            [
                "FunctionCall: argument has type STRING, not INT64",
                "FunctionCall: argument has type INT64, not STRING",
            ];
        "SELECT ABS(1)",
            NodeMut::Expr(Expr::FunctionCall { signature, args, .. }) => {
                let arguments = [usize::MAX, 1].map(|n| SignatureArgument::repeated(Type::Int64, n));
                *signature = CallSignature::of(arguments.to_vec(), args);
            },
            ["FunctionCall: signature occurrence counts do not match the argument count"];
        "SELECT COUNT(*) FROM t GROUP BY x",
            NodeMut::Scan(Scan::Aggregate(scan)) => {
                scan.base.group_by_list[0].expr = scan.base.aggregate_list[0].expr.clone();
            },
            ["AggregateFunctionCall: stands where only a reference to its computed column is legal"];
    }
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
    project.input = Spine::new(deep_chain(DEEP));
    assert_eq!(validate(&statement), [""; 0]);
}
