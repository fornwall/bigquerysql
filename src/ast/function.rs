use super::node::{node, with_modifiers};
use super::visit::Visitable as _;
use super::{
    Alias, CreateScope, Expr, Identifier, OptionsList, PathExpression, Query, Script, SqlSecurity,
    Type, WithConnectionClause,
};
use crate::labelled_enum::labelled_enum;

node! {
    /// `CREATE [TEMP] [AGGREGATE] FUNCTION name(parameters) [RETURNS type] ...`, with a SQL,
    /// code or `REMOTE` body.
    CreateFunctionStatement {
        declaration: FunctionDeclaration, returns: Option<Type>, language: Option<Identifier>,
        connection: Option<WithConnectionClause>, body: Option<FunctionBody>,
        options: Option<OptionsList>, -scope: CreateScope, -is_or_replace: bool,
        -is_aggregate: bool, -is_if_not_exists: bool, -is_remote: bool,
        -sql_security: SqlSecurity, -determinism: DeterminismLevel,
    } as {
        let label = with_modifiers(
            "CreateFunctionStatement",
            &[
                scope.label(),
                is_or_replace.then_some("is_or_replace"),
                is_if_not_exists.then_some("is_if_not_exists"),
            ],
        );
        let label = with_modifiers(label, &[is_aggregate.then_some("is_aggregate=true")]);
        with_modifiers(with_modifiers(label, &[sql_security.label()]), &[determinism.label()])
    },
}

labelled_enum! {
    /// The determinism a function declares.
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
    pub fn label(self) -> Option<&'static str>;
}

node! {
    /// The `AS (expression)` body of a SQL function.
    SqlFunctionBody { expression: Expr },
    /// `CREATE [TEMP] TABLE FUNCTION name(parameters) [RETURNS TABLE<...>] AS query`.
    CreateTableFunctionStatement {
        declaration: FunctionDeclaration, returns: Option<TvfSchema>,
        options: Option<OptionsList>, language: Option<Identifier>,
        with_connection: Option<WithConnectionClause>, body: Option<FunctionBody>,
        +scope: CreateScope, +is_or_replace: bool, +is_if_not_exists: bool,
        -sql_security: SqlSecurity,
    },
    /// `CREATE PROCEDURE name(parameters) [OPTIONS (...)]` with a `BEGIN ... END` body, or with
    /// `WITH CONNECTION ... LANGUAGE ... AS code` for a non-SQL procedure.
    CreateProcedureStatement {
        name: PathExpression, parameters: FunctionParameters, options: Option<OptionsList>,
        body: Option<Script>, connection: Option<WithConnectionClause>,
        language: Option<Identifier>, code: Option<Expr>, -scope: CreateScope,
        -is_or_replace: bool, -is_if_not_exists: bool, -external_security: SqlSecurity,
    } as with_modifiers(
        with_modifiers(
            "CreateProcedureStatement",
            &[
                scope.label(),
                is_or_replace.then_some("is_or_replace"),
                is_if_not_exists.then_some("is_if_not_exists"),
            ],
        ),
        &[external_security.label().map(|security| security.replace("SQL", "EXTERNAL")).as_deref()],
    ),
    /// The body of a function: a query for a table function, a SQL expression, or a code
    /// string for a function in another language.
    enum FunctionBody {
        Query(Box<Query>),
        Sql(SqlFunctionBody),
        Code(Expr),
    },
    /// A function's name and parameter list.
    FunctionDeclaration { name: PathExpression, parameters: FunctionParameters },
    /// The parenthesized parameters of a function or procedure.
    FunctionParameters { parameters: Vec<FunctionParameter> },
    /// One function or procedure parameter,
    /// `[IN | OUT | INOUT] [name] type [AS alias] [DEFAULT value] [NOT AGGREGATE]`; `name` is
    /// `None` when only a type is written.
    FunctionParameter {
        name: Option<Identifier>, ty: FunctionParameterType, alias: Option<Alias>,
        default_value: Option<Expr>, -is_not_aggregate: bool, -mode: ProcedureParameterMode,
    } as |sql: &str, _| {
        let default = default_value.as_ref().map(|value| {
            let label = value.descendants().map(|node| node.label(sql)).find(|label| !label.is_empty());
            format!("default_value=({})", label.unwrap_or_default())
        });
        with_modifiers(
            "FunctionParameter",
            &[
                is_not_aggregate.then_some("is_not_aggregate=true"),
                mode.label().map(|mode| format!("mode={mode}")).as_deref(),
                default.as_deref(),
            ],
        )
    },
}

impl FunctionParameter {
    /// Whether the parameter stands for a table, by a table type or `ANY TABLE`.
    pub(crate) fn is_table(&self) -> bool {
        match &self.ty {
            FunctionParameterType::Table(_) => true,
            FunctionParameterType::Templated(ty) => ty.kind == TemplatedTypeKind::AnyTable,
            FunctionParameterType::Simple(_) => false,
        }
    }
}

labelled_enum! {
    /// The mode of a procedure parameter.
    #[derive(Default)]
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
    pub fn label(self) -> Option<&'static str>;
}

node! {
    /// The type of a [`FunctionParameter`]: a type, `TABLE<...>`, or a templated `ANY ...`.
    enum FunctionParameterType {
        Simple(Type),
        Table(TvfSchema),
        Templated(TemplatedParameterType),
    },
    /// A templated parameter type such as `ANY TYPE` or `ANY TABLE`.
    #[derive(Copy)]
    TemplatedParameterType { -kind: TemplatedTypeKind },
}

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
    TvfSchema { columns: Vec<TvfSchemaColumn> } as "TVFSchema",
    /// One `[name] type` column of a `TABLE<...>` schema.
    TvfSchemaColumn { name: Option<Identifier>, ty: Type } as "TVFSchemaColumn",
}
