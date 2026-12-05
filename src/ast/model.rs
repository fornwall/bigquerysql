#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{
    AliasedQuery, CreateScope, OptionsList, PathExpression, Query, SelectColumn, TableElementList,
    WithConnectionClause,
};
use crate::error::Span;

node!(
    /// `CREATE MODEL name ... [AS query]`; `is_remote` marks a `REMOTE` model, and `queries`
    /// holds the `AS (alias AS (query), ...)` form.
    create CreateModelStatement {
        !name: PathExpression, ?input_output: InputOutputClause, ?transform: TransformClause,
        ?with_connection: WithConnectionClause, ?options: OptionsList, ?query: Query,
        ?queries: AliasedQueryList, -scope: CreateScope, -is_or_replace: bool,
        -is_if_not_exists: bool, -is_remote: bool,
    }
);

node!(
    /// `INPUT (column type, ...) OUTPUT (column type, ...)` of a model.
    InputOutputClause { !input: TableElementList, !output: TableElementList }
);

/// `TRANSFORM (select_list)` of a model.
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

node!(
    /// The `(alias AS (query), ...)` training queries of a model.
    AliasedQueryList { ..queries: AliasedQuery }
);
