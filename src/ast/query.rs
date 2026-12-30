use super::node::node;
use super::{
    Alias, Collate, Expr, FromClause, GqlGraphPatternQuery, GqlLinearOpsQuery, GqlQuery, Hint,
    Identifier, IdentifierOrUnpackList, OptionsList, PipeOperator, PipeOperatorKind, Select,
    TableClause,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node! {
    /// A query used as a statement.
    QueryStatement { query: Query },
    /// A query, `[WITH ...] body [ORDER BY ...] [LIMIT ...] [|> operator ...]`;
    /// `is_pivot_input` marks a parenthesized subquery in `FROM` that a `PIVOT` follows.
    Query {
        with_clause: Option<Box<WithClause>>, body: QueryBody, order_by: Option<Box<OrderBy>>,
        limit_offset: Option<Box<LimitOffset>>, pipe_operators: Vec<PipeOperator>,
        -is_pivot_input: bool,
    } as if *is_pivot_input { "Query (pivot input)" } else { "Query" },
}

impl Query {
    pub(crate) fn bare(body: QueryBody, span: Span) -> Self {
        Self {
            with_clause: None,
            body,
            order_by: None,
            limit_offset: None,
            pipe_operators: Vec::new(),
            is_pivot_input: false,
            span,
        }
    }

    /// Whether the query ends in computing a select list: that of its last pipe operator other
    /// than AS, or else of its SELECT.
    pub(crate) fn ends_in_projection(&self) -> bool {
        use PipeOperatorKind as Kind;
        let mut operators = self.pipe_operators.iter().rev().map(|pipe| &pipe.kind);
        if self.with_clause.is_some() || operators.clone().any(|kind| matches!(kind, Kind::With(_)))
        {
            return false;
        }
        match operators.find(|kind| !matches!(kind, Kind::As(_))) {
            Some(Kind::Select(select)) => !select.distinct,
            Some(kind) => matches!(
                kind,
                Kind::Extend(_) | Kind::Set(_) | Kind::Rename(_) | Kind::Drop(_)
            ),
            None => match &self.body {
                QueryBody::Primary(QueryPrimary::Select(select)) => {
                    !select.distinct && self.order_by.is_none() && self.limit_offset.is_none()
                }
                _ => false,
            },
        }
    }
}

node! {
    /// `WITH [RECURSIVE] entry, ...`.
    WithClause {
        -recursive: bool, entries: Vec<WithClauseEntry>,
    } as if *recursive { "WithClause (recursive)" } else { "WithClause" },
}

impl WithClause {
    pub(crate) fn aliased_queries(&self) -> impl DoubleEndedIterator<Item = &AliasedQuery> {
        self.entries.iter().filter_map(|entry| match entry {
            WithClauseEntry::Query(query) => Some(query),
            WithClauseEntry::GroupRows(_) => None,
        })
    }
}

node! {
    /// One entry of a [`WithClause`].
    enum WithClauseEntry {
        /// `name AS (query)`.
        Query(AliasedQuery),
        /// `name AS GROUP ROWS`.
        GroupRows(AliasedGroupRows),
    } as "WithClauseEntry",
    /// `name AS (query)` in a `WITH` clause, with an optional recursion depth modifier.
    AliasedQuery {
        name: Identifier, query: Box<Query>, modifiers: Option<Box<AliasedQueryModifiers>>,
    },
    /// `name AS GROUP ROWS` in a `WITH` clause.
    AliasedGroupRows { name: Identifier },
    /// The modifiers after a recursive `WITH` entry.
    AliasedQueryModifiers { recursion_depth: RecursionDepthModifier },
    /// `WITH DEPTH [AS alias] [BETWEEN lower AND upper | MAX upper]` of a recursive query.
    RecursionDepthModifier {
        alias: Option<Alias>, lower_bound: IntOrUnbounded, upper_bound: IntOrUnbounded,
    },
    /// A recursion depth bound; `value` is `None` when the bound is unbounded or unwritten.
    IntOrUnbounded { value: Option<Expr> },
    /// The body of a [`Query`].
    enum QueryBody {
        Primary(QueryPrimary),
        Table(Box<TableClause>),
        SetOperation(Box<SetOperation>),
        From(FromQuery),
        Gql(Box<GqlQuery>),
        GqlGraphPattern(Box<GqlGraphPatternQuery>),
        GqlLinearOps(Box<GqlLinearOpsQuery>),
    },
    /// A query that starts with `FROM`, usually followed by pipe operators.
    FromQuery { from_clause: FromClause },
    /// An operand of a set operation, or a whole query body.
    enum QueryPrimary {
        /// A `SELECT` block.
        Select(Box<Select>),
        /// `TABLE name`.
        Table { table: Box<TableClause> } as "Query",
        /// `(query)`.
        Parenthesized(ParenthesizedQuery),
        /// `(query) AS alias`.
        Aliased(Box<AliasedQueryExpression>),
    },
    /// `(query)` as a query operand.
    ParenthesizedQuery { query: Box<Query> } as "",
    /// `(query) AS alias` as a query operand.
    AliasedQueryExpression { query: Box<Query>, alias: Alias },
    /// Two or more queries combined with `UNION`, `INTERSECT` or `EXCEPT`; `metadata` holds the
    /// operator between each pair of adjacent `inputs`.
    SetOperation {
        metadata: SetOperationMetadataList, inputs: Vec<QueryPrimary>,
    } as match metadata.first() {
        Some(first) => format!(
            "SetOperation({} {})",
            first.op.kind.label(),
            first.all_or_distinct.kind.label(),
        ),
        None => "SetOperation".to_string(),
    },
    /// One set operator, such as `UNION ALL` or `FULL UNION ALL BY NAME`, with its modifiers.
    SetOperationMetadata {
        op: SetOperationType, all_or_distinct: SetOperationAllOrDistinct, hint: Option<Hint>,
        column_match: Option<ColumnMatch>, column_propagation: Option<ColumnPropagation>,
        column_list: Option<IdentifierOrUnpackList>,
    },
    /// The operators of a set operation.
    list SetOperationMetadataList { SetOperationMetadata },
    /// The set operator keyword.
    SetOperationType { -kind: SetOpType },
    /// `ALL` or `DISTINCT` after a set operator.
    SetOperationAllOrDistinct { -kind: AllOrDistinct },
    /// How a set operation matches columns between its inputs.
    ColumnMatch { -mode: ColumnMatchMode } as "SetOperationColumnMatchMode",
}

impl SetOperationMetadata {
    pub(crate) fn operator(&self) -> (SetOpType, AllOrDistinct) {
        (self.op.kind, self.all_or_distinct.kind)
    }
}

/// The column matching of a [`ColumnMatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnMatchMode {
    /// `CORRESPONDING`
    Corresponding,
    /// `CORRESPONDING BY (column, ...)`
    CorrespondingBy,
    /// `BY NAME`
    ByName,
    /// `BY NAME ON (column, ...)`
    ByNameOn,
}

