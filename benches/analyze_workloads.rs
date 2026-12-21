use std::ops::Range;
use std::sync::Arc;

use bigquerysql::{
    AnalyzeOptions, Column, SimpleCatalog, SimpleTable, Type, analyze_parsed, ast,
    catalog::{
        SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
        TableValuedFunctionResult, TableValuedFunctionSignature,
    },
    parse, resolved,
    types::StructField,
};

/// The scalar arguments of the table-valued functions.
const TVF_SCALARS: usize = 12;

pub(crate) struct Workload {
    pub name: &'static str,
    pub sql: String,
}

impl Workload {
    pub(crate) fn parse(&self) -> ast::Statement {
        parse(&self.sql).unwrap_or_else(|error| panic!("{} must parse: {error}", self.name))
    }

    pub(crate) fn resolve(
        &self,
        stmt: &ast::Statement,
        catalog: &SimpleCatalog,
        options: &AnalyzeOptions,
    ) -> bigquerysql::Result<resolved::Statement> {
        analyze_parsed(stmt, &self.sql, catalog, options).map(bigquerysql::Analysis::into_statement)
    }
}

pub(crate) fn fixtures() -> SimpleCatalog {
    let columns = |count: usize, ty: Type| -> Vec<Column> {
        (0..count)
            .map(|i| Column::new(format!("c{i}"), ty.clone()))
            .collect()
    };
    let abc = [
        ("a", Type::Int64),
        ("b", Type::String),
        ("c", Type::Float64),
    ];
    let abc_struct: Vec<_> = abc
        .iter()
        .map(|(name, ty)| StructField::named(*name, ty.clone()))
        .collect();
    let wide_struct: Vec<_> = (0..200)
        .map(|i| StructField::named(format!("c{i}"), Type::Int64))
        .collect();
    let tables = [
        ("t", abc.map(|(name, ty)| Column::new(name, ty)).to_vec()),
        ("w50", columns(50, Type::Int64)),
        ("w200", columns(200, Type::Int64)),
        ("w4000", columns(4_000, Type::Int64)),
        ("a200", columns(200, Type::Array(Arc::new(Type::Int64)))),
        ("s200", columns(200, Type::Struct(abc_struct.into()))),
        (
            "one_s200",
            vec![Column::new("s", Type::Struct(wide_struct.into()))],
        ),
    ];
    let mut catalog = SimpleCatalog::new()
        .with_table_valued_function(table_valued_function("tvf_one", 1))
        .with_table_valued_function(table_valued_function("tvf_overloaded", 40));
    catalog.extend(tables.map(|(name, columns)| SimpleTable::new(name, columns)));
    catalog.extend((0..64).map(|i| {
        let columns = ["k", "v"].map(|name| Column::new(name, Type::Int64));
        SimpleTable::new(format!("j{i}"), columns.to_vec())
    }));
    catalog
}

fn table_valued_function(name: &str, overloads: usize) -> SimpleTableValuedFunction {
    let output = vec![Column::new("out", Type::Int64)];
    let signatures = (0..overloads)
        .map(|overload| {
            let scalars = (0..TVF_SCALARS).map(|slot| {
                let ty = match (slot == overload % TVF_SCALARS, overload % 4) {
                    (true, 1) => Type::String,
                    (true, 2) => Type::Float64,
                    (true, 3) => Type::Bool,
                    _ => Type::Int64,
                };
                TableValuedFunctionArgument::scalar(format!("a{slot}"), ty)
            });
            TableValuedFunctionSignature {
                arguments: std::iter::once(TableValuedFunctionArgument::any_relation())
                    .chain(scalars)
                    .collect(),
                result: TableValuedFunctionResult::RelationWithSchema(output.clone()),
            }
        })
        .collect();
    SimpleTableValuedFunction::new([name], signatures, TableValuedFunctionOutput::Fixed(output))
}

/// `item` for each number of `range`, separated by commas.
fn list(range: Range<usize>, item: impl Fn(usize) -> String) -> String {
    range.map(item).collect::<Vec<_>>().join(", ")
}

fn repeat(range: Range<usize>, item: impl Fn(usize) -> String) -> String {
    range.map(item).collect()
}

