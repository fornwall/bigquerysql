use super::assert_well_formed;
use bigquerysql as fe;
use bigquerysql::resolved::visit::{Node, Visitable};
use bigquerysql::{
    Column, SimpleCatalog, SimpleTable, Type,
    catalog::{
        SimpleTableValuedFunction, TableValuedFunctionArgument, TableValuedFunctionOutput,
        TableValuedFunctionResult, TableValuedFunctionSignature,
    },
    resolved as r,
    types::{Collation, StructField},
};
use bigquerysql_compliance::reference::dump as upstream_dump;

fn string_array() -> Type {
    Type::Array(std::sync::Arc::new(Type::String))
}

fn string_int64_struct() -> Type {
    Type::Struct(
        vec![
            StructField::unnamed(Type::String),
            StructField::unnamed(Type::Int64),
        ]
        .into(),
    )
}

fn string_array_int64_struct() -> Type {
    Type::Struct(
        vec![
            StructField::unnamed(string_array()),
            StructField::unnamed(Type::Int64),
        ]
        .into(),
    )
}

fn collated_output_schema() -> Vec<Column> {
    vec![
        Column::new("col_ci", Type::String).with_collation(Collation::UndCi),
        Column::new("col_array_ci", string_array())
            .with_collation(Collation::Children(vec![Collation::UndCi].into())),
        Column::new("col_struct_ci", string_array_int64_struct()).with_collation(
            Collation::Children(
                vec![
                    Collation::Children(vec![Collation::UndCi].into()),
                    Collation::Unspecified,
                ]
                .into(),
            ),
        ),
    ]
}

fn catalog() -> SimpleCatalog {
    SimpleCatalog::new()
        .with_table(SimpleTable::new(
            "KeyValue",
            vec![
                Column::new("Key", Type::Int64),
                Column::new("Value", Type::String),
            ],
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["scalar_only"],
            vec![TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::positional(Type::Int64)],
                result: TableValuedFunctionResult::RelationWithSchema(vec![Column::new(
                    "out",
                    Type::Int64,
                )]),
            }],
            TableValuedFunctionOutput::Fixed(vec![Column::new("out", Type::Int64)]),
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["ScalarArgWithCollatedOutputCols"],
            vec![TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::scalar("arg0", Type::String)],
                result: TableValuedFunctionResult::RelationWithSchema(collated_output_schema()),
            }],
            TableValuedFunctionOutput::Fixed(collated_output_schema()),
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["ScalarArgsOfCollatableTypes"],
            vec![TableValuedFunctionSignature {
                arguments: vec![
                    TableValuedFunctionArgument::scalar("arg0", Type::String),
                    TableValuedFunctionArgument::scalar("arg1", string_array()),
                    TableValuedFunctionArgument::scalar("arg2", string_int64_struct()),
                ],
                result: TableValuedFunctionResult::RelationWithSchema(vec![
                    Column::new("arg0", Type::String),
                    Column::new("arg1", string_array()),
                    Column::new("arg2", string_int64_struct()),
                ]),
            }],
            TableValuedFunctionOutput::Fixed(vec![
                Column::new("arg0", Type::String),
                Column::new("arg1", string_array()),
                Column::new("arg2", string_int64_struct()),
            ]),
        ))
        .with_table_valued_function(SimpleTableValuedFunction::new(
            ["forward_input"],
            vec![TableValuedFunctionSignature {
                arguments: vec![TableValuedFunctionArgument::any_relation()],
                result: TableValuedFunctionResult::AnyRelation,
            }],
            TableValuedFunctionOutput::ForwardInput,
        ))
}

fn analyzed(sql: &str) -> r::Statement {
    let statement = fe::analyze(sql, &catalog())
        .unwrap_or_else(|error| panic!("`{sql}` should resolve: {error}"))
        .into_statement();
    assert_well_formed(sql, &statement);
    statement
}

fn tvf_scan(statement: &r::Statement) -> &r::TvfScan {
    statement
        .descendants()
        .find_map(|node| match node {
            Node::Scan(r::Scan::Tvf(scan)) => Some(scan.as_ref()),
            _ => None,
        })
        .expect("resolved statement contains a TVF scan")
}

