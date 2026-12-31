use super::*;
use crate::analyzer::join::UsingRight;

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

pub(super) fn path_starts_from_preceding_scan(path: &ast::PathExpression, scope: &Scope) -> bool {
    path.names.len() >= 2 && !matches!(scope.lookup(&path.names[0].name), Lookup::NotFound)
}

/// `operand` if it scans an array, after the operands in `scope`.
pub(super) fn array_operand<'a>(
    operand: &'a ast::TableExpr,
    scope: &Scope,
) -> Option<&'a ast::TablePathExpression> {
    let ast::TableExpr::Path(operand) = operand else {
        return None;
    };
    let is_array = match &operand.base {
        ast::TablePathBase::Unnest(_) => true,
        ast::TablePathBase::Path(path) => path_starts_from_preceding_scan(path, scope),
        ast::TablePathBase::StringLiteral(_) => false,
    };
    is_array.then_some(operand)
}

impl Analyzer<'_> {
    fn reject_array_path_with_invalid_head(
        &self,
        path: &ast::PathExpression,
        scope: &Scope,
    ) -> Result<()> {
        let head = &path.names[0].name;
        let refers_to = |kind: &str, unusable: &str| {
            invalid!(
                path.span,
                "Aliases referenced in the from clause must refer to preceding scans, and cannot \
                 refer to {unusable} on those scans. {head} refers to a {kind} and must be \
                 qualified with a table name."
            )
        };
        let ambiguous = || {
            invalid!(
                path.span,
                "{head} ambiguously references multiple columns in previous FROM clause tables"
            )
        };
        match scope.lookup(head) {
            Lookup::NotFound => {
                let mut items = self.earlier_select_items(path);
                match (items.next(), items.next()) {
                    (Some(_), Some(_)) => Err(ambiguous()),
                    (Some(item), None) if !item.has_alias => Err(refers_to("column", "columns")),
                    _ => Ok(()),
                }
            }
            Lookup::Variable(_) | Lookup::Alias(_) | Lookup::Range(_) | Lookup::AccessError(_) => {
                Ok(())
            }
            Lookup::Column(column) if column.is_explicit => Ok(()),
            Lookup::Column(_) => Err(refers_to("column", "columns")),
            Lookup::FieldOf(_) => Err(refers_to("field", "columns or fields")),
            Lookup::Ambiguous => Err(ambiguous()),
        }
    }

    pub(super) fn resolve_array_scan(
        &mut self,
        tp: &ast::TablePathExpression,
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
        // BigQuery, like upstream without DISALLOW_PIVOT_AND_UNPIVOT_ON_ARRAY_SCANS, drops the
        // clause, alias included, from an array scan joined to earlier tables without resolving it.
        if input.is_none()
            && let Some(clause) = tp.pivot.as_deref()
        {
            let name = match clause {
                ast::PivotOrUnpivot::Pivot(_) => "PIVOT",
                ast::PivotOrUnpivot::Unpivot(_) => "UNPIVOT",
            };
            reject!(clause.span(), "{name} is not allowed with array scans");
        }
        if let Some(op) = tp.postfix.first() {
            let name = match op {
                ast::PostfixTableOperator::Sample(_) => "TABLESAMPLE",
                ast::PostfixTableOperator::MatchRecognize(_) => "MATCH_RECOGNIZE",
            };
            reject!(op.span(), "{name} is not allowed with array scans");
        }

        let (array, at, path) = match &tp.base {
            ast::TablePathBase::Unnest(unnest) => {
                validate_unnest_arguments(unnest)?;
                let operand = &unnest.args[0].expr;
                let array = self.resolve_expr_in("UNNEST", operand, &scope)?;
                (array, operand.span(), None)
            }
            ast::TablePathBase::Path(path) => {
                self.reject_array_path_with_invalid_head(path, &scope)?;
                let array = self.in_context(FROM_CLAUSE, |analyzer| {
                    analyzer.resolve_path(path, &scope, None)
                })?;
                (array, path.span, Some(path))
            }
            ast::TablePathBase::StringLiteral(_) => unreachable!("an unsupported table"),
        };
        let Type::Array(element_type) = array.ty().clone() else {
            let problem = match path {
                Some(path) => format!("FROM clause must be arrays. {} has", path.to_sql()),
                None => "UNNEST must be arrays. UNNEST contains expression of".to_owned(),
            };
            let ty = array.ty().short_type_name();
            return Err(mismatch!(at, "Values referenced in {problem} type {ty}"));
        };
        if matches!(*element_type, Type::Array(_)) {
            return Err(Error::unsupported(
                "UNNEST of an array whose elements are arrays",
            ));
        }

        let (element_alias, element_at) = match (&tp.alias, path) {
            (Some(alias), _) => (alias.name.name.clone(), alias.span),
            (None, Some(path)) => (path.names[path.names.len() - 1].name.clone(), tp.span),
            (None, None) => (self.new_unnest_alias(), tp.span),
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
        // The two aliases of the array are compared before those of what it is joined to.
        if let Some((column, at)) = &offset
            && column.name.eq_ignore_case(&element.name)
        {
            return Err(duplicate_alias(*at, &column.name));
        }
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
        let input = input.map(|scan| r::Spine::new(wrap_in_project(scan, using_fields)));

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

pub(super) const FROM_CLAUSE: &str = "FROM clause";

fn duplicate_alias(at: Span, name: &str) -> Error {
    invalid!(at, "Duplicate alias {name} found")
}

pub(super) fn add_value_table_column(
    scope: &mut Scope,
    column: &r::ResolvedColumn,
    at: Span,
) -> Result<()> {
    let name = &column.name;
    if scope.range_vars.first(name).is_some() {
        return Err(duplicate_alias(at, name));
    }
    let named = NamedColumn::value_table_of(column.clone());
    Rc::make_mut(&mut scope.columns).push(named.clone());
    if !is_internal_alias(name) {
        Rc::make_mut(&mut scope.range_vars).push(RangeVariable::of_value_table(named));
    }
    Ok(())
}
