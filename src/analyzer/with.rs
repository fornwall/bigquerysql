use crate::analyzer::{Analyzer, NamedColumn, Scope, join::operand_scope, wrap_in_with};
use crate::ascii;
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::error::{AnalysisKind, Error, Result};
use crate::resolved as r;
use std::collections::{HashMap, HashSet};

#[derive(Clone)]
pub(super) struct SubqueryName {
    pub(super) written: String,
    key: SubqueryKey,
}

#[derive(Clone)]
enum SubqueryKey {
    Single(String),
    Path(Vec<String>),
}

impl SubqueryName {
    pub(super) fn single(alias: &str) -> Self {
        SubqueryName {
            written: alias.to_string(),
            key: SubqueryKey::Single(alias.to_ascii_lowercase()),
        }
    }

    pub(super) fn path(components: &[String], written: String) -> Self {
        let key = match components {
            [single] => SubqueryKey::Single(single.to_ascii_lowercase()),
            _ => SubqueryKey::Path(components.iter().map(|c| c.to_ascii_lowercase()).collect()),
        };
        SubqueryName { written, key }
    }
}

#[derive(Clone)]
pub(super) struct NamedSubquery {
    pub(super) name: SubqueryName,
    pub(super) unique_alias: String,
    pub(super) column_list: Vec<r::ResolvedColumn>,
    pub(super) namelist: Vec<NamedColumn>,
    pub(super) recursive: bool,
    pub(super) unavailable: bool,
}

impl NamedSubquery {
    pub(super) fn unavailable(name: SubqueryName, unique_alias: String) -> Self {
        NamedSubquery {
            name,
            unique_alias,
            column_list: Vec::new(),
            namelist: Vec::new(),
            recursive: false,
            unavailable: true,
        }
    }
}

/// The WITH entries in scope and what resolving them recorded.
#[derive(Default)]
pub(super) struct WithClauses {
    pub(super) subqueries: NamedSubqueries,
    /// Every recursive reference resolved so far, in resolution order.
    pub(super) recursive_refs: Vec<RecursiveRefInfo>,
    unique_aliases: UniqueWithAliases,
}

#[derive(Default)]
pub(super) struct NamedSubqueries {
    entries: Vec<NamedSubquery>,
    single_indices: HashMap<String, usize>,
    path_indices: HashMap<Vec<String>, usize>,
    shadowed_indices: Vec<Option<usize>>,
}

fn unshadow<K: std::hash::Hash + Eq>(
    indices: &mut HashMap<K, usize>,
    key: &K,
    index: usize,
    shadowed: Option<usize>,
) {
    if let Some(shadowed) = shadowed {
        let active = indices
            .get_mut(key)
            .expect("every named subquery is present in the lookup index");
        debug_assert_eq!(*active, index);
        *active = shadowed;
    } else {
        debug_assert_eq!(indices.get(key), Some(&index));
        indices.remove(key);
    }
}

impl NamedSubqueries {
    pub(super) fn push(&mut self, entry: NamedSubquery) {
        let index = self.entries.len();
        let shadowed = match &entry.name.key {
            SubqueryKey::Single(key) => self.single_indices.insert(key.clone(), index),
            SubqueryKey::Path(key) => self.path_indices.insert(key.clone(), index),
        };
        self.entries.push(entry);
        self.shadowed_indices.push(shadowed);
    }

    pub(super) fn pop(&mut self) -> Option<NamedSubquery> {
        let index = self.entries.len().checked_sub(1)?;
        let entry = self.entries.pop().expect("the length was non-zero");
        let shadowed = self
            .shadowed_indices
            .pop()
            .expect("every named subquery records the definition it shadowed");
        match &entry.name.key {
            SubqueryKey::Single(key) => unshadow(&mut self.single_indices, key, index, shadowed),
            SubqueryKey::Path(key) => unshadow(&mut self.path_indices, key, index, shadowed),
        }
        Some(entry)
    }

    fn pop_count(&mut self, count: usize) {
        assert!(count <= self.entries.len());
        for _ in 0..count {
            self.pop();
        }
    }

    fn find(&self, names: &[&str]) -> Option<usize> {
        match names {
            [] => None,
            [single] => self
                .single_indices
                .get(ascii::lower(single).as_str())
                .copied(),
            _ if self.path_indices.is_empty() => None,
            _ => {
                let key: Vec<String> = names.iter().map(|name| name.to_ascii_lowercase()).collect();
                self.path_indices.get(&key).copied()
            }
        }
    }

