//! The tables a statement or expression reads from the catalog, found as BigQuery collects
//! them before analysis: every table path except references to a `WITH` entry, a table
//! parameter or the recursive view that the statement creates, and paths rooted in a range
//! variable in scope, such as `t.arr`.

use super::visit::{Node, Visitable as _};
use super::{
    Alias, Expr, ForVersionClause, FunctionDeclaration, PathExpression, PipeOperator,
    PipeOperatorKind, QueryBody, Statement, StatementKind, TableClauseSource, TablePathBase,
    WithClause,
};
use crate::ascii::{self, EqIgnoreCase as _};
use crate::bigquery::tables_before_analysis::unsupported_table;
use crate::error::Error;
use crate::stable_sort;

/// A reference to a catalog table, as [`Node::catalog_table_paths`] finds it.
#[derive(Debug, Clone, Copy)]
pub struct CatalogTablePath<'a> {
    /// The table's path as written.
    pub path: &'a PathExpression,
    /// The `FOR SYSTEM_TIME AS OF` clause of this reference.
    pub for_system_time: Option<&'a ForVersionClause>,
    /// Whether the reference is the argument `TABLE t` of a table function.
    pub is_argument: bool,
}

#[derive(Clone, Default)]
struct Scope<'a> {
    ctes: Vec<&'a str>,
    aliases: Vec<&'a str>,
    aliases_outside_the_query_block: usize,
}

impl Scope<'_> {
    fn leave_tables(&mut self) {
        self.aliases.truncate(self.aliases_outside_the_query_block);
    }
}

