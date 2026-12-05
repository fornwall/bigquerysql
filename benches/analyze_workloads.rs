#![allow(dead_code)]

use std::fmt::Write as _;
use std::sync::Arc;

use bigquerysql::{
    AnalyzeOptions, Column, ParsedIn, SimpleCatalog, SimpleTable, Type, ast,
    catalog::{
        SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
        TableValuedFunctionResult, TableValuedFunctionSignature,
    },
    resolved,
    types::StructField,
};
use bigquerysql::{analyze_parsed, parse};

pub(crate) const WIDE: usize = 200;
pub(crate) const NARROW: usize = 50;
pub(crate) const JOIN_TABLES: usize = 64;
pub(crate) const GROUP_BY_WIDE: usize = 800;
pub(crate) const LOOKUP_WIDE: usize = 4_000;
pub(crate) const LOOKUP_REFS: usize = 200;
pub(crate) const PIPE_STEPS: usize = 300;
pub(crate) const TVF_OVERLOADS: usize = 40;
pub(crate) const TVF_SCALARS: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Expect {
    Resolves,
    Rejects,
}

pub(crate) struct Workload {
    pub name: &'static str,
    pub sql: String,
    pub expect: Expect,
}

impl Workload {
    pub(crate) fn parse(&self) -> ast::Statement {
        parse(&self.sql)
            .unwrap_or_else(|e| panic!("analyze workload {} must parse: {e:?}", self.name))
    }

    pub(crate) fn resolve(
        &self,
        stmt: &ast::Statement,
        catalog: &SimpleCatalog,
        options: &AnalyzeOptions,
    ) -> bigquerysql::Result<resolved::Statement> {
        analyze_parsed(ParsedIn::new(stmt, &self.sql), catalog, options)
            .map(bigquerysql::Analysis::into_statement)
    }
}

pub(crate) fn fixtures() -> SimpleCatalog {
    let scalar = |n: usize, ty: &Type| {
        (0..n)
            .map(|i| Column::new(format!("c{i}"), ty.clone()))
            .collect::<Vec<_>>()
    };
    let struct_ty = Type::Struct(
        vec![
            StructField {
                name: Some("a".into()),
                ty: Type::Int64,
            },
            StructField {
                name: Some("b".into()),
                ty: Type::String,
            },
            StructField {
                name: Some("c".into()),
                ty: Type::Float64,
            },
        ]
        .into(),
    );
    let wide_struct_ty = Type::Struct(
        (0..WIDE)
            .map(|i| StructField {
                name: Some(format!("c{i}")),
                ty: Type::Int64,
            })
            .collect::<Vec<_>>()
            .into(),
    );

    let mut catalog = SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("a", Type::Int64),
                Column::new("b", Type::String),
                Column::new("c", Type::Float64),
            ],
        ))
        .with_table(SimpleTable::new("w50", scalar(NARROW, &Type::Int64)))
        .with_table(SimpleTable::new("w200", scalar(WIDE, &Type::Int64)))
        .with_table(SimpleTable::new(
            "one_s200",
            vec![Column::new("s", wide_struct_ty)],
        ))
        .with_table(SimpleTable::new("w4000", scalar(LOOKUP_WIDE, &Type::Int64)))
        .with_table(SimpleTable::new(
            "a200",
            scalar(WIDE, &Type::Array(Arc::new(Type::Int64))),
        ))
        .with_table(SimpleTable::new("s200", scalar(WIDE, &struct_ty)));
    for i in 0..JOIN_TABLES {
        catalog.add_table(SimpleTable::new(
            format!("j{i}"),
            vec![Column::new("k", Type::Int64), Column::new("v", Type::Int64)],
        ));
    }
    catalog
        .with_table_valued_function(table_and_scalars("tvf_one", 1))
        .with_table_valued_function(table_and_scalars("tvf_overloaded", TVF_OVERLOADS))
}

fn table_and_scalars(name: &str, overloads: usize) -> SimpleTableValuedFunction {
    let output = vec![Column::new("out", Type::Int64)];
    let signatures = (0..overloads)
        .map(|overload| {
            let mut arguments = vec![TableValuedFunctionArgument::any_relation()];
            arguments.extend((0..TVF_SCALARS).map(|slot| {
                let ty = match (slot == overload % TVF_SCALARS, overload % 4) {
                    (true, 1) => Type::String,
                    (true, 2) => Type::Float64,
                    (true, 3) => Type::Bool,
                    _ => Type::Int64,
                };
                TableValuedFunctionArgument::scalar(format!("a{slot}"), ty)
            }));
            TableValuedFunctionSignature {
                arguments,
                result: TableValuedFunctionResult::RelationWithSchema(output.clone()),
            }
        })
        .collect();
    SimpleTableValuedFunction::new([name], signatures, TableValuedFunctionOutput::Fixed(output))
}

