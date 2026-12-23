//! The tables a statement or expression reads from the catalog, found as BigQuery collects
//! them before analysis: every table path except references to a `WITH` entry or a table
//! parameter and paths rooted in a range variable in scope, such as `t.arr`.

use super::visit::{Descendants, Node};
use super::{
    Alias, Expr, ForVersionClause, FunctionDeclaration, PathExpression, PipeOperator,
    PipeOperatorKind, Statement, StatementKind, TableClauseSource, TablePathBase, WindowClause,
    WithClause,
};
use crate::ascii::EqIgnoreCase as _;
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
}

#[derive(Clone, Default)]
struct Scope<'a> {
    ctes: Vec<&'a str>,
    aliases: Vec<&'a str>,
    aliases_outside_the_query_block: usize,
}

enum Action<'a> {
    Visit(Node<'a>, usize),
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

    fn dml_target_alias(&self) -> Option<&str> {
        let alias = match &self.kind {
            StatementKind::Delete(stmt) => stmt.alias.as_ref(),
            StatementKind::Update(stmt) => stmt.alias.as_ref(),
            StatementKind::Merge(stmt) => stmt.alias.as_ref(),
            _ => None,
        };
        alias_name(alias, self.dml_target_path())
    }
}

/// The walk that [`Node::prefetched_descendants`] returns.
#[derive(Debug)]
pub struct PrefetchedDescendants<'a> {
    walk: Descendants<Node<'a>>,
    pipe_window_clauses: Vec<&'a WindowClause>,
}

impl PrefetchedDescendants<'_> {
    /// Skips the children of the most recently yielded node.
    pub fn skip_children(&mut self) {
        self.walk.skip_children();
    }
}

impl<'a> Iterator for PrefetchedDescendants<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Node<'a>> {
        loop {
            let node = self.walk.next()?;
            match node {
                Node::PipeOperator(operator) => self.pipe_window_clauses.extend(
                    operator
                        .kind
                        .select()
                        .and_then(|select| select.window_clause.as_ref()),
                ),
                Node::Qualify(_) => {
                    self.walk.skip_children();
                    continue;
                }
                Node::WindowClause(window_clause)
                    if !self
                        .pipe_window_clauses
                        .iter()
                        .any(|pipe| std::ptr::eq(*pipe, window_clause)) =>
                {
                    self.walk.skip_children();
                    continue;
                }
                _ => {}
            }
            return Some(node);
        }
    }
}

