use super::dump::{Dump, Dumper, node};
use super::{
    Alias, ConnectionClause, Expr, Hint, Identifier, PathExpression, PivotOrUnpivot,
    PostfixTableOperator, WhereClause,
};

node! {
    Tvf as "TVF" {
        !name: PathExpression, ..args: TvfArgument, ?hint: Box<Hint>, ?alias: Alias,
        ?pivot: Box<PivotOrUnpivot>, ..postfix: PostfixTableOperator, -is_lateral: bool,
    },
    TvfArgument as "TVFArgument" { !value: TvfArgumentValue },
}

node!(
    enum TvfArgumentValue {
        Expr(Expr),
        Table(TableClause),
        Model(ModelClause),
        Connection(ConnectionClause),
        Graph(GraphClause),
        Descriptor(Descriptor),
    }
);

node!(TableClause { !source: TableClauseSource, ?where_clause: Box<WhereClause> });

node!(
    enum TableClauseSource {
        Path(PathExpression),
        Tvf(Box<Tvf>),
    }
);

node! {
    ModelClause { !path: PathExpression },
    GraphClause { !path: PathExpression },
    Descriptor { !columns: DescriptorColumnList },
    DescriptorColumnList { ..columns: DescriptorColumn },
    DescriptorColumn { !name: Identifier },
}