enum Action<'a> {
    Visit(Node<'a>, usize),
    /// Visits what sees the variables outside the query block, but not those of its tables.
    VisitBesideTables(Node<'a>, usize),
    LeaveTables(usize),
    Alias(&'a str, usize),
    Cte(&'a str, usize),
}

pub(crate) fn snapshots_in_source_order<'a>(
    tables: &[CatalogTablePath<'a>],
) -> Vec<(&'a PathExpression, &'a ForVersionClause)> {
    let mut snapshots: Vec<_> = tables
        .iter()
        .filter_map(|table| Some((table.path, table.for_system_time?)))
        .collect();
    stable_sort::sort_by_key(&mut snapshots, |(path, _)| path.span.start);
    snapshots
}

impl Statement {
    /// The table a DML statement (`INSERT`, `DELETE`, `UPDATE`, `MERGE`, `TRUNCATE`) writes to.
    pub fn dml_target_path(&self) -> Option<&PathExpression> {
        match &self.kind {
            StatementKind::Insert(stmt) => path(&stmt.target),
            StatementKind::Delete(stmt) => path(&stmt.target),
            StatementKind::Update(stmt) => path(&stmt.target),
            StatementKind::Merge(stmt) => Some(&stmt.target),
            StatementKind::Truncate(stmt) => Some(&stmt.target),
            _ => None,
        }
    }
}

impl<'a> Node<'a> {
    /// The references whose paths are the [`catalog_paths`](Self::catalog_paths), each with its
    /// own `FOR SYSTEM_TIME AS OF` clause if it has one. A table that a query reads twice is there
    /// twice.
    pub fn catalog_table_paths(self) -> Vec<CatalogTablePath<'a>> {
        self.table_paths().catalog
    }

    /// The paths by which a query under this node names catalog tables, in the order BigQuery
    /// collects them before analysis: every table path but the
    /// [local ones](Self::local_table_paths). The table that a statement writes is not among
    /// them, nor the source of a `LIKE`, `CLONE` or `COPY`.
    pub fn catalog_paths(self) -> Vec<&'a PathExpression> {
        self.catalog_table_paths()
            .into_iter()
            .map(|table| table.path)
            .collect()
    }

    /// The error for the first table under this node that BigQuery does not support, which it
    /// reports before it analyzes the statement. It collects table names in the order `WITH`
    /// entries, then each `SELECT`'s `FROM` clause ahead of its other clauses.
    pub(crate) fn first_unsupported_table(self) -> Option<Error> {
        self.table_paths().unsupported
    }

    /// The table paths under this node that name no catalog table: references to a `WITH` entry,
    /// a table parameter or the recursive view that the statement creates, and paths that start
    /// with a range variable in scope, such as `t.arr`.
    pub fn local_table_paths(self) -> Vec<&'a PathExpression> {
        self.table_paths().local
    }

    /// The paths under this node that find no table, whatever the catalog holds.
    ///
    /// BigQuery does not collect a path that starts with a range variable, such as `t.arr`, unless
    /// another reference writes the same path. It then finds no table if `t` is out of scope where
    /// the path is resolved, as it is after `|> SELECT`.
    pub(crate) fn hidden_table_paths(self) -> Vec<&'a PathExpression> {
        let TablePaths {
            catalog, mut local, ..
        } = self.table_paths();
        let written = |path: &PathExpression| path.names.join(".");
        local.retain(|hidden| {
            hidden.names.len() > 1
                && !(catalog.iter()).any(|table| written(table.path) == written(hidden))
        });
        local
    }

    fn table_paths(self) -> TablePaths<'a> {
        let mut scopes = vec![Scope::default()];
        let mut found = TablePaths::default();
        let mut stack = vec![Action::Visit(self, 0)];
        let mut children = Vec::new();
        while let Some(action) = stack.pop() {
            let (node, mut scope) = match action {
                Action::Alias(name, scope) => {
                    scopes[scope].aliases.push(name);
                    continue;
                }
                Action::Cte(name, scope) => {
                    scopes[scope].ctes.push(name);
                    continue;
                }
                Action::LeaveTables(scope) => {
                    scopes[scope].leave_tables();
                    continue;
                }
                Action::Visit(node, scope) => (node, scope),
                Action::VisitBesideTables(node, scope) => {
                    let mut outer = scopes[scope].clone();
                    outer.leave_tables();
                    scopes.push(outer);
                    (node, scopes.len() - 1)
                }
            };
            children.clear();
            node.children(&mut children);
            if found.unsupported.is_none() {
                found.unsupported = unsupported_table(node);
            }
            match node {
                Node::Query(query) => {
                    let mut block = scopes[scope].clone();
                    block.aliases_outside_the_query_block = block.aliases.len();
                    scopes.push(block);
                    scope = scopes.len() - 1;
                    children.retain(|child| {
                        !matches!(child, Node::WithClause(_) | Node::PipeOperator(_))
                    });
                    let operators = query.pipe_operators.iter().rev();
                    stack.extend(operators.map(|op| Action::Visit(Node::PipeOperator(op), scope)));
                    if let Some(limit) = &query.limit_offset {
                        children.retain(|child| !matches!(child, Node::LimitOffset(_)));
                        stack.push(Action::Visit(Node::LimitOffset(limit), scope));
                    }
                    if !matches!(query.body, QueryBody::From(_)) {
                        stack.push(Action::LeaveTables(scope));
                    }
                    push_children(&mut stack, &children, scope);
                    if let Some(with) = &query.with_clause {
                        push_with_entries(&mut stack, &mut scopes[scope], with, scope);
                    }
                    continue;
                }
                Node::WithClause(with) => {
                    push_with_entries(&mut stack, &mut scopes[scope], with, scope);
                    continue;
                }
                Node::CreateFunctionStatement(super::CreateFunctionStatement {
                    declaration,
                    ..
                })
                | Node::CreateTableFunctionStatement(super::CreateTableFunctionStatement {
                    declaration,
                    ..
                }) => {
                    scopes.push(scopes[scope].clone());
                    scope = scopes.len() - 1;
                    scopes[scope].ctes.extend(table_parameters(declaration));
                }
                Node::CreateViewStatement(create) => {
                    found.recursive_view = create.recursive.then_some(&create.name);
                }
                Node::PipeOperator(PipeOperator {
                    kind:
                        PipeOperatorKind::RecursiveUnion {
                            alias: Some(alias), ..
                        },
                    ..
                }) => {
                    scopes.push(scopes[scope].clone());
                    scope = scopes.len() - 1;
                    scopes[scope].ctes.push(alias.name.as_str());
                }
                Node::PipeOperator(PipeOperator {
                    kind: PipeOperatorKind::As(alias),
                    ..
                }) => {
                    stack.push(Action::Alias(alias.name.as_str(), scope));
                }
                Node::PipeOperator(PipeOperator {
                    kind: PipeOperatorKind::SetOperation { .. },
                    ..
                }) => {
                    push_beside_tables(&mut stack, &children, scope);
                    continue;
                }
                Node::PipeOperator(PipeOperator { kind, .. })
                    if let Some(select) = kind.select() =>
                {
                    children.retain(|child| !matches!(child, Node::Select(_)));
                    Node::Select(select).children(&mut children);
                }
                Node::DeleteStatement(super::DeleteStatement { target, alias, .. }) => {
                    let alias = alias_name(alias.as_ref(), path(target));
                    scopes[scope].aliases.extend(alias);
                }
                Node::TruncateStatement(super::TruncateStatement { target, .. }) => {
                    scopes[scope].aliases.extend(alias_name(None, Some(target)));
                }
                Node::MergeStatement(merge) => {
                    let source = merge.source.as_node();
                    children.retain(|child| child.address() != source.address());
                    push_children(&mut stack, &children, scope);
                    let alias = alias_name(merge.alias.as_ref(), Some(&merge.target));
                    stack.extend(alias.map(|name| Action::Alias(name, scope)));
                    stack.push(Action::Visit(source, scope));
                    continue;
                }
                Node::Select(super::Select { from, .. })
                | Node::UpdateStatement(super::UpdateStatement { from, .. }) => {
                    children.retain(|child| !matches!(child, Node::FromClause(_)));
                    push_children(&mut stack, &children, scope);
                    if let Node::UpdateStatement(update) = node {
                        let alias = alias_name(update.alias.as_ref(), path(&update.target));
                        stack.extend(alias.map(|name| Action::Alias(name, scope)));
                    }
                    if let Some(from) = from {
                        stack.push(Action::Visit(Node::FromClause(from), scope));
                    }
                    continue;
                }
                Node::SetOperation(_) => {
                    for &child in children.iter().rev() {
                        scopes.push(scopes[scope].clone());
                        stack.push(Action::Visit(child, scopes.len() - 1));
                    }
                    continue;
                }
                Node::TableSubquery(table) => {
                    if let Some(alias) = &table.alias {
                        stack.push(Action::Alias(alias.name.as_str(), scope));
                    }
                    if !table.is_lateral {
                        push_beside_tables(&mut stack, &children, scope);
                        continue;
                    }
                }
                Node::TablePathExpression(table) => {
                    let table_path = match &table.base {
                        TablePathBase::Path(path) => {
                            let table = CatalogTablePath {
                                path,
                                for_system_time: table.for_system_time.as_deref(),
                                is_argument: false,
                            };
                            found.add(table, &scopes[scope]);
                            Some(path)
                        }
                        TablePathBase::StringLiteral(_) | TablePathBase::Unnest(_) => None,
                    };
                    if let Some(name) = alias_name(table.alias.as_ref(), table_path) {
                        stack.push(Action::Alias(name, scope));
                    }
                }
                Node::Tvf(table) => {
                    if let Some(name) = alias_name(table.alias.as_ref(), Some(&table.name)) {
                        stack.push(Action::Alias(name, scope));
                    }
                    push_beside_tables(&mut stack, &children, scope);
                    continue;
                }
                Node::TableClause(table) => {
                    if let TableClauseSource::Path(path) = &table.source {
                        let table = CatalogTablePath {
                            path,
                            for_system_time: None,
                            is_argument: true,
                        };
                        found.add(table, &scopes[scope]);
                    }
                }
                _ => {}
            }
            push_children(&mut stack, &children, scope);
        }
        found
    }
}

