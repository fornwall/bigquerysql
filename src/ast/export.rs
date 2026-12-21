use super::node::node;
use super::{OptionsList, PathExpression, Query, WithConnectionClause};

node! {
    /// `EXPORT DATA [WITH CONNECTION ...] [OPTIONS (...)] AS query`.
    ExportDataStatement {
        with_connection: Option<WithConnectionClause>, options: Option<OptionsList>,
        query: Option<Query>,
    },
    /// `EXPORT MODEL name [WITH CONNECTION ...] [OPTIONS (...)]`.
    ExportModelStatement {
        name: PathExpression, with_connection: Option<WithConnectionClause>,
        options: Option<OptionsList>,
    },
    /// `EXPORT TABLE METADATA FROM name [WITH CONNECTION ...] [OPTIONS (...)]`.
    ExportMetadataStatement {
        name: PathExpression, with_connection: Option<WithConnectionClause>,
        options: Option<OptionsList>,
    } as "ExportMetadataStatement TABLE",
}
