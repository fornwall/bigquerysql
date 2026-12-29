use super::*;
use crate::hash::FastHasher;
use std::hash::{Hash as _, Hasher as _};

/// The outermost step of a field path, with the type it reads.
enum FieldPathStep<'a> {
    Column(&'a r::ResolvedColumn),
    Argument(&'a str, &'a Type, r::ArgumentKind),
    Field(&'a r::Expr, Field<'a>, &'a Type),
    NotAFieldPath,
}

#[derive(PartialEq)]
enum Field<'a> {
    Struct(usize),
    Json(&'a str),
    GraphProperty(&'a str),
}

fn field_path_step(expr: &r::Expr) -> FieldPathStep<'_> {
    match expr {
        r::Expr::ColumnRef {
            column,
            is_correlated: _,
        } => FieldPathStep::Column(column),
        r::Expr::ArgumentRef {
            name,
            ty,
            argument_kind,
            parse_location: _,
        } => FieldPathStep::Argument(name, ty, *argument_kind),
        r::Expr::GetStructField {
            expr,
            field_idx,
            ty,
        } => FieldPathStep::Field(expr, Field::Struct(*field_idx), ty),
        r::Expr::GetJsonField {
            expr,
            field_name,
            ty,
        } => FieldPathStep::Field(expr, Field::Json(field_name), ty),
        r::Expr::GraphGetElementProperty(property) => {
            let field = Field::GraphProperty(&property.property.name);
            FieldPathStep::Field(&property.expr, field, &property.property.ty)
        }
        r::Expr::CatalogColumnRef { .. }
        | r::Expr::Literal { .. }
        | r::Expr::FunctionCall { .. }
        | r::Expr::AggregateFunctionCall(_)
        | r::Expr::ArrayAggregate(_)
        | r::Expr::AnalyticFunctionCall(_)
        | r::Expr::Parameter { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::Cast { .. }
        | r::Expr::MakeStruct { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::WithExpr(_) => FieldPathStep::NotAFieldPath,
    }
}

/// A hash that expressions equal by [`same_field_path`] or [`compare_for_group_by`] share;
/// `None` for an expression equal to no other.
pub(crate) fn group_key_hash(expr: &r::Expr) -> Option<u64> {
    let mut hasher = FastHasher::default();
    hash_group_key(expr, &mut hasher).then(|| hasher.finish())
}

fn hash_group_key(expr: &r::Expr, hasher: &mut FastHasher) -> bool {
    std::mem::discriminant(expr).hash(hasher);
    match expr {
        r::Expr::Literal { value, .. } => {
            match value {
                r::Value::Int64(value) => value.hash(hasher),
                r::Value::String(value) => value.hash(hasher),
                // Comparing tells values of the other types apart.
                _ => std::mem::discriminant(value).hash(hasher),
            }
            true
        }
        r::Expr::Parameter { .. } => true,
        r::Expr::ColumnRef { column, .. } => {
            column.id.hash(hasher);
            true
        }
        r::Expr::ArgumentRef { name, .. } => {
            name.hash(hasher);
            true
        }
        r::Expr::GetStructField { .. }
        | r::Expr::GetJsonField { .. }
        | r::Expr::GraphGetElementProperty(_) => {
            let FieldPathStep::Field(base, field, _) = field_path_step(expr) else {
                unreachable!("a field access is a step of a field path")
            };
            match field {
                Field::Struct(index) => index.hash(hasher),
                Field::Json(name) | Field::GraphProperty(name) => name.hash(hasher),
            }
            hash_group_key(base, hasher)
        }
        r::Expr::Cast { expr, .. } => hash_group_key(expr, hasher),
        r::Expr::FunctionCall { function, args, .. } => {
            function.hash(hasher);
            !function.is_volatile() && args.iter().all(|arg| hash_group_key(arg, hasher))
        }
        r::Expr::CatalogColumnRef { .. }
        | r::Expr::AggregateFunctionCall(_)
        | r::Expr::ArrayAggregate(_)
        | r::Expr::AnalyticFunctionCall(_)
        | r::Expr::MakeStruct { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::WithExpr(_) => false,
    }
}

pub(crate) fn same_field_path(a: &r::Expr, b: &r::Expr) -> bool {
    use FieldPathStep::{Argument, Column, Field};
    match (field_path_step(a), field_path_step(b)) {
        (Column(x), Column(y)) => x.id == y.id,
        (Argument(x, tx, kx), Argument(y, ty, ky)) => x == y && tx == ty && kx == ky,
        (Field(x, i, tx), Field(y, j, ty)) => i == j && tx == ty && same_field_path(x, y),
        _ => false,
    }
}

/// The column or argument a field path starts from; `None` for another expression.
pub(super) fn field_path_root(mut expr: &r::Expr) -> Option<&r::Expr> {
    loop {
        expr = match field_path_step(expr) {
            FieldPathStep::Column(_) | FieldPathStep::Argument(..) => return Some(expr),
            FieldPathStep::Field(base, ..) => base,
            FieldPathStep::NotAFieldPath => return None,
        };
    }
}

/// The column a field path starts from and the names it reads from there.
pub(super) fn field_path(expr: &r::Expr) -> Option<(&r::ResolvedColumn, Vec<String>)> {
    let (base, field) = match field_path_step(expr) {
        FieldPathStep::Column(column) => return Some((column, Vec::new())),
        FieldPathStep::Field(base, field, _) => (base, field),
        FieldPathStep::Argument(..) | FieldPathStep::NotAFieldPath => return None,
    };
    let name = match field {
        Field::Struct(index) => {
            let Type::Struct(fields) = base.ty() else {
                return None;
            };
            fields.get(index)?.name.clone()?
        }
        Field::Json(name) | Field::GraphProperty(name) => name.to_string(),
    };
    let (column, mut names) = field_path(base)?;
    names.push(name);
    Some((column, names))
}

pub(crate) fn same_expression_for_group_by(a: &r::Expr, b: &r::Expr) -> bool {
    compare_for_group_by(a, b).is_ok()
}

/// Why two expressions are not known to be equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupKeyMismatch {
    Different,
    Incomparable,
}

type Comparison = std::result::Result<(), GroupKeyMismatch>;

fn equal(equal: bool) -> Comparison {
    equal.then_some(()).ok_or(GroupKeyMismatch::Different)
}

fn compare_optional_for_group_by(a: Option<&r::Expr>, b: Option<&r::Expr>) -> Comparison {
    match (a, b) {
        (None, None) => Ok(()),
        (Some(a), Some(b)) => compare_for_group_by(a, b),
        _ => Err(GroupKeyMismatch::Different),
    }
}

/// Whether `a` and `b` are equal as grouping keys, by the first part in which they are not.
pub(super) fn compare_for_group_by(a: &r::Expr, b: &r::Expr) -> Comparison {
    equal(std::mem::discriminant(a) == std::mem::discriminant(b) && a.ty() == b.ty())?;
    match (a, b) {
        (r::Expr::Literal { value: x, .. }, r::Expr::Literal { value: y, .. }) => {
            equal(x.equals(y))
        }
        (r::Expr::Parameter { binding: x, .. }, r::Expr::Parameter { binding: y, .. }) => {
            equal(x == y)
        }
        (r::Expr::ColumnRef { column: x, .. }, r::Expr::ColumnRef { column: y, .. }) => {
            equal(x.id == y.id)
        }
        (
            r::Expr::GetStructField { .. }
            | r::Expr::GetJsonField { .. }
            | r::Expr::GraphGetElementProperty(_),
            _,
        ) => {
            let (FieldPathStep::Field(x, i, _), FieldPathStep::Field(y, j, _)) =
                (field_path_step(a), field_path_step(b))
            else {
                unreachable!("both are the same kind of field access")
            };
            compare_for_group_by(x, y)?;
            equal(i == j)
        }
        (
            r::Expr::Cast {
                expr: x,
                return_null_on_error: nx,
                collation: cx,
                type_parameters: px,
                format: fx,
                ..
            },
            r::Expr::Cast {
                expr: y,
                return_null_on_error: ny,
                collation: cy,
                type_parameters: py,
                format: fy,
                ..
            },
        ) => {
            compare_for_group_by(x, y)?;
            equal(nx == ny && px == py)?;
            let (fx, fy) = (fx.as_deref(), fy.as_deref());
            compare_optional_for_group_by(fx.map(|f| &f.format), fy.map(|f| &f.format))?;
            compare_optional_for_group_by(
                fx.and_then(|f| f.time_zone.as_ref()),
                fy.and_then(|f| f.time_zone.as_ref()),
            )?;
            equal(cx == cy)
        }
        (
            r::Expr::FunctionCall {
                function: nx,
                args: ax,
                error_mode: ex,
                collation_list: cx,
                ..
            },
            r::Expr::FunctionCall {
                function: ny,
                args: ay,
                error_mode: ey,
                collation_list: cy,
                ..
            },
        ) => {
            equal(nx == ny && ex == ey && !nx.is_volatile() && ax.len() == ay.len())?;
            for (x, y) in std::iter::zip(ax, ay) {
                compare_for_group_by(x, y)?;
            }
            equal(cx == cy)
        }
        (
            r::Expr::Literal { .. }
            | r::Expr::Parameter { .. }
            | r::Expr::ColumnRef { .. }
            | r::Expr::Cast { .. }
            | r::Expr::FunctionCall { .. },
            _,
        ) => Err(GroupKeyMismatch::Different),
        (
            r::Expr::CatalogColumnRef { .. }
            | r::Expr::ArgumentRef { .. }
            | r::Expr::AggregateFunctionCall(_)
            | r::Expr::ArrayAggregate(_)
            | r::Expr::AnalyticFunctionCall(_)
            | r::Expr::Constant { .. }
            | r::Expr::SystemVariable { .. }
            | r::Expr::MakeStruct { .. }
            | r::Expr::SubqueryExpr(_)
            | r::Expr::WithExpr(_),
            _,
        ) => Err(GroupKeyMismatch::Incomparable),
    }
}
