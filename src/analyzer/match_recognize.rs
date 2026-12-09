use super::expr::name::implicit_field_name;
use super::scope::{NameList, RangeVariable};
use super::{AnalyticContext, Analyzer, ExprContext, NamedColumn, Scope};
use crate::ascii::lower;
use crate::ast;
use crate::ast::visit::{Node, Visitable};
use crate::error::{Error, Result, Span};
use crate::function::BuiltinFunction;
use crate::product::ddl_option::OptionSite;
use crate::resolved as r;
use crate::types::Type;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

const MATCH_RECOGNIZE_PRODUCER: &str = "$match_recognize";
const ANALYTIC_PRODUCER: &str = "$analytic";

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
    rejections: Vec<CorrelatedAccessRejection>,
}

pub(super) struct EnclosingMatchRecognize {
    state: Option<Box<MatchRecognizeState>>,
    subquery: Option<MatchRecognizeSubquery>,
    pushed_a_rejection: bool,
}

#[derive(Clone)]
struct MatchRecognizeSubquery {
    phase: MatchRecognizePhase,
    rejects_correlated_access: bool,
}

struct CorrelatedAccessRejection {
    phase: MatchRecognizePhase,
    input_column_ids: Rc<HashSet<usize>>,
}

fn correlated_access(phase: MatchRecognizePhase, at: Span) -> Error {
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
    match_number_column: Option<r::ResolvedColumn>,
    match_row_number_column: Option<r::ResolvedColumn>,
    classifier_column: Option<r::ResolvedColumn>,
    definitions: Rc<HashMap<String, String>>,
    input_column_ids: Rc<HashSet<usize>>,
    navigation_depth: usize,
    aggregate_depth: usize,
    aggregate_range: Option<ColumnRange>,
    pattern_variable_by_aggregate: HashMap<Span, Option<String>>,
    post_grouping_depth: Option<usize>,
    analytic_calls: Vec<r::ComputedColumn>,
    used_match_number: bool,
    used_match_row_number: bool,
    used_classifier: bool,
}

impl MatchRecognizeState {
    fn new(definitions: Rc<HashMap<String, String>>, input_scope: &Scope) -> Self {
        MatchRecognizeState {
            phase: MatchRecognizePhase::Define,
            match_number_column: None,
            match_row_number_column: None,
            classifier_column: None,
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
            navigation_depth: 0,
            aggregate_depth: 0,
            aggregate_range: None,
            pattern_variable_by_aggregate: HashMap::new(),
            post_grouping_depth: None,
            analytic_calls: Vec::new(),
            used_match_number: false,
            used_match_row_number: false,
            used_classifier: false,
        }
    }
}

#[derive(Clone)]
enum ColumnRange {
    AllInputRows,
    PatternVariable(String),
}

impl ColumnRange {
    fn is(&self, other: &ColumnRange) -> bool {
        match (self, other) {
            (ColumnRange::AllInputRows, ColumnRange::AllInputRows) => true,
            (ColumnRange::PatternVariable(held), ColumnRange::PatternVariable(name)) => {
                held.eq_ignore_ascii_case(name)
            }
            _ => false,
        }
    }

    fn described(&self) -> String {
        match self {
            ColumnRange::AllInputRows => "all input rows".to_owned(),
            ColumnRange::PatternVariable(name) => format!("pattern variable {name}"),
        }
    }
}

/// A MATCH_RECOGNIZE function written as an ordinary call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpecialCall {
    Prev,
    Next,
    MatchNumber,
    MatchRowNumber,
    Classifier,
}

impl SpecialCall {
    fn of(name: &str) -> Option<Self> {
        [
            ("prev", SpecialCall::Prev),
            ("next", SpecialCall::Next),
            ("match_number", SpecialCall::MatchNumber),
            ("match_row_number", SpecialCall::MatchRowNumber),
            ("classifier", SpecialCall::Classifier),
        ]
        .into_iter()
        .find_map(|(spelling, call)| name.eq_ignore_ascii_case(spelling).then_some(call))
    }

    fn is_navigation(self) -> bool {
        matches!(self, SpecialCall::Prev | SpecialCall::Next)
    }
}

