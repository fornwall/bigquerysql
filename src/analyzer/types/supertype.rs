use super::coercion::{coerces_by_value, coerces_implicitly};
use super::literal::{is_untyped_empty_array, is_untyped_null_argument, is_untyped_parameter};
use super::properties::ungroupable_description;
use crate::error::{Error, Result, Span};
use crate::hash::HashMap;
use crate::resolved as r;
use crate::types::{GraphElementType, GraphPathType, GraphPropertyType, StructField, Type};
use std::borrow::Cow;
use std::sync::Arc;

pub(crate) fn common_supertype(a: &Type, b: &Type) -> Option<Type> {
    unify_args([a, b].map(|ty| Arg::Typed(Operand::plain(ty))).into_iter())
}

/// Where a typed argument's value comes from, which decides the coercions it takes.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ValueSource {
    Expression,
    Parameter,
    Literal,
    /// An element of an array literal.
    LiteralElement,
}

#[derive(Clone, Copy)]
pub(crate) struct Operand<'a> {
    pub(crate) ty: &'a Type,
    pub(crate) source: ValueSource,
    pub(crate) fields: Fields<'a>,
}

#[derive(Clone, Copy)]
pub(crate) enum Fields<'a> {
    FromType,
    Exprs(&'a [r::Expr]),
    Values(&'a [r::Value]),
}

impl<'a> Operand<'a> {
    pub(crate) fn of(e: &'a r::Expr) -> Self {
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

    pub(crate) fn plain(ty: &'a Type) -> Self {
        Operand {
            ty,
            source: ValueSource::Expression,
            fields: Fields::FromType,
        }
    }

    /// An element, of type `ty`, of `array`; or the value a range or measure `array` holds.
    pub(crate) fn element_of(ty: &'a Type, array: &r::Expr) -> Self {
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
pub(crate) enum Untyped {
    /// A `NULL` literal or an `ERROR` call.
    Null,
    Parameter,
    EmptyArray,
}

#[derive(Clone, Copy)]
pub(crate) enum Arg<'a> {
    Untyped(Untyped),
    Typed(Operand<'a>),
}

impl<'a> Arg<'a> {
    pub(crate) fn of(e: &'a r::Expr) -> Self {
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

    pub(crate) fn typed(self) -> Option<Operand<'a>> {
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

    pub(crate) fn type_of(self) -> Type {
        match self {
            Arg::Untyped(Untyped::EmptyArray) => Type::Array(Arc::new(Type::Int64)),
            Arg::Untyped(_) => Type::Int64,
            Arg::Typed(operand) => operand.ty.clone(),
        }
    }
}

#[derive(Default)]
struct ArgSet<'a> {
    args: Vec<Arg<'a>>,
    dominant: Option<Arg<'a>>,
}

impl<'a> ArgSet<'a> {
    fn insert(&mut self, arg: Arg<'a>) {
        let displaces_a_simple_dominant = self.dominant.is_some_and(Arg::type_is_simple)
            && !arg.type_is_simple()
            && !matches!(arg, Arg::Untyped(Untyped::EmptyArray));
        let first_typed = self.dominant.is_none() && !arg.is_untyped();
        if displaces_a_simple_dominant || first_typed {
            self.dominant = Some(arg);
        }
        self.args.push(arg);
    }

    fn of_plain(types: impl IntoIterator<Item = &'a Type>) -> Self {
        let types = types.into_iter();
        types.map(|ty| Arg::Typed(Operand::plain(ty))).collect()
    }

    fn typed(&self) -> impl Iterator<Item = Operand<'a>> + Clone {
        self.args.iter().copied().filter_map(Arg::typed)
    }
}

impl<'a> FromIterator<Arg<'a>> for ArgSet<'a> {
    fn from_iter<T: IntoIterator<Item = Arg<'a>>>(args: T) -> Self {
        let mut set = ArgSet::default();
        for arg in args {
            set.insert(arg);
        }
        set
    }
}

/// The types `ty` coerces to implicitly, most specific first.
pub(super) fn supertypes(ty: &Type) -> &'static [Type] {
    use Type::*;
    match ty {
        Int64 => &[Numeric, BigNumeric, Float64],
        Numeric => &[BigNumeric, Float64],
        BigNumeric => &[Float64],
        Date => &[Datetime],
        Bool | Float64 | String | Bytes | DatePart | Enum(_) | Array(_) | Struct(_) | Timestamp
        | Time | Datetime | Geography | Json | Interval | Range(_) | GraphElement(_)
        | GraphPath(_) | Measure(_) => &[],
    }
}

