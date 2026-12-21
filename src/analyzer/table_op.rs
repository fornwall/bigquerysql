use super::aggregate::GROUP_BY_PRODUCER;
use super::expr::literal::parse_int_literal;
use super::scope::NamedColumn;
use super::select::star::unpack_is_not_supported;
use super::{Analyzer, ExprContext, Scope, functions, join, types};
use crate::ast;
use crate::encoding::civil::civil_from_days;
use crate::error::{AnalysisKind, Error, Result, Span};
use crate::hash::FastSet;
use crate::resolved as r;
use crate::resolved::visit::{Node, Visitable as _};
use crate::types::Type;
use std::fmt::Write as _;
use std::sync::Arc;

const PIVOT_PRODUCER: &str = "$pivot";
const UNPIVOT_PRODUCER: &str = "$unpivot";

impl Analyzer<'_> {
    pub(super) fn resolve_pivot_or_unpivot(
        &mut self,
        input: r::Scan,
        input_scope: Scope,
        clause: &ast::PivotOrUnpivot,
    ) -> Result<(r::Scan, Scope)> {
        match clause {
            ast::PivotOrUnpivot::Pivot(pivot) => self.resolve_pivot(input, input_scope, pivot),
            ast::PivotOrUnpivot::Unpivot(unpivot) => {
                self.resolve_unpivot(input, input_scope, unpivot)
            }
        }
    }

    pub(super) fn resolve_pivot(
        &mut self,
        mut input: r::Scan,
        input_scope: Scope,
        pivot: &ast::PivotClause,
    ) -> Result<(r::Scan, Scope)> {
        reject_value_table(&input_scope, "PIVOT", pivot.span)?;

        let pivot_scope = input_scope.clone().correlated_by(self.correlation.clone());

        let mut pivot_expr_list = Vec::with_capacity(pivot.exprs.len());
        let mut pre_aggregate = Vec::new();
        for item in &pivot.exprs {
            let (expr, mut before_aggregate) =
                self.resolve_pivot_aggregate(&item.expr, &pivot_scope)?;
            pre_aggregate.append(&mut before_aggregate);
            pivot_expr_list.push(r::PivotExpr {
                expr,
                parse_location: item.span,
            });
        }
        input = super::wrap_in_project(input, pre_aggregate);

        let context = ExprContext::clause("PIVOT");
        let for_expr =
            self.in_context(context, |a| a.resolve_expr(&pivot.for_expr, &pivot_scope))?;
        if let Some(no_grouping_type) = types::ungroupable_description(for_expr.ty()) {
            return Err(Error::type_mismatch(
                Some(pivot.for_expr.span()),
                format!(
                    "Type {no_grouping_type} cannot be used as a FOR expression because it is not groupable"
                ),
            ));
        }
        let for_expr = r::PivotForExpr {
            expr: for_expr,
            parse_location: pivot.for_expr.span(),
        };

        let mut pivot_value_list = Vec::with_capacity(pivot.values.len());
        for value in &pivot.values {
            let context = ExprContext::clause("IN clause");
            let resolved =
                self.in_context(context, |a| a.resolve_expr(&value.expr, &pivot_scope))?;
            if !super::ddl::is_constant_expression(&resolved) {
                return Err(Error::invalid_clause_argument(
                    Some(value.expr.span()),
                    "IN expression in PIVOT clause must be constant",
                ));
            }
            let target = for_expr.expr.ty().clone();
            let resolved = self.coerce_expr_to_type(
                resolved,
                &target,
                types::CoercionMode::ImplicitCoercion,
                Some(value.expr.span()),
                AnalysisKind::TypeMismatch,
                &|target, found| {
                    format!(
                        "PIVOT IN list item must be type {target} to match the PIVOT FOR \
                         expression; found {found}"
                    )
                },
            )?;
            pivot_value_list.push(r::PivotValueExpr {
                preserve_in_literal_remover: value.alias.is_none()
                    && matches!(resolved, r::Expr::Literal { .. }),
                expr: resolved,
            });
        }

        let mut referenced = FastSet::default();
        for pivot_expr in &pivot_expr_list {
            collect_column_refs(&pivot_expr.expr, &mut referenced);
        }
        collect_column_refs(&for_expr.expr, &mut referenced);

        for (position, named) in input_scope.columns.iter().enumerate() {
            if referenced.contains(&named.column.id) {
                continue;
            }
            if let Some(no_grouping_type) = types::ungroupable_description(&named.column.ty) {
                let column = if super::is_internal_alias(&named.name) {
                    format!("{}", position + 1)
                } else {
                    named.name.to_string()
                };
                return Err(Error::type_mismatch(
                    Some(pivot.span),
                    format!(
                        "Column {column} of type {no_grouping_type} cannot be used as an implicit grouping column of a PIVOT clause"
                    ),
                ));
            }
        }
        let group_by_list = self.unreferenced_columns(GROUP_BY_PRODUCER, &input_scope, &referenced);

        let mut pivot_column_list =
            Vec::with_capacity(pivot_expr_list.len().saturating_mul(pivot_value_list.len()));
        for (value_index, (ast_value, resolved_value)) in
            pivot.values.iter().zip(&pivot_value_list).enumerate()
        {
            for (expr_index, (ast_expr, resolved_expr)) in
                pivot.exprs.iter().zip(&pivot_expr_list).enumerate()
            {
                let name =
                    pivot_column_name(ast_expr, pivot.exprs.len() == 1, ast_value, resolved_value)?;
                let column = self.new_column(PIVOT_PRODUCER, name, resolved_expr.expr.ty().clone());
                pivot_column_list.push(r::PivotColumn {
                    column,
                    pivot_expr_index: expr_index,
                    pivot_value_index: value_index,
                });
            }
        }

        let column_list: Vec<_> = group_by_list
            .iter()
            .map(|key| key.column.clone())
            .chain(pivot_column_list.iter().map(|pivot| pivot.column.clone()))
            .collect();
        let output_scope = output_scope(pivot.alias.as_ref(), &column_list);
        Ok((
            r::Scan::Pivot(Box::new(r::PivotScan {
                input: r::ScanSpine::new(input),
                group_by_list,
                pivot_expr_list,
                for_expr,
                pivot_value_list,
                pivot_column_list,
                column_list,
            })),
            output_scope,
        ))
    }

    pub(super) fn resolve_unpivot(
        &mut self,
        input: r::Scan,
        input_scope: Scope,
        unpivot: &ast::UnpivotClause,
    ) -> Result<(r::Scan, Scope)> {
        reject_value_table(&input_scope, "UNPIVOT", unpivot.span)?;
        if unpivot.in_items.is_empty() {
            return Err(Error::invalid_clause_argument(
                Some(unpivot.in_items_span),
                "UNPIVOT IN clause must have at least one column group",
            ));
        }

        let scope = input_scope.clone().correlated_by(self.correlation.clone());
        let input_ids = input
            .column_list()
            .iter()
            .map(|column| column.id)
            .collect::<FastSet<_>>();
        let mut referenced = FastSet::default();
        let mut positional_types = None::<Vec<Type>>;
        let group_width = unpivot.in_items[0].columns.columns.len();
        let mut unpivot_arg_list = Vec::with_capacity(unpivot.in_items.len());
        let mut label_list = Vec::<r::Expr>::with_capacity(unpivot.in_items.len());

        for item in &unpivot.in_items {
            if item.columns.columns.len() != group_width {
                return Err(Error::invalid_clause_argument(
                    Some(item.columns.span),
                    "All column groups in UNPIVOT IN clause must have the same number of columns",
                ));
            }
            let mut column_list = Vec::with_capacity(group_width);
            let mut group_types = Vec::with_capacity(group_width);
            let mut column_names = Vec::with_capacity(group_width);
            for expr in &item.columns.columns {
                let ast::Expr::Path(path) = expr else {
                    // The grammar takes only a path or a `**` here.
                    return Err(unpack_is_not_supported(expr.span()));
                };
                column_names.extend(path.names.last().map(|name| name.name.as_str()));
                let context = ExprContext::clause("IN clause");
                let resolved = self.in_context(context, |a| a.resolve_expr(expr, &scope))?;
                let r::Expr::ColumnRef {
                    column,
                    is_correlated,
                } = resolved
                else {
                    return Err(Error::invalid_clause_argument(
                        Some(expr.span()),
                        "UNPIVOT IN clause cannot have expressions, only column names are allowed",
                    ));
                };
                if !input_ids.contains(&column.id) || is_correlated {
                    return Err(Error::invalid_clause_argument(
                        Some(expr.span()),
                        "Correlated column references in UNPIVOT IN clause is not allowed",
                    ));
                }
                if !referenced.insert(column.id) {
                    return Err(Error::invalid_clause_argument(
                        Some(expr.span()),
                        "Column names in UNPIVOT IN clause cannot be repeated",
                    ));
                }
                if column.collation.is_specified() {
                    return Err(Error::invalid_clause_argument(
                        Some(expr.span()),
                        format!(
                            "Collation {} in UNPIVOT IN clause is not supported",
                            functions::collation_debug(&column.collation)
                        ),
                    ));
                }
                group_types.push(column.ty.clone());
                column_list.push(r::Expr::local_column_ref(column));
            }
            if let Some(expected) = &positional_types {
                for (found, wanted) in group_types.iter().zip(expected) {
                    if found != wanted {
                        return Err(Error::type_mismatch(
                            Some(item.columns.span),
                            format!(
                                "The datatype of column does not match other datatypes in the IN clause. Expected {}, Found {}",
                                wanted.short_type_name(),
                                found.short_type_name(),
                            ),
                        ));
                    }
                }
            } else {
                positional_types = Some(group_types);
            }

            let label = match &item.label {
                Some(label) => resolve_unpivot_label(&label.value)?,
                None => types::lit(r::Value::String(column_names.join("_")), Type::String),
            };
            if label_list
                .first()
                .is_some_and(|first| first.ty() != label.ty())
            {
                return Err(Error::type_mismatch(
                    Some(item.span),
                    "All UNPIVOT labels must be the same type; when non-string labels are present then all labels must be explicitly provided",
                ));
            }
            label_list.push(label);
            unpivot_arg_list.push(r::UnpivotArg { column_list });
        }

        let value_names = unpivot
            .value_columns
            .columns
            .iter()
            .map(unpivot_value_name)
            .collect::<Result<Vec<_>>>()?;
        if value_names.len() != group_width {
            return Err(Error::invalid_clause_argument(
                Some(unpivot.value_columns.span),
                "The number of output value columns does not match the number of columns in each column group of the UNPIVOT IN clause",
            ));
        }
        let mut value_column_list = Vec::with_capacity(value_names.len());
        for (name, ty) in value_names
            .into_iter()
            .zip(positional_types.expect("the non-empty IN list established types"))
        {
            value_column_list.push(self.new_column(UNPIVOT_PRODUCER, name, ty));
        }
        let label_name = only_name(
            &unpivot.for_expr,
            "Only name of the new column is accepted as label column in UNPIVOT. Qualified names are not allowed",
        )?;
        let label_type = label_list[0].ty().clone();
        let label_column = self.new_column(UNPIVOT_PRODUCER, label_name, label_type);

        let projected_input_column_list =
            self.unreferenced_columns(UNPIVOT_PRODUCER, &input_scope, &referenced);
        let column_list: Vec<_> = projected_input_column_list
            .iter()
            .map(|computed| &computed.column)
            .chain(&value_column_list)
            .chain([&label_column])
            .cloned()
            .collect();
        let output_scope = output_scope(unpivot.alias.as_ref(), &column_list);
        Ok((
            r::Scan::Unpivot(Box::new(r::UnpivotScan {
                input: r::ScanSpine::new(input),
                value_column_list,
                label_column,
                label_list,
                unpivot_arg_list,
                projected_input_column_list,
                include_nulls: matches!(unpivot.null_filter, ast::UnpivotNullFilter::Include),
                column_list,
            })),
            output_scope,
        ))
    }

    /// New columns for those of the input that a PIVOT or UNPIVOT clause does not name.
    fn unreferenced_columns(
        &mut self,
        producer: &'static str,
        input: &Scope,
        referenced: &FastSet<usize>,
    ) -> Vec<r::ComputedColumn> {
        let columns = input.columns.iter();
        columns
            .filter(|named| !referenced.contains(&named.column.id))
            .map(|named| {
                let expr = r::Expr::local_column_ref(named.column.clone());
                r::ComputedColumn {
                    column: self.new_column_for_expr(producer, Arc::clone(&named.name), &expr),
                    expr,
                }
            })
            .collect()
    }
}

