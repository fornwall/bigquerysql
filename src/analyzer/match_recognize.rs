use super::aggregate::ModifiedAggregate;
use super::analytic::{ANALYTIC_PRODUCER, PARTITION_BY_PRODUCER};
use super::expr::name::implicit_field_name;
use super::functions::{ResolvedCall, qualified_name};
use super::index::Names;
use super::limit::is_int64_literal_or_parameter;
use super::prune::ColumnIdSet;
use super::scope::{Lookup, RangeVariable, no_columns};
use super::{AnalyticContext, Analyzer, ExprContext, NamedColumn, Scope, shared_names};
use crate::ascii::EqIgnoreCase as _;
use crate::ast;
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::{Error, Result, Span};
use crate::function::{BuiltinFunction, Function};
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

const MATCH_RECOGNIZE_PRODUCER: &str = "$match_recognize";

const MEASURES_ONLY: &str = "can only be used inside a MATCH_RECOGNIZE's MEASURES clause";

/// The list of a MATCH_RECOGNIZE clause whose expressions resolve directly in a scope.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MatchList {
    Define,
    Measures,
    /// The arguments of the aggregates of MEASURES.
    MeasuresAggregate,
}

/// Whether PREV and NEXT can be called.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Navigation {
    #[default]
    Forbidden,
    Allowed,
    InCall,
}

/// A `MEASURES` list being resolved.
pub(super) struct Measures {
    match_number: r::ResolvedColumn,
    match_row_number: r::ResolvedColumn,
    classifier: r::ResolvedColumn,
    /// The number of expression subqueries around the list.
    depth: usize,
}

