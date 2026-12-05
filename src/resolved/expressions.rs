use super::*;
use crate::Span;
use crate::function::ArgumentCardinality;
use crate::labelled_enum::labelled_enum;
use crate::types::{Collation, DateTimestampPart, Type};
use std::sync::Arc;

/// Links a `FLOAT64` literal to its spelling in the analyzed SQL, so a later
/// coercion to `NUMERIC` can use the written digits.
///
/// The default links no spelling. All ids compare equal.
#[derive(Debug, Clone, Copy, Default)]
pub struct FloatLiteralId(u32);

impl FloatLiteralId {
    pub(crate) fn new(index: usize) -> Self {
        Self(u32::try_from(index).expect("a statement cannot contain more than u32::MAX literals"))
    }

    pub(crate) fn index(self) -> Option<usize> {
        usize::try_from(self.0).ok().filter(|index| *index != 0)
    }
}

impl PartialEq for FloatLiteralId {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for FloatLiteralId {}

/// One parameter of the signature a call matched.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct SignatureArgument {
    /// The parameter's concrete type; `None` when the call left it untyped.
    pub ty: Option<Type>,
    pub cardinality: ArgumentCardinality,
    /// How many of the call's arguments this parameter matched.
    pub occurrences: usize,
    name: SignatureArgumentName,
}

#[derive(Clone)]
enum SignatureArgumentName {
    Static(&'static str),
    Owned(Option<Arc<String>>),
}

impl SignatureArgumentName {
    fn as_deref(&self) -> Option<&str> {
        match self {
            Self::Static(name) => Some(name),
            Self::Owned(name) => name.as_deref().map(String::as_str),
        }
    }
}

impl std::fmt::Debug for SignatureArgumentName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.as_deref().fmt(f)
    }
}

impl PartialEq for SignatureArgumentName {
    fn eq(&self, other: &Self) -> bool {
        self.as_deref() == other.as_deref()
    }
}

impl SignatureArgument {
    pub(crate) fn typed(
        ty: Type,
        cardinality: ArgumentCardinality,
        occurrences: usize,
    ) -> SignatureArgument {
        SignatureArgument {
            ty: Some(ty),
            cardinality,
            occurrences,
            name: SignatureArgumentName::Owned(None),
        }
    }

    /// A required parameter that matched one argument.
    pub fn required(ty: Type) -> SignatureArgument {
        SignatureArgument::typed(ty, ArgumentCardinality::Required, 1)
    }

    /// A repeated parameter that matched `occurrences` arguments.
    pub fn repeated(ty: Type, occurrences: usize) -> SignatureArgument {
        SignatureArgument::typed(ty, ArgumentCardinality::Repeated, occurrences)
    }

    /// An optional parameter that matched `occurrences` (zero or one) arguments.
    pub fn optional(ty: Type, occurrences: usize) -> SignatureArgument {
        SignatureArgument::typed(ty, ArgumentCardinality::Optional, occurrences)
    }

    pub(crate) fn any_type(cardinality: ArgumentCardinality) -> SignatureArgument {
        SignatureArgument {
            ty: None,
            cardinality,
            occurrences: 0,
            name: SignatureArgumentName::Owned(None),
        }
    }

    /// Sets or clears the parameter's name.
    #[must_use]
    pub fn named(self, name: Option<&'static str>) -> SignatureArgument {
        SignatureArgument {
            name: name.map_or(
                SignatureArgumentName::Owned(None),
                SignatureArgumentName::Static,
            ),
            ..self
        }
    }

    /// Sets or clears the parameter's name from an owned string.
    #[must_use]
    pub fn named_owned(self, name: Option<String>) -> SignatureArgument {
        SignatureArgument {
            name: SignatureArgumentName::Owned(name.map(Arc::new)),
            ..self
        }
    }

    /// The parameter's name, if the signature names it.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Whether the parameter has a concrete type.
    pub fn has_concrete_type(&self) -> bool {
        self.ty.is_some()
    }

