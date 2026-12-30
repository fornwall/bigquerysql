//! `AGG`, which computes the aggregate calls of a measure's definition over its values.

use crate::ascii::AsciiCase as _;
use crate::function::{BuiltinFunction, Function};
use crate::resolved::visit::{NodeMut, VisitableMut as _};
use crate::resolved::{self as r, Expr, ResolvedColumn};
use crate::types::{MeasureDefinition, StructField, Type};

/// The position of the property `name` among the `fields` of a measure's value, whose first
/// `key_len` are the key.
pub(crate) fn measured_field(fields: &[StructField], key_len: usize, name: &str) -> Option<usize> {
    let is_named = |field: &StructField| {
        (field.name.as_deref()).is_some_and(|field_name| field_name.eq_ignore_case(name))
    };
    (fields.iter().skip(key_len).position(is_named)).map(|position| key_len + position)
}

/// Replaces `AGG(m)` by the definition of the measure `m`: each `SUM(x)` in it becomes
/// `SUM(ANY_VALUE(x) GROUP BY <key>)` over the fields of `m`. The new columns are numbered from
/// `next_column_id`.
///
/// `AGG` stays where the measure has no definition, as one that a catalog table has.
pub(crate) fn aggregate_measures(stmt: &mut r::Statement, next_column_id: usize) {
    let mut columns = NewColumns(next_column_id);
    stmt.for_each_node_mut(|node| {
        if let NodeMut::Scan(scan) = node
            && let r::Scan::Aggregate(aggregate) = &mut **scan
        {
            let computed = columns.expand_calls(&mut aggregate.base);
            if !computed.is_empty() {
                compute_above(scan, computed);
            }
        }
    });
}

/// Computes `exprs`, whose columns `scan` had, from the columns that it has now.
fn compute_above(scan: &mut r::Scan, exprs: Vec<r::ComputedColumn>) {
    let r::Scan::Aggregate(aggregate) = scan else {
        unreachable!("the caller matched an aggregate scan")
    };
    let base = &mut aggregate.base;
    let is_above = |column: &ResolvedColumn| exprs.iter().any(|above| above.column.id == column.id);
    let kept = base.column_list.iter().filter(|column| !is_above(column));
    let mut below: Vec<ResolvedColumn> = kept.cloned().collect();
    for call in &base.aggregate_list {
        if !below.iter().any(|column| column.id == call.column.id) {
            below.push(call.column.clone());
        }
    }
    let column_list = std::mem::replace(&mut base.column_list, below);
    let input = std::mem::replace(scan, r::Scan::SingleRow);
    *scan = super::super::project_scan(input, exprs, column_list);
}

/// The definition and the argument of a call of `AGG`.
fn defined_measure(expr: &Expr) -> Option<(MeasureDefinition, Expr)> {
    let call = expr.as_aggregate_call()?;
    if call.function != Function::Builtin(BuiltinFunction::Agg) {
        return None;
    }
    let [value] = &call.args[..] else { return None };
    let Type::Measure(measure) = value.ty() else {
        return None;
    };
    Some((measure.definition()?.clone(), value.clone()))
}

struct NewColumns(usize);

impl NewColumns {
    fn next(&mut self, producer: &str, name: &str, ty: Type) -> ResolvedColumn {
        self.0 += 1;
        ResolvedColumn::new(self.0 - 1, producer, name, ty)
    }

    /// Expands the calls of `AGG`, and returns the columns that take more than one aggregate call
    /// to compute.
    fn expand_calls(&mut self, base: &mut r::AggregateBase) -> Vec<r::ComputedColumn> {
        let mut computed_above = Vec::new();
        for mut computed in std::mem::take(&mut base.aggregate_list) {
            let Some((definition, value)) = defined_measure(&computed.expr) else {
                base.aggregate_list.push(computed);
                continue;
            };
            let mut expr = definition.expr.clone();
            if let Expr::AggregateFunctionCall(call) = &mut expr {
                self.count_elements_once(call, &definition, &value);
                computed.expr = expr;
                base.aggregate_list.push(computed);
                continue;
            }
            expr.for_each_node_mut(|node| {
                if let NodeMut::Expr(expr) = node
                    && let Expr::AggregateFunctionCall(call) = &mut **expr
                {
                    self.count_elements_once(call, &definition, &value);
                    let column = self.next("$aggregate", "$agg", call.ty.clone());
                    let read = column_ref(column.clone());
                    let expr = std::mem::replace(&mut **expr, read);
                    base.aggregate_list.push(r::ComputedColumn { column, expr });
                }
            });
            computed.expr = expr;
            computed_above.push(computed);
        }
        computed_above
    }

