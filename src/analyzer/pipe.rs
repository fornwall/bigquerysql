use super::scope::{
    Lookup, NameList, NamedColumn, RangeVariable, Scope, is_internal_alias, no_columns,
    shared_names,
};
use super::{
    AnalyticContext, Analyzer, ExprContext, SelectForm, join, null_order_mode, order_by_item,
    wrap_in_filter, wrap_in_order_by, wrap_in_project, wrap_in_with,
};
use crate::analysis::DeprecationKind;
use crate::ascii::CaseInsensitiveName;
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::lexer::keyword::to_identifier_literal;
use crate::resolved as r;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

const PIPE_WHERE_CLAUSE: &str = "pipe WHERE clause";
const PIPE_ORDER_BY_CLAUSE: &str = "pipe ORDER BY clause";
const PIPE_SET_CLAUSE: &str = "pipe SET clause";
const PIPE_SET_PRODUCER: &str = "$pipe_set";
const PIPE_DISTINCT_PRODUCER: &str = "$pipe_distinct";
const PIPE_SELECT_ALIAS: &str = "$pipe_select";
const PIPE_EXTEND_ALIAS: &str = "$pipe_extend";
const PIPE_WINDOW_ALIAS: &str = "$pipe_window";
const PIPE_AGGREGATE_ALIAS: &str = "$aggregate";

pub(super) fn input_scope(namelist: Vec<NamedColumn>) -> Scope {
    Scope {
        columns: Rc::new(NameList::new(namelist)),
        ..Scope::empty()
    }
}

