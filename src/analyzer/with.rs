use crate::analyzer::{Analyzer, Scope, SharedNames, shared_names, wrap_in_with};
use crate::ascii;
use crate::ascii::AsciiCase as _;
use crate::ast;
use crate::ast::visit::Node;
use crate::bigquery::with_recursive::top_level_query;
use crate::error::Result;
use crate::hash::{HashMap, HashSet};
use crate::resolved as r;
use std::sync::Arc;

/// The path a WITH entry or recursive view is read by.
#[derive(Clone)]
pub(super) struct SubqueryName {
    path: Vec<String>,
    pub(super) sql: String,
}

impl SubqueryName {
    pub(super) fn single(alias: &str) -> Self {
        Self::path(vec![alias.to_string()], alias.to_string())
    }

    pub(super) fn path(path: Vec<String>, sql: String) -> Self {
        SubqueryName { path, sql }
    }
}

pub(super) struct NamedSubquery {
    pub(super) name: SubqueryName,
    pub(super) unique_alias: String,
    pub(super) column_list: Vec<r::ResolvedColumn>,
    pub(super) namelist: SharedNames,
    pub(super) state: SubqueryState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SubqueryState {
    Resolved,
    /// The non-recursive term of the entry is resolving, which cannot read the entry.
    NonRecursiveTerm,
    /// The recursive term of the entry is resolving, whose reads of it are recursive references.
    RecursiveTerm,
}

/// The WITH entries in scope and what resolving them recorded.
#[derive(Default)]
pub(super) struct WithClauses {
    pub(super) subqueries: Vec<NamedSubquery>,
    /// Every recursive reference resolved so far, in resolution order.
    pub(super) recursive_refs: Vec<RecursiveRefInfo>,
    /// The lowercased names given to WITH scans, unique across the statement.
    unique_aliases: HashSet<String>,
}

impl WithClauses {
    fn unique_alias(&mut self, alias: &str) -> String {
        let mut candidate = alias.to_string();
        while !self.unique_aliases.insert(candidate.to_lower()) {
            candidate = format!("{candidate}_{}", self.unique_aliases.len());
        }
        candidate
    }
}

pub(super) struct RecursiveRefInfo {
    pub(super) first_column_id: usize,
    pub(super) span: crate::Span,
    /// The place in [`WithClauses::subqueries`] of the query referred to.
    pub(super) subquery: usize,
}

impl Analyzer<'_> {
    pub(super) fn resolve_with_clause(
        &mut self,
        with: Option<&ast::WithClause>,
    ) -> Result<Vec<r::WithEntry>> {
        let Some(with) = with else {
            return Ok(Vec::new());
        };
        let queries = self.with_clause_queries(with)?;
        let correlation = self.correlation.take();
        let entries = self.resolve_with_entry_bodies(with, &queries);
        self.correlation = correlation;
        entries
    }

