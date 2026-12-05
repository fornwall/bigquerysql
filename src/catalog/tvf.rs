use std::fmt;

use super::Column;
use crate::resolved::ConcreteTvfArgument;
use crate::types::Type;

#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionArgumentKind {
    Scalar(Type),
    AnyScalar,
    AnyRelation,
    RelationWithSchema {
        columns: Vec<Column>,
        extra_input_columns_allowed: bool,
    },
    AnyModel,
    AnyConnection,
    AnyDescriptor {
        resolution_table_offset: Option<usize>,
    },
}

impl TableValuedFunctionArgumentKind {
    pub fn is_relation(&self) -> bool {
        matches!(self, Self::AnyRelation | Self::RelationWithSchema { .. })
    }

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

#[derive(Debug, Clone, PartialEq)]
pub struct TableValuedFunctionArgument {
    pub name: Option<String>,
    pub kind: TableValuedFunctionArgumentKind,
    pub optional: bool,
    pub named_only: bool,
    pub positional_only: bool,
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

    pub fn scalar(name: impl Into<String>, ty: Type) -> Self {
        Self::of(TableValuedFunctionArgumentKind::Scalar(ty)).with_name(name)
    }

    pub fn positional(ty: Type) -> Self {
        Self::of(TableValuedFunctionArgumentKind::Scalar(ty))
    }

    pub fn any_relation() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyRelation)
    }

    pub fn relation_with_schema(columns: Vec<Column>, extra_input_columns_allowed: bool) -> Self {
        Self::of(TableValuedFunctionArgumentKind::RelationWithSchema {
            columns,
            extra_input_columns_allowed,
        })
    }

    pub fn any_scalar() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyScalar)
    }

    pub fn any_model() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyModel)
    }

    pub fn any_connection() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyConnection)
    }

    pub fn any_descriptor() -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyDescriptor {
            resolution_table_offset: None,
        })
    }

    pub fn descriptor_resolving_names_from(argument_offset: usize) -> Self {
        Self::of(TableValuedFunctionArgumentKind::AnyDescriptor {
            resolution_table_offset: Some(argument_offset),
        })
    }

    #[must_use]
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    #[must_use]
    pub fn optional(mut self, default_value: Option<crate::resolved::Value>) -> Self {
        self.optional = true;
        self.default_value = default_value;
        self
    }

    #[must_use]
    pub fn named_only(mut self) -> Self {
        assert!(self.name.is_some(), "a named-only TVF argument has a name");
        self.named_only = true;
        self
    }

    #[must_use]
    pub fn positional_only(mut self) -> Self {
        self.positional_only = true;
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionResult {
    AnyRelation,
    RelationWithSchema(Vec<Column>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableValuedFunctionSignature {
    pub arguments: Vec<TableValuedFunctionArgument>,
    pub result: TableValuedFunctionResult,
}

impl TableValuedFunctionSignature {
    pub(crate) fn first_relation_argument(&self) -> Option<usize> {
        self.arguments
            .iter()
            .position(|argument| argument.kind.is_relation())
    }
}

pub trait TableValuedFunction: fmt::Debug + Send + Sync {
    fn resolved_body(&self) -> Option<&crate::resolved::Scan> {
        None
    }

    fn as_any(&self) -> &dyn std::any::Any;
    fn name_path(&self) -> &[String];
    fn signatures(&self) -> &[TableValuedFunctionSignature];
    fn uses_upper_case_sql_name(&self) -> bool;
    fn body_instantiation_not_ported(&self) -> Option<String>;

    fn resolve(
        &self,
        matched_signature: &TableValuedFunctionSignature,
        actual_arguments: &[ConcreteTvfArgument],
    ) -> Result<Vec<Column>, String>;
}

#[derive(Debug, Clone, PartialEq)]
pub enum TableValuedFunctionOutput {
    Fixed(Vec<Column>),
    ForwardInput,
    ForwardInputWithAppendedColumns(Vec<Column>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SimpleTableValuedFunction {
    name_path: Vec<String>,
    signatures: Vec<TableValuedFunctionSignature>,
    output: TableValuedFunctionOutput,
    uses_upper_case_sql_name: bool,
}

impl SimpleTableValuedFunction {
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

    #[must_use]
    pub fn with_upper_case_sql_name(mut self) -> Self {
        self.uses_upper_case_sql_name = true;
        self
    }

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
