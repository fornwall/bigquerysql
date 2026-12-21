mod braced;
mod call;
mod operand;
mod spine;

pub use braced::{
    BracedConstructor, BracedConstructorField, BracedConstructorFieldValue, BracedConstructorLhs,
    FieldUpdateOperation, NewConstructorArg, NewConstructorArgName,
};
pub use call::{
    CallModifiers, ClampedBetweenModifier, HavingModifier, HavingModifierKind, NullHandling,
    WithReportModifier,
};
pub use operand::{
    AnySomeAll, ExpressionWithOptAlias, FormatClause, LiteralComponent, PredicateRhs, QuantifiedOp,
    ReplaceFieldsArg, StructConstructorArg, SubqueryModifier, TypedLiteralKind, UnnestExpression,
};

use super::dump::{Dump, Dumper};
use super::{Alias, Hint, Identifier, PathExpression, Query};
use crate::error::Span;
use crate::spine::{Spine, SpineNode};

/// An expression. Every variant carries its byte range as `span`, or inside its payload.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub enum Expr {
    /// An integer literal; `text` is as written, such as `0x1F`.
    IntLiteral { text: String, span: Span },
    /// A floating-point literal; `text` is as written, such as `1.5e3`.
    FloatLiteral { text: String, span: Span },
    /// A string literal; `value` is the unescaped concatenation of `components`.
    StringLiteral {
        components: Vec<LiteralComponent>,
        value: String,
        span: Span,
    },
    /// A bytes literal; `value` is the unescaped concatenation of `components`.
    BytesLiteral {
        components: Vec<LiteralComponent>,
        value: Vec<u8>,
        span: Span,
    },
    /// `TRUE` or `FALSE`.
    BoolLiteral { value: bool, span: Span },
    /// `NULL`.
    NullLiteral { span: Span },
    /// `DEFAULT` where a value is expected, as in `UPDATE ... SET c = DEFAULT`.
    DefaultLiteral { span: Span },
    /// A type keyword followed by a string literal, such as `DATE '2024-01-01'` or `JSON '{}'`.
    TypedLiteral {
        kind: TypedLiteralKind,
        value: Box<Expr>,
        span: Span,
    },
    /// `RANGE<type> 'literal'`.
    RangeLiteral {
        ty: Box<super::Type>,
        value: Box<Expr>,
        span: Span,
    },
    /// A name or dotted path, such as `column` or `table.column`.
    Path(PathExpression),
    /// `(expression)`.
    Parenthesized { inner: Box<Expr>, span: Span },
    /// A prefix operator, or a postfix `IS [NOT] UNKNOWN`.
    Unary {
        op: UnaryOp,
        operand: Spine<Expr>,
        span: Span,
    },
    /// A binary operator other than `AND`, `OR`, `||`, `<<` and `>>`.
    Binary {
        op: BinaryOp,
        left: Spine<Expr>,
        right: Box<Expr>,
        span: Span,
    },
    /// `left << right` or `left >> right`; `shift_loc` spans the operator.
    BitwiseShift {
        op: BinaryOp,
        left: Spine<Expr>,
        right: Box<Expr>,
        shift_loc: Span,
        span: Span,
    },
    /// `name([DISTINCT] argument, ... [modifiers])`; `chained_base` holds `x` in a chained
    /// call such as `x.f()` or `x.(path.f)()`.
    FunctionCall {
        name: PathExpression,
        chained_base: Option<Spine<Expr>>,
        args: Vec<Expr>,
        distinct: bool,
        modifiers: Option<Box<CallModifiers>>,
        hint: Option<Box<Hint>>,
        span: Span,
    },
    /// `function_call OVER window`.
    AnalyticFunctionCall {
        function: Box<Expr>,
        window: Box<super::WindowSpecification>,
        span: Span,
    },
    /// `SEQUENCE name` as a function argument.
    SequenceArg { path: PathExpression, span: Span },
    /// `MODEL name` as a function argument.
    ModelArg { path: PathExpression, span: Span },
    /// `FUNCTION name` as a function argument.
    FunctionRefArg { path: PathExpression, span: Span },
    /// `INPUT TABLE` as a table-valued function argument.
    InputTableArgument { span: Span },
    /// `params -> body` as a function argument; `params` is a name or a parenthesized list.
    Lambda {
        params: Box<Expr>,
        body: Box<Expr>,
        span: Span,
    },
    /// `expression AS alias` as a function argument.
    ExpressionWithAlias {
        expr: Box<Expr>,
        alias: Alias,
        span: Span,
    },
    /// `*` as a function argument, as in `COUNT(*)`.
    Star { span: Span },
    /// `name => value` as a function argument.
    NamedArgument {
        name: Identifier,
        value: Box<Expr>,
        span: Span,
    },
    /// `a || b || ...`, flattened.
    Concat { operands: Vec<Expr>, span: Span },
    /// `a AND b AND ...`, flattened.
    And { conjuncts: Vec<Expr>, span: Span },
    /// `a OR b OR ...`, flattened.
    Or { disjuncts: Vec<Expr>, span: Span },
    /// `operand [NOT] BETWEEN low AND high`; `between_loc` spans `BETWEEN`.
    Between {
        operand: Box<Expr>,
        low: Box<Expr>,
        high: Box<Expr>,
        negated: bool,
        between_loc: Span,
        span: Span,
    },
    /// `operand [NOT] IN rhs`; `in_loc` spans `IN`.
    In {
        operand: Box<Expr>,
        hint: Option<Box<Hint>>,
        rhs: PredicateRhs,
        negated: bool,
        in_loc: Span,
        span: Span,
    },
    /// `left op {ANY | SOME | ALL} rhs`, such as `x = ANY (1, 2)` or `x LIKE ALL UNNEST(a)`.
    Quantified {
        left: Box<Expr>,
        op: QuantifiedOp,
        op_loc: Span,
        quantifier: AnySomeAll,
        quantifier_span: Span,
        hint: Option<Box<Hint>>,
        rhs: PredicateRhs,
        span: Span,
    },
    /// `element IS [NOT] LABELED label_expression` in a graph query.
    GraphIsLabeled {
        expr: Spine<Expr>,
        is_not: bool,
        label: super::GraphLabelExpr,
        span: Span,
    },
    /// A subquery used as a value: `(query)`, `ARRAY(query)`, `EXISTS(query)` or `VALUE {...}`.
    ExpressionSubquery {
        modifier: SubqueryModifier,
        hint: Option<Box<Hint>>,
        query: Box<Query>,
        span: Span,
    },
    /// `CASE [operand] WHEN ... THEN ... [ELSE ...] END`.
    Case {
        operand: Option<Box<Expr>>,
        when_thens: Vec<(Expr, Expr)>,
        else_result: Option<Box<Expr>>,
        span: Span,
    },
    /// `CAST(operand AS type [FORMAT ...])`, or `SAFE_CAST` when `is_safe`.
    Cast {
        operand: Box<Expr>,
        type_name: Box<super::Type>,
        format: Option<Box<FormatClause>>,
        is_safe: bool,
        span: Span,
    },
    /// `WITH(name AS value, ..., result)`.
    WithExpression {
        select_list: Vec<super::SelectColumn>,
        select_list_span: Span,
        expr: Box<Expr>,
        span: Span,
    },
    /// `array[position]`; `bracket_loc` spans `[`.
    ArrayElement {
        array: Spine<Expr>,
        position: Box<Expr>,
        bracket_loc: Span,
        span: Span,
    },
    /// `operand::type`, or `operand?::type` when `is_safe`.
    CastOperator {
        operand: Spine<Expr>,
        type_name: Box<super::Type>,
        is_safe: bool,
        span: Span,
    },
    /// `expression.name`, where `expression` is not itself a plain path.
    DotIdentifier {
        expr: Spine<Expr>,
        name: Identifier,
        span: Span,
    },
    /// `expression.(path)`, a field or extension access by parenthesized path.
    DotGeneralizedField {
        expr: Spine<Expr>,
        path: PathExpression,
        span: Span,
    },
    /// `EXTRACT(part FROM source [AT TIME ZONE time_zone])`.
    Extract {
        part: Box<Expr>,
        source: Box<Expr>,
        time_zone: Option<Box<Expr>>,
        span: Span,
    },
    /// `INTERVAL value part [TO part_to]`.
    IntervalExpr {
        value: Box<Expr>,
        part: Identifier,
        part_to: Option<Identifier>,
        span: Span,
    },
    /// `REPLACE_FIELDS(expression, value AS path, ...)`.
    ReplaceFields {
        expr: Box<Expr>,
        args: Vec<ReplaceFieldsArg>,
        span: Span,
    },
    /// `[element, ...]` or `ARRAY[<type>][element, ...]`.
    ArrayConstructor {
        ty: Option<Box<super::Type>>,
        elements: Vec<Expr>,
        span: Span,
    },
    /// `(a, b, ...)`, a struct of two or more fields.
    StructConstructorWithParens { fields: Vec<Expr>, span: Span },
    /// `STRUCT[<type>](argument, ...)`.
    StructConstructorWithKeyword {
        ty: Option<Box<super::Type>>,
        args: Vec<StructConstructorArg>,
        span: Span,
    },
    /// `{field: value, ...}` on its own.
    BracedConstructor(BracedConstructor),
    /// `NEW type {field: value, ...}`.
    BracedNewConstructor {
        ty: Box<super::Type>,
        ctor: BracedConstructor,
        span: Span,
    },
    /// `STRUCT[<type>] {field: value, ...}`.
    StructBracedConstructor {
        ty: Option<Box<super::Type>>,
        ctor: BracedConstructor,
        span: Span,
    },
    /// `NEW MAP<key, value> {...}`.
    TypedBracedConstructor {
        ty: Box<super::Type>,
        ctor: BracedConstructor,
        span: Span,
    },
    /// `expression {field: value, ...}`, a braced constructor applied to an expression.
    BracedConstructorExtendedExpr {
        expr: Spine<Expr>,
        ctor: BracedConstructor,
        span: Span,
    },
    /// `UPDATE(expression) {field: value, ...}`.
    UpdateConstructor {
        function: Box<Expr>,
        ctor: BracedConstructor,
        span: Span,
    },
    /// `NEW type(argument, ...)`.
    NewConstructor {
        ty: Box<super::Type>,
        args: Vec<NewConstructorArg>,
        span: Span,
    },
    /// `@name`.
    NamedParameter { name: Identifier, span: Span },
    /// `?`; `position` is its 1-based index among the positional parameters.
    PositionalParameter { position: u32, span: Span },
    /// `**operand` in a column list, such as that of `* EXCEPT (...)`, `|> DROP` or `UNPIVOT`.
    Unpack { operand: Box<Expr>, span: Span },
    /// `COLUMNS(expression)`.
    ColumnListSpec { expr: Box<Expr>, span: Span },
    /// `@@name`.
    SystemVariable { path: PathExpression, span: Span },
}