    /// Whether the parameter matched no argument of the call.
    pub fn supplies_no_argument(&self) -> bool {
        self.occurrences == 0
    }
}

/// The signature a function call matched, stored compactly when each parameter
/// is required, unnamed and typed exactly as its argument.
#[derive(Debug, Clone, PartialEq)]
pub struct CallSignature(CallSignatureRepr);

#[derive(Debug, Clone, PartialEq)]
pub(super) enum CallSignatureRepr {
    EachArgumentRequired,
    Concrete(Box<[SignatureArgument]>),
}

impl CallSignature {
    pub(crate) fn of(arguments: Vec<SignatureArgument>, args: &[Expr]) -> CallSignature {
        let each_argument_required = arguments.len() == args.len()
            && arguments.iter().zip(args).all(|(argument, arg)| {
                argument.cardinality == ArgumentCardinality::Required
                    && argument.occurrences == 1
                    && argument.ty.as_ref() == Some(arg.ty())
                    && argument.name().is_none()
            });
        if each_argument_required {
            return CallSignature::each_argument_required();
        }
        CallSignature(CallSignatureRepr::Concrete(arguments.into()))
    }

    /// The signature with one required parameter per argument, typed as the argument.
    pub fn each_argument_required() -> CallSignature {
        CallSignature(CallSignatureRepr::EachArgumentRequired)
    }

    /// The signature's parameters, given the call's arguments.
    pub fn arguments(&self, args: &[Expr]) -> Vec<SignatureArgument> {
        match &self.0 {
            CallSignatureRepr::EachArgumentRequired => args
                .iter()
                .map(|arg| SignatureArgument::required(arg.ty().clone()))
                .collect(),
            CallSignatureRepr::Concrete(arguments) => arguments.to_vec(),
        }
    }

    pub(super) fn repr(&self) -> &CallSignatureRepr {
        &self.0
    }
}

/// An ordering key's `NULLS FIRST` or `NULLS LAST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum NullOrderMode {
    /// Neither was written.
    Unspecified,
    NullsFirst,
    NullsLast,
}

/// Whether a call returns `NULL` instead of raising an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ErrorMode {
    /// The call raises its errors.
    #[default]
    DefaultErrorMode,
    /// The call was written with the `SAFE.` prefix.
    SafeErrorMode,
}

/// The collation a call operates under and the collation of its result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct OperationCollation(Option<Box<CallCollation>>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CallCollation {
    operation: Option<Collation>,
    result: Collation,
}

impl OperationCollation {
    /// A call with no collation, as most calls are.
    pub const fn new() -> Self {
        Self(None)
    }

    /// A call operating under `collation`, with an uncollated result.
    pub fn one(collation: Collation) -> Self {
        Self(Some(Box::new(CallCollation {
            operation: Some(collation),
            result: Collation::Unspecified,
        })))
    }

    /// Replaces the result collation.
    #[must_use]
    pub fn with_result(mut self, collation: Collation) -> Self {
        if collation.is_specified() {
            self.0
                .get_or_insert_with(|| {
                    Box::new(CallCollation {
                        operation: None,
                        result: Collation::Unspecified,
                    })
                })
                .result = collation;
        } else if let Some(state) = &mut self.0 {
            state.result = Collation::Unspecified;
            if state.operation.is_none() {
                self.0 = None;
            }
        }
        self
    }

    /// The collation of the call's result.
    pub fn result(&self) -> &Collation {
        self.0
            .as_deref()
            .map_or(&Collation::Unspecified, |state| &state.result)
    }

    /// The collation the call compares or matches strings under, if any.
    pub fn operation(&self) -> Option<&Collation> {
        self.0.as_deref().and_then(|state| state.operation.as_ref())
    }
}