fn output_scope(alias: Option<&ast::Alias>, columns: &[r::ResolvedColumn]) -> Scope {
    let names = columns.iter().cloned().map(NamedColumn::explicit_of);
    let alias = alias.map(|alias| alias.name.name.clone());
    join::aliased_operand_scope(alias, names.collect())
}

fn reject_value_table(scope: &Scope, operator: &str, at: Span) -> Result<()> {
    if !scope
        .columns
        .iter()
        .any(|named| named.is_value_table_column)
    {
        return Ok(());
    }
    Err(Error::invalid_clause(
        Some(at),
        format!("{operator} is not allowed on value tables"),
    ))
}

fn collect_column_refs(expr: &r::Expr, out: &mut FastSet<usize>) {
    for node in expr.descendants() {
        match node {
            Node::Expr(r::Expr::ColumnRef { column, .. }) => {
                out.insert(column.id);
            }
            Node::Expr(r::Expr::AggregateFunctionCall(call)) => {
                out.extend(
                    call.order_by_item_list
                        .iter()
                        .map(|item| item.column_ref.column.id),
                );
            }
            _ => {}
        }
    }
}

fn unpivot_value_name(expr: &ast::Expr) -> Result<&str> {
    let message = "Only names of the new columns are accepted as value columns in UNPIVOT. Qualified names are not allowed";
    match expr {
        ast::Expr::Path(path) => only_name(path, message),
        _ => Err(Error::invalid_clause_argument(Some(expr.span()), message)),
    }
}