fn cast_label(is_safe: bool) -> &'static str {
    if is_safe {
        "CastExpression(return_null_on_error=true)"
    } else {
        "CastExpression"
    }
}

fn function_call_label(distinct: bool, chained: bool) -> &'static str {
    match (distinct, chained) {
        (true, true) => "FunctionCall(distinct=true, is_chained_call=true)",
        (true, false) => "FunctionCall(distinct=true)",
        (false, true) => "FunctionCall(is_chained_call=true)",
        (false, false) => "FunctionCall",
    }
}

fn dump_call_tail(
    d: &mut Dumper<'_>,
    args: &[Expr],
    modifiers: Option<&CallModifiers>,
    hint: Option<&Hint>,
) {
    d.each(args);
    d.opt(modifiers);
    d.opt(hint);
}

impl Dump for Expr {
    fn dump(&self, d: &mut Dumper) {
        match self {
            Expr::IntLiteral { text, span } => d.line(&format!("IntLiteral({text})"), *span),
            Expr::FloatLiteral { text, span } => d.line(&format!("FloatLiteral({text})"), *span),
            Expr::StringLiteral {
                components, span, ..
            } => {
                d.line("StringLiteral", *span);
                d.child(|d| {
                    for c in components {
                        c.dump_as(d, "StringLiteralComponent");
                    }
                });
            }
            Expr::BytesLiteral {
                components, span, ..
            } => {
                d.line("BytesLiteral", *span);
                d.child(|d| {
                    for c in components {
                        c.dump_as(d, "BytesLiteralComponent");
                    }
                });
            }
            Expr::BoolLiteral { span, .. } => {
                let image = d.image(*span);
                d.line(&format!("BooleanLiteral({image})"), *span);
            }
            Expr::NullLiteral { span } => {
                let image = d.image(*span);
                d.line(&format!("NullLiteral({image})"), *span);
            }
            Expr::DefaultLiteral { span } => d.line("DefaultLiteral", *span),
            Expr::TypedLiteral { kind, value, span } => {
                d.wrap(kind.label(), *span, value);
            }
            Expr::RangeLiteral { ty, value, span } => {
                d.pair("RangeLiteral", *span, ty, value);
            }
            Expr::Path(p) => p.dump(d),
            Expr::Parenthesized { inner, .. } => inner.dump(d),
            Expr::Unary { .. }
            | Expr::Binary { .. }
            | Expr::BitwiseShift { .. }
            | Expr::GraphIsLabeled { .. }
            | Expr::ArrayElement { .. }
            | Expr::CastOperator { .. }
            | Expr::DotIdentifier { .. }
            | Expr::DotGeneralizedField { .. }
            | Expr::BracedConstructorExtendedExpr { .. }
            | Expr::FunctionCall {
                chained_base: Some(_),
                ..
            } => {
                d.spine(
                    self,
                    |e| {
                        e.spine_child()
                            .filter(|child| child.spine_child().is_some())
                    },
                    |e, d| match e {
                        Expr::Binary { op, span, .. } => {
                            d.line(&format!("BinaryExpression({})", op.symbol()), *span);
                        }
                        Expr::Unary { op, span, .. } => {
                            d.line(&format!("UnaryExpression({})", op.symbol()), *span);
                        }
                        Expr::GraphIsLabeled { span, .. } => {
                            d.line("GraphIsLabeledPredicate", *span);
                        }
                        Expr::BitwiseShift { op, span, .. } => {
                            d.line(&format!("BitwiseShiftExpression({})", op.symbol()), *span);
                        }
                        Expr::ArrayElement { span, .. } => d.line("ArrayElement", *span),
                        Expr::CastOperator { is_safe, span, .. } => {
                            d.line(cast_label(*is_safe), *span);
                        }
                        Expr::DotIdentifier { span, .. } => d.line("DotIdentifier", *span),
                        Expr::DotGeneralizedField { span, .. } => {
                            d.line("DotGeneralizedField", *span);
                        }
                        Expr::BracedConstructorExtendedExpr { span, .. } => {
                            d.line("BracedConstructorExtendedExpr", *span);
                        }
                        Expr::FunctionCall {
                            name,
                            distinct,
                            span,
                            ..
                        } => {
                            d.wrap(function_call_label(*distinct, true), *span, name);
                        }
                        _ => unreachable!("only the ten spine variants reach here"),
                    },
                    |e, d| match e {
                        Expr::Binary { right, .. } => right.dump(d),
                        Expr::Unary { .. } => {}
                        Expr::GraphIsLabeled { label, .. } => label.dump(d),
                        Expr::BitwiseShift {
                            right, shift_loc, ..
                        } => {
                            d.line("Location", *shift_loc);
                            right.dump(d);
                        }
                        Expr::ArrayElement {
                            position,
                            bracket_loc,
                            ..
                        } => {
                            d.line("Location", *bracket_loc);
                            position.dump(d);
                        }
                        Expr::CastOperator { type_name, .. } => type_name.dump(d),
                        Expr::DotIdentifier { name, .. } => name.dump(d),
                        Expr::DotGeneralizedField { path, .. } => path.dump(d),
                        Expr::BracedConstructorExtendedExpr { ctor, .. } => ctor.dump(d),
                        Expr::FunctionCall {
                            args,
                            modifiers,
                            hint,
                            ..
                        } => dump_call_tail(d, args, modifiers.as_deref(), hint.as_deref()),
                        _ => unreachable!("only the ten spine variants reach here"),
                    },
                    |e: &Expr, d| {
                        e.spine_child()
                            .expect("the innermost spine node has a first child")
                            .dump(d);
                    },
                );
            }
            Expr::FunctionCall {
                name,
                chained_base: None,
                args,
                distinct,
                modifiers,
                hint,
                span,
            } => {
                d.line(function_call_label(*distinct, false), *span);
                d.child(|d| {
                    name.dump(d);
                    dump_call_tail(d, args, modifiers.as_deref(), hint.as_deref());
                });
            }
            Expr::AnalyticFunctionCall {
                function,
                window,
                span,
            } => {
                d.pair("AnalyticFunctionCall", *span, function, window);
            }
            Expr::SequenceArg { path, span } => {
                d.wrap("SequenceArg", *span, path);
            }
            Expr::ModelArg { path, span } => {
                d.wrap("ModelArg", *span, path);
            }
            Expr::FunctionRefArg { path, span } => {
                d.wrap("FunctionRefArg", *span, path);
            }
            Expr::InputTableArgument { span } => d.line("InputTableArgument", *span),
            Expr::Lambda { params, body, span } => {
                d.pair("Lambda", *span, params, body);
            }
            Expr::ExpressionWithAlias { expr, alias, span } => {
                d.pair("ExpressionWithAlias", *span, expr, alias);
            }
            Expr::Star { span } => d.line("Star(*)", *span),
            Expr::NamedArgument { name, value, span } => {
                d.pair("NamedArgument", *span, name, value);
            }
            Expr::Concat { operands, span } => {
                d.list_node("ConcatExpr", *span, operands);
            }
            Expr::And { conjuncts, span } => {
                d.list_node("AndExpr", *span, conjuncts);
            }
            Expr::Or { disjuncts, span } => {
                d.list_node("OrExpr", *span, disjuncts);
            }
            Expr::Between {
                operand,
                low,
                high,
                negated,
                between_loc,
                span,
            } => {
                let label = if *negated {
                    "BetweenExpression(NOT BETWEEN)"
                } else {
                    "BetweenExpression(BETWEEN)"
                };
                d.line(label, *span);
                d.child(|d| {
                    operand.dump(d);
                    d.line("Location", *between_loc);
                    low.dump(d);
                    high.dump(d);
                });
            }
            Expr::In {
                operand,
                hint,
                rhs,
                negated,
                in_loc,
                span,
            } => {
                let label = if *negated {
                    "InExpression(NOT IN)"
                } else {
                    "InExpression(IN)"
                };
                d.line(label, *span);
                d.child(|d| {
                    operand.dump(d);
                    d.line("Location", *in_loc);
                    d.opt(hint.as_deref());
                    rhs.dump(d);
                });
            }
            Expr::Quantified {
                left,
                op,
                op_loc,
                quantifier,
                quantifier_span,
                hint,
                rhs,
                span,
            } => {
                d.line(&op.label(), *span);
                d.child(|d| {
                    left.dump(d);
                    d.line("Location", *op_loc);
                    d.line(
                        &format!("AnySomeAllOp({})", quantifier.label()),
                        *quantifier_span,
                    );
                    d.opt(hint.as_deref());
                    rhs.dump(d);
                });
            }
            Expr::ExpressionSubquery {
                modifier,
                hint,
                query,
                span,
            } => {
                let label = match modifier {
                    SubqueryModifier::Scalar => "ExpressionSubquery",
                    SubqueryModifier::Exists => "ExpressionSubquery(modifier=EXISTS)",
                    SubqueryModifier::Array => "ExpressionSubquery(modifier=ARRAY)",
                    SubqueryModifier::Value => "ExpressionSubquery(modifier=VALUE)",
                };
                d.line(label, *span);
                d.child(|d| {
                    d.opt(hint.as_deref());
                    query.dump(d);
                });
            }
            Expr::Case {
                operand,
                when_thens,
                else_result,
                span,
            } => {
                let label = if operand.is_some() {
                    "CaseValueExpression"
                } else {
                    "CaseNoValueExpression"
                };
                d.line(label, *span);
                d.child(|d| {
                    d.opt(operand.as_deref());
                    for (cond, result) in when_thens {
                        cond.dump(d);
                        result.dump(d);
                    }
                    d.opt(else_result.as_deref());
                });
            }
            Expr::Cast {
                operand,
                type_name,
                format,
                is_safe,
                span,
            } => {
                d.line(cast_label(*is_safe), *span);
                d.child(|d| {
                    operand.dump(d);
                    type_name.dump(d);
                    d.opt(format.as_deref());
                });
            }
            Expr::WithExpression {
                select_list,
                select_list_span,
                expr,
                span,
            } => {
                d.line("WithExpression", *span);
                d.child(|d| {
                    d.list_node("SelectList", *select_list_span, select_list);
                    expr.dump(d);
                });
            }
            Expr::Extract {
                part,
                source,
                time_zone,
                span,
            } => {
                d.line("ExtractExpression", *span);
                d.child(|d| {
                    part.dump(d);
                    source.dump(d);
                    d.opt(time_zone.as_deref());
                });
            }
            Expr::IntervalExpr {
                value,
                part,
                part_to,
                span,
            } => {
                d.line("IntervalExpr", *span);
                d.child(|d| {
                    value.dump(d);
                    part.dump(d);
                    d.opt(part_to.as_ref());
                });
            }
            Expr::ReplaceFields { expr, args, span } => {
                d.line("ReplaceFieldsExpression", *span);
                d.child(|d| {
                    expr.dump(d);
                    d.each(args);
                });
            }
            Expr::ArrayConstructor { ty, elements, span } => {
                d.line("ArrayConstructor", *span);
                d.child(|d| {
                    d.opt(ty.as_deref());
                    d.each(elements);
                });
            }
            Expr::StructConstructorWithParens { fields, span } => {
                d.list_node("StructConstructorWithParens", *span, fields);
            }
            Expr::StructConstructorWithKeyword { ty, args, span } => {
                d.line("StructConstructorWithKeyword", *span);
                d.child(|d| {
                    d.opt(ty.as_deref());
                    d.each(args);
                });
            }
            Expr::NamedParameter { name, span } => {
                d.wrap("ParameterExpr", *span, name);
            }
            Expr::PositionalParameter { position, span } => {
                d.line(&format!("ParameterExpr({position})"), *span);
            }
            Expr::SystemVariable { path, span } => {
                d.wrap("SystemVariableExpr", *span, path);
            }
            Expr::Unpack { operand, span } => {
                d.wrap("UnpackExpression", *span, operand);
            }
            Expr::ColumnListSpec { expr, span } => {
                d.wrap("ColumnListSpec", *span, expr);
            }
            Expr::BracedConstructor(ctor) => ctor.dump(d),
            Expr::BracedNewConstructor { ty, ctor, span } => {
                d.pair("BracedNewConstructor", *span, ty, ctor);
            }
            Expr::StructBracedConstructor { ty, ctor, span } => {
                d.line("StructBracedConstructor", *span);
                d.child(|d| {
                    d.opt(ty.as_deref());
                    ctor.dump(d);
                });
            }
            Expr::TypedBracedConstructor { ty, ctor, span } => {
                d.pair("TypedBracedConstructor", *span, ty, ctor);
            }
            Expr::UpdateConstructor {
                function,
                ctor,
                span,
            } => {
                d.pair("UpdateConstructor", *span, function, ctor);
            }
            Expr::NewConstructor { ty, args, span } => {
                d.line("NewConstructor", *span);
                d.child(|d| {
                    ty.dump(d);
                    d.each(args);
                });
            }
        }
    }
}