impl Analyzer<'_> {
    /// Rejects a call, before its arguments resolve, of a function that only a MATCH_RECOGNIZE
    /// clause has.
    pub(super) fn reject_misplaced_match_function(
        &self,
        function: BuiltinFunction,
        at: Span,
    ) -> Result<()> {
        use BuiltinFunction as B;
        let problem = match (function, self.expr_context.navigation) {
            (B::Prev | B::Next, Navigation::Forbidden) => {
                "must be directly inside a MATCH_RECOGNIZE's DEFINE clause, without any enclosing \
                 subquery"
            }
            (B::Prev | B::Next, Navigation::InCall) => {
                "cannot be nested in another PREV() or NEXT() call"
            }
            (B::MatchNumber | B::MatchRowNumber | B::Classifier, _)
                if self.match_measures.is_none() =>
            {
                MEASURES_ONLY
            }
            (B::First | B::Last, _) if !self.is_directly_in_measures() => MEASURES_ONLY,
            _ => return Ok(()),
        };
        let function = qualified_name(&Function::Builtin(function), function.name());
        reject!(at, "{function} {problem}")
    }

    fn is_directly_in_measures(&self) -> bool {
        let measures = self.match_measures.as_ref();
        measures.is_some_and(|measures| measures.depth == self.enclosing_queries.len())
    }

    /// Resolves a matched call of MATCH_NUMBER, MATCH_ROW_NUMBER or CLASSIFIER.
    pub(super) fn match_column_call(
        &self,
        function: BuiltinFunction,
        at: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let name = function.sql_name();
        let list = (scope.match_list).filter(|_| self.own_multi_level_grouping().is_none());
        match list {
            Some(MatchList::MeasuresAggregate) => {}
            Some(MatchList::Measures) if function == BuiltinFunction::MatchNumber => {}
            Some(MatchList::Measures) => reject!(at, "Function {name} must be aggregated"),
            Some(MatchList::Define) | None => reject!(
                at,
                "{name} must be called directly from the MEASURES clause, not from a subquery"
            ),
        }
        let measures = self.match_measures.as_ref();
        let measures = measures.expect("a call outside MEASURES is rejected before its arguments");
        let column = match function {
            BuiltinFunction::MatchNumber => &measures.match_number,
            BuiltinFunction::MatchRowNumber => &measures.match_row_number,
            _ => &measures.classifier,
        };
        Ok(r::Expr::local_column_ref(column.clone()))
    }

    /// Turns a matched call of PREV or NEXT into one of `analytic`, LAG or LEAD, that the window of
    /// the clause computes.
    pub(super) fn navigation_call(
        &mut self,
        analytic: BuiltinFunction,
        call: ResolvedCall,
    ) -> r::Expr {
        self.expr_context.navigation = Navigation::Allowed;
        let mut call = call.into_analytic(false, r::ErrorMode::DefaultErrorMode);
        call.function = Function::Builtin(analytic);
        let call = r::Expr::AnalyticFunctionCall(Box::new(call));
        let ordinal = self.block.analytic.navigation_calls.len() + 1;
        let column =
            self.new_column_for_expr(ANALYTIC_PRODUCER, format!("$analytic{ordinal}"), &call);
        self.block
            .analytic
            .navigation_calls
            .push(r::ComputedColumn {
                column: column.clone(),
                expr: call,
            });
        r::Expr::local_column_ref(column)
    }

    /// The match row number as the order of the rows of an aggregate of MEASURES that has no
    /// ORDER BY and whose result depends on it.
    pub(super) fn match_row_order(
        &self,
        aggregate: &ModifiedAggregate<'_>,
        scope: &Scope,
        args: &[r::Expr],
    ) -> Option<r::OrderByItem> {
        let Function::Builtin(function) = aggregate.function else {
            return None;
        };
        let is_ordered = function.orders_by_match_row_number()
            || scope.match_list == Some(MatchList::Measures)
                && function.supports_order_by_arguments()
                && !aggregate.multi_level
                && aggregate.modifiers.order_by.is_none();
        if !is_ordered {
            return None;
        }
        let row_number = &self.match_measures.as_ref()?.match_row_number;
        let reads_it = |arg: &r::Expr| matches!(arg, r::Expr::ColumnRef { column, .. } if column.id == row_number.id);
        (!aggregate.call.distinct || args.iter().any(reads_it)).then(|| {
            super::order_by_item(
                r::KeyColumnRef::local(row_number.clone()),
                ast::OrderingDirection::Unspecified,
                None,
            )
        })
    }

    /// Settles by the first column that an aggregate of MEASURES reads which rows it ranges over,
    /// and rejects a later one of other rows. BigQuery compares the names of pattern variables as
    /// written, and counts the columns read before the aggregate since the last one.
    pub(super) fn note_row_range(
        &mut self,
        found: &Lookup<'_>,
        name: &ast::Identifier,
    ) -> Result<()> {
        let (column, range) = match found {
            Lookup::Range(range) => (
                &range.columns[0].column,
                range.pattern_variable.then(|| name.name.to_string()),
            ),
            Lookup::Variable(named) | Lookup::Alias(named) | Lookup::Column(named) => {
                (&named.column, None)
            }
            Lookup::FieldOf(column) => (*column, None),
            Lookup::NotFound | Lookup::Ambiguous | Lookup::AccessError(_) => return Ok(()),
        };
        if self.is_correlated_column(column) {
            return Ok(());
        }
        let Some(aggregation) = &mut self.block.aggregation else {
            return Ok(());
        };
        let settled = aggregation.row_range.get_or_insert_with(|| range.clone());
        if *settled != range {
            let describe = |range: &Option<String>| match range {
                Some(variable) => format!("pattern variable {variable}"),
                None => "all input rows".to_owned(),
            };
            reject!(
                name.span,
                "Column access ranges over {} in an expression that already ranges over a {}",
                describe(&range),
                describe(settled)
            );
        }
        Ok(())
    }

    fn resolve_match_recognize_options(
        &mut self,
        list: Option<&ast::OptionsList>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let options = self.resolve_options_list(list, Some(OptionTarget::MatchRecognize))?;
        let entries = list.into_iter().flat_map(|list| list.iter());
        // `use_longest_match` is the only option, and a BOOL.
        for (index, (entry, option)) in entries.zip(&options).enumerate() {
            let problem = if index > 0 {
                "cannot be specified multiple times"
            } else if !matches!(
                option.value,
                r::Expr::Literal { .. } | r::Expr::Parameter { .. }
            ) {
                "requires a boolean literal or parameter"
            } else if option.value.is_null_literal() {
                "cannot be NULL"
            } else {
                continue;
            };
            reject!(
                entry.name.span,
                "MATCH_RECOGNIZE option `{}` {problem}",
                option.name
            );
        }
        Ok(options)
    }

    fn force_match_recognize_partition_columns(
        &mut self,
        input: r::Scan,
        scope: Scope,
        group: &mut r::AnalyticFunctionGroup,
        names: &[Arc<str>],
        input_columns: &ColumnIdSet,
    ) -> (r::Scan, Scope) {
        let Some(partition) = &mut group.partition_by else {
            return (input, scope);
        };
        let mut computed = Vec::new();
        for key in &mut partition.partition_by_list {
            if !key.is_correlated && !input_columns.contains(key.column.id) {
                continue;
            }
            let replacement = self.new_column_with_collation(
                PARTITION_BY_PRODUCER,
                Arc::clone(&key.column.name),
                key.column.ty.clone(),
                key.column.collation.clone(),
            );
            computed.push(r::ComputedColumn {
                column: replacement.clone(),
                expr: r::Expr::ColumnRef {
                    column: key.column.clone(),
                    is_correlated: key.is_correlated,
                },
            });
            *key = r::KeyColumnRef::local(replacement);
        }
        let input = if computed.is_empty() {
            input
        } else {
            super::wrap_in_project(input, computed)
        };
        let overridden = |candidate: &str| names.iter().any(|name| name.eq_ignore_case(candidate));
        let excluded: Vec<String> = names.iter().map(ToString::to_string).collect();
        let overriding = names
            .iter()
            .zip(&partition.partition_by_list)
            .map(|(name, key)| NamedColumn::implicit(Arc::clone(name), key.column.clone()));
        let kept = scope
            .columns
            .iter()
            .filter(|named| !overridden(&named.name))
            .map(|named| super::scope::exclude_using_fields(named, &excluded));
        let columns = shared_names(overriding.chain(kept));
        (input, scope.with_columns_shadowing(names, columns))
    }

    pub(super) fn resolve_match_recognize(
        &mut self,
        input: r::Scan,
        input_scope: Scope,
        clause: &ast::MatchRecognizeClause,
    ) -> Result<(r::Scan, Scope)> {
        let option_list = self.resolve_match_recognize_options(clause.options.as_ref())?;
        let input_columns: ColumnIdSet =
            input.column_list().iter().map(|column| column.id).collect();
        let (input, mut window_group) = self.resolve_match_recognize_window(
            input,
            clause.partition_by.as_ref(),
            &clause.order_by,
            &input_scope,
        )?;
        let partition_names = partition_names(clause.partition_by.as_ref());
        let input_names = input_scope.clone();
        let (input, input_scope) = self.force_match_recognize_partition_columns(
            input,
            input_scope,
            &mut window_group,
            &partition_names,
            &input_columns,
        );

        let defined = pattern_variables(clause)?;
        let mut used = Vec::new();
        let pattern = self.resolve_pattern(&clause.pattern, &defined, &mut used)?;

        // Only the arguments of an aggregate read columns through a pattern variable.
        let scope_of = |list: MatchList, input: &Scope| {
            let (columns, pseudo_columns) = if list == MatchList::MeasuresAggregate {
                (&input.columns, &input.pseudo_columns)
            } else {
                (&no_columns(), &no_columns())
            };
            let pattern_variables = defined.iter().map(|variable| RangeVariable {
                name: Arc::clone(&variable.name),
                columns: Rc::clone(columns),
                pseudo_columns: Rc::clone(pseudo_columns),
                value_table: false,
                pattern_variable: true,
            });
            let range_vars = pattern_variables.chain(input.range_vars.iter().cloned());
            Scope {
                range_vars: Rc::new(Names::new(range_vars.collect())),
                match_list: Some(list),
                ..input.clone()
            }
        };
        let define_scope = scope_of(MatchList::Define, &input_scope);
        let variable_definitions =
            self.resolve_pattern_variable_definitions(clause, &used, &define_scope)?;
        let navigation_calls = std::mem::take(&mut self.block.analytic.navigation_calls);
        window_group.analytic_function_list.extend(navigation_calls);
        let match_number = self.new_column(MATCH_RECOGNIZE_PRODUCER, "$match_number", Type::Int64);
        let match_row_number =
            self.new_column(MATCH_RECOGNIZE_PRODUCER, "$match_row_number", Type::Int64);
        let classifier = self.new_column(MATCH_RECOGNIZE_PRODUCER, "$classifier", Type::String);

        let partition_columns: Vec<r::ResolvedColumn> = window_group
            .partition_by
            .iter()
            .flat_map(|partition| &partition.partition_by_list)
            .map(|key| key.column.clone())
            .collect();
        self.begin_aggregation(
            &scope_of(MatchList::MeasuresAggregate, &input_scope),
            None,
            Vec::new(),
            super::aggregate::AggregationOutput::Sql,
        );
        self.record_partition_columns_as_grouping_keys(&partition_columns, &input);
        let enclosing = self.match_measures.replace(Measures {
            match_number: match_number.clone(),
            match_row_number: match_row_number.clone(),
            classifier: classifier.clone(),
            depth: self.enclosing_queries.len(),
        });
        let measures = self.resolve_measures(clause, &scope_of(MatchList::Measures, &input_names));
        self.match_measures = enclosing;
        let measures = measures?;
        let ranged_over = std::mem::take(&mut self.aggregation_mut().pattern_variables);
        let (input, aggregate_list) = match self.finish_aggregation(input)? {
            r::Scan::Aggregate(aggregate) => (aggregate.input, aggregate.base.aggregate_list),
            input => (r::Spine::new(input), Vec::new()),
        };
        let measure_groups = measure_groups(aggregate_list, &ranged_over, &defined);

        let mut output_names: Vec<NamedColumn> = partition_names
            .iter()
            .zip(&partition_columns)
            .map(|(name, column)| NamedColumn::implicit(Arc::clone(name), column.clone()))
            .collect();
        output_names.extend(measures.iter().map(|(named, _)| named.clone()));

        let mut inner_column_list = partition_columns.clone();
        inner_column_list.extend(
            measure_groups
                .iter()
                .flat_map(|group| &group.aggregate_list)
                .map(|cc| cc.column.clone()),
        );
        inner_column_list.extend([&match_number, &match_row_number, &classifier].map(Clone::clone));
        let match_scan = r::Scan::MatchRecognize(Box::new(r::MatchRecognizeScan {
            input,
            option_list,
            analytic_function_group: window_group,
            pattern_variable_definition_list: variable_definitions,
            pattern,
            after_match_skip_mode: match clause.after_match_skip.as_ref().map(|s| s.target) {
                None | Some(ast::AfterMatchSkipTarget::PastLastRow) => {
                    r::AfterMatchSkipMode::EndOfMatch
                }
                Some(ast::AfterMatchSkipTarget::ToNextRow) => r::AfterMatchSkipMode::NextRow,
            },
            measure_group_list: measure_groups,
            match_number_column: match_number,
            match_row_number_column: match_row_number,
            classifier_column: classifier,
            column_list: inner_column_list,
        }));
        let measure_exprs: Vec<_> = measures.into_iter().map(|(_, cc)| cc).collect();
        let mut column_list = partition_columns;
        column_list.extend(measure_exprs.iter().map(|cc| cc.column.clone()));
        (self.recorded_column_access).extend(column_list.iter().map(|column| column.id));
        let output = if measure_exprs.is_empty() {
            match_scan
        } else {
            super::project_scan(match_scan, measure_exprs, column_list)
        };

        let alias = clause.alias.as_ref().map(|alias| alias.name.name.clone());
        Ok((
            output,
            self.operand_scope(alias, shared_names(output_names)),
        ))
    }

    fn resolve_pattern_variable_definitions(
        &mut self,
        clause: &ast::MatchRecognizeClause,
        used: &[&ast::Identifier],
        pattern_scope: &Scope,
    ) -> Result<Vec<r::MatchRecognizeVariableDefinition>> {
        let mut variable_definitions = Vec::with_capacity(clause.definitions.len());
        for definition in &clause.definitions {
            let ast::SelectColumn::Expr {
                expr,
                alias: Some(alias),
                ..
            } = definition
            else {
                unreachable!("the MATCH_RECOGNIZE grammar requires a DEFINE expression");
            };
            if find_variable(used, &alias.name.name).is_none() {
                reject!(
                    alias.span,
                    "Pattern variable `{}` is defined but not used in the pattern",
                    alias.name.name
                );
            }
            let context = ExprContext {
                clause: "MATCH_RECOGNIZE DEFINE predicate",
                navigation: Navigation::Allowed,
                ..ExprContext::default()
            };
            let resolved = self.resolve_expr_in(context, expr, pattern_scope)?;
            let predicate =
                self.coerce_to_bool(resolved, "MATCH_RECOGNIZE DEFINE predicate", expr.span())?;
            variable_definitions.push(r::MatchRecognizeVariableDefinition {
                name: alias.name.name.to_string(),
                predicate,
            });
        }
        Ok(variable_definitions)
    }

    fn resolve_measures(
        &mut self,
        clause: &ast::MatchRecognizeClause,
        measures_scope: &Scope,
    ) -> Result<Vec<(NamedColumn, r::ComputedColumn)>> {
        let mut measures = Vec::with_capacity(clause.measures.len());
        for measure in &clause.measures {
            let ast::SelectColumn::Expr {
                expr,
                alias: Some(alias),
                ..
            } = measure
            else {
                unreachable!("the MATCH_RECOGNIZE grammar requires a MEASURES alias");
            };
            self.aggregation_mut().row_range = None;
            let resolved = self.resolve_expr_in(
                ExprContext {
                    clause: "MATCH_RECOGNIZE MEASURES clause",
                    allows_aggregation: true,
                    analytic: AnalyticContext::Forbidden,
                    post_group_by: true,
                    ..ExprContext::default()
                },
                expr,
                measures_scope,
            )?;
            let name = Arc::clone(&alias.name.name);
            let column =
                self.new_column_for_expr(MATCH_RECOGNIZE_PRODUCER, Arc::clone(&name), &resolved);
            measures.push((
                NamedColumn::explicit(name, column.clone()),
                r::ComputedColumn {
                    column,
                    expr: resolved,
                },
            ));
        }
        Ok(measures)
    }

    /// Resolves a pattern of the `defined` variables, and adds those that it names to `used`.
    fn resolve_pattern<'d>(
        &mut self,
        pattern: &ast::RowPattern,
        defined: &[&'d ast::Identifier],
        used: &mut Vec<&'d ast::Identifier>,
    ) -> Result<r::MatchRecognizePatternExpr> {
        Ok(match &pattern.kind {
            ast::RowPatternKind::Empty => r::MatchRecognizePatternExpr::Empty,
            ast::RowPatternKind::Anchor { anchor } => r::MatchRecognizePatternExpr::Anchor(*anchor),
            ast::RowPatternKind::Variable(variable) => {
                let Some(definition) = find_variable(defined, &variable.name) else {
                    return Err(Error::name_not_found(
                        pattern.span,
                        format!(
                            "Pattern variable `{}` is not defined in the DEFINE clause",
                            variable.name
                        ),
                    ));
                };
                if find_variable(used, &variable.name).is_none() {
                    used.push(definition);
                }
                r::MatchRecognizePatternExpr::VariableRef(definition.name.to_string())
            }
            ast::RowPatternKind::Operation { op, inputs } => {
                let operand_list = inputs
                    .iter()
                    .map(|input| self.resolve_pattern(input, defined, used))
                    .collect::<Result<Vec<_>>>()?;
                r::MatchRecognizePatternExpr::Operation {
                    op_type: *op,
                    operand_list,
                }
            }
            ast::RowPatternKind::Quantification {
                operand,
                quantifier,
            } => {
                let operand = Box::new(self.resolve_pattern(operand, defined, used)?);
                let (lower_bound, upper_bound) =
                    self.resolve_quantifier(quantifier, "MATCH_RECOGNIZE quantifier bound")?;
                if let (
                    r::Expr::Literal { value: lower, .. },
                    Some(r::Expr::Literal { value: upper, .. }),
                ) = (&lower_bound, &upper_bound)
                    && let (r::Value::Int64(lower), r::Value::Int64(upper)) = (lower, upper)
                    && upper < lower
                {
                    reject!(
                        quantifier.span,
                        "Quantifier upper bound cannot be smaller than the lower bound"
                    );
                }
                r::MatchRecognizePatternExpr::Quantification {
                    operand,
                    lower_bound: Box::new(lower_bound),
                    upper_bound: upper_bound.map(Box::new),
                    is_reluctant: quantifier.is_reluctant,
                }
            }
        })
    }

    /// The least and the greatest number of repetitions that `quantifier` allows; `described`
    /// names its bounds in an error.
    pub(super) fn resolve_quantifier(
        &mut self,
        quantifier: &ast::Quantifier,
        described: &str,
    ) -> Result<(r::Expr, Option<r::Expr>)> {
        use ast::QuantifierSymbol as Symbol;
        let literal = |n| r::Expr::literal(r::Value::Int64(n), Type::Int64);
        let mut resolve = |bound: &ast::Expr| {
            let resolved = self.resolve_expr(bound, &Scope::default())?;
            if !is_int64_literal_or_parameter(&resolved) {
                reject!(
                    bound.span(),
                    "{described} expects an integer literal or parameter"
                );
            }
            Ok(resolved)
        };
        Ok(match &quantifier.kind {
            ast::QuantifierKind::Symbol { symbol } => match symbol {
                Symbol::QuestionMark => (literal(0), Some(literal(1))),
                Symbol::Plus => (literal(1), None),
                Symbol::Star => (literal(0), None),
            },
            ast::QuantifierKind::Fixed(bound) => {
                let bound = resolve(bound)?;
                (bound.clone(), Some(bound))
            }
            ast::QuantifierKind::Bounded { lower, upper } => (
                match &lower.bound {
                    Some(bound) => resolve(bound)?,
                    None => literal(0),
                },
                upper.bound.as_ref().map(resolve).transpose()?,
            ),
        })
    }
}

