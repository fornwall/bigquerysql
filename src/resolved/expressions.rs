use super::*;
use crate::Span;
use crate::analyzer::functions::builtins::NullForNull;
use crate::function::{ArgumentCardinality, Function, UserDefinedFunction};
use crate::labelled_enum::labelled_enum;
use crate::types::{Collation, DateTimestampPart, Type, TypeParameterTree};
use std::sync::Arc;

tree_types! {
    /// A resolved scalar expression; [`ty`](Expr::ty) gives its type.
    #[derive(PartialEq)]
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
            column: ResolvedColumn as read,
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
            function: Function,
            /// The index in [`BuiltinFunction::aliases`] of the alias the call used, or `None` for the
            /// function's own name.
            alias: Option<u8>,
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
            constant: Arc<crate::catalog::Constant>,
        },
        /// A read of a system variable such as `@@time_zone`.
        SystemVariable {
            /// The lower-case name, such as `error.message`.
            name: &'static str,
            ty: Type,
        },
        /// `CAST`, `SAFE_CAST` (`return_null_on_error`) or a coercion the analyzer inserted.
        Cast {
            expr: Box<Expr>,
            ty: Type,
            /// The parameters of a type such as `STRING(10)`.
            type_parameters: Option<Box<TypeParameterTree>>,
            collation: Collation,
            return_null_on_error: bool,
            format: Option<Box<CastFormat>>,
        },
        /// A struct value built from one expression per field.
        MakeStruct {
            fields: Vec<Expr>,
            ty: Type,
        },
        SubqueryExpr(Box<SubqueryExpr>),
        /// A read of a field of a STRUCT, or of the value of a measure with a definition.
        GetStructField {
            expr: Box<Expr>,
            field_idx: usize,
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
    #[derive(PartialEq)]
    pub struct WithExpr {
        pub assignment_list: Vec<ComputedColumn>,
        pub expr: Expr,
        pub ty: Type,
    }

    /// An aggregate function call.
    #[derive(PartialEq)]
    pub struct AggregateCall {
        pub hint_list: Vec<ResolvedOption>,
        pub function: Function,
        /// The index in [`BuiltinFunction::aliases`] of the alias the call used, or `None` for the
        /// function's own name.
        pub alias: Option<u8>,
        pub args: Vec<Expr>,
        pub collation_list: OperationCollation,
        pub distinct: bool,
        pub null_handling: NullHandlingModifier,
        pub where_expr: Option<Box<Expr>>,
        /// The `HAVING MAX` or `HAVING MIN` modifier.
        pub having_modifier: Option<Box<AggregateHavingModifier>>,
        pub order_by_item_list: Vec<OrderByItem>,
        pub limit: Option<Box<Expr>>,
        /// The `GROUP BY` of a multi-level aggregate call.
        pub multi_level: Option<Box<AggregateGrouping>>,
        pub ty: Type,
        pub error_mode: ErrorMode,
        pub signature: CallSignature,
    }

    /// The grouping inside a multi-level aggregate call.
    #[derive(PartialEq)]
    pub struct AggregateGrouping {
        pub group_by_list: Vec<ComputedColumn>,
        pub hint_list: Vec<ResolvedOption>,
        pub aggregate_list: Vec<ComputedColumn>,
        pub having_expr: Option<Box<Expr>>,
    }

    /// A window function call; [`AnalyticScan`] computes it.
    #[derive(PartialEq)]
    pub struct AnalyticCall {
        pub hint_list: Vec<ResolvedOption>,
        pub function: Function,
        /// The index in [`BuiltinFunction::aliases`] of the alias the call used, or `None` for the
        /// function's own name.
        pub alias: Option<u8>,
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

    /// The `FORMAT` clause of a `CAST`, with its optional `AT TIME ZONE`.
    #[derive(PartialEq)]
    pub struct CastFormat {
        pub format: Expr,
        pub time_zone: Option<Expr>,
    }

    /// An aggregate's `HAVING MAX expr` or `HAVING MIN expr`: only rows where
    /// `expr` reaches its maximum or minimum are aggregated.
    #[derive(PartialEq)]
    pub struct AggregateHavingModifier {
        pub kind: HavingModifierKind,
        pub expr: Expr,
    }

    /// An aggregate applied to the elements of one array value, such as a
    /// horizontal aggregation like `SUM(array_column.field)`.
    #[derive(PartialEq)]
    pub struct ArrayAggregate {
        pub array: Expr,
        /// The column holding the current element inside `aggregate`.
        pub element_column: ResolvedColumn,
        /// Columns computed from each element before aggregation.
        pub pre_aggregate_computed_column_list: Vec<ComputedColumn>,
        pub aggregate: Expr,
    }

    /// A subquery used as an expression.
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
}

/// A subquery equals only itself, since each one produces columns of its own.
impl PartialEq for SubqueryExpr {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

/// Finds the digits of a `FLOAT64` literal in the analyzed SQL, so that a later
/// coercion to `NUMERIC` loses none of them.
///
/// The default finds no digits. All ids compare equal.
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
    name: Option<Arc<str>>,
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
            name: None,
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
            name: None,
        }
    }

    /// Sets or clears the parameter's name.
    #[must_use]
    pub fn named(self, name: Option<&str>) -> SignatureArgument {
        SignatureArgument {
            name: name.map(Arc::from),
            ..self
        }
    }

    /// The parameter's name, if the signature names it.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
}

