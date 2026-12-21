use super::coercion::{coerces_by_value, coerces_implicitly};
use super::literal::{is_untyped_empty_array, is_untyped_null_argument, is_untyped_parameter};
use super::properties::ungroupable_description;
use crate::ascii::EqIgnoreCase as _;
use crate::error::{Error, Result, Span};
use crate::resolved as r;
use crate::types::{GraphElementType, GraphPathType, GraphPropertyType, Type, TypeIdentity};
use std::collections::HashMap;
use std::sync::Arc;

pub(in crate::analyzer) fn common_supertype(a: &Type, b: &Type) -> Option<Type> {
    common_supertype_impl(a, b, &mut Unification::default())
}

fn common_supertype_impl(a: &Type, b: &Type, memo: &mut Unification) -> Option<Type> {
    if a == b {
        return Some(a.clone());
    }
    if a.is_composite() || b.is_composite() {
        return composite_supertype(a, b, memo);
    }
    unify_set_impl(&ArgSet::of_plain([a, b]), memo)
}

/// Where a typed argument's value comes from, which decides the coercions it takes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::analyzer) enum ValueSource {
    Expression,
    Parameter,
    Literal,
    /// An element of an array literal.
    LiteralElement,
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) struct Operand<'a> {
    pub(in crate::analyzer) ty: &'a Type,
    pub(in crate::analyzer) source: ValueSource,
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
        let (source, fields) = match e {
            r::Expr::Parameter { .. } => (ValueSource::Parameter, Fields::FromType),
            r::Expr::MakeStruct { fields, .. } => (ValueSource::Expression, Fields::Exprs(fields)),
            r::Expr::Literal {
                value,
                has_explicit_type: false,
                ..
            } => (
                ValueSource::Literal,
                match value {
                    r::Value::Struct(values) => Fields::Values(values),
                    _ => Fields::FromType,
                },
            ),
            _ => (ValueSource::Expression, Fields::FromType),
        };
        Operand {
            ty: e.ty(),
            source,
            fields,
        }
    }

    pub(in crate::analyzer) fn plain(ty: &'a Type) -> Self {
        Operand {
            ty,
            source: ValueSource::Expression,
            fields: Fields::FromType,
        }
    }

    /// An element, of type `ty`, of `array`; or the value a range or measure `array` holds.
    pub(in crate::analyzer) fn element_of(ty: &'a Type, array: &r::Expr) -> Self {
        Operand {
            ty,
            source: match Operand::of(array).source {
                ValueSource::Literal => ValueSource::LiteralElement,
                source => source,
            },
            fields: Fields::FromType,
        }
    }

    pub(super) fn is_literal(self) -> bool {
        matches!(
            self.source,
            ValueSource::Literal | ValueSource::LiteralElement
        )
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
                source: ValueSource::Literal,
                fields: match &values[index] {
                    r::Value::Struct(inner) => Fields::Values(inner),
                    _ => Fields::FromType,
                },
            }),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(in crate::analyzer) enum Untyped {
    /// A `NULL` literal or an `ERROR` call.
    Null,
    Parameter,
    EmptyArray,
}

#[derive(Clone, Copy)]
pub(in crate::analyzer) enum Arg<'a> {
    Untyped(Untyped),
    Typed(Operand<'a>),
}

impl<'a> Arg<'a> {
    pub(in crate::analyzer) fn of(e: &'a r::Expr) -> Self {
        if is_untyped_null_argument(e) {
            Arg::Untyped(Untyped::Null)
        } else if is_untyped_parameter(e) {
            Arg::Untyped(Untyped::Parameter)
        } else if is_untyped_empty_array(e) {
            Arg::Untyped(Untyped::EmptyArray)
        } else {
            Arg::Typed(Operand::of(e))
        }
    }

    fn is_untyped(self) -> bool {
        matches!(self, Arg::Untyped(_))
    }

