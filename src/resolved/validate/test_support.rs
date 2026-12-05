use super::{ViolationKind, validate};
use crate::analyze;
use crate::catalog::{
    Column, SimpleCatalog, SimpleConstant, SimpleTable, SimpleTableValuedFunction,
    TableValuedFunctionOutput, TableValuedFunctionResult, TableValuedFunctionSignature,
};
use crate::resolved::visit::{NodeMut, VisitableMut};
use crate::resolved::{
    AlterObjectStmt, CreateViewBase, Expr, OutputColumn, QueryStmt, ResolvedColumn, Scan,
    Statement, Value,
};
use crate::types::{StructField, Type};

pub(super) const NOWHERE: usize = 9_999;

pub(super) fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("x", Type::Int64),
                Column::new("label", Type::String),
            ],
        ))
        .with_table(SimpleTable::new("u", vec![Column::new("k", Type::Int64)]))
        .with_table(SimpleTable::new(
            "structured",
            vec![Column::new(
                "s",
                Type::Struct(
                    vec![StructField {
                        name: Some("a".to_string()),
                        ty: Type::Int64,
                    }]
                    .into(),
                ),
            )],
        ))
        .with_constant(SimpleConstant::new(["c"], Type::Int64, Value::Int64(1)))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["one_row"],
            vec![TableValuedFunctionSignature {
                arguments: Vec::new(),
                result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                    "v",
                    Type::Int64,
                )]),
            }],
            TableValuedFunctionOutput::Fixed(vec![Column::new("v", Type::Int64)]),
        ))
}

pub(super) fn analyzed(sql: &str) -> Statement {
    let stmt = analyze(sql, &catalog())
        .unwrap_or_else(|e| panic!("`{sql}` should resolve: {e}"))
        .into_statement();
    assert_eq!(
        validate(&stmt),
        Vec::new(),
        "`{sql}` must start well-formed:\n{}",
        stmt.debug_string(),
    );
    stmt
}

pub(super) fn kinds(stmt: &Statement) -> Vec<ViolationKind> {
    validate(stmt).into_iter().map(|v| v.kind).collect()
}

pub(in crate::resolved) fn int64(value: i64) -> Expr {
    Expr::int64_literal(value)
}

pub(super) fn perturb(stmt: &mut Statement, mut f: impl FnMut(&mut NodeMut<'_>) -> bool) {
    let mut done = false;
    stmt.for_each_node_mut(|node| {
        if !done {
            done = f(node);
        }
    });
    assert!(done, "the perturbation found no node to apply to");
}

pub(super) fn perturb_take<T>(
    stmt: &mut Statement,
    mut pick: impl FnMut(&mut NodeMut<'_>) -> Option<T>,
) -> T {
    let mut found = None;
    stmt.for_each_node_mut(|node| {
        if found.is_none() {
            found = pick(node);
        }
    });
    found.expect("the read found no node to apply to")
}

macro_rules! perturbed {
    ($sql:expr, $pat:pat if $guard:expr => $body:expr $(,)?) => {{
        let mut stmt = analyzed($sql);
        perturb(&mut stmt, |node| match node {
            $pat if $guard => {
                $body;
                true
            }
            _ => false,
        });
        stmt
    }};
    ($sql:expr, $pat:pat => $body:expr $(,)?) => {{
        let mut stmt = analyzed($sql);
        perturb(&mut stmt, |node| match node {
            $pat => {
                $body;
                true
            }
            _ => false,
        });
        stmt
    }};
}

pub(super) use perturbed;

pub(super) fn fabricated(id: usize, ty: Type) -> ResolvedColumn {
    ResolvedColumn::new(id, "$fabricated", "ghost", ty)
}

pub(in crate::resolved) fn query_of(
    name: &str,
    column: ResolvedColumn,
    query: Scan,
    is_value_table: bool,
) -> Statement {
    Statement::Query(QueryStmt {
        hint_list: Vec::new(),
        is_value_table,
        output_columns: vec![OutputColumn {
            name: name.into(),
            column,
        }],
        query,
    })
}

pub(super) fn view_base(stmt: &mut Statement) -> &mut CreateViewBase {
    match stmt {
        Statement::CreateView(view) => &mut view.base,
        Statement::CreateMaterializedView(view) => &mut view.base,
        _ => unreachable!("the fixture creates a view"),
    }
}

pub(super) fn materialized_view(
    stmt: &mut Statement,
) -> &mut crate::resolved::CreateMaterializedViewStmt {
    let Statement::CreateMaterializedView(view) = stmt else {
        unreachable!("the fixture is a CREATE MATERIALIZED VIEW")
    };
    view
}

pub(super) fn alter(stmt: &mut Statement) -> &mut AlterObjectStmt {
    let Statement::AlterObject(alter) = stmt else {
        unreachable!("the fixture is an ALTER TABLE")
    };
    alter
}

pub(super) const VIEW_FIXTURES: [&str; 2] = [
    "CREATE VIEW v AS SELECT x FROM t",
    "CREATE MATERIALIZED VIEW mv AS SELECT x FROM t",
];

pub(super) const REPLICA_FIXTURE: &str = "CREATE MATERIALIZED VIEW mv AS REPLICA OF u";