node! {
    /// Which columns a name-matching set operation keeps.
    ColumnPropagation { -mode: ColumnPropagationMode } as "SetOperationColumnPropagationMode",
}

labelled_enum! {
    /// The column propagation of a [`ColumnPropagation`].
    pub enum ColumnPropagationMode {
        /// `FULL`
        Full => "FULL",
        /// `LEFT`
        Left => "LEFT",
        /// `INNER`
        Inner => "INNER",
        /// `STRICT`
        Strict => "STRICT",
    }
    pub fn label(self) -> &'static str;
}

labelled_enum! {
    /// A set operator.
    pub enum SetOpType {
        /// `UNION`
        Union => "UNION",
        /// `INTERSECT`
        Intersect => "INTERSECT",
        /// `EXCEPT`
        Except => "EXCEPT",
    }
    pub(super) fn label(self) -> &'static str;
}

labelled_enum! {
    /// Whether a set operator keeps duplicate rows.
    pub enum AllOrDistinct {
        /// `ALL`
        All => "ALL",
        /// `DISTINCT`
        Distinct => "DISTINCT",
    }
    pub(super) fn label(self) -> &'static str;
}

node! {
    /// `LIMIT count [OFFSET skip]`.
    LimitOffset { limit: Limit, offset: Option<Expr> },
    /// `LIMIT count`.
    Limit { count: LimitCount },
    /// How many rows a [`Limit`] keeps.
    kind LimitCount {
        /// A number of rows.
        Expr(Expr),
        /// `ALL`
        All(LimitAll),
    },
    /// The `ALL` of `LIMIT ALL`.
    LimitAll {},
    /// `ORDER BY item, ...`.
    OrderBy { hint: Option<Hint>, items: Vec<OrderingExpression> },
    /// One `ORDER BY` item, `expression [COLLATE ...] [ASC | DESC] [NULLS {FIRST | LAST}]`.
    OrderingExpression {
        expr: Expr, collate: Option<Collate>, +direction: OrderingDirection,
        null_order: Option<NullOrder>, options: Option<OptionsList>,
    },
}

labelled_enum! {
    /// The sort direction of an ordering item.
    pub enum OrderingDirection {
        /// No direction keyword, which sorts ascending.
        Unspecified => "ASC",
        /// `ASC`
        Asc => "ASC EXPLICITLY",
        /// `DESC`
        Desc => "DESC",
    }
    pub(super) fn label(self) -> &'static str;
}

node! {
    /// `NULLS FIRST` or `NULLS LAST`.
    #[derive(Clone, Copy)]
    NullOrder { -nulls_first: bool } as if *nulls_first {
        "NullOrder(NULLS FIRST)"
    } else {
        "NullOrder(NULLS LAST)"
    },
}