impl MatchRecognizeContext {
    pub(super) fn enter_subquery(&mut self) -> EnclosingMatchRecognize {
        let state = self.state.take();
        let subquery = self.subquery.clone();
        let mut pushed_a_rejection = false;
        if let Some(state) = &state {
            let rejects_correlated_access =
                state.phase == MatchRecognizePhase::Define || state.aggregate_depth > 0;
            self.subquery = Some(MatchRecognizeSubquery {
                phase: state.phase,
                rejects_correlated_access,
            });
            if rejects_correlated_access {
                self.rejections.push(CorrelatedAccessRejection {
                    phase: state.phase,
                    input_column_ids: Rc::clone(&state.input_column_ids),
                });
                pushed_a_rejection = true;
            }
        }
        EnclosingMatchRecognize {
            state,
            subquery,
            pushed_a_rejection,
        }
    }

    fn enter_clause(&mut self) -> EnclosingMatchRecognize {
        EnclosingMatchRecognize {
            state: self.state.take(),
            subquery: self.subquery.take(),
            pushed_a_rejection: false,
        }
    }

    pub(super) fn leave(&mut self, enclosing: EnclosingMatchRecognize) {
        self.state = enclosing.state;
        self.subquery = enclosing.subquery;
        if enclosing.pushed_a_rejection {
            self.rejections.pop();
        }
    }

    pub(super) fn begin_aggregate_call(&mut self) {
        if let Some(state) = self.state.as_mut()
            && state.aggregate_depth == 0
        {
            state.aggregate_range = None;
        }
    }

    pub(super) fn enter_aggregate_arguments(&mut self) -> Option<usize> {
        self.state.as_mut().map(|state| {
            state.aggregate_depth += 1;
            state.aggregate_depth - 1
        })
    }

    pub(super) fn leave_aggregate_arguments(&mut self, previous: Option<usize>) {
        if let (Some(state), Some(previous)) = (&mut self.state, previous) {
            state.aggregate_depth = previous;
        }
    }

    pub(super) fn enter_post_grouping(&mut self) -> Option<Option<usize>> {
        self.state
            .as_mut()
            .map(|state| state.post_grouping_depth.replace(state.aggregate_depth))
    }