impl Expr {
    /// The expression's byte range in the original SQL, without any parentheses around it,
    /// which is where BigQuery reports an error in it.
    pub fn span(&self) -> Span {
        self.unparenthesized().span_with_parentheses()
    }

    pub(crate) fn span_with_parentheses(&self) -> Span {
        super::visit::NodeSpan::node_span(self)
    }

    /// The expression inside any enclosing parentheses.
    pub fn unparenthesized(&self) -> &Expr {
        let mut e = self;
        while let Expr::Parenthesized { inner, .. } = e {
            e = inner;
        }
        e
    }

    pub(crate) fn unparenthesized_mut(&mut self) -> &mut Expr {
        let mut e = self;
        while let Expr::Parenthesized { inner, .. } = e {
            e = inner;
        }
        e
    }

    fn detach_children(&mut self, stack: &mut Vec<Expr>) {
        fn taken() -> Expr {
            Expr::NullLiteral {
                span: Span { start: 0, end: 0 },
            }
        }
        fn one(slot: &mut Expr, stack: &mut Vec<Expr>) {
            stack.push(std::mem::replace(slot, taken()));
        }
        fn opt(slot: &mut Option<Box<Expr>>, stack: &mut Vec<Expr>) {
            if let Some(b) = slot {
                one(b, stack);
            }
        }
        match self {
            Expr::TypedLiteral {
                kind: _,
                value,
                span: _,
            }
            | Expr::RangeLiteral {
                ty: _,
                value,
                span: _,
            } => {
                one(value, stack);
            }
            Expr::Parenthesized { inner, span: _ } => one(inner, stack),
            Expr::GraphIsLabeled {
                expr,
                is_not: _,
                label: _,
                span: _,
            } => one(expr, stack),
            Expr::Unary {
                op: _,
                operand,
                span: _,
            } => one(operand, stack),
            Expr::Binary {
                op: _,
                left,
                right,
                span: _,
            }
            | Expr::BitwiseShift {
                op: _,
                left,
                right,
                shift_loc: _,
                span: _,
            } => {
                one(left, stack);
                one(right, stack);
            }
            Expr::FunctionCall {
                name: _,
                chained_base,
                args,
                distinct: _,
                modifiers: _,
                hint: _,
                span: _,
            } => {
                if let Some(base) = chained_base {
                    one(base, stack);
                }
                stack.append(args);
            }
            Expr::Concat {
                operands: args,
                span: _,
            }
            | Expr::And {
                conjuncts: args,
                span: _,
            }
            | Expr::Or {
                disjuncts: args,
                span: _,
            }
            | Expr::ArrayConstructor {
                ty: _,
                elements: args,
                span: _,
            }
            | Expr::StructConstructorWithParens {
                fields: args,
                span: _,
            } => stack.append(args),
            Expr::AnalyticFunctionCall {
                function,
                window: _,
                span: _,
            } => one(function, stack),
            Expr::ExpressionWithAlias {
                expr,
                alias: _,
                span: _,
            } => one(expr, stack),
            Expr::DotIdentifier {
                expr,
                name: _,
                span: _,
            }
            | Expr::DotGeneralizedField {
                expr,
                path: _,
                span: _,
            } => {
                one(expr, stack);
            }
            Expr::NamedArgument {
                name: _,
                value,
                span: _,
            } => one(value, stack),
            Expr::Lambda {
                params,
                body,
                span: _,
            } => {
                one(params, stack);
                one(body, stack);
            }
            Expr::Between {
                operand,
                low,
                high,
                negated: _,
                between_loc: _,
                span: _,
            } => {
                one(operand, stack);
                one(low, stack);
                one(high, stack);
            }
            Expr::In {
                operand,
                hint: _,
                rhs: _,
                negated: _,
                in_loc: _,
                span: _,
            } => one(operand, stack),
            Expr::Quantified {
                left,
                op: _,
                op_loc: _,
                quantifier: _,
                quantifier_span: _,
                hint: _,
                rhs: _,
                span: _,
            } => one(left, stack),
            Expr::Case {
                operand,
                when_thens,
                else_result,
                span: _,
            } => {
                opt(operand, stack);
                stack.extend(
                    std::mem::take(when_thens)
                        .into_iter()
                        .flat_map(|(w, t)| [w, t]),
                );
                opt(else_result, stack);
            }
            Expr::Cast {
                operand,
                type_name: _,
                format: _,
                is_safe: _,
                span: _,
            } => one(operand, stack),
            Expr::WithExpression {
                select_list: _,
                select_list_span: _,
                expr,
                span: _,
            } => one(expr, stack),
            Expr::ArrayElement {
                array,
                position,
                bracket_loc: _,
                span: _,
            } => {
                one(array, stack);
                one(position, stack);
            }
            Expr::CastOperator {
                operand,
                type_name: _,
                is_safe: _,
                span: _,
            } => one(operand, stack),
            Expr::Extract {
                part,
                source,
                time_zone,
                span: _,
            } => {
                one(part, stack);
                one(source, stack);
                opt(time_zone, stack);
            }
            Expr::IntervalExpr {
                value,
                part: _,
                part_to: _,
                span: _,
            } => one(value, stack),
            Expr::ReplaceFields {
                expr,
                args: _,
                span: _,
            } => one(expr, stack),
            Expr::Unpack { operand, span: _ } => one(operand, stack),
            Expr::ColumnListSpec { expr, span: _ } => one(expr, stack),
            Expr::BracedConstructorExtendedExpr {
                expr,
                ctor: _,
                span: _,
            } => one(expr, stack),
            Expr::UpdateConstructor {
                function,
                ctor: _,
                span: _,
            } => one(function, stack),
            Expr::IntLiteral { text: _, span: _ }
            | Expr::FloatLiteral { text: _, span: _ }
            | Expr::StringLiteral {
                components: _,
                value: _,
                span: _,
            }
            | Expr::BytesLiteral {
                components: _,
                value: _,
                span: _,
            }
            | Expr::BoolLiteral { value: _, span: _ }
            | Expr::NullLiteral { span: _ }
            | Expr::DefaultLiteral { span: _ }
            | Expr::Path(_)
            | Expr::SequenceArg { path: _, span: _ }
            | Expr::ModelArg { path: _, span: _ }
            | Expr::FunctionRefArg { path: _, span: _ }
            | Expr::InputTableArgument { span: _ }
            | Expr::Star { span: _ }
            | Expr::ExpressionSubquery {
                modifier: _,
                hint: _,
                query: _,
                span: _,
            }
            | Expr::StructConstructorWithKeyword {
                ty: _,
                args: _,
                span: _,
            }
            | Expr::BracedConstructor(_)
            | Expr::BracedNewConstructor {
                ty: _,
                ctor: _,
                span: _,
            }
            | Expr::StructBracedConstructor {
                ty: _,
                ctor: _,
                span: _,
            }
            | Expr::TypedBracedConstructor {
                ty: _,
                ctor: _,
                span: _,
            }
            | Expr::NewConstructor {
                ty: _,
                args: _,
                span: _,
            }
            | Expr::NamedParameter { name: _, span: _ }
            | Expr::PositionalParameter {
                position: _,
                span: _,
            }
            | Expr::SystemVariable { path: _, span: _ } => {}
        }
    }
}

