use super::coercion::{
    coerces_implicitly, is_float_literal_coercion, is_literal_only_coercion,
    is_narrowing_literal_coercion,
};
use super::literal::{is_literal, is_untyped_argument, is_untyped_empty_array};
use super::properties::ungroupable_description;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{GraphElementType, GraphPathType, GraphPropertyType, Type, TypeIdentity};
use std::collections::HashMap;
use std::sync::Arc;

pub(in crate::analyzer) fn common_supertype(a: &Type, b: &Type) -> Result<Option<Type>> {
    common_supertype_impl(a, b, &mut Unification::default())
}

fn common_supertype_impl(a: &Type, b: &Type, memo: &mut Unification) -> Result<Option<Type>> {
    if a == b {
        return Ok(Some(a.clone()));
    }
    if a.is_composite() || b.is_composite() {
        return composite_supertype(a, b, memo);
    }
    unify_set_impl(&ArgSet::of_plain(&[a, b]), memo)
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) struct Operand<'a> {
    pub(in crate::analyzer) ty: &'a Type,
    pub(in crate::analyzer) literal: bool,
    pub(in crate::analyzer) parameter: bool,
    pub(in crate::analyzer) fields: Fields<'a>,
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) enum Fields<'a> {
    FromType,
    Exprs(&'a [r::Expr]),
    Values(&'a [r::Value]),
}

impl<'a> Operand<'a> {
    pub(in crate::analyzer) fn of(e: &'a r::Expr) -> Self {
        let literal = is_literal(e);
        Operand {
            ty: e.ty(),
            literal,
            parameter: matches!(e, r::Expr::Parameter { .. }),
            fields: match e {
                r::Expr::MakeStruct { fields, .. } => Fields::Exprs(fields),
                r::Expr::Literal {
                    value: r::Value::Struct(values),
                    ..
                } if literal => Fields::Values(values),
                _ => Fields::FromType,
            },
        }
    }

    pub(in crate::analyzer) fn plain(ty: &'a Type) -> Self {
        Operand {
            ty,
            literal: false,
            parameter: false,
            fields: Fields::FromType,
        }
    }

    fn by_value(self, treat_parameters_as_literals: bool) -> bool {
        self.literal || (treat_parameters_as_literals && self.parameter)
    }

    pub(super) fn field(self, index: usize) -> Arg<'a> {
        let Type::Struct(struct_fields) = self.ty else {
            unreachable!("only a STRUCT argument has field arguments")
        };
        match self.fields {
            Fields::FromType => Arg::Typed(Operand::plain(&struct_fields[index].ty)),
            Fields::Exprs(exprs) => Arg::of(&exprs[index]),
            Fields::Values(values) => Arg::Typed(Operand {
                ty: &struct_fields[index].ty,
                literal: true,
                parameter: false,
                fields: match &values[index] {
                    r::Value::Struct(inner) => Fields::Values(inner),
                    _ => Fields::FromType,
                },
            }),
        }
    }
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) enum Arg<'a> {
    UntypedNull,
    UntypedEmptyArray,
    Typed(Operand<'a>),
}

impl<'a> Arg<'a> {
    pub(in crate::analyzer) fn of(e: &'a r::Expr) -> Self {
        if matches!(e, r::Expr::MakeStruct { .. }) {
            return Arg::Typed(Operand::of(e));
        }
        if is_untyped_empty_array(e) {
            return Arg::UntypedEmptyArray;
        }
        if is_untyped_argument(e) {
            return Arg::UntypedNull;
        }
        Arg::Typed(Operand::of(e))
    }

    fn is_untyped(self) -> bool {
        !matches!(self, Arg::Typed(_))
    }

    fn typed(self) -> Option<Operand<'a>> {
        match self {
            Arg::Typed(operand) => Some(operand),
            _ => None,
        }
    }

    fn type_is_simple(self) -> bool {
        match self {
            Arg::UntypedNull => true,
            Arg::UntypedEmptyArray => false,
            Arg::Typed(operand) => operand.ty.is_simple_type(),
        }
    }

    fn type_of(self) -> Type {
        match self {
            Arg::UntypedNull => Type::Int64,
            Arg::UntypedEmptyArray => Type::Array(Arc::new(Type::Int64)),
            Arg::Typed(operand) => operand.ty.clone(),
        }
    }
}