    fn with_clause_queries<'w>(
        &self,
        with: &'w ast::WithClause,
    ) -> Result<Vec<&'w ast::AliasedQuery>> {
        let mut aliases = ascii::NameSet::default();
        let mut queries = Vec::with_capacity(with.entries.len());
        let mut group_rows = None;
        for entry in &with.entries {
            match entry {
                ast::WithClauseEntry::Query(query) => {
                    if !aliases.insert(&query.name.name) {
                        reject!(
                            query.name.span,
                            "Duplicate alias {} for WITH subquery",
                            query.name.name
                        );
                    }
                    queries.push(query);
                }
                ast::WithClauseEntry::GroupRows(entry) => {
                    let message = if self.is_outermost(with) {
                        "GROUP ROWS are not allowed in the outer-most query"
                    } else if group_rows.is_some() {
                        "Cannot have more than one GROUP ROWS alias in a with clause"
                    } else if !queries.is_empty() {
                        "GROUP ROWS must be the first entry in a WITH clause"
                    } else {
                        group_rows = Some(entry.span);
                        continue;
                    };
                    reject!(entry.span, "{message}");
                }
            }
        }
        if let Some(at) = group_rows {
            reject!(at, "GROUP ROWS is not supported");
        }
        Ok(queries)
    }

    /// Whether `with` starts the query whose rows the statement returns or stores.
    fn is_outermost(&self, with: &ast::WithClause) -> bool {
        let Node::Statement(statement) = self.root else {
            return false;
        };
        let top = top_level_query(statement).and_then(|query| query.with_clause.as_deref());
        top.is_some_and(|top| std::ptr::eq(top, with))
    }

    fn resolve_with_entry_bodies(
        &mut self,
        with: &ast::WithClause,
        queries: &[&ast::AliasedQuery],
    ) -> Result<Vec<r::WithEntry>> {
        let order = if with.recursive {
            sort_recursive_entries(queries, with.span)?
        } else {
            queries.iter().map(|&entry| (entry, false)).collect()
        };
        let mut entries = Vec::with_capacity(queries.len());
        for (entry, self_recursive) in order {
            if let Some(modifiers) = &entry.modifiers {
                reject!(
                    modifiers.recursion_depth.span,
                    "Recursion depth modifier is not supported"
                );
            }
            let unique_alias = self.with_clauses.unique_alias(&entry.name.name);
            let (scan, namelist) = if self_recursive {
                let inner = entry.query.with_clause.as_deref();
                let outer_count = self.with_clauses.subqueries.len();
                let inner_entries = self.resolve_with_clause(inner)?;
                let (scan, namelist) = self.resolve_recursive_query(
                    SubqueryName::single(&entry.name.name),
                    &entry.query,
                    unique_alias.clone(),
                )?;
                self.with_clauses.subqueries.truncate(outer_count);
                (wrap_in_with(scan, inner, inner_entries), namelist)
            } else {
                let (scan, scope) = self.resolve_query(&entry.query, &entry.name.name)?;
                (scan, scope.columns)
            };
            let column_list = scan.column_list().to_vec();
            self.recorded_column_access
                .extend(column_list.iter().map(|c| c.id));
            self.with_clauses.subqueries.push(NamedSubquery {
                name: SubqueryName::single(&entry.name.name),
                unique_alias: unique_alias.clone(),
                column_list,
                namelist,
                state: SubqueryState::Resolved,
            });
            if self.privacy_policy.read_by(&scan) {
                self.privacy_policy.with_entries.push(unique_alias.clone());
            }
            entries.push(r::WithEntry {
                name: unique_alias,
                subquery: scan,
            });
        }
        Ok(entries)
    }

    pub(super) fn find_named_subquery(&self, names: &[impl AsRef<str>]) -> Option<usize> {
        self.with_clauses
            .subqueries
            .iter()
            .rposition(|entry| ascii::same_names(&entry.name.path, names))
    }

    pub(super) fn resolve_recursive_view_query(
        &mut self,
        name: SubqueryName,
        query: &ast::Query,
    ) -> Result<(r::Scan, SharedNames)> {
        let unique_alias = self.with_clauses.unique_alias("$view");
        self.resolve_recursive_query(name, query, unique_alias)
    }

    pub(super) fn starts_from_named_subquery(&self, names: &[impl AsRef<str>]) -> bool {
        names.len() > 1 && self.find_named_subquery(&names[..1]).is_some()
    }

    pub(super) fn with_ref_scan(
        &mut self,
        index: usize,
        range_var: Arc<str>,
        span: crate::Span,
    ) -> Result<(r::Scan, Scope)> {
        let subquery = &self.with_clauses.subqueries[index];
        if subquery.state == SubqueryState::NonRecursiveTerm {
            reject!(
                span,
                "Recursive reference is not allowed in non-recursive UNION term"
            );
        }
        let mut names = HashMap::default();
        for named in subquery.namelist.iter() {
            names.get_or_insert_with(named.column.id, || &named.name);
        }
        let first_id = self.next_column_id;
        self.next_column_id += subquery.column_list.len();
        let columns: Vec<r::ResolvedColumn> = (first_id..)
            .zip(&subquery.column_list)
            .map(|(id, old)| {
                r::ResolvedColumn::new_with_collation(
                    id,
                    subquery.unique_alias.as_str(),
                    (*names.get(&old.id).unwrap_or(&&old.name)).clone(),
                    old.ty.clone(),
                    old.collation.clone(),
                )
            })
            .collect();
        self.recorded_column_access
            .extend(columns.iter().map(|c| c.id));
        let column_ids = subquery.column_list.iter().map(|old| old.id);
        let renewed: HashMap<usize, &r::ResolvedColumn> = column_ids.zip(&columns).collect();
        let namelist = shared_names(subquery.namelist.iter().map(|named| {
            let column = renewed.get(&named.column.id).copied();
            named.with_column(column.unwrap_or(&named.column).clone())
        }));

        let scan = if subquery.state == SubqueryState::RecursiveTerm {
            let first_column_id = columns
                .first()
                .expect("a recursive query has at least one output column")
                .id;
            self.with_clauses.recursive_refs.push(RecursiveRefInfo {
                first_column_id,
                span,
                subquery: index,
            });
            r::Scan::RecursiveRef(r::RecursiveRefScan {
                hint_list: Vec::new(),
                column_list: columns,
                node_source: None,
            })
        } else {
            r::Scan::WithRef(r::WithRefScan {
                hint_list: Vec::new(),
                with_query_name: subquery.unique_alias.clone(),
                column_list: columns,
                node_source: None,
            })
        };
        Ok((scan, self.operand_scope(Some(range_var), namelist.into())))
    }
}

