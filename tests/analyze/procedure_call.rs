use super::tree_with;
use bigquerysql::ast::ProcedureParameterMode::{self, In, InOut, Out};
use bigquerysql::resolved::ProcedureSignatureArgument;
use bigquerysql::{AnalyzeOptions, Catalog, Error, Type, Variable, catalog::CatalogError};

/// The procedures `out_x`, `inout_x` and `three` over INT64 and `pair` over an INT64 and a STRING.
struct Script;

/// Analyzes a call in a script that declares a variable of each type under the name of the type.
pub(crate) fn tree(sql: &str) -> Result<String, Error> {
    let mut options = AnalyzeOptions::default();
    for (name, ty) in [
        ("int64", Type::Int64),
        ("float64", Type::Float64),
        ("numeric", Type::Numeric),
        ("bignumeric", Type::BigNumeric),
        ("string", Type::String),
        ("date", Type::Date),
        ("int64s", Type::Array(Type::Int64.into())),
    ] {
        options.variables.declare(Variable::new(name, ty));
    }
    tree_with(&Script, &options, sql)
}

impl Catalog for Script {
    fn find_procedure(
        &self,
        path: &[&str],
    ) -> Result<Vec<ProcedureSignatureArgument>, CatalogError> {
        let parameters: &[(&str, ProcedureParameterMode)] = match path {
            ["out_x"] => &[("x", Out)],
            ["inout_x"] => &[("x", InOut)],
            ["three"] => &[("a", In), ("b", Out), ("c", InOut)],
            ["pair"] => &[("a", In), ("b", In)],
            _ => return Err(CatalogError::NotFound),
        };
        Ok(parameters
            .iter()
            .map(|(name, mode)| ProcedureSignatureArgument {
                name: (*name).to_owned(),
                mode: *mode,
                ty: Some(if path == ["pair"] && *name == "b" {
                    Type::String
                } else {
                    Type::Int64
                }),
            })
            .collect())
    }
}
