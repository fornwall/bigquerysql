use std::fmt;

use super::Column;
use crate::resolved::ConcreteTvfArgument;
use crate::types::Type;

/// What a table-valued function argument accepts.
#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionArgumentKind {
    /// A scalar expression coercible to this type.
    Scalar(Type),
    /// A scalar expression of any type.
    AnyScalar,
    /// A `TABLE` argument or subquery with any schema.
    AnyRelation,
    /// A `TABLE` argument or subquery providing these columns, matched by name.
    RelationWithSchema {
        /// The required columns.
        columns: Vec<Column>,
        /// Whether the input may have columns beyond the required ones.
        extra_input_columns_allowed: bool,
    },
    /// A `MODEL` argument.
    AnyModel,
    /// A `CONNECTION` argument.
    AnyConnection,
    /// A `DESCRIPTOR(...)` argument listing column names.
    AnyDescriptor {
        /// The position of the table argument whose columns the names must resolve
        /// against, if any.
        resolution_table_offset: Option<usize>,
    },
}

impl TableValuedFunctionArgumentKind {
    /// Whether the argument takes a table.
    pub fn is_relation(&self) -> bool {
        matches!(self, Self::AnyRelation | Self::RelationWithSchema { .. })
    }

    /// The required type of a [`Scalar`](Self::Scalar) argument.
    pub(crate) fn scalar_type(&self) -> Option<&Type> {
        match self {
            Self::Scalar(ty) => Some(ty),
            Self::AnyScalar
            | Self::AnyRelation
            | Self::RelationWithSchema { .. }
            | Self::AnyModel
            | Self::AnyConnection
            | Self::AnyDescriptor { .. } => None,
        }
    }
}

/// One parameter of a [`TableValuedFunctionSignature`].
#[derive(Debug, Clone, PartialEq)]
pub struct TableValuedFunctionArgument {
    /// The parameter name, which a call may use as `name => value`.
    pub name: Option<String>,
    /// What the argument accepts.
    pub kind: TableValuedFunctionArgumentKind,
    /// Whether a call may omit the argument.
    pub optional: bool,
    /// Whether a call must pass the argument by name.
    pub named_only: bool,
    /// Whether a call must pass the argument by position.
    pub positional_only: bool,
    /// The value an omitted optional argument takes.
    pub default_value: Option<crate::resolved::Value>,
}

impl TableValuedFunctionArgument {
    const fn of(kind: TableValuedFunctionArgumentKind) -> Self {
        Self {
            name: None,
            kind,
            optional: false,
            named_only: false,
            positional_only: false,
            default_value: None,
        }
    }

    /// A required named scalar argument of the given type.
    pub fn scalar(name: impl Into<String>, ty: Type) -> Self {
        Self::of(TableValuedFunctionArgumentKind::Scalar(ty)).with_name(name)
    }

    /// A required unnamed scalar argument of the given type.
    pub fn positional(ty: Type) -> Self {
        Self::of(TableValuedFunctionArgumentKind::Scalar(ty))
    }

    /// A required table argument with any schema.
    pub fn any_relation() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyRelation)
    }

    /// A required table argument providing `columns`, and possibly more when
    /// `extra_input_columns_allowed` is set.
    pub fn relation_with_schema(columns: Vec<Column>, extra_input_columns_allowed: bool) -> Self {
        Self::of(TableValuedFunctionArgumentKind::RelationWithSchema {
            columns,
            extra_input_columns_allowed,
        })
    }

    /// A required scalar argument of any type.
    pub fn any_scalar() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyScalar)
    }

    /// A required `MODEL` argument.
    pub fn any_model() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyModel)
    }

    /// A required `CONNECTION` argument.
    pub fn any_connection() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyConnection)
    }

    /// A required `DESCRIPTOR` argument whose names are not resolved.
    pub fn any_descriptor() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyDescriptor {
            resolution_table_offset: None,
        })
    }

    /// A required `DESCRIPTOR` argument whose names must be columns of the table argument at
    /// position `argument_offset`.
    pub fn descriptor_resolving_names_from(argument_offset: usize) -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyDescriptor {
            resolution_table_offset: Some(argument_offset),
        })
    }

    /// Names the argument.
    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Makes the argument optional, with the value an omitted argument takes.
    #[must_use]
    pub fn optional(mut self, default_value: Option<crate::resolved::Value>) -> Self {
        self.optional = true;
        self.default_value = default_value;
        self
    }

    /// Requires a call to pass the argument by name.
    ///
    /// # Panics
    ///
    /// Panics if the argument has no name.
    #[must_use]
    pub fn named_only(mut self) -> Self {
        assert!(self.name.is_some(), "a named-only TVF argument has a name");
        self.named_only = true;
        self
    }

    /// Requires a call to pass the argument by position.
    #[must_use]
    pub fn positional_only(mut self) -> Self {
        self.positional_only = true;
        self
    }
}