/// What an argument contributes to the common supertype of `STRUCT`s, by address.
#[derive(PartialEq, Eq, Hash)]
enum ArgIdentity {
    Untyped(Untyped),
    /// The fields of its type, or `None` when it is no `STRUCT`, and of its value.
    Typed(Option<*const Vec<StructField>>, ValueSource, *const ()),
}

impl From<Arg<'_>> for ArgIdentity {
    fn from(arg: Arg<'_>) -> Self {
        match arg {
            Arg::Untyped(untyped) => Self::Untyped(untyped),
            Arg::Typed(operand) => Self::Typed(
                match operand.ty {
                    Type::Struct(fields) => Some(Arc::as_ptr(fields)),
                    _ => None,
                },
                operand.source,
                match operand.fields {
                    Fields::FromType => std::ptr::null(),
                    Fields::Exprs(fields) => fields.as_ptr().cast(),
                    Fields::Values(fields) => fields.as_ptr().cast(),
                },
            ),
        }
    }
}

/// The common supertypes of the `STRUCT`s in one call of [`unify_args`], by the arguments and then
/// the dominant one, since the arguments' types can hold the same `STRUCT`s at exponentially many
/// paths. Every `STRUCT` among the arguments is a part of the call's.
type StructSupertypes = HashMap<Vec<ArgIdentity>, Option<Type>>;

fn unify_set(set: &ArgSet<'_>, known: &mut StructSupertypes) -> Option<Type> {
    unify_set_pass(set, false, known).or_else(|| unify_set_pass(set, true, known))
}

