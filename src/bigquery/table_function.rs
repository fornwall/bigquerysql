//! BigQuery's table functions whose name has a prefix, such as `AI.FORECAST` and `ML.PREDICT`.

use crate::analyzer::types::resolve_standalone_type;
use crate::ascii::AsciiCase as _;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionArgumentKind as Kind,
};
use crate::parser::parse_type;
use crate::resolved::Value;
use crate::types::Type;

/// The signatures as BigQuery writes them where a call does not match. One without arguments
/// stands for a function that has two, which is not supported.
const SIGNATURES: &str = include_str!("table_function.txt");

/// The signature of the function with this name, which its prefix is a part of.
pub(crate) fn signature(path: &[&str]) -> Option<&'static str> {
    let path = path.join(".");
    let mut signatures = SIGNATURES.lines();
    signatures.find(|signature| name(signature).eq_ignore_case(&path))
}

pub(crate) fn name(signature: &'static str) -> &'static str {
    signature.split_once('(').expect("a signature").0
}

/// The arguments that `signature` declares. A scalar one that a call leaves out is NULL.
pub(crate) fn declared(signature: &str) -> Vec<Argument> {
    let declare = |text: &str| {
        let required = text.trim_matches(['[', ']']);
        let (name, kind) = match required.split_once(" => ") {
            Some((name, kind)) => (Some(name), kind),
            None => (None, required),
        };
        let kind = match kind {
            "MODEL" => Kind::Model,
            "TABLE" => Kind::AnyRelation,
            "STRUCT" => Kind::AnyStruct,
            "ANY" | "T1" => Kind::AnyScalar,
            ty => Kind::Scalar(standard_type(ty)),
        };
        let default = kind.scalar_type().map(|_| Value::Null);
        let mut argument = Argument::new(kind);
        if let Some(name) = name {
            argument = argument.with_name(name).named_only();
        }
        if required == text {
            argument
        } else {
            argument.optional(default)
        }
    };
    let (_, arguments) = signature.split_once('(').expect("a signature");
    let arguments = arguments.trim_end_matches(')').split(", ");
    arguments
        .filter(|text| !text.is_empty())
        .map(declare)
        .collect()
}

/// The columns that `lists` name one after the other, like the fields of a STRUCT type.
pub(crate) fn columns(lists: &[&str]) -> Vec<Column> {
    let Type::Struct(fields) = standard_type(&format!("STRUCT<{}>", lists.join(", "))) else {
        unreachable!("a STRUCT type")
    };
    let column = |field: &crate::types::StructField| {
        let name = field.name.as_deref().expect("a named column");
        Column::new(name, field.ty.clone())
    };
    fields.iter().map(column).collect()
}

fn standard_type(text: &str) -> Type {
    let ty = parse_type(text).and_then(|ty| resolve_standalone_type(&ty, text));
    ty.expect("a type of BigQuery").ty
}