fn only_name<'a>(path: &'a ast::PathExpression, message: &str) -> Result<&'a str> {
    match &path.names[..] {
        [name] => Ok(&name.name),
        _ => Err(Error::invalid_clause_argument(Some(path.span), message)),
    }
}

fn resolve_unpivot_label(expr: &ast::Expr) -> Result<r::Expr> {
    match expr {
        ast::Expr::StringLiteral { value, .. } => {
            Ok(types::lit(r::Value::String(value.clone()), Type::String))
        }
        ast::Expr::IntLiteral { text, span } => {
            let value = parse_int_literal(text, false).ok_or_else(|| {
                Error::invalid_literal(Some(*span), "Invalid integer label for UNPIVOT clause")
            })?;
            Ok(types::lit(r::Value::Int64(value), Type::Int64))
        }
        _ => unreachable!("the parser restricts UNPIVOT labels to string and integer literals"),
    }
}

fn pivot_column_name(
    ast_expr: &ast::PivotExpression,
    is_only_expr: bool,
    ast_value: &ast::PivotValue,
    resolved_value: &r::PivotValueExpr,
) -> Result<String> {
    let mut name = String::new();
    if let Some(alias) = &ast_expr.alias {
        name.push_str(&alias.name.name);
        name.push('_');
    } else if !is_only_expr {
        return Err(Error::invalid_clause_argument(
            Some(ast_expr.span),
            "PIVOT expression must specify an alias unless it is the only pivot expression in the PIVOT clause",
        ));
    }
    if let Some(alias) = &ast_value.alias {
        name.push_str(&alias.name.name);
    } else {
        append_pivot_value_name(&resolved_value.expr, ast_value.span, &mut name)?;
    }
    Ok(name)
}

