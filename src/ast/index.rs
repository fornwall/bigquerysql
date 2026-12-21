use super::node::node;
use super::{
    Alias, Expr, OptionsList, OrderingExpression, PartitionBy, PathExpression, UnnestExpression,
    WithConnectionClause, WithOffset,
};
use crate::labelled_enum::labelled_enum;

node! {
    /// `CREATE [UNIQUE] [SEARCH | VECTOR | AI] INDEX name ON target (items) ...`.
    CreateIndexStatement {
        name: PathExpression, target: PathExpression, table_alias: Option<Alias>,
        unnest: Option<IndexUnnestExpressionList>, items: IndexItemList,
        storing: Option<IndexStoringExpressionList>, partition_by: Option<PartitionBy>,
        with_connection: Option<WithConnectionClause>, options: Option<OptionsList>,
        -is_unique: bool, -index_type: IndexType, -is_or_replace: bool, -is_if_not_exists: bool,
    } as match (*is_unique, index_type.label()) {
        (false, None) => "CreateIndexStatement".to_string(),
        (false, Some(kind)) => format!("CreateIndexStatement({kind})"),
        (true, None) => "CreateIndexStatement(UNIQUE)".to_string(),
        (true, Some(kind)) => format!("CreateIndexStatement(UNIQUE,{kind})"),
    },
}

labelled_enum! {
    /// The kind of index a [`CreateIndexStatement`] creates.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum IndexType {
        /// `INDEX`
        Default => None,
        /// `SEARCH INDEX`
        Search => Some("SEARCH"),
        /// `VECTOR INDEX`
        Vector => Some("VECTOR"),
        /// `AI INDEX`
        Ai => Some("AI"),
    }
    pub(super) fn label(self) -> Option<&'static str>;
}

node! {
    /// The parenthesized items an index covers.
    list IndexItemList { IndexItem },
    /// One item of an [`IndexItemList`], or `ALL COLUMNS` or `AUTO COLUMNS` as the only one.
    enum IndexItem {
        /// `expression [ASC | DESC]`.
        Ordering(Box<OrderingExpression>),
        /// `ALL COLUMNS [WITH COLUMN OPTIONS (...)]`.
        AllColumns { columns: IndexAllColumns } as "OrderingExpression(ASC)",
        /// `AUTO COLUMNS`.
        AutoColumns { columns: IndexAutoColumns } as "OrderingExpression(ASC)",
    },
    /// `ALL COLUMNS [WITH COLUMN OPTIONS (...)]` of an index.
    IndexAllColumns {
        column_options: Option<Box<IndexItemList>>,
    } as "IndexAllColumns(ALL COLUMNS)",
    /// `AUTO COLUMNS` of an index.
    IndexAutoColumns {} as "IndexAutoColumns(AUTO COLUMNS)",
    /// `STORING (expression, ...)` of an index.
    list IndexStoringExpressionList { Expr },
    /// The `UNNEST(...)` items an index on nested data reads, after its target table.
    list IndexUnnestExpressionList { UnnestExpressionWithOptAliasAndOffset },
    /// `UNNEST(...) [AS alias] [WITH OFFSET [AS alias]]` in an index definition.
    UnnestExpressionWithOptAliasAndOffset {
        unnest: UnnestExpression, alias: Option<Alias>, with_offset: Option<WithOffset>,
    },
}
