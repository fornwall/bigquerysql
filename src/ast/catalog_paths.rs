//! The tables a statement or expression reads from the catalog, found as BigQuery collects
//! them before analysis: every table path except references to a `WITH` entry and paths
//! rooted in a range variable in scope, such as `t.arr`.

use super::visit::{Descendants, Node};
use super::{
    Alias, Expr, ForVersionClause, PathExpression, PipeOperator, PipeOperatorKind, Statement,
    StatementKind, TableClauseSource, TablePathBase, WindowClause, WithClause,
};

#[derive(Clone, Copy)]
pub(crate) struct CatalogTablePath<'a> {
    pub(crate) path: &'a PathExpression,
    pub(crate) for_system_time: Option<&'a ForVersionClause>,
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

pub(crate) fn snapshots_in_written_order<'a>(
    tables: &[CatalogTablePath<'a>],
) -> Vec<(&'a PathExpression, &'a ForVersionClause)> {
    let mut snapshots: Vec<_> = tables
        .iter()
        .filter_map(|table| Some((table.path, table.for_system_time?)))
        .collect();
    snapshots.sort_by_key(|(path, _)| path.span.start);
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

    /// For a DML statement, its target table followed by every catalog table it reads.
    pub fn dml_table_paths(&self) -> Option<Vec<&PathExpression>> {
        let target = self.dml_target_path()?;
        let mut paths = vec![target];
        paths.extend(
            Node::Statement(self)
                .catalog_table_paths(&[])
                .into_iter()
                .map(|table| table.path),
        );
        Some(paths)
    }
}

impl Expr {
    /// Catalog table paths read by this expression, excluding CTEs and paths
    /// rooted in local range variables such as implicit array scans.
    pub fn catalog_table_paths(&self) -> Vec<&PathExpression> {
        Node::Expr(self)
            .catalog_table_paths(&[])
            .into_iter()
            .map(|table| table.path)
            .collect()
    }
}

/// A preorder walk over the nodes in which BigQuery looks up the objects a
/// statement names before analyzing it: it leaves out the `QUALIFY` and `WINDOW`
/// clauses of each `SELECT`, but not a pipe operator's `WINDOW` clause.
#[derive(Debug)]
pub struct PrefetchedDescendants<'a> {
    walk: Descendants<'a>,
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
    /// Walks this node and its descendants, leaving out the clauses [`PrefetchedDescendants`]
    /// skips.
    pub fn prefetched_descendants(self) -> PrefetchedDescendants<'a> {
        PrefetchedDescendants {
            walk: self.descendants(),
            pipe_window_clauses: Vec::new(),
        }
    }

    pub(crate) fn catalog_table_paths(
        self,
        relation_arguments: &[&'a str],
    ) -> Vec<CatalogTablePath<'a>> {
        self.table_paths(relation_arguments).catalog
    }

    /// The first string literal naming a table under this node, in the order BigQuery
    /// collects table names: `WITH` entries, then each `SELECT`'s `FROM` clause ahead of its
    /// other clauses.
    pub(crate) fn first_string_literal_table(self) -> Option<&'a Expr> {
        self.table_paths(&[]).literals.first().copied()
    }

    /// Table paths under this node that name no catalog object: references to
    /// a CTE and paths rooted in a range variable in scope, such as `t.arr`.
    pub fn local_table_paths(self) -> Vec<&'a PathExpression> {
        self.table_paths(&[]).local
    }

    fn table_paths(self, relation_arguments: &[&'a str]) -> TablePaths<'a> {
        let mut scope = Scope {
            ctes: relation_arguments.to_vec(),
            ..Scope::default()
        };
        if let Node::Statement(statement) = self {
            scope.aliases.extend(statement.dml_target_alias());
        }
        self.walk_table_paths(scope)
    }

    fn walk_table_paths(self, scope: Scope<'a>) -> TablePaths<'a> {
        let mut scopes = vec![scope];
        let mut paths = Vec::new();
        let mut local = Vec::new();
        let mut literals = Vec::new();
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
                            if is_catalog_path(path, &scopes[scope]) {
                                paths.push(CatalogTablePath {
                                    path,
                                    for_system_time: table.for_system_time.as_deref(),
                                });
                            } else {
                                local.push(path);
                            }
                            Some(path)
                        }
                        TablePathBase::StringLiteral(literal) => {
                            literals.push(&**literal);
                            None
                        }
                        TablePathBase::Unnest(_) => None,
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
                        if is_catalog_path(path, &scopes[scope]) {
                            paths.push(CatalogTablePath {
                                path,
                                for_system_time: None,
                            });
                        } else {
                            local.push(path);
                        }
                    }
                }
                _ => {}
            }
            push_children(&mut stack, &children, scope);
        }
        TablePaths {
            catalog: paths,
            local,
            literals,
        }
    }
}

struct TablePaths<'a> {
    catalog: Vec<CatalogTablePath<'a>>,
    local: Vec<&'a PathExpression>,
    literals: Vec<&'a Expr>,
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

