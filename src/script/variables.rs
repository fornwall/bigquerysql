use std::sync::Arc;

use crate::ascii::AsciiCase as _;
use crate::bigquery::table_schema::outside_type_parameters;
use crate::encoding::decimal;
use crate::resolved::Value;
use crate::types::{Type, TypeParameterTree, TypeParameters};

/// A script variable, which a statement reads as a constant.
#[derive(Debug, Clone, PartialEq)]
pub struct Variable {
    /// The variable's name.
    pub name: String,
    /// The variable's SQL type.
    pub ty: Type,
    /// The parameters of the type, such as the length of a `STRING(5)`, which a value assigned to
    /// the variable obeys.
    pub type_parameters: TypeParameterTree,
    /// The value, or `None` when it is unknown during analysis.
    pub value: Option<Value>,
}

impl Variable {
    /// A variable whose value is unknown and whose type has no parameters.
    pub fn new(name: impl Into<String>, ty: Type) -> Self {
        Variable {
            name: name.into(),
            ty,
            type_parameters: TypeParameterTree::default(),
            value: None,
        }
    }
}

/// The variables that a statement of a script can read, by their names in any case.
///
/// ```
/// use bigquerysql::{AnalyzeOptions, SimpleCatalog, Type, Variable, analyze_with};
///
/// let mut options = AnalyzeOptions::default();
/// options.variables.declare(Variable::new("total", Type::Numeric));
/// let analysis = analyze_with("SELECT Total * 2 AS doubled", &SimpleCatalog::new(), &options)?;
/// assert_eq!(analysis.output_columns().unwrap()[0].column.ty, Type::Numeric);
/// # Ok::<(), bigquerysql::Error>(())
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Variables(Vec<Arc<Variable>>);

impl Variables {
    /// The variable `name`.
    pub fn find(&self, name: &str) -> Option<&Arc<Variable>> {
        self.iter()
            .find(|variable| variable.name.eq_ignore_case(name))
    }

    /// The variables, in the order of their declarations.
    pub fn iter(&self) -> impl Iterator<Item = &Arc<Variable>> {
        self.0.iter()
    }

    /// Declares a variable, in the place of the one that has its name if there is one.
    pub fn declare(&mut self, variable: Variable) {
        let mut declared = self.0.iter_mut();
        match declared.find(|declared| declared.name.eq_ignore_case(&variable.name)) {
            Some(declared) => *declared = Arc::new(variable),
            None => self.0.push(Arc::new(variable)),
        }
    }

    /// Assigns a value of the type of the variable `name`, or `None` for one that is unknown.
    /// The error is BigQuery's text for a value that the parameters of the type refuse, which the
    /// variable then holds nevertheless.
    pub fn assign(&mut self, name: &str, value: Option<Value>) -> Result<(), String> {
        let mut declared = self.0.iter_mut();
        let variable = declared
            .find(|variable| variable.name.eq_ignore_case(name))
            .ok_or_else(|| format!("Undeclared variable: {name}"))?;
        let variable = Arc::make_mut(variable);
        variable.value = value;
        let parameters = &variable.type_parameters;
        if let Some(value) = &mut variable.value
            && !parameters.is_unparameterized()
        {
            violation(value, &variable.ty, parameters).map_or(Ok(()), Err)?;
            round(value, parameters);
        }
        Ok(())
    }

    /// How many variables there are.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether there is no variable.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Forgets all but the first `count` variables, as the end of a block does with its own.
    pub fn truncate(&mut self, count: usize) {
        self.0.truncate(count);
    }
}

/// Why a value is outside of its type for the first part of it that is.
fn violation(value: &Value, ty: &Type, parameters: &TypeParameterTree) -> Option<String> {
    match (value, ty) {
        (Value::Array(values), Type::Array(element)) => {
            (values.iter()).find_map(|value| violation(value, element, parameters.child(0)))
        }
        (Value::Struct(values), Type::Struct(fields)) => (values.iter().zip(fields.iter()))
            .enumerate()
            .find_map(|(at, (value, field))| violation(value, &field.ty, parameters.child(at))),
        _ => outside_type_parameters(value, ty, parameters.parameters),
    }
}

/// Rounds the decimals in `value` to the scales of their types.
fn round(value: &mut Value, parameters: &TypeParameterTree) {
    match value {
        Value::Array(values) => {
            for value in values {
                round(value, parameters.child(0));
            }
        }
        Value::Struct(values) => {
            for (at, value) in values.iter_mut().enumerate() {
                round(value, parameters.child(at));
            }
        }
        Value::Decimal(text) => {
            if let TypeParameters::NumericDigits { scale, .. } = parameters.parameters {
                *text = decimal::rounded(text, scale);
            }
        }
        _ => {}
    }
}
