#![forbid(unsafe_code)]

//! Prints resolved trees as GoogleSQL does. `trees.test` has the statements and their trees.

use bigquerysql::{
    Column, SimpleCatalog, SimpleTable, Type,
    catalog::{
        SimpleConnection, SimpleTableValuedFunction, TableValuedFunctionArgument,
        TableValuedFunctionOutput, TableValuedFunctionResult, TableValuedFunctionSignature,
    },
    dialect::ErrorExt as _,
    encoding::interval::Interval,
    resolved::{Expr, Value, validate::validate},
    types::{
        Collation, GraphElementKind, GraphElementType, GraphPathType, GraphPropertyType,
        StructField, TypeParameterTree, TypeParameters,
    },
};
use bigquerysql_compliance::{
    analyzer::{
        corpus::Config,
        outcome::{analyze_case, resolve_case},
    },
    corpus::format::{Expected, read_cases},
    reference::{
        catalog::sample_catalog,
        dump::{upstream_expression_debug_string, value_string},
    },
};
use std::sync::Arc;

fn catalog() -> SimpleCatalog {
    let out = || vec![Column::new("out", Type::Int64)];
    sample_catalog()
        .with_connection(SimpleConnection::new(["$connection_default"]))
        .with_table(SimpleTable::new(
            "t",
            vec![
                Column::new("x", Type::Int64),
                Column::new("label", Type::String),
            ],
        ))
        .with_table(
            SimpleTable::new(
                "keyed",
                vec![
                    Column::new("k", Type::Int64),
                    Column::new("v", Type::String),
                ],
            )
            .with_primary_key(vec![0, 1]),
        )
        .with_table(SimpleTable::new(
            "ParameterizedValue",
            vec![
                Column::new("Value", Type::String).with_type_parameter_tree(TypeParameterTree {
                    parameters: TypeParameters::StringLength(1),
                    ..Default::default()
                }),
            ],
        ))
        .with_table(SimpleTable::new(
            "collated",
            vec![
                Column::new("b", Type::String).with_collation(Collation::named("binary")),
                Column::new("u", Type::String).with_collation(Collation::UndCi),
            ],
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["scalar_only"],
            TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
                result: TableValuedFunctionResult::RelationWithSchema(out()),
            },
            TableValuedFunctionOutput::Fixed(out()),
        ))
}

/// Whether `tree` is `expected`, where each line `...` stands for any lines.
fn is_tree(tree: &str, expected: &str) -> bool {
    let mut parts = expected.split("...\n");
    let mut rest = tree.strip_prefix(parts.next().unwrap_or_default());
    for part in parts {
        rest = rest.and_then(|rest| Some(rest.split_once(part)?.1));
    }
    rest.is_some_and(|rest| rest.is_empty() || expected.ends_with("...\n"))
}