#[derive(Default)]
struct TablePaths<'a> {
    catalog: Vec<CatalogTablePath<'a>>,
    local: Vec<&'a PathExpression>,
    unsupported: Option<Error>,
    /// The name of the recursive view that the statement creates.
    recursive_view: Option<&'a PathExpression>,
}

impl<'a> TablePaths<'a> {
    fn add(&mut self, table: CatalogTablePath<'a>, scope: &Scope<'_>) {
        let shadowing = match &table.path.names[..] {
            [_] => &scope.ctes,
            _ => &scope.aliases,
        };
        let is_local = match table.path.names.first() {
            Some(first) => (shadowing.iter()).any(|name| name.eq_ignore_case(first.as_str())),
            None => true,
        };
        let is_the_view = |view: &PathExpression| ascii::same_names(&view.names, &table.path.names);
        if is_local || self.recursive_view.is_some_and(is_the_view) {
            self.local.push(table.path);
        } else {
            self.catalog.push(table);
        }
    }
}

fn push_with_entries<'a>(
    stack: &mut Vec<Action<'a>>,
    names: &mut Scope<'a>,
    with: &'a WithClause,
    scope: usize,
) {
    if with.recursive {
        names
            .ctes
            .extend(with.aliased_queries().map(|e| e.name.as_str()));
    }
    for entry in with.aliased_queries().rev() {
        if !with.recursive {
            stack.push(Action::Cte(entry.name.as_str(), scope));
        }
        stack.push(Action::VisitBesideTables(Node::Query(&entry.query), scope));
    }
}

/// The names of the parameters that stand for a table in the function's body.
fn table_parameters(declaration: &FunctionDeclaration) -> impl Iterator<Item = &str> {
    let parameters = declaration.parameters.parameters.iter();
    parameters
        .filter(|parameter| parameter.is_table())
        .filter_map(|parameter| Some(parameter.name.as_ref()?.as_str()))
}