pub(crate) fn all() -> Vec<Workload> {
    let ok = |name, sql| Workload {
        name,
        sql,
        expect: Expect::Resolves,
    };
    let rejects = |name, sql: &str| Workload {
        name,
        sql: sql.to_string(),
        expect: Expect::Rejects,
    };
    vec![
        ok("select_1", "SELECT 1".into()),
        ok("select_1_from_t", "SELECT 1 FROM t".into()),
        ok("star_50", "SELECT * FROM w50".into()),
        ok("star_200", "SELECT * FROM w200".into()),
        ok("star_200_array", "SELECT * FROM a200".into()),
        ok("star_200_struct", "SELECT * FROM s200".into()),
        ok("star_modifiers_200", star_modifiers_wide()),
        ok("dot_star_modifiers_200", dot_star_modifiers_wide()),
        ok("project_200_cols", project_cols(WIDE)),
        ok("where_200_refs", where_refs(WIDE)),
        ok(
            "where_200_refs_w4000",
            where_last_refs(LOOKUP_WIDE, LOOKUP_REFS),
        ),
        ok("join_2", joins(2)),
        ok("join_8", joins(8)),
        ok("join_32", joins(32)),
        ok("union_2", union(2)),
        ok("union_32", union(32)),
        ok("calls_100", calls_literal(100)),
        ok("calls_100_col", calls_column(100)),
        ok("array_calls_100", array_calls(100)),
        ok("nested_30", nested(30)),
        ok("nested_126", nested(126)),
        ok(
            "concat_126",
            format!(
                "SELECT {}'a'{}",
                "CONCAT('x', ".repeat(126),
                ")".repeat(126)
            ),
        ),
        ok(
            "scalar_subquery_63",
            format!("SELECT {}1{}", "(SELECT ".repeat(63), ")".repeat(63)),
        ),
        ok("group_by_w50", group_by(NARROW)),
        ok("group_aliases_800", group_aliases(GROUP_BY_WIDE)),
        ok("group_ordinals_800", group_ordinals(GROUP_BY_WIDE)),
        ok("group_exprs_800", group_expressions(GROUP_BY_WIDE)),
        ok("order_by_w200", "SELECT * FROM w200 ORDER BY c0".into()),
        ok("window_w50_paths", window_paths(NARROW)),
        ok("window_w50_computed", window_computed(NARROW)),
        ok("subquery_nest_10", subquery_nest(10)),
        ok(
            "correlated_last_refs_w4000",
            correlated_last_refs(LOOKUP_WIDE, LOOKUP_REFS),
        ),
        ok("pipe_300_call_tvf", pipe_call(PIPE_STEPS, "tvf_one")),
        ok(
            "pipe_300_call_overloaded_tvf",
            pipe_call(PIPE_STEPS, "tvf_overloaded"),
        ),
        rejects("err_unresolved_name", "SELECT nope FROM t"),
        rejects("err_no_matching_signature", "SELECT ABS('a')"),
    ]
}

pub(crate) fn runnable(catalog: &SimpleCatalog) -> Vec<Workload> {
    let options = AnalyzeOptions::default();
    let mut out = Vec::new();
    for w in all() {
        let stmt = w.parse();
        let outcome = w.resolve(&stmt, catalog, &options);
        match (w.expect, outcome) {
            (Expect::Resolves, Ok(_)) | (Expect::Rejects, Err(_)) => out.push(w),
            (Expect::Resolves, Err(e)) => panic!(
                "workload {} is marked Expect::Resolves and does not resolve: {e:?}\n\
                 Either the analyzer regressed, or this workload's SQL is malformed. \
                 A workload that never runs measures nothing, so correct the SQL \
                 rather than excusing it.",
                w.name
            ),
            (Expect::Rejects, Ok(_)) => panic!(
                "workload {} is marked Expect::Rejects and now resolves: it would \
                 be timing the success path under a name that says otherwise.",
                w.name
            ),
        }
    }
    out
}

fn pipe_call(steps: usize, tvf: &str) -> String {
    let mut sql = String::from("FROM t");
    for step in 0..steps {
        write!(sql, " |> WHERE a > {step}").unwrap();
    }
    let scalars: Vec<String> = (0..TVF_SCALARS).map(|slot| slot.to_string()).collect();
    write!(sql, " |> CALL {tvf}({})", scalars.join(", ")).unwrap();
    sql
}

fn project_cols(n: usize) -> String {
    let mut sql = String::from("SELECT c0");
    for i in 1..n {
        write!(sql, ", c{i}").unwrap();
    }
    sql.push_str(" FROM w200");
    sql
}