impl Analyzer<'_> {
    pub(super) fn resolve_pipe_operators(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        operators: &[ast::PipeOperator],
    ) -> Result<(r::Scan, Scope)> {
        let named_start = self.named_subquery_count();
        let mut pending_with = Vec::new();
        let resolved = 'operators: {
            let (mut scan, mut scope) = (scan, scope);
            for operator in operators {
                let input = scope.correlated_by(self.correlation.clone());
                match self.resolve_pipe_operator(scan, input, operator, &mut pending_with) {
                    Ok(next) => (scan, scope) = next,
                    Err(error) => break 'operators Err(error),
                }
            }
            Ok((scan, scope))
        };
        self.pop_named_subqueries(self.named_subquery_count() - named_start);
        let (mut scan, scope) = resolved?;
        for (entries, recursive) in pending_with.into_iter().rev() {
            scan = wrap_in_with(scan, entries, recursive);
        }
        Ok((scan, scope))
    }

    fn resolve_pipe_operator(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        operator: &ast::PipeOperator,
        pending_with: &mut Vec<(Vec<r::WithEntry>, bool)>,
    ) -> Result<(r::Scan, Scope)> {
        let at = operator.span;
        let not_enabled = |message: &'static str| -> Result<(r::Scan, Scope)> {
            Err(Error::feature_not_enabled(Some(at), message))
        };
        match &operator.kind {
            ast::PipeOperatorKind::Where(clause) => self.resolve_pipe_where(scan, scope, clause),
            ast::PipeOperatorKind::LimitOffset(limit_offset) => {
                let scan = self.resolve_limit_offset_scan(scan, limit_offset, &scope)?;
                Ok((scan, scope))
            }
            ast::PipeOperatorKind::OrderBy(order_by) => {
                self.resolve_pipe_order_by(scan, scope, order_by)
            }
            ast::PipeOperatorKind::As(alias) => Ok((scan, self.pipe_as(scope, alias))),
            ast::PipeOperatorKind::Drop(list) => Ok((scan, pipe_drop(scope, list, at)?)),
            ast::PipeOperatorKind::Rename(items) => Ok((scan, pipe_rename(scope, items)?)),
            ast::PipeOperatorKind::Set(items) => self.resolve_pipe_set(scan, scope, items),
            ast::PipeOperatorKind::Distinct => self.resolve_pipe_distinct(scan, scope, at),
            ast::PipeOperatorKind::Tablesample(sample) => {
                self.resolve_tablesample(sample, scan, scope)
            }
            ast::PipeOperatorKind::Pivot(pivot) => self.resolve_pivot(scan, scope, pivot),
            ast::PipeOperatorKind::Unpivot(unpivot) => self.resolve_unpivot(scan, scope, unpivot),
            ast::PipeOperatorKind::MatchRecognize(clause) => {
                self.resolve_match_recognize(scan, scope, clause)
            }
            ast::PipeOperatorKind::Select(select) => self.resolve_pipe_select(scan, scope, select),
            ast::PipeOperatorKind::Extend(select) => self.resolve_pipe_extend(scan, scope, select),
            ast::PipeOperatorKind::Assert(_) => not_enabled("Pipe ASSERT not supported"),
            ast::PipeOperatorKind::Describe => not_enabled("Pipe DESCRIBE not supported"),
            ast::PipeOperatorKind::StaticDescribe => {
                not_enabled("Pipe STATIC_DESCRIBE not supported")
            }
            ast::PipeOperatorKind::Log { .. } => not_enabled("Pipe LOG not supported"),
            ast::PipeOperatorKind::If { .. } => not_enabled("Pipe IF not supported"),
            ast::PipeOperatorKind::Fork { .. } => not_enabled("Pipe FORK not supported"),
            ast::PipeOperatorKind::Tee { .. } => not_enabled("Pipe TEE not supported"),
            ast::PipeOperatorKind::Finish(_) => not_enabled("Pipe FINISH not supported"),
            ast::PipeOperatorKind::ExportData(_) => not_enabled("Pipe EXPORT DATA not supported"),
            ast::PipeOperatorKind::CreateTable(_) => not_enabled("Pipe CREATE TABLE not supported"),
            ast::PipeOperatorKind::Insert(_) => not_enabled("Pipe INSERT not supported"),
            ast::PipeOperatorKind::RecursiveUnion { .. } => {
                not_enabled("Pipe RECURSIVE UNION is not supported")
            }
            ast::PipeOperatorKind::Aggregate {
                with_modifier,
                select,
            } => {
                reject_pipe_aggregate_with_modifier(with_modifier.as_ref())?;
                self.resolve_pipe_aggregate(scan, scope, select)
            }
            ast::PipeOperatorKind::Window(select) => {
                self.resolve_pipe_window(scan, scope, select, at)
            }
            ast::PipeOperatorKind::Join(join) => self.add_join(join, scan, scope),
            ast::PipeOperatorKind::Call(tvf) => {
                let alias = tvf.alias.as_ref().map(|alias| alias.name.name.clone());
                let (scan, names) = self.resolve_pipe_call(tvf, scan, &scope)?;
                let scope = join::aliased_operand_scope(alias, names)
                    .correlated_by(self.correlation.clone());
                Ok((scan, scope))
            }
            ast::PipeOperatorKind::With(with) => {
                super::with::refuse_pipe_with_group_rows(with)?;
                let entries = self.resolve_with_clause(Some(with), true)?;
                pending_with.push((entries, with.recursive));
                Ok((scan, scope))
            }
            ast::PipeOperatorKind::SetOperation { metadata, inputs } => {
                self.resolve_pipe_set_operation(scan, scope, metadata, inputs, at)
            }
        }
    }

    fn begin_analytic_in_pipe_clause(&mut self, clause: &'static str) -> ExprContext {
        self.begin_analytic();
        self.disable_named_windows(clause);
        ExprContext {
            clause,
            analytic: AnalyticContext::Allowed,
            ..ExprContext::default()
        }
    }

    fn resolve_pipe_where(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        clause: &ast::WhereClause,
    ) -> Result<(r::Scan, Scope)> {
        let context = self.begin_analytic_in_pipe_clause(PIPE_WHERE_CLAUSE);
        let resolved = self.in_context(context, |analyzer| {
            analyzer.resolve_expr(&clause.expr, &scope)
        })?;
        let predicate = self.coerce_to_bool(resolved, "WHERE clause", clause.expr.span())?;
        let scan = self.finish_analytic(scan)?;
        Ok((wrap_in_filter(scan, predicate), scope))
    }

    fn resolve_pipe_order_by(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        order_by: &ast::OrderBy,
    ) -> Result<(r::Scan, Scope)> {
        let context = self.begin_analytic_in_pipe_clause(PIPE_ORDER_BY_CLAUSE);
        let names = Rc::clone(&scope.columns);
        let plan = self.in_context(context, |a| {
            a.resolve_order_by(order_by, &scope, &names, super::OrderByOrdinals::Allowed)
        })?;
        let column_list = scan.column_list().to_vec();
        let scan = self.finish_analytic(scan)?;
        Ok((wrap_in_order_by(scan, plan, column_list), scope))
    }

    fn pipe_as(&mut self, scope: Scope, alias: &ast::Alias) -> Scope {
        let columns = scope.columns.entries().to_vec();
        let pseudo_columns = scope.pseudo_columns.entries().to_vec();
        join::operand_scope(alias.name.name.clone(), columns, pseudo_columns)
            .correlated_by(self.correlation.clone())
    }

    fn resolve_pipe_set(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        items: &[ast::PipeSetItem],
    ) -> Result<(r::Scan, Scope)> {
        let context = self.begin_analytic_in_pipe_clause(PIPE_SET_CLAUSE);
        let mut names: Vec<&str> = Vec::with_capacity(items.len());
        let mut position_of: HashMap<CaseInsensitiveName<'_>, usize> =
            HashMap::with_capacity(items.len());
        let mut computed: Vec<r::ComputedColumn> = Vec::with_capacity(items.len());
        for item in items {
            let name = item.name.name.as_str();
            reject_internal_alias(name, item.name.span, "SET")?;
            let expr = self.in_context(context.clone(), |a| a.resolve_expr(&item.value, &scope))?;
            let column = self.new_column_for_expr(PIPE_SET_PRODUCER, name.to_string(), &expr);
            self.recorded_column_access.insert(column.id);
            reject_duplicate_pipe_column(
                position_of
                    .insert(CaseInsensitiveName(name), names.len())
                    .is_some(),
                name,
                item.name.span,
                "SET",
            )?;
            names.push(name);
            computed.push(r::ComputedColumn { column, expr });
        }
        for item in items {
            reject_ambiguous_pipe_column(&scope, item.name.name.as_str(), item.name.span, "SET")?;
        }
        for item in items {
            check_pipe_column_exists(
                &scope,
                item.name.name.as_str(),
                item.name.span,
                "SET",
                "update",
            )?;
        }
        let replaced: Vec<NamedColumn> = scope
            .columns
            .entries()
            .iter()
            .map(|entry| {
                let replacement = position_of.get(&CaseInsensitiveName(&entry.name)).copied();
                match replacement {
                    None => entry.clone(),
                    Some(index) => NamedColumn::explicit(
                        Arc::clone(&entry.name),
                        computed[index].column.clone(),
                    ),
                }
            })
            .collect();
        let scan = self.finish_analytic(scan)?;
        let scan = wrap_in_project(scan, computed);
        Ok((scan, without_shadowed_names(scope, &names, replaced)))
    }

    fn resolve_pipe_distinct(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        at: Span,
    ) -> Result<(r::Scan, Scope)> {
        let (scan, remapped) = self.distinct_aggregate(
            scan,
            scope.columns.entries(),
            PIPE_DISTINCT_PRODUCER,
            super::DistinctSite::PipeOperator(at),
        )?;
        let distinct_column_of: HashMap<usize, &r::ResolvedColumn> = scope
            .columns
            .iter()
            .zip(&remapped)
            .map(|(old, new)| (old.column.id, &new.column))
            .collect();
        let remap = |entries: &[NamedColumn]| {
            entries
                .iter()
                .filter_map(|entry| {
                    distinct_column_of
                        .get(&entry.column.id)
                        .map(|&column| entry.with_column(column.clone()))
                })
                .collect::<Vec<_>>()
        };
        let range_vars = scope
            .range_vars
            .iter()
            .map(|range| RangeVariable {
                columns: Rc::new(NameList::new(remap(&range.columns))),
                pseudo_columns: no_columns(),
                ..range.clone()
            })
            .collect();
        Ok((
            scan,
            Scope {
                columns: Rc::new(NameList::new(remapped)),
                range_vars: Rc::new(range_vars),
                pseudo_columns: no_columns(),
                ..scope
            },
        ))
    }

    fn resolve_pipe_select(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        select: &ast::Select,
    ) -> Result<(r::Scan, Scope)> {
        if let Some(with_modifier) = &select.with_modifier {
            return Err(Error::invalid_clause(
                Some(with_modifier.span),
                "Pipe SELECT does not support SELECT WITH",
            ));
        }
        if let Some(hint) = &select.hint {
            return Err(Error::invalid_clause(
                Some(hint.span),
                "Pipe SELECT does not support hints yet",
            ));
        }
        let (scan, namelist) = self.resolve_select_over(
            select,
            scan,
            &scope,
            SelectForm::pipe_select(),
            PIPE_SELECT_ALIAS,
            Vec::new(),
        )?;
        Ok((
            scan,
            input_scope(namelist).correlated_by(self.correlation.clone()),
        ))
    }

    fn resolve_pipe_extend(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        select: &ast::Select,
    ) -> Result<(r::Scan, Scope)> {
        self.resolve_pipe_beside_kept_columns(
            scan,
            scope,
            select,
            SelectForm::pipe_extend(),
            PIPE_EXTEND_ALIAS,
        )
    }

    fn resolve_pipe_window(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        select: &ast::Select,
        at: Span,
    ) -> Result<(r::Scan, Scope)> {
        self.add_deprecation_warning(
            at,
            DeprecationKind::PipeWindow,
            "The pipe WINDOW operator is deprecated; Use EXTEND instead",
        );
        self.resolve_pipe_beside_kept_columns(
            scan,
            scope,
            select,
            SelectForm::pipe_window(),
            PIPE_WINDOW_ALIAS,
        )
    }

    fn resolve_pipe_beside_kept_columns(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        select: &ast::Select,
        form: SelectForm,
        alias: &'static str,
    ) -> Result<(r::Scan, Scope)> {
        let kept = scope.columns.entries().to_vec();
        let (scan, namelist) = self.resolve_select_over(select, scan, &scope, form, alias, kept)?;
        Ok((
            scan,
            Scope {
                columns: Rc::new(NameList::new(namelist)),
                ..scope
            },
        ))
    }

    fn resolve_pipe_aggregate(
        &mut self,
        scan: r::Scan,
        scope: Scope,
        select: &ast::Select,
    ) -> Result<(r::Scan, Scope)> {
        reject_empty_pipe_aggregate(select)?;
        let (scan, namelist) = self.resolve_select_over(
            select,
            scan,
            &scope,
            SelectForm::pipe_aggregate(),
            PIPE_AGGREGATE_ALIAS,
            Vec::new(),
        )?;
        Ok((
            scan,
            input_scope(namelist).correlated_by(self.correlation.clone()),
        ))
    }
}

