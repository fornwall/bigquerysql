use super::dump::{Dump, Dumper, node};
use super::{
    Alias, Expr, OptionsList, OrderingExpression, PartitionBy, PathExpression, UnnestExpression,
    WithConnectionClause, WithOffset,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node!(CreateIndexStatement label: |n| {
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
    ?unnest: IndexUnnestExpressionList, !items: IndexItemList, ?storing: IndexStoringExpressionList,
    ?partition_by: PartitionBy, ?with_connection: WithConnectionClause, ?options: OptionsList,
    -is_unique: bool, -index_type: IndexType, -is_or_replace: bool, -is_if_not_exists: bool,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum IndexType {
        Default => None,
        Search => Some("SEARCH"),
        Vector => Some("VECTOR"),
        Ai => Some("AI"),
    }
    fn label(self) -> Option<&'static str>;
}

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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IndexItems {
    Ordering(Vec<OrderingExpression>),
    AllColumns(Option<Box<IndexItemList>>),
    AutoColumns,
}

node! {
    IndexStoringExpressionList { ..exprs: Expr },
    IndexUnnestExpressionList { ..items: UnnestExpressionWithOptAliasAndOffset },
    UnnestExpressionWithOptAliasAndOffset {
        !unnest: UnnestExpression, ?alias: Alias, ?with_offset: WithOffset,
    },
}