pub(super) fn reject_pipe_with_group_rows(with: &ast::WithClause) -> Result<()> {
    for entry in &with.entries {
        if let ast::WithClauseEntry::GroupRows(group_rows) = entry {
            reject!(
                group_rows.span,
                "GROUP ROWS not supported in Pipe WITH operator"
            );
        }
    }
    Ok(())
}

/// The entries with each after those it reads, and whether each reads itself.
fn sort_recursive_entries<'a>(
    entries: &[&'a ast::AliasedQuery],
    span: crate::Span,
) -> Result<Vec<(&'a ast::AliasedQuery, bool)>> {
    let references: Vec<Vec<usize>> = entries
        .iter()
        .map(|entry| entry_references(&entry.query, entries))
        .collect();
    let mut state = vec![0_u8; entries.len()];
    let mut chain: Vec<usize> = Vec::new();
    let mut sorted = Vec::with_capacity(entries.len());

    #[derive(Clone, Copy)]
    enum Task {
        Start(usize),
        Finish(usize),
    }

    let mut stack = Vec::with_capacity(entries.len());
    stack.extend((0..entries.len()).map(Task::Start));
    while let Some(task) = stack.pop() {
        match task {
            Task::Start(index) => {
                if state[index] == 2 {
                    continue;
                }
                if state[index] == 1 {
                    let mut names: Vec<&str> =
                        chain.iter().map(|&at| entries[at].name.as_str()).collect();
                    names.push(entries[index].name.as_str());
                    reject!(
                        span,
                        "Unsupported WITH entry dependency cycle: {}",
                        names.join(" => ")
                    );
                }
                state[index] = 1;
                chain.push(index);
                stack.push(Task::Finish(index));
                let others = references[index].iter().filter(|&&read| read != index);
                stack.extend(others.map(|&read| Task::Start(read)));
            }
            Task::Finish(index) => {
                debug_assert_eq!(chain.last(), Some(&index));
                chain.pop();
                state[index] = 2;
                sorted.push((entries[index], references[index].contains(&index)));
            }
        }
    }
    Ok(sorted)
}

/// The positions of the `entries` that `query` reads.
fn entry_references(query: &ast::Query, entries: &[&ast::AliasedQuery]) -> Vec<usize> {
    let tables = tables_read(query);
    let is_read = |index: &usize| {
        let entry = [&entries[*index].name];
        (tables.iter()).any(|table| ascii::same_names(entry, &table.names))
    };
    (0..entries.len()).filter(is_read).collect()
}

/// Whether `query` reads the table `name`.
pub(super) fn reads_table(query: &ast::Query, name: &ast::PathExpression) -> bool {
    (tables_read(query).iter()).any(|table| ascii::same_names(&name.names, &table.names))
}

/// The tables that `query` names, but for its own `WITH` entries and the arguments of table
/// functions.
fn tables_read(query: &ast::Query) -> Vec<&ast::PathExpression> {
    let mut tables = Node::Query(query).catalog_table_paths();
    tables.retain(|table| !table.is_argument);
    tables.iter().map(|table| table.path).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::no_columns;
    use crate::parse;
    use crate::{AnalyzeOptions, SimpleCatalog};

    #[test]
    fn failed_queries_restore_the_named_subquery_scope() {
        for sql in [
            "WITH q AS (SELECT 1 AS n), broken AS (SELECT missing) SELECT * FROM q",
            "WITH RECURSIVE q AS (WITH helper AS (SELECT 1) SELECT missing AS n UNION ALL SELECT \
             n FROM q) SELECT * FROM q",
        ] {
            let statement = parse(sql).unwrap();
            let ast::StatementKind::Query(statement) = statement.kind else {
                panic!("the test input is a query")
            };
            let catalog = SimpleCatalog::new();
            let options = AnalyzeOptions::default();
            let mut analyzer = Analyzer::new(
                &catalog,
                sql,
                ast::visit::Node::Query(&statement.query),
                &options,
            );
            analyzer.with_clauses.subqueries.push(NamedSubquery {
                name: SubqueryName::single("q"),
                unique_alias: "outer".to_string(),
                column_list: Vec::new(),
                namelist: no_columns(),
                state: SubqueryState::Resolved,
            });

            let Err(error) = analyzer.resolve_query(&statement.query, "$query") else {
                panic!("the malformed query resolved: {sql}")
            };

            assert_eq!(error.message(), "Unrecognized name: missing", "{sql}");
            assert_eq!(analyzer.with_clauses.subqueries.len(), 1, "{sql}");
            assert_eq!(analyzer.find_named_subquery(&["q"]), Some(0), "{sql}");
        }
    }
}
