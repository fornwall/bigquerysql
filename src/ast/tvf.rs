#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{
    Alias, ConnectionClause, Expr, Hint, Identifier, PathExpression, PivotOrUnpivot,
    PostfixTableOperator, WhereClause,
};

node! {
    /// A table-valued function call in `FROM`, `[LATERAL] name(argument, ...) [AS alias]`, with
    /// any hint, `PIVOT`/`UNPIVOT` and postfix operators that follow it.
    Tvf as "TVF" {
        !name: PathExpression, ..args: TvfArgument, ?hint: Box<Hint>, ?alias: Alias,
        ?pivot: Box<PivotOrUnpivot>, ..postfix: PostfixTableOperator, -is_lateral: bool,
    },
    /// One argument of a table-valued function call.
    TvfArgument as "TVFArgument" { !value: TvfArgumentValue },
}

node!(
    /// The value of a [`TvfArgument`].
    enum TvfArgumentValue {
        Expr(Expr),
        Table(TableClause),
        Model(ModelClause),
        Connection(ConnectionClause),
        Graph(GraphClause),
        Descriptor(Descriptor),
    }
);

node!(
    /// `TABLE source [WHERE condition]` as a table-valued function argument.
    TableClause { !source: TableClauseSource, ?where_clause: Box<WhereClause> }
);

node!(
    /// The table a [`TableClause`] reads: a named table or a nested function call.
    enum TableClauseSource {
        Path(PathExpression),
        Tvf(Box<Tvf>),
    }
);

node! {
    /// `MODEL path` as a function argument.
    ModelClause { !path: PathExpression },
    /// `GRAPH path` as a function argument.
    GraphClause { !path: PathExpression },
    /// `DESCRIPTOR(column, ...)` as a function argument.
    Descriptor { !columns: DescriptorColumnList },
    /// The columns of a `DESCRIPTOR`.
    DescriptorColumnList { ..columns: DescriptorColumn },
    /// One column name in a `DESCRIPTOR`.
    DescriptorColumn { !name: Identifier },
}