/// A resolved scalar expression; [`ty`](Expr::ty) gives its type.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum Expr {
    /// A constant; `has_explicit_type` marks a type that coercion must keep, as
    /// for `DATE '2024-01-01'` or a folded cast, unlike a bare literal such as `1`.
    Literal {
        value: Value,
        ty: Type,
        has_explicit_type: bool,
        float_literal_id: FloatLiteralId,
    },
    /// A column read; `is_correlated` marks a column of an enclosing query.
    ColumnRef {
        column: ResolvedColumn,
        is_correlated: bool,
    },
    /// A declared graph property read by a measure, without a physical catalog column.
    CatalogColumnRef {
        name: Arc<str>,
        ty: Type,
    },
    /// A read of a routine's argument, by name, inside the routine's body.
    ArgumentRef {
        name: String,
        ty: Type,
        argument_kind: ArgumentKind,
        parse_location: Option<Span>,
    },
    /// A scalar function or operator call.
    FunctionCall {
        hint_list: Vec<ResolvedOption>,
        function: crate::Function,
        written_alias: WrittenAlias,
        args: Vec<Expr>,
        collation_list: OperationCollation,
        ty: Type,
        error_mode: ErrorMode,
        signature: CallSignature,
    },
    AggregateFunctionCall(Box<AggregateCall>),
    ArrayAggregate(Box<ArrayAggregate>),
    AnalyticFunctionCall(Box<AnalyticCall>),
    /// A query parameter (`@name` or `?`).
    Parameter {
        binding: ParameterBinding,
        ty: Type,
        declaration: ParameterDeclaration,
    },
    /// A named constant from the catalog.
    Constant {
        constant: Arc<dyn crate::catalog::Constant>,
        ty: Type,
    },
    /// A read of a system variable such as `@@time_zone`.
    SystemVariable {
        name_path: &'static [&'static str],
        ty: Type,
    },
    /// `CAST`, `SAFE_CAST` (`return_null_on_error`) or a coercion the analyzer inserted.
    Cast {
        expr: Box<Expr>,
        ty: Type,
        collation: Collation,
        return_null_on_error: bool,
        format: Option<Box<CastFormat>>,
    },
    /// A struct value built from one expression per field.
    MakeStruct {
        fields: Vec<Expr>,
        ty: Type,
    },
    /// A protocol buffer value built from field values.
    MakeProto {
        fields: Vec<MakeProtoField>,
        ty: Type,
    },
    SubqueryExpr(Box<SubqueryExpr>),
    /// A struct field read; `field_expr_is_positional` marks access by position
    /// rather than by name.
    GetStructField {
        expr: Box<Expr>,
        field_idx: usize,
        ty: Type,
        field_expr_is_positional: bool,
    },
    /// A protocol buffer field read; `get_has_bit` asks whether the field is set.
    GetProtoField {
        expr: Box<Expr>,
        field: crate::types::ProtoField,
        get_has_bit: bool,
        ty: Type,
    },
    /// A JSON member read with field access syntax, such as `json_col.name`.
    GetJsonField {
        expr: Box<Expr>,
        field_name: String,
        ty: Type,
    },
    WithExpr(Box<WithExpr>),
    GraphGetElementProperty(Box<GraphGetElementProperty>),
}

/// The `WITH(name AS value, ..., result)` expression: computed columns visible
/// to later assignments and to the result.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct WithExpr {
    pub assignment_list: Vec<ComputedColumn>,
    pub expr: Expr,
    pub ty: Type,
}

/// An aggregate function call.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AggregateCall {
    pub hint_list: Vec<ResolvedOption>,
    pub function: crate::Function,
    pub written_alias: WrittenAlias,
    pub args: Vec<Expr>,
    pub collation_list: OperationCollation,
    pub distinct: bool,
    pub null_handling: NullHandlingModifier,
    pub where_expr: Option<Box<Expr>>,
    /// The `HAVING MAX` or `HAVING MIN` modifier.
    pub having_modifier: Option<Box<AggregateHavingModifier>>,
    pub order_by_item_list: Box<[OrderByItem]>,
    pub limit: Option<Box<Expr>>,
    /// The `GROUP BY` of a multi-level aggregate call.
    pub multi_level: Option<Box<AggregateGrouping>>,
    pub ty: Type,
    pub error_mode: ErrorMode,
    pub signature: CallSignature,
}

