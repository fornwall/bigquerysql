use super::{IdSet, Scope, Validator};
use crate::analyzer::functions::matches_fixed_signature;
use crate::function::{ArgumentCardinality, Function, FunctionKind};
use crate::resolved::*;
use crate::types::Type;
use std::ptr;

impl Validator<'_> {
    pub(super) fn check_expr(&mut self, expr: &Expr, scope: &Scope) {
        self.check_collation(expr.ty(), &expr.value_collation());
        match expr {
            Expr::Parameter { .. }
            | Expr::SystemVariable { .. }
            | Expr::CatalogColumnRef { .. }
            | Expr::ArgumentRef { .. }
            | Expr::GetJsonField { .. }
            | Expr::Constant { .. }
            | Expr::Cast { .. } => {}
            Expr::Literal { value, ty, .. } => report! { self,
                if !value.has_type(ty) => "value does not match type {ty}";
            },
            Expr::ColumnRef {
                column,
                is_correlated,
            } => self.check_column_ref(column, *is_correlated, scope),
            Expr::MakeStruct { fields, ty } => {
                let declared = ty.struct_fields().unwrap_or_default();
                check_len! { self, "fields": fields, "struct type fields": declared }
                for (field, declared) in fields.iter().zip(declared) {
                    self.check_expr_type("field", field, &declared.ty);
                }
            }
            Expr::GetStructField {
                expr,
                field_idx,
                ty,
                ..
            } => {
                let fields = match expr.ty() {
                    Type::Measure(measure) => (measure.definition())
                        .and_then(|defined| defined.value_type.struct_fields()),
                    ty => ty.struct_fields(),
                };
                let fields = fields.unwrap_or_default();
                let is_declared = fields.get(*field_idx).is_some_and(|field| field.ty == *ty);
                report! { self,
                    if !is_declared => "field {field_idx} of {} is not {ty}", expr.ty();
                }
            }
            Expr::WithExpr(with) => self.check_expr_type("expr", &with.expr, &with.ty),
            Expr::GraphGetElementProperty(access) => {
                let name = &access.property.name;
                let declared = match access.expr.ty() {
                    Type::GraphElement(element) => element.find_property_type(name),
                    _ => None,
                };
                report! { self,
                    if declared.is_none_or(|declared| declared.ty != access.property.ty) =>
                        "{} has no property `{name}` of type {}", access.expr.ty(), access.property.ty;
                }
            }
            Expr::ArrayAggregate(array) => self.check_element(&array.array, &array.element_column),
            Expr::AggregateFunctionCall(call) => {
                let kind = FunctionKind::Aggregate;
                self.check_call(kind, &call.function, &call.args, &call.ty, &call.signature);
                self.check_place(expr);
                let visible = match &call.multi_level {
                    Some(grouping) => {
                        if let Some(predicate) = &grouping.having_expr {
                            self.check_expr_type("having_expr", predicate, &Type::Bool);
                        }
                        &IdSet::of(grouping.columns())
                    }
                    None => &scope.visible,
                };
                self.check_sort_keys(&call.order_by_item_list, visible);
                if let Some(limit) = &call.limit {
                    self.check_expr_type("limit", limit, &Type::Int64);
                }
                if let Some(predicate) = &call.where_expr {
                    self.check_expr_type("where_expr", predicate, &Type::Bool);
                }
            }
            Expr::AnalyticFunctionCall(call) => {
                let kind = FunctionKind::Analytic;
                self.check_call(kind, &call.function, &call.args, &call.ty, &call.signature);
                self.check_place(expr);
                if let Some(predicate) = &call.where_expr {
                    self.check_expr_type("where_expr", predicate, &Type::Bool);
                }
            }
            Expr::FunctionCall {
                signature,
                function,
                args,
                ty,
                ..
            } => self.check_call(FunctionKind::Scalar, function, args, ty, signature),
            Expr::SubqueryExpr(subquery) => self.check_subquery(subquery, scope),
        }
    }

    /// Checks that a scan computes the aggregate or window function call.
    fn check_place(&mut self, call: &Expr) {
        report! { self,
            if !self.computed_calls.contains(&ptr::from_ref(call)) =>
                "stands where only a reference to its computed column is legal";
        }
    }

    pub(super) fn check_column_ref(
        &mut self,
        column: &ResolvedColumn,
        is_correlated: bool,
        scope: &Scope,
    ) {
        let (verb, columns) = if is_correlated {
            ("reads from an enclosing query", &scope.params)
        } else {
            ("reads", &scope.visible)
        };
        self.check_produced(verb, [column], columns);
    }

    pub(super) fn check_analytic_group(&mut self, group: &AnalyticFunctionGroup, scope: &Scope) {
        let partitioning = group.partition_by.iter();
        for key in partitioning.flat_map(|partitioning| &partitioning.partition_by_list) {
            self.check_column_ref(&key.column, key.is_correlated, scope);
        }
        let ordering = group.order_by.iter();
        for item in ordering.flat_map(|ordering| &ordering.order_by_item_list) {
            let key = &item.column_ref;
            self.check_column_ref(&key.column, key.is_correlated, scope);
            self.check_collation(&key.column.ty, &item.collation);
        }
    }

    fn check_subquery(&mut self, subquery: &SubqueryExpr, scope: &Scope) {
        for parameter in &subquery.parameter_list {
            self.check_column_ref(&parameter.column, parameter.is_correlated, scope);
        }
        let ty = &subquery.ty;
        let columns = subquery.subquery.column_list();
        if subquery.subquery_type != SubqueryType::Exists && columns.len() != 1 {
            report! { self, "produces {} columns, not one", columns.len() }
            return;
        }
        let (field, actual, expected) = match subquery.subquery_type {
            SubqueryType::Scalar => ("result", Some(ty), &columns[0].ty),
            SubqueryType::Array => ("element", ty.array_element(), &columns[0].ty),
            SubqueryType::Exists | SubqueryType::In => ("result", Some(ty), &Type::Bool),
        };
        report! { self,
            if actual.is_none_or(|actual| !actual.equals(expected)) =>
                "{field} of {ty} is not {expected}";
        }
        if let (Some(operand), Some(output)) = (&subquery.in_expr, columns.first()) {
            let (operand, output) = (operand.ty(), &output.ty);
            self.check_collation(operand, &subquery.in_collation);
            report! { self,
                if !operand.equivalent(output) =>
                    "IN operand has type {operand}, but the output column has type {output}";
            }
        }
    }

    fn check_call(
        &mut self,
        expected: FunctionKind,
        function: &Function,
        args: &[Expr],
        result: &Type,
        signature: &CallSignature,
    ) {
        let kind = function.kind();
        let fits = match expected {
            FunctionKind::Scalar | FunctionKind::Aggregate => kind == expected,
            FunctionKind::Analytic => kind != FunctionKind::Scalar,
        };
        let matches_a_signature = match function {
            Function::Builtin(builtin) => matches_fixed_signature(*builtin, args, result),
            Function::UserDefined(_) => None,
        };
        report! { self,
            if !fits => "{function} has incompatible kind {kind:?}";
            if matches_a_signature == Some(false) =>
                "{function} argument and result types match no fixed registry signature";
        }
        if let Some(arguments) = &signature.0 {
            self.check_call_signature(arguments, args);
        }
    }

    fn check_call_signature(&mut self, arguments: &[SignatureArgument], args: &[Expr]) {
        let mut occurrences = arguments.iter().map(|argument| argument.occurrences);
        if occurrences.try_fold(0, usize::checked_add) != Some(args.len()) {
            report! { self, "signature occurrence counts do not match the argument count" }
            return;
        }
        // Consecutive repeated parameters take turns: a, b, a, b. One that takes arguments of any
        // types has an entry for each of them.
        let is_repeated =
            |argument: &SignatureArgument| argument.cardinality == ArgumentCardinality::Repeated;
        let mut args = args.iter();
        for group in arguments.chunk_by(|a, b| is_repeated(a) && is_repeated(b)) {
            let rounds = group
                .iter()
                .map(|argument| argument.occurrences)
                .max()
                .unwrap_or(0);
            for round in 0..rounds {
                let mut entries = group;
                while let Some(first) = entries.first() {
                    let of_parameter = if first.occurrences == rounds {
                        1
                    } else {
                        rounds
                    };
                    let argument = entries.get(round % of_parameter);
                    entries = entries.get(of_parameter..).unwrap_or_default();
                    if let (Some(argument), Some(arg)) = (argument, args.next())
                        && let Some(ty) = &argument.ty
                    {
                        self.check_expr_type("argument", arg, ty);
                    }
                }
            }
        }
    }
}