#[test]
fn a_forwarding_tvfs_catalog_signature_declares_no_result_schema() {
    for sql in [
        "SELECT * FROM forward_input(TABLE KeyValue)",
        "SELECT * FROM forward_input((SELECT 1 AS a, 'x' AS b, 2.5 AS c))",
    ] {
        let statement = analyzed(sql);
        let scan = tvf_scan(&statement);
        assert_eq!(
            upstream_dump::catalog_signature_string(&scan.function_call_signature),
            "(ANY TABLE) -> ANY TABLE",
            "a signature that forwards its input schema declares no result, which is what \
             `+-function_call_signature=(ANY TABLE) -> ANY TABLE` says in every upstream \
             recording of `tvf_one_relation_arg_output_schema_is_input_schema`",
        );
    }
}

#[test]
fn a_collated_result_column_reaches_the_column_list_and_both_signature_dumps() {
    let dump = upstream_dump::upstream_debug_string(&analyzed(
        "select * from ScalarArgWithCollatedOutputCols('abc')",
    ));
    let schema = "TABLE<col_ci STRING{Collation:\"und:ci\"}, col_array_ci \
                  ARRAY<STRING><{Collation:\"und:ci\"}>, col_struct_ci STRUCT<ARRAY<STRING>, \
                  INT64><<{Collation:\"und:ci\"}>,_>>";
    for recorded in [
        "+-ScalarArgWithCollatedOutputCols.col_ci#1{Collation:\"und:ci\"} AS col_ci [STRING]"
            .to_owned(),
        "+-ScalarArgWithCollatedOutputCols.col_array_ci#2<{Collation:\"und:ci\"}> AS col_array_ci \
         [ARRAY<STRING>]"
            .to_owned(),
        "+-ScalarArgWithCollatedOutputCols.col_struct_ci#3<<{Collation:\"und:ci\"}>,_> AS \
         col_struct_ci [STRUCT<ARRAY<STRING>, INT64>]"
            .to_owned(),
        "+-column_list=ScalarArgWithCollatedOutputCols.[col_ci#1, col_array_ci#2, col_struct_ci#3]"
            .to_owned(),
        "+-tvf=ScalarArgWithCollatedOutputCols".to_owned(),
        format!("+-signature=(literal STRING) -> {schema}"),
        format!("+-function_call_signature=(STRING arg0) -> {schema}"),
    ] {
        assert!(
            dump.contains(&recorded),
            "upstream records this TVF's three result columns carrying `und:ci` at their \
             scalar leaves, and renders that collation in three places at once: on each \
             `ResolvedColumn` and inside both `TABLE<...>` schema spellings \
             (`analyzer/testdata/collation.test`, `select * from \
             ScalarArgWithCollatedOutputCols('abc')`). `resolve_tvf` therefore has to mint its \
             result columns through the collation-carrying constructor rather than from a name \
             and a `Type` alone, and the relation-schema spelling has to append the annotation \
             map the way `TVFSchemaColumn::DebugString` does \
             (`public/table_valued_function.h`). The `signature=` line's `literal ` prefix is \
             the same recording's other half: `ConcreteTvfArgument::Scalar` carries the coerced \
             argument's literal value, and the annotation map is dropped there because \
             `TVFInputArgumentType::DebugString` re-wraps the bare `Value`. Missing:\n  \
             {recorded}\nfrom:\n{dump}"
        );
    }
}

