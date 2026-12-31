mod call;
mod operand;

pub use call::*;
pub use operand::*;

use super::node::node;
use super::visit::SyntaxNode;
use super::*;
use crate::spine::SpineNode;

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
        StringLiteral { components: LiteralComponents, -value: String },
        /// A bytes literal; `value` is the unescaped concatenation of `components`.
        BytesLiteral { components: LiteralComponents, -value: Vec<u8> },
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
        /// A binary operator other than `AND`, `OR` and `||`; `shift_loc` spans a `<<` or `>>`.
        Binary {
            -op: BinaryOp,
            left: Spine<Expr>,
            shift_loc: Option<Location>,
            right: Box<Expr>,
        } as match shift_loc {
            Some(_) => format!("BitwiseShiftExpression({})", op.symbol()),
            None => format!("BinaryExpression({})", op.symbol()),
        },
        /// A function call without `OVER` or `WITHIN`.
        FunctionCall(FunctionCall),
        /// `function_call OVER window`.
        AnalyticFunctionCall { function: Box<FunctionCall>, window: Box<WindowSpecification> },
        /// `function_call WITHIN (...)`, which BigQuery parses but allows in no clause; `bounds`
        /// holds the expressions of the range.
        EstimatorFunctionCall { function: Box<FunctionCall>, bounds: Vec<Expr> },
        /// `INPUT TABLE` as a table-valued function argument.
        InputTableArgument {},
        /// `expression AS alias` as a function argument.
        ExpressionWithAlias { expr: Box<Expr>, alias: Alias },
        /// `*` as a function argument, as in `COUNT(*)`.
        Star {} as "Star(*)",
        /// `name => value` as a function argument.
        NamedArgument { name: Identifier, value: Box<Expr> },
        /// `a AND b AND ...`, `a OR b OR ...` or `a || b || ...`, flattened.
        Variadic { -op: BinaryOp, operands: Vec<Expr> } as match op {
            BinaryOp::And => "AndExpr",
            BinaryOp::Or => "OrExpr",
            _ => "ConcatExpr",
        },
        /// `operand [NOT] BETWEEN low AND high`.
        Between(Box<BetweenExpression>),
        /// `operand [NOT] IN rhs`.
        In(Box<InExpression>),
        /// `left op {ANY | SOME | ALL} rhs`, such as `x = ANY (1, 2)` or `x LIKE ALL UNNEST(a)`.
        Quantified(Box<QuantifiedExpression>),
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
        Case(Box<CaseExpression>),
        /// `CAST(operand AS type [FORMAT ...])`, or `SAFE_CAST` when `is_safe`.
        Cast(Box<CastExpression>),
        /// `WITH(name AS value, ..., result)`.
        WithExpression { select_list: NamedExprList, expr: Box<Expr> },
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
        Extract(Box<ExtractExpression>),
        /// `INTERVAL value part [TO part_to]`.
        IntervalExpr(Box<IntervalExpr>),
        /// `[element, ...]` or `ARRAY[<type>][element, ...]`.
        ArrayConstructor { ty: Option<Box<Type>>, elements: Vec<Expr> },
        /// `(a, b, ...)`, a struct of two or more fields.
        StructConstructorWithParens { fields: Vec<Expr> },
        /// `STRUCT[<type>](argument, ...)`.
        StructConstructorWithKeyword { ty: Option<Box<Type>>, args: Vec<AliasedExpr> },
        /// `NEW MAP<key, value> {...}`; `values` has the expressions in the braces.
        TypedBracedConstructor { ty: Box<Type>, values: Vec<Expr> },
        /// `expression {field: value, ...}`, a braced constructor applied to an expression.
        BracedConstructorExtendedExpr { expr: Spine<Expr>, ctor: Box<Expr> },
        /// `NEW type(argument [AS name], ...)`.
        NewConstructor { ty: Box<Type>, args: Vec<Expr> },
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
        /// An argument `FUNCTION name`, `MODEL name`, `SEQUENCE name` or `params -> body`, a
        /// `REPLACE_FIELDS(...)`, or a `{field: value, ...}`, alone or after `NEW type`,
        /// `STRUCT[<type>]` or `UPDATE(expression)`.
        NotSupported(NotSupported),
    },
    /// The operands of [`Expr::Between`]; `between_loc` spans `BETWEEN`.
    BetweenExpression {
        operand: Expr, between_loc: Location, low: Expr, high: Expr, -negated: bool,
    } as if *negated { "BetweenExpression(NOT BETWEEN)" } else { "BetweenExpression(BETWEEN)" },
    /// The operands of [`Expr::In`]; `in_loc` spans `IN`.
    InExpression {
        operand: Expr, in_loc: Location, hint: Option<Hint>, rhs: PredicateRhs, -negated: bool,
    } as if *negated { "InExpression(NOT IN)" } else { "InExpression(IN)" },
    /// The operands of [`Expr::Quantified`]; `op_loc` spans the operator.
    QuantifiedExpression {
        left: Expr,
        -op: QuantifiedOp,
        op_loc: Location,
        quantifier: AnySomeAllOp,
        hint: Option<Hint>,
        rhs: PredicateRhs,
    } as match op {
        QuantifiedOp::Compare(op) => format!("QuantifiedComparisonExpression({})", op.symbol()),
        QuantifiedOp::Like { negated: false } => "LikeExpression(LIKE)".to_string(),
        QuantifiedOp::Like { negated: true } => "LikeExpression(NOT LIKE)".to_string(),
    },
    /// The parts of [`Expr::Case`].
    CaseExpression {
        operand: Option<Expr>, when_thens: Vec<(Expr, Expr)>, else_result: Option<Expr>,
    } as match operand {
        Some(_) => "CaseValueExpression",
        None => "CaseNoValueExpression",
    },
    /// The parts of [`Expr::Cast`].
    CastExpression {
        operand: Expr, type_name: Type, format: Option<FormatClause>, -is_safe: bool,
    } as cast_label(*is_safe),
    /// The parts of [`Expr::Extract`].
    ExtractExpression { part: Expr, source: Expr, time_zone: Option<Expr> },
    /// The parts of [`Expr::IntervalExpr`].
    IntervalExpr { value: Expr, part: Identifier, part_to: Option<Identifier> },
    /// The byte range of an operator or punctuation token that errors point to.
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
    /// Whether this is a lambda, or a reference such as `MODEL name`, which only a call takes.
    pub(crate) fn is_only_an_argument(&self) -> bool {
        const ARGUMENTS: [&str; 4] = ["FunctionRefArg", "Lambda", "ModelArg", "SequenceArg"];
        matches!(self, Expr::NotSupported(node) if ARGUMENTS.contains(&node.name))
    }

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

    /// Where BigQuery reports an error of the operator that this expression applies.
    pub(crate) fn operator_span(&self) -> Span {
        match self {
            Expr::Binary {
                shift_loc: Some(shift),
                ..
            } => shift.span,
            Expr::Between(between) => between.between_loc.span,
            Expr::In(membership) => membership.in_loc.span,
            Expr::Quantified(quantified) => quantified.op_loc.span,
            _ => self.span_with_parentheses(),
        }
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
            | Expr::FunctionCall(FunctionCall {
                chained_base: Some($operand),
                ..
            })
    };
}

impl SpineNode for Expr {
    fn spine_child(&self) -> Option<&Self> {
        match self {
            chained!(operand) => Some(operand),
            Expr::AnalyticFunctionCall { function, .. }
            | Expr::EstimatorFunctionCall { function, .. } => function.chained_base.as_deref(),
            _ => None,
        }
    }

    fn take_spine_child(&mut self) -> Option<Self> {
        let operand = match self {
            chained!(operand) => operand,
            Expr::AnalyticFunctionCall { function, .. }
            | Expr::EstimatorFunctionCall { function, .. } => function.chained_base.as_mut()?,
            _ => return None,
        };
        let span = Span { start: 0, end: 0 };
        Some(std::mem::replace(operand, Expr::NullLiteral { span }))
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
    /// The operator of an [`Expr::Binary`] or an [`Expr::Variadic`], or the comparison of a
    /// quantified comparison.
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
        /// `||`
        Concat => "||",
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