fn append_pivot_value_name(expr: &r::Expr, at: Span, out: &mut String) -> Result<()> {
    match expr {
        r::Expr::Literal { value, ty, .. } => append_value_name(value, ty, at, out),
        r::Expr::MakeStruct { fields, ty } => {
            let Type::Struct(defs) = ty else {
                unreachable!("MakeStruct always carries a STRUCT type")
            };
            for (index, (field, def)) in fields.iter().zip(defs.iter()).enumerate() {
                append_field_prefix(index, def.name.as_deref(), out);
                append_pivot_value_name(field, at, out)?;
            }
            Ok(())
        }
        r::Expr::Constant { constant, ty } => {
            let Some(value) = constant.value() else {
                return implicit_alias_error(at);
            };
            append_value_name(value, ty, at, out)
        }
        _ => implicit_alias_error(at),
    }
}

fn append_value_name(value: &r::Value, ty: &Type, at: Span, out: &mut String) -> Result<()> {
    if matches!(value, r::Value::Null) {
        out.push_str("NULL");
        return Ok(());
    }
    match (value, ty) {
        (r::Value::Int64(value), Type::Int32 | Type::Int64 | Type::Uint32 | Type::Uint64) => {
            append_numeric_name(&value.to_string(), out);
            Ok(())
        }
        (r::Value::Decimal(value), Type::Numeric | Type::BigNumeric) => {
            append_numeric_name(value, out);
            Ok(())
        }
        (r::Value::Bool(value), Type::Bool) => {
            out.push_str(if *value { "true" } else { "false" });
            Ok(())
        }
        (r::Value::String(value), Type::String) => {
            if value.is_empty() {
                if !out.is_empty() {
                    out.push('_');
                }
                out.push_str("empty_string_value");
            } else {
                out.push_str(value);
            }
            Ok(())
        }
        (r::Value::Date(days), Type::Date) => {
            let (year, month, day) = civil_from_days(i64::from(*days));
            if out.is_empty() {
                out.push('_');
            }
            let _ = write!(out, "{year:04}_{month:02}_{day:02}");
            Ok(())
        }
        (r::Value::Struct(values), Type::Struct(fields)) => {
            for (index, (value, field)) in values.iter().zip(fields.iter()).enumerate() {
                append_field_prefix(index, field.name.as_deref(), out);
                append_value_name(value, &field.ty, at, out)?;
            }
            Ok(())
        }
        (r::Value::DatePart(part), Type::DatePart) => {
            out.push_str(part.name());
            Ok(())
        }
        (r::Value::NormalizeMode(mode), Type::NormalizeMode) => {
            out.push_str(mode.to_sql());
            Ok(())
        }
        _ => Err(Error::invalid_clause_argument(
            Some(at),
            format!(
                "PIVOT values of type {} must specify an alias",
                ty.short_type_name()
            ),
        )),
    }
}

/// Appends what stands before the value of a struct's field at `index`.
fn append_field_prefix(index: usize, name: Option<&str>, out: &mut String) {
    if index != 0 {
        out.push('_');
    }
    if let Some(name) = name.filter(|name| !name.is_empty()) {
        out.push_str(name);
        out.push('_');
    }
}

fn append_numeric_name(raw: &str, out: &mut String) {
    if out.is_empty() && raw.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        out.push('_');
    }
    for c in raw.chars() {
        match c {
            '-' => out.push_str("minus_"),
            '.' => out.push_str("_point_"),
            _ => out.push(c),
        }
    }
}

fn implicit_alias_error(at: Span) -> Result<()> {
    Err(Error::invalid_clause_argument(
        Some(at),
        "Generating an implicit alias for this PIVOT value is not supported; please provide an explicit alias",
    ))
}
