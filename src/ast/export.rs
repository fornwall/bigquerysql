use super::dump::{Dump, Dumper, node};
use super::{OptionsList, PathExpression, Query, WithConnectionClause};

node! {
    ExportDataStatement {
        ?with_connection: WithConnectionClause, ?options: OptionsList, ?query: Query,
    },
    ExportModelStatement {
        !name: PathExpression, ?with_connection: WithConnectionClause, ?options: OptionsList,
    },
    ExportMetadataStatement as "ExportMetadataStatement TABLE" {
        !name: PathExpression, ?with_connection: WithConnectionClause, ?options: OptionsList,
    },
}