fn star_modifiers_wide() -> String {
    let mut sql = String::from("SELECT * EXCEPT (C0");
    for at in 1..WIDE / 2 {
        write!(sql, ", C{at}").unwrap();
    }
    sql.push_str(") REPLACE (");
    for at in WIDE / 2..WIDE * 3 / 4 {
        if at != WIDE / 2 {
            sql.push_str(", ");
        }
        write!(sql, "c{at} + 1 AS C{at}").unwrap();
    }
    write!(sql, ") FROM w{WIDE}").unwrap();
    sql
}

fn dot_star_modifiers_wide() -> String {
    let mut sql = String::from("SELECT s.* EXCEPT (C0");
    for at in 1..WIDE / 2 {
        write!(sql, ", C{at}").unwrap();
    }
    sql.push_str(") REPLACE (");
    for at in WIDE / 2..WIDE * 3 / 4 {
        if at != WIDE / 2 {
            sql.push_str(", ");
        }
        write!(sql, "s.c{at} + 1 AS C{at}").unwrap();
    }
    sql.push_str(") FROM one_s200");
    sql
}

fn where_refs(n: usize) -> String {
    let mut sql = String::from("SELECT 1 FROM w200 WHERE c0 = 0");
    for i in 1..n {
        write!(sql, " AND c{i} = {i}").unwrap();
    }
    sql
}

fn where_last_refs(width: usize, refs: usize) -> String {
    assert!(width > 0);
    assert!(refs > 0);
    let last = width - 1;
    let mut sql = format!("SELECT 1 FROM w{width} WHERE c{last} = 0");
    for i in 1..refs {
        write!(sql, " AND c{last} = {i}").unwrap();
    }
    sql
}

fn correlated_last_refs(width: usize, refs: usize) -> String {
    assert!(width > 0);
    assert!(refs > 0);
    let last = width - 1;
    let mut sql = format!("SELECT (SELECT AS STRUCT c{last} AS r0");
    for i in 1..refs {
        write!(sql, ", c{last} AS r{i}").unwrap();
    }
    write!(sql, ") FROM w{width}").unwrap();
    sql
}

fn joins(n: usize) -> String {
    let mut sql = String::from("SELECT j0.k FROM j0");
    for i in 1..=n {
        write!(sql, " JOIN j{i} ON j{i}.k = j{}.k", i - 1).unwrap();
    }
    sql
}

pub(crate) fn alias_joins(n: usize) -> String {
    assert!(n > 0);
    let mut sql = String::from("SELECT 1 FROM t AS x0");
    for i in 1..n {
        write!(sql, ", t AS x{i}").unwrap();
    }
    sql
}

pub(crate) fn numbered_table_catalog(n: usize) -> SimpleCatalog {
    assert!(n > 0);
    let tables = n
        .checked_add(5)
        .expect("catalog-scale table count must fit usize");
    (0..tables)
        .map(|i| SimpleTable::new(format!("t{i}"), Vec::new()))
        .collect()
}

pub(crate) fn numbered_table_from(n: usize) -> String {
    assert!(n > 0);
    let mut sql = String::from("SELECT 1 FROM t0");
    for i in 1..n {
        write!(sql, ", t{i}").unwrap();
    }
    sql
}

pub(crate) fn with_width(n: usize) -> String {
    format!("WITH q AS ({}) SELECT c0 FROM q", numbered_projection(n))
}

pub(crate) fn from_subquery_width(n: usize) -> String {
    format!("SELECT c0 FROM ({})", numbered_projection(n))
}