    pub(super) fn last_mut(&mut self) -> Option<&mut NamedSubquery> {
        self.entries.last_mut()
    }
}

#[derive(Default)]
struct UniqueWithAliases(HashSet<String>);

impl UniqueWithAliases {
    fn claim(&mut self, alias: &str) -> String {
        let mut candidate = alias.to_string();
        while !self.0.insert(candidate.to_ascii_lowercase()) {
            candidate = format!("{candidate}_{}", self.0.len());
        }
        candidate
    }
}

#[derive(Debug, Clone)]
pub(super) struct RecursiveRefInfo {
    pub(super) first_column_id: usize,
    pub(super) span: crate::Span,
    pub(super) recursive_query_name: String,
    pub(super) written_name: String,
}

impl Analyzer<'_> {
    pub(super) fn resolve_with_clause(
        &mut self,
        with: Option<&ast::WithClause>,
        outermost: bool,
    ) -> Result<Vec<r::WithEntry>> {
        let Some(with) = with else {
            return Ok(Vec::new());
        };
        let queries = with_clause_queries(with, outermost)?;
        let correlation = self.correlation.take();
        let entries = self.resolve_with_entry_bodies(with, &queries);
        self.correlation = correlation;
        entries
    }

    fn resolve_with_entry_bodies(
        &mut self,
        with: &ast::WithClause,
        queries: &[&ast::AliasedQuery],
    ) -> Result<Vec<r::WithEntry>> {
        let order = if with.recursive {
            sort_recursive_entries(queries, with.span)?
        } else {
            (0..queries.len())
                .map(|index| SortedEntry {
                    index,
                    self_recursive: false,
                })
                .collect()
        };
        let mut entries = Vec::with_capacity(queries.len());
        for sorted in order {
            let entry = queries[sorted.index];
            if let Some(modifiers) = &entry.modifiers {
                return Err(Error::analysis_of(
                    AnalysisKind::FeatureNotEnabled,
                    Some(modifiers.recursion_depth.span),
                    "Recursion depth modifier is not supported",
                ));
            }
            let unique_alias = self.with_clauses.unique_aliases.claim(&entry.name.name);
            let (scan, namelist) = if sorted.self_recursive {
                let inner_entries =
                    self.resolve_with_clause(entry.query.with_clause.as_deref(), false)?;
                let (scan, namelist) = self.resolve_recursive_query(
                    &SubqueryName::single(&entry.name.name),
                    &entry.query,
                    unique_alias.clone(),
                )?;
                let scan = if inner_entries.is_empty() {
                    scan
                } else {
                    let recursive_entry = self
                        .with_clauses
                        .subqueries
                        .pop()
                        .expect("recursive resolution leaves its entry registered");
                    self.pop_named_subqueries(inner_entries.len());
                    self.with_clauses.subqueries.push(recursive_entry);
                    let recursive = entry
                        .query
                        .with_clause
                        .as_ref()
                        .is_some_and(|with| with.recursive);
                    wrap_in_with(scan, inner_entries, recursive)
                };
                (scan, namelist)
            } else {
                self.resolve_query(&entry.query, &entry.name.name)?
            };
            let column_list = scan.column_list().to_vec();
            self.recorded_column_access
                .extend(column_list.iter().map(|c| c.id));
            if sorted.self_recursive {
                let active = self
                    .with_clauses
                    .subqueries
                    .last_mut()
                    .expect("recursive resolution leaves its entry registered");
                debug_assert!(active.name.written.eq_ignore_ascii_case(&entry.name.name));
                active.column_list.clone_from(&column_list);
                active.namelist.clone_from(&namelist);
                active.recursive = false;
                active.unavailable = false;
            } else {
                self.with_clauses.subqueries.push(NamedSubquery {
                    name: SubqueryName::single(&entry.name.name),
                    unique_alias: unique_alias.clone(),
                    column_list,
                    namelist,
                    recursive: false,
                    unavailable: false,
                });
            }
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

    pub(super) fn pop_named_subqueries(&mut self, count: usize) {
        self.with_clauses.subqueries.pop_count(count);
    }

    pub(super) fn named_subquery_count(&self) -> usize {
        self.with_clauses.subqueries.entries.len()
    }

    pub(super) fn find_named_subquery(&self, names: &[&str]) -> Option<usize> {
        self.with_clauses.subqueries.find(names)
    }

    pub(super) fn resolve_recursive_view_query(
        &mut self,
        name: &SubqueryName,
        query: &ast::Query,
    ) -> Result<(r::Scan, Vec<NamedColumn>)> {
        let unique_alias = self.with_clauses.unique_aliases.claim("$view");
        let registered = self.named_subquery_count();
        let resolved = self.resolve_recursive_query(name, query, unique_alias);
        self.pop_named_subqueries(self.named_subquery_count() - registered);
        resolved
    }

    pub(super) fn starts_from_named_subquery(&self, names: &[&str]) -> bool {
        names.len() > 1 && self.find_named_subquery(&names[..1]).is_some()
    }

    pub(super) fn with_ref_scan(
        &mut self,
        index: usize,
        range_var: String,
        span: crate::Span,
    ) -> Result<(r::Scan, Scope)> {
        let ids = &mut self.column_ids;
        let subquery = &self.with_clauses.subqueries.entries[index];
        if subquery.unavailable {
            return Err(Error::invalid_clause(
                Some(span),
                "Recursive reference is not allowed in non-recursive UNION term",
            ));
        }
        let mut positions: HashMap<usize, (Option<usize>, Option<usize>)> =
            HashMap::with_capacity(subquery.column_list.len());
        for (index, old) in subquery.column_list.iter().enumerate() {
            positions.entry(old.id).or_default().1 = Some(index);
        }
        for (index, named) in subquery.namelist.iter().enumerate() {
            positions
                .entry(named.column.id)
                .or_default()
                .0
                .get_or_insert(index);
        }
        let columns: Vec<r::ResolvedColumn> = subquery
            .column_list
            .iter()
            .map(|old| {
                let name = positions
                    .get(&old.id)
                    .and_then(|(first, _)| *first)
                    .map_or_else(
                        || old.name.clone(),
                        |first| subquery.namelist[first].name.clone(),
                    );
                ids.new_column_with_collation(
                    subquery.unique_alias.as_str(),
                    name,
                    old.ty.clone(),
                    old.collation.clone(),
                )
            })
            .collect();
        self.recorded_column_access
            .extend(columns.iter().map(|c| c.id));

        let namelist: Vec<NamedColumn> = subquery
            .namelist
            .iter()
            .map(|nc| {
                nc.with_column(
                    positions
                        .get(&nc.column.id)
                        .and_then(|(_, last)| *last)
                        .map_or_else(|| nc.column.clone(), |last| columns[last].clone()),
                )
            })
            .collect();

        let scan = if subquery.recursive {
            let first_column_id = columns
                .first()
                .expect("a recursive query has at least one output column")
                .id;
            self.with_clauses.recursive_refs.push(RecursiveRefInfo {
                first_column_id,
                span,
                recursive_query_name: subquery.unique_alias.clone(),
                written_name: subquery.name.written.clone(),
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
        Ok((scan, operand_scope(range_var, namelist, Vec::new())))
    }
}

#[derive(Debug, Clone, Copy)]
struct SortedEntry {
    index: usize,
    self_recursive: bool,
}

fn with_clause_queries(with: &ast::WithClause, outermost: bool) -> Result<Vec<&ast::AliasedQuery>> {
    let mut aliases = HashSet::with_capacity(with.entries.len());
    let mut queries = Vec::with_capacity(with.entries.len());
    let mut group_rows = None;
    for (index, entry) in with.entries.iter().enumerate() {
        match entry {
            ast::WithClauseEntry::Query(query) => {
                if !aliases.insert(ascii::CaseInsensitiveName(&query.name.name)) {
                    return Err(Error::duplicate_name(
                        Some(query.name.span),
                        format!("Duplicate alias {} for WITH subquery", query.name.name),
                    ));
                }
                queries.push(query);
            }
            ast::WithClauseEntry::GroupRows(entry) => {
                let rejection = if outermost {
                    "GROUP ROWS are not allowed in the outer-most query"
                } else if group_rows.is_some() {
                    "Cannot have more than one GROUP ROWS alias in a with clause"
                } else if index != 0 {
                    "GROUP ROWS must be the first entry in a WITH clause"
                } else {
                    group_rows = Some(entry.span);
                    continue;
                };
                return Err(Error::invalid_clause(Some(entry.span), rejection));
            }
        }
    }
    if let Some(at) = group_rows {
        return Err(Error::feature_not_enabled(
            Some(at),
            "GROUP ROWS is not supported",
        ));
    }
    Ok(queries)
}

pub(super) fn reject_pipe_with_group_rows(with: &ast::WithClause) -> Result<()> {
    for entry in &with.entries {
        if let ast::WithClauseEntry::GroupRows(group_rows) = entry {
            return Err(Error::invalid_clause(
                Some(group_rows.span),
                "GROUP ROWS not supported in Pipe WITH operator",
            ));
        }
    }
    Ok(())
}

fn sort_recursive_entries(
    entries: &[&ast::AliasedQuery],
    span: crate::Span,
) -> Result<Vec<SortedEntry>> {
    let references: Vec<Vec<usize>> = entries
        .iter()
        .map(|entry| entry_references(&entry.query, entries))
        .collect();
    let mut state = vec![0_u8; entries.len()];
    let mut chain: Vec<usize> = Vec::new();
    let mut self_recursive = vec![false; entries.len()];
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
                    let mut names: Vec<&str> = chain
                        .iter()
                        .map(|&at| entries[at].name.name.as_str())
                        .collect();
                    names.push(entries[index].name.name.as_str());
                    return Err(Error::invalid_clause(
                        Some(span),
                        format!(
                            "Unsupported WITH entry dependency cycle: {}",
                            names.join(" => ")
                        ),
                    ));
                }
                state[index] = 1;
                chain.push(index);
                stack.push(Task::Finish(index));
                for &dependency in &references[index] {
                    if dependency == index {
                        self_recursive[index] = true;
                    } else {
                        stack.push(Task::Start(dependency));
                    }
                }
            }
            Task::Finish(index) => {
                debug_assert_eq!(chain.last(), Some(&index));
                chain.pop();
                state[index] = 2;
                sorted.push(SortedEntry {
                    index,
                    self_recursive: self_recursive[index],
                });
            }
        }
    }
    Ok(sorted)
}