pub(super) fn path(expr: &Expr) -> Option<&PathExpression> {
    match expr.unparenthesized() {
        Expr::Path(path) => Some(path),
        _ => None,
    }
}

fn alias_name<'a>(alias: Option<&'a Alias>, path: Option<&'a PathExpression>) -> Option<&'a str> {
    alias
        .map(|alias| alias.name.as_str())
        .or_else(|| Some(path?.names.last()?.as_str()))
}

fn push_children<'a>(stack: &mut Vec<Action<'a>>, children: &[Node<'a>], scope: usize) {
    stack.extend(
        children
            .iter()
            .rev()
            .map(|&node| Action::Visit(node, scope)),
    );
}

fn push_beside_tables<'a>(stack: &mut Vec<Action<'a>>, children: &[Node<'a>], scope: usize) {
    let children = children.iter().rev();
    stack.extend(children.map(|&node| Action::VisitBesideTables(node, scope)));
}

#[cfg(test)]
mod tests {
    use super::Node;

    fn paths(sql: &str) -> Vec<String> {
        let statement = crate::parse(sql).unwrap();
        let reads = Node::Statement(&statement).catalog_paths();
        reads.iter().map(ToString::to_string).collect()
    }

    /// Queries, and the catalog tables each reads in the `WHERE` clause of a `DELETE`.
    #[rustfmt::skip]
    const QUERIES: &[(&str, &[&str])] = &[
        // A `WITH` entry hides a table from its own query, the later entries and, if recursive,
        // every entry.
        ("WITH x AS (SELECT * FROM ds.source) SELECT * FROM x", &["ds.source"]),
        ("WITH `ds.x` AS (SELECT 1) SELECT * FROM `ds.x`", &[]),
        ("WITH x AS (SELECT * FROM y), y AS (SELECT 1) SELECT * FROM x", &["y"]),
        ("WITH RECURSIVE x AS (SELECT * FROM y), y AS (SELECT 1) SELECT * FROM x", &[]),
        ("WITH x AS (SELECT 1) SELECT * FROM x) AND EXISTS(SELECT * FROM x", &["x"]),
        ("SELECT 1 AS k |> WITH t AS (SELECT 1 AS k) |> JOIN t USING (k)", &[]),
        ("SELECT 1 AS k |> JOIN t USING (k) |> WITH t AS (SELECT 1 AS k)", &["t"]),
        ("SELECT 1 AS k |> WITH t AS (SELECT 1 AS k)) AND EXISTS(SELECT * FROM t", &["t"]),
        ("SELECT 1 |> WITH t AS (SELECT 1 AS k), u AS (SELECT * FROM t) |> CROSS JOIN u", &[]),
        ("FROM (SELECT 1 AS x) |> RECURSIVE UNION ALL (FROM r |> WHERE x < 5) AS r", &[]),
        // A path rooted in a range variable reads no table. A table subquery and the arguments of a
        // table function see the variables outside its query block, but not those beside it.
        ("SELECT * FROM UNNEST([STRUCT([1] AS a)]) x, x.a", &[]),
        ("SELECT * FROM target.arr", &[]),
        ("SELECT 1 FROM (SELECT * FROM target.arr)", &[]),
        ("SELECT 1 FROM ds.s WHERE EXISTS(SELECT 1 FROM (SELECT e FROM s.arr AS e))", &["ds.s"]),
        ("SELECT 1 FROM ds.source s, (SELECT * FROM s.arr)", &["ds.source", "s.arr"]),
        ("SELECT 1 FROM ds.source s, LATERAL (SELECT * FROM s.arr)", &["ds.source"]),
        ("SELECT 1 FROM ds.source s, ds.f(TABLE s.arr, (SELECT 1 FROM s.b))",
         &["ds.source", "s.arr", "s.b"]),
        ("SELECT 1 FROM ds.source s WHERE EXISTS(SELECT 1 FROM ds.f(TABLE s.arr))", &["ds.source"]),
        ("FROM ds.source |> AS s |> CROSS JOIN s.arr |> SELECT 1 |> CROSS JOIN s.arr", &["ds.source"]),
        ("FROM ds.source |> CROSS JOIN s.arr |> AS s", &["ds.source", "s.arr"]),
        ("FROM ds.source s |> UNION ALL (SELECT 1 FROM s.arr) |> WITH w AS (SELECT 1 FROM s.b)",
         &["ds.source", "s.arr", "s.b"]),
        ("SELECT 1 FROM ds.source s ORDER BY (SELECT 1 FROM s.arr) LIMIT (SELECT 1 FROM s.b)",
         &["ds.source", "s.b"]),
        ("SELECT 1 FROM ds.source s |> AS t |> CROSS JOIN s.arr |> CROSS JOIN t.arr",
         &["ds.source", "s.arr"]),
        ("SELECT * FROM ds.source s UNION ALL SELECT * FROM s.arr", &["ds.source", "s.arr"]),
        // The names an offset or postfix operator gives are no range variables here.
        ("SELECT * FROM UNNEST([1]) x WITH OFFSET AS p, p.arr", &["p.arr"]),
        ("SELECT * FROM (SELECT 1 a, 'x' b) PIVOT(SUM(a) FOR b IN ('x')) p, p.arr", &["p.arr"]),
        ("SELECT * FROM (SELECT 1 a, 2 b) UNPIVOT(v FOR k IN (a, b)) p, p.arr", &["p.arr"]),
        ("SELECT * FROM ds.s MATCH_RECOGNIZE (ORDER BY a MEASURES FIRST(a) AS x \
          PATTERN (A) DEFINE A AS TRUE) m, m.arr", &["ds.s", "m.arr"]),
        ("SELECT 1 FROM ds.a WHERE TRUE QUALIFY EXISTS(SELECT 1 FROM ds.q) \
          WINDOW w AS (ORDER BY (SELECT 1 FROM ds.w))", &["ds.a", "ds.q", "ds.w"]),
        ("FROM ds.a \
          |> SELECT ROW_NUMBER() OVER w AS n WINDOW w AS (ORDER BY (SELECT 1 FROM ds.s)) \
          |> EXTEND ROW_NUMBER() OVER v AS m WINDOW v AS (ORDER BY (SELECT 1 FROM ds.e))",
         &["ds.a", "ds.s", "ds.e"]),
    ];

