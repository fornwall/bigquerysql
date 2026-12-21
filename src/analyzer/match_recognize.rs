use super::analytic::{ANALYTIC_PRODUCER, PARTITION_BY_PRODUCER};
use super::expr::name::implicit_field_name;
use super::scope::RangeVariable;
use super::{AnalyticContext, Analyzer, ExprContext, NamedColumn, Scope};
use crate::ascii::AsciiCase as _;
use crate::ascii::EqIgnoreCase as _;
use crate::ascii::lower;
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::bigquery::ddl_option::OptionTarget;
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::hash::{FastMap, FastSet};
use crate::resolved as r;
use crate::stable_sort;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

const MATCH_RECOGNIZE_PRODUCER: &str = "$match_recognize";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MatchRecognizePhase {
    Define,
    Measures,
}

/// The MATCH_RECOGNIZE clauses enclosing the expression being resolved.
#[derive(Default)]
pub(super) struct MatchRecognizeContext {
    /// The clause whose DEFINE or MEASURES list is resolving directly.
    state: Option<Box<MatchRecognizeState>>,
    /// The clause an expression subquery being resolved sits in.
    subquery: Option<MatchRecognizeSubquery>,
    /// Enclosing clauses whose input columns subqueries must not read.
    blocked_inputs: Vec<BlockedInput>,
}

/// What entering a clause or subquery replaces.
pub(super) struct EnclosingMatchRecognize {
    state: Option<Box<MatchRecognizeState>>,
    subquery: Option<MatchRecognizeSubquery>,
    blocked_inputs: usize,
}

#[derive(Clone, Copy)]
struct MatchRecognizeSubquery {
    phase: MatchRecognizePhase,
    is_input_blocked: bool,
}

struct BlockedInput {
    phase: MatchRecognizePhase,
    column_ids: Rc<FastSet<usize>>,
}

fn correlated_access_error(phase: MatchRecognizePhase, at: Span) -> Error {
    let clause = match phase {
        MatchRecognizePhase::Define => "DEFINE",
        MatchRecognizePhase::Measures => "MEASURES",
    };
    Error::invalid_clause(
        Some(at),
        format!(
            "Correlated access to MATCH_RECOGNIZE columns in the {clause} clause is not allowed"
        ),
    )
}

struct MatchRecognizeState {
    phase: MatchRecognizePhase,
    /// The columns of [`MATCH_COLUMNS`], once MEASURES resolves, and whether it reads them.
    match_columns: Vec<(r::ResolvedColumn, bool)>,
    definitions: Rc<FastMap<String, String>>,
    input_column_ids: Rc<FastSet<usize>>,
    is_in_navigation: bool,
    aggregate_depth: usize,
    aggregate_range: Option<ColumnRange>,
    pattern_variable_by_aggregate: FastMap<Span, Option<String>>,
    post_grouping_depth: Option<usize>,
    analytic_calls: Vec<r::ComputedColumn>,
}

