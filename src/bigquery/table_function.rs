//! BigQuery's own table functions, such as `GAP_FILL` and `ML.PREDICT`.

use crate::analyzer::types::resolve_standalone_type;
use crate::ascii::AsciiCase as _;
use crate::catalog::{
    Column, TableValuedFunctionArgument as Argument, TableValuedFunctionArgumentKind as Kind,
};
use crate::parser::parse_type;
use crate::types::{EnumType, Type};
use std::sync::LazyLock;

/// Each signature as BigQuery writes it where a call does not match, with what results have in
/// the lines below: the types of a model or another key, and then columns, or parts such as
/// `$input` for the code to fill in. The settings that a STRUCT argument may have are listed in
/// the order in which BigQuery checks their values. A signature without arguments stands for a
/// function that has two, which is not supported. An empty line follows each function.
const FUNCTIONS: &str = include_str!("table_function.txt");

/// The entries of [`FUNCTIONS`], which any call of an unknown function is looked up in.
static ENTRIES: LazyLock<Vec<&str>> = LazyLock::new(|| FUNCTIONS.split("\n\n").collect());

static SESSIONIZE_MODE: EnumType = EnumType {
    name: "RANGE_SESSIONIZE_MODE",
    values: &[("OVERLAPS", OVERLAPS), ("MEETS", 2)],
};
/// The mode of a `RANGE_SESSIONIZE` whose sessions are ranges that overlap.
pub(crate) const OVERLAPS: i32 = 1;

/// The signature of the function with this name, which its prefix is a part of.
pub(crate) fn signature(function: &str) -> Option<&'static str> {
    const PREFIXES: [&str; 4] = ["AI", "ML", "OBJ", "VECTOR_INDEX"];
    match function.split_once('.') {
        Some((prefix, _)) if !PREFIXES.iter().any(|own| own.eq_ignore_case(prefix)) => None,
        _ => entry(function)?.lines().next(),
    }
}

/// The text for `key` below the signature of `function`, or the one for any key.
pub(crate) fn result(function: &str, key: &str) -> Option<&'static str> {
    entry(function)?
        .lines()
        .filter_map(|line| line.strip_prefix("  ")?.split_once(": "))
        .find(|(keys, _)| *keys == "*" || keys.split(' ').any(|known| known == key))
        .map(|(_, text)| text)
}

fn entry(function: &str) -> Option<&'static str> {
    let is_named = |entry: &&&str| {
        entry.as_bytes().get(function.len()) == Some(&b'(')
            && entry[..function.len()].eq_ignore_case(function)
    };
    ENTRIES.iter().find(is_named).copied()
}

pub(crate) fn name(signature: &'static str) -> &'static str {
    signature.split_once('(').expect("a signature").0
}

/// The arguments that `signature` declares.
pub(crate) fn declared(signature: &str) -> Vec<Argument> {
    let (function, arguments) = signature.split_once('(').expect("a signature");
    let declare = |text: &str, optional: bool| {
        let (name, kind) = match text.split_once(" => ") {
            Some((name, kind)) => (Some(name), kind),
            None => (None, text),
        };
        let (named_only, positional_only) = match (function, name) {
            ("GAP_FILL", _) | (_, None | Some("query_column_to_search")) => (false, false),
            (_, Some("column_to_search")) => (false, true),
            (_, Some(_)) => (true, false),
        };
        Argument {
            name: name.map(str::to_owned),
            kind: match kind {
                "MODEL" => Kind::Model,
                "TABLE" => Kind::AnyRelation,
                "STRUCT" => Kind::AnyStruct,
                "ANY" | "T1" => Kind::AnyScalar,
                "RANGE_SESSIONIZE_MODE" => Kind::Scalar(Type::Enum(&SESSIONIZE_MODE)),
                ty => Kind::Scalar(standard_type(ty)),
            },
            optional,
            named_only,
            positional_only,
        }
    };
    let arguments = arguments.trim_end_matches([')', ']']);
    // The optional arguments come last, and only their types have a comma.
    let (required, optional) = arguments.split_once('[').unwrap_or((arguments, ""));
    let required = required.split(", ").map(|text| (text, false));
    let optional = optional.split("], [").map(|text| (text, true));
    required
        .chain(optional)
        .filter(|(text, _)| !text.is_empty())
        .map(|(text, optional)| declare(text, optional))
        .collect()
}

/// The columns that `list` names, like the fields of a STRUCT type.
pub(crate) fn columns(list: &str) -> Vec<Column> {
    let Type::Struct(fields) = standard_type(&format!("STRUCT<{list}>")) else {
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
