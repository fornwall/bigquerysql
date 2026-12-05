use super::dump::{Dump, Dumper, affixed_labels, node};
use super::{
    Collate, ColumnList, Expr, Identifier, OptionsList, PathExpression, TypeParameterList,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;

node!(TableElementList { ..elements: TableElement });

impl TableElementList {
    pub(crate) fn has_constraints(&self) -> bool {
        self.elements
            .iter()
            .any(|e| matches!(e, TableElement::Constraint(_)))
    }
}

node!(
    enum TableElement {
        Column(Box<ColumnDefinition>),
        Constraint(Box<TableConstraint>),
    }
);

node!(
    enum TableConstraint {
        PrimaryKey(PrimaryKey),
        ForeignKey(ForeignKey),
        Check(CheckConstraint),
    }
);

impl TableConstraint {
    pub fn node_name(&self) -> &'static str {
        match self {
            TableConstraint::PrimaryKey(_) => "PrimaryKey",
            TableConstraint::ForeignKey(_) => "ForeignKey",
            TableConstraint::Check(_) => "CheckConstraint",
        }
    }
}

node!(ColumnDefinition { !name: Identifier, !schema: ColumnSchema });

node!(ColumnSchema label: |n| n.kind.label(), {
    !kind: {ColumnSchemaKind}, ?parameters: TypeParameterList, ?collate: Box<Collate>, ?info: Box<ColumnInfo>,
    ?attributes: ColumnAttributeList, ?options: OptionsList,
});

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ColumnSchemaKind {
    Simple(PathExpression),
    Array(Box<ColumnSchema>),
    Struct(Vec<StructColumnField>),
    Range(Box<ColumnSchema>),
    Map {
        key: Box<ColumnSchema>,
        value: Box<ColumnSchema>,
    },
    Inferred,
}

affixed_labels!(
    ColumnSchemaKind, fn label, "", "ColumnSchema",
    [Simple, Array, Struct, Range, Map],
    [Inferred => "InferredTypeColumnSchema"]
);

impl Dump for ColumnSchemaKind {
    fn dump(&self, d: &mut Dumper) {
        match self {
            ColumnSchemaKind::Inferred => {}
            ColumnSchemaKind::Simple(path) => path.dump(d),
            ColumnSchemaKind::Array(element) | ColumnSchemaKind::Range(element) => element.dump(d),
            ColumnSchemaKind::Struct(fields) => d.each(fields),
            ColumnSchemaKind::Map { key, value } => {
                key.dump(d);
                value.dump(d);
            }
        }
    }
}

node!(StructColumnField { ?name: Identifier, !schema: ColumnSchema });

node!(
    enum ColumnInfo {
        Generated(GeneratedColumnInfo),
        Default(Expr),
    }
);

node!(GeneratedColumnInfo label: |n| {
    let stored_mode = match n.stored_mode {
        StoredMode::NonStored => String::new(),
        mode => format!(", stored_mode={}", mode.label()),
    };
    format!(
        "GeneratedColumnInfo(generated_mode={}{stored_mode})",
        n.generated_mode.label()
    )
}, {
    !value: GeneratedColumnValue, -generated_mode: GeneratedMode, -stored_mode: StoredMode,
});

node!(
    enum GeneratedColumnValue {
        Expr(Expr),
        Identity(Box<IdentityColumnInfo>),
    }
);

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum GeneratedMode {
        Always => "ALWAYS",
        ByDefault => "BY_DEFAULT",
    }
    fn label(self) -> &'static str;
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum StoredMode {
        NonStored => "",
        Stored => "STORED",
        StoredVolatile => "STORED_VOLATILE",
    }
    fn label(self) -> &'static str;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct IdentityColumnInfo {
    pub start_with: Option<IdentityColumnBound>,
    pub increment_by: Option<IdentityColumnBound>,
    pub max_value: Option<IdentityColumnBound>,
    pub min_value: Option<IdentityColumnBound>,
    pub span: Span,
}

