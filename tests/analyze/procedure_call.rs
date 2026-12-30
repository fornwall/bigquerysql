use bigquerysql::ast::ProcedureParameterMode::{self, In, InOut, Out};
use bigquerysql::resolved::ProcedureSignatureArgument;
use bigquerysql::{
    Catalog, Type,
    catalog::{CatalogError, Constant},
};
use std::sync::Arc;

/// Declares a variable of each of these types under the name of the type, and the procedures
/// `out_x`, `inout_x` and `three` over INT64 and `pair` over an INT64 and a STRING.
pub(crate) struct Script;

impl Catalog for Script {
    fn find_constant(&self, name: &str) -> Result<Arc<Constant>, CatalogError> {
        let ty = match name.to_ascii_lowercase().as_str() {
            "int64" => Type::Int64,
            "float64" => Type::Float64,
            "numeric" => Type::Numeric,
            "bignumeric" => Type::BigNumeric,
            "string" => Type::String,
            "date" => Type::Date,
            "int64s" => Type::Array(Type::Int64.into()),
            _ => return Err(CatalogError::NotFound),
        };
        Ok(Arc::new(Constant {
            name: name.to_owned(),
            ty,
            value: None,
        }))
    }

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
