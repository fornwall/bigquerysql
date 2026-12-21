use super::*;
use crate::hash::FastHasher;
use std::hash::{Hash as _, Hasher as _};

enum FieldPathStep<'a> {
    Root(&'a r::ResolvedColumn),
    ArgumentRoot(&'a str, &'a Type, r::ArgumentKind),
    StructField(&'a r::Expr, usize, &'a Type),
    ProtoField(&'a r::Expr, &'a crate::types::ProtoField, bool, &'a Type),
    JsonField(&'a r::Expr, &'a str, &'a Type),
    GraphProperty(&'a r::Expr, &'a str, &'a Type),
    NotAFieldPath,
}

fn field_path_step(expr: &r::Expr) -> FieldPathStep<'_> {
    match expr {
        r::Expr::ColumnRef {
            column,
            is_correlated: _,
        } => FieldPathStep::Root(column),
        r::Expr::ArgumentRef {
            name,
            ty,
            argument_kind,
            parse_location: _,
        } => FieldPathStep::ArgumentRoot(name, ty, *argument_kind),
        r::Expr::GetStructField {
            expr,
            field_idx,
            ty,
            field_expr_is_positional: _,
        } => FieldPathStep::StructField(expr, *field_idx, ty),
        r::Expr::GetProtoField {
            expr,
            field,
            get_has_bit,
            ty,
        } => FieldPathStep::ProtoField(expr, field, *get_has_bit, ty),
        r::Expr::GetJsonField {
            expr,
            field_name,
            ty,
        } => FieldPathStep::JsonField(expr, field_name, ty),
        r::Expr::GraphGetElementProperty(property) => {
            FieldPathStep::GraphProperty(&property.expr, property.property.name(), &property.ty)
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
pub(super) fn group_key_hash(expr: &r::Expr) -> Option<u64> {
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
        r::Expr::GetStructField {
            expr, field_idx, ..
        } => {
            field_idx.hash(hasher);
            hash_group_key(expr, hasher)
        }
        r::Expr::GetProtoField { expr, field, .. } => {
            field.name().hash(hasher);
            hash_group_key(expr, hasher)
        }
        r::Expr::GetJsonField {
            expr, field_name, ..
        } => {
            field_name.hash(hasher);
            hash_group_key(expr, hasher)
        }
        r::Expr::GraphGetElementProperty(property) => {
            property.property.name().hash(hasher);
            hash_group_key(&property.expr, hasher)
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
    match (field_path_step(a), field_path_step(b)) {
        (FieldPathStep::Root(x), FieldPathStep::Root(y)) => x.id == y.id,
        (FieldPathStep::StructField(x, i, tx), FieldPathStep::StructField(y, j, ty)) => {
            i == j && tx == ty && same_field_path(x, y)
        }
        (FieldPathStep::ProtoField(x, i, bx, tx), FieldPathStep::ProtoField(y, j, by, ty)) => {
            i == j && bx == by && tx == ty && same_field_path(x, y)
        }
        (FieldPathStep::JsonField(x, i, tx), FieldPathStep::JsonField(y, j, ty)) => {
            i == j && tx == ty && same_field_path(x, y)
        }
        (FieldPathStep::GraphProperty(x, i, tx), FieldPathStep::GraphProperty(y, j, ty)) => {
            i == j && tx == ty && same_field_path(x, y)
        }
        (FieldPathStep::ArgumentRoot(i, tx, ki), FieldPathStep::ArgumentRoot(j, ty, kj)) => {
            i == j && tx == ty && ki == kj
        }
        (
            FieldPathStep::Root(_)
            | FieldPathStep::ArgumentRoot(..)
            | FieldPathStep::StructField(..)
            | FieldPathStep::ProtoField(..)
            | FieldPathStep::JsonField(..)
            | FieldPathStep::GraphProperty(..)
            | FieldPathStep::NotAFieldPath,
            _,
        ) => false,
    }
}

/// The column or argument a field path starts from; `None` for another expression.
pub(super) fn field_path_root(mut expr: &r::Expr) -> Option<&r::Expr> {
    loop {
        expr = match field_path_step(expr) {
            FieldPathStep::Root(_) | FieldPathStep::ArgumentRoot(..) => return Some(expr),
            FieldPathStep::StructField(base, ..)
            | FieldPathStep::ProtoField(base, ..)
            | FieldPathStep::JsonField(base, ..)
            | FieldPathStep::GraphProperty(base, ..) => base,
            FieldPathStep::NotAFieldPath => return None,
        };
    }
}

/// The column a field path starts from and the names it reads from there.
pub(super) fn field_path(expr: &r::Expr) -> Option<(&r::ResolvedColumn, Vec<String>)> {
    match field_path_step(expr) {
        FieldPathStep::Root(column) => Some((column, Vec::new())),
        FieldPathStep::StructField(base, field_idx, _) => {
            let Type::Struct(fields) = base.ty() else {
                return None;
            };
            let name = fields.get(field_idx)?.name.clone()?;
            let (column, mut names) = field_path(base)?;
            names.push(name);
            Some((column, names))
        }
        FieldPathStep::ProtoField(base, field, get_has_bit, _) => {
            let (column, mut names) = field_path(base)?;
            let mut name = field
                .extension_name_path()
                .map_or_else(|| field.name().to_string(), |path| path.join("."));
            if get_has_bit {
                name.insert_str(0, "has_");
            }
            names.push(name);
            Some((column, names))
        }
        FieldPathStep::JsonField(base, field_name, _)
        | FieldPathStep::GraphProperty(base, field_name, _) => {
            let (column, mut names) = field_path(base)?;
            names.push(field_name.to_string());
            Some((column, names))
        }
        FieldPathStep::ArgumentRoot(..) | FieldPathStep::NotAFieldPath => None,
    }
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

fn compare_all_for_group_by<'e>(
    pairs: impl IntoIterator<Item = (&'e r::Expr, &'e r::Expr)>,
) -> GroupKeyMatch {
    for (x, y) in pairs {
        let outcome = compare_for_group_by(x, y);
        if outcome != GroupKeyMatch::Equal {
            return outcome;
        }
    }
    GroupKeyMatch::Equal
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
            r::Expr::GetStructField {
                expr: x,
                field_idx: i,
                ..
            },
            r::Expr::GetStructField {
                expr: y,
                field_idx: j,
                ..
            },
        ) => compare_for_group_by(x, y).and_then(|| GroupKeyMatch::of(i == j)),
        (r::Expr::GraphGetElementProperty(x), r::Expr::GraphGetElementProperty(y)) => {
            compare_for_group_by(&x.expr, &y.expr)
                .and_then(|| GroupKeyMatch::of(x.property.name() == y.property.name()))
        }
        (
            r::Expr::GetProtoField {
                expr: x,
                field: fx,
                get_has_bit: hx,
                ..
            },
            r::Expr::GetProtoField {
                expr: y,
                field: fy,
                get_has_bit: hy,
                ..
            },
        ) => compare_for_group_by(x, y).and_then(|| GroupKeyMatch::of(fx == fy && hx == hy)),
        (
            r::Expr::GetJsonField {
                expr: x,
                field_name: i,
                ..
            },
            r::Expr::GetJsonField {
                expr: y,
                field_name: j,
                ..
            },
        ) => compare_for_group_by(x, y).and_then(|| GroupKeyMatch::of(i == j)),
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
            .and_then(|| match (fx.as_deref(), fy.as_deref()) {
                (None, None) => GroupKeyMatch::Equal,
                (Some(fx), Some(fy)) => {
                    compare_for_group_by(&fx.format, &fy.format).and_then(|| {
                        match (&fx.time_zone, &fy.time_zone) {
                            (None, None) => GroupKeyMatch::Equal,
                            (Some(zx), Some(zy)) => compare_for_group_by(zx, zy),
                            (None, Some(_)) | (Some(_), None) => GroupKeyMatch::NotEqual,
                        }
                    })
                }
                (None, Some(_)) | (Some(_), None) => GroupKeyMatch::NotEqual,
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
            .and_then(|| compare_all_for_group_by(std::iter::zip(ax, ay)))
            .and_then(|| GroupKeyMatch::of(cx == cy)),
        (
            r::Expr::Literal { .. }
            | r::Expr::Parameter { .. }
            | r::Expr::ColumnRef { .. }
            | r::Expr::GetStructField { .. }
            | r::Expr::GetProtoField { .. }
            | r::Expr::GetJsonField { .. }
            | r::Expr::GraphGetElementProperty(_)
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