#[derive(Default)]
pub(in crate::analyzer) struct ArgSet<'a> {
    args: Vec<Arg<'a>>,
    dominant: Option<Arg<'a>>,
}

impl<'a> ArgSet<'a> {
    pub(super) fn insert(&mut self, arg: Arg<'a>, forced: bool) {
        let displaces_a_simple_dominant = self.dominant.is_some_and(Arg::type_is_simple)
            && !arg.type_is_simple()
            && !matches!(arg, Arg::UntypedEmptyArray);
        let first_typed = self.dominant.is_none() && !arg.is_untyped();
        if forced || displaces_a_simple_dominant || first_typed {
            self.dominant = Some(arg);
        }
        self.args.push(arg);
    }

    fn of_plain(types: &[&'a Type]) -> Self {
        let mut set = ArgSet::default();
        for ty in types {
            set.insert(Arg::Typed(Operand::plain(ty)), false);
        }
        set
    }

    fn typed(&self) -> impl Iterator<Item = Operand<'a>> + Clone {
        self.args.iter().copied().filter_map(Arg::typed)
    }
}

pub(super) fn specificity(ty: &Type) -> u8 {
    match ty {
        Type::DatePart | Type::NormalizeMode | Type::Enum(_) => 1,
        Type::Timestamp => 2,
        Type::Date => 7,
        Type::Time => 8,
        Type::Datetime => 9,
        Type::Bool => 10,
        Type::Uint32 => 11,
        Type::Int32 => 12,
        Type::Uint64 => 13,
        Type::Int64 => 14,
        Type::Numeric => 15,
        Type::BigNumeric => 16,
        Type::Float32 => 17,
        Type::Float64 => 18,
        Type::String => 19,
        Type::Bytes => 20,
        Type::Proto(_) => 21,
        Type::Struct(_) => 22,
        Type::Array(_) => 23,
        Type::Geography => 24,
        Type::Json => 26,
        Type::Interval => 27,
        Type::Range(_) => 29,
        Type::GraphElement(_) => 30,
        Type::Uuid => 32,
        Type::GraphPath(_) => 33,
        Type::Measure(_) => 34,
    }
}

pub(super) fn supertypes(ty: &Type) -> &'static [Type] {
    use Type::*;
    match ty {
        Int32 => &[Int64, Numeric, BigNumeric, Float64],
        Int64 => &[Numeric, BigNumeric, Float64],
        Uint32 => &[Uint64, Int64, Numeric, BigNumeric, Float64],
        Uint64 => &[Numeric, BigNumeric, Float64],
        Numeric => &[BigNumeric, Float64],
        BigNumeric => &[Float64],
        Float32 => &[Float64],
        Date => &[Datetime],
        Bool | Float64 | String | Bytes | DatePart | NormalizeMode | Enum(_) | Array(_)
        | Struct(_) | Proto(_) | Timestamp | Time | Datetime | Geography | Json | Interval
        | Range(_) | GraphElement(_) | Uuid | GraphPath(_) | Measure(_) => &[],
    }
}

pub(super) fn admits_by_value(operand: Operand<'_>, to: &Type) -> bool {
    let from = operand.ty;
    coerces_implicitly(from, to)
        || is_literal_only_coercion(from, to)
        || (operand.literal
            && (is_float_literal_coercion(from, to) || is_narrowing_literal_coercion(from, to)))
}

#[derive(PartialEq, Eq, Hash)]
enum FieldIdentity {
    FromType,
    Exprs(*const r::Expr, usize),
    Values(*const r::Value, usize),
}

#[derive(PartialEq, Eq, Hash)]
enum ArgIdentity {
    UntypedNull,
    UntypedEmptyArray,
    Typed {
        ty: TypeIdentity,
        literal: bool,
        parameter: bool,
        fields: FieldIdentity,
    },
}

