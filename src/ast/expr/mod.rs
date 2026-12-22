mod braced;
mod call;
mod operand;

pub use braced::*;
pub use call::*;
pub use operand::*;

use super::node::{node, with_modifiers};
use super::visit::SyntaxNode;
use super::{
    Alias, GraphLabelExpr, Hint, Identifier, PathExpression, Query, SelectList, Type,
    WindowSpecification,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;
use crate::spine::{Spine, SpineNode};

node! {
    /// An expression. Every variant carries its byte range as `span`, or inside its payload.
    enum Expr {
        /// An integer literal; `value` is `None` if a `u64` cannot hold it.
        IntLiteral {
            -value: Option<u64>,
        } as |sql: &str, span: Span| format!("IntLiteral({})", span.text(sql)),
        /// A floating-point literal.
        FloatLiteral {} as |sql: &str, span: Span| format!("FloatLiteral({})", span.text(sql)),
        /// A string literal; `value` is the unescaped concatenation of `components`.
        StringLiteral { components: Vec<LiteralComponent>, -value: String },
        /// A bytes literal; `value` is the unescaped concatenation of `components`.
        BytesLiteral { components: Vec<LiteralComponent>, -value: Vec<u8> },
        /// `TRUE` or `FALSE`.
        BoolLiteral {
            -value: bool,
        } as |sql: &str, span: Span| format!("BooleanLiteral({})", span.text(sql)),
        /// `NULL`.
        NullLiteral {} as |sql: &str, span: Span| format!("NullLiteral({})", span.text(sql)),
        /// `DEFAULT` where a value is expected, as in `UPDATE ... SET c = DEFAULT`.
        DefaultLiteral {},
        /// A type keyword followed by a string literal, such as `DATE '2024-01-01'` or `JSON '{}'`.
        TypedLiteral { -kind: TypedLiteralKind, value: Box<Expr> } as kind.label(),
        /// `RANGE<type> 'literal'`.
        RangeLiteral { ty: Box<Type>, value: Box<Expr> },
        /// A name or dotted path, such as `column` or `table.column`.
        Path(PathExpression),
        /// `(expression)`.
        Parenthesized { inner: Box<Expr> } as "",
        /// A prefix operator, or a postfix `IS [NOT] UNKNOWN`.
        Unary { -op: UnaryOp, operand: Spine<Expr> } as format!("UnaryExpression({})", op.symbol()),
        /// A binary operator other than `AND`, `OR`, `||`, `<<` and `>>`.
        Binary {
            -op: BinaryOp, left: Spine<Expr>, right: Box<Expr>,
        } as format!("BinaryExpression({})", op.symbol()),
        /// `left << right` or `left >> right`; `shift_loc` spans the operator.
        BitwiseShift {
            -op: BinaryOp,
            left: Spine<Expr>,
            shift_loc: Location,
            right: Box<Expr>,
        } as format!("BitwiseShiftExpression({})", op.symbol()),
        /// `name([DISTINCT] argument, ... [modifiers])`; `chained_base` holds `x` in a chained
        /// call such as `x.f()` or `x.(path.f)()`.
        FunctionCall {
            name: PathExpression,
            chained_base: Option<Spine<Expr>>,
            args: Vec<Expr>,
            -distinct: bool,
            modifiers: Option<Box<CallModifiers>>,
            hint: Option<Box<Hint>>,
        } as with_modifiers(
            "FunctionCall",
            &[
                distinct.then_some("distinct=true"),
                chained_base.is_some().then_some("is_chained_call=true"),
            ],
        ),
        /// `function_call OVER window`.
        AnalyticFunctionCall { function: Spine<Expr>, window: Box<WindowSpecification> },
        /// `function_call WITHIN (...)`, which BigQuery parses but allows in no clause; `bounds`
        /// holds the expressions of the range.
        EstimatorFunctionCall { function: Spine<Expr>, bounds: Vec<Expr> },
        /// `SEQUENCE name` as a function argument.
        SequenceArg { path: PathExpression },
        /// `MODEL name` as a function argument.
        ModelArg { path: PathExpression },
        /// `FUNCTION name` as a function argument.
        FunctionRefArg { path: PathExpression },
        /// `INPUT TABLE` as a table-valued function argument.
        InputTableArgument {},
        /// `params -> body` as a function argument; `params` is a name or a parenthesized list.
        Lambda { params: Box<Expr>, body: Box<Expr> },
        /// `expression AS alias` as a function argument.
        ExpressionWithAlias { expr: Box<Expr>, alias: Alias },
        /// `*` as a function argument, as in `COUNT(*)`.
        Star {} as "Star(*)",
        /// `name => value` as a function argument.
        NamedArgument { name: Identifier, value: Box<Expr> },
        /// `a || b || ...`, flattened.
        Concat { operands: Vec<Expr> } as "ConcatExpr",
        /// `a AND b AND ...`, flattened.
        And { conjuncts: Vec<Expr> } as "AndExpr",
        /// `a OR b OR ...`, flattened.
        Or { disjuncts: Vec<Expr> } as "OrExpr",
        /// `operand [NOT] BETWEEN low AND high`; `between_loc` spans `BETWEEN`.
        Between {
            operand: Box<Expr>,
            between_loc: Location,
            low: Box<Expr>,
            high: Box<Expr>,
            -negated: bool,
        } as if *negated {
            "BetweenExpression(NOT BETWEEN)"
        } else {
            "BetweenExpression(BETWEEN)"
        },
        /// `operand [NOT] IN rhs`; `in_loc` spans `IN`.
        In {
            operand: Box<Expr>,
            in_loc: Location,
            hint: Option<Box<Hint>>,
            rhs: PredicateRhs,
            -negated: bool,
        } as if *negated { "InExpression(NOT IN)" } else { "InExpression(IN)" },
        /// `left op {ANY | SOME | ALL} rhs`, such as `x = ANY (1, 2)` or `x LIKE ALL UNNEST(a)`.
        Quantified {
            left: Box<Expr>,
            -op: QuantifiedOp,
            op_loc: Location,
            quantifier: AnySomeAllOp,
            hint: Option<Box<Hint>>,
            rhs: PredicateRhs,
        } as match op {
            QuantifiedOp::Compare(op) => format!("QuantifiedComparisonExpression({})", op.symbol()),
            QuantifiedOp::Like { negated: false } => "LikeExpression(LIKE)".to_string(),
            QuantifiedOp::Like { negated: true } => "LikeExpression(NOT LIKE)".to_string(),
        },
        /// `element IS [NOT] LABELED label_expression` in a graph query.
        GraphIsLabeled {
            expr: Spine<Expr>, -is_not: bool, label: GraphLabelExpr,
        } as "GraphIsLabeledPredicate",
        /// A subquery used as a value: `(query)`, `ARRAY(query)`, `EXISTS(query)` or `VALUE {...}`.
        ExpressionSubquery {
            -modifier: SubqueryModifier,
            hint: Option<Box<Hint>>,
            query: Box<Query>,
        } as match modifier {
            SubqueryModifier::Scalar => "ExpressionSubquery",
            SubqueryModifier::Exists => "ExpressionSubquery(modifier=EXISTS)",
            SubqueryModifier::Array => "ExpressionSubquery(modifier=ARRAY)",
            SubqueryModifier::Value => "ExpressionSubquery(modifier=VALUE)",
        },
        /// `CASE [operand] WHEN ... THEN ... [ELSE ...] END`.
        Case {
            operand: Option<Box<Expr>>,
            when_thens: Vec<(Expr, Expr)>,
            else_result: Option<Box<Expr>>,
        } as match operand {
            Some(_) => "CaseValueExpression",
            None => "CaseNoValueExpression",
        },
        /// `CAST(operand AS type [FORMAT ...])`, or `SAFE_CAST` when `is_safe`.
        Cast {
            operand: Box<Expr>,
            type_name: Box<Type>,
            format: Option<Box<FormatClause>>,
            -is_safe: bool,
        } as cast_label(*is_safe),
        /// `WITH(name AS value, ..., result)`.
        WithExpression { select_list: SelectList, expr: Box<Expr> },
        /// `array[position]`; `bracket_loc` spans `[`.
        ArrayElement { array: Spine<Expr>, bracket_loc: Location, position: Box<Expr> },
        /// `operand::type`, or `operand?::type` when `is_safe`.
        CastOperator {
            operand: Spine<Expr>, type_name: Box<Type>, -is_safe: bool,
        } as cast_label(*is_safe),
        /// `expression.name`, where `expression` is not itself a plain path.
        DotIdentifier { expr: Spine<Expr>, name: Identifier },
        /// `expression.(path)`, a field or extension access by parenthesized path.
        DotGeneralizedField { expr: Spine<Expr>, path: PathExpression },
        /// `EXTRACT(part FROM source [AT TIME ZONE time_zone])`.
        Extract {
            part: Box<Expr>, source: Box<Expr>, time_zone: Option<Box<Expr>>,
        } as "ExtractExpression",
        /// `INTERVAL value part [TO part_to]`.
        IntervalExpr { value: Box<Expr>, part: Identifier, part_to: Option<Identifier> },
        /// `REPLACE_FIELDS(expression, value AS path, ...)`.
        ReplaceFields { expr: Box<Expr>, args: Vec<ReplaceFieldsArg> } as "ReplaceFieldsExpression",
        /// `[element, ...]` or `ARRAY[<type>][element, ...]`.
        ArrayConstructor { ty: Option<Box<Type>>, elements: Vec<Expr> },
        /// `(a, b, ...)`, a struct of two or more fields.
        StructConstructorWithParens { fields: Vec<Expr> },
        /// `STRUCT[<type>](argument, ...)`.
        StructConstructorWithKeyword { ty: Option<Box<Type>>, args: Vec<StructConstructorArg> },
        /// `{field: value, ...}` on its own.
        BracedConstructor(BracedConstructor),
        /// `NEW type {field: value, ...}`.
        BracedNewConstructor { ty: Box<Type>, ctor: BracedConstructor },
        /// `STRUCT[<type>] {field: value, ...}`.
        StructBracedConstructor { ty: Option<Box<Type>>, ctor: BracedConstructor },
        /// `NEW MAP<key, value> {...}`.
        TypedBracedConstructor { ty: Box<Type>, ctor: BracedConstructor },
        /// `expression {field: value, ...}`, a braced constructor applied to an expression.
        BracedConstructorExtendedExpr { expr: Spine<Expr>, ctor: BracedConstructor },
        /// `UPDATE(expression) {field: value, ...}`.
        UpdateConstructor { function: Box<Expr>, ctor: BracedConstructor },
        /// `NEW type(argument, ...)`.
        NewConstructor { ty: Box<Type>, args: Vec<NewConstructorArg> },
        /// `@name`.
        NamedParameter { name: Identifier } as "ParameterExpr",
        /// `?`; `position` is its 1-based index among the positional parameters.
        PositionalParameter { -position: u32 } as format!("ParameterExpr({position})"),
        /// `**operand` in a column list, such as that of `* EXCEPT (...)`, `|> DROP` or `UNPIVOT`.
        Unpack { operand: Box<Expr> } as "UnpackExpression",
        /// `COLUMNS(expression)`.
        ColumnListSpec { expr: Box<Expr> },
        /// `@@name`.
        SystemVariable { path: PathExpression } as "SystemVariableExpr",
    },
    /// The byte range of an operator or punctuation token that errors point to.
    #[derive(Copy)]
    Location {},
}

fn cast_label(is_safe: bool) -> &'static str {
    if is_safe {
        "CastExpression(return_null_on_error=true)"
    } else {
        "CastExpression"
    }
}

