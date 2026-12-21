use super::node::node;
use super::{
    Alias, ConnectionClause, Expr, Hint, Identifier, PathExpression, PivotOrUnpivot,
    PostfixTableOperator, WhereClause,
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
    /// `TABLE source [WHERE condition]` as a table-valued function argument.
    TableClause { source: TableClauseSource, where_clause: Option<Box<WhereClause>> },
    /// The table a [`TableClause`] reads: a named table or a nested function call.
    enum TableClauseSource {
        Path(PathExpression),
        Tvf(Box<Tvf>),
    },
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