fn unify_set_pass(
    set: &ArgSet<'_>,
    treat_parameters_as_literals: bool,
    known: &mut StructSupertypes,
) -> Option<Type> {
    if set.args.is_empty() {
        return None;
    }
    for operand in set.typed() {
        match operand.ty {
            Type::Struct(_) => return common_struct_supertype(set, known),
            Type::Array(_) => return common_array_supertype(set, known),
            Type::GraphElement(_) | Type::GraphPath(_) => return common_graph_supertype(set),
            _ => {}
        }
    }

    let typed = set.typed();
    if typed.clone().next().is_none() {
        let mut args = set.args.iter();
        let array = args.find(|arg| matches!(arg, Arg::Untyped(Untyped::EmptyArray)));
        return Some(array.map_or(Type::Int64, |array| array.type_of()));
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
        return unify_set_pass(
            &ArgSet::of_plain(types),
            treat_parameters_as_literals,
            known,
        );
    };
    std::iter::once(first.ty)
        .chain(supertypes(first.ty))
        .find(|&candidate| {
            let offered = match candidate {
                Type::Float64 | Type::Numeric | Type::BigNumeric => {
                    typed.clone().any(|o| o.ty == candidate)
                }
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

fn common_struct_supertype(set: &ArgSet<'_>, known: &mut StructSupertypes) -> Option<Type> {
    let args = set.args.iter().chain(&set.dominant);
    let key = args.copied().map(ArgIdentity::from).collect();
    if let Some(ty) = known.get(&key) {
        return ty.clone();
    }
    let ty = struct_supertype(set, known);
    known.insert(key, ty.clone());
    ty
}

fn struct_supertype(set: &ArgSet<'_>, known: &mut StructSupertypes) -> Option<Type> {
    let dominant = set.dominant.and_then(Arg::typed)?;
    let Type::Struct(dominant_fields) = dominant.ty else {
        return None;
    };

    if set.args.iter().all(|arg| arg.type_of() == *dominant.ty) {
        return Some(dominant.ty.clone());
    }

    let arity = dominant_fields.len();
    let field_set = |index| ArgSet {
        args: vec![dominant.field(index)],
        dominant: Some(dominant.field(index)),
    };
    let mut field_sets: Vec<ArgSet<'_>> = (0..arity).map(field_set).collect();
    for operand in set.typed() {
        let Type::Struct(fields) = operand.ty else {
            return None;
        };
        if fields.len() != arity {
            return None;
        }
        for (index, field_set) in field_sets.iter_mut().enumerate() {
            field_set.insert(operand.field(index));
        }
    }

    let mut supertyped: Vec<StructField> = Vec::with_capacity(arity);
    for (index, field_set) in field_sets.iter().enumerate() {
        let mut field_ty = unify_set(field_set, known)?;
        if matches!(field_ty, Type::Struct(_)) && dominant.field(index).is_untyped() {
            field_ty = without_field_names(&field_ty, &mut HashMap::default());
        }
        supertyped.push(StructField {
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
                        GraphPathType {
                            node_type: common_graph_element_supertype(&a.node_type, &b.node_type)?
                                .into(),
                            edge_type: common_graph_element_supertype(&a.edge_type, &b.edge_type)?
                                .into(),
                        }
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
    let agree = |property: &GraphPropertyType| {
        let other = a.find_property_type(&property.name);
        other.is_none_or(|other| other.ty.equals(&property.ty))
    };
    if !crate::ascii::same_names(&a.graph_reference, &b.graph_reference)
        || a.kind != b.kind
        || !b.property_types.iter().all(agree)
    {
        return None;
    }
    Some(GraphElementType::new(
        &a.graph_reference,
        a.kind,
        a.element_table_names.iter().chain(&b.element_table_names),
        [&a.property_types[..], &b.property_types].concat(),
    ))
}

/// `ty` without the names of its fields and of their fields; `known` holds the `STRUCT`s that the
/// type shares.
fn without_field_names(ty: &Type, known: &mut HashMap<*const Vec<StructField>, Type>) -> Type {
    let Type::Struct(fields) = ty else {
        return ty.clone();
    };
    if let Some(unnamed) = known.get(&Arc::as_ptr(fields)) {
        return unnamed.clone();
    }
    let unnamed = |field: &StructField| StructField::unnamed(without_field_names(&field.ty, known));
    let unnamed = Type::Struct(Arc::new(fields.iter().map(unnamed).collect()));
    known.insert(Arc::as_ptr(fields), unnamed.clone());
    unnamed
}

/// Elements do not coerce, so their types differ at most in the names of fields and in the
/// element tables of a graph.
fn common_array_supertype(set: &ArgSet<'_>, known: &mut StructSupertypes) -> Option<Type> {
    let Type::Array(dominant) = set.dominant?.type_of() else {
        return None;
    };
    let mut elements = vec![&*dominant];
    for operand in set.typed() {
        match operand.ty {
            Type::Array(element) if element.equivalent(&dominant) => elements.push(element),
            _ => return None,
        }
    }
    unify_set(&ArgSet::of_plain(elements), known).map(|element| Type::Array(Arc::new(element)))
}

pub(crate) fn set_operation_column_supertype(
    args: &[Cow<'_, r::Expr>],
    column: &dyn Fn() -> String,
    op_type: r::SetOperationType,
    at: Span,
) -> Result<Type> {
    let Some(unified) = unify_args(args.iter().map(|e| Arg::of(e))) else {
        reject!(
            at,
            "Column {} in {} has incompatible types: {}",
            column(),
            op_type.sql(),
            args.iter()
                .map(|e| crate::analyzer::functions::set_member_name(e))
                .collect::<Vec<_>>()
                .join(", ")
        );
    };
    if op_type != r::SetOperationType::UnionAll
        && let Some(description) = ungroupable_description(&unified)
    {
        return Err(Error::type_mismatch(
            at,
            format!(
                "Column {} in {} has type that does not support set operation comparisons: \
                 {description}",
                column(),
                op_type.sql(),
            ),
        ));
    }
    Ok(unified)
}

/// The type `args` have in common; `INT64` when there are none.
pub(crate) fn unify_args<'a>(args: impl Iterator<Item = Arg<'a>> + Clone) -> Option<Type> {
    let mut typed = args.clone().filter_map(Arg::typed);
    if let Some(first) = typed.next()
        && first.ty.is_simple_type()
        && typed.all(|o| o.ty == first.ty)
    {
        return Some(first.ty.clone());
    }
    let set: ArgSet<'_> = args.collect();
    if set.args.is_empty() {
        return Some(Type::Int64);
    }
    unify_set(&set, &mut StructSupertypes::default())
}
