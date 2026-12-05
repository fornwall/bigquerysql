#![allow(
    missing_docs,
    reason = "fields and variants are named after GoogleSQL's parse tree"
)]

use super::dump::{Dump, Dumper, node};
use super::{
    Alias, CreateScope, Expr, Identifier, OptionsList, PathExpression, Query, Script, SqlSecurity,
    Type, WithConnectionClause,
};
use crate::error::Span;
use crate::labelled_enum::labelled_enum;
use std::fmt::Write;

node!(
    /// `CREATE [TEMP] [AGGREGATE] FUNCTION name(parameters) [RETURNS type] ...`, with a SQL,
    /// code or `REMOTE` body.
    CreateFunctionStatement label: |n| {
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
        -scope: CreateScope, -is_or_replace: bool, -is_aggregate: bool,
        -is_if_not_exists: bool, -is_remote: bool, -sql_security: SqlSecurity,
        -determinism: DeterminismLevel,
    }
);

labelled_enum! {
    /// The determinism a function declares.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum DeterminismLevel {
        /// No determinism clause.
        Unspecified => None,
        /// `DETERMINISTIC`
        Deterministic => Some("DETERMINISTIC"),
        /// `NOT DETERMINISTIC`
        NotDeterministic => Some("NOT DETERMINISTIC"),
        /// `IMMUTABLE`
        Immutable => Some("IMMUTABLE"),
        /// `STABLE`
        Stable => Some("STABLE"),
        /// `VOLATILE`
        Volatile => Some("VOLATILE"),
    }
    fn label(self) -> Option<&'static str>;
}

node!(
    /// The `AS (expression)` body of a SQL function.
    SqlFunctionBody { !expression: Expr }
);

node!(
    /// `CREATE [TEMP] TABLE FUNCTION name(parameters) [RETURNS TABLE<...>] AS query`.
    create CreateTableFunctionStatement {
        !declaration: FunctionDeclaration, ?returns: TvfSchema, ?options: OptionsList,
        ?language: Identifier, ?with_connection: WithConnectionClause, ?body: FunctionBody,
        -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
        -sql_security: SqlSecurity,
    }
);

node!(
    /// `CREATE PROCEDURE name(parameters) [OPTIONS (...)]` with a `BEGIN ... END` body, or with
    /// `WITH CONNECTION ... LANGUAGE ... AS code` for a non-SQL procedure.
    CreateProcedureStatement label: |n| {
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
        !name: PathExpression, !parameters: FunctionParameters, ?options: OptionsList,
        ?body: Script, ?connection: WithConnectionClause, ?language: Identifier, ?code: Expr,
        -scope: CreateScope, -is_or_replace: bool, -is_if_not_exists: bool,
        -external_security: SqlSecurity,
    }
);

node!(
    /// The body of a function: a query for a table function, a SQL expression, or a code
    /// string for a function in another language.
    enum FunctionBody {
        Query(Box<Query>),
        Sql(SqlFunctionBody),
        Code(Expr),
    }
);

node! {
    /// A function's name and parameter list.
    FunctionDeclaration { !name: PathExpression, !parameters: FunctionParameters },
    /// The parenthesized parameters of a function or procedure.
    FunctionParameters { ..parameters: FunctionParameter },
}

/// One function or procedure parameter,
/// `[IN | OUT | INOUT] [name] type [AS alias] [DEFAULT value] [NOT AGGREGATE]`; `name` is
/// `None` when only a type is written.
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
    /// The mode of a procedure parameter.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
    pub enum ProcedureParameterMode {
        /// No mode keyword.
        #[default]
        NotSet => None,
        /// `IN`
        In => Some("IN"),
        /// `OUT`
        Out => Some("OUT"),
        /// `INOUT`
        InOut => Some("INOUT"),
    }
    fn label(self) -> Option<&'static str>;
}

node!(
    /// The type of a [`FunctionParameter`]: a type, `TABLE<...>`, or a templated `ANY ...`.
    enum FunctionParameterType {
        Simple(Type),
        Table(TvfSchema),
        Templated(TemplatedParameterType),
    }
);

node!(
    /// A templated parameter type such as `ANY TYPE` or `ANY TABLE`.
    #[derive(Copy)] TemplatedParameterType { -kind: TemplatedTypeKind }
);

/// Which values a [`TemplatedParameterType`] accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TemplatedTypeKind {
    /// `ANY TYPE`
    AnyType,
    /// `ANY PROTO`
    AnyProto,
    /// `ANY ENUM`
    AnyEnum,
    /// `ANY STRUCT`
    AnyStruct,
    /// `ANY ARRAY`
    AnyArray,
    /// `ANY TABLE`
    AnyTable,
    /// `ANY STRING`
    AnyString,
}

node! {
    /// `TABLE<[name] type, ...>`, a table-valued parameter or result schema.
    TvfSchema as "TVFSchema" { ..columns: TvfSchemaColumn },
    /// One `[name] type` column of a `TABLE<...>` schema.
    TvfSchemaColumn as "TVFSchemaColumn" { ?name: Identifier, !ty: Type },
}