fn reject_pipe_aggregate_with_modifier(with_modifier: Option<&ast::WithModifier>) -> Result<()> {
    let Some(with_modifier) = with_modifier else {
        return Ok(());
    };
    Err(Error::feature_not_enabled(
        Some(with_modifier.span),
        format!(
            "AGGREGATE WITH {} is not supported",
            with_modifier.kind.name.to_ascii_uppercase(),
        ),
    ))
}

fn pipe_drop(scope: Scope, list: &ast::PipeDropList, at: Span) -> Result<Scope> {
    let mut names: Vec<&str> = Vec::with_capacity(list.items.len());
    let mut dropped: HashSet<CaseInsensitiveName<'_>> = HashSet::with_capacity(list.items.len());
    for item in &list.items {
        let identifier = pipe_drop_identifier(item)?;
        let name = identifier.name.as_str();
        reject_internal_alias(name, identifier.span, "DROP")?;
        reject_duplicate_pipe_column(
            !dropped.insert(CaseInsensitiveName(name)),
            name,
            identifier.span,
            "DROP",
        )?;
        names.push(name);
    }
    for (item, name) in list.items.iter().zip(&names) {
        check_pipe_column_exists(&scope, name, item.span(), "DROP", "drop")?;
    }
    let kept: Vec<NamedColumn> = scope
        .columns
        .entries()
        .iter()
        .filter(|entry| !dropped.contains(&CaseInsensitiveName(&entry.name)))
        .cloned()
        .collect();
    if kept.is_empty() {
        return Err(Error::invalid_clause(
            Some(at),
            "Pipe DROP dropped all columns in the input table",
        ));
    }
    Ok(without_shadowed_names(scope, &names, kept))
}