    /// Makes `call`, of a measure's definition, one over the fields of `value`.
    fn count_elements_once(
        &mut self,
        call: &mut r::AggregateCall,
        definition: &MeasureDefinition,
        value: &Expr,
    ) {
        let fields = definition.value_type.struct_fields().unwrap_or_default();
        let field = |index: usize| Expr::GetStructField {
            expr: value.clone().into(),
            field_idx: index,
            ty: fields[index].ty.clone(),
        };
        let mut any_values = Vec::with_capacity(call.args.len());
        for arg in &mut call.args {
            let mut input = std::mem::replace(arg, Expr::literal(r::Value::Null, Type::Int64));
            input.for_each_node_mut(|node| {
                if let NodeMut::Expr(expr) = node
                    && let Expr::CatalogColumnRef { name, .. } = &**expr
                    && let Some(index) = measured_field(fields, definition.key_len, name)
                {
                    **expr = field(index);
                }
            });
            let column = self.next("$aggregate", "$agg", input.ty().clone());
            *arg = column_ref(column.clone());
            let expr = any_value(null_with(value, input));
            any_values.push(r::ComputedColumn { column, expr });
        }
        let keys = (0..definition.key_len).map(|index| r::ComputedColumn {
            column: self.next("$group_by_list", "$groupbymod", fields[index].ty.clone()),
            expr: field(index),
        });
        call.multi_level = Some(Box::new(r::AggregateGrouping {
            group_by_list: keys.collect(),
            hint_list: Vec::new(),
            aggregate_list: any_values,
            having_expr: None,
        }));
        call.signature = exact_signature();
    }
}

/// The signature of a call whose parameters have the types of its arguments.
fn exact_signature() -> r::CallSignature {
    r::CallSignature::of(Vec::new(), &[])
}

/// `input`, or NULL where `value` is NULL. The calls that a measure may have leave a NULL out.
fn null_with(value: &Expr, input: Expr) -> Expr {
    let ty = input.ty().clone();
    let is_null = scalar_call(
        BuiltinFunction::InternalIsNull,
        vec![value.clone()],
        Type::Bool,
    );
    let null = Expr::literal(r::Value::Null, ty.clone());
    scalar_call(BuiltinFunction::If, vec![is_null, null, input], ty)
}

fn column_ref(column: ResolvedColumn) -> Expr {
    Expr::ColumnRef {
        column,
        is_correlated: false,
    }
}

fn scalar_call(function: BuiltinFunction, args: Vec<Expr>, ty: Type) -> Expr {
    Expr::FunctionCall {
        hint_list: Vec::new(),
        function: Function::Builtin(function),
        alias: None,
        args,
        ty,
        error_mode: r::ErrorMode::DefaultErrorMode,
        signature: exact_signature(),
        collation_list: r::OperationCollation::default(),
    }
}

fn any_value(input: Expr) -> Expr {
    let ty = input.ty().clone();
    Expr::AggregateFunctionCall(Box::new(r::AggregateCall {
        hint_list: Vec::new(),
        function: Function::Builtin(BuiltinFunction::AnyValue),
        alias: None,
        args: vec![input],
        distinct: false,
        null_handling: r::NullHandlingModifier::DefaultNullHandling,
        where_expr: None,
        having_modifier: None,
        multi_level: None,
        order_by_item_list: Vec::new(),
        limit: None,
        ty,
        error_mode: r::ErrorMode::DefaultErrorMode,
        signature: exact_signature(),
        collation_list: r::OperationCollation::default(),
    }))
}