#[test]
fn statements_have_the_recorded_trees() {
    let catalog = catalog();
    let mut wrong = String::new();
    for case in read_cases::<Config>("trees.test", include_str!("trees.test")) {
        let tree =
            analyze_case(&case, &catalog).unwrap_or_else(|error| error.upstream_string() + "\n");
        let violations = resolve_case(&case, &catalog).map_or(Vec::new(), |tree| validate(&tree));
        let expected = case.expected.as_ref().map_or("", Expected::text);
        if !is_tree(&tree, &format!("{expected}\n")) || !violations.is_empty() {
            wrong.push_str(&format!("{}--\n{tree}{violations:?}\n==\n", case.sql));
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// A type inside another prints its full name, `DOUBLE` and `FLOAT` included, where GoogleSQL's
/// `TypeName` abbreviates it.
#[test]
fn graph_types_print_every_property_type() {
    let element = |kind, properties| {
        Arc::new(GraphElementType::new(
            ["catalog-name", "social"],
            kind,
            properties,
        ))
    };
    let fields = [
        ("a", Type::Float64),
        ("b", Type::Float32),
        ("c", Type::Uint32),
        ("d", Type::Float64),
    ];
    let fields = fields.map(|(name, ty)| StructField::named(name, ty));
    let property = GraphPropertyType::new("a b", Type::Struct(fields.to_vec().into()));
    let path = GraphPathType::new(
        element(GraphElementKind::Node, vec![property]),
        element(GraphElementKind::Edge, Vec::new()),
    );
    let null = Expr::Literal {
        value: Value::Null,
        ty: Type::GraphPath(path.into()),
        has_explicit_type: true,
        float_literal_id: Default::default(),
    };
    assert_eq!(
        upstream_expression_debug_string(&null),
        "Literal(type=PATH<node: GRAPH_NODE(`catalog-name`.social)<`a b` \
         STRUCT<a DOUBLE, b FLOAT, c UINT32, d DOUBLE>>, \
         edge: GRAPH_EDGE(`catalog-name`.social)<>>, value=NULL, has_explicit_type=TRUE)\n",
    );
}

#[test]
fn values_print_as_googlesql_prints_them() {
    const SECOND: i128 = 1_000_000_000_000;
    let time =
        |hour: u64, minute: u64, second: u64| (hour * 3600 + minute * 60 + second) * 1_000_000_000;
    let noon = 1_577_910_896 * SECOND;
    let interval = |months, days, nanos| {
        Value::Interval(Interval::new(months, days, nanos).expect("the parts are in range"))
    };
    for (value, ty, text) in [
        (Value::Date(18_262), Type::Date, "2020-01-01"),
        (Value::Date(-719_162), Type::Date, "0001-01-01"),
        (Value::Date(2_932_896), Type::Date, "9999-12-31"),
        (Value::Date(0), Type::Date, "1970-01-01"),
        (Value::Time(time(12, 34, 56)), Type::Time, "12:34:56"),
        (
            Value::Time(time(12, 34, 56) + 123_456_000),
            Type::Time,
            "12:34:56.123456",
        ),
        (Value::Time(0), Type::Time, "00:00:00"),
        (
            Value::Datetime {
                days: 16_802,
                nanos: time(3, 4, 5) + 123_456_000,
            },
            Type::Datetime,
            "2016-01-02 03:04:05.123456",
        ),
        (interval(14, 0, 0), Type::Interval, "1-2 0 0:0:0"),
        (
            interval(-14, -3, -i128::from(time(4, 0, 0))),
            Type::Interval,
            "-1-2 -3 -4:0:0",
        ),
        (
            interval(0, 1, i128::from(time(2, 3, 4)) + 5_000_006),
            Type::Interval,
            "0-0 1 2:3:4.005000006",
        ),
        (
            Value::Json(r#"{"a":2,"b":1,"c":{"y":2,"z":1}}"#.to_owned()),
            Type::Json,
            r#"{"a":2,"b":1,"c":{"y":2,"z":1}}"#,
        ),
    ] {
        assert_eq!(value_string(&value, &ty), text);
    }
    for (picos, text) in [
        (noon, "2020-01-01 20:34:56+00"),
        (noon + 100_000_000_000, "2020-01-01 20:34:56.100+00"),
        (noon + 123_456_000_000, "2020-01-01 20:34:56.123456+00"),
        (noon + 123_456_789_000, "2020-01-01 20:34:56.123456789+00"),
        (-1_000_000, "1969-12-31 23:59:59.999999+00"),
        (-1_000, "1969-12-31 23:59:59.999999999+00"),
        (-2_208_988_800 * SECOND, "1900-01-01 00:00:00+00"),
        (-1, "1969-12-31 23:59:59.999999999999+00"),
    ] {
        assert_eq!(
            value_string(&Value::Timestamp(picos), &Type::Timestamp),
            text
        );
    }
    for (double, text) in [
        (0.1, "0.1"),
        (1e16, "1e+16"),
        (123_456_789_012_345_680.0, "1.2345678901234568e+17"),
        (5e-324, "4.94065645841247e-324"),
        (f64::NAN, "nan"),
        (f64::NEG_INFINITY, "-inf"),
    ] {
        assert_eq!(value_string(&Value::Float64(double), &Type::Float64), text);
    }
}