fn pipe_rename(scope: Scope, items: &[ast::PipeRenameItem]) -> Result<Scope> {
    let mut renames: HashMap<CaseInsensitiveName<'_>, &str> = HashMap::with_capacity(items.len());
    for item in items {
        let old = item.old_name.name.as_str();
        let new = item.new_name.name.as_str();
        reject_internal_alias(old, item.old_name.span, "RENAME")?;
        reject_internal_alias(new, item.new_name.span, "RENAME")?;
        reject_duplicate_pipe_column(
            renames.contains_key(&CaseInsensitiveName(old)),
            old,
            item.old_name.span,
            "RENAME",
        )?;
        renames.insert(CaseInsensitiveName(old), new);
    }
    for item in items {
        reject_ambiguous_pipe_column(
            &scope,
            item.old_name.name.as_str(),
            item.old_name.span,
            "RENAME",
        )?;
    }
    for item in items {
        check_pipe_rename_target(&scope, item.old_name.name.as_str(), item.old_name.span)?;
    }
    let mut renamed: Vec<NamedColumn> = scope.columns.entries().to_vec();
    for entry in &mut renamed {
        if let Some(new) = renames.get(&CaseInsensitiveName(&entry.name)) {
            entry.name = Arc::from(*new);
        }
    }
    Ok(Scope {
        columns: Rc::new(NameList::new(renamed)),
        ..scope
    })
}