/// The operator of an [`Expr::Unary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnaryOp {
    /// `-`
    Minus,
    /// `+`
    Plus,
    /// `NOT`
    Not,
    /// `~`
    BitNot,
    /// Postfix `IS UNKNOWN`.
    IsUnknown,
    /// Postfix `IS NOT UNKNOWN`.
    IsNotUnknown,
}

impl UnaryOp {
    /// The operator as written in upper case, such as `"-"` or `"IS UNKNOWN"`.
    pub fn symbol(self) -> &'static str {
        match self {
            UnaryOp::Minus => "-",
            UnaryOp::Plus => "+",
            UnaryOp::Not => "NOT",
            UnaryOp::BitNot => "~",
            UnaryOp::IsUnknown => "IS UNKNOWN",
            UnaryOp::IsNotUnknown => "IS NOT UNKNOWN",
        }
    }
}

/// The operator of an [`Expr::Binary`] or [`Expr::BitwiseShift`], or the comparison of a
/// quantified comparison. The parser represents `AND` and `OR` chains as [`Expr::And`] and
/// [`Expr::Or`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinaryOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `=`
    Eq,
    /// `!=`
    NotEq,
    /// `<>`
    NotEqAngle,
    /// `<`
    Lt,
    /// `<=`
    LtEq,
    /// `>`
    Gt,
    /// `>=`
    GtEq,
    /// `AND`
    And,
    /// `OR`
    Or,
    /// `IS`, as in `x IS NULL` or `x IS TRUE`.
    Is,
    /// `IS NOT`
    IsNot,
    /// `IS DISTINCT FROM`
    IsDistinctFrom,
    /// `IS NOT DISTINCT FROM`
    IsNotDistinctFrom,
    /// `LIKE`
    Like,
    /// `NOT LIKE`
    NotLike,
    /// `&`
    BitAnd,
    /// `|`
    BitOr,
    /// `^`
    BitXor,
    /// `<<`
    Shl,
    /// `>>`
    Shr,
    /// `IS SOURCE OF` in a graph query.
    IsSourceOf,
    /// `IS NOT SOURCE OF` in a graph query.
    IsNotSourceOf,
    /// `IS DESTINATION OF` in a graph query.
    IsDestinationOf,
    /// `IS NOT DESTINATION OF` in a graph query.
    IsNotDestinationOf,
}