/// The declared result of a [`TableValuedFunctionSignature`].
#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionResult {
    /// A table whose schema only the call determines, through
    /// [`TableValuedFunction::resolve`].
    AnyRelation,
    /// A table with these columns.
    RelationWithSchema(Vec<Column>),
}

/// One overload of a table-valued function.
#[derive(Debug, Clone, PartialEq)]
pub struct TableValuedFunctionSignature {
    /// The parameters, in positional order.
    pub arguments: Vec<TableValuedFunctionArgument>,
    /// The declared result.
    pub result: TableValuedFunctionResult,
}

impl TableValuedFunctionSignature {
    pub(crate) fn first_relation_argument(&self) -> Option<usize> {
        self.arguments
            .iter()
            .position(|argument| argument.kind.is_relation())
    }
}

/// A table-valued function that a `FROM` clause can call, such as one created with
/// `CREATE TABLE FUNCTION`.
pub trait TableValuedFunction: fmt::Debug + Send + Sync {
    /// The resolved query of a SQL table function, which materialized view checks and
    /// stored-body nesting limits look through; `None` when there is none to inspect.
    fn resolved_body(&self) -> Option<&crate::resolved::Scan> {
        None
    }

    /// Exposes the concrete implementation for caller-side downcasting.
    fn as_any(&self) -> &dyn std::any::Any;
    /// The function's full identifier path.
    fn name_path(&self) -> &[String];
    /// The overloads a call is matched against; never empty.
    fn signatures(&self) -> &[TableValuedFunctionSignature];
    /// Whether diagnostics spell the function name in upper case.
    fn uses_upper_case_sql_name(&self) -> bool;
    /// Why calls cannot be analyzed, which analysis reports as unsupported; `None` when they
    /// can.
    fn body_instantiation_not_ported(&self) -> Option<String>;

    /// Computes the output columns of a call that matched `matched_signature` with
    /// `actual_arguments`. Analysis reports `Err` as an invalid call without its message.
    fn resolve(
        &self,
        matched_signature: &TableValuedFunctionSignature,
        actual_arguments: &[ConcreteTvfArgument],
    ) -> Result<Vec<Column>, String>;
}

/// How a [`SimpleTableValuedFunction`] computes its output columns.
#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionOutput {
    /// Every call returns these columns.
    Fixed(Vec<Column>),
    /// A call returns the columns of its first argument, a table.
    ForwardInput,
    /// A call returns the columns of its first argument, a table, followed by these.
    ForwardInputWithAppendedColumns(Vec<Column>),
}

/// An in-memory [`TableValuedFunction`] whose output follows a [`TableValuedFunctionOutput`].
#[derive(Debug, Clone, PartialEq)]
pub struct SimpleTableValuedFunction {
    name_path: Vec<String>,
    signatures: Vec<TableValuedFunctionSignature>,
    output: TableValuedFunctionOutput,
    uses_upper_case_sql_name: bool,
}