impl Expr {
    /// The text of a node that the parser fills only with a string literal.
    pub(crate) fn string_literal_text(&self) -> &str {
        match self {
            Expr::StringLiteral { value, .. } => value,
            _ => unreachable!("the parser accepts only a string literal here"),
        }
    }

    /// The expression's byte range in the original SQL, without any parentheses around it,
    /// which is where BigQuery reports an error in it.
    pub fn span(&self) -> Span {
        self.unparenthesized().span_with_parentheses()
    }

    pub(crate) fn span_with_parentheses(&self) -> Span {
        SyntaxNode::node_span(self)
    }

    /// The expression inside any enclosing parentheses.
    pub fn unparenthesized(&self) -> &Expr {
        let mut e = self;
        while let Expr::Parenthesized { inner, .. } = e {
            e = inner;
        }
        e
    }
}

/// The pattern of the expressions that can repeat without bound, as in `a + b + c` or `x.f.g`,
/// which binds the first operand.
macro_rules! chained {
    ($operand:ident) => {
        Expr::Unary {
            operand: $operand,
            ..
        } | Expr::Binary { left: $operand, .. }
            | Expr::BitwiseShift { left: $operand, .. }
            | Expr::AnalyticFunctionCall {
                function: $operand,
                ..
            }
            | Expr::EstimatorFunctionCall {
                function: $operand,
                ..
            }
            | Expr::GraphIsLabeled { expr: $operand, .. }
            | Expr::ArrayElement {
                array: $operand,
                ..
            }
            | Expr::CastOperator {
                operand: $operand,
                ..
            }
            | Expr::DotIdentifier { expr: $operand, .. }
            | Expr::DotGeneralizedField { expr: $operand, .. }
            | Expr::BracedConstructorExtendedExpr { expr: $operand, .. }
            | Expr::FunctionCall {
                chained_base: Some($operand),
                ..
            }
    };
}