fn reject_empty_pipe_aggregate(select: &ast::Select) -> Result<()> {
    if !select.select_list.is_empty() {
        return Ok(());
    }
    let grouping_items_are_empty = match &select.group_by {
        None => true,
        Some(ast::GroupBy {
            kind: ast::GroupByKind::Items(items),
            ..
        }) => items
            .iter()
            .all(|item| matches!(item.kind, ast::GroupingItemKind::Empty)),
        Some(_) => false,
    };
    if !grouping_items_are_empty {
        return Ok(());
    }
    Err(Error::invalid_clause(
        Some(select.span),
        "Pipe AGGREGATE cannot have both an empty aggregate list and an empty GROUP BY",
    ))
}

pub(super) fn pipe_aggregate_ordering(
    select: &ast::Select,
    scan: r::Scan,
    output: &[NamedColumn],
    column_widths: &[usize],
) -> Result<r::Scan> {
    let aggregate_count: usize = column_widths.iter().sum();
    let group_count = output
        .len()
        .checked_sub(aggregate_count)
        .ok_or_else(|| Error::unsupported("malformed pipe AGGREGATE output"))?;
    let mut items = Vec::new();
    if let Some(group_by) = &select.group_by
        && let ast::GroupByKind::Items(groups) = &group_by.kind
    {
        let mut output_index = 0;
        for group in groups {
            let ast::GroupingItemKind::Expr(expr) = &group.kind else {
                continue;
            };
            let column = output
                .get(output_index)
                .ok_or_else(|| Error::unsupported("malformed pipe AGGREGATE grouping output"))?
                .column
                .clone();
            if group_by.and_order_by || group.order.is_some() {
                items.push(pipe_order_by_item(
                    column,
                    group.order.as_ref(),
                    expr.span(),
                )?);
            }
            output_index += 1;
        }
    }
    let mut output_index = group_count;
    for (column, width) in select.select_list.iter().zip(column_widths) {
        if let ast::SelectColumn::Expr {
            expr,
            order: Some(order),
            ..
        } = column
        {
            let column = output
                .get(output_index)
                .ok_or_else(|| Error::unsupported("malformed pipe AGGREGATE list output"))?
                .column
                .clone();
            items.push(pipe_order_by_item(column, Some(order), expr.span())?);
        }
        output_index += width;
    }
    if items.is_empty() {
        return Ok(scan);
    }
    let column_list = output.iter().map(|named| named.column.clone()).collect();
    Ok(r::Scan::OrderBy(r::OrderByScan {
        hint_list: Vec::new(),
        input: r::ScanSpine::new(scan),
        items,
        column_list,
        is_ordered: true,
    }))
}

fn pipe_order_by_item(
    column: r::ResolvedColumn,
    order: Option<&ast::GroupingItemOrder>,
    at: Span,
) -> Result<r::OrderByItem> {
    super::types::reject_unorderable_order_by(&column.ty, at)?;
    Ok(order_by_item(
        r::KeyColumnRef::local(column),
        order.is_some_and(|order| matches!(order.direction, ast::OrderingDirection::Desc)),
        null_order_mode(order.and_then(|order| order.null_order.as_ref())),
    ))
}

fn pipe_drop_identifier(item: &ast::IdentifierOrUnpack) -> Result<&ast::Identifier> {
    match item {
        ast::IdentifierOrUnpack::Identifier(identifier) => Ok(identifier),
        ast::IdentifierOrUnpack::Unpack(unpack) => {
            Err(super::select::star::unpack_is_not_supported(unpack))
        }
    }
}

fn reject_duplicate_pipe_column(seen: bool, name: &str, at: Span, operator: &str) -> Result<()> {
    if !seen {
        return Ok(());
    }
    Err(Error::invalid_clause_argument(
        Some(at),
        format!(
            "Duplicate column name in pipe {operator}: {}",
            to_identifier_literal(name)
        ),
    ))
}

