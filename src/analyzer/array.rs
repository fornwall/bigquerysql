use crate::analysis::DeprecationKind;
use crate::analyzer::join::UsingRight;
use crate::analyzer::scope::{no_columns, shared_names};
use crate::analyzer::{Analyzer, Lookup, NamedColumn, RangeVariable, Scope};
use crate::ast;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::Type;
use std::rc::Rc;
use std::sync::Arc;

/// What an array is scanned after.
#[derive(Default)]
pub(super) struct ArrayInput<'a> {
    /// The tables before it, unless the array comes first.
    pub(super) scan: Option<r::Scan>,
    pub(super) scope: Scope,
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

pub(super) fn path_starts_from_preceding_scan(path: &ast::PathExpression, scope: &Scope) -> bool {
    path.names.len() >= 2 && !matches!(scope.lookup(&path.names[0].name), Lookup::NotFound)
}

impl<'a> ArraySource<'a> {
    /// The array that `te` scans after the operands in `scope`, if it scans one.
    pub(super) fn of_operand(te: &'a ast::TableExpr, scope: &Scope) -> Option<Self> {
        let ast::TableExpr::Path(tp) = te else {
            return None;
        };
        match &tp.base {
            ast::TablePathBase::Unnest(unnest) => Some(ArraySource::Unnest(unnest)),
            ast::TablePathBase::Path(path) => {
                path_starts_from_preceding_scan(path, scope).then_some(ArraySource::FieldPath(path))
            }
            ast::TablePathBase::StringLiteral(_) => None,
        }
    }
}