/// The workloads `catalog`, which is [`fixtures`], resolves. Those named `err_` are errors.
pub(crate) fn runnable(catalog: &SimpleCatalog) -> Vec<Workload> {
    let column = |i| format!("c{i}");
    let star_modifiers = |from: &str, column: &str| {
        let except = list(0..100, |i| format!("C{i}"));
        let replace = list(100..150, |i| format!("{column}c{i} + 1 AS C{i}"));
        format!("SELECT {column}* EXCEPT ({except}) REPLACE ({replace}) FROM {from}")
    };
    let joins = |n: usize| {
        let joins = repeat(1..n + 1, |i| format!(" JOIN j{i} ON j{i}.k = j{}.k", i - 1));
        format!("SELECT j0.k FROM j0{joins}")
    };
    let union = |n| {
        let rest = repeat(1..n, |i| format!(" UNION ALL SELECT {i} AS x"));
        format!("SELECT 1 AS x{rest}")
    };
    let nested = |n| format!("SELECT {}TRUE", "NOT ".repeat(n));
    let group_by = |keys: Range<usize>, key: fn(usize) -> String| {
        let select_list = list(0..800, |i| format!("a + {i} AS a{i}"));
        format!("SELECT {select_list} FROM t GROUP BY {}", list(keys, key))
    };
    let window = |key: fn(usize) -> String| {
        let (partition, order) = (list(0..25, key), list(25..50, key));
        format!(
            "SELECT ROW_NUMBER() OVER (PARTITION BY {partition} ORDER BY {order}) AS r FROM w50"
        )
    };
    let pipe_call = |tvf| {
        let filters = repeat(0..300, |i| format!(" |> WHERE a > {i}"));
        let scalars = list(0..TVF_SCALARS, |i| i.to_string());
        format!("FROM t{filters} |> CALL {tvf}({scalars})")
    };
    let workloads = [
        ("select_1", "SELECT 1".into()),
        ("select_1_from_t", "SELECT 1 FROM t".into()),
        ("star_50", "SELECT * FROM w50".into()),
        ("star_200", "SELECT * FROM w200".into()),
        ("star_200_array", "SELECT * FROM a200".into()),
        ("star_200_struct", "SELECT * FROM s200".into()),
        ("star_modifiers_200", star_modifiers("w200", "")),
        ("dot_star_modifiers_200", star_modifiers("one_s200", "s.")),
        (
            "project_200_cols",
            format!("SELECT {} FROM w200", list(0..200, column)),
        ),
        (
            "where_200_refs",
            format!(
                "SELECT 1 FROM w200 WHERE c0 = 0{}",
                repeat(1..200, |i| format!(" AND c{i} = {i}"))
            ),
        ),
        (
            "where_200_refs_w4000",
            format!(
                "SELECT 1 FROM w4000 WHERE c3999 = 0{}",
                repeat(1..200, |i| format!(" AND c3999 = {i}"))
            ),
        ),
        ("join_2", joins(2)),
        ("join_8", joins(8)),
        ("join_32", joins(32)),
        ("union_2", union(2)),
        ("union_32", union(32)),
        (
            "calls_100",
            format!("SELECT {}", list(0..100, |i| format!("ABS({i}) AS r{i}"))),
        ),
        (
            "calls_100_col",
            format!(
                "SELECT {} FROM w200",
                list(0..100, |i| format!("ABS(c{i}) AS r{i}"))
            ),
        ),
        (
            "array_calls_100",
            format!(
                "SELECT {}",
                list(0..100, |i| format!("CODE_POINTS_TO_BYTES([65]) AS r{i}"))
            ),
        ),
        ("nested_30", nested(30)),
        ("nested_126", nested(126)),
        (
            "concat_126",
            format!(
                "SELECT {}'a'{}",
                "CONCAT('x', ".repeat(126),
                ")".repeat(126)
            ),
        ),
        (
            "scalar_subquery_63",
            format!("SELECT {}1{}", "(SELECT ".repeat(63), ")".repeat(63)),
        ),
        (
            "group_by_w50",
            format!(
                "SELECT {keys}, SUM(c49) AS s FROM w50 GROUP BY {keys}",
                keys = list(0..49, column)
            ),
        ),
        ("group_aliases_800", group_by(0..800, |i| format!("a{i}"))),
        ("group_ordinals_800", group_by(1..801, |i| i.to_string())),
        ("group_exprs_800", group_by(0..800, |i| format!("a + {i}"))),
        ("order_by_w200", "SELECT * FROM w200 ORDER BY c0".into()),
        ("window_w50_paths", window(|i| format!("c{i}"))),
        ("window_w50_computed", window(|i| format!("MOD(c{i}, 2)"))),
        (
            "subquery_nest_10",
            format!(
                "{}SELECT a FROM t{}",
                "SELECT (".repeat(10),
                ") FROM t".repeat(10)
            ),
        ),
        (
            "correlated_last_refs_w4000",
            format!(
                "SELECT (SELECT AS STRUCT {}) FROM w4000",
                list(0..200, |i| format!("c3999 AS r{i}"))
            ),
        ),
        ("pipe_300_call_tvf", pipe_call("tvf_one")),
        ("pipe_300_call_overloaded_tvf", pipe_call("tvf_overloaded")),
        ("err_unresolved_name", "SELECT nope FROM t".into()),
        ("err_no_matching_signature", "SELECT ABS('a')".into()),
    ]
    .map(|(name, sql)| Workload { name, sql });
    for workload in &workloads {
        let result = workload.resolve(&workload.parse(), catalog, &AnalyzeOptions::default());
        let expected = if workload.name.starts_with("err_") {
            result.is_err()
        } else {
            result.is_ok()
        };
        assert!(expected, "{}: {:?}", workload.name, result.err());
    }
    workloads.into()
}
