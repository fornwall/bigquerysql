use super::node::node;
use super::{Collate, CreateScope, OptionsList, PathExpression, WithConnectionClause};

node! {
    /// `CREATE SCHEMA name [DEFAULT COLLATE ...] [OPTIONS (...)]`.
    CreateSchemaStatement {
        name: PathExpression, collate: Option<Collate>, options: Option<OptionsList>,
        +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `CREATE EXTERNAL SCHEMA name [WITH CONNECTION ...] OPTIONS (...)`.
    CreateExternalSchemaStatement {
        name: PathExpression, with_connection: Option<WithConnectionClause>, options: OptionsList,
        +scope: CreateScope, +is_or_replace: bool, +is_if_not_exists: bool,
    },
    /// `CREATE DATABASE name [OPTIONS (...)]`.
    CreateDatabaseStatement { name: PathExpression, options: Option<OptionsList> },
    /// `CREATE SEQUENCE name [OPTIONS (...)]`.
    CreateSequenceStatement {
        name: PathExpression, options: Option<OptionsList>, +is_or_replace: bool,
        +is_if_not_exists: bool,
    },
    /// `DEFINE TABLE name (options)`.
    DefineTableStatement { name: PathExpression, options: OptionsList },
}