/// The grouping inside a multi-level aggregate call.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AggregateGrouping {
    pub group_by_list: Vec<ComputedColumn>,
    pub hint_list: Vec<ResolvedOption>,
    pub aggregate_list: Vec<ComputedColumn>,
    pub having_expr: Option<Box<Expr>>,
}

/// A window function call; [`AnalyticScan`] computes it.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AnalyticCall {
    pub hint_list: Vec<ResolvedOption>,
    pub function: crate::Function,
    pub written_alias: WrittenAlias,
    pub args: Vec<Expr>,
    pub collation_list: OperationCollation,
    pub distinct: bool,
    pub null_handling: NullHandlingModifier,
    pub where_expr: Option<Box<Expr>>,
    pub window_frame: Option<Box<WindowFrame>>,
    pub ty: Type,
    pub error_mode: ErrorMode,
    pub signature: CallSignature,
}

/// Which of a builtin function's names a call was written with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WrittenAlias {
    /// The function's own name.
    #[default]
    Canonical,
    /// The alias at this index of the function's registered aliases.
    Alias(u8),
}

impl WrittenAlias {
    pub(crate) fn echoed_name(self, function: &crate::Function) -> std::borrow::Cow<'_, str> {
        let Self::Alias(at) = self else {
            return function.name();
        };
        let crate::Function::Builtin(builtin) = function else {
            return function.name();
        };
        builtin.aliases().get(usize::from(at)).map_or_else(
            || function.name(),
            |alias| std::borrow::Cow::Borrowed(*alias),
        )
    }
}

/// One field value of a [`Expr::MakeProto`].
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct MakeProtoField {
    pub field: crate::types::ProtoField,
    pub expr: Expr,
}

/// The `FORMAT` clause of a `CAST`, with its optional `AT TIME ZONE`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct CastFormat {
    pub format: Expr,
    pub time_zone: Option<Expr>,
}

/// An aggregate's `HAVING MAX expr` or `HAVING MIN expr`: only rows where
/// `expr` reaches its maximum or minimum are aggregated.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct AggregateHavingModifier {
    pub kind: AggregateHavingModifierKind,
    pub expr: Expr,
}

/// `MAX` or `MIN` of an [`AggregateHavingModifier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum AggregateHavingModifierKind {
    Max,
    Min,
}

/// An aggregate applied to the elements of one array value, such as a
/// horizontal aggregation like `SUM(array_column.field)`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct ArrayAggregate {
    pub array: Expr,
    /// The column holding the current element inside `aggregate`.
    pub element_column: ResolvedColumn,
    /// Columns computed from each element before aggregation.
    pub pre_aggregate_computed_column_list: Vec<ComputedColumn>,
    pub aggregate: Expr,
}

/// A subquery used as an expression.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub struct SubqueryExpr {
    pub hint_list: Vec<ResolvedOption>,
    pub subquery_type: SubqueryType,
    /// The columns of enclosing queries the subquery reads.
    pub parameter_list: Vec<KeyColumnRef>,
    /// The left operand of `expr IN (subquery)`.
    pub in_expr: Option<Box<Expr>>,
    /// The collation `IN` compares under.
    pub in_collation: Collation,
    pub subquery: Box<Scan>,
    pub ty: Type,
}

labelled_enum! {
    /// How a [`SubqueryExpr`] turns its rows into a value.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SubqueryType {
        /// `(SELECT ...)`: the single value of at most one row.
        Scalar => "SCALAR",
        /// `ARRAY(SELECT ...)`.
        Array => "ARRAY",
        /// `EXISTS(SELECT ...)`.
        Exists => "EXISTS",
        /// `expr IN (SELECT ...)`.
        In => "IN",
    }
    pub fn label(self) -> &'static str;
}

