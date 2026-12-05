use super::dump::{Dump, Dumper, node};
use super::{
    Alias, CreateScope, Expr, Identifier, OptionsList, PathExpression, Query, Script, SqlSecurity,
    Type, WithConnectionClause,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;
use std::fmt::Write;

node!(CreateFunctionStatement label: |n| {
    let mut label = super::create::create_statement_label(
        "CreateFunctionStatement",
        n.scope,
        n.is_or_replace,
        n.is_if_not_exists,
    );
    if n.is_aggregate {
        label.push_str("(is_aggregate=true)");
    }
    if let Some(security) = n.sql_security.label() {
        let _ = write!(label, "({security})");
    }
    if let Some(determinism) = n.determinism.label() {
        let _ = write!(label, "({determinism})");
    }
    label
}, {
    !declaration: FunctionDeclaration, ?returns: Type, ?language: Identifier,
    ?connection: WithConnectionClause, ?body: FunctionBody, ?options: OptionsList,
    -scope: CreateScope, -is_or_replace: bool, -is_aggregate: bool, -is_if_not_exists: bool,
    -is_remote: bool, -sql_security: SqlSecurity, -determinism: DeterminismLevel,
});

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum DeterminismLevel {
        Unspecified => None,
        Deterministic => Some("DETERMINISTIC"),
        NotDeterministic => Some("NOT DETERMINISTIC"),
        Immutable => Some("IMMUTABLE"),
        Stable => Some("STABLE"),
        Volatile => Some("VOLATILE"),
    }
    fn label(self) -> Option<&'static str>;
}

node!(SqlFunctionBody { !expression: Expr });

node!(create CreateTableFunctionStatement {
    !declaration: FunctionDeclaration, ?returns: TvfSchema, ?options: OptionsList,
    ?language: Identifier, ?with_connection: WithConnectionClause, ?body: FunctionBody,
    -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
    -sql_security: SqlSecurity,
});

node!(CreateProcedureStatement label: |n| {
    let mut label = super::create::create_statement_label(
        "CreateProcedureStatement",
        n.scope,
        n.is_or_replace,
        n.is_if_not_exists,
    );
    if let Some(security) = n.external_security.external_label() {
        let _ = write!(label, "({security})");
    }
    label
}, {
    !name: PathExpression, !parameters: FunctionParameters, ?options: OptionsList, ?body: Script,
    ?connection: WithConnectionClause, ?language: Identifier, ?code: Expr, -scope: CreateScope,
    -is_or_replace: bool, -is_if_not_exists: bool, -external_security: SqlSecurity,
});

node!(
    enum FunctionBody {
        Query(Box<Query>),
        Sql(SqlFunctionBody),
        Code(Expr),
    }
);

node! {
    FunctionDeclaration { !name: PathExpression, !parameters: FunctionParameters },
    FunctionParameters { ..parameters: FunctionParameter },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FunctionParameter {
    pub name: Option<Identifier>,
    pub ty: FunctionParameterType,
    pub alias: Option<Alias>,
    pub default_value: Option<Expr>,
    pub is_not_aggregate: bool,
    pub mode: ProcedureParameterMode,
    pub span: Span,
}

impl Dump for FunctionParameter {
    fn dump(&self, d: &mut Dumper) {
        let mut modifiers: Vec<&str> = Vec::new();
        if self.is_not_aggregate {
            modifiers.push("is_not_aggregate=true");
        }
        let mode = self.mode.label().map(|word| format!("mode={word}"));
        if let Some(mode) = &mode {
            modifiers.push(mode);
        }
        let default = self
            .default_value
            .as_ref()
            .map(|expr| format!("default_value=({})", d.single_node_label(expr as &dyn Dump)));
        if let Some(default) = &default {
            modifiers.push(default);
        }
        d.line(
            &super::create::labelled("FunctionParameter", &modifiers),
            self.span,
        );
        d.child(|d| {
            d.opt(self.name.as_ref());
            self.ty.dump(d);
            d.opt(self.alias.as_ref());
            d.opt(self.default_value.as_ref());
        });
    }
}

labelled_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
    pub enum ProcedureParameterMode {
        #[default]
        NotSet => None,
        In => Some("IN"),
        Out => Some("OUT"),
        InOut => Some("INOUT"),
    }
    fn label(self) -> Option<&'static str>;
}

node!(
    enum FunctionParameterType {
        Simple(Type),
        Table(TvfSchema),
        Templated(TemplatedParameterType),
    }
);

node!(#[derive(Copy)] TemplatedParameterType { -kind: TemplatedTypeKind });

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TemplatedTypeKind {
    AnyType,
    AnyProto,
    AnyEnum,
    AnyStruct,
    AnyArray,
    AnyTable,
    AnyString,
}

node! {
    TvfSchema as "TVFSchema" { ..columns: TvfSchemaColumn },
    TvfSchemaColumn as "TVFSchemaColumn" { ?name: Identifier, !ty: Type },
}