impl<'a> Node<'a> {
    /// Walks the nodes in which BigQuery looks up the objects a statement names before it
    /// analyzes the statement: the walk [`Node::descendants`] makes, leaving out the `QUALIFY`
    /// and `WINDOW` clauses of each `SELECT`, but not a pipe operator's `WINDOW` clause.
    pub fn prefetched_descendants(self) -> PrefetchedDescendants<'a> {
        PrefetchedDescendants {
            walk: self.descendants(),
            pipe_window_clauses: Vec::new(),
        }
    }

    /// The references whose paths are the [`catalog_paths`](Self::catalog_paths), each with its
    /// own `FOR SYSTEM_TIME AS OF` clause if it has one. A table that a query reads twice is there
    /// twice.
    pub fn catalog_table_paths(self) -> Vec<CatalogTablePath<'a>> {
        self.table_paths().catalog
    }

    /// The paths by which a query under this node names catalog tables, in the order BigQuery
    /// collects them before analysis: every table path but the
    /// [local ones](Self::local_table_paths) and those in the clauses that
    /// [`prefetched_descendants`](Self::prefetched_descendants) leaves out. The table that a
    /// statement writes is not among them, nor the source of a `LIKE`, `CLONE` or `COPY`.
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

    /// The table paths under this node that name no catalog table: references to a `WITH` entry
    /// or a table parameter, and paths that start with a range variable in scope, such as
    /// `t.arr`.
    pub fn local_table_paths(self) -> Vec<&'a PathExpression> {
        self.table_paths().local
    }

    fn table_paths(self) -> TablePaths<'a> {
        let mut scope = Scope::default();
        if let Node::Statement(statement) = self {
            scope.aliases.extend(statement.dml_target_alias());
        }
        self.walk_table_paths(scope)
    }

    fn walk_table_paths(self, scope: Scope<'a>) -> TablePaths<'a> {
        let mut scopes = vec![scope];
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
                Action::Visit(node, scope) => (node, scope),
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
                    children.retain(|child| !matches!(child, Node::WithClause(_)));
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
                Node::PipeOperator(PipeOperator { kind, .. })
                    if let Some(select) = kind.select() =>
                {
                    children.retain(|child| !matches!(child, Node::Select(_)));
                    Node::Select(select).children(&mut children);
                }
                Node::Select(super::Select { from, .. })
                | Node::UpdateStatement(super::UpdateStatement { from, .. }) => {
                    children.retain(|child| {
                        !matches!(
                            child,
                            Node::FromClause(_) | Node::Qualify(_) | Node::WindowClause(_)
                        )
                    });
                    push_children(&mut stack, &children, scope);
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
                        let mut outer = scopes[scope].clone();
                        outer
                            .aliases
                            .truncate(outer.aliases_outside_the_query_block);
                        scopes.push(outer);
                        scope = scopes.len() - 1;
                    }
                }
                Node::TablePathExpression(table) => {
                    let table_path = match &table.base {
                        TablePathBase::Path(path) => {
                            found.add(path, table.for_system_time.as_deref(), &scopes[scope]);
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
                }
                Node::TableClause(table) => {
                    if let TableClauseSource::Path(path) = &table.source {
                        found.add(path, None, &scopes[scope]);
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
}

impl<'a> TablePaths<'a> {
    fn add(
        &mut self,
        path: &'a PathExpression,
        for_system_time: Option<&'a ForVersionClause>,
        scope: &Scope<'_>,
    ) {
        let Some(first) = path.names.first() else {
            return self.local.push(path);
        };
        let shadowing = if path.names.len() == 1 {
            &scope.ctes
        } else {
            &scope.aliases
        };
        if shadowing
            .iter()
            .any(|name| name.eq_ignore_case(first.as_str()))
        {
            self.local.push(path);
        } else {
            self.catalog.push(CatalogTablePath {
                path,
                for_system_time,
            });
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
        stack.push(Action::Visit(Node::Query(&entry.query), scope));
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
        // A path rooted in a range variable reads no table. A table subquery sees the variables
        // outside its query block, but not those beside it.
        ("SELECT * FROM UNNEST([STRUCT([1] AS a)]) x, x.a", &[]),
        ("SELECT * FROM target.arr", &[]),
        ("SELECT 1 FROM (SELECT * FROM target.arr)", &[]),
        ("SELECT 1 FROM ds.s WHERE EXISTS(SELECT 1 FROM (SELECT e FROM s.arr AS e))", &["ds.s"]),
        ("SELECT 1 FROM ds.source s, (SELECT * FROM s.arr)", &["ds.source", "s.arr"]),
        ("SELECT 1 FROM ds.source s, LATERAL (SELECT * FROM s.arr)", &["ds.source"]),
        ("SELECT * FROM ds.source s UNION ALL SELECT * FROM s.arr", &["ds.source", "s.arr"]),
        // The names an offset or postfix operator gives are no range variables here.
        ("SELECT * FROM UNNEST([1]) x WITH OFFSET AS p, p.arr", &["p.arr"]),
        ("SELECT * FROM (SELECT 1 a, 'x' b) PIVOT(SUM(a) FOR b IN ('x')) p, p.arr", &["p.arr"]),
        ("SELECT * FROM (SELECT 1 a, 2 b) UNPIVOT(v FOR k IN (a, b)) p, p.arr", &["p.arr"]),
        ("SELECT * FROM ds.s MATCH_RECOGNIZE (ORDER BY a MEASURES FIRST(a) AS x \
          PATTERN (A) DEFINE A AS TRUE) m, m.arr", &["ds.s", "m.arr"]),
        // `QUALIFY` and `WINDOW` clauses are left out, but not a pipe operator's `WINDOW`.
        ("SELECT 1 FROM ds.a WHERE TRUE QUALIFY EXISTS(SELECT 1 FROM ds.q) \
          WINDOW w AS (ORDER BY (SELECT 1 FROM ds.w))", &["ds.a"]),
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