    pub(in crate::analyzer) fn typed(self) -> Option<Operand<'a>> {
        match self {
            Arg::Typed(operand) => Some(operand),
            Arg::Untyped(_) => None,
        }
    }

    fn type_is_simple(self) -> bool {
        match self {
            Arg::Untyped(untyped) => untyped != Untyped::EmptyArray,
            Arg::Typed(operand) => operand.ty.is_simple_type(),
        }
    }

    pub(in crate::analyzer) fn type_of(self) -> Type {
        match self {
            Arg::Untyped(Untyped::EmptyArray) => Type::Array(Arc::new(Type::Int64)),
            Arg::Untyped(_) => Type::Int64,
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
            && !matches!(arg, Arg::Untyped(Untyped::EmptyArray));
        let first_typed = self.dominant.is_none() && !arg.is_untyped();
        if forced || displaces_a_simple_dominant || first_typed {
            self.dominant = Some(arg);
        }
        self.args.push(arg);
    }

    fn of_plain(types: impl IntoIterator<Item = &'a Type>) -> Self {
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

/// The types `ty` coerces to implicitly, most specific first.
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

#[derive(PartialEq, Eq, Hash)]
enum FieldIdentity {
    FromType,
    Exprs(*const r::Expr, usize),
    Values(*const r::Value, usize),
}

#[derive(PartialEq, Eq, Hash)]
enum ArgIdentity {
    Untyped(Untyped),
    Typed(TypeIdentity, ValueSource, FieldIdentity),
}

impl From<Arg<'_>> for ArgIdentity {
    fn from(arg: Arg<'_>) -> Self {
        match arg {
            Arg::Untyped(untyped) => Self::Untyped(untyped),
            Arg::Typed(operand) => Self::Typed(
                TypeIdentity(operand.ty.clone()),
                operand.source,
                match operand.fields {
                    Fields::FromType => FieldIdentity::FromType,
                    Fields::Exprs(fields) => FieldIdentity::Exprs(fields.as_ptr(), fields.len()),
                    Fields::Values(fields) => FieldIdentity::Values(fields.as_ptr(), fields.len()),
                },
            ),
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

pub(super) fn unify_set(set: &ArgSet<'_>) -> Option<Type> {
    unify_set_impl(set, &mut Unification::default())
}

fn unify_set_impl(set: &ArgSet<'_>, memo: &mut Unification) -> Option<Type> {
    unify_set_pass(set, false, memo).or_else(|| unify_set_pass(set, true, memo))
}

fn unify_set_pass(
    set: &ArgSet<'_>,
    treat_parameters_as_literals: bool,
    memo: &mut Unification,
) -> Option<Type> {
    if set.args.is_empty() {
        return None;
    }
    for operand in set.typed() {
        match operand.ty {
            Type::Struct(_) => return common_struct_supertype_impl(set, memo),
            Type::Array(_) => return common_array_supertype(set, memo),
            Type::GraphElement(_) | Type::GraphPath(_) => return common_graph_supertype(set),
            _ => {}
        }
    }

    let typed = set.typed();
    if typed.clone().next().is_none() {
        return Some(unify_untyped(&set.args));
    }
    let dominant = set.dominant?.type_of();
    if typed.clone().all(|o| dominant.equals(o.ty)) {
        return Some(dominant);
    }

    let by_value = |o: Operand<'_>| {
        o.is_literal() || treat_parameters_as_literals && o.source == ValueSource::Parameter
    };
    let Some(first) = typed.clone().find(|o| !by_value(*o)) else {
        let types = std::iter::once(&dominant).chain(typed.map(|o| o.ty));
        return unify_set_pass(&ArgSet::of_plain(types), treat_parameters_as_literals, memo);
    };
    let is_float = |ty: &Type| matches!(ty, Type::Float32 | Type::Float64);
    std::iter::once(first.ty)
        .chain(supertypes(first.ty))
        .find(|&candidate| {
            let offered = match candidate {
                Type::Float64 => typed.clone().any(|o| is_float(o.ty)),
                Type::Numeric | Type::BigNumeric => typed.clone().any(|o| o.ty == candidate),
                _ => true,
            };
            offered
                && typed.clone().all(|o| {
                    coerces_implicitly(o.ty, candidate)
                        || by_value(o) && coerces_by_value(o, candidate)
                })
        })
        .cloned()
}

fn unify_untyped(args: &[Arg<'_>]) -> Type {
    args.iter()
        .find(|arg| matches!(arg, Arg::Untyped(Untyped::EmptyArray)))
        .map_or(Type::Int64, |array| array.type_of())
}

#[cfg(test)]
pub(super) fn common_struct_supertype(set: &ArgSet<'_>) -> Option<Type> {
    common_struct_supertype_impl(set, &mut Unification::default())
}

fn common_struct_supertype_impl(set: &ArgSet<'_>, memo: &mut Unification) -> Option<Type> {
    let key = StructArguments {
        args: set.args.iter().copied().map(ArgIdentity::from).collect(),
        dominant: set.dominant.map(ArgIdentity::from),
    };
    if let Some(ty) = memo.structures.get(&key) {
        return ty.clone();
    }
    let ty = struct_supertype(set, memo);
    memo.structures.insert(key, ty.clone());
    ty
}

fn struct_supertype(set: &ArgSet<'_>, memo: &mut Unification) -> Option<Type> {
    let dominant = set.dominant.and_then(Arg::typed)?;
    let Type::Struct(dominant_fields) = dominant.ty else {
        return None;
    };

    if set.args.iter().all(|arg| arg.type_of() == *dominant.ty) {
        return Some(dominant.ty.clone());
    }

    let arity = dominant_fields.len();
    let mut field_sets: Vec<ArgSet<'_>> = (0..arity).map(|_| ArgSet::default()).collect();
    for (index, field_set) in field_sets.iter_mut().enumerate() {
        field_set.insert(dominant.field(index), true);
    }
    for operand in set.typed() {
        let Type::Struct(fields) = operand.ty else {
            return None;
        };
        if fields.len() != arity {
            return None;
        }
        for (index, field_set) in field_sets.iter_mut().enumerate() {
            field_set.insert(operand.field(index), false);
        }
    }

    let mut supertyped: Vec<crate::types::StructField> = Vec::with_capacity(arity);
    for (index, field_set) in field_sets.iter().enumerate() {
        let mut field_ty = unify_set_impl(field_set, memo)?;
        if matches!(field_ty, Type::Struct(_)) && dominant.field(index).is_untyped() {
            field_ty = strip_field_aliases(&field_ty, memo);
        }
        supertyped.push(crate::types::StructField {
            name: dominant_fields[index].name.clone(),
            ty: field_ty,
        });
    }
    Some(Type::Struct(supertyped.into()))
}

fn common_graph_supertype(set: &ArgSet<'_>) -> Option<Type> {
    let mut accumulated = set.dominant?.type_of();
    for arg in &set.args {
        match arg {
            Arg::Untyped(Untyped::EmptyArray) => return None,
            Arg::Untyped(_) => continue,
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
        if !tables.iter().any(|existing| existing.eq_ignore_case(table)) {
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

fn common_array_supertype(set: &ArgSet<'_>, memo: &mut Unification) -> Option<Type> {
    let mut accumulated = set.dominant?.type_of();
    for operand in set.typed() {
        accumulated = array_supertype(&accumulated, operand.ty, memo)?;
    }
    Some(accumulated)
}

fn composite_supertype(a: &Type, b: &Type, memo: &mut Unification) -> Option<Type> {
    match (a, b) {
        (Type::Array(_), Type::Array(_)) => array_supertype(a, b, memo),
        (Type::Struct(_), Type::Struct(_)) => {
            common_struct_supertype_impl(&ArgSet::of_plain([a, b]), memo)
        }
        _ => None,
    }
}

fn array_supertype(a: &Type, b: &Type, memo: &mut Unification) -> Option<Type> {
    match (a, b) {
        (Type::Array(a), Type::Array(b)) if a.equivalent(b) => {
            common_supertype_impl(a, b, memo).map(|element| Type::Array(Arc::new(element)))
        }
        _ => None,
    }
}

pub(in crate::analyzer) fn set_operation_column_supertype(
    args: &[&r::Expr],
    column: &str,
    op_type: r::SetOperationType,
    at: Span,
) -> Result<Type> {
    let Some(unified) = unify_args(args.iter().map(|e| Arg::of(e))) else {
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

/// The type `args` have in common; `INT64` when there are none.
pub(in crate::analyzer) fn unify_args<'a>(
    args: impl Iterator<Item = Arg<'a>> + Clone,
) -> Option<Type> {
    let mut typed = args.clone().filter_map(Arg::typed);
    if let Some(first) = typed.next()
        && first.ty.is_simple_type()
        && typed.all(|o| o.ty == first.ty)
    {
        return Some(first.ty.clone());
    }
    let mut set = ArgSet::default();
    for arg in args {
        set.insert(arg, false);
    }
    if set.args.is_empty() {
        return Some(Type::Int64);
    }
    unify_set(&set)
}
