use super::*;

node! {
    /// `CREATE SCHEMA name [DEFAULT COLLATE ...] [OPTIONS (...)]`.
    CreateSchemaStatement {
        name: PathExpression, collate: Option<Collate>, options: Option<OptionsList>,
        +head: CreateHead,
    },
    /// `CREATE EXTERNAL SCHEMA name [WITH CONNECTION ...] OPTIONS (...)`.
    CreateExternalSchemaStatement {
        name: PathExpression, with_connection: Option<WithConnectionClause>, options: OptionsList,
        +head: CreateHead,
    },
}
