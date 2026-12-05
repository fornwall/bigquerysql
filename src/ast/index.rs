#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{
    Alias, Expr, OptionsList, OrderingExpression, PartitionBy, PathExpression, UnnestExpression,
    WithConnectionClause, WithOffset,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node!(
    /// `CREATE [UNIQUE] [SEARCH | VECTOR | AI] INDEX name ON target (items) ...`.
    CreateIndexStatement label: |n| {
        let mut mods: Vec<&str> = Vec::new();
        if n.is_unique {
            mods.push("UNIQUE");
        }
        if let Some(index_type) = n.index_type.label() {
            mods.push(index_type);
        }
        if mods.is_empty() {
            "CreateIndexStatement".to_string()
        } else {
            format!("CreateIndexStatement({})", mods.join(","))
        }
    }, {
        !name: PathExpression, !target: PathExpression, ?table_alias: Alias,
        ?unnest: IndexUnnestExpressionList, !items: IndexItemList,
        ?storing: IndexStoringExpressionList, ?partition_by: PartitionBy,
        ?with_connection: WithConnectionClause, ?options: OptionsList, -is_unique: bool,
        -index_type: IndexType, -is_or_replace: bool, -is_if_not_exists: bool,
    }
);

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
    fn label(self) -> Option<&'static str>;
}

/// The parenthesized items an index covers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IndexItemList {
    pub items: IndexItems,
    pub span: Span,
}

impl Dump for IndexItemList {
    fn dump(&self, d: &mut Dumper) {
        d.line("IndexItemList", self.span);
        match &self.items {
            IndexItems::Ordering(items) => d.children(items),
            IndexItems::AllColumns(column_options) => d.child(|d| {
                d.line("OrderingExpression(ASC)", self.span);
                d.child(|d| {
                    d.line("IndexAllColumns(ALL COLUMNS)", self.span);
                    d.child(|d| d.opt(column_options.as_deref()));
                });
            }),
            IndexItems::AutoColumns => d.child(|d| {
                d.line("OrderingExpression(ASC)", self.span);
                d.child(|d| d.line("IndexAutoColumns(AUTO COLUMNS)", self.span));
            }),
        }
    }
}

/// The contents of an [`IndexItemList`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IndexItems {
    /// `(expression [ASC | DESC], ...)`.
    Ordering(Vec<OrderingExpression>),
    /// `(ALL COLUMNS [WITH COLUMN OPTIONS (...)])`, holding the column options if any.
    AllColumns(Option<Box<IndexItemList>>),
    /// `(AUTO COLUMNS)`.
    AutoColumns,
}

node! {
    /// `STORING (expression, ...)` of an index.
    IndexStoringExpressionList { ..exprs: Expr },
    /// The `UNNEST(...)` items an index on nested data reads, after its target table.
    IndexUnnestExpressionList { ..items: UnnestExpressionWithOptAliasAndOffset },
    /// `UNNEST(...) [AS alias] [WITH OFFSET [AS alias]]` in an index definition.
    UnnestExpressionWithOptAliasAndOffset {
        !unnest: UnnestExpression, ?alias: Alias, ?with_offset: WithOffset,
    },
}