impl Analyzer<'_> {
    fn reject_array_path_with_invalid_head(
        &self,
        path: &ast::PathExpression,
        scope: &Scope,
    ) -> Result<()> {
        let head = &path.names[0].name;
        let found = match scope.lookup(head) {
            Lookup::NotFound => {
                let mut items = self.earlier_select_items(path);
                match (items.next(), items.next()) {
                    (Some(_), Some(_)) => ArrayHead::Ambiguous,
                    (Some(item), None) if !item.has_alias => ArrayHead::Column,
                    _ => return Ok(()),
                }
            }
            Lookup::Variable(_) | Lookup::Alias(_) | Lookup::Range(_) | Lookup::AccessError(_) => {
                return Ok(());
            }
            Lookup::Column(column) if column.is_explicit => return Ok(()),
            Lookup::Column(_) => ArrayHead::Column,
            Lookup::FieldOf(_) => ArrayHead::Field,
            Lookup::Ambiguous => ArrayHead::Ambiguous,
        };
        match found {
            ArrayHead::Column => reject!(
                path.span,
                "Aliases referenced in the from clause must refer to preceding scans, and cannot \
                 refer to columns on those scans. {head} refers to a column and must be qualified \
                 with a table name."
            ),
            ArrayHead::Field => reject!(
                path.span,
                "Aliases referenced in the from clause must refer to preceding scans, and cannot \
                 refer to columns or fields on those scans. {head} refers to a field and must be \
                 qualified with a table name."
            ),
            ArrayHead::Ambiguous => reject!(
                path.span,
                "{head} ambiguously references multiple columns in previous FROM clause tables"
            ),
        }
    }

    pub(super) fn resolve_array_scan(
        &mut self,
        tp: &ast::TablePathExpression,
        source: ArraySource<'_>,
        input: ArrayInput<'_>,
    ) -> Result<(r::Scan, Scope)> {
        let ArrayInput {
            scan: input,
            mut scope,
            condition,
            is_outer,
            mut hint_list,
        } = input;
        hint_list.extend(self.resolve_hint(tp.hint.as_deref())?);
        if let Some(clause) = &tp.for_system_time {
            reject!(
                clause.span,
                "{}",
                if input.is_some() {
                    "FOR SYSTEM_TIME AS OF is not allowed with array scan"
                } else {
                    "FOR SYSTEM_TIME AS OF is not allowed with array scans"
                }
            );
        }
        if let Some(clause) = tp.pivot.as_deref() {
            let name = match clause {
                ast::PivotOrUnpivot::Pivot(_) => "PIVOT",
                ast::PivotOrUnpivot::Unpivot(_) => "UNPIVOT",
            };
            if input.is_none() {
                reject!(clause.span(), "{name} is not allowed with array scans");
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
            let name = match op {
                ast::PostfixTableOperator::Sample(_) => "TABLESAMPLE",
                ast::PostfixTableOperator::MatchRecognize(_) => "MATCH_RECOGNIZE",
            };
            reject!(op.span(), "{name} is not allowed with array scans");
        }

        let array = match source {
            ArraySource::Unnest(unnest) => {
                validate_unnest_arguments(unnest)?;
                self.resolve_expr_in("UNNEST", &unnest.args[0].expr, &scope)?
            }
            ArraySource::FieldPath(path) => {
                self.reject_array_path_with_invalid_head(path, &scope)?;
                self.in_context(FROM_CLAUSE, |analyzer| {
                    analyzer.resolve_path(path, &scope, None)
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
            return Err(Error::type_mismatch(at, message));
        };
        if matches!(*element_type, Type::Array(_)) {
            return Err(Error::unsupported(
                "UNNEST of an array whose elements are arrays",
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
            (None, ArraySource::Unnest(_)) => (self.new_unnest_alias().into(), tp.span),
        };
        let element = self.new_column_with_collation(
            "$array",
            element_alias,
            (*element_type).clone(),
            array.value_collation().child(0).clone(),
        );

        let offset = tp.with_offset.as_ref().map(|wo| {
            let (name, at) = match &wo.alias {
                Some(alias) => (alias.name.name.clone(), alias.span),
                None => ("offset".into(), wo.span),
            };
            (self.new_column("$array_offset", name, Type::Int64), at)
        });

        let mut right_scope = Scope::default();
        let produced_into = if matches!(condition, Some(ast::JoinCondition::Using { .. })) {
            &mut right_scope
        } else {
            &mut scope
        };
        add_value_table_column(produced_into, &element, element_at)?;
        if let Some((column, at)) = &offset {
            add_value_table_column(produced_into, column, *at)?;
        }

        let (join_expr, using_fields) = match condition {
            Some(ast::JoinCondition::Using { columns, span }) => {
                let using =
                    self.resolve_using(columns, scope, right_scope, UsingRight::Array, *span)?;
                scope = using.scope;
                (Some(using.join_expr), using.left_fields)
            }
            Some(ast::JoinCondition::On { expr, .. }) => {
                let resolved = self.resolve_expr_in("ON clause", expr, &scope)?;
                let resolved = self.coerce_to_bool(resolved, "JOIN ON clause", expr.span())?;
                (Some(resolved), Vec::new())
            }
            None => (None, Vec::new()),
        };

        let mut column_list: Vec<r::ResolvedColumn> = input
            .as_ref()
            .map_or_else(Vec::new, |scan| scan.column_list().to_vec());
        column_list.push(element.clone());
        column_list.extend(offset.as_ref().map(|(c, _)| c.clone()));
        column_list.extend(using_fields.iter().map(|field| field.column.clone()));
        let input = input.map(|scan| r::Spine::new(super::wrap_in_project(scan, using_fields)));

        let scan = r::Scan::Array(Box::new(r::ArrayScan {
            hint_list,
            input,
            array_expr: array,
            element_column: element,
            array_offset_column: offset.map(|(c, _)| c),
            join_expr,
            is_outer,
            column_list,
        }));
        Ok((scan, scope))
    }
}

fn validate_unnest_arguments(unnest: &ast::UnnestExpression) -> Result<()> {
    if let Some(second) = unnest.args.get(1) {
        reject!(
            second.span,
            "The UNNEST operator supports exactly one argument"
        );
    }
    if let Some(alias) = unnest.args[0].alias.as_ref() {
        reject!(
            alias.span,
            "Argument alias is not supported in the UNNEST operator"
        );
    }
    if let Some(mode) = &unnest.array_zip_mode {
        reject!(mode.span(), "Argument `mode` is not supported");
    }
    Ok(())
}

/// What the first name of an array path must not be.
enum ArrayHead {
    Column,
    Field,
    Ambiguous,
}

pub(super) const FROM_CLAUSE: &str = "FROM clause";

pub(super) fn add_value_table_column(
    scope: &mut Scope,
    column: &r::ResolvedColumn,
    at: Span,
) -> Result<()> {
    let name = &column.name;
    if scope.range_vars.first(name).is_some() {
        reject!(at, "Duplicate alias {name} found");
    }
    let named = NamedColumn::value_table_of(column.clone());
    Rc::make_mut(&mut scope.columns).push(named.clone());
    if !super::is_internal_alias(name) {
        let columns = shared_names([named]);
        Rc::make_mut(&mut scope.range_vars).push(RangeVariable {
            name: Arc::clone(name),
            columns,
            pseudo_columns: no_columns(),
            value_table: true,
            pattern_variable: false,
        });
    }
    Ok(())
}
