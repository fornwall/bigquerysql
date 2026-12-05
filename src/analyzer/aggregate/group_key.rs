use super::*;

pub(super) fn insert_hash_index(index: &mut HashMap<u64, Bucket<usize>>, hash: u64, at: usize) {
    index
        .entry(hash)
        .and_modify(|bucket| bucket.push(at))
        .or_insert(Bucket::One(at));
}

pub(super) fn field_path_fingerprint(expr: &r::Expr) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    hash_field_path(expr, &mut hasher).then(|| hasher.finish())
}

pub(super) enum FieldPathStep<'a> {
    Root(&'a r::ResolvedColumn),
    ArgumentRoot(&'a str, &'a Type, r::ArgumentKind),
    StructField(&'a r::Expr, usize, &'a Type),
    ProtoField(&'a r::Expr, &'a crate::types::ProtoField, bool, &'a Type),
    JsonField(&'a r::Expr, &'a str, &'a Type),
    GraphProperty(&'a r::Expr, &'a str, &'a Type),
    NotAFieldPath,
}

pub(super) fn field_path_step(expr: &r::Expr) -> FieldPathStep<'_> {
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

fn hash_field_path(expr: &r::Expr, hasher: &mut DefaultHasher) -> bool {
    match field_path_step(expr) {
        FieldPathStep::Root(column) => {
            0_u8.hash(hasher);
            column.id.hash(hasher);
        }
        FieldPathStep::StructField(base, field_idx, ty) => {
            if !hash_field_path(base, hasher) {
                return false;
            }
            1_u8.hash(hasher);
            field_idx.hash(hasher);
            ty.hash(hasher);
        }
        FieldPathStep::ProtoField(base, field, get_has_bit, ty) => {
            if !hash_field_path(base, hasher) {
                return false;
            }
            2_u8.hash(hasher);
            field.hash(hasher);
            get_has_bit.hash(hasher);
            ty.hash(hasher);
        }
        FieldPathStep::JsonField(base, field_name, ty) => {
            if !hash_field_path(base, hasher) {
                return false;
            }
            3_u8.hash(hasher);
            field_name.hash(hasher);
            ty.hash(hasher);
        }
        FieldPathStep::ArgumentRoot(name, ty, argument_kind) => {
            4_u8.hash(hasher);
            name.hash(hasher);
            ty.hash(hasher);
            argument_kind.hash(hasher);
        }
        FieldPathStep::GraphProperty(base, name, ty) => {
            if !hash_field_path(base, hasher) {
                return false;
            }
            5_u8.hash(hasher);
            name.hash(hasher);
            ty.hash(hasher);
        }
        FieldPathStep::NotAFieldPath => return false,
    }
    true
}

pub(super) fn grouping_expression_fingerprint(expr: &r::Expr) -> Option<u64> {
    let mut hasher = DefaultHasher::new();
    hash_grouping_expression(expr, &mut hasher).then(|| hasher.finish())
}

fn hash_grouping_expression(expr: &r::Expr, hasher: &mut DefaultHasher) -> bool {
    expr.ty().hash(hasher);
    match expr {
        r::Expr::Literal { value, .. } => {
            0_u8.hash(hasher);
            hash_value(value, hasher);
        }
        r::Expr::Parameter { binding, .. } => {
            1_u8.hash(hasher);
            match binding {
                r::ParameterBinding::Name(name) => {
                    0_u8.hash(hasher);
                    name.hash(hasher);
                }
                r::ParameterBinding::Position(position) => {
                    1_u8.hash(hasher);
                    position.hash(hasher);
                }
            }
        }
        r::Expr::ColumnRef { column, .. } => {
            2_u8.hash(hasher);
            column.id.hash(hasher);
        }
        r::Expr::GetStructField {
            expr, field_idx, ..
        } => {
            3_u8.hash(hasher);
            field_idx.hash(hasher);
            if !hash_grouping_expression(expr, hasher) {
                return false;
            }
        }
        r::Expr::GetProtoField {
            expr,
            field,
            get_has_bit,
            ..
        } => {
            4_u8.hash(hasher);
            field.hash(hasher);
            get_has_bit.hash(hasher);
            if !hash_grouping_expression(expr, hasher) {
                return false;
            }
        }
        r::Expr::GetJsonField {
            expr, field_name, ..
        } => {
            5_u8.hash(hasher);
            field_name.hash(hasher);
            if !hash_grouping_expression(expr, hasher) {
                return false;
            }
        }
        r::Expr::Cast {
            expr,
            return_null_on_error,
            collation,
            ..
        } => {
            6_u8.hash(hasher);
            collation.hash(hasher);
            return_null_on_error.hash(hasher);
            if !hash_grouping_expression(expr, hasher) {
                return false;
            }
        }
        r::Expr::FunctionCall {
            function,
            args,
            error_mode,
            collation_list,
            ..
        } => {
            if function.is_volatile() {
                return false;
            }
            7_u8.hash(hasher);
            function.hash(hasher);
            match error_mode {
                r::ErrorMode::DefaultErrorMode => 0_u8.hash(hasher),
                r::ErrorMode::SafeErrorMode => 1_u8.hash(hasher),
            }
            collation_list.hash(hasher);
            args.len().hash(hasher);
            for arg in args {
                if !hash_grouping_expression(arg, hasher) {
                    return false;
                }
            }
        }
        r::Expr::GraphGetElementProperty(property) => {
            8_u8.hash(hasher);
            property.property.name().hash(hasher);
            if !hash_grouping_expression(&property.expr, hasher) {
                return false;
            }
        }
        r::Expr::CatalogColumnRef { .. }
        | r::Expr::ArgumentRef { .. }
        | r::Expr::AggregateFunctionCall(_)
        | r::Expr::ArrayAggregate(_)
        | r::Expr::AnalyticFunctionCall(_)
        | r::Expr::MakeStruct { .. }
        | r::Expr::MakeProto { .. }
        | r::Expr::Constant { .. }
        | r::Expr::SystemVariable { .. }
        | r::Expr::SubqueryExpr(_)
        | r::Expr::WithExpr(_) => return false,
    }
    true
}

fn hash_value(value: &r::Value, hasher: &mut DefaultHasher) {
    match value {
        r::Value::Int64(value) => {
            0_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Float64(value) => {
            1_u8.hash(hasher);
            if value.is_nan() {
                u64::MAX.hash(hasher);
            } else if *value == 0.0 {
                0_u64.hash(hasher);
            } else {
                value.to_bits().hash(hasher);
            }
        }
        r::Value::Decimal(value) => {
            2_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Bool(value) => {
            3_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::String(value) => {
            4_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Bytes(value) => {
            5_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Null => 6_u8.hash(hasher),
        r::Value::Array(values) => {
            7_u8.hash(hasher);
            values.len().hash(hasher);
            for value in values {
                hash_value(value, hasher);
            }
        }
        r::Value::Struct(values) => {
            8_u8.hash(hasher);
            values.len().hash(hasher);
            for value in values {
                hash_value(value, hasher);
            }
        }
        r::Value::Date(value) => {
            9_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Timestamp(value) => {
            10_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Time(value) => {
            11_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Datetime { days, nanos } => {
            12_u8.hash(hasher);
            days.hash(hasher);
            nanos.hash(hasher);
        }
        r::Value::Json(value) => {
            13_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::Interval {
            months,
            days,
            nanos,
        } => {
            14_u8.hash(hasher);
            months.hash(hasher);
            days.hash(hasher);
            nanos.hash(hasher);
        }
        r::Value::Geography(value) => {
            19_u8.hash(hasher);
            value.clone().to_text().hash(hasher);
        }
        r::Value::Range(value) => {
            18_u8.hash(hasher);
            value.hash(hasher);
        }
        r::Value::DatePart(value) => {
            15_u8.hash(hasher);
            (*value as i32).hash(hasher);
        }
        r::Value::NormalizeMode(value) => {
            16_u8.hash(hasher);
            (*value as i32).hash(hasher);
        }
        r::Value::Enum(value) => {
            17_u8.hash(hasher);
            value.hash(hasher);
        }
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

pub(super) fn field_path(expr: &r::Expr) -> Option<(usize, Vec<String>)> {
    match field_path_step(expr) {
        FieldPathStep::Root(column) => Some((column.id, Vec::new())),
        FieldPathStep::StructField(base, field_idx, _) => {
            let Type::Struct(fields) = base.ty() else {
                return None;
            };
            let name = fields.get(field_idx)?.name.clone()?;
            let (id, mut names) = field_path(base)?;
            names.push(name);
            Some((id, names))
        }
        FieldPathStep::ProtoField(base, field, get_has_bit, _) => {
            let (id, mut names) = field_path(base)?;
            let mut name = field
                .extension_name_path()
                .map_or_else(|| field.name().to_string(), |path| path.join("."));
            if get_has_bit {
                name.insert_str(0, "has_");
            }
            names.push(name);
            Some((id, names))
        }
        FieldPathStep::JsonField(base, field_name, _)
        | FieldPathStep::GraphProperty(base, field_name, _) => {
            let (id, mut names) = field_path(base)?;
            names.push(field_name.to_string());
            Some((id, names))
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
