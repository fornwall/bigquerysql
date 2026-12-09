use super::dump::{Dump, Dumper, dump_delegating};
use super::node::node;
use super::{
    Alias, Collate, Expr, FromClause, GqlGraphPatternQuery, GqlLinearOpsQuery, GqlQuery, Hint,
    Identifier, IdentifierOrUnpack, OptionsList, PipeOperator, Select, TableClause,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node!(
    /// A query used as a statement.
    QueryStatement { !query: Query }
);

node!(
    /// A query, `[WITH ...] body [ORDER BY ...] [LIMIT ...] [|> operator ...]`;
    /// `is_pivot_input` marks a parenthesized subquery in `FROM` that a `PIVOT` follows.
    Query label: |n| if n.is_pivot_input { "Query (pivot input)" } else { "Query" }, {
        ?with_clause: Box<WithClause>, !body: QueryBody, ?order_by: Box<OrderBy>,
        ?limit_offset: Box<LimitOffset>, ..pipe_operators: PipeOperator, -is_pivot_input: bool,
    }
);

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
}

/// `WITH [RECURSIVE] entry, ...`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct WithClause {
    pub recursive: bool,
    pub entries: Vec<WithClauseEntry>,
    pub span: Span,
}

impl WithClause {
    pub(crate) fn aliased_queries(&self) -> impl DoubleEndedIterator<Item = &AliasedQuery> {
        self.entries.iter().filter_map(|entry| match entry {
            WithClauseEntry::Query(query) => Some(query),
            WithClauseEntry::GroupRows(_) => None,
        })
    }
}

impl Dump for WithClause {
    fn dump(&self, d: &mut Dumper) {
        let label = if self.recursive {
            "WithClause (recursive)"
        } else {
            "WithClause"
        };
        d.line(label, self.span);
        d.child(|d| {
            for entry in &self.entries {
                d.wrap("WithClauseEntry", entry.span(), entry);
            }
        });
    }
}

/// One entry of a [`WithClause`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WithClauseEntry {
    /// `name AS (query)`.
    Query(AliasedQuery),
    /// `name AS GROUP ROWS`.
    GroupRows(AliasedGroupRows),
}

impl WithClauseEntry {
    /// The entry's byte range in the original SQL.
    pub fn span(&self) -> Span {
        match self {
            WithClauseEntry::Query(query) => query.span,
            WithClauseEntry::GroupRows(group_rows) => group_rows.span,
        }
    }
}

dump_delegating!(WithClauseEntry { Query, GroupRows });

node! {
    /// `name AS (query)` in a `WITH` clause, with an optional recursion depth modifier.
    AliasedQuery {
        !name: Identifier, !query: Box<Query>, ?modifiers: Box<AliasedQueryModifiers>,
    },
    /// `name AS GROUP ROWS` in a `WITH` clause.
    AliasedGroupRows { !name: Identifier },
    /// The modifiers after a recursive `WITH` entry.
    AliasedQueryModifiers { !recursion_depth: RecursionDepthModifier },
    /// `WITH DEPTH [AS alias] [BETWEEN lower AND upper | MAX upper]` of a recursive query.
    RecursionDepthModifier {
        ?alias: Alias, !lower_bound: IntOrUnbounded, !upper_bound: IntOrUnbounded,
    },
    /// A recursion depth bound; `value` is `None` when the bound is unbounded or unwritten.
    IntOrUnbounded { ?value: Expr },
}

node!(
    /// The body of a [`Query`].
    enum QueryBody {
        Primary(QueryPrimary),
        Table(TableClause),
        SetOperation(SetOperation),
        From(FromQuery),
        Gql(Box<GqlQuery>),
        GqlGraphPattern(Box<GqlGraphPatternQuery>),
        GqlLinearOps(Box<GqlLinearOpsQuery>),
    }
);

node!(
    /// A query that starts with `FROM`, usually followed by pipe operators.
    FromQuery { !from_clause: FromClause }
);

/// An operand of a set operation, or a whole query body.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QueryPrimary {
    /// A `SELECT` block.
    Select(Box<Select>),
    /// `TABLE name`.
    Table(TableClause),
    /// `(query)`.
    Parenthesized(ParenthesizedQuery),
    /// `(query) AS alias`.
    Aliased(Box<AliasedQueryExpression>),
}

dump_delegating!(QueryPrimary { Select, Parenthesized, Aliased } else |d| {
    QueryPrimary::Table(t) => d.wrap("Query", t.span, t),
});

/// `(query)` as a query operand.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct ParenthesizedQuery {
    pub query: Box<Query>,
    pub span: Span,
}

impl Dump for ParenthesizedQuery {
    fn dump(&self, d: &mut Dumper) {
        self.query.dump(d);
    }
}

node!(
    /// `(query) AS alias` as a query operand.
    AliasedQueryExpression { !query: Box<Query>, !alias: Alias }
);

