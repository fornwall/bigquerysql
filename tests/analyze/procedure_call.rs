//! The arguments of a `CALL`. BigQuery answered the same calls in a script that declares the
//! variables.

use super::{assert_cases, tree};
use bigquerysql::ast::ProcedureParameterMode::{self, In, InOut, Out};
use bigquerysql::resolved::{ProcedureSignature, ProcedureSignatureArgument};
use bigquerysql::{
    Catalog, Type,
    catalog::{CatalogError, Constant, Procedure},
};
use std::sync::Arc;

/// Declares a variable of each of these types under the name of the type, and the procedures
/// `out_x`, `inout_x` and `three` over INT64 and `pair` over an INT64 and a STRING.
struct Script;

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

    fn find_procedure(&self, path: &[&str]) -> Result<Procedure, CatalogError> {
        let parameters: &[(&str, ProcedureParameterMode)] = match path {
            ["out_x"] => &[("x", Out)],
            ["inout_x"] => &[("x", InOut)],
            ["three"] => &[("a", In), ("b", Out), ("c", InOut)],
            ["pair"] => &[("a", In), ("b", In)],
            _ => return Err(CatalogError::NotFound),
        };
        let arguments = parameters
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
            .collect();
        Ok(Procedure {
            name_path: path.iter().map(|part| (*part).to_owned()).collect(),
            signature: ProcedureSignature { arguments },
        })
    }
}

#[test]
fn an_output_argument_takes_the_value_of_the_parameter() {
    assert_cases(
        |sql| tree(&Script, sql),
        "
        CALL out_x(int64)
        CALL out_x(float64)
        CALL out_x(numeric)
        CALL out_x((bignumeric))
        CALL out_x(string)
          Variable string cannot be passed as output argument x, for argument type INT64 cannot be coerced to variable type STRING when procedure exits at [1:12]
        CALL out_x(STRING)
          Variable STRING cannot be passed as output argument x, for argument type INT64 cannot be coerced to variable type STRING when procedure exits at [1:12]
        CALL out_x(date)
          Variable date cannot be passed as output argument x, for argument type INT64 cannot be coerced to variable type DATE when procedure exits at [1:12]
        CALL out_x(int64s)
          Variable int64s cannot be passed as output argument x, for argument type INT64 cannot be coerced to variable type ARRAY<INT64> when procedure exits at [1:12]
        ",
    );
}

#[test]
fn an_argument_that_is_read_and_written_converts_both_ways() {
    assert_cases(
        |sql| tree(&Script, sql),
        "
        CALL inout_x(int64)
        CALL inout_x(float64)
          Query error: Cannot coerce expression float64 to type INT64 at [1:14]
        CALL inout_x(numeric)
          Query error: Cannot coerce expression numeric to type INT64 at [1:14]
        CALL inout_x(string)
          Variable string cannot be passed as output argument x, for argument type INT64 cannot be coerced to variable type STRING when procedure exits at [1:14]
        ",
    );
}

#[test]
fn output_arguments_are_distinct_variables() {
    assert_cases(
        |sql| tree(&Script, sql),
        "
        CALL three(1, float64, int64)
        CALL three(int64, float64, int64)
        CALL out_x(1)
          Procedure OUT/INOUT argument must be a variable at [1:12]
        CALL out_x(NULL)
          Procedure OUT/INOUT argument must be a variable at [1:12]
        CALL out_x(int64 + 1)
          Procedure OUT/INOUT argument must be a variable at [1:12]
        CALL out_x(@@time_zone)
          Procedure OUT/INOUT argument must be a variable at [1:12]
        CALL out_x(nosuch)
          Undeclared variable: nosuch at [1:12]
        CALL inout_x(nosuch)
          Undeclared variable: nosuch at [1:14]
        CALL three(1, int64, INT64)
          A variable cannot be passed in multiple times as OUT/INOUT arguments: INT64 at [1:22]
        CALL three(1, INT64, `int64`)
          A variable cannot be passed in multiple times as OUT/INOUT arguments: int64 at [1:22]
        CALL three(1, string, string)
          A variable cannot be passed in multiple times as OUT/INOUT arguments: string at [1:23]
        ",
    );
}

#[test]
fn arguments_are_checked_in_their_order_once_all_outputs_are_variables() {
    assert_cases(
        |sql| tree(&Script, sql),
        "
        CALL three(string, float64, float64)
          A variable cannot be passed in multiple times as OUT/INOUT arguments: float64 at [1:29]
        CALL three(1, nosuch, 2)
          Procedure OUT/INOUT argument must be a variable at [1:23]
        CALL three('x', string, int64)
          Query error: Cannot coerce expression 'x' to type INT64 at [1:12]
        CALL three(nosuch, string, int64)
          Query error: Unrecognized name: nosuch at [1:12]
        CALL three(1, string, nosuch)
          Variable string cannot be passed as output argument b, for argument type INT64 cannot be coerced to variable type STRING when procedure exits at [1:15]
        CALL three(1, float64, nosuch)
          Undeclared variable: nosuch at [1:24]
        CALL three(1, int64, string)
          Variable string cannot be passed as output argument c, for argument type INT64 cannot be coerced to variable type STRING when procedure exits at [1:22]
        ",
    );
}

/// Dry runs in bigquerytest-503519 and smallquery-primary-ondemand on 2026-12-25.
#[test]
fn an_argument_with_a_name_goes_to_the_parameter_of_that_name() {
    assert_cases(
        |sql| tree(&Script, sql),
        "
        CALL pair(1, b => 'x')
        CALL pair(B => 'x', `A` => 1)
          tree: argument_list: expr=Literal(Int64(1), INT64) mode=In
        CALL pair(b => nosuch, a => 'x')
          Query error: Unrecognized name: nosuch at [1:16]
        CALL pair(b => 1, a => 'x')
          Query error: Cannot coerce expression 1 to type STRING at [1:16]
        CALL pair(b => 'x', a => 'y')
          Query error: Cannot coerce expression 'y' to type INT64 at [1:26]
        CALL pair(SUM(1), 'x')
          Query error: Aggregate function SUM not allowed in SELECT without FROM clause at [1:11]
        CALL pair(b => 'x', nosuch)
          Positional arguments must appear before named arguments at [1:21]
        CALL pair(1, A => 2)
          Duplicate procedure argument: A at [1:14]
        CALL pair(wrong => 1, a => 2, b => 'x')
          Procedure pair expects 2 argument(s), 3 provided at [1:6]
        CALL out_x(x => int64)
          Procedure OUT/INOUT argument must be a variable at [1:12]
        ",
    );
}

/// Dry runs in bigquerytest-503519 and smallquery-primary-ondemand on 2026-12-25.
#[test]
fn arguments_are_matched_with_parameters_in_the_order_of_the_call() {
    assert_cases(
        |sql| tree(&Script, sql),
        "
        CALL pair(wrong => nosuch, CONNECTION DEFAULT)
          Unrecognized procedure argument: wrong at [1:11]
        CALL pair(CONNECTION DEFAULT, wrong => nosuch)
          Connection typed procedure argument is not supported at [1:11]
        CALL pair(nosuch, CONNECTION DEFAULT)
          Connection typed procedure argument is not supported at [1:19]
        CALL pair(b => 'x', CONNECTION DEFAULT)
          Connection typed procedure argument is not supported at [1:21]
        CALL pair(MODEL m, wrong => 1)
          Model typed procedure argument is not supported at [1:11]
        CALL pair(nosuch, wrong => 'x')
          Unrecognized procedure argument: wrong at [1:19]
        ",
    );
}