    pub(super) fn leave_post_grouping(&mut self, previous: Option<Option<usize>>) {
        if let (Some(state), Some(previous)) = (&mut self.state, previous) {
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

    /// The column MATCH_NUMBER, MATCH_ROW_NUMBER or CLASSIFIER reads in MEASURES.
    fn match_state_column(
        &mut self,
        special: SpecialCall,
        name: &str,
        span: Span,
        at: Span,
    ) -> Result<r::ResolvedColumn> {
        let state = self
            .state
            .as_mut()
            .expect("only MEASURES, which hold a state, reach match state");
        if state.post_grouping_depth == Some(state.aggregate_depth) {
            return Err(Error::invalid_clause(
                Some(at),
                format!(
                    "{} must be called directly from the MEASURES clause, not from a subquery",
                    name.to_ascii_uppercase()
                ),
            ));
        }
        let column = match special {
            SpecialCall::MatchNumber => {
                state.used_match_number = true;
                &state.match_number_column
            }
            SpecialCall::MatchRowNumber => {
                if state.aggregate_depth == 0 {
                    return Err(Error::invalid_clause(
                        Some(span),
                        "Function MATCH_ROW_NUMBER must be aggregated",
                    ));
                }
                state.used_match_row_number = true;
                &state.match_row_number_column
            }
            SpecialCall::Classifier => {
                if state.aggregate_depth == 0 {
                    return Err(Error::invalid_clause(
                        Some(span),
                        "Function CLASSIFIER must be aggregated",
                    ));
                }
                state.used_classifier = true;
                &state.classifier_column
            }
            SpecialCall::Prev | SpecialCall::Next => {
                unreachable!("PREV and NEXT resolve to analytic calls")
            }
        };
        Ok(column
            .clone()
            .expect("state columns are installed before MEASURES"))
    }

    pub(super) fn first_last_order(&mut self, name: &str, span: Span) -> Result<r::ResolvedColumn> {
        let state = self
            .state
            .as_mut()
            .filter(|state| state.phase == MatchRecognizePhase::Measures)
            .ok_or_else(|| {
                Error::invalid_clause(
                    Some(span),
                    format!(
                        "aggregate function {} can only be used inside a MATCH_RECOGNIZE's MEASURES clause",
                        name.to_ascii_uppercase()
                    ),
                )
            })?;
        state.used_match_row_number = true;
        Ok(state
            .match_row_number_column
            .clone()
            .expect("state columns are installed before MEASURES"))
    }
}

impl Analyzer<'_> {
    pub(super) fn note_measures_column_access(
        &mut self,
        pattern_variable: Option<&str>,
        column: &r::ResolvedColumn,
        at: Span,
    ) -> Result<()> {
        if let Some(rejection) = self
            .match_recognize
            .rejections
            .iter()
            .find(|rejection| rejection.input_column_ids.contains(&column.id))
        {
            return Err(correlated_access(rejection.phase, at));
        }
        let Some(state) = self.match_recognize.state.as_mut() else {
            return Ok(());
        };
        if state.phase != MatchRecognizePhase::Measures || state.aggregate_depth == 0 {
            return Ok(());
        }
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
            Some(held) if held.is(&range) => Ok(()),
            Some(held) => Err(Error::invalid_clause(
                Some(at),
                format!(
                    "Column access ranges over {} in an expression that already ranges over a {}",
                    range.described(),
                    held.described()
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
            [qualifier, simple] if qualifier.name.eq_ignore_ascii_case("safe") => {
                (true, simple.name.as_str())
            }
            _ => return Ok(None),
        };
        let Some(special) = SpecialCall::of(simple) else {
            return Ok(None);
        };
        if safe {
            return Err(Error::invalid_clause_argument(
                Some(*span),
                format!(
                    "Function {} does not support SAFE error mode",
                    simple.to_ascii_uppercase()
                ),
            ));
        }
        let phase = self.match_recognize.state.as_ref().map(|state| state.phase);
        let at = super::expr::call_error_span(chained_base.as_deref(), name, *span);
        if special.is_navigation() && phase != Some(MatchRecognizePhase::Define) {
            return Err(Error::invalid_clause(
                Some(at),
                format!(
                    "function {} must be directly inside a MATCH_RECOGNIZE's DEFINE clause, \
                     without any enclosing subquery",
                    simple.to_ascii_uppercase()
                ),
            ));
        }
        if !special.is_navigation() && phase != Some(MatchRecognizePhase::Measures) {
            return Err(Error::invalid_clause(
                Some(at),
                if self
                    .match_recognize
                    .subquery
                    .as_ref()
                    .is_some_and(|subquery| subquery.phase == MatchRecognizePhase::Measures)
                {
                    format!(
                        "{} must be called directly from the MEASURES clause, not from a subquery",
                        simple.to_ascii_uppercase()
                    )
                } else {
                    format!(
                        "function {} can only be used inside a MATCH_RECOGNIZE's MEASURES clause",
                        simple.to_ascii_uppercase()
                    )
                },
            ));
        }
        if *distinct {
            return Err(super::functions::distinct_on_non_aggregate(simple, *span));
        }
        if let Some(modifiers) = modifiers.as_deref()
            && let Some(err) = super::expr::argument_modifier_on_scalar_call(modifiers)
        {
            return Err(err);
        }
        if modifiers.is_some() || hint.is_some() || chained_base.is_some() {
            return Err(Error::unsupported(format!(
                "`IGNORE NULLS` / `RESPECT NULLS`, `WITH REPORT`, a hint or a chained base on \
                 {}, which upstream resolves as the ordinary scalar function it is",
                simple.to_ascii_uppercase()
            )));
        }
        if special.is_navigation() {
            return self
                .resolve_navigation_call(special, simple, args, *span, scope)
                .map(Some);
        }
        if !args.is_empty() {
            return Err(no_matching_signature_for(simple, *span));
        }
        self.match_recognize
            .match_state_column(special, simple, *span, at)
            .map(|column| Some(r::Expr::local_column_ref(column)))
    }

    /// Resolves PREV or NEXT in a DEFINE predicate to a reference to the LAG or
    /// LEAD call the clause's window computes.
    fn resolve_navigation_call(
        &mut self,
        special: SpecialCall,
        name: &str,
        args: &[ast::Expr],
        span: Span,
        scope: &Scope,
    ) -> Result<r::Expr> {
        let state = self
            .match_recognize
            .state
            .as_ref()
            .expect("only DEFINE predicates, which hold a state, reach navigation");
        if state.navigation_depth > 0 {
            return Err(Error::invalid_clause(
                Some(span),
                format!(
                    "function {} cannot be nested in another PREV() or NEXT() call",
                    name.to_ascii_uppercase()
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
                format!(
                    "{} cannot reference a pattern variable",
                    name.to_ascii_uppercase()
                ),
            ));
        }
        self.match_recognize
            .state
            .as_mut()
            .expect("state checked above")
            .navigation_depth += 1;
        let resolved = args
            .iter()
            .map(|arg| self.resolve_expr(arg, scope))
            .collect::<Result<Vec<_>>>();
        self.match_recognize
            .state
            .as_mut()
            .expect("state survives expression resolution")
            .navigation_depth -= 1;
        let resolved = resolved?;
        let replacement = if special == SpecialCall::Next {
            BuiltinFunction::Lead
        } else {
            BuiltinFunction::Lag
        };
        let matched = super::functions::match_analytic_call(
            super::functions::Call {
                function: replacement,
                written_name: replacement.name(),
                args: resolved,
                arg_span: &|index| args.get(index).map(ast::Expr::span),
                span,
                env: self.fold_env(),
                input: super::functions::CallInput::WRITTEN,
            },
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
        let ordinal = self
            .match_recognize
            .state
            .as_ref()
            .expect("state survives function matching")
            .analytic_calls
            .len()
            + 1;
        let column =
            self.new_column_for_expr(ANALYTIC_PRODUCER, format!("$analytic{ordinal}"), &call);
        self.match_recognize
            .state
            .as_mut()
            .expect("state survives column allocation")
            .analytic_calls
            .push(r::ComputedColumn {
                column: column.clone(),
                expr: call,
            });
        Ok(r::Expr::local_column_ref(column))
    }

    pub(super) fn reject_enclosing_range_variable(
        &self,
        range_var: &RangeVariable,
        at: Span,
    ) -> Result<()> {
        match self.match_recognize.rejections.iter().find(|rejection| {
            range_var
                .columns
                .iter()
                .chain(range_var.pseudo_columns.iter())
                .any(|named| rejection.input_column_ids.contains(&named.column.id))
        }) {
            Some(rejection) => Err(correlated_access(rejection.phase, at)),
            None => Ok(()),
        }
    }

    pub(super) fn pattern_variable_columns_are_reachable(&self) -> bool {
        self.match_recognize.state.as_ref().is_some_and(|state| {
            state.phase == MatchRecognizePhase::Measures && state.aggregate_depth > 0
        })
    }

    pub(super) fn unreachable_pattern_variable(&self, at: Span) -> Error {
        match &self.match_recognize.subquery {
            Some(subquery) if self.match_recognize.state.is_none() => {
                if subquery.rejects_correlated_access {
                    return correlated_access(subquery.phase, at);
                }
                Error::invalid_clause(
                    Some(at),
                    "Pattern variables can only be referenced in the same MATCH_RECOGNIZE clause \
                     defining them directly without subqueries",
                )
            }
            _ => {
                Error::invalid_clause(Some(at), "Cannot access columns through pattern variables.")
            }
        }
    }

    fn resolve_match_recognize_options(
        &mut self,
        list: Option<&ast::OptionsList>,
    ) -> Result<Vec<r::ResolvedOption>> {
        let Some(list) = list else {
            return Ok(Vec::new());
        };
        let options = self.resolve_options_list(Some(list), Some(OptionSite::MatchRecognize))?;
        assert_eq!(
            options.len(),
            list.entries.len(),
            "upstream's own loop reads each resolved option's recorded parse location, which this \
             port does not carry, so the position each sentence below anchors on is recovered by \
             pairing the resolved list with the written entries. That pairing is a claim that the \
             funnel is one-resolved-option-per-written-entry. Upstream's grammar already has a \
             form that would break it — `OPTIONS(FROM <struct>)`, which expands one entry into \
             one option per field and is gated off for BigQuery today — and if it ever lands, \
             zipping would silently stop checking the tail of the list, which is a wrong accept. \
             Fail here instead.",
        );
        let mut seen = false;
        for (entry, option) in list.entries.iter().zip(&options) {
            let at = Some(entry.name.span);
            if !option.name.eq_ignore_ascii_case("use_longest_match") {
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
        mut scope: Scope,
        group: &mut r::AnalyticFunctionGroup,
        names: &[Arc<str>],
        computed_by_the_window: &HashSet<usize>,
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
                "$partitionby",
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
        let overridden = |candidate: &str| {
            names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(candidate))
        };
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
        scope.columns = Rc::new(NameList::new(overriding.chain(kept).collect()));
        scope.range_vars = Rc::new(
            scope
                .range_vars
                .iter()
                .filter(|range| !overridden(&range.name))
                .cloned()
                .collect(),
        );
        scope.pseudo_columns = super::scope::shared_names(
            scope
                .pseudo_columns
                .iter()
                .filter(|named| !overridden(&named.name))
                .cloned()
                .collect(),
        );
        (input, scope)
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
        let input_columns: HashSet<usize> =
            input.column_list().iter().map(|column| column.id).collect();
        let (input, mut window_group) = self.resolve_match_recognize_window(
            input,
            clause.partition_by.as_ref(),
            &clause.order_by,
            &input_scope,
        )?;
        let computed_by_the_window: HashSet<usize> = input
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

        let mut referenced = HashSet::new();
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
        let match_number_column =
            self.new_column(MATCH_RECOGNIZE_PRODUCER, "$match_number", Type::Int64);
        let match_row_number_column =
            self.new_column(MATCH_RECOGNIZE_PRODUCER, "$match_row_number", Type::Int64);
        let classifier_column =
            self.new_column(MATCH_RECOGNIZE_PRODUCER, "$classifier", Type::String);
        {
            let state = self
                .match_recognize
                .state
                .as_mut()
                .expect("MATCH_RECOGNIZE state is installed");
            state.phase = MatchRecognizePhase::Measures;
            state.match_number_column = Some(match_number_column.clone());
            state.match_row_number_column = Some(match_row_number_column.clone());
            state.classifier_column = Some(classifier_column.clone());
        }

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
        let mut state = self
            .match_recognize
            .state
            .take()
            .expect("MATCH_RECOGNIZE state is installed");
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
        if state.used_match_number {
            inner_column_list.push(match_number_column.clone());
        }
        if state.used_match_row_number {
            inner_column_list.push(match_row_number_column.clone());
        }
        if state.used_classifier {
            inner_column_list.push(classifier_column.clone());
        }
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
        referenced: &HashSet<String>,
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
            let resolved = self.in_context(
                ExprContext::clause("MATCH_RECOGNIZE DEFINE predicate"),
                |analyzer| analyzer.resolve_expr(expr, pattern_scope),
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
                    top_level_expr: Some(expr.unparenthesized().span()),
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
        definitions: &HashMap<String, String>,
        referenced: &mut HashSet<String>,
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
                    self.resolve_pattern_quantifier(quantifier, &Scope::empty())?;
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
        let resolved = self
            .in_context(ExprContext::clause("MATCH_RECOGNIZE pattern"), |analyzer| {
                analyzer.resolve_expr(bound, scope)
            })?;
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
fn pattern_variable_names(clause: &ast::MatchRecognizeClause) -> Result<HashMap<String, String>> {
    let mut definitions = HashMap::<String, String>::new();
    for definition in &clause.definitions {
        let ast::SelectColumn::Expr {
            alias: Some(alias), ..
        } = definition
        else {
            unreachable!("the MATCH_RECOGNIZE grammar requires a DEFINE alias");
        };
        let name = alias.name.name.clone();
        let folded = name.to_ascii_lowercase();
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
    pattern_variable_by_aggregate: &HashMap<Span, Option<String>>,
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
    measure_groups
        .sort_unstable_by(|left, right| left.pattern_variable_ref.cmp(&right.pattern_variable_ref));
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

fn no_matching_signature_for(name: &str, span: Span) -> Error {
    Error::invalid_clause_argument(
        Some(span),
        format!(
            "No matching signature for function {}",
            name.to_ascii_uppercase()
        ),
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
