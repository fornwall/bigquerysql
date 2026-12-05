use super::dump::{Dump, Dumper, node};
use super::{Collate, CreateScope, OptionsList, PathExpression, WithConnectionClause};

node!(create(Default) CreateSchemaStatement {
    !name: PathExpression, ?collate: Collate, ?options: OptionsList, -is_or_replace: bool,
    -is_if_not_exists: bool,
});

node!(create CreateExternalSchemaStatement {
    !name: PathExpression, ?with_connection: WithConnectionClause, !options: OptionsList,
    -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
});

node!(CreateDatabaseStatement { !name: PathExpression, ?options: OptionsList });

node!(create(Default) CreateSequenceStatement {
    !name: PathExpression, ?options: OptionsList, -is_or_replace: bool, -is_if_not_exists: bool,
});

node!(DefineTableStatement { !name: PathExpression, !options: OptionsList });