fn reject_internal_alias(name: &str, at: Span, operator: &str) -> Result<()> {
    if !is_internal_alias(name) {
        return Ok(());
    }
    Err(Error::invalid_clause_argument(
        Some(at),
        format!(
            "Cannot use pipe {operator} with internal alias {}",
            to_identifier_literal(name)
        ),
    ))
}

fn check_pipe_column_exists(
    scope: &Scope,
    name: &str,
    at: Span,
    operator: &str,
    verb: &str,
) -> Result<()> {
    if !matches!(scope.columns.lookup(name), Lookup::NotFound) {
        return Ok(());
    }
    match pipe_target_kind(scope, name) {
        Some(kind) => Err(non_column_pipe_target(
            name,
            at,
            operator,
            verb,
            kind.name(),
        )),
        None => Err(Error::name_not_found(
            Some(at),
            format!(
                "Column name in pipe {operator} not found in input table: {}",
                to_identifier_literal(name)
            ),
        )),
    }
}

fn reject_ambiguous_pipe_column(scope: &Scope, name: &str, at: Span, operator: &str) -> Result<()> {
    if !matches!(scope.columns.lookup(name), Lookup::Ambiguous) {
        return Ok(());
    }
    let mut matches = scope
        .columns
        .entries()
        .iter()
        .filter(|entry| entry.name.eq_ignore_ascii_case(name));
    let (Some(_), Some(second)) = (matches.next(), matches.next()) else {
        return Ok(());
    };
    Err(Error::invalid_clause_argument(
        Some(at),
        format!(
            "Column name in pipe {operator} exists more than once in input table: {}",
            to_identifier_literal(&second.name)
        ),
    ))
}

fn check_pipe_rename_target(scope: &Scope, name: &str, at: Span) -> Result<()> {
    match scope.columns.lookup(name) {
        Lookup::Ambiguous | Lookup::NotFound => {
            check_pipe_column_exists(scope, name, at, "RENAME", "rename")
        }
        _ => match pipe_target_kind(scope, name) {
            Some(PipeTargetKind::Column) | None => Ok(()),
            Some(kind) => Err(non_column_pipe_target(
                name,
                at,
                "RENAME",
                "rename",
                kind.name(),
            )),
        },
    }
}

fn non_column_pipe_target(name: &str, at: Span, operator: &str, verb: &str, kind: &str) -> Error {
    Error::invalid_clause_argument(
        Some(at),
        format!(
            "Name in pipe {operator} is {kind}; {operator} can only {verb} columns: {}",
            to_identifier_literal(name)
        ),
    )
}

#[derive(Clone, Copy)]
enum PipeTargetKind {
    TableAlias,
    FieldOfValueTable,
    Column,
    Ambiguous,
    Other,
}

impl PipeTargetKind {
    const fn name(self) -> &'static str {
        match self {
            PipeTargetKind::TableAlias => "a table alias",
            PipeTargetKind::FieldOfValueTable => "a field inside a value table",
            PipeTargetKind::Column => "present but is not a column on the pipe input table",
            PipeTargetKind::Ambiguous => "ambiguous",
            PipeTargetKind::Other => "present but is not a column",
        }
    }
}

fn pipe_target_kind(scope: &Scope, name: &str) -> Option<PipeTargetKind> {
    if scope.range_var(name).is_some() {
        return Some(PipeTargetKind::TableAlias);
    }
    match scope.lookup_unqualified(name) {
        Lookup::ExplicitColumn(_) | Lookup::ImplicitColumn(_) => Some(PipeTargetKind::Column),
        Lookup::FieldOf(_) => Some(PipeTargetKind::FieldOfValueTable),
        Lookup::Ambiguous => Some(PipeTargetKind::Ambiguous),
        Lookup::AccessError(_) => Some(PipeTargetKind::Other),
        Lookup::NotFound => None,
    }
}

fn without_shadowed_names(scope: Scope, names: &[&str], columns: Vec<NamedColumn>) -> Scope {
    let shadowed = |candidate: &str| {
        names
            .iter()
            .any(|name| candidate.eq_ignore_ascii_case(name))
    };
    let range_vars = scope
        .range_vars
        .iter()
        .filter(|rv| !shadowed(&rv.name))
        .cloned()
        .collect();
    let pseudo_columns = shared_names(
        scope
            .pseudo_columns
            .entries()
            .iter()
            .filter(|entry| !shadowed(&entry.name))
            .cloned()
            .collect(),
    );
    Scope {
        columns: Rc::new(NameList::new(columns)),
        range_vars: Rc::new(range_vars),
        pseudo_columns,
        ..scope
    }
}