/// Two `n`-column operands whose names match in reverse order.
pub(crate) fn reversed_set_operation(operator: &str, n: usize) -> String {
    let columns = |order: &mut dyn Iterator<Item = usize>| {
        order
            .map(|i| format!("{i} AS c{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "SELECT {} {operator} SELECT {}",
        columns(&mut (0..n)),
        columns(&mut (0..n).rev())
    )
}

/// An `n`-column projection piped into an `operator` list over half its columns.
pub(crate) fn pipe_column_list(operator: &str, n: usize) -> String {
    let item = |i: usize| match operator {
        "DROP" => format!("c{i}"),
        "RENAME" => format!("c{i} AS r{i}"),
        "SET" => format!("c{i} = 1"),
        _ => panic!("no column list for pipe {operator}"),
    };
    let items = (0..n / 2).map(item).collect::<Vec<_>>().join(", ");
    format!("{} |> {operator} {items}", numbered_projection(n))
}

pub(crate) fn with_chain(n: usize) -> String {
    assert!(n > 0);
    let mut sql = String::from("WITH q0 AS (SELECT 0 AS x, 0 AS y)");
    for i in 1..n {
        write!(sql, ", q{i} AS (SELECT x, y FROM q{})", i - 1).unwrap();
    }
    write!(sql, " SELECT x, y FROM q{}", n - 1).unwrap();
    sql
}

fn numbered_projection(n: usize) -> String {
    assert!(n > 0);
    let mut sql = String::from("SELECT 0 AS c0");
    for i in 1..n {
        write!(sql, ", {i} AS c{i}").unwrap();
    }
    sql
}

fn union(n: usize) -> String {
    let mut sql = String::from("SELECT 1 AS x");
    for i in 1..n {
        write!(sql, " UNION ALL SELECT {i} AS x").unwrap();
    }
    sql
}

fn calls_literal(n: usize) -> String {
    let mut sql = String::from("SELECT ABS(0) AS r0");
    for i in 1..n {
        write!(sql, ", ABS({i}) AS r{i}").unwrap();
    }
    sql
}

fn calls_column(n: usize) -> String {
    let mut sql = String::from("SELECT ABS(c0) AS r0");
    for i in 1..n {
        write!(sql, ", ABS(c{i}) AS r{i}").unwrap();
    }
    sql.push_str(" FROM w200");
    sql
}

fn array_calls(n: usize) -> String {
    let mut sql = String::from("SELECT CODE_POINTS_TO_BYTES([65]) AS r0");
    for i in 1..n {
        write!(sql, ", CODE_POINTS_TO_BYTES([65]) AS r{i}").unwrap();
    }
    sql
}

fn nested(depth: usize) -> String {
    format!("SELECT {}TRUE", "NOT ".repeat(depth))
}

pub(crate) fn templated_distinct_structs(n: usize) -> String {
    assert!(n > 1);
    let mut sql = String::from("SELECT COALESCE(STRUCT(0 AS a0)");
    for i in 1..n {
        write!(sql, ", STRUCT({i} AS a{i})").unwrap();
    }
    sql.push(')');
    sql
}

fn group_by(n: usize) -> String {
    let keys = || {
        let mut out = String::from("c0");
        for i in 1..n - 1 {
            write!(out, ", c{i}").unwrap();
        }
        out
    };
    format!(
        "SELECT {}, SUM(c{}) AS s FROM w50 GROUP BY {}",
        keys(),
        n - 1,
        keys()
    )
}

fn group_select_list(n: usize) -> String {
    let mut out = String::from("a + 0 AS a0");
    for i in 1..n {
        write!(out, ", a + {i} AS a{i}").unwrap();
    }
    out
}

fn group_aliases(n: usize) -> String {
    let mut group_by = String::from("a0");
    for i in 1..n {
        write!(group_by, ", a{i}").unwrap();
    }
    format!("SELECT {} FROM t GROUP BY {group_by}", group_select_list(n))
}

fn group_ordinals(n: usize) -> String {
    let mut group_by = String::from("1");
    for i in 2..=n {
        write!(group_by, ", {i}").unwrap();
    }
    format!("SELECT {} FROM t GROUP BY {group_by}", group_select_list(n))
}

fn group_expressions(n: usize) -> String {
    let mut group_by = String::from("a + 0");
    for i in 1..n {
        write!(group_by, ", a + {i}").unwrap();
    }
    format!("SELECT {} FROM t GROUP BY {group_by}", group_select_list(n))
}

fn window_paths(n: usize) -> String {
    let mut sql = String::from("SELECT ROW_NUMBER() OVER (PARTITION BY c0");
    for i in 1..n / 2 {
        write!(sql, ", c{i}").unwrap();
    }
    write!(sql, " ORDER BY c{}", n / 2).unwrap();
    for i in n / 2 + 1..n {
        write!(sql, ", c{i}").unwrap();
    }
    sql.push_str(") AS r FROM w50");
    sql
}

fn window_computed(n: usize) -> String {
    let mut sql = String::from("SELECT ROW_NUMBER() OVER (PARTITION BY MOD(c0, 2)");
    for i in 1..n / 2 {
        write!(sql, ", MOD(c{i}, 2)").unwrap();
    }
    write!(sql, " ORDER BY MOD(c{}, 2)", n / 2).unwrap();
    for i in n / 2 + 1..n {
        write!(sql, ", MOD(c{i}, 2)").unwrap();
    }
    sql.push_str(") AS r FROM w50");
    sql
}

fn subquery_nest(depth: usize) -> String {
    let mut sql = String::from("SELECT a FROM t");
    for _ in 0..depth {
        sql = format!("SELECT ({sql}) FROM t");
    }
    sql
}