/// The variables that the DEFINE list defines.
fn pattern_variables(clause: &ast::MatchRecognizeClause) -> Result<Vec<&ast::Identifier>> {
    let mut variables = Vec::with_capacity(clause.definitions.len());
    for definition in &clause.definitions {
        let ast::SelectColumn::Expr {
            alias: Some(alias), ..
        } = definition
        else {
            unreachable!("the MATCH_RECOGNIZE grammar requires a DEFINE alias");
        };
        if find_variable(&variables, &alias.name.name).is_some() {
            reject!(
                alias.span,
                "Pattern variable `{}` is defined multiple times",
                alias.name.name
            );
        }
        variables.push(&alias.name);
    }
    Ok(variables)
}

fn find_variable<'d>(variables: &[&'d ast::Identifier], name: &str) -> Option<&'d ast::Identifier> {
    let mut variables = variables.iter().copied();
    variables.find(|variable| variable.name.eq_ignore_case(name))
}

/// Groups the MEASURES aggregates by the pattern variable that each ranges over, the group of all
/// rows first and the others by name.
fn measure_groups(
    aggregate_list: Vec<r::ComputedColumn>,
    ranged_over: &[(usize, String)],
    defined: &[&ast::Identifier],
) -> Vec<r::MeasureGroup> {
    let mut groups: Vec<r::MeasureGroup> = Vec::new();
    for aggregate in aggregate_list {
        let mut ranged_over = ranged_over.iter();
        let ranged_over = ranged_over.find(|(id, _)| *id == aggregate.column.id);
        let variable = ranged_over
            .and_then(|(_, variable)| find_variable(defined, variable))
            .map(|variable| variable.name.to_string());
        match groups.binary_search_by(|group| group.pattern_variable_ref.cmp(&variable)) {
            Ok(at) => groups[at].aggregate_list.push(aggregate),
            Err(at) => groups.insert(
                at,
                r::MeasureGroup {
                    pattern_variable_ref: variable,
                    aggregate_list: vec![aggregate],
                },
            ),
        }
    }
    groups
}

fn partition_names(partition_by: Option<&ast::PartitionBy>) -> Vec<Arc<str>> {
    partition_by.map_or_else(Vec::new, |partition_by| {
        partition_by
            .exprs
            .iter()
            .enumerate()
            .map(|(index, expr)| {
                implicit_field_name(expr).map_or_else(
                    || format!("$partition_by_col{}", index + 1).into(),
                    |name| Arc::clone(&name.name),
                )
            })
            .collect()
    })
}