#[test]
fn a_scalar_signature_slot_is_prefixed_only_where_the_argument_folded_to_a_literal() {
    for (sql, recorded) in [
        (
            "select out from scalar_only(1)",
            "+-signature=(literal INT64) -> TABLE<out INT64>",
        ),
        (
            "select out from scalar_only(NULL)",
            "+-signature=(null INT64) -> TABLE<out INT64>",
        ),
        (
            "select out from scalar_only(cast(1 as int64))",
            "+-signature=(literal INT64) -> TABLE<out INT64>",
        ),
        (
            "select out from scalar_only(1 + 1)",
            "+-signature=(INT64) -> TABLE<out INT64>",
        ),
        (
            "select out from scalar_only((select 1))",
            "+-signature=(INT64) -> TABLE<out INT64>",
        ),
        (
            "select * from ScalarArgsOfCollatableTypes('abc', ['abc'], ('abc', 1))",
            "+-signature=(literal STRING, ARRAY<STRING>, STRUCT<STRING, INT64>) -> TABLE<arg0 \
             STRING, arg1 ARRAY<STRING>, arg2 STRUCT<STRING, INT64>>",
        ),
        (
            "select * from ScalarArgsOfCollatableTypes(NULL, NULL, NULL)",
            "+-signature=(null STRING, null ARRAY<STRING>, null STRUCT<STRING, INT64>) -> \
             TABLE<arg0 STRING, arg1 ARRAY<STRING>, arg2 STRUCT<STRING, INT64>>",
        ),
    ] {
        let dump = upstream_dump::upstream_debug_string(&analyzed(sql));
        assert!(
            dump.contains(recorded),
            "`TVFInputArgumentType` keeps the literal value of a scalar argument whose resolved \
             expression is a `ResolvedLiteral` — after coercion, and whether or not the literal \
             is explicitly typed (`analyzer/resolver_query.cc`, the loop that builds \
             `tvf_input_arguments`). `InputArgumentType::DebugString` then writes `null ` when \
             that value is NULL, `literal ` when the type is simple, and nothing at all \
             otherwise, which is why an ARRAY or STRUCT literal is spelled bare \
             (`public/input_argument_type.cc`). A parameter or any other expression carries no \
             value and is spelled bare too — `verbose` is false here, so not even `parameter ` \
             appears. The NULL test comes *first*, so a NULL of a non-simple type is `null \
             <TYPE>` rather than bare; reordering those two reads correctly on every simple \
             type and is why the NULL row over ARRAY and STRUCT slots is here. Upstream's \
             recordings: `analyzer/testdata/tvf_scalar_args.test:95` (a subquery, bare), `:878` \
             (`null UINT64`), `analyzer/testdata/collation.test:9751` (`literal STRING`), \
             `:10202` (a bare `ARRAY<STRING>` and a bare `STRUCT<STRING, INT64>` whose arguments \
             are both folded `Literal`s — the non-simple branch, with nothing else to explain \
             it), `single_vector_search_tvf.test:25` (`null PROTO<...>`) and \
             `named_arguments.test:3048` (`null ARRAY<INT64>`), those last two being the NULL \
             test beating the simple-type test. `upstream_dump`'s `type_is_simple` restates \
             upstream's `kTypeKindInfoList` rather than calling `Type::is_simple_type`: the \
             dump format has to be stated independently of the code it checks, or an edit to the crate moves both sides at \
             once and nothing goes red. Prefixing a non-literal is the failure that matters: it \
             is a wrong tree on every call that has one.\n  {sql}\nwanted:\n  \
             {recorded}\nfrom:\n{dump}"
        );
    }
}

#[test]
fn catalog_tvf_trees_with_optional_or_templated_arguments_match_the_corpus() {
    use bigquerysql::Catalog;
    use bigquerysql_compliance::{analyzer, reference::catalog};

    let sample = catalog::sample_catalog();
    let mut compared = 0;
    let mut omitted_relations = 0;
    for case in analyzer::corpus::read(&analyzer::testdata_dir()) {
        let Some(analyzer::corpus::Expected::Tree(tree)) = &case.expected else {
            continue;
        };
        let has_call_dependent_tvf = tree
            .lines()
            .filter_map(|line| {
                let (_, rest) = line.split_once("tvf=")?;
                Some(rest.split([',', ')']).next().unwrap_or(rest))
            })
            .any(|name| {
                sample
                    .find_table_valued_function(&[name])
                    .is_ok_and(|function| {
                        function.signatures().iter().any(|signature| {
                            signature.arguments.iter().any(|argument| {
                                argument.optional
                                    || matches!(
                                        argument.kind,
                                        bigquerysql::catalog::TableValuedFunctionArgumentKind::AnyScalar
                                    )
                            })
                        })
                    })
            });
        if !has_call_dependent_tvf {
            continue;
        }
        let Ok(actual) = analyzer::outcome::analyze_case(&case, &sample) else {
            continue;
        };
        assert_eq!(actual.trim_end_matches('\n'), tree, "{}", case.key());
        omitted_relations += tree.matches("UnsetArgumentScan").count();
        compared += 1;
    }
    assert!(
        compared > 20 && omitted_relations > 0,
        "expected call-dependent TVF trees, compared {compared} trees and {omitted_relations} omitted relations"
    );
}