/// How a query parameter is referenced.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ParameterBinding {
    /// `@name`.
    Name(String),
    /// The 1-based position of a `?` placeholder.
    Position(u32),
}

/// Where a query parameter's type came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterDeclaration {
    /// The analysis options declared it.
    Declared,
    /// Undeclared, and no context determined its type.
    UndeclaredUntyped(crate::Span),
    /// Undeclared, with a type inferred from where it is used.
    UndeclaredInferred(crate::Span),
}

impl ParameterDeclaration {
    /// Where an undeclared parameter was written.
    pub fn span(self) -> Option<crate::Span> {
        match self {
            ParameterDeclaration::Declared => None,
            ParameterDeclaration::UndeclaredUntyped(span)
            | ParameterDeclaration::UndeclaredInferred(span) => Some(span),
        }
    }

    /// Whether the parameter is undeclared and no context inferred its type.
    pub fn is_untyped(self) -> bool {
        matches!(self, ParameterDeclaration::UndeclaredUntyped(_))
    }
}

impl Expr {
    /// The user-defined function this expression calls, if it is such a call.
    pub fn user_defined_function(&self) -> Option<&std::sync::Arc<dyn crate::UserDefinedFunction>> {
        match self.call()?.0 {
            crate::Function::UserDefined(function) => Some(function),
            crate::Function::Builtin(_) => None,
        }
    }

    pub(crate) fn local_column_ref(column: ResolvedColumn) -> Expr {
        Expr::ColumnRef {
            column,
            is_correlated: false,
        }
    }

    pub(crate) fn cast(expr: Expr, ty: Type) -> Expr {
        Expr::collated_cast(expr, ty, Collation::default())
    }

    pub(crate) fn collated_cast(expr: Expr, ty: Type, collation: Collation) -> Expr {
        Expr::Cast {
            expr: Box::new(expr),
            ty,
            collation,
            return_null_on_error: false,
            format: None,
        }
    }

    pub(crate) fn int64_literal(value: i64) -> Expr {
        Expr::Literal {
            value: Value::Int64(value),
            ty: Type::Int64,
            has_explicit_type: false,
            float_literal_id: FloatLiteralId::default(),
        }
    }

    pub(crate) fn is_null_literal(&self) -> bool {
        matches!(
            self,
            Expr::Literal {
                value: Value::Null,
                ..
            }
        )
    }

    /// The expression's type.
    pub fn ty(&self) -> &Type {
        match self {
            Expr::Literal { ty, .. } => ty,
            Expr::ColumnRef { column, .. } => &column.ty,
            Expr::ArgumentRef { ty, .. } | Expr::CatalogColumnRef { ty, .. } => ty,
            Expr::FunctionCall { ty, .. } => ty,
            Expr::AggregateFunctionCall(call) => &call.ty,
            Expr::ArrayAggregate(array) => array.aggregate.ty(),
            Expr::AnalyticFunctionCall(call) => &call.ty,
            Expr::Parameter { ty, .. } => ty,
            Expr::Constant { ty, .. } => ty,
            Expr::SystemVariable { ty, .. } => ty,
            Expr::Cast { ty, .. } => ty,
            Expr::MakeStruct { ty, .. } => ty,
            Expr::MakeProto { ty, .. } => ty,
            Expr::SubqueryExpr(s) => &s.ty,
            Expr::GetStructField { ty, .. } => ty,
            Expr::GetProtoField { ty, .. } => ty,
            Expr::GetJsonField { ty, .. } => ty,
            Expr::WithExpr(with_expr) => &with_expr.ty,
            Expr::GraphGetElementProperty(property) => &property.ty,
        }
    }

