use crate::analysis::DeprecationKind;
use crate::analyzer::functions::array_element_collation;
use crate::analyzer::scope::{NameList, SharedNames};
use crate::analyzer::{Analyzer, ExprContext, Lookup, NamedColumn, RangeVariable, Scope};
use crate::ast;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;

pub(super) struct ArrayJoin<'a> {
    pub(super) input: (r::Scan, Scope),
    pub(super) condition: Option<&'a ast::JoinCondition>,
    pub(super) is_outer: bool,
    pub(super) hint_list: Vec<r::ResolvedOption>,
}

#[derive(Clone, Copy)]
pub(super) enum ArraySource<'a> {
    Unnest(&'a ast::UnnestExpression),
    FieldPath(&'a ast::PathExpression),
}

impl ArraySource<'_> {
    pub(super) fn error_label(self) -> String {
        match self {
            ArraySource::Unnest(_) => "UNNEST expression".to_string(),
            ArraySource::FieldPath(path) => path.to_sql(),
        }
    }
}

impl Analyzer<'_> {
    pub(super) fn array_operand<'a>(
        &self,
        te: &'a ast::TableExpr,
        scope: &Scope,
    ) -> Option<ArraySource<'a>> {
        let ast::TableExpr::Path(tp) = te else {
            return None;
        };
        match &tp.base {
            ast::TablePathBase::Unnest(unnest) => Some(ArraySource::Unnest(unnest)),
            ast::TablePathBase::Path(path) => self
                .path_starts_from_preceding_scan(path, scope)
                .then_some(ArraySource::FieldPath(path)),
            ast::TablePathBase::StringLiteral(_) => None,
        }
    }

    pub(super) fn path_starts_from_preceding_scan(
        &self,
        path: &ast::PathExpression,
        scope: &Scope,
    ) -> bool {
        if path.names.len() < 2 {
            return false;
        }
        let head = &path.names[0].name;
        scope.has_name(head)
            || self
                .correlation
                .as_deref()
                .is_some_and(|outer| outer.has_name(head))
    }

    pub(super) fn resolve_array_scan(
        &mut self,
        tp: &ast::TablePathExpression,
        source: ArraySource<'_>,
        join: Option<ArrayJoin<'_>>,
        outer_scope: &Scope,
    ) -> Result<(r::Scan, Scope)> {
        let mut hint_list = match &join {
            Some(join) => join.hint_list.clone(),
            None => Vec::new(),
        };
        hint_list.extend(self.resolve_hint(tp.hint.as_deref())?);
        if let Some(clause) = &tp.for_system_time {
            return Err(Error::invalid_clause(
                Some(clause.span),
                if join.is_some() {
                    "FOR SYSTEM TIME is not allowed with array scan"
                } else {
                    "FOR SYSTEM_TIME AS OF is not allowed with array scans"
                },
            ));
        }
        if let Some(clause) = tp.pivot.as_deref() {
            let name = match clause {
                ast::PivotOrUnpivot::Pivot(_) => "PIVOT",
                ast::PivotOrUnpivot::Unpivot(_) => "UNPIVOT",
            };
            if join.is_none() {
                return Err(Error::invalid_clause(
                    Some(clause.span()),
                    format!("{name} is not allowed with array scans"),
                ));
            }
            // BigQuery, like upstream without DISALLOW_PIVOT_AND_UNPIVOT_ON_ARRAY_SCANS,
            // drops the clause, alias included, from an array scan joined to earlier tables
            // without resolving it.
            self.add_deprecation_warning(
                clause.span(),
                DeprecationKind::PivotOrUnpivotOnArrayScan,
                &format!("{name} is not allowed with array scans. This will become an error"),
            );
        }
        if let Some(op) = tp.postfix.first() {
            return match op {
                ast::PostfixTableOperator::Sample(_) => Err(Error::invalid_clause(
                    Some(op.span()),
                    "TABLESAMPLE is not allowed with array scans",
                )),
                ast::PostfixTableOperator::MatchRecognize(_) => Err(Error::invalid_clause(
                    Some(op.span()),
                    "MATCH_RECOGNIZE is not allowed with array scans",
                )),
            };
        }

        let array = match source {
            ArraySource::Unnest(unnest) => {
                self.validate_unnest_arity(unnest)?;
                let arg = &unnest.args[0];
                self.in_context(ExprContext::clause(UNNEST_CLAUSE), |analyzer| {
                    analyzer.resolve_expr(&arg.expr, outer_scope)
                })?
            }
            ArraySource::FieldPath(path) => {
                reject_array_path_with_invalid_head(path, outer_scope)?;
                self.in_context(ExprContext::clause(FROM_CLAUSE), |analyzer| {
                    analyzer.resolve_path(path, outer_scope)
                })?
            }
        };
        let Type::Array(element_type) = array.ty().clone() else {
            let ty = array.ty().short_type_name();
            let (at, message) = match source {
                ArraySource::Unnest(unnest) => (
                    unnest.args[0].expr.span(),
                    format!(
                        "Values referenced in UNNEST must be arrays. UNNEST contains expression \
                         of type {ty}"
                    ),
                ),
                ArraySource::FieldPath(path) => (
                    path.span,
                    format!(
                        "Values referenced in FROM clause must be arrays. {} has type {ty}",
                        path.to_sql()
                    ),
                ),
            };
            return Err(Error::type_mismatch(Some(at), message));
        };
        if matches!(*element_type, Type::Array(_)) {
            return Err(Error::unsupported(
                "UNNEST of a nested array (upstream wraps the argument in a ResolvedFlatten \
                 carrying an unwrap depth, which is not modelled)",
            ));
        }

        let (element_alias, element_at) = match (&tp.alias, source) {
            (Some(alias), _) => (alias.name.name.clone(), alias.span),
            (None, ArraySource::FieldPath(path)) => (
                path.names
                    .last()
                    .expect("the grammar gives a path expression at least one name")
                    .name
                    .clone(),
                tp.span,
            ),
            (None, ArraySource::Unnest(_)) => (self.new_unnest_alias(), tp.span),
        };
        let element = self.new_column_with_collation(
            ARRAY_PRODUCER,
            element_alias.clone(),
            (*element_type).clone(),
            array_element_collation(array.value_collation()),
        );

        let offset = tp.with_offset.as_ref().map(|wo| {
            let (name, at) = match &wo.alias {
                Some(alias) => (alias.name.name.clone(), alias.span),
                None => (OFFSET_ALIAS.to_string(), wo.span),
            };
            (
                self.new_column(ARRAY_OFFSET_PRODUCER, name.clone(), Type::Int64),
                name,
                at,
            )
        });

        let mut scope = match join.as_ref().map(|j| &j.input) {
            Some((_, left_scope)) => left_scope.clone(),
            None => Scope::empty(),
        };
        let mut right_scope = Scope::empty();
        let condition = join.as_ref().and_then(|join| join.condition);
        let produced_into = if matches!(condition, Some(ast::JoinCondition::Using { .. })) {
            &mut right_scope
        } else {
            &mut scope
        };
        add_value_table_column(produced_into, &element_alias, &element, element_at)?;
        if let Some((column, name, at)) = &offset {
            add_value_table_column(produced_into, name, column, *at)?;
        }
        let mut scope = scope.correlated_by(self.correlation.clone());

        let is_outer = join.as_ref().is_some_and(|join| join.is_outer);
        let input = join.map(|join| join.input.0);
        let (join_expr, using_fields) = match condition {
            Some(ast::JoinCondition::Using { columns, span }) => {
                let (using_scope, condition, left_fields) =
                    self.resolve_array_using(columns, *span, scope, right_scope)?;
                scope = using_scope;
                (Some(condition), left_fields)
            }
            Some(ast::JoinCondition::On { expr, .. }) => (
                Some(self.resolve_array_join_condition(expr, &scope)?),
                Vec::new(),
            ),
            None => (None, Vec::new()),
        };

        let mut column_list: Vec<r::ResolvedColumn> = input
            .as_ref()
            .map_or_else(Vec::new, |scan| scan.column_list().to_vec());
        column_list.push(element.clone());
        column_list.extend(offset.as_ref().map(|(c, ..)| c.clone()));
        column_list.extend(using_fields.iter().map(|field| field.column.clone()));
        let input = input.map(|scan| r::ScanSpine::new(super::wrap_in_project(scan, using_fields)));

        let scan = r::Scan::Array(Box::new(r::ArrayScan {
            hint_list,
            input,
            array_expr_list: vec![array],
            element_column_list: vec![element],
            array_offset_column: offset.map(|(c, ..)| c),
            join_expr,
            is_outer,
            column_list,
        }));
        self.resolve_postfix_table_operators(&tp.postfix, scan, scope)
    }

    fn validate_unnest_arity(&self, unnest: &ast::UnnestExpression) -> Result<()> {
        if let Some(second) = unnest.args.get(1) {
            return Err(Error::invalid_clause_argument(
                Some(second.span),
                "The UNNEST operator supports exactly one argument",
            ));
        }
        if let Some(alias) = unnest.args[0].alias.as_ref() {
            return Err(Error::invalid_clause_argument(
                Some(alias.span),
                "Argument alias is not supported in the UNNEST operator",
            ));
        }
        if let Some(mode) = &unnest.array_zip_mode {
            return Err(Error::analysis_of(
                AnalysisKind::FeatureNotEnabled,
                Some(mode.span()),
                "Argument `mode` is not supported",
            ));
        }
        Ok(())
    }

    fn resolve_array_join_condition(&mut self, expr: &ast::Expr, scope: &Scope) -> Result<r::Expr> {
        let resolved = self.in_context(ExprContext::clause(ARRAY_ON_CLAUSE), |analyzer| {
            analyzer.resolve_expr(expr, scope)
        })?;
        self.coerce_to_bool(resolved, "JOIN ON clause", expr.span())
    }
}