impl Dump for IdentityColumnInfo {
    fn dump(&self, d: &mut Dumper) {
        d.line("IdentityColumnInfo", self.span);
        d.child(|d| {
            for (label, bound) in [
                ("IdentityColumnStartWith", &self.start_with),
                ("IdentityColumnIncrementBy", &self.increment_by),
                ("IdentityColumnMaxValue", &self.max_value),
                ("IdentityColumnMinValue", &self.min_value),
            ] {
                if let Some(bound) = bound {
                    d.wrap(label, bound.span, &bound.value);
                }
            }
        });
    }
}

node!(IdentityColumnBound { !value: Expr });

node!(ColumnAttributeList { ..attributes: ColumnAttribute });

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ColumnAttribute {
    NotNull(Span),
    Hidden(Span),
    PrimaryKey {
        enforced: bool,
        span: Span,
    },
    ForeignKey {
        constraint_name: Option<Identifier>,
        reference: ForeignKeyReference,
        span: Span,
    },
}

impl Dump for ColumnAttribute {
    fn dump(&self, d: &mut Dumper) {
        match self {
            ColumnAttribute::NotNull(span) => d.line("NotNullColumnAttribute", *span),
            ColumnAttribute::Hidden(span) => d.line("HiddenColumnAttribute", *span),
            ColumnAttribute::PrimaryKey { enforced, span } => {
                d.line(
                    &format!(
                        "PrimaryKeyColumnAttribute({})",
                        enforcement_label(*enforced)
                    ),
                    *span,
                );
            }
            ColumnAttribute::ForeignKey {
                constraint_name,
                reference,
                span,
            } => {
                d.line("ForeignKeyColumnAttribute", *span);
                d.child(|d| {
                    d.opt(constraint_name.as_ref());
                    reference.dump(d);
                });
            }
        }
    }
}

fn enforcement_label(enforced: bool) -> &'static str {
    if enforced { "ENFORCED" } else { "NOT ENFORCED" }
}

node!(ForeignKeyReference label: |n| format!(
    "ForeignKeyReference(MATCH {} {})",
    n.match_mode.label(),
    enforcement_label(n.enforced),
), {
    !path: PathExpression, !columns: ColumnList, -match_mode: ForeignKeyMatch,
    !actions: ForeignKeyActions, -enforced: bool,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ForeignKeyMatch {
        Simple => "SIMPLE",
        Full => "FULL",
        NotDistinct => "NOT DISTINCT",
    }
    fn label(self) -> &'static str;
}

node!(#[derive(Copy)] ForeignKeyActions label: |n| format!(
    "ForeignKeyActions(ON UPDATE {} ON DELETE {})",
    n.update.label(),
    n.delete.label(),
), {
    -update: ForeignKeyAction, -delete: ForeignKeyAction,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ForeignKeyAction {
        NoAction => "NO ACTION",
        Restrict => "RESTRICT",
        Cascade => "CASCADE",
        SetNull => "SET NULL",
    }
    fn label(self) -> &'static str;
}

node!(PrimaryKey label: |n| format!("PrimaryKey({})", enforcement_label(n.enforced)), {
    ?elements: PrimaryKeyElementList, ?options: OptionsList, ?constraint_name: Identifier,
    -enforced: bool,
});

node!(PrimaryKeyElementList { ..elements: PrimaryKeyElement });

node!(PrimaryKeyElement as "PrimaryKeyElement(ASC)" { !name: Identifier });

node!(ForeignKey {
    !columns: ColumnList, !reference: ForeignKeyReference, ?options: OptionsList,
    ?constraint_name: Identifier,
});

node!(CheckConstraint label: |n| format!("CheckConstraint({})", enforcement_label(n.is_enforced)), {
    !expr: Expr, ?options: OptionsList, ?constraint_name: Identifier, -is_enforced: bool,
});