    /// The collation of the value the expression produces; struct and array
    /// values carry one per field or element.
    pub fn value_collation(&self) -> Collation {
        match self {
            Expr::ColumnRef { column, .. } => column.collation.clone(),
            Expr::Cast { collation, .. } => collation.clone(),
            Expr::ArgumentRef { .. } | Expr::CatalogColumnRef { .. } => Collation::Unspecified,
            Expr::FunctionCall { collation_list, .. } => collation_list.result().clone(),
            Expr::AggregateFunctionCall(call) => call.collation_list.result().clone(),
            Expr::ArrayAggregate(array) => array.aggregate.value_collation(),
            Expr::AnalyticFunctionCall(call) => call.collation_list.result().clone(),
            Expr::MakeStruct { fields, .. } => Collation::Children(
                fields
                    .iter()
                    .map(Self::value_collation)
                    .collect::<Vec<_>>()
                    .into(),
            ),
            Expr::MakeProto { .. } => Collation::Unspecified,
            Expr::GetStructField {
                expr, field_idx, ..
            } => match expr.value_collation() {
                Collation::Children(children) => children
                    .get(*field_idx)
                    .cloned()
                    .unwrap_or(Collation::Unspecified),
                _ => Collation::Unspecified,
            },
            Expr::GetProtoField { .. } => Collation::Unspecified,
            Expr::SubqueryExpr(subquery) => {
                let output = || {
                    subquery
                        .subquery
                        .column_list()
                        .first()
                        .map_or(Collation::Unspecified, |column| column.collation.clone())
                };
                match subquery.subquery_type {
                    SubqueryType::Scalar => output(),
                    SubqueryType::Array => Collation::Children(vec![output()].into()),
                    SubqueryType::Exists | SubqueryType::In => Collation::Unspecified,
                }
            }
            Expr::WithExpr(with_expr) => with_expr.expr.value_collation(),
            Expr::Literal { .. }
            | Expr::Parameter { .. }
            | Expr::Constant { .. }
            | Expr::SystemVariable { .. }
            | Expr::GetJsonField { .. }
            | Expr::GraphGetElementProperty(_) => Collation::Unspecified,
        }
    }

    /// The aggregate call this expression is, if it is one.
    pub fn as_aggregate_call(&self) -> Option<&AggregateCall> {
        match self {
            Expr::AggregateFunctionCall(call) => Some(call),
            _ => None,
        }
    }

    /// The window function call this expression is, if it is one.
    pub fn as_analytic_call(&self) -> Option<&AnalyticCall> {
        match self {
            Expr::AnalyticFunctionCall(call) => Some(call),
            _ => None,
        }
    }

    /// The signature a function, aggregate or window call matched.
    pub fn signature(&self) -> Option<&CallSignature> {
        Some(self.call()?.1)
    }

    fn call(&self) -> Option<(&crate::Function, &CallSignature)> {
        match self {
            Expr::FunctionCall {
                function,
                signature,
                ..
            } => Some((function, signature)),
            Expr::AggregateFunctionCall(call) => Some((&call.function, &call.signature)),
            Expr::AnalyticFunctionCall(call) => Some((&call.function, &call.signature)),
            Expr::Literal { .. }
            | Expr::ColumnRef { .. }
            | Expr::CatalogColumnRef { .. }
            | Expr::ArgumentRef { .. }
            | Expr::Parameter { .. }
            | Expr::Constant { .. }
            | Expr::SystemVariable { .. }
            | Expr::Cast { .. }
            | Expr::MakeStruct { .. }
            | Expr::MakeProto { .. }
            | Expr::ArrayAggregate(_)
            | Expr::SubqueryExpr(_)
            | Expr::GetStructField { .. }
            | Expr::GetProtoField { .. }
            | Expr::GetJsonField { .. }
            | Expr::WithExpr(_)
            | Expr::GraphGetElementProperty(_) => None,
        }
    }
}

