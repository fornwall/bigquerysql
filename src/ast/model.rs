use super::node::node;
use super::{
    AliasedQuery, CreateScope, OptionsList, PathExpression, Query, SelectList, TableElementList,
    WithConnectionClause,
};

node! {
    /// `CREATE MODEL name ... [AS query]`; `is_remote` marks a `REMOTE` model, and `queries`
    /// holds the `AS (alias AS (query), ...)` form.
    CreateModelStatement {
        name: PathExpression, input_output: Option<InputOutputClause>,
        transform: Option<TransformClause>, with_connection: Option<WithConnectionClause>,
        options: Option<OptionsList>, query: Option<Query>, queries: Option<AliasedQueryList>,
        +scope: CreateScope, +is_or_replace: bool, +is_if_not_exists: bool, -is_remote: bool,
    },
    /// `INPUT (column type, ...) OUTPUT (column type, ...)` of a model.
    InputOutputClause { input: TableElementList, output: TableElementList },
    /// `TRANSFORM (select_list)` of a model.
    TransformClause { select_list: SelectList },
    /// The `(alias AS (query), ...)` training queries of a model.
    list AliasedQueryList { AliasedQuery },
}