fn is_catalog_path(path: &PathExpression, scope: &Scope<'_>) -> bool {
    let Some(first) = path.names.first() else {
        return false;
    };
    let shadowing = if path.names.len() == 1 {
        &scope.ctes
    } else {
        &scope.aliases
    };
    !shadowing
        .iter()
        .any(|name| name.eq_ignore_ascii_case(first.as_str()))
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
    fn paths(sql: &str) -> Vec<String> {
        crate::parse(sql)
            .unwrap()
            .dml_table_paths()
            .unwrap()
            .iter()
            .map(ToString::to_string)
            .collect()
    }

    #[test]
    fn dml_catalog_paths_keep_missing_tables_after_expression_errors() {
        assert_eq!(
            paths("DELETE FROM ds.target WHERE nosuch AND EXISTS(SELECT 1 FROM ds.missing)"),
            ["ds.target", "ds.missing"]
        );
        assert_eq!(
            paths("UPDATE ds.target SET a=(SELECT x.a FROM x.arr) FROM ds.source x WHERE true"),
            ["ds.target", "ds.source"]
        );
    }

    #[test]
    fn dml_catalog_paths_respect_cte_scope_and_visibility() {
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(WITH x AS (SELECT * FROM ds.source) SELECT * FROM x)"
            ),
            ["ds.target", "ds.source"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(WITH `ds.x` AS (SELECT 1) SELECT * FROM `ds.x`)"
            ),
            ["ds.target"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(WITH x AS (SELECT * FROM y), y AS (SELECT 1) SELECT * FROM x)"
            ),
            ["ds.target", "y"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(WITH RECURSIVE x AS (SELECT * FROM y), y AS (SELECT 1) SELECT * FROM x)"
            ),
            ["ds.target"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(WITH x AS (SELECT 1) SELECT * FROM x) AND EXISTS(SELECT * FROM x)"
            ),
            ["ds.target", "x"]
        );
    }

    #[test]
    fn a_table_subquery_sees_the_aliases_outside_its_query_block_but_not_its_siblings() {
        assert_eq!(
            paths("DELETE FROM ds.target t WHERE EXISTS(SELECT 1 FROM (SELECT * FROM t.arr))"),
            ["ds.target"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 FROM ds.source s WHERE EXISTS(SELECT 1 FROM (SELECT e FROM s.arr AS e)))"
            ),
            ["ds.target", "ds.source"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 FROM ds.source s, (SELECT * FROM s.arr))"
            ),
            ["ds.target", "ds.source", "s.arr"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 FROM ds.source s, LATERAL (SELECT * FROM s.arr))"
            ),
            ["ds.target", "ds.source"]
        );
    }

    #[test]
    fn catalog_paths_respect_pipe_with_scope() {
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 AS k |> WITH t AS (SELECT 1 AS k) |> JOIN t USING (k))"
            ),
            ["ds.target"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 AS k |> JOIN t USING (k) |> WITH t AS (SELECT 1 AS k))"
            ),
            ["ds.target", "t"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 AS k |> WITH t AS (SELECT 1 AS k)) AND EXISTS(SELECT * FROM t)"
            ),
            ["ds.target", "t"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 AS k |> WITH t1 AS (SELECT 1 AS k), t2 AS (SELECT * FROM t1) |> JOIN t2 USING (k))"
            ),
            ["ds.target"]
        );
    }

    #[test]
    fn catalog_paths_leave_out_a_select_qualify_and_window_clause_but_not_a_pipe_window_clause() {
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT 1 FROM ds.a WHERE TRUE QUALIFY EXISTS(SELECT 1 FROM ds.q) WINDOW w AS (ORDER BY (SELECT 1 FROM ds.w)))"
            ),
            ["ds.target", "ds.a"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(FROM ds.a |> SELECT ROW_NUMBER() OVER w AS n WINDOW w AS (ORDER BY (SELECT 1 FROM ds.s)) |> EXTEND ROW_NUMBER() OVER v AS m WINDOW v AS (ORDER BY (SELECT 1 FROM ds.e)))"
            ),
            ["ds.target", "ds.a", "ds.s", "ds.e"]
        );
    }

    #[test]
    fn catalog_paths_let_a_recursive_union_read_its_own_alias() {
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(FROM (SELECT 1 AS x) |> RECURSIVE UNION ALL (FROM r |> WHERE x < 5) AS r)"
            ),
            ["ds.target"]
        );
    }

    #[test]
    fn dml_catalog_paths_distinguish_aliases_from_tables() {
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT * FROM UNNEST([STRUCT([1] AS a)]) x, x.a)"
            ),
            ["ds.target"]
        );
        assert_eq!(
            paths("DELETE FROM ds.target t WHERE EXISTS(SELECT * FROM t.a)"),
            ["ds.target"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT * FROM ds.source x, (SELECT * FROM x.a))"
            ),
            ["ds.target", "ds.source", "x.a"]
        );
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT * FROM ds.source x UNION ALL SELECT * FROM x.a)"
            ),
            ["ds.target", "ds.source", "x.a"]
        );
        assert_eq!(
            paths(
                "MERGE ds.target t USING ds.source s ON t.a=s.a WHEN MATCHED AND EXISTS(SELECT 1 FROM s.arr) THEN DELETE"
            ),
            ["ds.target", "ds.source"]
        );
    }

    #[test]
    fn dml_catalog_prefetch_does_not_bind_offset_or_postfix_output_aliases() {
        for sql in [
            "DELETE FROM ds.target WHERE EXISTS(SELECT * FROM UNNEST([1]) x WITH OFFSET AS p, p.arr)",
            "DELETE FROM ds.target WHERE EXISTS(SELECT * FROM (SELECT 1 AS a, 'x' AS b) PIVOT(SUM(a) FOR b IN ('x')) p, p.arr)",
            "DELETE FROM ds.target WHERE EXISTS(SELECT * FROM (SELECT 1 AS a, 2 AS b) UNPIVOT(v FOR k IN (a,b)) p, p.arr)",
        ] {
            assert_eq!(paths(sql), ["ds.target", "p.arr"]);
        }
        assert_eq!(
            paths(
                "DELETE FROM ds.target WHERE EXISTS(SELECT * FROM ds.source t MATCH_RECOGNIZE (ORDER BY a MEASURES FIRST(a) AS x PATTERN(A) DEFINE A AS TRUE) m, m.arr)"
            ),
            ["ds.target", "ds.source", "m.arr"]
        );
    }
}