    #[test]
    fn a_dml_statement_reads_the_catalog_tables_its_scopes_do_not_name() {
        for (query, tables) in QUERIES {
            let found = paths(&format!("DELETE FROM ds.target WHERE EXISTS({query})"));
            assert_eq!(found, **tables, "{query}");
        }
        let update = "UPDATE ds.target SET a = (SELECT x.a FROM x.arr) FROM ds.source x WHERE true";
        assert_eq!(paths(update), ["ds.source"]);
        let merge = "MERGE ds.target t USING ds.source s ON t.a = s.a \
                     WHEN MATCHED AND EXISTS(SELECT 1 FROM s.arr) THEN DELETE";
        assert_eq!(paths(merge), ["ds.source"]);
        let merge = "MERGE ds.target t USING t.arr s ON EXISTS(SELECT 1 FROM t.arr2) \
                     WHEN MATCHED THEN DELETE";
        assert_eq!(paths(merge), ["t.arr"]);
        let update = "UPDATE ds.target t SET a = (SELECT 1 FROM t.arr2) FROM t.arr WHERE true";
        assert_eq!(paths(update), ["t.arr"]);
        let insert = "INSERT ds.target (a) SELECT 1 FROM target.arr";
        assert_eq!(paths(insert), ["target.arr"]);
    }

    #[test]
    fn each_reference_to_a_table_has_its_own_time() {
        let query = "WITH w AS (SELECT * FROM t) \
                     SELECT (SELECT 1 FROM u) FROM w, t FOR SYSTEM_TIME AS OF '2026-01-01'";
        let statement = crate::parse(query).unwrap();
        let tables = Node::Statement(&statement).catalog_table_paths();
        let text = |span: crate::Span| span.text(query);
        let read = tables.iter().map(|table| {
            let time = table.for_system_time.map(|clause| text(clause.expr.span()));
            (text(table.path.span), time)
        });
        let expected = [("t", None), ("t", Some("'2026-01-01'")), ("u", None)];
        assert_eq!(read.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn the_source_of_a_copy_is_no_table_of_a_query() {
        for clause in ["LIKE", "CLONE", "COPY"] {
            let create = format!("CREATE TABLE ds.n {clause} ds.source");
            assert_eq!(paths(&create), [""; 0], "{create}");
        }
    }

    #[test]
    fn a_table_parameter_is_no_catalog_table_in_the_body_of_its_function() {
        let function = "CREATE TABLE FUNCTION ds.f(x TABLE<a INT64>, y INT64) AS \
                        (SELECT * FROM X, y, ds.source)";
        assert_eq!(paths(function), ["y", "ds.source"]);
    }
}