fn each_table_path_with_shadowing<'a>(
    query: &'a ast::Query,
    mut visit: impl FnMut(&'a ast::TablePathExpression, &[&'a str]) -> bool,
) -> bool {
    enum Event<'a> {
        Visit(Node<'a>),
        Add(&'a str),
        LeaveScope(usize),
    }

    let mut shadowed: Vec<&str> = Vec::new();
    let mut stack = vec![Event::Visit(query.as_node())];
    let mut children = Vec::new();
    while let Some(event) = stack.pop() {
        match event {
            Event::Add(name) => shadowed.push(name),
            Event::LeaveScope(count) => shadowed.truncate(count),
            Event::Visit(Node::Query(query)) => {
                stack.push(Event::LeaveScope(shadowed.len()));
                for pipe in query.pipe_operators.iter().rev() {
                    stack.push(Event::Visit(pipe.as_node()));
                }
                if let Some(limit) = &query.limit_offset {
                    stack.push(Event::Visit(limit.as_node()));
                }
                if let Some(order) = &query.order_by {
                    stack.push(Event::Visit(order.as_node()));
                }
                stack.push(Event::Visit(query.body.as_node()));

                if let Some(with) = &query.with_clause {
                    stack.push(Event::Visit(with.as_node()));
                }
            }
            Event::Visit(Node::WithClause(with)) => {
                if with.recursive {
                    for entry in with.aliased_queries().rev() {
                        stack.push(Event::Visit(entry.query.as_node()));
                    }
                    stack.extend(
                        with.aliased_queries()
                            .rev()
                            .map(|entry| Event::Add(entry.name.name.as_str())),
                    );
                } else {
                    for entry in with.aliased_queries().rev() {
                        stack.push(Event::Add(entry.name.name.as_str()));
                        stack.push(Event::Visit(entry.query.as_node()));
                    }
                }
            }
            Event::Visit(node) => {
                if matches!(node, Node::Subpipeline(_)) {
                    stack.push(Event::LeaveScope(shadowed.len()));
                }
                if let Node::TablePathExpression(table) = node
                    && visit(table, &shadowed)
                {
                    return true;
                }
                node.children(&mut children);
                stack.extend(children.drain(..).rev().map(Event::Visit));
            }
        }
    }
    false
}

fn entry_references(query: &ast::Query, entries: &[&ast::AliasedQuery]) -> Vec<usize> {
    let mut found = vec![false; entries.len()];
    each_table_path_with_shadowing(query, |table, shadowed| {
        if let ast::TablePathBase::Path(path) = &table.base
            && let [name] = path.names.as_slice()
            && !shadowed
                .iter()
                .any(|active| active.eq_ignore_ascii_case(&name.name))
            && let Some(index) = entries
                .iter()
                .position(|entry| entry.name.name.eq_ignore_ascii_case(&name.name))
        {
            found[index] = true;
        }
        false
    });
    found
        .into_iter()
        .enumerate()
        .filter_map(|(index, found)| found.then_some(index))
        .collect()
}

pub(super) fn references_table_path(query: &ast::Query, target: &[String]) -> bool {
    let shadowable = match target {
        [single] => Some(single.as_str()),
        _ => None,
    };
    each_table_path_with_shadowing(query, |table, shadowed| {
        let ast::TablePathBase::Path(path) = &table.base else {
            return false;
        };
        ascii::same_names(target, super::name_parts(path))
            && !shadowable.is_some_and(|single| {
                shadowed
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(single))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse;
    use crate::{AnalyzeOptions, SimpleCatalog};

    #[test]
    fn table_path_visitation_restores_query_and_subpipeline_aliases() {
        let sql = "WITH outer_cte AS (SELECT * FROM base) \
                   SELECT * FROM (SELECT 1 |> WITH inner_cte AS (SELECT * FROM outer_cte) \
                   |> CROSS JOIN inner_cte) AS q CROSS JOIN outer_cte \
                   |> WITH final_cte AS (SELECT * FROM outer_cte) |> CROSS JOIN final_cte \
                   |> TEE (|> WITH branch_cte AS (SELECT * FROM outer_cte) \
                           |> CROSS JOIN branch_cte), (|> CROSS JOIN branch_cte) \
                   |> CROSS JOIN branch_cte";
        let statement = parse(sql).unwrap();
        let ast::StatementKind::Query(statement) = statement.kind else {
            panic!("the test input is a query")
        };
        let mut paths = Vec::new();
        each_table_path_with_shadowing(&statement.query, |table, shadowed| {
            if let ast::TablePathBase::Path(path) = &table.base {
                paths.push((path.to_sql(), shadowed.to_vec()));
            }
            false
        });
        assert_eq!(
            paths,
            [
                ("base".to_string(), vec![]),
                ("outer_cte".to_string(), vec!["outer_cte"]),
                ("inner_cte".to_string(), vec!["outer_cte", "inner_cte"]),
                ("outer_cte".to_string(), vec!["outer_cte"]),
                ("outer_cte".to_string(), vec!["outer_cte"]),
                ("final_cte".to_string(), vec!["outer_cte", "final_cte"]),
                ("outer_cte".to_string(), vec!["outer_cte", "final_cte"]),
                (
                    "branch_cte".to_string(),
                    vec!["outer_cte", "final_cte", "branch_cte"]
                ),
                ("branch_cte".to_string(), vec!["outer_cte", "final_cte"]),
                ("branch_cte".to_string(), vec!["outer_cte", "final_cte"]),
            ]
        );
    }

    #[test]
    fn an_alias_holding_a_nul_byte_is_no_dotted_path() {
        let mut subqueries = NamedSubqueries::default();
        subqueries.push(NamedSubquery::unavailable(
            SubqueryName::single("a\0b"),
            "u1".to_string(),
        ));
        assert_eq!(subqueries.find(&["a\0b"]), Some(0));
        assert_eq!(subqueries.find(&["a", "b"]), None);

        subqueries.push(NamedSubquery::unavailable(
            SubqueryName::path(&["a".to_string(), "b".to_string()], "a.b".to_string()),
            "u2".to_string(),
        ));
        assert_eq!(subqueries.find(&["a", "b"]), Some(1));
        assert_eq!(subqueries.find(&["a\0b"]), Some(0));

        subqueries.pop();
        assert_eq!(subqueries.find(&["a", "b"]), None);
        assert_eq!(subqueries.find(&["a\0b"]), Some(0));
    }

    #[test]
    fn failed_queries_restore_the_named_subquery_scope() {
        for sql in [
            "WITH q AS (SELECT 1 AS n), broken AS (SELECT missing) SELECT * FROM q",
            "WITH RECURSIVE q AS (WITH helper AS (SELECT 1) SELECT missing AS n UNION ALL SELECT n FROM q) SELECT * FROM q",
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
            analyzer
                .with_clauses
                .subqueries
                .push(NamedSubquery::unavailable(
                    SubqueryName::single("q"),
                    "outer".to_string(),
                ));

            let Err(error) = analyzer.resolve_query(&statement.query, "$query") else {
                panic!("the malformed query resolved: {sql}")
            };

            assert_eq!(error.message(), "Unrecognized name: missing", "{sql}");
            assert_eq!(analyzer.named_subquery_count(), 1, "{sql}");
            assert_eq!(analyzer.find_named_subquery(&["q"]), Some(0), "{sql}");
        }
    }
}
