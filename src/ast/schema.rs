#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{Collate, CreateScope, OptionsList, PathExpression, WithConnectionClause};

node!(
    /// `CREATE SCHEMA name [DEFAULT COLLATE ...] [OPTIONS (...)]`.
    create(Default) CreateSchemaStatement {
        !name: PathExpression, ?collate: Collate, ?options: OptionsList, -is_or_replace: bool,
        -is_if_not_exists: bool,
    }
);

node!(
    /// `CREATE EXTERNAL SCHEMA name [WITH CONNECTION ...] OPTIONS (...)`.
    create CreateExternalSchemaStatement {
        !name: PathExpression, ?with_connection: WithConnectionClause, !options: OptionsList,
        -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

node!(
    /// `CREATE DATABASE name [OPTIONS (...)]`.
    CreateDatabaseStatement { !name: PathExpression, ?options: OptionsList }
);

node!(
    /// `CREATE SEQUENCE name [OPTIONS (...)]`.
    create(Default) CreateSequenceStatement {
        !name: PathExpression, ?options: OptionsList, -is_or_replace: bool,
        -is_if_not_exists: bool,
    }
);

node!(
    /// `DEFINE TABLE name (options)`.
    DefineTableStatement { !name: PathExpression, !options: OptionsList }
);