/// The signature a function call matched.
#[derive(Debug, Clone, PartialEq)]
pub struct CallSignature(
    /// `None` when each parameter is required, unnamed and typed exactly as its argument.
    pub(super) Option<Box<[SignatureArgument]>>,
);

impl CallSignature {
    pub(crate) fn of(arguments: Vec<SignatureArgument>, args: &[Expr]) -> CallSignature {
        let each_argument_required = arguments.len() == args.len()
            && arguments.iter().zip(args).all(|(argument, arg)| {
                argument.cardinality == ArgumentCardinality::Required
                    && argument.occurrences == 1
                    && argument.ty.as_ref() == Some(arg.ty())
                    && argument.name().is_none()
            });
        CallSignature((!each_argument_required).then(|| arguments.into()))
    }

    /// The signature with one required parameter per argument, typed as the argument.
    pub fn each_argument_required() -> CallSignature {
        CallSignature(None)
    }

    /// The signature's parameters, given the call's arguments.
    pub fn arguments(&self, args: &[Expr]) -> Vec<SignatureArgument> {
        match &self.0 {
            None => args
                .iter()
                .map(|arg| SignatureArgument::required(arg.ty().clone()))
                .collect(),
            Some(arguments) => arguments.to_vec(),
        }
    }
}

labelled_enum! {
    /// An ordering key's `NULLS FIRST` or `NULLS LAST`.
    #[allow(missing_docs, reason = "named after GoogleSQL's resolved AST")]
    pub enum NullOrderMode {
        /// The key has neither.
        Unspecified => None,
        NullsFirst => Some("NULLS FIRST"),
        NullsLast => Some("NULLS LAST"),
    }
    pub fn label(self) -> Option<&'static str>;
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
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OperationCollation(Option<Box<(Collation, Collation)>>);

impl OperationCollation {
    /// The collations of a call that compares under `operation` and returns `result`.
    pub fn new(operation: Collation, result: Collation) -> Self {
        let is_collated = operation.is_specified() || result.is_specified();
        Self(is_collated.then(|| Box::new((operation, result))))
    }

    /// The collation of the call's result.
    pub fn result(&self) -> &Collation {
        (self.0.as_deref()).map_or(&Collation::Unspecified, |(_, result)| result)
    }

    /// The collation the call compares or matches strings under, if any.
    pub fn operation(&self) -> Option<&Collation> {
        let (operation, _) = self.0.as_deref()?;
        operation.is_specified().then_some(operation)
    }
}

labelled_enum! {
    /// How a [`SubqueryExpr`] turns its rows into a value.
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
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

/// [`Expr::is_known_null_for_null`] for a `CAST` that is no `SAFE_CAST`.
fn cast_is_known_null_for_null(from: &Type, to: &Type) -> bool {
    let is_time = |ty: &Type| {
        matches!(
            ty,
            Type::Date | Type::Datetime | Type::Time | Type::Timestamp
        )
    };
    match (from, to) {
        (Type::Struct(from), Type::Struct(to)) => {
            let mut fields = from.iter().zip(to.iter());
            fields.all(|(from, to)| cast_is_known_null_for_null(&from.ty, &to.ty))
        }
        _ if from.equivalent(to) => true,
        (Type::String, to) => *to == Type::Bytes,
        (Type::Int64, Type::Bool) | (Type::Bool, Type::Int64) | (Type::GraphElement(_), _) => false,
        _ => !(is_time(from) && is_time(to)),
    }
}

impl Expr {
    /// The user-defined function this expression calls, if it is such a call.
    pub fn user_defined_function(&self) -> Option<&Arc<dyn UserDefinedFunction>> {
        match self.called_function()? {
            Function::UserDefined(function) => Some(function),
            Function::Builtin(_) => None,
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
            type_parameters: Default::default(),
            collation,
            return_null_on_error: false,
            format: None,
        }
    }

    /// A bare constant, which coercion may give another type.
    pub fn literal(value: Value, ty: Type) -> Expr {
        Expr::literal_with(value, ty, false)
    }

    /// A constant whose type coercion must keep.
    pub fn typed_literal(value: Value, ty: Type) -> Expr {
        Expr::literal_with(value, ty, true)
    }

    pub(crate) fn literal_with(value: Value, ty: Type, has_explicit_type: bool) -> Expr {
        Expr::Literal {
            value,
            ty,
            has_explicit_type,
            float_literal_id: FloatLiteralId::default(),
        }
    }

    /// A plain call of `function` whose signature requires each of `args`.
    pub fn call(function: Function, args: Vec<Expr>, ty: Type) -> Expr {
        Expr::FunctionCall {
            hint_list: Vec::new(),
            function,
            alias: None,
            signature: CallSignature::each_argument_required(),
            args,
            ty,
            error_mode: ErrorMode::DefaultErrorMode,
            collation_list: OperationCollation::default(),
        }
    }

    /// Whether BigQuery's planner knows that the expression is NULL where a direct operand of it is.
    /// `false` where the planner does not know it, as for `POW(x, 2)`, `x IN (1, 2)` or
    /// `CAST(date AS TIMESTAMP)`, although each is NULL for a NULL.
    ///
    /// The planner makes an inner join of an outer one below a condition that is known to be NULL
    /// for the rows without a match, which the bytes billed and the check of a required partition
    /// filter show.
    pub fn is_known_null_for_null(&self) -> bool {
        match self {
            Expr::FunctionCall {
                function: Function::Builtin(function),
                alias,
                args,
                ..
            } => match function.null_for_null() {
                NullForNull::Unknown => false,
                // No comparison of a STRUCT is, nor another function that takes one.
                NullForNull::Known => !matches!(args.first().map(Expr::ty), Some(Type::Struct(_))),
                NullForNull::KnownByOwnName => alias.is_none(),
                NullForNull::KnownOverJson => {
                    args.first().is_some_and(|arg| *arg.ty() == Type::Json)
                }
            },
            Expr::Cast {
                expr,
                ty,
                return_null_on_error,
                ..
            } => {
                *return_null_on_error
                    || matches!(ty, Type::Struct(_))
                    || cast_is_known_null_for_null(expr.ty(), ty)
            }
            // Of a cast STRUCT, the cast of the field counts.
            Expr::GetStructField {
                expr, field_idx, ..
            } => match &**expr {
                Expr::Cast {
                    expr: input,
                    ty: Type::Struct(to),
                    return_null_on_error: false,
                    ..
                } => match input.ty() {
                    Type::Struct(from) => {
                        cast_is_known_null_for_null(&from[*field_idx].ty, &to[*field_idx].ty)
                    }
                    _ => false,
                },
                _ => true,
            },
            Expr::GetJsonField { .. } => true,
            Expr::FunctionCall {
                function: Function::UserDefined(_),
                ..
            }
            | Expr::Literal { .. }
            | Expr::ColumnRef { .. }
            | Expr::ArgumentRef { .. }
            | Expr::CatalogColumnRef { .. }
            | Expr::AggregateFunctionCall(_)
            | Expr::ArrayAggregate(_)
            | Expr::AnalyticFunctionCall(_)
            | Expr::Parameter { .. }
            | Expr::Constant { .. }
            | Expr::SystemVariable { .. }
            | Expr::MakeStruct { .. }
            | Expr::SubqueryExpr(_)
            | Expr::WithExpr(_)
            | Expr::GraphGetElementProperty(_) => false,
        }
    }

    pub(crate) fn is_null_literal(&self) -> bool {
        matches!(self.as_literal(), Some(Value::Null))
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
            Expr::Constant { constant } => &constant.ty,
            Expr::SystemVariable { ty, .. } => ty,
            Expr::Cast { ty, .. } => ty,
            Expr::MakeStruct { ty, .. } => ty,
            Expr::SubqueryExpr(s) => &s.ty,
            Expr::GetStructField { ty, .. } => ty,
            Expr::GetJsonField { ty, .. } => ty,
            Expr::WithExpr(with_expr) => &with_expr.ty,
            Expr::GraphGetElementProperty(property) => &property.property.ty,
        }
    }

    /// The collation of the value the expression produces; struct and array
    /// values carry one per field or element.
    pub fn value_collation(&self) -> Collation {
        match self {
            Expr::ColumnRef { column, .. } => column.collation.clone(),
            Expr::Cast { collation, .. } => collation.clone(),
            Expr::FunctionCall { collation_list, .. } => collation_list.result().clone(),
            Expr::AggregateFunctionCall(call) => call.collation_list.result().clone(),
            Expr::ArrayAggregate(array) => array.aggregate.value_collation(),
            Expr::AnalyticFunctionCall(call) => call.collation_list.result().clone(),
            Expr::MakeStruct { fields, .. } => {
                Collation::nested(fields.iter().map(Self::value_collation))
            }
            Expr::GetStructField {
                expr, field_idx, ..
            } => expr.value_collation().child(*field_idx).clone(),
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
                    SubqueryType::Array => Collation::nested([output()]),
                    SubqueryType::Exists | SubqueryType::In => Collation::Unspecified,
                }
            }
            Expr::WithExpr(with_expr) => with_expr.expr.value_collation(),
            Expr::Literal { .. }
            | Expr::ArgumentRef { .. }
            | Expr::CatalogColumnRef { .. }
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

    /// The value of the literal this expression is, if it is one.
    pub fn as_literal(&self) -> Option<&Value> {
        match self {
            Expr::Literal { value, .. } => Some(value),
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

    fn called_function(&self) -> Option<&Function> {
        match self {
            Expr::FunctionCall { function, .. } => Some(function),
            Expr::AggregateFunctionCall(call) => Some(&call.function),
            Expr::AnalyticFunctionCall(call) => Some(&call.function),
            Expr::Literal { .. }
            | Expr::ColumnRef { .. }
            | Expr::CatalogColumnRef { .. }
            | Expr::ArgumentRef { .. }
            | Expr::Parameter { .. }
            | Expr::Constant { .. }
            | Expr::SystemVariable { .. }
            | Expr::Cast { .. }
            | Expr::MakeStruct { .. }
            | Expr::ArrayAggregate(_)
            | Expr::SubqueryExpr(_)
            | Expr::GetStructField { .. }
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
    /// An `INT64` value.
    Int64(i64),
    /// A `FLOAT64` value.
    Float64(f64),
    /// A `NUMERIC` or `BIGNUMERIC` value as decimal text.
    Decimal(String),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
    Null,
    Array(Vec<Value>),
    /// One value per struct field, in field order.
    Struct(Vec<Value>),
    /// Days since 1970-01-01.
    Date(i32),
    /// Microseconds since 1970-01-01 00:00:00 UTC.
    Timestamp(i64),
    /// Microseconds since midnight.
    Time(i64),
    /// Microseconds since 1970-01-01 00:00:00.
    Datetime(i64),
    /// JSON text.
    Json(String),
    Geography(crate::encoding::geography::Geography),
    Interval(crate::encoding::interval::Interval),
    Range(crate::encoding::range::RangeValue),
    /// A date or time part argument such as `DAY` in `DATE_TRUNC(d, DAY)`.
    DatePart(DateTimestampPart),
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
                Value::Int64(_) => *ty == Type::Int64,
                Value::Float64(_) => *ty == Type::Float64,
                Value::Decimal(_) => matches!(ty, Type::Numeric | Type::BigNumeric),
                Value::Bool(_) => *ty == Type::Bool,
                Value::String(_) => *ty == Type::String,
                Value::Bytes(_) => *ty == Type::Bytes,
                Value::Date(_) => *ty == Type::Date,
                Value::Timestamp(_) => *ty == Type::Timestamp,
                Value::Time(_) => *ty == Type::Time,
                Value::Datetime(_) => *ty == Type::Datetime,
                Value::Json(_) => *ty == Type::Json,
                Value::Geography(_) => *ty == Type::Geography,
                Value::Interval(_) => *ty == Type::Interval,
                Value::DatePart(_) => *ty == Type::DatePart,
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