/// A constant value of a [`Expr::Literal`] or an evaluated option.
///
/// The variant does not determine the SQL type; the expression's
/// [`Type`] does.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
pub enum Value {
    /// Any integer type.
    Int64(i64),
    /// `FLOAT64` or `FLOAT32`.
    Float64(f64),
    /// A `NUMERIC` or `BIGNUMERIC` value as decimal text.
    Decimal(String),
    Bool(bool),
    String(String),
    /// `BYTES`, or a serialized protocol buffer.
    Bytes(Vec<u8>),
    Null,
    Array(Vec<Value>),
    /// One value per struct field, in field order.
    Struct(Vec<Value>),
    /// Days since 1970-01-01.
    Date(i32),
    /// Picoseconds since 1970-01-01 00:00:00 UTC.
    Timestamp(i128),
    /// Nanoseconds since midnight.
    Time(u64),
    /// Days since 1970-01-01 and nanoseconds since midnight.
    Datetime {
        days: i32,
        nanos: u64,
    },
    /// JSON text.
    Json(String),
    Geography(crate::encoding::geography::Geography),
    Interval {
        months: i64,
        days: i64,
        nanos: i128,
    },
    Range(crate::encoding::range::RangeValue),
    /// A date or time part argument such as `DAY` in `DATE_TRUNC(d, DAY)`.
    DatePart(DateTimestampPart),
    /// The mode argument of `NORMALIZE`.
    NormalizeMode(crate::types::NormalizeMode),
    /// The number of an enum value.
    Enum(i32),
}

impl Value {
    pub(crate) fn has_type(&self, ty: &Type) -> bool {
        let mut pending = Vec::new();
        let mut current = (self, ty);
        loop {
            let (value, ty) = current;
            let matches = match value {
                Value::Null => true,
                Value::Int64(_) => {
                    matches!(ty, Type::Int32 | Type::Int64 | Type::Uint32 | Type::Uint64)
                }
                Value::Float64(_) => matches!(ty, Type::Float32 | Type::Float64),
                Value::Decimal(_) => matches!(ty, Type::Numeric | Type::BigNumeric),
                Value::Bool(_) => *ty == Type::Bool,
                Value::String(_) => *ty == Type::String,
                Value::Bytes(_) => matches!(ty, Type::Bytes | Type::Proto(_)),
                Value::Date(_) => *ty == Type::Date,
                Value::Timestamp(_) => *ty == Type::Timestamp,
                Value::Time(_) => *ty == Type::Time,
                Value::Datetime { .. } => *ty == Type::Datetime,
                Value::Json(_) => *ty == Type::Json,
                Value::Geography(_) => *ty == Type::Geography,
                Value::Interval { .. } => *ty == Type::Interval,
                Value::DatePart(_) => *ty == Type::DatePart,
                Value::NormalizeMode(_) => *ty == Type::NormalizeMode,
                Value::Enum(_) => matches!(ty, Type::Enum(_)),
                Value::Range(value) => {
                    matches!(ty, Type::Range(element) if element.external_name() == value.element.name())
                }
                Value::Array(values) => {
                    let Type::Array(element) = ty else {
                        return false;
                    };
                    pending.extend(values.iter().map(|value| (value, element.as_ref())));
                    true
                }
                Value::Struct(values) => {
                    let Type::Struct(fields) = ty else {
                        return false;
                    };
                    if values.len() != fields.len() {
                        return false;
                    }
                    pending.extend(values.iter().zip(fields.iter().map(|field| &field.ty)));
                    true
                }
            };
            if !matches {
                return false;
            }
            let Some(next) = pending.pop() else {
                return true;
            };
            current = next;
        }
    }

    pub(crate) fn equals(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Float64(left), Value::Float64(right)) => {
                left == right || (left.is_nan() && right.is_nan())
            }
            (Value::Array(left), Value::Array(right))
            | (Value::Struct(left), Value::Struct(right)) => {
                left.len() == right.len()
                    && std::iter::zip(left, right).all(|(left, right)| left.equals(right))
            }
            _ => self == other,
        }
    }
}