/// The columns a match computes, in the order of [`MatchColumn`].
const MATCH_COLUMNS: [(&str, Type); 3] = [
    ("$match_number", Type::Int64),
    ("$match_row_number", Type::Int64),
    ("$classifier", Type::String),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchColumn {
    MatchNumber,
    MatchRowNumber,
    Classifier,
}

impl MatchRecognizeState {
    fn new(definitions: Rc<FastMap<String, String>>, input_scope: &Scope) -> Self {
        MatchRecognizeState {
            phase: MatchRecognizePhase::Define,
            match_columns: Vec::new(),
            definitions,
            input_column_ids: Rc::new(
                input_scope
                    .columns
                    .iter()
                    .chain(input_scope.pseudo_columns.iter())
                    .chain(
                        input_scope.range_vars.iter().flat_map(|range| {
                            range.columns.iter().chain(range.pseudo_columns.iter())
                        }),
                    )
                    .map(|named| named.column.id)
                    .collect(),
            ),
            is_in_navigation: false,
            aggregate_depth: 0,
            aggregate_range: None,
            pattern_variable_by_aggregate: FastMap::default(),
            post_grouping_depth: None,
            analytic_calls: Vec::new(),
        }
    }

    fn read_match_column(&mut self, column: MatchColumn) -> r::ResolvedColumn {
        let (column, is_read) = &mut self.match_columns[column as usize];
        *is_read = true;
        column.clone()
    }

    fn is_in_measures_aggregate(&self) -> bool {
        self.phase == MatchRecognizePhase::Measures && self.aggregate_depth > 0
    }
}

enum ColumnRange {
    AllInputRows,
    PatternVariable(String),
}

impl ColumnRange {
    fn is(&self, other: &ColumnRange) -> bool {
        match (self, other) {
            (ColumnRange::AllInputRows, ColumnRange::AllInputRows) => true,
            (ColumnRange::PatternVariable(one), ColumnRange::PatternVariable(other)) => {
                one.eq_ignore_case(other)
            }
            _ => false,
        }
    }

    fn description(&self) -> String {
        match self {
            ColumnRange::AllInputRows => "all input rows".to_owned(),
            ColumnRange::PatternVariable(name) => format!("pattern variable {name}"),
        }
    }
}

/// A function that only MATCH_RECOGNIZE clauses call.
#[derive(Clone, Copy)]
enum MatchFunction {
    /// PREV or NEXT, by the analytic function that computes it.
    Navigation(BuiltinFunction),
    Column(MatchColumn),
}

impl MatchFunction {
    // Every call comes here, so this compares five names rather than look up the function.
    fn of(name: &str) -> Option<(BuiltinFunction, Self)> {
        use BuiltinFunction as B;
        [
            (B::Prev, MatchFunction::Navigation(B::Lag)),
            (B::Next, MatchFunction::Navigation(B::Lead)),
            (
                B::MatchNumber,
                MatchFunction::Column(MatchColumn::MatchNumber),
            ),
            (
                B::MatchRowNumber,
                MatchFunction::Column(MatchColumn::MatchRowNumber),
            ),
            (
                B::Classifier,
                MatchFunction::Column(MatchColumn::Classifier),
            ),
        ]
        .into_iter()
        .find(|(builtin, _)| builtin.name().eq_ignore_case(name))
    }
}

impl MatchRecognizeContext {
    pub(super) fn enter_subquery(&mut self) -> EnclosingMatchRecognize {
        let enclosing = EnclosingMatchRecognize {
            state: self.state.take(),
            subquery: self.subquery,
            blocked_inputs: self.blocked_inputs.len(),
        };
        if let Some(state) = &enclosing.state {
            let phase = state.phase;
            let is_input_blocked =
                phase == MatchRecognizePhase::Define || state.aggregate_depth > 0;
            if is_input_blocked {
                let column_ids = Rc::clone(&state.input_column_ids);
                self.blocked_inputs.push(BlockedInput { phase, column_ids });
            }
            self.subquery = Some(MatchRecognizeSubquery {
                phase,
                is_input_blocked,
            });
        }
        enclosing
    }

    fn enter_clause(&mut self) -> EnclosingMatchRecognize {
        EnclosingMatchRecognize {
            state: self.state.take(),
            subquery: self.subquery.take(),
            blocked_inputs: self.blocked_inputs.len(),
        }
    }

    pub(super) fn leave(&mut self, enclosing: EnclosingMatchRecognize) {
        self.state = enclosing.state;
        self.subquery = enclosing.subquery;
        self.blocked_inputs.truncate(enclosing.blocked_inputs);
    }

    /// The state of the clause whose DEFINE or MEASURES list is resolving.
    fn state_mut(&mut self) -> &mut MatchRecognizeState {
        let state = self.state.as_deref_mut();
        state.expect("a DEFINE or MEASURES list is resolving")
    }

    fn reject_blocked_column(
        &self,
        ids: impl Iterator<Item = usize> + Clone,
        at: Span,
    ) -> Result<()> {
        let mut inputs = self.blocked_inputs.iter();
        let holds_a_column =
            |input: &&BlockedInput| ids.clone().any(|id| input.column_ids.contains(&id));
        match inputs.find(holds_a_column) {
            Some(input) => Err(correlated_access_error(input.phase, at)),
            None => Ok(()),
        }
    }

    pub(super) fn begin_aggregate_call(&mut self) {
        if let Some(state) = self.state.as_mut()
            && state.aggregate_depth == 0
        {
            state.aggregate_range = None;
        }
    }

    pub(super) fn enter_aggregate_arguments(&mut self) {
        if let Some(state) = &mut self.state {
            state.aggregate_depth += 1;
        }
    }

    pub(super) fn leave_aggregate_arguments(&mut self) {
        if let Some(state) = &mut self.state {
            state.aggregate_depth -= 1;
        }
    }

    pub(super) fn enter_post_grouping(&mut self) -> Option<usize> {
        let state = self.state.as_mut()?;
        state.post_grouping_depth.replace(state.aggregate_depth)
    }

    pub(super) fn leave_post_grouping(&mut self, previous: Option<usize>) {
        if let Some(state) = &mut self.state {
            state.post_grouping_depth = previous;
        }
    }

    pub(super) fn note_hoisted_aggregate(&mut self, span: Span) {
        let Some(state) = self.state.as_mut() else {
            return;
        };
        if state.phase != MatchRecognizePhase::Measures || state.aggregate_depth != 0 {
            return;
        }
        let pattern_variable = match &state.aggregate_range {
            Some(ColumnRange::PatternVariable(name)) => {
                state.definitions.get(lower(name).as_str()).cloned()
            }
            Some(ColumnRange::AllInputRows) | None => None,
        };
        state
            .pattern_variable_by_aggregate
            .insert(span, pattern_variable);
    }

    /// The column that MATCH_NUMBER, MATCH_ROW_NUMBER or CLASSIFIER reads in MEASURES.
    fn match_column(
        &mut self,
        column: MatchColumn,
        name: &str,
        span: Span,
        at: Span,
    ) -> Result<r::ResolvedColumn> {
        let state = self.state_mut();
        if state.post_grouping_depth == Some(state.aggregate_depth) {
            return Err(not_directly_in_measures(name, at));
        }
        if column != MatchColumn::MatchNumber && state.aggregate_depth == 0 {
            return Err(Error::invalid_clause(
                Some(span),
                format!("Function {} must be aggregated", name.to_upper()),
            ));
        }
        Ok(state.read_match_column(column))
    }

    pub(super) fn first_last_order(&mut self, name: &str, span: Span) -> Result<r::ResolvedColumn> {
        match &mut self.state {
            Some(state) if state.phase == MatchRecognizePhase::Measures => {
                Ok(state.read_match_column(MatchColumn::MatchRowNumber))
            }
            _ => Err(Error::invalid_clause(
                Some(span),
                format!(
                    "aggregate function {} can only be used inside a MATCH_RECOGNIZE's MEASURES clause",
                    name.to_upper()
                ),
            )),
        }
    }
}

impl Analyzer<'_> {
    pub(super) fn note_measures_column_access(
        &mut self,
        pattern_variable: Option<&str>,
        column: &r::ResolvedColumn,
        at: Span,
    ) -> Result<()> {
        self.match_recognize
            .reject_blocked_column(std::iter::once(column.id), at)?;
        let state = self.match_recognize.state.as_mut();
        let Some(state) = state.filter(|state| state.is_in_measures_aggregate()) else {
            return Ok(());
        };
        let range = match pattern_variable {
            Some(name) => ColumnRange::PatternVariable(name.to_owned()),
            None if state.input_column_ids.contains(&column.id) => ColumnRange::AllInputRows,
            None => return Ok(()),
        };
        match &state.aggregate_range {
            None => {
                state.aggregate_range = Some(range);
                Ok(())
            }
            Some(earlier) if earlier.is(&range) => Ok(()),
            Some(earlier) => Err(Error::invalid_clause(
                Some(at),
                format!(
                    "Column access ranges over {} in an expression that already ranges over a {}",
                    range.description(),
                    earlier.description()
                ),
            )),
        }
    }

    pub(super) fn resolve_match_recognize_special_call(
        &mut self,
        call: &ast::Expr,
        scope: &Scope,
    ) -> Result<Option<r::Expr>> {
        let ast::Expr::FunctionCall {
            name,
            args,
            distinct,
            modifiers,
            hint,
            chained_base,
            span,
        } = call
        else {
            unreachable!()
        };
        let (safe, simple) = match &name.names[..] {
            [simple] => (false, simple.name.as_str()),
            [qualifier, simple] if qualifier.name.eq_ignore_case("safe") => {
                (true, simple.name.as_str())
            }
            _ => return Ok(None),
        };
        let Some((builtin, function)) = MatchFunction::of(simple) else {
            return Ok(None);
        };
        if safe {
            return Err(Error::invalid_clause_argument(
                Some(*span),
                format!(
                    "Function {} does not support SAFE error mode",
                    simple.to_upper()
                ),
            ));
        }
        let phase = self.match_recognize.state.as_ref().map(|state| state.phase);
        let at = super::expr::call_error_span(chained_base.as_deref(), name, *span);
        match function {
            MatchFunction::Navigation(_) if phase != Some(MatchRecognizePhase::Define) => {
                return Err(Error::invalid_clause(
                    Some(at),
                    format!(
                        "function {} must be directly inside a MATCH_RECOGNIZE's DEFINE clause, \
                         without any enclosing subquery",
                        simple.to_upper()
                    ),
                ));
            }
            MatchFunction::Column(_) if phase != Some(MatchRecognizePhase::Measures) => {
                let subquery = self.match_recognize.subquery;
                if subquery.is_some_and(|subquery| subquery.phase == MatchRecognizePhase::Measures)
                {
                    return Err(not_directly_in_measures(simple, at));
                }
                return Err(Error::invalid_clause(
                    Some(at),
                    format!(
                        "function {} can only be used inside a MATCH_RECOGNIZE's MEASURES clause",
                        simple.to_upper()
                    ),
                ));
            }
            MatchFunction::Navigation(_) | MatchFunction::Column(_) => {}
        }
        if *distinct {
            return Err(super::functions::distinct_on_non_aggregate(
                builtin, simple, *span,
            ));
        }
        if let Some(modifiers) = modifiers.as_deref()
            && let Some(err) = super::expr::argument_modifier_on_scalar_call(modifiers)
        {
            return Err(err);
        }
        if modifiers.is_some() || hint.is_some() || chained_base.is_some() {
            return Err(Error::unsupported(format!(
                "`IGNORE NULLS` / `RESPECT NULLS`, `WITH REPORT`, a hint or a chained base on \
                 {}, which GoogleSQL resolves as the ordinary scalar function it is",
                simple.to_upper()
            )));
        }
        let resolved = match function {
            MatchFunction::Navigation(analytic) => {
                self.resolve_navigation_call(analytic, simple, args, *span, scope)?
            }
            MatchFunction::Column(_) if !args.is_empty() => {
                return Err(no_matching_signature_for(simple, *span));
            }
            MatchFunction::Column(column) => r::Expr::local_column_ref(
                self.match_recognize
                    .match_column(column, simple, *span, at)?,
            ),
        };
        Ok(Some(resolved))
    }

    /// Resolves PREV or NEXT in a DEFINE predicate to a reference to the LAG or
    /// LEAD call the clause's window computes.
    fn resolve_navigation_call(
        &mut self,
        function: BuiltinFunction,
        name: &str,
        args: &[ast::Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let state = self.match_recognize.state_mut();
        if state.is_in_navigation {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "function {} cannot be nested in another PREV() or NEXT() call",
                    name.to_upper()
                ),
            ));
        }
        if !(1..=2).contains(&args.len()) {
            return Err(no_matching_signature_for(name, span));
        }
        let definitions = &state.definitions;
        if args.iter().any(|arg| {
            arg.descendants()
                .filter_map(Node::as_expr)
                .any(|expr| match expr {
                    ast::Expr::Path(path) if path.names.len() > 1 => {
                        definitions.contains_key(lower(&path.names[0].name).as_str())
                    }
                    _ => false,
                })
        }) {
            return Err(Error::invalid_clause(
                Some(span),
                format!("{} cannot reference a pattern variable", name.to_upper()),
            ));
        }
        state.is_in_navigation = true;
        let resolved = args
            .iter()
            .map(|arg| self.resolve_expr(arg, scope))
            .collect::<Result<Vec<_>>>();
        self.match_recognize.state_mut().is_in_navigation = false;
        let resolved = resolved?;
        let matched = super::functions::match_analytic_call(
            super::functions::Call::new(
                function,
                resolved,
                &|index| args.get(index).map(ast::Expr::span),
                span,
                self.fold_env(),
            ),
            false,
        )?;
        let mut call = super::functions::finish_analytic_call(
            matched,
            false,
            r::NullHandlingModifier::DefaultNullHandling,
            None,
            r::ErrorMode::DefaultErrorMode,
        );
        if let r::Expr::AnalyticFunctionCall(analytic) = &mut call {
            let mut keep = 2usize.saturating_sub(args.len());
            let kept: Vec<r::SignatureArgument> = analytic
                .signature
                .arguments(&analytic.args)
                .into_iter()
                .filter(|argument| {
                    !argument.supplies_no_argument() || {
                        let room = keep > 0;
                        keep = keep.saturating_sub(1);
                        room
                    }
                })
                .collect();
            analytic.signature = r::CallSignature::of(kept, &analytic.args);
        }
        let ordinal = self.match_recognize.state_mut().analytic_calls.len() + 1;
        let column =
            self.new_column_for_expr(ANALYTIC_PRODUCER, format!("$analytic{ordinal}"), &call);
        let computed = r::ComputedColumn {
            column: column.clone(),
            expr: call,
        };
        self.match_recognize
            .state_mut()
            .analytic_calls
            .push(computed);
        Ok(r::Expr::local_column_ref(column))
    }

    pub(super) fn reject_enclosing_range_variable(
        &self,
        range_var: &RangeVariable,
        at: Span,
    ) -> Result<()> {
        let columns = range_var
            .columns
            .iter()
            .chain(range_var.pseudo_columns.iter());
        self.match_recognize
            .reject_blocked_column(columns.map(|named| named.column.id), at)
    }

    pub(super) fn pattern_variable_columns_are_reachable(&self) -> bool {
        let state = self.match_recognize.state.as_ref();
        state.is_some_and(|state| state.is_in_measures_aggregate())
    }

    pub(super) fn unreachable_pattern_variable(&self, at: Span) -> Error {
        let message = match self.match_recognize.subquery {
            Some(subquery) if self.match_recognize.state.is_none() => {
                if subquery.is_input_blocked {
                    return correlated_access_error(subquery.phase, at);
                }
                "Pattern variables can only be referenced in the same MATCH_RECOGNIZE clause \
                 defining them directly without subqueries"
            }
            _ => "Cannot access columns through pattern variables.",
        };
        Error::invalid_clause(Some(at), message)
    }

    fn resolve_match_recognize_options(
        &mut self,
        list: Option<&ast::OptionsList>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let Some(list) = list else {
            return Ok(Vec::new());
        };
        let options = self.resolve_options_list(Some(list), Some(OptionTarget::MatchRecognize))?;
        // A resolved option carries no position, so each error below takes it from the entry
        // paired with the option. GoogleSQL's `OPTIONS(FROM <struct>)`, which is not enabled
        // here, would expand one entry into several options and break the pairing.
        assert_eq!(
            options.len(),
            list.entries.len(),
            "each MATCH_RECOGNIZE option resolves to exactly one option",
        );
        let mut seen = false;
        for (entry, option) in list.entries.iter().zip(&options) {
            let at = Some(entry.name.span);
            if !option.name.eq_ignore_case("use_longest_match") {
                return Err(Error::invalid_clause_argument(
                    at,
                    format!("Unrecognized MATCH_RECOGNIZE option `{}`", option.name),
                ));
            }
            if seen {
                return Err(Error::duplicate_name(
                    at,
                    format!(
                        "MATCH_RECOGNIZE option `{}` cannot be specified multiple times",
                        option.name
                    ),
                ));
            }
            seen = true;
            if option.value.ty() != &Type::Bool {
                return Err(Error::type_mismatch(
                    at,
                    format!(
                        "MATCH_RECOGNIZE option `{}` requires a boolean value, but found {}",
                        option.name,
                        option.value.ty().short_type_name()
                    ),
                ));
            }
            if !matches!(
                option.value,
                r::Expr::Literal { .. } | r::Expr::Parameter { .. }
            ) {
                return Err(Error::invalid_clause_argument(
                    at,
                    format!(
                        "MATCH_RECOGNIZE option `{}` requires a boolean literal or parameter",
                        option.name
                    ),
                ));
            }
            if option.value.is_null_literal() {
                return Err(Error::invalid_clause_argument(
                    at,
                    format!("MATCH_RECOGNIZE option `{}` cannot be NULL", option.name),
                ));
            }
        }
        Ok(options)
    }

    fn force_match_recognize_partition_columns(
        &mut self,
        input: r::Scan,
        scope: Scope,
        group: &mut r::AnalyticFunctionGroup,
        names: &[Arc<str>],
        computed_by_the_window: &FastSet<usize>,
    ) -> (r::Scan, Scope) {
        let Some(partition) = &mut group.partition_by else {
            return (input, scope);
        };
        let mut computed = Vec::new();
        for key in &mut partition.partition_by_list {
            if computed_by_the_window.contains(&key.column.id) {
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
        let columns = overriding.chain(kept).collect();
        (input, scope.with_columns_shadowing(names, columns))
    }

    pub(super) fn resolve_match_recognize(
        &mut self,
        input: r::Scan,
        input_scope: Scope,
        clause: &ast::MatchRecognizeClause,
    ) -> Result<(r::Scan, Scope)> {
        let enclosing = self.match_recognize.enter_clause();
        let resolved = self.resolve_match_recognize_in_own_state(input, input_scope, clause);
        self.match_recognize.leave(enclosing);
        resolved
    }

    fn resolve_match_recognize_in_own_state(
        &mut self,
        input: r::Scan,
        input_scope: Scope,
        clause: &ast::MatchRecognizeClause,
    ) -> Result<(r::Scan, Scope)> {
        let input_scope = input_scope.correlated_by(self.correlation.clone());
        let option_list = self.resolve_match_recognize_options(clause.options.as_ref())?;
        let input_columns: FastSet<usize> =
            input.column_list().iter().map(|column| column.id).collect();
        let (input, mut window_group) = self.resolve_match_recognize_window(
            input,
            clause.partition_by.as_ref(),
            &clause.order_by,
            &input_scope,
        )?;
        let computed_by_the_window: FastSet<usize> = input
            .column_list()
            .iter()
            .map(|column| column.id)
            .filter(|id| !input_columns.contains(id))
            .collect();
        let partition_names = partition_names(clause.partition_by.as_ref());
        let input_names = input_scope.clone();
        let (input, input_scope) = self.force_match_recognize_partition_columns(
            input,
            input_scope,
            &mut window_group,
            &partition_names,
            &computed_by_the_window,
        );

        let definitions = Rc::new(pattern_variable_names(clause)?);

        let mut referenced = FastSet::default();
        let pattern = self.resolve_pattern(&clause.pattern, &definitions, &mut referenced)?;

        let pattern_variables: Vec<RangeVariable> = definitions
            .values()
            .map(|name| RangeVariable {
                name: name.clone(),
                columns: Rc::clone(&input_scope.columns),
                pseudo_columns: Rc::clone(&input_scope.pseudo_columns),
                value_table: false,
                pattern_variable: true,
            })
            .collect();
        let with_pattern_variables = |scope: &Scope| {
            let mut scope = scope.clone();
            let mut range_vars = pattern_variables.clone();
            range_vars.extend(scope.range_vars.iter().cloned());
            scope.range_vars = Rc::new(range_vars.into());
            scope
        };
        let pattern_scope = with_pattern_variables(&input_scope);
        let measures_scope = with_pattern_variables(&input_names);

        self.match_recognize.state = Some(Box::new(MatchRecognizeState::new(
            Rc::clone(&definitions),
            &input_scope,
        )));
        let variable_definitions =
            self.resolve_pattern_variable_definitions(clause, &referenced, &pattern_scope)?;
        let match_columns = MATCH_COLUMNS
            .map(|(name, ty)| (self.new_column(MATCH_RECOGNIZE_PRODUCER, name, ty), false));
        let state = self.match_recognize.state_mut();
        state.phase = MatchRecognizePhase::Measures;
        state.match_columns = match_columns.into();

        let partition_columns: Vec<r::ResolvedColumn> = window_group
            .partition_by
            .iter()
            .flat_map(|partition| &partition.partition_by_list)
            .map(|key| key.column.clone())
            .collect();
        self.begin_aggregation(
            &pattern_scope,
            None,
            Vec::new(),
            super::aggregate::AggregationOutput::Sql,
        );
        self.record_partition_columns_as_grouping_keys(&partition_columns, &input);
        let measures = self.resolve_measures(clause, &measures_scope)?;
        let aggregate_spans = self.pending_aggregate_spans();
        let (input, aggregate_list) = measure_aggregates(self.finish_aggregation(input)?);
        let state = self.match_recognize.state_mut();
        let measure_groups = measure_groups(
            &aggregate_spans,
            aggregate_list,
            &state.pattern_variable_by_aggregate,
        );
        window_group
            .analytic_function_list
            .append(&mut state.analytic_calls);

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
        let match_columns = std::mem::take(&mut state.match_columns);
        let read = match_columns.iter().filter(|(_, is_read)| *is_read);
        inner_column_list.extend(read.map(|(column, _)| column.clone()));
        let [
            match_number_column,
            match_row_number_column,
            classifier_column,
        ] = <[_; 3]>::try_from(match_columns)
            .expect("MEASURES has every match column")
            .map(|(column, _)| column);
        let match_scan = r::Scan::MatchRecognize(Box::new(r::MatchRecognizeScan {
            input,
            option_list,
            analytic_function_group_list: vec![window_group],
            pattern_variable_definition_list: variable_definitions,
            pattern,
            after_match_skip_mode: match clause.after_match_skip.as_ref().map(|s| s.target) {
                None | Some(ast::AfterMatchSkipTarget::PastLastRow) => {
                    r::AfterMatchSkipMode::EndOfMatch
                }
                Some(ast::AfterMatchSkipTarget::ToNextRow) => r::AfterMatchSkipMode::NextRow,
            },
            measure_group_list: measure_groups,
            match_number_column,
            match_row_number_column,
            classifier_column,
            column_list: inner_column_list,
        }));
        let measure_exprs: Vec<_> = measures.into_iter().map(|(_, cc)| cc).collect();
        let mut column_list = partition_columns;
        column_list.extend(measure_exprs.iter().map(|cc| cc.column.clone()));
        for column in &column_list {
            self.recorded_column_access.insert(column.id);
        }
        let output = if measure_exprs.is_empty() {
            match_scan
        } else {
            super::project_scan(match_scan, measure_exprs, column_list)
        };

        let alias = clause.alias.as_ref().map(|alias| alias.name.name.clone());
        Ok((
            output,
            super::join::aliased_operand_scope(alias, output_names),
        ))
    }

    fn resolve_pattern_variable_definitions(
        &mut self,
        clause: &ast::MatchRecognizeClause,
        referenced: &FastSet<String>,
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
            if !referenced.contains(lower(&alias.name.name).as_str()) {
                return Err(Error::invalid_clause(
                    Some(alias.span),
                    format!(
                        "Pattern variable `{}` is defined but not used in the pattern",
                        alias.name.name
                    ),
                ));
            }
            let resolved = self.resolve_expr_in_clause(
                "MATCH_RECOGNIZE DEFINE predicate",
                expr,
                pattern_scope,
            )?;
            let predicate =
                self.coerce_to_bool(resolved, "MATCH_RECOGNIZE DEFINE predicate", expr.span())?;
            variable_definitions.push(r::MatchRecognizeVariableDefinition {
                name: alias.name.name.clone(),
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
            let resolved = self.in_context(
                ExprContext {
                    clause: "MATCH_RECOGNIZE MEASURES clause",
                    allows_aggregation: true,
                    analytic: AnalyticContext::Forbidden,
                    post_group_by: true,
                    top_level_expr: Some(expr.span()),
                    ..ExprContext::default()
                },
                |analyzer| analyzer.resolve_expr(expr, measures_scope),
            )?;
            let name: Arc<str> = alias.name.name.as_str().into();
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

    fn resolve_pattern(
        &mut self,
        pattern: &ast::RowPattern,
        definitions: &FastMap<String, String>,
        referenced: &mut FastSet<String>,
    ) -> Result<r::MatchRecognizePatternExpr> {
        Ok(match &pattern.kind {
            ast::RowPatternKind::Empty => r::MatchRecognizePatternExpr::Empty,
            ast::RowPatternKind::Anchor(anchor) => {
                r::MatchRecognizePatternExpr::Anchor(match anchor {
                    ast::RowPatternAnchor::Start => r::MatchRecognizePatternAnchor::Start,
                    ast::RowPatternAnchor::End => r::MatchRecognizePatternAnchor::End,
                })
            }
            ast::RowPatternKind::Variable(variable) => {
                let folded = lower(&variable.name);
                let Some(standard) = definitions.get(folded.as_str()) else {
                    return Err(Error::name_not_found(
                        Some(pattern.span),
                        format!(
                            "Pattern variable `{}` is not defined in the DEFINE clause",
                            variable.name
                        ),
                    ));
                };
                if !referenced.contains(folded.as_str()) {
                    referenced.insert(folded.as_str().to_string());
                }
                r::MatchRecognizePatternExpr::VariableRef(standard.clone())
            }
            ast::RowPatternKind::Operation { op, inputs } => {
                let operand_list = inputs
                    .iter()
                    .map(|input| self.resolve_pattern(input, definitions, referenced))
                    .collect::<Result<Vec<_>>>()?;
                r::MatchRecognizePatternExpr::Operation {
                    op_type: match op {
                        ast::RowPatternOp::Concat => r::MatchRecognizePatternOperationType::Concat,
                        ast::RowPatternOp::Alternate => {
                            r::MatchRecognizePatternOperationType::Alternate
                        }
                    },
                    operand_list,
                }
            }
            ast::RowPatternKind::Quantification {
                operand,
                quantifier,
            } => {
                let operand = Box::new(self.resolve_pattern(operand, definitions, referenced)?);
                let (lower_bound, upper_bound) =
                    self.resolve_pattern_quantifier(quantifier, &Scope::default())?;
                r::MatchRecognizePatternExpr::Quantification {
                    operand,
                    lower_bound: Box::new(lower_bound),
                    upper_bound: upper_bound.map(Box::new),
                    is_reluctant: quantifier.is_reluctant,
                }
            }
        })
    }

    fn resolve_pattern_quantifier(
        &mut self,
        quantifier: &ast::Quantifier,
        scope: &Scope,
    ) -> Result<(r::Expr, Option<r::Expr>)> {
        let literal = |n| super::types::lit(r::Value::Int64(n), Type::Int64);
        match &quantifier.kind {
            ast::QuantifierKind::Symbol(symbol) => Ok(match symbol {
                ast::QuantifierSymbol::QuestionMark => (literal(0), Some(literal(1))),
                ast::QuantifierSymbol::Plus => (literal(1), None),
                ast::QuantifierSymbol::Star => (literal(0), None),
            }),
            ast::QuantifierKind::Fixed(bound) => {
                let lower = self.resolve_quantifier_bound(bound, scope)?;
                Ok((lower.clone(), Some(lower)))
            }
            ast::QuantifierKind::Bounded { lower, upper } => {
                let lower = match &lower.bound {
                    Some(bound) => self.resolve_quantifier_bound(bound, scope)?,
                    None => literal(0),
                };
                let upper = upper
                    .bound
                    .as_ref()
                    .map(|bound| self.resolve_quantifier_bound(bound, scope))
                    .transpose()?;
                if let (
                    r::Expr::Literal {
                        value: r::Value::Int64(lower),
                        ..
                    },
                    Some(r::Expr::Literal {
                        value: r::Value::Int64(upper),
                        ..
                    }),
                ) = (&lower, &upper)
                    && upper < lower
                {
                    return Err(Error::invalid_clause_argument(
                        Some(quantifier.span),
                        "Quantifier upper bound cannot be smaller than the lower bound",
                    ));
                }
                Ok((lower, upper))
            }
        }
    }

    fn resolve_quantifier_bound(&mut self, bound: &ast::Expr, scope: &Scope) -> Result<r::Expr> {
        let resolved = self.resolve_expr_in_clause("MATCH_RECOGNIZE pattern", bound, scope)?;
        if !matches!(
            resolved,
            r::Expr::Literal {
                value: r::Value::Int64(0..),
                ..
            } | r::Expr::Parameter {
                ty: Type::Int64,
                ..
            }
        ) {
            return Err(Error::invalid_clause_argument(
                Some(bound.span()),
                "MATCH_RECOGNIZE quantifier bound expects a non-negative integer literal or parameter",
            ));
        }
        Ok(resolved)
    }
}

/// The DEFINE list's pattern variables, by case-folded name.
fn pattern_variable_names(clause: &ast::MatchRecognizeClause) -> Result<FastMap<String, String>> {
    let mut definitions = FastMap::<String, String>::default();
    for definition in &clause.definitions {
        let ast::SelectColumn::Expr {
            alias: Some(alias), ..
        } = definition
        else {
            unreachable!("the MATCH_RECOGNIZE grammar requires a DEFINE alias");
        };
        let name = alias.name.name.clone();
        let folded = name.to_lower();
        if definitions.insert(folded, name).is_some() {
            return Err(Error::duplicate_name(
                Some(alias.span),
                format!(
                    "Pattern variable `{}` is defined multiple times",
                    alias.name.name
                ),
            ));
        }
    }
    Ok(definitions)
}

/// The MEASURES aggregation's input and aggregates.
fn measure_aggregates(aggregated: r::Scan) -> (r::ScanSpine, Vec<r::ComputedColumn>) {
    match aggregated {
        r::Scan::Aggregate(aggregate) => {
            let r::AggregateScan { input, base, .. } = *aggregate;
            let r::AggregateBase {
                group_by_list,
                aggregate_list,
                grouping_set_list,
                grouping_call_list,
                column_list: _,
            } = base;
            debug_assert!(group_by_list.is_empty());
            debug_assert!(grouping_set_list.is_empty());
            debug_assert!(
                grouping_call_list.is_empty(),
                "MEASURES has no GROUP BY to rewrite GROUPING against"
            );
            (input, aggregate_list)
        }
        input => (r::ScanSpine::new(input), Vec::new()),
    }
}

/// Groups the MEASURES aggregates by the pattern variable each ranges over,
/// the all-rows group first.
fn measure_groups(
    aggregate_spans: &[Span],
    aggregate_list: Vec<r::ComputedColumn>,
    pattern_variable_by_aggregate: &FastMap<Span, Option<String>>,
) -> Vec<r::MeasureGroup> {
    debug_assert_eq!(aggregate_spans.len(), aggregate_list.len());
    let mut measure_groups = Vec::<r::MeasureGroup>::new();
    for (span, aggregate) in aggregate_spans.iter().zip(aggregate_list) {
        let variable = pattern_variable_by_aggregate
            .get(span)
            .cloned()
            .expect("every MEASURES aggregate is noted when it is hoisted");
        if let Some(group) = measure_groups
            .iter_mut()
            .find(|group| group.pattern_variable_ref == variable)
        {
            group.aggregate_list.push(aggregate);
        } else {
            measure_groups.push(r::MeasureGroup {
                pattern_variable_ref: variable,
                aggregate_list: vec![aggregate],
            });
        }
    }
    stable_sort::sort_by(&mut measure_groups, |left, right| {
        left.pattern_variable_ref.cmp(&right.pattern_variable_ref)
    });
    measure_groups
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
                    Arc::from,
                )
            })
            .collect()
    })
}