fn reject_array_path_with_invalid_head(path: &ast::PathExpression, scope: &Scope) -> Result<()> {
    let head = &path.names[0].name;
    if scope.range_var(head).is_some() {
        return Ok(());
    }
    let (kind, message) = match scope.lookup_unqualified(head) {
        Lookup::ExplicitColumn(_) | Lookup::AccessError(_) | Lookup::NotFound => return Ok(()),
        Lookup::ImplicitColumn(_) => (
            AnalysisKind::InvalidClause,
            format!(
                "Aliases referenced in the from clause must refer to preceding scans, and cannot \
                 refer to columns on those scans. {head} refers to a column and must be qualified \
                 with a table name."
            ),
        ),
        Lookup::FieldOf(_) => (
            AnalysisKind::InvalidClause,
            format!(
                "Aliases referenced in the from clause must refer to preceding scans, and cannot \
                 refer to columns or fields on those scans. {head} refers to a field and must be \
                 qualified with a table name."
            ),
        ),
        Lookup::Ambiguous => (
            AnalysisKind::NameAmbiguous,
            format!(
                "{head} ambiguously references multiple columns in previous FROM clause tables"
            ),
        ),
    };
    Err(Error::analysis_of(kind, Some(path.span), message))
}

const UNNEST_CLAUSE: &str = "UNNEST";

pub(super) const FROM_CLAUSE: &str = "FROM clause";

const ARRAY_ON_CLAUSE: &str = "ON clause";

const ARRAY_PRODUCER: &str = "$array";

const ARRAY_OFFSET_PRODUCER: &str = "$array_offset";

const OFFSET_ALIAS: &str = "offset";

pub(super) fn add_value_table_column(
    scope: &mut Scope,
    name: &str,
    column: &r::ResolvedColumn,
    at: Span,
) -> Result<()> {
    if scope.local_range_var(name).is_some() {
        return Err(Error::duplicate_name(
            Some(at),
            format!("Duplicate alias {name} found"),
        ));
    }
    let named = NamedColumn::value_table_of(column.clone());
    Rc::make_mut(&mut scope.columns).push(named.clone());
    if !super::is_internal_alias(name) {
        let columns: SharedNames = Rc::new(NameList::new(vec![named]));
        Rc::make_mut(&mut scope.range_vars).push(RangeVariable {
            name: name.to_string(),
            columns,
            pseudo_columns: super::scope::no_columns(),
            value_table: true,
            pattern_variable: false,
        });
    }
    Ok(())
}
