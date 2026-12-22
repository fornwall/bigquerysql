use super::node::node;
use super::{
    Alias, AtVersionClause, ConnectionClause, Expr, Hint, Identifier, OrderBy, PartitionBy,
    PathExpression, PivotOrUnpivot, PostfixTableOperator, Query,
};

node! {
    /// A table-valued function call in `FROM`, `[LATERAL] name(argument, ...) [AS alias]`, with
    /// any hint, `PIVOT`/`UNPIVOT` and postfix operators that follow it.
    Tvf {
        name: PathExpression, args: Vec<TvfArgument>, hint: Option<Box<Hint>>,
        alias: Option<Alias>, pivot: Option<Box<PivotOrUnpivot>>,
        postfix: Vec<PostfixTableOperator>, -is_lateral: bool,
    } as "TVF",
    /// One argument of a table-valued function call.
    TvfArgument { value: TvfArgumentValue } as "TVFArgument",
    /// The value of a [`TvfArgument`].
    enum TvfArgumentValue {
        Expr(Expr),
        Table(Box<TableClause>),
        Model(ModelClause),
        Connection(ConnectionClause),
        Graph(GraphClause),
        Descriptor(Descriptor),
    },
    /// `TABLE source` or `TABLE (source [PARTITION BY ...] [ORDER BY ...])` as a table-valued
    /// function argument.
    TableClause {
        source: TableClauseSource, partition_by: Option<Box<PartitionBy>>,
        order_by: Option<Box<OrderBy>>,
    },
    /// The table a [`TableClause`] reads. BigQuery supports only a named table without a version
    /// and a nested function call.
    enum TableClauseSource {
        Path(PathExpression),
        PathWithVersion(Box<PathExpressionWithVersion>),
        Tvf(Box<Tvf>),
        StringLiteral(Box<Expr>),
        Query(Box<Query>),
    },
    /// `path AT (name => value, ...)`.
    PathExpressionWithVersion { path: PathExpression, version: AtVersionClause },
    /// `MODEL path` as a function argument.
    ModelClause { path: PathExpression },
    /// `GRAPH path` as a function argument.
    GraphClause { path: PathExpression },
    /// `DESCRIPTOR(column, ...)` as a function argument.
    Descriptor { columns: DescriptorColumnList },
    /// The columns of a `DESCRIPTOR`.
    list DescriptorColumnList { DescriptorColumn },
    /// One column name in a `DESCRIPTOR`.
    DescriptorColumn { name: Identifier },
}