impl SpineNode for Expr {
    fn spine_child(&self) -> Option<&Self> {
        match self {
            chained!(operand) => Some(operand),
            _ => None,
        }
    }

    fn take_spine_child(&mut self) -> Option<Self> {
        match self {
            chained!(operand) => {
                let span = Span { start: 0, end: 0 };
                Some(std::mem::replace(operand, Expr::NullLiteral { span }))
            }
            _ => None,
        }
    }
}

labelled_enum! {
    /// The operator of an [`Expr::Unary`].
    pub enum UnaryOp {
        /// `-`
        Minus => "-",
        /// `+`
        Plus => "+",
        /// `NOT`
        Not => "NOT",
        /// `~`
        BitNot => "~",
        /// Postfix `IS UNKNOWN`.
        IsUnknown => "IS UNKNOWN",
        /// Postfix `IS NOT UNKNOWN`.
        IsNotUnknown => "IS NOT UNKNOWN",
    }
    /// The operator as written in upper case, such as `"-"` or `"IS UNKNOWN"`.
    pub fn symbol(self) -> &'static str;
}

labelled_enum! {
    /// The operator of an [`Expr::Binary`] or [`Expr::BitwiseShift`], or the comparison of a
    /// quantified comparison. The parser represents `AND` and `OR` chains as [`Expr::And`] and
    /// [`Expr::Or`].
    pub enum BinaryOp {
        /// `+`
        Add => "+",
        /// `-`
        Sub => "-",
        /// `*`
        Mul => "*",
        /// `/`
        Div => "/",
        /// `=`
        Eq => "=",
        /// `!=`
        NotEq => "!=",
        /// `<>`
        NotEqAngle => "<>",
        /// `<`
        Lt => "<",
        /// `<=`
        LtEq => "<=",
        /// `>`
        Gt => ">",
        /// `>=`
        GtEq => ">=",
        /// `AND`
        And => "AND",
        /// `OR`
        Or => "OR",
        /// `IS`, as in `x IS NULL` or `x IS TRUE`.
        Is => "IS",
        /// `IS NOT`
        IsNot => "IS NOT",
        /// `IS DISTINCT FROM`
        IsDistinctFrom => "IS DISTINCT FROM",
        /// `IS NOT DISTINCT FROM`
        IsNotDistinctFrom => "IS NOT DISTINCT FROM",
        /// `LIKE`
        Like => "LIKE",
        /// `NOT LIKE`
        NotLike => "NOT LIKE",
        /// `&`
        BitAnd => "&",
        /// `|`
        BitOr => "|",
        /// `^`
        BitXor => "^",
        /// `<<`
        Shl => "<<",
        /// `>>`
        Shr => ">>",
        /// `IS SOURCE OF` in a graph query.
        IsSourceOf => "IS SOURCE OF",
        /// `IS NOT SOURCE OF` in a graph query.
        IsNotSourceOf => "IS NOT SOURCE OF",
        /// `IS DESTINATION OF` in a graph query.
        IsDestinationOf => "IS DESTINATION OF",
        /// `IS NOT DESTINATION OF` in a graph query.
        IsNotDestinationOf => "IS NOT DESTINATION OF",
    }
    /// The operator as written in upper case, such as `"<="` or `"IS DISTINCT FROM"`.
    pub fn symbol(self) -> &'static str;
}