/// Two or more queries combined with `UNION`, `INTERSECT` or `EXCEPT`; `metadata` holds the
/// operator between each pair of adjacent `inputs`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct SetOperation {
    pub metadata: Vec<SetOperationMetadata>,
    pub inputs: Vec<QueryPrimary>,
    pub span: Span,
}

impl Dump for SetOperation {
    fn dump(&self, d: &mut Dumper) {
        let label = self.metadata.first().map(|first| {
            format!(
                "SetOperation({} {})",
                first.op.label(),
                first.all_or_distinct.label()
            )
        });
        d.line(label.as_deref().unwrap_or("SetOperation"), self.span);
        d.child(|d| {
            dump_set_operation_metadata_list(d, &self.metadata, self.span);
            d.each(&self.inputs);
        });
    }
}

pub(super) fn dump_set_operation_metadata_list(
    d: &mut Dumper,
    metadata: &[SetOperationMetadata],
    fallback_span: Span,
) {
    let span = metadata
        .first()
        .zip(metadata.last())
        .map_or(fallback_span, |(first, last)| first.span.to(last.span));
    d.list_node("SetOperationMetadataList", span, metadata);
}

/// One set operator, such as `UNION ALL` or `FULL UNION ALL BY NAME`, with its modifiers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[allow(missing_docs, reason = "named after GoogleSQL's parse tree")]
pub struct SetOperationMetadata {
    pub op: SetOpType,
    pub op_span: Span,
    pub all_or_distinct: AllOrDistinct,
    pub quantifier_span: Span,
    pub hint: Option<Hint>,
    pub column_match: Option<ColumnMatch>,
    pub column_propagation: Option<ColumnPropagation>,
    pub column_list: Option<ColumnMatchList>,
    pub span: Span,
}

impl Dump for SetOperationMetadata {
    fn dump(&self, d: &mut Dumper) {
        d.line("SetOperationMetadata", self.span);
        d.child(|d| {
            d.line("SetOperationType", self.op_span);
            d.line("SetOperationAllOrDistinct", self.quantifier_span);
            d.opt(self.hint.as_ref());
            d.opt(self.column_match.as_ref());
            d.opt(self.column_propagation.as_ref());
            d.opt(self.column_list.as_ref());
        });
    }
}

node!(
    /// How a set operation matches columns between its inputs.
    ColumnMatch as "SetOperationColumnMatchMode" { -mode: ColumnMatchMode }
);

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

node!(
    /// Which columns a name-matching set operation keeps.
    ColumnPropagation as "SetOperationColumnPropagationMode" { -mode: ColumnPropagationMode }
);

/// The column propagation of a [`ColumnPropagation`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnPropagationMode {
    /// `FULL`
    Full,
    /// `LEFT`
    Left,
    /// `INNER`
    Inner,
    /// `STRICT`
    Strict,
}

node!(
    /// The columns of `CORRESPONDING BY (...)` or `BY NAME ON (...)`.
    ColumnMatchList as "ExpressionList" { ..columns: IdentifierOrUnpack }
);

labelled_enum! {
    /// A set operator.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum SetOpType {
        /// `UNION`
        Union => "UNION",
        /// `INTERSECT`
        Intersect => "INTERSECT",
        /// `EXCEPT`
        Except => "EXCEPT",
    }
    fn label(self) -> &'static str;
}

labelled_enum! {
    /// Whether a set operator keeps duplicate rows.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum AllOrDistinct {
        /// `ALL`
        All => "ALL",
        /// `DISTINCT`
        Distinct => "DISTINCT",
    }
    fn label(self) -> &'static str;
}

node! {
    /// `LIMIT count [OFFSET skip]`.
    LimitOffset { !limit: Limit, ?offset: Expr },
    /// The count of a `LIMIT`, or `ALL`.
    Limit { ?expr: Expr, ?all: LimitAll },
    /// `LIMIT ALL`.
    #[derive(Copy)] LimitAll { },
    /// `ORDER BY item, ...`.
    OrderBy { ?hint: Hint, ..items: OrderingExpression },
}

node!(
    /// One `ORDER BY` item, `expression [COLLATE ...] [ASC | DESC] [NULLS {FIRST | LAST}]`.
    OrderingExpression
    label: |n| format!("OrderingExpression({})", n.direction.label()), {
        !expr: Expr, ?collate: Collate, -direction: OrderingDirection, ?null_order: NullOrder,
        ?options: OptionsList,
    }
);

labelled_enum! {
    /// The sort direction of an ordering item.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

node!(
    /// `NULLS FIRST` or `NULLS LAST`.
    NullOrder label: |n| if n.nulls_first {
        "NullOrder(NULLS FIRST)"
    } else {
        "NullOrder(NULLS LAST)"
    }, {
        -nulls_first: bool,
    }
);