impl SimpleTableValuedFunction {
    /// Creates a table-valued function from its name path, overloads and output rule.
    ///
    /// # Panics
    ///
    /// Panics if the name path or the signature list is empty, or if a signature does not
    /// fit the output rule: a [`Fixed`](TableValuedFunctionOutput::Fixed) output needs
    /// signatures returning a fixed schema; a forwarded output needs signatures that take a
    /// table first and return [`AnyRelation`](TableValuedFunctionResult::AnyRelation); and
    /// appended columns need exactly one signature, whose first argument is
    /// [`any_relation`](TableValuedFunctionArgument::any_relation), and distinct, nonempty
    /// column names.
    pub fn new(
        name_path: impl IntoIterator<Item = impl Into<String>>,
        signatures: Vec<TableValuedFunctionSignature>,
        output: TableValuedFunctionOutput,
    ) -> Self {
        let name_path = name_path.into_iter().map(Into::into).collect::<Vec<_>>();
        assert!(!name_path.is_empty(), "a TVF name path is never empty");
        assert!(!signatures.is_empty(), "a TVF has at least one signature");
        let name = || name_path.join(".");
        match &output {
            TableValuedFunctionOutput::Fixed(_) => {
                for signature in &signatures {
                    assert!(
                        matches!(
                            signature.result,
                            TableValuedFunctionResult::RelationWithSchema(_)
                        ),
                        "{} declares a signature whose result is ANY TABLE, which is a schema \
                         only the call can compute, and a fixed output never computes one — \
                         every call gets the fixed schema. Upstream's FixedOutputSchemaTVF \
                         declares a concrete relation on every signature it is built with, so an \
                         ANY TABLE result here is a transcription of a different class: a TVF \
                         whose output follows its input takes \
                         TableValuedFunctionOutput::ForwardInput, as it is a different class \
                         upstream",
                        name(),
                    );
                }
            }
            TableValuedFunctionOutput::ForwardInput => {
                for signature in &signatures {
                    assert!(
                        signature
                            .arguments
                            .first()
                            .is_some_and(|argument| argument.kind.is_relation()),
                        "{} forwards its first argument's schema to its output, so every \
                         signature must take a relation first — upstream's \
                         ForwardInputSchemaToOutputSchemaTVF checks the same thing in CheckIsValid",
                        name(),
                    );
                    assert!(
                        matches!(signature.result, TableValuedFunctionResult::AnyRelation),
                        "{} forwards its input schema, so no signature of it knows its result \
                         before the call: upstream builds every such signature with \
                         ARG_KIND_RELATION as the result type, which is what the \
                         `(ANY TABLE) -> ANY TABLE` in a `+-tvf=` dump line says",
                        name(),
                    );
                }
            }
            TableValuedFunctionOutput::ForwardInputWithAppendedColumns(appended_columns) => {
                assert_eq!(
                    signatures.len(),
                    1,
                    "{} appends columns to its input schema, and upstream's Resolve opens \
                     with `RET_CHECK_EQ(signatures_.size(), 1)` — it reads the relation out of \
                     `actual_arguments[0]` without asking which signature matched, so a second \
                     signature would be a claim this type cannot honour",
                    name(),
                );
                for signature in &signatures {
                    assert!(
                        signature.arguments.first().map(|argument| &argument.kind)
                            == Some(&TableValuedFunctionArgumentKind::AnyRelation),
                        "{} appends columns to the schema of its first argument, so that \
                         argument must be a *templated* relation: upstream's \
                         IsValidForwardInputSchemaToOutputSchemaWithAppendedColumnTVF requires \
                         `IsRelation() && !IsFixedRelation()`, a fixed relation already naming \
                         the schema the call would otherwise carry",
                        name(),
                    );
                    assert!(
                        matches!(signature.result, TableValuedFunctionResult::AnyRelation),
                        "{} computes its result from the call, so no signature of it can name \
                         one: upstream builds every such signature with ARG_KIND_RELATION as the \
                         result type",
                        name(),
                    );
                }
                for (index, column) in appended_columns.iter().enumerate() {
                    assert!(
                        !column.name().is_empty(),
                        "{} appends a column with an empty name, which upstream's \
                         IsValidForwardInputSchemaToOutputSchemaWithAppendedColumnTVF rejects",
                        name(),
                    );
                    assert!(
                        !appended_columns[..index]
                            .iter()
                            .any(|earlier| earlier.name() == column.name()),
                        "{} appends the name {} twice, which upstream's \
                         IsValidForwardInputSchemaToOutputSchemaWithAppendedColumnTVF rejects; a \
                         collision against the *input* schema is a different verdict, decidable \
                         only per call and answered by resolve",
                        name(),
                        column.name(),
                    );
                }
            }
        }
        Self {
            name_path,
            signatures,
            output,
            uses_upper_case_sql_name: false,
        }
    }

    /// Spells the function name in upper case in diagnostics.
    #[must_use]
    pub fn with_upper_case_sql_name(mut self) -> Self {
        self.uses_upper_case_sql_name = true;
        self
    }

    /// The rule computing the output columns.
    pub fn output(&self) -> &TableValuedFunctionOutput {
        &self.output
    }
}

impl TableValuedFunction for SimpleTableValuedFunction {
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn name_path(&self) -> &[String] {
        &self.name_path
    }

    fn signatures(&self) -> &[TableValuedFunctionSignature] {
        &self.signatures
    }

    fn uses_upper_case_sql_name(&self) -> bool {
        self.uses_upper_case_sql_name
    }

    fn body_instantiation_not_ported(&self) -> Option<String> {
        None
    }

    fn resolve(
        &self,
        _matched_signature: &TableValuedFunctionSignature,
        actual_arguments: &[ConcreteTvfArgument],
    ) -> Result<Vec<Column>, String> {
        let appended_columns = match &self.output {
            TableValuedFunctionOutput::Fixed(output_schema) => return Ok(output_schema.clone()),
            TableValuedFunctionOutput::ForwardInput => &[][..],
            TableValuedFunctionOutput::ForwardInputWithAppendedColumns(columns) => columns,
        };
        let Some(ConcreteTvfArgument::Relation(input)) = actual_arguments.first() else {
            unreachable!(
                "every signature of a TVF forwarding its input schema declares a relation first, \
                 so a call that matched one filled that slot with a relation"
            )
        };
        let mut schema = input.clone();
        for appended in appended_columns {
            if input.iter().any(|column| column.name() == appended.name()) {
                return Err(format!(
                    "Column name is duplicated between extra column and input schema: {}",
                    appended.name()
                ));
            }
            schema.push(appended.clone());
        }
        Ok(schema)
    }
}