impl BinaryOp {
    /// The operator as written in upper case, such as `"<="` or `"IS DISTINCT FROM"`.
    pub fn symbol(self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Eq => "=",
            BinaryOp::NotEq => "!=",
            BinaryOp::NotEqAngle => "<>",
            BinaryOp::Lt => "<",
            BinaryOp::LtEq => "<=",
            BinaryOp::Gt => ">",
            BinaryOp::GtEq => ">=",
            BinaryOp::And => "AND",
            BinaryOp::Or => "OR",
            BinaryOp::Is => "IS",
            BinaryOp::IsNot => "IS NOT",
            BinaryOp::IsDistinctFrom => "IS DISTINCT FROM",
            BinaryOp::IsNotDistinctFrom => "IS NOT DISTINCT FROM",
            BinaryOp::Like => "LIKE",
            BinaryOp::NotLike => "NOT LIKE",
            BinaryOp::BitAnd => "&",
            BinaryOp::BitOr => "|",
            BinaryOp::BitXor => "^",
            BinaryOp::Shl => "<<",
            BinaryOp::Shr => ">>",
            BinaryOp::IsSourceOf => "IS SOURCE OF",
            BinaryOp::IsNotSourceOf => "IS NOT SOURCE OF",
            BinaryOp::IsDestinationOf => "IS DESTINATION OF",
            BinaryOp::IsNotDestinationOf => "IS NOT DESTINATION OF",
        }
    }
}
