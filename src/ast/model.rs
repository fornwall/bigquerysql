use super::dump::{Dump, Dumper, node};
use super::{
    AliasedQuery, CreateScope, OptionsList, PathExpression, Query, SelectColumn, TableElementList,
    WithConnectionClause,
};
use crate::error::Span;

node!(create CreateModelStatement {
    !name: PathExpression, ?input_output: InputOutputClause, ?transform: TransformClause,
    ?with_connection: WithConnectionClause, ?options: OptionsList, ?query: Query,
    ?queries: AliasedQueryList, -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
    -is_remote: bool,
});

node!(InputOutputClause { !input: TableElementList, !output: TableElementList });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TransformClause {
    pub select_list: Vec<SelectColumn>,
    pub select_list_span: Span,
    pub span: Span,
}

impl Dump for TransformClause {
    fn dump(&self, d: &mut Dumper) {
        d.line("TransformClause", self.span);
        d.child(|d| d.list_node("SelectList", self.select_list_span, &self.select_list));
    }
}

node!(AliasedQueryList { ..queries: AliasedQuery });
