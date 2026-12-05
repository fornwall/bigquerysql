use super::dump::{Dump, Dumper, dump_delegating, node};
use super::{
    Alias, Collate, Expr, FromClause, GqlGraphPatternQuery, GqlLinearOpsQuery, GqlQuery, Hint,
    Identifier, IdentifierOrUnpack, OptionsList, PipeOperator, Select, TableClause,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node!(QueryStatement { !query: Query });

node!(Query label: |n| if n.is_pivot_input { "Query (pivot input)" } else { "Query" }, {
    ?with_clause: Box<WithClause>, !body: QueryBody, ?order_by: Box<OrderBy>, ?limit_offset: Box<LimitOffset>,
    ..pipe_operators: PipeOperator, -is_pivot_input: bool,
});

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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WithClauseEntry {
    Query(AliasedQuery),
    GroupRows(AliasedGroupRows),
}

impl WithClauseEntry {
    pub fn span(&self) -> Span {
        match self {
            WithClauseEntry::Query(query) => query.span,
            WithClauseEntry::GroupRows(group_rows) => group_rows.span,
        }
    }
}

dump_delegating!(WithClauseEntry { Query, GroupRows });

node! {
    AliasedQuery { !name: Identifier, !query: Box<Query>, ?modifiers: Box<AliasedQueryModifiers> },
    AliasedGroupRows { !name: Identifier },
    AliasedQueryModifiers { !recursion_depth: RecursionDepthModifier },
    RecursionDepthModifier {
        ?alias: Alias, !lower_bound: IntOrUnbounded, !upper_bound: IntOrUnbounded,
    },
    IntOrUnbounded { ?value: Expr },
}

node!(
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

node!(FromQuery { !from_clause: FromClause });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum QueryPrimary {
    Select(Box<Select>),
    Table(TableClause),
    Parenthesized(ParenthesizedQuery),
    Aliased(Box<AliasedQueryExpression>),
}

dump_delegating!(QueryPrimary { Select, Parenthesized, Aliased } else |d| {
    QueryPrimary::Table(t) => d.wrap("Query", t.span, t),
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ParenthesizedQuery {
    pub query: Box<Query>,
    pub span: Span,
}

impl Dump for ParenthesizedQuery {
    fn dump(&self, d: &mut Dumper) {
        self.query.dump(d);
    }
}

node!(AliasedQueryExpression { !query: Box<Query>, !alias: Alias });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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

node!(ColumnMatch as "SetOperationColumnMatchMode" { -mode: ColumnMatchMode });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnMatchMode {
    Corresponding,
    CorrespondingBy,
    ByName,
    ByNameOn,
}

node!(ColumnPropagation as "SetOperationColumnPropagationMode" { -mode: ColumnPropagationMode });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColumnPropagationMode {
    Full,
    Left,
    Inner,
    Strict,
}

node!(ColumnMatchList as "ExpressionList" { ..columns: IdentifierOrUnpack });

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum SetOpType {
        Union => "UNION",
        Intersect => "INTERSECT",
        Except => "EXCEPT",
    }
    fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum AllOrDistinct {
        All => "ALL",
        Distinct => "DISTINCT",
    }
    fn label(self) -> &'static str;
}

node! {
    LimitOffset { !limit: Limit, ?offset: Expr },
    Limit { ?expr: Expr, ?all: LimitAll },
    #[derive(Copy)] LimitAll { },
    OrderBy { ?hint: Hint, ..items: OrderingExpression },
}

node!(OrderingExpression label: |n| format!("OrderingExpression({})", n.direction.label()), {
    !expr: Expr, ?collate: Collate, -direction: OrderingDirection, ?null_order: NullOrder,
    ?options: OptionsList,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum OrderingDirection {
        Unspecified => "ASC",
        Asc => "ASC EXPLICITLY",
        Desc => "DESC",
    }
    pub(super) fn label(self) -> &'static str;
}

node!(NullOrder label: |n| if n.nulls_first {
    "NullOrder(NULLS FIRST)"
} else {
    "NullOrder(NULLS LAST)"
}, {
    -nulls_first: bool,
});
