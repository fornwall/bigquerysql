#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{OptionsList, PathExpression, Query, WithConnectionClause};

node! {
    /// `EXPORT DATA [WITH CONNECTION ...] [OPTIONS (...)] AS query`.
    ExportDataStatement {
        ?with_connection: WithConnectionClause, ?options: OptionsList, ?query: Query,
    },
    /// `EXPORT MODEL name [WITH CONNECTION ...] [OPTIONS (...)]`.
    ExportModelStatement {
        !name: PathExpression, ?with_connection: WithConnectionClause, ?options: OptionsList,
    },
    /// `EXPORT TABLE METADATA FROM name [WITH CONNECTION ...] [OPTIONS (...)]`.
    ExportMetadataStatement as "ExportMetadataStatement TABLE" {
        !name: PathExpression, ?with_connection: WithConnectionClause, ?options: OptionsList,
    },
}