impl From<Arg<'_>> for ArgIdentity {
    fn from(arg: Arg<'_>) -> Self {
        match arg {
            Arg::UntypedNull => Self::UntypedNull,
            Arg::UntypedEmptyArray => Self::UntypedEmptyArray,
            Arg::Typed(operand) => Self::Typed {
                ty: TypeIdentity(operand.ty.clone()),
                literal: operand.literal,
                parameter: operand.parameter,
                fields: match operand.fields {
                    Fields::FromType => FieldIdentity::FromType,
                    Fields::Exprs(fields) => FieldIdentity::Exprs(fields.as_ptr(), fields.len()),
                    Fields::Values(fields) => FieldIdentity::Values(fields.as_ptr(), fields.len()),
                },
            },
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
struct StructArguments {
    args: Vec<ArgIdentity>,
    dominant: Option<ArgIdentity>,
}

#[derive(Default)]
struct Unification {
    structures: HashMap<StructArguments, Option<Type>>,
    without_aliases: HashMap<TypeIdentity, Type>,
}

pub(super) fn unify_set(set: &ArgSet<'_>) -> Result<Option<Type>> {
    unify_set_impl(set, &mut Unification::default())
}

fn unify_set_impl(set: &ArgSet<'_>, memo: &mut Unification) -> Result<Option<Type>> {
    match unify_set_pass(set, false, memo)? {
        Some(ty) => Ok(Some(ty)),
        None => unify_set_pass(set, true, memo),
    }
}

fn unify_set_pass(
    set: &ArgSet<'_>,
    treat_parameters_as_literals: bool,
    memo: &mut Unification,
) -> Result<Option<Type>> {
    if set.args.is_empty() {
        return Ok(None);
    }
    for operand in set.typed() {
        match operand.ty {
            Type::Struct(_) => return common_struct_supertype_impl(set, memo),
            Type::Array(_) => return common_array_supertype(set, memo),
            Type::GraphElement(_) | Type::GraphPath(_) => return Ok(common_graph_supertype(set)),
            _ => {}
        }
    }

    let typed: Vec<Operand<'_>> = set.typed().collect();
    if typed.is_empty() {
        return Ok(Some(
            if set
                .args
                .iter()
                .any(|arg| matches!(arg, Arg::UntypedEmptyArray))
            {
                Type::Array(Arc::new(Type::Int64))
            } else {
                Type::Int64
            },
        ));
    }
    let Some(dominant) = set.dominant else {
        return Ok(None);
    };
    let dominant_ty = dominant.type_of();

    let has_floating_point = typed
        .iter()
        .any(|o| matches!(o.ty, Type::Float32 | Type::Float64));
    let has_numeric = typed.iter().any(|o| *o.ty == Type::Numeric);
    let has_bignumeric = typed.iter().any(|o| *o.ty == Type::BigNumeric);
    let allowed = |candidate: &Type| match candidate {
        Type::Float64 => has_floating_point,
        Type::Numeric => has_numeric,
        Type::BigNumeric => has_bignumeric,
        _ => true,
    };

    if typed.iter().all(|o| dominant_ty.equals(o.ty)) {
        return Ok(Some(dominant_ty));
    }

    let (by_value, non_literals): (Vec<Operand<'_>>, Vec<Operand<'_>>) = typed
        .iter()
        .partition(|o| o.by_value(treat_parameters_as_literals));

    if non_literals.is_empty() {
        let mut types: Vec<&Type> = Vec::with_capacity(typed.len() + 1);
        types.push(&dominant_ty);
        types.extend(typed.iter().map(|o| o.ty));
        return unify_set_pass(
            &ArgSet::of_plain(&types),
            treat_parameters_as_literals,
            memo,
        );
    }

    let first = non_literals[0].ty;
    let mut candidates: Vec<_> = std::iter::once(first).chain(supertypes(first)).collect();
    for o in &non_literals[1..] {
        if candidates.is_empty() {
            break;
        }
        candidates.retain(|c| *c == o.ty || supertypes(o.ty).contains(c));
    }
    candidates.sort_by_key(|ty| specificity(ty));

    for &candidate in &candidates {
        if !allowed(candidate) {
            continue;
        }
        if by_value.iter().all(|o| admits_by_value(*o, candidate)) {
            return Ok(Some(candidate.clone()));
        }
    }
    Ok(None)
}

#[cfg(test)]
pub(super) fn common_struct_supertype(set: &ArgSet<'_>) -> Result<Option<Type>> {
    common_struct_supertype_impl(set, &mut Unification::default())
}

fn common_struct_supertype_impl(set: &ArgSet<'_>, memo: &mut Unification) -> Result<Option<Type>> {
    let key = StructArguments {
        args: set.args.iter().copied().map(ArgIdentity::from).collect(),
        dominant: set.dominant.map(ArgIdentity::from),
    };
    if let Some(ty) = memo.structures.get(&key) {
        return Ok(ty.clone());
    }
    #[cfg(test)]
    crate::types::sharing_tests::record_visit();
    let ty = struct_supertype(set, memo)?;
    memo.structures.insert(key, ty.clone());
    Ok(ty)
}

fn struct_supertype(set: &ArgSet<'_>, memo: &mut Unification) -> Result<Option<Type>> {
    let Some(dominant) = set.dominant.and_then(Arg::typed) else {
        return Ok(None);
    };
    let Type::Struct(dominant_fields) = dominant.ty else {
        return Ok(None);
    };

    if set.args.iter().all(|arg| arg.type_of() == *dominant.ty) {
        return Ok(Some(dominant.ty.clone()));
    }

    let arity = dominant_fields.len();
    let mut field_sets: Vec<ArgSet<'_>> = (0..arity).map(|_| ArgSet::default()).collect();
    for (index, field_set) in field_sets.iter_mut().enumerate() {
        field_set.insert(dominant.field(index), true);
    }
    for operand in set.typed() {
        let Type::Struct(fields) = operand.ty else {
            return Ok(None);
        };
        if fields.len() != arity {
            return Ok(None);
        }
        for (index, field_set) in field_sets.iter_mut().enumerate() {
            field_set.insert(operand.field(index), false);
        }
    }

    let mut supertyped: Vec<crate::types::StructField> = Vec::with_capacity(arity);
    for (index, field_set) in field_sets.iter().enumerate() {
        let Some(mut field_ty) = unify_set_impl(field_set, memo)? else {
            return Ok(None);
        };
        if matches!(field_ty, Type::Struct(_)) && dominant.field(index).is_untyped() {
            field_ty = strip_field_aliases(&field_ty, memo);
        }
        supertyped.push(crate::types::StructField {
            name: dominant_fields[index].name.clone(),
            ty: field_ty,
        });
    }
    Ok(Some(Type::Struct(supertyped.into())))
}

fn common_graph_supertype(set: &ArgSet<'_>) -> Option<Type> {
    let mut accumulated = set.dominant?.type_of();
    for arg in &set.args {
        match arg {
            Arg::UntypedNull => continue,
            Arg::UntypedEmptyArray => return None,
            Arg::Typed(operand) => {
                accumulated = match (&accumulated, operand.ty) {
                    (Type::GraphElement(a), Type::GraphElement(b)) => {
                        Type::GraphElement(common_graph_element_supertype(a, b)?.into())
                    }
                    (Type::GraphPath(a), Type::GraphPath(b)) => Type::GraphPath(
                        GraphPathType::new(
                            common_graph_element_supertype(a.node_type(), b.node_type())?.into(),
                            common_graph_element_supertype(a.edge_type(), b.edge_type())?.into(),
                        )
                        .into(),
                    ),
                    _ => return None,
                };
            }
        }
    }
    Some(accumulated)
}

fn common_graph_element_supertype(
    a: &GraphElementType,
    b: &GraphElementType,
) -> Option<GraphElementType> {
    if !crate::ascii::same_names(a.graph_reference(), b.graph_reference())
        || a.element_kind() != b.element_kind()
    {
        return None;
    }
    let mut properties = a.property_types().to_vec();
    for property in b.property_types() {
        if let Some(existing) = a.find_property_type(property.name()) {
            if !existing.ty().equals(property.ty()) {
                return None;
            }
        } else {
            properties.push(GraphPropertyType::new(
                property.name(),
                property.ty().clone(),
            ));
        }
    }
    let mut tables = a.element_table_names().to_vec();
    for table in b.element_table_names() {
        if !tables
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(table))
        {
            tables.push(table.clone());
        }
    }
    Some(GraphElementType::new_with_element_tables(
        a.graph_reference().iter().cloned(),
        a.element_kind(),
        tables,
        properties,
    ))
}

fn strip_field_aliases(ty: &Type, memo: &mut Unification) -> Type {
    let Type::Struct(fields) = ty else {
        return ty.clone();
    };
    let key = TypeIdentity(ty.clone());
    if let Some(ty) = memo.without_aliases.get(&key) {
        return ty.clone();
    }
    #[cfg(test)]
    crate::types::sharing_tests::record_visit();
    let stripped = Type::Struct(
        fields
            .iter()
            .map(|field| crate::types::StructField {
                name: None,
                ty: strip_field_aliases(&field.ty, memo),
            })
            .collect::<Vec<_>>()
            .into(),
    );
    memo.without_aliases.insert(key, stripped.clone());
    stripped
}

fn common_array_supertype(set: &ArgSet<'_>, memo: &mut Unification) -> Result<Option<Type>> {
    let Some(dominant) = set.dominant else {
        return Ok(None);
    };
    let mut accumulated = dominant.type_of();
    for operand in set.typed() {
        let Some(next) = array_supertype(&accumulated, operand.ty, memo)? else {
            return Ok(None);
        };
        accumulated = next;
    }
    Ok(Some(accumulated))
}

fn composite_supertype(a: &Type, b: &Type, memo: &mut Unification) -> Result<Option<Type>> {
    match (a, b) {
        (Type::Array(_), Type::Array(_)) => array_supertype(a, b, memo),
        (Type::Struct(_), Type::Struct(_)) => {
            common_struct_supertype_impl(&ArgSet::of_plain(&[a, b]), memo)
        }
        _ => Ok(None),
    }
}

fn array_supertype(a: &Type, b: &Type, memo: &mut Unification) -> Result<Option<Type>> {
    match (a, b) {
        (Type::Array(a), Type::Array(b)) if a.equivalent(b) => {
            Ok(common_supertype_impl(a, b, memo)?.map(|element| Type::Array(Arc::new(element))))
        }
        _ => Ok(None),
    }
}

pub(in crate::analyzer) fn set_operation_column_supertype(
    args: &[&r::Expr],
    column: &str,
    op_type: r::SetOperationType,
    at: Span,
) -> Result<Type> {
    let Some(unified) = unify_operands(args)? else {
        return Err(Error::no_common_supertype(
            Some(at),
            format!(
                "Column {column} in {} has incompatible types: {}",
                op_type.sql(),
                args.iter()
                    .map(|e| crate::analyzer::functions::set_member_name(e))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        ));
    };
    if op_type != r::SetOperationType::UnionAll {
        reject_set_operation_column_without_grouping(&unified, column, op_type.sql(), at)?;
    }
    Ok(unified)
}

fn reject_set_operation_column_without_grouping(
    ty: &Type,
    column: &str,
    operation_sql: &str,
    at: Span,
) -> Result<()> {
    match ungroupable_description(ty) {
        Some(description) => Err(Error::type_mismatch(
            Some(at),
            format!(
                "Column {column} in {operation_sql} has type that does not support set \
                 operation comparisons: {description}"
            ),
        )),
        None => Ok(()),
    }
}

pub(in crate::analyzer) fn unify_operands(operands: &[&r::Expr]) -> Result<Option<Type>> {
    let mut set = ArgSet::default();
    for e in operands {
        set.insert(Arg::of(e), false);
    }
    unified(&set)
}

pub(in crate::analyzer) fn unify_arguments(typed: &[Operand<'_>]) -> Result<Option<Type>> {
    let mut set = ArgSet::default();
    for o in typed {
        set.insert(Arg::Typed(*o), false);
    }
    unified(&set)
}

fn unified(set: &ArgSet<'_>) -> Result<Option<Type>> {
    if set.args.is_empty() {
        return Ok(Some(Type::Int64));
    }
    unify_set(set)
}
