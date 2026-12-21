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
    Proto(&'a crate::types::ProtoField, bool),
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
            field_expr_is_positional: _,
        } => FieldPathStep::Field(expr, Field::Struct(*field_idx), ty),
        r::Expr::GetProtoField {
            expr,
            field,
            get_has_bit,
            ty,
        } => FieldPathStep::Field(expr, Field::Proto(field, *get_has_bit), ty),
        r::Expr::GetJsonField {
            expr,
            field_name,
            ty,
        } => FieldPathStep::Field(expr, Field::Json(field_name), ty),
        r::Expr::GraphGetElementProperty(property) => {
            let field = Field::GraphProperty(property.property.name());
            FieldPathStep::Field(&property.expr, field, &property.ty)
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
        | r::Expr::MakeProto { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::WithExpr(_) => FieldPathStep::NotAFieldPath,
    }
}

/// A hash that expressions equal by [`same_field_path`] or [`compare_for_group_by`] share;
/// `None` for an expression equal to no other.
pub(in crate::analyzer) fn group_key_hash(expr: &r::Expr) -> Option<u64> {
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
        | r::Expr::GetProtoField { .. }
        | r::Expr::GetJsonField { .. }
        | r::Expr::GraphGetElementProperty(_) => {
            let FieldPathStep::Field(base, field, _) = field_path_step(expr) else {
                unreachable!("a field access is a step of a field path")
            };
            match field {
                Field::Struct(index) => index.hash(hasher),
                Field::Proto(field, _) => field.name().hash(hasher),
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
        | r::Expr::MakeProto { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::WithExpr(_) => false,
    }
}

pub(in crate::analyzer) fn same_field_path(a: &r::Expr, b: &r::Expr) -> bool {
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
        Field::Proto(field, get_has_bit) => {
            let mut name = field
                .extension_name_path()
                .map_or_else(|| field.name().to_string(), |path| path.join("."));
            if get_has_bit {
                name.insert_str(0, "has_");
            }
            name
        }
        Field::Json(name) | Field::GraphProperty(name) => name.to_string(),
    };
    let (column, mut names) = field_path(base)?;
    names.push(name);
    Some((column, names))
}

pub(in crate::analyzer) fn same_expression_for_group_by(a: &r::Expr, b: &r::Expr) -> bool {
    compare_for_group_by(a, b) == GroupKeyMatch::Equal
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupKeyMatch {
    Equal,
    NotEqual,
    Unknown,
}

impl GroupKeyMatch {
    fn of(equal: bool) -> Self {
        if equal {
            GroupKeyMatch::Equal
        } else {
            GroupKeyMatch::NotEqual
        }
    }

    fn and_then(self, next: impl FnOnce() -> GroupKeyMatch) -> GroupKeyMatch {
        match self {
            GroupKeyMatch::Equal => next(),
            GroupKeyMatch::NotEqual | GroupKeyMatch::Unknown => self,
        }
    }
}

fn compare_optional_for_group_by(a: Option<&r::Expr>, b: Option<&r::Expr>) -> GroupKeyMatch {
    match (a, b) {
        (None, None) => GroupKeyMatch::Equal,
        (Some(a), Some(b)) => compare_for_group_by(a, b),
        _ => GroupKeyMatch::NotEqual,
    }
}

pub(super) fn compare_for_group_by(a: &r::Expr, b: &r::Expr) -> GroupKeyMatch {
    if std::mem::discriminant(a) != std::mem::discriminant(b) || a.ty() != b.ty() {
        return GroupKeyMatch::NotEqual;
    }
    match (a, b) {
        (r::Expr::Literal { value: x, .. }, r::Expr::Literal { value: y, .. }) => {
            GroupKeyMatch::of(x.equals(y))
        }
        (r::Expr::Parameter { binding: x, .. }, r::Expr::Parameter { binding: y, .. }) => {
            GroupKeyMatch::of(x == y)
        }
        (r::Expr::ColumnRef { column: x, .. }, r::Expr::ColumnRef { column: y, .. }) => {
            GroupKeyMatch::of(x.id == y.id)
        }
        (
            r::Expr::GetStructField { .. }
            | r::Expr::GetProtoField { .. }
            | r::Expr::GetJsonField { .. }
            | r::Expr::GraphGetElementProperty(_),
            _,
        ) => {
            let (FieldPathStep::Field(x, i, _), FieldPathStep::Field(y, j, _)) =
                (field_path_step(a), field_path_step(b))
            else {
                unreachable!("both are the same kind of field access")
            };
            compare_for_group_by(x, y).and_then(|| GroupKeyMatch::of(i == j))
        }
        (
            r::Expr::Cast {
                expr: x,
                return_null_on_error: nx,
                collation: cx,
                format: fx,
                ..
            },
            r::Expr::Cast {
                expr: y,
                return_null_on_error: ny,
                collation: cy,
                format: fy,
                ..
            },
        ) => compare_for_group_by(x, y)
            .and_then(|| GroupKeyMatch::of(nx == ny))
            .and_then(|| {
                let (x, y) = (fx.as_deref(), fy.as_deref());
                compare_optional_for_group_by(x.map(|f| &f.format), y.map(|f| &f.format))
            })
            .and_then(|| {
                let x = fx.as_ref().and_then(|f| f.time_zone.as_ref());
                let y = fy.as_ref().and_then(|f| f.time_zone.as_ref());
                compare_optional_for_group_by(x, y)
            })
            .and_then(|| GroupKeyMatch::of(cx == cy)),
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
        ) => GroupKeyMatch::of(nx == ny && ex == ey && !nx.is_volatile() && ax.len() == ay.len())
            .and_then(|| {
                std::iter::zip(ax, ay)
                    .map(|(x, y)| compare_for_group_by(x, y))
                    .find(|&outcome| outcome != GroupKeyMatch::Equal)
                    .unwrap_or(GroupKeyMatch::Equal)
            })
            .and_then(|| GroupKeyMatch::of(cx == cy)),
        (
            r::Expr::Literal { .. }
            | r::Expr::Parameter { .. }
            | r::Expr::ColumnRef { .. }
            | r::Expr::Cast { .. }
            | r::Expr::FunctionCall { .. },
            _,
        ) => GroupKeyMatch::NotEqual,
        (
            r::Expr::CatalogColumnRef { .. }
            | r::Expr::ArgumentRef { .. }
            | r::Expr::AggregateFunctionCall(_)
            | r::Expr::ArrayAggregate(_)
            | r::Expr::AnalyticFunctionCall(_)
            | r::Expr::Constant { .. }
            | r::Expr::SystemVariable { .. }
            | r::Expr::MakeStruct { .. }
            | r::Expr::MakeProto { .. }
            | r::Expr::SubqueryExpr(_)
            | r::Expr::WithExpr(_),
            _,
        ) => GroupKeyMatch::Unknown,
    }
}