fn not_directly_in_measures(name: &str, at: Span) -> Error {
    Error::invalid_clause(
        Some(at),
        format!(
            "{} must be called directly from the MEASURES clause, not from a subquery",
            name.to_upper()
        ),
    )
}

fn no_matching_signature_for(name: &str, span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        format!("No matching signature for function {}", name.to_upper()),
    )
}

#[cfg(test)]
mod tests {
    use crate::analyzer::statement::resolve;
    use crate::analyzer::{AnalyzeOptions, Analyzer};
    use crate::catalog::SimpleCatalog;

    fn state_left_behind_by(sql: &str) -> (String, bool) {
        let stmt =
            crate::parse(sql).expect("the rejections below are the analyzer's, not the parser's");
        let catalog = SimpleCatalog::new();
        let analyze_options = AnalyzeOptions::default();
        let mut analyzer = Analyzer::new(
            &catalog,
            sql,
            crate::ast::visit::Node::Statement(&stmt),
            &analyze_options,
        );
        let error = resolve(&mut analyzer, &stmt).expect_err("the statement is rejected");
        (
            error.message().to_string(),
            analyzer.match_recognize.state.is_some(),
        )
    }

    #[test]
    fn a_rejected_match_recognize_hands_its_state_slot_back() {
        for (sql, message) in [
            (
                "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES 1 AS m PATTERN (a) DEFINE a AS TRUE, b AS FALSE)",
                "Pattern variable `b` is defined but not used in the pattern",
            ),
            (
                "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES 1 AS m PATTERN (a) DEFINE a AS x)",
                "MATCH_RECOGNIZE DEFINE predicate should return type BOOL, but returns INT64",
            ),
            (
                "SELECT m FROM (SELECT 1 AS x) MATCH_RECOGNIZE(ORDER BY x MEASURES zzz AS m PATTERN (a) DEFINE a AS TRUE)",
                "Unrecognized name: zzz",
            ),
        ] {
            let (raised, leaked) = state_left_behind_by(sql);
            assert_eq!(raised, message, "`{sql}`");
            assert!(
                !leaked,
                "`{sql}` left its state in `Analyzer::match_recognize` after being rejected. \
                 No shipped path notices, because an analysis error drops the analyzer — which \
                 is why this is checked here: anything resolving under a state nobody put there \
                 would read PREV, MATCH_NUMBER and pattern-variable columns as though a \
                 MATCH_RECOGNIZE were still open.",
            );
        }
    }
}
